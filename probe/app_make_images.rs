//! Writes the generated test picture set for the smoke test.
//!
//! ```text
//! cargo run -p dupapp --example app_make_images -- <dir>
//! ```

#[path = "../app/tests/common/mod.rs"]
mod common;

use std::process::ExitCode;

fn main() -> ExitCode {
    let Some(dir) = std::env::args_os().nth(1) else {
        eprintln!("usage: app_make_images <dir>");
        return ExitCode::FAILURE;
    };
    for p in common::make_set(std::path::Path::new(&dir)) {
        println!("{}", p.display());
    }
    ExitCode::SUCCESS
}
