//! Probe: dupshell files on the real Windows clipboard.
//!
//! **Overwrites the clipboard.** The text on the clipboard before the run (if
//! any) is put back at the end; any other content is lost. Run it by hand,
//! once: `cargo run -p dupshell --example shell_clipboard`.
//!
//! Cases: two temp files put with copy and with cut, each with no owner
//! (`OpenClipboard(NULL)`, which the documentation says makes
//! `SetClipboardData` fail after `EmptyClipboard`) and with a hidden
//! message-only owner window (what `put_files` uses); each read back with
//! `read_files`, and the owner-window cut also through PowerShell's
//! `Get-Clipboard -Format FileDropList` (an independent reader, started
//! without a window). Then a `\\?\` path and an empty list.

use std::fs;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

use dupshell::clipboard::{put_files, put_files_with, read_files};
use windows::Win32::Foundation::{HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};

const CF_UNICODETEXT: u32 = 13;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn save_text() -> Option<Vec<u16>> {
    // SAFETY: plain clipboard reads, the handle only read while locked.
    unsafe {
        OpenClipboard(None).ok()?;
        let r = (|| {
            IsClipboardFormatAvailable(CF_UNICODETEXT).ok()?;
            let h = GetClipboardData(CF_UNICODETEXT).ok()?;
            let g = HGLOBAL(h.0);
            let p = GlobalLock(g) as *const u16;
            if p.is_null() {
                return None;
            }
            let mut n = 0;
            while *p.add(n) != 0 {
                n += 1;
            }
            let v = std::slice::from_raw_parts(p, n + 1).to_vec();
            let _ = GlobalUnlock(g);
            Some(v)
        })();
        let _ = CloseClipboard();
        r
    }
}

fn restore_text(text: Option<Vec<u16>>) {
    // SAFETY: the clipboard owns the block after SetClipboardData.
    unsafe {
        if OpenClipboard(None).is_err() {
            println!("  (could not reopen the clipboard to restore it)");
            return;
        }
        let _ = EmptyClipboard();
        if let Some(t) = text
            && let Ok(h) = GlobalAlloc(GMEM_MOVEABLE, t.len() * 2)
        {
            let p = GlobalLock(h) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(t.as_ptr(), p, t.len());
                let _ = GlobalUnlock(h);
                let _ = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(h.0)));
            }
        }
        let _ = CloseClipboard();
    }
}

fn powershell_drop_list() -> Result<Vec<String>, String> {
    let out = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Sta",
            "-Command",
            "[Console]::OutputEncoding = [Text.Encoding]::UTF8; \
             Get-Clipboard -Format FileDropList | ForEach-Object { $_.FullName }",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect())
}

fn main() {
    let base = std::env::temp_dir().join(format!("dupshell_clip_probe_{}", std::process::id()));
    fs::create_dir_all(&base).expect("probe folder");
    let a = base.join("a one.txt");
    let b = base.join("b Größe.txt");
    fs::write(&a, "a").unwrap();
    fs::write(&b, "b").unwrap();
    let paths = vec![a.clone(), b.clone()];
    let saved = save_text();
    println!("clipboard text saved: {}", saved.is_some());

    let mut failures = 0;
    let mut check = |ok: bool, what: &str| {
        println!("  [{}] {what}", if ok { "PASS" } else { "FAIL" });
        if !ok {
            failures += 1;
        }
    };

    for (own_window, label) in [
        (false, "no owner (OpenClipboard(NULL))"),
        (true, "owner window"),
    ] {
        for cut in [false, true] {
            println!("case: {label}, {}", if cut { "cut" } else { "copy" });
            let put = put_files_with(&paths, cut, own_window);
            println!("  put: {put:?}");
            check(put.is_ok(), "put_files_with returned Ok");
            let got = read_files();
            println!("  read: {got:?}");
            check(
                matches!(&got, Ok(Some((p, c))) if *p == paths && *c == cut),
                "read_files gives the two paths and the effect",
            );
        }
    }

    println!("case: put_files (owner window), cut, read by PowerShell");
    check(put_files(&paths, true).is_ok(), "put_files returned Ok");
    match powershell_drop_list() {
        Ok(list) => {
            println!("  powershell: {list:?}");
            let want: Vec<String> = paths
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            check(
                list == want,
                "Get-Clipboard -Format FileDropList gives the two paths",
            );
        }
        Err(e) => check(false, &format!("powershell: {e}")),
    }

    println!("case: a \\\\?\\ path");
    let verbatim = PathBuf::from(format!(r"\\?\{}", a.display()));
    check(
        put_files(&[verbatim], false).is_ok(),
        "put_files returned Ok",
    );
    let got = read_files();
    println!("  read: {got:?}");
    check(
        matches!(&got, Ok(Some((p, false))) if *p == vec![a.clone()]),
        "the prefix is gone",
    );

    println!("case: empty list");
    check(put_files(&[], false).is_err(), "an empty list is an error");
    let got = read_files();
    check(
        matches!(&got, Ok(Some((p, false))) if *p == vec![a.clone()]),
        "the clipboard is unchanged",
    );

    restore_text(saved);
    let _ = fs::remove_dir_all(&base);
    println!(
        "RESULT: {}",
        if failures == 0 {
            "PASS".to_string()
        } else {
            format!("FAIL ({failures})")
        }
    );
    std::process::exit(if failures == 0 { 0 } else { 1 });
}
