//! Grouping (DESIGN section 6): units, ranking, greedy complete linkage, so
//! that every pair inside a group passes the gate.

use std::cmp::Ordering as CmpOrdering;
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Instant;

use crate::index::{Cancelled, CostEstimate, SearchPath, Tuning, estimate, search};
use crate::model::{Detail, FileEntry, Fingerprint, Group, Member, SearchData, Transform};
use crate::similarity::{Hashes, PairDist, Params};

/// A fingerprinted file, the input of grouping.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRecord {
    /// Full display path, no `\\?\` prefix.
    pub path: String,
    /// Bytes.
    pub size: u64,
    /// Modification time, ns since the Unix epoch.
    pub mtime_ns: i64,
    /// The fingerprint.
    pub fp: Fingerprint,
}

impl FileRecord {
    fn pixels(&self) -> u64 {
        if self.fp.decodable {
            u64::from(self.fp.width) * u64::from(self.fp.height)
        } else {
            0
        }
    }
}

/// Rank order of files: resolution desc, size desc, path asc.
fn rank_cmp(a: &FileRecord, b: &FileRecord) -> CmpOrdering {
    b.pixels()
        .cmp(&a.pixels())
        .then(b.size.cmp(&a.size))
        .then_with(|| a.path.cmp(&b.path))
}

/// One member of a draft group: an index into the input files.
#[derive(Clone, Debug, PartialEq)]
pub struct DraftMember {
    /// Index into the `files` slice given to [`group_files`].
    pub file: usize,
    /// Match vs the reference, percent, one decimal.
    pub match_pct: f64,
    /// Byte-identical to the reference.
    pub exact: bool,
    /// T with T(reference) ~ this member.
    pub transform: Transform,
}

/// A group before ids are assigned. `members[0]` is the reference.
#[derive(Clone, Debug, PartialEq)]
pub struct DraftGroup {
    /// Reference first, then match desc, resolution desc, size desc, path asc.
    pub members: Vec<DraftMember>,
}

/// Timing and size of one grouping run (for the benchmark and logs).
#[derive(Clone, Debug, PartialEq)]
pub struct GroupStats {
    /// Units built from the files.
    pub units: usize,
    /// Units that entered the near-duplicate search.
    pub searchable: usize,
    /// Passing unit pairs.
    pub pairs: usize,
    /// The search path, `None` when fewer than two units were searchable.
    pub path: Option<SearchPath>,
    /// The search cost estimate, when the search built it.
    pub estimate: Option<CostEstimate>,
    /// Search time in ms.
    pub search_ms: u64,
    /// Unit building plus greedy linkage time in ms.
    pub group_ms: u64,
}

/// Progress hooks of a grouping run.
#[derive(Default)]
pub struct GroupProgress {
    /// Units processed by the search.
    pub searched: AtomicUsize,
    /// Set when the search is done and the linkage starts.
    pub linking: AtomicBool,
}

struct Unit {
    /// File indices in rank order.
    files: Vec<usize>,
}

fn find(parent: &mut [usize], mut x: usize) -> usize {
    while parent[x] != x {
        parent[x] = parent[parent[x]];
        x = parent[x];
    }
    x
}

fn union(parent: &mut [usize], a: usize, b: usize) {
    let (ra, rb) = (find(parent, a), find(parent, b));
    if ra != rb {
        // Keep the smaller index as root, so the result does not depend on
        // the order of unions.
        let (lo, hi) = if ra < rb { (ra, rb) } else { (rb, ra) };
        parent[hi] = lo;
    }
}

/// Builds the units in rank order (unit index = rank). Files are first put
/// in rank order; exact sets (same content hash) and decodable files with
/// identical (dHash, pHash, colour, detail grid) are merged.
fn build_units(files: &[FileRecord], order: &[usize]) -> Vec<Unit> {
    let n = order.len();
    // Work in rank positions so every tie-break is by rank.
    let mut parent: Vec<usize> = (0..n).collect();
    let mut by_content: HashMap<[u8; 32], usize> = HashMap::new();
    let mut by_hash: HashMap<(u64, u64, [u8; 48], Detail), usize> = HashMap::new();
    for (pos, &fi) in order.iter().enumerate() {
        let fp = &files[fi].fp;
        match by_content.get(&fp.content_hash) {
            Some(&p) => union(&mut parent, p, pos),
            None => {
                by_content.insert(fp.content_hash, pos);
            }
        }
        if fp.decodable {
            let key = (fp.dhash, fp.phash, fp.colour, fp.detail);
            match by_hash.get(&key) {
                Some(&p) => union(&mut parent, p, pos),
                None => {
                    by_hash.insert(key, pos);
                }
            }
        }
    }
    // Roots are the smallest rank position of each unit, so iterating in
    // rank order creates units in rank order.
    let mut unit_of_root: HashMap<usize, usize> = HashMap::new();
    let mut units: Vec<Unit> = Vec::new();
    for (pos, &file) in order.iter().enumerate() {
        let root = find(&mut parent, pos);
        let u = *unit_of_root.entry(root).or_insert_with(|| {
            units.push(Unit { files: Vec::new() });
            units.len() - 1
        });
        units[u].files.push(file);
    }
    units
}

/// Ranks the files, builds the units and returns them with the searchable
/// unit indices, their hashes and their detail grids (from the best
/// decodable file of each unit), all in rank order.
#[allow(clippy::type_complexity)]
fn searchable(files: &[FileRecord]) -> (Vec<Unit>, Vec<usize>, Vec<Hashes>, Vec<Detail>) {
    let mut order: Vec<usize> = (0..files.len()).collect();
    order.sort_by(|&a, &b| rank_cmp(&files[a], &files[b]).then(a.cmp(&b)));
    let units = build_units(files, &order);
    let mut search_units: Vec<usize> = Vec::new();
    let mut hashes: Vec<Hashes> = Vec::new();
    let mut details: Vec<Detail> = Vec::new();
    for (u, unit) in units.iter().enumerate() {
        if let Some(&f) = unit.files.iter().find(|&&f| files[f].fp.decodable) {
            search_units.push(u);
            hashes.push(Hashes::of(&files[f].fp));
            details.push(files[f].fp.detail);
        }
    }
    (units, search_units, hashes, details)
}

/// The search cost estimate for these files, without running the search
/// (for the benchmark).
pub fn estimate_search(
    files: &[FileRecord],
    params: &Params,
    tuning: &Tuning,
) -> Option<CostEstimate> {
    let (_, _, hashes, _) = searchable(files);
    estimate(&hashes, params, tuning)
}

/// Groups the files. Deterministic: the input order and the rayon thread
/// count do not change the output.
pub fn group_files(
    files: &[FileRecord],
    params: &Params,
    tuning: &Tuning,
    cancel: &AtomicBool,
    progress: &GroupProgress,
) -> Result<(Vec<DraftGroup>, GroupStats), Cancelled> {
    let t0 = Instant::now();
    let (units, search_units, hashes, details) = searchable(files);
    let build_ms = t0.elapsed().as_millis() as u64;

    let t1 = Instant::now();
    let (pairs, path, estimate) = if hashes.len() >= 2 {
        let out = search(
            &hashes,
            &details,
            params,
            tuning,
            cancel,
            &progress.searched,
        )?;
        (out.pairs, Some(out.path), out.estimate)
    } else {
        (Vec::new(), None, None)
    };
    let search_ms = t1.elapsed().as_millis() as u64;
    progress.linking.store(true, Ordering::Relaxed);

    let t2 = Instant::now();
    // Adjacency per unit, sorted by neighbour unit index. The stored
    // distance maps this unit to the neighbour: T(this) ~ neighbour.
    let mut adj: Vec<Vec<(u32, PairDist)>> = vec![Vec::new(); units.len()];
    for p in &pairs {
        let a = search_units[p.a as usize];
        let b = search_units[p.b as usize];
        adj[a].push((b as u32, p.dist));
        adj[b].push((a as u32, p.dist.reversed()));
    }
    let pair_count = pairs.len();
    drop(pairs);
    for list in adj.iter_mut() {
        list.sort_unstable_by_key(|e| e.0);
    }
    let is_neighbour =
        |x: usize, y: usize| -> bool { adj[x].binary_search_by_key(&(y as u32), |e| e.0).is_ok() };

    let mut assigned = vec![false; units.len()];
    let mut groups = Vec::new();
    for u in 0..units.len() {
        if u % 1024 == 0 && cancel.load(Ordering::Relaxed) {
            return Err(Cancelled);
        }
        if assigned[u] {
            continue;
        }
        assigned[u] = true;
        let mut members_units: Vec<(usize, Option<PairDist>)> = vec![(u, None)];
        let mut cands: Vec<(usize, PairDist)> = adj[u]
            .iter()
            .filter(|e| !assigned[e.0 as usize])
            .map(|e| (e.0 as usize, e.1))
            .collect();
        cands.sort_by_key(|&(v, d)| (d.key(), v));
        for (v, d) in cands {
            if members_units[1..].iter().all(|&(w, _)| is_neighbour(v, w)) {
                members_units.push((v, Some(d)));
            }
        }
        for &(v, _) in &members_units {
            assigned[v] = true;
        }
        let count: usize = members_units
            .iter()
            .map(|&(v, _)| units[v].files.len())
            .sum();
        if count < 2 {
            continue;
        }
        groups.push(make_group(files, &units, &members_units));
    }
    let group_ms = build_ms + t2.elapsed().as_millis() as u64;
    let stats = GroupStats {
        units: units.len(),
        searchable: hashes.len(),
        pairs: pair_count,
        path,
        estimate,
        search_ms,
        group_ms,
    };
    Ok((groups, stats))
}

fn make_group(
    files: &[FileRecord],
    units: &[Unit],
    members_units: &[(usize, Option<PairDist>)],
) -> DraftGroup {
    let reference = units[members_units[0].0].files[0];
    let ref_hash = files[reference].fp.content_hash;
    let mut members = Vec::new();
    for &(v, dist) in members_units {
        for &f in &units[v].files {
            let exact = files[f].fp.content_hash == ref_hash;
            let (match_pct, transform) = match dist {
                None => (100.0, Transform::None),
                Some(d) => (d.match_pct(), d.transform),
            };
            members.push(DraftMember {
                file: f,
                match_pct,
                exact,
                transform,
            });
        }
    }
    let (first, rest) = members.split_at_mut(1);
    debug_assert_eq!(first[0].file, reference);
    rest.sort_by(|x, y| {
        y.match_pct
            .total_cmp(&x.match_pct)
            .then_with(|| rank_cmp(&files[x.file], &files[y.file]))
    });
    DraftGroup { members }
}

/// Splits a path into (file name, containing folder) for display.
pub fn name_and_folder(path: &str) -> (String, String) {
    let p = Path::new(path);
    let name = p
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string());
    let folder = p
        .parent()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    (name, folder)
}

/// The IPC entry of a file.
pub fn file_entry(id: u32, rec: &FileRecord) -> FileEntry {
    let (name, folder) = name_and_folder(&rec.path);
    FileEntry {
        id,
        path: rec.path.clone(),
        name,
        folder,
        size: rec.size,
        modified: rec.mtime_ns.div_euclid(1_000_000),
        width: if rec.fp.decodable { rec.fp.width } else { 0 },
        height: if rec.fp.decodable { rec.fp.height } else { 0 },
        format: rec.fp.format.clone(),
        decodable: rec.fp.decodable,
        search: Some(SearchData {
            content_hash: rec.fp.content_hash,
            hashes: rec.fp.decodable.then(|| Hashes::of(&rec.fp)),
            detail: rec.fp.detail,
        }),
    }
}

/// Sorts groups into backend order: reclaimable desc, then id.
pub fn sort_groups(groups: &mut [Group]) {
    groups.sort_by(|a, b| b.reclaimable.cmp(&a.reclaimable).then(a.id.cmp(&b.id)));
}

/// Recomputes `min_match`, `all_exact` and `reclaimable` of a group from
/// its members and the file sizes.
pub fn refresh_group(group: &mut Group, size_of: impl Fn(u32) -> u64) {
    group.min_match = group
        .members
        .iter()
        .map(|m| m.match_pct)
        .fold(100.0, f64::min);
    group.all_exact = group.members.iter().all(|m| m.exact);
    let total: u64 = group.members.iter().map(|m| size_of(m.file_id)).sum();
    let reference = group.members.first().map_or(0, |m| size_of(m.file_id));
    group.reclaimable = total.saturating_sub(reference);
}

/// Assigns ids: files in some group get ids 1.. in path order, groups get
/// ids 1.. in creation (rank) order. Returns the entries of grouped files
/// and the IPC groups in backend order.
pub fn finalize(files: &[FileRecord], drafts: &[DraftGroup]) -> (Vec<FileEntry>, Vec<Group>) {
    let mut grouped: Vec<usize> = drafts
        .iter()
        .flat_map(|g| g.members.iter().map(|m| m.file))
        .collect();
    grouped.sort_by(|&a, &b| files[a].path.cmp(&files[b].path).then(a.cmp(&b)));
    grouped.dedup();
    let mut id_of: HashMap<usize, u32> = HashMap::with_capacity(grouped.len());
    let mut entries = Vec::with_capacity(grouped.len());
    for (i, &f) in grouped.iter().enumerate() {
        let id = i as u32 + 1;
        id_of.insert(f, id);
        entries.push(file_entry(id, &files[f]));
    }
    let size_by_id: HashMap<u32, u64> = entries.iter().map(|e| (e.id, e.size)).collect();
    let mut groups: Vec<Group> = drafts
        .iter()
        .enumerate()
        .map(|(gi, g)| {
            let members = g
                .members
                .iter()
                .enumerate()
                .map(|(mi, m)| Member {
                    file_id: id_of.get(&m.file).copied().unwrap_or(0),
                    reference: mi == 0,
                    match_pct: m.match_pct,
                    exact: m.exact,
                    transform: m.transform,
                })
                .collect();
            let mut group = Group {
                id: gi as u32 + 1,
                members,
                min_match: 100.0,
                all_exact: true,
                reclaimable: 0,
            };
            refresh_group(&mut group, |id| size_by_id.get(&id).copied().unwrap_or(0));
            group
        })
        .collect();
    sort_groups(&mut groups);
    (entries, groups)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::tests::{Rng, clustered_detail};
    use crate::similarity::compare as compare_detail;
    use crate::similarity::tests::{FLAT, compare};

    pub(crate) fn fp_from(h: &Hashes, content: u64, w: u32) -> Fingerprint {
        fp_with(h, &FLAT, content, w)
    }

    fn fp_with(h: &Hashes, detail: &Detail, content: u64, w: u32) -> Fingerprint {
        let mut ch = [0u8; 32];
        ch[..8].copy_from_slice(&content.to_le_bytes());
        Fingerprint {
            content_hash: ch,
            decodable: true,
            width: w,
            height: w,
            format: "JPEG".into(),
            dhash: h.variants[0].0,
            phash: h.variants[0].1,
            colour: h.colour,
            variants: h.variants,
            detail: *detail,
        }
    }

    fn rec(path: &str, size: u64, fp: Fingerprint) -> FileRecord {
        FileRecord {
            path: path.into(),
            size,
            mtime_ns: 0,
            fp,
        }
    }

    fn hashes(d: u64, p: u64) -> Hashes {
        Hashes {
            variants: [(d, p); 8],
            colour: [100; 48],
        }
    }

    fn run(files: &[FileRecord], mm: u32, t: bool) -> Vec<DraftGroup> {
        group_files(
            files,
            &Params::new(mm, t),
            &Tuning::default(),
            &AtomicBool::new(false),
            &GroupProgress::default(),
        )
        .unwrap()
        .0
    }

    fn paths(files: &[FileRecord], g: &DraftGroup) -> Vec<String> {
        g.members
            .iter()
            .map(|m| files[m.file].path.clone())
            .collect()
    }

    #[test]
    fn dhash_collision_alone_does_not_group() {
        // Port of the Python version's test_dhash_collision_alone_does_not_group.
        let mut files = vec![
            rec("a.png", 10, fp_from(&hashes(0b1011, 0), 1, 10)),
            rec("b.png", 20, fp_from(&hashes(0b1011, u64::MAX), 2, 10)),
        ];
        assert!(run(&files, 90, false).is_empty());
        files[1].fp = fp_from(&hashes(0b1011, 0b1), 2, 10);
        assert_eq!(run(&files, 90, false).len(), 1);
    }

    #[test]
    fn chain_gives_a_and_b_only() {
        // A ~ B (3 bits), B ~ C (3 bits), A !~ C (6 bits > 5 at 92 %).
        let p = Params::new(92, false);
        assert_eq!(p.max_dist, 5);
        let a = hashes(0, 0);
        let b = hashes(0b111, 0b111);
        let c = hashes(0b111_111, 0b111_111);
        assert!(compare(&a, &b, &p).is_some());
        assert!(compare(&b, &c, &p).is_some());
        assert!(compare(&a, &c, &p).is_none());
        let files = vec![
            rec("A.jpg", 30, fp_from(&a, 1, 300)),
            rec("B.jpg", 20, fp_from(&b, 2, 200)),
            rec("C.jpg", 10, fp_from(&c, 3, 100)),
        ];
        let g = run(&files, 92, false);
        assert_eq!(g.len(), 1);
        assert_eq!(paths(&files, &g[0]), vec!["A.jpg", "B.jpg"]);
        assert_eq!(g[0].members[1].match_pct, 95.3);
    }

    #[test]
    fn exact_sets_always_group_even_undecodable() {
        let mut u1 = Fingerprint::undecodable([7; 32], "HEIC");
        u1.decodable = false;
        let u2 = u1.clone();
        let other = Fingerprint::undecodable([8; 32], "HEIC");
        let files = vec![
            rec("x\\one.heic", 5, u1),
            rec("y\\two.heic", 5, u2),
            rec("z\\three.heic", 5, other),
        ];
        let g = run(&files, 100, false);
        assert_eq!(g.len(), 1);
        assert_eq!(paths(&files, &g[0]), vec!["x\\one.heic", "y\\two.heic"]);
        assert!(g[0].members.iter().all(|m| m.exact && m.match_pct == 100.0));
        // A decodable exact pair whose hashes match nothing else.
        let h = hashes(5, 5);
        let files = vec![
            rec("a", 1, fp_from(&h, 9, 10)),
            rec("b", 1, fp_from(&h, 9, 10)),
        ];
        let g = run(&files, 100, false);
        assert_eq!(g.len(), 1);
        assert!(g[0].members.iter().all(|m| m.exact));
    }

    #[test]
    fn identical_fingerprints_form_one_unit() {
        let h = hashes(42, 43);
        let files = vec![
            rec("p1.jpg", 100, fp_from(&h, 1, 50)),
            rec("p2.jpg", 200, fp_from(&h, 2, 50)),
            rec("p3.jpg", 300, fp_from(&h, 3, 50)),
        ];
        let (g, stats) = group_files(
            &files,
            &Params::new(100, false),
            &Tuning::default(),
            &AtomicBool::new(false),
            &GroupProgress::default(),
        )
        .unwrap();
        assert_eq!(stats.units, 1);
        assert_eq!(g.len(), 1);
        // Same resolution: the largest file is the reference.
        assert_eq!(paths(&files, &g[0]), vec!["p3.jpg", "p2.jpg", "p1.jpg"]);
        assert!(g[0].members.iter().all(|m| m.match_pct == 100.0));
        assert!(g[0].members[0].exact);
        assert!(!g[0].members[1].exact, "same hashes, different bytes");
    }

    #[test]
    fn same_hashes_different_detail_are_two_units() {
        // Equal hashes and colour but a local edit in the detail grid: not
        // one unit, and at 100 % not one group.
        let h = hashes(42, 43);
        let a = crate::similarity::tests::grid(1);
        let mut b = a;
        for i in [100usize, 101, 116, 117] {
            b[i] = b[i].saturating_add(30);
        }
        let files = vec![
            rec("a.jpg", 100, fp_with(&h, &a, 1, 50)),
            rec("b.jpg", 200, fp_with(&h, &b, 2, 50)),
        ];
        let (g, stats) = group_files(
            &files,
            &Params::new(100, false),
            &Tuning::default(),
            &AtomicBool::new(false),
            &GroupProgress::default(),
        )
        .unwrap();
        assert_eq!(stats.units, 2);
        assert!(g.is_empty(), "a local difference is not 100 %");
        // At 90 % they group, below 100 %.
        let g = run(&files, 90, false);
        assert_eq!(g.len(), 1);
        let pct = g[0].members[1].match_pct;
        assert!((90.0..100.0).contains(&pct), "{pct}");
    }

    #[test]
    fn reference_and_member_order() {
        let base = hashes(0, 0);
        let near1 = hashes(0b1, 0b1); // 98.4
        let near3 = hashes(0b111, 0); // 95.3
        let files = vec![
            rec("c_small.jpg", 50, fp_from(&near1, 1, 100)),
            rec("a_big.jpg", 10, fp_from(&base, 2, 400)),
            rec("b_far_large.jpg", 900, fp_from(&near3, 3, 300)),
            rec("d_far_small.jpg", 5, fp_from(&near3, 4, 300)),
            rec("e_exact_of_big.jpg", 10, fp_from(&base, 2, 400)),
        ];
        let g = run(&files, 90, false);
        assert_eq!(g.len(), 1);
        let got = paths(&files, &g[0]);
        assert_eq!(
            got,
            vec![
                "a_big.jpg",
                "e_exact_of_big.jpg",
                "c_small.jpg",
                "b_far_large.jpg",
                "d_far_small.jpg"
            ]
        );
        let m = &g[0].members;
        assert!(m[0].exact && m[1].exact && !m[2].exact);
        assert_eq!(m[1].match_pct, 100.0);
        assert_eq!(m[2].match_pct, 98.4);
        assert_eq!(m[3].match_pct, 95.3);
        let (entries, groups) = finalize(&files, &g);
        assert_eq!(entries.len(), 5);
        // Reclaimable = sum - reference size.
        assert_eq!(groups[0].reclaimable, 50 + 900 + 5 + 10);
        assert_eq!(groups[0].min_match, 95.3);
        assert!(!groups[0].all_exact);
        assert!(groups[0].members[0].reference);
        assert_eq!(groups[0].members.iter().filter(|m| m.reference).count(), 1);
        // Ids follow path order.
        assert_eq!(entries[0].name, "a_big.jpg");
        assert_eq!(entries[0].id, 1);
    }

    #[test]
    fn member_transform_is_relative_to_the_reference() {
        // Reference R (bigger); M is R rotated: variants of M are those of
        // R permuted so that M = T_1(R). Build M so that T_3(M) ~ R, i.e. the
        // match is found as T_k(member) ~ reference and must report T_k^-1.
        let r_h = Hashes {
            variants: [
                (1, 1),
                (2, 2),
                (3, 3),
                (4, 4),
                (5, 5),
                (6, 6),
                (7, 7),
                (8, 8),
            ]
            .map(|(a, b): (u64, u64)| {
                (
                    a.wrapping_mul(0x9E37_79B9_7F4A_7C15),
                    b.wrapping_mul(0xC2B2_AE3D_27D4_EB4F),
                )
            }),
            colour: [100; 48],
        };
        let mut m_h = r_h;
        // m.variants[3] == r.variants[0]: T_3(M) ~ R, so T(R) ~ M with T = T_3^-1 = rot90.
        m_h.variants[0] = (0xDEAD_BEEF_0000_0001, 0x0BAD_F00D_0000_0002);
        m_h.variants[3] = r_h.variants[0];
        for k in [1usize, 2, 4, 5, 6, 7] {
            m_h.variants[k] = (k as u64 * 0x1234_5678_9ABC, k as u64 * 0x0FED_CBA9_8765);
        }
        let files = vec![
            rec("member.jpg", 10, fp_from(&m_h, 2, 100)),
            rec("ref.jpg", 10, fp_from(&r_h, 1, 200)),
        ];
        let g = run(&files, 95, true);
        assert_eq!(g.len(), 1);
        assert_eq!(paths(&files, &g[0]), vec!["ref.jpg", "member.jpg"]);
        assert_eq!(g[0].members[1].transform, Transform::Rot90);
        assert!(run(&files, 95, false).is_empty());
    }

    fn synthetic_files(n: usize, seed: u64, t: bool) -> Vec<FileRecord> {
        let mut r = Rng(seed);
        let mut out = Vec::new();
        let (units, details) = clustered_detail(n, seed, t);
        for (i, (h, d)) in units.iter().zip(&details).enumerate() {
            let mut fp = fp_with(h, d, 1_000_000 + i as u64, 100 + r.below(4) as u32 * 50);
            if r.below(20) == 0 {
                fp = Fingerprint::undecodable(fp.content_hash, "HEIC");
            }
            let size = 1000 + r.below(5);
            // A few byte-identical copies mixed in (decodable and not).
            if r.below(10) == 0 {
                out.push(rec(&format!("copy\\f{i:05}.jpg"), size, fp.clone()));
            }
            out.push(rec(&format!("f{i:05}.jpg"), size, fp));
        }
        out
    }

    #[test]
    fn clique_property_against_brute_force() {
        for &(mm, t) in &[(90u32, false), (85, true), (80, false)] {
            let files = synthetic_files(1_500, 21 + mm as u64, t);
            let p = Params::new(mm, t);
            let groups = run(&files, mm, t);
            assert!(
                groups.iter().any(|g| g.members.len() >= 3),
                "needs real groups"
            );
            let mut seen = std::collections::HashSet::new();
            let mut lowered = 0;
            for g in &groups {
                assert!(g.members.len() >= 2);
                for (i, x) in g.members.iter().enumerate() {
                    assert!(seen.insert(x.file), "a file is in two groups");
                    for y in &g.members[i + 1..] {
                        let (fx, fy) = (&files[x.file].fp, &files[y.file].fp);
                        let ok = fx.content_hash == fy.content_hash
                            || (fx.decodable
                                && fy.decodable
                                && compare_detail(
                                    &Hashes::of(fx),
                                    &fx.detail,
                                    &Hashes::of(fy),
                                    &fy.detail,
                                    &p,
                                )
                                .is_some());
                        assert!(ok, "{} vs {}", files[x.file].path, files[y.file].path);
                    }
                }
                // Match vs reference agrees with a direct comparison.
                let r = &files[g.members[0].file].fp;
                for m in &g.members[1..] {
                    let f = &files[m.file].fp;
                    if f.content_hash == r.content_hash {
                        assert!(m.exact && m.match_pct == 100.0);
                    } else if (f.dhash, f.phash, f.colour, f.detail)
                        == (r.dhash, r.phash, r.colour, r.detail)
                    {
                        assert_eq!(m.match_pct, 100.0);
                    } else {
                        let d = compare_detail(
                            &Hashes::of(r),
                            &r.detail,
                            &Hashes::of(f),
                            &f.detail,
                            &p,
                        )
                        .unwrap();
                        assert_eq!(m.match_pct, d.match_pct());
                        assert_eq!(m.transform, d.transform);
                        if d.detail < 1000 {
                            lowered += 1;
                        }
                    }
                }
            }
            assert!(
                lowered > 0,
                "mm {mm}: needs members the detail check lowered"
            );
            // Every exact set is fully inside one group.
            let mut by_hash: HashMap<[u8; 32], Vec<usize>> = HashMap::new();
            for (i, f) in files.iter().enumerate() {
                by_hash.entry(f.fp.content_hash).or_default().push(i);
            }
            let group_of: HashMap<usize, usize> = groups
                .iter()
                .enumerate()
                .flat_map(|(gi, g)| g.members.iter().map(move |m| (m.file, gi)))
                .collect();
            for set in by_hash.values().filter(|s| s.len() >= 2) {
                let g0 = group_of.get(&set[0]);
                assert!(g0.is_some());
                assert!(set.iter().all(|f| group_of.get(f) == g0));
            }
        }
    }

    fn canonical(
        files: &[FileRecord],
        groups: &[DraftGroup],
    ) -> Vec<Vec<(String, u64, bool, Transform)>> {
        groups
            .iter()
            .map(|g| {
                g.members
                    .iter()
                    .map(|m| {
                        (
                            files[m.file].path.clone(),
                            (m.match_pct * 10.0) as u64,
                            m.exact,
                            m.transform,
                        )
                    })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn deterministic_under_shuffle_and_thread_count() {
        let files = synthetic_files(2_500, 77, true);
        let base = canonical(&files, &run(&files, 85, true));
        let mut shuffled = files.clone();
        let mut r = Rng(5);
        for i in (1..shuffled.len()).rev() {
            let j = r.below(i as u64 + 1) as usize;
            shuffled.swap(i, j);
        }
        assert_eq!(canonical(&shuffled, &run(&shuffled, 85, true)), base);
        for threads in [1, 8] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap();
            let got = pool.install(|| canonical(&shuffled, &run(&shuffled, 85, true)));
            assert_eq!(got, base, "{threads} threads");
        }
        // Finalised output (ids) is identical too.
        let a = finalize(&files, &run(&files, 85, true));
        let b = finalize(&shuffled, &run(&shuffled, 85, true));
        assert_eq!(a, b);
    }

    #[test]
    fn groups_sorted_by_reclaimable_then_id() {
        let h1 = hashes(1, 1);
        let h2 = hashes(u64::MAX, u64::MAX);
        let files = vec![
            rec("a1", 10, fp_from(&h1, 1, 10)),
            rec("a2", 10, fp_from(&h1, 1, 10)),
            rec("b1", 500, fp_from(&h2, 2, 10)),
            rec("b2", 500, fp_from(&h2, 2, 10)),
        ];
        let (_, groups) = finalize(&files, &run(&files, 90, false));
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].reclaimable, 500);
        assert_eq!(groups[1].reclaimable, 10);
    }

    #[test]
    fn cancel_stops_grouping() {
        let files = synthetic_files(500, 1, false);
        let r = group_files(
            &files,
            &Params::new(90, false),
            &Tuning::default(),
            &AtomicBool::new(true),
            &GroupProgress::default(),
        );
        assert!(r.is_err());
    }
}
