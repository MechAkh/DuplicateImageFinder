//! Auto-select (DESIGN section 7) and the present view of a result
//! (`get_results`: deleted files left out).

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use crate::group::{refresh_group, sort_groups};
use crate::model::{FileEntry, Group, KeepRule, ScanResult, Transform};
use crate::similarity::{Params, compare};

/// Normalises a path for folder comparison: lower case, `\` separators, no
/// trailing separator.
fn norm(p: &str) -> String {
    let s: String = p.to_lowercase().replace('/', "\\");
    s.trim_end_matches('\\').to_string()
}

/// True when `path` lies inside `folder` (at any depth), compared
/// case-insensitively on a path-separator boundary: `C:\a` contains
/// `C:\a\x.jpg` but not `C:\ab\x.jpg`.
pub fn path_in_folder(path: &str, folder: &str) -> bool {
    let f = norm(folder);
    if f.is_empty() {
        return false;
    }
    let p = norm(path);
    p.len() > f.len() && p.starts_with(&f) && p[f.len()..].starts_with('\\')
}

/// Picks the keeper among `present` (in member order): the first one that
/// is best by the rule, so ties go to the earlier member.
fn keeper<'a>(
    present: &[&'a FileEntry],
    rule: KeepRule,
    folder: Option<&str>,
) -> Option<&'a FileEntry> {
    let px = |e: &FileEntry| u64::from(e.width) * u64::from(e.height);
    let mut best: Option<&FileEntry> = None;
    if rule == KeepRule::PreferFolder {
        let inside =
            folder.and_then(|f| present.iter().copied().find(|e| path_in_folder(&e.path, f)));
        return inside.or_else(|| present.first().copied());
    }
    for &e in present {
        let better = match best {
            None => true,
            Some(b) => match rule {
                KeepRule::HighestResolution => px(e) > px(b),
                KeepRule::LowestResolution => px(e) < px(b),
                KeepRule::LargestFile => e.size > b.size,
                KeepRule::SmallestFile => e.size < b.size,
                KeepRule::Newest => e.modified > b.modified,
                KeepRule::Oldest => e.modified < b.modified,
                KeepRule::PreferFolder => false,
            },
        };
        if better {
            best = Some(e);
        }
    }
    best
}

/// The file ids to mark for deletion: per group, every present (not
/// deleted) member except one keeper. Groups with fewer than two present
/// members return nothing. `folder` is used by `preferFolder` only.
///
/// For a find-by-image result (`query_image` set) it returns every present
/// match and never the search image, whatever the rule.
pub fn auto_select(
    result: &ScanResult,
    deleted: &HashSet<u32>,
    rule: KeepRule,
    folder: Option<&str>,
) -> Vec<u32> {
    let by_id: HashMap<u32, &FileEntry> = result.files.iter().map(|f| (f.id, f)).collect();
    let mut out = Vec::new();
    if result.query_image.is_some() {
        // Find by image: every present match, never the search image (the
        // reference), whatever the rule.
        for g in &result.groups {
            out.extend(
                g.members
                    .iter()
                    .filter(|m| !m.reference && Some(m.file_id) != result.query_file_id)
                    .filter(|m| !deleted.contains(&m.file_id) && by_id.contains_key(&m.file_id))
                    .map(|m| m.file_id),
            );
        }
        return out;
    }
    for g in &result.groups {
        let present: Vec<&FileEntry> = g
            .members
            .iter()
            .filter(|m| !deleted.contains(&m.file_id))
            .filter_map(|m| by_id.get(&m.file_id).copied())
            .collect();
        if present.len() < 2 {
            continue;
        }
        if let Some(keep) = keeper(&present, rule, folder) {
            out.extend(present.iter().filter(|e| e.id != keep.id).map(|e| e.id));
        }
    }
    out
}

/// Grouping rank of two entries: resolution desc, size desc, path asc
/// (`width`/`height` are 0 for an undecodable file).
fn rank_cmp(a: &FileEntry, b: &FileEntry) -> Ordering {
    let px = |e: &FileEntry| u64::from(e.width) * u64::from(e.height);
    px(b)
        .cmp(&px(a))
        .then(b.size.cmp(&a.size))
        .then_with(|| a.path.cmp(&b.path))
}

/// Match, exactness and transform of `m` vs the reference `r`, from the
/// kept search data; `None` when they cannot be compared.
fn rematch(r: &FileEntry, m: &FileEntry, params: &Params) -> Option<(f64, bool, Transform)> {
    let (rs, ms) = (r.search.as_ref()?, m.search.as_ref()?);
    if rs.content_hash == ms.content_hash {
        return Some((100.0, true, Transform::None));
    }
    let d = compare(rs.hashes.as_ref()?, ms.hashes.as_ref()?, params)?;
    Some((d.match_pct(), false, d.transform))
}

/// Makes the best present member (by grouping rank) the reference and
/// recomputes every other member against it. Returns the number of members
/// that could not be compared (they keep their old values).
fn rebase(group: &mut Group, by_id: &HashMap<u32, &FileEntry>, params: &Params) -> Result<u32, ()> {
    let entry = |id: u32| by_id.get(&id).copied().ok_or(());
    let mut best = 0;
    for (i, m) in group.members.iter().enumerate().skip(1) {
        if rank_cmp(entry(m.file_id)?, entry(group.members[best].file_id)?) == Ordering::Less {
            best = i;
        }
    }
    group.members.swap(0, best);
    let r = entry(group.members[0].file_id)?;
    let mut stale = 0;
    for (i, m) in group.members.iter_mut().enumerate() {
        if i == 0 {
            m.reference = true;
            m.match_pct = 100.0;
            m.exact = true;
            m.transform = Transform::None;
            continue;
        }
        m.reference = false;
        match rematch(r, entry(m.file_id)?, params) {
            Some((pct, exact, t)) => {
                m.match_pct = pct;
                m.exact = exact;
                m.transform = t;
            }
            None => stale += 1,
        }
    }
    // Reference first, then match desc, then rank (as grouping orders them).
    group.members[1..].sort_by(|x, y| {
        y.match_pct.total_cmp(&x.match_pct).then_with(|| {
            match (by_id.get(&x.file_id), by_id.get(&y.file_id)) {
                (Some(a), Some(b)) => rank_cmp(a, b),
                _ => Ordering::Equal,
            }
        })
    });
    Ok(stale)
}

/// The result without the deleted files, and without groups that drop below
/// two present members. Group totals and the summary's group, duplicate and
/// reclaimable counts are recomputed; `files` keeps only files still in a
/// group.
///
/// When a group's reference was deleted, the best present member by the
/// grouping rank (resolution desc, size desc, path asc) becomes the
/// reference, and every other member's match, exactness and transform are
/// recomputed against it from the search data kept in [`FileEntry::search`].
/// A group is a clique, so every pair passes; a member that still cannot
/// be compared keeps its old values and is counted in
/// [`ScanResult::stale_matches`].
pub fn present_view(result: &ScanResult, deleted: &HashSet<u32>) -> ScanResult {
    let by_id: HashMap<u32, &FileEntry> = result.files.iter().map(|f| (f.id, f)).collect();
    let size_of = |id: u32| by_id.get(&id).map_or(0, |f| f.size);
    let params = Params::new(result.min_match, result.match_transforms);
    let mut stale = result.stale_matches;
    let mut groups = Vec::new();
    for g in &result.groups {
        let mut g2 = g.clone();
        g2.members
            .retain(|m| !deleted.contains(&m.file_id) && by_id.contains_key(&m.file_id));
        if g2.members.len() < 2 {
            continue;
        }
        if !g2.members[0].reference {
            // Every member id is in `by_id` (retained above).
            stale += rebase(&mut g2, &by_id, &params).unwrap_or(0);
        }
        refresh_group(&mut g2, size_of);
        groups.push(g2);
    }
    sort_groups(&mut groups);
    let kept: HashSet<u32> = groups
        .iter()
        .flat_map(|g| g.members.iter().map(|m| m.file_id))
        .collect();
    let files: Vec<FileEntry> = result
        .files
        .iter()
        .filter(|f| kept.contains(&f.id))
        .cloned()
        .collect();
    let mut summary = result.summary.clone();
    summary.groups = groups.len() as u64;
    summary.duplicates = groups.iter().map(|g| g.members.len() as u64 - 1).sum();
    summary.reclaimable = groups.iter().map(|g| g.reclaimable).sum();
    ScanResult {
        scan_id: result.scan_id,
        folders: result.folders.clone(),
        min_match: result.min_match,
        match_transforms: result.match_transforms,
        files,
        groups,
        summary,
        errors: result.errors.clone(),
        error_count: result.error_count,
        undo_depth: result.undo_depth,
        query_image: result.query_image.clone(),
        // None once the search image's group is left out.
        query_file_id: result.query_file_id.filter(|id| kept.contains(id)),
        stale_matches: stale,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Group, Member, Summary};

    fn entry(id: u32, path: &str, size: u64, w: u32, modified: i64) -> FileEntry {
        FileEntry {
            id,
            path: path.into(),
            name: String::new(),
            folder: String::new(),
            size,
            modified,
            width: w,
            height: w,
            format: "JPEG".into(),
            decodable: true,
            search: None,
        }
    }

    fn member(id: u32, reference: bool, m: f64) -> Member {
        Member {
            file_id: id,
            reference,
            match_pct: m,
            exact: reference,
            transform: Transform::Rot90,
        }
    }

    fn result() -> ScanResult {
        // Group 1: member order 1, 2, 3, 4.
        let files = vec![
            entry(1, "C:\\a\\one.jpg", 300, 400, 50),
            entry(2, "C:\\ab\\two.jpg", 900, 200, 80),
            entry(3, "C:\\B\\three.jpg", 100, 100, 10),
            entry(4, "C:\\a\\sub\\four.jpg", 900, 100, 80),
            entry(5, "D:\\x\\five.jpg", 10, 10, 1),
            entry(6, "D:\\x\\six.jpg", 10, 10, 1),
        ];
        let g1 = Group {
            id: 1,
            members: vec![
                member(1, true, 100.0),
                member(2, false, 99.0),
                member(3, false, 95.0),
                member(4, false, 92.0),
            ],
            min_match: 92.0,
            all_exact: false,
            reclaimable: 1900,
        };
        let g2 = Group {
            id: 2,
            members: vec![member(5, true, 100.0), member(6, false, 100.0)],
            min_match: 100.0,
            all_exact: false,
            reclaimable: 10,
        };
        ScanResult {
            scan_id: 1,
            folders: vec![],
            min_match: 90,
            match_transforms: true,
            files,
            groups: vec![g1, g2],
            summary: Summary {
                groups: 2,
                duplicates: 4,
                reclaimable: 1910,
                ..Summary::default()
            },
            errors: vec![],
            error_count: 0,
            undo_depth: 3,
            query_image: None,
            query_file_id: None,
            stale_matches: 0,
        }
    }

    fn keep(rule: KeepRule, deleted: &[u32], folder: Option<&str>) -> Vec<u32> {
        let d: HashSet<u32> = deleted.iter().copied().collect();
        auto_select(&result(), &d, rule, folder)
    }

    #[test]
    fn every_rule() {
        // Group 2 (sizes, resolution and dates all tie) always keeps 5.
        assert_eq!(
            keep(KeepRule::HighestResolution, &[], None),
            vec![2, 3, 4, 6]
        );
        assert_eq!(
            keep(KeepRule::LowestResolution, &[], None),
            vec![1, 2, 4, 6]
        ); // 3 first of 3/4 tie
        assert_eq!(keep(KeepRule::LargestFile, &[], None), vec![1, 3, 4, 6]); // 2 before 4 (tie)
        assert_eq!(keep(KeepRule::SmallestFile, &[], None), vec![1, 2, 4, 6]);
        assert_eq!(keep(KeepRule::Newest, &[], None), vec![1, 3, 4, 6]); // 2 before 4 (tie)
        assert_eq!(keep(KeepRule::Oldest, &[], None), vec![1, 2, 4, 6]);
    }

    #[test]
    fn absent_members_are_skipped() {
        // Deleting the reference: the keeper is chosen among the rest.
        assert_eq!(keep(KeepRule::HighestResolution, &[1], None), vec![3, 4, 6]);
        // Group 2 with one present member returns nothing.
        assert_eq!(keep(KeepRule::HighestResolution, &[6], None), vec![2, 3, 4]);
        assert!(keep(KeepRule::Oldest, &[1, 2, 3, 6], None).is_empty());
    }

    #[test]
    fn prefer_folder_boundaries() {
        assert!(path_in_folder("C:\\a\\x.jpg", "C:\\a"));
        assert!(path_in_folder("c:\\A\\x.jpg", "C:\\a\\"));
        assert!(path_in_folder("C:\\a\\deep\\x.jpg", "c:/a"));
        assert!(!path_in_folder("C:\\ab\\x.jpg", "C:\\a"));
        assert!(!path_in_folder("C:\\a", "C:\\a"));
        assert!(path_in_folder("C:\\x.jpg", "C:\\"));
        assert!(!path_in_folder("C:\\x.jpg", ""));
        // C:\ab holds file 2; C:\a holds 1 and 4 -> best by member order is 1.
        assert_eq!(
            keep(KeepRule::PreferFolder, &[], Some("C:\\ab")),
            vec![1, 3, 4, 6]
        );
        assert_eq!(
            keep(KeepRule::PreferFolder, &[], Some("c:\\b")),
            vec![1, 2, 4, 6]
        );
        assert_eq!(
            keep(KeepRule::PreferFolder, &[1], Some("C:\\a")),
            vec![2, 3, 6]
        );
        // Nothing in the folder, or no folder: member order.
        assert_eq!(
            keep(KeepRule::PreferFolder, &[], Some("E:\\none")),
            vec![2, 3, 4, 6]
        );
        assert_eq!(keep(KeepRule::PreferFolder, &[], None), vec![2, 3, 4, 6]);
    }

    #[test]
    fn present_view_drops_deleted_and_small_groups() {
        let d: HashSet<u32> = [3, 6].into_iter().collect();
        let v = present_view(&result(), &d);
        assert_eq!(v.groups.len(), 1);
        let ids: Vec<u32> = v.groups[0].members.iter().map(|m| m.file_id).collect();
        assert_eq!(ids, vec![1, 2, 4]);
        assert_eq!(v.groups[0].reclaimable, 1800);
        assert_eq!(v.groups[0].min_match, 92.0);
        let fids: Vec<u32> = v.files.iter().map(|f| f.id).collect();
        assert_eq!(fids, vec![1, 2, 4]);
        assert_eq!(v.summary.groups, 1);
        assert_eq!(v.summary.duplicates, 2);
        assert_eq!(v.summary.reclaimable, 1800);
        // Reference deleted: the next member is promoted.
        let d: HashSet<u32> = [1].into_iter().collect();
        let v = present_view(&result(), &d);
        let g = v.groups.iter().find(|g| g.id == 1).unwrap();
        assert_eq!(g.members[0].file_id, 2);
        assert!(g.members[0].reference && g.members[0].match_pct == 100.0);
        assert_eq!(g.members.iter().filter(|m| m.reference).count(), 1);
        assert_eq!(g.reclaimable, 1000);
        // These hand-built entries carry no search data: old values kept.
        assert_eq!(v.stale_matches, 2);
        // Nothing deleted: unchanged.
        assert_eq!(present_view(&result(), &HashSet::new()), result());
    }

    use crate::group::{FileRecord, GroupProgress, finalize, group_files};
    use crate::index::Tuning;
    use crate::index::tests::{Rng, near_copy, random_unit};
    use crate::model::Fingerprint;
    use crate::similarity::Hashes;
    use std::sync::atomic::AtomicBool;

    fn record(path: &str, size: u64, h: &Hashes, content: u8, w: u32) -> FileRecord {
        FileRecord {
            path: path.into(),
            size,
            mtime_ns: 0,
            fp: Fingerprint {
                content_hash: [content; 32],
                decodable: true,
                width: w,
                height: w,
                format: "JPEG".into(),
                dhash: h.variants[0].0,
                phash: h.variants[0].1,
                colour: h.colour,
                variants: h.variants,
            },
        }
    }

    /// Groups the records for real (95 %, transforms on) and returns the
    /// result with one group of all of them.
    fn grouped(files: &[FileRecord]) -> ScanResult {
        let params = Params::new(95, true);
        let (drafts, _) = group_files(
            files,
            &params,
            &Tuning::default(),
            &AtomicBool::new(false),
            &GroupProgress::default(),
        )
        .unwrap();
        let (entries, groups) = finalize(files, &drafts);
        assert_eq!(groups.len(), 1, "setup: one group");
        assert_eq!(groups[0].members.len(), files.len(), "setup: all grouped");
        ScanResult {
            scan_id: 1,
            folders: vec![],
            min_match: 95,
            match_transforms: true,
            files: entries,
            groups,
            summary: Summary::default(),
            errors: vec![],
            error_count: 0,
            undo_depth: 0,
            query_image: None,
            query_file_id: None,
            stale_matches: 0,
        }
    }

    fn id_of(r: &ScanResult, path: &str) -> u32 {
        r.files.iter().find(|f| f.path == path).unwrap().id
    }

    fn hashes_of(r: &ScanResult, id: u32) -> Hashes {
        let f = r.files.iter().find(|f| f.id == id).unwrap();
        f.search.as_ref().unwrap().hashes.unwrap()
    }

    #[test]
    fn deleted_reference_rebases_on_the_exact_copy() {
        let mut rng = Rng(42);
        let base = random_unit(&mut rng);
        let rot = near_copy(&mut rng, &base, 1, Transform::Rot90);
        let files = vec![
            record("a\\ref.jpg", 1000, &base, 1, 400),
            record("b\\copy.jpg", 1000, &base, 1, 400),
            record("c\\rot.jpg", 3000, &rot, 2, 300),
        ];
        let r = grouped(&files);
        let (rf, ex, ro) = (
            id_of(&r, "a\\ref.jpg"),
            id_of(&r, "b\\copy.jpg"),
            id_of(&r, "c\\rot.jpg"),
        );
        assert_eq!(r.groups[0].members[0].file_id, rf);
        let v = present_view(&r, &[rf].into_iter().collect());
        assert_eq!(v.stale_matches, 0);
        let g = &v.groups[0];
        let ids: Vec<u32> = g.members.iter().map(|m| m.file_id).collect();
        assert_eq!(ids, vec![ex, ro]);
        let (m0, m1) = (&g.members[0], &g.members[1]);
        assert!(m0.reference && m0.exact && m0.match_pct == 100.0);
        assert_eq!(m0.transform, Transform::None);
        let d = compare(
            &hashes_of(&r, ex),
            &hashes_of(&r, ro),
            &Params::new(95, true),
        )
        .unwrap();
        assert!(!m1.reference && !m1.exact);
        assert_eq!(m1.match_pct, d.match_pct());
        assert_eq!(m1.transform, d.transform);
        assert_eq!(m1.transform, Transform::Rot90);
        assert_eq!(g.min_match, d.match_pct());
        assert!(!g.all_exact);
        assert_eq!(g.reclaimable, 3000);
        assert_eq!(v.summary.reclaimable, 3000);

        // The IPC JSON has exactly the documented keys: no search data.
        let json = serde_json::to_value(&v).unwrap();
        let keys = |o: &serde_json::Value| -> Vec<String> {
            let mut k: Vec<String> = o.as_object().unwrap().keys().cloned().collect();
            k.sort();
            k
        };
        assert_eq!(
            keys(&json),
            [
                "errorCount",
                "errors",
                "files",
                "folders",
                "groups",
                "matchTransforms",
                "minMatch",
                "queryFileId",
                "queryImage",
                "scanId",
                "summary",
                "undoDepth"
            ]
        );
        assert_eq!(
            keys(&json["files"][0]),
            [
                "decodable",
                "folder",
                "format",
                "height",
                "id",
                "modified",
                "name",
                "path",
                "size",
                "width"
            ]
        );
    }

    #[test]
    fn deleted_reference_rebases_on_the_best_ranked_member() {
        let mut rng = Rng(7);
        let base = random_unit(&mut rng);
        let near = near_copy(&mut rng, &base, 1, Transform::None);
        let rot = near_copy(&mut rng, &base, 1, Transform::Rot180);
        let files = vec![
            record("ref.jpg", 1000, &base, 1, 400),
            record("small.jpg", 500, &near, 2, 100),
            record("big_rot.jpg", 800, &rot, 3, 300),
        ];
        let r = grouped(&files);
        let (rf, sm, br) = (
            id_of(&r, "ref.jpg"),
            id_of(&r, "small.jpg"),
            id_of(&r, "big_rot.jpg"),
        );
        let v = present_view(&r, &[rf].into_iter().collect());
        let g = &v.groups[0];
        // big_rot outranks small (300 px vs 100 px), whatever the list order.
        assert_eq!(g.members[0].file_id, br);
        assert!(g.members[0].reference && g.members[0].exact);
        let m = &g.members[1];
        assert_eq!(m.file_id, sm);
        let d = compare(
            &hashes_of(&r, br),
            &hashes_of(&r, sm),
            &Params::new(95, true),
        )
        .unwrap();
        assert_eq!(
            (m.match_pct, m.exact, m.transform),
            (d.match_pct(), false, d.transform)
        );
        assert_ne!(m.transform, Transform::None, "relative to the rotated copy");
        assert_eq!(g.reclaimable, 500);
        assert_eq!(v.stale_matches, 0);
    }

    /// A find-by-image result: the search image (small, low resolution, so
    /// every rule would pick another keeper) and three matches.
    fn query_result() -> ScanResult {
        let mut rng = Rng(3);
        let base = random_unit(&mut rng);
        let q = record("Q\\search.jpg", 10, &base, 1, 50);
        let files = vec![
            record(
                "a\\big.jpg",
                9000,
                &near_copy(&mut rng, &base, 1, Transform::None),
                2,
                900,
            ),
            record("b\\copy.jpg", 10, &base, 1, 50),
            record(
                "c\\mid.jpg",
                500,
                &near_copy(&mut rng, &base, 1, Transform::None),
                3,
                300,
            ),
        ];
        let m = crate::query::match_query(&q, &files, &Params::new(95, false));
        assert_eq!(m.groups.len(), 1, "setup: one group");
        assert_eq!(m.groups[0].members.len(), 4, "setup: all matched");
        let mut groups = m.groups;
        sort_groups(&mut groups);
        ScanResult {
            scan_id: 1,
            folders: vec![],
            min_match: 95,
            match_transforms: false,
            files: m.files,
            groups,
            summary: Summary {
                groups: 1,
                duplicates: 3,
                reclaimable: 9510,
                ..Summary::default()
            },
            errors: vec![],
            error_count: 0,
            undo_depth: 0,
            query_image: Some("Q\\search.jpg".into()),
            query_file_id: m.query_file_id,
            stale_matches: 0,
        }
    }

    #[test]
    fn auto_select_of_a_query_result_takes_every_match_never_the_query() {
        let r = query_result();
        let q = r.query_file_id.unwrap();
        let mut all: Vec<u32> = r.groups[0].members[1..].iter().map(|m| m.file_id).collect();
        all.sort();
        for rule in [
            KeepRule::HighestResolution,
            KeepRule::LowestResolution,
            KeepRule::LargestFile,
            KeepRule::SmallestFile,
            KeepRule::Newest,
            KeepRule::Oldest,
            KeepRule::PreferFolder,
        ] {
            for folder in [None, Some("Q"), Some("a")] {
                let mut got = auto_select(&r, &HashSet::new(), rule, folder);
                got.sort();
                assert_eq!(got, all, "{rule:?} {folder:?}");
                assert!(!got.contains(&q));
            }
        }
        // Deleted matches are left out; with all of them gone, nothing.
        let big = id_of(&r, "a\\big.jpg");
        let d: HashSet<u32> = [big].into_iter().collect();
        let got = auto_select(&r, &d, KeepRule::HighestResolution, None);
        assert_eq!(got.len(), 2);
        assert!(!got.contains(&big) && !got.contains(&q));
        let d: HashSet<u32> = all.iter().copied().collect();
        assert!(auto_select(&r, &d, KeepRule::Oldest, None).is_empty());
    }

    #[test]
    fn present_view_of_a_query_result() {
        let r = query_result();
        let q = r.query_file_id.unwrap();
        // Nothing deleted: unchanged, query fields kept.
        assert_eq!(present_view(&r, &HashSet::new()), r);
        // A match deleted: the search image stays the reference.
        let big = id_of(&r, "a\\big.jpg");
        let v = present_view(&r, &[big].into_iter().collect());
        assert_eq!(v.query_file_id, Some(q));
        assert_eq!(v.query_image, r.query_image);
        let g = &v.groups[0];
        assert_eq!(g.members[0].file_id, q);
        assert!(g.members[0].reference);
        assert_eq!(g.members.len(), 3);
        assert_eq!(g.reclaimable, 510);
        assert_eq!(v.summary.duplicates, 2);
        assert_eq!(v.summary.reclaimable, 510);
        assert_eq!(v.stale_matches, 0);
        // Every match deleted: the group is left out, and the query id too.
        let d: HashSet<u32> = r.groups[0].members[1..].iter().map(|m| m.file_id).collect();
        let v = present_view(&r, &d);
        assert!(v.groups.is_empty() && v.files.is_empty());
        assert_eq!(v.query_file_id, None);
        assert_eq!(v.query_image, r.query_image);
        assert_eq!(v.summary.groups, 0);
        assert_eq!(v.summary.duplicates, 0);
        assert_eq!(v.summary.reclaimable, 0);
        let json = serde_json::to_value(&v).unwrap();
        assert_eq!(json["queryFileId"], serde_json::Value::Null);
        assert_eq!(json["queryImage"], "Q\\search.jpg");
    }
}
