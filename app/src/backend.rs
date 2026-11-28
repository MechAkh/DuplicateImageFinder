//! The app state and the IPC commands (docs/IPC.md), without Tauri types.
//!
//! Locking: one `Mutex<State>` for the scan, the result, the deleted set
//! and the undo stack, and one `Mutex<Settings>`. Neither is held across a
//! scan, a recycle, a restore or a thumbnail render: each command takes
//! what it needs under the lock, works without it, and stores its result
//! under the lock again.

use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{SystemTime, UNIX_EPOCH};

use dupcore::{
    Cache, CacheInfo, Fingerprinter, KeepRule, ScanFinished, ScanOptions, ScanOutcome,
    ScanProgress, ScanRequest, ScanResult, ScanStatus, Settings,
};
use dupimg::{ThumbCache, ThumbError, Thumbnail};
use dupshell::{RecycleOutcome, RecycledItem, RestoreOutcome};
use serde::Serialize;

use crate::fingerprint::ImageFingerprinter;
use crate::paths::AppPaths;
use crate::thumbproto;

/// Where scan events go (`scan-progress`, `scan-finished`).
pub trait ScanEvents: Send + Sync {
    /// A `scan-progress` event.
    fn progress(&self, p: &ScanProgress);
    /// The one `scan-finished` event of a scan.
    fn finished(&self, f: &ScanFinished);
}

/// The `start_scan` result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanStarted {
    /// The id of the new scan.
    pub scan_id: u64,
}

/// A file `delete_files` left alone on purpose.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Refused {
    /// The file.
    pub file_id: u32,
    /// Why.
    pub reason: String,
}

/// A file `delete_files` could not recycle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteFailure {
    /// The file.
    pub file_id: u32,
    /// What went wrong.
    pub message: String,
}

/// The `delete_files` result.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteReport {
    /// File ids now in the Recycle Bin.
    pub deleted: Vec<u32>,
    /// Not touched: recycling would have been permanent, or the file
    /// changed since the scan.
    pub refused: Vec<Refused>,
    /// Not touched: an error.
    pub failed: Vec<DeleteFailure>,
    /// Batches that Undo can restore.
    pub undo_depth: u32,
}

/// A file `undo_delete` could not restore.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreFailure {
    /// The file.
    pub file_id: u32,
    /// Its original path.
    pub path: String,
    /// Why.
    pub reason: String,
}

/// The `undo_delete` result.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreReport {
    /// File ids back at their original path.
    pub restored: Vec<u32>,
    /// Files that stayed where they were.
    pub failed: Vec<RestoreFailure>,
    /// Batches that Undo can still restore.
    pub undo_depth: u32,
}

/// The `app_info` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    /// The app version.
    pub version: String,
    /// The fingerprint cache file.
    pub cache_path: String,
    /// The settings file.
    pub settings_path: String,
}

/// One image chosen as the search image (`pick_image`,
/// `resolve_drop_image`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickedImage {
    /// Full path, no `\\?\` prefix.
    pub path: String,
    /// File name.
    pub name: String,
    /// Containing folder.
    pub folder: String,
    /// For the preview URL `picked/<token>`; valid until the app closes.
    pub token: u64,
}

/// Most picked images that keep a preview token (the newest ones).
pub const PICKED_CAP: usize = 32;
/// Thumbnail cache budget of the picked-image previews.
const PICKED_THUMB_BUDGET: usize = 16 * 1024 * 1024;

/// Every image extension of the scan (from `dupcore::discover`), for the
/// "Images" filter of the `pick_image` dialog.
pub fn image_extensions() -> Vec<&'static str> {
    dupcore::discover::image_extensions().collect()
}

/// A thumbnail response, ready to be turned into HTTP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThumbReply {
    /// The HTTP status.
    pub status: u16,
    /// The `Content-Type`.
    pub content_type: &'static str,
    /// The body.
    pub body: Vec<u8>,
    /// True for an image (`Cache-Control: max-age=31536000, immutable`);
    /// false for an error (`no-store`).
    pub immutable: bool,
}

impl ThumbReply {
    fn image(t: &Thumbnail) -> Self {
        Self {
            status: 200,
            content_type: t.mime,
            body: t.bytes.clone(),
            immutable: true,
        }
    }

    fn error(status: u16, text: &str) -> Self {
        Self {
            status,
            content_type: "text/plain; charset=utf-8",
            body: text.as_bytes().to_vec(),
            immutable: false,
        }
    }

    /// 404.
    pub fn not_found() -> Self {
        Self::error(404, "not found")
    }

    /// 415, an undecodable file.
    pub fn unsupported() -> Self {
        Self::error(415, "undecodable image")
    }
}

/// What to do with a thumbnail request.
pub enum ThumbPlan {
    /// Answer at once (an error, or a cached thumbnail).
    Ready(ThumbReply),
    /// Render it on the thumbnail pool with [`RenderJob::run`].
    Render(RenderJob),
}

/// A thumbnail that has to be rendered.
pub struct RenderJob {
    path: PathBuf,
    file_id: u32,
    bucket: u32,
    cache: Arc<ThumbCache>,
}

impl RenderJob {
    /// Renders, stores the result in the cache of the scan it belongs to,
    /// and gives the reply. Never panics.
    pub fn run(self) -> ThumbReply {
        let r = catch_unwind(AssertUnwindSafe(|| {
            dupimg::render_thumbnail(&self.path, self.bucket)
        }));
        match r {
            Ok(Ok(t)) => {
                let t = Arc::new(t);
                self.cache.insert(self.file_id, self.bucket, Arc::clone(&t));
                ThumbReply::image(&t)
            }
            Ok(Err(ThumbError::Undecodable)) => ThumbReply::unsupported(),
            Ok(Err(ThumbError::NotFound | ThumbError::Io(_))) => ThumbReply::not_found(),
            Err(_) => ThumbReply::error(500, "thumbnail renderer failed"),
        }
    }
}

#[derive(Debug, Clone)]
struct FileMeta {
    path: PathBuf,
    size: u64,
    /// Unix epoch ms, as in `FileEntry::modified`.
    modified: i64,
    decodable: bool,
}

/// The last completed scan.
struct Current {
    result: Arc<ScanResult>,
    files: Arc<HashMap<u32, FileMeta>>,
    /// Encoded thumbnails of this result. A new result gets a new cache, so
    /// a render that finishes after the switch can only land in the old one.
    thumbs: Arc<ThumbCache>,
}

struct RunningScan {
    id: u64,
    cancel: Arc<AtomicBool>,
    /// Kept so the thread is owned; dropping it detaches the thread.
    _handle: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct State {
    scan: Option<RunningScan>,
    current: Option<Current>,
    deleted: HashSet<u32>,
    undo: Vec<Vec<(u32, RecycledItem)>>,
    /// A delete or an undo is running.
    shell_busy: bool,
}

/// The app backend: every IPC command as a plain method.
pub struct Backend {
    paths: AppPaths,
    settings: Mutex<Settings>,
    cache: Option<Arc<Cache>>,
    fingerprinter: Arc<dyn Fingerprinter + Send + Sync>,
    state: Mutex<State>,
    next_scan_id: AtomicU64,
    thumb_budget: usize,
    /// Picked search images: token -> path, the newest [`PICKED_CAP`].
    picked: Mutex<Vec<(u64, PathBuf)>>,
    /// Thumbnails of the picked images, keyed by the token's low 32 bits
    /// (tokens of one launch are consecutive, so these are unique).
    picked_thumbs: Arc<ThumbCache>,
}

const SCAN_RUNNING: &str = "A scan is running. Wait until it has finished.";
const SHELL_BUSY: &str = "A delete or undo is still running.";

fn panic_text(e: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = e.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = e.downcast_ref::<String>() {
        s.clone()
    } else {
        "internal error".to_string()
    }
}

/// Modified time in Unix epoch ms, the same rounding as dupcore uses for
/// `FileEntry::modified` (ns since the epoch, floored to ms).
fn modified_ms(md: &std::fs::Metadata) -> i64 {
    let ns = match md.modified() {
        Ok(t) => match t.duration_since(UNIX_EPOCH) {
            Ok(d) => i64::try_from(d.as_nanos()).unwrap_or(i64::MAX),
            Err(e) => -i64::try_from(e.duration().as_nanos()).unwrap_or(i64::MAX),
        },
        Err(_) => 0,
    };
    ns.div_euclid(1_000_000)
}

/// Removes a `\\?\` prefix of a local path (not `\\?\UNC\`), so the path is
/// shown as in the rest of the IPC.
fn without_verbatim_prefix(path: PathBuf) -> PathBuf {
    match path.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(rest) if !rest.starts_with(r"UNC\") => PathBuf::from(rest),
        _ => path,
    }
}

/// Clears `shell_busy` when a delete or an undo ends, also on a panic.
struct ShellBusy<'a>(&'a Backend);

impl Drop for ShellBusy<'_> {
    fn drop(&mut self) {
        self.0.lock().shell_busy = false;
    }
}

impl Backend {
    /// A backend over the files in `paths`, fingerprinting with dupimg.
    pub fn new(paths: AppPaths) -> Backend {
        Self::with_fingerprinter(paths, Arc::new(ImageFingerprinter))
    }

    /// A backend with another fingerprinter (tests).
    pub fn with_fingerprinter(
        paths: AppPaths,
        fingerprinter: Arc<dyn Fingerprinter + Send + Sync>,
    ) -> Backend {
        let settings = Settings::load(&paths.settings);
        let cache = Cache::open(&paths.cache, dupimg::ALGO_VERSION);
        let cache = cache.is_available().then(|| Arc::new(cache));
        // Scan ids start at this launch's clock in ms, so a thumbnail URL
        // (immutable for a year) is never reused by a later launch, whose
        // WebView may still hold the old image in its HTTP cache.
        let first_id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(1)
            .max(1);
        Backend {
            paths,
            settings: Mutex::new(settings),
            cache,
            fingerprinter,
            state: Mutex::new(State::default()),
            next_scan_id: AtomicU64::new(first_id),
            thumb_budget: dupimg::DEFAULT_THUMB_BUDGET,
            picked: Mutex::new(Vec::new()),
            picked_thumbs: Arc::new(ThumbCache::new(PICKED_THUMB_BUDGET)),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn lock_settings(&self) -> MutexGuard<'_, Settings> {
        self.settings.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The app's file paths.
    pub fn paths(&self) -> &AppPaths {
        &self.paths
    }

    /// False when the fingerprint cache could not be opened.
    pub fn cache_available(&self) -> bool {
        self.cache.is_some()
    }

    // ---- settings ----------------------------------------------------

    /// `get_settings`.
    pub fn settings(&self) -> Settings {
        self.lock_settings().clone()
    }

    /// `set_settings`: parsed field by field (a bad field keeps its
    /// default), sanitised, saved atomically; returns what was stored.
    pub fn set_settings(&self, value: &serde_json::Value) -> Result<Settings, String> {
        let wanted = Settings::from_value(value);
        let mut g = self.lock_settings();
        let stored = wanted
            .save(&self.paths.settings)
            .map_err(|e| format!("The settings could not be saved: {e}"))?;
        *g = stored.clone();
        Ok(stored)
    }

    fn remember_scan_options(&self, r: &ScanRequest) {
        let mut g = self.lock_settings();
        let next = Settings {
            recursive: r.recursive,
            min_match: r.min_match,
            match_transforms: r.match_transforms,
            use_cache: r.use_cache,
            ..g.clone()
        };
        // A failed save keeps the options for this session only.
        *g = next.save(&self.paths.settings).unwrap_or(next);
    }

    // ---- scan --------------------------------------------------------

    /// `start_scan`. Rejects while a scan, a delete or an undo runs, and
    /// when no folder is given. Events go to `events`; `scan-finished`
    /// comes exactly once, after the result is stored.
    pub fn start_scan(
        self: &Arc<Self>,
        request: ScanRequest,
        events: Arc<dyn ScanEvents>,
    ) -> Result<ScanStarted, String> {
        let folders: Vec<String> = request
            .folders
            .iter()
            .map(|f| f.trim().to_string())
            .filter(|f| !f.is_empty())
            .collect();
        if folders.is_empty() {
            return Err("Add at least one folder to scan.".into());
        }
        let query_image = request
            .query_image
            .as_deref()
            .map(str::trim)
            .filter(|q| !q.is_empty())
            .map(str::to_string);
        if let Some(q) = &query_image {
            match std::fs::metadata(q) {
                Ok(md) if md.is_file() => {}
                Ok(md) if md.is_dir() => return Err("Choose an image file to search for.".into()),
                _ => return Err(format!("The search image was not found: {q}")),
            }
        }
        let request = ScanRequest {
            folders,
            query_image,
            min_match: request.min_match.clamp(70, 100),
            ..request
        };
        let id;
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut st = self.lock();
            if st.scan.is_some() {
                return Err("A scan is already running.".into());
            }
            if st.shell_busy {
                return Err(SHELL_BUSY.into());
            }
            id = self.next_scan_id.fetch_add(1, Ordering::SeqCst);
            st.scan = Some(RunningScan {
                id,
                cancel: Arc::clone(&cancel),
                _handle: None,
            });
        }
        self.remember_scan_options(&request);
        let me = Arc::clone(self);
        let spawned = std::thread::Builder::new()
            .name(format!("scan-{id}"))
            .spawn(move || me.scan_thread(id, request, cancel, events));
        match spawned {
            Ok(handle) => {
                let mut st = self.lock();
                if let Some(s) = st.scan.as_mut().filter(|s| s.id == id) {
                    s._handle = Some(handle);
                }
                Ok(ScanStarted { scan_id: id })
            }
            Err(e) => {
                self.lock().scan = None;
                Err(format!("The scan could not start: {e}"))
            }
        }
    }

    fn scan_thread(
        self: Arc<Self>,
        id: u64,
        request: ScanRequest,
        cancel: Arc<AtomicBool>,
        events: Arc<dyn ScanEvents>,
    ) {
        // threads: None, the global rayon pool. dupimg keeps one COM init
        // and one WIC factory per worker thread; a pool per scan would
        // leak a COM init on every thread that exits.
        let options = ScanOptions::from_request(id, &request);
        let cache = self.cache.clone();
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            dupcore::run_scan(
                &options,
                self.fingerprinter.as_ref(),
                cache.as_deref(),
                &cancel,
                &mut |p| events.progress(&p),
            )
        }))
        .unwrap_or_else(|e| ScanOutcome::Failed(panic_text(e.as_ref())));
        let mut finished = outcome.finished(id);
        let stored = catch_unwind(AssertUnwindSafe(|| self.complete_scan(id, outcome)));
        if stored.is_err() {
            let mut st = self.lock();
            if st.scan.as_ref().is_some_and(|s| s.id == id) {
                st.scan = None;
            }
            finished = ScanFinished {
                scan_id: id,
                status: ScanStatus::Failed,
                message: Some("The scan results could not be stored.".into()),
                summary: None,
            };
        }
        events.finished(&finished);
    }

    /// Ends the running scan. Only a completed scan replaces the result
    /// and clears the deleted set, the undo stack and the thumbnails.
    fn complete_scan(&self, id: u64, outcome: ScanOutcome) {
        let fresh = match outcome {
            ScanOutcome::Completed(result) => {
                let files: HashMap<u32, FileMeta> = result
                    .files
                    .iter()
                    .map(|f| {
                        (
                            f.id,
                            FileMeta {
                                path: PathBuf::from(&f.path),
                                size: f.size,
                                modified: f.modified,
                                decodable: f.decodable,
                            },
                        )
                    })
                    .collect();
                Some(Current {
                    result: Arc::new(result),
                    files: Arc::new(files),
                    thumbs: Arc::new(ThumbCache::new(self.thumb_budget)),
                })
            }
            ScanOutcome::Cancelled | ScanOutcome::Failed(_) => None,
        };
        let old = {
            let mut st = self.lock();
            if st.scan.as_ref().is_some_and(|s| s.id == id) {
                st.scan = None;
            }
            match fresh {
                Some(c) => {
                    st.deleted.clear();
                    st.undo.clear();
                    st.current.replace(c)
                }
                None => None,
            }
        };
        drop(old); // a large result is freed outside the lock
    }

    /// `cancel_scan`: sets the cancel flag; a no-op when idle.
    pub fn cancel_scan(&self) {
        if let Some(s) = &self.lock().scan {
            s.cancel.store(true, Ordering::SeqCst);
        }
    }

    /// True while a scan runs.
    pub fn is_scanning(&self) -> bool {
        self.lock().scan.is_some()
    }

    // ---- results -----------------------------------------------------

    fn snapshot(&self) -> Option<(Arc<ScanResult>, HashSet<u32>, usize)> {
        let st = self.lock();
        st.current
            .as_ref()
            .map(|c| (Arc::clone(&c.result), st.deleted.clone(), st.undo.len()))
    }

    /// `get_results`: the present view of the last completed scan, with
    /// `undoDepth`; `None` before the first completed scan.
    pub fn results(&self) -> Option<ScanResult> {
        let (result, deleted, depth) = self.snapshot()?;
        let mut view = dupcore::present_view(&result, &deleted);
        view.undo_depth = depth as u32;
        Some(view)
    }

    /// `auto_select` over the present view.
    pub fn auto_select(&self, rule: KeepRule, folder: Option<&str>) -> Vec<u32> {
        let Some((result, deleted, _)) = self.snapshot() else {
            return Vec::new();
        };
        let view = dupcore::present_view(&result, &deleted);
        dupcore::auto_select(&view, &deleted, rule, folder)
    }

    fn path_of(&self, file_id: u32) -> Result<PathBuf, String> {
        let st = self.lock();
        st.current
            .as_ref()
            .and_then(|c| c.files.get(&file_id))
            .map(|m| m.path.clone())
            .ok_or_else(|| "unknown file".to_string())
    }

    /// `open_file`: the default app. Blocks; call it off the main thread.
    pub fn open_file(&self, file_id: u32) -> Result<(), String> {
        dupshell::open(&self.path_of(file_id)?)
    }

    /// `reveal_file`: Explorer with the file selected. Blocks.
    pub fn reveal_file(&self, file_id: u32) -> Result<(), String> {
        dupshell::reveal(&self.path_of(file_id)?)
    }

    // ---- search image (find by image) -----------------------------------

    /// Gives `path` a preview token and returns it as a [`PickedImage`]
    /// (`pick_image`). Only the newest [`PICKED_CAP`] tokens stay valid.
    pub fn register_picked(&self, path: &Path) -> PickedImage {
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        let path = without_verbatim_prefix(path);
        let shown = path.to_string_lossy().into_owned();
        let (name, folder) = dupcore::group::name_and_folder(&shown);
        let token = self.next_scan_id.fetch_add(1, Ordering::SeqCst);
        let mut g = self.picked.lock().unwrap_or_else(|p| p.into_inner());
        g.push((token, path));
        if g.len() > PICKED_CAP {
            let extra = g.len() - PICKED_CAP;
            g.drain(..extra);
        }
        PickedImage {
            path: shown,
            name,
            folder,
            token,
        }
    }

    /// `resolve_drop_image`: the first path that is an existing file with
    /// one of the scan's image extensions; `None` when there is none.
    pub fn resolve_drop_image(&self, paths: &[String]) -> Option<PickedImage> {
        paths
            .iter()
            .map(Path::new)
            .find(|p| dupcore::discover::is_image_path(p) && p.is_file())
            .map(|p| self.register_picked(p))
    }

    fn picked_path(&self, token: u64) -> Option<PathBuf> {
        let g = self.picked.lock().unwrap_or_else(|p| p.into_inner());
        g.iter().find(|(t, _)| *t == token).map(|(_, p)| p.clone())
    }

    // ---- delete and undo ---------------------------------------------

    /// `delete_files`: Recycle Bin only, one undo batch. Blocks for about
    /// 8 ms per file; call it off the main thread.
    pub fn delete_files(&self, file_ids: &[u32]) -> Result<DeleteReport, String> {
        let (files, deleted, query_id) = {
            let mut st = self.lock();
            if st.scan.is_some() {
                return Err(SCAN_RUNNING.into());
            }
            if st.shell_busy {
                return Err(SHELL_BUSY.into());
            }
            st.shell_busy = true;
            let files = st
                .current
                .as_ref()
                .map(|c| Arc::clone(&c.files))
                .unwrap_or_default();
            let query_id = st.current.as_ref().and_then(|c| c.result.query_file_id);
            (files, st.deleted.clone(), query_id)
        };
        let _busy = ShellBusy(self);

        let mut report = DeleteReport::default();
        let mut seen = HashSet::new();
        let mut todo: Vec<(u32, PathBuf)> = Vec::new();
        for &id in file_ids {
            if !seen.insert(id) {
                continue;
            }
            if Some(id) == query_id {
                // Find by image: the search image is never passed to the shell.
                report.refused.push(Refused {
                    file_id: id,
                    reason: "the search image is kept".into(),
                });
                continue;
            }
            let Some(meta) = files.get(&id) else {
                report.failed.push(DeleteFailure {
                    file_id: id,
                    message: "unknown file".into(),
                });
                continue;
            };
            if deleted.contains(&id) {
                continue;
            }
            match std::fs::metadata(&meta.path) {
                Ok(md)
                    if md.is_file()
                        && md.len() == meta.size
                        && modified_ms(&md) == meta.modified =>
                {
                    todo.push((id, meta.path.clone()));
                }
                Ok(_) => report.refused.push(Refused {
                    file_id: id,
                    reason: "changed since the scan".into(),
                }),
                Err(e) => report.failed.push(DeleteFailure {
                    file_id: id,
                    message: if e.kind() == std::io::ErrorKind::NotFound {
                        "not found: moved or deleted since the scan".into()
                    } else {
                        e.to_string()
                    },
                }),
            }
        }

        let mut batch = Vec::new();
        if !todo.is_empty() {
            let paths: Vec<PathBuf> = todo.iter().map(|(_, p)| p.clone()).collect();
            let mut outcomes = dupshell::recycle(&paths).into_iter();
            for (id, _) in &todo {
                match outcomes.next() {
                    Some(RecycleOutcome::Recycled(item)) => {
                        report.deleted.push(*id);
                        batch.push((*id, item));
                    }
                    Some(RecycleOutcome::Refused(reason)) => report.refused.push(Refused {
                        file_id: *id,
                        reason,
                    }),
                    Some(RecycleOutcome::Failed(message)) => report.failed.push(DeleteFailure {
                        file_id: *id,
                        message,
                    }),
                    None => report.failed.push(DeleteFailure {
                        file_id: *id,
                        message: "no result from the shell".into(),
                    }),
                }
            }
        }

        let mut st = self.lock();
        st.deleted.extend(report.deleted.iter().copied());
        if !batch.is_empty() {
            st.undo.push(batch);
        }
        report.undo_depth = st.undo.len() as u32;
        Ok(report)
    }

    /// `undo_delete`: restores the last batch. Rejects when there is
    /// nothing to undo. Blocks; call it off the main thread.
    pub fn undo_delete(&self) -> Result<RestoreReport, String> {
        let batch = {
            let mut st = self.lock();
            if st.scan.is_some() {
                return Err(SCAN_RUNNING.into());
            }
            if st.shell_busy {
                return Err(SHELL_BUSY.into());
            }
            let Some(batch) = st.undo.pop() else {
                return Err("There is nothing to undo.".into());
            };
            st.shell_busy = true;
            batch
        };
        let _busy = ShellBusy(self);

        let items: Vec<RecycledItem> = batch.iter().map(|(_, it)| it.clone()).collect();
        let mut outcomes = dupshell::restore(&items).into_iter();
        let mut report = RestoreReport::default();
        for (id, item) in &batch {
            let reason = match outcomes.next() {
                Some(RestoreOutcome::Restored) => {
                    report.restored.push(*id);
                    continue;
                }
                Some(RestoreOutcome::Conflict) => {
                    "a file already exists at the original path; this copy is still in the Recycle Bin".to_string()
                }
                Some(RestoreOutcome::NotInBin) => "no longer in the Recycle Bin".to_string(),
                Some(RestoreOutcome::Failed(m)) => m,
                None => "no result from the shell".to_string(),
            };
            report.failed.push(RestoreFailure {
                file_id: *id,
                path: item.original.to_string_lossy().into_owned(),
                reason,
            });
        }

        let mut st = self.lock();
        for id in &report.restored {
            st.deleted.remove(id);
        }
        report.undo_depth = st.undo.len() as u32;
        Ok(report)
    }

    /// The Recycle Bin ids of the batch Undo would restore next. Tests use
    /// it to check that nothing is left in the bin.
    #[doc(hidden)]
    pub fn undo_top_ids(&self) -> Vec<String> {
        self.lock()
            .undo
            .last()
            .map(|b| b.iter().map(|(_, it)| it.recycled_id.clone()).collect())
            .unwrap_or_default()
    }

    // ---- cache and info ----------------------------------------------

    /// `cache_info`.
    pub fn cache_info(&self) -> CacheInfo {
        match &self.cache {
            Some(c) => c.info(),
            None => CacheInfo {
                entries: 0,
                bytes: 0,
                path: self.paths.cache.to_string_lossy().into_owned(),
            },
        }
    }

    /// `clear_cache`. Rejects while a scan runs.
    pub fn clear_cache(&self) -> Result<(), String> {
        if self.is_scanning() {
            return Err(SCAN_RUNNING.into());
        }
        if let Some(c) = &self.cache {
            c.clear();
        }
        Ok(())
    }

    /// `app_info`.
    pub fn app_info(&self) -> AppInfo {
        AppInfo {
            version: env!("CARGO_PKG_VERSION").to_string(),
            cache_path: self.paths.cache.to_string_lossy().into_owned(),
            settings_path: self.paths.settings.to_string_lossy().into_owned(),
        }
    }

    // ---- thumbnails --------------------------------------------------

    /// A `thumb` protocol request, from the URL's path and query: 404 for
    /// a bad URL, another scan id or an unknown file, 415 for an
    /// undecodable file, the cached image, or a job to render.
    pub fn thumb(&self, path: &str, query: Option<&str>) -> ThumbPlan {
        if path.starts_with("/picked/") {
            return self.picked_thumb(path, query);
        }
        let Some(req) = thumbproto::parse(path, query) else {
            return ThumbPlan::Ready(ThumbReply::not_found());
        };
        let bucket = dupimg::bucket(req.w);
        let found = {
            let st = self.lock();
            st.current
                .as_ref()
                .filter(|c| c.result.scan_id == req.scan_id)
                .and_then(|c| {
                    c.files
                        .get(&req.file_id)
                        .map(|m| (m.clone(), Arc::clone(&c.thumbs)))
                })
        };
        let Some((meta, thumbs)) = found else {
            return ThumbPlan::Ready(ThumbReply::not_found());
        };
        if !meta.decodable {
            return ThumbPlan::Ready(ThumbReply::unsupported());
        }
        if let Some(t) = thumbs.get(req.file_id, bucket) {
            return ThumbPlan::Ready(ThumbReply::image(&t));
        }
        ThumbPlan::Render(RenderJob {
            path: meta.path,
            file_id: req.file_id,
            bucket,
            cache: thumbs,
        })
    }

    /// A `picked/<token>` preview: only a path that `pick_image` or
    /// `resolve_drop_image` returned, by its token; 404 otherwise.
    fn picked_thumb(&self, path: &str, query: Option<&str>) -> ThumbPlan {
        let Some(req) = thumbproto::parse_picked(path, query) else {
            return ThumbPlan::Ready(ThumbReply::not_found());
        };
        let Some(file) = self.picked_path(req.token) else {
            return ThumbPlan::Ready(ThumbReply::not_found());
        };
        let bucket = dupimg::bucket(req.w);
        let key = req.token as u32;
        if let Some(t) = self.picked_thumbs.get(key, bucket) {
            return ThumbPlan::Ready(ThumbReply::image(&t));
        }
        ThumbPlan::Render(RenderJob {
            path: file,
            file_id: key,
            bucket,
            cache: Arc::clone(&self.picked_thumbs),
        })
    }

    /// [`Self::thumb`], rendering on the calling thread (tests).
    pub fn thumb_now(&self, path: &str, query: Option<&str>) -> ThumbReply {
        match self.thumb(path, query) {
            ThumbPlan::Ready(r) => r,
            ThumbPlan::Render(job) => job.run(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modified_ms_floors_like_dupcore() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.txt");
        std::fs::write(&p, b"x").unwrap();
        let md = std::fs::metadata(&p).unwrap();
        let ns = md
            .modified()
            .unwrap()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos() as i64;
        assert_eq!(modified_ms(&md), ns.div_euclid(1_000_000));
    }

    #[test]
    fn report_json_shapes() {
        let d = DeleteReport {
            deleted: vec![1],
            refused: vec![Refused {
                file_id: 2,
                reason: "r".into(),
            }],
            failed: vec![DeleteFailure {
                file_id: 3,
                message: "m".into(),
            }],
            undo_depth: 1,
        };
        assert_eq!(
            serde_json::to_value(&d).unwrap(),
            serde_json::json!({"deleted": [1], "refused": [{"fileId": 2, "reason": "r"}],
                               "failed": [{"fileId": 3, "message": "m"}], "undoDepth": 1})
        );
        let r = RestoreReport {
            restored: vec![4],
            failed: vec![RestoreFailure {
                file_id: 5,
                path: "p".into(),
                reason: "x".into(),
            }],
            undo_depth: 0,
        };
        assert_eq!(
            serde_json::to_value(&r).unwrap(),
            serde_json::json!({"restored": [4], "failed": [{"fileId": 5, "path": "p", "reason": "x"}],
                               "undoDepth": 0})
        );
        assert_eq!(
            serde_json::to_value(ScanStarted { scan_id: 9 }).unwrap(),
            serde_json::json!({"scanId": 9})
        );
        let a = AppInfo {
            version: "2.0.0".into(),
            cache_path: "c".into(),
            settings_path: "s".into(),
        };
        assert_eq!(
            serde_json::to_value(&a).unwrap(),
            serde_json::json!({"version": "2.0.0", "cachePath": "c", "settingsPath": "s"})
        );
    }
}
