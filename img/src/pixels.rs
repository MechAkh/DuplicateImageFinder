//! A decoded 8-bit pixel buffer and the dihedral transforms (DESIGN 3).

/// The eight dihedral transforms as pixel maps, output (x, y) ← input.
///
/// `k` is the DESIGN index: 0 none, 1 rot90 clockwise, 2 rot180,
/// 3 rot270 clockwise, 4 flipH, 5 flipV, 6 transpose, 7 transverse.
/// `w` and `h` are the *input* dimensions; for a square N×N grid this is
/// exactly the table in DESIGN section 3.
#[inline]
pub(crate) fn map_coord(k: usize, x: usize, y: usize, w: usize, h: usize) -> (usize, usize) {
    match k {
        1 => (y, h - 1 - x),
        2 => (w - 1 - x, h - 1 - y),
        3 => (w - 1 - y, x),
        4 => (w - 1 - x, y),
        5 => (x, h - 1 - y),
        6 => (y, x),
        7 => (w - 1 - y, h - 1 - x),
        _ => (x, y),
    }
}

/// True when transform `k` swaps width and height.
#[inline]
pub(crate) fn swaps_axes(k: usize) -> bool {
    matches!(k, 1 | 3 | 6 | 7)
}

/// Maps an EXIF orientation value (1..=8) to the DESIGN transform index
/// that turns the stored pixels into the displayed image.
pub(crate) fn exif_to_transform(orientation: u32) -> usize {
    match orientation {
        2 => 4, // mirror horizontal
        3 => 2, // rotate 180
        4 => 5, // mirror vertical
        5 => 6, // transpose
        6 => 1, // rotate 90 clockwise
        7 => 7, // transverse
        8 => 3, // rotate 270 clockwise
        _ => 0,
    }
}

/// Applies transform `k` to an interleaved `w`×`h` buffer with `ch` bytes
/// per pixel. Returns the new buffer and its (width, height).
pub fn transform_buffer(
    src: &[u8],
    w: usize,
    h: usize,
    ch: usize,
    k: usize,
) -> (Vec<u8>, usize, usize) {
    let (ow, oh) = if swaps_axes(k) { (h, w) } else { (w, h) };
    if k == 0 {
        return (src.to_vec(), ow, oh);
    }
    let mut out = vec![0u8; ow * oh * ch];
    for y in 0..oh {
        for x in 0..ow {
            let (sx, sy) = map_coord(k, x, y, w, h);
            let s = (sy * w + sx) * ch;
            let d = (y * ow + x) * ch;
            out[d..d + ch].copy_from_slice(&src[s..s + ch]);
        }
    }
    (out, ow, oh)
}

/// An 8-bit image: 1 (grey), 3 (RGB) or 4 (RGBA, straight alpha) channels.
#[derive(Debug, Clone)]
pub(crate) struct Pixels {
    pub w: u32,
    pub h: u32,
    pub ch: u8,
    pub data: Vec<u8>,
}

impl Pixels {
    /// Builds a buffer, or None when the size does not match.
    pub fn new(w: u32, h: u32, ch: u8, data: Vec<u8>) -> Option<Self> {
        let need = (w as usize)
            .checked_mul(h as usize)?
            .checked_mul(ch as usize)?;
        if w == 0 || h == 0 || !matches!(ch, 1 | 3 | 4) || data.len() < need {
            return None;
        }
        let mut data = data;
        data.truncate(need);
        Some(Self { w, h, ch, data })
    }

    /// Converts an `image` crate image to 8 bits per channel.
    pub fn from_dynamic(img: image::DynamicImage) -> Option<Self> {
        use image::DynamicImage as D;
        let (w, h) = (img.width(), img.height());
        let (ch, data) = match img {
            D::ImageLuma8(b) => (1, b.into_raw()),
            D::ImageRgb8(b) => (3, b.into_raw()),
            D::ImageRgba8(b) => (4, b.into_raw()),
            other => {
                let color = other.color();
                if color.has_alpha() {
                    (4, other.to_rgba8().into_raw())
                } else if color.channel_count() == 1 {
                    (1, other.to_luma8().into_raw())
                } else {
                    (3, other.to_rgb8().into_raw())
                }
            }
        };
        Self::new(w, h, ch, data)
    }

    /// Applies transform `k` (see [`map_coord`]).
    pub fn transformed(self, k: usize) -> Self {
        if k == 0 {
            return self;
        }
        let (data, w, h) = transform_buffer(
            &self.data,
            self.w as usize,
            self.h as usize,
            self.ch as usize,
            k,
        );
        Self {
            w: w as u32,
            h: h as u32,
            ch: self.ch,
            data,
        }
    }

    /// True when the image has an alpha channel with any pixel below 255.
    pub fn has_real_alpha(&self) -> bool {
        self.ch == 4 && self.data.as_chunks::<4>().0.iter().any(|p| p[3] < 255)
    }

    /// RGB of pixel index `i`, alpha composited over mid grey 128.
    #[inline]
    pub fn rgb_over_grey(&self, i: usize) -> (u32, u32, u32) {
        match self.ch {
            1 => {
                let v = self.data[i] as u32;
                (v, v, v)
            }
            3 => {
                let p = &self.data[i * 3..i * 3 + 3];
                (p[0] as u32, p[1] as u32, p[2] as u32)
            }
            _ => {
                let p = &self.data[i * 4..i * 4 + 4];
                let a = p[3] as u32;
                let over = |c: u8| (c as u32 * a + 128 * (255 - a) + 127) / 255;
                (over(p[0]), over(p[1]), over(p[2]))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotations_are_inverse_and_others_self_inverse() {
        let n = 5;
        let src: Vec<u8> = (0..(n * n) as u8).collect();
        for k in 0..8 {
            let (once, _, _) = transform_buffer(&src, n, n, 1, k);
            let inv = match k {
                1 => 3,
                3 => 1,
                other => other,
            };
            let (back, _, _) = transform_buffer(&once, n, n, 1, inv);
            assert_eq!(back, src, "k={k}");
        }
    }

    #[test]
    fn rot90_clockwise_moves_top_left_to_top_right() {
        // 3 wide, 2 high: a b c / d e f  → rot90 cw → d a / e b / f c
        let src = b"abcdef".to_vec();
        let (out, w, h) = transform_buffer(&src, 3, 2, 1, 1);
        assert_eq!((w, h), (2, 3));
        assert_eq!(out, b"daebfc".to_vec());
    }
}
