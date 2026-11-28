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
        query_image: None,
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

/// Writes the search image for picture A: a fresh JPEG of the same picture,
/// outside the scanned folder. Returns its path.
fn search_image(fx: &Fixture) -> PathBuf {
    let dir = fx.images.parent().unwrap().join("query");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("search.jpg");
    let img = common::picture(1, 640, 480);
    let mut f = std::io::BufWriter::new(std::fs::File::create(&path).unwrap());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut f, 88)
        .encode_image(&img)
        .unwrap();
    path
}

fn scan_by_image(b: &Arc<Backend>, folder: &Path, query: &Path) -> ScanFinished {
    let (ev, rx) = Events::new();
    let mut req = request(folder);
    req.query_image = Some(format!("  {}  ", query.to_string_lossy()));
    let id = b.start_scan(req, ev).unwrap().scan_id;
    let f = rx.recv_timeout(WAIT).expect("scan-finished");
    assert_eq!(f.scan_id, id);
    f
}

#[test]
fn find_by_image_finds_picture_a_and_keeps_the_search_image() {
    let _bin = BIN.lock().unwrap_or_else(|p| p.into_inner());
    let fx = fixture();
    let query = search_image(&fx);
    let b = Arc::new(Backend::new(AppPaths::in_dir(&fx.appdata)));

    // Rejections of start_scan.
    let (ev, _rx) = Events::new();
    let mut req = request(&fx.images);
    let missing = fx.images.join("missing.jpg");
    req.query_image = Some(missing.to_string_lossy().into_owned());
    assert_eq!(
        b.start_scan(req.clone(), ev.clone()).unwrap_err(),
        format!(
            "The search image was not found: {}",
            missing.to_string_lossy()
        )
    );
    req.query_image = Some(fx.images.to_string_lossy().into_owned());
    assert_eq!(
        b.start_scan(req, ev).unwrap_err(),
        "Choose an image file to search for."
    );
    assert!(!b.is_scanning());

    let f = scan_by_image(&b, &fx.images, &query);
    assert_eq!(f.status, ScanStatus::Completed, "{:?}", f.message);
    let summary = f.summary.unwrap();
    assert_eq!(summary.scanned, 9);
    assert_eq!(summary.groups, 1);
    assert_eq!(summary.duplicates, 4);

    let r = b.results().unwrap();
    let qid = r.query_file_id.expect("a match");
    assert_eq!(
        r.query_image.as_deref().map(|p| p.to_lowercase()),
        Some(query.to_string_lossy().to_lowercase())
    );
    let g = groups(&r);
    assert_eq!(g.len(), 1);
    assert_eq!(g[0][0], "search.jpg");
    let mut found = g[0][1..].to_vec();
    found.sort();
    assert_eq!(found, GROUP_A.map(String::from).to_vec(), "{g:?}");
    assert!(
        found.contains(&"a4_half.png".to_string()),
        "the resized copy"
    );
    for n in common::UNRELATED.iter().chain(GROUP_B.iter()) {
        assert!(!found.iter().any(|f| f == n), "{n} must not match");
    }
    let id = ids(&r);
    assert_eq!(id["search.jpg"], qid);
    assert_eq!(r.groups[0].members[0].file_id, qid);
    assert!(r.groups[0].members[0].reference);

    // Auto-select: every match, never the search image, whatever the rule.
    for rule in [
        KeepRule::HighestResolution,
        KeepRule::LargestFile,
        KeepRule::Oldest,
    ] {
        let mut sel = b.auto_select(rule, None);
        sel.sort();
        let mut want: Vec<u32> = GROUP_A.iter().map(|n| id[*n]).collect();
        want.sort();
        assert_eq!(sel, want, "{rule:?}");
    }

    // The search image is never deleted.
    let before = std::fs::read(&query).unwrap();
    let rep = b.delete_files(&[qid]).unwrap();
    assert!(rep.deleted.is_empty(), "{rep:?}");
    assert_eq!(rep.refused.len(), 1, "{rep:?}");
    assert_eq!(rep.refused[0].file_id, qid);
    assert_eq!(rep.refused[0].reason, "the search image is kept");
    assert_eq!(rep.undo_depth, 0);
    assert_eq!(std::fs::read(&query).unwrap(), before);

    // Deleting a match (with the search image in the same call) and undo.
    let a2 = id["a2_copy.jpg"];
    let a2_bytes = std::fs::read(fx.images.join("a2_copy.jpg")).unwrap();
    let rep = b.delete_files(&[a2, qid]).unwrap();
    assert_eq!(rep.deleted, vec![a2], "{rep:?}");
    assert_eq!(rep.refused.len(), 1);
    assert!(query.is_file());
    assert!(!fx.images.join("a2_copy.jpg").exists());
    let recycled = b.undo_top_ids();
    let r2 = b.results().unwrap();
    assert_eq!(r2.query_file_id, Some(qid));
    assert_eq!(r2.groups[0].members.len(), 4);
    assert_eq!(r2.groups[0].members[0].file_id, qid);
    let un = b.undo_delete().unwrap();
    assert_eq!(un.restored, vec![a2], "{un:?}");
    assert_eq!(
        std::fs::read(fx.images.join("a2_copy.jpg")).unwrap(),
        a2_bytes
    );
    let bin = dupshell::recycle_bin_ids().unwrap();
    assert!(recycled.iter().all(|r| !bin.contains(r)));
    assert_eq!(b.results().unwrap().groups[0].members.len(), 5);

    // A duplicate scan afterwards has no query fields.
    assert_eq!(scan(&b, &fx.images).status, ScanStatus::Completed);
    let r3 = b.results().unwrap();
    assert_eq!((r3.query_image, r3.query_file_id), (None, None));
    assert_eq!(r3.groups.len(), 2);
}

#[test]
fn drop_image_resolution_and_picked_previews() {
    let fx = fixture();
    let b = Arc::new(Backend::new(AppPaths::in_dir(&fx.appdata)));
    let txt = fx.images.join("notes.txt");
    std::fs::write(&txt, b"not an image").unwrap();
    let s = |p: &Path| p.to_string_lossy().into_owned();
    let a1 = fx.images.join("a1_original.jpg");
    let b1 = fx.images.join("b1_original.png");

    // A folder, a .txt file and a missing image are skipped; the first image wins.
    let picked = b
        .resolve_drop_image(&[
            s(&fx.images),
            s(&txt),
            s(&fx.images.join("missing.jpg")),
            s(&a1),
            s(&b1),
        ])
        .expect("an image");
    assert_eq!(picked.path.to_lowercase(), s(&a1).to_lowercase());
    assert_eq!(picked.name, "a1_original.jpg");
    assert_eq!(picked.folder.to_lowercase(), s(&fx.images).to_lowercase());
    assert!(b.resolve_drop_image(&[s(&fx.images), s(&txt)]).is_none());
    assert!(b.resolve_drop_image(&[]).is_none());
    let json = serde_json::to_value(&picked).unwrap();
    let mut keys: Vec<&String> = json.as_object().unwrap().keys().collect();
    keys.sort();
    assert_eq!(keys, ["folder", "name", "path", "token"]);

    // The preview of the picked image.
    let tok = picked.token;
    let t = b.thumb_now(&format!("/picked/{tok}"), Some("w=200"));
    assert_eq!((t.status, t.content_type), (200, "image/jpeg"));
    assert_eq!(&t.body[..3], &[0xFF, 0xD8, 0xFF]);
    assert!(t.immutable);
    let again = b.thumb_now(&format!("/picked/{tok}"), Some("w=256"));
    assert_eq!(again.body, t.body);
    assert_eq!(
        b.thumb_now(&format!("/picked/{}", tok + 1000), Some("w=200"))
            .status,
        404
    );
    assert_eq!(b.thumb_now(&format!("/picked/{tok}"), None).status, 404);
    assert_eq!(b.thumb_now("/picked/C:%5Cx.jpg", Some("w=200")).status, 404);

    // Tokens are unique, from the scan id counter; a scan id is no token.
    let other = b.register_picked(&b1);
    assert!(other.token > tok);
    let t = b.thumb_now(&format!("/picked/{}", other.token), Some("w=200"));
    // An opaque PNG gets a JPEG thumbnail (DESIGN 10).
    assert_eq!((t.status, t.content_type), (200, "image/jpeg"));
    assert_ne!(t.body, again.body);
    let f = scan(&b, &fx.images);
    assert!(f.scan_id > other.token);
    assert_eq!(
        b.thumb_now(&format!("/picked/{}", f.scan_id), Some("w=200"))
            .status,
        404
    );

    // An undecodable file with an image extension: 415.
    let fake = fx.images.join("broken.jpg");
    std::fs::write(&fake, b"this is no jpeg").unwrap();
    let p = b.register_picked(&fake);
    assert_eq!(
        b.thumb_now(&format!("/picked/{}", p.token), Some("w=200"))
            .status,
        415
    );

    // Only the newest PICKED_CAP tokens stay valid.
    let first = b.register_picked(&a1);
    for _ in 0..dupapp::backend::PICKED_CAP {
        b.register_picked(&a1);
    }
    assert_eq!(
        b.thumb_now(&format!("/picked/{}", first.token), Some("w=200"))
            .status,
        404
    );
}
