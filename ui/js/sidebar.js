// Sidebar: folder list (drop zone, Add, Remove, Delete key), options,
// theme and the Scan / Cancel button. Image finder: the rotated-copies switch
// and Min match 70..100 with its per-level hint (it applies to the next scan).
import { $, h, icon } from "./dom.js";
import { state, subscribe } from "./state.js";
import { formatCount, formatSize } from "./format.js";
import { pickedUrl } from "./api.js";

// the CSS box of the search image preview (=app.css .qthumb)
const QTHUMB_W = 84;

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

  const querySec = $("#query-sec");
  const slot = $("#query-slot");
  const pickBtn = $("#pick-image");
  const clearBtn = $("#clear-image");

  for (const r of document.querySelectorAll('input[name="mode"]')) {
    r.addEventListener("change", () => { if (r.checked) app.setMode(r.value); });
  }
  pickBtn.addEventListener("click", () => app.pickImage());
  clearBtn.addEventListener("click", () => app.clearImage());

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
    const nf = n === 1 ? "1 folder" : `${formatCount(n)} folders`;
    if (state.scanning) {
      scanBtn.textContent = "Cancel scan";
      scanBtn.className = "btn big cancel-scan";
      scanBtn.disabled = false;
    } else if (state.mode === "image") {
      scanBtn.className = "btn primary big";
      scanBtn.textContent = !state.query ? "Choose an image" : !n ? "Add a folder to search" : `Find matches in ${nf}`;
      scanBtn.disabled = !state.query || !n;
    } else {
      scanBtn.className = "btn primary big";
      scanBtn.textContent = !n ? "Add a folder to scan" : `Scan ${nf}`;
      scanBtn.disabled = !n;
    }
  }

  // ---- mode and the search image ----
  function renderMode() {
    const byImage = state.mode === "image";
    for (const r of document.querySelectorAll('input[name="mode"]')) r.checked = r.value === (byImage ? "image" : "dup");
    querySec.hidden = !byImage;
    $("#drop-veil-text").textContent = byImage ? "Drop an image or folders" : "Drop to add these folders";
  }

  let shownToken = null;
  function renderQuery() {
    const q = state.query;
    $("#pick-image-label").textContent = q ? "Change" : "Choose image";
    pickBtn.title = q ? "Choose another image to search for" : "Choose the image to search for";
    clearBtn.hidden = !q;
    clearBtn.setAttribute("aria-label", q ? `Remove the search image ${q.name}` : "Remove the search image");
    if (!q) {
      shownToken = null;
      slot.className = "qslot empty";
      slot.removeAttribute("aria-label");
      slot.replaceChildren(h("div", { class: "qslot-empty" }, icon("image", 22), h("span", null, "Drop an image here"), h("span", null, "or use Choose image")));
      return;
    }
    if (shownToken === q.token) return; // the same image: keep the loaded preview
    shownToken = q.token;
    slot.className = "qslot";
    const ext = (q.name.match(/\.([^.]+)$/) || [, "Image"])[1].toUpperCase();
    const ph = () => h("span", { class: "ph" }, icon("image", 18), h("b", null, ext), h("span", null, "No preview"));
    const thumb = h("div", { class: "qthumb loading" });
    const img = h("img", { alt: "", decoding: "async", draggable: "false" });
    img.addEventListener("load", () => thumb.classList.remove("loading"), { once: true });
    // 404 / 415 (a format that cannot be shown): the usual placeholder
    img.addEventListener("error", () => { thumb.classList.remove("loading"); thumb.classList.add("no-preview"); thumb.replaceChildren(ph()); }, { once: true });
    img.src = pickedUrl(q.token, QTHUMB_W * (window.devicePixelRatio || 1));
    thumb.append(img);
    slot.replaceChildren(thumb, h("div", { class: "qinfo" },
      h("div", { class: "qname", title: q.name }, q.name),
      h("div", { class: "qfolder", title: q.path }, q.folder)));
    slot.setAttribute("aria-label", `Search image: ${q.name} in ${q.folder}`);
  }

  subscribe((k) => {
    if (k.has("folders") || k.has("selectedFolder")) renderFolders();
    if (k.has("settings") || k.has("results")) renderSettings();
    if (k.has("cache") || k.has("scanning")) renderCache();
    if (k.has("mode")) renderMode();
    if (k.has("query")) renderQuery();
    if (k.has("folders") || k.has("scanning") || k.has("mode") || k.has("query")) renderScan();
  });
  renderFolders(); renderSettings(); renderCache(); renderMode(); renderQuery(); renderScan();
}
