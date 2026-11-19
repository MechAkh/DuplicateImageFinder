//! Candidate search (DESIGN section 5): every unit pair (a < b) that passes
//! [`compare`], by brute force or by multi-index hashing. Both paths return
//! exactly the same pair set.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use rayon::prelude::*;

use crate::similarity::{Hashes, PairDist, Params, compare, ham};

/// The search path that ran.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchPath {
    /// All pairs.
    BruteForce,
    /// Multi-index hashing on the dHash.
    Mih,
}

/// The path selection: a cost model plus two cheap guards (injectable so
/// tests can force a path or move a threshold).
///
/// Costs are in units of one brute-force pair test with transforms off:
///
/// - brute force: `n(n-1)/2 * V_b`, with `V_b = 1` (transforms off) or
///   `brute_transform_factor` (on);
/// - MIH: `mih_candidate * S * V_m`, with `S` = the sum over segments and
///   buckets of the bucket size squared, and `V_m = 1` (off) or
///   `mih_transform_factor` (on).
///
/// MIH runs only when its estimate is lower. The constants were fitted with
/// `probe/core_bench_group` (see [`Tuning::default`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tuning {
    /// Brute force below this many units (no buckets are built).
    pub brute_below: usize,
    /// Brute force when any segment would have fewer bits (no buckets are
    /// built: such segments always give a huge `S`).
    pub min_segment_bits: u32,
    /// `V_b` with transforms on.
    pub brute_transform_factor: f64,
    /// MIH cost of one bucket candidate, in brute-force pair tests.
    pub mih_candidate: f64,
    /// `V_m` with transforms on.
    pub mih_transform_factor: f64,
    /// Skip the cost model and run this path.
    pub force: Option<SearchPath>,
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            brute_below: 2_000,
            min_segment_bits: 8,
            // Fitted 2026-11-20 with `core_bench_group matrix` (200k and
            // 600k synthetic units, 16 threads): a brute pair test costs
            // ~0.15 ns at 200k with transforms off and 4.3x that with them
            // on; MIH costs ~8.5 ns per unit of S (60 pair tests), and 15x
            // that with transforms on (8 lookups per unit, and each candidate
            // runs the 16-direction compare).
            brute_transform_factor: 4.3,
            mih_candidate: 60.0,
            mih_transform_factor: 15.0,
            force: None,
        }
    }
}

/// The cost-model estimate of one search (see [`Tuning`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CostEstimate {
    /// Units searched.
    pub n: usize,
    /// Sum over segments and buckets of the bucket size squared (`S`).
    pub bucket_square_sum: f64,
    /// Estimated brute-force cost.
    pub brute: f64,
    /// Estimated MIH cost.
    pub mih: f64,
}

impl CostEstimate {
    /// The cheaper path by the estimate.
    pub fn cheaper(&self) -> SearchPath {
        if self.mih < self.brute {
            SearchPath::Mih
        } else {
            SearchPath::BruteForce
        }
    }
}

impl Tuning {
    /// The estimate for `n` units with the given `S`.
    pub fn estimate(&self, n: usize, transforms: bool, bucket_square_sum: f64) -> CostEstimate {
        let nn = n as f64;
        let (vb, vm) = if transforms {
            (self.brute_transform_factor, self.mih_transform_factor)
        } else {
            (1.0, 1.0)
        };
        CostEstimate {
            n,
            bucket_square_sum,
            brute: nn * (nn - 1.0) / 2.0 * vb,
            mih: self.mih_candidate * bucket_square_sum * vm,
        }
    }
}

/// A passing pair of unit indices, `a < b`; `dist.transform` maps a to b.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pair {
    /// The lower unit index.
    pub a: u32,
    /// The higher unit index.
    pub b: u32,
    /// The best distance, with T(a) ~ b.
    pub dist: PairDist,
}

/// The search was cancelled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cancelled;

/// The search result.
#[derive(Clone, Debug, PartialEq)]
pub struct SearchOutput {
    /// All passing pairs, sorted by (a, b).
    pub pairs: Vec<Pair>,
    /// The path that ran.
    pub path: SearchPath,
    /// The cost estimate, when the buckets were built (also on a forced
    /// path, so the benchmark can fit the model).
    pub estimate: Option<CostEstimate>,
}

/// The `max_dist + 1` disjoint dHash segments as (shift, bits), covering
/// all 64 bits. The first `64 % s` segments get one extra bit.
pub fn segments(max_dist: u32) -> Vec<(u32, u32)> {
    let s = (max_dist + 1).min(64);
    let base = 64 / s;
    let extra = 64 % s;
    let mut out = Vec::with_capacity(s as usize);
    let mut shift = 0;
    for i in 0..s {
        let bits = base + u32::from(i < extra);
        out.push((shift, bits));
        shift += bits;
    }
    out
}

#[inline]
fn seg_key(h: u64, (shift, bits): (u32, u32)) -> u64 {
    if bits >= 64 {
        h
    } else {
        (h >> shift) & ((1u64 << bits) - 1)
    }
}

/// Finds every passing pair. `progress` counts processed units (0..n).
pub fn search(
    units: &[Hashes],
    params: &Params,
    tuning: &Tuning,
    cancel: &AtomicBool,
    progress: &AtomicUsize,
) -> Result<SearchOutput, Cancelled> {
    let n = units.len();
    let segs = segments(params.max_dist);
    // Pigeonhole needs more segments than max_dist.
    let mih_possible = segs.len() as u32 > params.max_dist;
    let min_bits = segs.iter().map(|s| s.1).min().unwrap_or(0);
    let build = mih_possible
        && (tuning.force.is_some()
            || (n >= tuning.brute_below && min_bits >= tuning.min_segment_bits));
    let mut buckets = None;
    let mut estimate = None;
    if build {
        let b = build_buckets(units, &segs);
        let sq: f64 = b.iter().map(bucket_square_sum).sum();
        estimate = Some(tuning.estimate(n, params.transforms, sq));
        buckets = Some(b);
    }
    let choice = match tuning.force {
        Some(SearchPath::Mih) if mih_possible => SearchPath::Mih,
        Some(_) => SearchPath::BruteForce,
        None => estimate.map_or(SearchPath::BruteForce, |e| e.cheaper()),
    };
    if choice == SearchPath::Mih
        && let Some(b) = &buckets
    {
        return mih_with(units, params, &segs, b, cancel, progress).map(|pairs| SearchOutput {
            pairs,
            path: SearchPath::Mih,
            estimate,
        });
    }
    drop(buckets);
    brute_force(units, params, cancel, progress).map(|pairs| SearchOutput {
        pairs,
        path: SearchPath::BruteForce,
        estimate,
    })
}

/// The cost estimate for `units` (builds the buckets; `None` when MIH is
/// not possible for this `max_dist`).
pub fn estimate(units: &[Hashes], params: &Params, tuning: &Tuning) -> Option<CostEstimate> {
    let segs = segments(params.max_dist);
    if segs.len() as u32 <= params.max_dist {
        return None;
    }
    let b = build_buckets(units, &segs);
    let sq: f64 = b.iter().map(bucket_square_sum).sum();
    Some(tuning.estimate(units.len(), params.transforms, sq))
}

/// Brute force over all pairs, in parallel over the first index.
pub fn brute_force(
    units: &[Hashes],
    params: &Params,
    cancel: &AtomicBool,
    progress: &AtomicUsize,
) -> Result<Vec<Pair>, Cancelled> {
    let n = units.len();
    let md = params.max_dist;
    // Structure of arrays for the cheap dHash prefilter, so the inner loop
    // stays in cache: [dhash of T_k] per unit.
    let dh: Vec<[u64; 8]> = units
        .iter()
        .map(|u| {
            let mut a = [0u64; 8];
            for (k, v) in a.iter_mut().enumerate() {
                *v = u.variants[k].0;
            }
            a
        })
        .collect();
    let fast = has_popcnt();
    let rows: Vec<Vec<Pair>> = (0..n)
        .into_par_iter()
        .map(|i| {
            let mut out = Vec::new();
            if cancel.load(Ordering::Relaxed) {
                return out;
            }
            if fast {
                brute_row_popcnt(&dh, units, params, md, i, &mut out);
            } else {
                brute_row(&dh, units, params, md, i, &mut out);
            }
            progress.fetch_add(1, Ordering::Relaxed);
            out
        })
        .collect();
    if cancel.load(Ordering::Relaxed) {
        return Err(Cancelled);
    }
    Ok(rows.into_iter().flatten().collect())
}

/// True when the CPU has the POPCNT instruction. The x86-64 baseline target
/// lacks it, so `count_ones` compiles to a bit-twiddling sequence unless a
/// kernel is compiled with the feature; the benchmark showed the search is
/// dominated by popcounts.
fn has_popcnt() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        std::arch::is_x86_feature_detected!("popcnt")
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        false
    }
}

/// One brute-force row: all j > i.
#[inline(always)]
fn brute_row(
    dh: &[[u64; 8]],
    units: &[Hashes],
    params: &Params,
    md: u32,
    i: usize,
    out: &mut Vec<Pair>,
) {
    let di = &dh[i];
    for (j, dj) in dh.iter().enumerate().skip(i + 1) {
        let near = if params.transforms {
            // T_k(i) vs j, and T_k(j) vs i.
            (0..8).any(|k| ham(di[k], dj[0]) <= md || ham(dj[k], di[0]) <= md)
        } else {
            ham(di[0], dj[0]) <= md
        };
        if near && let Some(d) = compare(&units[i], &units[j], params) {
            out.push(Pair {
                a: i as u32,
                b: j as u32,
                dist: d,
            });
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "popcnt")]
fn brute_row_popcnt_impl(
    dh: &[[u64; 8]],
    units: &[Hashes],
    params: &Params,
    md: u32,
    i: usize,
    out: &mut Vec<Pair>,
) {
    brute_row(dh, units, params, md, i, out);
}

/// [`brute_row`] compiled with POPCNT. Call only when [`has_popcnt`].
fn brute_row_popcnt(
    dh: &[[u64; 8]],
    units: &[Hashes],
    params: &Params,
    md: u32,
    i: usize,
    out: &mut Vec<Pair>,
) {
    #[cfg(target_arch = "x86_64")]
    // SAFETY: callers check `has_popcnt()` first, so the CPU supports the
    // feature the function was compiled for.
    unsafe {
        brute_row_popcnt_impl(dh, units, params, md, i, out)
    }
    #[cfg(not(target_arch = "x86_64"))]
    brute_row(dh, units, params, md, i, out)
}

/// One MIH row: look up every variant of i, test the candidates.
#[inline(always)]
fn mih_row(
    units: &[Hashes],
    params: &Params,
    segs: &[(u32, u32)],
    buckets: &[Bucket],
    kmax: usize,
    i: usize,
    out: &mut Vec<Pair>,
) {
    // Candidates: units whose canonical dHash shares a segment with any
    // variant of i. A pair matching as T_k(j) ~ i is found from j's side,
    // so every pair is found at least once.
    let mut cand: Vec<u32> = Vec::new();
    for &(h, _) in units[i].variants.iter().take(kmax) {
        for (s, &seg) in segs.iter().enumerate() {
            let key = seg_key(h, seg);
            let b = &buckets[s];
            let lo = b.partition_point(|e| e.0 < key);
            let hi = lo + b[lo..].partition_point(|e| e.0 == key);
            cand.extend(b[lo..hi].iter().map(|e| e.1).filter(|&j| j as usize != i));
        }
    }
    cand.sort_unstable();
    cand.dedup();
    for j in cand {
        let (a, b) = if (i as u32) < j {
            (i as u32, j)
        } else {
            (j, i as u32)
        };
        if let Some(d) = compare(&units[a as usize], &units[b as usize], params) {
            out.push(Pair { a, b, dist: d });
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "popcnt")]
fn mih_row_popcnt_impl(
    units: &[Hashes],
    params: &Params,
    segs: &[(u32, u32)],
    buckets: &[Bucket],
    kmax: usize,
    i: usize,
    out: &mut Vec<Pair>,
) {
    mih_row(units, params, segs, buckets, kmax, i, out);
}

/// [`mih_row`] compiled with POPCNT. Call only when [`has_popcnt`].
fn mih_row_popcnt(
    units: &[Hashes],
    params: &Params,
    segs: &[(u32, u32)],
    buckets: &[Bucket],
    kmax: usize,
    i: usize,
    out: &mut Vec<Pair>,
) {
    #[cfg(target_arch = "x86_64")]
    // SAFETY: callers check `has_popcnt()` first.
    unsafe {
        mih_row_popcnt_impl(units, params, segs, buckets, kmax, i, out)
    }
    #[cfg(not(target_arch = "x86_64"))]
    mih_row(units, params, segs, buckets, kmax, i, out)
}

/// One segment's bucket table: (segment key, unit index), sorted.
type Bucket = Vec<(u64, u32)>;

fn build_buckets(units: &[Hashes], segs: &[(u32, u32)]) -> Vec<Bucket> {
    segs.par_iter()
        .map(|&seg| {
            let mut b: Bucket = units
                .iter()
                .enumerate()
                .map(|(i, u)| (seg_key(u.variants[0].0, seg), i as u32))
                .collect();
            b.sort_unstable();
            b
        })
        .collect()
}

fn bucket_square_sum(b: &Bucket) -> f64 {
    let mut total = 0.0;
    let mut i = 0;
    while i < b.len() {
        let key = b[i].0;
        let run = b[i..].partition_point(|e| e.0 == key);
        total += (run as f64) * (run as f64);
        i += run;
    }
    total
}

/// Multi-index hashing search (exposed so tests can run it at any n).
pub fn mih(
    units: &[Hashes],
    params: &Params,
    cancel: &AtomicBool,
    progress: &AtomicUsize,
) -> Result<Vec<Pair>, Cancelled> {
    let segs = segments(params.max_dist);
    if segs.len() as u32 <= params.max_dist {
        return brute_force(units, params, cancel, progress);
    }
    let buckets = build_buckets(units, &segs);
    mih_with(units, params, &segs, &buckets, cancel, progress)
}

fn mih_with(
    units: &[Hashes],
    params: &Params,
    segs: &[(u32, u32)],
    buckets: &[Bucket],
    cancel: &AtomicBool,
    progress: &AtomicUsize,
) -> Result<Vec<Pair>, Cancelled> {
    let n = units.len();
    let kmax = if params.transforms { 8 } else { 1 };
    let fast = has_popcnt();
    let rows: Vec<Vec<Pair>> = (0..n)
        .into_par_iter()
        .map(|i| {
            let mut out = Vec::new();
            if cancel.load(Ordering::Relaxed) {
                return out;
            }
            if fast {
                mih_row_popcnt(units, params, segs, buckets, kmax, i, &mut out);
            } else {
                mih_row(units, params, segs, buckets, kmax, i, &mut out);
            }
            progress.fetch_add(1, Ordering::Relaxed);
            out
        })
        .collect();
    if cancel.load(Ordering::Relaxed) {
        return Err(Cancelled);
    }
    let mut pairs: Vec<Pair> = rows.into_iter().flatten().collect();
    pairs.par_sort_unstable_by_key(|p| (p.a, p.b));
    pairs.dedup_by_key(|p| (p.a, p.b));
    Ok(pairs)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::model::Transform;
    use crate::similarity::transform_colour;
    use std::collections::BTreeMap;

    /// splitmix64, so the tests need no RNG crate.
    pub(crate) struct Rng(pub u64);
    impl Rng {
        pub(crate) fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }
        pub(crate) fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
        pub(crate) fn flip(&mut self, h: u64, max_bits: u64) -> u64 {
            let mut v = h;
            for _ in 0..self.below(max_bits + 1) {
                v ^= 1 << self.below(64);
            }
            v
        }
    }

    pub(crate) fn random_unit(r: &mut Rng) -> Hashes {
        let mut variants = [(0, 0); 8];
        for v in variants.iter_mut() {
            *v = (r.next(), r.next());
        }
        let mut colour = [0u8; 48];
        let base = r.below(200) as u8;
        for c in colour.iter_mut() {
            *c = base + r.below(40) as u8;
        }
        Hashes { variants, colour }
    }

    /// A mutated copy of a unit, optionally as a transformed copy: the
    /// variant table is permuted, which is what a rotated image gives.
    pub(crate) fn near_copy(r: &mut Rng, u: &Hashes, bits: u64, t: Transform) -> Hashes {
        let mut out = *u;
        if t != Transform::None {
            // Rotate the variant table so variants[0] of the copy is u's T.
            for (k, slot) in out.variants.iter_mut().enumerate() {
                *slot = u.variants[(k + t.index()) % 8];
            }
            out.colour = transform_colour(&u.colour, t);
        }
        for v in out.variants.iter_mut() {
            v.0 = r.flip(v.0, bits);
            v.1 = r.flip(v.1, bits);
        }
        for c in out.colour.iter_mut() {
            *c = c.saturating_add(r.below(6) as u8);
        }
        out
    }

    pub(crate) fn clustered(n: usize, seed: u64, transforms: bool) -> Vec<Hashes> {
        let mut r = Rng(seed);
        let mut v = Vec::with_capacity(n);
        while v.len() < n {
            let base = random_unit(&mut r);
            let size = 1 + r.below(8) as usize;
            v.push(base);
            for _ in 1..size {
                let t = if transforms && r.below(3) == 0 {
                    Transform::from_index(r.below(8) as usize)
                } else {
                    Transform::None
                };
                let bits = r.below(10);
                v.push(near_copy(&mut r, &base, bits, t));
            }
        }
        v.truncate(n);
        v
    }

    fn degenerate(n: usize, seed: u64) -> Vec<Hashes> {
        // Many flat images: dHash near zero, so a few buckets hold most units.
        let mut r = Rng(seed);
        (0..n)
            .map(|_| {
                let mut u = random_unit(&mut r);
                // Flat images also have near-flat, similar colour grids.
                for c in u.colour.iter_mut() {
                    *c = 128 + r.below(4) as u8;
                }
                for v in u.variants.iter_mut() {
                    v.0 = if r.below(2) == 0 { 0 } else { r.flip(0, 3) };
                    v.1 = r.flip(0, 8);
                }
                u
            })
            .collect()
    }

    fn naive(units: &[Hashes], p: &Params) -> BTreeMap<(u32, u32), PairDist> {
        let mut m = BTreeMap::new();
        for i in 0..units.len() {
            for j in i + 1..units.len() {
                if let Some(d) = compare(&units[i], &units[j], p) {
                    m.insert((i as u32, j as u32), d);
                }
            }
        }
        m
    }

    fn as_map(pairs: &[Pair]) -> BTreeMap<(u32, u32), PairDist> {
        pairs.iter().map(|p| ((p.a, p.b), p.dist)).collect()
    }

    fn run(units: &[Hashes], p: &Params, force: SearchPath) -> SearchOutput {
        let tuning = Tuning {
            force: Some(force),
            ..Tuning::default()
        };
        search(
            units,
            p,
            &tuning,
            &AtomicBool::new(false),
            &AtomicUsize::new(0),
        )
        .unwrap()
    }

    #[test]
    fn segments_cover_all_64_bits_without_overlap() {
        for max_dist in 0..20 {
            let s = segments(max_dist);
            assert_eq!(s.len() as u32, max_dist + 1);
            let mut covered = 0u64;
            for &(shift, bits) in &s {
                let mask = if bits == 64 {
                    u64::MAX
                } else {
                    ((1u64 << bits) - 1) << shift
                };
                assert_eq!(covered & mask, 0);
                covered |= mask;
            }
            assert_eq!(covered, u64::MAX);
        }
    }

    #[test]
    fn mih_equals_brute_force_on_all_data_shapes() {
        let n = 2_200;
        let mut r = Rng(99);
        let random: Vec<Hashes> = (0..n).map(|_| random_unit(&mut r)).collect();
        let all: Vec<(&str, Vec<Hashes>)> = vec![
            ("random", random),
            ("clustered", clustered(n, 11, false)),
            ("clustered-t", clustered(n, 12, true)),
            ("degenerate", degenerate(n, 13)),
        ];
        for (name, units) in &all {
            for &max_dist_mm in &[100u32, 95, 90, 85, 80] {
                for &transforms in &[false, true] {
                    let p = Params::new(max_dist_mm, transforms);
                    let b = run(units, &p, SearchPath::BruteForce);
                    let m = run(units, &p, SearchPath::Mih);
                    assert_eq!(b.path, SearchPath::BruteForce);
                    assert_eq!(m.path, SearchPath::Mih);
                    assert_eq!(
                        as_map(&b.pairs),
                        as_map(&m.pairs),
                        "{name} mm={max_dist_mm} t={transforms}"
                    );
                    assert!(
                        b.pairs
                            .windows(2)
                            .all(|w| (w[0].a, w[0].b) < (w[1].a, w[1].b))
                    );
                    assert_eq!(b.pairs, m.pairs);
                    if *name != "random" && max_dist_mm <= 90 {
                        assert!(!b.pairs.is_empty(), "{name}: the test needs real matches");
                    }
                }
            }
        }
    }

    #[test]
    fn brute_force_equals_naive_reference() {
        let units = clustered(400, 5, true);
        for &t in &[false, true] {
            let p = Params::new(85, t);
            let b = run(&units, &p, SearchPath::BruteForce);
            assert_eq!(as_map(&b.pairs), naive(&units, &p));
            let m = run(&units, &p, SearchPath::Mih);
            assert_eq!(as_map(&m.pairs), naive(&units, &p));
        }
    }

    #[test]
    fn heuristic_picks_the_documented_path() {
        let cancel = AtomicBool::new(false);
        let prog = AtomicUsize::new(0);
        let small = clustered(100, 1, false);
        let p90 = Params::new(90, false);
        let t = Tuning::default();
        assert_eq!(
            search(&small, &p90, &t, &cancel, &prog).unwrap().path,
            SearchPath::BruteForce
        );
        let big = clustered(2_500, 2, false);
        // 90 %: 9-10-bit segments; at this n the model prefers brute force.
        let out = search(&big, &p90, &t, &cancel, &prog).unwrap();
        assert_eq!(out.path, SearchPath::BruteForce);
        let e = out.estimate.unwrap();
        assert!(e.mih > e.brute);
        // 95 %: 16-bit segments, small buckets -> MIH.
        let p95 = Params::new(95, false);
        let out = search(&big, &p95, &t, &cancel, &prog).unwrap();
        assert_eq!(out.path, SearchPath::Mih);
        assert!(out.estimate.unwrap().mih < out.estimate.unwrap().brute);
        // 80 %: max_dist 13, 14 segments of 4-5 bits < 8 -> brute force.
        let p80 = Params::new(80, false);
        assert_eq!(
            search(&big, &p80, &t, &cancel, &prog).unwrap().path,
            SearchPath::BruteForce
        );
        // Degenerate buckets fall back to brute force, also at 95 %.
        let deg = degenerate(2_500, 3);
        assert_eq!(
            search(&deg, &p95, &t, &cancel, &prog).unwrap().path,
            SearchPath::BruteForce
        );
        // Thresholds and constants are injectable.
        let low = Tuning {
            brute_below: 10,
            mih_candidate: 0.001,
            ..Tuning::default()
        };
        assert_eq!(
            search(&small, &p90, &low, &cancel, &prog).unwrap().path,
            SearchPath::Mih
        );
    }

    #[test]
    fn cancel_returns_cancelled() {
        let units = clustered(3_000, 4, false);
        let p = Params::new(90, true);
        let cancel = AtomicBool::new(true);
        let prog = AtomicUsize::new(0);
        assert_eq!(brute_force(&units, &p, &cancel, &prog), Err(Cancelled));
        assert_eq!(mih(&units, &p, &cancel, &prog), Err(Cancelled));
    }

    #[test]
    fn progress_counts_every_unit() {
        let units = clustered(500, 6, false);
        let p = Params::new(90, false);
        let prog = AtomicUsize::new(0);
        brute_force(&units, &p, &AtomicBool::new(false), &prog).unwrap();
        assert_eq!(prog.load(Ordering::Relaxed), 500);
    }
}
