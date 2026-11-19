//! Throughput (DESIGN 11): fingerprint_file over rayon on a generated set.
//! Usage:
//!   img_throughput gen <folder> [jpegs=500] [pngs=50]
//!   img_throughput run <folder>

use std::path::{Path, PathBuf};
use std::time::Instant;

use dupimg::fingerprint_file;
use img_probes::{jpeg_bytes, photo};
use rayon::prelude::*;

fn list(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file())
        .collect();
    v.sort();
    v
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dir = PathBuf::from(args.get(2).expect("folder"));
    match args.get(1).map(String::as_str) {
        Some("gen") => {
            let nj: u32 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(500);
            let np: u32 = args.get(4).and_then(|s| s.parse().ok()).unwrap_or(50);
            std::fs::create_dir_all(&dir).unwrap();
            let t = Instant::now();
            (0..nj).into_par_iter().for_each(|i| {
                let p = dir.join(format!("j{i:04}.jpg"));
                std::fs::write(&p, jpeg_bytes(&photo(4000, 3000, i), 90)).unwrap();
            });
            (0..np).into_par_iter().for_each(|i| {
                let p = dir.join(format!("p{i:04}.png"));
                photo(2000, 1500, 10_000 + i).save(&p).unwrap();
            });
            let bytes: u64 = list(&dir)
                .iter()
                .map(|p| std::fs::metadata(p).unwrap().len())
                .sum();
            println!(
                "generated {nj} JPEGs (4000x3000) + {np} PNGs (2000x1500), {:.2} GB, in {:.1} s",
                bytes as f64 / 1e9,
                t.elapsed().as_secs_f64()
            );
        }
        Some("run") => {
            let files = list(&dir);
            println!(
                "{} files, {} rayon threads",
                files.len(),
                rayon::current_num_threads()
            );
            for pass in 1..=2 {
                let t = Instant::now();
                let fps: Vec<_> = files.par_iter().map(|p| fingerprint_file(p)).collect();
                let s = t.elapsed().as_secs_f64();
                let ok = fps
                    .iter()
                    .filter(|r| r.as_ref().is_ok_and(|f| f.decodable))
                    .count();
                let (j, p): (Vec<_>, Vec<_>) = files
                    .iter()
                    .partition(|f| f.extension().is_some_and(|e| e == "jpg"));
                println!(
                    "pass {pass}: {:.1} s, {:.1} files/s ({} decodable; {} jpg, {} png)",
                    s,
                    files.len() as f64 / s,
                    ok,
                    j.len(),
                    p.len()
                );
            }
            for ext in ["jpg", "png"] {
                let sub: Vec<_> = files
                    .iter()
                    .filter(|f| f.extension().is_some_and(|e| e == ext))
                    .collect();
                let t = Instant::now();
                sub.par_iter().for_each(|p| {
                    let _ = fingerprint_file(p);
                });
                let s = t.elapsed().as_secs_f64();
                println!("  {ext} only: {:.1} files/s", sub.len() as f64 / s);
            }
        }
        _ => eprintln!("usage: img_throughput gen|run <folder>"),
    }
}
