// One member tile: the image fitted inside a 4:3 frame, and the caption.
// Image finder: no scrub and no playback. Click focuses the tile; Enter or a
// double-click opens the large viewer (ctx.open).
import { h, icon } from "./dom.js";
import { formatSize, formatDate, formatPercent, elideMiddle } from "./format.js";
import { L } from "./layout.js";
import { thumbUrl } from "./api.js";

const FONT_STACK = '"Segoe UI Variable Text", "Segoe UI Variable", "Segoe UI", system-ui, sans-serif';
const NAME_FONT = `600 13px ${FONT_STACK}`;
const FOLDER_FONT = `400 12px ${FONT_STACK}`;

export const TRANSFORM_LABEL = {
  none: "",
  rot90: "Rotated 90°",
  rot180: "Rotated 180°",
  rot270: "Rotated 270°",
  flipH: "Mirrored",
  flipV: "Flipped",
  transpose: "Rotated and mirrored",
  transverse: "Rotated and mirrored",
};

/** The Exact copy mark: the "=" glyph keeps it apart from the teal accent controls. */
export function exactMark(cls, text = "Exact copy", title) {
  return h("span", { class: cls, title }, icon("equal", 12), h("span", { class: "ex-t" }, text));
}

export function relationBadge(m) {
  switch (m.relation) {
    case "query": return h("span", { class: "badge query", title: "The image you searched for. It is never ticked or deleted." }, "Search image");
    case "reference": return h("span", { class: "badge best", title: "The copy that the Keep rule keeps" }, "Best");
    case "exact": return exactMark("badge exact", "Exact copy", `Byte-identical to ${m.refLabel || "the best copy"}`);
    case "similar": return h("span", { class: "badge similar" }, `Similar ${formatPercent(m.similarity)}`);
    default: return null;
  }
}

/** The placeholder of a file with no thumbnail: its format name. */
export function placeholder(m, text) {
  return h("span", { class: "ph" }, icon("image", 22), h("b", null, m.format || "Image"), h("span", null, text));
}

// Thumbnails that failed once (404 / 415) show the placeholder at once next time.
const failed = new Set();

// The scan id of the results the tiles show (thumbnail URLs carry it).
let scanId = 0;
export function setScanId(id) { scanId = id; }

/** No playback in the image finder; the shared group list still calls these. */
export function stopPlayback() {}
export function isPlayingIn() { return false; }

/**
 * Build a tile.
 * ctx: { mx, tileH, ticked(id), toggle(id), open(id) (the viewer), menu(id, x, y), focusTile(el) }
 */
export function createTile(m, gi, mi, ctx) {
  const { mx } = ctx;
  const ticked = !m.query && ctx.ticked(m.id);

  const frame = h("div", { class: "frame" });
  // the search image cannot be ticked: no tick box
  const tickBox = m.query ? null : h("span", { class: "tick", "aria-hidden": "true" }, icon("check", 14));
  const thumb = h("div", { class: "thumb img", style: { height: `${mx.thumbH}px` } }, frame, relationBadge(m), tickBox);

  const boxW = mx.tileW - 2 * L.tileBorder;
  const url = m.decodable ? thumbUrl(scanId, m.id, boxW * (window.devicePixelRatio || 1)) : null;
  if (!m.decodable) {
    thumb.classList.add("no-preview");
    frame.replaceChildren(placeholder(m, "No preview for this format"));
  } else if (failed.has(url)) {
    thumb.classList.add("no-preview");
    frame.replaceChildren(placeholder(m, "No preview"));
  } else {
    thumb.classList.add("loading");
    const img = h("img", { alt: "", decoding: "async", draggable: "false" });
    img.addEventListener("load", () => thumb.classList.remove("loading"), { once: true });
    img.addEventListener("error", () => {
      failed.add(url);
      thumb.classList.remove("loading");
      thumb.classList.add("no-preview");
      frame.replaceChildren(placeholder(m, "No preview"));
    }, { once: true });
    img.src = url;
    frame.append(img);
  }

  const capW = mx.tileW - 2 * L.tileBorder - 24;
  const res = m.width ? `${m.width}×${m.height}` : "";
  const turn = TRANSFORM_LABEL[m.transform] || "";
  const chips = !m.decodable
    ? h("div", { class: "chips" },
      exactMark("chip exact", "Exact copy", "Byte-identical to the other files of this group. This format has no preview."),
      h("span", { class: "chip quiet" }, m.format))
    : h("div", { class: "chips" },
      turn ? h("span", { class: "chip turn", title: `${turn} compared with ${m.refLabel || "the best copy"}` }, turn) : null,
      res ? h("span", { class: `chip${m.bestResolution ? " best" : ""}`, title: m.bestResolution ? "Highest resolution in this group" : "Resolution" },
        m.bestResolution ? h("span", { class: "sr" }, "Highest resolution ") : null, res) : null,
      h("span", { class: "chip quiet" }, m.format));

  const cap = h("div", { class: "cap" },
    h("div", { class: "tname", title: m.name }, elideMiddle(m.name, capW, NAME_FONT)),
    h("div", { class: "tfolder", title: m.folder }, elideMiddle(m.folder, capW, FOLDER_FONT)),
    h("div", { class: "tmeta" }, h("span", null, formatSize(m.size)), h("span", null, formatDate(m.mtime))),
    chips);

  const tile = h("div", {
    class: `tile${ticked ? " ticked" : ""}${m.query ? " query" : ""}`,
    role: m.query ? "group" : "checkbox",
    "aria-checked": m.query ? null : ticked ? "true" : "false",
    "aria-label": `${m.query ? "Search image: " : ""}${m.name}, ${m.folder}, ${formatSize(m.size)}${turn ? `, ${turn}` : ""}${m.decodable ? "" : `, ${m.format}, no preview`}`,
    tabindex: "-1",
    style: { width: `${mx.tileW}px`, height: `${ctx.tileH}px` },
    dataset: { id: String(m.id), g: String(gi), m: String(mi) },
  }, thumb, cap);

  tickBox?.addEventListener("click", (e) => { e.stopPropagation(); ctx.focusTile(tile); ctx.toggle(m.id); });
  thumb.addEventListener("click", (e) => { if (!e.target.closest(".tick")) ctx.focusTile(tile); });
  cap.addEventListener("click", () => ctx.focusTile(tile));
  tile.addEventListener("dblclick", (e) => {
    if (e.target.closest(".tick")) return;
    e.preventDefault();
    ctx.open(m.id);
  });
  tile.addEventListener("contextmenu", (e) => {
    e.preventDefault();
    ctx.focusTile(tile);
    ctx.menu(m.id, e.clientX, e.clientY);
  });
  return tile;
}

export function setTileTicked(tile, on) {
  if (tile.classList.contains("query")) return; // the search image is never ticked
  tile.classList.toggle("ticked", on);
  tile.setAttribute("aria-checked", on ? "true" : "false");
}
