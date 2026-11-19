//! Recycle and restore through `IFileOperation`.
//!
//! Both operations queue many items into one `IFileOperation` and run it
//! once, with a progress sink that sees every item. The sink is the guard:
//! - `PreDeleteItem` refuses an item whose flags lack
//!   `TSF_DELETE_RECYCLE_IF_POSSIBLE`, because the shell would delete it
//!   permanently.
//! - `PreMoveItem` (restore) refuses to move onto an existing file.
//!
//! A refusal returns a failure from the `Pre…` callback, which aborts the
//! whole operation. How the work is split into operations around that is
//! described at [`run_rounds`] (see also the probe `probe/shell_recycle.rs`).

use std::cell::RefCell;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use windows::Win32::Foundation::E_ABORT;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FILEOPERATION_FLAGS, FOF_ALLOWUNDO, FOF_NO_UI, FOF_RENAMEONCOLLISION,
    FOFX_RECYCLEONDELETE, FOLDERID_RecycleBinFolder, FileOperation, IEnumShellItems,
    IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem,
    KF_FLAG_DEFAULT, SHCreateItemFromParsingName, SHGetKnownFolderItem, SIGDN, SIGDN_FILESYSPATH,
    TSF_DELETE_RECYCLE_IF_POSSIBLE,
};
use windows::core::{HRESULT, HSTRING, PCWSTR, Ref, implement};

use crate::binlimit::{SystemLookup, precheck};
use crate::sta::file_worker;
use crate::{RecycleOutcome, RecycledItem, RestoreOutcome};

// ---------------------------------------------------------------- helpers

fn display_name(item: &IShellItem, sigdn: SIGDN) -> windows::core::Result<String> {
    // SAFETY: the returned string is owned by us and freed here.
    unsafe {
        let p = item.GetDisplayName(sigdn)?;
        let s = p.to_string();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map_err(|_| windows::core::Error::from(E_ABORT))
    }
}

fn fs_path(item: &IShellItem) -> Option<String> {
    display_name(item, SIGDN_FILESYSPATH).ok()
}

fn key_of(path: &str) -> String {
    path.to_lowercase()
}

fn shell_item(path: &Path) -> windows::core::Result<IShellItem> {
    let name = HSTRING::from(path.as_os_str());
    // SAFETY: `name` lives across the call.
    unsafe { SHCreateItemFromParsingName(&name, None) }
}

fn new_operation(flags: FILEOPERATION_FLAGS) -> windows::core::Result<IFileOperation> {
    // SAFETY: plain COM creation on the STA worker thread.
    unsafe {
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        op.SetOperationFlags(flags)?;
        Ok(op)
    }
}

// ---------------------------------------------------------------- the sink

/// True when the `PreDeleteItem` flags say the item goes to the Recycle
/// Bin. Without `TSF_DELETE_RECYCLE_IF_POSSIBLE` the shell deletes it
/// permanently.
pub(crate) fn would_recycle(flags: u32) -> bool {
    flags & (TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32) != 0
}

/// What the sink saw for one queued item.
#[derive(Debug)]
enum Seen {
    /// The operation finished for the item; the path of the new item.
    Done(Option<String>),
    /// The sink refused the item before the shell touched it.
    Refused(String),
    /// The target already exists (restore).
    Conflict,
    /// The shell reported a failure for the item.
    Failed(String),
}

struct SinkState {
    /// Lower-cased source path → index in `seen`.
    keys: HashMap<String, usize>,
    /// Restore only: the destination of each item.
    dest: Vec<Option<PathBuf>>,
    seen: Vec<Option<Seen>>,
    /// The item of the last `Pre…` callback, for a `Post…` callback whose
    /// item cannot be matched by path.
    current: Option<usize>,
    /// Items are processed in queue order; the first one without a result.
    cursor: usize,
    refused_any: bool,
}

impl SinkState {
    fn new(keys: HashMap<String, usize>, n: usize) -> SinkState {
        SinkState {
            keys,
            dest: vec![None; n],
            seen: (0..n).map(|_| None).collect(),
            current: None,
            cursor: 0,
            refused_any: false,
        }
    }

    fn index_of(&self, item: Option<&IShellItem>) -> Option<usize> {
        item.and_then(fs_path)
            .and_then(|p| self.keys.get(&key_of(&p)).copied())
    }

    fn pre(&mut self, item: Option<&IShellItem>) -> Option<usize> {
        while self.cursor < self.seen.len() && self.seen[self.cursor].is_some() {
            self.cursor += 1;
        }
        let idx = self
            .index_of(item)
            .or((self.cursor < self.seen.len()).then_some(self.cursor));
        self.current = idx;
        idx
    }

    fn post(&mut self, item: Option<&IShellItem>, hr: HRESULT, newly: Option<&IShellItem>) {
        let Some(idx) = self.index_of(item).or(self.current) else {
            return;
        };
        if self.seen[idx].is_some() {
            return;
        }
        self.seen[idx] = Some(if hr.is_err() {
            Seen::Failed(windows::core::Error::from(hr).to_string())
        } else {
            Seen::Done(newly.and_then(fs_path))
        });
    }

    fn refuse(&mut self, idx: usize, what: Seen) -> windows::core::Result<()> {
        self.seen[idx] = Some(what);
        self.refused_any = true;
        Err(E_ABORT.into())
    }
}

#[implement(IFileOperationProgressSink)]
struct Sink {
    st: Rc<RefCell<SinkState>>,
}

#[allow(non_snake_case)]
impl IFileOperationProgressSink_Impl for Sink_Impl {
    fn StartOperations(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn FinishOperations(&self, _hr: HRESULT) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreRenameItem(
        &self,
        _f: u32,
        _i: Ref<IShellItem>,
        _n: &PCWSTR,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostRenameItem(
        &self,
        _f: u32,
        _i: Ref<IShellItem>,
        _n: &PCWSTR,
        _hr: HRESULT,
        _c: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreMoveItem(
        &self,
        _flags: u32,
        item: Ref<IShellItem>,
        _dest: Ref<IShellItem>,
        _name: &PCWSTR,
    ) -> windows::core::Result<()> {
        let mut st = self.st.borrow_mut();
        let Some(idx) = st.pre(item.as_ref()) else {
            return Ok(());
        };
        let target = st.dest[idx].clone();
        match target {
            // Never overwrite: a file that appeared since the check ends the
            // move of this item here.
            Some(t) if std::fs::symlink_metadata(&t).is_ok() => st.refuse(idx, Seen::Conflict),
            Some(_) => Ok(()),
            None => st.refuse(idx, Seen::Refused("move not requested by dupshell".into())),
        }
    }
    fn PostMoveItem(
        &self,
        _flags: u32,
        item: Ref<IShellItem>,
        _dest: Ref<IShellItem>,
        _name: &PCWSTR,
        hr: HRESULT,
        newly: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        self.st.borrow_mut().post(item.as_ref(), hr, newly.as_ref());
        Ok(())
    }
    fn PreCopyItem(
        &self,
        _f: u32,
        _i: Ref<IShellItem>,
        _d: Ref<IShellItem>,
        _n: &PCWSTR,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostCopyItem(
        &self,
        _f: u32,
        _i: Ref<IShellItem>,
        _d: Ref<IShellItem>,
        _n: &PCWSTR,
        _hr: HRESULT,
        _c: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreDeleteItem(&self, flags: u32, item: Ref<IShellItem>) -> windows::core::Result<()> {
        let mut st = self.st.borrow_mut();
        let idx = st.pre(item.as_ref());
        if trace_enabled() {
            let p = item.as_ref().and_then(fs_path).unwrap_or_default();
            eprintln!("dupshell: PreDeleteItem flags 0x{flags:x} {p}");
        }
        if would_recycle(flags) {
            return Ok(());
        }
        // The shell would delete this item permanently. Refuse it, always,
        // even if it cannot be matched to a request.
        match idx {
            Some(i) => st.refuse(
                i,
                Seen::Refused(
                    "no Recycle Bin for this item: it would be deleted permanently".into(),
                ),
            ),
            None => Err(E_ABORT.into()),
        }
    }
    fn PostDeleteItem(
        &self,
        _flags: u32,
        item: Ref<IShellItem>,
        hr: HRESULT,
        newly: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        self.st.borrow_mut().post(item.as_ref(), hr, newly.as_ref());
        Ok(())
    }
    fn PreNewItem(&self, _f: u32, _d: Ref<IShellItem>, _n: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostNewItem(
        &self,
        _f: u32,
        _d: Ref<IShellItem>,
        _n: &PCWSTR,
        _t: &PCWSTR,
        _a: u32,
        _hr: HRESULT,
        _i: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn UpdateProgress(&self, _total: u32, _done: u32) -> windows::core::Result<()> {
        Ok(())
    }
    fn ResetTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
}

/// `DUPSHELL_TRACE=1` prints one line per `IFileOperation` to stderr (used
/// by the probe to show how a refusal affects the rest of a batch).
fn trace_enabled() -> bool {
    std::env::var_os("DUPSHELL_TRACE").is_some_and(|v| v == "1")
}

/// Queues one item into an operation.
type QueueFn<'a> = Box<dyn Fn(&IFileOperation) -> windows::core::Result<()> + 'a>;

/// One queued item of an operation.
struct Job<'a> {
    /// The source as the sink will see it (lower-cased file-system path).
    key: String,
    /// The volume of the item (see [`volume_of`]).
    volume: String,
    /// Restore only: the destination path.
    dest: Option<PathBuf>,
    /// Queues the item into the operation.
    queue: QueueFn<'a>,
}

/// The volume of a path: the drive (`c:`) or the UNC share
/// (`\\server\share`), lower-cased. Items of different volumes never share
/// an operation, so one drive without a Recycle Bin cannot affect another.
pub(crate) fn volume_of(path: &Path) -> String {
    match path.components().next() {
        Some(std::path::Component::Prefix(p)) => p.as_os_str().to_string_lossy().to_lowercase(),
        _ => String::new(),
    }
}

/// Run `jobs` and return one result per job.
///
/// The probe showed that the shell decides "recycle or delete permanently"
/// for a whole operation: one item without a Recycle Bin makes
/// `PreDeleteItem` report every item of that operation without
/// `TSF_DELETE_RECYCLE_IF_POSSIBLE`, from the first item on, and the refusal
/// aborts the operation before anything is deleted. So:
/// - jobs are grouped by volume, one operation per group;
/// - a refusal in an operation of several items is not conclusive for the
///   refused item: the items still without a result are split in two
///   halves and each half runs again, down to single items, where a
///   refusal is conclusive;
/// - a conflict (restore) is conclusive; the rest runs again unsplit;
/// - an item left without a result for any other reason is failed.
fn run_rounds(flags: FILEOPERATION_FLAGS, jobs: &[Job<'_>]) -> Vec<Seen> {
    let mut out: Vec<Option<Seen>> = (0..jobs.len()).map(|_| None).collect();
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    for (i, j) in jobs.iter().enumerate() {
        match groups.iter_mut().find(|(v, _)| *v == j.volume) {
            Some((_, g)) => g.push(i),
            None => groups.push((j.volume.clone(), vec![i])),
        }
    }
    let mut queue: std::collections::VecDeque<Vec<usize>> =
        groups.into_iter().map(|(_, g)| g).collect();
    while let Some(pending) = queue.pop_front() {
        let (seen, refused_any, op_error) = run_once(flags, jobs, &pending);
        let single = pending.len() == 1;
        let mut rest = Vec::new();
        let mut inconclusive = false;
        for (slot, s) in pending.iter().zip(seen) {
            match s {
                Some(Seen::Refused(_)) if !single => {
                    inconclusive = true;
                    rest.push(*slot);
                }
                Some(s) => out[*slot] = Some(s),
                None if refused_any => rest.push(*slot),
                None => {
                    out[*slot] = Some(Seen::Failed(match &op_error {
                        Some(e) => format!("not processed: {e}"),
                        None => "not processed by the shell".into(),
                    }))
                }
            }
        }
        if trace_enabled() {
            eprintln!(
                "dupshell: operation over {} items: {} settled, {} to run again, refusal: {}, PerformOperations: {}",
                pending.len(),
                pending.len() - rest.len(),
                rest.len(),
                refused_any,
                op_error.as_deref().unwrap_or("ok")
            );
        }
        if rest.is_empty() {
            continue;
        }
        if inconclusive && rest.len() > 1 {
            let back = rest.split_off(rest.len() / 2);
            queue.push_front(back);
            queue.push_front(rest);
        } else {
            // `rest` is smaller than `pending` (a conflict settled an item),
            // or it is one item that is now tried alone.
            queue.push_front(rest);
        }
    }
    out.into_iter()
        .map(|s| s.unwrap_or(Seen::Failed("no result".into())))
        .collect()
}

/// One `IFileOperation` over `pending` (indices into `jobs`).
fn run_once(
    flags: FILEOPERATION_FLAGS,
    jobs: &[Job<'_>],
    pending: &[usize],
) -> (Vec<Option<Seen>>, bool, Option<String>) {
    let n = pending.len();
    let mut keys = HashMap::with_capacity(n);
    for (i, &j) in pending.iter().enumerate() {
        keys.entry(jobs[j].key.clone()).or_insert(i);
    }
    let state = Rc::new(RefCell::new(SinkState::new(keys, n)));
    for (i, &j) in pending.iter().enumerate() {
        state.borrow_mut().dest[i] = jobs[j].dest.clone();
    }
    let op = match new_operation(flags) {
        Ok(op) => op,
        Err(e) => {
            let msg = format!("IFileOperation: {e}");
            return (
                (0..n).map(|_| Some(Seen::Failed(msg.clone()))).collect(),
                false,
                None,
            );
        }
    };
    let sink: IFileOperationProgressSink = Sink { st: state.clone() }.into();
    // SAFETY: COM calls on the STA worker; the sink is unadvised below.
    let cookie = match unsafe { op.Advise(&sink) } {
        Ok(c) => c,
        Err(e) => {
            let msg = format!("IFileOperation::Advise: {e}");
            return (
                (0..n).map(|_| Some(Seen::Failed(msg.clone()))).collect(),
                false,
                None,
            );
        }
    };
    let mut queued = 0usize;
    for (i, &j) in pending.iter().enumerate() {
        match (jobs[j].queue)(&op) {
            Ok(()) => queued += 1,
            Err(e) => state.borrow_mut().seen[i] = Some(Seen::Failed(e.to_string())),
        }
    }
    let mut op_error = None;
    if queued > 0 {
        // SAFETY: see above.
        if let Err(e) = unsafe { op.PerformOperations() } {
            op_error = Some(e.to_string());
        }
    }
    // SAFETY: see above.
    let _ = unsafe { op.Unadvise(cookie) };
    drop(op);
    drop(sink);
    let st = Rc::try_unwrap(state)
        .map(RefCell::into_inner)
        .unwrap_or_else(|rc| {
            let mut b = rc.borrow_mut();
            SinkState {
                keys: HashMap::new(),
                dest: Vec::new(),
                seen: std::mem::take(&mut b.seen),
                current: None,
                cursor: 0,
                refused_any: b.refused_any,
            }
        });
    (st.seen, st.refused_any, op_error)
}

// ---------------------------------------------------------------- recycle

const RECYCLE_FLAGS: FILEOPERATION_FLAGS =
    FILEOPERATION_FLAGS(FOF_NO_UI.0 | FOF_ALLOWUNDO.0 | FOFX_RECYCLEONDELETE.0);

/// Move `paths` to the Recycle Bin, never deleting anything permanently.
///
/// Returns one outcome per input path, in input order. An item the shell
/// would delete permanently (no Recycle Bin on its drive, a network path, a
/// file too big for the bin) is [`RecycleOutcome::Refused`] and left
/// untouched; so is a folder. Two checks decide this: a pre-check against
/// the volume's bin settings (`NukeOnDelete`, 90 % of `MaxCapacity`, else
/// 1 GiB), then the `PreDeleteItem` flags. A missing file is
/// `Failed("not found")`. No dialog can appear. The work runs in batches
/// on the crate's STA thread; this call blocks until it is done.
pub fn recycle(paths: &[PathBuf]) -> Vec<RecycleOutcome> {
    let mut out: Vec<Option<RecycleOutcome>> = (0..paths.len()).map(|_| None).collect();
    // (input index, absolute path, size)
    let mut todo: Vec<(usize, PathBuf, u64)> = Vec::new();
    let mut first: HashMap<String, usize> = HashMap::new();
    let mut bins = SystemLookup::new();
    for (i, p) in paths.iter().enumerate() {
        let full = match std::path::absolute(p) {
            Ok(f) => f,
            Err(e) => {
                out[i] = Some(RecycleOutcome::Failed(format!("bad path: {e}")));
                continue;
            }
        };
        match std::fs::symlink_metadata(&full) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                out[i] = Some(RecycleOutcome::Failed("not found".into()));
                continue;
            }
            Err(e) => {
                out[i] = Some(RecycleOutcome::Failed(e.to_string()));
                continue;
            }
            Ok(m) if m.is_dir() => {
                out[i] = Some(RecycleOutcome::Refused("is a folder, not a file".into()));
                continue;
            }
            Ok(m) => match first.entry(key_of(&full.to_string_lossy())) {
                Entry::Occupied(_) => {
                    out[i] = Some(RecycleOutcome::Failed(
                        "duplicate path in this request".into(),
                    ));
                }
                Entry::Vacant(v) => {
                    v.insert(i);
                    // The pre-check: a file the shell would delete
                    // permanently despite the PreDeleteItem flags is never
                    // queued (see binlimit).
                    match precheck(&full, m.len(), &mut |p| bins.get(p)) {
                        Ok(()) => todo.push((i, full, m.len())),
                        Err(why) => out[i] = Some(RecycleOutcome::Refused(why)),
                    }
                }
            },
        }
    }
    if !todo.is_empty() {
        let work: Vec<(PathBuf, u64)> = todo.iter().map(|(_, p, s)| (p.clone(), *s)).collect();
        let results = file_worker().and_then(|w| w.run(move || recycle_on_sta(&work)));
        match results {
            Ok(rs) => {
                for ((i, _, _), r) in todo.iter().zip(rs) {
                    out[*i] = Some(r);
                }
            }
            Err(e) => {
                for (i, _, _) in &todo {
                    out[*i] = Some(RecycleOutcome::Failed(e.clone()));
                }
            }
        }
    }
    out.into_iter()
        .map(|o| o.unwrap_or(RecycleOutcome::Failed("no result".into())))
        .collect()
}

fn recycle_on_sta(work: &[(PathBuf, u64)]) -> Vec<RecycleOutcome> {
    let jobs: Vec<Job<'_>> = work
        .iter()
        .map(|(path, _)| Job {
            key: key_of(&path.to_string_lossy()),
            volume: volume_of(path),
            dest: None,
            queue: Box::new(move |op: &IFileOperation| {
                let item = shell_item(path)?;
                // SAFETY: COM call on the STA worker.
                unsafe { op.DeleteItem(&item, None) }
            }),
        })
        .collect();
    let seen = run_rounds(RECYCLE_FLAGS, &jobs);
    work.iter()
        .zip(seen)
        .map(|((path, size), s)| match s {
            Seen::Done(Some(id)) => RecycleOutcome::Recycled(RecycledItem {
                original: path.clone(),
                recycled_id: id,
                size: *size,
            }),
            Seen::Done(None) => {
                if std::fs::symlink_metadata(path).is_ok() {
                    RecycleOutcome::Failed(
                        "the shell reported no Recycle Bin item; the file is still there".into(),
                    )
                } else {
                    // Must not happen: PreDeleteItem refuses every item that
                    // would not be recycled. Say so loudly if it does.
                    RecycleOutcome::Failed(
                        "deleted, but the shell reported no Recycle Bin item".into(),
                    )
                }
            }
            Seen::Refused(why) => RecycleOutcome::Refused(why),
            Seen::Conflict => RecycleOutcome::Failed("unexpected conflict".into()),
            Seen::Failed(why) => RecycleOutcome::Failed(why),
        })
        .collect()
}

// ---------------------------------------------------------------- restore

const RESTORE_FLAGS: FILEOPERATION_FLAGS =
    FILEOPERATION_FLAGS(FOF_NO_UI.0 | FOF_RENAMEONCOLLISION.0);

/// Enumerate the Recycle Bin: lower-cased `$R…` path → (item, path).
fn bin_items() -> windows::core::Result<HashMap<String, (IShellItem, String)>> {
    let mut map = HashMap::new();
    // SAFETY: COM calls on the STA worker.
    unsafe {
        let bin: IShellItem =
            SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None)?;
        let items: IEnumShellItems = bin.BindToHandler(None, &BHID_EnumItems)?;
        loop {
            let mut buf: [Option<IShellItem>; 64] = std::array::from_fn(|_| None);
            let mut got = 0u32;
            let r = items.Next(&mut buf, Some(&mut got));
            for it in buf.into_iter().take(got as usize).flatten() {
                if let Some(p) = fs_path(&it) {
                    map.insert(key_of(&p), (it, p));
                }
            }
            r?;
            if (got as usize) < 64 {
                break;
            }
        }
    }
    Ok(map)
}

/// List the file-system paths (`$R…`) of every item in the Recycle Bin, as
/// [`RecycledItem::recycled_id`] spells them. For checks and diagnostics.
pub fn recycle_bin_ids() -> Result<Vec<String>, String> {
    file_worker()?.run(|| {
        bin_items()
            .map(|m| m.into_values().map(|(_, p)| p).collect())
            .map_err(|e| format!("Recycle Bin: {e}"))
    })?
}

/// Put back exactly the given recycled items, never overwriting anything.
///
/// Returns one outcome per item, in input order. An item whose original
/// path is taken is [`RestoreOutcome::Conflict`] and stays in the Recycle
/// Bin; an item no longer in the bin is [`RestoreOutcome::NotInBin`]. Items
/// are restored through the Recycle Bin shell folder, so no ghost entry
/// stays behind. A missing original folder is created again. No dialog can
/// appear.
pub fn restore(items: &[RecycledItem]) -> Vec<RestoreOutcome> {
    if items.is_empty() {
        return Vec::new();
    }
    let work = items.to_vec();
    let n = work.len();
    file_worker()
        .and_then(|w| w.run(move || restore_on_sta(&work)))
        .unwrap_or_else(|e| vec![RestoreOutcome::Failed(e); n])
}

/// The `$I…` metadata file that belongs to the recycled item `$R…`, if
/// `recycled_id` has that shape (a `$R` name inside a `$Recycle.Bin`
/// folder).
pub(crate) fn metadata_path(recycled_id: &str) -> Option<PathBuf> {
    let r = Path::new(recycled_id);
    let name = r.file_name()?.to_str()?;
    let rest = name.strip_prefix("$R")?;
    let in_bin = r.ancestors().any(|a| {
        a.file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("$Recycle.Bin"))
    });
    in_bin.then(|| r.with_file_name(format!("$I{rest}")))
}

/// Remove the `$I…` file of an item that is back at its original path.
///
/// The probe showed that the shell leaves it behind after a restore, both
/// through `IFileOperation::MoveItem` on the Recycle Bin item and through
/// the item's own "undelete" verb. Only called after the `$R…` file is gone
/// and the original is back, so the file names nothing in the bin any more.
/// A failure only leaves that orphan behind, so it is ignored.
fn remove_orphan_metadata(recycled_id: &str) {
    if let Some(i) = metadata_path(recycled_id)
        && !Path::new(recycled_id).exists()
    {
        let _ = std::fs::remove_file(i);
    }
}

fn restore_on_sta(items: &[RecycledItem]) -> Vec<RestoreOutcome> {
    let bin = match bin_items() {
        Ok(b) => b,
        Err(e) => return vec![RestoreOutcome::Failed(format!("Recycle Bin: {e}")); items.len()],
    };
    let mut out: Vec<Option<RestoreOutcome>> = (0..items.len()).map(|_| None).collect();
    let mut todo: Vec<(usize, IShellItem, IShellItem, HSTRING)> = Vec::new();
    let mut taken: HashSet<String> = HashSet::new();
    for (i, it) in items.iter().enumerate() {
        let key = key_of(&it.recycled_id);
        let Some((bin_item, _)) = bin.get(&key) else {
            out[i] = Some(RestoreOutcome::NotInBin);
            continue;
        };
        if !taken.insert(key) {
            out[i] = Some(RestoreOutcome::Failed(
                "duplicate item in this request".into(),
            ));
            continue;
        }
        if std::fs::symlink_metadata(&it.original).is_ok() {
            out[i] = Some(RestoreOutcome::Conflict);
            continue;
        }
        let (Some(parent), Some(name)) = (it.original.parent(), it.original.file_name()) else {
            out[i] = Some(RestoreOutcome::Failed(
                "the original path has no folder".into(),
            ));
            continue;
        };
        if let Err(e) = std::fs::create_dir_all(parent) {
            out[i] = Some(RestoreOutcome::Failed(format!(
                "cannot create {}: {e}",
                parent.display()
            )));
            continue;
        }
        match shell_item(parent) {
            Ok(folder) => todo.push((i, bin_item.clone(), folder, HSTRING::from(name))),
            Err(e) => out[i] = Some(RestoreOutcome::Failed(format!("{}: {e}", parent.display()))),
        }
    }
    let jobs: Vec<Job<'_>> = todo
        .iter()
        .map(|(i, bin_item, folder, name)| Job {
            key: key_of(&items[*i].recycled_id),
            volume: volume_of(&items[*i].original),
            dest: Some(items[*i].original.clone()),
            queue: Box::new(move |op: &IFileOperation| {
                // SAFETY: COM call on the STA worker.
                unsafe { op.MoveItem(bin_item, folder, name, None) }
            }),
        })
        .collect();
    let seen = run_rounds(RESTORE_FLAGS, &jobs);
    for ((i, _, _, _), s) in todo.iter().zip(seen) {
        let it = &items[*i];
        out[*i] = Some(match s {
            Seen::Done(newly) => {
                let back = std::fs::symlink_metadata(&it.original).is_ok();
                let in_bin = Path::new(&it.recycled_id).exists();
                let same = newly
                    .as_deref()
                    .is_none_or(|p| key_of(p) == key_of(&it.original.to_string_lossy()));
                match (back, in_bin, same) {
                    (true, false, true) => {
                        remove_orphan_metadata(&it.recycled_id);
                        RestoreOutcome::Restored
                    }
                    (_, _, false) => RestoreOutcome::Failed(format!(
                        "restored under another name: {}",
                        newly.unwrap_or_default()
                    )),
                    _ => RestoreOutcome::Failed(
                        "the shell reported success, but the file is not back".into(),
                    ),
                }
            }
            Seen::Conflict => RestoreOutcome::Conflict,
            Seen::Refused(why) | Seen::Failed(why) => RestoreOutcome::Failed(why),
        });
    }
    out.into_iter()
        .map(|o| o.unwrap_or(RestoreOutcome::Failed("no result".into())))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{metadata_path, volume_of, would_recycle};
    use std::path::{Path, PathBuf};

    #[test]
    fn the_recycle_flag_decides() {
        // Flags seen by the probe: 0x282 on a local drive, 0x202 on \\localhost\C$.
        assert!(would_recycle(0x282));
        assert!(!would_recycle(0x202));
        assert!(!would_recycle(0));
    }

    #[test]
    fn volumes_separate_drives_and_shares() {
        assert_eq!(volume_of(Path::new(r"C:\a\b.jpg")), "c:");
        assert_eq!(
            volume_of(Path::new(r"c:\x.jpg")),
            volume_of(Path::new(r"C:\y\z.jpg"))
        );
        assert_eq!(
            volume_of(Path::new(r"\\localhost\C$\a.jpg")),
            r"\\localhost\c$"
        );
        assert_ne!(
            volume_of(Path::new(r"\\localhost\C$\a.jpg")),
            volume_of(Path::new(r"C:\a.jpg"))
        );
        assert_ne!(
            volume_of(Path::new(r"D:\a.jpg")),
            volume_of(Path::new(r"C:\a.jpg"))
        );
    }

    #[test]
    fn metadata_path_only_for_recycle_bin_items() {
        assert_eq!(
            metadata_path(r"C:\$Recycle.Bin\S-1-5-21-1\$RAB12CD.jpg"),
            Some(PathBuf::from(r"C:\$Recycle.Bin\S-1-5-21-1\$IAB12CD.jpg"))
        );
        assert_eq!(metadata_path(r"C:\pics\$RAB12CD.jpg"), None);
        assert_eq!(metadata_path(r"C:\$Recycle.Bin\S-1-5-21-1\photo.jpg"), None);
    }
}
