//! Reveal in Explorer and open with the default application.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    ILFree, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SHOpenFolderAndSelectItems, SHParseDisplayName,
    ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, w};

use crate::command::reveal_command_line;
use crate::sta::ui_worker;

fn existing_absolute(path: &Path) -> Result<PathBuf, String> {
    let full = std::path::absolute(path).map_err(|e| format!("{}: {e}", path.display()))?;
    match std::fs::symlink_metadata(&full) {
        Ok(_) => Ok(full),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Err(format!("not found: {}", full.display()))
        }
        Err(e) => Err(format!("{}: {e}", full.display())),
    }
}

/// Open an Explorer window on the folder of `path`, with `path` selected.
///
/// Uses `SHOpenFolderAndSelectItems`; if that fails, starts `explorer.exe`
/// with [`reveal_command_line`] as its raw command line. Explorer's exit
/// code is ignored (it returns 1 on success). Returns an error if `path`
/// does not exist or both ways fail.
pub fn reveal(path: &Path) -> Result<(), String> {
    let full = existing_absolute(path)?;
    let for_shell = full.clone();
    let shell = ui_worker()?.run(move || select_in_folder(&for_shell))?;
    if shell.is_ok() {
        return Ok(());
    }
    Command::new("explorer.exe")
        .raw_arg(reveal_command_line(&full))
        .spawn()
        .map(drop)
        .map_err(|e| {
            format!(
                "cannot reveal {}: {} ; explorer.exe: {e}",
                full.display(),
                shell.err().unwrap_or_default()
            )
        })
}

fn select_in_folder(path: &Path) -> Result<(), String> {
    let name = HSTRING::from(path.as_os_str());
    let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
    // SAFETY: `name` outlives the call; `pidl` is freed below on every path.
    unsafe {
        SHParseDisplayName(&name, None, &mut pidl, 0, None)
            .map_err(|e| format!("SHParseDisplayName: {e}"))?;
        let r = SHOpenFolderAndSelectItems(pidl, None, 0)
            .map_err(|e| format!("SHOpenFolderAndSelectItems: {e}"));
        ILFree(Some(pidl));
        r
    }
}

/// Open `path` with its default application (`ShellExecuteExW`, verb
/// "open"). Returns an error if `path` does not exist or the shell fails.
pub fn open(path: &Path) -> Result<(), String> {
    let full = existing_absolute(path)?;
    ui_worker()?.run(move || {
        let file = HSTRING::from(full.as_os_str());
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOASYNC,
            lpVerb: w!("open"),
            lpFile: PCWSTR(file.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        // SAFETY: `info` and the strings it points to live across the call.
        unsafe { ShellExecuteExW(&mut info) }
            .map_err(|e| format!("cannot open {}: {e}", full.display()))
    })?
}
