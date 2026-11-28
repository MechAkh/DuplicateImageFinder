//! The pair test (DESIGN section 4): dual-hash gate plus colour gate, with
//! optional dihedral transforms.

use crate::model::{Fingerprint, Transform};

/// Lowest accepted `min_match`.
pub const MIN_MATCH_LOW: u32 = 70;
/// Highest accepted `min_match`.
pub const MIN_MATCH_HIGH: u32 = 100;

/// Colour tolerance at 100 % (and the floor): `colour_tol` starts here.
///
/// Calibrated by the dupimg colour-gate probe (DESIGN section 11):
/// `colour_tol(m) = clamp(0.03 + (100 - m) x 0.002, 0.03, 0.09)`, 0.05 at
/// 90 %. The probe measured true duplicates <= 0.0181 (+-3 % brightness),
/// re-encodes and scales <= 0.0025, a greyscale copy 0.1025-0.1127, red vs
/// dark red 0.1051 and red vs blue/green 0.2865; so every true duplicate
/// passes and every recolour fails at any `min_match` (pinned by the test
/// `colour_gate_probe_cases`).
pub const COLOUR_TOL_BASE: f64 = 0.03;
/// Colour tolerance added per percent below 100.
pub const COLOUR_TOL_SLOPE: f64 = 0.002;
/// Upper clamp of the colour tolerance.
pub const COLOUR_TOL_MAX: f64 = 0.09;

/// Hamming distance of two 64-bit hashes.
#[inline]
pub fn ham(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}

/// `round(64 x (1 - min_match / 100))`, with `min_match` clamped to 70..100.
///
/// Computed in integers: 64 x (100 - m) is never an odd multiple of 50, so
/// there are no half-way cases and this equals the float formula exactly.
pub fn max_dist(min_match: u32) -> u32 {
    let m = min_match.clamp(MIN_MATCH_LOW, MIN_MATCH_HIGH);
    (64 * (100 - m) + 50) / 100
}

/// `clamp(0.03 + (100 - m) x 0.002, 0.03, 0.09)`, as a fraction of 255.
pub fn colour_tol(min_match: u32) -> f64 {
    let m = min_match.clamp(MIN_MATCH_LOW, MIN_MATCH_HIGH);
    (COLOUR_TOL_BASE + f64::from(100 - m) * COLOUR_TOL_SLOPE).clamp(COLOUR_TOL_BASE, COLOUR_TOL_MAX)
}

/// The colour tolerance as a limit on the integer cell sum used by
/// [`colour_sum`]: `colour_dist <= tol` is `sum / (16 x 255) <= tol`, so
/// `sum <= floor(tol x 4080)` (a tiny epsilon absorbs float noise).
pub fn colour_limit(min_match: u32) -> u32 {
    (colour_tol(min_match) * 4080.0 + 1e-9).floor() as u32
}

/// Cell source indices of the 4x4 colour grid for each transform.
const COLOUR_MAPS: [[u8; 16]; 8] = build_colour_maps();

const fn build_colour_maps() -> [[u8; 16]; 8] {
    let mut maps = [[0u8; 16]; 8];
    let m = 3usize;
    let mut k = 0;
    while k < 8 {
        let mut y = 0;
        while y < 4 {
            let mut x = 0;
            while x < 4 {
                // Same table as Transform::source, n = 4.
                let (sx, sy) = match k {
                    0 => (x, y),
                    1 => (y, m - x),
                    2 => (m - x, m - y),
                    3 => (m - y, x),
                    4 => (m - x, y),
                    5 => (x, m - y),
                    6 => (y, x),
                    _ => (m - y, m - x),
                };
                maps[k][y * 4 + x] = (sy * 4 + sx) as u8;
                x += 1;
            }
            y += 1;
        }
        k += 1;
    }
    maps
}

/// Applies T_k to a 4x4 RGB colour grid.
pub fn transform_colour(colour: &[u8; 48], t: Transform) -> [u8; 48] {
    let map = &COLOUR_MAPS[t.index()];
    let mut out = [0u8; 48];
    for (cell, &src) in map.iter().enumerate() {
        let s = usize::from(src) * 3;
        out[cell * 3..cell * 3 + 3].copy_from_slice(&colour[s..s + 3]);
    }
    out
}

/// Sum over the 16 cells of max(|dR|, |dG|, |dB|) between T_k(a) and b.
/// `colour_dist = colour_sum / (16 x 255)`.
#[inline]
pub fn colour_sum(a: &[u8; 48], k: usize, b: &[u8; 48]) -> u32 {
    let map = &COLOUR_MAPS[k & 7];
    let mut sum = 0u32;
    for (cell, &src) in map.iter().enumerate() {
        let s = usize::from(src) * 3;
        let d = cell * 3;
        let dr = a[s].abs_diff(b[d]);
        let dg = a[s + 1].abs_diff(b[d + 1]);
        let db = a[s + 2].abs_diff(b[d + 2]);
        sum += u32::from(dr.max(dg).max(db));
    }
    sum
}

/// `colour_dist` of DESIGN section 4 (no transform): mean over the cells of
/// the largest channel difference, as a fraction of 255.
pub fn colour_dist(a: &[u8; 48], b: &[u8; 48]) -> f64 {
    f64::from(colour_sum(a, 0, b)) / 4080.0
}

/// The user-facing match in percent for a Hamming distance, one decimal.
pub fn match_pct(dist: u32) -> f64 {
    let d = dist.min(64);
    (f64::from(64 - d) * 1000.0 / 64.0).round() / 10.0
}

/// The thresholds of one comparison run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Params {
    /// Largest accepted Hamming distance for each hash.
    pub max_dist: u32,
    /// Largest accepted [`colour_sum`].
    pub colour_limit: u32,
    /// Also test the seven non-identity transforms, in both directions.
    pub transforms: bool,
}

impl Params {
    /// Thresholds for a `min_match` (clamped to 70..100).
    pub fn new(min_match: u32, transforms: bool) -> Self {
        Self {
            max_dist: max_dist(min_match),
            colour_limit: colour_limit(min_match),
            transforms,
        }
    }
}

/// What the near-duplicate search needs of a unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hashes {
    /// (dHash, pHash) of T_k(base), k = 0..7.
    pub variants: [(u64, u64); 8],
    /// 4x4 RGB grid.
    pub colour: [u8; 48],
}

impl Hashes {
    /// The hashes of a fingerprint. `variants[0]` is forced to the canonical
    /// (dhash, phash) so the two can never disagree.
    pub fn of(fp: &Fingerprint) -> Self {
        let mut variants = fp.variants;
        variants[0] = (fp.dhash, fp.phash);
        Self {
            variants,
            colour: fp.colour,
        }
    }
}

/// The distance of a passing pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PairDist {
    /// dHash distance at the best transform.
    pub dh: u8,
    /// pHash distance at the best transform.
    pub ph: u8,
    /// [`colour_sum`] at the best transform.
    pub colour: u16,
    /// The T with T(a) ~ b, where `a` is the first argument of [`compare`].
    pub transform: Transform,
}

impl PairDist {
    /// The weaker hash distance.
    pub fn worst(&self) -> u32 {
        u32::from(self.dh.max(self.ph))
    }

    /// Ordering key: weaker hash, then both hashes, then colour. Smaller is
    /// closer.
    pub fn key(&self) -> (u32, u32, u32) {
        (
            self.worst(),
            u32::from(self.dh) + u32::from(self.ph),
            u32::from(self.colour),
        )
    }

    /// The user-facing match in percent.
    pub fn match_pct(&self) -> f64 {
        match_pct(self.worst())
    }

    /// The same distance seen from b: T(b) ~ a with T the inverse.
    pub fn reversed(&self) -> Self {
        Self {
            transform: self.transform.inverse(),
            ..*self
        }
    }
}

#[inline]
fn test_one(
    a: &Hashes,
    k: usize,
    b: &Hashes,
    p: &Params,
    t: Transform,
    best: &mut Option<PairDist>,
) {
    let dh = ham(a.variants[k].0, b.variants[0].0);
    if dh > p.max_dist {
        return;
    }
    let ph = ham(a.variants[k].1, b.variants[0].1);
    if ph > p.max_dist {
        return;
    }
    let c = colour_sum(&a.colour, k, &b.colour);
    if c > p.colour_limit {
        return;
    }
    let cand = PairDist {
        dh: dh as u8,
        ph: ph as u8,
        colour: c as u16,
        transform: t,
    };
    // Strictly better only: the first candidate in enumeration order wins ties.
    if best.is_none_or(|b| cand.key() < b.key()) {
        *best = Some(cand);
    }
}

/// The pair test `pass(a, b)`. Returns the best passing distance, with the
/// transform T such that T(a) ~ b, or `None` when the pair fails.
///
/// With transforms on, every k is tried in both directions: T_k(a) vs b
/// (reports T_k) and T_k(b) vs a (reports T_k inverse). The best candidate
/// is the smallest [`PairDist::key`]; ties go to the lower k, then to the
/// first direction.
#[inline]
pub fn compare(a: &Hashes, b: &Hashes, p: &Params) -> Option<PairDist> {
    let mut best = None;
    if !p.transforms {
        test_one(a, 0, b, p, Transform::None, &mut best);
        return best;
    }
    for k in 0..8 {
        let t = Transform::from_index(k);
        test_one(a, k, b, p, t, &mut best);
        test_one(b, k, a, p, t.inverse(), &mut best);
    }
    best
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn h(d: u64, p: u64) -> Hashes {
        Hashes {
            variants: [(d, p); 8],
            colour: [100; 48],
        }
    }

    #[test]
    fn threshold_rounding_for_every_min_match() {
        for m in 70..=100u32 {
            let expected = (64.0 * (1.0 - f64::from(m) / 100.0)).round() as u32;
            assert_eq!(max_dist(m), expected, "m = {m}");
        }
        assert_eq!(max_dist(100), 0);
        assert_eq!(max_dist(90), 6);
        assert_eq!(max_dist(80), 13);
        assert_eq!(max_dist(70), 19);
        // Out of range is clamped.
        assert_eq!(max_dist(5), 19);
        assert_eq!(max_dist(500), 0);
    }

    #[test]
    fn colour_tolerance_formula() {
        assert!((colour_tol(100) - 0.03).abs() < 1e-12);
        assert!((colour_tol(90) - 0.05).abs() < 1e-12);
        assert!((colour_tol(70) - 0.09).abs() < 1e-12);
        for m in 70..=100 {
            let t = colour_tol(m);
            assert!((0.03..=0.09).contains(&t));
            assert_eq!(colour_limit(m), (t * 4080.0 + 1e-9).floor() as u32);
        }
        assert_eq!(colour_limit(100), 122);
        assert_eq!(colour_limit(90), 204);
        assert_eq!(colour_limit(70), 367);
    }

    /// A colour grid at exactly `sum` cell units (red channel) from a flat
    /// grey grid, so `colour_dist = sum / 4080`.
    fn colour_at(sum: u32) -> ([u8; 48], [u8; 48]) {
        let a = [100u8; 48];
        let mut b = a;
        for cell in 0..16u32 {
            let d = sum / 16 + u32::from(cell < sum % 16);
            b[cell as usize * 3] = 100 + d as u8;
        }
        (a, b)
    }

    #[test]
    fn colour_gate_probe_cases() {
        // Distances measured by the dupimg probe. Passing cases are rounded
        // up and failing ones down to whole cell units, so each check is at
        // least as strict as the measured value.
        let pass = [("true duplicate", 0.0181), ("re-encode/scale", 0.0025)];
        let fail = [
            ("greyscale copy (low end)", 0.1025),
            ("greyscale copy (high end)", 0.1127),
            ("red vs dark red", 0.1051),
            ("red vs blue/green", 0.2865),
        ];
        let hashes = |colour: [u8; 48]| Hashes {
            variants: [(0x1234_5678, 0x9ABC_DEF0); 8],
            colour,
        };
        for m in [70u32, 90, 100] {
            for t in [false, true] {
                let p = Params::new(m, t);
                for (name, d) in pass {
                    let (a, b) = colour_at((d * 4080.0_f64).ceil() as u32);
                    assert!(colour_dist(&a, &b) >= d);
                    assert!(
                        compare(&hashes(a), &hashes(b), &p).is_some(),
                        "{name} must pass at {m} %"
                    );
                }
                for (name, d) in fail {
                    let (a, b) = colour_at((d * 4080.0_f64).floor() as u32);
                    assert!(colour_dist(&a, &b) <= d);
                    assert!(
                        compare(&hashes(a), &hashes(b), &p).is_none(),
                        "{name} must fail at {m} %"
                    );
                }
            }
        }
    }

    #[test]
    fn match_pct_is_the_weaker_hash_one_decimal() {
        assert_eq!(match_pct(0), 100.0);
        assert_eq!(match_pct(3), 95.3);
        assert_eq!(match_pct(64), 0.0);
        let d = PairDist {
            dh: 1,
            ph: 3,
            colour: 0,
            transform: Transform::None,
        };
        assert_eq!(d.match_pct(), 95.3);
    }

    #[test]
    fn dhash_collision_alone_does_not_pass() {
        // V1 test_dhash_collision_alone_does_not_group, at the pair level.
        let p = Params::new(90, false);
        let a = h(0b1011, 0);
        let b = h(0b1011, u64::MAX);
        assert!(compare(&a, &b, &p).is_none());
        let b = h(0b1011, 0b1);
        assert!(compare(&a, &b, &p).is_some());
        // And the other way round: pHash alone is not enough either.
        let b = h(u64::MAX, 0);
        assert!(compare(&a, &b, &p).is_none());
    }

    #[test]
    fn both_hashes_are_gated_at_max_dist() {
        let p = Params::new(90, false); // max_dist 6
        let a = h(0, 0);
        assert!(compare(&a, &h(0x3F, 0x3F), &p).is_some()); // 6, 6
        assert!(compare(&a, &h(0x7F, 0), &p).is_none()); // 7
        assert!(compare(&a, &h(0, 0x7F), &p).is_none()); // 7
    }

    #[test]
    fn colour_gate_cases() {
        let p = Params::new(90, false); // limit 204 = 0.05
        let black = Hashes {
            variants: [(0, 0); 8],
            colour: [0; 48],
        };
        let white = Hashes {
            colour: [255; 48],
            ..black
        };
        assert!(compare(&black, &white, &p).is_none(), "black vs white");
        // Same grey structure, recoloured red vs blue.
        let mut red = black;
        let mut blue = black;
        for c in 0..16 {
            red.colour[c * 3] = 200;
            blue.colour[c * 3 + 2] = 200;
        }
        assert!(compare(&red, &blue, &p).is_none(), "red vs blue");
        // A small brightness shift passes: 12/255 = 0.047 <= 0.05.
        let mut lighter = red;
        for v in lighter.colour.iter_mut() {
            *v = v.saturating_add(12);
        }
        assert!(compare(&red, &lighter, &p).is_some());
        // Exactly at the limit passes, one above fails.
        let mut edge = black;
        let mut sum = 0;
        for c in 0..16 {
            let v = (204 - sum).min(255) as u8;
            edge.colour[c * 3 + 1] = v;
            sum += u32::from(v);
        }
        assert_eq!(colour_sum(&black.colour, 0, &edge.colour), 204);
        assert!(compare(&black, &edge, &p).is_some());
        edge.colour[47] = 1;
        assert_eq!(colour_sum(&black.colour, 0, &edge.colour), 205);
        assert!(compare(&black, &edge, &p).is_none());
        assert!((colour_dist(&black.colour, &white.colour) - 1.0).abs() < 1e-12);
    }

    /// A unit whose 8 variants are distinct random hashes and whose colour
    /// grid is asymmetric, so the best transform is unique.
    pub(crate) fn asymmetric(seed: u64) -> Hashes {
        let mut s = seed;
        let mut next = || {
            s = s.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = s;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        };
        let mut variants = [(0, 0); 8];
        for v in variants.iter_mut() {
            *v = (next(), next());
        }
        let mut colour = [0u8; 48];
        for (i, c) in colour.iter_mut().enumerate() {
            *c = (i * 5) as u8;
        }
        Hashes { variants, colour }
    }

    /// b = T(a) for a transform t: b's variants are a's re-indexed so the
    /// group law holds: variants of T(a) are (T_k o T)(a).
    pub(crate) fn apply(a: &Hashes, t: Transform) -> Hashes {
        let mut out = *a;
        for (k, slot) in out.variants.iter_mut().enumerate() {
            let tk = Transform::from_index(k);
            let comp = compose(tk, t);
            *slot = a.variants[comp.index()];
        }
        out.colour = transform_colour(&a.colour, t);
        out
    }

    /// The transform equal to "first `second`, then `first`" on a grid.
    fn compose(first: Transform, second: Transform) -> Transform {
        let n = 5;
        'outer: for c in Transform::ALL {
            for y in 0..n {
                for x in 0..n {
                    // (first o second)(I)(x, y) = I(second.source(first.source(x, y)))
                    let (fx, fy) = first.source(x, y, n);
                    if second.source(fx, fy, n) != c.source(x, y, n) {
                        continue 'outer;
                    }
                }
            }
            return c;
        }
        unreachable!("the dihedral group is closed")
    }

    #[test]
    fn transform_found_and_inverse_rule() {
        let p = Params::new(95, true);
        let a = asymmetric(7);
        for t in Transform::ALL {
            let b = apply(&a, t);
            let d = compare(&a, &b, &p).expect("transformed copy matches");
            assert_eq!((d.dh, d.ph, d.colour), (0, 0, 0));
            assert_eq!(d.transform, t, "T(a) = b must report T");
            // Seen from b, the same pair reports the inverse.
            let r = compare(&b, &a, &p).expect("symmetric");
            assert_eq!(r.transform, t.inverse(), "T(b) = a must report T^-1");
            assert_eq!(r.key(), d.key());
        }
        // Without transforms only the identity copy matches.
        let off = Params::new(95, false);
        assert!(compare(&a, &apply(&a, Transform::Rot90), &off).is_none());
        assert!(compare(&a, &a, &off).is_some());
    }

    #[test]
    fn transform_distance_is_symmetric() {
        let p = Params::new(75, true);
        for seed in 0..200u64 {
            let a = asymmetric(seed);
            let mut b = apply(&a, Transform::from_index((seed % 8) as usize));
            // Perturb a few bits in every variant.
            for (i, v) in b.variants.iter_mut().enumerate() {
                v.0 ^= 1 << ((seed as usize + i) % 64);
                v.1 ^= 3 << ((seed as usize * 3 + i) % 62);
            }
            let ab = compare(&a, &b, &p).map(|d| d.key());
            let ba = compare(&b, &a, &p).map(|d| d.key());
            assert_eq!(ab, ba, "seed {seed}");
        }
    }

    #[test]
    fn hashes_of_uses_canonical_hashes() {
        let mut fp = Fingerprint::undecodable([0; 32], "X");
        fp.dhash = 5;
        fp.phash = 6;
        fp.variants[0] = (1, 2);
        assert_eq!(Hashes::of(&fp).variants[0], (5, 6));
    }
}
