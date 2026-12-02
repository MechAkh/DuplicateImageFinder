// Image finder only: the large viewer. The focused image large, side by side
// with the group's best copy. Left/Right move through the group, Space ticks,
// C toggles the comparison, Esc closes. Images up to 2560 device px.
import { h, icon } from "./dom.js";
import { thumbUrl } from "./api.js";
import { formatSize, formatDate, formatCount, formatPercent } from "./format.js";
import { TRANSFORM_LABEL, exactMark, placeholder } from "./tile.js";

let cur = null; // { group, id, compare, scanId, isTicked, toggle, open, reveal, onClose }
let root = null;

export const viewerOpen = () => cur !== null;

/** ctx: { group, id, scanId, isTicked(id), toggle(id), open(id), reveal(id), onClose(id) } */
export function openViewer(ctx) {
  if (!root) {
    root = document.getElementById("viewer");
    root.addEventListener("keydown", onKey);
  }
  cur = { ...ctx, compare: true };
  root.hidden = false;
  render();
  root.focus();
}

export function closeViewer() {
  if (!cur) return;
  const c = cur;
  cur = null;
  root.hidden = true;
  root.replaceChildren();
  c.onClose?.(c.id);
}

/** Re-render after an outside change: a tick, or new results (group = the same group in them, or null). */
export function refreshViewer(group) {
  if (!cur) return;
  if (group !== undefined) {
    if (!group || !group.members.some((m) => m.id === cur.id)) { closeViewer(); return; }
    cur.group = group;
  }
  render();
}

export function viewerGroupId() { return cur ? cur.group.id : null; }

const members = () => cur.group.members;
const index = () => members().findIndex((m) => m.id === cur.id);

function step(d) {
  const ms = members();
  const i = index() + d;
  if (i < 0 || i >= ms.length) return;
  cur.id = ms[i].id;
  render();
}

function onKey(e) {
  if (!cur) return;
  const k = e.key;
  if (k === "Escape") { e.preventDefault(); closeViewer(); }
  else if (k === "ArrowRight") { e.preventDefault(); step(1); }
  else if (k === "ArrowLeft") { e.preventDefault(); step(-1); }
  else if ((k === " " || k === "Spacebar") && !e.target.closest("button")) { e.preventDefault(); cur.toggle(cur.id); }
  else if ((k === "c" || k === "C") && (e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && cur.copy) { e.preventDefault(); cur.copy(cur.id); }
  else if ((k === "c" || k === "C") && !e.ctrlKey && !e.metaKey && !e.altKey) { e.preventDefault(); cur.compare = !cur.compare; render(); }
  else if (k === "Tab") trapTab(e);
  e.stopPropagation();
}

function trapTab(e) {
  const f = [...root.querySelectorAll("button:not(:disabled)")];
  if (!f.length) return;
  const i = f.indexOf(document.activeElement);
  if (e.shiftKey && i <= 0) { e.preventDefault(); f[f.length - 1].focus(); }
  else if (!e.shiftKey && i === f.length - 1) { e.preventDefault(); f[0].focus(); }
}

function pane(m, label) {
  const ticked = !m.query && cur.isTicked(m.id);
  const tag = m.query ? h("span", { class: "badge query" }, "Search image")
    : m.reference ? h("span", { class: "badge best" }, "Best")
    : m.exact ? exactMark("badge exact") : h("span", { class: "badge similar" }, `Similar ${formatPercent(m.similarity)}`);
  const box = h("div", { class: "v-img" });
  if (m.decodable) {
    const img = h("img", { alt: m.name, decoding: "async", draggable: "false" });
    img.addEventListener("error", () => img.replaceWith(placeholder(m, "No preview")), { once: true });
    box.append(img);
    const sid = cur.scanId;
    // size the request from the laid-out pane
    requestAnimationFrame(() => {
      if (!box.isConnected) return;
      const r = box.getBoundingClientRect();
      img.src = thumbUrl(sid, m.id, Math.min(2560, Math.max(r.width, r.height) * (window.devicePixelRatio || 1)));
    });
  } else {
    box.append(placeholder(m, "This format has no preview"));
  }
  const rows = [
    ["Name", m.name], ["Folder", m.folder],
    ["Resolution", m.width ? `${formatCount(m.width)} × ${formatCount(m.height)}` : "Unknown"],
    ["Size", `${formatSize(m.size)} (${formatCount(m.size)} bytes)`],
    ["Modified", formatDate(m.mtime)], ["Format", m.format],
  ];
  if (m.transform && m.transform !== "none") rows.push(["Orientation", `${TRANSFORM_LABEL[m.transform]} compared with ${m.refLabel || "the best copy"}`]);
  return h("section", { class: `v-pane${ticked ? " ticked" : ""}` },
    h("div", { class: "v-pane-label" }, h("span", null, ticked ? `${label}, ticked for the Recycle Bin` : label), tag),
    box,
    h("dl", { class: "v-meta" }, rows.map(([k, v]) => [h("dt", null, k), h("dd", { title: v }, v)])));
}

function render() {
  const ms = members();
  const i = index();
  const m = ms[i];
  const best = ms[0];
  // find by image: member 0 is the search image, not a "best copy"
  const q = !!best.query;
  const refName = q ? "Search image" : "Best copy";
  const ticked = !m.query && cur.isTicked(m.id);
  const btn = (label, ic, run, cls = "btn quiet") => {
    const b = h("button", { class: cls, type: "button" }, ic ? icon(ic, 16) : null, label);
    b.addEventListener("click", run);
    return b;
  };
  const cmp = btn(cur.compare ? "Single view" : q ? "Compare with search image" : "Compare with best", "compare", () => { cur.compare = !cur.compare; render(); });
  cmp.disabled = i === 0;
  cmp.setAttribute("aria-pressed", String(cur.compare));
  cmp.title = `Show ${q ? "the search image" : "the best copy"} beside this one (C)`;
  const tickBtn = m.query ? null : btn(ticked ? "Untick" : "Tick", ticked ? "undo" : "check", () => cur.toggle(cur.id), ticked ? "btn" : "btn danger");
  if (tickBtn) tickBtn.title = "Tick or untick for the Recycle Bin (Space)";
  const close = h("button", { class: "icon-btn", type: "button", "aria-label": "Close the viewer", title: "Close (Esc)" }, icon("x", 16));
  close.addEventListener("click", closeViewer);

  const top = h("div", { class: "v-top" },
    h("div", { class: "v-title" }, h("strong", null, m.name), h("span", null, `${formatCount(i + 1)} of ${formatCount(ms.length)} in this group`)),
    cmp,
    btn("Open", "external", () => cur.open(m.id)),
    btn("Show in Explorer", "folder", () => cur.reveal(m.id)),
    tickBtn, close);

  const body = h("div", { class: "v-body" }, pane(m, i === 0 ? refName : q ? "This match" : "This copy"));
  if (cur.compare && i > 0) body.append(pane(best, refName));
  const prev = h("button", { class: "v-nav prev", type: "button", "aria-label": "Previous image", disabled: i === 0 || null }, icon("left", 20));
  prev.addEventListener("click", () => step(-1));
  const next = h("button", { class: "v-nav next", type: "button", "aria-label": "Next image", disabled: i === ms.length - 1 || null }, icon("right", 20));
  next.addEventListener("click", () => step(1));
  body.append(prev, next);

  const hint = h("p", { class: "v-hint" },
    h("span", null, h("kbd", null, "←"), h("kbd", null, "→"), " move through the group"),
    h("span", null, h("kbd", null, "Space"), " ticks"),
    h("span", null, h("kbd", null, "C"), q ? " compares with the search image" : " compares with the best copy"),
    h("span", null, h("kbd", null, "Esc"), " closes"));
  const hadFocus = root.contains(document.activeElement) && document.activeElement !== root;
  root.replaceChildren(top, body, hint);
  if (hadFocus) root.focus();
}
