mod common;

use std::sync::Arc;

use common::*;
use dupimg::{BASE_N, Base, dhash, fingerprint_file, grey_base_of_file, phash};
use image::{DynamicImage, ImageFormat, imageops};

#[test]
fn determinism_across_runs_and_threads() {
    let dir = tempdir();
    let img = photo(1200, 900, 3);
    let jpg = dir.path().join("a.jpg");
    std::fs::write(&jpg, jpeg_bytes(&img, 90)).unwrap();
    let png = save(dir.path(), "a.png", &img, ImageFormat::Png);
    for p in [jpg, png] {
        let first = fingerprint_file(&p).unwrap();
        assert!(first.decodable);
        assert_eq!(first, fingerprint_file(&p).unwrap());
        let p = Arc::new(p);
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let p = Arc::clone(&p);
                std::thread::spawn(move || fingerprint_file(&p).unwrap())
            })
            .collect();
        for h in handles {
            assert_eq!(h.join().unwrap(), first);
        }
    }
}

#[test]
fn fields_are_consistent() {
    let dir = tempdir();
    let p = save(dir.path(), "a.png", &photo(640, 480, 1), ImageFormat::Png);
    let fp = fingerprint_file(&p).unwrap();
    assert_eq!((fp.width, fp.height), (640, 480));
    assert_eq!(fp.format, "PNG");
    assert_eq!((fp.dhash, fp.phash), fp.variants[0]);
    let bytes = std::fs::read(&p).unwrap();
    assert_eq!(fp.content_hash, *blake3::hash(&bytes).as_bytes());
    assert_eq!(dupimg::ALGO_VERSION, 3);
    // The detail grid is the Lanczos3 16x16 of the base.
    let base = grey_base_of_file(&p).unwrap();
    assert_eq!(fp.detail, dupimg::detail_grid(&base));
}

#[test]
fn exif_orientation_6_matches_a_physically_rotated_copy() {
    let dir = tempdir();
    let img = photo(640, 480, 5);
    let plain = jpeg_bytes(&img, 95);
    let tagged = dir.path().join("tagged.jpg");
    std::fs::write(&tagged, with_exif_orientation(&plain, 6)).unwrap();
    let raw = dir.path().join("raw.jpg");
    std::fs::write(&raw, &plain).unwrap();
    let rotated = dir.path().join("rotated.jpg");
    std::fs::write(&rotated, jpeg_bytes(&imageops::rotate90(&img), 95)).unwrap();

    let t = fingerprint_file(&tagged).unwrap();
    let r = fingerprint_file(&rotated).unwrap();
    let n = fingerprint_file(&raw).unwrap();
    assert_eq!((n.width, n.height), (640, 480));
    assert_eq!((t.width, t.height), (480, 640), "swapped by orientation");
    assert_eq!((r.width, r.height), (480, 640));
    let (dd, pd) = (ham(t.dhash, r.dhash), ham(t.phash, r.phash));
    println!("orientation 6 vs rotated: dhash {dd} bits, phash {pd} bits");
    assert!(dd <= 2 && pd <= 2, "dhash {dd}, phash {pd}");
    // And the unrotated file is clearly not the same picture.
    assert!(ham(n.dhash, r.dhash) > 6 || ham(n.phash, r.phash) > 6);
}

/// The DESIGN 3 table, written out independently of the crate.
fn physical(base: &Base, k: usize) -> Base {
    let n = BASE_N;
    let mut out = [0u8; BASE_N * BASE_N];
    for y in 0..n {
        for x in 0..n {
            let (sx, sy) = match k {
                0 => (x, y),
                1 => (y, n - 1 - x),
                2 => (n - 1 - x, n - 1 - y),
                3 => (n - 1 - y, x),
                4 => (n - 1 - x, y),
                5 => (x, n - 1 - y),
                6 => (y, x),
                7 => (n - 1 - y, n - 1 - x),
                _ => unreachable!(),
            };
            out[y * n + x] = base[sy * n + sx];
        }
    }
    out
}

#[test]
fn variants_are_the_hashes_of_the_mapped_base() {
    let dir = tempdir();
    let p = save(dir.path(), "a.png", &photo(500, 400, 7), ImageFormat::Png);
    let fp = fingerprint_file(&p).unwrap();
    let base = grey_base_of_file(&p).unwrap();
    let mut seen = std::collections::HashSet::new();
    for (k, &v) in fp.variants.iter().enumerate() {
        let t = physical(&base, k);
        assert_eq!(v, (dhash(&t), phash(&t)), "k={k}");
        seen.insert(v);
    }
    assert_eq!(seen.len(), 8, "an asymmetric image has 8 distinct variants");
}

#[test]
fn variant_1_is_a_clockwise_rotation() {
    // A square image rotated clockwise on disk ≈ variant 1 of the original.
    let dir = tempdir();
    let img = photo(512, 512, 9);
    let a = fingerprint_file(&save(dir.path(), "a.png", &img, ImageFormat::Png)).unwrap();
    let cw = imageops::rotate90(&img);
    let b = fingerprint_file(&save(dir.path(), "b.png", &cw, ImageFormat::Png)).unwrap();
    let flip = imageops::flip_horizontal(&img);
    let c = fingerprint_file(&save(dir.path(), "c.png", &flip, ImageFormat::Png)).unwrap();
    for (got, k) in [(&b, 1), (&c, 4)] {
        let (dd, pd) = (
            ham(got.dhash, a.variants[k].0),
            ham(got.phash, a.variants[k].1),
        );
        println!("T{k} on disk vs variant: dhash {dd}, phash {pd}");
        assert!(dd <= 2 && pd <= 2, "k={k}: {dd} {pd}");
    }
}

#[test]
fn robustness_no_panics_and_right_decodable() {
    let dir = tempdir();
    let d = dir.path();
    // Empty file.
    let empty = d.join("empty.jpg");
    std::fs::write(&empty, b"").unwrap();
    let fp = fingerprint_file(&empty).unwrap();
    assert!(!fp.decodable);
    assert_eq!(fp.format, "JPG");
    assert_eq!(fp.content_hash, *blake3::hash(b"").as_bytes());
    assert_eq!((fp.width, fp.height), (0, 0));

    // Random bytes named .jpg.
    let mut x = 0x1234_5678u32;
    let noise: Vec<u8> = (0..50_000)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect();
    let rnd = d.join("random.jpg");
    std::fs::write(&rnd, &noise).unwrap();
    assert!(!fingerprint_file(&rnd).unwrap().decodable);

    // Random bytes after a JPEG SOI marker.
    let mut fake = vec![0xFF, 0xD8, 0xFF];
    fake.extend_from_slice(&noise);
    let fakep = d.join("fake.jpg");
    std::fs::write(&fakep, &fake).unwrap();
    assert!(!fingerprint_file(&fakep).unwrap().decodable);

    // Truncated JPEG (60 % of a baseline file): decoders return the partial
    // image (the rest grey), so it stays decodable.
    let full = jpeg_bytes(&photo(800, 600, 2), 90);
    let trunc = d.join("trunc.jpg");
    std::fs::write(&trunc, &full[..full.len() * 6 / 10]).unwrap();
    let t = fingerprint_file(&trunc).unwrap();
    println!("truncated JPEG decodable = {}", t.decodable);
    assert!(t.decodable);
    assert_eq!((t.width, t.height), (800, 600));

    // A JPEG cut inside its header: undecodable.
    let hdr = d.join("header.jpg");
    std::fs::write(&hdr, &full[..40]).unwrap();
    assert!(!fingerprint_file(&hdr).unwrap().decodable);

    // PNG with a bad IDAT CRC.
    let png_path = save(d, "ok.png", &photo(300, 200, 4), ImageFormat::Png);
    let mut png = std::fs::read(&png_path).unwrap();
    let idat = png.windows(4).position(|w| w == b"IDAT").unwrap();
    let len = u32::from_be_bytes(png[idat - 4..idat].try_into().unwrap()) as usize;
    let crc_at = idat + 4 + len;
    png[crc_at] ^= 0xFF;
    let bad = d.join("badcrc.png");
    std::fs::write(&bad, &png).unwrap();
    let b = fingerprint_file(&bad).unwrap();
    println!(
        "bad-CRC PNG decodable = {}, format {}",
        b.decodable, b.format
    );
    // The native decoder rejects the CRC; WIC (Windows) is lenient and
    // decodes it, which is right: the pixel data is intact.
    assert_eq!(b.decodable, cfg!(windows));

    // A missing file is the only Err.
    assert!(fingerprint_file(&d.join("missing.png")).is_err());
}

#[test]
fn formats_decode_and_copies_stay_within_90_percent() {
    let dir = tempdir();
    let d = dir.path();
    let img = photo(600, 450, 11);
    let reference = fingerprint_file(&save(d, "ref.png", &img, ImageFormat::Png)).unwrap();
    let mut cases = vec![];

    let jpg = d.join("q90.jpg");
    std::fs::write(&jpg, jpeg_bytes(&img, 90)).unwrap();
    cases.push((jpg, "JPEG", (600, 450)));
    let jpg60 = d.join("q60.jpg");
    std::fs::write(&jpg60, jpeg_bytes(&img, 60)).unwrap();
    cases.push((jpg60, "JPEG", (600, 450)));

    let rgba = with_alpha(&img, |x, _| if x < 20 { 128 } else { 255 });
    let ap = d.join("alpha.png");
    rgba.save_with_format(&ap, ImageFormat::Png).unwrap();
    cases.push((ap, "PNG", (600, 450)));

    for (name, fmt, label) in [
        ("a.gif", ImageFormat::Gif, "GIF"),
        ("a.bmp", ImageFormat::Bmp, "BMP"),
        ("a.tif", ImageFormat::Tiff, "TIFF"),
        ("a.webp", ImageFormat::WebP, "WEBP"),
        ("a.tga", ImageFormat::Tga, "TGA"),
    ] {
        cases.push((save(d, name, &img, fmt), label, (600, 450)));
    }
    let half = DynamicImage::ImageRgb8(img.clone())
        .resize_exact(300, 225, imageops::FilterType::Lanczos3)
        .to_rgb8();
    cases.push((
        save(d, "half.png", &half, ImageFormat::Png),
        "PNG",
        (300, 225),
    ));
    let quarter_jpg = d.join("quarter.jpg");
    let quarter = DynamicImage::ImageRgb8(img.clone())
        .resize_exact(150, 112, imageops::FilterType::Triangle)
        .to_rgb8();
    std::fs::write(&quarter_jpg, jpeg_bytes(&quarter, 80)).unwrap();
    cases.push((quarter_jpg, "JPEG", (150, 112)));

    for (p, label, dims) in cases {
        let fp = fingerprint_file(&p).unwrap();
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        assert!(fp.decodable, "{name}");
        assert_eq!(fp.format, label, "{name}");
        assert_eq!((fp.width, fp.height), dims, "{name}");
        let (dd, pd) = (
            ham(fp.dhash, reference.dhash),
            ham(fp.phash, reference.phash),
        );
        let cd = dupimg::colour_dist(&fp.colour, &reference.colour);
        println!("{name:12} dhash {dd:2} phash {pd:2} colour {cd:.4}");
        assert!(dd <= 6 && pd <= 6, "{name}: dhash {dd}, phash {pd}");
    }
}

#[test]
fn colour_dist_formula() {
    let a = [0u8; 48];
    let mut b = [0u8; 48];
    assert_eq!(dupimg::colour_dist(&a, &b), 0.0);
    b = [255; 48];
    assert_eq!(dupimg::colour_dist(&a, &b), 1.0);
    // One cell differs by 51 in G only: 51 / 255 / 16.
    let mut c = [0u8; 48];
    c[4] = 51;
    assert!((dupimg::colour_dist(&a, &c) - 0.0125).abs() < 1e-6);
}
