// Full-window viewer: the focused image large, side by side with the
// group's best copy. ←/→ move through the group, Space marks, Esc closes.
import { el, icon, fmtBytes, fmtDateTime, fmtInt, fmtPct, TRANSFORM_LABEL } from "./util.js";
import { thumbUrl } from "./api.js";

const root = () => document.getElementById("viewer");
let state = null;

export const viewerOpen = () => state != null;

export function openViewer(ctx) {
  // ctx: { group (view group), fileId, fileById, isMarked, onToggle, onOpen, onReveal, scanId, onClose }
  const prevFocus = document.activeElement;
  state = { ...ctx, compare: true, prevFocus };
  const v = root();
  v.hidden = false;
  v.tabIndex = -1;
  v.addEventListener("keydown", onKey);
  render();
  v.focus();
}

export function closeViewer() {
  if (!state) return;
  const v = root();
  v.removeEventListener("keydown", onKey);
  v.hidden = true;
  v.replaceChildren();
  const s = state;
  state = null;
  s.onClose?.(s.fileId);
}

// Re-render after outside changes (a mark, a delete).
export function refreshViewer(group) {
  if (!state) return;
  if (group) state.group = group;
  if (!state.group.present.some((m) => m.fileId === state.fileId)) { closeViewer(); return; }
  render();
}

function members() { return state.group.present; }
function index() { return members().findIndex((m) => m.fileId === state.fileId); }

function step(d) {
  const ms = members();
  const i = index() + d;
  if (i < 0 || i >= ms.length) return;
  state.fileId = ms[i].fileId;
  render();
}

function onKey(e) {
  if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); closeViewer(); }
  else if (e.key === "ArrowRight") { e.preventDefault(); step(1); }
  else if (e.key === "ArrowLeft") { e.preventDefault(); step(-1); }
  else if (e.key === " " && !e.target.closest("button")) { e.preventDefault(); state.onToggle(state.fileId); }
  else if (e.key.toLowerCase() === "c" && !e.ctrlKey) { state.compare = !state.compare; render(); }
  e.stopPropagation();
}

function pane(member, label, isFocus) {
  const f = state.fileById.get(member.fileId);
  const marked = state.isMarked(f.id);
  const p = el("section", { class: `v-pane${marked ? " marked" : ""}` });
  const tag = member.reference
    ? el("span", { class: "chip chip-best tag" }, icon("star", "ic-sm"), "Best")
    : el("span", { class: "chip tag", text: member.exact ? "Exact copy" : `${fmtPct(member.match)} match` });
  p.append(el("div", { class: "v-pane-label" }, el("span", { text: marked ? `${label}, will be deleted` : label }), tag));
  const box = el("div", { class: "v-img" });
  p.append(box);
  if (f.decodable) {
    const img = el("img", { alt: f.name, decoding: "async" });
    img.addEventListener("error", () => img.replaceWith(el("div", { class: "tile-ph" }, icon("image"), el("b", { text: f.format }), el("span", { text: "No preview" }))), { once: true });
    box.append(img);
    // Size the request from the pane once it is laid out.
    const scanId = state.scanId();
    requestAnimationFrame(() => {
      if (!box.isConnected) return; // the viewer moved on or closed
      const r = box.getBoundingClientRect();
      const w = Math.min(2560, Math.max(r.width, r.height) * (window.devicePixelRatio || 1));
      img.src = thumbUrl(scanId, f.id, w);
    });
  } else {
    box.append(el("div", { class: "tile-ph" }, icon("image"), el("b", { text: f.format }), el("span", { text: "This format has no preview" })));
  }
  const rows = [
    ["Name", f.name], ["Folder", f.folder],
    ["Resolution", f.width ? `${fmtInt(f.width)} × ${fmtInt(f.height)}` : "Unknown"],
    ["Size", `${fmtBytes(f.size)} (${fmtInt(f.size)} bytes)`], ["Modified", fmtDateTime(f.modified)], ["Format", f.format],
  ];
  if (member.transform !== "none") rows.push(["Orientation", `${TRANSFORM_LABEL[member.transform]} compared with the best copy`]);
  const dl = el("dl", { class: "v-meta" });
  for (const [k, val] of rows) dl.append(el("dt", { text: k }), el("dd", { text: val, title: val }));
  p.append(dl);
  if (isFocus) p.dataset.focus = "1";
  return p;
}

function render() {
  const v = root();
  const ms = members();
  const i = index();
  const m = ms[i];
  const f = state.fileById.get(m.fileId);
  const ref = ms.find((x) => x.reference) || null;
  const marked = state.isMarked(f.id);

  const btn = (label, ic, run, cls = "btn") => {
    const b = el("button", { class: cls, type: "button" });
    if (ic) b.append(icon(ic, "ic-sm"));
    b.append(document.createTextNode(label));
    b.addEventListener("click", run);
    return b;
  };
  const close = el("button", { class: "icon-btn", type: "button", "aria-label": "Close viewer", title: "Close (Esc)" });
  close.append(icon("close"));
  close.addEventListener("click", closeViewer);
  const markBtn = btn(marked ? "Unmark" : "Mark for deletion", marked ? "undo" : "trash", () => state.onToggle(state.fileId),
    marked ? "btn" : "btn btn-danger");
  const cmp = btn(state.compare ? "Single view" : "Compare with best", "compare", () => { state.compare = !state.compare; render(); }, "btn btn-ghost");
  cmp.disabled = !ref || m.reference;
  cmp.setAttribute("aria-pressed", String(state.compare));

  const top = el("div", { class: "v-top" },
    el("div", { class: "v-title" }, el("b", { text: f.name }), el("span", { text: `${i + 1} of ${ms.length} in this group` })),
    cmp,
    btn("Open", "open", () => state.onOpen(f.id), "btn btn-ghost"),
    btn("Show in Explorer", "reveal", () => state.onReveal(f.id), "btn btn-ghost"),
    markBtn, close);

  const body = el("div", { class: "v-body" });
  const showCompare = state.compare && ref && !m.reference;
  body.append(pane(m, m.reference ? "Best copy" : "This copy", true));
  if (showCompare) body.append(pane(ref, "Best copy", false));
  const prev = el("button", { class: "v-nav prev", type: "button", "aria-label": "Previous image" });
  prev.append(icon("left"));
  prev.disabled = i === 0;
  prev.addEventListener("click", () => step(-1));
  const next = el("button", { class: "v-nav next", type: "button", "aria-label": "Next image" });
  next.append(icon("right"));
  next.disabled = i === ms.length - 1;
  next.addEventListener("click", () => step(1));
  body.append(prev, next);

  const hint = el("p", { class: "v-hint", text: "← → move through the group     Space marks or unmarks     C toggles the comparison     Esc closes" });
  const hadFocus = v.contains(document.activeElement) && document.activeElement !== v;
  v.replaceChildren(top, body, hint);
  if (hadFocus) v.focus();
}
