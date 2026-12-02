//! Where the app keeps its files (DESIGN 9 and 12):
//! `%LOCALAPPDATA%\DuplicateImageFinder\`, and the one-time move of older
//! data folders into it at start-up (DESIGN 12, "Data folder").

use std::fs;
use std::path::{Path, PathBuf};

use dupcore::settings::APP_DIR;

/// The marker file that says the data folder belongs to this app. The
/// earlier Python version (retired) used a folder of the same name with
/// files of the same names in another format, and never wrote this file.
pub const MARKER: &str = "app-data.json";
/// The marker's content.
pub const MARKER_JSON: &str = "{\"app\": \"DuplicateImageFinder\", \"format\": 1}\n";
/// The data folder name of releases up to 2.4.0, under `%LOCALAPPDATA%`.
pub const OLD_APP_DIR: &str = "DuplicateImageFinderV2";
/// Suffix of the folder that foreign data in [`APP_DIR`] is moved to.
pub const BACKUP_SUFFIX: &str = ".python-backup";
/// The Tauri identifier (`app\tauri.conf.json`). Tauri keeps the WebView2
/// profile in `%LOCALAPPDATA%\<identifier>` and the window-state plugin's
/// `.window-state.json` in `%APPDATA%\<identifier>`.
pub const IDENTIFIER: &str = "local.duplicateimagefinder";
/// The Tauri identifier of releases up to 2.4.0.
pub const OLD_IDENTIFIER: &str = "local.duplicateimagefinder.v2";

/// The highest `-N` tried for a backup folder name.
const MAX_BACKUP_INDEX: u32 = 999;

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

    /// The files inside [`APP_DIR`] under [`local_base`]. Touches nothing.
    pub fn resolve() -> AppPaths {
        AppPaths::in_dir(&local_base().join(APP_DIR))
    }

    /// Start-up: moves older data folders into place ([`prepare_data_dir`],
    /// [`migrate_window_state`]) and returns the files in the data folder
    /// to use. Best effort: a failure never stops the app.
    pub fn prepare() -> AppPaths {
        let dir = prepare_data_dir(&local_base());
        if let Some(roaming) = dirs::config_dir() {
            migrate_window_state(&roaming);
        }
        AppPaths::in_dir(&dir)
    }
}

/// The local app-data folder (`SHGetKnownFolderPath(FOLDERID_LocalAppData)`
/// through `dirs`), then `%LOCALAPPDATA%`, then the temp folder.
pub fn local_base() -> PathBuf {
    dirs::data_local_dir()
        .or_else(|| std::env::var_os("LOCALAPPDATA").map(PathBuf::from))
        .unwrap_or_else(std::env::temp_dir)
}

/// One step of the data-folder start-up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataAction {
    /// Rename the folder `from` to `to`.
    Rename {
        /// The folder to rename.
        from: PathBuf,
        /// Its new path (which does not exist).
        to: PathBuf,
    },
    /// Create the folder if it is missing and write [`MARKER`] into it.
    WriteMarker {
        /// The data folder.
        dir: PathBuf,
    },
}

/// The steps that bring `<base>\DuplicateImageFinder` into shape, given
/// which paths exist (pure, for the tests):
///
/// 1. `<base>\DuplicateImageFinder` without [`MARKER`] holds foreign
///    (Python) data: rename it to `DuplicateImageFinder.python-backup`, or
///    `…-2`, `…-3`, … when that exists. Nothing is deleted. When no backup
///    name up to `-999` is free, the plan is empty and the folder is left
///    alone.
/// 2. `<base>\DuplicateImageFinderV2` exists and `<base>\DuplicateImageFinder`
///    does not (now): rename the old folder to the new name.
/// 3. Write the marker unless the folder already has it.
pub fn plan_data_dir(base: &Path, exists: &dyn Fn(&Path) -> bool) -> Vec<DataAction> {
    let new = base.join(APP_DIR);
    let old = base.join(OLD_APP_DIR);
    let mut actions = Vec::new();
    let mut new_exists = exists(&new);
    if new_exists && !exists(&new.join(MARKER)) {
        let Some(to) = free_backup(base, exists) else {
            return actions;
        };
        actions.push(DataAction::Rename {
            from: new.clone(),
            to,
        });
        new_exists = false;
    }
    if !new_exists {
        if exists(&old) {
            actions.push(DataAction::Rename {
                from: old,
                to: new.clone(),
            });
        }
        actions.push(DataAction::WriteMarker { dir: new });
    }
    actions
}

/// The first backup folder name under `base` that does not exist.
fn free_backup(base: &Path, exists: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
    let first = base.join(format!("{APP_DIR}{BACKUP_SUFFIX}"));
    if !exists(&first) {
        return Some(first);
    }
    (2..=MAX_BACKUP_INDEX)
        .map(|n| base.join(format!("{APP_DIR}{BACKUP_SUFFIX}-{n}")))
        .find(|p| !exists(p))
}

/// Runs [`plan_data_dir`] on the disk under `base` and returns the data
/// folder to use. Best effort, never deletes anything:
///
/// - When the foreign data cannot be moved aside (step 1 fails, or no
///   backup name is free), it stays untouched and this start uses
///   `<base>\DuplicateImageFinderV2` instead (the folder of releases up to
///   2.4.0, holding this app's own data if there is any); the next start
///   tries again.
/// - When the move of the old folder (step 2) fails, the app starts with a
///   fresh folder.
pub fn prepare_data_dir(base: &Path) -> PathBuf {
    let new = base.join(APP_DIR);
    let fallback = base.join(OLD_APP_DIR);
    let plan = plan_data_dir(base, &|p: &Path| p.exists());
    if plan.is_empty() && !new.join(MARKER).exists() {
        return fallback;
    }
    for action in plan {
        match action {
            DataAction::Rename { from, to } => {
                if fs::rename(&from, &to).is_err() && from == new {
                    return fallback;
                }
            }
            DataAction::WriteMarker { dir } => {
                let marker = dir.join(MARKER);
                if fs::create_dir_all(&dir).is_ok() && !marker.exists() {
                    let _ = fs::write(&marker, MARKER_JSON);
                }
            }
        }
    }
    new
}

/// The window-state step, given which paths exist (pure, for the tests):
/// rename `<roaming>\<OLD_IDENTIFIER>` (it holds `.window-state.json`) to
/// `<roaming>\<IDENTIFIER>` when the old folder exists and the new one does
/// not. The WebView2 profile under `%LOCALAPPDATA%\<OLD_IDENTIFIER>` is not
/// moved: the WebView recreates it, and the UI keeps nothing in it.
pub fn plan_window_state(roaming: &Path, exists: &dyn Fn(&Path) -> bool) -> Option<DataAction> {
    let old = roaming.join(OLD_IDENTIFIER);
    let new = roaming.join(IDENTIFIER);
    (exists(&old) && !exists(&new)).then_some(DataAction::Rename { from: old, to: new })
}

/// Runs [`plan_window_state`] on the disk under `roaming` (`%APPDATA%`).
/// Best effort: a failure only loses the saved window size and position.
pub fn migrate_window_state(roaming: &Path) {
    if let Some(DataAction::Rename { from, to }) =
        plan_window_state(roaming, &|p: &Path| p.exists())
    {
        let _ = fs::rename(from, to);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn file_names() {
        let p = AppPaths::in_dir(Path::new(r"C:\x\DuplicateImageFinder"));
        assert_eq!(
            p.settings,
            Path::new(r"C:\x\DuplicateImageFinder\settings.json")
        );
        assert_eq!(
            p.cache,
            Path::new(r"C:\x\DuplicateImageFinder\fingerprints.sqlite3")
        );
        assert_eq!(
            p.crash_log,
            Path::new(r"C:\x\DuplicateImageFinder\crash.log")
        );
        assert!(
            AppPaths::resolve()
                .settings
                .ends_with(r"DuplicateImageFinder\settings.json")
        );
    }

    #[test]
    fn identifier_matches_tauri_conf() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(conf["identifier"], IDENTIFIER);
        assert_ne!(IDENTIFIER, OLD_IDENTIFIER);
    }

    #[test]
    fn marker_is_the_agreed_json() {
        let v: serde_json::Value = serde_json::from_str(MARKER_JSON).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"app": "DuplicateImageFinder", "format": 1})
        );
    }

    /// A pure `exists` over a set of relative paths under `base`.
    fn plan_with(existing: &[&str]) -> Vec<DataAction> {
        let base = Path::new(r"C:\base");
        let set: HashSet<PathBuf> = existing.iter().map(|p| base.join(p)).collect();
        plan_data_dir(base, &|p: &Path| set.contains(p))
    }

    fn rename(from: &str, to: &str) -> DataAction {
        DataAction::Rename {
            from: Path::new(r"C:\base").join(from),
            to: Path::new(r"C:\base").join(to),
        }
    }

    fn marker() -> DataAction {
        DataAction::WriteMarker {
            dir: Path::new(r"C:\base\DuplicateImageFinder").to_path_buf(),
        }
    }

    #[test]
    fn plan_fresh_install_writes_the_marker_only() {
        assert_eq!(plan_with(&[]), vec![marker()]);
    }

    #[test]
    fn plan_own_folder_with_marker_does_nothing() {
        let own = [
            r"DuplicateImageFinder",
            r"DuplicateImageFinder\app-data.json",
        ];
        assert_eq!(plan_with(&own), vec![]);
        // An old folder that is left over (step 2 failed once) stays alone.
        let both = [own[0], own[1], "DuplicateImageFinderV2"];
        assert_eq!(plan_with(&both), vec![]);
    }

    #[test]
    fn plan_moves_the_old_folder() {
        assert_eq!(
            plan_with(&["DuplicateImageFinderV2"]),
            vec![
                rename("DuplicateImageFinderV2", "DuplicateImageFinder"),
                marker()
            ]
        );
    }

    #[test]
    fn plan_backs_up_foreign_data() {
        assert_eq!(
            plan_with(&["DuplicateImageFinder"]),
            vec![
                rename("DuplicateImageFinder", "DuplicateImageFinder.python-backup"),
                marker()
            ]
        );
    }

    #[test]
    fn plan_backs_up_foreign_data_then_moves_the_old_folder() {
        assert_eq!(
            plan_with(&["DuplicateImageFinder", "DuplicateImageFinderV2"]),
            vec![
                rename("DuplicateImageFinder", "DuplicateImageFinder.python-backup"),
                rename("DuplicateImageFinderV2", "DuplicateImageFinder"),
                marker()
            ]
        );
    }

    #[test]
    fn plan_picks_the_next_free_backup_name() {
        assert_eq!(
            plan_with(&[
                "DuplicateImageFinder",
                "DuplicateImageFinder.python-backup",
                "DuplicateImageFinder.python-backup-2",
            ]),
            vec![
                rename(
                    "DuplicateImageFinder",
                    "DuplicateImageFinder.python-backup-3"
                ),
                marker()
            ]
        );
    }

    #[test]
    fn plan_without_a_free_backup_name_leaves_everything() {
        let base = Path::new(r"C:\base");
        let marker_path = base.join(APP_DIR).join(MARKER);
        let plan = plan_data_dir(base, &|p: &Path| p != marker_path.as_path());
        assert_eq!(plan, vec![]);
    }

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).unwrap()
    }

    #[test]
    fn prepare_on_disk_backs_up_python_data_and_moves_the_old_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path();
        write(&base.join(r"DuplicateImageFinder\settings.json"), "python");
        write(
            &base.join(r"DuplicateImageFinder.python-backup\x.txt"),
            "older",
        );
        write(&base.join(r"DuplicateImageFinderV2\settings.json"), "rust");

        let dir = prepare_data_dir(base);

        assert_eq!(dir, base.join("DuplicateImageFinder"));
        assert_eq!(read(&dir.join("settings.json")), "rust");
        assert_eq!(read(&dir.join(MARKER)), MARKER_JSON);
        assert!(!base.join("DuplicateImageFinderV2").exists());
        assert_eq!(
            read(&base.join(r"DuplicateImageFinder.python-backup-2\settings.json")),
            "python"
        );
        assert_eq!(
            read(&base.join(r"DuplicateImageFinder.python-backup\x.txt")),
            "older"
        );

        // A second start changes nothing.
        let before = listing(base);
        assert_eq!(prepare_data_dir(base), dir);
        assert_eq!(listing(base), before);
    }

    #[test]
    fn prepare_on_disk_fresh_install_creates_the_folder_and_marker() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = prepare_data_dir(tmp.path());
        assert_eq!(read(&dir.join(MARKER)), MARKER_JSON);
        assert_eq!(
            listing(tmp.path()),
            vec![
                "DuplicateImageFinder".to_string(),
                r"DuplicateImageFinder\app-data.json".to_string(),
            ]
        );
    }

    #[test]
    fn prepare_on_disk_keeps_own_data() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path();
        write(&base.join(r"DuplicateImageFinder\app-data.json"), "custom");
        write(&base.join(r"DuplicateImageFinder\settings.json"), "mine");
        write(
            &base.join(r"DuplicateImageFinderV2\settings.json"),
            "left over",
        );
        let before = listing(base);
        prepare_data_dir(base);
        assert_eq!(listing(base), before);
        assert_eq!(
            read(&base.join(r"DuplicateImageFinder\app-data.json")),
            "custom"
        );
    }

    #[test]
    fn prepare_on_disk_a_failed_backup_leaves_the_foreign_data_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path();
        write(&base.join(r"DuplicateImageFinder\settings.json"), "python");
        write(&base.join(r"DuplicateImageFinderV2\settings.json"), "rust");
        // A file held open without sharing makes the folder rename fail.
        let held = base.join(r"DuplicateImageFinder\settings.json");
        let handle = open_exclusive(&held);
        let before = listing(base);
        let dir = prepare_data_dir(base);
        drop(handle);
        assert!(
            !base.join("DuplicateImageFinder.python-backup").exists(),
            "the rename was expected to fail"
        );
        // Nothing moved, no marker in the foreign folder, and this start
        // uses the old folder of this app.
        assert_eq!(listing(base), before);
        assert_eq!(dir, base.join("DuplicateImageFinderV2"));
        assert_eq!(read(&held), "python");

        // The next start, with the file closed, completes the move.
        assert_eq!(prepare_data_dir(base), base.join("DuplicateImageFinder"));
        assert_eq!(
            read(&base.join(r"DuplicateImageFinder\settings.json")),
            "rust"
        );
        assert_eq!(
            read(&base.join(r"DuplicateImageFinder.python-backup\settings.json")),
            "python"
        );
    }

    #[test]
    fn prepare_on_disk_without_a_free_backup_name_uses_the_old_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path();
        write(&base.join(r"DuplicateImageFinder\settings.json"), "python");
        fs::create_dir(base.join("DuplicateImageFinder.python-backup")).unwrap();
        for n in 2..=MAX_BACKUP_INDEX {
            fs::create_dir(base.join(format!("DuplicateImageFinder.python-backup-{n}"))).unwrap();
        }
        let dir = prepare_data_dir(base);
        assert_eq!(dir, base.join("DuplicateImageFinderV2"));
        assert!(!base.join(r"DuplicateImageFinder").join(MARKER).exists());
        assert_eq!(
            read(&base.join(r"DuplicateImageFinder\settings.json")),
            "python"
        );
    }

    /// Opens a file with no sharing, so its folder cannot be renamed.
    fn open_exclusive(path: &Path) -> fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(path)
            .unwrap()
    }

    #[test]
    fn window_state_plan() {
        let roaming = Path::new(r"C:\roaming");
        let old = roaming.join(OLD_IDENTIFIER);
        let new = roaming.join(IDENTIFIER);
        let only_old = |p: &Path| p == old.as_path();
        assert_eq!(
            plan_window_state(roaming, &only_old),
            Some(DataAction::Rename {
                from: old.clone(),
                to: new.clone()
            })
        );
        let both = |p: &Path| p == old.as_path() || p == new.as_path();
        assert_eq!(plan_window_state(roaming, &both), None);
        assert_eq!(plan_window_state(roaming, &|_: &Path| false), None);
    }

    #[test]
    fn window_state_on_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let roaming = tmp.path();
        write(
            &roaming.join(OLD_IDENTIFIER).join(".window-state.json"),
            "{}",
        );
        migrate_window_state(roaming);
        assert_eq!(
            read(&roaming.join(IDENTIFIER).join(".window-state.json")),
            "{}"
        );
        assert!(!roaming.join(OLD_IDENTIFIER).exists());
    }

    /// Every path under `base`, relative, sorted.
    fn listing(base: &Path) -> Vec<String> {
        fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) {
            for e in fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                out.push(p.strip_prefix(base).unwrap().display().to_string());
                if p.is_dir() {
                    walk(base, &p, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(base, base, &mut out);
        out.sort();
        out
    }
}
