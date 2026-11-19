//! dupapp: the logic of the Tauri shell (docs/DESIGN.md section 1).
//!
//! Nothing here uses Tauri types, so the tests drive it without a window.
//! `main.rs` only wraps [`backend::Backend`] in commands, events and the
//! `thumb` protocol.
//!
//! - [`backend`]: the app state and every IPC command (docs/IPC.md).
//! - [`fingerprint`]: dupcore's `Fingerprinter`, implemented with dupimg.
//! - [`thumbproto`]: thumbnail URL parsing and the LIFO render pool.
//! - [`paths`]: where the settings, the cache and the crash log live.
//! - [`args`]: the hidden command-line options.
//! - [`crash`]: the panic hook that writes the crash log.

#![warn(missing_docs)]

pub mod args;
pub mod backend;
pub mod crash;
pub mod fingerprint;
pub mod paths;
pub mod thumbproto;
