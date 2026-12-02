# Duplicate Image Finder: design

Duplicate Image Finder is a Tauri 2 app: a GUI-free Rust engine, a Windows
shell crate, a thin Tauri shell, and a static HTML/CSS/JS UI in WebView2. The UI ↔ backend
contract is in [IPC.md](IPC.md). This file is the authority for behaviour;
when code and this file disagree, fix one of them on purpose. Some
sections compare with the earlier Python version (retired), called "the
Python version" below, where that comparison explains a design choice.

## 1. Layout

```
DuplicateImageFinder/
├── Cargo.toml            workspace: core, img, shell, app
├── core/   (dupcore)     pure logic, no pixels: discovery, the IPC data
│                         types, similarity, index, grouping, auto-select,
│                         cache, settings, and the scan pipeline (which
│                         calls a `Fingerprinter` trait). Tested with
│                         synthetic fingerprints. No GUI, no Tauri.
├── img/    (dupimg)      pixels: decode (native + WIC), EXIF orientation,
│                         fingerprint computation, thumbnail rendering and
│                         the thumbnail LRU. Tested with generated images.
├── shell/  (dupshell)    Windows only: Recycle Bin delete with a
│                         no-permanent-delete guard, exact-item restore,
│                         reveal in Explorer, open with default app.
├── app/    (dupapp)      Tauri 2 shell: commands, events, thumbnail
│                         protocol, state, window. Thin glue only; it
│                         implements dupcore's `Fingerprinter` with dupimg
│                         and holds the end-to-end test (images → groups).
├── ui/                   static frontend (no build step), plus a mock
│                         backend so it runs in a plain browser.
├── probe/                throwaway probes against real OS/library behaviour
├── docs/                 DESIGN.md, IPC.md
└── build.bat             one-command release build → dist\DuplicateImageFinder.exe
```

House conventions apply: logic lives in the GUI-free
crate and is what the tests cover; every fast path has a brute-force
cross-check test; deletion only ever goes to the Recycle Bin, with Undo;
the cache degrades silently to a no-op; settings are parsed field by field
and written atomically; probe unverified OS/library behaviour before
relying on it.

## 2. Discovery (`core::discover`)

1. Roots: make each folder absolute; skip ones that do not exist or are not
   directories (report each as a scan error). Canonicalise once per root
   (`dunce::canonicalize`, no `\\?\` prefix in anything shown or stored).
   Drop exact duplicate roots, and, when recursive, roots nested inside
   another root. No per-file `realpath` (the Python version did one per file).
2. Walk with `walkdir`, `follow_links(false)` (junctions and symlinks are
   not followed, so loops are impossible). Always skip directories named
   `$RECYCLE.BIN` and `System Volume Information` (case-insensitive). The
   Python version walked into `$RECYCLE.BIN` when a drive root was scanned, so files the
   user had already deleted came back as "duplicates".
3. Size, mtime and attributes come from the directory entry (on Windows the
   enumeration data, no extra syscall per file). mtime is kept in ns since
   the Unix epoch.
4. Cloud placeholders: a file with `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS`
   (0x400000), `FILE_ATTRIBUTE_RECALL_ON_OPEN` (0x40000) or
   `FILE_ATTRIBUTE_OFFLINE` (0x1000) is skipped and counted as
   "online-only". Reading it would make OneDrive download it. The Python version read them.
5. Extensions (case-insensitive):
   - native decoders: jpg jpeg jpe jfif png apng gif bmp dib tif tiff webp
     tga ppm pgm pbm pnm ico qoi
   - WIC fallback (decodes only when a Windows codec is installed): heic
     heif hif avif jxl jxr wdp hdp dng cr2 cr3 nef nrw arw srf sr2 orf rw2
     raf pef srw x3f erf mrw 3fr rwl iiq
6. Unreadable directories → scan errors; the walk continues.
7. Output is sorted by normalised path, so results never depend on walk
   order or thread count.

## 3. Fingerprint (`dupimg`), `ALGO_VERSION = 3`

The shared shape. dupcore defines `Fingerprint` and dupimg produces the
same fields in its own struct; the app maps one to the other, so neither
crate depends on the other:

```rust
pub struct Fingerprint {
    pub content_hash: [u8; 32],   // BLAKE3-256 of the file bytes
    pub decodable: bool,
    pub width: u32,               // full resolution, after EXIF orientation; 0 if !decodable
    pub height: u32,
    pub format: String,           // "JPEG", "PNG", "HEIC", …; extension upper-cased if !decodable
    pub dhash: u64,               // == variants[0].0
    pub phash: u64,               // == variants[0].1
    pub colour: [u8; 48],         // 4×4 grid, row-major, RGB per cell, oriented
    pub variants: [(u64, u64); 8],// (dhash, phash) of Tₖ(base), k = 0..7
    pub detail: [u8; 256],        // 16×16 grey detail grid, row-major, oriented
}
```

Transforms, as pixel maps on an N×N grid (N = 32 for the base, 16 for the
detail grid, 4 for the colour grid), output (x, y) ← input:
T₀ none (x, y) · T₁ rot90 clockwise (y, N−1−x) · T₂ rot180 (N−1−x, N−1−y) ·
T₃ rot270 clockwise (N−1−y, x) · T₄ flipH (N−1−x, y) · T₅ flipV (x, N−1−y) ·
T₆ transpose (y, x) · T₇ transverse (N−1−y, N−1−x).
T₁ and T₃ are each other's inverse; the others are self-inverse.

Per file:

Each file is read **once** into memory (`std::fs::read`). Files over 512 MB
are hashed by streaming and decoded from the path instead. From the bytes:

1. **Content hash**: BLAKE3-256 of all bytes, computed for every file read
   (cheap next to decoding; the Python version read the file a second time for MD5).
   Byte-identical files share it. This works even when decoding fails.
2. **Decode** with one size rule for every path (S = `DECODE_MIN_SIDE` =
   256): a decoder that can scale while decoding picks the smallest DCT
   scale (1/8, 1/4, 1/2) whose shortest side is still ≥ S; every other
   decoder decodes at full size. JPEG goes to WIC's JPEG codec first
   (`IWICBitmapSourceTransform::CopyPixels` at the codec's own scale; a WIC
   scale counts only within ±1 px of the request), then `jpeg-decoder`
   with IDCT scaling, then the `image` crate (CMYK, 16-bit). Other native
   formats use the `image` crate; anything else, or a native failure, goes
   to WIC (MTA COM and one factory per worker thread, kept for the
   thread's life; the codec's preview for RAW). Every decode runs inside
   `catch_unwind`; a panic is a per-file error, never a crash. Measured
   (12 MP JPEGs, 16 threads): WIC at S = 256 is 211–329 files/s against
   34–132 for `jpeg-decoder` and 50–86 for a full decode, and every
   candidate stayed within 4 bits on the test pairs. Over 500 12 MP JPEGs
   plus 50 PNGs, the first scan runs at 1.03× the Python version (360 vs 350 files/s,
   medians of 3) while computing 8 variants, a colour grid and BLAKE3; the
   decode is about 80 % of the time per file.
3. **Orientation**: read EXIF orientation (`kamadak-exif`, from the bytes;
   JPEG, TIFF, PNG, WebP) and apply it. The HEIF family (HEIC, HEIF, AVIF)
   is the exception: WIC's decoder applies the container's `irot`/`imir`
   itself, and MIAF says EXIF orientation is then ignored, so applying it
   would rotate twice (a test writes orientation 6 through WIC's HEIF
   encoder and checks one rotation). Width/height are reported after
   orientation, at the file's full resolution (from the header, not the
   scaled decode).
4. **Grey base**: luma Y = (299 R + 587 G + 114 B) / 1000 (alpha composited
   over mid grey 128 first), resized with a properly antialiased filter to
   32×32, ignoring aspect ratio. Same resampler for every file.
5. **pHash**: orthonormal 2-D DCT-II of the 32×32 base; take the top-left
   8×8 block (row = vertical frequency), threshold each of the 64 values
   against their median, bit = value > median, row-major, MSB first → u64.
6. **dHash**: resize the 32×32 base to 9 wide × 8 high (antialiased);
   bit(r, c) = px[r][c+1] > px[r][c], row-major, MSB first → u64.
7. **Colour signature**: the oriented RGB image (alpha over mid grey) area-
   averaged to a 4×4 grid → 48 bytes.
8. **Dihedral variants**: for each of the 8 transforms T₀..T₇ of the square
   (T₀ identity, then rot90, rot180, rot270, flipH, flipV, transpose,
   transverse), compute dHash and pHash of T(base). Stored always (128
   bytes), so toggling "rotated/mirrored copies" never forces a rehash. The
   colour grid transform is applied on the fly when comparing.
9. **Detail grid** (`ALGO_VERSION` 3): the 32×32 base resized to 16×16
   with the same Lanczos3 resampler → 256 bytes, oriented like the base.
   It feeds the detail check of section 4; the transform is applied on the
   fly (16×16 dihedral map). Undecodable files carry zeros.
10. Undecodable but readable files keep their content hash, size and mtime,
   with `decodable = false`: they still form exact-copy groups (shown with a
   placeholder), and never enter the near-duplicate search. The Python version
   dropped them, so two copies of the same HEIC were never found.

Any change to steps 2-9 that alters output bumps `ALGO_VERSION` (the cache
rejects rows from another version). Version 3 added the detail grid, so the
first scan after the update fingerprints every file again.

## 4. Similarity

- `max_dist = round(64 × (1 − min_match / 100))`, `min_match` 70..100.
- `pass(a, b)` ⇔ `ham(a.dhash, b.dhash) ≤ max_dist` **and**
  `ham(a.phash, b.phash) ≤ max_dist` **and**
  `colour_dist(a, b) ≤ colour_tol(min_match)`.
  The dual-hash gate is the Python version's core idea and stays: dHash alone collides on
  flat images, pHash alone misses fine texture. The colour gate is new: the
  Python version hashed greyscale only, so recoloured graphics (the same icon in red and
  in blue) and flat images of different colours (black vs white) matched.
- `colour_dist` = mean over the 16 cells of max(|ΔR|, |ΔG|, |ΔB|) / 255.
  `colour_tol(m) = clamp(0.03 + (100 − m) × 0.002, 0.03, 0.09)` (0.05 at
  90 %), calibrated by the probe in section 11. Measured: true duplicates
  ≤ 0.0181 (±3 % brightness), re-encodes and downscales ≤ 0.0025, a
  greyscale copy 0.1025–0.1127, red vs dark red 0.1051, red vs blue/green
  0.2865. So at every `m` the duplicates pass and the greyscale copy and
  recolours fail. (The first guess, 0.04 + 0.008/pt up to 0.28, let a
  greyscale copy through below 92 %.)
- With transforms on: `dist(a, b) = min over k` of both directions,
  `cmp(Tₖ(a), b)` and `cmp(Tₖ(b), a)` (Tₖ(a) = a's `variants[k]` hashes
  and a's colour grid mapped by Tₖ), so the relation is symmetric. The
  winning k is recorded. A member's `transform` is the T with
  T(reference) ≈ member (so a match found as Tₖ(member) ≈ reference reports
  Tₖ⁻¹).
- **Detail check** (`ALGO_VERSION` 3). The hashes see only the coarse
  structure: a watermark, a logo, a caption or a patch of a few percent of
  the image changed few bits, so such copies matched at 100 %. After the
  hash and colour gates have chosen the transform T (the choice is
  unchanged), the pair test measures the 16×16 detail grids of T(a) and b,
  on that T only:
  - H = the quantile tone curve that maps a's value distribution onto b's
    (a's values sorted; each tie group of equal values maps to the mean of
    b's sorted values at the same ranks). It absorbs brightness, contrast,
    gamma and clipping, not a local change.
  - `win2(a, b)` = the largest mean of |b − H(a)| over the 2×2 windows of
    the grid; `m = max(win2(T(a), b), win2(b, T(a)))`, so the measure is
    symmetric.
  - `detail_pct = 100` when `m ≤ 3.5`, else
    `min(99.9, 100 − 3 × ln(1 + (m − 3.5) / 2))`, one decimal. The curve is
    slow: m = 30 gives 92.0, m = 57 gives 90.0, and it never falls below about 85.5 for 8-bit
    grids, so the check has no effect at Min match ≤ 85.
  - The pair passes only when `detail_pct ≥ min_match` as well (compared in
    tenths). The hash gate itself is unchanged.
  The grids stay out of the search's hot loop: they are read only for a
  pair that passed the hashes and the colour (`similarity::compare`, the
  detail stage out of line). Constants and numbers: section 11.
- `match` (shown to the user) = `min(hash, detail)`: hash =
  `100 × (1 − max(dh, ph) / 64)`, i.e. the weaker hash, for the best k; detail
  = `detail_pct` on that k; one decimal. Byte-identical files → 100 and
  `exact = true`. The IPC keys are unchanged (`match` keeps its name).

## 5. Candidate search (`core::index`)

Input: units (section 6) that are decodable. Output: every unit pair
(i < j) that passes, with its distance and transform. Must be exactly the
set that brute force finds.

- **Brute force**: parallel (rayon) over i, inner loop j > i, cheap dHash
  popcount first, then pHash, then colour. With transforms, test all k in
  both directions.
- **Multi-index hashing (MIH)**: split the 64-bit dHash into `max_dist + 1`
  disjoint segments. By pigeonhole, any pair within `max_dist` agrees
  exactly on at least one segment. Bucket all canonical dHashes per
  segment; for every unit and every variant k (only k = 0 when transforms
  are off), look up its segments' buckets; collect candidate pairs
  normalised to (min, max), sort, dedup, then run the full test in
  parallel.
- Choice, by a cost model fitted to measurements (the first rule, "MIH
  unless Σbucket² > n²/2", picked MIH at 90 % with transforms on, where it
  was 5× slower than brute force). In units of one brute pair test:
  `brute = n(n−1)/2 × V_b` and `MIH = 60 × S × V_m`, with
  S = Σ over segments, Σ over buckets, of size²; V_b = 1 (transforms off)
  or 4.3 (on), and V_m = 1 or 15. MIH runs only when it is cheaper. Two
  guards skip the bucket build: n < 2,000, or a segment under 8 bits
  (≤ 87 % match). All constants are injectable, so tests can force either
  path at any n. Measured at n = 200,000 (search only):

  | min match | transforms | brute | MIH | chosen |
  |---|---|---|---|---|
  | 90 | off | 3.3 s | 4.3 s | brute |
  | 90 | on | 13.4 s | 63 s | brute |
  | 95 | off / on | 2.8 / 10.3 s | 0.22 / 1.1 s | MIH |
  | 98 | off / on | 2.3 / 10.6 s | 0.20 / 0.18 s | MIH |
  | 100 | off / on | 2.5 / 12.2 s | 0.03 / 0.26 s | MIH |

  At n = 600,000, 95 %, transforms off: brute 96 s, MIH 0.9 s. Brute force
  uses POPCNT through runtime dispatch (the baseline x86-64 target lacks
  it; without it the search was ~4× slower). The model ignores cache
  effects at large n, which only biases it toward brute force near the
  crossover.
- Cancel is polled at least every ~50 ms of work.

## 6. Grouping (`core::group`): clique, not chain

The Python version used union-find, which chains: A≈B and B≈C put A and C in one group even
when A and C are not alike. Auto-select could then delete C as a "duplicate"
of a kept A it does not resemble, and the shown match could sit below the
threshold. This app builds groups in which **every pair** passes:

1. **Units**: files with the same content hash form an exact set.
   Decodable files with identical (dHash, pHash, colour signature, detail
   grid) are merged into one unit (all distances 0 and detail 100, so the
   clique property holds). Equal hashes with different detail grids are two
   units, which the pair test then compares.
   Undecodable files are units by content hash only.
2. Rank units by their best file: resolution desc, file size desc, path
   asc.
3. Greedy complete linkage: walk units in rank order; skip assigned ones.
   Start group G = {u}. Take u's unassigned neighbours sorted by (distance
   asc, rank asc); add a candidate only if it is a neighbour of **every**
   unit already in G. Mark G's units assigned. Emit G if it holds ≥ 2
   files.
4. **Reference** = the best-ranked file of u (u outranks everything still
   unassigned). Members: reference first, then match desc, resolution
   desc, size desc, path asc.
5. Each member's `match`/`exact`/`transform` is relative to the reference.
   Same unit as the reference → match 100 (exact if same content hash).
6. Deterministic: shuffled input order and any thread count give identical
   groups (test this).

A chain A≈B≈C with A≉C now gives {A, B}, and C stays out unless it has an
unassigned neighbour of its own. That is intended: nothing in a group is
ever unlike its kept copy. Grouping by transitive similarity is a listed
limitation, not an option.

## 7. Keep rule, Best and auto-select (`core::select`)

Rules (the UI says "Keep …"): `highestResolution` (default),
`lowestResolution`, `largestFile`, `smallestFile`, `newest`, `oldest`,
`preferFolder` (keep a file inside a chosen folder, case-insensitive prefix
on a path-separator boundary; the best by the rank among those; if none is
in the folder, or there is no folder, the best by the rank of all).

**The keeper** (`keeper`, `rule_cmp`): per group, among the members still
present (not deleted), the one file the rule keeps. Ties inside a rule go
to the grouping rank (`rank_cmp`: resolution desc, size desc, path asc),
**never to the member order**, so the choice does not depend on the
previous reference.

**Best follows the rule (2.4.0).** The backend holds a current rule (and
folder) for the result, starting from `Settings.keepRule`; `set_keep_rule`
and `auto_select` change it. `present_view(result, deleted, rule, folder)`
makes the keeper member 0 (`reference`) of each duplicate group and
re-measures the other members against it with `rebase` (`match`, `exact`,
`transform`; order: reference, then match desc, then rank).
`refresh_group` recomputes `minMatch`, `allExact`, `reclaimable`, and the
summary follows. Groups are cliques under the pair test (section 6), so any
member can be the reference; a member that cannot be compared keeps its old
values. The view is always built from the stored result, and a group whose
keeper already is the stored reference is not rebased, so the default rule
gives the stored grouping and A → B → A gives the same view as A (tested).
Find by image: the reference is always the search image.

**Auto-select** returns every present member except member 0 of the view
under the rule: the ticks and the Best badge always agree (tested for every
rule). Groups with < 2 present members return nothing.

**Select exact copies** (`select_exact`): per group, the present members
are split by content hash; every set of 2 or more keeps one file (the
reference when it is in the set, else the keeper of the set by the rule)
and returns the rest. A file with no byte-identical partner in its group is
never returned; a file without a content hash is never returned. Find by
image: the search image's set keeps the search image, which is never
returned.

## 8. Windows shell (`dupshell`)

- **Recycle, never delete.** Use `IFileOperation` (on a dedicated STA
  thread) with an `IFileOperationProgressSink`. In `PreDeleteItem`, an item
  whose flags lack `TSF_DELETE_RECYCLE_IF_POSSIBLE` would be deleted
  permanently (no Recycle Bin on that drive, for example a network share or
  many USB sticks, or the file is too big for the bin): refuse it and
  report it as refused, file untouched. **The probe proved that the flag
  check covers the no-bin case only** (UNC: 0x202). A file larger than
  the bin's maximum size still gets 0x282, and the shell then deletes it
  permanently without asking (probe case 7, a sparse file on C:). So a
  pre-check also refuses, per volume: every file when the volume's
  `NukeOnDelete` is 1, and any file whose size is at least 90 % of the
  volume's `MaxCapacity`
  (`HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume\{GUID}`,
  in MB). If that value cannot be read, the limit is 1 GiB. Both checks
  stay. The Python version used Send2Trash with
  `FOF_NOCONFIRMATION`, which in exactly those cases deletes permanently
  without asking. Probe the refusal on a `\\localhost\C$\…` path, and probe
  how returning a failure from `PreDeleteItem` affects the other items in
  the same operation; design the batching around what the probe shows.
- In `PostDeleteItem`, record the recycled item's identity (the `$R…` path
  of `psiNewlyCreated`), with the original path and size. Undo uses that
  exact item.
- **Restore** the exact recorded items. If something already exists at the
  original path, do not overwrite: report a conflict. No dialogs ever
  (`FOF_NOERRORUI | FOF_NOCONFIRMATION | FOF_SILENT`, and never a
  confirmation that could appear). The Recycle Bin must show no ghost entry
  afterwards (the `$I` file goes with it). The Python version matched by original path
  only, so an older recycled file with the same path was restored as well.
- **Reveal**: `SHOpenFolderAndSelectItems`; fallback `explorer.exe` with a
  raw command line `/select,"<path>"`, built by a pure function pinned by a
  unit test (the house bug: quoting the whole argument opens Documents).
- **Open**: `ShellExecuteExW` "open".
- Undo history: a stack of batches, cleared when a new scan completes (a
  cancelled or failed scan keeps it, with the previous result).
- Windows itself evicts the oldest Recycle Bin items when the bin is full,
  so a large delete can push out an older undo batch; its restore then
  reports "not in the Recycle Bin". That is a limitation, not a bug.

## 9. Fingerprint cache (`core::cache`)

SQLite (`rusqlite`, bundled), WAL, at
`%LOCALAPPDATA%\DuplicateImageFinder\fingerprints.sqlite3`.

- Key: the normalised path (absolute, no `\\?\`, lower-cased). Paths that
  are not valid Unicode are never cached.
- Columns: key, size, mtime_ns, algo_version, width, height, format,
  decodable, content_hash (32 B), dhash, phash (i64 bit casts), colour
  (48 B), variants (128 B), detail (256 B), used_at. A database of
  version 2 gets the `detail` column by `ALTER TABLE` when it opens; its
  rows then miss (other `algo_version`), and a detail that is not 256 bytes
  is a miss too.
- A hit requires equal size, mtime_ns and algo_version.
- Lookups are batched (or a temp-table join); writes go through one writer
  thread in transactions of ~1,000 rows, so a cancelled scan keeps what it
  hashed.
- Hits refresh `used_at` in batches. The Python version never did (`touch()` was never
  called), so pruning evicted the rows that were used most.
- Prune after each scan: rows unused for 180 days; cap 1,000,000 rows.
- Clear: `DELETE`, then `VACUUM` outside any transaction.
- Any failure → behave as "no cache". A file that SQLite reports as
  corrupt or not a database is renamed to `*.corrupt` and recreated.

## 10. Thumbnails (`dupimg::thumbs`)

`render(path, box_px)` decodes with the same scaled decode and orientation
as section 3, fits the image inside box×box (antialiased), and encodes JPEG
q85, or PNG when the image has real transparency. The box snaps up to a
bucket: 160, 256, 384, 512, 768, 1024, 1600, 2560. The app keeps an LRU of
encoded thumbnails, byte-budgeted at 192 MB, keyed by (file id, bucket),
and renders on its own small thread pool so the UI stays responsive.
Undecodable files → an error the app maps to HTTP 415.

## 11. Probes and benchmarks (`probe/`)

- Colour-gate calibration: at the default 90 %, a JPEG re-encode at q40, a
  25 % downscale, PNG↔JPEG conversion and ±3 % brightness must pass. A
  greyscale copy of a colour photo, the same icon recoloured, black vs
  white flat images and an inverted image must fail. Record the numbers.
- JPEG decode: compare the scaled-IDCT decoder against a full decode, for
  speed (files/s) and hash drift (Hamming distance) on 12-24 MP JPEGs.
- Throughput: a cold scan and a cached rescan of a generated set (≥ 500
  JPEGs at 4000×3000 plus PNGs), reporting files/s. The comparison with the Python version's engine
  (1.03×, section 3) was measured on the same set while that version still
  existed; its probe is gone. This is read-only and only uses generated
  folders.
- Grouping: 200,000 synthetic fingerprints at 90 % and at 80 %, with time
  for search plus grouping.
- **Detail check** (`img_probes/src/bin/img_detail.rs`, output
  `probe/out/detail/pairs.csv` and `summary.txt`). 44 sources (Windows
  wallpapers and procedural pictures), 1,804 pairs: 528 duplicates
  (JPEG q95, q85, q70 and q50; scales 75, 50 and 25 %; PNG to JPEG;
  brightness ±3 %; rot90 and flipH)
  and 1,276 changed copies in 29 classes: text low and high contrast at
  0.5, 1, 2 and 5 % of the area, a logo at 1 and 2 %, a patch copied from
  elsewhere at 1 and 3 %, a blur of 2 and 5 %, each also at half size, and
  text 2 % rotated. Measures tried: mean, top 1/2 %, and 2×2/3×3 window
  maxima, with an offset, gain, tone-curve ("hist") or shift-tolerant
  residual, on grids of 16–64 and on grids made from the production base.
  The chosen one, `win2_hist_16p_sym` (16×16 from the base, 2×2 window,
  tone curve, both directions), separates best:

  | | m (win2_hist_16p_sym) | detail_pct |
  |---|---|---|
  | duplicates, maximum (rot90 of a wallpaper) | 2.57 | 100.0 |
  | text low contrast 0.5 %, class minimum / median | 1.81 / 3.84 | 100.0 / 99.5 |
  | text low contrast 1 %, min / median | 3.08 / 6.06 | 100.0 / 97.5 |
  | text low contrast 2 %, min / median | 3.92 / 9.27 | 99.4 / 95.9 |
  | text low contrast 5 %, min / median | 9.52 / 15.79 | 95.8 / 94.1 |
  | text high contrast 0.5 %, min / median | 7.24 / 13.46 | 96.8 / 94.6 |
  | text high contrast 5 %, min / median | 30.34 / 56.56 | 92.0 / 90.1 |
  | logo 1 %, min / median | 11.96 / 36.11 | 95.0 / 91.4 |
  | logo 2 %, min / median | 22.75 / 57.68 | 92.9 / 90.0 |
  | patch 1 % / 3 %, median | 17.05 / 30.09 | 93.8 / 92.0 |
  | blur 2 % / 5 %, median | 1.07 / 2.73 | 100.0 / 100.0 |

  The floor 3.5 sits above the duplicate maximum (2.57), so no duplicate
  reads below 100. Changed copies that the hashes alone matched at 100 %:
  164 → 87 with the detail check (at 95: 584 → 408; at 90: 923 → 891).
  The production measure (f64, `similarity::detail_measure`) agrees with
  the probe's f32 one to 2·10⁻⁵ on 20,000 random grid pairs, and the grid
  is the same Lanczos3 32 → 16 resize. Limits, by the same numbers:
  - a blur of a smooth area changes the grid little (blur classes mostly
    read 100);
  - a patch with texture like its surroundings can read 100 (patch class
    minimum 0.00);
  - watermarks and captions under about 0.5 % of the area, and low-contrast
    text, often read 99–100;
  - a change of colour only is invisible to the grey grid (the colour gate
    of this section's first item covers large recolours only);
  - untested: HEIC files and phone re-saves (the probe set is JPEG and PNG).
- Shell: recycle and restore of probe-created temp files, the UNC refusal,
  and the restore conflict. Leave nothing behind in the Recycle Bin.
- Clipboard (`shell_clipboard`): two temp files put with copy and with cut,
  with no owner and with an owner window, read back (section 14). It
  overwrites the user's clipboard (the text on it is put back), so it is
  run by hand, never from `cargo test`.

## 12. Settings (`core::settings`)

`%LOCALAPPDATA%\DuplicateImageFinder\settings.json`, parsed from a
`serde_json::Value` field by field: a missing, wrong-typed or out-of-range
field keeps its default; the rest of the file is still used. Written as
`settings.json.tmp`, then renamed over the original. Fields and defaults
are in IPC.md (`Settings`). The folder list is deliberately **not** saved
(the Python version's choice, kept). Window size and position are saved by
Tauri's window-state plugin.

### Data folder

The app's files (`settings.json`, `fingerprints.sqlite3`, `crash.log`) live
in `%LOCALAPPDATA%\DuplicateImageFinder`, which holds the marker file
`app-data.json` (`{"app": "DuplicateImageFinder", "format": 1}`). Tauri
keeps two more folders, named by the identifier `local.duplicateimagefinder`:
the WebView2 profile in `%LOCALAPPDATA%\local.duplicateimagefinder\EBWebView`
and the window state in `%APPDATA%\local.duplicateimagefinder\.window-state.json`.

Releases up to 2.4.0 used `%LOCALAPPDATA%\DuplicateImageFinderV2` and the
identifier `local.duplicateimagefinder.v2`. The Python version used
`%LOCALAPPDATA%\DuplicateImageFinder` itself, with files of the same names
in another format. So once at start-up, before anything opens a file there
and before the WebView starts (`app\src\paths.rs`, `AppPaths::prepare`):

1. If `%LOCALAPPDATA%\DuplicateImageFinder` exists without `app-data.json`,
   it is foreign data: it is renamed to `DuplicateImageFinder.python-backup`
   (or `…-2`, `…-3`, … when that exists). Nothing is deleted.
2. If `%LOCALAPPDATA%\DuplicateImageFinderV2` exists and
   `%LOCALAPPDATA%\DuplicateImageFinder` does not (now), the old folder is
   renamed to the new name.
3. The folder is created if needed and the marker is written if missing.
4. If `%APPDATA%\local.duplicateimagefinder.v2` exists and
   `%APPDATA%\local.duplicateimagefinder` does not, it is renamed, so the
   saved window size and position carry over. The old WebView2 profile
   (`%LOCALAPPDATA%\local.duplicateimagefinder.v2`) is not moved: the UI
   keeps nothing in it, and the WebView creates a new one.

Every step is best effort and never stops the app. When step 1 fails (a
file is locked, or no backup name up to `-999` is free), the foreign folder
stays untouched, this start uses `%LOCALAPPDATA%\DuplicateImageFinderV2`
instead, and the next start tries again. When step 2 fails, the app starts
with fresh data. The decision is a pure
function (`plan_data_dir`, `plan_window_state`), tested with simulated and
temporary folders, never with the real `%LOCALAPPDATA%`.

## 13. Find by image (`core::query`)

A scan with `queryImage` set searches the chosen folders for copies of one
image instead of duplicates among all files.

- **What is compared.** The search image is fingerprinted first (same
  fingerprinter, same cache). If it cannot be read, the scan fails with
  "The search image could not be read: …". Every discovered file is then
  compared with the search image only, never with the other files, using
  the same test as a duplicate scan: the same content hash is an exact
  match (100 %, no transform); otherwise both must be decodable and
  `similarity::compare(query, file)` must pass at the chosen threshold,
  colour gate and transform setting. The reported transform is the one
  that maps the search image onto the file.
- **Linear, no index.** One pass over the records, O(n). The MIH index and
  the grouping of section 6 are not used: there is one fixed centre, so
  complete linkage has nothing to decide.
- **The result** is at most one group, id 1: the search image (file id 1,
  the reference) followed by the matches (ids 2.., by match descending,
  then path). A file with the same normalised path as the search image (it
  lies inside a searched folder) is not listed twice. No match → no group.
  `queryImage` and `queryFileId` are set in the result.
- **The search image is never deleted.** Auto-select returns every present
  match and never the search image, whatever the rule; `deleteFiles`
  refuses its id ("the search image is kept") and never passes it to the
  shell.
- **An undecodable search image** (read, but no pixels) finds exact copies
  only (same content hash), and the scan reports it as the first entry of
  `errors`.
- Picked or dropped search images get a token for a preview at
  `http://thumb.localhost/picked/<token>?w=`, kept for the last 32 picks in
  a 16 MB cache of their own.

## 14. Copy and cut files (`dupshell::clipboard`)

Copy or Cut on a tile puts the files themselves on the Windows clipboard,
so **Paste** in Explorer copies or moves them (IPC.md "Copy and cut files").

- **Formats.** `CF_HDROP`: a `DROPFILES` header (`pFiles` = 20, `fWide` =
  1), then each absolute path as UTF-16 with its NUL, then one more NUL; a
  `\\?\` prefix is removed (`\\?\UNC\` becomes `\\`), since Explorer does not
  take it. The registered format `Preferred DropEffect`: one DWORD,
  `DROPEFFECT_COPY` (1), or `DROPEFFECT_MOVE` (2) for a cut. The layout is
  built and parsed by pure functions with unit tests; the memory comes from
  `GlobalAlloc(GMEM_MOVEABLE)` and belongs to the clipboard after a
  successful `SetClipboardData` (freed by us otherwise). If the second
  format fails, the clipboard is emptied again, so a cut never pastes as a
  copy. `OpenClipboard` is retried for about 500 ms while another program
  holds the clipboard.
- **The owner.** The documentation says that after `OpenClipboard(NULL)`,
  `EmptyClipboard` leaves the clipboard without an owner and
  `SetClipboardData` then fails. The probe `probe/shell_clipboard.rs`
  (2026-11-28, Windows 11 26300) showed that it does **not** fail there: both
  the NULL owner and an owner window put and read back both formats.
  `put_files` still opens the clipboard with a hidden message-only window
  (class `STATIC`, parent `HWND_MESSAGE`, never shown, destroyed after
  `CloseClipboard`), as documented; the probe showed that the data stays
  after that window is destroyed, and PowerShell's `Get-Clipboard -Format
  FileDropList` reads the list back, a non-ASCII name included.
- **The app moves and deletes nothing.** A cut file stays where it is until
  the user pastes it; then the shell moves it. The search image of a
  find-by-image result can be copied but not cut ("the search image is
  kept"). A file that is unknown, deleted, missing or not on disk now is
  skipped ("not found"); with no file left the command fails and the
  clipboard is not touched.
- **The missing set.** After a cut the UI calls `sync_missing` when the
  window gets the focus again. It checks every present file of the result
  on disk; the ids that are gone go into a missing set beside the deleted
  set. `get_results` and `auto_select` treat missing files exactly like
  deleted ones (a group with fewer than 2 present members is left out;
  `queryFileId` becomes null when its group goes), but they are not in the
  undo history, and Undo does not touch the set. `delete_files` fails a
  missing id ("not found") without passing it to the shell, even if a file
  is back at that path. A completed scan clears the set with the deleted
  set. `sync_missing` rejects while a scan, a delete or an undo runs, and it
  stores nothing when the result changed or a delete started while it
  checked the disk.
- Tests never write the real clipboard: `Backend` takes the clipboard as a
  `FileClipboard` trait object (the app's is `ShellClipboard`, over
  `dupshell::put_files`), and `tests/backend.rs` uses a recording fake. The
  one real-clipboard unit test in dupshell is `#[ignore]`.

## 15. Permanent delete (`app::backend`, 2.4.0)

The Recycle Bin path (section 8) does not change: it never deletes
permanently by itself, and both of its pre-checks stay. For the files it
refuses, `delete_files_permanently` removes files from the disk:

- The same guards as `delete_files` (one shared check, `DeleteTargets`):
  rejected while a scan, a delete or an undo runs; unknown or already gone
  ids go to `failed`; the search image is refused ("the search image is
  kept"); a file whose size or modified time changed since the scan is
  refused ("changed since the scan").
- The removal is `std::fs::remove_file` on the recorded path (std adds the
  `\\?\` prefix itself for a long path). A read-only file is refused with
  the OS "Access is denied" error first, because `remove_file` on Windows
  removes a read-only file too; the attributes are never changed. A locked
  file fails with the OS message.
- No undo batch is made and the undo history is unchanged. The removed ids
  join the deleted set, so they leave the results like deleted files; a
  completed scan clears the set.
- The UI calls it only after its own danger confirm dialog (title "Delete
  permanently?", the focus on Cancel, no "do not ask again"). Entry points:
  the `#delete-perm-btn` button, the tile menu and Shift+Delete. When a
  normal Delete reports a Recycle Bin refusal, its notice adds "Use Delete
  permanently for these files."
