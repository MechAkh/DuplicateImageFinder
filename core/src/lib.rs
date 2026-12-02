//! dupcore: GUI-free duplicate image detection engine. See docs/DESIGN.md.
//!
//! - [`model`]: the fingerprint shape, transforms and the IPC data types.
//! - [`discover`]: folder walk (DESIGN 2) and `resolve_drop`.
//! - [`similarity`]: the pair test (DESIGN 4).
//! - [`index`]: candidate search, brute force and MIH (DESIGN 5).
//! - [`group`]: clique grouping (DESIGN 6).
//! - [`query`]: find by image, one search image vs the folders (DESIGN 13).
//! - [`select`]: auto-select and the present view (DESIGN 7).
//! - [`cache`]: the SQLite fingerprint cache (DESIGN 9).
//! - [`settings`]: settings load/save (DESIGN 12).
//! - [`scan`]: the scan pipeline over a [`scan::Fingerprinter`].

#![warn(missing_docs)]

pub mod cache;
pub mod discover;
pub mod group;
pub mod index;
pub mod model;
pub mod query;
pub mod scan;
pub mod select;
pub mod settings;
pub mod similarity;

pub use cache::Cache;
pub use discover::resolve_drop;
pub use model::*;
pub use scan::{Fingerprinter, ScanOptions, ScanOutcome, run_scan};
pub use select::{auto_select, present_view, select_exact};
