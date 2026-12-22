//! Single Rust backend executable `HallelujahIME.exe`.
//! Hosts the Named Pipe server, offline engine, Direct2D UI, and system tray lifecycle.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod settings;
use std::process::{Command, ExitCode};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hallelujah_engine::{Engine, EngineConfig};
use hallelujah_protocol::{current_session_id, pipe_name_for_session, CaretRect, PanelSnapshot};
use hallelujah_server::{
    AppPaths, DiagLogger, NoopUiSink, PipeServerLoop, ServerDispatcher, SingleInstanceGuard,
    UiSink, DEBUG_FLAG_FILE, TSF_DEBUG_FLAG_FILE,
};
use hallelujah_ui::{
    start_ui_thread, Preferences, SaveOutcome, Theme, UiConfig, UiEvent, UiHandle, DEFAULT_SKIN,
};

#[derive(Debug, Default)]
struct CliOptions {
    console: bool,
    headless: bool,
    log: bool,
    register: bool,
    unregister: bool,
    help: bool,
    version: bool,
}

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<CliOptions, String> {
    let mut opts = CliOptions::default();
    for arg in args {
        match arg.as_str() {
            "--console" => opts.console = true,
            "--headless" => opts.headless = true,
            "--log" => opts.log = true,
            "--register" => opts.register = true,
            "--unregister" => opts.unregister = true,
            "--version" | "-V" => opts.version = true,
            "--help" | "-h" => opts.help = true,
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    if opts.register && opts.unregister {
        return Err("cannot specify both --register and --unregister".to_owned());
    }
    Ok(opts)
}

#[cfg(windows)]
fn ensure_console_attached() {
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(dw_process_id: u32) -> i32;
        fn AllocConsole() -> i32;
    }
    unsafe {
        if AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
            let _ = AllocConsole();
        }
    }
}

#[cfg(not(windows))]
fn ensure_console_attached() {}

/// Bridges `hallelujah_ui::UiHandle` into the server dispatcher's [`UiSink`] trait.
struct UiHandleSink(UiHandle);

// The message-only window belongs to the TSF apartment. Send a wakeup only.
// The exact connection must retrieve the one-shot result over its own pipe.
#[cfg(windows)]
fn notify_candidate_click(pid: u32, session: u32, revision: u64) -> bool {
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    type Hwnd = *mut c_void;
    #[link(name = "user32")]
    extern "system" {
        fn FindWindowExW(parent: Hwnd, after: Hwnd, class: *const u16, name: *const u16) -> Hwnd;
        fn GetWindowThreadProcessId(hwnd: Hwnd, pid: *mut u32) -> u32;
        fn PostMessageW(hwnd: Hwnd, message: u32, wp: usize, lp: isize) -> i32;
    }
    let class: Vec<u16> = format!("HallelujahIME.Click.{pid}.{session}\0")
        .encode_utf16()
        .collect();
    // SAFETY: HWND_MESSAGE is the Win32 pseudo-handle -3. No data pointer
    // leaves this function. Both words are 32-bit even for a WOW64 target.
    unsafe {
        let window = FindWindowExW(-3isize as Hwnd, null_mut(), class.as_ptr(), null());
        let mut actual = 0;
        !window.is_null()
            && GetWindowThreadProcessId(window, &mut actual) != 0
            && actual == pid
            && PostMessageW(
                window,
                0x8000 + 71,
                revision as u32 as usize,
                (revision >> 32) as isize,
            ) != 0
    }
}

#[cfg(not(windows))]
fn notify_candidate_click(_: u32, _: u32, _: u64) -> bool {
    false
}

impl UiSink for UiHandleSink {
    fn update_panel(&self, snapshot: PanelSnapshot, caret: Option<CaretRect>) {
        self.0.update_panel(snapshot, caret);
    }

    fn update_caret(&self, caret: CaretRect) {
        self.0.update_caret(caret);
    }

    fn hide_panel(&self) {
        self.0.hide_panel();
    }
}

#[cfg(windows)]
static CTRL_C_SHUTDOWN: std::sync::OnceLock<Arc<AtomicBool>> = std::sync::OnceLock::new();

#[cfg(windows)]
extern "system" fn console_ctrl_handler(_ctrl_type: u32) -> i32 {
    if let Some(flag) = CTRL_C_SHUTDOWN.get() {
        flag.store(true, Ordering::Release);
        return 1;
    }
    0
}

#[cfg(windows)]
fn install_ctrl_c_handler(shutdown: Arc<AtomicBool>) {
    #[link(name = "kernel32")]
    extern "system" {
        fn SetConsoleCtrlHandler(handler: Option<extern "system" fn(u32) -> i32>, add: i32) -> i32;
    }
    let _ = CTRL_C_SHUTDOWN.set(shutdown);
    unsafe {
        let _ = SetConsoleCtrlHandler(Some(console_ctrl_handler), 1);
    }
}

#[cfg(not(windows))]
fn install_ctrl_c_handler(_shutdown: Arc<AtomicBool>) {}

fn print_usage() {
    println!(
        "HallelujahIME-Win v{}\n\
         Usage: HallelujahIME.exe [OPTIONS]\n\
         \n\
         Options:\n\
         \x20 --console     Attach/allocate a console window for diagnostic output\n\
         \x20 --headless    Run Named Pipe server without tray or candidate window UI\n\
         \x20 --log         Enable opt-in diagnostic file logging to data/logs/server.log\n\
         \x20 --register    Run scripts/register_dev.ps1 (requires Administrator)\n\
         \x20 --unregister  Run scripts/unregister_dev.ps1 (requires Administrator)\n\
         \x20 --version, -V Print the build version\n\
         \x20 --help, -h    Print this help message\n\
         \n\
         Diagnostic flag files (off by default):\n\
         \x20 data/{DEBUG_FLAG_FILE}  Enable server diagnostic logging (data/logs/server.log)\n\
         \x20 data/{TSF_DEBUG_FLAG_FILE}     Enable TSF DLL diagnostic logging",
        hallelujah_engine::version()
    );
}

fn run_dev_script(paths: &AppPaths, script_name: &str) -> ExitCode {
    let Some(script) = paths.script_path(script_name) else {
        eprintln!(
            "Could not locate scripts/{script_name} relative to {}",
            paths.exe_dir.display()
        );
        eprintln!("Run scripts/{script_name} from an elevated PowerShell prompt instead.");
        return ExitCode::FAILURE;
    };

    println!("Running script: {}", script.display());
    match Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script)
        .status()
    {
        Ok(status) if status.success() => ExitCode::SUCCESS,
        Ok(status) => {
            eprintln!(
                "Script {script_name} exited with status: {}",
                status.code().unwrap_or(-1)
            );
            ExitCode::FAILURE
        }
        Err(err) => {
            eprintln!("Failed to launch powershell.exe for {script_name}: {err}");
            ExitCode::FAILURE
        }
    }
}

struct SettingsPersistence<'a, U: UiSink> {
    engine: &'a Engine,
    dispatcher: &'a ServerDispatcher<U>,
    settings_path: &'a std::path::Path,
    logger: Option<&'a DiagLogger>,
}

impl<U: UiSink> SettingsPersistence<'_, U> {
    fn save(
        &self,
        persisted_preferences: &mut hallelujah_protocol::SessionConfig,
        updated: Preferences,
        original: &[(String, String)],
        mut set_annotations_checked: impl FnMut(bool),
    ) -> SaveOutcome {
        if original != updated.substitutions.as_slice() {
            if let Err(err) = self
                .engine
                .edit_substitutions(original, &updated.substitutions)
            {
                if let Some(log) = self.logger {
                    log.log("settings", &format!("edit_substitutions failed err={err}"));
                }
                return SaveOutcome::SubstitutionsFailed {
                    message: "Could not save substitutions. Reload or check write access."
                        .to_owned(),
                };
            }
        }

        let config = updated.config;
        self.dispatcher.configure(config);
        set_annotations_checked(config.show_annotation);

        match settings::save(self.settings_path, config) {
            Ok(()) => {
                *persisted_preferences = config;
                SaveOutcome::Saved {
                    preferences: updated,
                }
            }
            Err(err) => {
                if let Some(log) = self.logger {
                    log.log("settings", &format!("settings::save failed err={err}"));
                }
                SaveOutcome::IniFailed {
                    message: "Applied for this session only. Check write access to settings.ini."
                        .to_owned(),
                    saved_substitutions: updated.substitutions,
                }
            }
        }
    }

    fn flush_dirty(
        &self,
        persisted_preferences: &mut hallelujah_protocol::SessionConfig,
    ) -> std::io::Result<()> {
        let current = self.dispatcher.preferences();
        if current != *persisted_preferences {
            match settings::save(self.settings_path, current) {
                Ok(()) => {
                    *persisted_preferences = current;
                }
                Err(err) => {
                    if let Some(log) = self.logger {
                        log.log(
                            "settings",
                            &format!("flush settings::save failed err={err}"),
                        );
                    }
                    return Err(err);
                }
            }
        }
        Ok(())
    }
}

fn open_data_dir(paths: &AppPaths) {
    let _ = paths.ensure_data_dirs();
    #[cfg(windows)]
    {
        let _ = Command::new("explorer.exe").arg(&paths.data_dir).spawn();
    }
}

fn main() -> ExitCode {
    let opts = match parse_args(std::env::args().skip(1)) {
        Ok(opts) => opts,
        Err(err) => {
            ensure_console_attached();
            eprintln!("Error: {err}");
            print_usage();
            return ExitCode::FAILURE;
        }
    };

    if opts.version {
        ensure_console_attached();
        println!("HallelujahIME-Win v{}", hallelujah_engine::version());
        return ExitCode::SUCCESS;
    }

    if opts.console || opts.headless || opts.help || opts.register || opts.unregister {
        ensure_console_attached();
    }

    if opts.help {
        print_usage();
        return ExitCode::SUCCESS;
    }

    let paths = match AppPaths::resolve() {
        Ok(paths) => paths,
        Err(err) => {
            eprintln!("Failed to resolve portable paths: {err}");
            return ExitCode::FAILURE;
        }
    };

    if opts.register {
        return run_dev_script(&paths, "register_dev.ps1");
    }
    if opts.unregister {
        return run_dev_script(&paths, "unregister_dev.ps1");
    }

    if let Err(err) = paths.ensure_data_dirs() {
        eprintln!(
            "Failed to create portable data directory ({}): {err}",
            paths.data_dir.display()
        );
        return ExitCode::FAILURE;
    }

    let _instance_guard = match SingleInstanceGuard::acquire_current_session() {
        Ok(Some(guard)) => guard,
        Ok(None) => {
            if opts.console || opts.headless {
                eprintln!("HallelujahIME.exe is already running in this session.");
            }
            return ExitCode::SUCCESS;
        }
        Err(err) => {
            eprintln!("Failed to acquire single-instance mutex: {err}");
            return ExitCode::FAILURE;
        }
    };

    let logger = match DiagLogger::open_if_enabled(&paths, opts.log, opts.console) {
        Ok(logger) => logger,
        Err(err) => {
            if opts.console || opts.headless {
                eprintln!("Failed to open diagnostic log file: {err}");
            }
            None
        }
    };

    let session_id = match current_session_id() {
        Ok(id) => id,
        Err(err) => {
            eprintln!("Failed to determine Windows session ID: {err}");
            return ExitCode::FAILURE;
        }
    };
    let pipe_name = pipe_name_for_session(session_id);

    let engine_started = Instant::now();
    let engine_config =
        EngineConfig::from_assets_dir(&paths.assets_dir).with_data_dir(&paths.data_dir);
    let engine = match Engine::open(&engine_config) {
        Ok(engine) => Arc::new(engine),
        Err(err) => {
            if let Some(log) = &logger {
                log.log(
                    "startup",
                    &format!(
                        "engine open failed assets={} err={err}",
                        paths.assets_dir.display()
                    ),
                );
            }
            eprintln!(
                "Failed to load dictionary engine from {}: {err}",
                paths.assets_dir.display()
            );
            return ExitCode::FAILURE;
        }
    };
    let engine_open_ms = engine_started.elapsed().as_millis();

    if let Some(log) = &logger {
        let mode = if opts.headless { "headless" } else { "gui" };
        let source = if opts.log && DiagLogger::is_flag_present(&paths.data_dir) {
            "cli+flag"
        } else if opts.log {
            "cli"
        } else {
            "flag"
        };
        log.log(
            "startup",
            &format!(
                "HallelujahIME-Win v{} mode={mode} log_source={source} pipe={pipe_name} session_id={session_id} skin={DEFAULT_SKIN} exe_dir={} assets_dir={} data_dir={} log_file={} engine_open_ms={engine_open_ms} spellcheck_ready={}",
                hallelujah_engine::version(),
                paths.exe_dir.display(),
                paths.assets_dir.display(),
                paths.data_dir.display(),
                log.path().display(),
                engine.is_spellcheck_ready(),
            ),
        );
    }

    let shutdown = Arc::new(AtomicBool::new(false));
    install_ctrl_c_handler(Arc::clone(&shutdown));

    if opts.headless {
        let dispatcher = Arc::new(
            ServerDispatcher::new(
                Arc::clone(&engine),
                NoopUiSink,
                Some(paths.substitutions_db.clone()),
                true,
            )
            .with_logger(logger.clone()),
        );
        let server_handle = match PipeServerLoop::new(&pipe_name, dispatcher, Arc::clone(&shutdown))
            .with_logger(logger.clone())
            .spawn()
        {
            Ok(handle) => handle,
            Err(err) => {
                if let Some(log) = &logger {
                    log.log(
                        "startup",
                        &format!("pipe server start failed pipe={pipe_name} err={err}"),
                    );
                }
                eprintln!("Failed to start Named Pipe server ({pipe_name}): {err}");
                engine.wait_until_ready();
                return ExitCode::FAILURE;
            }
        };

        if opts.console || opts.headless {
            println!(
                "HallelujahIME-Win v{} running headless on {pipe_name}",
                hallelujah_engine::version()
            );
        }

        while !shutdown.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(50));
        }
        server_handle.stop();
        let ready_wait_started = Instant::now();
        engine.wait_until_ready();
        if let Some(log) = &logger {
            log.log(
                "shutdown",
                &format!(
                    "headless stopped spellcheck_wait_ms={}",
                    ready_wait_started.elapsed().as_millis()
                ),
            );
        }
        return ExitCode::SUCCESS;
    }

    let settings_path = paths.data_dir.join("settings.ini");
    let mut preferences = settings::load(&settings_path);
    let ui_config = UiConfig {
        theme: Theme::by_id(DEFAULT_SKIN),
        show_tray: true,
        initial_show_annotations: preferences.show_annotation,
        initial_switch_shortcut: preferences.switch_shortcut,
        tray_tooltip: format!("HallelujahIME-Win v{}", hallelujah_engine::version()),
    };
    let (ui_handle, ui_events, ui_join) = match start_ui_thread(ui_config) {
        Ok(parts) => parts,
        Err(err) => {
            if let Some(log) = &logger {
                log.log("startup", &format!("ui thread start failed err={err}"));
            }
            eprintln!("Failed to start UI thread: {err}");
            engine.wait_until_ready();
            return ExitCode::FAILURE;
        }
    };

    let dispatcher = Arc::new(
        ServerDispatcher::new(
            Arc::clone(&engine),
            UiHandleSink(ui_handle.clone()),
            Some(paths.substitutions_db.clone()),
            preferences.show_annotation,
        )
        .with_logger(logger.clone()),
    );
    {
        dispatcher.configure(preferences);
        let tray_handle = ui_handle.clone();
        dispatcher.set_annotation_changed_callback(move |enabled| {
            tray_handle.set_show_annotations_checked(enabled);
        });
    }

    let server_handle =
        match PipeServerLoop::new(&pipe_name, Arc::clone(&dispatcher), Arc::clone(&shutdown))
            .with_logger(logger.clone())
            .spawn()
        {
            Ok(handle) => handle,
            Err(err) => {
                if let Some(log) = &logger {
                    log.log(
                        "startup",
                        &format!("pipe server start failed pipe={pipe_name} err={err}"),
                    );
                }
                eprintln!("Failed to start Named Pipe server ({pipe_name}): {err}");
                ui_handle.quit();
                let _ = ui_join.join();
                engine.wait_until_ready();
                return ExitCode::FAILURE;
            }
        };

    if opts.console {
        println!(
            "HallelujahIME-Win v{} started (skin: {DEFAULT_SKIN}, pipe: {pipe_name}, data: {})",
            hallelujah_engine::version(),
            paths.data_dir.display()
        );
    }

    let persistence = SettingsPersistence {
        engine: engine.as_ref(),
        dispatcher: dispatcher.as_ref(),
        settings_path: &settings_path,
        logger: logger.as_deref(),
    };
    let mut failed_auto_persist = None;
    while !shutdown.load(Ordering::Acquire) {
        match ui_events.recv_timeout(Duration::from_millis(100)) {
            Ok(UiEvent::TraySettings) => ui_handle.show_settings(Preferences {
                config: dispatcher.preferences(),
                substitutions: engine.substitutions(),
            }),
            Ok(UiEvent::SaveSettings {
                preferences: updated,
                original,
            }) => {
                let config = updated.config;
                let outcome = persistence.save(&mut preferences, updated, &original, |checked| {
                    ui_handle.set_show_annotations_checked(checked)
                });
                match &outcome {
                    SaveOutcome::Saved { .. } => {
                        failed_auto_persist = None;
                        ui_handle.set_switch_shortcut(config.switch_shortcut);
                    }
                    SaveOutcome::IniFailed { .. } => {
                        failed_auto_persist = Some(config);
                        ui_handle.set_switch_shortcut(config.switch_shortcut);
                    }
                    SaveOutcome::SubstitutionsFailed { .. } => {}
                }
                ui_handle.settings_save_result(outcome);
                continue;
            }
            Ok(UiEvent::TrayToggleAnnotations) => {
                let enabled = dispatcher.toggle_annotations();
                ui_handle.set_show_annotations_checked(enabled);
                if let Some(log) = &logger {
                    log.log("tray", &format!("ToggleAnnotations enabled={enabled}"));
                }
            }
            Ok(UiEvent::TrayReloadSubstitutions) => match dispatcher.reload_substitutions() {
                Ok(count) => {
                    if let Some(log) = &logger {
                        log.log("tray", &format!("ReloadSubstitutions count={count}"));
                    }
                }
                Err(err) => {
                    if let Some(log) = &logger {
                        log.log("tray", &format!("ReloadSubstitutions failed err={err}"));
                    }
                    ui_handle.settings_error("Could not reload substitutions.");
                    if opts.console {
                        eprintln!("Failed to reload substitutions: {err}");
                    }
                }
            },
            Ok(UiEvent::TrayOpenDataDir) => {
                if let Some(log) = &logger {
                    log.log("tray", "OpenDataDir");
                }
                open_data_dir(&paths);
            }
            Ok(UiEvent::TrayExit) => {
                if let Some(log) = &logger {
                    log.log("tray", "Exit");
                }
                let _ = persistence.flush_dirty(&mut preferences);
                shutdown.store(true, Ordering::Release);
                break;
            }
            Ok(UiEvent::CandidateClicked { revision, index }) => {
                if let Some((pid, session)) = dispatcher.queue_click(revision, index) {
                    if !notify_candidate_click(pid, session, revision) {
                        if let Some(log) = &logger {
                            log.log("ui", "click notification unavailable");
                        }
                    }
                }
            }
            Ok(UiEvent::CandidateHovered { revision, index }) => {
                dispatcher.hover_candidate(revision, index);
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                if let Some(log) = &logger {
                    log.log("tray", "UiEventChannelDisconnected");
                }
                let _ = persistence.flush_dirty(&mut preferences);
                shutdown.store(true, Ordering::Release);
                break;
            }
        }
        // Persist on the server event loop, never inside the pipe key handler.
        let current = dispatcher.preferences();
        if current != preferences && failed_auto_persist != Some(current) {
            if persistence.flush_dirty(&mut preferences).is_ok() {
                failed_auto_persist = None;
            } else {
                failed_auto_persist = Some(current);
                ui_handle.settings_error(
                    "Preferences applied for this session only. Check write access to data/settings.ini.",
                );
            }
        }
    }

    shutdown.store(true, Ordering::Release);
    server_handle.stop();
    ui_handle.quit();
    let _ = ui_join.join();
    drop(dispatcher);
    let ready_wait_started = Instant::now();
    engine.wait_until_ready();
    if let Some(log) = &logger {
        log.log(
            "shutdown",
            &format!(
                "gui stopped spellcheck_wait_ms={}",
                ready_wait_started.elapsed().as_millis()
            ),
        );
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod save_flow_tests {
    use super::*;
    use hallelujah_engine::{PrefixIndex, SubstitutionStore};
    use hallelujah_protocol::SessionConfig;
    use std::path::{Path, PathBuf};

    fn test_dir(label: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("server-test-tmp")
            .join(format!("save-flow-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn test_engine() -> Arc<Engine> {
        let index = PrefixIndex::from_entries([("algorithm", 100u64)]);
        let subs = SubstitutionStore::open_in_memory().unwrap();
        Arc::new(Engine::from_parts(index, None, subs, None))
    }

    #[test]
    fn save_flow_saved_substitutions_failed_and_ini_failed_retry() {
        let dir = test_dir("outcomes");
        let settings_path = dir.join("settings.ini");
        let engine = test_engine();
        let dispatcher = ServerDispatcher::new(Arc::clone(&engine), NoopUiSink, None, true);
        let initial = SessionConfig {
            vertical: true,
            ..Default::default()
        };
        dispatcher.configure(initial);
        let mut persisted = initial;
        let mut checked_updates = Vec::new();

        // 1. Saved outcome persists INI, updates substitutions, config, tray checkmark, and cache.
        let subs_v1 = vec![("btw".to_owned(), "by the way".to_owned())];
        let cfg_v1 = SessionConfig {
            vertical: false,
            grid_columns: 8,
            show_annotation: false,
            highlight_completion: false,
            commit_word_with_space: false,
            pinyin: false,
            raw_position: 3,
            switch_shortcut: hallelujah_protocol::SwitchShortcut::BothShifts,
        };
        let persistence = SettingsPersistence {
            engine: &engine,
            dispatcher: &dispatcher,
            settings_path: &settings_path,
            logger: None,
        };
        let outcome = persistence.save(
            &mut persisted,
            Preferences {
                config: cfg_v1,
                substitutions: subs_v1.clone(),
            },
            &[],
            |checked| checked_updates.push(checked),
        );
        assert_eq!(
            outcome,
            SaveOutcome::Saved {
                preferences: Preferences {
                    config: cfg_v1,
                    substitutions: subs_v1.clone(),
                }
            }
        );
        assert_eq!(persisted, cfg_v1);
        assert_eq!(dispatcher.preferences(), cfg_v1);
        assert_eq!(settings::load(&settings_path), cfg_v1);
        assert_eq!(engine.substitutions(), subs_v1);
        assert_eq!(checked_updates, vec![false]);

        // 2. SubstitutionsFailed (stale snapshot) leaves config, tray, and settings.ini untouched.
        let cfg_bad = SessionConfig {
            vertical: true,
            show_annotation: true,
            ..cfg_v1
        };
        let outcome = persistence.save(
            &mut persisted,
            Preferences {
                config: cfg_bad,
                substitutions: vec![("yem".to_owned(), "you expand me".to_owned())],
            },
            &[], // stale: engine already has `btw`
            |checked| checked_updates.push(checked),
        );
        assert!(matches!(outcome, SaveOutcome::SubstitutionsFailed { .. }));
        assert_eq!(persisted, cfg_v1);
        assert_eq!(dispatcher.preferences(), cfg_v1);
        assert_eq!(settings::load(&settings_path), cfg_v1);
        assert_eq!(engine.substitutions(), subs_v1);
        assert_eq!(checked_updates, vec![false]);

        // 3. IniFailed commits substitutions and live config, does NOT falsely update `persisted`,
        //    and retry with `saved_substitutions` succeeds cleanly.
        let blocked_dir = dir.join("blocked-dir");
        std::fs::create_dir_all(&blocked_dir).unwrap();
        let blocked_persistence = SettingsPersistence {
            engine: &engine,
            dispatcher: &dispatcher,
            settings_path: &blocked_dir, // directory path forces fs::rename error
            logger: None,
        };
        let subs_v2 = vec![
            ("btw".to_owned(), "by the way".to_owned()),
            ("yem".to_owned(), "you expand me".to_owned()),
        ];
        let cfg_v2 = SessionConfig {
            vertical: true,
            grid_columns: 6,
            show_annotation: true,
            ..cfg_v1
        };
        let outcome = blocked_persistence.save(
            &mut persisted,
            Preferences {
                config: cfg_v2,
                substitutions: subs_v2.clone(),
            },
            &subs_v1,
            |checked| checked_updates.push(checked),
        );
        assert!(matches!(
            outcome,
            SaveOutcome::IniFailed {
                ref saved_substitutions,
                ..
            } if saved_substitutions == &subs_v2
        ));
        assert_eq!(engine.substitutions(), subs_v2);
        assert_eq!(dispatcher.preferences(), cfg_v2);
        assert_eq!(checked_updates, vec![false, true]);
        assert_eq!(
            persisted, cfg_v1,
            "persisted cache must remain old on IniFailed"
        );

        // Retry with writable path and `original = saved_substitutions`.
        let retry_outcome = persistence.save(
            &mut persisted,
            Preferences {
                config: cfg_v2,
                substitutions: subs_v2.clone(),
            },
            &subs_v2,
            |checked| checked_updates.push(checked),
        );
        assert_eq!(
            retry_outcome,
            SaveOutcome::Saved {
                preferences: Preferences {
                    config: cfg_v2,
                    substitutions: subs_v2,
                }
            }
        );
        assert_eq!(persisted, cfg_v2);
        assert_eq!(settings::load(&settings_path), cfg_v2);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn flush_dirty_preferences_persists_pending_toggle_on_exit() {
        let dir = test_dir("exit-flush");
        let settings_path = dir.join("settings.ini");
        let engine = test_engine();
        let dispatcher = ServerDispatcher::new(Arc::clone(&engine), NoopUiSink, None, true);
        let initial = SessionConfig {
            vertical: true,
            show_annotation: true,
            ..Default::default()
        };
        dispatcher.configure(initial);
        let mut persisted = initial;
        settings::save(&settings_path, initial).unwrap();

        let persistence = SettingsPersistence {
            engine: &engine,
            dispatcher: &dispatcher,
            settings_path: &settings_path,
            logger: None,
        };
        assert!(!dispatcher.toggle_annotations());
        assert_ne!(dispatcher.preferences(), persisted);
        persistence.flush_dirty(&mut persisted).unwrap();
        assert!(!persisted.show_annotation);
        assert!(!settings::load(&settings_path).show_annotation);

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(all(windows, test))]
mod click_tests {
    use super::*;
    use std::path::Path;
    use std::sync::mpsc;

    struct PanelSender(mpsc::Sender<PanelSnapshot>);
    impl UiSink for PanelSender {
        fn update_panel(&self, snapshot: PanelSnapshot, _: Option<CaretRect>) {
            let _ = self.0.send(snapshot);
        }
        fn update_caret(&self, _: CaretRect) {}
        fn hide_panel(&self) {}
    }

    #[test]
    #[ignore = "build.ps1 All builds the two native test hosts first"]
    fn native_click_round_trip() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let config = EngineConfig::from_assets_dir(root.join("assets"));
        let engine = Arc::new(Engine::open_blocking(&config).unwrap());
        for arch in ["x64", "x86"] {
            let (tx, rx) = mpsc::channel();
            let dispatcher = Arc::new(ServerDispatcher::new(
                Arc::clone(&engine),
                PanelSender(tx),
                None,
                true,
            ));
            let name = format!(r"\\.\pipe\Hallelujah-click-{}-{arch}", std::process::id());
            let server =
                PipeServerLoop::new(&name, dispatcher.clone(), Arc::new(AtomicBool::new(false)))
                    .spawn()
                    .unwrap();
            let mut host = Command::new(root.join(format!("build/tsf-{arch}/TsfRegression.exe")))
                .args(["--click-test", &name])
                .spawn()
                .unwrap();
            let panel = loop {
                let panel = rx
                    .recv_timeout(Duration::from_secs(3))
                    .expect("native prefix");
                if panel.preedit == "alg" {
                    break panel;
                }
            };
            let index = panel
                .candidates
                .iter()
                .position(|c| c.word == "algorithm")
                .unwrap();
            let (pid, session) = dispatcher.queue_click(panel.revision, index).unwrap();
            assert_eq!(pid, host.id());
            assert!(notify_candidate_click(pid, session, panel.revision));
            assert!(host.wait().unwrap().success(), "{arch} native click");
            server.stop();
            assert_eq!(dispatcher.session_count(), 0);
        }
    }
}
