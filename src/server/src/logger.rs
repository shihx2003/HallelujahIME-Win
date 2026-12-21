//! Opt-in diagnostic file logger for `HallelujahIME.exe`.
//!
//! Strictly disabled by default to comply with privacy rules (no keystroke
//! logging unless explicitly enabled by the user via `--log` or the portable
//! `<ExeDir>\data\debug_server.flag` marker file).

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::paths::AppPaths;

/// Portable marker file under `<ExeDir>\data\` that enables server logging.
pub const DEBUG_FLAG_FILE: &str = "debug_server.flag";

/// Companion marker file under `<ExeDir>\data\` used by the TSF DLL (for help docs).
pub const TSF_DEBUG_FLAG_FILE: &str = "debug_tsf.flag";

/// Log file written under `<ExeDir>\data\logs\` when diagnostic logging is enabled.
pub const SERVER_LOG_FILE: &str = "server.log";

// Never truncate a user's existing diagnostic file.
const MAX_LOG_BYTES: u64 = 8 * 1024 * 1024;

/// Thread-safe append-only diagnostic logger backed by `std::fs::File`.
pub struct DiagLogger {
    file: Mutex<(File, u64)>,
    start: Instant,
    mirror_stderr: bool,
    path: PathBuf,
}

impl DiagLogger {
    /// Returns `true` if `<data_dir>\debug_server.flag` exists.
    pub fn is_flag_present(data_dir: &Path) -> bool {
        data_dir.join(DEBUG_FLAG_FILE).exists()
    }

    /// Opens `<ExeDir>\data\logs\server.log` in append mode when `cli_flag` is
    /// set or `<ExeDir>\data\debug_server.flag` exists. Returns `Ok(None)` when
    /// diagnostic logging is disabled.
    pub fn open_if_enabled(
        paths: &AppPaths,
        cli_flag: bool,
        mirror_stderr: bool,
    ) -> io::Result<Option<Arc<Self>>> {
        if !cli_flag && !Self::is_flag_present(&paths.data_dir) {
            return Ok(None);
        }
        std::fs::create_dir_all(&paths.logs_dir)?;
        let log_path = paths.logs_dir.join(SERVER_LOG_FILE);
        Self::open_file(log_path, mirror_stderr).map(Some)
    }

    /// Opens an explicit log file path in append mode (creating parent directories).
    pub fn open_file(path: PathBuf, mirror_stderr: bool) -> io::Result<Arc<Self>> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let bytes = file.metadata()?.len();
        Ok(Arc::new(Self {
            file: Mutex::new((file, bytes)),
            start: Instant::now(),
            mirror_stderr,
            path,
        }))
    }

    /// Returns the path of the active log file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Writes a single millisecond-timestamped diagnostic entry.
    ///
    /// I/O errors are intentionally ignored so logging failures can never
    /// destabilize the IME backend.
    pub fn log(&self, tag: &str, message: &str) {
        let unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let elapsed_ms = self.start.elapsed().as_millis();
        let line = format!("[{unix_ms} / {elapsed_ms}ms] [{tag}] {message}\n");

        {
            let mut output = self.file.lock().unwrap_or_else(PoisonError::into_inner);
            let end = output.1.saturating_add(line.len() as u64);
            if end <= MAX_LOG_BYTES {
                output.1 = end;
                let _ = output.0.write_all(line.as_bytes());
            }
        }

        if self.mirror_stderr {
            let _ = io::stderr().write_all(line.as_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let pid = std::process::id();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("server-test-tmp")
            .join(format!("hallelujah-logger-{label}-{pid}-{nanos}"))
    }

    #[test]
    fn full_log_is_preserved_without_appending() {
        let dir = temp_dir("limit");
        let path = dir.join(SERVER_LOG_FILE);
        std::fs::create_dir_all(&dir).unwrap();
        File::create(&path).unwrap().set_len(MAX_LOG_BYTES).unwrap();
        let logger = DiagLogger::open_file(path.clone(), false).unwrap();
        logger.log("test", "skipped");
        drop(logger);
        assert_eq!(path.metadata().unwrap().len(), MAX_LOG_BYTES);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn disabled_by_default_without_flag_or_cli() {
        let dir = temp_dir("disabled");
        let _ = std::fs::remove_dir_all(&dir);
        let paths = AppPaths::resolve_from_exe_dir(&dir);

        let logger = DiagLogger::open_if_enabled(&paths, false, false).expect("open_if_enabled");
        assert!(logger.is_none());
        assert!(!paths.logs_dir.join(SERVER_LOG_FILE).exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn enabled_by_flag_file_and_appends() {
        let dir = temp_dir("flag");
        let _ = std::fs::remove_dir_all(&dir);
        let paths = AppPaths::resolve_from_exe_dir(&dir);
        std::fs::create_dir_all(&paths.data_dir).expect("create data dir");
        std::fs::write(paths.data_dir.join(DEBUG_FLAG_FILE), b"").expect("write flag");

        let logger = DiagLogger::open_if_enabled(&paths, false, false)
            .expect("open_if_enabled")
            .expect("logger enabled by flag");
        logger.log("startup", "first entry");
        drop(logger);

        let logger2 = DiagLogger::open_if_enabled(&paths, false, false)
            .expect("open_if_enabled reopen")
            .expect("logger still enabled");
        logger2.log("ipc", "second entry");
        drop(logger2);

        let content =
            std::fs::read_to_string(paths.logs_dir.join(SERVER_LOG_FILE)).expect("read log");
        let lines: Vec<&str> = content.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("[startup] first entry"));
        assert!(lines[1].contains("[ipc] second entry"));
        assert!(lines[0].contains(" / ") && lines[0].contains("ms]"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn enabled_by_cli_without_flag_file() {
        let dir = temp_dir("cli");
        let _ = std::fs::remove_dir_all(&dir);
        let paths = AppPaths::resolve_from_exe_dir(&dir);

        let logger = DiagLogger::open_if_enabled(&paths, true, false)
            .expect("open_if_enabled")
            .expect("logger enabled by cli");
        logger.log("test", "cli entry");
        assert_eq!(logger.path(), paths.logs_dir.join(SERVER_LOG_FILE));
        drop(logger);

        let content =
            std::fs::read_to_string(paths.logs_dir.join(SERVER_LOG_FILE)).expect("read log");
        assert!(content.contains("[test] cli entry"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
