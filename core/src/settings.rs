//! Settings (DESIGN section 12): tolerant field-by-field load, sanitise,
//! atomic save. Every function takes the path, so tests never touch the
//! real `%LOCALAPPDATA%`.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::model::{GroupSort, KeepRule, Settings, Theme};

/// The app's data folder name under `%LOCALAPPDATA%`.
pub const APP_DIR: &str = "DuplicateImageFinderV2";
/// Allowed `thumbSize` range.
pub const THUMB_MIN: u32 = 120;
/// Allowed `thumbSize` range.
pub const THUMB_MAX: u32 = 360;

/// `%LOCALAPPDATA%\DuplicateImageFinderV2`, or `None` when the variable is
/// not set.
pub fn data_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join(APP_DIR))
}

/// The default settings file path.
pub fn default_settings_path() -> Option<PathBuf> {
    data_dir().map(|d| d.join("settings.json"))
}

/// The default cache database path.
pub fn default_cache_path() -> Option<PathBuf> {
    data_dir().map(|d| d.join("fingerprints.sqlite3"))
}

fn int_in(v: Option<&Value>, lo: u32, hi: u32) -> Option<u32> {
    let n = v?.as_u64()?;
    let n = u32::try_from(n).ok()?;
    (lo..=hi).contains(&n).then_some(n)
}

fn enum_of<T: serde::de::DeserializeOwned>(v: Option<&Value>) -> Option<T> {
    let s = v?.as_str()?;
    serde_json::from_value(Value::String(s.to_string())).ok()
}

impl Settings {
    /// Parses a JSON value field by field. A missing, wrong-typed or
    /// out-of-range field keeps its default; unknown fields are ignored.
    pub fn from_value(v: &Value) -> Settings {
        let d = Settings::default();
        let Some(o) = v.as_object() else {
            return d;
        };
        let b = |k: &str, def: bool| o.get(k).and_then(Value::as_bool).unwrap_or(def);
        let keep_rule = match enum_of::<KeepRule>(o.get("keepRule")) {
            Some(KeepRule::PreferFolder) | None => d.keep_rule,
            Some(r) => r,
        };
        Settings {
            recursive: b("recursive", d.recursive),
            min_match: int_in(o.get("minMatch"), 70, 100).unwrap_or(d.min_match),
            match_transforms: b("matchTransforms", d.match_transforms),
            use_cache: b("useCache", d.use_cache),
            keep_rule,
            group_sort: enum_of::<GroupSort>(o.get("groupSort")).unwrap_or(d.group_sort),
            thumb_size: int_in(o.get("thumbSize"), THUMB_MIN, THUMB_MAX).unwrap_or(d.thumb_size),
            theme: enum_of::<Theme>(o.get("theme")).unwrap_or(d.theme),
        }
    }

    /// Replaces out-of-range values with their defaults (`preferFolder` is
    /// never stored and falls back to the default rule).
    pub fn sanitised(&self) -> Settings {
        let d = Settings::default();
        Settings {
            min_match: if (70..=100).contains(&self.min_match) {
                self.min_match
            } else {
                d.min_match
            },
            thumb_size: if (THUMB_MIN..=THUMB_MAX).contains(&self.thumb_size) {
                self.thumb_size
            } else {
                d.thumb_size
            },
            keep_rule: if self.keep_rule == KeepRule::PreferFolder {
                d.keep_rule
            } else {
                self.keep_rule
            },
            ..self.clone()
        }
    }

    /// Loads the file; any failure (missing, unreadable, not JSON) gives the
    /// defaults.
    pub fn load(path: &Path) -> Settings {
        let Ok(bytes) = fs::read(path) else {
            return Settings::default();
        };
        match serde_json::from_slice::<Value>(&bytes) {
            Ok(v) => Settings::from_value(&v),
            Err(_) => Settings::default(),
        }
    }

    /// Saves the sanitised settings atomically: written to
    /// `settings.json.tmp`, flushed, then renamed over the original.
    /// Returns what was stored.
    pub fn save(&self, path: &Path) -> io::Result<Settings> {
        let clean = self.sanitised();
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let json = serde_json::to_vec_pretty(&clean).map_err(io::Error::other)?;
        let mut tmp_name = path.as_os_str().to_owned();
        tmp_name.push(".tmp");
        let tmp = PathBuf::from(tmp_name);
        {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(&json)?;
            f.sync_all()?;
        }
        if let Err(e) = fs::rename(&tmp, path) {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        Ok(clean)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn defaults_and_missing_file() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(
            Settings::load(&d.path().join("nope.json")),
            Settings::default()
        );
        let broken = d.path().join("broken.json");
        fs::write(&broken, "{not json at all").unwrap();
        assert_eq!(Settings::load(&broken), Settings::default());
        assert_eq!(Settings::from_value(&json!([1, 2])), Settings::default());
    }

    #[test]
    fn round_trip_and_atomic_write() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("sub").join("settings.json");
        let s = Settings {
            recursive: false,
            min_match: 83,
            match_transforms: true,
            use_cache: false,
            keep_rule: KeepRule::Oldest,
            group_sort: GroupSort::Path,
            thumb_size: 300,
            theme: Theme::System,
        };
        assert_eq!(s.save(&path).unwrap(), s);
        assert_eq!(Settings::load(&path), s);
        assert!(!d.path().join("sub").join("settings.json.tmp").exists());
        // Overwrite in place.
        let s2 = Settings {
            theme: Theme::Light,
            ..s.clone()
        };
        s2.save(&path).unwrap();
        assert_eq!(Settings::load(&path), s2);
        // A save that cannot happen leaves the old file intact.
        let blocker = d.path().join("file");
        fs::write(&blocker, "x").unwrap();
        assert!(s.save(&blocker.join("settings.json")).is_err());
    }

    #[test]
    fn each_wrong_field_falls_back_alone() {
        let good = json!({"recursive": false, "minMatch": 80, "matchTransforms": true,
            "useCache": false, "keepRule": "newest", "groupSort": "count",
            "thumbSize": 150, "theme": "light"});
        let full = Settings::from_value(&good);
        assert_eq!(full.min_match, 80);
        assert_eq!(full.theme, Theme::Light);
        let wrong: [(&str, Value); 8] = [
            ("recursive", json!("yes")),
            ("minMatch", json!("ninety")),
            ("matchTransforms", json!(1)),
            ("useCache", json!(null)),
            ("keepRule", json!("biggest")),
            ("groupSort", json!(3)),
            ("thumbSize", json!(150.5)),
            ("theme", json!("purple")),
        ];
        let d = Settings::default();
        for (key, bad) in wrong {
            let mut v = good.clone();
            v[key] = bad;
            let got = Settings::from_value(&v);
            let mut expected = full.clone();
            match key {
                "recursive" => expected.recursive = d.recursive,
                "minMatch" => expected.min_match = d.min_match,
                "matchTransforms" => expected.match_transforms = d.match_transforms,
                "useCache" => expected.use_cache = d.use_cache,
                "keepRule" => expected.keep_rule = d.keep_rule,
                "groupSort" => expected.group_sort = d.group_sort,
                "thumbSize" => expected.thumb_size = d.thumb_size,
                _ => expected.theme = d.theme,
            }
            assert_eq!(got, expected, "{key}");
        }
        // Unknown keys (and the old folder list) are ignored.
        let v = json!({"folders": ["C:\\Photos"], "minMatch": 88, "x": 5});
        assert_eq!(Settings::from_value(&v).min_match, 88);
    }

    #[test]
    fn out_of_range_values() {
        for (k, v) in [
            ("minMatch", 69),
            ("minMatch", 101),
            ("minMatch", -3),
            ("thumbSize", 119),
            ("thumbSize", 361),
            ("thumbSize", 5000),
        ] {
            let mut m = serde_json::Map::new();
            m.insert(k.to_string(), json!(v));
            let s = Settings::from_value(&Value::Object(m));
            assert_eq!(s, Settings::default(), "{k} = {v}");
        }
        let s = Settings::from_value(&json!({"minMatch": 70, "thumbSize": 360}));
        assert_eq!((s.min_match, s.thumb_size), (70, 360));
        // preferFolder is never stored.
        assert_eq!(
            Settings::from_value(&json!({"keepRule": "preferFolder"})).keep_rule,
            KeepRule::HighestResolution
        );
        let bad = Settings {
            min_match: 5,
            thumb_size: 9999,
            keep_rule: KeepRule::PreferFolder,
            ..Settings::default()
        };
        assert_eq!(bad.sanitised(), Settings::default());
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("s.json");
        assert_eq!(bad.save(&p).unwrap(), Settings::default());
        let text = fs::read_to_string(&p).unwrap();
        assert!(!text.contains("preferFolder"));
        assert!(!text.contains("folders"));
    }
}
