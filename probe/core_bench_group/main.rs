//! Grouping benchmark (DESIGN section 11): 200,000 synthetic fingerprints
//! with realistic clusters, at 90 % and 80 %, transforms off and on.
//!
//! Run: `cargo run --release -p dupcore --example core_bench_group [n] [mm] [t|f] [brute|mih]`
//! With no arguments it runs all four configurations at n = 200,000.
//! `... core_bench_group matrix` runs both forced search paths over the
//! cost-model fit matrix; `... core_bench_group choose` prints only the
//! estimates and the chosen path (no search).

use std::sync::atomic::AtomicBool;
use std::time::Instant;

use dupcore::group::{FileRecord, GroupProgress, group_files};
use dupcore::index::{SearchPath, Tuning};
use dupcore::similarity::Params;
use dupcore::{DETAIL_N, Detail, Fingerprint};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn flip(&mut self, h: u64, max_bits: u64) -> u64 {
        let mut v = h;
        for _ in 0..self.below(max_bits + 1) {
            v ^= 1 << self.below(64);
        }
        v
    }
}

/// A detail grid that every dihedral transform maps onto itself (a function of
/// the distance from the centre), so a rotated near copy keeps its pairs: the
/// benchmark measures the cost of the detail check, not a change in the pair
/// set. Drawn from its own generator, so the hashes stay as before.
fn detail_of(id: u64) -> Detail {
    let mut r = Rng(id ^ 0x5DEE_CE66_D1CE_0000);
    let (a, b, c) = (40 + r.below(80), 1 + r.below(4), r.below(30));
    std::array::from_fn(|i| {
        let (x, y) = (
            (i % DETAIL_N) as i64 * 2 - 15,
            (i / DETAIL_N) as i64 * 2 - 15,
        );
        let d2 = (x * x + y * y) as u64;
        (a + (d2 * b / 8) % 90 + c) as u8
    })
}

/// The grid of a near copy: the base grid with noise of +-2 per cell.
fn noisy(d: &Detail, id: u64) -> Detail {
    let mut r = Rng(id ^ 0x0BAD_5EED_0000_0000);
    d.map(|v| (i64::from(v) + r.below(5) as i64 - 2).clamp(0, 255) as u8)
}

fn base_fp(r: &mut Rng, id: u64) -> Fingerprint {
    let mut variants = [(0, 0); 8];
    for v in variants.iter_mut() {
        *v = (r.next(), r.next());
    }
    let mut colour = [0u8; 48];
    let tone = r.below(200) as u8;
    for c in colour.iter_mut() {
        *c = tone + r.below(50) as u8;
    }
    let mut content_hash = [0u8; 32];
    content_hash[..8].copy_from_slice(&id.to_le_bytes());
    Fingerprint {
        content_hash,
        decodable: true,
        width: 4000,
        height: 3000,
        format: "JPEG".into(),
        dhash: variants[0].0,
        phash: variants[0].1,
        colour,
        variants,
        detail: detail_of(id),
    }
}

/// A near copy: a few bits flipped in every hash, a small colour shift, a
/// smaller resolution, and sometimes a rotation (the variant table rotated).
fn near_copy(r: &mut Rng, b: &Fingerprint, id: u64, rotate: bool) -> Fingerprint {
    let mut f = b.clone();
    if rotate {
        let k = 1 + r.below(7) as usize;
        for (j, slot) in f.variants.iter_mut().enumerate() {
            *slot = b.variants[(j + k) % 8];
        }
    }
    let bits = r.below(7);
    for v in f.variants.iter_mut() {
        v.0 = r.flip(v.0, bits);
        v.1 = r.flip(v.1, bits);
    }
    for c in f.colour.iter_mut() {
        *c = c.saturating_add(r.below(8) as u8);
    }
    f.dhash = f.variants[0].0;
    f.phash = f.variants[0].1;
    f.width = 2000;
    f.height = 1500;
    f.content_hash[..8].copy_from_slice(&id.to_le_bytes());
    f.detail = noisy(&b.detail, id);
    f
}

/// About 75 % unique photos, 20 % in near-duplicate clusters of 2-6, 5 %
/// byte-identical copies, and a block of 2 % near-flat images whose dHash
/// is almost zero (the case that fills MIH buckets).
fn library(n: usize, seed: u64) -> Vec<FileRecord> {
    let mut r = Rng(seed);
    let mut out = Vec::with_capacity(n);
    let mut id = 0u64;
    let push = |out: &mut Vec<FileRecord>, fp: Fingerprint, id: u64| {
        out.push(FileRecord {
            path: format!("D:\\Photos\\{:03}\\IMG_{id:07}.jpg", id % 997),
            size: 2_000_000 + (id * 7919) % 3_000_000,
            mtime_ns: id as i64 * 1_000_000_000,
            fp,
        });
    };
    while out.len() < n {
        id += 1;
        let roll = r.below(100);
        let mut base = base_fp(&mut r, id);
        if roll < 2 {
            for v in base.variants.iter_mut() {
                v.0 = r.flip(0, 3);
            }
            base.dhash = base.variants[0].0;
        }
        push(&mut out, base.clone(), id);
        if (75..95).contains(&roll) {
            for _ in 0..1 + r.below(5) {
                id += 1;
                let rotate = r.below(5) == 0;
                let c = near_copy(&mut r, &base, id, rotate);
                push(&mut out, c, id);
            }
        } else if roll >= 95 {
            push(&mut out, base, id + 1_000_000_000);
        }
    }
    out.truncate(n);
    out
}

/// The forced-path matrix of the cost-model fit: (n, min_match, transforms,
/// run brute force, run MIH). 600k brute force runs once, as the anchor
/// (its cost does not depend on min_match).
const MATRIX: &[(usize, u32, bool, bool, bool)] = &[
    (200_000, 90, false, true, true),
    (200_000, 90, true, true, true),
    (200_000, 95, false, true, true),
    (200_000, 95, true, true, true),
    (200_000, 98, false, true, true),
    (200_000, 98, true, true, true),
    (200_000, 100, false, true, true),
    (200_000, 100, true, true, true),
    (600_000, 95, false, true, true),
    (600_000, 100, false, false, true),
];

/// `matrix`: forced runs for the fit. `choose`: the estimate and the chosen
/// path only (no search), with the current `Tuning::default()`.
fn matrix(search: bool) {
    let mut cache: Vec<(usize, Vec<FileRecord>)> = Vec::new();
    println!("case | brute_ms | mih_ms | S | est_brute | est_mih | chosen");
    for &(n, mm, t, do_b, do_m) in MATRIX {
        if !cache.iter().any(|c| c.0 == n) {
            cache.push((n, library(n, 2026)));
        }
        let Some((_, files)) = cache.iter().find(|c| c.0 == n) else {
            continue;
        };
        let params = Params::new(mm, t);
        let est = dupcore::group::estimate_search(files, &params, &Tuning::default());
        let ms = |f: SearchPath, on: bool| -> String {
            if !search || !on {
                return "-".into();
            }
            match timed(files, &params, Some(f)) {
                Some(v) => v.to_string(),
                None => "cancelled".into(),
            }
        };
        let b = ms(SearchPath::BruteForce, do_b);
        let m = ms(SearchPath::Mih, do_m);
        match est {
            Some(e) => println!(
                "{n} {mm}% {} | {b} | {m} | {:.4e} | {:.4e} | {:.4e} | {:?}",
                if t { "t" } else { "f" },
                e.bucket_square_sum,
                e.brute,
                e.mih,
                e.cheaper()
            ),
            None => println!("{n} {mm}% {t} | {b} | {m} | - | - | - | BruteForce"),
        }
    }
}

/// Search time in ms of one forced run.
fn timed(files: &[FileRecord], params: &Params, force: Option<SearchPath>) -> Option<u64> {
    let tuning = Tuning {
        force,
        ..Tuning::default()
    };
    group_files(
        files,
        params,
        &tuning,
        &AtomicBool::new(false),
        &GroupProgress::default(),
    )
    .ok()
    .map(|(_, s)| s.search_ms)
}

fn run(files: &[FileRecord], mm: u32, transforms: bool, force: Option<SearchPath>) {
    let params = Params::new(mm, transforms);
    let t0 = Instant::now();
    let (groups, stats) = match group_files(
        files,
        &params,
        &Tuning {
            force,
            ..Tuning::default()
        },
        &AtomicBool::new(false),
        &GroupProgress::default(),
    ) {
        Ok(v) => v,
        Err(_) => {
            println!("cancelled");
            return;
        }
    };
    let total = t0.elapsed().as_millis();
    let grouped: usize = groups.iter().map(|g| g.members.len()).sum();
    println!(
        "n={} min_match={mm} transforms={transforms} max_dist={} path={:?} units={} searchable={} \
         pairs={} groups={} grouped_files={grouped} search_ms={} group_ms={} total_ms={total}",
        files.len(),
        params.max_dist,
        stats.path,
        stats.units,
        stats.searchable,
        stats.pairs,
        groups.len(),
        stats.search_ms,
        stats.group_ms,
    );
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("matrix") => return matrix(true),
        Some("choose") => return matrix(false),
        _ => {}
    }
    let n: usize = args.first().and_then(|s| s.parse().ok()).unwrap_or(200_000);
    let t0 = Instant::now();
    let files = library(n, 2026);
    println!(
        "generated {} fingerprints in {} ms, {} threads",
        files.len(),
        t0.elapsed().as_millis(),
        rayon::current_num_threads()
    );
    if let (Some(mm), Some(t)) = (args.get(1).and_then(|s| s.parse().ok()), args.get(2)) {
        let force = match args.get(3).map(String::as_str) {
            Some("brute") => Some(SearchPath::BruteForce),
            Some("mih") => Some(SearchPath::Mih),
            _ => None,
        };
        run(&files, mm, t == "t", force);
        return;
    }
    for &(mm, t) in &[(90, false), (90, true), (80, false), (80, true)] {
        run(&files, mm, t, None);
    }
}
