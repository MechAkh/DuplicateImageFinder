//! Find by image (DESIGN section 13): every folder file is compared with one
//! search image only, never with the other files. The result has at most
//! one group, whose reference is the search image.
//!
//! The scan is linear (one pair test per file); no candidate index is built.

use std::path::Path;

use crate::discover::norm_key;
use crate::group::{FileRecord, file_entry, refresh_group};
use crate::model::{FileEntry, Group, Member, Transform};
use crate::similarity::{Hashes, Params, compare};

/// The result of [`match_query`].
#[derive(Clone, Debug, PartialEq)]
pub struct QueryMatch {
    /// The search image's entry (id 1), then the matches in member order;
    /// empty when nothing matched.
    pub files: Vec<FileEntry>,
    /// At most one group: the search image first, then the matches.
    pub groups: Vec<Group>,
    /// The search image's file id; `None` when nothing matched.
    pub query_file_id: Option<u32>,
}

struct Hit<'a> {
    rec: &'a FileRecord,
    key: String,
    match_pct: f64,
    exact: bool,
    transform: Transform,
}

/// Compares every file with the search image `query`.
///
/// - A file whose normalised path (case-insensitive, as discovery and the
///   cache key use it) equals the query's is the search image itself: it is
///   skipped.
/// - A file matches when its content hash equals the query's (exact, match
///   100, transform none), or when both are decodable and the pair test
///   [`compare`]`(query, file)` passes. The member's `transform` is the T
///   with T(query) ~ member, as for a group reference (DESIGN section 4).
/// - Matches are ordered by match descending, then normalised path.
///
/// The search image gets id 1 and the matches 2.. in member order.
pub fn match_query(query: &FileRecord, files: &[FileRecord], params: &Params) -> QueryMatch {
    let query_key = norm_key(Path::new(&query.path));
    let query_hashes = query.fp.decodable.then(|| Hashes::of(&query.fp));
    let mut hits: Vec<Hit<'_>> = Vec::new();
    for f in files {
        let key = norm_key(Path::new(&f.path));
        if key == query_key {
            continue;
        }
        let (match_pct, exact, transform) = if f.fp.content_hash == query.fp.content_hash {
            (100.0, true, Transform::None)
        } else {
            let Some(q) = query_hashes.as_ref().filter(|_| f.fp.decodable) else {
                continue;
            };
            // compare(a, b) reports T with T(a) ~ b: here T(query) ~ file.
            match compare(
                q,
                &query.fp.detail,
                &Hashes::of(&f.fp),
                &f.fp.detail,
                params,
            ) {
                Some(d) => (d.match_pct(), false, d.transform),
                None => continue,
            }
        };
        hits.push(Hit {
            rec: f,
            key,
            match_pct,
            exact,
            transform,
        });
    }
    if hits.is_empty() {
        return QueryMatch {
            files: Vec::new(),
            groups: Vec::new(),
            query_file_id: None,
        };
    }
    hits.sort_by(|a, b| {
        b.match_pct
            .total_cmp(&a.match_pct)
            .then_with(|| a.key.cmp(&b.key))
            .then_with(|| a.rec.path.cmp(&b.rec.path))
    });

    let mut entries = Vec::with_capacity(hits.len() + 1);
    let mut members = Vec::with_capacity(hits.len() + 1);
    entries.push(file_entry(1, query));
    members.push(Member {
        file_id: 1,
        reference: true,
        match_pct: 100.0,
        exact: true,
        transform: Transform::None,
    });
    for (i, h) in hits.iter().enumerate() {
        let id = i as u32 + 2;
        entries.push(file_entry(id, h.rec));
        members.push(Member {
            file_id: id,
            reference: false,
            match_pct: h.match_pct,
            exact: h.exact,
            transform: h.transform,
        });
    }
    let mut group = Group {
        id: 1,
        members,
        min_match: 100.0,
        all_exact: true,
        reclaimable: 0,
    };
    // Reclaimable = sum of sizes - reference size = total size of the matches.
    refresh_group(&mut group, |id| {
        entries
            .get(id as usize - 1)
            .filter(|e| e.id == id)
            .map_or(0, |e| e.size)
    });
    QueryMatch {
        files: entries,
        groups: vec![group],
        query_file_id: Some(1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Fingerprint;
    use crate::similarity::tests::{FLAT, apply, asymmetric, compare};

    fn fp(h: &Hashes, content: u8, w: u32) -> Fingerprint {
        Fingerprint {
            content_hash: [content; 32],
            decodable: true,
            width: w,
            height: w,
            format: "JPEG".into(),
            dhash: h.variants[0].0,
            phash: h.variants[0].1,
            colour: h.colour,
            variants: h.variants,
            detail: FLAT,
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

    fn h(d: u64, p: u64) -> Hashes {
        Hashes {
            variants: [(d, p); 8],
            colour: [100; 48],
        }
    }

    fn query() -> FileRecord {
        rec("C:\\Q\\me.jpg", 5000, fp(&h(0, 0), 1, 400))
    }

    /// (path, match, exact, transform) of the members after the reference.
    fn matches(m: &QueryMatch) -> Vec<(String, f64, bool, Transform)> {
        let g = &m.groups[0];
        g.members[1..]
            .iter()
            .map(|x| {
                let e = m.files.iter().find(|e| e.id == x.file_id).unwrap();
                (e.path.clone(), x.match_pct, x.exact, x.transform)
            })
            .collect()
    }

    fn names(m: &QueryMatch) -> Vec<String> {
        matches(m).into_iter().map(|x| x.0).collect()
    }

    #[test]
    fn exact_copy_matches_and_the_query_is_the_reference() {
        let files = vec![rec("C:\\F\\copy.jpg", 5000, fp(&h(0, 0), 1, 400))];
        let m = match_query(&query(), &files, &Params::new(90, false));
        assert_eq!(m.query_file_id, Some(1));
        assert_eq!(m.groups.len(), 1);
        let g = &m.groups[0];
        let r = &g.members[0];
        assert_eq!(r.file_id, 1);
        assert!(r.reference && r.exact && r.match_pct == 100.0);
        assert_eq!(r.transform, Transform::None);
        assert_eq!(m.files[0].path, "C:\\Q\\me.jpg");
        assert!(m.files[0].search.is_some());
        assert_eq!(
            matches(&m),
            vec![("C:\\F\\copy.jpg".into(), 100.0, true, Transform::None)]
        );
        assert!(g.all_exact);
        assert_eq!(g.min_match, 100.0);
        assert_eq!(g.reclaimable, 5000);
        assert_eq!(g.members.iter().filter(|x| x.reference).count(), 1);
    }

    #[test]
    fn near_copy_inside_the_limit_and_just_outside() {
        let p = Params::new(90, false);
        assert_eq!(p.max_dist, 6);
        let files = vec![
            rec("C:\\F\\inside.jpg", 10, fp(&h(0x3F, 0x3F), 2, 100)), // 6 bits
            rec("C:\\F\\outside.jpg", 10, fp(&h(0x7F, 0), 3, 100)),   // 7 bits
        ];
        let m = match_query(&query(), &files, &p);
        assert_eq!(
            matches(&m),
            vec![("C:\\F\\inside.jpg".into(), 90.6, false, Transform::None)]
        );
        assert_eq!(m.groups[0].min_match, 90.6);
        assert!(!m.groups[0].all_exact);
    }

    #[test]
    fn colour_gate_rejects_a_recolour() {
        let mut recoloured = h(0, 0);
        recoloured.colour = [200; 48];
        let files = vec![rec("C:\\F\\red.jpg", 10, fp(&recoloured, 2, 100))];
        let m = match_query(&query(), &files, &Params::new(70, true));
        assert_eq!(m, match_query(&query(), &[], &Params::new(70, true)));
        assert!(m.groups.is_empty() && m.files.is_empty());
    }

    #[test]
    fn undecodable_query_finds_exact_copies_only() {
        let q = rec(
            "C:\\Q\\raw.heic",
            700,
            Fingerprint::undecodable([9; 32], "HEIC"),
        );
        let files = vec![
            rec(
                "C:\\F\\raw_copy.heic",
                700,
                Fingerprint::undecodable([9; 32], "HEIC"),
            ),
            // Zero hashes, like the query's placeholder hashes: must not match.
            rec("C:\\F\\zero.jpg", 10, fp(&h(0, 0), 2, 100)),
            rec(
                "C:\\F\\other.heic",
                10,
                Fingerprint::undecodable([8; 32], "HEIC"),
            ),
        ];
        let m = match_query(&q, &files, &Params::new(70, true));
        assert_eq!(
            matches(&m),
            vec![("C:\\F\\raw_copy.heic".into(), 100.0, true, Transform::None)]
        );
        assert!(!m.files[0].decodable);
        assert_eq!(m.groups[0].reclaimable, 700);
    }

    #[test]
    fn undecodable_file_with_the_query_content_hash_is_an_exact_match() {
        let files = vec![rec(
            "C:\\F\\same_bytes.jpg",
            5000,
            Fingerprint::undecodable([1; 32], "JPEG"),
        )];
        let m = match_query(&query(), &files, &Params::new(90, false));
        assert_eq!(
            matches(&m),
            vec![("C:\\F\\same_bytes.jpg".into(), 100.0, true, Transform::None)]
        );
    }

    #[test]
    fn the_query_inside_the_folders_is_not_listed_twice() {
        let files = vec![
            // The search image itself, found by the walk with other casing.
            rec("c:\\q\\ME.JPG", 5000, fp(&h(0, 0), 1, 400)),
            rec("C:\\Q\\copy.jpg", 5000, fp(&h(0, 0), 1, 400)),
        ];
        let m = match_query(&query(), &files, &Params::new(90, false));
        assert_eq!(names(&m), vec!["C:\\Q\\copy.jpg"]);
        assert_eq!(m.files.len(), 2);
        assert_eq!(m.groups[0].members.len(), 2);
        // Only the search image itself: no match, no group.
        let m = match_query(&query(), &files[..1], &Params::new(90, false));
        assert!(m.groups.is_empty() && m.files.is_empty());
        assert_eq!(m.query_file_id, None);
    }

    #[test]
    fn transforms_off_and_on_and_the_rot90_direction() {
        let qh = asymmetric(11);
        let q = rec("C:\\Q\\me.jpg", 100, fp(&qh, 1, 400));
        // rot90.jpg is the search image rotated 90 degrees clockwise:
        // Rot90(query) = file, so it must report rot90 (not its inverse).
        let files = vec![
            rec(
                "C:\\F\\rot90.jpg",
                10,
                fp(&apply(&qh, Transform::Rot90), 2, 400),
            ),
            rec(
                "C:\\F\\rot270.jpg",
                10,
                fp(&apply(&qh, Transform::Rot270), 3, 400),
            ),
            rec(
                "C:\\F\\flip.jpg",
                10,
                fp(&apply(&qh, Transform::FlipH), 4, 400),
            ),
        ];
        let off = match_query(&q, &files, &Params::new(95, false));
        assert!(off.groups.is_empty(), "transforms off: no rotated match");
        let on = match_query(&q, &files, &Params::new(95, true));
        let got: Vec<(String, Transform)> = matches(&on).into_iter().map(|x| (x.0, x.3)).collect();
        assert_eq!(
            got,
            vec![
                ("C:\\F\\flip.jpg".into(), Transform::FlipH),
                ("C:\\F\\rot270.jpg".into(), Transform::Rot270),
                ("C:\\F\\rot90.jpg".into(), Transform::Rot90),
            ]
        );
        assert!(matches(&on).iter().all(|x| x.1 == 100.0 && !x.2));
    }

    #[test]
    fn members_ordered_by_match_then_normalised_path() {
        let p = Params::new(90, false);
        let files = vec![
            rec("C:\\F\\b_far.jpg", 1, fp(&h(0b111, 0), 2, 100)), // 95.3
            rec("C:\\F\\B.jpg", 2, fp(&h(0b1, 0b1), 3, 100)),     // 98.4
            rec("C:\\F\\a.jpg", 3, fp(&h(0b1, 0), 4, 100)),       // 98.4
            rec("C:\\F\\z_exact.jpg", 4, fp(&h(0, 0), 1, 100)),   // exact
        ];
        let m = match_query(&query(), &files, &p);
        // "a.jpg" before "B.jpg": normalised (lower case), not byte order.
        assert_eq!(
            names(&m),
            vec![
                "C:\\F\\z_exact.jpg",
                "C:\\F\\a.jpg",
                "C:\\F\\B.jpg",
                "C:\\F\\b_far.jpg"
            ]
        );
        let pct: Vec<f64> = matches(&m).iter().map(|x| x.1).collect();
        assert_eq!(pct, vec![100.0, 98.4, 98.4, 95.3]);
        // Ids: the query 1, the matches 2.. in member order; all unique.
        let ids: Vec<u32> = m.groups[0].members.iter().map(|x| x.file_id).collect();
        assert_eq!(ids, vec![1, 2, 3, 4, 5]);
        let fids: Vec<u32> = m.files.iter().map(|e| e.id).collect();
        assert_eq!(fids, vec![1, 2, 3, 4, 5]);
        assert_eq!(m.groups[0].reclaimable, 1 + 2 + 3 + 4);
        assert_eq!(m.groups[0].min_match, 95.3);
    }

    #[test]
    fn no_match_gives_an_empty_result() {
        let files = vec![rec(
            "C:\\F\\other.jpg",
            10,
            fp(&h(u64::MAX, u64::MAX), 2, 100),
        )];
        let m = match_query(&query(), &files, &Params::new(70, true));
        assert_eq!(
            m,
            QueryMatch {
                files: vec![],
                groups: vec![],
                query_file_id: None
            }
        );
    }

    #[test]
    fn two_matches_that_do_not_match_each_other_are_both_listed() {
        let p = Params::new(92, false);
        assert_eq!(p.max_dist, 5);
        let m1 = h(0b111, 0b111);
        let m2 = h(0b111_000, 0b111_000);
        assert!(compare(&m1, &m2, &p).is_none(), "setup: 6 bits apart");
        let files = vec![
            rec("C:\\F\\m1.jpg", 10, fp(&m1, 2, 100)),
            rec("C:\\F\\m2.jpg", 20, fp(&m2, 3, 100)),
        ];
        let m = match_query(&query(), &files, &p);
        assert_eq!(names(&m), vec!["C:\\F\\m1.jpg", "C:\\F\\m2.jpg"]);
        assert_eq!(m.groups[0].reclaimable, 30);
    }
}
