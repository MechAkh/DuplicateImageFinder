// Results: the summary toolbar, the selection bar (Keep rule, Auto-select,
// Select exact copies, Select all, Clear, Undo, Delete permanently, Delete),
// the group list, the context menu and the delete flows.
import { $, h, debounce } from "./dom.js";
import * as api from "./api.js";
import { errText } from "./api.js";
import { state, set, touch, subscribe, pruneTicks, memberIndex, tickedSummary } from "./state.js";
import { formatSize, formatCount, plural } from "./format.js";
import { GroupList } from "./grouplist.js";
import { TILE, normTileSize } from "./layout.js";
import { installKeyboard } from "./keyboard.js";
import { openMenu, menuOpen } from "./contextmenu.js";
import { ask, toast } from "./dialogs.js";
import { stopPlayback, setScanId } from "./tile.js";
import { openViewer, closeViewer, refreshViewer, viewerOpen, viewerGroupId } from "./viewer.js";

// KeepRule values and labels, in the order of docs/IPC.md.
export const KEEP_RULES = [
  ["highestResolution", "Highest resolution"], ["lowestResolution", "Lowest resolution"],
  ["largestFile", "Largest file"], ["smallestFile", "Smallest file"],
  ["newest", "Newest"], ["oldest", "Oldest"],
  ["preferFolder", "Prefer a folder…"],
];
const KEEP_DEFAULT = "highestResolution";
// What the toast says each group kept.
const KEPT = {
  highestResolution: "its highest resolution", lowestResolution: "its lowest resolution",
  largestFile: "its largest file", smallestFile: "its smallest file",
  newest: "its newest file", oldest: "its oldest file",
};

export function initResults(app) {
  const scroller = $("#glist");
  const toolbar = $("#toolbar");
  const actionbar = $("#actionbar");
  const sortSel = $("#sort");
  const keepSel = $("#keep-rule");
  const filter = $("#filter");
  const delBtn = $("#delete-btn");
  const permBtn = $("#delete-perm-btn");
  const undoBtn = $("#undo-btn");
  const sizeIn = $("#tile-size");
  keepSel.replaceChildren(...KEEP_RULES.map(([v, l]) => h("option", { value: v }, l)));

  let busy = false;
  let lastFocusEl = null;
  // The rule shown in the Keep select. "preferFolder" lives only here: it is never stored.
  let keepChoice = null;
  // The folder of "Prefer a folder…", chosen when that rule was picked.
  let keepFolder = null;
  // The file names of each delete batch, most recent last, to name them in the Undo tooltip.
  // It mirrors the backend's undo stack; when the two disagree, the tooltip names no files.
  let undoNames = [];

  const isTicked = (id) => state.ticked.has(id);
  // find by image: the search image is never ticked (click, keyboard, Select all, menu)
  const isQuery = (id) => state.results?.query?.fileId != null && state.results.query.fileId === id;
  const dropQueryTick = () => { const q = state.results?.query?.fileId; if (q != null) state.ticked.delete(q); };

  function toggle(id) {
    if (isQuery(id)) return;
    if (state.ticked.has(id)) state.ticked.delete(id); else state.ticked.add(id);
    touch("ticked");
  }

  // ---- bulk ticks: one mutation pass, one touch ----
  function keepBest(g) {
    g.members.forEach((m, i) => { if (i === 0) state.ticked.delete(m.id); else state.ticked.add(m.id); });
    touch("ticked");
  }
  function clearGroup(g) {
    for (const m of g.members) state.ticked.delete(m.id);
    touch("ticked");
  }
  function keepThisOne(id) {
    const hit = memberIndex().get(id);
    if (!hit) return;
    for (const m of hit.g.members) { if (m.id === id) state.ticked.delete(m.id); else state.ticked.add(m.id); }
    dropQueryTick();
    touch("ticked");
  }

  function setFocus(pos, el) {
    state.focus = pos;
    lastFocusEl = el;
    el.focus({ preventScroll: true });
  }

  const memberById = (id) => memberIndex().get(id)?.m;
  const openExternal = (id) => api.openFile(id).catch((e) => toast({ kind: "error", text: `Could not open the file: ${errText(e)}` }));
  const reveal = (id) => api.revealFile(id).catch((e) => toast({ kind: "error", text: `Could not show the file: ${errText(e)}` }));
  const copyPath = (id) => {
    const m = memberById(id);
    if (!m) return;
    api.copyText(m.path)
      .then(() => toast({ text: "Path copied" }))
      .catch((e) => toast({ kind: "error", text: `Could not copy the path: ${errText(e)}` }));
  };

  // ---- copy / cut the files themselves (Paste in Explorer) ----
  // Target set: a ticked tile acts on every ticked file (also those the filter hides),
  // a tile that is not ticked on that file only.
  function clipTargets(id) {
    if (!state.ticked.has(id)) return [id];
    const idx = memberIndex();
    return [...state.ticked].filter((t) => idx.has(t));
  }
  // Cut never takes the search image; null when nothing would be left.
  function cutTargets(id) {
    const ids = clipTargets(id).filter((t) => !isQuery(t));
    return ids.length ? ids : null;
  }
  // After a cut: the scan whose files may have been pasted elsewhere (cleared by a new scan).
  let cutScanId = null;
  let syncing = false;

  async function clip(ids, cut) {
    if (!ids || !ids.length) return;
    try {
      const rep = await api.copyFiles(ids, cut);
      const n = rep.copied.length;
      const one = n === 1;
      let text = cut
        ? `Cut ${plural(n, "file", "files")}. Paste ${one ? "it" : "them"} in Explorer to move ${one ? "it" : "them"}.`
        : `Copied ${plural(n, "file", "files")}. Paste ${one ? "it" : "them"} in Explorer.`;
      if (rep.skipped.length) {
        text += ` ${plural(rep.skipped.length, "file was", "files were")} left out: ${rep.skipped[0].reason}.`;
      }
      toast({ kind: rep.skipped.length ? undefined : "success", text });
      if (cut && n) cutScanId = state.results?.scanId ?? null;
    } catch (e) {
      toast({ kind: "error", text: `Could not ${cut ? "cut" : "copy"} the files: ${errText(e)}` });
    }
  }

  // Files pasted elsewhere after a cut leave the list when the window gets the focus back.
  window.addEventListener("focus", async () => {
    if (cutScanId == null || syncing || busy) return;
    if (!state.results || state.results.scanId !== cutScanId) { cutScanId = null; return; }
    if (state.scanning) return;
    syncing = true;
    try {
      const { ids, results: r } = await api.syncMissing();
      if (!ids.length) return;
      for (const id of ids) state.ticked.delete(id);
      if (r) applyResults(r, true); else touch("ticked");
      toast({ text: `${plural(ids.length, "file was", "files were")} moved and left the list.` });
    } catch { /* for example while a scan runs: try again at the next focus */ }
    finally { syncing = false; }
  });

  // ---- the large viewer (image finder) ----
  function view(id) {
    const hit = memberIndex().get(id);
    if (!hit) return;
    openViewer({
      group: hit.g, id, scanId: state.results.scanId,
      isTicked, toggle, open: openExternal, reveal,
      copy: (shown) => clip([shown], false), // Ctrl+C in the viewer: the image shown
      onClose: (lastId) => {
        // put the focus back on the tile of the image shown last
        let pos = null;
        state.view.some((g, gi) => g.members.some((m, mi) => (m.id === lastId ? (pos = { g: gi, m: mi }) : false)));
        const el = pos && list.reveal(pos.g, pos.m);
        if (el) setFocus(pos, el); else scroller.focus();
      },
    });
  }

  function menuAt(id, x, y, returnTo) {
    const on = state.ticked.has(id);
    const items = [
      { label: "View larger", hint: "Enter", run: () => view(id) },
      { label: "Open", run: () => openExternal(id) },
      { label: "Show in Explorer", run: () => reveal(id) },
      { label: "Copy path", run: () => copyPath(id) },
    ];
    const copyIds = clipTargets(id);
    items.push({ label: copyIds.length > 1 ? `Copy ${formatCount(copyIds.length)} files` : "Copy", hint: "Ctrl+C", run: () => clip(copyIds, false) });
    const cutIds = cutTargets(id);
    if (cutIds) items.push({ label: cutIds.length > 1 ? `Cut ${formatCount(cutIds.length)} files` : "Cut", hint: "Ctrl+X", run: () => clip(cutIds, true) });
    if (!isQuery(id)) {
      items.push({ label: "Keep this one", run: () => keepThisOne(id) },
        { label: on ? "Untick" : "Tick", hint: "Space", run: () => toggle(id) });
      // the same target rule as Copy/Cut: a ticked tile acts on every ticked file, another tile on itself
      const n = on ? clipTargets(id).filter((t) => !isQuery(t)).length : 1;
      items.push({ label: n > 1 ? `Delete ${formatCount(n)} files permanently…` : "Delete permanently…", hint: "Shift+Del",
        run: () => requestDeletePermanent(on ? undefined : id) });
    }
    openMenu(x, y, items, returnTo || lastFocusEl);
  }

  const list = new GroupList(scroller, {
    ticked: isTicked,
    toggle,
    open: view,
    keepBest,
    clearGroup,
    menu: (id, x, y) => menuAt(id, x, y, document.activeElement),
    focusTile: (el) => setFocus({ g: Number(el.dataset.g), m: Number(el.dataset.m) }, el),
  }, normTileSize(state.settings?.thumbSize));

  installKeyboard({
    scroller, list,
    getGroups: () => state.view,
    getFocus: () => state.focus,
    setFocus, toggle, open: view, menuAt,
    stopPlayback,
  });

  const isTextField = (t) => t instanceof HTMLTextAreaElement || (t && t.isContentEditable) ||
    (t instanceof HTMLInputElement && ["text", "search", "url", "email", "number", "password", ""].includes(t.type));
  const resultsShown = () => !!state.results && !state.scanning && !toolbar.hidden;

  document.addEventListener("keydown", (e) => {
    if (menuOpen() || viewerOpen() || document.querySelector("dialog[open]")) return;
    const t = e.target;
    const ctrl = (e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey;
    // Ctrl+F: the filter box
    if (ctrl && (e.key === "f" || e.key === "F")) {
      e.preventDefault();
      if (resultsShown()) { filter.focus(); filter.select(); }
      return;
    }
    // Ctrl+C / Ctrl+X on the focused tile: the files themselves, as the menu items do
    if (ctrl && (e.key === "c" || e.key === "C" || e.key === "x" || e.key === "X")) {
      const tile = t instanceof Element && !isTextField(t) ? t.closest(".tile[data-id]") : null;
      if (!tile || !scroller.contains(tile) || !resultsShown()) return;
      const id = Number(tile.dataset.id);
      if (!memberIndex().has(id)) return;
      e.preventDefault();
      if (e.key === "c" || e.key === "C") clip(clipTargets(id), false);
      else if (cutTargets(id)) clip(cutTargets(id), true);
      else toast({ text: "The search image stays where it is. Copy it instead (Ctrl+C)." });
      return;
    }
    // Ctrl+Z: Undo, except in a text field (there it stays text undo)
    if (ctrl && (e.key === "z" || e.key === "Z")) {
      if (isTextField(t)) return;
      e.preventDefault();
      if (resultsShown() && state.results.undoDepth > 0) undo();
      return;
    }
    // Delete opens the confirmation from anywhere in the results (not in inputs or the folder list);
    // Shift+Delete opens the permanent delete's confirmation.
    if (e.key !== "Delete" || e.ctrlKey || e.altKey || e.metaKey) return;
    if (t.closest && (t.closest("input, select, textarea, #folder-list"))) return;
    if (!state.results || state.scanning) return;
    e.preventDefault();
    if (e.shiftKey) requestDeletePermanent(); else requestDelete();
  });

  // ---- toolbar ----
  sortSel.addEventListener("change", () => {
    app.changeSetting({ groupSort: sortSel.value });
    api.setSort(sortSel.value);
    const r = api.sortedResults(sortSel.value);
    if (r) applyResults(r, false);
  });
  // The Keep rule also picks Best (member 0) of every group: a change asks the backend
  // for the view under the new rule and re-renders like a regroup. Ticks do not change.
  keepSel.addEventListener("change", async () => {
    const prev = keepChoice;
    const rule = keepSel.value;
    let folder = null;
    if (rule === "preferFolder") {
      // the folder is chosen now, so Best can follow it; cancel keeps the previous rule
      try { folder = await api.pickFolder(); }
      catch (e) { toast({ kind: "error", text: `Could not open the folder dialog: ${errText(e)}` }); }
      if (!folder) { keepSel.value = prev ?? KEEP_DEFAULT; return; }
      keepFolder = folder;
    }
    keepChoice = rule;
    // "Prefer a folder…" is never stored: the saved setting keeps the previous rule.
    if (rule !== "preferFolder") app.changeSetting({ keepRule: rule });
    await applyKeepRule(rule, folder);
  });
  async function applyKeepRule(rule, folder) {
    try {
      const r = await api.setKeepRule(rule, folder, state.settings?.groupSort);
      if (r && state.results && !state.scanning) applyResults(r, true);
    } catch (e) {
      toast({ kind: "error", text: `Could not apply the Keep rule: ${errText(e)}` });
    }
  }
  const applyFilter = debounce(() => app.setFilter(filter.value), 120);
  filter.addEventListener("input", applyFilter);
  filter.addEventListener("keydown", (e) => { if (e.key === "Escape" && filter.value) { e.preventDefault(); filter.value = ""; app.setFilter(""); } });

  // tile size: the list follows at once (at most once a frame); the setting saves debounced
  sizeIn.min = String(TILE.min); sizeIn.max = String(TILE.max); sizeIn.step = String(TILE.step);
  function paintSize(v) {
    sizeIn.style.setProperty("--fill", `${((v - TILE.min) / (TILE.max - TILE.min)) * 100}%`);
    sizeIn.setAttribute("aria-valuetext", `Tiles up to ${v} px wide`);
    sizeIn.parentElement.title = `Tile size: up to ${v} px wide`;
  }
  sizeIn.addEventListener("input", () => {
    const v = normTileSize(sizeIn.value);
    paintSize(v);
    list.setTileMax(v);
    app.changeSetting({ thumbSize: v });
  });

  let autoBusy = false;
  $("#apply-auto").addEventListener("click", async () => {
    if (autoBusy || !state.results) return;
    const rule = keepSel.value;
    let folder = rule === "preferFolder" ? keepFolder : null;
    autoBusy = true;
    try {
      if (rule === "preferFolder" && !folder) {
        try { folder = await api.pickFolder(); }
        catch (e) { toast({ kind: "error", text: `Could not open the folder dialog: ${errText(e)}` }); return; }
        if (!folder) return; // cancel does nothing
        keepFolder = folder;
      }
      const ids = await api.autoSelect(rule, folder);
      // auto_select also stores the rule: show Best under it, so the view and the ticks agree
      const r = await api.getResults(state.settings?.groupSort);
      if (r) applyResults(r, true);
      state.ticked = new Set(ids);
      pruneTicks();
      dropQueryTick();
      touch("ticked");
      const kept = rule === "preferFolder" ? `a file from ${folder} when it has one` : KEPT[rule] || "one file";
      toast({ text: `Ticked ${plural(state.ticked.size, "file", "files")}. Each group keeps ${kept}.` });
    } catch (e) {
      toast({ kind: "error", text: `Auto-select failed: ${errText(e)}` });
    } finally { autoBusy = false; }
  });
  // Select exact copies: only byte-identical copies, one file of each identical set kept.
  // It replaces the ticks, as Auto-select does. Visible in both modes.
  $("#select-exact-btn").addEventListener("click", async () => {
    if (autoBusy || !state.results) return;
    const rule = state.results.query ? KEEP_DEFAULT : keepSel.value;
    const folder = rule === "preferFolder" ? keepFolder : null;
    autoBusy = true;
    try {
      const ids = await api.selectExact(rule, folder);
      if (!ids.length) { toast({ text: "No exact copies" }); return; }
      state.ticked = new Set(ids);
      pruneTicks();
      dropQueryTick();
      touch("ticked");
      toast({ text: `Ticked ${plural(state.ticked.size, "exact copy", "exact copies")}. One file of each identical set is kept.` });
    } catch (e) {
      toast({ kind: "error", text: `Select exact copies failed: ${errText(e)}` });
    } finally { autoBusy = false; }
  });
  $("#select-all").addEventListener("click", () => {
    // every file but member 0 (the best copy, or the best copy left after a delete;
    // find by image: the search image, so every match)
    for (const g of state.view) g.members.forEach((m, i) => { if (i > 0 && !m.query) state.ticked.add(m.id); });
    dropQueryTick();
    touch("ticked");
  });
  $("#clear-sel").addEventListener("click", () => { state.ticked.clear(); touch("ticked"); });
  delBtn.addEventListener("click", () => requestDelete());
  permBtn.addEventListener("click", () => requestDeletePermanent());
  undoBtn.addEventListener("click", () => undo());

  function applyResults(r, keepScroll = true) {
    // keep the focus on the same file when it is still there
    const f = state.focus && state.view[state.focus.g]?.members[state.focus.m];
    const focusId = f ? f.id : null;
    const depth = r.undoDepth || 0;
    if (undoNames.length > depth) undoNames = depth ? undoNames.slice(undoNames.length - depth) : [];
    setScanId(r.scanId);
    api.setSort(state.settings.groupSort);
    set({ results: r, errorCount: r.errorCount });
    pruneTicks();
    dropQueryTick();
    renderMode();
    let pos = null;
    if (focusId != null) {
      state.view.some((g, gi) => g.members.some((m, mi) => (m.id === focusId ? (pos = { g: gi, m: mi }) : false)));
    }
    state.focus = pos;
    list.setGroups(state.view, keepScroll);
    touch("ticked");
    if (viewerOpen()) refreshViewer(r.groups.find((g) => g.id === viewerGroupId()) || null);
  }

  // ---- delete flow ----
  // kind: "bin" (Delete, Undo) or "perm" (Delete permanently): which button shows the busy state
  let busyKind = null;
  function setBusy(on, kind = "bin") {
    busy = on;
    busyKind = on ? kind : null;
    actionbar.setAttribute("aria-busy", on ? "true" : "false");
    delBtn.classList.toggle("busy", on && kind === "bin");
    permBtn.classList.toggle("busy", on && kind === "perm");
    renderSelection();
  }

  /** The ticked ids of the result, after the "every file of a group is ticked" warning; null to stop. */
  async function deleteTargets(emptyText) {
    const idx = memberIndex();
    const ids = [...state.ticked].filter((id) => idx.has(id));
    if (!ids.length) { toast({ text: emptyText }); return null; }
    const whole = state.results.groups.filter((g) => g.members.every((m) => state.ticked.has(m.id)));
    if (whole.length) {
      const ok = await ask({
        title: whole.length === 1 ? "Every file in 1 group is ticked" : `Every file in ${formatCount(whole.length)} groups is ticked`,
        warn: whole.length === 1 ? "Nothing would be kept from this group." : "Nothing would be kept from these groups.",
        items: whole.slice(0, 6).map((g) => ({ main: g.members[0].name, sub: `${plural(g.members.length, "file", "files")}, all ticked` })),
        more: whole.length > 6 ? `and ${formatCount(whole.length - 6)} more groups` : null,
        cancelText: "Go back", okText: "Continue anyway",
      });
      if (!ok) return null;
    }
    return ids;
  }
  const tickedMembersOf = () => {
    const out = [];
    for (const g of state.results.groups) for (const m of g.members) if (state.ticked.has(m.id)) out.push(m);
    return out;
  };

  // A Recycle Bin refusal names the bin ("… no Recycle Bin …", "too big for the Recycle Bin");
  // the other refusals ("changed since the scan", the search image) do not.
  const binRefusal = (reason) => /recycle bin/i.test(reason);

  /**
   * Delete for good: no Recycle Bin, no undo. Always behind a danger confirm with the
   * focus on Cancel. Same target rule, busy state and report handling as Delete.
   */
  async function requestDeletePermanent(only) {
    if (busy || !state.results || viewerOpen()) return;
    let ids;
    if (only !== undefined) ids = [only]; // (a file id can be 0) the context menu on a tile that is not ticked: that file only
    else {
      ids = await deleteTargets("Tick the files to delete first.");
      if (!ids) return;
    }
    const idx = memberIndex();
    const members = ids.map((id) => idx.get(id)?.m).filter(Boolean);
    const bytes = members.reduce((a, m) => a + m.size, 0);
    const ok = await ask({
      title: "Delete permanently?",
      text: `${plural(members.length, "file", "files")} (${formatSize(bytes)}) will be deleted from the disk. They do not go to the Recycle Bin and Undo cannot restore them.`,
      items: members.slice(0, 5).map((m) => ({ main: m.name, sub: m.folder })),
      more: members.length > 5 ? `and ${formatCount(members.length - 5)} more` : null,
      cancelText: "Cancel", okText: "Delete permanently", danger: true,
    });
    if (!ok) return;
    setBusy(true, "perm");
    const byId = new Map(members.map((m) => [m.id, m]));
    const name = (id) => byId.get(id)?.name || `file ${id}`;
    try {
      const { report: rep, results } = await api.deleteFilesPermanently(ids);
      for (const id of rep.deleted) state.ticked.delete(id);
      if (results) applyResults(results, true);
      const freed = rep.deleted.reduce((a, id) => a + (byId.get(id)?.size || 0), 0);
      const details = [
        ...rep.refused.map((r) => `${name(r.fileId)}: ${r.reason}`),
        ...rep.failed.map((f) => `${name(f.fileId)}: ${f.message}`),
      ];
      const left = rep.refused.length + rep.failed.length;
      if (rep.deleted.length) {
        toast({
          kind: left ? "error" : "success",
          text: `Deleted ${plural(rep.deleted.length, "file", "files")} (${formatSize(freed)}) permanently.` +
            (left ? ` ${plural(left, "file was", "files were")} left in place:` : ""),
          details,
        });
      } else {
        toast({ kind: "error", text: `No files were deleted. ${plural(left, "file was", "files were")} left in place:`, details });
      }
    } catch (e) {
      toast({ kind: "error", text: `Could not delete the files: ${errText(e)}` });
    } finally { setBusy(false); }
  }

  async function requestDelete() {
    if (busy || !state.results || viewerOpen()) return;
    const ids = await deleteTargets("Tick the files to move to the Recycle Bin first.");
    if (!ids) return;
    const sum = tickedSummary();
    const tickedMembers = tickedMembersOf();
    const ok = await ask({
      title: `Move ${plural(sum.n, "file", "files")} (${formatSize(sum.bytes)}) to the Recycle Bin?`,
      text: "You can undo this until the next scan. A file that cannot go to the Recycle Bin stays where it is.",
      items: tickedMembers.slice(0, 5).map((m) => ({ main: m.name, sub: m.folder })),
      more: tickedMembers.length > 5 ? `and ${formatCount(tickedMembers.length - 5)} more` : null,
      okText: "Move to Recycle Bin", danger: true,
    });
    if (!ok) return;
    setBusy(true);
    const byId = new Map(tickedMembers.map((m) => [m.id, m]));
    const name = (id) => byId.get(id)?.name || `file ${id}`;
    try {
      const { report: rep, results } = await api.deleteFiles(ids);
      if (rep.deleted.length) undoNames.push(rep.deleted.map(name));
      for (const id of rep.deleted) state.ticked.delete(id);
      if (results) applyResults(results, true);
      const freed = rep.deleted.reduce((a, id) => a + (byId.get(id)?.size || 0), 0);
      const details = [
        ...rep.refused.map((r) => `${name(r.fileId)}: ${r.reason}`),
        ...rep.failed.map((f) => `${name(f.fileId)}: ${f.message}`),
      ];
      const left = rep.refused.length + rep.failed.length;
      // files that would not go to the Recycle Bin: point to the permanent delete
      const hint = rep.refused.some((r) => binRefusal(r.reason)) ? " Use Delete permanently for these files." : "";
      if (rep.deleted.length) {
        toast({
          kind: left ? "error" : "success",
          text: `Moved ${plural(rep.deleted.length, "file", "files")} (${formatSize(freed)}) to the Recycle Bin.` +
            (left ? `${hint} ${plural(left, "file was", "files were")} left in place and stay ticked:` : ""),
          details, action: rep.undoDepth > 0 ? { label: "Undo", run: undo } : null,
        });
      } else {
        toast({ kind: "error", text: `No files were moved.${hint} ${plural(left, "file was", "files were")} left in place:`, details });
      }
    } catch (e) {
      toast({ kind: "error", text: `Could not move the files: ${errText(e)}` });
    } finally { setBusy(false); }
  }

  async function undo() {
    if (busy || !state.results || !state.results.undoDepth) return;
    setBusy(true);
    try {
      const { report: res, results } = await api.undoDelete();
      undoNames.pop();
      if (results) applyResults(results, true);
      const left = res.undoDepth || 0;
      toast({
        kind: res.failed.length ? "error" : "success",
        text: `Restored ${plural(res.restored.length, "file", "files")} from the Recycle Bin.` + (res.failed.length ? ` ${plural(res.failed.length, "file", "files")} could not be restored:` : "") +
          (left && !res.failed.length ? ` Undo again to restore the delete before it.` : ""),
        details: res.failed.map((f) => `${f.path.split("\\").pop()}: ${f.reason}`),
      });
    } catch (e) {
      toast({ kind: "error", text: `Undo failed: ${errText(e)}` });
    } finally { setBusy(false); }
  }

  // ---- rendering ----
  function renderSummary() {
    const r = state.results;
    if (!r) return;
    const groups = r.groups.length;
    const dups = r.groups.reduce((a, g) => a + g.members.length - 1, 0);
    const filtered = state.filter.trim() && state.view.length !== groups;
    const parts = r.query ? [
      // find by image: "12 matches for beach.jpg, 48 MB to free"
      h("span", { class: "q-sum" }, h("span", { class: "big-num" }, formatCount(dups)), ` ${dups === 1 ? "match" : "matches"} for `,
        h("strong", { class: "q-name", title: r.query.path }, r.query.name)),
      h("span", { class: "stat" }, h("strong", null, formatSize(r.totalReclaimableBytes)), " to free"),
      filtered ? h("span", { class: "stat" }, "hidden by the filter") : null,
    ].filter(Boolean) : [
      h("span", null, h("span", { class: "big-num" }, formatCount(filtered ? state.view.length : groups)), " ", filtered ? `of ${formatCount(groups)} groups` : groups === 1 ? "group" : "groups"),
      h("span", { class: "stat" }, h("strong", null, formatCount(dups)), dups === 1 ? " duplicate" : " duplicates"),
      h("span", { class: "stat" }, h("strong", null, formatSize(r.totalReclaimableBytes)), " reclaimable"),
    ];
    if (state.errorCount) {
      const b = h("button", { class: "link-btn", type: "button" }, plural(state.errorCount, "unreadable file", "unreadable files"));
      b.addEventListener("click", () => app.showErrors());
      parts.push(b);
    }
    const online = r.summary?.skipped || 0;
    if (online) {
      parts.push(h("span", { class: "stat online", title: "Cloud files that are not on this PC (for example OneDrive “online-only” files). They were not downloaded or compared." },
        plural(online, "online-only file skipped", "online-only files skipped")));
    }
    $("#summary").replaceChildren(...parts);
  }

  // find by image: one group, so sorting, the Keep rule and Auto-select have no meaning;
  // Select exact copies stays (it keeps the search image's identical set on the search image)
  function renderMode() {
    const q = !!state.results?.query;
    sortSel.closest(".select-wrap").hidden = q;
    keepSel.closest(".select-wrap").hidden = q;
    $("#apply-auto").hidden = q;
    scroller.setAttribute("aria-label", q ? "Matches for the search image" : "Duplicate groups");
  }

  function renderSelection() {
    const sum = tickedSummary();
    $("#sel-summary").replaceChildren(...(sum.n ? [h("strong", null, plural(sum.n, "file", "files")), ` ticked, ${formatSize(sum.bytes)}`] : ["Nothing ticked"]));
    delBtn.disabled = busy || !sum.n;
    $("#delete-label").textContent = busy && busyKind === "bin" ? "Moving to the Recycle Bin…" : sum.n ? `Delete ${formatCount(sum.n)}` : "Delete";
    permBtn.disabled = busy || !sum.n;
    permBtn.textContent = busy && busyKind === "perm" ? "Deleting…" : "Delete permanently…";
    delBtn.title = "Move the ticked files to the Recycle Bin (Delete)";
    const r = state.results;
    const depth = r ? r.undoDepth || 0 : 0;
    undoBtn.disabled = busy || !depth;
    undoBtn.title = depth ? undoTitle(r) : "Nothing to undo";
  }

  /** "Restore 3 files: a.jpg, b.png and 1 more (Ctrl+Z)", plus the batches after it. */
  function undoTitle(r) {
    const top = undoNames.length === r.undoDepth ? undoNames[undoNames.length - 1] : null;
    let text = "Restore the files of the last delete";
    if (top && top.length) {
      const n = top.length;
      const shown = top.slice(0, 3);
      const more = n - shown.length;
      text = `Restore ${plural(n, "file", "files")}: ${shown.join(", ")}${more ? ` and ${formatCount(more)} more` : ""}`;
    }
    text += " (Ctrl+Z)";
    if (r.undoDepth > 1) text += `\n${plural(r.undoDepth - 1, "earlier delete", "earlier deletes")} can be undone after it.`;
    return text;
  }

  function renderSettings() {
    const s = state.settings;
    if (!s) return;
    sortSel.value = s.groupSort;
    if (keepChoice === null || (keepChoice !== "preferFolder" && keepChoice !== s.keepRule)) {
      keepChoice = KEEP_RULES.some(([v]) => v === s.keepRule) ? s.keepRule : KEEP_DEFAULT;
    }
    keepSel.value = keepChoice;
    const ts = normTileSize(s.thumbSize);
    if (document.activeElement !== sizeIn) sizeIn.value = String(ts);
    paintSize(Number(sizeIn.value));
    list.setTileMax(ts);
  }

  subscribe((k) => {
    if (k.has("settings")) renderSettings();
    if (k.has("results") || k.has("view") || k.has("errorCount")) renderSummary();
    if (k.has("ticked")) { list.refreshTicks(isTicked); renderSelection(); if (viewerOpen()) refreshViewer(); }
    if (k.has("results")) renderSelection();
    if (k.has("filter") && !k.has("results")) { state.focus = null; list.setGroups(state.view, false); }
    if (k.has("scanning") && state.scanning) closeViewer();
  });
  renderSettings();

  return {
    applyResults,
    undo,
    show(on) {
      scroller.hidden = !on;
      toolbar.hidden = !state.results || state.scanning;
      actionbar.hidden = !state.results || state.scanning;
      if (on) list.onResize();
    },
    clearFilterInput() { filter.value = ""; },
    list,
  };
}
