//! dupcore's [`Fingerprinter`] over dupimg (DESIGN 3: the two crates share
//! the field set but not the type, so neither depends on the other).

use std::path::Path;

use dupcore::{Fingerprint, Fingerprinter};
use dupimg::ImageFingerprint;

/// Maps dupimg's fingerprint to dupcore's, field by field. Both structs are
/// destructured in full, so a field added on either side fails to compile
/// here instead of being dropped silently.
pub fn to_core(f: ImageFingerprint) -> Fingerprint {
    let ImageFingerprint {
        content_hash,
        decodable,
        width,
        height,
        format,
        dhash,
        phash,
        colour,
        variants,
        detail,
    } = f;
    Fingerprint {
        content_hash,
        decodable,
        width,
        height,
        format,
        dhash,
        phash,
        colour,
        variants,
        detail,
    }
}

/// Fingerprints files with [`dupimg::fingerprint_file`].
#[derive(Debug, Default, Clone, Copy)]
pub struct ImageFingerprinter;

impl Fingerprinter for ImageFingerprinter {
    fn fingerprint(&self, path: &Path) -> Result<Fingerprint, String> {
        dupimg::fingerprint_file(path).map(to_core)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapping_keeps_every_field() {
        let mut content_hash = [0u8; 32];
        for (i, b) in content_hash.iter_mut().enumerate() {
            *b = i as u8 + 1;
        }
        let mut colour = [0u8; 48];
        for (i, b) in colour.iter_mut().enumerate() {
            *b = 200 - i as u8;
        }
        let mut variants = [(0u64, 0u64); 8];
        for (k, v) in variants.iter_mut().enumerate() {
            *v = (0x1111 * (k as u64 + 1), 0xA0A0_0000 + k as u64);
        }
        let detail: [u8; 256] = std::array::from_fn(|i| (i * 7 + 3) as u8);
        let src = ImageFingerprint {
            content_hash,
            decodable: true,
            width: 4032,
            height: 3024,
            format: "HEIC".into(),
            dhash: 0xDEAD_BEEF_0000_0001,
            phash: 0x0123_4567_89AB_CDEF,
            colour,
            variants,
            detail,
        };
        let fp = to_core(src.clone());
        assert_eq!(fp.content_hash, content_hash);
        assert!(fp.decodable);
        assert_eq!((fp.width, fp.height), (4032, 3024));
        assert_eq!(fp.format, "HEIC");
        assert_eq!(fp.dhash, 0xDEAD_BEEF_0000_0001);
        assert_eq!(fp.phash, 0x0123_4567_89AB_CDEF);
        assert_eq!(fp.colour, colour);
        assert_eq!(fp.variants, variants);
        assert_eq!(fp.detail, detail);

        let undecodable = to_core(ImageFingerprint {
            decodable: false,
            width: 0,
            height: 0,
            format: "CR3".into(),
            ..src
        });
        assert!(!undecodable.decodable);
        assert_eq!(undecodable.format, "CR3");
        assert_eq!(undecodable.content_hash, content_hash);
    }
}
