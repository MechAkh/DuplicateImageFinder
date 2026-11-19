// Virtualised results. Each group card is flattened into one head item and
// one item per row of tiles; every item has a computed height, so the DOM
// only ever holds the items near the viewport, however large a group is.
// A group's tiles wrap into rows (a contact sheet), never a sideways strip.
import { el, icon, elidePath, fmtBytes, fmtDate, fmtInt, fmtPct, TRANSFORM_LABEL } from "./util.js";
import { thumbUrl } from "./api.js";

const PAD_X = 20;      // .vi left/right inset (CSS)
const ROW_PAD = 12;    // .vi-row horizontal padding (CSS)
const GAP = 10;        // gap between tiles
const HEAD_H = 50;
const CARD_GAP = 14;
const LIST_PAD = 14;
const CAP_H = 72;      // caption block height

export class ResultsList {
  constructor(scroller, spacer, model) {
    this.sc = scroller;
    this.sp = spacer;
    this.m = model; // { fileById, isMarked(id), scanId(), callbacks… }
    this.groups = [];
    this.thumb = 200;
    this.nodes = new Map(); // item index → element
    this.focusId = null;
    this.loc = new Map();   // fileId → [groupIndex, memberIndex]
    this.layoutKey = "";
    this.raf = 0;
    this.sc.addEventListener("scroll", () => this.schedule(), { passive: true });
    new ResizeObserver(() => this.relayout(true)).observe(this.sc);
    this.bindEvents();
  }

  // ---------- data ----------
  setData(groups, { keepScroll = false } = {}) {
    const anchor = keepScroll ? this.anchor() : null;
    this.groups = groups;
    this.loc.clear();
    groups.forEach((vg, gi) => vg.present.forEach((mm, mi) => this.loc.set(mm.fileId, [gi, mi])));
    if (this.focusId != null && !this.loc.has(this.focusId)) this.focusId = null;
    this.layoutKey = "";
    this.relayout(false, anchor);
    if (!keepScroll) this.sc.scrollTop = 0;
  }
  setTileSize(px) { if (px !== this.thumb) { this.thumb = px; const a = this.anchor(); this.layoutKey = ""; this.relayout(false, a); } }

  // The group nearest the top of the viewport, to keep in place on relayout.
  anchor() {
    if (!this.tops || !this.n) return null;
    const i = this.findItem(this.sc.scrollTop);
    const gi = this.gidx[i];
    const gTop = this.tops[this.firstItem[gi]];
    return { id: this.groups[gi]?.g.id, offset: this.sc.scrollTop - gTop };
  }

  // ---------- layout ----------
  relayout(fromResize, anchor) {
    const inner = this.sc.clientWidth - 2 * PAD_X - 2 * ROW_PAD - 2;
    if (inner <= 0) { // hidden: forget the layout, redo it when shown
      this.layoutKey = ""; this.n = 0;
      for (const node of this.nodes.values()) node.remove();
      this.nodes.clear();
      return;
    }
    let cols = Math.max(1, Math.floor((inner + GAP) / (this.thumb + GAP)));
    let tileW = Math.floor((inner - GAP * (cols - 1)) / cols);
    if (cols === 1) tileW = Math.min(tileW, Math.round(this.thumb * 1.5));
    const key = `${cols}:${tileW}:${this.groups.length}`;
    if (fromResize && key === this.layoutKey) { this.schedule(); return; }
    if (fromResize && !anchor) anchor = this.anchor();
    this.layoutKey = key;
    this.cols = cols;
    this.tileW = tileW;
    this.imgH = Math.round(tileW * 0.75);
    this.tileH = this.imgH + CAP_H + 2;
    const rowH = this.tileH + GAP;

    let n = 0;
    for (const vg of this.groups) n += 1 + Math.ceil(vg.present.length / cols);
    this.n = n;
    this.tops = new Float64Array(n);
    this.hs = new Float32Array(n);
    this.kind = new Uint8Array(n);
    this.gidx = new Int32Array(n);
    this.row = new Int32Array(n);
    this.firstItem = new Int32Array(this.groups.length);
    let y = LIST_PAD, i = 0;
    this.groups.forEach((vg, gi) => {
      this.firstItem[gi] = i;
      this.tops[i] = y; this.hs[i] = HEAD_H; this.kind[i] = 0; this.gidx[i] = gi; this.row[i] = -1;
      y += HEAD_H; i++;
      const rows = Math.ceil(vg.present.length / cols);
      for (let r = 0; r < rows; r++) {
        const h = rowH + (r === rows - 1 ? 2 : 0);
        this.tops[i] = y; this.hs[i] = h; this.kind[i] = 1; this.gidx[i] = gi; this.row[i] = r;
        y += h; i++;
      }
      y += CARD_GAP;
    });
    this.total = y + LIST_PAD;
    this.sp.style.height = `${this.total}px`;
    for (const node of this.nodes.values()) node.remove();
    this.nodes.clear();
    if (anchor) {
      const gi = this.groups.findIndex((vg) => vg.g.id === anchor.id);
      if (gi >= 0) this.sc.scrollTop = Math.max(0, this.tops[this.firstItem[gi]] + Math.min(anchor.offset, 400));
    }
    this.render();
  }

  findItem(y) { // first item whose bottom is below y
    let lo = 0, hi = this.n - 1;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (this.tops[mid] + this.hs[mid] <= y) lo = mid + 1; else hi = mid;
    }
    return lo;
  }

  schedule() {
    if (this.raf) return;
    this.raf = requestAnimationFrame(() => { this.raf = 0; this.render(); });
  }

  render() {
    if (!this.n) { for (const nd of this.nodes.values()) nd.remove(); this.nodes.clear(); return; }
    const st = this.sc.scrollTop, vh = this.sc.clientHeight;
    const from = st - vh * 0.5, to = st + vh * 1.5;
    const keep = new Set();
    for (let i = this.findItem(Math.max(0, from)); i < this.n && this.tops[i] < to; i++) {
      keep.add(i);
      if (!this.nodes.has(i)) {
        const node = this.kind[i] === 0 ? this.makeHead(i) : this.makeRow(i);
        this.nodes.set(i, node);
        this.sp.append(node);
      }
    }
    for (const [i, node] of this.nodes) if (!keep.has(i)) { node.remove(); this.nodes.delete(i); }
    this.syncTabStop();
  }

  // ---------- nodes ----------
  makeHead(i) {
    const vg = this.groups[this.gidx[i]];
    const node = el("div", { class: "vi vi-head", dataset: { gi: this.gidx[i] } });
    node.style.top = `${this.tops[i]}px`;
    node.style.height = `${this.hs[i]}px`;
    this.fillHead(node, vg);
    return node;
  }
  fillHead(node, vg) {
    const kind = vg.allExact
      ? el("span", { class: "g-kind exact" }, el("span", { class: "dot" }), "Exact copies")
      : el("span", { class: "g-kind" }, el("span", { class: "dot" }), `Similar, at least ${fmtPct(vg.minMatch)}`);
    const all = vg.present.every((mm) => this.m.isMarked(mm.fileId));
    const keepBest = el("button", { class: "btn btn-ghost btn-sm", type: "button", dataset: { gact: "keep" }, text: "Keep best only" });
    const clear = el("button", { class: "btn btn-ghost btn-sm", type: "button", dataset: { gact: "clear" }, text: "Clear" });
    node.replaceChildren(...[
      el("span", { class: "g-count", text: `${vg.present.length} files` }),
      kind,
      el("span", { class: "g-size" }, el("b", { text: fmtBytes(vg.reclaimable) }), " reclaimable"),
      all ? el("span", { class: "g-warn" }, icon("warn", "ic-sm"), "Every copy is marked") : null,
      el("span", { class: "g-actions" }, keepBest, clear),
    ].filter(Boolean));
  }

  makeRow(i) {
    const gi = this.gidx[i], r = this.row[i];
    const vg = this.groups[gi];
    const rows = Math.ceil(vg.present.length / this.cols);
    const node = el("div", { class: `vi vi-row${r === rows - 1 ? " last" : ""}`, role: "row" });
    node.style.top = `${this.tops[i]}px`;
    node.style.height = `${this.hs[i]}px`;
    node.style.gridTemplateColumns = `repeat(${this.cols}, ${this.tileW}px)`;
    node.style.columnGap = `${GAP}px`;
    const end = Math.min(vg.present.length, (r + 1) * this.cols);
    for (let mi = r * this.cols; mi < end; mi++) node.append(this.makeTile(vg, vg.present[mi]));
    return node;
  }

  makeTile(vg, mm) {
    const f = this.m.fileById.get(mm.fileId);
    const marked = this.m.isMarked(f.id);
    const tile = el("div", {
      class: `tile${marked ? " marked" : ""}${mm.reference ? " ref" : ""}`, role: "gridcell", tabindex: "-1",
      dataset: { id: f.id }, "aria-label": `${f.name} in ${f.folder}`, "aria-selected": marked ? "true" : "false",
    });
    tile.style.height = `${this.tileH}px`;
    const box = el("div", { class: "tile-img" });
    box.style.height = `${this.imgH}px`;
    if (f.decodable) {
      const img = el("img", { alt: "", class: "loading", decoding: "async", draggable: "false" });
      img.addEventListener("load", () => img.classList.remove("loading"), { once: true });
      img.addEventListener("error", () => img.replaceWith(placeholder(f)), { once: true });
      img.src = thumbUrl(this.m.scanId(), f.id, Math.max(this.tileW, this.imgH) * (window.devicePixelRatio || 1));
      box.append(img);
    } else {
      box.append(placeholder(f));
    }
    const cb = el("input", { type: "checkbox", tabindex: "-1", "aria-label": "Marked for deletion" });
    cb.checked = marked;
    const mark = el("label", { class: "mark", title: "Mark for deletion" }, cb, icon("trash", "ic-sm"));
    const badges = el("div", { class: "badges" });
    if (mm.reference) badges.append(el("span", { class: "chip chip-best" }, icon("star", "ic-sm"), "Best"));
    else badges.append(el("span", { class: "chip", text: mm.exact ? "Exact" : fmtPct(mm.match) }));
    box.append(mark, badges);
    if (mm.transform !== "none") {
      box.append(el("span", { class: "chip chip-xf" }, icon(mm.transform.startsWith("flip") ? "compare" : "rotate", "ic-sm"), TRANSFORM_LABEL[mm.transform]));
    }
    const acts = el("div", { class: "hover-acts" });
    for (const [act, ic, label] of [["open", "open", "Open"], ["reveal", "reveal", "Show in Explorer"], ["view", "view", "View larger"]]) {
      const b = el("button", { type: "button", tabindex: "-1", dataset: { act }, title: label, "aria-label": label });
      b.append(icon(ic, "ic-sm"));
      acts.append(b);
    }
    box.append(acts, el("div", { class: "ribbon", text: "Will be deleted" }));
    const maxChars = Math.max(14, Math.floor((this.tileW - 20) / 6.4));
    const res = f.width ? `${fmtInt(f.width)} × ${fmtInt(f.height)}` : f.format;
    const cap = el("div", { class: "cap" },
      el("span", { class: "cap-name", text: f.name, title: f.name }),
      el("span", { class: "cap-folder", text: elidePath(f.folder, maxChars), title: f.folder }),
      el("span", { class: "cap-meta", text: `${res}   ${fmtBytes(f.size)}   ${fmtDate(f.modified)}` }));
    cap.style.height = `${CAP_H}px`;
    tile.append(box, cap);
    return tile;
  }

  // Update marks in place on every rendered tile and head.
  refreshMarks() {
    for (const node of this.nodes.values()) {
      if (node.classList.contains("vi-head")) { this.fillHead(node, this.groups[+node.dataset.gi]); continue; }
      for (const t of node.children) {
        const on = this.m.isMarked(+t.dataset.id);
        t.classList.toggle("marked", on);
        t.setAttribute("aria-selected", on ? "true" : "false");
        const cb = t.querySelector("input");
        if (cb) cb.checked = on;
      }
    }
  }

  tileNode(id) { return this.sp.querySelector(`.tile[data-id="${id}"]`); }

  syncTabStop() {
    let any = false;
    for (const t of this.sp.querySelectorAll(".tile")) {
      const on = +t.dataset.id === this.focusId;
      t.tabIndex = on ? 0 : -1;
      any ||= on;
    }
    if (!any && this.n) { // no layout reads here: use the computed item tops
      for (let i = this.findItem(this.sc.scrollTop); i < this.n; i++) {
        const node = this.nodes.get(i);
        if (!node) break;
        if (this.kind[i] === 1 && node.firstElementChild) { node.firstElementChild.tabIndex = 0; break; }
      }
    }
  }

  // ---------- focus and keyboard ----------
  focusFile(id, { scroll = true } = {}) {
    if (!this.loc.has(id)) return;
    this.focusId = id;
    if (scroll) this.scrollToFile(id);
    this.render();
    this.tileNode(id)?.focus({ preventScroll: true });
  }
  scrollToFile(id) {
    const [gi, mi] = this.loc.get(id);
    const i = this.firstItem[gi] + 1 + Math.floor(mi / this.cols);
    const top = this.tops[i], bottom = top + this.hs[i];
    const st = this.sc.scrollTop, vh = this.sc.clientHeight;
    const headTop = this.tops[this.firstItem[gi]];
    if (top < st + 8) this.sc.scrollTop = Math.max(0, (i === this.firstItem[gi] + 1 ? headTop : top) - 8);
    else if (bottom > st + vh - 8) this.sc.scrollTop = bottom - vh + 8;
  }
  move(key) {
    let id = this.focusId;
    if (id == null || !this.loc.has(id)) {
      const t = this.sp.querySelector(".tile[tabindex='0']") || this.sp.querySelector(".tile");
      if (t) this.focusFile(+t.dataset.id);
      return;
    }
    let [gi, mi] = this.loc.get(id);
    const c = this.cols;
    const len = (g) => this.groups[g].present.length;
    const col = mi % c;
    if (key === "ArrowRight") {
      if (mi + 1 < len(gi)) mi++; else if (gi + 1 < this.groups.length) { gi++; mi = 0; }
    } else if (key === "ArrowLeft") {
      if (mi > 0) mi--; else if (gi > 0) { gi--; mi = len(gi) - 1; }
    } else if (key === "ArrowDown") {
      const lastRow = Math.floor((len(gi) - 1) / c);
      if (Math.floor(mi / c) < lastRow) mi = Math.min(mi + c, len(gi) - 1);
      else if (gi + 1 < this.groups.length) { gi++; mi = Math.min(col, len(gi) - 1); }
    } else if (key === "ArrowUp") {
      if (mi >= c) mi -= c;
      else if (gi > 0) { gi--; const lr = Math.floor((len(gi) - 1) / c); mi = Math.min(lr * c + col, len(gi) - 1); }
    } else if (key === "Home") { gi = 0; mi = 0; }
    else if (key === "End") { gi = this.groups.length - 1; mi = len(gi) - 1; }
    this.focusFile(this.groups[gi].present[mi].fileId);
  }

  bindEvents() {
    const idOf = (e) => { const t = e.target.closest(".tile"); return t ? +t.dataset.id : null; };
    const groupOf = (e) => { const h = e.target.closest(".vi-head"); return h ? this.groups[+h.dataset.gi] : null; };
    this.sp.addEventListener("change", (e) => {
      if (e.target.matches(".mark input")) { const id = idOf(e); this.focusId = id; this.m.onToggle(id); }
    });
    this.sp.addEventListener("click", (e) => {
      const ga = e.target.closest("[data-gact]");
      if (ga) { const vg = groupOf(e); if (ga.dataset.gact === "keep") this.m.onKeepBest(vg); else this.m.onClearGroup(vg); return; }
      const id = idOf(e);
      if (id == null) return;
      const act = e.target.closest("[data-act]");
      if (act) { this.focusId = id; this.syncTabStop(); this.m.onAction(act.dataset.act, id); return; }
      if (!e.target.closest(".mark")) this.focusFile(id, { scroll: false });
    });
    this.sp.addEventListener("dblclick", (e) => {
      const id = idOf(e);
      if (id != null && !e.target.closest(".mark, [data-act]")) this.m.onAction("view", id);
    });
    this.sp.addEventListener("contextmenu", (e) => {
      const id = idOf(e);
      if (id == null) return;
      e.preventDefault();
      this.focusFile(id, { scroll: false });
      this.m.onContext(id, e.clientX, e.clientY);
    });
    this.sp.addEventListener("focusin", (e) => {
      const t = e.target.closest(".tile");
      if (t && e.target === t) { this.focusId = +t.dataset.id; this.syncTabStop(); }
    });
    this.sp.addEventListener("keydown", (e) => {
      if (!e.target.classList.contains("tile")) return;
      const id = +e.target.dataset.id;
      if (["ArrowRight", "ArrowLeft", "ArrowDown", "ArrowUp", "Home", "End"].includes(e.key)) { e.preventDefault(); this.move(e.key); }
      else if (e.key === " ") { e.preventDefault(); this.m.onToggle(id); }
      else if (e.key === "Enter") { e.preventDefault(); this.m.onAction("view", id); }
      else if (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10")) {
        e.preventDefault();
        const r = e.target.getBoundingClientRect();
        this.m.onContext(id, r.left + 24, r.top + 24);
      }
    });
  }

  domStats() { return { items: this.nodes.size, tiles: this.sp.querySelectorAll(".tile").length }; }
}

function placeholder(f) {
  return el("div", { class: "tile-ph" }, icon("image"), el("b", { text: f.format || "?" }), el("span", { text: "No preview" }));
}
