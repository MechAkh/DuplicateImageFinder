//! The scan pipeline: discover -> cache lookup -> parallel fingerprint ->
//! cache store -> index -> group -> `ScanResult`, with throttled progress.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use rayon::prelude::*;

use crate::cache::{Cache, LookupKey, StoreRow, cache_key};
use crate::discover::{DiscoveredFile, discover, mtime_ns};
use crate::group::{FileRecord, GroupProgress, finalize, group_files};
use crate::index::Tuning;
use crate::model::{
    FileEntry, Fingerprint, Group, Phase, ScanError, ScanFinished, ScanProgress, ScanRequest,
    ScanResult, ScanStatus, Summary,
};
use crate::query::match_query;
use crate::similarity::Params;

/// Computes the fingerprint of one file. `Err` means the file could not be
/// read; a readable file that no decoder understands is `Ok` with
/// `decodable: false`.
pub trait Fingerprinter: Sync {
    /// Fingerprints the file at `path`.
    fn fingerprint(&self, path: &Path) -> Result<Fingerprint, String>;
}

/// Most errors kept in a result.
pub const MAX_ERRORS: usize = 2_000;

/// Options of one scan.
#[derive(Clone, Debug, PartialEq)]
pub struct ScanOptions {
    /// The id echoed in every progress event and the result.
    pub scan_id: u64,
    /// Folders to scan.
    pub folders: Vec<String>,
    /// Scan sub-folders.
    pub recursive: bool,
    /// Similarity threshold in percent.
    pub min_match: u32,
    /// Also match rotated/mirrored copies.
    pub match_transforms: bool,
    /// Use the cache (when one is given to [`run_scan`]).
    pub use_cache: bool,
    /// Worker threads; `None` uses the global rayon pool.
    pub threads: Option<usize>,
    /// Search path thresholds.
    pub tuning: Tuning,
    /// Least time between two throttled progress events.
    pub progress_interval: Duration,
    /// Most errors kept in the result.
    pub max_errors: usize,
    /// Find by image: the search image. `None`: find duplicates.
    pub query_image: Option<PathBuf>,
}

impl ScanOptions {
    /// Options from a `start_scan` request, with default tuning. A blank
    /// `query_image` is a duplicate scan.
    pub fn from_request(scan_id: u64, r: &ScanRequest) -> Self {
        Self {
            query_image: r
                .query_image
                .as_deref()
                .map(str::trim)
                .filter(|q| !q.is_empty())
                .map(PathBuf::from),
            scan_id,
            folders: r.folders.clone(),
            recursive: r.recursive,
            min_match: r.min_match,
            match_transforms: r.match_transforms,
            use_cache: r.use_cache,
            threads: None,
            tuning: Tuning::default(),
            progress_interval: Duration::from_millis(100),
            max_errors: MAX_ERRORS,
        }
    }
}

/// How a scan ended.
#[derive(Clone, Debug, PartialEq)]
pub enum ScanOutcome {
    /// The scan ran to the end.
    Completed(ScanResult),
    /// The cancel flag was set.
    Cancelled,
    /// An internal error (a panic) stopped the scan.
    Failed(String),
}

impl ScanOutcome {
    /// The `scan-finished` payload for this outcome.
    pub fn finished(&self, scan_id: u64) -> ScanFinished {
        match self {
            ScanOutcome::Completed(r) => ScanFinished {
                scan_id,
                status: ScanStatus::Completed,
                message: None,
                summary: Some(r.summary.clone()),
            },
            ScanOutcome::Cancelled => ScanFinished {
                scan_id,
                status: ScanStatus::Cancelled,
                message: None,
                summary: None,
            },
            ScanOutcome::Failed(m) => ScanFinished {
                scan_id,
                status: ScanStatus::Failed,
                message: Some(m.clone()),
                summary: None,
            },
        }
    }
}

struct Reporter<'a> {
    cb: &'a mut dyn FnMut(ScanProgress),
    scan_id: u64,
    interval: Duration,
    last: Option<Instant>,
    phase: Phase,
    phase_start: Instant,
    done_at_start: u64,
    cached: u64,
    failed: u64,
    skipped: u64,
}

impl Reporter<'_> {
    /// Starts a phase; always emits.
    fn phase(&mut self, phase: Phase, done: u64, total: Option<u64>) {
        self.phase = phase;
        self.phase_start = Instant::now();
        self.done_at_start = done;
        self.emit(true, done, total, None);
    }

    /// Emits when the interval has passed (or `force`).
    fn emit(&mut self, force: bool, done: u64, total: Option<u64>, current: Option<&Path>) {
        let now = Instant::now();
        if !force
            && self
                .last
                .is_some_and(|t| now.duration_since(t) < self.interval)
        {
            return;
        }
        self.last = Some(now);
        let secs = now.duration_since(self.phase_start).as_secs_f64();
        let work = done.saturating_sub(self.done_at_start);
        let rate = if secs >= 0.25 && work > 0 {
            work as f64 / secs
        } else {
            0.0
        };
        let eta_seconds = match total {
            Some(t) if rate > 0.0 => Some(t.saturating_sub(done) as f64 / rate),
            _ => None,
        };
        (self.cb)(ScanProgress {
            scan_id: self.scan_id,
            phase: self.phase,
            done,
            total,
            cached: self.cached,
            failed: self.failed,
            skipped: self.skipped,
            rate,
            eta_seconds,
            current: current.map(|p| p.to_string_lossy().into_owned()),
        });
    }
}

fn display(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn panic_text(e: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = e.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = e.downcast_ref::<String>() {
        s.clone()
    } else {
        "internal error".to_string()
    }
}

/// Runs a scan. Blocks until it is done; call it from a worker thread.
/// `progress` is called on the calling thread: at most about once per
/// `progress_interval`, plus once at each phase change. Setting `cancel`
/// makes the scan return [`ScanOutcome::Cancelled`] after the files in
/// flight finish; what was fingerprinted is still written to the cache.
pub fn run_scan(
    options: &ScanOptions,
    fingerprinter: &dyn Fingerprinter,
    cache: Option<&Cache>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(ScanProgress),
) -> ScanOutcome {
    let pool = match options.threads {
        Some(n) if n > 0 => rayon::ThreadPoolBuilder::new().num_threads(n).build().ok(),
        _ => None,
    };
    let res = catch_unwind(AssertUnwindSafe(|| {
        scan_inner(
            options,
            fingerprinter,
            cache,
            cancel,
            progress,
            pool.as_ref(),
        )
    }));
    match res {
        Ok(o) => o,
        Err(e) => ScanOutcome::Failed(panic_text(e.as_ref())),
    }
}

fn in_pool<R: Send>(pool: Option<&rayon::ThreadPool>, f: impl FnOnce() -> R + Send) -> R {
    match pool {
        Some(p) => p.install(f),
        None => f(),
    }
}

fn scan_inner(
    o: &ScanOptions,
    fingerprinter: &dyn Fingerprinter,
    cache: Option<&Cache>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(ScanProgress),
    pool: Option<&rayon::ThreadPool>,
) -> ScanOutcome {
    let started = Instant::now();
    let cache = if o.use_cache { cache } else { None };
    let mut rep = Reporter {
        cb: progress,
        scan_id: o.scan_id,
        interval: o.progress_interval,
        last: None,
        phase: Phase::Discovering,
        phase_start: started,
        done_at_start: 0,
        cached: 0,
        failed: 0,
        skipped: 0,
    };

    // 0. Find by image: the search image first (not through the cache).
    rep.phase(Phase::Discovering, 0, None);
    let query = match &o.query_image {
        Some(q) => match fingerprint_query(q, fingerprinter) {
            Ok(r) => Some(r),
            Err(m) => return ScanOutcome::Failed(m),
        },
        None => None,
    };
    if cancel.load(Ordering::Relaxed) {
        return ScanOutcome::Cancelled;
    }

    // 1. Discover.
    let folders: Vec<PathBuf> = o.folders.iter().map(PathBuf::from).collect();
    let disc = discover(&folders, o.recursive, cancel, &mut |n, p| {
        rep.emit(false, n, None, Some(p))
    });
    if disc.cancelled || cancel.load(Ordering::Relaxed) {
        return ScanOutcome::Cancelled;
    }
    rep.skipped = disc.online_only;
    let files: Vec<DiscoveredFile> = disc.files;
    let n = files.len();

    // 2. Cache lookup.
    let mut fps: Vec<Option<Fingerprint>> = vec![None; n];
    if let Some(c) = cache {
        for (ci, chunk) in files.chunks(5_000).enumerate() {
            let keys: Vec<LookupKey> = chunk
                .iter()
                .map(|f| LookupKey {
                    path: &f.path,
                    size: f.size,
                    mtime_ns: f.mtime_ns,
                })
                .collect();
            for (j, hit) in c.lookup(&keys).into_iter().enumerate() {
                if hit.is_some() {
                    rep.cached += 1;
                }
                fps[ci * 5_000 + j] = hit;
            }
            if cancel.load(Ordering::Relaxed) {
                return ScanOutcome::Cancelled;
            }
        }
    }

    // 3. Fingerprint the rest, in parallel; count in completion order.
    let todo: Vec<usize> = (0..n).filter(|&i| fps[i].is_none()).collect();
    rep.phase(Phase::Fingerprinting, rep.cached, Some(n as u64));
    let mut fp_errors: Vec<ScanError> = Vec::new();
    let writer = cache.map(Cache::writer);
    let (tx, rx) = mpsc::channel::<(usize, Result<Fingerprint, String>)>();
    let mut done = rep.cached;
    std::thread::scope(|s| {
        let files = &files;
        let todo = &todo;
        s.spawn(move || {
            in_pool(pool, || {
                todo.par_iter().for_each_with(tx, |tx, &i| {
                    if cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    let path = &files[i].path;
                    let r = catch_unwind(AssertUnwindSafe(|| fingerprinter.fingerprint(path)))
                        .unwrap_or_else(|e| {
                            Err(format!("decoder failure: {}", panic_text(e.as_ref())))
                        });
                    let _ = tx.send((i, r));
                });
            });
        });
        loop {
            match rx.recv_timeout(o.progress_interval) {
                Ok((i, r)) => {
                    done += 1;
                    let f = &files[i];
                    match r {
                        Ok(fp) => {
                            if let (Some(w), Some(key)) = (&writer, cache_key(&f.path)) {
                                w.store(StoreRow {
                                    key,
                                    size: f.size,
                                    mtime_ns: f.mtime_ns,
                                    fp: fp.clone(),
                                });
                            }
                            fps[i] = Some(fp);
                        }
                        Err(message) => {
                            rep.failed += 1;
                            fp_errors.push(ScanError {
                                path: display(&f.path),
                                message,
                            });
                        }
                    }
                    rep.emit(false, done, Some(n as u64), Some(&f.path));
                }
                Err(RecvTimeoutError::Timeout) => rep.emit(false, done, Some(n as u64), None),
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    });
    if let Some(w) = writer {
        w.finish();
    }
    if cancel.load(Ordering::Relaxed) {
        return ScanOutcome::Cancelled;
    }

    // 4. Compare and group.
    let records: Vec<FileRecord> = files
        .iter()
        .zip(fps)
        .filter_map(|(f, fp)| {
            fp.map(|fp| FileRecord {
                path: display(&f.path),
                size: f.size,
                mtime_ns: f.mtime_ns,
                fp,
            })
        })
        .collect();
    let params = Params::new(o.min_match, o.match_transforms);
    let (entries, groups, query_file_id) = match &query {
        // Find by image: every file vs the search image only, linear.
        Some(q) => {
            rep.phase(Phase::Comparing, 0, Some(records.len() as u64));
            let m = match_query(q, &records, &params);
            if cancel.load(Ordering::Relaxed) {
                return ScanOutcome::Cancelled;
            }
            rep.phase(Phase::Grouping, 0, None);
            (m.files, m.groups, m.query_file_id)
        }
        None => match compare_and_group(o, &records, &params, cancel, pool, &mut rep) {
            Ok((entries, groups)) => (entries, groups, None),
            Err(outcome) => return *outcome,
        },
    };

    // 5. Result.
    fp_errors.sort_by(|a, b| a.path.cmp(&b.path));
    let mut errors = Vec::new();
    if let Some(q) = query.as_ref().filter(|q| !q.fp.decodable) {
        errors.push(ScanError {
            path: q.path.clone(),
            message: "The search image could not be decoded. Only exact copies are found.".into(),
        });
    }
    errors.extend(disc.errors);
    errors.extend(fp_errors);
    let error_count = errors.len() as u64;
    errors.truncate(o.max_errors);
    let summary = Summary {
        scanned: n as u64,
        cached: rep.cached,
        failed: rep.failed,
        skipped: rep.skipped,
        groups: groups.len() as u64,
        duplicates: groups.iter().map(|g| g.members.len() as u64 - 1).sum(),
        reclaimable: groups.iter().map(|g| g.reclaimable).sum(),
        elapsed_ms: started.elapsed().as_millis() as u64,
    };
    if let Some(c) = cache {
        c.prune();
    }
    ScanOutcome::Completed(ScanResult {
        scan_id: o.scan_id,
        folders: o.folders.clone(),
        min_match: o.min_match,
        match_transforms: o.match_transforms,
        files: entries,
        groups,
        summary,
        errors,
        error_count,
        undo_depth: 0,
        query_image: query.map(|q| q.path),
        query_file_id,
        stale_matches: 0,
    })
}

/// Fingerprints the search image of a find-by-image scan. The path is made
/// canonical the way discovery makes its roots canonical, so the search
/// image found again inside a folder has the same normalised path.
fn fingerprint_query(q: &Path, fingerprinter: &dyn Fingerprinter) -> Result<FileRecord, String> {
    let fail = |m: String| format!("The search image could not be read: {}: {m}", display(q));
    let path = dunce::canonicalize(q).map_err(|e| fail(e.to_string()))?;
    let md = std::fs::metadata(&path).map_err(|e| fail(e.to_string()))?;
    if !md.is_file() {
        return Err(fail("not a file".into()));
    }
    let fp = catch_unwind(AssertUnwindSafe(|| fingerprinter.fingerprint(&path)))
        .unwrap_or_else(|e| Err(format!("decoder failure: {}", panic_text(e.as_ref()))))
        .map_err(fail)?;
    Ok(FileRecord {
        path: display(&path),
        size: md.len(),
        mtime_ns: mtime_ns(&md),
        fp,
    })
}

/// Step 4 of a duplicate scan: candidate search and grouping, with the
/// Comparing and Grouping phases. `Err` is the outcome to return (boxed: it is large).
fn compare_and_group(
    o: &ScanOptions,
    records: &[FileRecord],
    params: &Params,
    cancel: &AtomicBool,
    pool: Option<&rayon::ThreadPool>,
    rep: &mut Reporter<'_>,
) -> Result<(Vec<FileEntry>, Vec<Group>), Box<ScanOutcome>> {
    let gp = GroupProgress::default();
    let searchable = records.iter().filter(|r| r.fp.decodable).count() as u64;
    rep.phase(Phase::Comparing, 0, Some(searchable));
    let mut grouped = None;
    std::thread::scope(|s| {
        let handle = s.spawn(|| {
            in_pool(pool, || {
                group_files(records, params, &o.tuning, cancel, &gp)
            })
        });
        let mut linking = false;
        while !handle.is_finished() {
            std::thread::park_timeout(o.progress_interval.min(Duration::from_millis(50)));
            if !linking && gp.linking.load(Ordering::Relaxed) {
                linking = true;
                rep.phase(Phase::Grouping, 0, None);
            } else if !linking {
                let d = gp.searched.load(Ordering::Relaxed) as u64;
                rep.emit(false, d.min(searchable), Some(searchable), None);
            }
        }
        grouped = Some(handle.join());
        if !linking {
            rep.phase(Phase::Grouping, 0, None);
        }
    });
    let (drafts, _stats) = match grouped {
        Some(Ok(Ok(g))) => g,
        Some(Ok(Err(_))) => return Err(Box::new(ScanOutcome::Cancelled)),
        Some(Err(e)) => return Err(Box::new(ScanOutcome::Failed(panic_text(e.as_ref())))),
        None => return Err(Box::new(ScanOutcome::Failed("grouping did not run".into()))),
    };
    if cancel.load(Ordering::Relaxed) {
        return Err(Box::new(ScanOutcome::Cancelled));
    }
    Ok(finalize(records, &drafts))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::AtomicUsize;

    /// Reads the file and derives a fingerprint from its text:
    /// `"<dhash> <phash>"`, `"undecodable"`, or `"error"`.
    struct Fake<'a> {
        calls: AtomicUsize,
        delay: Duration,
        cancel_after: Option<(usize, &'a AtomicBool)>,
    }

    impl<'a> Fake<'a> {
        fn new() -> Self {
            Self {
                calls: AtomicUsize::new(0),
                delay: Duration::ZERO,
                cancel_after: None,
            }
        }
    }

    impl Fingerprinter for Fake<'_> {
        fn fingerprint(&self, path: &Path) -> Result<Fingerprint, String> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            if let Some((after, flag)) = self.cancel_after
                && n >= after
            {
                flag.store(true, Ordering::SeqCst);
            }
            if !self.delay.is_zero() {
                std::thread::sleep(self.delay);
            }
            let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
            let mut ch = [0u8; 32];
            for (i, b) in text.bytes().enumerate() {
                ch[i % 32] ^= b.rotate_left(i as u32 % 8);
            }
            ch[31] = text.len() as u8;
            match text.trim() {
                "error" => Err("unreadable".into()),
                "panic" => panic!("fake decoder panic"),
                "undecodable" => Ok(Fingerprint::undecodable(ch, "HEIC")),
                t => {
                    let mut it = t.split_whitespace().map(|v| v.parse::<u64>().unwrap_or(0));
                    let d = it.next().unwrap_or(0);
                    let p = it.next().unwrap_or(0);
                    Ok(Fingerprint {
                        content_hash: ch,
                        decodable: true,
                        width: 100,
                        height: 100,
                        format: "JPEG".into(),
                        dhash: d,
                        phash: p,
                        colour: [50; 48],
                        variants: [(d, p); 8],
                        detail: [128; crate::model::DETAIL_N * crate::model::DETAIL_N],
                    })
                }
            }
        }
    }

    fn opts(root: &Path) -> ScanOptions {
        ScanOptions::from_request(
            9,
            &ScanRequest {
                folders: vec![root.to_string_lossy().into_owned()],
                recursive: true,
                min_match: 90,
                match_transforms: false,
                use_cache: true,
                query_image: None,
            },
        )
    }

    fn write(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn library() -> (tempfile::TempDir, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(t.path()).unwrap();
        write(&root, "a/one.jpg", "1000 2000");
        write(&root, "a/one_copy.jpg", "1000 2000"); // exact copy
        write(&root, "b/near.png", "1001 2000"); // 1 bit away
        write(&root, "b/other.jpg", "999999999 77"); // unique
        write(&root, "c/x.heic", "undecodable");
        write(&root, "c/x2.heic", "undecodable"); // exact undecodable pair
        write(&root, "c/bad.jpg", "error");
        write(&root, "c/notes.txt", "1000 2000"); // not an image
        (t, root)
    }

    fn completed(o: ScanOutcome) -> ScanResult {
        match o {
            ScanOutcome::Completed(r) => r,
            other => panic!("expected completed, got {other:?}"),
        }
    }

    #[test]
    fn end_to_end_with_cache_reuse() {
        let (_t, root) = library();
        let db = tempfile::tempdir().unwrap();
        let cache = Cache::open(&db.path().join("fp.sqlite3"), 1);
        let fake = Fake::new();
        let mut events = Vec::new();
        let r = completed(run_scan(
            &opts(&root),
            &fake,
            Some(&cache),
            &AtomicBool::new(false),
            &mut |p| events.push(p),
        ));
        assert_eq!(fake.calls.load(Ordering::SeqCst), 7);
        assert_eq!(r.scan_id, 9);
        assert_eq!(r.undo_depth, 0);
        assert_eq!(r.groups.len(), 2);
        assert_eq!(r.files.len(), 5);
        assert_eq!(r.summary.scanned, 7);
        assert_eq!(r.summary.failed, 1);
        assert_eq!(r.summary.cached, 0);
        assert_eq!(r.summary.duplicates, 3);
        assert_eq!(r.error_count, 1);
        assert!(r.errors[0].path.ends_with("bad.jpg"));
        assert!(events.iter().all(|e| e.scan_id == 9));
        let names = |g: &crate::model::Group| -> Vec<String> {
            g.members
                .iter()
                .map(|m| {
                    r.files
                        .iter()
                        .find(|f| f.id == m.file_id)
                        .unwrap()
                        .name
                        .clone()
                })
                .collect()
        };
        let all: Vec<Vec<String>> = r.groups.iter().map(names).collect();
        assert!(all.contains(&vec![
            "one.jpg".to_string(),
            "one_copy.jpg".into(),
            "near.png".into()
        ]));
        assert!(all.contains(&vec!["x.heic".to_string(), "x2.heic".into()]));
        assert_eq!(cache.count(), 6, "errors are not cached");

        // Second run: everything readable comes from the cache.
        let fake2 = Fake::new();
        let r2 = completed(run_scan(
            &opts(&root),
            &fake2,
            Some(&cache),
            &AtomicBool::new(false),
            &mut |_| {},
        ));
        assert_eq!(
            fake2.calls.load(Ordering::SeqCst),
            1,
            "only the unreadable file is retried"
        );
        assert_eq!(r2.summary.cached, 6);
        assert_eq!(r2.groups, r.groups);
        assert_eq!(r2.files, r.files);

        // use_cache off ignores the cache.
        let fake3 = Fake::new();
        let mut o = opts(&root);
        o.use_cache = false;
        let r3 = completed(run_scan(
            &o,
            &fake3,
            Some(&cache),
            &AtomicBool::new(false),
            &mut |_| {},
        ));
        assert_eq!(fake3.calls.load(Ordering::SeqCst), 7);
        assert_eq!(r3.summary.cached, 0);
    }

    #[test]
    fn panics_become_file_errors() {
        let (_t, root) = library();
        write(&root, "d/boom.jpg", "panic");
        let r = completed(run_scan(
            &opts(&root),
            &Fake::new(),
            None,
            &AtomicBool::new(false),
            &mut |_| {},
        ));
        assert_eq!(r.summary.failed, 2);
        assert!(
            r.errors
                .iter()
                .any(|e| e.message.contains("fake decoder panic"))
        );
    }

    #[test]
    fn error_list_is_capped() {
        let t = tempfile::tempdir().unwrap();
        for i in 0..30 {
            write(t.path(), &format!("e{i:02}.jpg"), "error");
        }
        let mut o = opts(t.path());
        o.max_errors = 10;
        let r = completed(run_scan(
            &o,
            &Fake::new(),
            None,
            &AtomicBool::new(false),
            &mut |_| {},
        ));
        assert_eq!(r.errors.len(), 10);
        assert_eq!(r.error_count, 30);
        assert!(r.errors[0].path.ends_with("e00.jpg"), "sorted by path");
        assert_eq!(MAX_ERRORS, 2_000);
    }

    #[test]
    fn cancel_returns_quickly_and_keeps_the_cache() {
        let t = tempfile::tempdir().unwrap();
        for i in 0..2_000 {
            write(t.path(), &format!("f{i:04}.jpg"), &format!("{i} {i}"));
        }
        let db = tempfile::tempdir().unwrap();
        let cache = Cache::open(&db.path().join("fp.sqlite3"), 1);
        let cancel = AtomicBool::new(false);
        let fake = Fake {
            calls: AtomicUsize::new(0),
            delay: Duration::from_millis(20),
            cancel_after: Some((40, &cancel)),
        };
        let mut o = opts(t.path());
        o.threads = Some(4);
        let t0 = Instant::now();
        let out = run_scan(&o, &fake, Some(&cache), &cancel, &mut |_| {});
        let cancelled_at = t0.elapsed();
        assert_eq!(out, ScanOutcome::Cancelled);
        assert!(cancelled_at < Duration::from_secs(3), "{cancelled_at:?}");
        let calls = fake.calls.load(Ordering::SeqCst) as u64;
        assert!(calls < 100, "stopped early: {calls}");
        assert_eq!(cache.count(), calls, "everything fingerprinted was cached");
        assert_eq!(out.finished(9).status, ScanStatus::Cancelled);
    }

    #[test]
    fn progress_phases_and_throttling() {
        let t = tempfile::tempdir().unwrap();
        for i in 0..600 {
            write(
                t.path(),
                &format!("p{i:04}.jpg"),
                &format!("{} {}", i / 2, i / 2),
            );
        }
        let fake = Fake {
            calls: AtomicUsize::new(0),
            delay: Duration::from_millis(2),
            cancel_after: None,
        };
        let mut o = opts(t.path());
        o.threads = Some(2);
        let mut events: Vec<(Instant, ScanProgress)> = Vec::new();
        let r = completed(run_scan(
            &o,
            &fake,
            None,
            &AtomicBool::new(false),
            &mut |p| events.push((Instant::now(), p)),
        ));
        assert!(!r.groups.is_empty());
        // Phases appear in order, each starting once.
        let mut phases: Vec<Phase> = events.iter().map(|e| e.1.phase).collect();
        phases.dedup();
        assert_eq!(
            phases,
            vec![
                Phase::Discovering,
                Phase::Fingerprinting,
                Phase::Comparing,
                Phase::Grouping
            ]
        );
        // Within a phase, events are at least ~one interval apart (the first
        // event of a phase is the forced phase-change event).
        for w in events.windows(2) {
            if w[0].1.phase == w[1].1.phase {
                let gap = w[1].0.duration_since(w[0].0);
                assert!(
                    gap >= Duration::from_millis(90),
                    "gap {gap:?} in {:?}",
                    w[1].1.phase
                );
            }
        }
        // Fingerprinting ran ~600 x 2 ms / 2 threads = 0.6 s: a handful of
        // events, not one per file.
        let fp_events: Vec<&ScanProgress> = events
            .iter()
            .map(|e| &e.1)
            .filter(|p| p.phase == Phase::Fingerprinting)
            .collect();
        assert!(
            fp_events.len() >= 3 && fp_events.len() < 30,
            "{}",
            fp_events.len()
        );
        assert!(fp_events.iter().all(|p| p.total == Some(600)));
        assert!(fp_events.windows(2).all(|w| w[0].done <= w[1].done));
        assert!(
            fp_events
                .iter()
                .any(|p| p.rate > 0.0 && p.eta_seconds.is_some())
        );
        assert!(
            events
                .iter()
                .filter(|e| e.1.phase == Phase::Discovering)
                .all(|e| e.1.total.is_none())
        );
    }

    /// Options of a find-by-image scan of `root` for `query`.
    fn query_opts(root: &Path, query: &Path) -> ScanOptions {
        let mut o = opts(root);
        o.query_image = Some(query.to_path_buf());
        o
    }

    fn names_of(r: &ScanResult) -> Vec<String> {
        r.groups
            .iter()
            .flat_map(|g| &g.members)
            .map(|m| {
                r.files
                    .iter()
                    .find(|f| f.id == m.file_id)
                    .unwrap()
                    .name
                    .clone()
            })
            .collect()
    }

    #[test]
    fn find_by_image_matches_the_search_image_only() {
        let (_t, root) = library();
        let q = tempfile::tempdir().unwrap();
        let qpath = dunce::canonicalize(q.path()).unwrap().join("search.jpg");
        fs::write(&qpath, "1000 2000").unwrap();
        let db = tempfile::tempdir().unwrap();
        let cache = Cache::open(&db.path().join("fp.sqlite3"), 1);
        let fake = Fake::new();
        let mut events = Vec::new();
        let r = completed(run_scan(
            &query_opts(&root, &qpath),
            &fake,
            Some(&cache),
            &AtomicBool::new(false),
            &mut |p| events.push(p.phase),
        ));
        // 7 folder files plus the search image; the search image is not cached.
        assert_eq!(fake.calls.load(Ordering::SeqCst), 8);
        assert_eq!(cache.count(), 6);
        assert_eq!(
            names_of(&r),
            vec!["search.jpg", "one.jpg", "one_copy.jpg", "near.png"]
        );
        let g = &r.groups[0];
        assert_eq!(r.groups.len(), 1);
        assert!(g.members[0].reference);
        assert_eq!(r.query_file_id, Some(g.members[0].file_id));
        assert_eq!(r.query_image.as_deref(), Some(&*qpath.to_string_lossy()));
        assert!(g.members[1].exact && g.members[2].exact && !g.members[3].exact);
        assert_eq!(r.summary.groups, 1);
        assert_eq!(r.summary.duplicates, 3);
        assert_eq!(r.summary.scanned, 7);
        assert_eq!(r.summary.reclaimable, 9 + 9 + 9);
        assert_eq!(r.error_count, 1, "bad.jpg only");
        events.dedup();
        assert_eq!(
            events,
            vec![
                Phase::Discovering,
                Phase::Fingerprinting,
                Phase::Comparing,
                Phase::Grouping
            ]
        );

        // The search image inside the folder is the search image: one entry.
        let inside = root.join("a").join("one.jpg");
        let r = completed(run_scan(
            &query_opts(&root, &inside),
            &Fake::new(),
            None,
            &AtomicBool::new(false),
            &mut |_| {},
        ));
        assert_eq!(names_of(&r), vec!["one.jpg", "one_copy.jpg", "near.png"]);
        assert_eq!(r.files.len(), 3);

        // Nothing matches: no group, no files, no query file id.
        let lone = q.path().join("lone.jpg");
        fs::write(&lone, "123456789 987654321").unwrap();
        let r = completed(run_scan(
            &query_opts(&root, &lone),
            &Fake::new(),
            None,
            &AtomicBool::new(false),
            &mut |_| {},
        ));
        assert!(r.groups.is_empty() && r.files.is_empty());
        assert_eq!(r.query_file_id, None);
        assert!(r.query_image.is_some());
        assert_eq!(r.summary.groups, 0);
        assert_eq!(r.summary.duplicates, 0);
    }

    #[test]
    fn unreadable_search_image_fails_the_scan() {
        let (_t, root) = library();
        let q = tempfile::tempdir().unwrap();
        let bad = q.path().join("bad.jpg");
        fs::write(&bad, "error").unwrap();
        let out = run_scan(
            &query_opts(&root, &bad),
            &Fake::new(),
            None,
            &AtomicBool::new(false),
            &mut |_| {},
        );
        let want = format!(
            "The search image could not be read: {}: unreadable",
            bad.to_string_lossy()
        );
        assert_eq!(out, ScanOutcome::Failed(want));
        assert_eq!(out.finished(9).status, ScanStatus::Failed);
        // A missing file fails the same way.
        let missing = q.path().join("missing.jpg");
        match run_scan(
            &query_opts(&root, &missing),
            &Fake::new(),
            None,
            &AtomicBool::new(false),
            &mut |_| {},
        ) {
            ScanOutcome::Failed(m) => assert!(
                m.starts_with(&format!(
                    "The search image could not be read: {}: ",
                    missing.to_string_lossy()
                )),
                "{m}"
            ),
            other => panic!("expected failed, got {other:?}"),
        }
    }

    #[test]
    fn undecodable_search_image_finds_exact_copies_and_reports_it() {
        let (_t, root) = library();
        let inside = root.join("c").join("x.heic");
        let r = completed(run_scan(
            &query_opts(&root, &inside),
            &Fake::new(),
            None,
            &AtomicBool::new(false),
            &mut |_| {},
        ));
        assert_eq!(names_of(&r), vec!["x.heic", "x2.heic"]);
        assert_eq!(r.error_count, 2);
        assert_eq!(r.errors[0].path, inside.to_string_lossy());
        assert_eq!(
            r.errors[0].message,
            "The search image could not be decoded. Only exact copies are found."
        );
    }

    #[test]
    fn blank_query_image_is_a_duplicate_scan() {
        let mut req = ScanRequest {
            folders: vec!["C:\\x".into()],
            recursive: true,
            min_match: 90,
            match_transforms: false,
            use_cache: true,
            query_image: Some("   ".into()),
        };
        assert_eq!(ScanOptions::from_request(1, &req).query_image, None);
        req.query_image = Some(" C:\\q.jpg ".into());
        assert_eq!(
            ScanOptions::from_request(1, &req).query_image,
            Some(PathBuf::from("C:\\q.jpg"))
        );
    }

    #[test]
    fn missing_folder_is_an_error_not_a_failure() {
        let t = tempfile::tempdir().unwrap();
        let mut o = opts(&t.path().join("nope"));
        o.use_cache = false;
        let r = completed(run_scan(
            &o,
            &Fake::new(),
            None,
            &AtomicBool::new(false),
            &mut |_| {},
        ));
        assert_eq!(r.error_count, 1);
        assert!(r.groups.is_empty());
        let f = ScanOutcome::Completed(r).finished(9);
        assert_eq!(f.status, ScanStatus::Completed);
        assert!(f.summary.is_some());
    }
}
