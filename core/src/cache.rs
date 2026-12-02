//! Fingerprint cache (DESIGN section 9): SQLite in WAL mode. Every failure
//! degrades to "no cache"; a corrupt database file is renamed to
//! `*.corrupt` and recreated.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::Duration;

use rusqlite::{Connection, ErrorCode, OptionalExtension, params_from_iter};

use crate::discover::now_secs;
use crate::model::{CacheInfo, DETAIL_N, Fingerprint};

/// Rows unused for this long are pruned.
pub const PRUNE_AGE_SECS: i64 = 180 * 24 * 3600;
/// Row cap after pruning.
pub const MAX_ROWS: u64 = 1_000_000;
/// Rows per write transaction.
pub const WRITE_BATCH: usize = 1_000;
/// Keys per lookup query.
const LOOKUP_CHUNK: usize = 500;

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS fingerprints (
    key TEXT PRIMARY KEY NOT NULL,
    size INTEGER NOT NULL,
    mtime_ns INTEGER NOT NULL,
    algo_version INTEGER NOT NULL,
    width INTEGER NOT NULL,
    height INTEGER NOT NULL,
    format TEXT NOT NULL,
    decodable INTEGER NOT NULL,
    content_hash BLOB NOT NULL,
    dhash INTEGER NOT NULL,
    phash INTEGER NOT NULL,
    colour BLOB NOT NULL,
    variants BLOB NOT NULL,
    used_at INTEGER NOT NULL,
    detail BLOB NOT NULL DEFAULT x''
);
CREATE INDEX IF NOT EXISTS fingerprints_used_at ON fingerprints(used_at);";

/// The cache key of a path: the display path lower-cased. `None` for a path
/// that is not valid Unicode (never cached).
pub fn cache_key(path: &Path) -> Option<String> {
    path.to_str().map(str::to_lowercase)
}

/// One lookup request.
#[derive(Clone, Debug)]
pub struct LookupKey<'a> {
    /// The file path.
    pub path: &'a Path,
    /// Bytes.
    pub size: u64,
    /// Modification time, ns since the Unix epoch.
    pub mtime_ns: i64,
}

/// A row to store.
#[derive(Clone, Debug)]
pub struct StoreRow {
    /// The cache key (see [`cache_key`]).
    pub key: String,
    /// Bytes.
    pub size: u64,
    /// Modification time, ns since the Unix epoch.
    pub mtime_ns: i64,
    /// The fingerprint.
    pub fp: Fingerprint,
}

/// The fingerprint cache. All methods are infallible: any error behaves as
/// an empty cache.
pub struct Cache {
    path: PathBuf,
    algo_version: u32,
    conn: Mutex<Option<Connection>>,
}

fn is_corrupt(e: &rusqlite::Error) -> bool {
    matches!(e, rusqlite::Error::SqliteFailure(f, _)
        if f.code == ErrorCode::NotADatabase || f.code == ErrorCode::DatabaseCorrupt)
}

fn side_file(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

fn connect(path: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open(path)?;
    conn.busy_timeout(Duration::from_secs(5))?;
    // journal_mode returns a row; query it so the call fails loudly on a
    // file that is not a database.
    let _mode: String = conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
    conn.execute_batch("PRAGMA synchronous=NORMAL;")?;
    conn.execute_batch(SCHEMA)?;
    add_detail_column(&conn)?;
    let _n: i64 = conn.query_row("SELECT count(*) FROM fingerprints LIMIT 1", [], |r| {
        r.get(0)
    })?;
    Ok(conn)
}

/// A database of ALGO_VERSION 2 has no detail column: add it, empty, so
/// its rows read as misses (their detail blob is not 256 bytes, and their
/// algo version differs anyway).
fn add_detail_column(conn: &Connection) -> rusqlite::Result<()> {
    let has: i64 = conn.query_row(
        "SELECT count(*) FROM pragma_table_info('fingerprints') WHERE name = 'detail'",
        [],
        |r| r.get(0),
    )?;
    if has == 0 {
        conn.execute_batch(
            "ALTER TABLE fingerprints ADD COLUMN detail BLOB NOT NULL DEFAULT x'';",
        )?;
    }
    Ok(())
}

fn open_or_recover(path: &Path) -> Option<Connection> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).ok()?;
    }
    match connect(path) {
        Ok(c) => Some(c),
        Err(e) if is_corrupt(&e) => {
            let bad = side_file(path, ".corrupt");
            let _ = std::fs::remove_file(&bad);
            std::fs::rename(path, &bad).ok()?;
            let _ = std::fs::remove_file(side_file(path, "-wal"));
            let _ = std::fs::remove_file(side_file(path, "-shm"));
            connect(path).ok()
        }
        Err(_) => None,
    }
}

fn row_to_fp(row: &rusqlite::Row<'_>) -> rusqlite::Result<Option<Fingerprint>> {
    let width: i64 = row.get(3)?;
    let height: i64 = row.get(4)?;
    let format: String = row.get(5)?;
    let decodable: i64 = row.get(6)?;
    let content: Vec<u8> = row.get(7)?;
    let dhash: i64 = row.get(8)?;
    let phash: i64 = row.get(9)?;
    let colour: Vec<u8> = row.get(10)?;
    let variants: Vec<u8> = row.get(11)?;
    let detail: Vec<u8> = row.get(13)?;
    let (Ok(content_hash), Ok(colour), Ok(detail)) = (
        <[u8; 32]>::try_from(content.as_slice()),
        <[u8; 48]>::try_from(colour.as_slice()),
        <[u8; DETAIL_N * DETAIL_N]>::try_from(detail.as_slice()),
    ) else {
        return Ok(None);
    };
    if variants.len() != 128 {
        return Ok(None);
    }
    let (Ok(width), Ok(height)) = (u32::try_from(width), u32::try_from(height)) else {
        return Ok(None);
    };
    let mut v = [(0u64, 0u64); 8];
    for (k, slot) in v.iter_mut().enumerate() {
        let mut d = [0u8; 8];
        let mut p = [0u8; 8];
        d.copy_from_slice(&variants[k * 16..k * 16 + 8]);
        p.copy_from_slice(&variants[k * 16 + 8..k * 16 + 16]);
        *slot = (u64::from_le_bytes(d), u64::from_le_bytes(p));
    }
    Ok(Some(Fingerprint {
        content_hash,
        decodable: decodable != 0,
        width,
        height,
        format,
        dhash: dhash as u64,
        phash: phash as u64,
        colour,
        variants: v,
        detail,
    }))
}

fn variants_blob(fp: &Fingerprint) -> Vec<u8> {
    let mut out = Vec::with_capacity(128);
    for (d, p) in fp.variants {
        out.extend_from_slice(&d.to_le_bytes());
        out.extend_from_slice(&p.to_le_bytes());
    }
    out
}

fn write_rows(
    conn: &mut Connection,
    rows: &[StoreRow],
    algo_version: u32,
    now: i64,
) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    {
        let mut st = tx.prepare_cached(
            "INSERT OR REPLACE INTO fingerprints (key, size, mtime_ns, algo_version, width, height,
             format, decodable, content_hash, dhash, phash, colour, variants, used_at, detail)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
        )?;
        for r in rows {
            st.execute(rusqlite::params![
                r.key,
                r.size as i64,
                r.mtime_ns,
                i64::from(algo_version),
                i64::from(r.fp.width),
                i64::from(r.fp.height),
                r.fp.format,
                i64::from(r.fp.decodable),
                r.fp.content_hash.as_slice(),
                r.fp.dhash as i64,
                r.fp.phash as i64,
                r.fp.colour.as_slice(),
                variants_blob(&r.fp),
                now,
                r.fp.detail.as_slice(),
            ])?;
        }
    }
    tx.commit()
}

impl Cache {
    /// Opens (or creates) the cache. Never fails: an unusable location gives
    /// a cache that is always empty. `algo_version` is the fingerprint
    /// algorithm version; rows of another version are misses.
    pub fn open(path: &Path, algo_version: u32) -> Cache {
        Cache {
            path: path.to_path_buf(),
            algo_version,
            conn: Mutex::new(open_or_recover(path)),
        }
    }

    /// False when the cache could not be opened (it then does nothing).
    pub fn is_available(&self) -> bool {
        self.conn.lock().map(|c| c.is_some()).unwrap_or(false)
    }

    /// The database path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Looks the files up. A hit needs equal size, mtime and algo version.
    /// Hits get their `used_at` refreshed. The result has one entry per key.
    pub fn lookup(&self, keys: &[LookupKey<'_>]) -> Vec<Option<Fingerprint>> {
        self.lookup_at(keys, now_secs())
    }

    fn lookup_at(&self, keys: &[LookupKey<'_>], now: i64) -> Vec<Option<Fingerprint>> {
        let mut out: Vec<Option<Fingerprint>> = vec![None; keys.len()];
        let Ok(mut guard) = self.conn.lock() else {
            return out;
        };
        let Some(conn) = guard.as_mut() else {
            return out;
        };
        let _ = (|| -> rusqlite::Result<()> {
            let mut hit_keys: Vec<String> = Vec::new();
            let indexed: Vec<(usize, String)> = keys
                .iter()
                .enumerate()
                .filter_map(|(i, k)| cache_key(k.path).map(|s| (i, s)))
                .collect();
            for chunk in indexed.chunks(LOOKUP_CHUNK) {
                let marks = vec!["?"; chunk.len()].join(",");
                let sql = format!(
                    "SELECT key, size, mtime_ns, width, height, format, decodable, content_hash,
                     dhash, phash, colour, variants, algo_version, detail FROM fingerprints WHERE key IN ({marks})"
                );
                let mut st = conn.prepare(&sql)?;
                let mut rows = st.query(params_from_iter(chunk.iter().map(|c| c.1.as_str())))?;
                let mut found: std::collections::HashMap<
                    String,
                    (i64, i64, i64, Option<Fingerprint>),
                > = std::collections::HashMap::new();
                while let Some(row) = rows.next()? {
                    // A malformed row is a miss, never an error for the batch.
                    let (Ok(key), Ok(size), Ok(mtime), Ok(algo)) = (
                        row.get::<_, String>(0),
                        row.get::<_, i64>(1),
                        row.get::<_, i64>(2),
                        row.get::<_, i64>(12),
                    ) else {
                        continue;
                    };
                    let fp = row_to_fp(row).ok().flatten();
                    found.insert(key, (size, mtime, algo, fp));
                }
                for (i, key) in chunk {
                    let k = &keys[*i];
                    if let Some((size, mtime, algo, Some(fp))) = found.get(key)
                        && *size == k.size as i64
                        && *mtime == k.mtime_ns
                        && *algo == i64::from(self.algo_version)
                    {
                        out[*i] = Some(fp.clone());
                        hit_keys.push(key.clone());
                    }
                }
            }
            if !hit_keys.is_empty() {
                let tx = conn.transaction()?;
                {
                    let mut st =
                        tx.prepare_cached("UPDATE fingerprints SET used_at = ?1 WHERE key = ?2")?;
                    for k in &hit_keys {
                        st.execute(rusqlite::params![now, k])?;
                    }
                }
                tx.commit()?;
            }
            Ok(())
        })();
        out
    }

    /// Stores rows in one batch on the calling thread (tests and small
    /// writes; a scan uses [`Cache::writer`]).
    pub fn store(&self, rows: &[StoreRow]) {
        let Ok(mut guard) = self.conn.lock() else {
            return;
        };
        if let Some(conn) = guard.as_mut() {
            for chunk in rows.chunks(WRITE_BATCH) {
                let _ = write_rows(conn, chunk, self.algo_version, now_secs());
            }
        }
    }

    /// Starts a writer thread with its own connection. Rows sent to it are
    /// written in transactions of up to [`WRITE_BATCH`] rows; everything
    /// sent is committed by the time [`CacheWriter::finish`] returns.
    pub fn writer(&self) -> CacheWriter {
        if !self.is_available() {
            return CacheWriter {
                tx: None,
                handle: None,
            };
        }
        let (tx, rx) = mpsc::channel::<StoreRow>();
        let path = self.path.clone();
        let algo = self.algo_version;
        let handle = std::thread::Builder::new()
            .name("dupcore-cache-writer".into())
            .spawn(move || writer_loop(&path, algo, rx))
            .ok();
        match handle {
            Some(h) => CacheWriter {
                tx: Some(tx),
                handle: Some(h),
            },
            None => CacheWriter {
                tx: None,
                handle: None,
            },
        }
    }

    /// Deletes rows unused for 180 days, then the least recently used rows
    /// beyond 1,000,000.
    pub fn prune(&self) {
        self.prune_with(now_secs(), PRUNE_AGE_SECS, MAX_ROWS);
    }

    /// [`Cache::prune`] with injectable limits.
    pub fn prune_with(&self, now: i64, max_age_secs: i64, max_rows: u64) {
        let Ok(guard) = self.conn.lock() else {
            return;
        };
        let Some(conn) = guard.as_ref() else {
            return;
        };
        let _ = conn.execute(
            "DELETE FROM fingerprints WHERE used_at < ?1",
            [now.saturating_sub(max_age_secs)],
        );
        let count: i64 = conn
            .query_row("SELECT count(*) FROM fingerprints", [], |r| r.get(0))
            .unwrap_or(0);
        let excess = count - i64::try_from(max_rows).unwrap_or(i64::MAX);
        if excess > 0 {
            let _ = conn.execute(
                "DELETE FROM fingerprints WHERE key IN
                 (SELECT key FROM fingerprints ORDER BY used_at ASC, key ASC LIMIT ?1)",
                [excess],
            );
        }
    }

    /// Deletes every row, then runs VACUUM outside any transaction.
    pub fn clear(&self) {
        let Ok(guard) = self.conn.lock() else {
            return;
        };
        if let Some(conn) = guard.as_ref() {
            if conn.execute("DELETE FROM fingerprints", []).is_ok() {
                let _ = conn.execute_batch("VACUUM;");
            }
            let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        }
    }

    /// Number of rows (0 when unavailable).
    pub fn count(&self) -> u64 {
        let Ok(guard) = self.conn.lock() else {
            return 0;
        };
        guard
            .as_ref()
            .and_then(|c| {
                c.query_row("SELECT count(*) FROM fingerprints", [], |r| {
                    r.get::<_, i64>(0)
                })
                .optional()
                .ok()
                .flatten()
            })
            .map_or(0, |n| n.max(0) as u64)
    }

    /// Rows, bytes on disk (database plus WAL) and path.
    pub fn info(&self) -> CacheInfo {
        let size = |p: &Path| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        CacheInfo {
            entries: self.count(),
            bytes: size(&self.path) + size(&side_file(&self.path, "-wal")),
            path: self.path.to_string_lossy().into_owned(),
        }
    }

    #[cfg(test)]
    fn exec(&self, sql: &str) {
        let g = self.conn.lock().unwrap();
        g.as_ref().unwrap().execute_batch(sql).unwrap();
    }

    #[cfg(test)]
    fn used_at(&self, key: &str) -> i64 {
        let g = self.conn.lock().unwrap();
        g.as_ref()
            .unwrap()
            .query_row(
                "SELECT used_at FROM fingerprints WHERE key = ?1",
                [key],
                |r| r.get(0),
            )
            .unwrap()
    }
}

fn writer_loop(path: &Path, algo: u32, rx: Receiver<StoreRow>) {
    let mut conn = connect(path).ok();
    let mut batch: Vec<StoreRow> = Vec::with_capacity(WRITE_BATCH);
    // Block for the first row, then gather more for a short while.
    while let Ok(first) = rx.recv() {
        batch.push(first);
        let mut closed = false;
        while batch.len() < WRITE_BATCH {
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(r) => batch.push(r),
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => {
                    closed = true;
                    break;
                }
            }
        }
        if let Some(c) = conn.as_mut() {
            // Silent degradation: a failed batch is dropped.
            let _ = write_rows(c, &batch, algo, now_secs());
        }
        batch.clear();
        if closed {
            break;
        }
    }
}

/// The handle of the cache writer thread.
pub struct CacheWriter {
    tx: Option<Sender<StoreRow>>,
    handle: Option<JoinHandle<()>>,
}

impl CacheWriter {
    /// Queues a row (a no-op when the cache is unavailable).
    pub fn store(&self, row: StoreRow) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(row);
        }
    }

    /// Commits everything queued and stops the thread.
    pub fn finish(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.tx = None;
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for CacheWriter {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fp(seed: u8) -> Fingerprint {
        let mut v = [(0u64, 0u64); 8];
        for (k, s) in v.iter_mut().enumerate() {
            *s = (u64::from(seed) << 8 | k as u64, u64::MAX - k as u64);
        }
        Fingerprint {
            content_hash: [seed; 32],
            decodable: true,
            width: 4000,
            height: 3000,
            format: "JPEG".into(),
            dhash: v[0].0,
            phash: v[0].1,
            colour: [seed.wrapping_add(1); 48],
            variants: v,
            detail: std::array::from_fn(|i| seed.wrapping_add(i as u8)),
        }
    }

    fn row(path: &str, size: u64, mtime: i64, seed: u8) -> StoreRow {
        StoreRow {
            key: cache_key(Path::new(path)).unwrap(),
            size,
            mtime_ns: mtime,
            fp: fp(seed),
        }
    }

    fn look(c: &Cache, path: &str, size: u64, mtime: i64) -> Option<Fingerprint> {
        c.lookup(&[LookupKey {
            path: Path::new(path),
            size,
            mtime_ns: mtime,
        }])
        .pop()
        .flatten()
    }

    #[test]
    fn round_trip_and_misses() {
        let d = tempfile::tempdir().unwrap();
        let c = Cache::open(&d.path().join("db").join("fp.sqlite3"), 1);
        assert!(c.is_available());
        assert_eq!(c.count(), 0);
        c.store(&[
            row("C:\\P\\A.jpg", 10, 99, 1),
            row("C:\\P\\b.jpg", 20, -5, 2),
        ]);
        assert_eq!(c.count(), 2);
        // Key is case-insensitive.
        assert_eq!(look(&c, "c:\\p\\a.JPG", 10, 99), Some(fp(1)));
        assert_eq!(look(&c, "C:\\P\\b.jpg", 20, -5), Some(fp(2)));
        assert_eq!(look(&c, "C:\\P\\A.jpg", 11, 99), None, "size changed");
        assert_eq!(look(&c, "C:\\P\\A.jpg", 10, 98), None, "mtime changed");
        assert_eq!(look(&c, "C:\\P\\none.jpg", 10, 99), None);
        let c2 = Cache::open(c.path(), 2);
        assert_eq!(
            look(&c2, "C:\\P\\A.jpg", 10, 99),
            None,
            "algo version changed"
        );
        // Undecodable fingerprints round-trip too.
        let mut u = row("C:\\P\\u.heic", 5, 5, 0);
        u.fp = Fingerprint::undecodable([9; 32], "HEIC");
        c.store(&[u.clone()]);
        assert_eq!(look(&c, "C:\\P\\u.heic", 5, 5), Some(u.fp));
        // Many keys at once (more than one lookup chunk).
        let rows: Vec<StoreRow> = (0..1_200)
            .map(|i| row(&format!("C:\\m\\{i}.jpg"), i, 1, (i % 200) as u8))
            .collect();
        c.store(&rows);
        let paths: Vec<PathBuf> = (0..1_200)
            .map(|i| PathBuf::from(format!("C:\\m\\{i}.jpg")))
            .collect();
        let keys: Vec<LookupKey> = paths
            .iter()
            .enumerate()
            .map(|(i, p)| LookupKey {
                path: p,
                size: i as u64,
                mtime_ns: 1,
            })
            .collect();
        let got = c.lookup(&keys);
        assert!(
            got.iter()
                .enumerate()
                .all(|(i, f)| f.as_ref() == Some(&fp((i % 200) as u8)))
        );
    }

    #[test]
    fn writer_thread_commits_everything() {
        let d = tempfile::tempdir().unwrap();
        let c = Cache::open(&d.path().join("fp.sqlite3"), 1);
        let w = c.writer();
        for i in 0..2_500u64 {
            w.store(row(&format!("C:\\w\\{i}.jpg"), i, 0, 3));
        }
        w.finish();
        assert_eq!(c.count(), 2_500);
        // Dropping a writer also commits.
        {
            let w = c.writer();
            w.store(row("C:\\w\\extra.jpg", 1, 0, 3));
        }
        assert_eq!(c.count(), 2_501);
    }

    #[test]
    fn used_at_refresh_and_prune() {
        let d = tempfile::tempdir().unwrap();
        let c = Cache::open(&d.path().join("fp.sqlite3"), 1);
        c.store(&[
            row("C:\\a.jpg", 1, 1, 1),
            row("C:\\b.jpg", 1, 1, 2),
            row("C:\\c.jpg", 1, 1, 3),
        ]);
        c.exec("UPDATE fingerprints SET used_at = 100");
        // A hit refreshes used_at; a miss does not.
        let now = 1_000_000;
        let _ = c.lookup_at(
            &[
                LookupKey {
                    path: Path::new("C:\\a.jpg"),
                    size: 1,
                    mtime_ns: 1,
                },
                LookupKey {
                    path: Path::new("C:\\b.jpg"),
                    size: 2,
                    mtime_ns: 1,
                },
            ],
            now,
        );
        assert_eq!(c.used_at("c:\\a.jpg"), now);
        assert_eq!(c.used_at("c:\\b.jpg"), 100);
        // Prune by age: b and c are older than 500 s at `now`.
        c.prune_with(now, 500, MAX_ROWS);
        assert_eq!(c.count(), 1);
        // Prune by row cap keeps the most recently used.
        c.store(&[row("C:\\d.jpg", 1, 1, 4), row("C:\\e.jpg", 1, 1, 5)]);
        c.exec("UPDATE fingerprints SET used_at = 10 WHERE key = 'c:\\d.jpg'");
        c.exec("UPDATE fingerprints SET used_at = 20 WHERE key = 'c:\\e.jpg'");
        c.exec("UPDATE fingerprints SET used_at = 30 WHERE key = 'c:\\a.jpg'");
        c.prune_with(40, 1_000, 2);
        assert_eq!(c.count(), 2);
        assert!(look(&c, "C:\\d.jpg", 1, 1).is_none());
        assert!(look(&c, "C:\\e.jpg", 1, 1).is_some());
    }

    #[test]
    fn clear_and_vacuum() {
        let d = tempfile::tempdir().unwrap();
        let c = Cache::open(&d.path().join("fp.sqlite3"), 1);
        let rows: Vec<StoreRow> = (0..3_000)
            .map(|i| row(&format!("C:\\x\\{i}.jpg"), i, 0, 1))
            .collect();
        c.store(&rows);
        c.exec("PRAGMA wal_checkpoint(TRUNCATE)");
        let before = c.info().bytes;
        c.clear();
        assert_eq!(c.count(), 0);
        assert!(c.info().bytes < before, "VACUUM shrank the file");
        assert_eq!(c.info().entries, 0);
    }

    #[test]
    fn corrupt_file_is_renamed_and_recreated() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("fp.sqlite3");
        std::fs::write(&p, vec![0x5Au8; 8192]).unwrap();
        let c = Cache::open(&p, 1);
        assert!(c.is_available());
        assert_eq!(c.count(), 0);
        let bad = d.path().join("fp.sqlite3.corrupt");
        assert_eq!(std::fs::read(&bad).unwrap(), vec![0x5Au8; 8192]);
        c.store(&[row("C:\\a.jpg", 1, 1, 1)]);
        assert_eq!(c.count(), 1);
    }

    #[test]
    fn unwritable_location_degrades_to_no_op() {
        let d = tempfile::tempdir().unwrap();
        let blocker = d.path().join("not-a-dir");
        std::fs::write(&blocker, "x").unwrap();
        let c = Cache::open(&blocker.join("nested").join("fp.sqlite3"), 1);
        assert!(!c.is_available());
        assert_eq!(look(&c, "C:\\a.jpg", 1, 1), None);
        c.store(&[row("C:\\a.jpg", 1, 1, 1)]);
        let w = c.writer();
        w.store(row("C:\\a.jpg", 1, 1, 1));
        w.finish();
        c.prune();
        c.clear();
        assert_eq!(c.count(), 0);
        assert_eq!(c.info().entries, 0);
    }

    #[test]
    fn bad_rows_are_misses_not_panics() {
        let d = tempfile::tempdir().unwrap();
        let c = Cache::open(&d.path().join("fp.sqlite3"), 1);
        c.store(&[row("C:\\a.jpg", 1, 1, 1)]);
        c.exec("UPDATE fingerprints SET colour = x'00', width = -5");
        assert_eq!(look(&c, "C:\\a.jpg", 1, 1), None);
        c.exec("UPDATE fingerprints SET format = 5, decodable = 'x'");
        assert_eq!(look(&c, "C:\\a.jpg", 1, 1), None);
        c.store(&[row("C:\\b.jpg", 1, 1, 2)]);
        c.exec("UPDATE fingerprints SET detail = x'0102' WHERE key = 'c:\\b.jpg'");
        assert_eq!(look(&c, "C:\\b.jpg", 1, 1), None, "short detail blob");
    }

    #[test]
    fn version_2_database_gets_the_detail_column() {
        // A database written before the detail grid (ALGO_VERSION 2) has no
        // `detail` column: it is added, its rows miss, new rows round-trip.
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("fp.sqlite3");
        {
            let conn = Connection::open(&p).unwrap();
            conn.execute_batch(
                "CREATE TABLE fingerprints (
                    key TEXT PRIMARY KEY NOT NULL, size INTEGER NOT NULL,
                    mtime_ns INTEGER NOT NULL, algo_version INTEGER NOT NULL,
                    width INTEGER NOT NULL, height INTEGER NOT NULL,
                    format TEXT NOT NULL, decodable INTEGER NOT NULL,
                    content_hash BLOB NOT NULL, dhash INTEGER NOT NULL,
                    phash INTEGER NOT NULL, colour BLOB NOT NULL,
                    variants BLOB NOT NULL, used_at INTEGER NOT NULL);
                 INSERT INTO fingerprints VALUES ('c:\\old.jpg', 1, 1, 3, 10, 10,
                    'JPEG', 1, zeroblob(32), 0, 0, zeroblob(48), zeroblob(128), 0);",
            )
            .unwrap();
        }
        let c = Cache::open(&p, 3);
        assert!(c.is_available());
        assert_eq!(c.count(), 1);
        assert_eq!(
            look(&c, "C:\\old.jpg", 1, 1),
            None,
            "no detail grid: a miss"
        );
        c.store(&[row("C:\\new.jpg", 1, 1, 7)]);
        assert_eq!(look(&c, "C:\\new.jpg", 1, 1), Some(fp(7)));
        drop(c);
        // Opening again does not add the column twice.
        let c = Cache::open(&p, 3);
        assert!(c.is_available());
        assert_eq!(look(&c, "C:\\new.jpg", 1, 1), Some(fp(7)));
    }
}
