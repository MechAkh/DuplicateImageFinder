# CLAUDE.md

This file guides Claude Code when working in this repository.

> Cross-project conventions and machine facts shared with the sibling
> projects live in the parent folder's `..\CLAUDE.md`, not here. This file
> covers only what is specific to **this** project: Duplicate Image Finder
> V2 (Rust + Tauri 2, version 2.0.0). V1 is `..\DuplicateImageFinder`
> (Python + Tk).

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
cargo test -p dupcore     # 66 tests
cargo test -p dupimg      # 24 tests
cargo test -p dupshell    # 11 tests
cargo test -p dupapp      # 13 tests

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
  thumbnails, delete and undo, and saves `probe\out\app_smoke.png`.
- Mock switches in the query string: `?mock=results,large,slow,none,fail,errors,cmderr`
  and `groups=N`. Inside the app the mock loads only with `?mock`; without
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
Cargo.toml          workspace: core, img, shell, app (version 2.0.0, edition 2024)
build.bat           release build → dist\DuplicateImageFinderV2.exe
core\   dupcore     engine, no GUI: discover, similarity, index (MIH/brute),
                    group, select (auto-select), cache (SQLite), settings, scan
img\    dupimg      decode (WIC, jpeg-decoder, image), hashes, thumbnails
shell\  dupshell    Recycle Bin (IFileOperation, pre-check, restore),
                    Explorer reveal, open
app\    dupapp      Tauri 2 app: backend.rs (all logic, no Tauri types),
                    main.rs (commands, events, window), thumbproto.rs
                    (thumb:// protocol), fingerprint.rs, paths.rs, args.rs,
                    crash.rs; tests\backend.rs
ui\                 static frontend: index.html, css\app.css, js\ (main, api,
                    results, viewer, ui, util, mock), assets\app-icon.svg
docs\               DESIGN.md, IPC.md, screenshot.png
tools\make_icons\   renders ui\assets\app-icon.svg to app\icons\ (own Cargo.lock)
probe\              probes and benchmarks
```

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
