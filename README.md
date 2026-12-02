# Duplicate Image Finder (V2)

Find duplicate and near-duplicate images across any number of folders,
review them group by group, mark the copies you do not want, and move them
to the **Recycle Bin**, and Undo puts the files back where they were.
Nothing is deleted permanently unless you choose **Delete permanently** and
confirm it.

V2 is a rewrite of the Python/Tk app in Rust and Tauri 2. It is one
standalone Windows `.exe` (Windows 10/11, x64), version 2.4.0.

![Results view, dark theme, two duplicate groups](docs/screenshot.png)

---

## What's new in 2.4.0

- **Best follows the Keep rule.** The **Best** copy of each group (the
  first tile) is now the file that the **Keep:** rule keeps. Change the
  rule and the groups show the new Best at once; your ticks stay as they
  are. **Auto-select** ticks every file except Best.
- **Select exact copies.** A new button beside Auto-select ticks only the
  byte-identical copies and keeps one file of each identical set (Best,
  when it is in the set). It also works in **Find by image**, where it
  never ticks the search image.
- **Delete permanently.** For files that cannot go to the Recycle Bin:
  **Delete permanently…** in the action bar, in the tile menu, or
  <kbd>Shift</kbd>+<kbd>Delete</kbd>. A warning always comes first (the
  focus is on Cancel). The files are removed from the disk and **Undo
  cannot restore them**. A read-only or locked file is left alone.

## What's new in 2.3.0

**Copy and cut images to paste in Explorer.** In the results of both
modes, right-click an image and choose **Copy** or **Cut**, then paste in
any Explorer window, on the desktop or in a file dialog.

- A right click on a **ticked** image acts on every ticked image (the menu
  says "Copy 5 files"). A right click on an image that is not ticked acts
  on that image only.
- <kbd>Ctrl</kbd>+<kbd>C</kbd> and <kbd>Ctrl</kbd>+<kbd>X</kbd> do the
  same for the focused image. In the large viewer,
  <kbd>Ctrl</kbd>+<kbd>C</kbd> copies the image shown.
- **Copy** leaves the files where they are. **Cut** moves them when you
  paste: until then nothing happens to them. After the paste, the moved
  files leave the list when you come back to the app.
- The app itself moves and deletes nothing here; Explorer does the copy
  or the move. A move is not in the app's Undo (use
  <kbd>Ctrl</kbd>+<kbd>Z</kbd> in Explorer).
- In **Find by image**, the search image can be copied but not cut.

## What's new in 2.2.0

**Find by image.** Give the app one image and some folders, and it lists
the files in those folders that match that image.

- At the top of the sidebar, choose **Find by image** in place of **Find
  duplicates**.
- Under **Image**, click **Choose image**, or drop an image file onto the
  window. A preview, the name and the folder are shown; **Change** and
  **Remove** are next to it.
- Add the folders to search, as for a duplicate scan. The options
  (subfolders, cache, rotated or mirrored copies, **Min match**) apply in
  the same way.
- Click **Find matches**. The result is one group, **Matches for
  \<name\>**: the search image first, then the matches from the best match
  down, each with its match in percent, an **Exact** mark for a
  byte-identical copy, and the turn of a rotated or mirrored copy.
- The matches can be ticked, deleted to the Recycle Bin and restored with
  Undo as usual. The search image itself has no tick box and is never
  deleted, also when it lies inside one of the folders.
- Each file is compared with the search image only, so the matches need not
  look alike among themselves. If the search image cannot be decoded, only
  byte-identical copies are found, and the error list says so.

## What's new in 2.1.0

The app now shares its UI with Duplicate Video Finder V2. The matching, the
Recycle Bin handling and the backend did not change.

- **A new look.** The layout, controls and type of the video finder, with a
  teal accent. A new icon: two overlapping cards, the front one teal, with a
  photo glyph.
- **Everything in the sidebar.** Folders, Options (with the cache size and
  **Clear**), the theme at the foot and the **Scan** button. The Settings
  pop-up is gone.
- **Toolbar.** A summary line, a path filter, the sort order (now with
  **Lowest match**, which lists the loosest groups first) and a **tile
  size** slider.
- **Action bar.** **Keep** rule and **Auto-select**, **Select all**,
  **Clear**, **Undo** and **Delete**. Files that are refused or fail are
  listed with their reasons.
- **Tiles.** Each image is fitted in a 4:3 frame, with chips for Best,
  Exact copy, Similar N % and the turn of a rotated or mirrored copy.
- **Viewer.** A copy opens side by side with the best copy;
  <kbd>C</kbd> toggles the compare.
- **Context menu and keys.** More keyboard moves in the contact sheet
  (rows, groups, pages), and **Tick**/**Untick** in the menu.

---

## What's new in V2

- A new UI with dark and light themes (or follow the system). Each group is
  a contact sheet that wraps into rows, with the best copy first.
- Colour-aware matching: two images must also have similar colours, so the
  same icon in red and in blue, or a black and a white image, no longer
  match.
- Optional matching of rotated or mirrored copies (all 8 turns and flips).
- Exact copies are found even when the image cannot be decoded, by a
  content hash of the file bytes.
- Safe Recycle Bin handling: a file that Windows would delete permanently is
  refused and left untouched, and Undo restores the exact recycled item.
- Faster comparing for large libraries, with a search method chosen by a
  measured cost model.
- HEIC/HEIF, AVIF, JPEG XL, JPEG XR and camera RAW through Windows Imaging
  Component, when the matching Windows codec is installed.

---

## Install

### Option A: download the `.exe`

Download `DuplicateImageFinderV2.exe` from the
[latest release](https://github.com/MechAkh/DuplicateImageFinderV2/releases/latest).

The exe is a single file. Put it anywhere and double-click it. It needs no
installer and no admin rights. The exe is unsigned, so SmartScreen may warn
about an unknown publisher: choose **More info**, then **Run anyway**.

The app needs the **Microsoft Edge WebView2 Runtime**. Windows 11 includes
it. On Windows 10 you may need to install it from Microsoft first.

### Option B: build it

See the next section. The result is `dist\DuplicateImageFinderV2.exe`
(16,677,376 bytes).

---

## Build the exe yourself

You need:

- Rust (rustup) with the MSVC target.
- The Visual Studio C++ build tools.

Node is **not** needed. The UI is static HTML, CSS and JavaScript with no
build step.

Double-click `build.bat`, or run it from a Command Prompt in the project
root:

```bat
build.bat
```

It runs this command with `CARGO_TARGET_DIR=target`, then copies the exe to
`dist\`:

```bat
cargo build --release -p dupapp --bin DuplicateImageFinderV2
```

The script ends with a `pause`, so the window stays open until you press a
key. The result:

```
dist\DuplicateImageFinderV2.exe
```

---

## How to use it

### 1. Choose folders

The sidebar on the left holds the folders, the options, the theme and the
**Scan** button. Its top shows the app name and version.

Click **Add folders**, or drag folders or files from Explorer onto the
window. A dropped file adds the folder that holds it. To remove a folder
from the list, select it and click **Remove**, or press <kbd>Delete</kbd>
or <kbd>Backspace</kbd>. The folder list is not saved between launches.

Options:

- **Include subfolders**: scan the folders recursively.
- **Use cache**: on by default. The line shows the number of files in the
  cache and its size; **Clear** empties it. See
  [Scan cache and settings](#scan-cache-and-settings).
- **Also match rotated or mirrored copies**: off by default.
- **Min match**: a slider from 70 % to 100 % (default 90 %). A one-line
  hint says what each level finds. It applies to the next scan: when the
  results shown used another level, the hint says so.

The theme (**Dark**, **Light** or **System**) is at the foot of the
sidebar, above **Scan**.

Click **Scan**. The progress shows the phase (finding images,
fingerprinting, comparing, grouping), the counts, the speed, the files from
the cache and the time left. During a scan the button becomes **Cancel
scan**. A cancelled scan keeps the previous results and says so in a short
notice. A failed scan keeps them too and shows the error.

Files the scan cannot read are counted under **Unreadable files**, with
**Show list** for the paths and reasons.

### 2. Review results

The toolbar above the groups shows a summary: the number of groups, the
duplicates and the reclaimable space. When files could not be read, an
**N unreadable files** link opens their list. Online-only cloud files that
were skipped are counted too.

- **Filter by path**: type in the box (<kbd>Ctrl</kbd>+<kbd>F</kbd>);
  <kbd>Esc</kbd> clears it.
- **Sort**: Most space, Most files, Lowest match (the loosest groups
  first), Path.
- **Tile size**: a slider for the tile width, 120 to 360 px. It is saved
  with the settings.

Each group is a card. Its images wrap into rows, like a contact sheet; a
large group is read by scrolling down, never sideways. The copy that the
**Keep:** rule keeps is first and has a **Best** chip. The other copies show **Exact copy** (with
an "=" mark; the bytes are identical) or **Similar N %**. A rotated or
mirrored copy has a chip that says how it is turned. Each image is fitted
in a 4:3 frame; the caption shows the file name, folder, size, date,
resolution and format. A file that cannot be decoded shows a placeholder
with its format name.

Click a tile to focus it. Right-click a tile (or press the context-menu
key, or <kbd>Shift</kbd>+<kbd>F10</kbd>) for: **View larger**, **Open**,
**Show in Explorer**, **Copy path**, **Copy**, **Cut**, **Keep this one**,
**Tick** or **Untick**, and **Delete permanently…**.

**View larger**, <kbd>Enter</kbd> or a double-click opens the large viewer.
For a copy that is not the best one, it opens side by side with the best
copy; <kbd>C</kbd> toggles the compare. <kbd>Left</kbd> and
<kbd>Right</kbd> step through the group, <kbd>Space</kbd> ticks the image,
and <kbd>Esc</kbd> closes the viewer.

### 3. Select what to delete

Tick the box on a tile, or press <kbd>Space</kbd> on the focused tile.

Per group, in the group header:

- **Keep best only** ticks every copy except the best one.
- **Clear** removes the ticks of that group.

For all groups, use the action bar: choose a rule under **Keep:** and click
**Auto-select**. It ticks every copy except one keeper per group:

| Keep rule           | Keeps in each group                      |
|---------------------|------------------------------------------|
| Highest resolution  | the file with the highest resolution     |
| Lowest resolution   | the file with the lowest resolution      |
| Largest file        | the largest file                         |
| Smallest file       | the smallest file                        |
| Newest              | the newest file                          |
| Oldest              | the oldest file                          |
| Prefer a folder…    | a file inside the folder you choose      |

Auto-select always keeps one file per group: the **Best** copy. The rule
also chooses Best, so a change of the rule shows the new Best at once
(ties go to the highest resolution, then the largest file, then the path).

**Select exact copies** ticks only byte-identical copies and keeps one
file of each identical set.

The action bar also has **Select all** (every copy except the first of each
group), **Clear** (all ticks) and the selection summary (the number of
ticked files and their size).

### 4. Delete and undo

**Delete** in the action bar (or the <kbd>Delete</kbd> key) moves the
ticked files to the Recycle Bin, after a confirmation. It never deletes
permanently. While a large delete runs, the button shows
that it is busy. Files that are refused or fail stay in place and ticked,
and the notice lists each one with its reason.

**Undo** (<kbd>Ctrl</kbd>+<kbd>Z</kbd>, or the Undo button) puts the last
batch back in its original place. You can undo several batches, one after
the other. The undo history lasts until the next completed scan, or until
the app closes. After that, the files stay in the Recycle Bin, and you can
restore them from Windows.

The app **refuses** a file, leaves it untouched and shows the reason, when
Windows would delete it permanently:

- the drive has no Recycle Bin (network shares, many USB sticks);
- the drive's bin is set to "Don't move files to the Recycle Bin";
- the file is at least 90 % of the bin's maximum size.

A file that changed (size or modified time) since the scan is refused too.

For a file that the Recycle Bin refuses, use **Delete permanently…** (the
button beside Delete, the tile menu, or <kbd>Shift</kbd>+<kbd>Delete</kbd>).
It asks first, removes the files from the disk, and has **no undo**. A
read-only or locked file stays in place and the notice says why.

### Keyboard

In the contact sheet:

| Key                                   | Action                                        |
|---------------------------------------|-----------------------------------------------|
| Arrow keys                            | Move between tiles; across rows and into the next or previous group |
| <kbd>Home</kbd> / <kbd>End</kbd>       | First / last tile of the group                |
| <kbd>PageUp</kbd> / <kbd>PageDown</kbd> | Previous / next group                       |
| <kbd>Ctrl</kbd>+<kbd>Home</kbd> / <kbd>Ctrl</kbd>+<kbd>End</kbd> | First / last tile of all groups |
| <kbd>Space</kbd>                      | Tick or untick the focused tile               |
| <kbd>Enter</kbd>                      | Open the large viewer                         |
| Context-menu key, <kbd>Shift</kbd>+<kbd>F10</kbd> | Tile menu                         |

Anywhere in the window:

| Key                                   | Action                                        |
|---------------------------------------|-----------------------------------------------|
| <kbd>Ctrl</kbd>+<kbd>F</kbd>           | Jump to the path filter                       |
| <kbd>Esc</kbd> (in the filter)         | Clear the filter                              |
| <kbd>Delete</kbd>                     | Delete the ticked files to the Recycle Bin (not in a text field or the folder list) |
| <kbd>Shift</kbd>+<kbd>Delete</kbd>     | Delete the ticked files permanently, after a warning; no undo |
| <kbd>Ctrl</kbd>+<kbd>Z</kbd>           | Undo the last delete (not in a text field)    |
| <kbd>Delete</kbd> / <kbd>Backspace</kbd> (folder list) | Remove the selected folder   |

In the viewer:

| Key                                   | Action                                        |
|---------------------------------------|-----------------------------------------------|
| <kbd>Left</kbd> / <kbd>Right</kbd>     | Previous / next image in the group            |
| <kbd>Space</kbd>                      | Tick or untick the image                      |
| <kbd>C</kbd>                          | Toggle the side-by-side compare with the best copy |
| <kbd>Esc</kbd>                        | Close the viewer                              |

### Other behaviour

- A cancelled scan keeps the previous results (a short notice says that
  nothing was changed). A failed scan keeps them too and shows the error.
- Only one copy of the app runs. A second launch brings the open window to
  the front.
- The window size, position and maximised state are remembered.

---

## How detection works

This is a summary. [docs/DESIGN.md](docs/DESIGN.md) has the details and the
measurements.

**Discovery.** The app walks the folders without following junctions or
symbolic links. It skips `$RECYCLE.BIN` and `System Volume Information`.
OneDrive "online-only" files are skipped and counted, because reading them
would download them.

Formats decoded natively: JPEG, PNG, GIF, BMP, TIFF, WebP, TGA, PNM, ICO,
QOI. Through Windows Imaging Component, when the matching Windows codec is
installed: HEIC/HEIF/AVIF, JPEG XL, JPEG XR and camera RAW.

**Fingerprint.** Each file is read once. From the bytes the app computes:

- a BLAKE3 content hash, for exact copies (this works even when the image
  cannot be decoded);
- a reduced-size decode, with the shortest side at least 256 px (JPEG goes
  through WIC's codec at its DCT scale);
- the EXIF orientation, applied (for the HEIF family, the container
  rotation, applied once);
- a 32×32 grey base;
- a dHash and a pHash, 64 bits each;
- a 4×4 RGB colour grid;
- the hashes of all 8 rotations and mirrorings;
- a 16×16 grey detail grid.

**Pair test.** Two images match when both hashes are within
`round(64 × (1 − m/100))` bits of each other (6 bits at 90 %), **and** their
colour grids are within `0.03 + (100 − m) × 0.002` (0.05 at 90 %, range
0.03–0.09). Here `m` is the minimum match. The colour gate is new in V2.
A **detail check** then compares the detail grids: a copy with a
watermark, logo or caption of about 1 % of the image or more reads below
100 % in almost every case measured (DESIGN.md sections 4 and 11);
the shown match is the lower of the hash match and the detail match. The
first scan after this update fingerprints every file again, because the
cache needs the new grid.

**Candidate search.** Brute force with hardware POPCNT, or multi-index
hashing when a measured cost model says it is cheaper (high minimum match,
large libraries). Measured search times at 200,000 images (DESIGN.md
section 5):

| Min match | Rotated/mirrored | Brute force | Multi-index | Chosen |
|---|---|---|---|---|
| 90 | off | 3.3 s | 4.3 s | brute force |
| 90 | on | 13.4 s | 63 s | brute force |
| 95 | off / on | 2.8 / 10.3 s | 0.22 / 1.1 s | multi-index |
| 98 | off / on | 2.3 / 10.6 s | 0.20 / 0.18 s | multi-index |
| 100 | off / on | 2.5 / 12.2 s | 0.03 / 0.26 s | multi-index |

**Grouping.** Complete linkage: every member of a group must match every
other member. V1 chained A≈B≈C into one group even when A and C differ.

**Speed.** A first scan (no cache) of 500 JPEGs of 12 MP plus 50 PNGs runs
at 360 files/s, against V1's 350 (1.03×), while V2 computes more per file.
A rescan reads the cache.

---

## Scan cache and settings

The app keeps its data in `%LOCALAPPDATA%\DuplicateImageFinderV2\`:

| File                  | Contents                                      |
|-----------------------|-----------------------------------------------|
| `settings.json`       | Settings                                      |
| `fingerprints.sqlite3`| Fingerprint cache                             |
| `crash.log`           | Crash log, written only on a panic            |

The cache is an SQLite database keyed by path, size and modified time. A
rescan fingerprints only the files that changed. If the cache is broken,
the app ignores it and scans without it. A change to the fingerprint
algorithm (`ALGO_VERSION`, now 2) makes the old rows invalid.

To scan without the cache, untick **Use cache** under Options (the choice
is saved with the other settings). The same line shows the number of files
in the cache and its size, and **Clear** empties it.

The theme, Dark (default), Light or System, is set at the foot of the
sidebar. The other saved settings are the options, the sort order, the
Keep rule and the tile size.

---

## Changes from V1

These V1 bugs are fixed in V2:

1. **Permanent deletes.** V1 used Send2Trash with no-confirm flags. On a
   drive without a Recycle Bin, and for a file too big for the bin, Windows
   then deletes permanently without asking. A probe proved the too-big case
   on C:. V2 refuses those files.
2. **Undo by path.** V1 restored by original path only, so an older
   recycled file with the same path could come back too. V2 restores the
   exact recycled item and leaves no ghost entry in the bin.
3. **Recycle Bin scanned.** Scanning a drive root walked into
   `$RECYCLE.BIN`, so deleted files came back as "duplicates".
4. **OneDrive downloads.** Online-only files were read, which downloaded
   them.
5. **Chained groups.** Grouping (union-find) chained dissimilar images
   together.
6. **Greyscale only.** Hashing ignored colour, so recoloured graphics and
   flat images of different colours (black vs white) matched.
7. **Undecodable files dropped.** Files the decoder could not open were
   dropped, so two byte-identical copies of, for example, a HEIC were never
   found.
8. **Stale cache use time.** The cache never refreshed its "last used" time
   on a hit.
9. **Double reads.** Each file was read twice (once more for MD5), and every
   file path was resolved separately.

---

## Limitations

- Windows only (Recycle Bin, Explorer and WIC are Windows APIs).
- HEIC, AVIF, JPEG XL and RAW decode only with the Windows codec installed.
  Without it, those files match only as exact copies, and show a
  placeholder tile.
- HEIC rotation was tested with a file written by Windows' own HEIF
  encoder, not with real phone photos.
- Matching is by appearance hashes, not by content: crops, heavy edits,
  large overlays or watermarks, and greyscale or recoloured copies are not
  matched (the colour gate keeps a greyscale copy out on purpose).
- A truncated JPEG still decodes (the missing part is grey), so it may or
  may not match its complete original.
- Very flat or near-uniform images have noisy perceptual hashes; for them
  the colour gate does most of the work.
- Greedy complete-linkage grouping: in a chain A≈B≈C where A and C differ,
  C may end up in another group or in none.
- Files on drives without a Recycle Bin, or too big for it, are refused and
  must be deleted by hand.
- When the Recycle Bin is full, Windows removes its oldest items, so Undo of
  an older batch can report "no longer in the Recycle Bin".
- Delete takes about 8 ms per file and Undo about 13 ms per file (thousands
  of files take tens of seconds).
- The undo history is in memory only; it ends when the app closes.
- With very large results (around 60,000 files at large tile sizes) the
  result list can reach the WebView's maximum element height, and the end
  of the list may not show.
- Online-only cloud files are skipped, not scanned.
- Junctions and symbolic links are not followed.
- "Open" and "Show in Explorer" are tested by hand only; the automatic
  tests cover the Explorer command line, not a real Explorer window.
- A first scan is only a little faster than V1, because decoding JPEGs
  dominates; the large gains are in comparing (large libraries), the cache,
  and the UI.

---

## Project layout

```
Cargo.toml          workspace: core, img, shell, app (version 2.4.0, edition 2024)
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
ui\                 static frontend: index.html, css\ (tokens, app),
                    js\ (api, contextmenu, dialogs, dom, format, grouplist,
                    keyboard, layout, main, mock, panels, results, sidebar,
                    state, tile, viewer), assets\app-icon.svg
docs\               DESIGN.md, IPC.md, screenshot.png
tools\make_icons\   renders ui\assets\app-icon.svg to app\icons\ (own Cargo.lock)
probe\              probes and benchmarks
```

`docs\DESIGN.md` describes the design and its measurements. `docs\IPC.md`
is the contract between the UI and the backend. The UI is a port of
Duplicate Video Finder V2's UI; `ui\js\api.js` adapts `docs\IPC.md` to it.

Probes in `probe\`:

| Probe                    | What it checks                                            |
|--------------------------|-----------------------------------------------------------|
| `shell_recycle.rs`       | Recycle Bin behaviour, cases 1–7, including the too-big file |
| `shell_send2trash_v1.py` | V1's delete path                                          |
| `img_probes\`            | Its own cargo workspace: decoder speed and accuracy, colour gate calibration, codecs |
| `img_throughput_v1.py`   | V2 vs V1 speed (needs V1's `.venv`)                       |
| `core_bench_group\`      | Search and grouping benchmark                             |
| `app_make_images.rs`     | Test images for the smoke test                            |
| `app_smoke.py`           | Smoke test of the built exe                               |

## Development

Run these from the project root.

### Tests

All crates:

```powershell
cargo test --workspace
```

One crate at a time:

```powershell
cargo test -p dupcore   # 66 tests
cargo test -p dupimg    # 24 tests
cargo test -p dupshell  # 11 tests
cargo test -p dupapp    # 13 tests
```

The `dupshell` and `dupapp` tests move temporary files into the real
Recycle Bin and restore them.

### Lint and format

```powershell
cargo clippy --workspace --all-targets -- -D warnings
```

```powershell
cargo fmt --all
```

### Smoke test of the built exe

```powershell
py -3 -B probe\app_smoke.py
```

It starts the exe with remote debugging on port 9341 at
`--window-pos=2700,120`, scans generated images, and checks the groups,
thumbnails, delete and undo. It saves a screenshot to
`probe\out\app_smoke.png`.

It uses the real `%LOCALAPPDATA%\DuplicateImageFinderV2` (settings and
cache). It does not run while the app is already open, because only one
copy of the app runs at a time.

### UI without the backend

Serve `ui\` with any static server, for example:

```powershell
py -3 -m http.server 5179 --directory ui
```

Then open `http://127.0.0.1:5179/`. The UI runs on a mock backend. Mock
switches go in the query string: `?mock=results,large,slow,none,fail,errors,cmderr`
and `groups=N`.

Inside the app, the mock loads only when `?mock` is given. Without the
backend, the app shows an error page.

---

## License

[MIT](LICENSE). Copyright holder: MechAkh.
