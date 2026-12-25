//! Shared single-flight initialization and bounded negative-lookup caches for native backends.

use std::cell::Cell;
#[cfg(windows)]
use std::collections::HashMap;
#[cfg(any(windows, target_vendor = "apple"))]
use std::collections::{HashSet, VecDeque};
#[cfg(any(windows, target_vendor = "apple"))]
use std::hash::Hash;
#[cfg(windows)]
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, ThreadId};
use std::time::Duration;

thread_local! {
    #[cfg_attr(
        target_os = "android",
        allow(clippy::missing_const_for_thread_local, reason = "Android's emulated TLS triggers this lint even for a const initializer")
    )]
    static SINGLE_FLIGHT_BUILD_DEPTH: Cell<usize> = const { Cell::new(0) };
}

pub(crate) fn in_single_flight_build() -> bool {
    SINGLE_FLIGHT_BUILD_DEPTH.with(|depth| depth.get() > 0)
}

#[cfg(any(windows, target_vendor = "apple"))]
use unicase::UniCase;

use crate::control::{Checkpoint, Stage};
use crate::error::Error;

const WAIT_SLICE: Duration = Duration::from_millis(2);

enum BuildState<T> {
    Empty,
    Building(ThreadId, u64),
    Ready(Arc<T>),
}

struct CacheInner<T> {
    epoch: u64,
    state: BuildState<T>,
}

/// Coordinates a fallible, cancellable, single-flight lazy build shared across operations.
///
/// While one caller executes `build` outside the lock, concurrent callers wait in short slices
/// and check their own cooperative [`Checkpoint`] so cancellation and deadlines remain responsive.
/// If `build` fails or panics, the state resets to empty and waiting callers can retry cleanly.
pub(super) struct SingleFlightCache<T> {
    state: Mutex<CacheInner<T>>,
    ready: Condvar,
}

impl<T> Default for SingleFlightCache<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(any(test, target_os = "android"))]
pub(super) enum TrySetReady<T> {
    Inserted,
    AlreadyReady(Arc<T>),
    Building,
}

impl<T> SingleFlightCache<T> {
    pub(super) fn new() -> Self {
        Self {
            state: Mutex::new(CacheInner {
                epoch: 0,
                state: BuildState::Empty,
            }),
            ready: Condvar::new(),
        }
    }

    #[cfg(target_os = "android")]
    pub(super) fn from_ready(value: Arc<T>) -> Self {
        Self {
            state: Mutex::new(CacheInner {
                epoch: 0,
                state: BuildState::Ready(value),
            }),
            ready: Condvar::new(),
        }
    }

    #[cfg(any(test, target_os = "android"))]
    pub(super) fn try_set_ready(&self, value: Arc<T>) -> TrySetReady<T> {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match &guard.state {
            BuildState::Empty => {
                guard.state = BuildState::Ready(value);
                self.ready.notify_all();
                TrySetReady::Inserted
            }
            BuildState::Ready(existing) => TrySetReady::AlreadyReady(Arc::clone(existing)),
            BuildState::Building(_, _) => TrySetReady::Building,
        }
    }

    /// Atomically checks a ready value with `is_valid` (returning `true` when stale) or detaches
    /// any in-flight build by advancing the epoch and resetting to `Empty` so a builder started
    /// before a platform refresh cannot later publish a pre-refresh snapshot into the shared cache.
    #[cfg(test)]
    pub(super) fn check_stale_or_detach_inflight(&self, is_valid: impl FnOnce(&T) -> bool) -> bool {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match &guard.state {
            BuildState::Ready(value) => !is_valid(value),
            BuildState::Building(_, _) => {
                guard.epoch = guard.epoch.wrapping_add(1);
                guard.state = BuildState::Empty;
                self.ready.notify_all();
                false
            }
            BuildState::Empty => false,
        }
    }

    pub(super) fn get(&self) -> Option<Arc<T>> {
        let guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match &guard.state {
            BuildState::Ready(value) => Some(Arc::clone(value)),
            BuildState::Empty | BuildState::Building(_, _) => None,
        }
    }

    /// Drops any ready cached value strictly outside the internal mutex and advances the epoch
    /// so an in-flight build started before `clear` cannot publish stale state after returning.
    pub(super) fn clear(&self) {
        let evicted = {
            let mut guard = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.epoch = guard.epoch.wrapping_add(1);
            match std::mem::replace(&mut guard.state, BuildState::Empty) {
                BuildState::Ready(value) => Some(value),
                BuildState::Empty => None,
                BuildState::Building(_, _) => {
                    self.ready.notify_all();
                    None
                }
            }
        };
        drop(evicted);
    }

    pub(super) fn get_or_try_init<F>(
        &self,
        control: Option<&dyn Checkpoint>,
        stage: Stage,
        mut build: F,
    ) -> Result<Arc<T>, Error>
    where
        F: FnMut() -> Result<T, Error>,
    {
        let current_thread = thread::current().id();
        loop {
            if let Some(control) = control {
                control.check(stage)?;
            }
            let mut guard = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match &guard.state {
                BuildState::Ready(value) => return Ok(Arc::clone(value)),
                BuildState::Empty => {
                    let build_epoch = guard.epoch;
                    guard.state = BuildState::Building(current_thread, build_epoch);
                    drop(guard);

                    struct ResetOnDrop<'a, T> {
                        cache: &'a SingleFlightCache<T>,
                        build_epoch: u64,
                        armed: bool,
                    }

                    impl<T> Drop for ResetOnDrop<'_, T> {
                        fn drop(&mut self) {
                            SINGLE_FLIGHT_BUILD_DEPTH.with(|depth| {
                                depth.set(depth.get().saturating_sub(1));
                            });
                            if self.armed {
                                let mut guard = self
                                    .cache
                                    .state
                                    .lock()
                                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                                if guard.epoch == self.build_epoch
                                    && matches!(
                                        guard.state,
                                        BuildState::Building(_, epoch) if epoch == self.build_epoch
                                    )
                                {
                                    guard.state = BuildState::Empty;
                                    self.cache.ready.notify_all();
                                }
                            }
                        }
                    }

                    SINGLE_FLIGHT_BUILD_DEPTH.with(|depth| {
                        depth.set(depth.get().saturating_add(1));
                    });
                    let mut reset = ResetOnDrop {
                        cache: self,
                        build_epoch,
                        armed: true,
                    };
                    let built = build()?;
                    let shared = Arc::new(built);
                    let mut guard = self
                        .state
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if guard.epoch == build_epoch {
                        guard.state = BuildState::Ready(Arc::clone(&shared));
                        self.ready.notify_all();
                        reset.armed = false;
                        return Ok(shared);
                    }
                    // This build was detached by an epoch advance (such as a concurrent platform
                    // refresh while scanning a transient inventory). Discard the stale result and
                    // re-enter the loop to observe or rebuild on the current epoch so no stale
                    // negative lookup can escape to the caller.
                    reset.armed = false;
                    drop(guard);
                }
                BuildState::Building(owner, _) if *owner == current_thread => {
                    return Err(Error::State(
                        "re-entrant platform index initialization on the same thread",
                    ));
                }
                BuildState::Building(_, _) if in_single_flight_build() => {
                    return Err(Error::State(
                        "cannot wait on another platform index build while initializing a shared platform index",
                    ));
                }
                BuildState::Building(_, _) => {
                    let (guard, _) = self
                        .ready
                        .wait_timeout(guard, WAIT_SLICE)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    drop(guard);
                }
            }
        }
    }
}

/// Normalizes pure-ASCII family names to lowercase while preserving non-ASCII spellings verbatim.
///
/// DirectWrite's `FindFamilyName` and `IDWriteFontSet::GetMatchingFonts` always fold ASCII
/// `A-Z` <-> `a-z`, whereas full Unicode case folding (`UniCase`) folds characters such as
/// `U+017F` (`ſ` -> `s`) or `ß` -> `ss` differently from DirectWrite. Keying DirectWrite's
/// negative miss cache with ASCII-only folding prevents a miss on `"Conſolas"` from poisoning
/// a subsequent lookup for `"Consolas"`.
#[cfg(windows)]
pub(super) fn ascii_or_exact_key(name: &str) -> String {
    if name.is_ascii() {
        name.to_ascii_lowercase()
    } else {
        name.to_owned()
    }
}

/// Bounded FIFO negative-miss cache for confirmed missing native family names.
///
/// Callers must only insert after a complete, error-free miss (never after cancellation,
/// budget exhaustion, or platform failure).
#[cfg(any(windows, target_vendor = "apple"))]
pub(super) struct NegativeFamilyCache<K = UniCase<String>> {
    entries: HashSet<K>,
    order: VecDeque<K>,
    bytes: usize,
}

#[cfg(any(windows, target_vendor = "apple"))]
impl<K> Default for NegativeFamilyCache<K> {
    fn default() -> Self {
        Self {
            entries: HashSet::new(),
            order: VecDeque::new(),
            bytes: 0,
        }
    }
}

#[cfg(any(windows, target_vendor = "apple"))]
impl<K: Eq + Hash + Clone + AsRef<str>> NegativeFamilyCache<K> {
    const MAX_ENTRIES: usize = 1024;
    const MAX_BYTES: usize = 128 * 1024;
    const MAX_NAME_LEN: usize = 512;

    pub(super) fn contains(&self, key: &K) -> bool {
        self.entries.contains(key)
    }

    #[cfg(target_vendor = "apple")]
    pub(super) fn names(&self) -> Vec<String> {
        self.order
            .iter()
            .map(|entry| entry.as_ref().to_owned())
            .collect()
    }

    pub(super) fn insert(&mut self, key: K) {
        self.insert_with_bounds(key, Self::MAX_ENTRIES, Self::MAX_BYTES);
    }

    pub(super) fn remove_family(&mut self, family: &str) -> bool {
        let before = self.entries.len();
        self.entries
            .retain(|entry| !unicase::eq(entry.as_ref(), family));
        if self.entries.len() == before {
            return false;
        }
        self.order
            .retain(|entry| !unicase::eq(entry.as_ref(), family));
        self.bytes = self.entries.iter().map(Self::entry_cost).sum();
        true
    }

    fn entry_cost(key: &K) -> usize {
        size_of::<K>()
            .saturating_mul(2)
            .saturating_add(key.as_ref().len().saturating_mul(2))
    }

    fn insert_with_bounds(&mut self, key: K, max_entries: usize, max_bytes: usize) {
        let len = key.as_ref().len();
        if len == 0 || len > Self::MAX_NAME_LEN || max_entries == 0 || max_bytes == 0 {
            return;
        }
        if self.entries.contains(&key) {
            return;
        }
        let cost = Self::entry_cost(&key);
        if cost > max_bytes {
            return;
        }
        while self.entries.len() >= max_entries || self.bytes.saturating_add(cost) > max_bytes {
            let Some(oldest) = self.order.pop_front() else {
                self.entries.clear();
                self.bytes = 0;
                break;
            };
            if self.entries.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(Self::entry_cost(&oldest));
            }
        }
        self.bytes = self.bytes.saturating_add(cost);
        self.order.push_back(key.clone());
        self.entries.insert(key);
    }
}

/// Bounded FIFO cache mapping `(raw_path, file_stamp)` to its canonicalized filesystem path.
///
/// Avoids repeating Win32 `std::fs::canonicalize` handle lookups across fallback probes on the
/// same immutable platform snapshot while automatically bypassing stale entries if the file's
/// timestamp changes.
#[cfg(windows)]
#[derive(Default)]
pub(super) struct CanonicalPathCache {
    entries: HashMap<(PathBuf, Option<u64>), PathBuf>,
    order: VecDeque<(PathBuf, Option<u64>)>,
    bytes: usize,
}

#[cfg(windows)]
impl CanonicalPathCache {
    const MAX_ENTRIES: usize = 2048;
    const MAX_BYTES: usize = 512 * 1024;
    const MAX_PATH_BYTES: usize = 4096;

    pub(super) fn get(&self, path: &Path, stamp: Option<u64>) -> Option<PathBuf> {
        self.entries.get(&(path.to_path_buf(), stamp)).cloned()
    }

    pub(super) fn insert(&mut self, path: PathBuf, stamp: Option<u64>, canonical: PathBuf) {
        self.insert_with_bounds(path, stamp, canonical, Self::MAX_ENTRIES, Self::MAX_BYTES);
    }

    fn entry_cost(path: &Path, canonical: &Path) -> usize {
        size_of::<(PathBuf, Option<u64>)>()
            .saturating_mul(2)
            .saturating_add(size_of::<PathBuf>())
            .saturating_add(path.as_os_str().len().saturating_mul(2))
            .saturating_add(canonical.as_os_str().len())
    }

    fn insert_with_bounds(
        &mut self,
        path: PathBuf,
        stamp: Option<u64>,
        canonical: PathBuf,
        max_entries: usize,
        max_bytes: usize,
    ) {
        let raw_len = path.as_os_str().len();
        let canon_len = canonical.as_os_str().len();
        if raw_len == 0
            || raw_len > Self::MAX_PATH_BYTES
            || canon_len > Self::MAX_PATH_BYTES
            || max_entries == 0
            || max_bytes == 0
        {
            return;
        }
        let key = (path, stamp);
        if self.entries.contains_key(&key) {
            return;
        }
        let cost = Self::entry_cost(&key.0, &canonical);
        if cost > max_bytes {
            return;
        }
        while self.entries.len() >= max_entries || self.bytes.saturating_add(cost) > max_bytes {
            let Some(oldest) = self.order.pop_front() else {
                self.entries.clear();
                self.bytes = 0;
                break;
            };
            if let Some(removed) = self.entries.remove(&oldest) {
                self.bytes = self
                    .bytes
                    .saturating_sub(Self::entry_cost(&oldest.0, &removed));
            }
        }
        self.bytes = self.bytes.saturating_add(cost);
        self.order.push_back(key.clone());
        self.entries.insert(key, canonical);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Barrier};
    use std::thread;
    use std::time::Duration;

    use crate::control::{Abort, CancellationToken, NoopCheckpoint, Stage};
    use crate::error::{Error, ErrorKind};

    use super::SingleFlightCache;

    #[test]
    fn single_flight_builds_once_across_concurrent_callers() {
        let cache = Arc::new(SingleFlightCache::<usize>::new());
        let builds = Arc::new(AtomicUsize::new(0));
        let barrier = Arc::new(Barrier::new(6));

        let mut handles = Vec::new();
        for _ in 0..6 {
            let cache = Arc::clone(&cache);
            let builds = Arc::clone(&builds);
            let barrier = Arc::clone(&barrier);
            handles.push(thread::spawn(move || {
                barrier.wait();
                cache
                    .get_or_try_init(Some(&NoopCheckpoint), Stage::Query, || {
                        let count = builds.fetch_add(1, Ordering::SeqCst) + 1;
                        thread::sleep(Duration::from_millis(25));
                        Ok(count * 100)
                    })
                    .unwrap()
            }));
        }

        let results: Vec<_> = handles.into_iter().map(|h| *h.join().unwrap()).collect();
        assert_eq!(builds.load(Ordering::SeqCst), 1);
        assert!(results.iter().all(|&value| value == 100));
    }

    #[test]
    fn single_flight_allows_retry_after_failure_and_honors_waiter_cancellation() {
        let cache = Arc::new(SingleFlightCache::<u32>::new());
        let attempts = Arc::new(AtomicUsize::new(0));

        // First caller fails: state resets to Empty so second caller builds successfully.
        let err = cache
            .get_or_try_init(Some(&NoopCheckpoint), Stage::Query, || {
                attempts.fetch_add(1, Ordering::SeqCst);
                Err(Error::Aborted(Abort::Cancelled))
            })
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Cancelled);
        assert!(cache.get().is_none());

        // Start a slow builder and cancel a waiter while it is blocked.
        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let builder_cache = Arc::clone(&cache);
        let builder_entered = Arc::clone(&entered);
        let builder_release = Arc::clone(&release);
        let builder_attempts = Arc::clone(&attempts);
        let builder = thread::spawn(move || {
            builder_cache
                .get_or_try_init(Some(&NoopCheckpoint), Stage::Query, || {
                    builder_attempts.fetch_add(1, Ordering::SeqCst);
                    builder_entered.wait();
                    builder_release.wait();
                    Ok(42)
                })
                .unwrap()
        });

        entered.wait();
        let token = CancellationToken::new();
        let cancel_token = token.clone();
        let canceller = thread::spawn(move || {
            thread::sleep(Duration::from_millis(10));
            cancel_token.cancel();
        });
        let waiter_err = cache
            .get_or_try_init(Some(&token), Stage::Query, || {
                panic!("waiter must not start a second concurrent build");
            })
            .unwrap_err();
        assert_eq!(waiter_err.kind(), ErrorKind::Cancelled);
        canceller.join().unwrap();

        release.wait();
        assert_eq!(*builder.join().unwrap(), 42);
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
        assert_eq!(*cache.get().unwrap(), 42);
    }

    #[test]
    fn single_flight_rejects_same_thread_reentrant_initialization() {
        let cache = SingleFlightCache::<u32>::new();
        let err = cache
            .get_or_try_init(Some(&NoopCheckpoint), Stage::Query, || {
                cache
                    .get_or_try_init(Some(&NoopCheckpoint), Stage::Query, || Ok(99))
                    .map(|v| *v)
            })
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::State);
        // State must reset cleanly so subsequent calls succeed.
        assert_eq!(
            *cache
                .get_or_try_init(Some(&NoopCheckpoint), Stage::Query, || Ok(7))
                .unwrap(),
            7
        );
    }

    #[test]
    fn single_flight_waiter_rechecks_cancellation_after_ready_wakeup() {
        let cache = Arc::new(SingleFlightCache::<u32>::new());
        let entered = Arc::new(Barrier::new(2));
        let token = CancellationToken::new();

        let builder_cache = Arc::clone(&cache);
        let builder_entered = Arc::clone(&entered);
        let builder_token = token.clone();
        let builder = thread::spawn(move || {
            builder_cache
                .get_or_try_init(Some(&NoopCheckpoint), Stage::Query, || {
                    builder_entered.wait();
                    // Give the waiter time to block inside `wait_timeout`, then cancel its token
                    // immediately BEFORE publishing `Ready` and waking the condvar.
                    thread::sleep(Duration::from_millis(15));
                    builder_token.cancel();
                    Ok(123)
                })
                .unwrap()
        });

        entered.wait();
        let err = cache
            .get_or_try_init(Some(&token), Stage::Query, || {
                panic!("waiter must not execute build");
            })
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Cancelled);
        assert_eq!(*builder.join().unwrap(), 123);
    }

    #[cfg(any(windows, target_vendor = "apple"))]
    #[test]
    fn negative_family_cache_evicts_oldest_and_respects_bounds() {
        use super::NegativeFamilyCache;
        use unicase::UniCase;

        let mut cache = NegativeFamilyCache::default();
        cache.insert_with_bounds(UniCase::new("Songti SC".to_owned()), 2, 1024);
        cache.insert_with_bounds(UniCase::new("PingFang SC".to_owned()), 2, 1024);
        assert!(cache.contains(&UniCase::new("songti sc".to_owned())));
        assert!(cache.contains(&UniCase::new("PINGFANG SC".to_owned())));

        // Third distinct entry evicts oldest ("Songti SC").
        cache.insert_with_bounds(UniCase::new("STSong".to_owned()), 2, 1024);
        assert!(!cache.contains(&UniCase::new("Songti SC".to_owned())));
        assert!(cache.contains(&UniCase::new("PingFang SC".to_owned())));
        assert!(cache.contains(&UniCase::new("STSong".to_owned())));
        assert_eq!(cache.entries.len(), 2);

        // Oversized names are ignored without evicting valid entries.
        let huge = "X".repeat(NegativeFamilyCache::<UniCase<String>>::MAX_NAME_LEN + 1);
        cache.insert_with_bounds(UniCase::new(huge.clone()), 2, 1024);
        assert!(!cache.contains(&UniCase::new(huge)));
        assert_eq!(cache.entries.len(), 2);
    }

    #[cfg(windows)]
    #[test]
    fn canonical_path_cache_keys_by_stamp_and_evicts_oldest() {
        use super::CanonicalPathCache;
        use std::path::{Path, PathBuf};

        let mut cache = CanonicalPathCache::default();
        cache.insert_with_bounds(
            PathBuf::from(r"C:\Windows\Fonts\a.ttf"),
            Some(10),
            PathBuf::from(r"\\?\C:\Windows\Fonts\a.ttf"),
            2,
            4096,
        );
        cache.insert_with_bounds(
            PathBuf::from(r"C:\Windows\Fonts\b.ttf"),
            Some(20),
            PathBuf::from(r"\\?\C:\Windows\Fonts\b.ttf"),
            2,
            4096,
        );
        assert_eq!(
            cache.get(Path::new(r"C:\Windows\Fonts\a.ttf"), Some(10)),
            Some(PathBuf::from(r"\\?\C:\Windows\Fonts\a.ttf"))
        );
        // Changed timestamp misses so a replaced file/symlink re-canonicalizes cleanly.
        assert_eq!(
            cache.get(Path::new(r"C:\Windows\Fonts\a.ttf"), Some(11)),
            None
        );
        // Third entry evicts oldest (`a.ttf`, stamp 10).
        cache.insert_with_bounds(
            PathBuf::from(r"C:\Windows\Fonts\c.ttf"),
            Some(30),
            PathBuf::from(r"\\?\C:\Windows\Fonts\c.ttf"),
            2,
            4096,
        );
        assert_eq!(
            cache.get(Path::new(r"C:\Windows\Fonts\a.ttf"), Some(10)),
            None
        );
        assert_eq!(
            cache.get(Path::new(r"C:\Windows\Fonts\b.ttf"), Some(20)),
            Some(PathBuf::from(r"\\?\C:\Windows\Fonts\b.ttf"))
        );
        assert_eq!(
            cache.get(Path::new(r"C:\Windows\Fonts\c.ttf"), Some(30)),
            Some(PathBuf::from(r"\\?\C:\Windows\Fonts\c.ttf"))
        );
    }

    #[test]
    fn single_flight_try_set_ready_detects_inflight_builder_and_publishes_when_empty() {
        use super::TrySetReady;

        // When empty, `try_set_ready` publishes immediately and subsequent callers observe
        // `AlreadyReady` with the inserted value.
        let empty = SingleFlightCache::<u32>::new();
        assert!(matches!(
            empty.try_set_ready(Arc::new(10)),
            TrySetReady::Inserted
        ));
        match empty.try_set_ready(Arc::new(20)) {
            TrySetReady::AlreadyReady(existing) => assert_eq!(*existing, 10),
            _ => panic!("expected AlreadyReady"),
        }

        // Simulate Android's A -> B -> A race after `reset_for_invalidation()`: while a cold
        // builder is paused mid-flight building stale inventory B, `refresh()` enumerates A and
        // MUST see `TrySetReady::Building` so it isolates onto A instead of sharing the stale B
        // once the builder finishes.
        let racing = Arc::new(SingleFlightCache::<&'static str>::new());
        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let b_cache = Arc::clone(&racing);
        let b_entered = Arc::clone(&entered);
        let b_release = Arc::clone(&release);
        let builder = thread::spawn(move || {
            b_cache
                .get_or_try_init(Some(&NoopCheckpoint), Stage::Query, || {
                    b_entered.wait();
                    b_release.wait();
                    Ok("stale_B")
                })
                .unwrap()
        });

        entered.wait();
        assert!(racing.get().is_none());
        assert!(matches!(
            racing.try_set_ready(Arc::new("fresh_A")),
            TrySetReady::Building
        ));
        release.wait();
        assert_eq!(*builder.join().unwrap(), "stale_B");
        assert_eq!(*racing.get().unwrap(), "stale_B");
    }

    #[test]
    fn single_flight_check_stale_or_detach_inflight_prevents_aba_stale_publish() {
        // Simulate Core Text A -> B -> A refresh race:
        // 1. Builder starts on transient inventory B and pauses inside `build`.
        // 2. Inventory returns to A and `refresh()` calls `check_stale_or_detach_inflight`.
        //    It sees `Building`, advances the epoch, and resets the shared slot to `Empty`.
        // 3. Even when the detached builder finishes with `B`, it MUST NOT publish `B` into the
        //    shared cache, and a subsequent caller builds fresh `A` cleanly.
        let cache = Arc::new(SingleFlightCache::<&'static str>::new());
        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let b_cache = Arc::clone(&cache);
        let b_entered = Arc::clone(&entered);
        let b_release = Arc::clone(&release);
        let stale_builder = thread::spawn(move || {
            b_cache
                .get_or_try_init(Some(&NoopCheckpoint), Stage::Query, || {
                    b_entered.wait();
                    b_release.wait();
                    Ok("stale_B")
                })
                .unwrap()
        });

        entered.wait();
        assert!(!cache.check_stale_or_detach_inflight(|&v| v == "fresh_A"));

        // A post-refresh caller can immediately build fresh_A on the new epoch even before the
        // detached stale_B builder finishes.
        let fresh = cache
            .get_or_try_init(Some(&NoopCheckpoint), Stage::Query, || Ok("fresh_A"))
            .unwrap();
        assert_eq!(*fresh, "fresh_A");

        // Releasing the old builder discards stale_B and observes the new epoch's fresh_A instead
        // of returning stale_B or overwriting fresh_A.
        release.wait();
        assert_eq!(*stale_builder.join().unwrap(), "fresh_A");
        assert_eq!(*cache.get().unwrap(), "fresh_A");
        assert!(!cache.check_stale_or_detach_inflight(|&v| v == "fresh_A"));
        assert!(cache.check_stale_or_detach_inflight(|&v| v == "newer_C"));

        // Case B (R17 P2-2): Even when NO other caller rebuilds the shared cache after
        // `check_stale_or_detach_inflight`, the detached builder MUST loop and rebuild on the new
        // epoch instead of returning its stale pre-refresh snapshot to the original caller.
        let cache2 = Arc::new(SingleFlightCache::<&'static str>::new());
        let entered2 = Arc::new(Barrier::new(2));
        let release2 = Arc::new(Barrier::new(2));
        let attempts2 = Arc::new(AtomicUsize::new(0));
        let b_cache2 = Arc::clone(&cache2);
        let b_entered2 = Arc::clone(&entered2);
        let b_release2 = Arc::clone(&release2);
        let b_attempts2 = Arc::clone(&attempts2);
        let builder2 = thread::spawn(move || {
            b_cache2
                .get_or_try_init(Some(&NoopCheckpoint), Stage::Query, || {
                    let n = b_attempts2.fetch_add(1, Ordering::SeqCst);
                    if n == 0 {
                        b_entered2.wait();
                        b_release2.wait();
                        Ok("stale_B")
                    } else {
                        Ok("fresh_A")
                    }
                })
                .unwrap()
        });

        entered2.wait();
        assert!(!cache2.check_stale_or_detach_inflight(|&v| v == "fresh_A"));
        assert!(cache2.get().is_none());
        release2.wait();
        assert_eq!(*builder2.join().unwrap(), "fresh_A");
        assert_eq!(attempts2.load(Ordering::SeqCst), 2);
        assert_eq!(*cache2.get().unwrap(), "fresh_A");
    }

    #[test]
    fn single_flight_clear_drops_value_outside_mutex_and_detaches_inflight() {
        struct DropProber {
            cache: Arc<SingleFlightCache<DropProber>>,
            dropped: Arc<AtomicUsize>,
        }
        impl Drop for DropProber {
            fn drop(&mut self) {
                // Calling `get()` inside Drop proves the mutex was already released before drop.
                assert!(self.cache.get().is_none());
                self.dropped.fetch_add(1, Ordering::SeqCst);
            }
        }

        let cache = Arc::new(SingleFlightCache::<DropProber>::new());
        let dropped = Arc::new(AtomicUsize::new(0));
        let value = cache
            .get_or_try_init(Some(&NoopCheckpoint), Stage::Query, || {
                Ok(DropProber {
                    cache: Arc::clone(&cache),
                    dropped: Arc::clone(&dropped),
                })
            })
            .unwrap();
        drop(value);
        assert_eq!(dropped.load(Ordering::SeqCst), 0);
        cache.clear();
        assert_eq!(dropped.load(Ordering::SeqCst), 1);
        assert!(cache.get().is_none());

        // Clear during an in-flight build detaches the old epoch cleanly.
        let racing = Arc::new(SingleFlightCache::<usize>::new());
        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let attempts = Arc::new(AtomicUsize::new(0));
        let b_cache = Arc::clone(&racing);
        let b_entered = Arc::clone(&entered);
        let b_release = Arc::clone(&release);
        let b_attempts = Arc::clone(&attempts);
        let builder = thread::spawn(move || {
            b_cache
                .get_or_try_init(Some(&NoopCheckpoint), Stage::Query, || {
                    let n = b_attempts.fetch_add(1, Ordering::SeqCst);
                    if n == 0 {
                        b_entered.wait();
                        b_release.wait();
                        Ok(1)
                    } else {
                        Ok(2)
                    }
                })
                .unwrap()
        });
        entered.wait();
        racing.clear();
        release.wait();
        assert_eq!(*builder.join().unwrap(), 2);
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
    }
}
