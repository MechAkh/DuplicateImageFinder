//! Colour-gate calibration (DESIGN 11): at 90 % (max_dist 6) the "pass"
//! cases must pass and the "fail" cases must fail.
//! Usage: img_colour <scratch folder>

use std::path::{Path, PathBuf};

use dupimg::{ImageFingerprint, colour_dist, fingerprint_file};
use image::{DynamicImage, ImageFormat, Rgb, RgbImage, imageops};
use img_probes::{ham, jpeg_bytes, photo};

fn fp(p: &Path) -> ImageFingerprint {
    fingerprint_file(p).expect("readable")
}

fn save_png(dir: &Path, name: &str, img: &RgbImage) -> PathBuf {
    let p = dir.join(name);
    img.save_with_format(&p, ImageFormat::Png).unwrap();
    p
}

fn save_jpg(dir: &Path, name: &str, img: &RgbImage, q: u8) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, jpeg_bytes(img, q)).unwrap();
    p
}

fn map(img: &RgbImage, f: impl Fn([u8; 3]) -> [u8; 3]) -> RgbImage {
    RgbImage::from_fn(img.width(), img.height(), |x, y| {
        Rgb(f(img.get_pixel(x, y).0))
    })
}

fn icon(fg: [u8; 3]) -> RgbImage {
    RgbImage::from_fn(256, 256, |x, y| {
        let (dx, dy) = (x as i32 - 100, y as i32 - 110);
        let disc = dx * dx + dy * dy < 60 * 60;
        let bar = (150..230).contains(&x) && (40..220).contains(&y);
        if disc || bar {
            Rgb(fg)
        } else {
            Rgb([255, 255, 255])
        }
    })
}

fn main() {
    let dir = PathBuf::from(std::env::args().nth(1).expect("scratch folder"));
    std::fs::create_dir_all(&dir).unwrap();
    let max_dist = 6u32;
    let tol_start = 0.04 + (100.0 - 90.0) * 0.008; // 0.12

    // (label, expected pass, a, b)
    let mut cases: Vec<(String, bool, PathBuf, PathBuf)> = Vec::new();
    for seed in [1u32, 2, 3] {
        let img = photo(1600, 1200, seed);
        let s = format!("s{seed}");
        let png = save_png(&dir, &format!("{s}_orig.png"), &img);
        let jpg90 = save_jpg(&dir, &format!("{s}_q90.jpg"), &img, 90);
        let q40 = save_jpg(&dir, &format!("{s}_q40.jpg"), &img, 40);
        cases.push((
            format!("{s} JPEG q90 -> re-encode q40"),
            true,
            jpg90.clone(),
            {
                let dec = image::open(&jpg90).unwrap().to_rgb8();
                save_jpg(&dir, &format!("{s}_q90_q40.jpg"), &dec, 40)
            },
        ));
        cases.push((format!("{s} PNG vs JPEG q40"), true, png.clone(), q40));
        for (pct, w, h) in [(25u32, 400u32, 300u32), (75, 1200, 900)] {
            let small = DynamicImage::ImageRgb8(img.clone())
                .resize_exact(w, h, imageops::FilterType::Lanczos3)
                .to_rgb8();
            let p = save_png(&dir, &format!("{s}_scale{pct}.png"), &small);
            cases.push((format!("{s} downscale to {pct} %"), true, png.clone(), p));
        }
        cases.push((
            format!("{s} PNG -> JPEG q90"),
            true,
            png.clone(),
            jpg90.clone(),
        ));
        let back = image::open(&jpg90).unwrap().to_rgb8();
        let back_png = save_png(&dir, &format!("{s}_q90_back.png"), &back);
        cases.push((format!("{s} JPEG -> PNG"), true, jpg90.clone(), back_png));
        for (label, f) in [("+3 %", 1.03f32), ("-3 %", 0.97)] {
            let b = map(&img, |p| {
                p.map(|c| (c as f32 * f).round().clamp(0.0, 255.0) as u8)
            });
            let p = save_png(&dir, &format!("{s}_bright{label}.png"), &b);
            cases.push((format!("{s} brightness {label}"), true, png.clone(), p));
        }
        let grey = map(&img, |p| {
            let y = ((299 * p[0] as u32 + 587 * p[1] as u32 + 114 * p[2] as u32) / 1000) as u8;
            [y, y, y]
        });
        let gp = save_png(&dir, &format!("{s}_grey.png"), &grey);
        cases.push((format!("{s} greyscale copy"), false, png.clone(), gp));
        let inv = map(&img, |p| p.map(|c| 255 - c));
        let ip = save_png(&dir, &format!("{s}_inverted.png"), &inv);
        cases.push((format!("{s} inverted"), false, png.clone(), ip));
    }
    let red = save_png(&dir, "icon_red.png", &icon([220, 30, 30]));
    let blue = save_png(&dir, "icon_blue.png", &icon([30, 60, 220]));
    let green = save_png(&dir, "icon_green.png", &icon([30, 170, 60]));
    let darkred = save_png(&dir, "icon_darkred.png", &icon([150, 20, 20]));
    cases.push(("icon red vs blue".into(), false, red.clone(), blue));
    cases.push(("icon red vs green".into(), false, red.clone(), green));
    cases.push(("icon red vs dark red".into(), false, red, darkred));
    let black = save_png(
        &dir,
        "flat_black.png",
        &RgbImage::from_pixel(512, 512, Rgb([0, 0, 0])),
    );
    let white = save_png(
        &dir,
        "flat_white.png",
        &RgbImage::from_pixel(512, 512, Rgb([255; 3])),
    );
    let grey = save_png(
        &dir,
        "flat_grey.png",
        &RgbImage::from_pixel(512, 512, Rgb([128; 3])),
    );
    cases.push(("flat black vs white".into(), false, black.clone(), white));
    cases.push(("flat black vs grey".into(), false, black, grey));

    println!(
        "{:34} {:>6} {:>3} {:>3} {:>7} {:>5}  {}",
        "case", "expect", "dh", "ph", "colour", "hash", "result@0.12"
    );
    let mut max_pass = 0f32;
    let mut min_fail_needing_gate = f32::MAX;
    for (label, expect, a, b) in &cases {
        let (fa, fb) = (fp(a), fp(b));
        let (dh, ph) = (ham(fa.dhash, fb.dhash), ham(fa.phash, fb.phash));
        let cd = colour_dist(&fa.colour, &fb.colour);
        let hash_ok = dh <= max_dist && ph <= max_dist;
        let passes = hash_ok && cd <= tol_start;
        let ok = passes == *expect;
        if *expect {
            max_pass = max_pass.max(cd);
        } else if hash_ok {
            min_fail_needing_gate = min_fail_needing_gate.min(cd);
        }
        println!(
            "{label:34} {:>6} {dh:3} {ph:3} {cd:7.4} {:>5}  {}",
            if *expect { "pass" } else { "fail" },
            if hash_ok { "ok" } else { "no" },
            if ok { "as expected" } else { "WRONG" }
        );
    }
    println!("largest colour_dist among pass cases: {max_pass:.4}");
    println!(
        "smallest colour_dist among fail cases the hashes let through: {min_fail_needing_gate:.4}"
    );
}
