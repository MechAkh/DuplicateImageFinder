# UI ↔ backend contract (IPC)

The frontend (`ui/`) talks to the Tauri backend (`app/`) only through what
is listed here. Both sides implement exactly this; a change goes into this
file first. JSON field names are camelCase. Tauri is configured with
`app.withGlobalTauri = true`, so the frontend uses:

```js
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
```

Every command returns a Promise; on failure it rejects with a plain string
message (show it to the user). If `window.__TAURI__` is undefined outside
the app (any origin but `tauri.localhost`), the frontend runs against its
own mock backend (`ui/js/mock.js`), which implements this whole contract
with fake data, so the UI can be developed and reviewed in an ordinary
browser. Inside the app the mock loads only with `?mock` in the URL;
otherwise a missing backend shows an error page, never fake results.

## Types

```ts
type KeepRule = "highestResolution" | "lowestResolution" | "largestFile"
              | "smallestFile" | "newest" | "oldest" | "preferFolder";
type GroupSort = "reclaimable" | "count" | "match" | "path";
type Theme = "dark" | "light" | "system";
type Transform = "none" | "rot90" | "rot180" | "rot270"
               | "flipH" | "flipV" | "transpose" | "transverse";

type Settings = {
  recursive: boolean;        // default true
  minMatch: number;          // integer 70..100, default 90
  matchTransforms: boolean;  // also match rotated/mirrored copies; default false
  useCache: boolean;         // default true
  keepRule: KeepRule;        // default "highestResolution" ("preferFolder" is never stored; it falls back to the default)
  groupSort: GroupSort;      // default "reclaimable"
  thumbSize: number;         // integer 120..360, default 200 (CSS px, tile width)
  theme: Theme;              // default "dark"
};

type ScanRequest = {
  folders: string[];         // absolute folder paths, 1..n
  recursive: boolean;
  minMatch: number;
  matchTransforms: boolean;
  useCache: boolean;
  queryImage?: string | null; // absolute path of one image: "find by image" (see below). Absent or null: find duplicates.
};

// One image chosen as the search image (pick_image, resolve_drop_image).
type PickedImage = {
  path: string;              // full path, no \\?\ prefix
  name: string;              // file name
  folder: string;            // containing folder
  token: number;             // for the preview URL (see Thumbnails); valid until the app closes
};

type Phase = "discovering" | "fingerprinting" | "comparing" | "grouping";

type ScanProgress = {
  scanId: number;
  phase: Phase;
  done: number;              // items done in this phase
  total: number | null;      // null while unknown (discovering)
  cached: number;            // fingerprints reused from the cache so far
  failed: number;            // unreadable files so far
  skipped: number;           // online-only (cloud placeholder) files skipped
  rate: number;              // items per second in this phase (0 if unknown)
  etaSeconds: number | null;
  current: string | null;    // a path being worked on, for display only
};

type Summary = {
  scanned: number;           // image files considered
  cached: number;
  failed: number;
  skipped: number;
  groups: number;
  duplicates: number;        // files beyond the first in each group
  reclaimable: number;       // bytes: Σ over groups of (group size − reference size)
  elapsedMs: number;
};

type ScanFinished = {
  scanId: number;
  status: "completed" | "cancelled" | "failed";
  message: string | null;    // the error text when failed
  summary: Summary | null;   // present when completed
};

type FileEntry = {
  id: number;                // unique within one scan result
  path: string;              // full path, no \\?\ prefix
  name: string;              // file name
  folder: string;            // containing folder
  size: number;              // bytes
  modified: number;          // Unix epoch milliseconds
  width: number;             // 0 when not decodable
  height: number;            // 0 when not decodable
  format: string;            // "JPEG", "PNG", "HEIC", … (from the decoder, else the extension upper-cased)
  decodable: boolean;        // false → exact-copy match only, no thumbnail
};

type Member = {
  fileId: number;
  reference: boolean;        // true for exactly one member: the best copy, listed first
  match: number;             // 0..100, one decimal, vs the reference (reference: 100)
  exact: boolean;            // byte-identical to the reference (reference: true)
  transform: Transform;      // how this copy is rotated/mirrored vs the reference
};

type Group = {
  id: number;
  members: Member[];         // reference first, then match desc
  minMatch: number;          // lowest member match
  allExact: boolean;         // every member is byte-identical to the reference
  reclaimable: number;       // bytes: Σ sizes − reference size
};

type ScanError = { path: string; message: string };

type ScanResult = {
  scanId: number;
  folders: string[];
  minMatch: number;
  matchTransforms: boolean;
  files: FileEntry[];        // only files that are in some group
  groups: Group[];           // backend order: reclaimable desc, then id
  summary: Summary;
  errors: ScanError[];       // at most 2,000 entries
  errorCount: number;        // total, may exceed errors.length
  undoDepth: number;         // delete batches that Undo can restore now
  queryImage: string | null; // find by image: the search image's path; null for a duplicate scan
  queryFileId: number | null;// find by image: the file id of the search image (the reference of the one group); null when nothing matched
};

type DeleteReport = {
  deleted: number[];                                // file ids now in the Recycle Bin
  refused: { fileId: number; reason: string }[];    // not touched: would have been permanent
  failed: { fileId: number; message: string }[];    // not touched: an error
  undoDepth: number;                                // batches that Undo can restore
};

type RestoreReport = {
  restored: number[];                               // file ids back at their original path
  failed: { fileId: number; path: string; reason: string }[];
  undoDepth: number;
};

type CacheInfo = { entries: number; bytes: number; path: string };
type AppInfo = { version: string; cachePath: string; settingsPath: string };
```

## Commands (`invoke(name, args)`)

Argument objects use the camelCase key names shown.

| Command | Args | Returns | Notes |
|---|---|---|---|
| `get_settings` | – | `Settings` | |
| `set_settings` | `{ settings: Settings }` | `Settings` | Sanitised and saved; returns what was stored. |
| `set_window_theme` | `{ theme: Theme }` | `null` | Title bar and window theme. |
| `pick_folders` | – | `string[]` | Native multi-select folder dialog; `[]` on cancel. |
| `resolve_drop` | `{ paths: string[] }` | `string[]` | Dropped items → folders: a folder stays, a file becomes its folder, missing paths are dropped, duplicates (case-insensitive) removed. |
| `pick_image` | – | `PickedImage \| null` | Native single-file dialog with an image filter (the scan's extensions) plus "All files"; `null` on cancel. |
| `resolve_drop_image` | `{ paths: string[] }` | `PickedImage \| null` | The first dropped path that is an existing file with one of the scan's image extensions; `null` when there is none. |
| `start_scan` | `{ request: ScanRequest }` | `{ scanId: number }` | Rejects if a scan is running or `folders` is empty. With `queryImage`: rejects when that path is not an existing file. Progress events may arrive before this resolves. |
| `cancel_scan` | – | `null` | No-op when idle. A `scan-finished` with `cancelled` follows. |
| `get_results` | – | `ScanResult \| null` | The last **completed** scan; deleted files are left out, and groups with < 2 present members are left out. A cancelled or failed scan changes nothing: the previous result, its deleted files and its undo history stay. A completed scan replaces the result and clears the deleted set and the undo history. `delete_files` and `undo_delete` reject while a scan runs. |
| `auto_select` | `{ rule: KeepRule, folder: string \| null }` | `number[]` | File ids to mark for deletion: all present members except one keeper per group. `folder` is used by `preferFolder` only. |
| `delete_files` | `{ fileIds: number[] }` | `DeleteReport` | Recycle Bin only; never a permanent delete. One undo batch. A file whose size or modified time changed since the scan is refused ("changed since the scan"). Can take seconds for thousands of files (about 8 ms per file): show a busy state. |
| `undo_delete` | – | `RestoreReport` | Restores the last batch. Rejects when there is nothing to undo. |
| `open_file` | `{ fileId: number }` | `null` | Default app. |
| `reveal_file` | `{ fileId: number }` | `null` | Explorer with the file selected. |
| `copy_text` | `{ text: string }` | `null` | Clipboard. |
| `cache_info` | – | `CacheInfo` | |
| `clear_cache` | – | `null` | Rejects while a scan runs. |
| `app_info` | – | `AppInfo` | |

## Find by image

A scan with `queryImage` looks in the folders for files that match that one
image. It uses the same pair test as a duplicate scan (both hashes and the
colour check at `minMatch`, with `matchTransforms` if set), but every file
is compared with the search image only, not with the other files.

- The search image is fingerprinted first. If it cannot be read, the scan
  ends with `failed` and the message says so. If it can be read but not
  decoded, only byte-identical copies are found, and `errors` holds one
  entry for the search image that says so.
- The result has at most one group. Its reference (first member,
  `reference: true`) is the search image, `queryFileId`; the other members
  are the matches, `match` and `transform` measured against the search
  image, ordered by `match` descending, then path. `exact` marks a
  byte-identical copy. A file in the folders with the search image's own
  path is the search image itself and is not listed a second time. With no
  match: `groups` and `files` are empty and `queryFileId` is null.
- `summary.groups` is 0 or 1, `summary.duplicates` is the number of
  matches, and `reclaimable` is the total size of the matches.
- The search image is never deleted: `delete_files` puts its id in
  `refused` ("the search image is kept"), and `auto_select` returns every
  present match and never the search image, whatever the rule.
- The mode and the search image are not stored in `Settings`.

## Events (`listen(name, e => e.payload)`)

| Event | Payload | When |
|---|---|---|
| `scan-progress` | `ScanProgress` | At most ~10 per second, and at each phase change. |
| `scan-finished` | `ScanFinished` | Once per scan. On `completed`, call `get_results`. |

Folder drag and drop uses Tauri's native drag-drop events (OS file drops
do not reach HTML5 `drop` handlers):
`window.__TAURI__.webview.getCurrentWebview().onDragDropEvent(e => …)`,
where `e.payload.type` is `"enter" | "over" | "drop" | "leave"` and
`e.payload.paths` holds the paths on `drop`. Pass them to `resolve_drop`.

## Thumbnails

```
http://thumb.localhost/<scanId>/<fileId>?w=<devicePixels>
```

- Returns `image/jpeg`, or `image/png` for images with transparency, fitted
  inside a w×w box with orientation applied. The backend snaps `w` up to a
  bucket (160, 256, 384, 512, 768, 1024, 1600, 2560). Request
  `Math.round(cssBox × devicePixelRatio)`; the large viewer asks for up to
  2560.
- 404 for an unknown id, 415 for an undecodable file: show a placeholder
  tile with the format name.
- Responses are immutable (`Cache-Control: max-age=31536000, immutable`);
  the `scanId` in the path keeps a new scan from showing old images.
- Build every URL through one helper, `thumbUrl(scanId, fileId, w)`, so the
  scheme form can change in one place. (This is Tauri 2's form for custom
  protocols on Windows; confirmed in the running app by the smoke test.)
- Scan ids are seeded from the launch time, so an immutable URL from an
  earlier launch never hits the WebView cache for a new scan.
- Preview of a picked search image, before any scan:
  `http://thumb.localhost/picked/<token>?w=<devicePixels>`, with the same
  buckets, status codes and caching. Tokens come from the same counter as
  scan ids, so they are unique across launches. Only paths that
  `pick_image` or `resolve_drop_image` returned have a token. Build the URL
  through one helper, `pickedUrl(token, w)`.
