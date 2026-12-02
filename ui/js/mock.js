// Mock backend: the whole of docs/IPC.md with fake data, so every screen can
// be reviewed in a plain browser. Only loaded when window.__TAURI__ is absent.
//
// Query-string switches (combine with commas, e.g. ?mock=results,large):
//   (none)    empty folder list; "Add folders…" returns sample folders; a
//             scan takes ~5 s and finds ~600 groups
//   results   start with a finished scan already loaded
//   large     20,000 groups / ~60,000 files   (also ?groups=N)
//   slow      a ~40 s scan, to watch progress and to cancel
//   none      the scan finds no duplicates
//   fail      the scan fails with an error message
//   errors    2,000 listed read errors (errorCount 2,345)
//   cmderr    pick_folders, pick_image and clear_cache reject, to show error toasts
//   query     start in "Find by image" mode with a picked search image and a
//             finished by-image result loaded (with none: no match)
//   moved     the files of the last Cut count as pasted elsewhere: the next
//             sync_missing (window focus) returns them, once
//
// Find by image: "Choose image" cycles through three fake images: a JPEG,
// a HEIC with no preview (its scan finds byte-identical copies only and
// reports one error for the search image) and a PNG with a long name. A
// dropped file with an image extension becomes the search image.
//
// Every scan with groups also has three fixed demo groups near the top: a
// rotated and a mirrored copy, a pair of exact copies that cannot be decoded
// (no thumbnail), and a group with a 415 thumbnail (decodable, but the
// thumbnail fails). Every scan reports 23 online-only files skipped.

const DEFAULT_SETTINGS = {
  recursive: true, minMatch: 90, matchTransforms: false, useCache: true,
  keepRule: "highestResolution", groupSort: "reclaimable", thumbSize: 200, theme: "dark",
};

const SAMPLE_FOLDERS = [
  ["C:\\Users\\Sam\\Pictures", "D:\\Backup\\Phone 2021", "E:\\USB stick\\Photos"],
  ["C:\\Users\\Sam\\OneDrive\\Camera Roll", "C:\\Users\\Sam\\Downloads"],
  ["D:\\Archive\\Scans from the old laptop\\Family albums 1998-2012"],
];
const SUBFOLDERS = ["", "2019\\Holiday Lisbon", "2021\\Garden", "DCIM\\Camera", "Exports\\Web",
  "2023\\Birthday", "Wallpapers", "Edited\\Lightroom exports\\Final", "2016\\Snow trip", "Screenshots"];

function rng(seed) {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const pick = (r, arr) => arr[Math.floor(r() * arr.length)];

const RESOLUTIONS = [[6000, 4000], [4032, 3024], [3024, 4032], [1920, 1080], [2048, 1536],
  [1080, 1350], [800, 600], [5184, 3456], [1600, 1200], [3840, 2160]];
const ERR_MSGS = ["Not a valid JPEG: unexpected end of data", "Access is denied. (os error 5)",
  "Unsupported format: JPEG XL", "PNG: invalid checksum in IHDR", "The file is empty"];

function generate(scanId, req, nGroups, opts) {
  const r = rng(1234 + nGroups);
  const roots = req.folders.length ? req.folders : SAMPLE_FOLDERS[0];
  const folderPool = [];
  for (const root of roots) {
    for (const sub of req.recursive ? SUBFOLDERS : [""]) folderPool.push(sub ? `${root}\\${sub}` : root);
  }
  const files = [];
  const groups = [];
  let fid = 1;
  const minM = req.minMatch;
  for (let g = 0; g < nGroups; g++) {
    let n;
    const x = r();
    if (g % 997 === 5) n = 34;
    else if (x < 0.55) n = 2; else if (x < 0.8) n = 3; else if (x < 0.95) n = 4 + Math.floor(r() * 3);
    else n = 7 + Math.floor(r() * 8);
    const k = r();
    const undecodable = n < 5 && k < 0.03;
    const allExact = undecodable || minM >= 100 || k < 0.36;
    const [rw, rh] = pick(r, RESOLUTIONS);
    const fmt = undecodable ? pick(r, ["HEIC", "PSD", "CR2"]) : (r() < 0.82 ? "JPEG" : "PNG");
    const ext = { JPEG: "jpg", PNG: "png", HEIC: "heic", PSD: "psd", CR2: "cr2" }[fmt];
    const base = r() < 0.7 ? `IMG_${1000 + Math.floor(r() * 9000)}` :
      pick(r, ["holiday", "DSC", "beach", "cat", "scan", "wallpaper", "Screenshot 2024-03-1"]) + `_${Math.floor(r() * 900) + 10}`;
    const refSize = Math.round(rw * rh * (fmt === "PNG" ? 1.1 : 0.32) * (0.8 + r() * 0.4));
    const t0 = Date.UTC(2014, 0, 1) + r() * (Date.UTC(2026, 9, 1) - Date.UTC(2014, 0, 1));
    const members = [];
    const usedFolders = new Set();
    for (let m = 0; m < n; m++) {
      let folder = pick(r, folderPool);
      for (let tries = 0; usedFolders.has(folder) && tries < 6; tries++) folder = pick(r, folderPool);
      usedFolders.add(folder);
      const isRef = m === 0;
      const exact = isRef || allExact || r() < 0.3;
      let w = rw, h = rh, size = refSize, name = `${base}.${ext}`, transform = "none", match = 100;
      if (!exact) {
        const s = [1, 0.5, 0.25, 0.75, 0.4][Math.floor(r() * 5)];
        w = Math.round(rw * s); h = Math.round(rh * s);
        size = Math.round(refSize * s * s * (0.6 + r() * 0.5));
        if (size >= refSize) size = refSize - 1000;
        match = Math.round((minM + r() * (100 - minM)) * 10) / 10;
        if (match >= 100) match = 99.9;
        if (req.matchTransforms && r() < 0.25) {
          transform = pick(r, ["rot90", "rot270", "rot180", "flipH", "rot90", "flipV", "transpose"]);
          if (["rot90", "rot270", "transpose", "transverse"].includes(transform)) [w, h] = [h, w];
        }
        name = pick(r, [`${base}.${ext}`, `${base} (1).${ext}`, `${base}-edited.jpg`, `${base}_small.jpg`, `${base}.jpg`]);
      }
      const modified = Math.min(Date.UTC(2026, 9, 30), Math.round(t0 + (isRef ? 0 : (r() - 0.3) * 86400000 * 400)));
      const id = fid++;
      files.push({
        id, path: `${folder}\\${name}`, name, folder, size, modified,
        width: undecodable ? 0 : w, height: undecodable ? 0 : h,
        format: name.endsWith(".jpg") && !undecodable ? "JPEG" : fmt, decodable: !undecodable,
        _seed: g, _match: match,
      });
      members.push({ fileId: id, reference: isRef, match, exact, transform });
    }
    const ref = members[0];
    const rest = members.slice(1).sort((a, b) => b.match - a.match);
    const ms = [ref, ...rest];
    const sizes = ms.map((mm) => files[mm.fileId - 1].size);
    groups.push({
      id: g + 1, members: ms,
      minMatch: Math.min(...ms.map((mm) => mm.match)),
      allExact: ms.every((mm) => mm.exact),
      reclaimable: sizes.reduce((a, b) => a + b, 0) - sizes[0],
    });
  }
  if (nGroups > 0) demoGroups(r, files, groups, folderPool, req);
  groups.sort((a, b) => b.reclaimable - a.reclaimable || a.id - b.id);
  const errorCount = opts.errors ? 2345 : 17;
  const errors = [];
  for (let i = 0; i < Math.min(errorCount, 2000); i++) {
    errors.push({ path: `${pick(r, folderPool)}\\broken_${i + 1}.${pick(r, ["jpg", "png", "jxl"])}`, message: pick(r, ERR_MSGS) });
  }
  const duplicates = groups.reduce((a, g) => a + g.members.length - 1, 0);
  const scanned = files.length * 3 + 412;
  const summary = {
    scanned, cached: req.useCache ? Math.round(scanned * 0.7) : 0, failed: errorCount, skipped: 23,
    groups: groups.length, duplicates, reclaimable: groups.reduce((a, g) => a + g.reclaimable, 0),
    elapsedMs: 0,
  };
  return { scanId, folders: [...req.folders], minMatch: req.minMatch, matchTransforms: req.matchTransforms,
    files, groups, summary, errors, errorCount, queryImage: null, queryFileId: null };
}

// Fixed groups that show the image-specific parts of the UI.
function demoGroups(r, files, groups, folderPool, req) {
  const MB = 1048576;
  const add = (spec) => {
    const gid = groups.length + 1;
    const members = spec.map((m, i) => {
      const id = files.length + 1;
      const folder = folderPool[(gid * 3 + i * 5) % folderPool.length];
      files.push({ id, path: `${folder}\\${m.name}`, name: m.name, folder, size: m.size,
        modified: Date.UTC(2024, 5, 1 + i, 10, 30), width: m.w, height: m.h, format: m.format,
        decodable: m.decodable !== false, _seed: 900000 + gid, _match: m.match, _thumbFails: !!m.thumbFails });
      return { fileId: id, reference: i === 0, match: m.match, exact: !!m.exact || i === 0, transform: m.transform || "none" };
    });
    const sizes = members.map((mm) => files[mm.fileId - 1].size);
    groups.push({ id: gid, members, minMatch: Math.min(...members.map((mm) => mm.match)),
      allExact: members.every((mm) => mm.exact), reclaimable: sizes.reduce((a, b) => a + b, 0) - sizes[0] });
  };
  // a turned copy: rotated 90°, and a mirrored one (only when the scan matches them)
  if (req.matchTransforms) {
    add([
      { name: "Lighthouse at dusk.jpg", size: 9.4 * MB, w: 6000, h: 4000, format: "JPEG", match: 100 },
      { name: "Lighthouse at dusk (rotated).jpg", size: 9.1 * MB, w: 4000, h: 6000, format: "JPEG", match: 97.4, transform: "rot90" },
      { name: "Lighthouse at dusk mirrored.jpg", size: 3.2 * MB, w: 3000, h: 2000, format: "JPEG", match: 94.8, transform: "flipH" },
    ].map((m) => ({ ...m, size: Math.round(m.size) })));
  }
  // an undecodable exact pair: byte-identical, no thumbnail
  add([
    { name: "IMG_4471.HEIC", size: Math.round(14.2 * MB), w: 0, h: 0, format: "HEIC", match: 100, decodable: false },
    { name: "IMG_4471 (1).HEIC", size: Math.round(14.2 * MB), w: 0, h: 0, format: "HEIC", match: 100, exact: true, decodable: false },
  ]);
  // a thumbnail that fails with 415 although the file decoded
  add([
    { name: "scan_0042.tif", size: Math.round(12.8 * MB), w: 5100, h: 7000, format: "TIFF", match: 100, thumbFails: true },
    { name: "scan_0042 copy.tif", size: Math.round(12.8 * MB), w: 5100, h: 7000, format: "TIFF", match: 100, exact: true, thumbFails: true },
  ]);
}

// ---- find by image ----
const IMAGE_EXT = /\.(jpe?g|png|gif|bmp|tiff?|webp|heic|heif|avif|jxl|ico)$/i;
const NO_PREVIEW_EXT = /\.(heic|heif|avif|jxl)$/i;
const PICKS = [
  { path: "C:\\Users\\Sam\\Desktop\\Lighthouse at dusk.jpg", w: 6000, h: 4000, size: 9_856_000, format: "JPEG" },
  { path: "C:\\Users\\Sam\\Downloads\\IMG_4471.HEIC", w: 4032, h: 3024, size: 2_914_000, format: "HEIC" },
  { path: "D:\\Archive\\Scans from the old laptop\\Family albums 1998-2012\\Summer\\Beach day at the old pier, the long version 2009-08-14.png", w: 2048, h: 1536, size: 4_210_000, format: "PNG" },
];
const splitPath = (p) => { const i = p.lastIndexOf("\\"); return { name: p.slice(i + 1), folder: i > 0 ? p.slice(0, i) : p }; };
const seedOf = (s) => { let x = 7; for (const c of s) x = (Math.imul(x, 31) + c.charCodeAt(0)) >>> 0; return x % 100000; };

/** The fake file behind a search image path (a pick, or a dropped path). */
function imageInfo(path) {
  const known = PICKS.find((p) => p.path.toLowerCase() === path.toLowerCase());
  const ext = (path.match(/\.([^.\\]+)$/) || [, "jpg"])[1].toUpperCase();
  const base = known || { path, w: 4032, h: 3024, size: 3_400_000, format: ext === "JPG" ? "JPEG" : ext };
  return { ...base, ...splitPath(path), decodable: !NO_PREVIEW_EXT.test(path), seed: seedOf(path.toLowerCase()) };
}

function generateQuery(scanId, req, none) {
  const r = rng(77 + req.minMatch);
  const q = imageInfo(req.queryImage);
  const roots = req.folders.length ? req.folders : SAMPLE_FOLDERS[0];
  const folderPool = [];
  for (const root of roots) for (const sub of req.recursive ? SUBFOLDERS : [""]) folderPool.push(sub ? `${root}\\${sub}` : root);
  const stem = q.name.replace(/\.[^.]+$/, "");
  const ext = q.name.slice(stem.length);
  const errors = [];
  for (let i = 0; i < 17; i++) errors.push({ path: `${pick(r, folderPool)}\\broken_${i + 1}.jpg`, message: pick(r, ERR_MSGS) });
  let specs;
  if (!q.decodable) {
    // the search image cannot be decoded: byte-identical copies only, and one error says so
    errors.unshift({ path: q.path, message: "The search image could not be decoded (HEIF needs the Store extension). Only byte-identical copies were looked for." });
    specs = [{ name: q.name, match: 100, exact: true, s: 1 }, { name: `${stem} (1)${ext}`, match: 100, exact: true, s: 1 }];
  } else {
    specs = [
      { name: q.name, match: 100, exact: true, s: 1 },
      { name: `${stem}_small.jpg`, match: 99.1, s: 0.5 },
      req.matchTransforms ? { name: `${stem} (rotated).jpg`, match: 97.4, s: 1, transform: "rot90" } : { name: `${stem} (1).jpg`, match: 97.4, s: 0.75 },
      { name: `${stem}-edited.jpg`, match: 94.6, s: 0.75 },
      req.matchTransforms ? { name: `${stem} mirrored.jpg`, match: 93.2, s: 0.4, transform: "flipH" } : null,
      { name: `${stem} web.jpg`, match: 91.8, s: 0.25 },
      { name: `IMG_${2000 + Math.floor(r() * 7000)}.jpg`, match: 88.3, s: 0.5 },
      { name: `${stem} print.jpg`, match: 84.9, s: 1 },
      { name: `Screenshot 2024-03-1${Math.floor(r() * 9)}.png`, match: 78.2, s: 0.4 },
      { name: `wallpaper_${Math.floor(r() * 900) + 10}.jpg`, match: 72.5, s: 0.75 },
    ].filter((m) => m && m.match >= req.minMatch);
  }
  if (none) specs = [];
  const files = [];
  const members = [];
  if (specs.length) {
    const fq = { id: 1, path: q.path, name: q.name, folder: q.folder, size: q.size, modified: Date.UTC(2024, 6, 2, 9, 15),
      width: q.decodable ? q.w : 0, height: q.decodable ? q.h : 0, format: q.format, decodable: q.decodable, _seed: q.seed, _match: 100 };
    files.push(fq);
    members.push({ fileId: 1, reference: true, match: 100, exact: true, transform: "none" });
    specs.forEach((m, i) => {
      const id = i + 2;
      const folder = folderPool[(i * 7 + 3) % folderPool.length];
      let w = Math.round(q.w * m.s), h = Math.round(q.h * m.s);
      if (["rot90", "rot270", "transpose", "transverse"].includes(m.transform)) [w, h] = [h, w];
      const size = m.exact ? q.size : Math.round(q.size * m.s * m.s * (0.6 + r() * 0.4));
      files.push({ id, path: `${folder}\\${m.name}`, name: m.name, folder, size,
        modified: Date.UTC(2024, 6, 2 + i * 9, 12), width: q.decodable ? w : 0, height: q.decodable ? h : 0,
        format: m.name.endsWith(".png") ? "PNG" : m.exact ? q.format : "JPEG", decodable: q.decodable, _seed: q.seed, _match: m.match });
      members.push({ fileId: id, reference: false, match: m.match, exact: !!m.exact, transform: m.transform || "none" });
    });
  }
  const groups = members.length ? [{
    id: 1, members, minMatch: Math.min(...members.map((m) => m.match)), allExact: members.every((m) => m.exact),
    reclaimable: files.slice(1).reduce((a, f) => a + f.size, 0),
  }] : [];
  const summary = {
    scanned: 1840, cached: req.useCache ? 1288 : 0, failed: errors.length, skipped: 23,
    groups: groups.length, duplicates: Math.max(0, members.length - 1), reclaimable: groups[0]?.reclaimable || 0, elapsedMs: 0,
  };
  return { scanId, folders: [...req.folders], minMatch: req.minMatch, matchTransforms: req.matchTransforms,
    files, groups, summary, errors, errorCount: errors.length, queryImage: q.path, queryFileId: groups.length ? 1 : null };
}

// ---- placeholder images: an SVG landscape per group, varied per member ----
function sceneSvg(file, member) {
  const r = rng(file._seed * 7919 + 17);
  const long = 400;
  const [rw, rh] = (() => {
    let w = file.width, h = file.height;
    if (["rot90", "rot270", "transpose", "transverse"].includes(member.transform)) [w, h] = [h, w];
    return w >= h ? [long, Math.round(long * h / w)] : [Math.round(long * w / h), long];
  })();
  const shift = member.exact ? 0 : (100 - file._match) * 2.2;
  const hue = Math.round((r() * 360 + shift) % 360);
  const h2 = (hue + 35) % 360;
  const sunX = 0.2 + r() * 0.3, sunY = 0.18 + r() * 0.2;
  const m1 = 0.35 + r() * 0.2, m2 = 0.45 + r() * 0.2;
  const W = rw, H = rh;
  const scene =
    `<defs><linearGradient id="s" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="hsl(${hue} 55% 62%)"/>` +
    `<stop offset="1" stop-color="hsl(${h2} 60% 82%)"/></linearGradient></defs>` +
    `<rect width="${W}" height="${H}" fill="url(#s)"/>` +
    `<circle cx="${W * sunX}" cy="${H * sunY}" r="${Math.min(W, H) * 0.1}" fill="hsl(${(hue + 180) % 360} 85% 88%)"/>` +
    `<path d="M0 ${H * 0.78} L${W * 0.3} ${H * m1} L${W * 0.55} ${H * 0.7} L${W * 0.78} ${H * m2} L${W} ${H * 0.72} V${H} H0z" fill="hsl(${hue} 30% 32%)"/>` +
    `<path d="M0 ${H * 0.86} Q${W * 0.5} ${H * 0.78} ${W} ${H * 0.9} V${H} H0z" fill="hsl(${(hue + 90) % 360} 35% 24%)"/>` +
    `<rect x="${W * 0.66}" y="${H * 0.08}" width="${W * 0.22}" height="${H * 0.05}" rx="3" fill="hsl(0 0% 100% / .55)"/>`;
  // Draw in the reference's orientation, then map into this member's.
  const t = member.transform;
  const swap = ["rot90", "rot270", "transpose", "transverse"].includes(t);
  const cw = swap ? H : W, ch = swap ? W : H;
  const tf = {
    none: "", rot90: `translate(${H} 0) rotate(90)`, rot180: `translate(${W} ${H}) rotate(180)`,
    rot270: `translate(0 ${W}) rotate(270)`, flipH: `translate(${W} 0) scale(-1 1)`,
    flipV: `translate(0 ${H}) scale(1 -1)`, transpose: "matrix(0 1 1 0 0 0)",
    transverse: `matrix(0 -1 -1 0 ${H} ${W})`,
  }[t];
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${cw}" height="${ch}" viewBox="0 0 ${cw} ${ch}"><g transform="${tf}">${scene}</g></svg>`;
  return "data:image/svg+xml;charset=utf-8," + encodeURIComponent(svg);
}

export function createMockBackend(params) {
  const flags = new Set((params.get("mock") || "").split(",").map((s) => s.trim()).filter(Boolean));
  const nGroups = Number(params.get("groups")) || (flags.has("large") ? 20000 : flags.has("none") ? 0 : 600);
  let settings = { ...DEFAULT_SETTINGS };
  try {
    const saved = JSON.parse(localStorage.getItem("dif2-mock-settings") || "null");
    if (saved) settings = { ...settings, ...saved };
  } catch { /* storage unavailable */ }
  const listeners = { "scan-progress": new Set(), "scan-finished": new Set() };
  let scanId = 0;
  let running = null; // { cancel: bool }
  let result = null;
  let fileById = new Map();
  let memberById = new Map();
  const deleted = new Set();
  const undoStack = [];
  let lastCut = []; // ids of the last copy_files with cut, for the "moved" switch
  let pickCount = 0;

  const emit = (name, payload) => { for (const cb of listeners[name]) cb(payload); };
  // the current Keep rule of the result (set_keep_rule, auto_select); starts as the saved default
  let keepRule = settings.keepRule || "highestResolution";
  let keepFolder = null;
  const setResult = (res) => {
    result = res;
    fileById = new Map(res.files.map((f) => [f.id, f]));
    memberById = new Map();
    for (const g of res.groups) {
      for (const m of g.members) {
        memberById.set(m.fileId, m);
        // a fake content hash: the exact members share the one of the stored reference
        fileById.get(m.fileId)._hash = m.exact ? `g${g.id}` : `f${m.fileId}`;
      }
    }
  };

  // search images handed out by pick_image / resolve_drop_image: token -> imageInfo
  const picked = new Map();
  let pickImageCount = 0;
  const toPicked = (path) => {
    const info = imageInfo(path);
    const token = ++scanId; // tokens share the scan id counter (IPC.md)
    picked.set(token, info);
    return { path: info.path, name: info.name, folder: info.folder, token };
  };
  let startState = null;

  if (flags.has("query")) {
    const q = toPicked(PICKS[0].path);
    pickImageCount = 1;
    startState = { mode: "image", query: q };
    const req = { folders: SAMPLE_FOLDERS[0], recursive: true, minMatch: settings.minMatch, matchTransforms: true, useCache: true, queryImage: q.path };
    setResult(generateQuery(++scanId, req, flags.has("none")));
    result.summary.elapsedMs = 2310;
  } else if (flags.has("results")) {
    scanId = 1;
    const req = { folders: SAMPLE_FOLDERS[0], recursive: true, minMatch: settings.minMatch, matchTransforms: true, useCache: true };
    setResult(generate(scanId, req, nGroups, { errors: flags.has("errors") }));
    result.summary.elapsedMs = 8421;
  }

  async function runScan(id, req, ctl) {
    const slow = flags.has("slow") ? 8 : 1;
    const total = Math.max(nGroups * 7 + 400, 1200);
    const started = performance.now();
    const base = { scanId: id, cached: 0, failed: 0, skipped: 0 };
    const phases = [["discovering", 1200], ["fingerprinting", 2600], ["comparing", 800], ["grouping", 300]];
    for (const [phase, dur] of phases) {
      const steps = Math.max(1, Math.round((dur * slow) / 100));
      for (let s = 0; s <= steps; s++) {
        if (ctl.cancel) return { scanId: id, status: "cancelled", message: null, summary: null };
        if (flags.has("fail") && phase === "fingerprinting" && s === Math.floor(steps / 2)) {
          return { scanId: id, status: "failed", message: "Could not open the fingerprint cache: the disk is full. (os error 112)", summary: null };
        }
        const frac = s / steps;
        const known = phase !== "discovering";
        const done = Math.round((phase === "comparing" || phase === "grouping" ? total * 0.4 : total) * frac);
        if (phase === "fingerprinting") {
          base.cached = req.useCache ? Math.round(done * 0.7) : 0;
          base.failed = Math.round(17 * frac);
          base.skipped = Math.round(23 * frac);
        }
        const elapsed = (performance.now() - started) / 1000 || 0.001;
        const rate = known ? Math.round(done / Math.max(0.1, (dur * slow * frac) / 1000)) : Math.round(done / elapsed);
        const folder = pick(Math.random, req.folders);
        emit("scan-progress", {
          ...base, phase, done: known ? done : Math.round(total * frac), total: known ? (phase === "fingerprinting" ? total : Math.round(total * 0.4)) : null,
          rate: s === 0 ? 0 : rate, etaSeconds: known && s > 0 ? ((steps - s) * 100) / 1000 : null,
          current: phase === "comparing" || phase === "grouping" ? null :
            `${folder}\\${pick(Math.random, SUBFOLDERS.slice(1))}\\Some deeper folder with a long name\\IMG_${1000 + Math.floor(Math.random() * 9000)}.jpg`,
        });
        await sleep(100);
      }
    }
    const res = req.queryImage ? generateQuery(id, req, flags.has("none")) : generate(id, req, nGroups, { errors: flags.has("errors") });
    res.summary.elapsedMs = Math.round(performance.now() - started);
    // Only a completed scan replaces the result and clears deletes and undo.
    setResult(res);
    deleted.clear();
    undoStack.length = 0;
    lastCut = [];
    return { scanId: id, status: "completed", message: null, summary: res.summary };
  }

  function presentMembers(g) { return g.members.filter((m) => !deleted.has(m.fileId)); }

  // The keeper of some members by a rule: ties go to the rank (resolution desc,
  // size desc, path asc), never to the member order; preferFolder with no member
  // in the folder falls back to the rank (IPC.md "Keep rule and Best").
  const RULE_KEY = {
    highestResolution: (f) => -(f.width * f.height), lowestResolution: (f) => f.width * f.height,
    largestFile: (f) => -f.size, smallestFile: (f) => f.size, newest: (f) => -f.modified, oldest: (f) => f.modified,
  };
  const rankCmp = (a, b) => b.width * b.height - a.width * a.height || b.size - a.size ||
    (a.path.toLowerCase() < b.path.toLowerCase() ? -1 : a.path.toLowerCase() > b.path.toLowerCase() ? 1 : 0);
  function keeperOf(members, rule, folder) {
    let pool = members;
    if (rule === "preferFolder") {
      const b = (folder || "").toLowerCase().replace(/\\+$/, "") + "\\";
      const inside = members.filter((m) => folder && fileById.get(m.fileId).path.toLowerCase().startsWith(b));
      if (inside.length) pool = inside;
    }
    const key = RULE_KEY[rule] || (() => 0);
    const cmp = (x, y) => {
      const fx = fileById.get(x.fileId), fy = fileById.get(y.fileId);
      return key(fx) - key(fy) || rankCmp(fx, fy);
    };
    return pool.reduce((best, m) => (cmp(m, best) < 0 ? m : best));
  }
  const INVERSE = { rot90: "rot270", rot270: "rot90" };
  // One group of the view under the current rule: the keeper first, the rest
  // measured against it again (here: an estimate from the stored values).
  function viewGroup(g) {
    const pm = presentMembers(g);
    const k = result.queryImage ? pm[0] : keeperOf(pm, keepRule, keepFolder);
    let members;
    if (k === pm[0] && k.reference) members = pm;
    else {
      const kf = fileById.get(k.fileId);
      const rest = pm.filter((m) => m !== k).map((m) => {
        const exact = fileById.get(m.fileId)._hash === kf._hash;
        const match = exact ? 100 : m.reference ? k.match : Math.round(Math.min(m.match, k.match) * 10) / 10;
        const transform = m.reference ? (INVERSE[k.transform] || k.transform) : m.transform;
        return { fileId: m.fileId, reference: false, match, exact, transform };
      });
      rest.sort((a, b) => b.match - a.match || rankCmp(fileById.get(a.fileId), fileById.get(b.fileId)));
      members = [{ fileId: k.fileId, reference: true, match: 100, exact: true, transform: "none" }, ...rest];
    }
    const sizes = members.map((m) => fileById.get(m.fileId).size);
    return { id: g.id, members, minMatch: Math.min(...members.map((m) => m.match)),
      allExact: members.every((m) => m.exact), reclaimable: sizes.reduce((a, b) => a + b, 0) - sizes[0] };
  }
  function viewGroups() {
    return result.groups.filter((g) => presentMembers(g).length >= 2).map(viewGroup);
  }

  const cmds = {
    get_settings: () => ({ ...settings }),
    set_settings: ({ settings: s }) => {
      const clamp = (v, lo, hi, d) => (Number.isFinite(v) ? Math.min(hi, Math.max(lo, Math.round(v))) : d);
      settings = {
        recursive: !!s.recursive, minMatch: clamp(s.minMatch, 70, 100, 90), matchTransforms: !!s.matchTransforms,
        useCache: !!s.useCache, keepRule: s.keepRule === "preferFolder" ? "highestResolution" : s.keepRule,
        groupSort: s.groupSort, thumbSize: clamp(s.thumbSize, 120, 360, 200), theme: s.theme,
      };
      try { localStorage.setItem("dif2-mock-settings", JSON.stringify(settings)); } catch { /* ignore */ }
      return { ...settings };
    },
    set_window_theme: () => null,
    pick_folders: () => {
      if (flags.has("cmderr")) throw "The folder dialog could not be opened.";
      return SAMPLE_FOLDERS[pickCount++ % SAMPLE_FOLDERS.length];
    },
    resolve_drop: ({ paths }) => {
      const out = [];
      const seen = new Set();
      for (const p of paths) {
        const f = /\.[a-z0-9]{2,5}$/i.test(p) ? p.slice(0, p.lastIndexOf("\\")) : p;
        if (!seen.has(f.toLowerCase())) { seen.add(f.toLowerCase()); out.push(f); }
      }
      return out;
    },
    pick_image: () => {
      if (flags.has("cmderr")) throw "The image dialog could not be opened.";
      return toPicked(PICKS[pickImageCount++ % PICKS.length].path);
    },
    resolve_drop_image: ({ paths }) => {
      const p = paths.find((x) => IMAGE_EXT.test(x));
      return p ? toPicked(p) : null;
    },
    start_scan: ({ request }) => {
      if (running) throw "A scan is already running.";
      if (!request.folders.length) throw "Add at least one folder to scan.";
      if (request.queryImage && !IMAGE_EXT.test(request.queryImage)) throw `The search image is not there: ${request.queryImage}`;
      const id = ++scanId;
      const ctl = { cancel: false };
      running = ctl;
      runScan(id, request, ctl).then((fin) => { running = null; emit("scan-finished", fin); });
      return { scanId: id };
    },
    cancel_scan: () => { if (running) running.cancel = true; return null; },
    get_results: () => {
      if (!result) return null;
      const groups = viewGroups(); // Best = the copy the current Keep rule keeps
      let files = result.files.filter((f) => !deleted.has(f.id));
      let queryFileId = result.queryFileId;
      if (result.queryImage && !groups.length) { files = []; queryFileId = null; } // every match deleted
      const summary = { ...result.summary, reclaimable: groups.reduce((a, g) => a + g.reclaimable, 0) };
      return { ...result, files, groups, summary, queryFileId, undoDepth: undoStack.length };
    },
    set_keep_rule: ({ rule, folder }) => {
      keepRule = rule; keepFolder = folder ?? null;
      return cmds.get_results();
    },
    auto_select: ({ rule, folder }) => {
      keepRule = rule; keepFolder = folder ?? null; // stored, so the view and the ticks agree
      if (!result) return [];
      // every present member but member 0 of the view; find by image: never the search image
      return viewGroups().flatMap((g) => g.members.slice(1)).map((m) => m.fileId)
        .filter((id) => !(result.queryImage && id === result.queryFileId));
    },
    select_exact: ({ rule, folder }) => {
      if (!result) return [];
      const out = [];
      for (const g of result.groups) {
        const pm = presentMembers(g);
        if (pm.length < 2) continue;
        const ref = result.queryImage ? pm.find((m) => m.fileId === result.queryFileId) : keeperOf(pm, rule, folder);
        const sets = new Map();
        for (const m of pm) {
          const h = fileById.get(m.fileId)._hash;
          if (!sets.has(h)) sets.set(h, []);
          sets.get(h).push(m);
        }
        for (const set of sets.values()) {
          if (set.length < 2) continue;
          const keep = ref && set.includes(ref) ? ref : keeperOf(set, rule, folder);
          for (const m of set) if (m !== keep && m.fileId !== result.queryFileId) out.push(m.fileId);
        }
      }
      return out;
    },
    delete_files: ({ fileIds }) => {
      if (running) throw "Files cannot be deleted while a scan runs.";
      const rep = { deleted: [], refused: [], failed: [], undoDepth: 0 };
      let tooBig = false;
      const MB = 1048576;
      for (const id of fileIds) {
        const f = fileById.get(id);
        if (result?.queryImage && id === result.queryFileId) { rep.refused.push({ fileId: id, reason: "the search image is kept" }); continue; }
        if (!f || deleted.has(id)) { rep.failed.push({ fileId: id, message: "The file is no longer there." }); continue; }
        if (f.path.startsWith("E:\\")) { rep.refused.push({ fileId: id, reason: "Drive E: has no Recycle Bin, so this delete would be permanent." }); continue; }
        if (!tooBig && f.size > 20 * MB) { // one oversized file per batch
          tooBig = true;
          rep.refused.push({ fileId: id, reason: `too big for the Recycle Bin (${(f.size / MB).toFixed(1)} MB, the bin holds ${(f.size / MB * 0.6).toFixed(1)} MB)` });
          continue;
        }
        if (id % 211 === 7) { rep.failed.push({ fileId: id, message: "The process cannot access the file because it is being used by another process. (os error 32)" }); continue; }
        rep.deleted.push(id);
      }
      for (const id of rep.deleted) deleted.add(id);
      if (rep.deleted.length) undoStack.push(rep.deleted);
      rep.undoDepth = undoStack.length;
      return rep;
    },
    delete_files_permanently: ({ fileIds }) => {
      if (running) throw "Files cannot be deleted while a scan runs.";
      // no Recycle Bin, no undo batch; the undo history stays as it is
      const rep = { deleted: [], refused: [], failed: [], undoDepth: 0 };
      for (const id of fileIds) {
        const f = fileById.get(id);
        if (result?.queryImage && id === result.queryFileId) { rep.refused.push({ fileId: id, reason: "the search image is kept" }); continue; }
        if (!f || deleted.has(id)) { rep.failed.push({ fileId: id, message: "unknown file" }); continue; }
        if (id % 211 === 7) { rep.failed.push({ fileId: id, message: "The process cannot access the file because it is being used by another process. (os error 32)" }); continue; }
        if (id % 307 === 11) { rep.failed.push({ fileId: id, message: "Access is denied. (os error 5)" }); continue; } // read-only
        rep.deleted.push(id);
      }
      for (const id of rep.deleted) deleted.add(id);
      rep.undoDepth = undoStack.length;
      return rep;
    },
    undo_delete: () => {
      if (running) throw "Undo is not available while a scan runs.";
      const batch = undoStack.pop();
      if (!batch) throw "There is nothing to undo.";
      for (const id of batch) deleted.delete(id);
      return { restored: batch, failed: [], undoDepth: undoStack.length };
    },
    open_file: ({ fileId }) => { window.dispatchEvent(new CustomEvent("mock-action", { detail: { cmd: "open_file", id: fileId } })); return null; },
    reveal_file: ({ fileId }) => { window.dispatchEvent(new CustomEvent("mock-action", { detail: { cmd: "reveal_file", id: fileId } })); return null; },
    copy_text: async ({ text }) => { try { await navigator.clipboard.writeText(text); } catch { /* not allowed */ } return null; },
    copy_files: ({ fileIds, cut }) => {
      const rep = { copied: [], skipped: [], cut: !!cut };
      for (const id of fileIds) {
        if (!fileById.has(id) || deleted.has(id)) rep.skipped.push({ fileId: id, reason: "not found" });
        else if (cut && result?.queryImage && id === result.queryFileId) rep.skipped.push({ fileId: id, reason: "the search image is kept" });
        else rep.copied.push(id);
      }
      if (!rep.copied.length) throw "None of these files is there any more, so the clipboard was not changed.";
      if (cut) lastCut = rep.copied.slice();
      return rep;
    },
    sync_missing: () => {
      if (running) throw "The files cannot be checked while a scan runs.";
      if (!result || !flags.has("moved")) return [];
      // ?mock=...,moved: the files of the last cut were pasted elsewhere (once)
      const gone = lastCut.filter((id) => !deleted.has(id));
      lastCut = [];
      for (const id of gone) deleted.add(id); // left out of get_results, not in the undo history
      return gone;
    },
    cache_info: () => ({ entries: 48213, bytes: 31_457_280, path: "C:\\Users\\Sam\\AppData\\Local\\DuplicateImageFinder\\cache.sqlite" }),
    clear_cache: () => {
      if (flags.has("cmderr")) throw "The cache file is locked by another program.";
      if (running) throw "The cache cannot be cleared while a scan runs.";
      return null;
    },
    app_info: () => ({ version: "2.4.0 (mock)", cachePath: "C:\\Users\\Sam\\AppData\\Local\\DuplicateImageFinder\\cache.sqlite",
      settingsPath: "C:\\Users\\Sam\\AppData\\Roaming\\DuplicateImageFinder\\settings.json" }),
  };

  return {
    async invoke(cmd, args = {}) {
      await sleep(cmd === "get_results" ? 60 : 25);
      const fn = cmds[cmd];
      if (!fn) throw `Unknown command: ${cmd}`;
      const out = await fn(args);
      return out && typeof out === "object" ? structuredClone(out) : out;
    },
    async listen(name, cb) {
      listeners[name].add(cb);
      return () => listeners[name].delete(cb);
    },
    async onDragDrop(cb) {
      // Browser stand-in for Tauri's native drag-drop events. Browsers do not
      // expose real paths, so dropped items get made-up ones.
      const has = (e) => e.dataTransfer && [...e.dataTransfer.types].includes("Files");
      let depth = 0;
      window.addEventListener("dragenter", (e) => { if (!has(e)) return; e.preventDefault(); if (depth++ === 0) cb({ type: "enter", paths: [] }); });
      window.addEventListener("dragover", (e) => { if (!has(e)) return; e.preventDefault(); cb({ type: "over", position: { x: e.clientX, y: e.clientY } }); });
      window.addEventListener("dragleave", (e) => { if (!has(e)) return; if (--depth <= 0) { depth = 0; cb({ type: "leave" }); } });
      window.addEventListener("drop", (e) => {
        if (!has(e)) return;
        e.preventDefault(); depth = 0;
        const names = [...e.dataTransfer.files].map((f) => f.name);
        cb({ type: "drop", paths: names.map((n) => `C:\\Users\\Sam\\Desktop\\${n}`) });
      });
      return () => {};
    },
    thumbUrl(sid, fileId) {
      const f = fileById.get(fileId);
      const m = memberById.get(fileId);
      if (!f || !f.decodable || f._thumbFails || !m || sid !== result?.scanId) return "data:,"; // fails to load, like a 404/415
      if (!f._url) f._url = sceneSvg(f, m);
      return f._url;
    },
    pickedUrl(token) {
      const info = picked.get(token);
      if (!info || !info.decodable) return "data:,"; // fails to load, like a 404/415
      if (!info._url) {
        info._url = sceneSvg({ _seed: info.seed, _match: 100, width: info.w, height: info.h }, { transform: "none", exact: true });
      }
      return info._url;
    },
    mockStart: () => startState,
  };
}
