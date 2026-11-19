// App entry: state, sidebar, scan, results, selection, delete and undo.
import { api, onScanProgress, onScanFinished, onDragDrop, errText, isMock, backendMissing } from "./api.js";
import { el, icon, elidePath, fmtBytes, fmtInt, fmtMs, fmtDuration, plural, KEEP_RULES } from "./util.js";
import { toast, toastError, openMenu, menuOpen, openDialog, dialogOpen, confirmDialog, openPopover } from "./ui.js";
import { ResultsList } from "./results.js";
import { openViewer, viewerOpen, refreshViewer, closeViewer } from "./viewer.js";

const $ = (id) => document.getElementById(id);

const S = {
  settings: null,
  folders: [],
  scanning: false,
  scanId: null,        // id of the running scan
  progress: null,
  result: null,        // the full ScanResult, kept locally
  fileById: new Map(),
  deleted: new Set(),  // file ids sent to the Recycle Bin
  marked: new Set(),   // file ids marked for deletion
  undoDepth: 0,
  filter: "",
  groups: [],          // view groups after filter and sort
  outcome: null,       // { status, message, summary } of the last finished scan
  busy: false,
};

// ---------- view model ----------
const isMarked = (id) => S.marked.has(id);

function presentOf(g) { return g.members.filter((m) => !S.deleted.has(m.fileId)); }

function viewGroup(g, present) {
  let sum = 0;
  for (const m of present) sum += S.fileById.get(m.fileId).size;
  const keeper = S.fileById.get(present[0].fileId).size; // the reference, or the best remaining copy
  let minMatch = 100, allExact = true;
  for (const m of present) { if (m.match < minMatch) minMatch = m.match; if (!m.exact) allExact = false; }
  return { g, present, reclaimable: sum - keeper, minMatch, allExact };
}

// All groups with at least two present members (no filter).
function liveGroups() {
  const out = [];
  if (!S.result) return out;
  for (const g of S.result.groups) {
    const p = presentOf(g);
    if (p.length >= 2) out.push(viewGroup(g, p));
  }
  return out;
}

const collator = new Intl.Collator(undefined, { sensitivity: "base", numeric: true });
function rebuildGroups({ keepScroll = false } = {}) {
  let gs = liveGroups();
  S.live = gs;
  const q = S.filter.trim().toLowerCase();
  if (q) gs = gs.filter((vg) => vg.present.some((m) => S.fileById.get(m.fileId).path.toLowerCase().includes(q)));
  const sort = S.settings.groupSort;
  const path0 = (vg) => S.fileById.get(vg.present[0].fileId).path;
  const cmp = {
    reclaimable: (a, b) => b.reclaimable - a.reclaimable || a.g.id - b.g.id,
    count: (a, b) => b.present.length - a.present.length || b.reclaimable - a.reclaimable || a.g.id - b.g.id,
    match: (a, b) => b.minMatch - a.minMatch || b.reclaimable - a.reclaimable || a.g.id - b.g.id,
    path: (a, b) => collator.compare(path0(a), path0(b)) || a.g.id - b.g.id,
  }[sort] || ((a, b) => b.reclaimable - a.reclaimable);
  gs.sort(cmp);
  S.groups = gs;
  list.setData(gs, { keepScroll });
  $("resNoMatch").hidden = !(q && gs.length === 0 && S.live.length > 0);
  renderSummary();
  renderSelection();
}

function loadResult(r) {
  S.result = r;
  S.undoDepth = r.undoDepth ?? 0;
  S.fileById = new Map(r.files.map((f) => [f.id, f]));
  S.deleted.clear();
  S.marked.clear();
  if (r.folders?.length && !S.folders.length) S.folders = [...r.folders];
}

// ---------- the results list ----------
const list = new ResultsList($("resScroll"), $("resSpacer"), {
  fileById: S.fileById,
  isMarked,
  scanId: () => S.result?.scanId ?? 0,
  onToggle: (id) => toggleMark(id),
  onKeepBest: (vg) => { setMarks(vg.present.slice(1).map((m) => m.fileId), vg.present.map((m) => m.fileId)); },
  onClearGroup: (vg) => { setMarks([], vg.present.map((m) => m.fileId)); },
  onAction: (act, id) => fileAction(act, id),
  onContext: (id, x, y) => contextMenu(id, x, y),
});
Object.defineProperty(list.m, "fileById", { get: () => S.fileById });

function toggleMark(id) {
  if (S.marked.has(id)) S.marked.delete(id); else S.marked.add(id);
  afterMarks();
}
// Within `scope`, mark exactly `ids`.
function setMarks(ids, scope) {
  for (const id of scope) S.marked.delete(id);
  for (const id of ids) S.marked.add(id);
  afterMarks();
}
function afterMarks() {
  list.refreshMarks();
  renderSelection();
  refreshViewer();
}
function groupOfFile(id) {
  const loc = list.loc.get(id);
  if (loc) return S.groups[loc[0]];
  return S.live?.find((vg) => vg.present.some((m) => m.fileId === id)) || null;
}

async function fileAction(act, id) {
  try {
    if (act === "open") await api.openFile(id);
    else if (act === "reveal") await api.revealFile(id);
    else if (act === "copy") { await api.copyText(S.fileById.get(id).path); toast({ title: "Path copied", sub: S.fileById.get(id).path, timeout: 3000 }); }
    else if (act === "view") showViewer(id);
  } catch (e) { toastError(act === "copy" ? "Could not copy the path" : "Could not open the file", errText(e)); }
}

function contextMenu(id, x, y) {
  const marked = S.marked.has(id);
  openMenu(x, y, [
    { label: "Open", icon: "open", run: () => fileAction("open", id) },
    { label: "Show in Explorer", icon: "reveal", run: () => fileAction("reveal", id) },
    { label: "Copy path", icon: "copy", run: () => fileAction("copy", id) },
    { label: "View larger", icon: "view", run: () => fileAction("view", id) },
    "-",
    { label: marked ? "Unmark" : "Mark for deletion", icon: marked ? "undo" : "trash", danger: !marked, run: () => toggleMark(id) },
    { label: "Keep this one", icon: "check", run: () => {
      const vg = groupOfFile(id);
      if (vg) setMarks(vg.present.map((m) => m.fileId).filter((f) => f !== id), vg.present.map((m) => m.fileId));
    } },
  ]);
}

function showViewer(id) {
  const vg = groupOfFile(id);
  if (!vg) return;
  openViewer({
    group: vg, fileId: id, fileById: S.fileById, isMarked, scanId: () => S.result.scanId,
    onToggle: (fid) => toggleMark(fid),
    onOpen: (fid) => fileAction("open", fid),
    onReveal: (fid) => fileAction("reveal", fid),
    onClose: (fid) => list.focusFile(fid),
  });
}

// ---------- summary and selection bar ----------
function renderSummary() {
  const box = $("resSummary");
  if (!S.result) { box.replaceChildren(); return; }
  const live = S.live || [];
  let dups = 0, recl = 0;
  for (const vg of live) { dups += vg.present.length - 1; recl += vg.reclaimable; }
  const sm = S.result.summary;
  const stat = (v, label, big) => el("span", { class: `stat${big ? " big" : ""}` }, el("b", { text: v }), label);
  const meta = el("span", { class: "meta" });
  const parts = [`${fmtInt(sm.scanned)} images scanned in ${fmtMs(sm.elapsedMs)}`];
  if (sm.skipped) parts.push(`${fmtInt(sm.skipped)} online-only skipped`);
  meta.append(parts.join(", "));
  if (S.result.errorCount) {
    meta.append(", ");
    meta.append(el("button", { class: "link-btn", type: "button", text: `${plural(S.result.errorCount, "file", "files")} could not be read`, onclick: showErrors }));
  }
  const nodes = [
    stat(fmtBytes(recl), "reclaimable", true),
    stat(fmtInt(live.length), live.length === 1 ? "group" : "groups"),
    stat(fmtInt(dups), dups === 1 ? "duplicate" : "duplicates"),
  ];
  if (S.filter.trim() && S.groups.length !== live.length) nodes.push(el("span", { class: "stat" }, `Showing ${fmtInt(S.groups.length)} of them`));
  box.replaceChildren(...nodes, meta);
}

function markedInfo() {
  let n = 0, bytes = 0;
  const groups = new Set();
  for (const id of S.marked) {
    if (S.deleted.has(id)) continue;
    const f = S.fileById.get(id);
    if (!f) continue;
    n++; bytes += f.size;
  }
  for (const vg of S.live || []) if (vg.present.some((m) => S.marked.has(m.fileId))) groups.add(vg.g.id);
  return { n, bytes, groups: groups.size };
}

function renderSelection() {
  const { n, bytes, groups } = markedInfo();
  const t = $("selText");
  t.classList.toggle("has", n > 0);
  if (n) t.replaceChildren(el("b", { text: plural(n, "file", "files") }), ` marked in ${plural(groups, "group", "groups")}, `, el("b", { text: fmtBytes(bytes) }));
  else t.replaceChildren("Nothing marked. Tick the copies to remove, or use Auto-select.");
  const del = $("deleteBtn");
  del.replaceChildren(icon("trash", "ic-sm"), n ? `Delete ${plural(n, "file", "files")} (${fmtBytes(bytes)}) to Recycle Bin` : "Delete to Recycle Bin");
  if (S.busy === "delete") del.replaceChildren(`Moving ${plural(n, "file", "files")} to the Recycle Bin…`);
  del.disabled = n === 0 || !!S.busy || S.scanning;
  $("clearSelBtn").disabled = n === 0;
  const u = $("undoBtn");
  u.hidden = S.undoDepth === 0;
  u.replaceChildren(icon("undo", "ic-sm"), `Undo delete${S.undoDepth > 1 ? ` (${S.undoDepth})` : ""}`);
  u.title = `Restore the last batch from the Recycle Bin (Ctrl+Z). ${plural(S.undoDepth, "batch", "batches")} can be undone.`;
  u.disabled = S.busy || S.scanning;
}

// ---------- delete and undo ----------
async function startDelete() {
  if (S.busy || S.scanning || viewerOpen()) return;
  const ids = [...S.marked].filter((id) => !S.deleted.has(id) && S.fileById.has(id));
  if (!ids.length) return;
  const { bytes, groups } = markedInfo();
  let wiped = 0;
  for (const vg of S.live) if (vg.present.every((m) => S.marked.has(m.fileId))) wiped++;
  let extra = null;
  if (wiped) {
    const cb = el("input", { type: "checkbox" });
    const node = el("div", { class: "warnbox" },
      el("p", null, el("b", { text: `In ${plural(wiped, "group", "groups")}, every copy is marked.` }),
        " Those pictures will be gone from these folders completely, not just their duplicates."),
      el("label", { class: "check" }, cb, el("span", { class: "box", "aria-hidden": "true" }), el("span", { text: `Also delete every copy in ${wiped === 1 ? "that group" : `those ${fmtInt(wiped)} groups`}` })));
    extra = { node, bind: (ok) => { ok.disabled = true; cb.addEventListener("change", () => { ok.disabled = !cb.checked; }); } };
  }
  const ok = await confirmDialog({
    title: `Delete ${plural(ids.length, "file", "files")} to the Recycle Bin?`,
    body: [
      el("p", null, `${plural(ids.length, "file", "files")}, ${fmtBytes(bytes)}, from ${plural(groups, "group", "groups")}.`),
      el("p", null, "You can restore them with Undo, or from the Recycle Bin. A file that cannot go to the Recycle Bin (a network drive, or a file too big for the bin) is left alone and stays marked."),
    ],
    okLabel: `Delete ${plural(ids.length, "file", "files")}`,
    okClass: "btn-danger",
    extra,
  });
  if (!ok) return;
  S.busy = "delete"; renderSelection();
  try {
    const rep = await api.deleteFiles(ids);
    for (const id of rep.deleted) { S.deleted.add(id); S.marked.delete(id); }
    S.undoDepth = rep.undoDepth;
    closeViewer();
    rebuildGroups({ keepScroll: true });
    deleteToast(rep);
  } catch (e) {
    toastError("Nothing was deleted", errText(e));
  } finally {
    S.busy = false; renderSelection(); updateView();
  }
}

function nameOf(id) { return S.fileById.get(id)?.name ?? `file ${id}`; }
function listLines(items, fmt) {
  const lines = items.slice(0, 6).map(fmt);
  if (items.length > 6) lines.push(`and ${fmtInt(items.length - 6)} more`);
  return lines;
}

function deleteToast(rep) {
  const bytes = rep.deleted.reduce((a, id) => a + (S.fileById.get(id)?.size || 0), 0);
  const lines = [];
  if (rep.refused.length) {
    const byReason = new Map();
    for (const r of rep.refused) byReason.set(r.reason, (byReason.get(r.reason) || 0) + 1);
    for (const [reason, n] of byReason) lines.push(`${plural(n, "file", "files")} not deleted: ${reason}`);
  }
  if (rep.failed.length) lines.push(...listLines(rep.failed, (f) => `${nameOf(f.fileId)} failed: ${f.message}`));
  const any = rep.deleted.length > 0;
  toast({
    kind: lines.length ? "warn" : "ok",
    title: any ? `Moved ${plural(rep.deleted.length, "file", "files")} (${fmtBytes(bytes)}) to the Recycle Bin` : "Nothing was deleted",
    sub: !any ? "The marked files are still marked." : rep.refused.length || rep.failed.length ? "Files that were not deleted are still marked." : null,
    list: lines,
    actions: any ? [{ label: "Undo", run: undo }] : [],
    timeout: lines.length ? 0 : 9000,
  });
}

async function undo() {
  if (S.busy || S.scanning || S.undoDepth === 0) return;
  S.busy = true; renderSelection();
  try {
    const rep = await api.undoDelete();
    for (const id of rep.restored) S.deleted.delete(id);
    S.undoDepth = rep.undoDepth;
    if (rep.restored.some((id) => !S.fileById.has(id))) {
      // Deleted before this result was loaded (e.g. after a reload): fetch it again, keep the marks.
      const marks = new Set(S.marked);
      const r = await api.getResults();
      if (r) { loadResult(r); for (const id of marks) if (S.fileById.has(id)) S.marked.add(id); }
    }
    rebuildGroups({ keepScroll: true });
    updateView();
    toast({
      kind: rep.failed.length ? "warn" : "ok",
      title: `Restored ${plural(rep.restored.length, "file", "files")} from the Recycle Bin`,
      sub: rep.failed.length ? `${plural(rep.failed.length, "file", "files")} could not be restored:` : null,
      list: listLines(rep.failed, (f) => `${f.path}: ${f.reason}`),
      timeout: rep.failed.length ? 0 : 6000,
    });
  } catch (e) {
    toastError("Could not undo", errText(e));
  } finally {
    S.busy = false; renderSelection();
  }
}

// ---------- auto-select ----------
function fillKeepRules() {
  const sel = $("keepRule");
  sel.replaceChildren(...KEEP_RULES.map(([v, label]) => el("option", { value: v, text: label })));
  sel.value = S.settings.keepRule;
  sel.addEventListener("change", () => { if (sel.value !== "preferFolder") saveSettings({ keepRule: sel.value }); });
}

function chooseFolder() {
  return new Promise((resolve) => {
    const folders = S.result.folders;
    const radios = el("div", { class: "radio-list", role: "radiogroup" });
    folders.forEach((f, i) => {
      const r = el("input", { type: "radio", name: "pf", value: f });
      if (i === 0) r.checked = true;
      radios.append(el("label", { title: f }, r, el("span", { text: f })));
    });
    const ok = el("button", { class: "btn btn-primary", type: "button", text: "Auto-select" });
    const cancel = el("button", { class: "btn", type: "button", text: "Cancel" });
    const content = el("div", null,
      el("div", { class: "dialog-body" }, el("h2", { text: "Keep the copy in which folder?" }),
        el("p", { text: "In each group, the copy inside this folder is kept and the others are marked. A group with no copy there keeps its best copy." }), radios),
      el("div", { class: "dialog-foot" }, cancel, ok));
    const d = openDialog({ content, label: "Choose a folder", onClose: (v) => resolve(v) });
    ok.addEventListener("click", () => d.close(radios.querySelector("input:checked")?.value ?? null));
    cancel.addEventListener("click", () => d.close(null));
  });
}

async function autoSelect() {
  if (!S.result) return;
  const rule = $("keepRule").value;
  let folder = null;
  if (rule === "preferFolder") { folder = await chooseFolder(); if (!folder) return; }
  try {
    const ids = await api.autoSelect(rule, folder);
    S.marked = new Set(ids);
    afterMarks();
    const label = KEEP_RULES.find(([v]) => v === rule)[1].replace("…", "");
    toast({ title: `Marked ${plural(ids.length, "file", "files")}`, sub: folder ? `Each group keeps its copy in ${folder}, or its best copy when it has none there.` : `Each group keeps one copy: ${label.toLowerCase()}.`, timeout: 5000 });
  } catch (e) { toastError("Auto-select failed", errText(e)); }
}

// ---------- folders ----------
function addFolders(paths) {
  const have = new Set(S.folders.map((f) => f.toLowerCase()));
  let added = 0;
  for (const p of paths) { if (!have.has(p.toLowerCase())) { S.folders.push(p); have.add(p.toLowerCase()); added++; } }
  renderFolders();
  updateView();
  return added;
}
function removeFolder(i, focusNext) {
  S.folders.splice(i, 1);
  renderFolders();
  updateView();
  if (focusNext) {
    const items = $("folderList").children;
    (items[Math.min(i, items.length - 1)] || $("addFoldersBtn")).focus();
  }
}
function renderFolders() {
  const ul = $("folderList");
  ul.replaceChildren(...S.folders.map((f, i) => {
    const rm = el("button", { class: "icon-btn", type: "button", "aria-label": `Remove ${f}`, title: "Remove", tabindex: "-1" });
    rm.append(icon("close", "ic-sm"));
    rm.addEventListener("click", () => removeFolder(i, false));
    const li = el("li", { tabindex: "0", title: f, "aria-label": f }, icon("folder", "ic-sm"), el("span", { class: "path", text: elidePath(f, 34) }), rm);
    li.addEventListener("keydown", (e) => {
      if ((e.key === "Delete" || e.key === "Backspace") && !S.scanning) { e.preventDefault(); e.stopPropagation(); removeFolder(i, true); }
      else if (e.key === "ArrowDown") { e.preventDefault(); li.nextElementSibling?.focus(); }
      else if (e.key === "ArrowUp") { e.preventDefault(); li.previousElementSibling?.focus(); }
    });
    if (S.scanning) rm.disabled = true;
    return li;
  }));
  $("folderCount").textContent = S.folders.length ? fmtInt(S.folders.length) : "";
  document.querySelector(".folders-sec").classList.toggle("has-folders", S.folders.length > 0);
}
async function pickFolders() {
  try {
    const got = await api.pickFolders();
    if (got.length) addFolders(got);
  } catch (e) { toastError("Could not open the folder dialog", errText(e)); }
}

// ---------- drag and drop (Tauri native events) ----------
onDragDrop(async (p) => {
  const ov = $("dropOverlay");
  if (p.type === "enter" || p.type === "over") { if (!S.scanning) ov.hidden = false; return; }
  ov.hidden = true;
  if (p.type !== "drop" || !p.paths?.length) return;
  if (S.scanning) { toast({ kind: "warn", title: "Folders cannot be added during a scan", timeout: 4000 }); return; }
  try {
    const folders = await api.resolveDrop(p.paths);
    const n = addFolders(folders);
    if (!folders.length) toast({ kind: "warn", title: "Nothing to add", sub: "The dropped items are not folders or files on this PC.", timeout: 5000 });
    else if (n) toast({ title: `Added ${plural(n, "folder", "folders")}`, timeout: 3000 });
  } catch (e) { toastError("Could not add the dropped items", errText(e)); }
});

// ---------- options and settings ----------
const MATCH_HINT = (v) =>
  v >= 100 ? "Exact copies only: byte-identical files." :
  v >= 95 ? "Near-identical: re-saved and resized copies." :
  v >= 88 ? `Re-saved, resized or lightly edited copies.${v === 90 ? " The default." : ""}` :
  v >= 80 ? "Looser: more matches. Check them before deleting." :
  "Very loose: expect pictures that only look alike.";

let saveTimer = 0, pending = {};
function saveSettings(patch, immediate = false) {
  Object.assign(S.settings, patch);
  Object.assign(pending, patch);
  clearTimeout(saveTimer);
  const run = async () => {
    pending = {};
    try {
      const stored = await api.setSettings({ ...S.settings, keepRule: S.settings.keepRule === "preferFolder" ? "highestResolution" : S.settings.keepRule });
      // Keep what the backend stored, except the keep-rule choice on screen.
      Object.assign(S.settings, stored);
    } catch (e) { toastError("Settings were not saved", errText(e)); }
  };
  if (immediate) run(); else saveTimer = setTimeout(run, 300);
}

function bindOptions() {
  const s = S.settings;
  const rec = $("optRecursive"), mm = $("optMinMatch"), tf = $("optTransforms"), uc = $("optCache");
  rec.checked = s.recursive; tf.checked = s.matchTransforms; uc.checked = s.useCache; mm.value = s.minMatch;
  const showMM = () => { $("minMatchValue").textContent = `${mm.value} %`; $("minMatchHint").textContent = MATCH_HINT(+mm.value); };
  showMM();
  rec.addEventListener("change", () => { saveSettings({ recursive: rec.checked }); updateView(); });
  tf.addEventListener("change", () => saveSettings({ matchTransforms: tf.checked }));
  uc.addEventListener("change", () => saveSettings({ useCache: uc.checked }));
  mm.addEventListener("input", showMM);
  mm.addEventListener("change", () => saveSettings({ minMatch: +mm.value }));
  $("sortSelect").value = s.groupSort;
  $("sortSelect").addEventListener("change", (e) => { saveSettings({ groupSort: e.target.value }); rebuildGroups(); });
  let ft = 0;
  $("filterInput").addEventListener("input", (e) => {
    clearTimeout(ft);
    ft = setTimeout(() => { S.filter = e.target.value; rebuildGroups(); }, S.result && S.result.groups.length > 3000 ? 180 : 60);
  });
}

const media = matchMedia("(prefers-color-scheme: light)");
function applyTheme() {
  const t = S.settings.theme;
  const resolved = t === "system" ? (media.matches ? "light" : "dark") : t;
  document.documentElement.dataset.theme = resolved;
}
media.addEventListener("change", () => { if (S.settings?.theme === "system") applyTheme(); });
async function setTheme(t) {
  saveSettings({ theme: t }, true);
  applyTheme();
  try { await api.setWindowTheme(t); } catch (e) { toastError("Could not change the window theme", errText(e)); }
}

let closePop = null;
async function toggleSettings() {
  const pop = $("settingsPop");
  if (closePop) { closePop(); return; }
  const s = S.settings;
  const seg = el("div", { class: "seg", role: "group", "aria-label": "Theme" });
  for (const [v, label] of [["dark", "Dark"], ["light", "Light"], ["system", "System"]]) {
    const b = el("button", { type: "button", "aria-pressed": String(s.theme === v), text: label });
    b.addEventListener("click", () => { setTheme(v); for (const x of seg.children) x.setAttribute("aria-pressed", String(x === b)); });
    seg.append(b);
  }
  const sizeOut = el("output", { text: `${s.thumbSize} px` });
  const size = el("input", { type: "range", min: "120", max: "360", step: "10", value: String(s.thumbSize), "aria-label": "Tile size" });
  size.addEventListener("input", () => { sizeOut.textContent = `${size.value} px`; S.settings.thumbSize = +size.value; list.setTileSize(+size.value); });
  size.addEventListener("change", () => saveSettings({ thumbSize: +size.value }));
  const cacheText = el("p", { class: "hint", text: "Reading the cache…" });
  const cachePath = el("p", { class: "pop-small" });
  const clearBtn = el("button", { class: "btn btn-sm", type: "button", text: "Clear cache" });
  const version = el("p", { class: "pop-small" });
  const loadCache = async () => {
    try {
      const c = await api.cacheInfo();
      cacheText.textContent = `${plural(c.entries, "fingerprint", "fingerprints")}, ${fmtBytes(c.bytes)}`;
      cachePath.textContent = c.path;
    } catch (e) { cacheText.textContent = `Cache info unavailable: ${errText(e)}`; }
  };
  clearBtn.addEventListener("click", async () => {
    clearBtn.disabled = true;
    try { await api.clearCache(); toast({ title: "Cache cleared", sub: "The next scan fingerprints every image again.", timeout: 4000 }); await loadCache(); }
    catch (e) { toastError("Could not clear the cache", errText(e)); }
    finally { clearBtn.disabled = false; }
  });
  pop.replaceChildren(
    el("h2", { text: "Settings" }),
    el("div", { class: "pop-sec" }, el("div", { class: "pop-label" }, el("span", { text: "Theme" })), seg),
    el("div", { class: "pop-sec" }, el("div", { class: "pop-label" }, el("span", { text: "Tile size" }), sizeOut), size),
    el("div", { class: "pop-sec" }, el("div", { class: "pop-label" }, el("span", { text: "Fingerprint cache" })),
      el("div", { class: "pop-row" }, cacheText, clearBtn), cachePath),
    el("div", { class: "pop-sec" }, el("div", { class: "pop-label" }, el("span", { text: "About" })), version),
  );
  closePop = openPopover(pop, $("settingsBtn"), () => { closePop = null; });
  seg.querySelector("[aria-pressed='true']")?.focus();
  loadCache();
  try {
    const a = await api.appInfo();
    version.textContent = `Duplicate Image Finder ${a.version}. Settings: ${a.settingsPath}`;
  } catch (e) { version.textContent = errText(e); }
}

// ---------- errors panel ----------
function showErrors() {
  const r = S.result;
  if (!r) return;
  const ul = el("ul", { class: "err-list" }, ...r.errors.map((x) => el("li", null, el("span", { class: "p", text: x.path }), el("span", { class: "m", text: x.message }))));
  const copy = el("button", { class: "btn", type: "button", text: "Copy list" });
  const close = el("button", { class: "btn btn-primary", type: "button", text: "Close", "data-autofocus": true });
  const content = el("div", null,
    el("div", { class: "dialog-body" },
      el("h2", { text: `${plural(r.errorCount, "file", "files")} could not be read` }),
      el("p", { text: "These files were skipped. They are not part of any group." }),
      r.errorCount > r.errors.length ? el("p", { text: `Showing the first ${fmtInt(r.errors.length)} of ${fmtInt(r.errorCount)}.` }) : null,
      ul),
    el("div", { class: "dialog-foot" }, copy, close));
  const d = openDialog({ content, wide: true, label: "Unreadable files" });
  close.addEventListener("click", () => d.close());
  copy.addEventListener("click", async () => {
    try { await api.copyText(r.errors.map((x) => `${x.path}\t${x.message}`).join("\r\n")); toast({ title: "List copied", timeout: 3000 }); }
    catch (e) { toastError("Could not copy the list", errText(e)); }
  });
}

// ---------- scan ----------
async function scanClick() {
  if (S.scanning) {
    try { await api.cancelScan(); } catch (e) { toastError("Could not cancel the scan", errText(e)); }
    return;
  }
  if (!S.folders.length) return;
  const s = S.settings;
  const request = { folders: [...S.folders], recursive: s.recursive, minMatch: s.minMatch, matchTransforms: s.matchTransforms, useCache: s.useCache };
  S.scanning = true; S.scanId = null; S.progress = null; S.outcome = null;
  closeViewer();
  updateView();
  try {
    const { scanId } = await api.startScan(request);
    S.scanId = scanId;
    // The previous result stays until the scan completes: a cancelled or
    // failed scan keeps it, with its deleted files and undo history.
  } catch (e) {
    S.scanning = false;
    toastError("The scan did not start", errText(e));
  }
  updateView();
}

const PHASES = ["discovering", "fingerprinting", "comparing", "grouping"];
onScanProgress((p) => {
  if (!S.scanning || (S.scanId != null && p.scanId !== S.scanId)) return;
  S.progress = p;
  renderProgress();
});

onScanFinished(async (f) => {
  if (S.scanId != null && f.scanId !== S.scanId) return;
  S.scanning = false;
  S.scanId = null;
  let r = null;
  try { r = await api.getResults(); } catch (e) { toastError("Could not load the results", errText(e)); }
  // Keep the local result (marks included) when the backend still holds the
  // same one; otherwise take what it returns.
  const keepPrevious = (res) => {
    if (!res) return;
    if (S.result && S.result.scanId === res.scanId) S.undoDepth = res.undoDepth;
    else loadResult(res);
  };
  if (f.status === "completed") {
    S.outcome = { status: "completed", summary: f.summary };
    if (r) loadResult(r);
    else { S.result = null; S.undoDepth = 0; S.marked.clear(); S.deleted.clear(); }
  } else if (f.status === "cancelled") {
    keepPrevious(r);
    if (S.result) {
      S.outcome = null;
      toast({ kind: "warn", title: "Scan cancelled", sub: "Showing the results of the previous scan.", timeout: 6000 });
    } else S.outcome = { status: "cancelled" };
  } else {
    S.outcome = { status: "failed", message: f.message || "The scan stopped with an unknown error." };
    keepPrevious(r);
  }
  renderFolders();
  if (S.result) rebuildGroups();
  updateView();
});

function renderProgress() {
  const p = S.progress;
  const pi = p ? PHASES.indexOf(p.phase) : 0;
  for (const li of $("phases").children) {
    const i = PHASES.indexOf(li.dataset.phase);
    li.classList.toggle("done", i < pi);
    li.classList.toggle("now", i === pi);
    if (i === pi) li.setAttribute("aria-current", "step"); else li.removeAttribute("aria-current");
  }
  const bar = $("scanBar"), fill = $("scanBarFill");
  if (!p) {
    $("scanDone").textContent = "Starting";
    $("scanTotal").textContent = "";
    bar.classList.add("indeterminate");
    fill.style.width = "";
    bar.removeAttribute("aria-valuenow");
    return;
  }
  const unit = p.phase === "comparing" ? "images compared" : p.phase === "grouping" ? "groups checked" : "images";
  $("scanDone").textContent = fmtInt(p.done);
  $("scanTotal").textContent = p.total == null ? "images found so far" : `of ${fmtInt(p.total)} ${unit}`;
  if (p.total == null || p.total === 0) {
    bar.classList.add("indeterminate");
    fill.style.width = "";
    bar.removeAttribute("aria-valuenow");
  } else {
    bar.classList.remove("indeterminate");
    const pct = Math.min(100, (p.done / p.total) * 100);
    fill.style.width = `${pct}%`;
    bar.setAttribute("aria-valuenow", String(Math.round(pct)));
    bar.setAttribute("aria-valuemin", "0");
    bar.setAttribute("aria-valuemax", "100");
  }
  $("scanRate").textContent = p.rate ? `${fmtInt(Math.round(p.rate))} / s` : "–";
  $("scanEta").textContent = p.etaSeconds != null ? fmtDuration(p.etaSeconds) || "–" : "–";
  $("scanCached").textContent = fmtInt(p.cached);
  $("scanFailed").textContent = fmtInt(p.failed);
  $("scanSkipped").textContent = fmtInt(p.skipped);
  const cur = $("scanCurrent");
  const chars = Math.max(30, Math.floor(cur.clientWidth / 6.6));
  cur.textContent = p.current ? elidePath(p.current, chars) : "";
  cur.title = p.current || "";
}

// ---------- views ----------
function show(id) {
  for (const v of ["viewStart", "viewScan", "viewMsg", "viewResults"]) $(v).hidden = v !== id;
  if (id === "viewResults") list.relayout(true); // a hidden list cannot measure itself
}

function msgView({ mark = "check", bad = false, title, text, error, actions = [] }) {
  const m = el("div", { class: `msg-mark${bad ? " bad" : ""}` }, icon(mark));
  const acts = el("div", { class: "msg-actions" }, ...actions);
  $("msgCard").replaceChildren(...[m, el("h2", { text: title }), ...(Array.isArray(text) ? text : [el("p", null, text)]),
    error ? el("div", { class: "msg-error", text: error }) : null, acts].filter(Boolean));
  show("viewMsg");
}
const button = (label, cls, run, ic) => {
  const b = el("button", { class: `btn ${cls}`, type: "button" });
  if (ic) b.append(icon(ic, "ic-sm"));
  b.append(label);
  b.addEventListener("click", run);
  return b;
};

function updateView() {
  const sb = $("scanBtn");
  sb.textContent = S.scanning ? "Cancel scan" : "Scan";
  sb.className = `btn btn-scan ${S.scanning ? "btn-cancel" : "btn-primary"}`;
  sb.disabled = !S.scanning && S.folders.length === 0;
  $("scanHint").textContent = S.scanning ? "Nothing is changed while scanning." : S.folders.length ? "" : "Add a folder to scan first.";
  $("addFoldersBtn").disabled = S.scanning;
  for (const id of ["optRecursive", "optMinMatch", "optTransforms", "optCache"]) $(id).disabled = S.scanning;
  renderFolders();

  renderSelection();
  if (S.scanning) { show("viewScan"); renderProgress(); return; }
  const o = S.outcome;
  if (o?.status === "failed") {
    msgView({ mark: "warn", bad: true, title: "The scan failed", text: "Nothing was changed. Fix the problem below and scan again.", error: o.message,
      actions: [button("Scan again", "btn-primary", scanClick), S.result ? button("Show previous results", "", () => { S.outcome = null; updateView(); }) : null].filter(Boolean) });
    return;
  }
  if (o?.status === "cancelled") {
    msgView({ mark: "close", title: "Scan cancelled", text: "Nothing was changed. Scan again when you are ready.", actions: [button("Scan", "btn-primary", scanClick)] });
    return;
  }
  if (S.result) {
    const live = S.live || liveGroups();
    if (!live.length) {
      const sm = S.result.summary;
      const errLink = S.result.errorCount ? button(`${plural(S.result.errorCount, "file", "files")} could not be read`, "btn-ghost", showErrors, "warn") : null;
      const undoBtn = S.undoDepth ? button(`Undo delete${S.undoDepth > 1 ? ` (${S.undoDepth})` : ""}`, "", undo, "undo") : null;
      if (sm.groups === 0) {
        msgView({ title: `No duplicates among ${plural(sm.scanned, "image", "images")}`,
          text: `Scanned in ${fmtMs(sm.elapsedMs)} at ${S.result.minMatch} % minimum match. A lower minimum match finds looser copies.`,
          actions: [button("Scan again", "btn-primary", scanClick), errLink].filter(Boolean) });
      } else {
        msgView({ title: "Every group is down to one copy",
          text: "The deleted files are in the Recycle Bin.",
          actions: [undoBtn, button("Scan again", "btn-primary", scanClick), errLink].filter(Boolean) });
      }
      return;
    }
    show("viewResults");
    renderSelection();
    return;
  }
  // Start
  show("viewStart");
  const n = S.folders.length;
  $("startTitle").textContent = n ? `Ready to scan ${plural(n, "folder", "folders")}` : "Add the folders to search";
  $("startText").textContent = n
    ? `The scan looks inside each folder${S.settings.recursive ? " and its subfolders" : ""}, and across all of them. Nothing is deleted until you choose.`
    : "Drag folders here from Explorer, or choose them. Duplicates are found inside each folder and across all of them.";
  $("startActions").replaceChildren(...(n
    ? [button("Scan", "btn-primary", scanClick), button("Add folders…", "", pickFolders, "folderAdd")]
    : [button("Add folders…", "btn-primary", pickFolders, "folderAdd")]));
}

// ---------- global keys ----------
function inText(e) { return e.target.closest?.("input[type='search'], input[type='text'], textarea, select"); }
document.addEventListener("keydown", (e) => {
  if (dialogOpen() || viewerOpen() || menuOpen()) return;
  if (e.ctrlKey && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "z" && !inText(e)) { e.preventDefault(); undo(); return; }
  if (e.ctrlKey && e.key.toLowerCase() === "f" && !$("viewResults").hidden) { e.preventDefault(); $("filterInput").focus(); $("filterInput").select(); return; }
  if (e.key === "Delete" && !inText(e) && !$("viewResults").hidden && !e.target.closest(".folder-list")) { e.preventDefault(); startDelete(); return; }
  if (e.key === "Escape" && e.target === $("filterInput") && $("filterInput").value) { $("filterInput").value = ""; S.filter = ""; rebuildGroups(); }
});
document.addEventListener("contextmenu", (e) => { if (!inText(e) && !e.target.closest("input")) e.preventDefault(); });

// ---------- boot ----------
function showBackendMissing() {
  const box = el("div", { class: "fatal", role: "alert" },
    el("div", { class: "msg-mark bad" }, icon("warn")),
    el("h1", { text: "The app's backend did not load" }),
    el("p", { text: "Nothing can be scanned or deleted. Close Duplicate Image Finder and start it again. If this keeps happening, reinstall it." }));
  document.body.replaceChildren(box);
}

async function boot() {
  if (backendMissing) { showBackendMissing(); return; }
  if (isMock) {
    document.querySelector(".brand-name").after(el("span", { class: "mock-badge", title: "This page runs on fake data from ui/js/mock.js. Nothing on disk is touched.", text: "Mock data" }));
  }
  try { S.settings = await api.getSettings(); }
  catch (e) {
    S.settings = { recursive: true, minMatch: 90, matchTransforms: false, useCache: true, keepRule: "highestResolution", groupSort: "reclaimable", thumbSize: 200, theme: "dark" };
    toastError("Settings could not be read; using the defaults", errText(e));
  }
  applyTheme();
  api.setWindowTheme(S.settings.theme).catch(() => {});
  list.setTileSize(S.settings.thumbSize);
  bindOptions();
  fillKeepRules();

  $("settingsBtn").append(icon("gear"));
  $("settingsBtn").addEventListener("click", toggleSettings);
  $("addFoldersBtn").append(icon("folderAdd", "ic-sm"), "Add folders…");
  $("addFoldersBtn").addEventListener("click", pickFolders);
  $("scanBtn").addEventListener("click", scanClick);
  $("autoBtn").prepend(icon("sparkle", "ic-sm"));
  $("autoBtn").addEventListener("click", autoSelect);
  $("clearSelBtn").addEventListener("click", () => { S.marked.clear(); afterMarks(); });
  $("deleteBtn").addEventListener("click", startDelete);
  $("undoBtn").addEventListener("click", undo);
  document.querySelector(".field-filter").append(icon("search", "ic-sm"));

  try {
    const r = await api.getResults();
    if (r) { loadResult(r); rebuildGroups(); }
  } catch (e) { toastError("Could not load the results", errText(e)); }
  updateView();
}

boot();

// For reviewing in a browser: DOM size of the results list.
if (isMock) window.__dif = { S, list, domNodes: () => document.getElementsByTagName("*").length };
