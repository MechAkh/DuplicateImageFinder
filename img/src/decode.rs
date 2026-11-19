//! Decoding: native decoders, the scaled JPEG path, then WIC (DESIGN 3 step 2),
//! and EXIF orientation (step 3).

use std::fs::File;
use std::io::{BufRead, BufReader, Cursor, Read, Seek};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use image::ImageFormat;

use crate::pixels::{Pixels, exif_to_transform};

/// Where the encoded bytes come from: memory (the normal case) or the path
/// (files over 512 MB, which are never read into memory whole).
#[derive(Clone, Copy)]
pub(crate) enum Source<'a> {
    Bytes(&'a [u8]),
    Path(&'a Path),
}

/// What resolution the caller needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Need {
    /// Fingerprint: the smallest DCT scale with the shortest side
    /// ≥ [`MIN_SIDE`] where the decoder can scale, else full size.
    Fingerprint,
    /// Thumbnail fitted into a box of this many pixels.
    Fit(u32),
}

/// Which JPEG decoder runs. Only the probe uses anything but `Scaled`.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JpegMode {
    /// jpeg-decoder with IDCT scaling (the production path).
    Scaled,
    /// jpeg-decoder at full size.
    FullJpegDecoder,
    /// The `image` crate's own JPEG backend (zune-jpeg) at full size.
    FullImageCrate,
    /// jpeg-decoder scaled so both sides stay at least this many pixels.
    ScaledMinSide(u32),
    /// WIC's JPEG codec with its DCT scaling to the same size rule
    /// (Windows; elsewhere jpeg-decoder).
    WicNative(u32),
    /// WIC's JPEG codec through IWICBitmapScaler (Fant) to the same size.
    WicFant(u32),
}

impl JpegMode {
    /// The minimum shortest side of a scaled mode, None for a full decode.
    fn min_side(self) -> Option<u32> {
        match self {
            JpegMode::Scaled => Some(MIN_SIDE),
            JpegMode::ScaledMinSide(m) | JpegMode::WicNative(m) | JpegMode::WicFant(m) => Some(m),
            JpegMode::FullJpegDecoder | JpegMode::FullImageCrate => None,
        }
    }
}

/// A decoded image plus the file's full (unscaled, unoriented) size.
pub(crate) struct Decoded {
    pub pixels: Pixels,
    pub full_w: u32,
    pub full_h: u32,
    pub format: String,
}

/// Runs `f`, turning a panic into `None`.
pub(crate) fn guarded<T>(f: impl FnOnce() -> Option<T>) -> Option<T> {
    catch_unwind(AssertUnwindSafe(f)).ok().flatten()
}

/// The DESIGN transform index for the file's EXIF orientation (0 if none).
pub(crate) fn orientation(src: Source<'_>) -> usize {
    fn read<R: BufRead + Seek>(mut r: R) -> Option<u32> {
        let exif = exif::Reader::new().read_from_container(&mut r).ok()?;
        let f = exif.get_field(exif::Tag::Orientation, exif::In::PRIMARY)?;
        f.value.get_uint(0)
    }
    let o = guarded(|| match src {
        Source::Bytes(b) => read(Cursor::new(b)),
        Source::Path(p) => read(BufReader::new(File::open(p).ok()?)),
    });
    exif_to_transform(o.unwrap_or(1))
}

/// The transform to apply to decoded pixels: the EXIF one, except for the
/// HEIF family (HEIC, HEIF, AVIF), where WIC's decoder already applies the
/// container's irot/imir and MIAF says EXIF orientation is to be ignored
/// (a phone HEIC carries both; applying both would rotate twice).
pub(crate) fn display_transform(exif_k: usize, format: &str) -> usize {
    match format {
        "HEIC" | "HEIF" | "HIF" | "HEICS" | "HEIFS" | "AVIF" | "AVIFS" | "AVCI" | "AVCS" => 0,
        _ => exif_k,
    }
}

/// Decodes `src`: native decoders first, then WIC. Every attempt is
/// panic-guarded.
pub(crate) fn decode(src: Source<'_>, ext: &str, need: Need, mode: JpegMode) -> Option<Decoded> {
    if let Some(d) = guarded(|| decode_native(src, ext, need, mode)) {
        return Some(d);
    }
    #[cfg(windows)]
    {
        if let Some(d) = guarded(|| crate::wic::decode(src, ext, need)) {
            return Some(d);
        }
    }
    None
}

/// The native format of the content (magic bytes first, then extension),
/// restricted to the formats this crate is built with.
fn detect(src: Source<'_>, ext: &str) -> Option<ImageFormat> {
    let sniffed = match src {
        Source::Bytes(b) => image::guess_format(b).ok(),
        Source::Path(p) => {
            let mut head = [0u8; 64];
            let mut f = File::open(p).ok()?;
            let n = f.read(&mut head).ok()?;
            image::guess_format(&head[..n]).ok()
        }
    };
    let fmt = sniffed.or_else(|| ImageFormat::from_extension(ext))?;
    use ImageFormat as F;
    matches!(
        fmt,
        F::Jpeg | F::Png | F::Gif | F::Bmp | F::Tiff | F::WebP | F::Tga | F::Pnm | F::Ico | F::Qoi
    )
    .then_some(fmt)
}

/// The DESIGN name of a native format.
fn format_name(fmt: ImageFormat) -> String {
    use ImageFormat as F;
    match fmt {
        F::Jpeg => "JPEG",
        F::Png => "PNG",
        F::Gif => "GIF",
        F::Bmp => "BMP",
        F::Tiff => "TIFF",
        F::WebP => "WEBP",
        F::Tga => "TGA",
        F::Pnm => "PNM",
        F::Ico => "ICO",
        F::Qoi => "QOI",
        other => return format!("{other:?}").to_uppercase(),
    }
    .to_string()
}

fn decode_native(src: Source<'_>, ext: &str, need: Need, mode: JpegMode) -> Option<Decoded> {
    let fmt = detect(src, ext)?;
    #[cfg(windows)]
    if fmt == ImageFormat::Jpeg {
        let wic = match mode {
            JpegMode::Scaled if PRODUCTION_WIC => Some((MIN_SIDE, crate::wic::Scale::Native)),
            JpegMode::WicNative(m) => Some((m, crate::wic::Scale::Native)),
            JpegMode::WicFant(m) => Some((m, crate::wic::Scale::Fant)),
            _ => None,
        };
        if let Some((m, scale)) = wic
            && let Some(d) = guarded(|| crate::wic::decode_jpeg(src, need, m, scale))
        {
            return Some(d);
        }
    }
    if fmt == ImageFormat::Jpeg && mode != JpegMode::FullImageCrate {
        let jd = match src {
            Source::Bytes(b) => decode_jpeg(Cursor::new(b), need, mode),
            Source::Path(p) => decode_jpeg(BufReader::new(File::open(p).ok()?), need, mode),
        };
        if jd.is_some() {
            return jd;
        }
    }
    let img = match src {
        Source::Bytes(b) => image::ImageReader::with_format(Cursor::new(b), fmt).decode(),
        Source::Path(p) => {
            image::ImageReader::with_format(BufReader::new(File::open(p).ok()?), fmt).decode()
        }
    }
    .ok()?;
    let (w, h) = (img.width(), img.height());
    Some(Decoded {
        pixels: Pixels::from_dynamic(img)?,
        full_w: w,
        full_h: h,
        format: format_name(fmt),
    })
}

/// The output side length at DCT scale `s` (1, 2, 4 or 8 eighths), rounded up.
pub(crate) fn scaled_len(len: u32, s: u32) -> u32 {
    ((u64::from(len) * u64::from(s)).saturating_sub(1) / 8 + 1) as u32
}

/// The DCT scale (1, 2, 4 or 8 eighths) to decode at.
#[cfg(test)]
fn jpeg_idct_size(w: u32, h: u32, need: Need) -> u32 {
    dct_scale(w, h, need, MIN_SIDE)
}

/// True when the production JPEG path is WIC's codec (Windows), with
/// jpeg-decoder as the fallback for files WIC rejects.
#[cfg(windows)]
const PRODUCTION_WIC: bool = true;

/// S, the decode size rule for every path (native, JPEG, WIC): a decoder
/// that can scale while decoding uses the smallest DCT scale (1/8, 1/4, 1/2)
/// whose shortest side is still ≥ S; every other decoder decodes at full
/// size. Then one Lanczos3 resize makes the 32×32 base.
///
/// The probe (`probe/img_probes`, img_jpeg) measured 12 MP and 24 MP JPEGs
/// against their own 25 % PNG copy and q40 re-encode: at S = 256 at most
/// 3 bits dHash / 2 bits pHash on every decoder (gate: 6), and WIC's JPEG
/// codec is the fastest path (about 1.35× S = 512 on all threads).
pub const MIN_SIDE: u32 = 256;

/// The size rule shared by every decoder that can scale while decoding
/// (DESIGN 3 step 2): the smallest DCT scale whose shortest side is still
/// ≥ `min_side` for a fingerprint, or that still covers the box for a
/// thumbnail. 8 (full size) when no smaller scale reaches it.
pub(crate) fn dct_scale(w: u32, h: u32, need: Need, min_side: u32) -> u32 {
    let (rw, rh) = match need {
        Need::Fingerprint => (min_side, min_side),
        Need::Fit(b) => {
            let m = w.max(h).max(1) as f64;
            let f = (b as f64 / m).min(1.0);
            ((w as f64 * f).ceil() as u32, (h as f64 * f).ceil() as u32)
        }
    };
    [1, 2, 4]
        .into_iter()
        .find(|&s| scaled_len(w, s) >= rw && scaled_len(h, s) >= rh)
        .unwrap_or(8)
}

fn decode_jpeg<R: Read>(r: R, need: Need, mode: JpegMode) -> Option<Decoded> {
    use jpeg_decoder::PixelFormat as PF;
    let mut dec = jpeg_decoder::Decoder::new(r);
    dec.read_info().ok()?;
    let info = dec.info()?;
    let ch = match info.pixel_format {
        PF::L8 => 1,
        PF::RGB24 => 3,
        // CMYK and 16-bit lossless go to the image crate, which converts them.
        _ => return None,
    };
    let (w, h) = (u32::from(info.width), u32::from(info.height));
    if w == 0 || h == 0 {
        return None;
    }
    if let Some(m) = mode.min_side() {
        let s = dct_scale(w, h, need, m);
        if s < 8 {
            dec.scale(scaled_len(w, s) as u16, scaled_len(h, s) as u16)
                .ok()?;
        }
    }
    let data = dec.decode().ok()?;
    let info = dec.info()?;
    let px = Pixels::new(u32::from(info.width), u32::from(info.height), ch, data)?;
    Some(Decoded {
        pixels: px,
        full_w: w,
        full_h: h,
        format: "JPEG".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heif_family_ignores_exif_orientation() {
        assert_eq!(display_transform(1, "HEIC"), 0);
        assert_eq!(display_transform(1, "AVIF"), 0);
        assert_eq!(display_transform(1, "JPEG"), 1);
        assert_eq!(display_transform(3, "TIFF"), 3);
    }

    #[test]
    fn idct_size_keeps_both_sides_at_least_min_side() {
        assert_eq!(MIN_SIDE, 256);
        assert_eq!(jpeg_idct_size(4000, 3000, Need::Fingerprint), 1); // 500×375
        assert_eq!(jpeg_idct_size(6000, 4000, Need::Fingerprint), 1); // 750×500
        assert_eq!(jpeg_idct_size(2000, 1500, Need::Fingerprint), 2); // 500×375
        assert_eq!(jpeg_idct_size(4000, 1000, Need::Fingerprint), 4); // 2000×500
        assert_eq!(jpeg_idct_size(2000, 400, Need::Fingerprint), 8); // 1/2 gives 200
        assert_eq!(jpeg_idct_size(2048, 2048, Need::Fingerprint), 1); // 256×256
        assert_eq!(jpeg_idct_size(300, 300, Need::Fingerprint), 8);
        assert_eq!(jpeg_idct_size(4000, 3000, Need::Fit(512)), 2);
        assert_eq!(jpeg_idct_size(4000, 3000, Need::Fit(1600)), 4);
        assert_eq!(jpeg_idct_size(4000, 3000, Need::Fit(2560)), 8);
    }
}
