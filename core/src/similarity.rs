//! The pair test (DESIGN section 4): dual-hash gate plus colour gate, with
//! optional dihedral transforms, then the detail check on the winning
//! transform.

use crate::model::{DETAIL_N, Detail, Fingerprint, Transform};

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

/// Detail check: the noise floor T of the measure `m` (grey levels). A pair
/// with `m <= T` reads 100 %.
///
/// Calibrated by the dupimg detail probe (`probe/img_probes`, `img_detail`,
/// DESIGN section 11): on the 16x16 grid made from the production base
/// ("16p"), with the quantile tone curve ("hist") and the largest 2x2 window
/// mean, taken both ways ("win2_hist_16p_sym"), the 528 true-duplicate pairs
/// (re-encodes, scales, +-3 % brightness, rotations) measured at most 2.57;
/// the local edits (text, logos of 1-2 %) measured 1.81 to 30.34 at the
/// class minimums. 164 detail pairs read 100 % on the hashes; 87 of them
/// stay at 100 % with this floor.
pub const DETAIL_FLOOR: f64 = 3.5;
/// Detail check: the slope of the percent curve above the floor:
/// `detail_pct(m) = 100 - DETAIL_SLOPE x ln(1 + (m - T) / DETAIL_SCALE)`.
pub const DETAIL_SLOPE: f64 = 3.0;
/// Detail check: the scale of `m - T` inside the logarithm (grey levels).
pub const DETAIL_SCALE: f64 = 2.0;
/// Detail check: the highest percent of a pair above the floor, so that a
/// measurable local difference never reads 100 %.
pub const DETAIL_CAP: f64 = 99.9;

/// Cell source indices of the 16x16 detail grid for each transform.
const DETAIL_MAPS: [[u8; DETAIL_N * DETAIL_N]; 8] = build_detail_maps();

const fn build_detail_maps() -> [[u8; DETAIL_N * DETAIL_N]; 8] {
    let mut maps = [[0u8; DETAIL_N * DETAIL_N]; 8];
    let n = DETAIL_N;
    let m = n - 1;
    let mut k = 0;
    while k < 8 {
        let mut y = 0;
        while y < n {
            let mut x = 0;
            while x < n {
                // Same table as Transform::source, n = 16.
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
                maps[k][y * n + x] = (sy * n + sx) as u8;
                x += 1;
            }
            y += 1;
        }
        k += 1;
    }
    maps
}

/// Applies T_k to a 16x16 detail grid.
pub fn transform_detail(grid: &Detail, t: Transform) -> Detail {
    let map = &DETAIL_MAPS[t.index()];
    let mut out = [0u8; DETAIL_N * DETAIL_N];
    for (cell, &src) in map.iter().enumerate() {
        out[cell] = grid[usize::from(src)];
    }
    out
}

/// One direction of the detail measure, `win2(a -> b)`: grid `a` is mapped
/// through the quantile tone curve H that matches its value distribution to
/// b's (the sorted b values over the rank range of each tie group of a,
/// averaged), and the result is the largest mean of `|b - H(a)|` over any
/// 2x2 window. Ported from the probe's `measures()` (mode 2 "hist", the
/// `window_max(r, n, 2)` column); computed in f64 with exact integer sums,
/// and each window sums its four values in sorted order, so the result does
/// not depend on the orientation of the grids.
pub fn detail_win2(a: &Detail, b: &Detail) -> f64 {
    let mut count_a = [0u32; 256];
    let mut count_b = [0u32; 256];
    for (&x, &y) in a.iter().zip(b.iter()) {
        count_a[usize::from(x)] += 1;
        count_b[usize::from(y)] += 1;
    }
    // Prefix sums of the sorted b values: cum[i] = sum of the i smallest.
    let len = a.len();
    let mut cum = vec![0u32; len + 1];
    let mut i = 0;
    for (v, &c) in count_b.iter().enumerate() {
        for _ in 0..c {
            cum[i + 1] = cum[i] + v as u32;
            i += 1;
        }
    }
    let mut map = [0f64; 256];
    let mut start = 0usize;
    for (v, &c) in count_a.iter().enumerate() {
        if c == 0 {
            continue;
        }
        let end = start + c as usize;
        map[v] = f64::from(cum[end] - cum[start]) / f64::from(c);
        start = end;
    }
    let n = DETAIL_N;
    let r: Vec<f64> = a
        .iter()
        .zip(b.iter())
        .map(|(&x, &y)| (f64::from(y) - map[usize::from(x)]).abs())
        .collect();
    let mut best = 0f64;
    for y in 0..n - 1 {
        for x in 0..n - 1 {
            let i = y * n + x;
            let mut w = [r[i], r[i + 1], r[i + n], r[i + n + 1]];
            w.sort_by(f64::total_cmp);
            best = best.max((w[0] + w[1] + w[2] + w[3]) / 4.0);
        }
    }
    best
}

/// The symmetric detail measure `m = max(win2(a -> b), win2(b -> a))`.
pub fn detail_measure(a: &Detail, b: &Detail) -> f64 {
    detail_win2(a, b).max(detail_win2(b, a))
}

/// The detail percent of a measure `m`, one decimal: 100 at or below
/// [`DETAIL_FLOOR`], else `min(99.9, 100 - 3 ln(1 + (m - 3.5) / 2))`.
pub fn detail_pct(m: f64) -> f64 {
    if m <= DETAIL_FLOOR {
        return 100.0;
    }
    let p = 100.0 - DETAIL_SLOPE * (1.0 + (m - DETAIL_FLOOR) / DETAIL_SCALE).ln();
    (p.min(DETAIL_CAP) * 10.0).round() / 10.0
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
    /// The `min_match` (clamped to 70..100): the detail percent of a passing
    /// pair must reach it.
    pub min_match: u32,
}

impl Params {
    /// Thresholds for a `min_match` (clamped to 70..100).
    pub fn new(min_match: u32, transforms: bool) -> Self {
        Self {
            max_dist: max_dist(min_match),
            colour_limit: colour_limit(min_match),
            transforms,
            min_match: min_match.clamp(MIN_MATCH_LOW, MIN_MATCH_HIGH),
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
    /// The detail percent at the best transform, in tenths (1000 = 100.0 %).
    pub detail: u16,
}

impl PairDist {
    /// The weaker hash distance.
    pub fn worst(&self) -> u32 {
        u32::from(self.dh.max(self.ph))
    }

    /// The hash-only ordering key: weaker hash, then both hashes, then
    /// colour. [`compare`] picks the best transform by it.
    fn hash_key(&self) -> (u32, u32, u32) {
        (
            self.worst(),
            u32::from(self.dh) + u32::from(self.ph),
            u32::from(self.colour),
        )
    }

    /// The match in tenths of a percent: the lower of the hash percent and
    /// the detail percent.
    fn match_tenths(&self) -> u32 {
        let hash = (match_pct(self.worst()) * 10.0).round() as u32;
        hash.min(u32::from(self.detail))
    }

    /// Ordering key: the match (higher first), then the hash key, then the
    /// detail percent (higher first). Smaller is closer.
    pub fn key(&self) -> (u32, u32, u32, u32, u32) {
        let (w, s, c) = self.hash_key();
        (
            1000 - self.match_tenths(),
            w,
            s,
            c,
            1000 - u32::from(self.detail.min(1000)),
        )
    }

    /// The hash percent alone (the weaker hash), before the detail check.
    pub fn hash_pct(&self) -> f64 {
        match_pct(self.worst())
    }

    /// The detail percent.
    pub fn detail_pct(&self) -> f64 {
        f64::from(self.detail) / 10.0
    }

    /// The user-facing match in percent: the lower of the hash percent and
    /// the detail percent.
    pub fn match_pct(&self) -> f64 {
        f64::from(self.match_tenths()) / 10.0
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
        detail: 1000,
    };
    // Strictly better only: the first candidate in enumeration order wins ties.
    if best.is_none_or(|b| cand.hash_key() < b.hash_key()) {
        *best = Some(cand);
    }
}

/// The hash and colour stage of the pair test: the best passing distance by
/// the hash key, with the transform T such that T(a) ~ b, or `None` when the
/// hashes or the colour fail. The detail field is left at 100 %.
///
/// With transforms on, every k is tried in both directions: T_k(a) vs b
/// (reports T_k) and T_k(b) vs a (reports T_k inverse). The best candidate
/// has the smallest hash key (weaker hash, both hashes, colour); ties go to
/// the lower k, then to the first direction.
#[inline]
pub fn compare_hashes(a: &Hashes, b: &Hashes, p: &Params) -> Option<PairDist> {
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

/// The pair test `pass(a, b)`: [`compare_hashes`], then the detail check on
/// the winning transform T only: `detail_pct(detail_measure(T(a), b))` must
/// reach `min_match`. Returns the distance with the transform T such that
/// T(a) ~ b, or `None` when the pair fails. The detail grids are separate
/// arguments so that the search keeps them out of its hot loop.
#[inline]
pub fn compare(
    a: &Hashes,
    a_detail: &Detail,
    b: &Hashes,
    b_detail: &Detail,
    p: &Params,
) -> Option<PairDist> {
    let d = compare_hashes(a, b, p)?;
    detail_stage(d, a_detail, b_detail, p)
}

/// The detail stage of [`compare`], out of line so that the search's hot
/// loop keeps only the hash and colour tests.
#[inline(never)]
fn detail_stage(
    mut d: PairDist,
    a_detail: &Detail,
    b_detail: &Detail,
    p: &Params,
) -> Option<PairDist> {
    let ta = transform_detail(a_detail, d.transform);
    let pct = detail_pct(detail_measure(&ta, b_detail));
    let tenths = (pct * 10.0).round() as u32;
    if tenths < p.min_match * 10 {
        return None;
    }
    d.detail = tenths as u16;
    Some(d)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A flat detail grid: the detail measure of two flat grids is 0 under
    /// any transform, so a pair of them reads 100 % on the detail check.
    pub(crate) const FLAT: Detail = [128; DETAIL_N * DETAIL_N];

    /// The pair test on units without detail (flat grids): the hash and
    /// colour stage decides alone.
    pub(crate) fn compare(a: &Hashes, b: &Hashes, p: &Params) -> Option<PairDist> {
        super::compare(a, &FLAT, b, &FLAT, p)
    }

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
            detail: 1000,
        };
        assert_eq!(d.match_pct(), 95.3);
        // The detail percent caps the match.
        let low = PairDist { detail: 921, ..d };
        assert_eq!(low.match_pct(), 92.1);
        assert_eq!(low.hash_pct(), 95.3);
        assert!(d.key() < low.key());
    }

    #[test]
    fn dhash_collision_alone_does_not_pass() {
        // The Python version's test_dhash_collision_alone_does_not_group, at the pair level.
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

    /// A smooth, asymmetric detail grid with a little texture, values 40..170.
    pub(crate) fn grid(seed: u64) -> Detail {
        let mut r = crate::index::tests::Rng(seed);
        let mut g = [0u8; DETAIL_N * DETAIL_N];
        for (i, v) in g.iter_mut().enumerate() {
            let (x, y) = ((i % DETAIL_N) as u64, (i / DETAIL_N) as u64);
            *v = (40 + x * 5 + y * 2 + (x * y) % 7 + r.below(6)) as u8;
        }
        g
    }

    /// `g` with the 2x2 block at (x, y) raised by `delta`.
    fn with_block(g: &Detail, x: usize, y: usize, delta: u8) -> Detail {
        let mut out = *g;
        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let i = (y + dy) * DETAIL_N + x + dx;
            out[i] = out[i].saturating_add(delta);
        }
        out
    }

    #[test]
    fn detail_pct_formula() {
        assert_eq!(detail_pct(0.0), 100.0);
        assert_eq!(detail_pct(2.57), 100.0, "the probe's duplicate maximum");
        assert_eq!(detail_pct(DETAIL_FLOOR), 100.0);
        assert_eq!(detail_pct(3.5001), 99.9, "capped below 100 above the floor");
        // 100 - 3 ln(1 + 6.5 / 2) = 95.659...
        assert_eq!(detail_pct(10.0), 95.7);
        // 100 - 3 ln(1 + 26.5 / 2) = 92.028...
        assert_eq!(detail_pct(30.0), 92.0);
        let mut last = 100.0;
        for i in 0..2550 {
            let p = detail_pct(f64::from(i) / 10.0);
            assert!(p <= last);
            last = p;
        }
    }

    #[test]
    fn detail_identical_and_tone_shift_read_100() {
        for seed in 0..20 {
            let a = grid(seed);
            assert_eq!(detail_measure(&a, &a), 0.0);
            // Brighter and with more contrast: a monotone curve, absorbed.
            let up = a.map(|v| (f64::from(v) * 1.1 + 7.0).round().min(255.0) as u8);
            // Darker and flatter: merges neighbouring values.
            let down = a.map(|v| (f64::from(v) * 0.9 + 3.0).round() as u8);
            // A gamma curve.
            let gamma = a.map(|v| (255.0 * (f64::from(v) / 255.0).powf(0.8)).round() as u8);
            for (name, b) in [("up", up), ("down", down), ("gamma", gamma)] {
                let m = detail_measure(&a, &b);
                assert!(m <= DETAIL_FLOOR, "seed {seed} {name}: m = {m}");
                assert_eq!(detail_pct(m), 100.0);
            }
        }
    }

    #[test]
    fn detail_one_changed_block_is_below_100_and_monotonic() {
        for seed in 0..10 {
            let a = grid(seed);
            let mut last_m = -1.0;
            let mut last_pct = 100.0;
            for delta in [10u8, 20, 40, 60, 80] {
                let b = with_block(&a, 6, 9, delta);
                let m = detail_measure(&a, &b);
                let pct = detail_pct(m);
                assert!(m > last_m, "seed {seed} delta {delta}: m {m} <= {last_m}");
                assert!(pct <= last_pct);
                assert!(pct < 100.0, "seed {seed} delta {delta}: m {m}");
                last_m = m;
                last_pct = pct;
            }
        }
    }

    #[test]
    fn detail_measure_is_symmetric_and_transform_invariant() {
        for seed in 0..20 {
            let a = grid(seed);
            let b = with_block(&a, (seed % 15) as usize, 3, 25 + seed as u8);
            let m = detail_measure(&a, &b);
            assert_eq!(m, detail_measure(&b, &a));
            for t in Transform::ALL {
                let (ta, tb) = (transform_detail(&a, t), transform_detail(&b, t));
                assert_eq!(detail_measure(&ta, &tb), m, "seed {seed} {t:?}");
            }
        }
    }

    #[test]
    fn detail_transform_map_matches_brute_force() {
        let a = grid(3);
        for t in Transform::ALL {
            let got = transform_detail(&a, t);
            for y in 0..DETAIL_N {
                for x in 0..DETAIL_N {
                    let (sx, sy) = t.source(x, y, DETAIL_N);
                    assert_eq!(got[y * DETAIL_N + x], a[sy * DETAIL_N + sx], "{t:?}");
                }
            }
            // The inverse undoes it.
            assert_eq!(transform_detail(&got, t.inverse()), a);
        }
    }

    #[test]
    fn detail_gate_at_100_95_and_90() {
        let h = asymmetric(5);
        let a = grid(8);
        let mut seen = [false; 3];
        for delta in [2u8, 6, 10, 20, 30, 45, 60, 90] {
            let b = with_block(&a, 4, 4, delta);
            let pct = detail_pct(detail_measure(&a, &b));
            for (i, mm) in [100u32, 95, 90].into_iter().enumerate() {
                let p = Params::new(mm, false);
                let got = super::compare(&h, &a, &h, &b, &p);
                assert_eq!(
                    got.is_some(),
                    pct >= f64::from(mm),
                    "delta {delta} pct {pct} mm {mm}"
                );
                if let Some(d) = got {
                    assert_eq!(d.detail_pct(), pct);
                    assert_eq!(d.match_pct(), pct, "hashes equal: the detail decides");
                    assert_eq!(d.hash_pct(), 100.0);
                } else {
                    seen[i] = true;
                }
            }
        }
        assert_eq!(seen, [true, true, true], "each gate rejects some case");
        // A clean pair passes at 100.
        assert!(super::compare(&h, &a, &h, &a, &Params::new(100, false)).is_some());
    }

    #[test]
    fn detail_follows_the_winning_transform() {
        let p = Params::new(90, true);
        let ha = asymmetric(9);
        let a = grid(4);
        let edited = with_block(&a, 10, 2, 40);
        let plain = super::compare(&ha, &a, &ha, &edited, &p).unwrap();
        assert!(plain.detail < 1000);
        for t in Transform::ALL {
            let hb = apply(&ha, t);
            // A clean transformed copy reads 100, the edited one as unrotated.
            let clean = super::compare(&ha, &a, &hb, &transform_detail(&a, t), &p).unwrap();
            assert_eq!(clean.transform, t);
            assert_eq!(clean.detail, 1000, "{t:?}");
            let b = transform_detail(&edited, t);
            let d = super::compare(&ha, &a, &hb, &b, &p).unwrap();
            assert_eq!(d.detail, plain.detail, "{t:?}");
            let r = super::compare(&hb, &b, &ha, &a, &p).unwrap();
            assert_eq!(r.transform, t.inverse());
            assert_eq!(r.key(), d.key(), "{t:?}");
        }
        // Without transforms, the rotated copy fails on the hashes already.
        let off = Params::new(90, false);
        let hb = apply(&ha, Transform::Rot90);
        assert!(
            super::compare(&ha, &a, &hb, &transform_detail(&a, Transform::Rot90), &off).is_none()
        );
    }
}
