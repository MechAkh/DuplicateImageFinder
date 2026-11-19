//! Shared generators for the dupimg probes.

use image::{Rgb, RgbImage};

fn hash2(x: i64, y: i64, seed: u32) -> f32 {
    let mut h = (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ (seed as u64).wrapping_mul(0x1656_67B1_9E37_79F9);
    h ^= h >> 31;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 29;
    (h & 0xFFFF) as f32 / 65535.0
}

/// Smooth value noise in [0, 1] at cell size `cell` px.
fn value_noise(x: f32, y: f32, cell: f32, seed: u32) -> f32 {
    let (gx, gy) = (x / cell, y / cell);
    let (x0, y0) = (gx.floor() as i64, gy.floor() as i64);
    let (tx, ty) = (gx - x0 as f32, gy - y0 as f32);
    let s = |t: f32| t * t * (3.0 - 2.0 * t);
    let (sx, sy) = (s(tx), s(ty));
    let a = hash2(x0, y0, seed);
    let b = hash2(x0 + 1, y0, seed);
    let c = hash2(x0, y0 + 1, seed);
    let d = hash2(x0 + 1, y0 + 1, seed);
    let top = a + (b - a) * sx;
    let bot = c + (d - c) * sx;
    top + (bot - top) * sy
}

/// A photo-like colour image: several octaves of smooth colour noise, a few
/// hard-edged shapes and sensor-like grain. Deterministic per seed; the
/// content scales with the image size (cells are fractions of the width).
pub fn photo(w: u32, h: u32, seed: u32) -> RgbImage {
    let scale = w as f32 / 1000.0;
    RgbImage::from_fn(w, h, |x, y| {
        let (fx, fy) = (x as f32, y as f32);
        let mut ch = [0f32; 3];
        for (i, c) in ch.iter_mut().enumerate() {
            let s = seed.wrapping_mul(3).wrapping_add(i as u32);
            *c = 0.55 * value_noise(fx, fy, 260.0 * scale, s)
                + 0.30 * value_noise(fx, fy, 70.0 * scale, s + 100)
                + 0.15 * value_noise(fx, fy, 18.0 * scale, s + 200);
        }
        let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
        let cx = 0.2 + 0.6 * hash2(1, 1, seed);
        let cy = 0.2 + 0.6 * hash2(2, 2, seed);
        if (u - cx).powi(2) + (v - cy).powi(2) < 0.01 {
            ch = [0.9, 0.85, 0.2];
        }
        if u > 0.1 && u < 0.35 && v > 0.65 && v < 0.75 {
            ch = [0.1, 0.15, 0.4];
        }
        let grain = (hash2(x as i64, y as i64, seed ^ 0xABCD) - 0.5) * 10.0;
        let q = |c: f32| (c * 255.0 + grain).clamp(0.0, 255.0) as u8;
        Rgb([q(ch[0]), q(ch[1]), q(ch[2])])
    })
}

/// Encodes a JPEG at `quality`.
pub fn jpeg_bytes(img: &RgbImage, quality: u8) -> Vec<u8> {
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality)
        .encode_image(img)
        .expect("jpeg encode");
    out
}

/// Hamming distance.
pub fn ham(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}
