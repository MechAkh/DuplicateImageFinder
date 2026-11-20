// The stage panels that are not the group list: first run, ready to scan,
// scanning progress and no results. (The video finder's FFmpeg banner has no
// counterpart here.)
import { $, h, icon } from "./dom.js";
import { state, subscribe } from "./state.js";
import { formatCount, formatDuration, plural, elideMiddle } from "./format.js";

// Image finder: the four phases of docs/IPC.md.
const PHASES = [
  ["discovering", "Finding images"],
  ["fingerprinting", "Fingerprinting"],
  ["comparing", "Comparing"],
  ["grouping", "Grouping"],
];
const PHASE_TITLE = {
  discovering: "Finding images",
  fingerprinting: "Fingerprinting images",
  comparing: "Comparing images",
  grouping: "Grouping the copies",
};

export function initPanels(app) {
  const panel = $("#panel");
  let mode = null;
  let scanEls = null;

  function firstRun() {
    const add = h("button", { class: "btn primary", type: "button" }, icon("plus", 16), "Add folders");
    add.addEventListener("click", () => app.pickFolders());
    return h("div", { class: "panel" },
      h("div", { class: "hero" },
        icon("drop", 52),
        h("h1", null, "Drop folders here to find duplicate images"),
        h("p", null, "Folders, drives and network shares all work. Dropping a file adds the folder it is in."),
        add),
      h("ol", { class: "steps" },
        h("li", null, h("strong", null, "Add folders"), h("span", null, "Everything inside them is searched.")),
        h("li", null, h("strong", null, "Scan"), h("span", null, "A second scan reuses the cache and is much faster.")),
        h("li", null, h("strong", null, "Review and recycle"), h("span", null, "Ticked copies go to the Recycle Bin, with Undo."))));
  }

  function ready() {
    const s = state.settings;
    const n = state.folders.length;
    const scan = h("button", { class: "btn primary", type: "button" }, "Scan now");
    scan.addEventListener("click", () => app.startScan());
    return h("div", { class: "panel" }, h("div", { class: "card" },
      h("h1", null, `Scan ${n === 1 ? "1 folder" : `${formatCount(n)} folders`} for duplicate images`),
      h("dl", { class: "kv" },
        h("dt", null, "Subfolders"), h("dd", null, s.recursive ? "Included" : "Not included"),
        h("dt", null, "Cache"), h("dd", null, s.useCache ? (state.cache.rows ? `On, ${formatCount(state.cache.rows)} files known` : "On") : "Off, every file is read again"),
        h("dt", null, "Rotated copies"), h("dd", null, s.matchTransforms ? "On: rotated and mirrored copies match too" : "Off"),
        h("dt", null, "Min match"), h("dd", null, `${s.minMatch}%, set before the scan`)),
      h("div", { class: "row" }, scan, h("span", { class: "hint" }, "You can drop more folders anywhere on the window."))));
  }

  function noResults() {
    const sum = state.lastSummary;
    const filtered = state.results && state.results.groups.length > 0;
    if (filtered) {
      const clear = h("button", { class: "btn", type: "button" }, "Clear the filter");
      clear.addEventListener("click", () => app.setFilter(""));
      return h("div", { class: "panel" }, h("div", { class: "card" },
        h("h1", null, "No groups match the filter"),
        h("p", null, `No file path in the ${plural(state.results.groups.length, "group", "groups")} contains “${state.filter}”.`),
        h("div", { class: "row" }, clear)));
    }
    // image finder: Min match is fixed per scan (IPC.md has no regroup)
    const r = state.results;
    const sm = r ? r.summary : sum;
    if (r && sm && sm.groups > 0) {
      // every group was cut down to one copy by deletes
      const undo = h("button", { class: "btn", type: "button", disabled: !r.undoDepth || null }, "Undo the last delete");
      undo.addEventListener("click", () => app.undo());
      return h("div", { class: "panel" }, h("div", { class: "card" },
        h("h1", null, "Every group is down to one copy"),
        h("p", null, "The deleted files are in the Recycle Bin. Undo restores them until the next scan."),
        h("div", { class: "row" }, undo)));
    }
    const thr = r ? r.minMatch : state.settings.minMatch;
    const scan = h("button", { class: "btn", type: "button" }, "Scan again");
    scan.addEventListener("click", () => app.startScan());
    return h("div", { class: "panel" }, h("div", { class: "card" },
      h("h1", null, sm ? `No duplicates among ${plural(sm.scanned, "image", "images")}` : "No duplicates found"),
      h("p", null, sm
        ? `Scanned in ${formatDuration(sm.elapsedMs / 1000)} at ${thr}% minimum match. A lower minimum match finds looser copies.`
        : `No images match at ${thr}% or more.`),
      sm && sm.skipped ? h("p", null, `${plural(sm.skipped, "online-only file was", "online-only files were")} skipped. Make them available on this PC to include them.`) : null,
      h("div", { class: "row" }, scan, state.errorCount ? errorsLink(state.errorCount) : null)));
  }

  function errorsLink(n) {
    const b = h("button", { class: "link-btn", type: "button" }, `Show the ${plural(n, "unreadable file", "unreadable files")}`);
    b.addEventListener("click", () => app.showErrors());
    return b;
  }

  function scanning() {
    const title = h("div", { class: "scan-title" }, "Starting the scan");
    const step = h("div", { class: "scan-step" }, " ");
    const pct = h("div", { class: "scan-pct" }, "");
    const phases = h("ol", { class: "phases", "aria-label": "Scan steps" });
    const barFill = h("b", { style: { width: "0%" } });
    const bar = h("div", { class: "bar indeterminate", role: "progressbar", "aria-label": "Scan progress", "aria-valuemin": "0", "aria-valuemax": "100" }, barFill);
    const counts = h("span", null, " ");
    const online = h("span", { class: "online", hidden: true, title: "Cloud files that are not on this PC (for example OneDrive “online-only” files). They are not downloaded or read." });
    const bytes = h("span", { class: "bytes" }, "");
    const fps = h("strong", null, "—"), mbs = h("strong", null, "—"), eta = h("strong", null, "—"), errs = h("strong", null, "0");
    const fpsLabel = h("span", null, "Speed");
    const errBtn = h("button", { class: "link-btn", type: "button", hidden: true }, "Show list");
    errBtn.addEventListener("click", () => app.showErrors());
    const errBox = h("div", { class: "stat-box" }, h("span", null, "Unreadable files"), h("div", { class: "row" }, errs, errBtn));
    const current = h("div", { class: "current", "aria-live": "off" }, " ");
    const cancel = h("button", { class: "btn", type: "button" }, "Cancel scan");
    cancel.addEventListener("click", () => app.cancelScan());
    scanEls = { title, step, pct, phases, bar, barFill, counts, online, bytes, fps, fpsLabel, mbs, eta, errs, errBtn, errBox, current };
    return h("div", { class: "panel", style: { maxWidth: "780px" } }, h("div", { class: "card scan" },
      h("div", { class: "scan-head" }, h("div", null, step, title), pct),
      phases,
      h("div", null, bar, h("div", { class: "bar-meta" }, counts, online, bytes)),
      h("div", { class: "stats" },
        h("div", { class: "stat-box" }, fpsLabel, fps),
        h("div", { class: "stat-box" }, h("span", null, "From cache"), mbs),
        h("div", { class: "stat-box" }, h("span", null, "Time left"), eta),
        errBox),
      current,
      h("div", { class: "row" }, cancel)));
  }

  function updateScan() {
    if (!scanEls) return;
    const p = state.progress;
    const list = PHASES;
    const idx = p ? list.findIndex(([k]) => k === p.phase) : -1;
    scanEls.phases.replaceChildren(...list.map(([, label], i) =>
      h("li", { class: i < idx ? "done" : i === idx ? "now" : "", "aria-current": i === idx ? "step" : null }, label)));
    if (!p) return;
    scanEls.step.textContent = `Step ${idx + 1} of ${list.length}`;
    scanEls.title.textContent = PHASE_TITLE[p.phase] || p.phase;
    const known = p.total > 0;
    const frac = known ? Math.min(1, p.done / p.total) : 0;
    scanEls.bar.classList.toggle("indeterminate", !known);
    scanEls.barFill.style.width = `${frac * 100}%`;
    if (known) scanEls.bar.setAttribute("aria-valuenow", String(Math.round(frac * 100)));
    else scanEls.bar.removeAttribute("aria-valuenow");
    scanEls.pct.textContent = known ? `${Math.floor(frac * 100)}%` : "";
    const unit = p.phase === "discovering" || p.phase === "fingerprinting" ? "images" : "steps";
    scanEls.counts.textContent = known ? `${formatCount(p.done)} of ${formatCount(p.total)} ${unit}` : `${formatCount(p.done)} images found`;
    scanEls.bytes.textContent = "";
    const skipped = p.skipped || 0;
    scanEls.online.hidden = !skipped;
    scanEls.online.textContent = skipped ? plural(skipped, "online-only file skipped", "online-only files skipped") : "";
    scanEls.fpsLabel.textContent = p.phase === "discovering" || p.phase === "fingerprinting" ? "Images per second" : "Steps per second";
    scanEls.fps.textContent = p.rate ? formatCount(Math.round(p.rate)) : "—";
    scanEls.mbs.textContent = formatCount(p.cached || 0);
    scanEls.eta.textContent = p.etaSeconds == null ? (p.total == null ? "—" : "Estimating") : formatDuration(p.etaSeconds);
    scanEls.errs.textContent = formatCount(p.failed || 0);
    // the list of unreadable files comes with the results (IPC.md has no live list)
    scanEls.errBtn.hidden = true;
    scanEls.errBox.classList.toggle("has-errors", p.failed > 0);
    const w = scanEls.current.clientWidth - 20;
    scanEls.current.textContent = p.current ? elideMiddle(p.current, w > 0 ? w : 600, `400 12px "Segoe UI Variable Text", "Segoe UI", system-ui, sans-serif`) : " ";
    scanEls.current.title = p.current || "";
  }

  function wantedMode() {
    if (state.scanning) return "scanning";
    if (state.results && state.view.length) return "list";
    if (state.results) return "none";
    return state.folders.length ? "ready" : "first";
  }

  function render(force) {
    const m = wantedMode();
    if (m === mode && !force) { if (m === "scanning") updateScan(); return; }
    mode = m;
    scanEls = null;
    if (m === "first") panel.replaceChildren(firstRun());
    else if (m === "ready") panel.replaceChildren(ready());
    else if (m === "none") panel.replaceChildren(noResults());
    else if (m === "scanning") { panel.replaceChildren(scanning()); updateScan(); }
    else panel.replaceChildren();
    app.onStageMode(m);
  }

  subscribe((k) => {
    if (k.has("progress") && mode === "scanning") updateScan();
    // these change what the ready / empty panels say
    const content = k.has("folders") || k.has("settings") || k.has("cache") || k.has("lastSummary") || k.has("filter") || k.has("results");
    if (k.has("scanning") || k.has("view") || k.has("results") || content) render(content && mode !== "list" && mode !== "scanning");
  });
  render(true);
}
