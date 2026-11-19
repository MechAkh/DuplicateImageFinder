//! Probe: dupshell recycle/restore against the real Recycle Bin.
//!
//! Works only on files it creates in a fresh `%TEMP%` subfolder, and leaves
//! nothing behind: every recycled probe item is restored and the folder is
//! removed at the end. Any item that cannot be restored is printed by id.
//!
//! Run: `cargo run -p dupshell --example shell_recycle`
//! (set `DUPSHELL_TRACE=1` to see each IFileOperation round).

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use dupshell::{RecycleOutcome, RecycledItem, RestoreOutcome, recycle, recycle_bin_ids, restore};

struct Probe {
    base: PathBuf,
    /// Every item this probe put in the bin and has not restored yet.
    outstanding: Vec<RecycledItem>,
    failures: usize,
}

impl Probe {
    fn check(&mut self, ok: bool, what: &str) {
        println!("  [{}] {what}", if ok { "PASS" } else { "FAIL" });
        if !ok {
            self.failures += 1;
        }
    }

    fn file(&self, name: &str, body: &str) -> PathBuf {
        let p = self.base.join(name);
        fs::write(&p, body).expect("write probe file");
        p
    }

    fn recycle(&mut self, paths: &[PathBuf]) -> Vec<RecycleOutcome> {
        let out = recycle(paths);
        for o in &out {
            if let RecycleOutcome::Recycled(it) = o {
                self.outstanding.push(it.clone());
            }
        }
        out
    }

    fn restore(&mut self, items: &[RecycledItem]) -> Vec<RestoreOutcome> {
        let out = restore(items);
        for (it, o) in items.iter().zip(&out) {
            if *o == RestoreOutcome::Restored {
                self.outstanding.retain(|x| x.recycled_id != it.recycled_id);
            }
        }
        out
    }
}

fn bin_set() -> HashSet<String> {
    recycle_bin_ids()
        .expect("list bin")
        .into_iter()
        .map(|s| s.to_lowercase())
        .collect()
}

fn in_bin(bin: &HashSet<String>, it: &RecycledItem) -> bool {
    bin.contains(&it.recycled_id.to_lowercase())
}

fn items(out: &[RecycleOutcome]) -> Vec<RecycledItem> {
    out.iter()
        .filter_map(|o| match o {
            RecycleOutcome::Recycled(it) => Some(it.clone()),
            _ => None,
        })
        .collect()
}

fn unc_of(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    let (drive, rest) = s.split_at(2);
    PathBuf::from(format!(r"\\localhost\{}${}", &drive[..1], rest))
}

/// The Recycle Bin size limit of the volume of `dir` in MB (MaxCapacity under
/// HKCU\...\BitBucket\Volume\{GUID}), read only.
fn bin_max_mb(dir: &Path) -> Option<u32> {
    use windows::Win32::Storage::FileSystem::GetVolumeNameForVolumeMountPointW;
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::HSTRING;
    let root = format!("{}\\", dir.to_string_lossy().get(..2)?);
    let mut buf = [0u16; 64];
    // SAFETY: the buffer is large enough for `\\?\Volume{GUID}\`.
    unsafe { GetVolumeNameForVolumeMountPointW(&HSTRING::from(root), &mut buf) }.ok()?;
    let vol = String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0)?]);
    let guid = vol
        .trim_end_matches('\\')
        .rsplit("Volume")
        .next()?
        .to_owned();
    let key =
        format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume\{guid}");
    let mut value = 0u32;
    let mut size = 4u32;
    // SAFETY: `value` is a DWORD and `size` says so.
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            &HSTRING::from("MaxCapacity"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    r.is_ok().then_some(value)
}

/// Create a sparse file of `len` bytes; return its allocated size.
fn sparse_file(path: &Path, len: u64) -> std::io::Result<u64> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::GetCompressedFileSizeW;
    use windows::Win32::System::IO::DeviceIoControl;
    use windows::Win32::System::Ioctl::FSCTL_SET_SPARSE;
    use windows::core::HSTRING;
    let f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    let mut ret = 0u32;
    // SAFETY: a valid handle of an open file; no buffers.
    unsafe {
        DeviceIoControl(
            HANDLE(f.as_raw_handle()),
            FSCTL_SET_SPARSE,
            None,
            0,
            None,
            0,
            Some(&mut ret),
            None,
        )
    }
    .map_err(std::io::Error::other)?;
    f.set_len(len)?;
    drop(f);
    let mut high = 0u32;
    // SAFETY: `path` lives across the call.
    let low = unsafe { GetCompressedFileSizeW(&HSTRING::from(path.as_os_str()), Some(&mut high)) };
    if low == u32::MAX {
        let e = std::io::Error::last_os_error();
        if e.raw_os_error() != Some(0) {
            return Err(e);
        }
    }
    Ok((u64::from(high) << 32) | u64::from(low))
}

fn too_big(p: &mut Probe) {
    let max_mb = bin_max_mb(&p.base);
    let len = match max_mb {
        Some(mb) => (u64::from(mb) + 1024) * 1024 * 1024,
        None => 2u64 << 40,
    };
    println!("  bin MaxCapacity: {max_mb:?} MB; sparse length {len} bytes");
    let big = p.base.join("too big.bin");
    match sparse_file(&big, len) {
        Ok(alloc) => {
            println!("  allocated size: {alloc} bytes");
            if alloc > 1 << 20 {
                p.check(false, "sparse file uses no real space");
                let _ = fs::remove_file(&big);
                return;
            }
        }
        Err(e) => {
            p.check(false, &format!("create sparse file: {e}"));
            let _ = fs::remove_file(&big);
            return;
        }
    }
    let out = p.recycle(std::slice::from_ref(&big));
    println!("  alone: {out:?}");
    let alone_ok = matches!(out[0], RecycleOutcome::Refused(_)) && big.exists();
    p.check(alone_ok, "alone: Refused, file still there");
    if !alone_ok {
        println!("  STOP: the guard let the too-big file through");
        let back = items(&out);
        let _ = p.restore(&back);
        let _ = fs::remove_file(&big);
        return;
    }
    let a = p.file("big batch a.txt", "a");
    let b = p.file("big batch b.txt", "b");
    let batch = vec![a.clone(), big.clone(), b.clone()];
    let out = p.recycle(&batch);
    for o in &out {
        println!("    {o:?}");
    }
    p.check(
        matches!(out[0], RecycleOutcome::Recycled(_))
            && matches!(out[1], RecycleOutcome::Refused(_))
            && matches!(out[2], RecycleOutcome::Recycled(_)),
        "batch: normal items Recycled, the big one Refused",
    );
    p.check(
        big.exists() && !a.exists() && !b.exists(),
        "batch: only the big file is still on disk",
    );
    let r = p.restore(&items(&out));
    p.check(
        r.iter().all(|o| *o == RestoreOutcome::Restored),
        "batch: the 2 normal files Restored",
    );
    p.check(
        fs::read_to_string(&a).ok().as_deref() == Some("a")
            && fs::read_to_string(&b).ok().as_deref() == Some("b"),
        "batch: same bytes back",
    );
    if big.exists() {
        fs::remove_file(&big).expect("remove the sparse file");
    }
    p.check(!big.exists(), "sparse file removed");
}

fn main() {
    let base = std::env::temp_dir().join(format!("dupshell_probe_{}", std::process::id()));
    fs::create_dir(&base).expect("fresh temp folder");
    let mut p = Probe {
        base: base.clone(),
        outstanding: Vec::new(),
        failures: 0,
    };
    println!("probe folder: {}", base.display());
    let bin_before = recycle_bin_ids().map(|v| v.len());
    println!("bin items before: {bin_before:?}");

    // 1. Round trip of 3 files.
    println!("1. recycle 3 files, restore them");
    let paths: Vec<PathBuf> = (0..3)
        .map(|i| p.file(&format!("rt {i}.txt"), &format!("round trip {i}")))
        .collect();
    let out = p.recycle(&paths);
    println!("  outcomes: {out:?}");
    let got = items(&out);
    p.check(got.len() == 3, "all 3 Recycled");
    p.check(paths.iter().all(|x| !x.exists()), "gone from disk");
    let bin = bin_set();
    p.check(
        got.iter().all(|it| in_bin(&bin, it)),
        "present in the bin under the recorded ids",
    );
    let r = p.restore(&got);
    println!("  restore: {r:?}");
    p.check(
        r.iter().all(|o| *o == RestoreOutcome::Restored),
        "all Restored",
    );
    p.check(
        paths.iter().enumerate().all(|(i, x)| {
            fs::read_to_string(x).ok().as_deref() == Some(&*format!("round trip {i}"))
        }),
        "same bytes back",
    );
    let bin = bin_set();
    p.check(
        got.iter().all(|it| !in_bin(&bin, it)),
        "the bin no longer lists them",
    );
    p.check(
        got.iter().all(|it| !Path::new(&it.recycled_id).exists()),
        "no $R file left",
    );
    let ghosts = got.iter().all(|it| {
        let r = Path::new(&it.recycled_id);
        let name = r
            .file_name()
            .unwrap()
            .to_string_lossy()
            .replacen("$R", "$I", 1);
        !r.with_file_name(name).exists()
    });
    p.check(ghosts, "no $I metadata file left (no ghost entry)");

    // 2. Conflict.
    println!("2. conflict");
    let c = p.file("conflict.txt", "old");
    let it = items(&p.recycle(std::slice::from_ref(&c)));
    p.check(it.len() == 1, "Recycled");
    fs::write(&c, "new").unwrap();
    let r = p.restore(&it);
    println!("  restore: {r:?}");
    p.check(r == vec![RestoreOutcome::Conflict], "Conflict");
    p.check(
        fs::read_to_string(&c).ok().as_deref() == Some("new"),
        "the new file is untouched",
    );
    p.check(in_bin(&bin_set(), &it[0]), "the bin item is untouched");
    fs::remove_file(&c).unwrap();
    let r = p.restore(&it);
    p.check(
        r == vec![RestoreOutcome::Restored],
        "after removing the new file: Restored",
    );
    p.check(
        fs::read_to_string(&c).ok().as_deref() == Some("old"),
        "old content back",
    );

    // 3. Older same-path item.
    println!("3. same path recycled twice, restore only the second");
    let s = p.file("same.txt", "first");
    let first = items(&p.recycle(std::slice::from_ref(&s)));
    fs::write(&s, "second").unwrap();
    let second = items(&p.recycle(std::slice::from_ref(&s)));
    p.check(
        first.len() == 1 && second.len() == 1 && first[0].recycled_id != second[0].recycled_id,
        "two distinct ids",
    );
    let r = p.restore(&second);
    println!("  restore second: {r:?}");
    p.check(r == vec![RestoreOutcome::Restored], "second Restored");
    p.check(
        fs::read_to_string(&s).ok().as_deref() == Some("second"),
        "second content back",
    );
    p.check(in_bin(&bin_set(), &first[0]), "first stays in the bin");
    let r = p.restore(&first);
    p.check(
        r == vec![RestoreOutcome::Conflict],
        "first now conflicts with the second",
    );
    fs::remove_file(&s).unwrap();
    let r = p.restore(&first);
    p.check(
        r == vec![RestoreOutcome::Restored],
        "cleanup: first Restored after removing the second",
    );
    let r = p.restore(&second);
    p.check(
        r == vec![RestoreOutcome::NotInBin],
        "restoring the second again: NotInBin",
    );

    // Missing file.
    let m = p.recycle(&[base.join("missing.txt")]);
    p.check(
        m == vec![RecycleOutcome::Failed("not found".into())],
        "missing file: Failed(not found)",
    );

    // 4. Refusal through a UNC path.
    println!("4. refusal through \\\\localhost\\C$");
    let local = p.file("unc.txt", "unc");
    let unc = unc_of(&local);
    if fs::metadata(&unc).is_err() {
        println!(
            "  \\\\localhost admin share not reachable: {}",
            unc.display()
        );
        p.check(false, "UNC path reachable");
    } else {
        let out = p.recycle(std::slice::from_ref(&unc));
        println!("  outcome: {out:?}");
        p.check(matches!(out[0], RecycleOutcome::Refused(_)), "Refused");
        p.check(local.exists(), "file still exists");
        // Same volume, all refused: exercises the split of an operation
        // whose refusal is not conclusive.
        let uncs: Vec<PathBuf> = (0..4)
            .map(|i| unc_of(&p.file(&format!("unc {i}.txt"), "u")))
            .collect();
        let out = p.recycle(&uncs);
        println!("  4 UNC items in one call: {out:?}");
        p.check(
            out.iter().all(|o| matches!(o, RecycleOutcome::Refused(_))),
            "all 4 Refused",
        );
        p.check(uncs.iter().all(|u| u.exists()), "all 4 still exist");
        for order in [["n", "u", "n"], ["u", "n", "n"], ["n", "n", "u"]] {
            let batch: Vec<PathBuf> = order
                .iter()
                .enumerate()
                .map(|(i, k)| {
                    let f = p.file(&format!("mix {i}.txt"), "mix");
                    if *k == "u" { unc_of(&f) } else { f }
                })
                .collect();
            println!("  mixed batch {order:?}:");
            let out = p.recycle(&batch);
            for (k, o) in order.iter().zip(&out) {
                println!("    {k}: {o:?}");
            }
            let ok = order.iter().zip(&out).all(|(k, o)| match *k {
                "u" => matches!(o, RecycleOutcome::Refused(_)),
                _ => matches!(o, RecycleOutcome::Recycled(_)),
            });
            p.check(ok, "normal items Recycled, UNC item Refused");
            p.check(
                order
                    .iter()
                    .zip(&batch)
                    .all(|(k, f)| (*k == "u") == f.exists()),
                "only the UNC file is still on disk",
            );
            let got = items(&out);
            let r = p.restore(&got);
            p.check(
                r.iter().all(|o| *o == RestoreOutcome::Restored),
                "cleanup restore",
            );
        }
    }

    // 7. A file too big for the Recycle Bin (a sparse file: no real space).
    println!("7. file too big for the Recycle Bin (sparse)");
    too_big(&mut p);

    // 5. Timing for 500 small files.
    println!("5. 500 files");
    let many: Vec<PathBuf> = (0..500)
        .map(|i| p.file(&format!("many_{i:03}.bin"), &format!("{i}")))
        .collect();
    let t = Instant::now();
    let out = p.recycle(&many);
    let t_rec = t.elapsed();
    let got = items(&out);
    p.check(
        got.len() == 500,
        &format!("500 Recycled in {:.2} s", t_rec.as_secs_f64()),
    );
    let t = Instant::now();
    let r = p.restore(&got);
    let t_res = t.elapsed();
    p.check(
        r.iter().all(|o| *o == RestoreOutcome::Restored),
        &format!("500 Restored in {:.2} s", t_res.as_secs_f64()),
    );
    p.check(many.iter().all(|x| x.exists()), "all 500 back on disk");

    // Cleanup.
    if !p.outstanding.is_empty() {
        let left = p.outstanding.clone();
        let r = p.restore(&left);
        for (it, o) in left.iter().zip(r) {
            println!("  cleanup restore {}: {o:?}", it.recycled_id);
        }
    }
    let bin = bin_set();
    for it in &p.outstanding {
        if in_bin(&bin, it) {
            println!(
                "  LEFT IN THE RECYCLE BIN: {} (from {})",
                it.recycled_id,
                it.original.display()
            );
        }
    }
    fs::remove_dir_all(&base).expect("remove probe folder");
    p.check(!base.exists(), "probe folder removed");
    let bin_after = recycle_bin_ids().map(|v| v.len());
    println!("bin items before: {bin_before:?}, after: {bin_after:?}");
    p.check(
        bin_before.is_ok() && bin_before == bin_after,
        "bin item count unchanged (nothing evicted, nothing left)",
    );
    println!("failures: {}", p.failures);
    std::process::exit(if p.failures == 0 { 0 } else { 1 });
}
