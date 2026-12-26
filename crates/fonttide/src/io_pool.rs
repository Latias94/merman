//! Bounded file-descriptor pool and lock-free positional I/O for disk-backed font reads.
//!
//! Keeps simultaneously open font file descriptors safely below mobile soft limits (such as
//! iOS's 256-FD cap) while eliminating per-glyph `File::open` syscalls on hot fonts. All
//! filesystem `open` calls and `File` drops occur strictly outside the pool mutex.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};

use crate::control::{Checkpoint, Stage};
use crate::error::{Error, io_error, source_changed, source_error};
use crate::source::{FileStamp, open_font_file};

const READ_CHUNK_BYTES: usize = 64 * 1024;

/// An immutable opened font file verified against a specific [`FileStamp`], supporting
/// lock-free positional reads on Unix (`pread`) and Windows (`seek_read`).
pub(crate) struct PooledFile {
    path: PathBuf,
    stamp: FileStamp,
    size: u64,
    #[cfg(any(unix, windows))]
    file: File,
    #[cfg(not(any(unix, windows)))]
    file: Mutex<File>,
    #[cfg(test)]
    bytes_read: Arc<AtomicU64>,
}

impl PooledFile {
    pub(crate) fn size(&self) -> u64 {
        self.size
    }

    pub(crate) fn stamp(&self) -> FileStamp {
        self.stamp
    }

    pub(crate) fn verify_open_stamp(&self) -> bool {
        #[cfg(any(unix, windows))]
        {
            FileStamp::of_file(&self.file) == Some(self.stamp)
        }
        #[cfg(not(any(unix, windows)))]
        {
            let guard = self
                .file
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            FileStamp::of_file(&guard) == Some(self.stamp)
        }
    }

    /// Reads `dest.len()` exact bytes starting at `offset` in cooperatively cancellable 64 KiB
    /// chunks using positional I/O (`pread` on Unix, `seek_read` on Windows).
    pub(crate) fn read_exact_at(
        &self,
        offset: u64,
        dest: &mut [u8],
        control: &dyn Checkpoint,
        stage: Stage,
    ) -> Result<(), Error> {
        control.check(stage)?;
        if dest.is_empty() {
            return Ok(());
        }
        let Some(end) = offset.checked_add(dest.len() as u64) else {
            return Err(source_error(&self.path, "file read offset overflow"));
        };
        if end > self.size {
            return Err(io_error(
                &self.path,
                io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "positional read exceeds file length",
                ),
            ));
        }
        let mut cursor = offset;
        for chunk in dest.chunks_mut(READ_CHUNK_BYTES) {
            control.check(stage)?;
            let mut filled = 0usize;
            while filled < chunk.len() {
                control.check(stage)?;
                let pos = cursor
                    .checked_add(filled as u64)
                    .ok_or_else(|| source_error(&self.path, "file read offset overflow"))?;
                match self.read_at_once(pos, &mut chunk[filled..]) {
                    Ok(0) => {
                        return Err(io_error(
                            &self.path,
                            io::Error::new(
                                io::ErrorKind::UnexpectedEof,
                                "unexpected EOF during positional font read",
                            ),
                        ));
                    }
                    Ok(n) => {
                        filled += n;
                        #[cfg(test)]
                        self.bytes_read.fetch_add(n as u64, Ordering::Relaxed);
                    }
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                    Err(err) => return Err(io_error(&self.path, err)),
                }
            }
            cursor = cursor.saturating_add(chunk.len() as u64);
        }
        Ok(())
    }

    #[cfg(unix)]
    fn read_at_once(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        use std::os::unix::fs::FileExt as _;
        self.file.read_at(buf, offset)
    }

    #[cfg(windows)]
    fn read_at_once(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        use std::os::windows::fs::FileExt as _;
        self.file.seek_read(buf, offset)
    }

    #[cfg(not(any(unix, windows)))]
    fn read_at_once(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        use std::io::{Read as _, Seek as _, SeekFrom};
        let mut guard = self
            .file
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.seek(SeekFrom::Start(offset))?;
        guard.read(buf)
    }
}

type PoolKey = (PathBuf, FileStamp);

struct IdleEntry {
    file: Arc<PooledFile>,
    last_used: u64,
}

#[derive(Default)]
struct PoolState {
    /// Live weak handles deduplicating concurrent readers on the same `(path, stamp)`.
    live: HashMap<PoolKey, Weak<PooledFile>>,
    /// Warm LRU handles kept open between glyph/table reads up to `max_open_files`.
    idle: HashMap<PoolKey, IdleEntry>,
    tick: u64,
}

impl PoolState {
    fn next_tick(&mut self) -> u64 {
        self.tick = self.tick.wrapping_add(1);
        self.tick
    }

    fn prune_dead_weak(&mut self) {
        self.live.retain(|_, weak| weak.strong_count() > 0);
    }

    fn distinct_open_count(&self) -> usize {
        let mut count = self.idle.len();
        for (key, weak) in &self.live {
            if weak.strong_count() > 0 && !self.idle.contains_key(key) {
                count += 1;
            }
        }
        count
    }

    fn evict_one_unborrowed_idle(&mut self) -> Option<Arc<PooledFile>> {
        let victim_key = self
            .idle
            .iter()
            .filter(|(_, entry)| Arc::strong_count(&entry.file) == 1)
            .min_by_key(|(_, entry)| entry.last_used)
            .map(|(key, _)| key.clone())?;
        let entry = self.idle.remove(&victim_key)?;
        if Arc::strong_count(&entry.file) == 1 {
            self.live.remove(&victim_key);
        }
        Some(entry.file)
    }

    fn evict_one_idle(&mut self, retired: &mut Vec<Arc<PooledFile>>) -> bool {
        // Prefer evicting an idle handle not currently borrowed by an active reader so an OS
        // file descriptor is actually freed on drop outside the lock.
        if let Some(file) = self.evict_one_unborrowed_idle() {
            retired.push(file);
            return true;
        }
        let Some(victim_key) = self
            .idle
            .iter()
            .min_by_key(|(_, entry)| entry.last_used)
            .map(|(key, _)| key.clone())
        else {
            return false;
        };
        if let Some(entry) = self.idle.remove(&victim_key) {
            if Arc::strong_count(&entry.file) == 1 {
                self.live.remove(&victim_key);
            }
            retired.push(entry.file);
            return true;
        }
        false
    }
}

/// Thread-safe, bounded pool of open font file handles keyed by `(PathBuf, FileStamp)`.
#[derive(Default)]
pub(crate) struct OpenFilePool {
    state: Mutex<PoolState>,
    #[cfg(test)]
    open_calls: AtomicUsize,
    #[cfg(test)]
    bytes_read: Arc<AtomicU64>,
}

impl OpenFilePool {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Returns a pooled (or unpooled when `max_open_files == 0`) handle verified against
    /// `expected_stamp`. Opens new files and drops evicted handles strictly outside the mutex.
    pub(crate) fn acquire(
        &self,
        path: &Path,
        expected_stamp: FileStamp,
        max_open_files: usize,
        control: &dyn Checkpoint,
        stage: Stage,
    ) -> Result<Arc<PooledFile>, Error> {
        control.check(stage)?;
        let key = (path.to_path_buf(), expected_stamp);

        if max_open_files > 0 {
            let mut guard = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.prune_dead_weak();
            if guard.idle.contains_key(&key) {
                let tick = guard.next_tick();
                let entry = guard.idle.get_mut(&key).expect("checked above");
                entry.last_used = tick;
                return Ok(Arc::clone(&entry.file));
            }
            if let Some(existing) = guard.live.get(&key).and_then(Weak::upgrade) {
                if guard.distinct_open_count() <= max_open_files
                    && guard.idle.len() < max_open_files
                {
                    let tick = guard.next_tick();
                    guard.idle.insert(
                        key,
                        IdleEntry {
                            file: Arc::clone(&existing),
                            last_used: tick,
                        },
                    );
                }
                return Ok(existing);
            }
        }

        // Open and verify strictly OUTSIDE the pool mutex.
        control.check(stage)?;
        #[cfg(test)]
        self.open_calls.fetch_add(1, Ordering::Relaxed);
        let (file, size) =
            open_font_file(path).map_err(|_| source_changed(path, "font file unavailable"))?;
        if FileStamp::of_file(&file) != Some(expected_stamp) {
            drop(file);
            return Err(source_changed(path, "opened font changed"));
        }
        let candidate = Arc::new(PooledFile {
            path: path.to_path_buf(),
            stamp: expected_stamp,
            size,
            #[cfg(any(unix, windows))]
            file,
            #[cfg(not(any(unix, windows)))]
            file: Mutex::new(file),
            #[cfg(test)]
            bytes_read: Arc::clone(&self.bytes_read),
        });

        if max_open_files == 0 {
            return Ok(candidate);
        }

        let mut retired = Vec::new();
        let chosen = {
            let mut guard = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.prune_dead_weak();

            if guard.idle.contains_key(&key) {
                let tick = guard.next_tick();
                let entry = guard.idle.get_mut(&key).expect("checked above");
                entry.last_used = tick;
                let existing = Arc::clone(&entry.file);
                retired.push(candidate);
                existing
            } else if let Some(existing) = guard.live.get(&key).and_then(Weak::upgrade) {
                retired.push(candidate);
                existing
            } else {
                while guard.distinct_open_count() >= max_open_files
                    || guard.idle.len() >= max_open_files
                {
                    let Some(file) = guard.evict_one_unborrowed_idle() else {
                        break;
                    };
                    retired.push(file);
                }
                guard.live.insert(key.clone(), Arc::downgrade(&candidate));
                if guard.distinct_open_count() <= max_open_files
                    && guard.idle.len() < max_open_files
                {
                    let tick = guard.next_tick();
                    guard.idle.insert(
                        key,
                        IdleEntry {
                            file: Arc::clone(&candidate),
                            last_used: tick,
                        },
                    );
                }
                candidate
            }
        };
        // Drop evicted/duplicate file descriptors strictly outside the pool mutex.
        drop(retired);
        Ok(chosen)
    }

    /// Releases idle FDs in response to memory pressure (or clears all idle FDs when
    /// `aggressive` is `true`). Retired file handles are dropped strictly outside the mutex.
    pub(crate) fn trim(&self, aggressive: bool) {
        let mut retired = Vec::new();
        {
            let mut guard = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.prune_dead_weak();
            if aggressive {
                let state = &mut *guard;
                for (key, entry) in state.idle.drain() {
                    if Arc::strong_count(&entry.file) == 1 {
                        state.live.remove(&key);
                    }
                    retired.push(entry.file);
                }
            } else {
                let target = guard.idle.len() / 2;
                while guard.idle.len() > target && guard.evict_one_idle(&mut retired) {}
            }
            if guard.idle.is_empty() {
                guard.idle.shrink_to_fit();
            }
            if guard.live.is_empty() {
                guard.live.shrink_to_fit();
            }
        }
        drop(retired);
    }

    /// Evicts any pooled FD for `(path, stamp)` (for example when an in-place modification
    /// is detected), dropping the handle outside the mutex.
    pub(crate) fn evict_entry(&self, path: &Path, stamp: FileStamp) {
        let key = (path.to_path_buf(), stamp);
        let retired = {
            let mut guard = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.live.remove(&key);
            guard.idle.remove(&key).map(|entry| entry.file)
        };
        drop(retired);
    }

    /// Evicts all pooled FDs referencing `path` (or its canonicalized/normalized target),
    /// dropping handles and performing any filesystem canonicalization strictly outside the mutex.
    pub(crate) fn invalidate_path(&self, path: &Path) {
        let canonical = crate::catalog::canonicalize_or_parent(path);
        let matches_lexically = |entry_path: &Path| -> bool {
            crate::materialize::same_font_path(entry_path, path)
                || canonical
                    .as_deref()
                    .is_some_and(|canon| crate::materialize::same_font_path(entry_path, canon))
        };
        let mut retired = Vec::new();
        let mut candidate_paths = HashSet::new();
        {
            let mut guard = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.live.retain(|(entry_path, _), weak| {
                if weak.strong_count() == 0 || matches_lexically(entry_path) {
                    return false;
                }
                if canonical.is_some() {
                    candidate_paths.insert(entry_path.clone());
                }
                true
            });
            let remove_keys: Vec<PoolKey> = guard
                .idle
                .keys()
                .filter(|(entry_path, _)| matches_lexically(entry_path))
                .cloned()
                .collect();
            for key in remove_keys {
                if let Some(entry) = guard.idle.remove(&key) {
                    retired.push(entry.file);
                }
            }
            if canonical.is_some() {
                for (entry_path, _) in guard.idle.keys() {
                    candidate_paths.insert(entry_path.clone());
                }
            }
        }
        if let Some(target_canon) = canonical.as_deref()
            && !candidate_paths.is_empty()
        {
            let matched_paths: HashSet<PathBuf> = candidate_paths
                .into_iter()
                .filter(|entry_path| {
                    crate::catalog::canonicalize_or_parent(entry_path)
                        .as_deref()
                        .is_some_and(|entry_canon| {
                            crate::materialize::same_font_path(entry_canon, target_canon)
                        })
                })
                .collect();
            if !matched_paths.is_empty() {
                let mut guard = self
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                guard.live.retain(|(entry_path, _), weak| {
                    weak.strong_count() > 0 && !matched_paths.contains(entry_path)
                });
                let remove_keys: Vec<PoolKey> = guard
                    .idle
                    .keys()
                    .filter(|(entry_path, _)| matched_paths.contains(entry_path))
                    .cloned()
                    .collect();
                for key in remove_keys {
                    if let Some(entry) = guard.idle.remove(&key) {
                        retired.push(entry.file);
                    }
                }
            }
        }
        drop(retired);
    }

    /// Returns the number of distinct font file descriptors currently open in this pool
    /// (both warm idle handles and actively borrowed handles).
    pub(crate) fn open_count(&self) -> usize {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.prune_dead_weak();
        guard.distinct_open_count()
    }

    #[cfg(test)]
    pub(crate) fn open_calls(&self) -> usize {
        self.open_calls.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(crate) fn bytes_read(&self) -> u64 {
        self.bytes_read.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::NoopCheckpoint;
    use crate::test_font::TempDir;
    use std::fs;

    #[test]
    fn pool_reuses_fds_enforces_lru_cap_and_trims_cleanly() {
        let dir = TempDir::new();
        let mut files = Vec::new();
        for idx in 0..6u8 {
            let path = dir.path().join(format!("font_{idx}.ttf"));
            let payload: Vec<u8> = (0..1024).map(|b| idx.wrapping_add(b as u8)).collect();
            fs::write(&path, &payload).unwrap();
            let stamp = FileStamp::of(&path).unwrap();
            files.push((path, stamp, payload));
        }

        let pool = OpenFilePool::new();
        assert_eq!(pool.open_count(), 0);

        // Repeated acquires on the same file reuse a single FD with one OS open call.
        let (p0, s0, b0) = &files[0];
        for _ in 0..10 {
            let handle = pool
                .acquire(p0, *s0, 3, &NoopCheckpoint, Stage::Load)
                .unwrap();
            let mut slice = [0u8; 32];
            handle
                .read_exact_at(128, &mut slice, &NoopCheckpoint, Stage::Load)
                .unwrap();
            assert_eq!(&slice[..], &b0[128..160]);
        }
        assert_eq!(pool.open_calls(), 1);
        assert_eq!(pool.open_count(), 1);

        // Acquiring 6 distinct files under cap=3 never exceeds 3 open FDs.
        for (path, stamp, payload) in &files {
            let handle = pool
                .acquire(path, *stamp, 3, &NoopCheckpoint, Stage::Load)
                .unwrap();
            let mut slice = [0u8; 16];
            handle
                .read_exact_at(64, &mut slice, &NoopCheckpoint, Stage::Load)
                .unwrap();
            assert_eq!(&slice[..], &payload[64..80]);
            drop(handle);
            assert!(pool.open_count() <= 3);
        }
        assert_eq!(pool.open_count(), 3);

        // Gentle trim halves idle FDs (3 -> 1), aggressive trim drops all to 0.
        pool.trim(false);
        assert_eq!(pool.open_count(), 1);
        pool.trim(true);
        assert_eq!(pool.open_count(), 0);

        // max_open_files == 0 disables pooling completely.
        let unpooled = pool
            .acquire(p0, *s0, 0, &NoopCheckpoint, Stage::Load)
            .unwrap();
        assert_eq!(pool.open_count(), 0);
        drop(unpooled);
        assert_eq!(pool.open_count(), 0);

        // Path invalidation immediately drops pooled handles for that path.
        let h = pool
            .acquire(p0, *s0, 3, &NoopCheckpoint, Stage::Load)
            .unwrap();
        drop(h);
        assert_eq!(pool.open_count(), 1);
        pool.invalidate_path(p0);
        assert_eq!(pool.open_count(), 0);
    }

    #[test]
    fn pool_handles_concurrent_positional_reads_on_shared_fd() {
        let dir = TempDir::new();
        let path = dir.path().join("shared.ttf");
        let payload: Vec<u8> = (0..(128 * 1024))
            .map(|i| ((i * 31 + 7) & 0xff) as u8)
            .collect();
        fs::write(&path, &payload).unwrap();
        let stamp = FileStamp::of(&path).unwrap();

        let pool = Arc::new(OpenFilePool::new());
        let barrier = std::sync::Barrier::new(6);
        std::thread::scope(|scope| {
            for tid in 0..6usize {
                let pool = Arc::clone(&pool);
                let path = path.clone();
                let payload = &payload;
                let barrier = &barrier;
                scope.spawn(move || {
                    barrier.wait();
                    for round in 0..32usize {
                        let handle = pool
                            .acquire(&path, stamp, 8, &NoopCheckpoint, Stage::Load)
                            .unwrap();
                        let offset = ((tid * 7919 + round * 1013) % (payload.len() - 256)) as u64;
                        let mut buf = [0u8; 256];
                        handle
                            .read_exact_at(offset, &mut buf, &NoopCheckpoint, Stage::Load)
                            .unwrap();
                        let start = offset as usize;
                        assert_eq!(&buf[..], &payload[start..start + 256]);
                    }
                });
            }
        });
        assert_eq!(pool.open_count(), 1);
        pool.trim(true);
        assert_eq!(pool.open_count(), 0);
    }

    #[test]
    fn pool_preserves_borrowed_idle_fds_on_overflow_and_deduplicates_overflow_readers() {
        let dir = TempDir::new();
        let mut files = Vec::new();
        for idx in 0..3u8 {
            let path = dir.path().join(format!("overflow_{idx}.ttf"));
            fs::write(&path, vec![idx; 256]).unwrap();
            let stamp = FileStamp::of(&path).unwrap();
            files.push((path, stamp));
        }

        let pool = OpenFilePool::new();
        // Borrow all `max_open_files = 2` FDs concurrently so both sit warm in `idle`.
        let h0 = pool
            .acquire(&files[0].0, files[0].1, 2, &NoopCheckpoint, Stage::Load)
            .unwrap();
        let h1 = pool
            .acquire(&files[1].0, files[1].1, 2, &NoopCheckpoint, Stage::Load)
            .unwrap();
        assert_eq!(pool.open_calls(), 2);
        assert_eq!(pool.open_count(), 2);

        // Acquiring a 3rd (overflow) file while h0 and h1 are borrowed must NOT strip h0/h1
        // out of `idle`, and must register the overflow handle in `live` so concurrent readers
        // of the 3rd file still share one FD.
        let h2a = pool
            .acquire(&files[2].0, files[2].1, 2, &NoopCheckpoint, Stage::Load)
            .unwrap();
        let h2b = pool
            .acquire(&files[2].0, files[2].1, 2, &NoopCheckpoint, Stage::Load)
            .unwrap();
        assert_eq!(pool.open_calls(), 3);
        assert!(Arc::ptr_eq(&h2a, &h2b));
        assert_eq!(pool.open_count(), 3);

        // Once the overflow readers finish, the overflow FD closes and BOTH warm idle FDs
        // remain cached for reuse with zero re-opens.
        drop(h2a);
        drop(h2b);
        drop(h0);
        drop(h1);
        assert_eq!(pool.open_count(), 2);

        let _re0 = pool
            .acquire(&files[0].0, files[0].1, 2, &NoopCheckpoint, Stage::Load)
            .unwrap();
        let _re1 = pool
            .acquire(&files[1].0, files[1].1, 2, &NoopCheckpoint, Stage::Load)
            .unwrap();
        assert_eq!(pool.open_calls(), 3);
    }

    #[test]
    fn invalidate_path_matches_canonical_and_normalized_path_variants() {
        let dir = TempDir::new();
        let path = dir.path().join("MixedCase.ttf");
        fs::write(&path, [1u8; 64]).unwrap();
        let stamp = FileStamp::of(&path).unwrap();

        let pool = OpenFilePool::new();
        let h = pool
            .acquire(&path, stamp, 4, &NoopCheckpoint, Stage::Load)
            .unwrap();
        drop(h);
        assert_eq!(pool.open_count(), 1);

        let canonical = fs::canonicalize(&path).unwrap();
        pool.invalidate_path(&canonical);
        assert_eq!(pool.open_count(), 0);

        #[cfg(windows)]
        {
            let h = pool
                .acquire(&canonical, stamp, 4, &NoopCheckpoint, Stage::Load)
                .unwrap();
            drop(h);
            assert_eq!(pool.open_count(), 1);
            let upper = PathBuf::from(path.to_string_lossy().to_uppercase());
            pool.invalidate_path(&upper);
            assert_eq!(pool.open_count(), 0);
        }
    }
}
