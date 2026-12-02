//! dupimg: decoding, fingerprints and thumbnails. See docs/DESIGN.md
//! sections 3 and 10.
//!
//! Decoders: the `image` crate for every native format, `jpeg-decoder` for
//! JPEG with IDCT scaling (zune-jpeg, the `image` crate's JPEG backend, has
//! no scaled decode), and WIC as the fallback on Windows.

mod decode;
mod hash;
mod pixels;
mod thumbs;
#[cfg(windows)]
mod wic;

use std::io::Read;
use std::path::Path;

pub use decode::{JpegMode, MIN_SIDE as DECODE_MIN_SIDE};
pub use hash::{
    BASE_N, Base, DETAIL_N, Detail, colour_dist, detail_grid, dhash, phash, transform_base,
    variants,
};
pub use pixels::transform_buffer;
pub use thumbs::{
    BUCKETS, DEFAULT_THUMB_BUDGET, JPEG_QUALITY, ThumbCache, ThumbError, Thumbnail, bucket,
    render_thumbnail,
};
#[cfg(windows)]
pub use wic::{WicCodec, encode_heic, encode_jpegxr, installed_decoders, installed_encoders};

use decode::{Need, Source};

/// The fingerprint algorithm version. Bump it on any change to DESIGN 3
/// steps 2-8 that alters output; the cache rejects rows of another version.
/// 2: one decode size rule for every path (S = [`DECODE_MIN_SIDE`] = 256),
/// WIC's JPEG codec with DCT scaling, no Fant pre-scale before the base.
/// 3: the 16×16 detail grid ([`detail_grid`]) for the detail check.
pub const ALGO_VERSION: u32 = 3;

/// Files above this size are hashed by streaming and decoded from the path.
pub(crate) const LARGE_FILE: u64 = 512 * 1024 * 1024;

/// The fingerprint of one file. Same fields as dupcore's `Fingerprint`
/// (DESIGN 3); the app maps one to the other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageFingerprint {
    /// BLAKE3-256 of the file bytes.
    pub content_hash: [u8; 32],
    /// False when no decoder could decode the file.
    pub decodable: bool,
    /// Full resolution after EXIF orientation; 0 if not decodable.
    pub width: u32,
    /// Full resolution after EXIF orientation; 0 if not decodable.
    pub height: u32,
    /// "JPEG", "PNG", "HEIC", …; the upper-cased extension if not decodable.
    pub format: String,
    /// dHash of the oriented image (== `variants[0].0`).
    pub dhash: u64,
    /// pHash of the oriented image (== `variants[0].1`).
    pub phash: u64,
    /// 4×4 grid, row-major, RGB per cell, oriented.
    pub colour: [u8; 48],
    /// (dHash, pHash) of Tₖ(base), k = 0..7.
    pub variants: [(u64, u64); 8],
    /// 16×16 grey grid of the base (Lanczos3), row-major, oriented; all zero
    /// if not decodable.
    pub detail: Detail,
}

/// The lower-cased extension of `path`, or "".
pub(crate) fn ext_lower(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default()
}

/// Fingerprints one file (DESIGN 3 steps 1-9). The file is read once.
///
/// `Err` only when the file cannot be read. A file no decoder can decode
/// gives `Ok` with `decodable: false` and its content hash.
pub fn fingerprint_file(path: &Path) -> Result<ImageFingerprint, String> {
    fingerprint_file_with(path, JpegMode::Scaled)
}

/// [`fingerprint_file`] with a chosen JPEG decoder. Probe use only.
#[doc(hidden)]
pub fn fingerprint_file_with(path: &Path, mode: JpegMode) -> Result<ImageFingerprint, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    let ext = ext_lower(path);
    if meta.len() > LARGE_FILE {
        let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let mut h = blake3::Hasher::new();
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = f.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
        }
        Ok(compute(
            Source::Path(path),
            &ext,
            *h.finalize().as_bytes(),
            mode,
        ))
    } else {
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        let hash = *blake3::hash(&bytes).as_bytes();
        Ok(compute(Source::Bytes(&bytes), &ext, hash, mode))
    }
}

/// The oriented 32×32 grey base of a file, or None if not decodable.
/// Test and probe helper.
#[doc(hidden)]
pub fn grey_base_of_file(path: &Path) -> Option<Base> {
    let bytes = std::fs::read(path).ok()?;
    let ext = ext_lower(path);
    let src = Source::Bytes(&bytes);
    decode::guarded(|| {
        let k = decode::orientation(src);
        let d = decode::decode(src, &ext, Need::Fingerprint, JpegMode::Scaled)?;
        let k = decode::display_transform(k, &d.format);
        hash::features(&d.pixels.transformed(k)).map(|f| f.0)
    })
}

/// Seconds spent in each stage of [`fingerprint_file`] for one file:
/// read, BLAKE3, EXIF orientation, decode, orient pixels, luma, resize to
/// the base, colour grid, variants. None if not decodable. Probe use only.
#[doc(hidden)]
pub fn fingerprint_stages(path: &Path, mode: JpegMode) -> Option<[f64; 9]> {
    use std::time::Instant;
    let mut t = [0.0; 9];
    let mut clock = Instant::now();
    let mut lap = |i: usize, t: &mut [f64; 9]| {
        t[i] = clock.elapsed().as_secs_f64();
        clock = Instant::now();
    };
    let bytes = std::fs::read(path).ok()?;
    lap(0, &mut t);
    let _ = std::hint::black_box(blake3::hash(&bytes));
    lap(1, &mut t);
    let ext = ext_lower(path);
    let src = Source::Bytes(&bytes);
    let k = decode::orientation(src);
    lap(2, &mut t);
    let d = decode::decode(src, &ext, Need::Fingerprint, mode)?;
    lap(3, &mut t);
    let px = d
        .pixels
        .transformed(decode::display_transform(k, &d.format));
    lap(4, &mut t);
    let luma = hash::luma_plane(&px)?;
    lap(5, &mut t);
    let base = hash::base_from_luma(&luma, px.w, px.h)?;
    lap(6, &mut t);
    let _ = std::hint::black_box(hash::colour_grid(&px));
    lap(7, &mut t);
    let _ = std::hint::black_box(hash::variants(&base));
    lap(8, &mut t);
    Some(t)
}

fn compute(src: Source<'_>, ext: &str, content_hash: [u8; 32], mode: JpegMode) -> ImageFingerprint {
    let decoded = decode::guarded(|| {
        let k = decode::orientation(src);
        let d = decode::decode(src, ext, Need::Fingerprint, mode)?;
        let k = decode::display_transform(k, &d.format);
        let (w, h) = if pixels::swaps_axes(k) {
            (d.full_h, d.full_w)
        } else {
            (d.full_w, d.full_h)
        };
        let px = d.pixels.transformed(k);
        let (base, colour) = hash::features(&px)?;
        Some((
            w,
            h,
            d.format,
            colour,
            hash::variants(&base),
            hash::detail_grid(&base),
        ))
    });
    match decoded {
        Some((width, height, format, colour, variants, detail)) => ImageFingerprint {
            content_hash,
            decodable: true,
            width,
            height,
            format,
            dhash: variants[0].0,
            phash: variants[0].1,
            colour,
            variants,
            detail,
        },
        None => ImageFingerprint {
            content_hash,
            decodable: false,
            width: 0,
            height: 0,
            format: ext.to_uppercase(),
            dhash: 0,
            phash: 0,
            colour: [0; 48],
            variants: [(0, 0); 8],
            detail: [0; DETAIL_N * DETAIL_N],
        },
    }
}
