// The only module that talks to the backend (docs/IPC.md). With Tauri it
// uses window.__TAURI__; in a plain browser it loads the mock backend.

const T = window.__TAURI__;
const params = new URLSearchParams(location.search);
// The mock must never stand in for the real backend by accident: inside the
// app (origin tauri.localhost) it loads only when ?mock is in the URL.
const mockAllowed = location.hostname !== "tauri.localhost" || params.has("mock");
export const isMock = !T && mockAllowed;
export const backendMissing = !T && !mockAllowed;

let backend;
if (backendMissing) {
  const fail = () => Promise.reject("The app's backend did not load.");
  backend = {
    invoke: fail,
    listen: async () => () => {},
    onDragDrop: async () => () => {},
    thumbUrl: () => "data:,",
  };
} else if (T) {
  backend = {
    invoke: (cmd, args) => T.core.invoke(cmd, args),
    listen: (name, cb) => T.event.listen(name, (e) => cb(e.payload)),
    onDragDrop: (cb) => T.webview.getCurrentWebview().onDragDropEvent((e) => cb(e.payload)),
    thumbUrl: (scanId, fileId, w) => `http://thumb.localhost/${scanId}/${fileId}?w=${w}`,
  };
} else {
  const mock = await import("./mock.js");
  backend = mock.createMockBackend(params);
}

const call = (cmd, args) => backend.invoke(cmd, args);

export const api = {
  getSettings: () => call("get_settings"),
  setSettings: (settings) => call("set_settings", { settings }),
  setWindowTheme: (theme) => call("set_window_theme", { theme }),
  pickFolders: () => call("pick_folders"),
  resolveDrop: (paths) => call("resolve_drop", { paths }),
  startScan: (request) => call("start_scan", { request }),
  cancelScan: () => call("cancel_scan"),
  getResults: () => call("get_results"),
  autoSelect: (rule, folder) => call("auto_select", { rule, folder }),
  deleteFiles: (fileIds) => call("delete_files", { fileIds }),
  undoDelete: () => call("undo_delete"),
  openFile: (fileId) => call("open_file", { fileId }),
  revealFile: (fileId) => call("reveal_file", { fileId }),
  copyText: (text) => call("copy_text", { text }),
  cacheInfo: () => call("cache_info"),
  clearCache: () => call("clear_cache"),
  appInfo: () => call("app_info"),
};

export const onScanProgress = (cb) => backend.listen("scan-progress", cb);
export const onScanFinished = (cb) => backend.listen("scan-finished", cb);
export const onDragDrop = (cb) => backend.onDragDrop(cb);

// Every thumbnail URL is built here, so the scheme can change in one place.
// `w` is in device pixels.
export function thumbUrl(scanId, fileId, w) {
  return backend.thumbUrl(scanId, fileId, Math.max(1, Math.round(w)));
}

// Command rejections are plain strings (IPC.md); normalise anything else.
export function errText(e) {
  if (typeof e === "string") return e;
  if (e && typeof e.message === "string") return e.message;
  try { return JSON.stringify(e); } catch { return String(e); }
}
