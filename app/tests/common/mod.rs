//! The generated test picture set, shared by the backend tests and the
//! smoke-test helper (`probe/app_make_images.rs`).
//!
//! - Picture A, 4 files: `a1_original.jpg` (640x480, q95), `a2_copy.jpg`
//!   (a byte copy), `a3_reencode.jpg` (decoded and saved again at q70) and
//!   `a4_half.png` (320x240). Reference: `a1_original.jpg` (same pixels as
//!   the copy, path first; larger than the re-encode).
//! - Picture B, 2 files: `b1_original.png` (600x400) and `b2_copy.jpg`
//!   (q90). Reference: `b1_original.png` (the larger file).
//! - 3 unrelated pictures: `c1.png`, `c2.jpg`, `c3.png`.

#![allow(dead_code)]

use std::path::{Path, PathBuf};

use image::codecs::jpeg::JpegEncoder;
use image::{ImageFormat, RgbImage};

/// Group A's files, reference first.
pub const GROUP_A: [&str; 4] = [
    "a1_original.jpg",
    "a2_copy.jpg",
    "a3_reencode.jpg",
    "a4_half.png",
];
/// Group B's files, reference first.
pub const GROUP_B: [&str; 2] = ["b1_original.png", "b2_copy.jpg"];
/// Files in no group.
pub const UNRELATED: [&str; 3] = ["c1.png", "c2.jpg", "c3.png"];

/// A deterministic smooth picture: per channel, a sum of a few low-frequency
/// waves, so it survives JPEG and downscaling but differs from every other
/// seed.
pub fn picture(seed: u64, w: u32, h: u32) -> RgbImage {
    let mut s = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03;
    let mut rnd = move || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        (s >> 11) as f64 / (1u64 << 53) as f64
    };
    // 3 channels x 4 waves: (amplitude, fx, fy, phase).
    let mut waves = [[(0.0f64, 0.0f64, 0.0f64, 0.0f64); 4]; 3];
    for ch in waves.iter_mut() {
        for wv in ch.iter_mut() {
            *wv = (
                15.0 + 20.0 * rnd(),
                0.3 + 2.7 * rnd(),
                0.3 + 2.7 * rnd(),
                std::f64::consts::TAU * rnd(),
            );
        }
    }
    let base = [
        60.0 + 130.0 * rnd(),
        60.0 + 130.0 * rnd(),
        60.0 + 130.0 * rnd(),
    ];
    RgbImage::from_fn(w, h, |x, y| {
        let u = x as f64 / w as f64;
        let v = y as f64 / h as f64;
        let mut px = [0u8; 3];
        for c in 0..3 {
            let mut val = base[c];
            for &(a, fx, fy, ph) in &waves[c] {
                val += a * (std::f64::consts::TAU * (fx * u + fy * v) + ph).cos();
            }
            px[c] = val.round().clamp(0.0, 255.0) as u8;
        }
        image::Rgb(px)
    })
}

fn save_jpeg(img: &RgbImage, path: &Path, quality: u8) {
    let mut f = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    JpegEncoder::new_with_quality(&mut f, quality)
        .encode_image(img)
        .unwrap();
}

/// Writes the set into `dir` (created if needed) and returns the paths.
pub fn make_set(dir: &Path) -> Vec<PathBuf> {
    std::fs::create_dir_all(dir).unwrap();
    let a = picture(1, 640, 480);
    save_jpeg(&a, &dir.join("a1_original.jpg"), 95);
    std::fs::copy(dir.join("a1_original.jpg"), dir.join("a2_copy.jpg")).unwrap();
    let decoded = image::open(dir.join("a1_original.jpg")).unwrap().to_rgb8();
    save_jpeg(&decoded, &dir.join("a3_reencode.jpg"), 70);
    image::imageops::resize(&a, 320, 240, image::imageops::FilterType::Triangle)
        .save_with_format(dir.join("a4_half.png"), ImageFormat::Png)
        .unwrap();

    let b = picture(2, 600, 400);
    b.save_with_format(dir.join("b1_original.png"), ImageFormat::Png)
        .unwrap();
    save_jpeg(&b, &dir.join("b2_copy.jpg"), 90);

    picture(3, 500, 500)
        .save_with_format(dir.join("c1.png"), ImageFormat::Png)
        .unwrap();
    save_jpeg(&picture(4, 640, 360), &dir.join("c2.jpg"), 90);
    picture(5, 300, 450)
        .save_with_format(dir.join("c3.png"), ImageFormat::Png)
        .unwrap();

    GROUP_A
        .iter()
        .chain(GROUP_B.iter())
        .chain(UNRELATED.iter())
        .map(|n| dir.join(n))
        .collect()
}
