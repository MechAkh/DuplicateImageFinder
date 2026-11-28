# CLAUDE.md

This file guides Claude Code when working in this repository.

> Cross-project conventions and machine facts shared with the sibling
> projects live in the parent folder's `..\CLAUDE.md`, not here. This file
> covers only what is specific to **this** project: Duplicate Image Finder
> V2 (Rust + Tauri 2, version 2.2.0). V1 is `..\DuplicateImageFinder`
> (Python + Tk). The UI is shared with `..\DuplicateVideoFinderV2` (see
> "App family").

## Commands

The toolchain is Rust (rustup) with the MSVC target and the Visual Studio
C++ build tools. Node is not needed: the UI is static HTML/CSS/JS with no
build step. Run all commands from the project root.

```bat
:: Release build: cargo build --release -p dupapp --bin DuplicateImageFinderV2
:: with CARGO_TARGET_DIR=target, then copies the exe to dist\. Ends with a pause.
build.bat
```

```powershell
# Tests: all crates, or one crate at a time
cargo test --workspace
cargo test -p dupcore     # 83 tests
cargo test -p dupimg      # 24 tests
cargo test -p dupshell    # 11 tests
cargo test -p dupapp      # 16 tests

# Lint and format
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all

# Smoke test of the built exe (dist\DuplicateImageFinderV2.exe)
py -3 -B probe\app_smoke.py

# UI without the backend (mock backend), then open http://127.0.0.1:5179/
py -3 -m http.server 5179 --directory ui
```

- The dupshell and dupapp tests move temporary files into the real Recycle
  Bin and restore them.
- The smoke test starts the exe with remote debugging on port 9341 at
  `--window-pos=2700,120`, scans generated images, checks groups,
  thumbnails, delete and undo, then a find-by-image scan, and saves
  `probe\out\app_smoke.png` and `probe\out\app_smoke_query.png`.
- The smoke test finds the UI by these stable DOM hooks; keep them when the
  UI changes: `#add-folders`, `#folder-list .folder`, `#scan-btn`,
  `#panel`, `#glist`, `section.group`, `.tile[data-id]`, `.tile .tick`,
  `#summary`, `#opt-transforms`, `#opt-threshold`, `#tile-size`,
  `#delete-btn`, `#undo-btn`, `#viewer`, `#fatal` (the error page),
  `#mode-dup`, `#mode-image`, `#query-slot`, `#pick-image`, `#clear-image`.
- Mock switches in the query string: `?mock=results,large,slow,none,fail,errors,cmderr,query`
  and `groups=N` (`?mock=query` starts in find-by-image mode with a result;
  `?mock=query,none` shows its no-match state). Inside the app the mock loads only with `?mock`; without
  the backend the app shows an error page.
- On this PC, run every test suite, and anything that starts programs,
  through the window guard:

  ```powershell
  py -3 -B $env:USERPROFILE\.claude\tools\window_guard.py -- <command>
  ```

- Start app windows only at `--window-pos=2700,120` or further right (the
  internal display).

## Architecture

```
Cargo.toml          workspace: core, img, shell, app (version 2.2.0, edition 2024)
build.bat           release build → dist\DuplicateImageFinderV2.exe
core\   dupcore     engine, no GUI: discover, similarity, index (MIH/brute),
                    group, query (find by image), select (auto-select), cache
                    (SQLite), settings, scan
img\    dupimg      decode (WIC, jpeg-decoder, image), hashes, thumbnails
shell\  dupshell    Recycle Bin (IFileOperation, pre-check, restore),
                    Explorer reveal, open
app\    dupapp      Tauri 2 app: backend.rs (all logic, no Tauri types),
                    main.rs (commands, events, window), thumbproto.rs
                    (thumb:// protocol), fingerprint.rs, paths.rs, args.rs,
                    crash.rs; tests\backend.rs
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
  including the too-big file), `shell_send2trash_v1.py` (V1's delete path),
  `img_probes\` (decoder speed and accuracy, colour gate calibration,
  codecs), `img_throughput_v1.py` (V2 vs V1 speed, needs V1's `.venv`),
  `core_bench_group\` (search and grouping benchmark), `app_make_images.rs`
  (test images for the smoke test), `app_smoke.py`.

## App family

The two apps share the UI code, the layout and the neutral tokens; only the
accent, the name, the icon glyph and the media-specific parts differ. A UI
change in one app is ported to the other in the same piece of work, or
recorded as a known difference in both CLAUDE.md files.

- The sibling is `..\DuplicateVideoFinderV2`. This app's `ui\` is a port of
  its `ui\`, with this app's own adapter in `ui\js\api.js` over the
  unchanged `docs\IPC.md`. The accent here is teal (dark `#5CCBC2`, light
  `#0A756E`).
- Files identical in both apps today: `ui\js\state.js`, `format.js`,
  `contextmenu.js`, `dialogs.js`, `keyboard.js`.
- Known differences:
  - **Find by image** (2.2.0) exists only here: the mode control, the
    "Image" section of the sidebar, `pick_image` / `resolve_drop_image`, and
    the one-group result whose reference is the search image. The video
    finder has no such mode.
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
- **Deletion is Recycle Bin only.** The `PreDeleteItem` flag check **and**
  the bin-size/NukeOnDelete pre-check both stay. The flag check alone
  misses a file that is too big for the bin, which Windows then deletes
  permanently (probe case 7).
- **Undo restores the exact recorded `$R` item, never by path.** A restore
  by path can bring back an older recycled file with the same path (V1's
  bug).
- **Any change to fingerprint output bumps `dupimg::ALGO_VERSION`** (now 2):
  decode, orientation, grey base, hashes, colour grid. The cache rejects
  rows from another version; without the bump it serves stale fingerprints.
- **The colour-gate and search cost-model constants come from probes**
  (DESIGN sections 4, 5 and 11). Change them only with a new probe run, and
  update DESIGN.md with the new numbers.
- **The search image of a find-by-image scan is never deleted and never
  ticked.** `delete_files` refuses its id ("the search image is kept"),
  `auto_select` never returns it, and the UI gives its tile no tick box.
  Each file is compared with the search image only (linear, no MIH index);
  DESIGN section 13 and `docs\IPC.md` "Find by image".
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
  large group is read by scrolling down (house rule of the parent folder).
- **Every code change ends with `build.bat` rebuilt** (house rule of the
  parent folder). Give the path of `dist\DuplicateImageFinderV2.exe` in the
  report.

## Traps

- Agents that worked in parallel each used their own target dir
  (`target-core`, `target-img`, `target-shell`); `build.bat` uses
  `target\`. Set `CARGO_BUILD_JOBS=4` on this PC.
- A process started from the Claude desktop app may see a redirected
  (MSIX-virtualised) `%APPDATA%` or `%LOCALAPPDATA%`. That is expected; do
  not "fix" it in code.
- The smoke test closes the app with WM_CLOSE to the "Tauri Window" class
  window only. WM_CLOSE to tao's hidden "Tao Thread Event Target" window
  hangs the app.
- The smoke test uses the real `%LOCALAPPDATA%\DuplicateImageFinderV2`
  (settings and cache), and it refuses to run while the app is open (the
  app is single instance).
- `probe\img_probes` and `tools\make_icons` are separate cargo workspaces
  with their own lock files.
- The WIC codecs differ per PC: HEIF, AVIF, JPEG XL and RAW come from Store
  extensions. A test that needs one checks for it first (for example
  `heic_orientation_6_is_applied_exactly_once` in `img\src\wic.rs` looks
  for a WIC HEIF encoder) and prints "test skipped" and passes when it is
  missing. Run with `-- --nocapture` to see whether it really ran.
