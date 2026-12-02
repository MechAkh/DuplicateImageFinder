//! The detail check (DESIGN 4) on generated images, through the real
//! fingerprinter: dupimg makes the detail grid, dupcore measures it. These
//! tests live in dupapp because dupimg does not depend on dupcore.

mod common;

use std::path::{Path, PathBuf};

use common::picture;
use dupapp::fingerprint::ImageFingerprinter;
use dupcore::similarity::{Hashes, Params, compare, compare_hashes, detail_measure, detail_pct};
use dupcore::{Fingerprint, Fingerprinter, Transform};
use image::codecs::jpeg::JpegEncoder;
use image::{ImageFormat, Rgb, RgbImage, imageops};

const W: u32 = 640;
const H: u32 = 480;

fn fp(p: &Path) -> Fingerprint {
    ImageFingerprinter.fingerprint(p).unwrap()
}

fn save_jpeg(img: &RgbImage, path: &Path, quality: u8) -> PathBuf {
    let mut f = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    JpegEncoder::new_with_quality(&mut f, quality)
        .encode_image(img)
        .unwrap();
    path.to_path_buf()
}

/// A copy with an opaque white square of `side`×`side` pixels at (x, y).
fn with_block(img: &RgbImage, x: u32, y: u32, side: u32) -> RgbImage {
    let mut out = img.clone();
    for yy in y..y + side {
        for xx in x..x + side {
            out.put_pixel(xx, yy, Rgb([250, 250, 250]));
        }
    }
    out
}

/// The detail percent of the plain grids (no transform).
fn raw_detail(a: &Fingerprint, b: &Fingerprint) -> f64 {
    detail_pct(detail_measure(&a.detail, &b.detail))
}

fn pass(a: &Fingerprint, b: &Fingerprint, min_match: u32, transforms: bool) -> Option<f64> {
    compare(
        &Hashes::of(a),
        &a.detail,
        &Hashes::of(b),
        &b.detail,
        &Params::new(min_match, transforms),
    )
    .map(|d| d.detail_pct())
}

/// A block the hashes barely see (picture 13, 40×40 px, 0.5 % of the area:
/// hash match 98.4 %) is stopped by the detail check alone at 95.
#[test]
fn the_detail_check_alone_stops_a_block_the_hashes_miss() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let img = picture(13, W, H);
    img.save_with_format(d.join("p1.png"), ImageFormat::Png)
        .unwrap();
    with_block(&img, 400, 90, 40)
        .save_with_format(d.join("p2.png"), ImageFormat::Png)
        .unwrap();
    let (x, y) = (fp(&d.join("p1.png")), fp(&d.join("p2.png")));
    let h = compare_hashes(&Hashes::of(&x), &Hashes::of(&y), &Params::new(95, false))
        .expect("the hashes pass at 95");
    let pct = raw_detail(&x, &y);
    println!("hash {:.1}, detail {pct:.1}", h.hash_pct());
    assert!(h.hash_pct() >= 95.0);
    assert!(pct < 95.0, "detail {pct}");
    assert!(pass(&x, &y, 95, false).is_none());
    let at90 = compare(
        &Hashes::of(&x),
        &x.detail,
        &Hashes::of(&y),
        &y.detail,
        &Params::new(90, false),
    )
    .expect("grouped at 90");
    assert_eq!(at90.match_pct(), at90.detail_pct());
    assert!(at90.match_pct() < at90.hash_pct());
}

#[test]
fn reencode_and_half_scale_read_100() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let img = picture(11, W, H);
    let orig = fp(&save_jpeg(&img, &d.join("orig.jpg"), 95));
    let decoded = image::open(d.join("orig.jpg")).unwrap().to_rgb8();
    let re = fp(&save_jpeg(&decoded, &d.join("re.jpg"), 70));
    let half_p = d.join("half.png");
    imageops::resize(&img, W / 2, H / 2, imageops::FilterType::Triangle)
        .save_with_format(&half_p, ImageFormat::Png)
        .unwrap();
    let half = fp(&half_p);
    for (name, other) in [("re-encode", &re), ("half", &half)] {
        let m = detail_measure(&orig.detail, &other.detail);
        println!("{name}: detail measure {m:.2}");
        assert_eq!(raw_detail(&orig, other), 100.0, "{name}: measure {m:.2}");
        assert_eq!(pass(&orig, other, 90, false), Some(100.0), "{name}");
    }
}

#[test]
fn an_opaque_block_reads_below_100_and_is_not_grouped_at_100() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let img = picture(12, W, H);
    let orig = fp(&save_jpeg(&img, &d.join("orig.jpg"), 95));
    // 1.0 % and 2.0 % of the area, off centre.
    for side in [55u32, 78] {
        let area = f64::from(side * side) / f64::from(W * H) * 100.0;
        let blocked = with_block(&img, 400, 90, side);
        let b = fp(&save_jpeg(&blocked, &d.join(format!("b{side}.jpg")), 95));
        let pct = raw_detail(&orig, &b);
        let hashed = pass(&orig, &b, 70, false);
        println!("block {side}px ({area:.2} %): detail {pct:.1}, pass at 70: {hashed:?}");
        assert!(pct < 100.0, "block {side}: detail {pct}");
        assert!(
            pass(&orig, &b, 100, false).is_none(),
            "block {side} grouped at 100"
        );
        assert!(pass(&orig, &b, 100, true).is_none());
    }
}

#[test]
fn a_rotated_copy_with_the_block_reads_the_same_with_transforms_on() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let img = picture(13, W, H);
    let orig = fp(&save_jpeg(&img, &d.join("orig.jpg"), 95));
    let blocked = with_block(&img, 400, 90, 70);
    let plain = fp(&save_jpeg(&blocked, &d.join("plain.jpg"), 95));
    let rot = fp(&save_jpeg(
        &imageops::rotate90(&blocked),
        &d.join("rot.jpg"),
        95,
    ));
    let a = compare(
        &Hashes::of(&orig),
        &orig.detail,
        &Hashes::of(&plain),
        &plain.detail,
        &Params::new(80, true),
    )
    .expect("the blocked copy passes at 80");
    let r = compare(
        &Hashes::of(&orig),
        &orig.detail,
        &Hashes::of(&rot),
        &rot.detail,
        &Params::new(80, true),
    )
    .expect("the rotated blocked copy passes at 80");
    println!(
        "plain: detail {:.1} ({:?}), rotated: detail {:.1} ({:?})",
        a.detail_pct(),
        a.transform,
        r.detail_pct(),
        r.transform
    );
    assert_eq!(a.transform, Transform::None);
    assert_eq!(r.transform, Transform::from_index(1));
    assert!(r.detail_pct() < 100.0);
    assert!(
        (r.detail_pct() - a.detail_pct()).abs() <= 1.0,
        "plain {} vs rotated {}",
        a.detail_pct(),
        r.detail_pct()
    );
    // Not grouped at 100 either way.
    assert!(pass(&orig, &rot, 100, true).is_none());
}
