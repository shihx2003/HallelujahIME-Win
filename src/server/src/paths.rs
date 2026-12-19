//! Portable directory resolution derived from `std::env::current_exe()`.
//!
//! Never depends on the current working directory or hardcoded `C:\Users` paths.

use std::io;
use std::path::{Path, PathBuf};

use hallelujah_engine::{DICTIONARY_FILE, SUBSTITUTIONS_FILE};

/// File name for optional portable server settings.
pub const SETTINGS_FILE: &str = "settings.toml";

/// Portable runtime paths resolved relative to the `HallelujahIME.exe` location.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    pub exe_dir: PathBuf,
    pub assets_dir: PathBuf,
    pub data_dir: PathBuf,
    pub logs_dir: PathBuf,
    pub substitutions_db: PathBuf,
    pub settings_file: PathBuf,
}

impl AppPaths {
    /// Resolves paths relative to the running executable.
    pub fn resolve() -> io::Result<Self> {
        let exe_path = std::env::current_exe()?;
        let exe_dir = exe_path.parent().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "executable path has no parent directory",
            )
        })?;
        Ok(Self::resolve_from_exe_dir(exe_dir))
    }

    /// Resolves portable paths starting from an explicit executable directory.
    ///
    /// Looks for `assets/` containing the dictionary database next to the exe
    /// first, then falls back to ancestor directories when running from
    /// `dist/`, `target/release/`, or `target/debug/deps/`.
    pub fn resolve_from_exe_dir(exe_dir: &Path) -> Self {
        let assets_dir = find_assets_dir(exe_dir).unwrap_or_else(|| exe_dir.join("assets"));
        let data_dir = exe_dir.join("data");
        let logs_dir = data_dir.join("logs");
        let substitutions_db = data_dir.join(SUBSTITUTIONS_FILE);
        let settings_file = data_dir.join(SETTINGS_FILE);

        Self {
            exe_dir: exe_dir.to_path_buf(),
            assets_dir,
            data_dir,
            logs_dir,
            substitutions_db,
            settings_file,
        }
    }

    /// Creates portable `data/` and `data/logs/` directories if missing.
    pub fn ensure_data_dirs(&self) -> io::Result<()> {
        std::fs::create_dir_all(&self.data_dir)?;
        std::fs::create_dir_all(&self.logs_dir)?;
        Ok(())
    }

    /// Finds a helper script under `scripts/<script_name>` relative to the exe.
    pub fn script_path(&self, script_name: &str) -> Option<PathBuf> {
        let mut dir = Some(self.exe_dir.as_path());
        for _ in 0..4 {
            let current = dir?;
            let candidate = current.join("scripts").join(script_name);
            if candidate.is_file() {
                return Some(candidate);
            }
            dir = current.parent();
        }
        None
    }
}

fn find_assets_dir(start_dir: &Path) -> Option<PathBuf> {
    let mut dir = Some(start_dir);
    for _ in 0..5 {
        let current = dir?;
        let candidate = current.join("assets");
        if candidate.join(DICTIONARY_FILE).is_file() {
            return Some(candidate);
        }
        dir = current.parent();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_portable_layout_next_to_exe() {
        let tmp =
            std::env::temp_dir().join(format!("hallelujah-paths-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let assets = tmp.join("assets");
        std::fs::create_dir_all(&assets).expect("create assets");
        std::fs::write(assets.join(DICTIONARY_FILE), b"").expect("create fake dict");

        let paths = AppPaths::resolve_from_exe_dir(&tmp);
        assert_eq!(paths.exe_dir, tmp);
        assert_eq!(paths.assets_dir, assets);
        assert_eq!(paths.data_dir, tmp.join("data"));
        assert_eq!(paths.logs_dir, tmp.join("data").join("logs"));
        assert_eq!(
            paths.substitutions_db,
            tmp.join("data").join(SUBSTITUTIONS_FILE)
        );
        assert_eq!(paths.settings_file, tmp.join("data").join(SETTINGS_FILE));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn falls_back_to_parent_assets_when_running_from_dist() {
        let tmp =
            std::env::temp_dir().join(format!("hallelujah-paths-fallback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let assets = tmp.join("assets");
        let dist = tmp.join("dist");
        std::fs::create_dir_all(&assets).expect("create assets");
        std::fs::create_dir_all(&dist).expect("create dist");
        std::fs::write(assets.join(DICTIONARY_FILE), b"").expect("create fake dict");

        let paths = AppPaths::resolve_from_exe_dir(&dist);
        assert_eq!(paths.assets_dir, assets);
        assert_eq!(paths.data_dir, dist.join("data"));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
