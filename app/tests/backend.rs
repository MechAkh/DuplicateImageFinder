//! End-to-end tests of the backend: generated images → a real scan through
//! dupimg → groups; delete and undo through the real Recycle Bin; the
//! thumbnail path; the scan state rules of IPC.md.

mod common;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{GROUP_A, GROUP_B, make_set};
use dupapp::backend::{Backend, ScanEvents};
use dupapp::fingerprint::ImageFingerprinter;
use dupapp::paths::AppPaths;
use dupcore::{
    Fingerprint, Fingerprinter, KeepRule, ScanFinished, ScanProgress, ScanRequest, ScanResult,
    ScanStatus,
};

/// The Recycle Bin tests run one at a time.
static BIN: Mutex<()> = Mutex::new(());

const WAIT: Duration = Duration::from_secs(180);

struct Events {
    finished: Mutex<Sender<ScanFinished>>,
    progress: AtomicUsize,
    panic_on_progress: AtomicBool,
}

impl Events {
    fn new() -> (Arc<Events>, Receiver<ScanFinished>) {
        let (tx, rx) = mpsc::channel();
        (
            Arc::new(Events {
                finished: Mutex::new(tx),
                progress: AtomicUsize::new(0),
                panic_on_progress: AtomicBool::new(false),
            }),
            rx,
        )
    }
}

impl ScanEvents for Events {
    fn progress(&self, _p: &ScanProgress) {
        self.progress.fetch_add(1, Ordering::SeqCst);
        if self.panic_on_progress.load(Ordering::SeqCst) {
            panic!("progress sink panic (expected in this test)");
        }
    }
    fn finished(&self, f: &ScanFinished) {
        let _ = self.finished.lock().unwrap().send(f.clone());
    }
}

/// dupimg, optionally slowed down so a scan can be cancelled mid-way.
struct Slow {
    delay_ms: AtomicUsize,
}

impl Fingerprinter for Slow {
    fn fingerprint(&self, path: &Path) -> Result<Fingerprint, String> {
        let d = self.delay_ms.load(Ordering::SeqCst);
        if d > 0 {
            std::thread::sleep(Duration::from_millis(d as u64));
        }
        ImageFingerprinter.fingerprint(path)
    }
}

fn request(folder: &Path) -> ScanRequest {
    ScanRequest {
        folders: vec![folder.to_string_lossy().into_owned()],
        recursive: true,
        min_match: 90,
        match_transforms: false,
        use_cache: true,
    }
}

fn scan(b: &Arc<Backend>, folder: &Path) -> ScanFinished {
    let (ev, rx) = Events::new();
    let id = b.start_scan(request(folder), ev).unwrap().scan_id;
    let f = rx.recv_timeout(WAIT).expect("scan-finished");
    assert_eq!(f.scan_id, id);
    assert!(rx.try_recv().is_err(), "scan-finished came twice");
    assert!(!b.is_scanning());
    f
}

/// File name → id, for the files in the result.
fn ids(r: &ScanResult) -> HashMap<String, u32> {
    r.files.iter().map(|f| (f.name.clone(), f.id)).collect()
}

/// The groups as lists of file names, reference first.
fn groups(r: &ScanResult) -> Vec<Vec<String>> {
    let names: HashMap<u32, &str> = r.files.iter().map(|f| (f.id, f.name.as_str())).collect();
    let mut g: Vec<Vec<String>> = r
        .groups
        .iter()
        .map(|g| {
            g.members
                .iter()
                .map(|m| names[&m.file_id].to_string())
                .collect()
        })
        .collect();
    g.sort();
    g
}

fn sorted(mut v: Vec<String>) -> Vec<String> {
    v[1..].sort();
    v
}

struct Fixture {
    _tmp: tempfile::TempDir,
    images: PathBuf,
    appdata: PathBuf,
}

fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let images = tmp.path().join("images");
    make_set(&images);
    let appdata = tmp.path().join("appdata");
    Fixture {
        _tmp: tmp,
        images,
        appdata,
    }
}

#[test]
fn scan_finds_the_two_groups_with_the_right_reference() {
    let fx = fixture();
    let b = Arc::new(Backend::new(AppPaths::in_dir(&fx.appdata)));
    assert!(b.results().is_none());
    assert!(b.cache_available());

    // Rejections that need no running scan.
    let (ev, _rx) = Events::new();
    let mut empty = request(&fx.images);
    empty.folders = vec!["  ".into()];
    assert!(b.start_scan(empty, ev).is_err());
    assert!(b.undo_delete().is_err());

    let f = scan(&b, &fx.images);
    assert_eq!(f.status, ScanStatus::Completed, "{:?}", f.message);
    let summary = f.summary.unwrap();
    assert_eq!(summary.scanned, 9);
    assert_eq!(summary.groups, 2);
    assert_eq!(summary.failed, 0);

    let r = b.results().unwrap();
    assert_eq!(r.scan_id, f.scan_id);
    assert_eq!(r.undo_depth, 0);
    let got: Vec<Vec<String>> = groups(&r).into_iter().map(sorted).collect();
    let want: Vec<Vec<String>> = vec![
        GROUP_A.iter().map(|s| s.to_string()).collect(),
        GROUP_B.iter().map(|s| s.to_string()).collect(),
    ];
    assert_eq!(got, want);
    // Reference flags, and the byte copy is exact.
    let id = ids(&r);
    for g in &r.groups {
        assert!(g.members[0].reference);
        assert!(g.members[1..].iter().all(|m| !m.reference));
    }
    let a = r
        .groups
        .iter()
        .find(|g| g.members[0].file_id == id["a1_original.jpg"])
        .unwrap();
    let copy = a
        .members
        .iter()
        .find(|m| m.file_id == id["a2_copy.jpg"])
        .unwrap();
    assert!(copy.exact);
    assert!(!a.all_exact);

    // The scan options were saved.
    let s = b.settings();
    assert_eq!((s.min_match, s.recursive), (90, true));
    assert!(fx.appdata.join("settings.json").is_file());

    // Auto-select keeps the references.
    let mut sel = b.auto_select(KeepRule::HighestResolution, None);
    sel.sort();
    let mut want_sel = vec![
        id["a2_copy.jpg"],
        id["a3_reencode.jpg"],
        id["a4_half.png"],
        id["b2_copy.jpg"],
    ];
    want_sel.sort();
    assert_eq!(sel, want_sel);

    // Thumbnails.
    let sid = r.scan_id;
    let a1 = id["a1_original.jpg"];
    let t = b.thumb_now(&format!("/{sid}/{a1}"), Some("w=200"));
    assert_eq!((t.status, t.content_type), (200, "image/jpeg"));
    assert_eq!(&t.body[..3], &[0xFF, 0xD8, 0xFF]);
    assert!(t.immutable);
    let again = b.thumb_now(&format!("/{sid}/{a1}"), Some("w=256")); // same bucket, cached
    assert_eq!(again.body, t.body);
    assert_eq!(
        b.thumb_now(&format!("/{}/{a1}", sid + 1), Some("w=200"))
            .status,
        404
    );
    assert_eq!(
        b.thumb_now(&format!("/{sid}/999999"), Some("w=200")).status,
        404
    );
    assert_eq!(
        b.thumb_now(&format!("/{sid}/{a1}"), Some("w=x")).status,
        404
    );
    assert_eq!(b.thumb_now(&format!("/{sid}/{a1}"), None).status, 404);

    // A rescan uses the cache, and gets a new scan id.
    let f2 = scan(&b, &fx.images);
    assert_eq!(f2.status, ScanStatus::Completed);
    assert!(f2.scan_id > f.scan_id);
    assert_eq!(f2.summary.unwrap().cached, 9);
    assert_eq!(
        b.thumb_now(&format!("/{sid}/{a1}"), Some("w=200")).status,
        404
    );
    assert!(b.cache_info().entries >= 9);
    b.clear_cache().unwrap();
    assert_eq!(b.cache_info().entries, 0);
}

#[test]
fn delete_and_undo_through_the_recycle_bin() {
    let _bin = BIN.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture();
    let b = Arc::new(Backend::new(AppPaths::in_dir(&fx.appdata)));
    assert_eq!(scan(&b, &fx.images).status, ScanStatus::Completed);
    let r = b.results().unwrap();
    let id = ids(&r);
    let path = |n: &str| fx.images.join(n);
    let before: HashMap<&str, Vec<u8>> = ["a2_copy.jpg", "a3_reencode.jpg"]
        .into_iter()
        .map(|n| (n, std::fs::read(path(n)).unwrap()))
        .collect();

    // b2 changes after the scan: refused, untouched.
    let mut changed = std::fs::read(path("b2_copy.jpg")).unwrap();
    changed.extend_from_slice(b"changed");
    std::fs::write(path("b2_copy.jpg"), &changed).unwrap();

    let rep = b
        .delete_files(&[
            id["a2_copy.jpg"],
            id["a3_reencode.jpg"],
            id["b2_copy.jpg"],
            999_999,
            id["a2_copy.jpg"], // a repeat is ignored
        ])
        .unwrap();
    let recycled = b.undo_top_ids();
    let mut deleted = rep.deleted.clone();
    deleted.sort();
    let mut want = vec![id["a2_copy.jpg"], id["a3_reencode.jpg"]];
    want.sort();
    assert_eq!(deleted, want, "{rep:?}");
    assert_eq!(rep.refused.len(), 1, "{rep:?}");
    assert_eq!(rep.refused[0].file_id, id["b2_copy.jpg"]);
    assert_eq!(rep.refused[0].reason, "changed since the scan");
    assert_eq!(rep.failed.len(), 1, "{rep:?}");
    assert_eq!(rep.failed[0].file_id, 999_999);
    assert_eq!(rep.failed[0].message, "unknown file");
    assert_eq!(rep.undo_depth, 1);
    assert_eq!(recycled.len(), 2);
    assert!(!path("a2_copy.jpg").exists());
    assert!(!path("a3_reencode.jpg").exists());
    assert_eq!(std::fs::read(path("b2_copy.jpg")).unwrap(), changed);

    // The deleted files are gone from the results.
    let r2 = b.results().unwrap();
    assert_eq!(r2.undo_depth, 1);
    let present: Vec<u32> = r2.files.iter().map(|f| f.id).collect();
    assert!(!present.contains(&id["a2_copy.jpg"]));
    assert!(!present.contains(&id["a3_reencode.jpg"]));
    assert!(
        r2.groups
            .iter()
            .flat_map(|g| &g.members)
            .all(|m| m.file_id != id["a2_copy.jpg"] && m.file_id != id["a3_reencode.jpg"])
    );
    assert_eq!(r2.groups.len(), 2); // a1 + a4 remain, and b1 + b2

    // Deleting an already deleted file is skipped silently, with no batch.
    let rep2 = b.delete_files(&[id["a2_copy.jpg"]]).unwrap();
    assert!(rep2.deleted.is_empty() && rep2.refused.is_empty() && rep2.failed.is_empty());
    assert_eq!(rep2.undo_depth, 1);

    // Undo brings them back byte-identical.
    let un = b.undo_delete().unwrap();
    let mut restored = un.restored.clone();
    restored.sort();
    assert_eq!(restored, want, "{un:?}");
    assert!(un.failed.is_empty(), "{un:?}");
    assert_eq!(un.undo_depth, 0);
    for (n, bytes) in &before {
        assert_eq!(&std::fs::read(path(n)).unwrap(), bytes, "{n}");
    }
    let r3 = b.results().unwrap();
    assert_eq!(r3.undo_depth, 0);
    let present: Vec<u32> = r3.files.iter().map(|f| f.id).collect();
    assert!(present.contains(&id["a2_copy.jpg"]));
    assert!(present.contains(&id["a3_reencode.jpg"]));
    assert!(b.undo_delete().is_err());

    // Nothing of ours is left in the Recycle Bin.
    let bin = dupshell::recycle_bin_ids().unwrap();
    for r in &recycled {
        assert!(!bin.contains(r), "{r} is still in the Recycle Bin");
    }
}

#[test]
fn cancelled_and_failed_scans_keep_the_previous_result() {
    let _bin = BIN.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture();
    let slow = Arc::new(Slow {
        delay_ms: AtomicUsize::new(0),
    });
    let b = Arc::new(Backend::with_fingerprinter(
        AppPaths::in_dir(&fx.appdata),
        slow.clone(),
    ));
    let first = scan(&b, &fx.images);
    assert_eq!(first.status, ScanStatus::Completed);
    let r1 = b.results().unwrap();
    let id = ids(&r1);
    let rep = b.delete_files(&[id["a2_copy.jpg"]]).unwrap();
    assert_eq!(rep.deleted, vec![id["a2_copy.jpg"]]);
    let recycled = b.undo_top_ids();

    // A slow scan without the cache, cancelled on its first progress.
    slow.delay_ms.store(400, Ordering::SeqCst);
    let (ev, rx) = Events::new();
    let mut req = request(&fx.images);
    req.use_cache = false;
    let sid = b.start_scan(req.clone(), ev.clone()).unwrap().scan_id;
    assert!(b.is_scanning());
    let (ev2, _rx2) = Events::new();
    assert!(b.start_scan(req.clone(), ev2).is_err());
    assert!(b.delete_files(&[id["a1_original.jpg"]]).is_err());
    assert!(b.undo_delete().is_err());
    assert!(b.clear_cache().is_err());
    b.cancel_scan();
    let f = rx.recv_timeout(WAIT).unwrap();
    assert_eq!((f.scan_id, f.status), (sid, ScanStatus::Cancelled));
    assert!(f.summary.is_none());
    let r = b.results().unwrap();
    assert_eq!(r.scan_id, r1.scan_id);
    assert_eq!(r.undo_depth, 1);
    assert!(r.files.iter().all(|f| f.id != id["a2_copy.jpg"]));

    // A scan whose progress sink panics fails, with a message.
    slow.delay_ms.store(0, Ordering::SeqCst);
    let (ev, rx) = Events::new();
    ev.panic_on_progress.store(true, Ordering::SeqCst);
    b.start_scan(req, ev).unwrap();
    let f = rx.recv_timeout(WAIT).unwrap();
    assert_eq!(f.status, ScanStatus::Failed);
    assert!(f.message.is_some_and(|m| !m.is_empty()));
    assert!(!b.is_scanning());
    let r = b.results().unwrap();
    assert_eq!((r.scan_id, r.undo_depth), (r1.scan_id, 1));

    // Undo still works, and empties the bin of our file.
    let un = b.undo_delete().unwrap();
    assert_eq!(un.restored, vec![id["a2_copy.jpg"]], "{un:?}");
    assert!(fx.images.join("a2_copy.jpg").is_file());
    let bin = dupshell::recycle_bin_ids().unwrap();
    assert!(recycled.iter().all(|r| !bin.contains(r)));

    // A completed scan clears the undo history.
    b.delete_files(&[id["a2_copy.jpg"]]).unwrap();
    let recycled = b.undo_top_ids();
    let un = b.undo_delete().unwrap();
    assert_eq!(un.restored.len(), 1);
    assert!(
        recycled
            .iter()
            .all(|r| !dupshell::recycle_bin_ids().unwrap().contains(r))
    );
    b.delete_files(&[id["a2_copy.jpg"]]).unwrap();
    let recycled = b.undo_top_ids();
    let done = scan(&b, &fx.images);
    assert_eq!(done.status, ScanStatus::Completed);
    let r = b.results().unwrap();
    assert_eq!(r.undo_depth, 0);
    // That file is in the bin now with no undo; put it back so the test
    // leaves nothing behind.
    let items: Vec<dupshell::RecycledItem> = recycled
        .iter()
        .map(|rid| dupshell::RecycledItem {
            original: fx.images.join("a2_copy.jpg"),
            recycled_id: rid.clone(),
            size: std::fs::metadata(rid).map(|m| m.len()).unwrap_or(0),
        })
        .collect();
    let out = dupshell::restore(&items);
    assert_eq!(out, vec![dupshell::RestoreOutcome::Restored]);
}
