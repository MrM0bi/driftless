//! The envelope cache: where decoded analysis envelopes live (`decode::envelope` reads and writes
//! them), and keeping it small. An entry is `env-<key>.f32` plus, for stereo tracks,
//! `side-<key>.f32`; its modification time records its last use (set on every hit). A prune drops
//! entries unused for [`MAX_AGE`], then the least recently used until [`MAX_BYTES`] remain.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::Serialize;

use crate::tools::Check;

/// Entries unused for longer than this are deleted.
pub const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 3600);
/// The cache is cut back to this size, least recently used entries first.
pub const MAX_BYTES: u64 = 2_000_000_000;

/// Where cached envelopes live (`<platform cache dir>/driftless/cache`); `None` when the platform
/// has no cache dir.
pub fn dir() -> Option<PathBuf> {
    dirs::cache_dir().map(|d| d.join("driftless").join("cache"))
}

/// Files and bytes: what the cache holds, or what a prune or clear removed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Stats {
    pub files: usize,
    pub bytes: u64,
}

impl Stats {
    fn add(&mut self, bytes: u64) {
        self.files += 1;
        self.bytes += bytes;
    }
}

/// One cache entry: its files, their total size and its last use.
struct Entry {
    files: Vec<(PathBuf, u64)>,
    bytes: u64,
    used: SystemTime,
}

/// The cache's key of a file name: `env-K.f32` and `side-K.f32` share `K`; a stray
/// `env-K.tmp` / `side-K.tmp` (an interrupted write) is an entry of its own. Anything else is not
/// the cache's.
fn key(name: &str) -> Option<String> {
    let k = name.strip_prefix("env-").or_else(|| name.strip_prefix("side-"))?;
    k.strip_suffix(".f32").map(Into::into).or_else(|| name.ends_with(".tmp").then(|| name.into()))
}

fn entries(dir: &Path) -> Vec<Entry> {
    let mut map: HashMap<String, Entry> = HashMap::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let (Some(k), Ok(meta)) = (key(&name), e.metadata()) else { continue };
        if !meta.is_file() {
            continue;
        }
        let used = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let entry = map.entry(k).or_insert(Entry { files: vec![], bytes: 0, used });
        entry.files.push((e.path(), meta.len()));
        entry.bytes += meta.len();
        entry.used = entry.used.max(used);
    }
    map.into_values().collect()
}

/// Delete an entry's files; what was actually removed is added to `out`.
fn remove(e: &Entry, out: &mut Stats) {
    for (p, len) in &e.files {
        if std::fs::remove_file(p).is_ok() {
            out.add(*len);
        }
    }
}

/// What the cache in `dir` holds (a missing folder is empty).
pub fn stats(dir: &Path) -> Stats {
    let mut s = Stats::default();
    for e in entries(dir) {
        for (_, len) in &e.files {
            s.add(*len);
        }
    }
    s
}

/// Delete entries unused for [`MAX_AGE`], then the least recently used until at most
/// [`MAX_BYTES`] remain, plus envelope files older versions left in the parent folder. Files that
/// cannot be deleted are skipped. Returns what was removed.
pub fn prune(dir: &Path) -> Stats {
    prune_at(dir, SystemTime::now(), MAX_AGE, MAX_BYTES)
}

fn prune_at(dir: &Path, now: SystemTime, max_age: Duration, max_bytes: u64) -> Stats {
    let mut out = Stats::default();
    // Before 2026-12 the entries lived directly in `<cache dir>/driftless`.
    if let Some(parent) = dir.parent() {
        entries(parent).iter().for_each(|e| remove(e, &mut out));
    }
    let mut list = entries(dir);
    list.sort_by_key(|e| e.used);
    let mut total: u64 = list.iter().map(|e| e.bytes).sum();
    for e in &list {
        let old = now.duration_since(e.used).is_ok_and(|age| age > max_age);
        if !old && total <= max_bytes {
            break;
        }
        remove(e, &mut out);
        total -= e.bytes;
    }
    out
}

/// Delete every entry; returns what was removed.
pub fn clear(dir: &Path) -> Stats {
    let mut out = Stats::default();
    entries(dir).iter().for_each(|e| remove(e, &mut out));
    out
}

/// Mark a cache file as just used (its modification time). Failure only lets it age.
pub fn touch(file: &Path) {
    if let Ok(f) = std::fs::File::options().write(true).open(file) {
        let _ = f.set_modified(SystemTime::now());
    }
}

/// The installation check's line for the cache: always ok, never required.
pub fn check() -> Check {
    let limits =
        format!("unused entries kept {} days, at most {}", MAX_AGE.as_secs() / 86400, crate::report::size(MAX_BYTES));
    match dir() {
        Some(d) => {
            let s = stats(&d);
            let detail = format!("{}: {} in {} files ({limits})", d.display(), crate::report::size(s.bytes), s.files);
            Check::found("envelope cache", false, detail)
        }
        None => Check::found("envelope cache", false, "no cache folder on this system; nothing is cached"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: Duration = Duration::from_secs(86400);

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("driftless-cache-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("cache")).unwrap();
        d
    }

    fn file(path: PathBuf, len: usize, used: SystemTime) -> PathBuf {
        std::fs::write(&path, vec![0u8; len]).unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(used).unwrap();
        path
    }

    #[test]
    fn prune_drops_old_entries_and_legacy_files_only() {
        let root = folder("age");
        let dir = root.join("cache");
        let now = SystemTime::now();
        let fresh = file(dir.join("env-aa.f32"), 10, now - DAY);
        let fresh_side = file(dir.join("side-aa.f32"), 10, now - 8 * DAY);
        let old = file(dir.join("env-bb.f32"), 10, now - 8 * DAY);
        let old_side = file(dir.join("side-bb.f32"), 0, now - 8 * DAY);
        let other = file(dir.join("notes.txt"), 10, now - 30 * DAY);
        let foreign_tmp = file(root.join("app.tmp"), 10, now - 30 * DAY);
        let legacy = file(root.join("env-cc.f32"), 10, now);
        let settings = file(root.join("settings.json"), 10, now - 30 * DAY);

        let removed = prune_at(&dir, now, 7 * DAY, u64::MAX);
        assert_eq!(removed, Stats { files: 3, bytes: 20 });
        // An entry's age is its newest file: the old side file stays with its fresh mix.
        assert!(fresh.exists() && fresh_side.exists());
        assert!(!old.exists() && !old_side.exists() && !legacy.exists());
        assert!(other.exists() && settings.exists() && foreign_tmp.exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn prune_cuts_to_size_least_recently_used_first() {
        let root = folder("cap");
        let dir = root.join("cache");
        let now = SystemTime::now();
        let a = file(dir.join("env-a.f32"), 100, now - 3 * DAY);
        let a_side = file(dir.join("side-a.f32"), 100, now - 3 * DAY);
        let b = file(dir.join("env-b.f32"), 100, now - 2 * DAY);
        let c = file(dir.join("env-c.f32"), 100, now);
        assert_eq!(stats(&dir), Stats { files: 4, bytes: 400 });

        let removed = prune_at(&dir, now, 7 * DAY, 250);
        // 400 bytes over a 250 cap: the oldest entry (both its files) is enough.
        assert_eq!(removed, Stats { files: 2, bytes: 200 });
        assert!(!a.exists() && !a_side.exists() && b.exists() && c.exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn clear_and_missing_folder() {
        let root = folder("clear");
        let dir = root.join("cache");
        let now = SystemTime::now();
        file(dir.join("env-a.f32"), 5, now);
        file(dir.join("side-a.f32"), 5, now);
        file(dir.join("env-b.tmp"), 5, now);
        assert_eq!(clear(&dir), Stats { files: 3, bytes: 15 });
        assert_eq!(stats(&dir), Stats::default());
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(stats(&dir), Stats::default());
        assert_eq!(prune(&dir), Stats::default());
    }

    #[test]
    fn touch_marks_use() {
        let root = folder("touch");
        let f = file(root.join("cache").join("env-a.f32"), 5, SystemTime::now() - 10 * DAY);
        touch(&f);
        let age = SystemTime::now().duration_since(std::fs::metadata(&f).unwrap().modified().unwrap());
        assert!(age.unwrap_or_default() < DAY);
        let _ = std::fs::remove_dir_all(root);
    }
}
