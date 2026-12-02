//! Shared data types: the fingerprint shape (DESIGN section 3), the dihedral
//! transforms, and every IPC type that dupcore produces or consumes
//! (docs/IPC.md). The serde attributes make each type serialise to exactly
//! the JSON in IPC.md.

use serde::{Deserialize, Serialize};

/// Side of the detail grid.
pub const DETAIL_N: usize = 16;

/// The 16x16 grey detail grid of a fingerprint, row-major, oriented like the
/// base (DESIGN section 3).
pub type Detail = [u8; DETAIL_N * DETAIL_N];

/// The per-file fingerprint produced by the image crate (DESIGN section 3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fingerprint {
    /// BLAKE3-256 of the file bytes.
    pub content_hash: [u8; 32],
    /// `false` when no decoder could read the pixels.
    pub decodable: bool,
    /// Full-resolution width after EXIF orientation; 0 if not decodable.
    pub width: u32,
    /// Full-resolution height after EXIF orientation; 0 if not decodable.
    pub height: u32,
    /// "JPEG", "PNG", "HEIC", ...; the extension upper-cased if not decodable.
    pub format: String,
    /// dHash of the base image (== `variants[0].0`).
    pub dhash: u64,
    /// pHash of the base image (== `variants[0].1`).
    pub phash: u64,
    /// 4x4 grid, row-major, RGB per cell, oriented.
    pub colour: [u8; 48],
    /// (dHash, pHash) of T_k(base) for k = 0..7.
    pub variants: [(u64, u64); 8],
    /// 16x16 grey grid (Lanczos3 of the 32x32 base), row-major, oriented;
    /// the input of the detail check. All zero if not decodable.
    pub detail: Detail,
}

impl Fingerprint {
    /// A fingerprint for a readable file that no decoder could read.
    pub fn undecodable(content_hash: [u8; 32], format: impl Into<String>) -> Self {
        Self {
            content_hash,
            decodable: false,
            width: 0,
            height: 0,
            format: format.into(),
            dhash: 0,
            phash: 0,
            colour: [0; 48],
            variants: [(0, 0); 8],
            detail: [0; DETAIL_N * DETAIL_N],
        }
    }
}

/// One of the eight dihedral transforms of the square (DESIGN section 3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Transform {
    /// T0, identity.
    None,
    /// T1, rotate 90 degrees clockwise.
    Rot90,
    /// T2, rotate 180 degrees.
    Rot180,
    /// T3, rotate 270 degrees clockwise.
    Rot270,
    /// T4, mirror left-right.
    FlipH,
    /// T5, mirror top-bottom.
    FlipV,
    /// T6, transpose (mirror on the main diagonal).
    Transpose,
    /// T7, transverse (mirror on the anti-diagonal).
    Transverse,
}

impl Transform {
    /// All transforms in index order T0..T7.
    pub const ALL: [Transform; 8] = [
        Transform::None,
        Transform::Rot90,
        Transform::Rot180,
        Transform::Rot270,
        Transform::FlipH,
        Transform::FlipV,
        Transform::Transpose,
        Transform::Transverse,
    ];

    /// The index k of T_k (the position in `Fingerprint::variants`).
    pub fn index(self) -> usize {
        self as usize
    }

    /// T_k for k = 0..7; any other k gives `None` (identity).
    pub fn from_index(k: usize) -> Transform {
        Self::ALL.get(k).copied().unwrap_or(Transform::None)
    }

    /// The inverse transform: rot90 and rot270 swap, the others are self-inverse.
    pub fn inverse(self) -> Transform {
        match self {
            Transform::Rot90 => Transform::Rot270,
            Transform::Rot270 => Transform::Rot90,
            other => other,
        }
    }

    /// The input pixel that output pixel (x, y) takes on an n x n grid
    /// (DESIGN section 3: "output (x, y) <- input").
    pub fn source(self, x: usize, y: usize, n: usize) -> (usize, usize) {
        let m = n - 1;
        match self {
            Transform::None => (x, y),
            Transform::Rot90 => (y, m - x),
            Transform::Rot180 => (m - x, m - y),
            Transform::Rot270 => (m - y, x),
            Transform::FlipH => (m - x, y),
            Transform::FlipV => (x, m - y),
            Transform::Transpose => (y, x),
            Transform::Transverse => (m - y, m - x),
        }
    }
}

/// Auto-select rule: which copy of each group to keep.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum KeepRule {
    /// Keep the copy with the most pixels.
    #[default]
    HighestResolution,
    /// Keep the copy with the fewest pixels.
    LowestResolution,
    /// Keep the largest file.
    LargestFile,
    /// Keep the smallest file.
    SmallestFile,
    /// Keep the most recently modified file.
    Newest,
    /// Keep the least recently modified file.
    Oldest,
    /// Keep a copy inside a chosen folder.
    PreferFolder,
}

/// Group list order in the UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum GroupSort {
    /// Reclaimable bytes, largest first.
    #[default]
    Reclaimable,
    /// Member count.
    Count,
    /// Lowest match.
    Match,
    /// Path of the reference.
    Path,
}

/// UI theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum Theme {
    /// Dark theme.
    #[default]
    Dark,
    /// Light theme.
    Light,
    /// Follow the OS.
    System,
}

/// Persistent user settings (IPC `Settings`, DESIGN section 12).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    /// Scan sub-folders.
    pub recursive: bool,
    /// Similarity threshold in percent, 70..100.
    pub min_match: u32,
    /// Also match rotated/mirrored copies.
    pub match_transforms: bool,
    /// Use the fingerprint cache.
    pub use_cache: bool,
    /// The default keep rule (never `preferFolder`).
    pub keep_rule: KeepRule,
    /// Group list order.
    pub group_sort: GroupSort,
    /// Tile width in CSS px, 120..360.
    pub thumb_size: u32,
    /// UI theme.
    pub theme: Theme,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            recursive: true,
            min_match: 90,
            match_transforms: false,
            use_cache: true,
            keep_rule: KeepRule::HighestResolution,
            group_sort: GroupSort::Reclaimable,
            thumb_size: 200,
            theme: Theme::Dark,
        }
    }
}

/// The arguments of `start_scan`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanRequest {
    /// Absolute folder paths.
    pub folders: Vec<String>,
    /// Scan sub-folders.
    pub recursive: bool,
    /// Similarity threshold in percent, 70..100.
    pub min_match: u32,
    /// Also match rotated/mirrored copies.
    pub match_transforms: bool,
    /// Use the fingerprint cache.
    pub use_cache: bool,
    /// Find by image: the absolute path of the search image. Absent or
    /// `null`: find duplicates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query_image: Option<String>,
}

/// A scan phase.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    /// Walking the folders.
    Discovering,
    /// Reading files and computing fingerprints.
    Fingerprinting,
    /// Candidate search.
    Comparing,
    /// Building the groups.
    Grouping,
}

/// The `scan-progress` event payload.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanProgress {
    /// The scan this event belongs to.
    pub scan_id: u64,
    /// The current phase.
    pub phase: Phase,
    /// Items done in this phase.
    pub done: u64,
    /// Items in this phase; `None` while unknown.
    pub total: Option<u64>,
    /// Fingerprints reused from the cache so far.
    pub cached: u64,
    /// Unreadable files so far.
    pub failed: u64,
    /// Online-only files skipped.
    pub skipped: u64,
    /// Items per second in this phase (0 if unknown).
    pub rate: f64,
    /// Estimated seconds left in this phase.
    pub eta_seconds: Option<f64>,
    /// A path being worked on, for display only.
    pub current: Option<String>,
}

/// Totals of a completed scan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    /// Image files considered.
    pub scanned: u64,
    /// Fingerprints reused from the cache.
    pub cached: u64,
    /// Unreadable files.
    pub failed: u64,
    /// Online-only files skipped.
    pub skipped: u64,
    /// Number of groups.
    pub groups: u64,
    /// Files beyond the first in each group.
    pub duplicates: u64,
    /// Bytes: sum over groups of (group size - reference size).
    pub reclaimable: u64,
    /// Wall time of the scan.
    pub elapsed_ms: u64,
}

/// The status in `ScanFinished`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScanStatus {
    /// The scan ran to the end.
    Completed,
    /// The user cancelled.
    Cancelled,
    /// An internal error stopped the scan.
    Failed,
}

/// The `scan-finished` event payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanFinished {
    /// The scan this event belongs to.
    pub scan_id: u64,
    /// How the scan ended.
    pub status: ScanStatus,
    /// The error text when failed.
    pub message: Option<String>,
    /// Present when completed.
    pub summary: Option<Summary>,
}

/// One file in a scan result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    /// Unique within one scan result.
    pub id: u32,
    /// Full path, no `\\?\` prefix.
    pub path: String,
    /// File name.
    pub name: String,
    /// Containing folder.
    pub folder: String,
    /// Bytes.
    pub size: u64,
    /// Unix epoch milliseconds.
    pub modified: i64,
    /// 0 when not decodable.
    pub width: u32,
    /// 0 when not decodable.
    pub height: u32,
    /// Format name.
    pub format: String,
    /// `false`: exact-copy match only, no thumbnail.
    pub decodable: bool,
    /// What [`crate::select::present_view`] needs to compare this file with
    /// a new reference. Never serialised; `None` after deserialising.
    #[serde(skip)]
    pub search: Option<SearchData>,
}

/// The comparison data of a grouped file, kept in the result but not in the
/// IPC JSON.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchData {
    /// SHA-256 of the file bytes.
    pub content_hash: [u8; 32],
    /// The search hashes; `None` when the file is not decodable.
    pub hashes: Option<crate::similarity::Hashes>,
    /// The detail grid (all zero when the file is not decodable).
    pub detail: Detail,
}

/// One member of a group.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    /// The `FileEntry::id`.
    pub file_id: u32,
    /// True for exactly one member: the best copy, listed first.
    pub reference: bool,
    /// 0..100, one decimal, vs the reference (reference: 100).
    #[serde(rename = "match")]
    pub match_pct: f64,
    /// Byte-identical to the reference (reference: true).
    pub exact: bool,
    /// How this copy is rotated/mirrored vs the reference.
    pub transform: Transform,
}

/// A group of duplicates.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    /// Unique within one scan result.
    pub id: u32,
    /// Reference first, then match desc.
    pub members: Vec<Member>,
    /// Lowest member match.
    pub min_match: f64,
    /// Every member is byte-identical to the reference.
    pub all_exact: bool,
    /// Bytes: sum of sizes - reference size.
    pub reclaimable: u64,
}

/// A path that could not be scanned.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanError {
    /// The file or folder.
    pub path: String,
    /// What went wrong.
    pub message: String,
}

/// The result of a completed scan (`get_results`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanResult {
    /// The scan id.
    pub scan_id: u64,
    /// The folders of the request.
    pub folders: Vec<String>,
    /// The threshold used.
    pub min_match: u32,
    /// Whether transforms were matched.
    pub match_transforms: bool,
    /// Only files that are in some group.
    pub files: Vec<FileEntry>,
    /// Reclaimable desc, then id.
    pub groups: Vec<Group>,
    /// Totals.
    pub summary: Summary,
    /// At most 2,000 entries.
    pub errors: Vec<ScanError>,
    /// Total number of errors, may exceed `errors.len()`.
    pub error_count: u64,
    /// Delete batches that Undo can restore now. `run_scan` sets 0; the app
    /// fills it in when it serves `get_results`.
    pub undo_depth: u32,
    /// Find by image: the search image's path; `None` for a duplicate scan.
    #[serde(default)]
    pub query_image: Option<String>,
    /// Find by image: the file id of the search image (the reference of the
    /// one group); `None` when nothing matched.
    #[serde(default)]
    pub query_file_id: Option<u32>,
    /// Members whose match could not be recomputed against a new reference
    /// in [`crate::select::present_view`] (they keep their old values).
    /// Should stay 0; never serialised.
    #[serde(skip)]
    pub stale_matches: u32,
}

/// The `cache_info` result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheInfo {
    /// Rows in the cache.
    pub entries: u64,
    /// Size of the database files on disk.
    pub bytes: u64,
    /// The database path.
    pub path: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn same(value: &impl Serialize, expected: Value) {
        assert_eq!(serde_json::to_value(value).unwrap(), expected);
    }

    #[test]
    fn enums_serialise_as_ipc_strings() {
        let names: Vec<Value> = Transform::ALL
            .iter()
            .map(|t| serde_json::to_value(t).unwrap())
            .collect();
        assert_eq!(
            names,
            vec![
                json!("none"),
                json!("rot90"),
                json!("rot180"),
                json!("rot270"),
                json!("flipH"),
                json!("flipV"),
                json!("transpose"),
                json!("transverse")
            ]
        );
        same(&KeepRule::HighestResolution, json!("highestResolution"));
        same(&KeepRule::LowestResolution, json!("lowestResolution"));
        same(&KeepRule::LargestFile, json!("largestFile"));
        same(&KeepRule::SmallestFile, json!("smallestFile"));
        same(&KeepRule::Newest, json!("newest"));
        same(&KeepRule::Oldest, json!("oldest"));
        same(&KeepRule::PreferFolder, json!("preferFolder"));
        same(&GroupSort::Reclaimable, json!("reclaimable"));
        same(&GroupSort::Count, json!("count"));
        same(&GroupSort::Match, json!("match"));
        same(&GroupSort::Path, json!("path"));
        same(&Theme::Dark, json!("dark"));
        same(&Theme::Light, json!("light"));
        same(&Theme::System, json!("system"));
        same(&Phase::Discovering, json!("discovering"));
        same(&Phase::Fingerprinting, json!("fingerprinting"));
        same(&Phase::Comparing, json!("comparing"));
        same(&Phase::Grouping, json!("grouping"));
    }

    #[test]
    fn settings_json() {
        same(
            &Settings::default(),
            json!({"recursive": true, "minMatch": 90, "matchTransforms": false,
                   "useCache": true, "keepRule": "highestResolution",
                   "groupSort": "reclaimable", "thumbSize": 200, "theme": "dark"}),
        );
    }

    #[test]
    fn scan_request_json() {
        let v = json!({"folders": ["C:\\Photos"], "recursive": true, "minMatch": 85,
                       "matchTransforms": true, "useCache": false});
        let r: ScanRequest = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(r.min_match, 85);
        // A request without `queryImage` still parses: a duplicate scan.
        assert_eq!(r.query_image, None);
        same(&r, v);
    }

    #[test]
    fn scan_request_with_query_image_json() {
        let v = json!({"folders": ["C:\\Photos"], "recursive": false, "minMatch": 90,
                       "matchTransforms": false, "useCache": true,
                       "queryImage": "C:\\Search\\me.jpg"});
        let r: ScanRequest = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(r.query_image.as_deref(), Some("C:\\Search\\me.jpg"));
        same(&r, v);
        // An explicit null is a duplicate scan too.
        let v = json!({"folders": ["C:\\Photos"], "recursive": false, "minMatch": 90,
                       "matchTransforms": false, "useCache": true, "queryImage": null});
        let r: ScanRequest = serde_json::from_value(v).unwrap();
        assert_eq!(r.query_image, None);
    }

    #[test]
    fn scan_progress_json() {
        let p = ScanProgress {
            scan_id: 3,
            phase: Phase::Discovering,
            done: 10,
            total: None,
            cached: 0,
            failed: 1,
            skipped: 2,
            rate: 0.0,
            eta_seconds: None,
            current: Some("C:\\a.jpg".into()),
        };
        same(
            &p,
            json!({"scanId": 3, "phase": "discovering", "done": 10, "total": null,
                   "cached": 0, "failed": 1, "skipped": 2, "rate": 0.0,
                   "etaSeconds": null, "current": "C:\\a.jpg"}),
        );
    }

    #[test]
    fn summary_and_finished_json() {
        let s = Summary {
            scanned: 5,
            cached: 1,
            failed: 0,
            skipped: 0,
            groups: 1,
            duplicates: 1,
            reclaimable: 100,
            elapsed_ms: 42,
        };
        let sj = json!({"scanned": 5, "cached": 1, "failed": 0, "skipped": 0, "groups": 1,
                        "duplicates": 1, "reclaimable": 100, "elapsedMs": 42});
        same(&s, sj.clone());
        same(
            &ScanFinished {
                scan_id: 1,
                status: ScanStatus::Completed,
                message: None,
                summary: Some(s),
            },
            json!({"scanId": 1, "status": "completed", "message": null, "summary": sj}),
        );
        same(
            &ScanFinished {
                scan_id: 2,
                status: ScanStatus::Failed,
                message: Some("boom".into()),
                summary: None,
            },
            json!({"scanId": 2, "status": "failed", "message": "boom", "summary": null}),
        );
        same(&ScanStatus::Cancelled, json!("cancelled"));
    }

    #[test]
    fn result_json() {
        let r = ScanResult {
            scan_id: 7,
            folders: vec!["C:\\P".into()],
            min_match: 90,
            match_transforms: false,
            files: vec![FileEntry {
                id: 1,
                path: "C:\\P\\a.jpg".into(),
                name: "a.jpg".into(),
                folder: "C:\\P".into(),
                size: 10,
                modified: 1_700_000_000_000,
                width: 4,
                height: 3,
                format: "JPEG".into(),
                decodable: true,
                search: None,
            }],
            groups: vec![Group {
                id: 1,
                members: vec![Member {
                    file_id: 1,
                    reference: true,
                    match_pct: 100.0,
                    exact: true,
                    transform: Transform::None,
                }],
                min_match: 100.0,
                all_exact: true,
                reclaimable: 0,
            }],
            summary: Summary::default(),
            errors: vec![ScanError {
                path: "C:\\x".into(),
                message: "denied".into(),
            }],
            error_count: 1,
            undo_depth: 2,
            query_image: Some("C:\\Q\\me.jpg".into()),
            query_file_id: Some(1),
            stale_matches: 0,
        };
        same(
            &r,
            json!({
                "scanId": 7, "folders": ["C:\\P"], "minMatch": 90, "matchTransforms": false,
                "files": [{"id": 1, "path": "C:\\P\\a.jpg", "name": "a.jpg", "folder": "C:\\P",
                           "size": 10, "modified": 1_700_000_000_000_i64, "width": 4, "height": 3,
                           "format": "JPEG", "decodable": true}],
                "groups": [{"id": 1, "members": [{"fileId": 1, "reference": true, "match": 100.0,
                            "exact": true, "transform": "none"}],
                            "minMatch": 100.0, "allExact": true, "reclaimable": 0}],
                "summary": {"scanned": 0, "cached": 0, "failed": 0, "skipped": 0, "groups": 0,
                            "duplicates": 0, "reclaimable": 0, "elapsedMs": 0},
                "errors": [{"path": "C:\\x", "message": "denied"}],
                "errorCount": 1,
                "undoDepth": 2,
                "queryImage": "C:\\Q\\me.jpg",
                "queryFileId": 1
            }),
        );
        // A duplicate scan serialises both as null.
        let dup = ScanResult {
            query_image: None,
            query_file_id: None,
            ..r.clone()
        };
        let j = serde_json::to_value(&dup).unwrap();
        assert_eq!(j["queryImage"], Value::Null);
        assert_eq!(j["queryFileId"], Value::Null);
        same(
            &CacheInfo {
                entries: 2,
                bytes: 4096,
                path: "C:\\c.sqlite3".into(),
            },
            json!({"entries": 2, "bytes": 4096, "path": "C:\\c.sqlite3"}),
        );
    }

    #[test]
    fn transform_inverse_round_trips_on_a_grid() {
        let n = 5;
        for t in Transform::ALL {
            let inv = t.inverse();
            for y in 0..n {
                for x in 0..n {
                    // Applying t then its inverse maps every pixel to itself.
                    let (sx, sy) = inv.source(x, y, n);
                    let (ox, oy) = t.source(sx, sy, n);
                    assert_eq!((ox, oy), (x, y), "{t:?}");
                }
            }
            assert_eq!(Transform::from_index(t.index()), t);
        }
    }
}
