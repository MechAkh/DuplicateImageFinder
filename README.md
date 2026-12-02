# Duplicate Image Finder

Find duplicate and near-duplicate images across folders, review them group by
group, and move the copies you do not want to the Recycle Bin.

Windows 10/11 (x64) · version 2.4.0 · MIT licence

![Results view, dark theme, two duplicate groups](docs/screenshot.png)

## What it does

- **Finds exact and similar copies.** Byte-identical files are found even when
  the image cannot be decoded. Similar images are matched by appearance and by
  colour, so the same icon in red and in blue does not match. Rotated or
  mirrored copies can be matched too.
- **A detail check.** A copy with a small local difference, such as a
  watermark, logo or caption, no longer reads 100 %.
- **Find by image.** Give the app one image and some folders, and it lists the
  files that match that image.
- **Groups as contact sheets.** Each group wraps into rows, with the **Best**
  copy first. Best is the file that the **Keep:** rule keeps; change the rule
  and the groups show the new Best at once.
- **Fast selection.** **Auto-select** ticks every file except Best. **Select
  exact copies** ticks only the byte-identical copies and keeps one file of
  each identical set.
- **Safe delete with Undo.** Ticked files go to the Recycle Bin, and Undo puts
  them back where they were. **Delete permanently** is a separate command with
  a confirm dialog and no undo.
- **Copy and Cut to Explorer.** Right-click an image, choose **Copy** or
  **Cut**, and paste it in any Explorer window, on the desktop or in a file
  dialog.
- **Many formats.** JPEG, PNG, GIF, BMP, TIFF, WebP, TGA, PNM, ICO and QOI.
  HEIC/HEIF, AVIF, JPEG XL, JPEG XR and camera RAW work when the matching
  Windows codec is installed.

## Download and run

Download `DuplicateImageFinder.exe` from the
[Releases page](https://github.com/MechAkh/DuplicateImageFinder/releases/latest).

- The exe is a single file. Put it anywhere and double-click it. It needs no
  installer and no admin rights.
- The exe is unsigned, so SmartScreen may warn about an unknown publisher.
  Choose **More info**, then **Run anyway**.
- The app needs the **Microsoft Edge WebView2 Runtime**. Windows 11 includes
  it. On Windows 10 you may need to install it from Microsoft first.

You can also build the exe yourself; see [Build from source](#build-from-source).

## How to use it

1. **Add folders.** Click **Add folders** in the sidebar, or drag folders or
   files from Explorer onto the window.
2. **Set the options.** **Include subfolders**, **Use cache**, **Also match
   rotated or mirrored copies**, and **Min match** (70 % to 100 %, default
   90 %).
3. **Scan.** Click **Scan**. The progress shows the phase, the counts and the
   time left. **Cancel scan** keeps the previous results.
4. **Review.** Filter by path, sort the groups, and change the tile size.
   Double-click a tile, or press <kbd>Enter</kbd>, to open the large viewer;
   <kbd>C</kbd> compares a copy side by side with the Best copy.
5. **Select.** Tick tiles by hand (<kbd>Space</kbd>), or choose a **Keep:**
   rule and click **Auto-select**, or click **Select exact copies**.
6. **Delete.** Click **Delete** (or press <kbd>Delete</kbd>). After a
   confirmation, the ticked files go to the Recycle Bin.
7. **Undo if needed.** <kbd>Ctrl</kbd>+<kbd>Z</kbd> or **Undo** puts the last
   batch back. You can undo several batches, until the next completed scan or
   until the app closes.

To search for one image instead, choose **Find by image** at the top of the
sidebar, click **Choose image** (or drop an image on the window), add the
folders and click **Find matches**. The search image is never ticked and never
deleted.

The Keep rules are: Highest resolution, Lowest resolution, Largest file,
Smallest file, Newest, Oldest, and Prefer a folder.

## Safety

- **Recycle Bin by default.** **Delete** never deletes permanently. Undo
  restores the exact recycled item, not just a file with the same path.
- **Refused files.** The app refuses a file, leaves it untouched and shows the
  reason, when Windows would delete it permanently:
  - the drive has no Recycle Bin (network shares, many USB sticks);
  - the drive's bin is set to "Don't move files to the Recycle Bin";
  - the file is at least 90 % of the bin's maximum size.

  A file that changed (size or modified time) since the scan is refused too.
- **Delete permanently is separate.** Use **Delete permanently…** (the button
  beside Delete, the tile menu, or <kbd>Shift</kbd>+<kbd>Delete</kbd>) for
  files the Recycle Bin refuses. A warning always comes first, with the focus
  on Cancel. The files are removed from the disk and Undo cannot restore them.
  A read-only or locked file is left alone.
- **Copy and Cut move nothing in the app.** Explorer does the copy or the move
  when you paste. A move is not in the app's Undo; use
  <kbd>Ctrl</kbd>+<kbd>Z</kbd> in Explorer.
- **What the app never does:** it never deletes the search image in Find by
  image, never follows junctions or symbolic links, never scans
  `$RECYCLE.BIN` or `System Volume Information`, and never reads OneDrive
  "online-only" files (reading them would download them; they are skipped and
  counted).

## How matching works

Each file is read once. The app computes a content hash for exact copies, and
for decodable images a dHash, a pHash, a small colour grid and a small detail
grid. Two images match when both hashes are close, their colours are close,
and the detail check passes; the shown match is the lower of the hash match
and the detail match. Groups use complete linkage: every member of a group
matches every other member. For large libraries the app picks a faster search
method by a measured cost model. [docs/DESIGN.md](docs/DESIGN.md) has the
details and the measurements.

The detail check has limits. Watermarks and captions under about 0.5 % of the
image, and low-contrast text, often still read 99 to 100 %; a change of colour
only, or a patch with texture like its surroundings, can also go unseen.

Other limits: crops, heavy edits, large overlays and greyscale or recoloured
copies are not matched, and HEIC, AVIF, JPEG XL and RAW files match only as
exact copies when their Windows codec is not installed.

## Settings and data

The app keeps its data in `%LOCALAPPDATA%\DuplicateImageFinder\`:

| File                   | Contents                           |
|------------------------|------------------------------------|
| `settings.json`        | Settings                           |
| `fingerprints.sqlite3` | Fingerprint cache                  |
| `crash.log`            | Crash log, written only on a panic |

- The saved settings are the theme, the options, the sort order, the Keep rule
  and the tile size. The folder list is not saved.
- The cache is keyed by path, size and modified time, so a rescan
  fingerprints only the files that changed. It is safe to delete: a missing
  or broken cache only makes the next scan slower. **Clear** under Options
  empties it, and **Use cache** turns it off.
- The first scan after an update to 2.4.0 fingerprints every file again,
  because the cache needs the new detail grid.

## Build from source

You need:

- Rust (rustup) with the MSVC target;
- the Visual Studio C++ build tools.

Node is not needed. The UI is static HTML, CSS and JavaScript with no build
step.

Double-click `build.bat`, or run it from a Command Prompt in the project root:

```bat
build.bat
```

It runs this command with `CARGO_TARGET_DIR=target`, then copies the exe to
`dist\DuplicateImageFinder.exe`:

```bat
cargo build --release -p dupapp --bin DuplicateImageFinder
```

The script ends with a `pause`, so the window stays open until you press a
key.

Tests, lint and format, from the project root:

```powershell
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
```

The `dupshell` and `dupapp` tests move temporary files into the real Recycle
Bin and restore them.

To work on the UI without the backend, serve `ui\` with any static server and
open it with `?mock` in the query string, for example:

```powershell
py -3 -m http.server 5179 --directory ui
```

Then open `http://127.0.0.1:5179/?mock=results`.

## Project layout

| Folder              | Contents                                                        |
|---------------------|-----------------------------------------------------------------|
| `core\`             | `dupcore`: the engine, no GUI (discover, match, search, group, find by image, select, cache, settings) |
| `img\`              | `dupimg`: decoding, hashes, thumbnails                          |
| `shell\`            | `dupshell`: Recycle Bin, Explorer, clipboard                    |
| `app\`              | `dupapp`: the Tauri 2 app and its backend                       |
| `ui\`               | Static frontend (HTML, CSS, JavaScript)                         |
| `docs\`             | [DESIGN.md](docs/DESIGN.md) (design and measurements), [IPC.md](docs/IPC.md) (UI and backend contract) |
| `tools\make_icons\` | Renders the app icon                                            |
| `probe\`            | Probes and benchmarks                                           |

## Sibling app

[Duplicate Video Finder](https://github.com/MechAkh/DuplicateVideoFinder)
does the same for videos. The two apps share one UI; this one has a teal
accent, the video finder an indigo one.

History: this app replaces an earlier Python version.

## Licence

[MIT](LICENSE).
