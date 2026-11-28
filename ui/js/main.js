// Boot and app-level actions: settings, folders, scan, events, drag and drop.
import * as api from "./api.js";
import { errText, isMock, backendMissing } from "./api.js";
import { $, h, icon, debounce } from "./dom.js";
import { state, set, subscribe } from "./state.js";
import { formatSize, formatDuration, formatCount, plural } from "./format.js";
import { initSidebar } from "./sidebar.js";
import { initPanels } from "./panels.js";
import { initResults } from "./results.js";
import { info, toast } from "./dialogs.js";
import "./contextmenu.js";

let results = null;

// ---------- settings ----------
const saveSettings = debounce(async () => {
  try {
    const s = await api.saveSettings({ ...state.settings });
    // keep values the user changed while the save was in flight (the two sliders)
    set({ settings: { ...s, minMatch: state.settings.minMatch, thumbSize: state.settings.thumbSize ?? s.thumbSize } });
  } catch (e) { toast({ kind: "error", text: `Could not save the settings: ${errText(e)}` }); }
}, 300);

function applyTheme(theme) {
  document.documentElement.dataset.theme = theme === "light" || theme === "system" ? theme : "dark";
}

const app = {
  changeSetting(patch) {
    set({ settings: { ...state.settings, ...patch } });
    if (patch.theme) {
      applyTheme(patch.theme);
      api.setWindowTheme(patch.theme).catch(() => {});
    }
    saveSettings();
  },
  setFilter(text) {
    if (!text) results.clearFilterInput();
    set({ filter: text });
  },
  undo() { return results.undo(); },

  // ---------- folders ----------
  addFolders(paths) {
    const have = new Set(state.folders.map((f) => f.toLowerCase()));
    const add = paths.filter((p) => p && !have.has(p.toLowerCase()) && (have.add(p.toLowerCase()), true));
    if (!add.length) return 0;
    const folders = [...state.folders, ...add];
    set({ folders, selectedFolder: folders.length - 1 });
    return add.length;
  },
  async pickFolders() {
    if (state.scanning) return;
    try {
      const paths = await api.pickFolders();
      if (paths.length) app.addFolders(paths);
    } catch (e) { toast({ kind: "error", text: `Could not open the folder dialog: ${errText(e)}` }); }
  },
  removeFolder(i) {
    if (state.scanning || i < 0 || i >= state.folders.length) return;
    const folders = state.folders.filter((_, k) => k !== i);
    set({ folders, selectedFolder: folders.length ? Math.min(i, folders.length - 1) : -1 });
  },
  selectFolder(i) { set({ selectedFolder: i }); },

  // ---------- mode and the search image (session state only, not in Settings) ----------
  setMode(mode) {
    if (state.scanning) return;
    set({ mode: mode === "image" ? "image" : "dup" });
  },
  async pickImage() {
    if (state.scanning) return;
    try {
      const p = await api.pickImage();
      if (p) set({ query: p, mode: "image" });
    } catch (e) { toast({ kind: "error", text: `Could not open the image dialog: ${errText(e)}` }); }
  },
  clearImage() {
    if (state.scanning) return;
    set({ query: null });
  },

  async clearCache() {
    try {
      const c = await api.clearCache();
      set({ cache: c });
      toast({ text: "Cache cleared. The next scan reads every file again." });
    } catch (e) { toast({ kind: "error", text: `Could not clear the cache: ${errText(e)}` }); }
  },

  // ---------- scan ----------
  async startScan() {
    if (state.scanning || !state.folders.length) return;
    const byImage = state.mode === "image";
    if (byImage && !state.query) return;
    saveSettings.flush();
    try {
      await api.startScan(state.folders.slice(), state.settings, byImage ? state.query.path : null);
      state.ticked.clear();
      // the previous results stay in the backend until this scan completes
      set({ scanning: true, results: null, filter: "", focus: null, lastSummary: null });
      results.clearFilterInput();
    } catch (e) { toast({ kind: "error", text: `The scan did not start: ${errText(e)}` }); }
  },
  async cancelScan() {
    try { await api.cancelScan(); } catch (e) { toast({ kind: "error", text: `Could not cancel: ${errText(e)}` }); }
  },
  async showErrors() {
    const { errors, errorCount } = api.getErrors();
    const text = errorCount > errors.length
      ? `These files were skipped. The rest of the scan is not affected. Showing the first ${formatCount(errors.length)} of ${formatCount(errorCount)}.`
      : "These files were skipped. The rest of the scan is not affected.";
    await info(errorCount ? plural(errorCount, "file could not be read", "files could not be read") : "No unreadable files",
      errorCount ? text : null,
      errors.map((e) => ({ main: e.path, sub: e.message })));
  },

  onStageMode(mode) {
    if (results) results.show(mode === "list");
  },
};

async function loadResults() {
  const r = await api.getResults(state.settings.groupSort);
  if (r) {
    if (!state.folders.length && r.folders?.length) set({ folders: [...r.folders], selectedFolder: -1 });
    results.applyResults(r, false);
  }
  return r;
}

async function onFinished(f) {
  if (f.status === "completed") {
    try {
      set({ lastSummary: f.summary });
      const r = await loadResults();
      const s = f.summary;
      if (s && r?.query) {
        const name = r.query.name;
        toast({ kind: "success", text: s.duplicates
          ? `Found ${plural(s.duplicates, "match", "matches")} for ${name} in ${plural(s.scanned, "image", "images")}. ${formatSize(s.reclaimable)} can be freed.`
          : `No matches for ${name} in ${plural(s.scanned, "image", "images")}. The search took ${formatDuration(s.elapsedMs / 1000)}.` });
      } else if (s) {
        toast({ kind: "success", text: s.groups
          ? `Found ${plural(s.groups, "group", "groups")} with ${plural(s.duplicates, "duplicate", "duplicates")} in ${plural(s.scanned, "image", "images")}. ${formatSize(s.reclaimable)} can be freed.`
          : `No duplicates in ${plural(s.scanned, "image", "images")}. The scan took ${formatDuration(s.elapsedMs / 1000)}.` });
      }
    } catch (e) { toast({ kind: "error", text: `Could not load the results: ${errText(e)}` }); }
    set({ scanning: false, progress: null });
    api.cacheInfo().then((c) => set({ cache: c })).catch(() => {});
    return;
  }
  // a cancelled or failed scan changes nothing: show the previous results again
  try { await loadResults(); } catch { /* none */ }
  set({ scanning: false, progress: null });
  if (f.status === "cancelled") toast({ text: "Scan cancelled. Nothing was changed." });
  else await info("The scan failed", f.message || "The scan stopped with an unknown error. Nothing was changed.");
}

// ---------- drag and drop ----------
function installDrop() {
  const veil = $("#drop-veil");
  return api.onDragDrop(async (p) => {
    if (p.type === "enter" || p.type === "over") { if (!state.scanning) veil.hidden = false; return; }
    veil.hidden = true;
    if (p.type !== "drop" || !p.paths?.length) return;
    if (state.scanning) { toast({ text: "Wait for the scan to finish, then drop the folders again." }); return; }
    if (state.mode === "image") { await dropByImage(p.paths); return; }
    try {
      const dirs = await api.resolveDrop(p.paths);
      const n = app.addFolders(dirs);
      toast({ text: n ? `Added ${plural(n, "folder", "folders")}.` : "These folders are already in the list." });
    } catch (e) { toast({ kind: "error", text: `Could not add the dropped items: ${errText(e)}` }); }
  });
}

// Find by image: the first dropped image becomes the search image; only the
// dropped folders themselves are added (an image file never adds its folder).
// resolve_drop keeps a dropped folder as it is and turns a file into its
// folder, so a folder is a result that equals one of the dropped paths.
const normPath = (s) => s.replace(/[\\/]+$/, "").toLowerCase();
async function dropByImage(paths) {
  const said = [];
  try {
    const img = await api.resolveDropImage(paths);
    const rest = img ? paths.filter((x) => normPath(x) !== normPath(img.path)) : paths;
    if (img) { set({ query: img }); said.push(`Searching for ${img.name}.`); }
    if (rest.length) {
      const dropped = new Set(rest.map(normPath));
      const dirs = (await api.resolveDrop(rest)).filter((d) => dropped.has(normPath(d)));
      const n = app.addFolders(dirs);
      if (n) said.push(`Added ${plural(n, "folder", "folders")}.`);
      else if (dirs.length) said.push("These folders are already in the list.");
    }
    toast({ text: said.length ? said.join(" ") : "Drop one image to search for, or folders to search in." });
  } catch (e) { toast({ kind: "error", text: `Could not use the dropped items: ${errText(e)}` }); }
}

function fillIcons() {
  for (const el of document.querySelectorAll("[data-icon]")) {
    el.replaceChildren(icon(el.dataset.icon, el.classList.contains("veil-ico") ? 40 : 16));
  }
}

// Image finder: inside the app without its backend, an error page and nothing else.
function showBackendMissing() {
  document.body.replaceChildren(h("div", { class: "fatal", id: "fatal", role: "alert" },
    icon("warn", 40),
    h("h1", null, "The app's backend did not load"),
    h("p", null, "Nothing can be scanned or deleted. Close Duplicate Image Finder and start it again. If this keeps happening, reinstall it.")));
}

async function boot() {
  if (backendMissing) { showBackendMissing(); return; }
  fillIcons();
  await api.initApi();
  const st = await api.getStartup();
  applyTheme(st.settings.theme);
  api.setWindowTheme(st.settings.theme).catch(() => {});
  api.setSort(st.settings.groupSort);
  $("#app-version").textContent = st.appVersion ? `Version ${st.appVersion}` : "";
  // the mode is "Find duplicates" at each launch; a mock switch may start elsewhere
  const ms = isMock ? await api.mockStart() : null;
  set({ appVersion: st.appVersion, settings: st.settings, cache: st.cache, scanning: false, folders: [], selectedFolder: -1,
    mode: ms?.mode === "image" ? "image" : "dup", query: ms?.query || null });
  initSidebar(app);
  results = initResults(app);
  initPanels(app);
  if (st.settingsError) toast({ kind: "error", text: `The settings could not be read; using the defaults: ${st.settingsError}` });

  await api.onScanProgress((p) => set({ progress: p, scanning: true }));
  await api.onScanFinished(onFinished);
  await installDrop();

  try { await loadResults(); }
  catch (e) { toast({ kind: "error", text: `Could not load the results: ${errText(e)}` }); }

  if (isMock) {
    window.addEventListener("mock-action", (e) => {
      const name = state.results?.groups.flatMap((g) => g.members).find((m) => m.id === e.detail.id)?.name;
      const what = e.detail.cmd === "open_file" ? "open in the default app" : "show in Explorer";
      toast({ text: `Mock backend: would ${what}: ${name || e.detail.id}` });
    });
  }
}

subscribe(() => {});
boot().catch((e) => {
  console.error(e);
  toast({ kind: "error", text: `The app could not start: ${errText(e)}` });
});
