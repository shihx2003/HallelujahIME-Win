//! Windows 11 Direct2D 1.1 / DirectWrite candidate window and tray UI layer.
//!
//! Strictly decoupled from dictionary lookup and spellcheck logic.

use std::collections::VecDeque;
use std::fmt;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;

use hallelujah_protocol::{CaretRect, PanelSnapshot, SessionConfig, SwitchShortcut};

pub mod ime_switch;
pub mod layout;

#[cfg(windows)]
mod renderer;
#[cfg(windows)]
mod settings;
#[cfg(windows)]
#[doc(hidden)]
pub use settings::{capture_prefs_view_bgra, model as prefs_model};
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod window;

/// Default skin enabled during core development (ADR-005).
pub const DEFAULT_SKIN: &str = "verdant";

/// Color palette and geometry specification for the candidate panel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    pub id: &'static str,
    pub background: u32, // 0xRRGGBB
    pub border: u32,
    pub word: u32,
    pub word_active: u32,
    pub number: u32,
    pub number_active: u32,
    pub pill: u32,
    pub corner_radius: f32,
}

impl Theme {
    /// Default light Windows 11 Verdant skin (matches upstream `CandidateTheme.m`).
    pub fn verdant() -> Self {
        Self {
            id: "verdant",
            background: 0xFFFFFF,
            border: 0xECECEC,
            word: 0x3A3F45,
            word_active: 0x00A26B,
            number: 0xB4BAC0,
            number_active: 0x00A26B,
            pill: 0xE8F6F0,
            corner_radius: 8.0,
        }
    }

    /// Resolve a theme by skin ID; defaults to [`Theme::verdant`].
    pub fn by_id(id: &str) -> Self {
        let _ = id;
        Self::verdant()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preferences {
    pub config: SessionConfig,
    pub substitutions: Vec<(String, String)>,
}

/// Result of persisting preferences from the backend server back to the UI thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveOutcome {
    Saved {
        preferences: Preferences,
    },
    SubstitutionsFailed {
        message: String,
    },
    IniFailed {
        message: String,
        saved_substitutions: Vec<(String, String)>,
    },
}

/// Events emitted by the UI thread back to the backend server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiEvent {
    CandidateClicked {
        revision: u64,
        index: usize,
    },
    CandidateHovered {
        revision: u64,
        index: Option<usize>,
    },
    TraySettings,
    SaveSettings {
        preferences: Preferences,
        original: Vec<(String, String)>,
    },
    TrayToggleAnnotations,
    TrayReloadSubstitutions,
    TrayOpenDataDir,
    TrayExit,
}

/// Configuration passed to [`start_ui_thread`].
#[derive(Debug, Clone)]
pub struct UiConfig {
    pub theme: Theme,
    pub show_tray: bool,
    pub initial_show_annotations: bool,
    pub initial_switch_shortcut: SwitchShortcut,
    pub tray_tooltip: String,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            theme: Theme::verdant(),
            show_tray: true,
            initial_show_annotations: true,
            initial_switch_shortcut: SwitchShortcut::default(),
            tray_tooltip: "HallelujahIME-Win".to_string(),
        }
    }
}

/// Errors produced during UI initialization or message-loop execution.
#[derive(Debug)]
pub enum UiError {
    InitFailed(String),
    Win32 { context: &'static str, code: u32 },
    UnsupportedPlatform,
}

impl fmt::Display for UiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InitFailed(msg) => write!(f, "UI initialization failed: {msg}"),
            Self::Win32 { context, code } => {
                write!(f, "Win32 error in {context}: 0x{code:08X}")
            }
            Self::UnsupportedPlatform => f.write_str("hallelujah-ui requires Windows"),
        }
    }
}

impl std::error::Error for UiError {}

#[derive(Debug, Clone)]
pub(crate) enum UiCommand {
    UpdatePanel {
        snapshot: PanelSnapshot,
        caret: Option<CaretRect>,
    },
    UpdateCaret(CaretRect),
    HidePanel,
    SetShowAnnotationsChecked(bool),
    SetSwitchShortcut(SwitchShortcut),
    ShowSettings(Preferences),
    SettingsSaveResult(SaveOutcome),
    SettingsError(&'static str),
    SetTheme(Theme),
    Quit,
}

pub(crate) struct SharedQueue {
    commands: Mutex<VecDeque<UiCommand>>,
    hwnd: AtomicIsize,
}

impl SharedQueue {
    pub(crate) fn new() -> Self {
        Self {
            commands: Mutex::new(VecDeque::new()),
            hwnd: AtomicIsize::new(0),
        }
    }

    pub(crate) fn push(&self, cmd: UiCommand) {
        if let Ok(mut queue) = self.commands.lock() {
            queue.push_back(cmd);
        }
        let raw_hwnd = self.hwnd.load(Ordering::Acquire);
        if raw_hwnd != 0 {
            post_command_wakeup(raw_hwnd);
        }
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn drain(&self) -> Vec<UiCommand> {
        match self.commands.lock() {
            Ok(mut queue) => queue.drain(..).collect(),
            Err(poisoned) => poisoned.into_inner().drain(..).collect(),
        }
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn set_hwnd(&self, raw_hwnd: isize) {
        self.hwnd.store(raw_hwnd, Ordering::Release);
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn clear_hwnd(&self) {
        self.hwnd.store(0, Ordering::Release);
    }
}

/// Thread-safe handle used by the backend server to control the UI thread.
#[derive(Clone)]
pub struct UiHandle {
    queue: Arc<SharedQueue>,
}

impl UiHandle {
    pub fn update_panel(&self, snapshot: PanelSnapshot, caret: Option<CaretRect>) {
        self.queue.push(UiCommand::UpdatePanel { snapshot, caret });
    }

    pub fn update_caret(&self, caret: CaretRect) {
        self.queue.push(UiCommand::UpdateCaret(caret));
    }

    pub fn hide_panel(&self) {
        self.queue.push(UiCommand::HidePanel);
    }

    pub fn set_show_annotations_checked(&self, checked: bool) {
        self.queue
            .push(UiCommand::SetShowAnnotationsChecked(checked));
    }

    pub fn set_switch_shortcut(&self, shortcut: SwitchShortcut) {
        self.queue.push(UiCommand::SetSwitchShortcut(shortcut));
    }

    pub fn show_settings(&self, config: Preferences) {
        self.queue.push(UiCommand::ShowSettings(config));
    }

    pub fn settings_save_result(&self, outcome: SaveOutcome) {
        self.queue.push(UiCommand::SettingsSaveResult(outcome));
    }

    pub fn settings_error(&self, message: &'static str) {
        self.queue.push(UiCommand::SettingsError(message));
    }

    pub fn set_theme(&self, theme: Theme) {
        self.queue.push(UiCommand::SetTheme(theme));
    }

    pub fn quit(&self) {
        self.queue.push(UiCommand::Quit);
    }
}

/// Custom window message posted by [`UiHandle`] to wake the UI thread.
#[cfg(windows)]
pub(crate) const WM_APP_COMMAND: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 1;

#[cfg(windows)]
fn post_command_wakeup(raw_hwnd: isize) {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
    // SAFETY: `raw_hwnd` is published by the UI thread only after window creation
    // and cleared before window destruction; `PostMessageW` is thread-safe and
    // fails harmlessly if the window is tearing down.
    unsafe {
        let _ = PostMessageW(
            HWND(raw_hwnd as *mut core::ffi::c_void),
            WM_APP_COMMAND,
            WPARAM(0),
            LPARAM(0),
        );
    }
}

#[cfg(not(windows))]
fn post_command_wakeup(_raw_hwnd: isize) {}

/// Spawn the dedicated UI thread owning the Win32 popup window, Direct2D renderer, and system tray.
#[allow(clippy::type_complexity)]
pub fn start_ui_thread(
    config: UiConfig,
) -> Result<
    (
        UiHandle,
        mpsc::Receiver<UiEvent>,
        thread::JoinHandle<Result<(), UiError>>,
    ),
    UiError,
> {
    let queue = Arc::new(SharedQueue::new());
    let (event_tx, event_rx) = mpsc::channel();
    let handle = UiHandle {
        queue: Arc::clone(&queue),
    };

    #[cfg(not(windows))]
    {
        let _ = (config, event_tx, handle, event_rx);
        Err(UiError::UnsupportedPlatform)
    }

    #[cfg(windows)]
    {
        let join = window::spawn_ui_thread(config, queue, event_tx)?;
        Ok((handle, event_rx, join))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_skin_is_verdant() {
        assert_eq!(DEFAULT_SKIN, "verdant");
        let theme = Theme::verdant();
        assert_eq!(theme.id, "verdant");
        assert_eq!(theme.background, 0xFFFFFF);
        assert_eq!(theme.border, 0xECECEC);
        assert_eq!(theme.word, 0x3A3F45);
        assert_eq!(theme.word_active, 0x00A26B);
        assert_eq!(theme.number, 0xB4BAC0);
        assert_eq!(theme.number_active, 0x00A26B);
        assert_eq!(theme.pill, 0xE8F6F0);
        assert_eq!(theme.corner_radius, 8.0);
        assert_eq!(Theme::by_id("unknown"), theme);
    }

    #[test]
    fn ui_handle_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<UiHandle>();
    }
}
