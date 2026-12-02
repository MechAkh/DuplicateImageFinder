# CLAUDE.md

This file guides Claude Code when working in this repository.

> Duplicate Image Finder (Rust + Tauri 2, version 2.4.0). The UI is shared
> with the sibling app Duplicate Video Finder (see "App family").

## Commands

The toolchain is Rust (rustup) with the MSVC target and the Visual Studio
C++ build tools. Node is not needed: the UI is static HTML/CSS/JS with no
build step. Run all commands from the project root.

```bat
:: Release build: cargo build --release -p dupapp --bin DuplicateImageFinder
:: with CARGO_TARGET_DIR=target, then copies the exe to dist\. Ends with a pause.
build.bat
```

```powershell
# Tests: all crates, or one crate at a time
cargo test --workspace
cargo test -p dupcore     # 100 tests
cargo test -p dupimg      # 24 tests
cargo test -p dupshell    # 18 tests, 1 ignored (it writes the real clipboard)
cargo test -p dupapp      # 43 tests

# Lint and format
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all

# Smoke test of the built exe (dist\DuplicateImageFinder.exe); opens the
# app's window, so run it by hand
py -3 -B probe\app_smoke.py [--window-pos X,Y]

# UI without the backend (mock backend), then open http://127.0.0.1:5179/
py -3 -m http.server 5179 --directory ui
```

- The dupshell and dupapp tests move temporary files into the real Recycle
  Bin and restore them.
- The smoke test starts the exe with remote debugging on port 9341 at
  `--window-pos` (default `100,100`; the app then neither restores nor
  saves its window state), scans generated images, checks groups,
  thumbnails, delete and undo, then a find-by-image scan and copy/cut
  (it overwrites the clipboard and leaves one space on it), and saves
  `probe\out\app_smoke.png` and `probe\out\app_smoke_query.png`.
- The smoke test finds the UI by these stable DOM hooks; keep them when the
  UI changes: `#add-folders`, `#folder-list .folder`, `#scan-btn`,
  `#panel`, `#glist`, `section.group`, `.tile[data-id]`, `.tile .tick`,
  `#summary`, `#opt-transforms`, `#opt-threshold`, `#tile-size`,
  `#delete-btn`, `#undo-btn`, `#viewer`, `#fatal` (the error page),
  `#mode-dup`, `#mode-image`, `#query-slot`, `#pick-image`, `#clear-image`,
  `#keep-rule`, `#select-exact-btn`, `#delete-perm-btn`.
- Mock switches in the query string: `?mock=results,large,slow,none,fail,errors,cmderr,query,moved`
  and `groups=N` (`?mock=query` starts in find-by-image mode with a result;
  `?mock=query,none` shows its no-match state; `moved` makes
  `sync_missing` return the files of the last cut once). Inside the app the mock loads only with `?mock`; without
  the backend the app shows an error page.
- A test or probe must not open a window: a child program is started
  without one (`CREATE_NO_WINDOW` in Python). `cargo test` opens none. A
  manual run of the app, or of the smoke test, is up to the developer.

## Architecture

```
Cargo.toml          workspace: core, img, shell, app (version 2.4.0, edition 2024)
build.bat           release build → dist\DuplicateImageFinder.exe
core\   dupcore     engine, no GUI: discover, similarity, index (MIH/brute),
                    group, query (find by image), select (auto-select), cache
                    (SQLite), settings, scan
img\    dupimg      decode (WIC, jpeg-decoder, image), hashes, thumbnails
shell\  dupshell    Recycle Bin (IFileOperation, pre-check, restore),
                    Explorer reveal, open, clipboard (files for Paste in
                    Explorer)
app\    dupapp      Tauri 2 app: backend.rs (all logic, no Tauri types),
                    main.rs (commands, events, window), thumbproto.rs
                    (thumb:// protocol), fingerprint.rs, paths.rs (data
                    folder and its start-up migration), args.rs, crash.rs;
                    tests\backend.rs
ui\                 static frontend: index.html, css\tokens.css, css\app.css,
                    js\ (api, contextmenu, dialogs, dom, format, grouplist,
                    keyboard, layout, main, mock, panels, results, sidebar,
                    state, tile, viewer), assets\app-icon.svg
docs\               DESIGN.md, IPC.md, screenshot.png
tools\make_icons\   renders ui\assets\app-icon.svg to app\icons\ (own Cargo.lock)
probe\              probes and benchmarks
```

- `ui\js\api.js` is the adapter from `docs\IPC.md` to the shared view model
  of the UI. It keeps the rule that inside the app the mock loads only with
  `?mock`. `ui.js` and `util.js` of 2.0.0 are gone.

- **dupcore and dupimg do not depend on each other.** dupcore is pure
  logic and is tested with synthetic fingerprints; dupimg handles pixels
  and is tested with generated images. dupcore defines `Fingerprint`;
  dupimg produces the same fields in `dupimg::ImageFingerprint`. The app
  maps one to the other field by field in `app\src\fingerprint.rs`, and a
  test pins that mapping.
- dupapp is thin glue. `backend.rs` holds the logic and has no Tauri types,
  so `tests\backend.rs` can test it end to end (images to groups).
- **`docs\IPC.md` is the UI↔backend contract.** Change it first, then both
  sides (`app\` and `ui\`, including `ui\js\mock.js`).
- **`docs\DESIGN.md` is the design authority**, with the measured
  constants. When code and DESIGN.md disagree, fix one of them on purpose.
- Probes (`probe\`): `shell_recycle.rs` (Recycle Bin behaviour, cases 1–7,
  including the too-big file), `shell_clipboard.rs` (files on the clipboard,
  with and without an owner window), `shell_send2trash_v1.py` (the delete
  path of the earlier Python version, retired; needs the Send2Trash
  package),
  `img_probes\` (decoder speed and accuracy, colour gate calibration,
  codecs, `img_detail` for the detail check, output in
  `probe\out\detail\`),
  `core_bench_group\` (search and grouping benchmark), `app_make_images.rs`
  (test images for the smoke test), `app_smoke.py`.

## App family

The two apps share the UI code, the layout and the neutral tokens; only the
accent, the name, the icon glyph and the media-specific parts differ. A UI
change in one app is ported to the other in the same piece of work, or
recorded as a known difference in both CLAUDE.md files.

- The sibling is Duplicate Video Finder
  (https://github.com/MechAkh/DuplicateVideoFinder). This app's `ui\` is a
  port of its `ui\`, with this app's own adapter in `ui\js\api.js` over the
  unchanged `docs\IPC.md`. The accent here is teal (dark `#5CCBC2`, light
  `#0A756E`).
- Files identical in both apps today: `ui\js\state.js`, `format.js`,
  `contextmenu.js`, `dialogs.js`, `keyboard.js`.
- Known differences:
  - **Find by image** (2.2.0) exists only here: the mode control, the
    "Image" section of the sidebar, `pick_image` / `resolve_drop_image`, and
    the one-group result whose reference is the search image. The video
    finder has no such mode.
  - **Copy and cut files** (2.3.0) exist only here: the menu items
    "Copy" / "Cut", Ctrl+C / Ctrl+X on a tile, `copy_files` and
    `sync_missing`. All of it is in `results.js`, `viewer.js`, `api.js`
    and `mock.js`; no shared file changed.
  - **Best follows the Keep rule, Select exact copies and Delete
    permanently** (2.4.0) exist only here: `set_keep_rule`,
    `select_exact`, `delete_files_permanently`, the buttons
    `#select-exact-btn` and `#delete-perm-btn`, the menu item "Delete
    permanently…", Shift+Delete and the `.btn.danger-quiet` style. All of
    it is in `index.html`, `results.js`, `tile.js` (the Best tooltip),
    `api.js`, `mock.js` and the image-finder section of `app.css`; no
    shared file changed.
  - `grouplist.js`: 4 lines differ here. A group may carry optional
    `labels` (`title`, `count`, `keep`, `keepTitle`) from `api.js`, used for
    the "Matches for <name>" header. Without `labels` the file behaves as in
    the video finder, so the change can be copied there as it is.
  - `dom.js`: 5 more icons here (image, left, right, compare, equal).
  - `layout.js`: tile size 120..360, default 200; 4:3 thumbnails here, 16:9
    there.
  - `tokens.css`: the accent set only.
  - `app.css`: an "Image finder only" section appended here (frame,
    placeholder, Exact mark, turn chip, delete busy state, viewer, fatal
    page).
  - The media-specific files: `index.html`, `api.js`, `main.js`,
    `sidebar.js`, `panels.js`, `results.js`, `tile.js`, `viewer.js`,
    `mock.js`.

## Rules that must hold

- **Logic stays out of the GUI.** Engine logic goes in dupcore (GUI-free,
  tested with synthetic data); app logic goes in `backend.rs` (no Tauri
  types, tested by `tests\backend.rs`). `main.rs` and `ui\` are checked by
  the smoke test and by hand only, so logic put there goes untested.
- **Every fast path keeps its brute-force cross-check test.** The MIH index
  is checked against all-pairs search; do not weaken or delete that test.
  It is the only proof that MIH finds exactly the brute-force set.
- **The Recycle Bin path never deletes permanently by itself.**
  `delete_files` keeps the `PreDeleteItem` flag check **and** the
  bin-size/NukeOnDelete pre-check. The flag check alone misses a file that
  is too big for the bin, which Windows then deletes permanently (probe
  case 7). A permanent delete happens only through
  `delete_files_permanently`, which the UI calls only after its danger
  confirm dialog (focus on Cancel, no "do not ask again"). It has no undo,
  refuses the search image and a changed file like `delete_files`, and
  never clears a read-only attribute (DESIGN section 15).
- **Best is the copy the current Keep rule keeps.** The backend holds the
  current rule (`set_keep_rule`, `auto_select`); `present_view` builds
  every view from the stored result under it, ties go to the rank (never
  to the member order), and `auto_select` == every member but member 0 of
  that view (DESIGN section 7). Find by image: Best is the search image.
- **Undo restores the exact recorded `$R` item, never by path.** A restore
  by path can bring back an older recycled file with the same path (the
  bug of the earlier Python version).
- **Any change to fingerprint output bumps `dupimg::ALGO_VERSION`** (now 3,
  the detail grid): decode, orientation, grey base, hashes, colour grid,
  detail grid. The cache rejects rows from another version; without the
  bump it serves stale fingerprints.
- **The detail-check constants come from the detail probe** (floor 3.5,
  slope 3, scale 2; DESIGN sections 4 and 11). The detail grids stay out of
  the search's hot loop: they are read only after the hash and colour gates
  pass.
- **The colour-gate and search cost-model constants come from probes**
  (DESIGN sections 4, 5 and 11). Change them only with a new probe run, and
  update DESIGN.md with the new numbers.
- **The search image of a find-by-image scan is never deleted and never
  ticked.** `delete_files` refuses its id ("the search image is kept"),
  `auto_select` never returns it, and the UI gives its tile no tick box.
  Each file is compared with the search image only (linear, no MIH index);
  DESIGN section 13 and `docs\IPC.md` "Find by image".
- **Copy and cut move nothing in the app.** `copy_files` only puts the
  file list on the clipboard (`CF_HDROP` + `Preferred DropEffect`);
  Explorer does the copy or the move on Paste. The search image is never
  cut. Files that left the disk are found by `sync_missing` and left out
  like deleted files, without an undo entry (DESIGN section 14). No test
  in `cargo test` may write the real clipboard: it belongs to the person
  at the computer.
- **The scan uses the global rayon pool** (`ScanOptions.threads = None`).
  dupimg keeps one COM init and one WIC factory per worker thread, for the
  thread's life (DESIGN section 3).
- **Thumbnails render on the app's own 3-thread LIFO pool**, not the scan
  pool. Thumbnail URLs are `http://thumb.localhost/<scanId>/<fileId>?w=`
  and immutable. Scan ids are seeded from the launch time, so an old URL is
  never served from the WebView cache.
- **The cache and settings degrade silently.** A broken cache means "no
  cache", never a failed scan. Settings are parsed field by field and
  written atomically.
- **Results are a contact sheet that wraps, never a horizontal strip.** A
  large group is read by scrolling down.
- **Every code change ends with `build.bat` rebuilt.** Give the path of
  `dist\DuplicateImageFinder.exe` in the report.
- **The data folder carries the marker `app-data.json`.** At start-up,
  `AppPaths::prepare` moves foreign data (a folder without the marker: the
  retired Python version used the same folder name) to
  `DuplicateImageFinder.python-backup`, moves the 2.4.0 folder
  `DuplicateImageFinderV2` and the window state of the identifier
  `local.duplicateimagefinder.v2` into place, and never deletes anything
  (DESIGN section 12, "Data folder"). Its tests use temporary folders only.

## Traps

- `build.bat` uses `target\` and sets `CARGO_BUILD_JOBS=4` unless it is
  already set. A parallel build in another target dir (`target-*`, ignored
  by git) does not block it.
- A process started from the Claude desktop app may see a redirected
  (MSIX-virtualised) `%APPDATA%` or `%LOCALAPPDATA%`. That is expected; do
  not "fix" it in code.
- The smoke test closes the app with WM_CLOSE to the "Tauri Window" class
  window only. WM_CLOSE to tao's hidden "Tao Thread Event Target" window
  hangs the app.
- The smoke test uses the real `%LOCALAPPDATA%\DuplicateImageFinder`
  (settings and cache), and it refuses to run while the app is open (the
  app is single instance).
- `probe\img_probes` and `tools\make_icons` are separate cargo workspaces
  with their own lock files.
- The WIC codecs differ per PC: HEIF, AVIF, JPEG XL and RAW come from Store
  extensions. A test that needs one checks for it first (for example
  `heic_orientation_6_is_applied_exactly_once` in `img\src\wic.rs` looks
  for a WIC HEIF encoder) and prints "test skipped" and passes when it is
  missing. Run with `-- --nocapture` to see whether it really ran.
