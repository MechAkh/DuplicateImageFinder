// Sidebar: folder list (drop zone, Add, Remove, Delete key), options,
// theme and the Scan / Cancel button. Image finder: the rotated-copies switch
// and Min match 70..100 with its per-level hint (it applies to the next scan).
import { $, h, icon } from "./dom.js";
import { state, subscribe } from "./state.js";
import { formatCount, formatSize } from "./format.js";

// Image finder: what each Min match level finds.
export const MATCH_HINT = (v) =>
  v >= 100 ? "Exact copies only: byte-identical files." :
  v >= 95 ? "Near-identical: re-saved and resized copies." :
  v >= 88 ? `Re-saved, resized or lightly edited copies.${v === 90 ? " The default." : ""}` :
  v >= 80 ? "Looser: more matches. Check them before deleting." :
  "Very loose: expect pictures that only look alike.";

export function initSidebar(app) {
  const list = $("#folder-list");
  const removeBtn = $("#remove-folder");
  const scanBtn = $("#scan-btn");
  const recursive = $("#opt-recursive");
  const cache = $("#opt-cache");
  const turns = $("#opt-transforms");
  const thr = $("#opt-threshold");
  const thrOut = $("#threshold-out");
  const thrHint = $("#threshold-hint");

  $("#add-folders").addEventListener("click", () => app.pickFolders());
  removeBtn.addEventListener("click", () => app.removeFolder(state.selectedFolder));
  $("#clear-cache").addEventListener("click", () => app.clearCache());
  scanBtn.addEventListener("click", () => (state.scanning ? app.cancelScan() : app.startScan()));

  recursive.addEventListener("change", () => app.changeSetting({ recursive: recursive.checked }));
  cache.addEventListener("change", () => app.changeSetting({ useCache: cache.checked }));
  turns.addEventListener("change", () => app.changeSetting({ matchTransforms: turns.checked }));
  thr.addEventListener("input", () => {
    paintThreshold(Number(thr.value));
    app.changeSetting({ minMatch: Number(thr.value) });
  });
  for (const r of document.querySelectorAll('input[name="theme"]')) {
    r.addEventListener("change", () => { if (r.checked) app.changeSetting({ theme: r.value }); });
  }

  // folder list: selection with the mouse and the arrows, Delete removes
  list.addEventListener("click", (e) => {
    const item = e.target.closest(".folder");
    if (!item) return;
    app.selectFolder(Number(item.dataset.i));
  });
  list.addEventListener("keydown", (e) => {
    const n = state.folders.length;
    if (!n) return;
    const i = state.selectedFolder;
    if (e.key === "ArrowDown") { e.preventDefault(); app.selectFolder(Math.min(n - 1, i + 1)); }
    else if (e.key === "ArrowUp") { e.preventDefault(); app.selectFolder(Math.max(0, i - 1)); }
    else if (e.key === "Home") { e.preventDefault(); app.selectFolder(0); }
    else if (e.key === "End") { e.preventDefault(); app.selectFolder(n - 1); }
    else if (e.key === "Delete" || e.key === "Backspace") { e.preventDefault(); e.stopPropagation(); if (i >= 0) app.removeFolder(i); }
  });
  list.addEventListener("focus", () => { if (state.selectedFolder < 0 && state.folders.length) app.selectFolder(0); });

  function paintThreshold(v) {
    thrOut.textContent = `${v}%`;
    const r = state.results;
    thrHint.textContent = MATCH_HINT(v) + (r && r.minMatch !== v ? ` The results shown used ${r.minMatch}%: scan again to apply.` : "");
    const lo = Number(thr.min), hi = Number(thr.max);
    thr.style.setProperty("--fill", `${((v - lo) / (hi - lo)) * 100}%`);
  }

  function renderFolders() {
    $("#folder-count").textContent = state.folders.length ? formatCount(state.folders.length) : "";
    if (!state.folders.length) {
      list.replaceChildren(h("div", { class: "folders-empty" }, icon("drop", 22), h("span", null, "Drop folders here"), h("span", null, "or use Add folders")));
      list.removeAttribute("aria-activedescendant");
    } else {
      list.replaceChildren(...state.folders.map((f, i) => h("div", {
        class: "folder", role: "option", id: `folder-${i}`, title: f,
        "aria-selected": i === state.selectedFolder ? "true" : "false", dataset: { i: String(i) },
      }, f)));
      if (state.selectedFolder >= 0) {
        list.setAttribute("aria-activedescendant", `folder-${state.selectedFolder}`);
        document.getElementById(`folder-${state.selectedFolder}`)?.scrollIntoView({ block: "nearest" });
      }
    }
    removeBtn.disabled = state.selectedFolder < 0;
  }

  function renderSettings() {
    const s = state.settings;
    if (!s) return;
    recursive.checked = s.recursive;
    cache.checked = s.useCache;
    turns.checked = s.matchTransforms;
    if (document.activeElement !== thr) thr.value = String(s.minMatch);
    paintThreshold(Number(thr.value));
    for (const r of document.querySelectorAll('input[name="theme"]')) r.checked = r.value === s.theme;
  }

  function renderCache() {
    const c = state.cache;
    $("#cache-stats").textContent = c.rows ? `${formatCount(c.rows)} files, ${formatSize(c.bytes)}` : "empty";
    $("#clear-cache").disabled = !c.rows || state.scanning;
  }

  function renderScan() {
    $("#side-body").disabled = state.scanning;
    const n = state.folders.length;
    if (state.scanning) {
      scanBtn.textContent = "Cancel scan";
      scanBtn.className = "btn big cancel-scan";
      scanBtn.disabled = false;
    } else {
      scanBtn.className = "btn primary big";
      scanBtn.textContent = !n ? "Add a folder to scan" : `Scan ${n === 1 ? "1 folder" : `${formatCount(n)} folders`}`;
      scanBtn.disabled = !n;
    }
  }

  subscribe((k) => {
    if (k.has("folders") || k.has("selectedFolder")) renderFolders();
    if (k.has("settings") || k.has("results")) renderSettings();
    if (k.has("cache") || k.has("scanning")) renderCache();
    if (k.has("folders") || k.has("scanning")) renderScan();
  });
  renderFolders(); renderSettings(); renderCache(); renderScan();
}
