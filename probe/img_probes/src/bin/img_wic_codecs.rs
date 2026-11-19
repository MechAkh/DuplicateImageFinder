//! Lists the WIC decoders installed on this PC (DESIGN 11), so the report
//! can say what the WIC fallback covers here.

fn main() {
    #[cfg(windows)]
    {
        let list = dupimg::installed_decoders();
        println!("{} WIC decoders:", list.len());
        for c in &list {
            println!("  {:45} {}", c.name, c.extensions);
        }
        let all = list
            .iter()
            .map(|c| c.extensions.to_lowercase())
            .collect::<Vec<_>>()
            .join(",");
        for ext in [
            "heic", "heif", "avif", "jxl", "jxr", "dng", "cr2", "cr3", "nef", "arw", "orf", "rw2",
            "raf", "webp",
        ] {
            let has = all.split(',').any(|e| e.trim() == format!(".{ext}"));
            println!("  .{ext:5} {}", if has { "yes" } else { "no" });
        }
        let enc = dupimg::installed_encoders();
        println!("{} WIC encoders:", enc.len());
        for c in &enc {
            println!("  {:45} {}", c.name, c.extensions);
        }
    }
}
