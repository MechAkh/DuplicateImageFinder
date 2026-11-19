//! JPEG decode candidates (DESIGN 11, review round 1): files/s on one
//! thread and on all rayon threads, drift against a full decode, and the
//! real criterion: the hash distance between a big JPEG and its own 25 %
//! PNG copy and its q40 re-encode. Then a per-stage split of
//! fingerprint_file. Usage: img_jpeg <scratch folder>

use std::path::{Path, PathBuf};
use std::time::Instant;

use dupimg::{ImageFingerprint, JpegMode, fingerprint_file_with, fingerprint_stages};
use img_probes::{ham, jpeg_bytes, photo};
use rayon::prelude::*;

const MODES: [(&str, JpegMode); 9] = [
    ("jpeg-decoder 1/x >=256", JpegMode::ScaledMinSide(256)),
    ("jpeg-decoder 1/x >=512", JpegMode::ScaledMinSide(512)),
    ("WIC native   >=256", JpegMode::WicNative(256)),
    ("WIC native   >=512", JpegMode::WicNative(512)),
    ("WIC Fant     >=256", JpegMode::WicFant(256)),
    ("WIC Fant     >=512", JpegMode::WicFant(512)),
    ("zune full + fir", JpegMode::FullImageCrate),
    ("jpeg-decoder full", JpegMode::FullJpegDecoder),
    ("production (Scaled)", JpegMode::Scaled),
];

struct Set {
    big: Vec<PathBuf>,
    q40: Vec<PathBuf>,
    png25: Vec<PathBuf>,
}

fn make_set(dir: &Path, label: &str, w: u32, h: u32, n: u32) -> Set {
    let rows: Vec<(PathBuf, PathBuf, PathBuf)> = (0..n)
        .into_par_iter()
        .map(|i| {
            let tag = format!("{label}_{i}");
            let big = dir.join(format!("{tag}.jpg"));
            let q40 = dir.join(format!("{tag}_q40.jpg"));
            let png = dir.join(format!("{tag}_25.png"));
            if !(big.exists() && q40.exists() && png.exists()) {
                let img = photo(w, h, 100 + i);
                std::fs::write(&big, jpeg_bytes(&img, 90)).unwrap();
                std::fs::write(&q40, jpeg_bytes(&img, 40)).unwrap();
                image::imageops::resize(&img, w / 4, h / 4, image::imageops::FilterType::Lanczos3)
                    .save(&png)
                    .unwrap();
            }
            (big, q40, png)
        })
        .collect();
    Set {
        big: rows.iter().map(|r| r.0.clone()).collect(),
        q40: rows.iter().map(|r| r.1.clone()).collect(),
        png25: rows.iter().map(|r| r.2.clone()).collect(),
    }
}

fn fps(files: &[PathBuf], mode: JpegMode) -> Vec<ImageFingerprint> {
    files
        .iter()
        .map(|p| fingerprint_file_with(p, mode).unwrap())
        .collect()
}

fn max_dist(a: &[ImageFingerprint], b: &[ImageFingerprint]) -> (u32, u32) {
    a.iter().zip(b).fold((0, 0), |(d, p), (x, y)| {
        (d.max(ham(x.dhash, y.dhash)), p.max(ham(x.phash, y.phash)))
    })
}

fn main() {
    let dir = PathBuf::from(std::env::args().nth(1).expect("scratch folder"));
    std::fs::create_dir_all(&dir).unwrap();
    let threads = rayon::current_num_threads();
    for (label, w, h, n) in [("12MP", 4000u32, 3000u32, 16u32), ("24MP", 6000, 4000, 8)] {
        let set = make_set(&dir, label, w, h, n);
        for p in set.big.iter().chain(&set.q40).chain(&set.png25) {
            let _ = std::fs::read(p).unwrap(); // warm the page cache
        }
        let reference = fps(&set.big, JpegMode::FullImageCrate);
        let png = fps(&set.png25, JpegMode::Scaled); // PNG: mode-independent
        println!("{label}: {n} files ({w}x{h} q90), {threads} rayon threads");
        println!(
            "  {:<24} {:>7} {:>8} {:>11} {:>11} {:>11}",
            "candidate", "1-thr/s", "N-thr/s", "vs full d/p", "vs 25%PNG", "vs q40"
        );
        for (name, mode) in MODES {
            let t = Instant::now();
            let big = fps(&set.big, mode);
            let one = n as f64 / t.elapsed().as_secs_f64();
            // All threads: the list four times over, so every thread is busy.
            let jobs: Vec<&PathBuf> = (0..4).flat_map(|_| set.big.iter()).collect();
            let t = Instant::now();
            jobs.par_iter().for_each(|p| {
                let _ = fingerprint_file_with(p, mode);
            });
            let many = jobs.len() as f64 / t.elapsed().as_secs_f64();
            let q40 = fps(&set.q40, mode);
            for (a, b) in big.iter().zip(&reference) {
                assert_eq!((a.width, a.height), (b.width, b.height), "{name}");
            }
            let (fd, fp) = max_dist(&big, &reference);
            let (pd, pp) = max_dist(&big, &png);
            let (qd, qp) = max_dist(&big, &q40);
            println!(
                "  {name:<24} {one:>7.2} {many:>8.1} {:>11} {:>11} {:>11}",
                format!("{fd}/{fp}"),
                format!("{pd}/{pp}"),
                format!("{qd}/{qp}")
            );
        }
        // Per-stage split, one thread, mean ms per file.
        for (name, mode) in [
            ("production (Scaled)", JpegMode::Scaled),
            ("jpeg-decoder 1/x >=512", JpegMode::ScaledMinSide(512)),
        ] {
            let mut sum = [0.0f64; 9];
            for p in &set.big {
                let s = fingerprint_stages(p, mode).unwrap();
                for (a, b) in sum.iter_mut().zip(s) {
                    *a += b;
                }
            }
            let names = [
                "read", "blake3", "exif", "decode", "orient", "luma", "resize", "colour",
                "variants",
            ];
            let total: f64 = sum.iter().sum::<f64>() * 1000.0 / n as f64;
            let parts: Vec<String> = names
                .iter()
                .zip(sum)
                .map(|(k, v)| format!("{k} {:.2}", v * 1000.0 / n as f64))
                .collect();
            println!(
                "  stages {name}: total {total:.1} ms = {}",
                parts.join(", ")
            );
        }
    }
}
