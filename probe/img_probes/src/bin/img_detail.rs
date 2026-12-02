//! Detail probe: why a "100 %" pair can show a small visible difference, and
//! which second-stage "detail" measure on an N x N luma grid separates true
//! duplicates from pairs with a small local change.
//!
//! Usage: img_detail <output folder>
//!
//! Writes <folder>\img\ (sources and variants), <folder>\pairs.csv (one row
//! per source/variant pair) and <folder>\summary.txt. Deterministic: the same
//! inputs give the same numbers (rayon results are collected in input order).
//!
//! Sources: the JPEGs under C:\Windows\Web (read only, de-duplicated by
//! bytes, longest side cut to 1920) plus procedural images. Every pair is
//! "source PNG" vs "variant".

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::fmt::Write as _;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use dupimg::{ImageFingerprint, fingerprint_file, grey_base_of_file, transform_buffer};
use fast_image_resize as fir;
use image::{GenericImage, GenericImageView, ImageFormat, Rgb, RgbImage, imageops};
use img_probes::{ham, jpeg_bytes, photo};
use rayon::prelude::*;

/// Grid sizes measured. "32p" (the production base) is added separately.
const SIZES: [usize; 5] = [16, 24, 32, 48, 64];
/// Measure names, in output order.
const MEASURES: [&str; 7] = ["mad", "top1", "top2", "win2", "win3", "win2n", "win3n"];
/// Contrast constant of the normalised measures: r x C0 / (C0 + local std).
const C0: f32 = 10.0;
/// Longest side of a wallpaper source after the cut.
const SRC_MAX_SIDE: u32 = 1920;

// ---------------------------------------------------------------- helpers

fn h64(a: u64, b: u64) -> u64 {
    let mut h = a.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ b.wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    h ^= h >> 31;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 29;
    h
}

fn unit(a: u64, b: u64) -> f32 {
    (h64(a, b) & 0xFFFF) as f32 / 65535.0
}

fn fir_resize(src: &[u8], w: u32, h: u32, dw: u32, dh: u32, pt: fir::PixelType, alg: fir::FilterType) -> Vec<u8> {
    if w == dw && h == dh {
        return src.to_vec();
    }
    let s = fir::images::ImageRef::new(w, h, src, pt).expect("src");
    let mut d = fir::images::Image::new(dw, dh, pt);
    let opt = fir::ResizeOptions::new().resize_alg(fir::ResizeAlg::Convolution(alg));
    fir::Resizer::new().resize(&s, &mut d, &opt).expect("resize");
    d.into_vec()
}

fn resize_rgb(img: &RgbImage, dw: u32, dh: u32) -> RgbImage {
    let v = fir_resize(
        img.as_raw(),
        img.width(),
        img.height(),
        dw,
        dh,
        fir::PixelType::U8x3,
        fir::FilterType::Lanczos3,
    );
    RgbImage::from_raw(dw, dh, v).unwrap()
}

fn luma(img: &RgbImage) -> Vec<u8> {
    img.as_raw()
        .chunks_exact(3)
        .map(|p| ((299 * p[0] as u32 + 587 * p[1] as u32 + 114 * p[2] as u32) / 1000) as u8)
        .collect()
}

fn save_png(p: &Path, img: &RgbImage) {
    img.save_with_format(p, ImageFormat::Png).unwrap();
}

fn save_jpg(p: &Path, img: &RgbImage, q: u8) {
    std::fs::write(p, jpeg_bytes(img, q)).unwrap();
}

fn transform_rgb(img: &RgbImage, k: usize) -> RgbImage {
    let (v, w, h) = transform_buffer(img.as_raw(), img.width() as usize, img.height() as usize, 3, k);
    RgbImage::from_raw(w as u32, h as u32, v).unwrap()
}

// ---------------------------------------------------------------- sources

fn wallpapers() -> Vec<(String, RgbImage)> {
    fn walk(d: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg"))
            {
                out.push(p);
            }
        }
    }
    let mut files = Vec::new();
    walk(Path::new(r"C:\Windows\Web"), &mut files);
    files.sort();
    let mut seen = std::collections::HashSet::new();
    let mut keep = Vec::new();
    for f in files {
        let Ok(bytes) = std::fs::read(&f) else { continue };
        let mut h = DefaultHasher::new();
        bytes.hash(&mut h);
        if !seen.insert((bytes.len(), h.finish())) {
            continue;
        }
        keep.push((f, bytes));
    }
    keep.into_par_iter()
        .filter_map(|(f, bytes)| {
            let img = image::load_from_memory(&bytes).ok()?.to_rgb8();
            let (w, h) = img.dimensions();
            if w.min(h) < 1000 {
                return None;
            }
            let img = if w.max(h) > SRC_MAX_SIDE {
                let f = SRC_MAX_SIDE as f64 / w.max(h) as f64;
                resize_rgb(&img, (w as f64 * f).round() as u32, (h as f64 * f).round() as u32)
            } else {
                img
            };
            let parent = f.parent()?.file_name()?.to_string_lossy().to_string();
            let stem = f.file_stem()?.to_string_lossy().to_string();
            Some((format!("w_{parent}_{stem}"), img))
        })
        .collect()
}

fn procedural() -> Vec<(String, RgbImage)> {
    let grain = |x: u32, y: u32, s: u64| (unit(x as u64 * 7919 + y as u64, s) - 0.5) * 8.0;
    let q = |v: f32| v.round().clamp(0.0, 255.0) as u8;
    let mut v: Vec<(String, RgbImage)> = Vec::new();
    for s in 1..=3 {
        v.push((format!("p_photo{s}"), photo(1600, 1200, s)));
    }
    v.push(("p_portrait".into(), photo(1000, 1500, 7)));
    v.push((
        "p_gradient".into(),
        RgbImage::from_fn(1600, 1000, |x, y| {
            let (u, w) = (x as f32 / 1600.0, y as f32 / 1000.0);
            let g = grain(x, y, 21);
            Rgb([q(40.0 + 180.0 * u + g), q(60.0 + 140.0 * w + g), q(200.0 - 120.0 * (u + w) / 2.0 + g)])
        }),
    ));
    v.push((
        "p_texture".into(),
        RgbImage::from_fn(1600, 1200, |x, y| {
            let (fx, fy) = (x as f32, y as f32);
            let t = 128.0 + 50.0 * (fx / 7.0).sin() + 40.0 * (fy / 5.0 + fx / 13.0).sin() + grain(x, y, 22) * 2.0;
            Rgb([q(t), q(t * 0.8 + 20.0), q(255.0 - t * 0.7)])
        }),
    ));
    v.push((
        "p_shapes".into(),
        RgbImage::from_fn(1600, 1200, |x, y| {
            let (fx, fy) = (x as f32, y as f32);
            let mut c = [230.0f32, 225.0, 210.0];
            if (200.0..700.0).contains(&fx) && (150.0..600.0).contains(&fy) {
                c = [30.0, 90.0, 170.0];
            }
            if (fx - 1100.0).powi(2) + (fy - 500.0).powi(2) < 280.0f32.powi(2) {
                c = [200.0, 60.0, 40.0];
            }
            if (300.0..1400.0).contains(&fx) && (850.0..1000.0).contains(&fy) {
                c = [40.0, 140.0, 60.0];
            }
            let g = grain(x, y, 23);
            Rgb([q(c[0] + g), q(c[1] + g), q(c[2] + g)])
        }),
    ));
    v.push((
        "p_flat".into(),
        RgbImage::from_fn(1600, 1200, |x, y| {
            let w = y as f32 / 1200.0;
            let mut c = [120.0 + 60.0 * w, 170.0 + 40.0 * w, 230.0 - 20.0 * w];
            let (dx, dy) = (x as f32 - 1250.0, y as f32 - 950.0);
            if dx * dx + dy * dy < 90.0 * 90.0 {
                c = [60.0, 50.0, 40.0];
            }
            let g = grain(x, y, 24) * 0.5;
            Rgb([q(c[0] + g), q(c[1] + g), q(c[2] + g)])
        }),
    ));
    let dark = photo(1600, 1200, 11);
    v.push((
        "p_dark".into(),
        RgbImage::from_fn(1600, 1200, |x, y| {
            let p = dark.get_pixel(x, y).0;
            Rgb(p.map(|c| q(c as f32 * 0.15)))
        }),
    ));
    let bright = photo(1600, 1200, 12);
    v.push((
        "p_bright".into(),
        RgbImage::from_fn(1600, 1200, |x, y| {
            let p = bright.get_pixel(x, y).0;
            Rgb(p.map(|c| q(215.0 + c as f32 * 0.16)))
        }),
    ));
    v
}

// ---------------------------------------------------------------- edits

/// A random position of a `bw` x `bh` box inside the image.
fn place(w: u32, h: u32, bw: u32, bh: u32, si: u64, tag: u64) -> (u32, u32) {
    let mx = (w as f32 * 0.04) as u32;
    let my = (h as f32 * 0.04) as u32;
    let rx = w.saturating_sub(bw + 2 * mx).max(1);
    let ry = h.saturating_sub(bh + 2 * my).max(1);
    (mx + (unit(si, tag) * rx as f32) as u32, my + (unit(si, tag + 1000) * ry as f32) as u32)
}

fn mean_luma(img: &RgbImage, x0: u32, y0: u32, bw: u32, bh: u32) -> f32 {
    let mut s = 0u64;
    for y in y0..y0 + bh {
        for x in x0..x0 + bw {
            let p = img.get_pixel(x, y).0;
            s += ((299 * p[0] as u32 + 587 * p[1] as u32 + 114 * p[2] as u32) / 1000) as u64;
        }
    }
    s as f32 / (bw * bh) as f32
}

/// A line of pseudo-text (random 5x7 glyphs) in a box of `frac` of the image
/// area (aspect 8:1), ink of the contrasting colour at `alpha`.
fn text(img: &RgbImage, frac: f32, alpha: f32, si: u64, tag: u64) -> RgbImage {
    let (w, h) = img.dimensions();
    let area = frac * (w * h) as f32;
    let bh = (area / 8.0).sqrt().round() as u32;
    let bw = (bh * 8).min(w - 2);
    let (x0, y0) = place(w, h, bw, bh, si, tag);
    let ink: f32 = if mean_luma(img, x0, y0, bw, bh) < 128.0 { 255.0 } else { 0.0 };
    let px = (bh / 8).max(1); // glyph pixel size; 7 rows + 1 gap
    let cw = px * 6; // 5 columns + 1 gap
    let mut out = img.clone();
    let nchar = bw / cw;
    for c in 0..nchar {
        if unit(si * 131 + c as u64, tag + 7) < 0.12 {
            continue; // a space
        }
        for gy in 0..7u32 {
            for gx in 0..5u32 {
                if unit((c as u64) << 8 | (gy * 5 + gx) as u64, si * 31 + tag) < 0.5 {
                    continue;
                }
                for yy in 0..px {
                    for xx in 0..px {
                        let x = x0 + c * cw + gx * px + xx;
                        let y = y0 + (bh.saturating_sub(7 * px)) / 2 + gy * px + yy;
                        if x < w && y < h {
                            let p = out.get_pixel_mut(x, y);
                            for ch in p.0.iter_mut() {
                                *ch = (*ch as f32 * (1.0 - alpha) + ink * alpha).round() as u8;
                            }
                        }
                    }
                }
            }
        }
    }
    out
}

/// An opaque logo (colour square with a white disc) in a corner.
fn logo(img: &RgbImage, frac: f32, si: u64) -> RgbImage {
    let (w, h) = img.dimensions();
    let s = (frac * (w * h) as f32).sqrt().round() as u32;
    let m = (w.min(h) as f32 * 0.03) as u32;
    let (x0, y0) = match si % 4 {
        0 => (w - s - m, m),
        1 => (m, m),
        2 => (w - s - m, h - s - m),
        _ => (m, h - s - m),
    };
    let pal = [[200u8, 30, 30], [20, 110, 200], [30, 150, 60], [240, 170, 0]];
    let col = pal[(si as usize / 4) % 4];
    let mut out = img.clone();
    let r = s as f32 * 0.3;
    for y in 0..s {
        for x in 0..s {
            let (dx, dy) = (x as f32 - s as f32 / 2.0, y as f32 - s as f32 / 2.0);
            let c = if dx * dx + dy * dy < r * r { [255, 255, 255] } else { col };
            out.put_pixel(x0 + x, y0 + y, Rgb(c));
        }
    }
    out
}

/// A square of `frac` of the area replaced by a square from elsewhere.
fn patch(img: &RgbImage, frac: f32, si: u64, tag: u64) -> RgbImage {
    let (w, h) = img.dimensions();
    let s = (frac * (w * h) as f32).sqrt().round() as u32;
    let (dx, dy) = place(w, h, s, s, si, tag);
    let sx = (dx + w / 2) % (w - s);
    let sy = (dy + h / 3) % (h - s);
    let src = img.view(sx, sy, s, s).to_image();
    let mut out = img.clone();
    out.copy_from(&src, dx, dy).unwrap();
    out
}

/// A strong Gaussian blur (sigma = side / 10) of a square of `frac` of the area.
fn blur(img: &RgbImage, frac: f32, si: u64, tag: u64) -> RgbImage {
    let (w, h) = img.dimensions();
    let s = (frac * (w * h) as f32).sqrt().round() as u32;
    let (x0, y0) = place(w, h, s, s, si, tag);
    let sigma = s as f32 / 10.0;
    let m = (3.0 * sigma) as u32;
    let (cx, cy) = (x0.saturating_sub(m), y0.saturating_sub(m));
    let (cw, ch) = ((x0 + s + m).min(w) - cx, (y0 + s + m).min(h) - cy);
    let crop = img.view(cx, cy, cw, ch).to_image();
    let b = imageops::blur(&crop, sigma);
    let mut out = img.clone();
    for y in 0..s {
        for x in 0..s {
            out.put_pixel(x0 + x, y0 + y, *b.get_pixel(x0 - cx + x, y0 - cy + y));
        }
    }
    out
}

// ---------------------------------------------------------------- variants

struct Pair {
    source: String,
    class: String,
    /// "dup" or "detail".
    kind: &'static str,
    a: PathBuf,
    b: PathBuf,
    /// Search the best transform (rotated / mirrored variants).
    rot: bool,
    /// Detail variants: (percent of area changed by >= 8 luma, mean |dY| in
    /// the changed box) before JPEG. (0, 0) for duplicates.
    truth: (f32, f32),
}

fn make_variants(dir: &Path, si: u64, name: &str, img: &RgbImage) -> Vec<Pair> {
    let a = dir.join(format!("{name}__src.png"));
    save_png(&a, img);
    let (w, h) = img.dimensions();
    let mut out = Vec::new();
    let mut push = |class: String, kind: &'static str, b: PathBuf, rot: bool, truth: (f32, f32)| {
        out.push(Pair { source: name.into(), class, kind, a: a.clone(), b, rot, truth });
    };
    let path = |c: &str, ext: &str| dir.join(format!("{name}__{c}.{ext}"));
    // True duplicates.
    for q in [95u8, 85, 70, 50] {
        let p = path(&format!("q{q}"), "jpg");
        save_jpg(&p, img, q);
        push(format!("dup_q{q}"), "dup", p, false, (0.0, 0.0));
    }
    for pct in [75u32, 50, 25] {
        let small = resize_rgb(img, (w * pct / 100).max(1), (h * pct / 100).max(1));
        let p = path(&format!("s{pct}"), "jpg");
        save_jpg(&p, &small, 90);
        push(format!("dup_s{pct}_q90"), "dup", p, false, (0.0, 0.0));
    }
    let p = path("png2jpg", "jpg");
    save_jpg(&p, img, 90);
    push("dup_png2jpg_q90".into(), "dup", p, false, (0.0, 0.0));
    for (lab, f) in [("bright+3", 1.03f32), ("bright-3", 0.97)] {
        let b = RgbImage::from_fn(w, h, |x, y| {
            Rgb(img.get_pixel(x, y).0.map(|c| (c as f32 * f).round().clamp(0.0, 255.0) as u8))
        });
        let p = path(lab, "png");
        save_png(&p, &b);
        push(format!("dup_{lab}"), "dup", p, false, (0.0, 0.0));
    }
    for (lab, k) in [("rot90", 1usize), ("flipH", 4)] {
        let p = path(lab, "jpg");
        save_jpg(&p, &transform_rgb(img, k), 90);
        push(format!("dup_{lab}_q90"), "dup", p, true, (0.0, 0.0));
    }
    // Detail variants, each as JPEG 90 at full size and after a 50 % downscale.
    let mut det: Vec<(String, RgbImage)> = Vec::new();
    for (i, frac) in [0.005f32, 0.01, 0.02, 0.05].into_iter().enumerate() {
        let f = format!("{}", frac * 100.0);
        det.push((format!("text_lo_{f}"), text(img, frac, 0.3, si, 10 + i as u64)));
        det.push((format!("text_hi_{f}"), text(img, frac, 1.0, si, 20 + i as u64)));
    }
    det.push(("logo_1".into(), logo(img, 0.01, si)));
    det.push(("logo_2".into(), logo(img, 0.02, si)));
    det.push(("patch_1".into(), patch(img, 0.01, si, 30)));
    det.push(("patch_3".into(), patch(img, 0.03, si, 31)));
    det.push(("blur_2".into(), blur(img, 0.02, si, 40)));
    det.push(("blur_5".into(), blur(img, 0.05, si, 41)));
    let la = luma(img);
    for (c, d) in &det {
        let g = ground_truth(&la, &luma(d), w as usize, h as usize);
        let p = path(c, "jpg");
        save_jpg(&p, d, 90);
        push(format!("det_{c}"), "detail", p, false, g);
        let small = resize_rgb(d, (w / 2).max(1), (h / 2).max(1));
        let p = path(&format!("{c}_half"), "jpg");
        save_jpg(&p, &small, 90);
        push(format!("det_{c}_half"), "detail", p, false, g);
    }
    // One detail variant that is also rotated: the grid must follow the transform.
    let t = &det.iter().find(|(c, _)| c == "text_hi_2").unwrap().1;
    let g = ground_truth(&la, &luma(t), w as usize, h as usize);
    let p = path("text_hi_2_rot90", "jpg");
    save_jpg(&p, &transform_rgb(t, 1), 90);
    push("det_text_hi_2_rot90".into(), "detail", p, true, g);
    out
}

/// What the edit really changed, before any JPEG: the percent of the area
/// whose luma moved by >= 8, and the mean |luma change| over the bounding
/// box of those pixels (0 when nothing moved by 8).
fn ground_truth(a: &[u8], b: &[u8], w: usize, h: usize) -> (f32, f32) {
    let (mut cnt, mut x0, mut y0, mut x1, mut y1) = (0usize, w, h, 0usize, 0usize);
    for y in 0..h {
        for x in 0..w {
            if a[y * w + x].abs_diff(b[y * w + x]) >= 8 {
                cnt += 1;
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    if cnt == 0 {
        return (0.0, 0.0);
    }
    let mut s = 0u64;
    for y in y0..=y1 {
        for x in x0..=x1 {
            s += a[y * w + x].abs_diff(b[y * w + x]) as u64;
        }
    }
    let n = ((x1 - x0 + 1) * (y1 - y0 + 1)) as f32;
    (100.0 * cnt as f32 / (w * h) as f32, s as f32 / n)
}

// ---------------------------------------------------------------- features

struct Feat {
    fp: ImageFingerprint,
    /// Grids for SIZES, then the production 32x32 base.
    grids: Vec<Vec<u8>>,
}

/// dupimg's DCT size rule (DESIGN 3 step 2), copied: the smallest scale in
/// eighths whose shortest side is still >= 256.
fn dct_scale(w: u32, h: u32) -> u32 {
    let sl = |len: u32, s: u32| ((len as u64 * s as u64).saturating_sub(1) / 8 + 1) as u32;
    [1u32, 2, 4].into_iter().find(|&s| sl(w, s) >= 256 && sl(h, s) >= 256).unwrap_or(8)
}

fn features(p: &Path) -> Feat {
    let fp = fingerprint_file(p).expect("readable");
    let img = image::open(p).expect("decode").to_rgb8();
    let (w, h) = img.dimensions();
    let mut l = luma(&img);
    let (mut lw, mut lh) = (w, h);
    // A JPEG is decoded at a DCT scale in production; emulate it with a box
    // filter to the same size (the probe cannot reach dupimg's decoder).
    if p.extension().is_some_and(|e| e == "jpg") {
        let s = dct_scale(w, h);
        if s < 8 {
            let sl = |len: u32| ((len as u64 * s as u64).saturating_sub(1) / 8 + 1) as u32;
            let (dw, dh) = (sl(w), sl(h));
            l = fir_resize(&l, w, h, dw, dh, fir::PixelType::U8, fir::FilterType::Box);
            (lw, lh) = (dw, dh);
        }
    }
    let mut grids: Vec<Vec<u8>> = SIZES
        .iter()
        .map(|&n| fir_resize(&l, lw, lh, n as u32, n as u32, fir::PixelType::U8, fir::FilterType::Lanczos3))
        .collect();
    let base = grey_base_of_file(p).expect("base").to_vec();
    // Grids derived from the production base (Lanczos3 32 -> N): they carry
    // the real decode path, which the emulated grids above only approximate.
    for n in [16u32, 24] {
        grids.push(fir_resize(&base, 32, 32, n, n, fir::PixelType::U8, fir::FilterType::Lanczos3));
    }
    grids.insert(SIZES.len(), base);
    Feat { fp, grids }
}

// ---------------------------------------------------------------- measures

fn window_max(r: &[f32], n: usize, s: usize) -> f32 {
    let mut best = 0f32;
    for y in 0..=n - s {
        for x in 0..=n - s {
            let mut t = 0.0;
            for yy in 0..s {
                for xx in 0..s {
                    t += r[(y + yy) * n + x + xx];
                }
            }
            best = best.max(t / (s * s) as f32);
        }
    }
    best
}

/// The seven measures on the residual of grid `b` against grid `a` (already
/// transformed). Residual `mode`: 0 "off" removes the mean offset; 1 "gain"
/// also a global gain clamped to 0.9..1.1; 2 "hist" maps a through the
/// monotone tone curve that matches its value distribution to b's (quantile
/// mapping, tie groups of a averaged), which absorbs brightness, contrast,
/// gamma and clipping but not a local change.
fn measures(a: &[u8], b: &[u8], n: usize, mode: u8) -> [f32; 7] {
    let gain = mode == 1;
    let m = (n * n) as f32;
    let af: Vec<f32> = a.iter().map(|&v| v as f32).collect();
    let bf: Vec<f32> = b.iter().map(|&v| v as f32).collect();
    let ma = af.iter().sum::<f32>() / m;
    let mb = bf.iter().sum::<f32>() / m;
    let g = if gain {
        let (mut sab, mut saa) = (0f32, 0f32);
        for (x, y) in af.iter().zip(&bf) {
            sab += (x - ma) * (y - mb);
            saa += (x - ma) * (x - ma);
        }
        if saa > 0.0 { (sab / saa).clamp(0.9, 1.1) } else { 1.0 }
    } else {
        1.0
    };
    let r: Vec<f32> = if mode >= 2 {
        let mut ia: Vec<usize> = (0..a.len()).collect();
        ia.sort_by_key(|&i| (a[i], i));
        let mut sb = bf.clone();
        sb.sort_by(f32::total_cmp);
        let mut map = [0f32; 256];
        let mut j = 0;
        while j < ia.len() {
            let v = a[ia[j]];
            let mut e = j;
            while e < ia.len() && a[ia[e]] == v {
                e += 1;
            }
            map[v as usize] = sb[j..e].iter().sum::<f32>() / (e - j) as f32;
            j = e;
        }
        let ha: Vec<f32> = a.iter().map(|&x| map[x as usize]).collect();
        if mode == 2 {
            ha.iter().zip(&bf).map(|(x, y)| (y - x).abs()).collect()
        } else {
            // Shift tolerant: how far each value lies outside the range of
            // the other grid's cross (self + 4 neighbours), both ways.
            let range = |g: &[f32], i: usize| {
                let (x, y) = (i % n, i / n);
                let mut lo = g[i];
                let mut hi = g[i];
                let mut f = |j: usize| {
                    lo = lo.min(g[j]);
                    hi = hi.max(g[j]);
                };
                if x > 0 {
                    f(i - 1);
                }
                if x + 1 < n {
                    f(i + 1);
                }
                if y > 0 {
                    f(i - n);
                }
                if y + 1 < n {
                    f(i + n);
                }
                (lo, hi)
            };
            let out = |v: f32, (lo, hi): (f32, f32)| (lo - v).max(v - hi).max(0.0);
            (0..n * n)
                .map(|i| out(bf[i], range(&ha, i)).max(out(ha[i], range(&bf, i))))
                .collect()
        }
    } else {
        af.iter().zip(&bf).map(|(x, y)| ((y - mb) - g * (x - ma)).abs()).collect()
    };
    let mad = r.iter().sum::<f32>() / m;
    let mut sorted = r.clone();
    sorted.sort_by(|x, y| y.total_cmp(x));
    let top = |f: f32| {
        let k = ((f * m).ceil() as usize).max(1);
        sorted[..k].iter().sum::<f32>() / k as f32
    };
    // Local contrast of a: std over the 3x3 neighbourhood (clamped at borders).
    let mut rn = vec![0f32; n * n];
    for y in 0..n {
        for x in 0..n {
            let (mut s, mut s2, mut c) = (0f32, 0f32, 0f32);
            for yy in y.saturating_sub(1)..(y + 2).min(n) {
                for xx in x.saturating_sub(1)..(x + 2).min(n) {
                    let v = af[yy * n + xx];
                    s += v;
                    s2 += v * v;
                    c += 1.0;
                }
            }
            let sd = (s2 / c - (s / c).powi(2)).max(0.0).sqrt();
            rn[y * n + x] = r[y * n + x] * C0 / (C0 + sd);
        }
    }
    [
        mad,
        top(0.01),
        top(0.02),
        window_max(&r, n, 2),
        window_max(&r, n, 3),
        window_max(&rn, n, 2),
        window_max(&rn, n, 3),
    ]
}

fn max_dist(m: u32) -> u32 {
    (64 * (100 - m) + 50) / 100
}

fn colour_limit(m: u32) -> u32 {
    let t = (0.03 + (100 - m) as f64 * 0.002).clamp(0.03, 0.09);
    (t * 4080.0 + 1e-9).floor() as u32
}

fn colour_sum(a: &[u8; 48], k: usize, b: &[u8; 48]) -> u32 {
    let (ta, _, _) = transform_buffer(a, 4, 4, 3, k);
    ta.chunks_exact(3)
        .zip(b.chunks_exact(3))
        .map(|(p, q)| p.iter().zip(q).map(|(x, y)| x.abs_diff(*y) as u32).max().unwrap())
        .sum()
}

fn match_pct(d: u32) -> f64 {
    ((64 - d.min(64)) as f64 * 1000.0 / 64.0).round() / 10.0
}

// ---------------------------------------------------------------- main

fn main() {
    let out = PathBuf::from(std::env::args().nth(1).expect("output folder"));
    let dir = out.join("img");
    std::fs::create_dir_all(&dir).unwrap();

    let mut sources = wallpapers();
    sources.extend(procedural());
    eprintln!("{} sources", sources.len());

    let pairs: Vec<Pair> = sources
        .par_iter()
        .enumerate()
        .flat_map_iter(|(i, (name, img))| make_variants(&dir, i as u64 + 1, name, img))
        .collect();
    eprintln!("{} pairs", pairs.len());

    let mut files: Vec<PathBuf> = pairs.iter().flat_map(|p| [p.a.clone(), p.b.clone()]).collect();
    files.sort();
    files.dedup();
    let feats: HashMap<PathBuf, Feat> = files
        .par_iter()
        .map(|p| (p.clone(), features(p)))
        .collect::<Vec<_>>()
        .into_iter()
        .collect();

    // Emulated 32 grid vs the production base.
    let (mut emax, mut esum, mut ecnt) = (0u8, 0u64, 0u64);
    let mut eworst = String::new();
    for f in &files {
        for (x, y) in feats[f].grids[2].iter().zip(&feats[f].grids[5]) {
            let d = x.abs_diff(*y);
            if d > emax {
                eworst = f.file_name().unwrap().to_string_lossy().to_string();
            }
            emax = emax.max(d);
            esum += d as u64;
            ecnt += 1;
        }
    }
    let mut eper: Vec<(f64, String)> = files
        .iter()
        .map(|f| {
            let g = &feats[f].grids;
            let s: u32 = g[2].iter().zip(&g[5]).map(|(x, y)| x.abs_diff(*y) as u32).sum();
            (s as f64 / 1024.0, f.file_name().unwrap().to_string_lossy().to_string())
        })
        .collect();
    eper.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let eper_txt: String = eper[..8].iter().map(|(m, f)| format!("  {m:.2} {f}\n")).collect();

    let labels: Vec<String> = SIZES
        .iter()
        .map(|n| n.to_string())
        .chain(["32p".to_string(), "16p".to_string(), "24p".to_string()])
        .collect();
    let grid_n: Vec<usize> = SIZES.iter().copied().chain([32, 16, 24]).collect();
    let mut cols: Vec<String> = Vec::new();
    for l in &labels {
        for res in ["off", "gain", "hist", "hrng"] {
            for m in MEASURES {
                cols.push(format!("{m}_{res}_{l}"));
            }
        }
    }
    // The recommended measure is not symmetric (the tone curve maps a to b):
    // the other direction and the larger of the two.
    cols.push("win2_hist_16p_rev".into());
    cols.push("win2_hist_16p_sym".into());

    struct Row {
        p: usize,
        dh: u32,
        ph: u32,
        colour: f64,
        pct: f64,
        pass: [bool; 3],
        k: usize,
        vals: Vec<f32>,
    }
    let rows: Vec<Row> = pairs
        .par_iter()
        .enumerate()
        .map(|(pi, pr)| {
            let (fa, fb) = (&feats[&pr.a], &feats[&pr.b]);
            let key = |k: usize| {
                let dh = ham(fa.fp.variants[k].0, fb.fp.dhash);
                let ph = ham(fa.fp.variants[k].1, fb.fp.phash);
                (dh.max(ph), dh + ph, colour_sum(&fa.fp.colour, k, &fb.fp.colour))
            };
            let k = if pr.rot { (0..8).min_by_key(|&k| key(k)).unwrap() } else { 0 };
            let dh = ham(fa.fp.variants[k].0, fb.fp.dhash);
            let ph = ham(fa.fp.variants[k].1, fb.fp.phash);
            let cs = colour_sum(&fa.fp.colour, k, &fb.fp.colour);
            let pass = [100u32, 95, 90].map(|m| dh <= max_dist(m) && ph <= max_dist(m) && cs <= colour_limit(m));
            let mut vals = Vec::new();
            for (gi, &n) in grid_n.iter().enumerate() {
                let (ta, _, _) = transform_buffer(&fa.grids[gi], n, n, 1, k);
                for mode in [0u8, 1, 2, 3] {
                    vals.extend(measures(&ta, &fb.grids[gi], n, mode));
                }
            }
            let (ta16, _, _) = transform_buffer(&fa.grids[6], 16, 16, 1, k);
            let fwd = measures(&ta16, &fb.grids[6], 16, 2)[3];
            let rev = measures(&fb.grids[6], &ta16, 16, 2)[3];
            vals.push(rev);
            vals.push(fwd.max(rev));
            Row {
                p: pi,
                dh,
                ph,
                colour: cs as f64 / 4080.0,
                pct: match_pct(dh.max(ph)),
                pass,
                k,
                vals,
            }
        })
        .collect();

    // pairs.csv
    let mut csv = String::from("source,class,kind,variant,changed_pct,changed_dy,k,dh,ph,colour,hash_pct,pass100,pass95,pass90");
    for c in &cols {
        csv.push(',');
        csv.push_str(c);
    }
    csv.push('\n');
    for r in &rows {
        let pr = &pairs[r.p];
        let _ = write!(
            csv,
            "{},{},{},{},{:.3},{:.2},{},{},{},{:.4},{:.1},{},{},{}",
            pr.source,
            pr.class,
            pr.kind,
            pr.b.file_name().unwrap().to_string_lossy(),
            pr.truth.0,
            pr.truth.1,
            r.k,
            r.dh,
            r.ph,
            r.colour,
            r.pct,
            r.pass[0] as u8,
            r.pass[1] as u8,
            r.pass[2] as u8
        );
        for v in &r.vals {
            let _ = write!(csv, ",{v:.3}");
        }
        csv.push('\n');
    }
    std::fs::write(out.join("pairs.csv"), csv).unwrap();

    // summary.txt
    let mut s = String::new();
    let _ = writeln!(s, "sources {}, pairs {}", sources.len(), pairs.len());
    let _ = writeln!(
        s,
        "emulated 32x32 grid vs production base: max |diff| {emax} ({eworst}), mean {:.3}",
        esum as f64 / ecnt as f64
    );
    let _ = write!(s, "files with the largest mean |emulated - production|:\n{eper_txt}");
    // Where the production base of a true duplicate differs most: the
    // |diff| map (32x32, / 2, capped at 9) of the q95 duplicate with the
    // largest single-cell difference.
    let worst = pairs
        .iter()
        .filter(|p| p.class == "dup_q95")
        .max_by_key(|p| {
            let (a, b) = (&feats[&p.a].grids[5], &feats[&p.b].grids[5]);
            a.iter().zip(b.iter()).map(|(x, y)| x.abs_diff(*y)).max().unwrap()
        })
        .unwrap();
    let _ = writeln!(s, "\n|production base diff| / 2 of {} (q95 vs source):", worst.source);
    let (a, b) = (&feats[&worst.a].grids[5], &feats[&worst.b].grids[5]);
    for y in 0..32 {
        let line: String = (0..32)
            .map(|x| char::from(b'0' + (a[y * 32 + x].abs_diff(b[y * 32 + x]) / 2).min(9)))
            .collect();
        let _ = writeln!(s, "  {line}");
    }
    let mut classes: Vec<String> = pairs.iter().map(|p| p.class.clone()).collect();
    classes.sort();
    classes.dedup();
    let _ = writeln!(s, "\nclass: n, at 100 %, pass@100, pass@95, pass@90, max dh, max ph, max colour");
    for c in &classes {
        let rs: Vec<&Row> = rows.iter().filter(|r| &pairs[r.p].class == c).collect();
        let n = rs.len();
        let at100 = rs.iter().filter(|r| r.pct == 100.0).count();
        let cnt = |i: usize| rs.iter().filter(|r| r.pass[i]).count();
        let _ = writeln!(
            s,
            "{c:28} {n:3} {at100:3} {:3} {:3} {:3} {:3} {:3} {:.4}",
            cnt(0),
            cnt(1),
            cnt(2),
            rs.iter().map(|r| r.dh).max().unwrap(),
            rs.iter().map(|r| r.ph).max().unwrap(),
            rs.iter().map(|r| r.colour).fold(0.0, f64::max)
        );
    }
    let det: Vec<&String> = classes.iter().filter(|c| c.starts_with("det_")).collect();
    let _ = write!(s, "\n{:18} {:>7}", "measure", "dupmax");
    for c in &det {
        let _ = write!(s, " {:>8}", &c[4..c.len().min(12)]);
    }
    let _ = writeln!(s, "   (min over each detail class; detail columns cut to 8 chars, see order below)");
    for (ci, col) in cols.iter().enumerate() {
        let dmax = rows
            .iter()
            .filter(|r| pairs[r.p].kind == "dup")
            .map(|r| r.vals[ci])
            .fold(0f32, f32::max);
        let _ = write!(s, "{col:18} {dmax:7.2}");
        for c in &det {
            let mn = rows
                .iter()
                .filter(|r| &&pairs[r.p].class == c)
                .map(|r| r.vals[ci])
                .fold(f32::MAX, f32::min);
            let _ = write!(s, " {mn:8.2}");
        }
        s.push('\n');
    }
    let _ = writeln!(s, "\ndetail class order:");
    for c in &det {
        let _ = writeln!(s, "  {c}");
    }
    std::fs::write(out.join("summary.txt"), &s).unwrap();
    println!("{s}");
}
