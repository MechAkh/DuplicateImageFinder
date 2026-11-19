// Small helpers shared by the UI modules. No DOM state lives here.

const nf = new Intl.NumberFormat(undefined);
const nf1 = new Intl.NumberFormat(undefined, { minimumFractionDigits: 1, maximumFractionDigits: 1 });
const df = new Intl.DateTimeFormat(undefined, { year: "numeric", month: "short", day: "numeric" });
const dtf = new Intl.DateTimeFormat(undefined, {
  year: "numeric", month: "short", day: "numeric", hour: "2-digit", minute: "2-digit",
});

export const fmtInt = (n) => nf.format(n);
export const fmtPct = (n) => `${nf1.format(n)} %`;
export const fmtDate = (ms) => df.format(new Date(ms));
export const fmtDateTime = (ms) => dtf.format(new Date(ms));

export function fmtBytes(b) {
  if (b < 1024) return `${b} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let v = b / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) { v /= 1024; i++; }
  const digits = v < 10 ? 1 : 0;
  return `${v.toFixed(digits)} ${units[i]}`;
}

export function fmtDuration(sec) {
  if (sec == null || !isFinite(sec)) return "";
  sec = Math.max(0, Math.round(sec));
  if (sec < 60) return `${sec} s`;
  const m = Math.floor(sec / 60), s = sec % 60;
  if (m < 60) return `${m} min ${s.toString().padStart(2, "0")} s`;
  const h = Math.floor(m / 60);
  return `${h} h ${(m % 60).toString().padStart(2, "0")} min`;
}

export function fmtMs(ms) {
  if (ms < 1000) return `${ms} ms`;
  return fmtDuration(ms / 1000) || "0 s";
}

export const plural = (n, one, many) => `${fmtInt(n)} ${n === 1 ? one : many}`;

// Shorten a Windows path from the middle, keeping the drive and the
// deepest folders: those are the parts that tell two copies apart.
export function elidePath(path, max) {
  if (!path || path.length <= max) return path || "";
  const sep = path.includes("\\") ? "\\" : "/";
  const parts = path.split(sep);
  const head = parts[0] + sep;
  let tail = "";
  for (let i = parts.length - 1; i > 0; i--) {
    const next = parts[i] + (tail ? sep + tail : "");
    if (head.length + 2 + next.length > max) break;
    tail = next;
  }
  if (tail) return `${head}…${sep}${tail}`;
  // The last segment alone is too long: elide by characters.
  const keep = max - 1;
  const a = Math.ceil(keep * 0.4);
  return path.slice(0, a) + "…" + path.slice(path.length - (keep - a));
}

export const TRANSFORM_LABEL = {
  none: "",
  rot90: "Rotated 90°",
  rot180: "Rotated 180°",
  rot270: "Rotated 270°",
  flipH: "Mirrored",
  flipV: "Flipped",
  transpose: "Rotated + mirrored",
  transverse: "Rotated + mirrored",
};

export const KEEP_RULES = [
  ["highestResolution", "Highest resolution"],
  ["lowestResolution", "Lowest resolution"],
  ["largestFile", "Largest file"],
  ["smallestFile", "Smallest file"],
  ["newest", "Newest"],
  ["oldest", "Oldest"],
  ["preferFolder", "The copy in a folder…"],
];

export function el(tag, attrs, ...children) {
  const n = document.createElement(tag);
  if (attrs) {
    for (const [k, v] of Object.entries(attrs)) {
      if (v == null || v === false) continue;
      if (k === "class") n.className = v;
      else if (k === "text") n.textContent = v;
      else if (k === "dataset") Object.assign(n.dataset, v);
      else if (k.startsWith("on")) n.addEventListener(k.slice(2), v);
      else n.setAttribute(k, v === true ? "" : v);
    }
  }
  for (const c of children) {
    if (c == null || c === false) continue;
    n.append(c.nodeType ? c : document.createTextNode(String(c)));
  }
  return n;
}

// Inline icons (Fluent-like 20 px strokes). Built as SVG strings once.
const P = {
  folderAdd: '<path d="M3 6.5A1.5 1.5 0 0 1 4.5 5h3.4l1.6 1.6h6A1.5 1.5 0 0 1 17 8.1v6.4a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 3 14.5z"/><path d="M10 9.2v4.6M7.7 11.5h4.6"/>',
  folder: '<path d="M3 6.5A1.5 1.5 0 0 1 4.5 5h3.4l1.6 1.6h6A1.5 1.5 0 0 1 17 8.1v6.4a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 3 14.5z"/>',
  close: '<path d="M5.5 5.5l9 9M14.5 5.5l-9 9"/>',
  gear: '<circle cx="10" cy="10" r="2.6"/><path d="M10 2.8v2M10 15.2v2M4.9 4.9l1.4 1.4M13.7 13.7l1.4 1.4M2.8 10h2M15.2 10h2M4.9 15.1l1.4-1.4M13.7 6.3l1.4-1.4"/>',
  open: '<path d="M11 4h5v5M16 4l-7 7"/><path d="M14 11.5v3A1.5 1.5 0 0 1 12.5 16h-7A1.5 1.5 0 0 1 4 14.5v-7A1.5 1.5 0 0 1 5.5 6h3"/>',
  reveal: '<path d="M3 6.5A1.5 1.5 0 0 1 4.5 5h3.4l1.6 1.6h6A1.5 1.5 0 0 1 17 8.1v6.4a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 3 14.5z"/><circle cx="10" cy="11.3" r="1.8"/>',
  view: '<path d="M7.5 3.5h-4v4M12.5 3.5h4v4M7.5 16.5h-4v-4M12.5 16.5h4v-4"/>',
  trash: '<path d="M4 6h12M8 6V4.5h4V6M5.5 6l.8 10h7.4l.8-10"/><path d="M8.5 9v4.5M11.5 9v4.5"/>',
  undo: '<path d="M7 5L4 8l3 3"/><path d="M4 8h7.5a4.5 4.5 0 0 1 0 9H8"/>',
  check: '<path d="M4.5 10.5l3.5 3.5 7.5-8"/>',
  search: '<circle cx="8.8" cy="8.8" r="5"/><path d="M12.5 12.5l4 4"/>',
  sparkle: '<path d="M10 3l1.6 4.4L16 9l-4.4 1.6L10 15l-1.6-4.4L4 9l4.4-1.6z"/>',
  warn: '<path d="M10 3.5l7 12.5H3z"/><path d="M10 8.5v3.5M10 14v.01"/>',
  copy: '<rect x="7" y="7" width="9" height="9" rx="1.5"/><path d="M13 7V5.5A1.5 1.5 0 0 0 11.5 4h-6A1.5 1.5 0 0 0 4 5.5v6A1.5 1.5 0 0 0 5.5 13H7"/>',
  rotate: '<path d="M15.5 9.5a5.5 5.5 0 1 1-1.8-4.1"/><path d="M14.5 2.8v3.4h-3.4"/>',
  left: '<path d="M12.5 4.5L7 10l5.5 5.5"/>',
  right: '<path d="M7.5 4.5L13 10l-5.5 5.5"/>',
  compare: '<rect x="3" y="4" width="6" height="12" rx="1.2"/><rect x="11" y="4" width="6" height="12" rx="1.2"/>',
  image: '<rect x="3" y="4" width="14" height="12" rx="1.5"/><circle cx="7.5" cy="8.2" r="1.3"/><path d="M3.5 14.5l4.2-4 3 2.8 2.3-2.1 3.5 3.3"/>',
  info: '<circle cx="10" cy="10" r="7"/><path d="M10 9v4.5M10 6.5v.01"/>',
  okCircle: '<circle cx="10" cy="10" r="7"/><path d="M7 10.2l2.1 2.1L13.2 8"/>',
  errCircle: '<circle cx="10" cy="10" r="7"/><path d="M7.6 7.6l4.8 4.8M12.4 7.6l-4.8 4.8"/>',
  star: '<path d="M10 3.2l2 4.3 4.6.5-3.4 3.1 1 4.6L10 13.4l-4.2 2.3 1-4.6L3.4 8l4.6-.5z"/>',
};
export function icon(name, cls = "ic") {
  const s = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  s.setAttribute("viewBox", "0 0 20 20");
  s.setAttribute("class", cls);
  s.setAttribute("aria-hidden", "true");
  s.innerHTML = P[name] || "";
  return s;
}
