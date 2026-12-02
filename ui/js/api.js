// Backend adapter: the only module that talks to the backend, and only
// through docs/IPC.md. It turns the image finder's ScanResult (files + groups
// of member file ids) into the view model the shared UI modules use (the
// video finder's shape: groups of members that carry their own file data).
//
// Inside the app (origin tauri.localhost) the mock loads only with ?mock in
// the URL; without the backend the app shows an error page, never fake data.

import { plural } from "./format.js";

const params = new URLSearchParams(location.search);
const T = window.__TAURI__;
const mockAllowed = location.hostname !== "tauri.localhost" || params.has("mock");

export const isMock = !T && mockAllowed;
export const backendMissing = !T && !mockAllowed;

let backend = null;

export async function initApi() {
  if (backendMissing) throw new Error("The app's backend did not load.");
  if (T) {
    backend = {
      invoke: (cmd, args) => T.core.invoke(cmd, args),
      listen: (name, cb) => T.event.listen(name, (e) => cb(e.payload)),
      onDragDrop: (cb) => T.webview.getCurrentWebview().onDragDropEvent((e) => cb(e.payload)),
      thumbUrl: (scanId, fileId, w) => `http://thumb.localhost/${scanId}/${fileId}?w=${w}`,
      pickedUrl: (token, w) => `http://thumb.localhost/picked/${token}?w=${w}`,
    };
    return;
  }
  const mock = await import("./mock.js");
  backend = mock.createMockBackend(params);
}

const call = (cmd, args) => backend.invoke(cmd, args);

/** A rejected command gives a string (IPC.md); normalise anything else to one. */
export function errText(e) {
  if (typeof e === "string") return e;
  if (e && typeof e.message === "string") return e.message;
  try { return JSON.stringify(e); } catch { return String(e); }
}

// Every thumbnail URL is built here, so the scheme can change in one place.
// `w` is in device pixels: Math.round(cssBox × devicePixelRatio).
export function thumbUrl(scanId, fileId, w) {
  return backend.thumbUrl(scanId, fileId, Math.max(1, Math.round(w)));
}

/** The preview of a picked search image (PickedImage.token), before any scan. */
export function pickedUrl(token, w) {
  return backend.pickedUrl(token, Math.max(1, Math.round(w)));
}

/** Mock only: the session state a mock switch starts with ({ mode, query }), else null. */
export async function mockStart() {
  return backend.mockStart ? backend.mockStart() : null;
}

// ---------- settings, app, cache ----------
export const DEFAULT_SETTINGS = {
  recursive: true, minMatch: 90, matchTransforms: false, useCache: true,
  keepRule: "highestResolution", groupSort: "reclaimable", thumbSize: 200, theme: "dark",
};

const cacheView = (c) => ({ rows: c.entries, bytes: c.bytes, path: c.path });

/** Everything the UI needs at start: { appVersion, settings, cache, settingsError }. */
export async function getStartup() {
  let settings = DEFAULT_SETTINGS, settingsError = null;
  try { settings = { ...DEFAULT_SETTINGS, ...(await call("get_settings")) }; }
  catch (e) { settingsError = errText(e); }
  const [info, cache] = await Promise.all([
    call("app_info").catch(() => ({ version: "" })),
    call("cache_info").catch(() => ({ entries: 0, bytes: 0, path: "" })),
  ]);
  return { appVersion: info.version, settings, cache: cacheView(cache), settingsError };
}

export const saveSettings = (settings) => call("set_settings", { settings });
export const setWindowTheme = (theme) => call("set_window_theme", { theme });
export const cacheInfo = async () => cacheView(await call("cache_info"));
export async function clearCache() { await call("clear_cache"); return cacheInfo(); }

// ---------- folders ----------
export const pickFolders = () => call("pick_folders");
/** One folder for "Prefer a folder…": the first one picked, or null on cancel. */
export async function pickFolder() { const p = await call("pick_folders"); return p.length ? p[0] : null; }
export const resolveDrop = (paths) => call("resolve_drop", { paths });

// ---------- the search image (find by image) ----------
/** PickedImage, or null on cancel. */
export const pickImage = () => call("pick_image");
/** The first dropped image as a PickedImage, or null. */
export const resolveDropImage = (paths) => call("resolve_drop_image", { paths });

// ---------- scan ----------
/** queryImage: the search image's path (find by image), or null (find duplicates). */
export function startScan(folders, s, queryImage = null) {
  return call("start_scan", { request: {
    folders, recursive: s.recursive, minMatch: s.minMatch, matchTransforms: s.matchTransforms, useCache: s.useCache,
    queryImage: queryImage || null,
  } });
}
export const cancelScan = () => call("cancel_scan");
export const onScanProgress = (cb) => backend.listen("scan-progress", cb);
export const onScanFinished = (cb) => backend.listen("scan-finished", cb);
/** cb receives { type: "enter"|"over"|"drop"|"leave", paths, position }. */
export const onDragDrop = (cb) => backend.onDragDrop(cb);

// ---------- results: the view model ----------
let raw = null; // the last ScanResult from get_results

const collator = new Intl.Collator(undefined, { sensitivity: "base", numeric: true });
const SORTS = {
  reclaimable: (a, b) => b.reclaimableBytes - a.reclaimableBytes || a.id - b.id,
  count: (a, b) => b.members.length - a.members.length || b.reclaimableBytes - a.reclaimableBytes || a.id - b.id,
  match: (a, b) => a.minMatch - b.minMatch || b.reclaimableBytes - a.reclaimableBytes || a.id - b.id, // lowest match first
  path: (a, b) => collator.compare(a.members[0].path, b.members[0].path) || a.id - b.id,
};

const baseName = (p) => p.split(/[\\/]/).filter(Boolean).pop() || p;

function buildView(r, sort) {
  const files = new Map(r.files.map((f) => [f.id, f]));
  // find by image: the search image (its path is always there; its file id only while it has matches)
  const query = r.queryImage ? { path: r.queryImage, name: baseName(r.queryImage), fileId: r.queryFileId ?? null } : null;
  const refLabel = query ? "the search image" : "the best copy";
  const groups = [];
  let total = 0;
  for (const g of r.groups) {
    const members = [];
    for (const m of g.members) {
      const f = files.get(m.fileId);
      if (!f) continue;
      const isQuery = !!query && m.fileId === query.fileId;
      members.push({
        id: f.id, path: f.path, name: f.name, folder: f.folder, size: f.size,
        mtime: f.modified / 1000, // format.js takes seconds
        width: f.width, height: f.height, format: f.format, decodable: f.decodable,
        reference: m.reference, exact: m.exact, transform: m.transform || "none",
        similarity: m.match,
        relation: isQuery ? "query" : m.reference ? "reference" : m.exact ? "exact" : "similar",
        query: isQuery, refLabel,
        bestResolution: false,
      });
    }
    if (members.length < 2) continue;
    if (query && !members[0].query) continue; // never show matches without their search image
    // "Highest resolution" mark, only when the members differ in resolution
    const px = members.map((m) => m.width * m.height);
    const max = Math.max(...px);
    if (px.some((p) => p !== max)) members.forEach((m, i) => { m.bestResolution = px[i] === max && max > 0; });
    const sum = members.reduce((a, m) => a + m.size, 0);
    const reclaimableBytes = sum - members[0].size; // member 0: the reference, or the best copy left
    total += reclaimableBytes;
    const n = members.length - 1;
    groups.push({
      id: g.id, members, reclaimableBytes,
      minMatch: Math.min(...members.map((m) => m.similarity)),
      allExact: members.every((m) => m.exact),
      // optional header texts, read by grouplist.js; a duplicate group has none
      labels: query ? {
        title: `Matches for ${query.name}`,
        count: plural(n, "match", "matches"),
        keep: "Tick all matches",
        keepTitle: "Tick every match. The search image is never ticked.",
      } : null,
    });
  }
  groups.sort(SORTS[sort] || SORTS.reclaimable);
  return {
    scanId: r.scanId, folders: r.folders, minMatch: r.minMatch, matchTransforms: r.matchTransforms,
    groups, totalReclaimableBytes: total, summary: r.summary,
    errors: r.errors, errorCount: r.errorCount, undoDepth: r.undoDepth || 0,
    query,
  };
}

/** Fetch the last completed scan; null before the first one. */
export async function getResults(sort) {
  raw = await call("get_results");
  return raw ? buildView(raw, sort) : null;
}

/** The same results in another order, with no backend call (the backend has one fixed order). */
export function sortedResults(sort) { return raw ? buildView(raw, sort) : null; }

export const autoSelect = (rule, folder) => call("auto_select", { rule, folder });

/** Store the current Keep rule; the results under it (Best = the copy the rule keeps), or null. */
export async function setKeepRule(rule, folder, sort) {
  raw = await call("set_keep_rule", { rule, folder: folder ?? null });
  return raw ? buildView(raw, sort || currentSort) : null;
}

/** The byte-identical redundant copies: one file of each identical set is kept. */
export const selectExact = (rule, folder) => call("select_exact", { rule, folder: folder ?? null });

/** DeleteReport plus the results after it. */
export async function deleteFiles(ids) {
  const report = await call("delete_files", { fileIds: ids });
  return { report, results: await getResults(currentSort) };
}

/** Permanent delete (no Recycle Bin, no undo): DeleteReport plus the results after it. */
export async function deleteFilesPermanently(ids) {
  const report = await call("delete_files_permanently", { fileIds: ids });
  return { report, results: await getResults(currentSort) };
}

/** RestoreReport plus the results after it. */
export async function undoDelete() {
  const report = await call("undo_delete");
  return { report, results: await getResults(currentSort) };
}

let currentSort = "reclaimable";
/** The sort the results after a delete or undo come in. */
export function setSort(sort) { currentSort = sort; }

export const openFile = (fileId) => call("open_file", { fileId });
export const revealFile = (fileId) => call("reveal_file", { fileId });
export const copyText = (text) => call("copy_text", { text });

/** The files themselves on the Windows clipboard (Paste in Explorer): a ClipboardReport. */
export const copyFiles = (ids, cut) => call("copy_files", { fileIds: ids, cut: !!cut });

/** The ids that left the disk since the scan, plus the results after it (null when none left). */
export async function syncMissing() {
  const ids = await call("sync_missing");
  return { ids, results: ids.length ? await getResults(currentSort) : null };
}

/** { errors (at most 2,000), errorCount } of the last result. */
export function getErrors() {
  return { errors: raw?.errors || [], errorCount: raw?.errorCount || 0 };
}
