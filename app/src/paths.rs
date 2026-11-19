//! Where the app keeps its files (DESIGN 9 and 12):
//! `%LOCALAPPDATA%\DuplicateImageFinderV2\`.

use std::path::{Path, PathBuf};

use dupcore::settings::APP_DIR;

/// The app's files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    /// `settings.json`.
    pub settings: PathBuf,
    /// `fingerprints.sqlite3`.
    pub cache: PathBuf,
    /// `crash.log`, written by the panic hook.
    pub crash_log: PathBuf,
}

impl AppPaths {
    /// The files inside `dir`.
    pub fn in_dir(dir: &Path) -> AppPaths {
        AppPaths {
            settings: dir.join("settings.json"),
            cache: dir.join("fingerprints.sqlite3"),
            crash_log: dir.join("crash.log"),
        }
    }

    /// The local app-data folder (`SHGetKnownFolderPath(FOLDERID_LocalAppData)`
    /// through `dirs`), then `%LOCALAPPDATA%`, then the temp folder, joined
    /// with [`APP_DIR`].
    pub fn resolve() -> AppPaths {
        let base = dirs::data_local_dir()
            .or_else(|| std::env::var_os("LOCALAPPDATA").map(PathBuf::from))
            .unwrap_or_else(std::env::temp_dir);
        AppPaths::in_dir(&base.join(APP_DIR))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names() {
        let p = AppPaths::in_dir(Path::new(r"C:\x\DuplicateImageFinderV2"));
        assert_eq!(
            p.settings,
            Path::new(r"C:\x\DuplicateImageFinderV2\settings.json")
        );
        assert_eq!(
            p.cache,
            Path::new(r"C:\x\DuplicateImageFinderV2\fingerprints.sqlite3")
        );
        assert_eq!(
            p.crash_log,
            Path::new(r"C:\x\DuplicateImageFinderV2\crash.log")
        );
        assert!(
            AppPaths::resolve()
                .settings
                .ends_with(r"DuplicateImageFinderV2\settings.json")
        );
    }
}
