//! Files on the Windows clipboard, for Paste in Explorer (DESIGN section 14).
//!
//! The clipboard gets the shell's own formats: `CF_HDROP` (a `DROPFILES`
//! header and the paths) and the registered format `Preferred DropEffect`
//! (copy, or move for a cut). This module moves and deletes nothing: the
//! shell does the copy or the move when the user pastes.
//!
//! The byte layout is built and parsed by pure functions, tested without the
//! clipboard. [`put_files`] and [`read_files`] use the real clipboard; no
//! `cargo test` calls them (the user's clipboard is not a test fixture). The
//! probe `probe/shell_clipboard.rs` checks them against the real clipboard.

use std::path::{Path, PathBuf};

/// `DROPEFFECT_COPY`.
pub const DROPEFFECT_COPY: u32 = 1;
/// `DROPEFFECT_MOVE`.
pub const DROPEFFECT_MOVE: u32 = 2;

/// The size of `DROPFILES`: `pFiles` (u32), `pt` (2 x i32), `fNC` (BOOL),
/// `fWide` (BOOL).
pub const DROPFILES_SIZE: usize = 20;

/// The path as UTF-16, without a `\\?\` prefix: `\\?\C:\a` becomes `C:\a`
/// and `\\?\UNC\server\share` becomes `\\server\share`. Explorer does not
/// take the verbatim form.
fn shell_wide(path: &Path) -> Vec<u16> {
    #[cfg(windows)]
    let w: Vec<u16> = {
        use std::os::windows::ffi::OsStrExt;
        path.as_os_str().encode_wide().collect()
    };
    #[cfg(not(windows))]
    let w: Vec<u16> = path.to_string_lossy().encode_utf16().collect();
    let verbatim: Vec<u16> = r"\\?\".encode_utf16().collect();
    let unc: Vec<u16> = r"\\?\UNC\".encode_utf16().collect();
    if w.starts_with(&unc) {
        let mut out: Vec<u16> = r"\\".encode_utf16().collect();
        out.extend_from_slice(&w[unc.len()..]);
        out
    } else if w.starts_with(&verbatim) {
        w[verbatim.len()..].to_vec()
    } else {
        w
    }
}

/// The `CF_HDROP` block for `paths`: a `DROPFILES` header (`pFiles` = 20,
/// `pt` = 0, `fNC` = 0, `fWide` = 1), then each path as UTF-16 with its NUL,
/// then one more NUL. A `\\?\` prefix is removed. The paths are used as
/// given; the caller makes them absolute.
pub fn dropfiles_bytes(paths: &[PathBuf]) -> Vec<u8> {
    let mut out = Vec::with_capacity(DROPFILES_SIZE + 2);
    out.extend_from_slice(&(DROPFILES_SIZE as u32).to_le_bytes()); // pFiles
    out.extend_from_slice(&0i32.to_le_bytes()); // pt.x
    out.extend_from_slice(&0i32.to_le_bytes()); // pt.y
    out.extend_from_slice(&0u32.to_le_bytes()); // fNC
    out.extend_from_slice(&1u32.to_le_bytes()); // fWide
    for p in paths {
        for u in shell_wide(p) {
            out.extend_from_slice(&u.to_le_bytes());
        }
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

/// The paths of a `CF_HDROP` block (wide or ANSI as ASCII/Latin-1). `None`
/// when the block is too short or `pFiles` points outside it.
pub fn parse_dropfiles(bytes: &[u8]) -> Option<Vec<PathBuf>> {
    if bytes.len() < DROPFILES_SIZE {
        return None;
    }
    let u32_at =
        |i: usize| u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
    let start = u32_at(0) as usize;
    let wide = u32_at(16) != 0;
    if start > bytes.len() {
        return None;
    }
    let body = &bytes[start..];
    let mut out = Vec::new();
    if wide {
        let units: Vec<u16> = body
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        for name in units.split(|&u| u == 0) {
            if name.is_empty() {
                break;
            }
            #[cfg(windows)]
            {
                use std::os::windows::ffi::OsStringExt;
                out.push(PathBuf::from(std::ffi::OsString::from_wide(name)));
            }
            #[cfg(not(windows))]
            out.push(PathBuf::from(String::from_utf16_lossy(name)));
        }
    } else {
        for name in body.split(|&b| b == 0) {
            if name.is_empty() {
                break;
            }
            out.push(PathBuf::from(
                name.iter().map(|&b| b as char).collect::<String>(),
            ));
        }
    }
    Some(out)
}

/// The `Preferred DropEffect` value: [`DROPEFFECT_MOVE`] for a cut, else
/// [`DROPEFFECT_COPY`].
pub fn drop_effect(cut: bool) -> u32 {
    if cut {
        DROPEFFECT_MOVE
    } else {
        DROPEFFECT_COPY
    }
}

#[cfg(windows)]
pub use imp::{put_files, put_files_with, read_files};

#[cfg(windows)]
mod imp {
    use std::path::PathBuf;
    use std::time::Duration;

    use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable,
        OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE,
    };
    use windows::core::w;

    use super::{DROPEFFECT_MOVE, drop_effect, dropfiles_bytes, parse_dropfiles};

    /// `CF_HDROP`.
    const CF_HDROP: u32 = 15;
    /// Tries to open the clipboard while another program holds it.
    const OPEN_TRIES: u32 = 10;
    const OPEN_WAIT: Duration = Duration::from_millis(50);

    /// The clipboard, open; closed on drop.
    struct Open;

    impl Drop for Open {
        fn drop(&mut self) {
            // SAFETY: this thread opened the clipboard (`open` below).
            let _ = unsafe { CloseClipboard() };
        }
    }

    fn open(owner: Option<HWND>) -> Result<Open, String> {
        let mut last = String::new();
        for i in 0..OPEN_TRIES {
            if i > 0 {
                std::thread::sleep(OPEN_WAIT);
            }
            // SAFETY: plain Win32 call; `owner` is a window of this thread or None.
            match unsafe { OpenClipboard(owner) } {
                Ok(()) => return Ok(Open),
                Err(e) => last = e.to_string(),
            }
        }
        Err(format!(
            "The clipboard is in use by another program. Try again. ({last})"
        ))
    }

    /// A hidden message-only window (class "STATIC", parent `HWND_MESSAGE`)
    /// that owns the clipboard for one call; destroyed on drop. It is never
    /// shown and never takes the focus.
    struct Owner(HWND);

    impl Owner {
        fn new() -> Result<Owner, String> {
            // SAFETY: a predefined class; the window is destroyed on drop, on
            // this thread.
            unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("STATIC"),
                    w!(""),
                    WINDOW_STYLE(0),
                    0,
                    0,
                    0,
                    0,
                    Some(HWND_MESSAGE),
                    None,
                    None,
                    None,
                )
            }
            .map(Owner)
            .map_err(|e| format!("cannot create the clipboard owner window: {e}"))
        }
    }

    impl Drop for Owner {
        fn drop(&mut self) {
            // SAFETY: created on this thread by `Owner::new`.
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }

    /// Movable global memory holding `bytes`, owned by the caller until
    /// `SetClipboardData` succeeds.
    struct Global(Option<HGLOBAL>);

    impl Global {
        fn new(bytes: &[u8]) -> Result<Global, String> {
            // SAFETY: the block is `bytes.len()` long; it is locked only for
            // the copy and freed on drop unless handed to the clipboard.
            unsafe {
                let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len())
                    .map_err(|e| format!("GlobalAlloc: {e}"))?;
                let g = Global(Some(h));
                let p = GlobalLock(h) as *mut u8;
                if p.is_null() {
                    return Err("GlobalLock failed".into());
                }
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
                let _ = GlobalUnlock(h);
                Ok(g)
            }
        }

        /// Hands the block to the clipboard under `format`. On success the
        /// clipboard owns it; on failure it is freed on drop.
        fn set(mut self, format: u32) -> Result<(), String> {
            let h = self.0.expect("a block");
            // SAFETY: the clipboard is open and emptied by this thread.
            unsafe { SetClipboardData(format, Some(HANDLE(h.0))) }
                .map_err(|e| format!("SetClipboardData: {e}"))?;
            self.0 = None;
            Ok(())
        }
    }

    impl Drop for Global {
        fn drop(&mut self) {
            if let Some(h) = self.0.take() {
                // SAFETY: the block was never handed to the clipboard.
                let _ = unsafe { GlobalFree(Some(h)) };
            }
        }
    }

    fn effect_format() -> Result<u32, String> {
        // SAFETY: a constant, NUL-terminated name.
        match unsafe { RegisterClipboardFormatW(w!("Preferred DropEffect")) } {
            0 => Err("cannot register the clipboard format Preferred DropEffect".into()),
            f => Ok(f),
        }
    }

    fn absolute(paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
        paths
            .iter()
            .map(|p| std::path::absolute(p).map_err(|e| format!("{}: {e}", p.display())))
            .collect()
    }

    /// Puts `paths` on the clipboard, for Paste in Explorer: `CF_HDROP` plus
    /// `Preferred DropEffect` (copy, or move when `cut`). The clipboard is
    /// owned by a hidden message-only window for the call. An empty `paths`
    /// is an error and the clipboard is not touched. Nothing is copied or
    /// moved by this call.
    pub fn put_files(paths: &[PathBuf], cut: bool) -> Result<(), String> {
        put_files_with(paths, cut, true)
    }

    /// [`put_files`], with the clipboard opened by a hidden owner window
    /// (`own_window`) or with no owner (`OpenClipboard(NULL)`). The probe
    /// compares the two; the app uses [`put_files`].
    #[doc(hidden)]
    pub fn put_files_with(paths: &[PathBuf], cut: bool, own_window: bool) -> Result<(), String> {
        if paths.is_empty() {
            return Err("no file to put on the clipboard".into());
        }
        let block = dropfiles_bytes(&absolute(paths)?);
        let effect = drop_effect(cut).to_le_bytes();
        let format = effect_format()?;
        let owner = if own_window {
            Some(Owner::new()?)
        } else {
            None
        };
        // Dropped in reverse order: the clipboard closes before the window goes.
        let _open = open(owner.as_ref().map(|o| o.0))?;
        // SAFETY: the clipboard is open on this thread.
        unsafe { EmptyClipboard() }.map_err(|e| format!("EmptyClipboard: {e}"))?;
        let r = Global::new(&block)
            .and_then(|g| g.set(CF_HDROP))
            .and_then(|()| Global::new(&effect))
            .and_then(|g| g.set(format));
        if r.is_err() {
            // No half-written list (a cut without its move effect would paste
            // as a copy).
            // SAFETY: as above.
            let _ = unsafe { EmptyClipboard() };
        }
        r
    }

    fn read_block(format: u32) -> Result<Option<Vec<u8>>, String> {
        // SAFETY: the clipboard is open on this thread; the handle is only
        // read while locked, and the clipboard keeps owning it.
        unsafe {
            if IsClipboardFormatAvailable(format).is_err() {
                return Ok(None);
            }
            let h = GetClipboardData(format).map_err(|e| format!("GetClipboardData: {e}"))?;
            let g = HGLOBAL(h.0);
            let n = GlobalSize(g);
            let p = GlobalLock(g) as *const u8;
            if p.is_null() {
                return Err("GlobalLock failed".into());
            }
            let bytes = std::slice::from_raw_parts(p, n).to_vec();
            let _ = GlobalUnlock(g);
            Ok(Some(bytes))
        }
    }

    /// The file list on the clipboard and whether its effect is move (a
    /// cut); `None` when the clipboard holds no file list.
    pub fn read_files() -> Result<Option<(Vec<PathBuf>, bool)>, String> {
        let format = effect_format()?;
        let _open = open(None)?;
        let Some(block) = read_block(CF_HDROP)? else {
            return Ok(None);
        };
        let paths = parse_dropfiles(&block).ok_or("the clipboard file list is malformed")?;
        let cut = match read_block(format)? {
            Some(b) if b.len() >= 4 => {
                u32::from_le_bytes([b[0], b[1], b[2], b[3]]) & DROPEFFECT_MOVE != 0
            }
            _ => false,
        };
        Ok(Some((paths, cut)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u32_at(b: &[u8], i: usize) -> u32 {
        u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
    }

    fn wide(s: &str) -> Vec<u8> {
        s.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    #[test]
    fn header_fields() {
        let b = dropfiles_bytes(&[PathBuf::from(r"C:\a.jpg")]);
        assert_eq!(u32_at(&b, 0), 20, "pFiles");
        assert_eq!(u32_at(&b, 4), 0, "pt.x");
        assert_eq!(u32_at(&b, 8), 0, "pt.y");
        assert_eq!(u32_at(&b, 12), 0, "fNC");
        assert_eq!(u32_at(&b, 16), 1, "fWide");
        assert_eq!(DROPFILES_SIZE, 20);
    }

    #[test]
    fn two_paths_with_a_non_ascii_name_and_the_double_nul() {
        let a = r"C:\Bilder\Größe 1.jpg";
        let z = r"D:\写真\b.png";
        let b = dropfiles_bytes(&[PathBuf::from(a), PathBuf::from(z)]);
        let mut want = wide(a);
        want.extend_from_slice(&[0, 0]);
        want.extend(wide(z));
        want.extend_from_slice(&[0, 0, 0, 0]);
        assert_eq!(&b[20..], &want[..]);
        // Ends with two UTF-16 NULs (the last name's and the list's).
        assert_eq!(&b[b.len() - 4..], &[0, 0, 0, 0]);
        assert_eq!(
            parse_dropfiles(&b).unwrap(),
            vec![PathBuf::from(a), PathBuf::from(z)]
        );
    }

    #[test]
    fn verbatim_prefix_is_stripped() {
        let b = dropfiles_bytes(&[
            PathBuf::from(r"\\?\C:\x\a.jpg"),
            PathBuf::from(r"\\?\UNC\srv\share\b.jpg"),
            PathBuf::from(r"\\srv\share\c.jpg"),
        ]);
        assert_eq!(
            parse_dropfiles(&b).unwrap(),
            vec![
                PathBuf::from(r"C:\x\a.jpg"),
                PathBuf::from(r"\\srv\share\b.jpg"),
                PathBuf::from(r"\\srv\share\c.jpg"),
            ]
        );
    }

    #[test]
    fn empty_list_is_just_the_header_and_a_nul() {
        let b = dropfiles_bytes(&[]);
        assert_eq!(b.len(), 22);
        assert_eq!(parse_dropfiles(&b).unwrap(), Vec::<PathBuf>::new());
    }

    #[test]
    fn parse_rejects_a_short_or_bad_block_and_reads_ansi() {
        assert!(parse_dropfiles(&[0; 10]).is_none());
        let mut bad = dropfiles_bytes(&[PathBuf::from("a")]);
        bad[0] = 200; // pFiles past the end
        assert!(parse_dropfiles(&bad).is_none());
        let mut ansi = vec![20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        ansi.extend_from_slice(b"C:\\a.jpg\0C:\\b.jpg\0\0");
        assert_eq!(
            parse_dropfiles(&ansi).unwrap(),
            vec![PathBuf::from(r"C:\a.jpg"), PathBuf::from(r"C:\b.jpg")]
        );
    }

    #[test]
    fn drop_effect_values() {
        assert_eq!(drop_effect(false), 1);
        assert_eq!(drop_effect(true), 2);
    }

    /// Writes the real clipboard: run by hand only.
    #[cfg(windows)]
    #[test]
    #[ignore = "overwrites the user's clipboard; run probe/shell_clipboard.rs instead"]
    fn real_clipboard_round_trip() {
        let dir = std::env::temp_dir();
        let p = vec![dir.join("dupshell_clip_test.txt")];
        put_files(&p, true).unwrap();
        let (got, cut) = read_files().unwrap().unwrap();
        assert_eq!((got, cut), (p, true));
    }

    #[cfg(windows)]
    #[test]
    fn put_files_rejects_an_empty_list_without_touching_the_clipboard() {
        // Returns before OpenClipboard.
        assert!(put_files(&[], false).is_err());
    }
}
