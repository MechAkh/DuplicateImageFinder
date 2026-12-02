//! Grey base, pHash, dHash, colour signature and dihedral variants
//! (DESIGN 3, steps 4-8).

use std::sync::OnceLock;

use fast_image_resize as fir;

use crate::pixels::{Pixels, transform_buffer};

/// Side of the square grey base.
pub const BASE_N: usize = 32;

/// The 32×32 grey base, row-major.
pub type Base = [u8; BASE_N * BASE_N];

/// The one resampler used for every file: a Lanczos3 convolution whose
/// support widens with the scale factor, so a downscale is antialiased.
fn resize_options() -> fir::ResizeOptions {
    fir::ResizeOptions::new().resize_alg(fir::ResizeAlg::Convolution(fir::FilterType::Lanczos3))
}

/// Resizes an 8-bit buffer with `pt` pixels to `dw`×`dh`.
pub(crate) fn resize_u8(
    src: &[u8],
    w: u32,
    h: u32,
    dw: u32,
    dh: u32,
    pt: fir::PixelType,
) -> Option<Vec<u8>> {
    if w == dw && h == dh {
        return Some(src.to_vec());
    }
    let src_img = fir::images::ImageRef::new(w, h, src, pt).ok()?;
    let mut dst = fir::images::Image::new(dw, dh, pt);
    let mut resizer = fir::Resizer::new();
    resizer.resize(&src_img, &mut dst, &resize_options()).ok()?;
    Some(dst.into_vec())
}

/// Side of the square detail grid.
pub const DETAIL_N: usize = 16;

/// The 16×16 grey detail grid, row-major, oriented like the base.
pub type Detail = [u8; DETAIL_N * DETAIL_N];

/// The detail grid of a base (DESIGN 3 step 9): the 32×32 base resized to
/// 16×16 with the one resampler (Lanczos3), as the detail probe measured it
/// ("16p").
pub fn detail_grid(base: &Base) -> Detail {
    let small = resize_u8(
        base,
        BASE_N as u32,
        BASE_N as u32,
        DETAIL_N as u32,
        DETAIL_N as u32,
        fir::PixelType::U8,
    )
    .unwrap_or_else(|| vec![0; DETAIL_N * DETAIL_N]);
    let mut out = [0u8; DETAIL_N * DETAIL_N];
    out.copy_from_slice(&small);
    out
}

/// Luma plane (alpha over mid grey) and 4×4 colour grid of an oriented image.
pub(crate) fn features(px: &Pixels) -> Option<(Base, [u8; 48])> {
    let luma = luma_plane(px)?;
    Some((base_from_luma(&luma, px.w, px.h)?, colour_grid(px)))
}

/// The luma plane, (299R + 587G + 114B) / 1000 with alpha over grey 128.
pub(crate) fn luma_plane(px: &Pixels) -> Option<Vec<u8>> {
    let n = (px.w as usize).checked_mul(px.h as usize)?;
    Some(match px.ch {
        1 => px.data[..n].to_vec(),
        3 => px.data[..n * 3]
            .as_chunks::<3>()
            .0
            .iter()
            .map(|p| ((299 * p[0] as u32 + 587 * p[1] as u32 + 114 * p[2] as u32) / 1000) as u8)
            .collect(),
        _ => (0..n)
            .map(|i| {
                let (r, g, b) = px.rgb_over_grey(i);
                ((299 * r + 587 * g + 114 * b) / 1000) as u8
            })
            .collect(),
    })
}

/// The one Lanczos3 resize of the luma plane to the 32×32 base.
pub(crate) fn base_from_luma(luma: &[u8], w: u32, h: u32) -> Option<Base> {
    let small = resize_u8(luma, w, h, BASE_N as u32, BASE_N as u32, fir::PixelType::U8)?;
    let mut base = [0u8; BASE_N * BASE_N];
    base.copy_from_slice(&small);
    Some(base)
}

/// Cell ranges along one axis of length `len`: cell c covers
/// [floor(c·len/4), floor((c+1)·len/4)), widened to at least one pixel.
fn cell_ranges(len: usize) -> [(usize, usize); 4] {
    let mut r = [(0, 1); 4];
    for (c, slot) in r.iter_mut().enumerate() {
        let lo = (c * len / 4).min(len - 1);
        let hi = ((c + 1) * len / 4).max(lo + 1).min(len);
        *slot = (lo, hi);
    }
    r
}

/// Area average of the oriented RGB image (alpha over grey) to 4×4 cells.
pub(crate) fn colour_grid(px: &Pixels) -> [u8; 48] {
    let (w, h) = (px.w as usize, px.h as usize);
    let xs = cell_ranges(w);
    let ys = cell_ranges(h);
    let mut out = [0u8; 48];
    for (cy, &(y0, y1)) in ys.iter().enumerate() {
        for (cx, &(x0, x1)) in xs.iter().enumerate() {
            let (mut sr, mut sg, mut sb) = (0u64, 0u64, 0u64);
            for y in y0..y1 {
                for x in x0..x1 {
                    let (r, g, b) = px.rgb_over_grey(y * w + x);
                    sr += r as u64;
                    sg += g as u64;
                    sb += b as u64;
                }
            }
            let cnt = ((y1 - y0) * (x1 - x0)) as u64;
            let o = (cy * 4 + cx) * 3;
            out[o] = ((sr + cnt / 2) / cnt) as u8;
            out[o + 1] = ((sg + cnt / 2) / cnt) as u8;
            out[o + 2] = ((sb + cnt / 2) / cnt) as u8;
        }
    }
    out
}

/// The first 8 rows of the orthonormal 32-point DCT-II basis.
fn dct_rows() -> &'static [[f64; BASE_N]; 8] {
    static M: OnceLock<[[f64; BASE_N]; 8]> = OnceLock::new();
    M.get_or_init(|| {
        let n = BASE_N as f64;
        let mut m = [[0.0; BASE_N]; 8];
        for (u, row) in m.iter_mut().enumerate() {
            let c = if u == 0 {
                (1.0 / n).sqrt()
            } else {
                (2.0 / n).sqrt()
            };
            for (i, v) in row.iter_mut().enumerate() {
                *v = c
                    * (std::f64::consts::PI * (2.0 * i as f64 + 1.0) * u as f64 / (2.0 * n)).cos();
            }
        }
        m
    })
}

/// pHash of a 32×32 base: top-left 8×8 of the orthonormal 2-D DCT-II
/// (row = vertical frequency), bit = value > median, row-major, MSB first.
pub fn phash(base: &Base) -> u64 {
    let m = dct_rows();
    // A = M8 · X (8×32), then C = A · M8ᵀ (8×8).
    let mut a = [[0.0f64; BASE_N]; 8];
    for (u, arow) in a.iter_mut().enumerate() {
        for i in 0..BASE_N {
            let mu = m[u][i];
            let xrow = &base[i * BASE_N..(i + 1) * BASE_N];
            for (j, av) in arow.iter_mut().enumerate() {
                *av += mu * xrow[j] as f64;
            }
        }
    }
    let mut c = [0.0f64; 64];
    for u in 0..8 {
        for v in 0..8 {
            let mut s = 0.0;
            for j in 0..BASE_N {
                s += a[u][j] * m[v][j];
            }
            c[u * 8 + v] = s;
        }
    }
    let mut sorted = c;
    sorted.sort_by(f64::total_cmp);
    let median = (sorted[31] + sorted[32]) / 2.0;
    c.iter()
        .fold(0u64, |acc, &v| (acc << 1) | u64::from(v > median))
}

/// dHash of a 32×32 base: resized to 9×8 (antialiased),
/// bit(r, c) = px[r][c+1] > px[r][c], row-major, MSB first.
pub fn dhash(base: &Base) -> u64 {
    let small = resize_u8(base, BASE_N as u32, BASE_N as u32, 9, 8, fir::PixelType::U8)
        .unwrap_or_else(|| vec![0; 72]);
    let mut h = 0u64;
    for r in 0..8 {
        for c in 0..8 {
            h = (h << 1) | u64::from(small[r * 9 + c + 1] > small[r * 9 + c]);
        }
    }
    h
}

/// Applies DESIGN transform `k` to the base.
pub fn transform_base(base: &Base, k: usize) -> Base {
    let (v, _, _) = transform_buffer(base, BASE_N, BASE_N, 1, k);
    let mut out = [0u8; BASE_N * BASE_N];
    out.copy_from_slice(&v);
    out
}

/// (dHash, pHash) of Tₖ(base) for k = 0..7.
pub fn variants(base: &Base) -> [(u64, u64); 8] {
    let mut out = [(0, 0); 8];
    for (k, slot) in out.iter_mut().enumerate() {
        let t = transform_base(base, k);
        *slot = (dhash(&t), phash(&t));
    }
    out
}

/// DESIGN 4 colour distance: mean over the 16 cells of
/// max(|ΔR|, |ΔG|, |ΔB|) / 255.
pub fn colour_dist(a: &[u8; 48], b: &[u8; 48]) -> f32 {
    let sum: u32 = a
        .as_chunks::<3>()
        .0
        .iter()
        .zip(b.as_chunks::<3>().0.iter())
        .map(|(p, q)| {
            p.iter()
                .zip(q)
                .map(|(x, y)| x.abs_diff(*y) as u32)
                .max()
                .unwrap_or(0)
        })
        .sum();
    sum as f32 / (16.0 * 255.0)
}
