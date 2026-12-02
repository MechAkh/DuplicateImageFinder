//! dupshell: Windows shell integration. See docs/DESIGN.md sections 8 and
//! 14 (files on the clipboard, [`clipboard`]).
//!
//! This crate does the only destructive work in the app, under one hard
//! rule: a file is either moved to the Recycle Bin or left untouched, never
//! deleted permanently. [`recycle`] refuses every item the shell would not
//! put in the Recycle Bin, and [`restore`] puts back exactly the items that
//! [`recycle`] reported, never overwriting anything.
//!
//! Every function can be called from any thread. The COM work runs on
//! threads this crate owns, each in a single-threaded apartment
//! (`IFileOperation` wants one).

#[cfg(windows)]
mod binlimit;
pub mod clipboard;
mod command;
#[cfg(windows)]
mod fileop;
#[cfg(windows)]
mod sta;
#[cfg(windows)]
mod win;

#[cfg(windows)]
pub use clipboard::{put_files, read_files};
pub use command::reveal_command_line;
#[cfg(windows)]
pub use fileop::{recycle, recycle_bin_ids, restore};
#[cfg(windows)]
pub use win::{open, reveal};

use std::path::PathBuf;

/// One file that [`recycle`] moved to the Recycle Bin.
///
/// Keep it: it is the only key [`restore`] accepts.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RecycledItem {
    /// The absolute path the file had before it was recycled.
    pub original: PathBuf,
    /// The file-system path of the item inside the Recycle Bin, for example
    /// `C:\$Recycle.Bin\S-1-5-21-…\$RAB12CD.jpg`. It names exactly this
    /// recycled item, not an older one with the same original path.
    pub recycled_id: String,
    /// The size of the file in bytes when it was recycled.
    pub size: u64,
}

/// The result of [`recycle`] for one input path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecycleOutcome {
    /// The file is in the Recycle Bin.
    Recycled(RecycledItem),
    /// The file was left untouched on purpose: recycling it was not possible
    /// (it would have been deleted permanently, or it is not a file). The
    /// text says why.
    Refused(String),
    /// The file could not be recycled (for example it does not exist, or it
    /// is in use). The text says why. The file was not deleted.
    Failed(String),
}

/// The result of [`restore`] for one recycled item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoreOutcome {
    /// The file is back at its original path and gone from the Recycle Bin.
    Restored,
    /// Something already exists at the original path. Nothing was changed:
    /// the existing file stays, and the item stays in the Recycle Bin.
    Conflict,
    /// The item is no longer in the Recycle Bin (restored or emptied
    /// elsewhere).
    NotInBin,
    /// The restore failed; the text says why.
    Failed(String),
}
