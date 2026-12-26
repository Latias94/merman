//! Operation-local lazy admission and atomic selection snapshots.

use std::cell::Cell;
use std::collections::{HashMap, HashSet, hash_map::Entry};
#[cfg(not(target_family = "wasm"))]
use std::path::{Path, PathBuf};
#[cfg(not(all(target_family = "wasm", not(target_feature = "atomics"))))]
use std::sync::Condvar;
use std::sync::{Arc, Mutex};
#[cfg(not(all(target_family = "wasm", not(target_feature = "atomics"))))]
use std::time::Duration;

use crate::budget::{FontByteBudget, FontLimits, ResourceKind, check_limit};
use crate::catalog::{Catalog, CatalogFace};
use crate::control::{Checkpoint, NoopCheckpoint, Stage};
use crate::error::Error;
use crate::face::{FaceKey, InstanceKey, ResolvedFace};
use crate::materialize::{MaterializeOptions, TableSnapshotFilter};
use crate::query::{
    ClusterQuery, FamilyName, FontMatch, FontQuery, MatchSource, TextDirection, choose_family,
    ranked_style, visit_family,
};

#[cfg(all(
    feature = "platform-query",
    not(target_family = "wasm"),
    any(
        windows,
        target_vendor = "apple",
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd",
        target_os = "android"
    )
))]
use crate::platform::PlatformCatalog;
#[cfg(all(feature = "platform-query", target_vendor = "apple"))]
use crate::platform::{FontCandidate, coretext};

#[cfg_attr(
    not(any(
        all(feature = "system-scan", not(target_family = "wasm")),
        all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            )
        )
    )),
    path = "registry/minimal.rs"
)]
mod admission;
mod location;
#[cfg(all(
    feature = "platform-query",
    not(target_family = "wasm"),
    any(
        windows,
        target_vendor = "apple",
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd",
        target_os = "android"
    )
))]
pub(crate) mod platform_file;
#[cfg(all(feature = "platform-query", target_vendor = "apple"))]
mod shared_collection;

/// Resource counters for the registry and its initially supplied sources.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RegistryStats {
    pub input_files: usize,
    pub input_bytes: usize,
    pub snapshot_files: usize,
    pub admitted_faces: usize,
    /// Explicit resident bytes plus system admissions, charged per source.
    pub resident_font_bytes: usize,
    /// Resident bytes after deduplicating content across all sources.
    pub unique_resident_font_bytes: usize,
    pub preflight_bytes: usize,
    pub snapshot_cmap_bytes: usize,
    pub snapshot_metadata_bytes: usize,
    pub pinned_selections: usize,
    pub pinned_selection_bytes: usize,
    pub cached_misses: usize,
    pub cached_miss_bytes: usize,
}

/// Adapts native selection to a host's explicit database and pin accounting.
/// Use the same policy for every selection in an operation and its snapshot forks.
pub trait HostSelectionPolicy {
    /// Returns a position in [`Catalog::initial_faces`].
    fn explicit_face(&self, family: &FamilyName, query: &FontQuery) -> Option<usize>;

    fn selection_bytes(
        &self,
        charge: SelectionCharge<'_>,
        control: &dyn Checkpoint,
    ) -> Result<usize, Error>;
}

/// The data added by a successful selection record, before the pin is published.
pub struct SelectionCharge<'a> {
    pub selected: &'a FontMatch,
    pub new_font: Option<&'a FontQuery>,
    pub new_face: bool,
    pub fallback_bytes: usize,
    pub post_script_bytes: usize,
    pub excluded_instances: usize,
    pub native_origin_bytes: usize,
}

#[cfg(not(all(target_family = "wasm", not(target_feature = "atomics"))))]
const OPERATION_WAIT_SLICE: Duration = Duration::from_millis(2);

thread_local! {
    #[cfg_attr(
        target_os = "android",
        allow(clippy::missing_const_for_thread_local, reason = "Android's emulated TLS triggers this lint even for a const initializer")
    )]
    static ACTIVE_REGISTRY_OPS: Cell<usize> = const { Cell::new(0) };
}

#[cfg(all(test, windows, feature = "platform-query"))]
pub(crate) fn in_registry_operation() -> bool {
    ACTIVE_REGISTRY_OPS.with(|depth| depth.get() > 0)
}

fn is_nested_operation() -> bool {
    let in_registry = ACTIVE_REGISTRY_OPS.with(|depth| depth.get() > 0);
    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(
            windows,
            target_vendor = "apple",
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd",
            target_os = "android"
        )
    ))]
    {
        in_registry || crate::platform::cache::in_single_flight_build()
    }
    #[cfg(not(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(
            windows,
            target_vendor = "apple",
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd",
            target_os = "android"
        )
    )))]
    {
        in_registry
    }
}

struct OperationLock {
    held: Mutex<bool>,
    #[cfg(not(all(target_family = "wasm", not(target_feature = "atomics"))))]
    released: Condvar,
}

impl OperationLock {
    fn new() -> Self {
        Self {
            held: Mutex::new(false),
            #[cfg(not(all(target_family = "wasm", not(target_feature = "atomics"))))]
            released: Condvar::new(),
        }
    }

    fn try_acquire(&self) -> Result<Option<OperationGuard<'_>>, Error> {
        let mut held = self
            .held
            .lock()
            .map_err(|_| Error::State("font registry operation is poisoned"))?;
        if !*held {
            *held = true;
            drop(held);
            ACTIVE_REGISTRY_OPS.with(|depth| depth.set(depth.get().saturating_add(1)));
            return Ok(Some(OperationGuard { lock: self }));
        }
        Ok(None)
    }

    #[cfg(all(target_family = "wasm", not(target_feature = "atomics")))]
    fn acquire(
        &self,
        control: Option<(&dyn Checkpoint, Stage)>,
    ) -> Result<OperationGuard<'_>, Error> {
        if let Some((control, stage)) = control {
            control.check(stage)?;
        }
        let mut held = self
            .held
            .lock()
            .map_err(|_| Error::State("font registry operation is poisoned"))?;
        if !*held {
            *held = true;
            drop(held);
            ACTIVE_REGISTRY_OPS.with(|depth| depth.set(depth.get().saturating_add(1)));
            return Ok(OperationGuard { lock: self });
        }
        if is_nested_operation() {
            return Err(Error::State(
                "cannot wait for a busy font registry from inside an active font operation or platform index build",
            ));
        }
        Err(Error::State(
            "font registry operation is already in progress on single-threaded wasm",
        ))
    }

    #[cfg(not(all(target_family = "wasm", not(target_feature = "atomics"))))]
    fn acquire(
        &self,
        control: Option<(&dyn Checkpoint, Stage)>,
    ) -> Result<OperationGuard<'_>, Error> {
        loop {
            if let Some((control, stage)) = control {
                control.check(stage)?;
            }
            let mut held = self
                .held
                .lock()
                .map_err(|_| Error::State("font registry operation is poisoned"))?;
            if !*held {
                *held = true;
                drop(held);
                ACTIVE_REGISTRY_OPS.with(|depth| depth.set(depth.get().saturating_add(1)));
                return Ok(OperationGuard { lock: self });
            }
            if is_nested_operation() {
                return Err(Error::State(
                    "cannot wait for a busy font registry from inside an active font operation or platform index build",
                ));
            }
            if control.is_some() {
                let (guard, _) = self
                    .released
                    .wait_timeout(held, OPERATION_WAIT_SLICE)
                    .map_err(|_| Error::State("font registry operation is poisoned"))?;
                drop(guard);
            } else {
                let guard = self
                    .released
                    .wait(held)
                    .map_err(|_| Error::State("font registry operation is poisoned"))?;
                drop(guard);
            }
        }
    }
}

struct OperationGuard<'a> {
    lock: &'a OperationLock,
}

impl Drop for OperationGuard<'_> {
    fn drop(&mut self) {
        ACTIVE_REGISTRY_OPS.with(|depth| depth.set(depth.get().saturating_sub(1)));
        let mut held = self
            .lock
            .held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *held = false;
        // Wake all waiters so a cancelled waiter exiting its loop cannot strand a non-cancellable
        // waiter in `wait()`.
        #[cfg(not(all(target_family = "wasm", not(target_feature = "atomics"))))]
        self.lock.released.notify_all();
    }
}

/// An operation-local resolver. Cold selection, admission, and pinning are serialized.
///
/// Checkpoints can read the last published counters. They must not start another
/// selection, admission, or snapshot fork on the same registry.
pub struct FontRegistry {
    catalog: Catalog,
    default_materialize_options: MaterializeOptions,
    operation: OperationLock,
    state: Mutex<PublishedState>,
}

/// Policy applied when admitting a dynamic system or platform font snapshot would exceed
/// [`FontLimits::max_bytes`] ([`ResourceKind::ResidentBytes`]).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum ResidentEvictionPolicy {
    /// Fail with [`Error::Limit`] (`ResourceKind::ResidentBytes`) instead of evicting
    /// already-resident dynamic font sources.
    #[default]
    Reject,
    /// Automatically evict the least-recently-used dynamically admitted system or platform
    /// font sources (along with pinned selections referencing them) to make room for the
    /// incoming snapshot before failing with [`Error::Limit`].
    ///
    /// Immutable explicit [`Catalog`] sources are never evicted. If the incoming snapshot plus
    /// immutable catalog sources still exceeds `max_bytes`, admission fails with [`Error::Limit`]
    /// (`ResourceKind::ResidentBytes`) without evicting existing resident sources. Existing
    /// caller-held [`ResolvedFace`] handles remain valid after eviction.
    EvictLru,
}

#[derive(Clone, Default)]
struct State {
    limits: FontLimits,
    resident_eviction: ResidentEvictionPolicy,
    generation: u64,
    access_tick: u64,
    stats: RegistryStats,
    selections: HashMap<SelectionKey, SelectionRecord>,
    misses: HashMap<SelectionKey, MissRecord>,
    /// Deduplicates identical `Arc<FontQuery>` allocations across `selections` and `misses`.
    authored_stacks: HashSet<Arc<FontQuery>>,
    /// Per-cache reference-counted stack byte accounting `(entry_count, charged_bytes)` for
    /// `selections`, decoupled from `misses` so clearing or evicting one cache cannot drop or
    /// misreport the other's stack charge or `SelectionCharge::new_font`.
    selection_stacks: HashMap<Arc<FontQuery>, (usize, usize)>,
    /// Per-cache reference-counted stack byte accounting `(entry_count, charged_bytes)` for
    /// `misses`.
    miss_stacks: HashMap<Arc<FontQuery>, (usize, usize)>,
    charged_faces: HashSet<(FaceKey, bool)>,
    /// Conservative retention for unsplitable `HostSelectionPolicy` charges that introduced a
    /// shared stack or face while other selections still reference those shared dependencies.
    retained_policy_charges: Vec<RetainedPolicyCharge>,
    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(
            windows,
            target_vendor = "apple",
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd",
            target_os = "android"
        )
    ))]
    platform: Option<PlatformCatalog>,
    location_owner: Arc<()>,
    pruned_explicit: HashMap<FaceKey, ResolvedFace>,
    sources: admission::Sources,
}

#[derive(Clone, Copy)]
enum PendingControl {
    ResidentByteLimit(usize),
    ResidentEvictionPolicy(ResidentEvictionPolicy),
    CacheLimits(usize, usize),
    TrimGentle,
    ClearAll,
}

#[derive(Default)]
struct LimitSegment {
    min_resident: Option<usize>,
    last_resident: Option<usize>,
    min_cache_entries: Option<usize>,
    min_cache_bytes: Option<usize>,
    last_cache: Option<(usize, usize)>,
}

impl LimitSegment {
    fn apply(self, state: &mut State, catalog: &Catalog, cleanup: &mut ControlCleanup) {
        if let Some(min_r) = self.min_resident {
            apply_single_control(
                state,
                catalog,
                PendingControl::ResidentByteLimit(min_r),
                cleanup,
            );
        }
        if let Some(last_r) = self.last_resident
            && self.min_resident != Some(last_r)
        {
            apply_single_control(
                state,
                catalog,
                PendingControl::ResidentByteLimit(last_r),
                cleanup,
            );
        }
        if let (Some(min_e), Some(min_b)) = (self.min_cache_entries, self.min_cache_bytes) {
            apply_single_control(
                state,
                catalog,
                PendingControl::CacheLimits(min_e, min_b),
                cleanup,
            );
        }
        if let Some((last_e, last_b)) = self.last_cache
            && (self.min_cache_entries != Some(last_e) || self.min_cache_bytes != Some(last_b))
        {
            apply_single_control(
                state,
                catalog,
                PendingControl::CacheLimits(last_e, last_b),
                cleanup,
            );
        }
    }
}

#[derive(Default)]
struct PendingControls {
    clear_all: bool,
    resident_eviction: Option<ResidentEvictionPolicy>,
    /// Commutative limit segments separated by `TrimGentle` barriers (`segments[i]` runs before
    /// the `(i + 1)`-th `TrimGentle`). Capped at `MAX_GENTLE_BARRIERS + 1` because 64 halvings
    /// reduce any `usize` dynamic byte count to 0 and any selection count to `<= 1`.
    segments: Vec<LimitSegment>,
}

impl PendingControls {
    const MAX_GENTLE_BARRIERS: usize = 64;

    fn is_empty(&self) -> bool {
        !self.clear_all && self.resident_eviction.is_none() && self.segments.is_empty()
    }

    fn current_segment_mut(&mut self) -> &mut LimitSegment {
        if self.segments.is_empty() {
            self.segments.push(LimitSegment::default());
        }
        self.segments.last_mut().expect("segment exists")
    }

    fn push(&mut self, op: PendingControl) {
        match op {
            PendingControl::ResidentByteLimit(limit) => {
                let seg = self.current_segment_mut();
                seg.min_resident = Some(seg.min_resident.map_or(limit, |prev| prev.min(limit)));
                seg.last_resident = Some(limit);
            }
            PendingControl::ResidentEvictionPolicy(policy) => {
                self.resident_eviction = Some(policy);
            }
            PendingControl::CacheLimits(entries, bytes) => {
                let seg = self.current_segment_mut();
                seg.min_cache_entries = Some(
                    seg.min_cache_entries
                        .map_or(entries, |prev| prev.min(entries)),
                );
                seg.min_cache_bytes =
                    Some(seg.min_cache_bytes.map_or(bytes, |prev| prev.min(bytes)));
                seg.last_cache = Some((entries, bytes));
            }
            PendingControl::TrimGentle => {
                if self.clear_all {
                    // Caches are already cleared; a subsequent gentle trim is a no-op.
                    return;
                }
                if self.segments.is_empty() {
                    self.segments.push(LimitSegment::default());
                }
                if self.segments.len() <= Self::MAX_GENTLE_BARRIERS {
                    self.segments.push(LimitSegment::default());
                }
            }
            PendingControl::ClearAll => {
                let last_resident = self.segments.iter().rev().find_map(|seg| seg.last_resident);
                let last_cache = self.segments.iter().rev().find_map(|seg| seg.last_cache);
                self.clear_all = true;
                self.segments.clear();
                if last_resident.is_some() || last_cache.is_some() {
                    self.segments.push(LimitSegment {
                        min_resident: last_resident,
                        last_resident,
                        min_cache_entries: last_cache.map(|(e, _)| e),
                        min_cache_bytes: last_cache.map(|(_, b)| b),
                        last_cache,
                    });
                }
            }
        }
    }

    fn apply(self, state: &mut State, catalog: &Catalog) -> ControlCleanup {
        let mut cleanup = ControlCleanup::default();
        if let Some(policy) = self.resident_eviction {
            apply_single_control(
                state,
                catalog,
                PendingControl::ResidentEvictionPolicy(policy),
                &mut cleanup,
            );
        }
        if self.clear_all {
            apply_single_control(state, catalog, PendingControl::ClearAll, &mut cleanup);
        }
        for (idx, seg) in self.segments.into_iter().enumerate() {
            if idx > 0 {
                apply_single_control(state, catalog, PendingControl::TrimGentle, &mut cleanup);
            }
            seg.apply(state, catalog, &mut cleanup);
        }
        cleanup
    }
}

#[derive(Default)]
struct ControlCleanup {
    sources: Vec<admission::Sources>,
    selections: Vec<HashMap<SelectionKey, SelectionRecord>>,
    misses: Vec<HashMap<SelectionKey, MissRecord>>,
    pruned_explicit: Vec<HashMap<FaceKey, ResolvedFace>>,
    dropped_blobs: Vec<crate::FontData>,
    dropped_snapshots: Vec<Arc<[u8]>>,
    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(
            windows,
            target_vendor = "apple",
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd",
            target_os = "android"
        )
    ))]
    platform_trim: Option<(PlatformCatalog, bool)>,
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    open_files_trim: Option<(Arc<crate::io_pool::OpenFilePool>, bool)>,
}

impl ControlCleanup {
    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(
            windows,
            target_vendor = "apple",
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd",
            target_os = "android"
        )
    ))]
    fn record_platform_trim(&mut self, platform: &PlatformCatalog, aggressive: bool) {
        match &mut self.platform_trim {
            Some((_, prev_aggressive)) => *prev_aggressive |= aggressive,
            None => self.platform_trim = Some((platform.clone(), aggressive)),
        }
    }

    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    fn record_open_files_trim(
        &mut self,
        pool: Arc<crate::io_pool::OpenFilePool>,
        aggressive: bool,
    ) {
        match &mut self.open_files_trim {
            Some((_, prev_aggressive)) => *prev_aggressive |= aggressive,
            None => self.open_files_trim = Some((pool, aggressive)),
        }
    }

    fn finish(self) {
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            )
        ))]
        if let Some((platform, aggressive)) = self.platform_trim {
            platform.trim_caches(aggressive);
        }
        #[cfg(all(feature = "fs", not(target_family = "wasm")))]
        if let Some((pool, aggressive)) = self.open_files_trim {
            pool.trim(aggressive);
        }
        drop(self.selections);
        drop(self.misses);
        drop(self.pruned_explicit);
        drop(self.dropped_blobs);
        drop(self.dropped_snapshots);
        drop(self.sources);
    }
}

fn apply_single_control(
    state: &mut State,
    catalog: &Catalog,
    op: PendingControl,
    cleanup: &mut ControlCleanup,
) {
    match op {
        PendingControl::ResidentByteLimit(max_bytes) => {
            state.limits.max_bytes = max_bytes;
            if !state.pruned_explicit.is_empty()
                && (max_bytes < state.stats.resident_font_bytes
                    || state
                        .stats
                        .resident_font_bytes
                        .saturating_add(state.pruned_explicit_bytes())
                        > max_bytes)
            {
                cleanup
                    .pruned_explicit
                    .push(std::mem::take(&mut state.pruned_explicit));
            }
            state.evict_resident_into(catalog, max_bytes, Some(cleanup));
        }
        PendingControl::ResidentEvictionPolicy(policy) => {
            state.resident_eviction = policy;
        }
        PendingControl::CacheLimits(max_entries, max_bytes) => {
            state.limits.max_cache_entries = max_entries;
            state.limits.max_cache_bytes = max_bytes;
            state.evict_misses_to(max_entries, max_bytes);
        }
        PendingControl::TrimGentle => state.trim_caches_gentle(catalog, cleanup),
        PendingControl::ClearAll => state.clear_caches(catalog, cleanup),
    }
}

struct PublishedState {
    stats: RegistryStats,
    generation: u64,
    limits: FontLimits,
    resident_eviction: ResidentEvictionPolicy,
    active_operation: bool,
    pending_controls: PendingControls,
    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(
            windows,
            target_vendor = "apple",
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd",
            target_os = "android"
        )
    ))]
    platform: Option<PlatformCatalog>,
    state: State,
}

impl PublishedState {
    fn new(state: State) -> Mutex<Self> {
        Mutex::new(Self {
            stats: state.stats,
            generation: state.generation,
            limits: state.limits.clone(),
            resident_eviction: state.resident_eviction,
            active_operation: false,
            pending_controls: PendingControls::default(),
            #[cfg(all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    windows,
                    target_vendor = "apple",
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "freebsd",
                    target_os = "android"
                )
            ))]
            platform: state.platform.clone(),
            state,
        })
    }

    fn sync_from_state(&mut self) {
        self.stats = self.state.stats;
        self.generation = self.state.generation;
        self.limits = self.state.limits.clone();
        self.resident_eviction = self.state.resident_eviction;
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            )
        ))]
        {
            self.platform = self.state.platform.clone();
        }
    }
}

struct ActiveState<'a> {
    catalog: &'a Catalog,
    published: &'a Mutex<PublishedState>,
    state: State,
}

impl Drop for ActiveState<'_> {
    fn drop(&mut self) {
        loop {
            let pending = {
                let mut published = self
                    .published
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let pending = std::mem::take(&mut published.pending_controls);
                if pending.is_empty() {
                    let old_state =
                        std::mem::replace(&mut published.state, std::mem::take(&mut self.state));
                    published.sync_from_state();
                    published.active_operation = false;
                    drop(published);
                    drop(old_state);
                    break;
                }
                pending
            };
            // Drain pending controls, trim platform caches, and drop evicted font blobs
            // strictly outside `self.published.lock()`.
            pending.apply(&mut self.state, self.catalog).finish();
        }
    }
}

#[derive(Clone, Copy)]
struct MissRecord {
    own_bytes: usize,
    last_used: u64,
    #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
    recheck_native_absence: bool,
}

#[derive(Clone)]
struct PolicySharedDeps {
    stack: Option<Arc<FontQuery>>,
    face: Option<(FaceKey, bool)>,
}

#[derive(Clone)]
struct RetainedPolicyCharge {
    bytes: usize,
    deps: PolicySharedDeps,
}

#[derive(Clone)]
struct SelectionRecord {
    selected: FontMatch,
    own_bytes: usize,
    last_used: u64,
    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(
            windows,
            target_vendor = "apple",
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd",
            target_os = "android"
        )
    ))]
    used_host_explicit_policy: bool,
    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(
            windows,
            target_vendor = "apple",
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd",
            target_os = "android"
        )
    ))]
    used_platform_ranking: bool,
    policy_shared: Option<PolicySharedDeps>,
    #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
    origin: Option<coretext::NativeFace>,
}

impl SelectionRecord {
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    fn used_host_explicit_policy(&self) -> bool {
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            )
        ))]
        {
            self.used_host_explicit_policy
        }
        #[cfg(not(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            )
        )))]
        {
            false
        }
    }

    #[cfg(any(
        all(feature = "fs", not(target_family = "wasm")),
        all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            )
        )
    ))]
    fn used_platform_ranking(&self) -> bool {
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            )
        ))]
        {
            self.used_platform_ranking
        }
        #[cfg(not(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            )
        )))]
        {
            false
        }
    }
    fn native_origin_bytes(&self) -> usize {
        #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
        if let Some(origin) = &self.origin {
            return origin
                .diagnostic_path()
                .as_os_str()
                .len()
                .saturating_add(origin.family.len())
                .saturating_add(origin.post_script_name.len())
                .saturating_add(std::mem::size_of_val(origin.variations.as_slice()));
        }
        0
    }

    fn native_origin_size() -> usize {
        #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
        return size_of::<Option<coretext::NativeFace>>();
        #[cfg(not(all(feature = "platform-query", target_vendor = "apple")))]
        0
    }
}

struct Pending {
    record: SelectionRecord,
    #[cfg(any(
        all(feature = "system-scan", not(target_family = "wasm")),
        all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            )
        )
    ))]
    admission: Option<admission::Admission>,
}

impl Pending {
    fn matched(face: ResolvedFace, source: MatchSource, family_fallback_used: bool) -> Self {
        Self {
            record: SelectionRecord {
                selected: FontMatch {
                    face,
                    source,
                    family_fallback_used,
                    variation_match: None,
                },
                own_bytes: 0,
                last_used: 0,
                #[cfg(all(
                    feature = "platform-query",
                    not(target_family = "wasm"),
                    any(
                        windows,
                        target_vendor = "apple",
                        all(target_os = "linux", not(target_env = "ohos")),
                        target_os = "freebsd",
                        target_os = "android"
                    )
                ))]
                used_host_explicit_policy: false,
                #[cfg(all(
                    feature = "platform-query",
                    not(target_family = "wasm"),
                    any(
                        windows,
                        target_vendor = "apple",
                        all(target_os = "linux", not(target_env = "ohos")),
                        target_os = "freebsd",
                        target_os = "android"
                    )
                ))]
                used_platform_ranking: false,
                policy_shared: None,
                #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
                origin: None,
            },
            #[cfg(any(
                all(feature = "system-scan", not(target_family = "wasm")),
                all(
                    feature = "platform-query",
                    not(target_family = "wasm"),
                    any(
                        windows,
                        target_vendor = "apple",
                        all(target_os = "linux", not(target_env = "ohos")),
                        target_os = "freebsd",
                        target_os = "android"
                    )
                )
            ))]
            admission: None,
        }
    }

    #[allow(unused_mut)]
    fn eligible(mut self, request: &CandidateRequest<'_>) -> Option<Self> {
        let key = self.record.selected.face.instance_key();
        if !request.cluster.is_none_or(|cluster| {
            !cluster.excluded.contains(key)
                && cluster.base.is_none_or(|face| face.instance_key() != key)
        }) {
            return None;
        }
        #[cfg(feature = "cluster-fallback")]
        if let Some(fallback) = request.fallback {
            self.record.selected.variation_match =
                crate::coverage::cluster::variation_match_for_face(
                    &self.record.selected.face,
                    fallback,
                );
        }
        Some(self)
    }
}

#[derive(Clone, Copy)]
struct CandidateRequest<'a> {
    cluster: Option<ClusterQuery<'a>>,
    #[cfg(feature = "cluster-fallback")]
    fallback: Option<crate::query::GlyphFallback<'a>>,
    implicit: bool,
}

impl<'a> CandidateRequest<'a> {
    fn new(cluster: Option<ClusterQuery<'a>>, implicit: bool) -> Self {
        Self {
            cluster,
            #[cfg(feature = "cluster-fallback")]
            fallback: cluster.map(|query| query.glyph_fallback()),
            implicit,
        }
    }

    #[cfg(feature = "cluster-fallback")]
    fn with_exact_variation(mut self, require_exact_variation: bool) -> Self {
        if let Some(fallback) = self.fallback {
            self.fallback = Some(fallback.with_exact_variation(require_exact_variation));
        }
        self
    }

    fn with_implicit(mut self, implicit: bool) -> Self {
        self.implicit = implicit;
        self
    }

    fn supports(&self, face: &ResolvedFace) -> bool {
        self.supports_parsed(&face.metadata().classification, || face.parser_face())
    }

    fn supports_parsed<'font>(
        &self,
        classification: &crate::FontClassification,
        parse: impl FnOnce() -> Option<crate::sfnt::ParsedFace<'font>>,
    ) -> bool {
        #[cfg(not(feature = "cluster-fallback"))]
        {
            (!self.implicit || classification.allows_implicit_text())
                && self.cluster.is_none_or(|cluster| {
                    parse()
                        .zip(cluster.text.chars().next())
                        .is_some_and(|(face, ch)| crate::coverage::covers_character(&face, ch))
                })
        }
        #[cfg(feature = "cluster-fallback")]
        {
            let _ = classification;
            if !self.implicit && self.fallback.is_none() {
                return true;
            }
            parse().is_some_and(|face| {
                let table = |tag| face.table(tag);
                if self.implicit
                    && !crate::coverage::allows_font_tables(
                        table(b"head").unwrap_or_default(),
                        table(b"OS/2"),
                        table(b"cmap").unwrap_or_default(),
                        table(b"maxp").unwrap_or_default(),
                        self.fallback.map(|fallback| (fallback.text, fallback.rtl)),
                    )
                {
                    return false;
                }
                self.fallback
                    .is_none_or(|request| crate::coverage::cluster::may_shape(face, request))
            })
        }
    }
}

impl FontRegistry {
    pub fn new(catalog: Catalog) -> Self {
        let stats = catalog.stats();
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            )
        ))]
        let platform = catalog.platform().cloned();
        let limits = catalog.limits().clone();
        Self {
            catalog,
            default_materialize_options: MaterializeOptions::full_cached(),
            operation: OperationLock::new(),
            state: PublishedState::new(State {
                limits,
                generation: 1,
                stats: RegistryStats {
                    input_files: stats.input_files,
                    input_bytes: stats.input_bytes,
                    admitted_faces: stats.initial_faces,
                    resident_font_bytes: stats.initial_resident_bytes,
                    unique_resident_font_bytes: stats.initial_resident_bytes,
                    ..RegistryStats::default()
                },
                #[cfg(all(
                    feature = "platform-query",
                    not(target_family = "wasm"),
                    any(
                        windows,
                        target_vendor = "apple",
                        all(target_os = "linux", not(target_env = "ohos")),
                        target_os = "freebsd",
                        target_os = "android"
                    )
                ))]
                platform,
                ..State::default()
            }),
        }
    }

    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    /// Sets the default [`MaterializeOptions`] (table filter and [`crate::BitmapStrikeFilter`])
    /// applied when resolving and admitting faces through [`Self::resolve`],
    /// [`Self::resolve_with_policy`], [`Self::resolve_fallback`],
    /// [`Self::resolve_fallback_with_policy`], [`Self::resolve_post_script_name`], and
    /// [`Self::admit`].
    ///
    /// Defaults to [`MaterializeOptions::full_cached`]. When configured with a stripping filter
    /// (such as [`TableSnapshotFilter::ExternalOutlines`]) or bitmap strike pruning (such as
    /// [`MaterializeOptions::with_target_bitmap_ppem`]), oversized multi-strike bitmap fonts or
    /// CJK collections are streamed and pruned before charging [`FontLimits::max_bytes`].
    pub fn with_default_materialize_options(mut self, options: MaterializeOptions) -> Self {
        self.default_materialize_options = options;
        self
    }

    /// Returns the default [`MaterializeOptions`] applied to registry resolutions and admissions.
    pub fn default_materialize_options(&self) -> &MaterializeOptions {
        &self.default_materialize_options
    }

    /// Returns the effective runtime resource ceilings for this registry.
    pub fn limits(&self) -> FontLimits {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .limits
            .clone()
    }

    /// Non-blocking maintenance entry point: if no registry operation holds `OperationLock`,
    /// acquires it without blocking and runs the control (plus evicted blob drops and platform
    /// cache trims) outside `self.state.lock()`. When an operation is in progress on this or
    /// another thread, enqueues into `pending_controls` immediately so caller/UI threads never
    /// stall waiting for an active query or admission; `ActiveState::drop` drains and applies it.
    fn apply_or_queue_control(&self, op: PendingControl) {
        if let Ok(Some(_operation)) = self.operation.try_acquire() {
            let (mut state, pending) = {
                let mut published = self
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                published.active_operation = true;
                (
                    std::mem::take(&mut published.state),
                    std::mem::take(&mut published.pending_controls),
                )
            };
            if !pending.is_empty() {
                pending.apply(&mut state, &self.catalog).finish();
            }
            let mut active = ActiveState {
                catalog: &self.catalog,
                published: &self.state,
                state,
            };
            let mut cleanup = ControlCleanup::default();
            apply_single_control(&mut active.state, &self.catalog, op, &mut cleanup);
            cleanup.finish();
            return;
        }
        let cleanup = {
            let mut published = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if published.active_operation {
                match op {
                    PendingControl::ResidentByteLimit(max_bytes) => {
                        published.limits.max_bytes = max_bytes;
                    }
                    PendingControl::ResidentEvictionPolicy(policy) => {
                        published.resident_eviction = policy;
                    }
                    PendingControl::CacheLimits(max_entries, max_bytes) => {
                        published.limits.max_cache_entries = max_entries;
                        published.limits.max_cache_bytes = max_bytes;
                    }
                    PendingControl::TrimGentle | PendingControl::ClearAll => {}
                }
                published.pending_controls.push(op);
                None
            } else {
                // `OperationLock` is held in the sub-microsecond window before `active_operation`
                // flips true or after `ActiveState::drop` returned `state`: apply directly and
                // defer evicted blob drops and platform cache trims until after releasing the lock.
                let mut cleanup = ControlCleanup::default();
                apply_single_control(&mut published.state, &self.catalog, op, &mut cleanup);
                published.sync_from_state();
                Some(cleanup)
            }
        };
        if let Some(cleanup) = cleanup {
            cleanup.finish();
        }
    }

    /// Configures the automatic LRU eviction policy applied when admitting a dynamic font
    /// snapshot would exceed [`FontLimits::max_bytes`] ([`ResourceKind::ResidentBytes`]).
    pub fn with_resident_eviction_policy(self, policy: ResidentEvictionPolicy) -> Self {
        self.set_resident_eviction_policy(policy);
        self
    }

    /// Returns the active [`ResidentEvictionPolicy`] for this registry.
    pub fn resident_eviction_policy(&self) -> ResidentEvictionPolicy {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .resident_eviction
    }

    /// Updates the [`ResidentEvictionPolicy`] applied on future dynamic font admissions.
    ///
    /// When set to [`ResidentEvictionPolicy::EvictLru`], admitting a dynamic font snapshot whose
    /// bytes would push `resident_font_bytes` over `max_bytes` automatically evicts the
    /// least-recently-used dynamically admitted sources (and pinned selections referencing them)
    /// to make room instead of immediately returning `Error::Limit(ResourceKind::ResidentBytes)`.
    /// Immutable explicit [`Catalog`] sources are never evicted; if the incoming snapshot plus
    /// immutable catalog sources still exceeds `max_bytes`, admission fails with `ResidentBytes`
    /// without evicting existing resident caches.
    pub fn set_resident_eviction_policy(&self, policy: ResidentEvictionPolicy) {
        self.apply_or_queue_control(PendingControl::ResidentEvictionPolicy(policy));
    }

    pub fn set_resident_byte_limit(&self, max_bytes: usize) {
        self.apply_or_queue_control(PendingControl::ResidentByteLimit(max_bytes));
    }

    /// Updates the runtime negative-lookup (miss) cache ceilings (`max_cache_entries` and
    /// `max_cache_bytes`) and immediately evicts the least-recently-used cached misses to fit.
    pub fn set_cache_limits(&self, max_entries: usize, max_bytes: usize) {
        self.apply_or_queue_control(PendingControl::CacheLimits(max_entries, max_bytes));
    }

    /// Releases cached font bytes and lookup caches in response to memory pressure while retaining
    /// the lightweight [`Catalog`] metadata directory and leaving caller-held [`ResolvedFace`]
    /// handles unaffected.
    ///
    /// When `aggressive` is `false`, clears the miss cache and evicts the least-recently-used
    /// dynamically admitted font sources and selection pins down to half of their current usage.
    /// When `aggressive` is `true`, clears all dynamically admitted font bytes, selection pins,
    /// miss entries, and native lookup generations (identical to [`Self::clear_caches`]).
    pub fn trim_caches(&self, aggressive: bool) {
        self.apply_or_queue_control(if aggressive {
            PendingControl::ClearAll
        } else {
            PendingControl::TrimGentle
        });
    }

    /// Evicts all dynamically admitted font byte caches, pinned selections, and miss entries
    /// while preserving the backing [`Catalog`] metadata.
    pub fn clear_caches(&self) {
        self.trim_caches(true);
    }

    /// Returns the number of distinct disk font file descriptors currently held open in the
    /// backing catalog's bounded open-file pool. Always `0` without `fs` or on WebAssembly.
    pub fn open_file_count(&self) -> usize {
        self.catalog.open_file_count()
    }

    pub fn stats(&self) -> RegistryStats {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .stats
    }

    /// Monotonically increasing generation counter for this registry's font inventory and lookup
    /// caches.
    ///
    /// Downstream consumers can key negative ("not found") and family-resolution caches by
    /// `generation()`. The counter starts at `1` and increments whenever
    /// [`Self::refresh_platform`], [`Self::invalidate_path`], [`Self::refresh_path`], or
    /// [`Self::clear_caches`] invalidates cached lookup state.
    pub fn generation(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .generation
    }

    pub fn admitted_face_count(&self) -> usize {
        self.stats().admitted_faces
    }

    pub fn resident_font_bytes(&self) -> usize {
        self.stats().resident_font_bytes
    }

    /// Starts an independent operation with the same catalog and no lazy admissions.
    pub fn for_operation(&self) -> Self {
        let mut registry = Self::new(self.catalog.clone());
        registry.default_materialize_options = self.default_materialize_options.clone();
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            )
        ))]
        let (parent_limits, parent_eviction, parent_generation, parent_platform) = {
            let guard = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            (
                guard.limits.clone(),
                guard.resident_eviction,
                guard.generation,
                guard.platform.as_ref().map(PlatformCatalog::for_operation),
            )
        };
        #[cfg(not(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            )
        )))]
        let (parent_limits, parent_eviction, parent_generation) = {
            let guard = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            (
                guard.limits.clone(),
                guard.resident_eviction,
                guard.generation,
            )
        };
        {
            let mut dst = registry
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            dst.limits = parent_limits.clone();
            dst.state.limits = parent_limits;
            dst.resident_eviction = parent_eviction;
            dst.state.resident_eviction = parent_eviction;
            dst.generation = parent_generation;
            dst.state.generation = parent_generation;
            #[cfg(all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    windows,
                    target_vendor = "apple",
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "freebsd",
                    target_os = "android"
                )
            ))]
            {
                dst.platform = parent_platform.clone();
                dst.state.platform = parent_platform;
            }
        }
        registry
    }

    /// Copies this operation's admissions and selections, sharing their immutable bytes.
    /// Future admissions and selection records belong only to the registry making them.
    pub fn fork_snapshot(&self) -> Result<Self, Error> {
        self.fork_snapshot_with(&NoopCheckpoint)
    }

    /// Checks the active host policy under the same gate as selection and admission.
    pub fn fork_snapshot_with(&self, control: &dyn Checkpoint) -> Result<Self, Error> {
        control.check(Stage::Load)?;
        self.with_state_cancellable(Some((control, Stage::Load)), |state| {
            control.check(Stage::Load)?;
            Ok(Self {
                catalog: self.catalog.clone(),
                default_materialize_options: self.default_materialize_options.clone(),
                operation: OperationLock::new(),
                state: PublishedState::new(state.clone()),
            })
        })
    }

    /// Checks the attached native font service for OS-level font installation or removal without
    /// requiring a specific file path.
    ///
    /// When changes are detected, clears negative lookup caches (`misses`), drops cached query
    /// pins so newly installed fonts become visible immediately, prunes only warm admitted files
    /// whose on-disk metadata changed or vanished, preserves unchanged warm admitted font bytes,
    /// and monotonically increments [`Self::generation`].
    ///
    /// Returns `Ok(true)` if the platform font service or any warm admitted file changed, or
    /// `Ok(false)` when unchanged or when no native `PlatformCatalog` is attached.
    pub fn refresh_platform(&self, control: &dyn Checkpoint) -> Result<bool, Error> {
        control.check(Stage::Admission)?;
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            )
        ))]
        {
            self.with_state_cancellable(Some((control, Stage::Admission)), |state| {
                control.check(Stage::Admission)?;
                let Some(platform) = state.platform.clone() else {
                    return Ok(false);
                };
                #[cfg_attr(not(target_vendor = "apple"), allow(unused_mut))]
                let (next_platform, mut platform_changed) = platform.refreshed(control)?;
                #[cfg(target_vendor = "apple")]
                let mut reappeared_miss = false;
                #[cfg(target_vendor = "apple")]
                if !platform_changed && !state.misses.is_empty() {
                    let mut missed_families: Vec<&str> = Vec::new();
                    let mut missed_post_scripts: Vec<&str> = Vec::new();
                    for (key, record) in &state.misses {
                        if !record.recheck_native_absence {
                            continue;
                        }
                        match key {
                            SelectionKey::Primary(query) => {
                                for fam in &query.families {
                                    if let FamilyName::Named(name) = fam {
                                        missed_families.push(name.as_str());
                                    }
                                }
                            }
                            SelectionKey::PostScript(ps) => {
                                missed_post_scripts.push(ps.as_ref());
                            }
                            SelectionKey::Fallback { .. } => {}
                        }
                    }
                    if (!missed_families.is_empty() || !missed_post_scripts.is_empty())
                        && platform.family_or_post_script_reappeared(
                            missed_families,
                            missed_post_scripts,
                            control,
                        )?
                    {
                        platform_changed = true;
                        reappeared_miss = true;
                    }
                }
                let has_changed_files = state.sources.has_changed_files()
                    || state
                        .sources
                        .snapshot_cache
                        .keys()
                        .any(location::SnapshotKey::changed);
                if !platform_changed && !has_changed_files {
                    return Ok(false);
                }
                let next_platform = {
                    #[cfg(target_vendor = "apple")]
                    let need_invalidate = !platform_changed || reappeared_miss;
                    #[cfg(not(target_vendor = "apple"))]
                    let need_invalidate = !platform_changed;
                    if !need_invalidate {
                        next_platform
                    } else {
                        // Files changed on disk (or a Core Text miss reappeared under an identical
                        // inventory stamp): run a cooperatively cancellable cache reload BEFORE
                        // pruning warm files or clearing selections so `Error::Aborted` leaves
                        // registry state intact.
                        platform.invalidate_caches_with_control(Some(control))?
                    }
                };
                let files_changed = state
                    .sources
                    .prune_changed_files(&mut state.stats, &self.catalog);
                let removed = state.sources.remove_snapshots(
                    &self.catalog,
                    &mut state.stats,
                    |key, entry| key.changed() || (platform_changed && entry.platform),
                );
                if !platform_changed && !files_changed && !removed {
                    return Ok(false);
                }
                state.location_owner = Arc::default();
                state.platform = Some(next_platform);
                #[cfg(target_vendor = "apple")]
                state.sources.clear_registered();
                state.clear_misses();
                state.retain_selections(|_, _| false);
                state.bump_generation();
                Ok(true)
            })
        }
        #[cfg(not(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            )
        )))]
        {
            let _ = control;
            Ok(false)
        }
    }

    /// Evicts cached admissions, selections, misses, and native lookup generations referencing
    /// `path` so subsequent queries re-read updated bytes from disk.
    ///
    /// Returns `true` if any cached entry or native platform generation was refreshed. When this
    /// registry is backed by scanned or explicit file entries in [`Catalog`], prefer
    /// [`Self::refresh_path`] to update the catalog metadata alongside the registry state.
    #[cfg(not(target_family = "wasm"))]
    pub fn invalidate_path(&self, path: &Path) -> Result<bool, Error> {
        #[cfg(feature = "fs")]
        self.catalog.0.open_files.invalidate_path(path);
        self.with_state_cancellable(None, |state| {
            #[allow(unused_mut)]
            let mut changed = state.invalidate_paths(&self.catalog, path);
            #[cfg(all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    windows,
                    target_vendor = "apple",
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "freebsd",
                    target_os = "android"
                )
            ))]
            if let Some(platform) = state.platform.as_ref() {
                state.platform = Some(platform.reset_for_invalidation());
                // Resetting native discovery can change platform candidate ranking (for example,
                // installing `A` can outrank a previously pinned `[A, B] -> B` selection), but
                // exact local catalog PostScript matches always take strict precedence over native
                // lookup and were already filtered against `path` by `invalidate_paths`.
                let catalog = &self.catalog;
                state.retain_selections(|key, record| {
                    if record.selected.source == MatchSource::Platform
                        || record.used_platform_ranking()
                    {
                        return false;
                    }
                    let SelectionKey::PostScript(name) = key else {
                        return false;
                    };
                    catalog.face_by_post_script_name(name).is_some_and(|face| {
                        let expected_source = if face.initial_face().is_some() {
                            MatchSource::Explicit
                        } else {
                            MatchSource::SystemScan
                        };
                        record.selected.source == expected_source
                            && face.face_index() == record.selected.face.face_index()
                            && face.provenance() == record.selected.face.provenance()
                    })
                });
                changed = true;
            }
            if changed {
                state.bump_generation();
            }
            Ok(changed)
        })
    }

    /// Re-indexes `path` in the backing [`Catalog`] and returns an updated registry that retains
    /// untouched admitted font bytes while dropping stale selections and misses affected by `path`.
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    pub fn refresh_path(&self, path: &Path, control: &dyn Checkpoint) -> Result<Self, Error> {
        control.check(Stage::Admission)?;
        let old_catalog_stats = self.catalog.stats();
        let old_fingerprint = self.catalog.fingerprint();
        let (catalog, lazy_scanned_reprobed) = self.catalog.refresh_path_detailed(path, control)?;
        let new_catalog_stats = catalog.stats();
        let catalog_changed = catalog.fingerprint() != old_fingerprint;
        let provenance_changed = self.catalog.face_count() != catalog.face_count()
            || self
                .catalog
                .faces()
                .zip(catalog.faces())
                .any(|(old, new)| old.provenance() != new.provenance());
        let old_identities = self.catalog.path_identities();
        let new_identities = catalog.path_identities();
        let mut invalidated_catalog_paths: Vec<&Path> = vec![path];
        for (old_path, old_id) in &old_identities {
            if new_identities.get(old_path) != Some(old_id) {
                invalidated_catalog_paths.push(old_path);
            }
        }
        self.with_state_cancellable(Some((control, Stage::Admission)), |state| {
            control.check(Stage::Admission)?;
            let mut next = state.clone();
            #[allow(unused_mut)]
            let mut batch_paths: Vec<&Path> = invalidated_catalog_paths.clone();
            #[cfg(any(
                all(feature = "system-scan", not(target_family = "wasm")),
                all(
                    feature = "platform-query",
                    not(target_family = "wasm"),
                    any(
                        windows,
                        target_vendor = "apple",
                        all(target_os = "linux", not(target_env = "ohos")),
                        target_os = "freebsd",
                        target_os = "android"
                    )
                )
            ))]
            for (idx, (new_path, new_id)) in new_identities.iter().enumerate() {
                if idx % 64 == 0 {
                    control.check(Stage::Admission)?;
                }
                let newly_explicit = !new_id.explicit.is_empty()
                    && old_identities
                        .get(new_path)
                        .is_none_or(|old| old.explicit.is_empty());
                if newly_explicit && next.sources.has_snapshot_for_path(new_path) {
                    // Explicit catalog registration now owns file/face/byte charges for this
                    // path; evict any superseded dynamic snapshot before `reconcile_catalog` so
                    // tight budgets never double-charge the same physical font.
                    batch_paths.push(new_path);
                } else if !old_identities.contains_key(new_path)
                    && next
                        .sources
                        .snapshot_mismatches_catalog_identity(new_path, new_id, control)?
                {
                    batch_paths.push(new_path);
                }
            }
            next.invalidate_paths_batch(&self.catalog, &batch_paths, Some(control))?;
            control.check(Stage::Admission)?;
            let has_native_queries = next.has_native_queries();
            if catalog_changed || provenance_changed || lazy_scanned_reprobed || has_native_queries
            {
                // Evict selections whose candidate set, priority, provenance, lazy full-file
                // identity, or native platform backing could have changed while preserving
                // provably unaffected explicit/scanned named-family and PostScript selections
                // (preserving the 0.3.0 refresh contract).
                // Memoize per-family catalog comparisons and honor cooperative cancellation.
                let mut family_unchanged: HashMap<unicase::UniCase<&str>, bool> = HashMap::new();
                let mut evict_keys: HashSet<SelectionKey> = HashSet::new();
                for (idx, (key, record)) in next.selections.iter().enumerate() {
                    if idx.is_multiple_of(64) {
                        control.check(Stage::Admission)?;
                    }
                    if !selection_survives_catalog_refresh(
                        key,
                        record,
                        &self.catalog,
                        &catalog,
                        catalog_changed,
                        provenance_changed,
                        lazy_scanned_reprobed,
                        has_native_queries,
                        &mut family_unchanged,
                        control,
                    )? {
                        evict_keys.insert(key.clone());
                    }
                }
                if !evict_keys.is_empty() {
                    next.retain_selections(|key, _| !evict_keys.contains(key));
                }
            }
            next.stats.input_files = new_catalog_stats.input_files;
            next.stats.input_bytes = new_catalog_stats.input_bytes;
            next.stats.admitted_faces = next
                .stats
                .admitted_faces
                .saturating_sub(old_catalog_stats.initial_faces)
                .saturating_add(new_catalog_stats.initial_faces);
            #[cfg(any(
                all(feature = "system-scan", not(target_family = "wasm")),
                all(
                    feature = "platform-query",
                    not(target_family = "wasm"),
                    any(
                        windows,
                        target_vendor = "apple",
                        all(target_os = "linux", not(target_env = "ohos")),
                        target_os = "freebsd",
                        target_os = "android"
                    )
                )
            ))]
            {
                next.sources
                    .reconcile_catalog_state(&catalog, &mut next.stats);
                if next.resident_eviction == ResidentEvictionPolicy::EvictLru
                    && next.stats.resident_font_bytes > next.limits.max_bytes
                    && catalog.stats().initial_resident_bytes <= next.limits.max_bytes
                {
                    next.evict_resident_to(&catalog, next.limits.max_bytes);
                }
                next.sources
                    .check_catalog_limits(&next.limits, &next.stats)?;
            }
            #[cfg(not(any(
                all(feature = "system-scan", not(target_family = "wasm")),
                all(
                    feature = "platform-query",
                    not(target_family = "wasm"),
                    any(
                        windows,
                        target_vendor = "apple",
                        all(target_os = "linux", not(target_env = "ohos")),
                        target_os = "freebsd",
                        target_os = "android"
                    )
                )
            )))]
            {
                next.sources.recount_snapshots(&catalog, &mut next.stats);
                if next.resident_eviction == ResidentEvictionPolicy::EvictLru {
                    next.evict_resident_to(&catalog, next.limits.max_bytes);
                }
                check_limit(
                    ResourceKind::Files,
                    next.stats.input_files,
                    next.limits.max_files,
                )?;
                check_limit(
                    ResourceKind::FontFaces,
                    next.stats.admitted_faces,
                    next.limits.max_faces,
                )?;
                check_limit(
                    ResourceKind::ResidentBytes,
                    next.stats.resident_font_bytes,
                    next.limits.max_bytes,
                )?;
            }
            #[cfg(all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    windows,
                    target_vendor = "apple",
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "freebsd",
                    target_os = "android"
                )
            ))]
            {
                next.platform = next
                    .platform
                    .as_ref()
                    .map(|platform| platform.reset_for_invalidation_with_control(Some(control)))
                    .transpose()?;
            }
            control.check(Stage::Admission)?;
            next.pruned_explicit.clear();
            next.bump_generation();
            Ok(Self {
                catalog: catalog.clone(),
                default_materialize_options: self.default_materialize_options.clone(),
                operation: OperationLock::new(),
                state: PublishedState::new(next),
            })
        })
    }

    /// Invalidates cached misses, pinned selections, and platform lookup state for a single
    /// `family` (case-insensitively) without clearing unrelated cached families or evicting
    /// unrelated resident font bytes.
    ///
    /// Designed for targeted post-download refreshes (for example right after an OS completes
    /// downloading an on-demand `FaceAvailability::Downloadable` family) so subsequent lookups
    /// immediately observe the new family while keeping the rest of the hot registry warm.
    pub fn refresh_family(&self, family: &str, control: &dyn Checkpoint) -> Result<(), Error> {
        control.check(Stage::Admission)?;
        if family.is_empty() {
            return Ok(());
        }
        self.check_query(family.len())?;
        self.with_state_cancellable(Some((control, Stage::Admission)), |state| {
            control.check(Stage::Admission)?;
            let mut changed =
                state.retain_misses(|key| !miss_invalidated_by_family_refresh(key, family));
            changed |= state.retain_selections(|key, record| {
                !selection_key_references_family(key, family)
                    && !record.selected.face.metadata().matches_family(family)
            });
            #[cfg(all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    windows,
                    target_vendor = "apple",
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "freebsd",
                    target_os = "android"
                )
            ))]
            if let Some(platform) = state.platform.clone() {
                platform.refresh_family(family, control)?;
                changed = true;
            }
            if changed {
                state.bump_generation();
            }
            Ok(())
        })
    }

    /// Resolves a face by its exact OpenType PostScript name (`name` ID 6) without falling back
    /// to a directory scan on misses.
    pub fn resolve_post_script_name(
        &self,
        post_script_name: &str,
        control: &dyn Checkpoint,
    ) -> Result<Option<FontMatch>, Error> {
        self.resolve_post_script(post_script_name, control, None)
    }

    /// Resolves an exact PostScript name using the host's selection byte accounting policy.
    pub fn resolve_post_script_name_with_policy(
        &self,
        post_script_name: &str,
        control: &dyn Checkpoint,
        policy: &dyn HostSelectionPolicy,
    ) -> Result<Option<FontMatch>, Error> {
        self.resolve_post_script(post_script_name, control, Some(policy))
    }

    fn resolve_post_script(
        &self,
        post_script_name: &str,
        control: &dyn Checkpoint,
        policy: Option<&dyn HostSelectionPolicy>,
    ) -> Result<Option<FontMatch>, Error> {
        control.check(Stage::Query)?;
        if post_script_name.is_empty() {
            return Ok(None);
        }
        self.check_query(post_script_name.len())?;
        let offered_native = std::cell::Cell::new(false);
        self.select(
            SelectionKey::PostScript(post_script_name.into()),
            Stage::Query,
            control,
            policy,
            |state| self.post_script(state, post_script_name, control, Some(&offered_native)),
            &offered_native,
        )
    }

    /// Enumerates lightweight native face metadata installed under `family` from the attached
    /// platform service without reading full font files.
    #[cfg(feature = "platform-query")]
    pub fn platform_family_faces(
        &self,
        family: &str,
        control: &dyn Checkpoint,
    ) -> Result<Vec<crate::PlatformFaceInfo>, Error> {
        control.check(Stage::Query)?;
        if family.is_empty() {
            return Ok(Vec::new());
        }
        self.check_query(family.len())?;
        #[cfg(all(
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            )
        ))]
        return self.with_state_cancellable(Some((control, Stage::Query)), |state| {
            let Some(platform) = state.platform.clone() else {
                return Ok(Vec::new());
            };
            let limits = state.limits.clone();
            platform.family_faces_with_limits(
                family,
                &limits,
                &mut state.stats.preflight_bytes,
                control,
            )
        });
        #[cfg(not(all(
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            )
        )))]
        Ok(Vec::new())
    }

    /// Enumerates lightweight metadata for both local and OS-downloadable faces under `family`
    /// without triggering auto-activation, on-demand font downloads, or full-file reads.
    #[cfg(feature = "platform-query")]
    pub fn platform_family_faces_with_availability(
        &self,
        family: &str,
        control: &dyn Checkpoint,
    ) -> Result<Vec<crate::AvailablePlatformFace>, Error> {
        control.check(Stage::Query)?;
        if family.is_empty() {
            return Ok(Vec::new());
        }
        self.check_query(family.len())?;
        #[cfg(all(
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            )
        ))]
        return self.with_state_cancellable(Some((control, Stage::Query)), |state| {
            let Some(platform) = state.platform.clone() else {
                return Ok(Vec::new());
            };
            let limits = state.limits.clone();
            platform.family_faces_with_availability_limits(
                family,
                &limits,
                &mut state.stats.preflight_bytes,
                control,
            )
        });
        #[cfg(not(all(
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            )
        )))]
        Ok(Vec::new())
    }

    /// Resolves a preferred family and pins the selected instance for this operation.
    pub fn resolve(
        &self,
        query: &FontQuery,
        control: &dyn Checkpoint,
    ) -> Result<Option<FontMatch>, Error> {
        self.resolve_primary(query, control, None)
    }

    /// Resolves using an adapter's explicit matching and selection byte accounting.
    /// A face admitted during selection remains resident if the host pin exceeds its quota.
    pub fn resolve_with_policy(
        &self,
        query: &FontQuery,
        control: &dyn Checkpoint,
        policy: &dyn HostSelectionPolicy,
    ) -> Result<Option<FontMatch>, Error> {
        self.resolve_primary(query, control, Some(policy))
    }

    fn resolve_primary(
        &self,
        query: &FontQuery,
        control: &dyn Checkpoint,
        policy: Option<&dyn HostSelectionPolicy>,
    ) -> Result<Option<FontMatch>, Error> {
        control.check(Stage::Query)?;
        self.check_query(query.heap_bytes())?;
        let offered_native = std::cell::Cell::new(false);
        self.select(
            SelectionKey::Primary(Arc::new(query.clone())),
            Stage::Query,
            control,
            policy,
            |state| self.primary(state, query, control, policy, Some(&offered_native)),
            &offered_native,
        )
    }

    /// Selects an alternative instance for a caller-segmented cluster.
    /// Without `cluster-fallback`, only single-scalar requests are supported.
    pub fn resolve_fallback(
        &self,
        query: &ClusterQuery<'_>,
        control: &dyn Checkpoint,
    ) -> Result<Option<FontMatch>, Error> {
        self.resolve_cluster(query, control, None)
    }

    /// Resolves fallback using the same adapter policy as [`Self::resolve_with_policy`].
    pub fn resolve_fallback_with_policy(
        &self,
        query: &ClusterQuery<'_>,
        control: &dyn Checkpoint,
        policy: &dyn HostSelectionPolicy,
    ) -> Result<Option<FontMatch>, Error> {
        self.resolve_cluster(query, control, Some(policy))
    }

    fn resolve_cluster(
        &self,
        query: &ClusterQuery<'_>,
        control: &dyn Checkpoint,
        policy: Option<&dyn HostSelectionPolicy>,
    ) -> Result<Option<FontMatch>, Error> {
        control.check(Stage::Fallback)?;
        if query.text.is_empty() {
            return Ok(None);
        }
        #[cfg(not(feature = "cluster-fallback"))]
        if query.text.chars().nth(1).is_some() {
            return Err(Error::InvalidQuery(
                "enable cluster-fallback to resolve multi-scalar clusters",
            ));
        }
        self.check_cluster_size(query)?;
        let key = SelectionKey::Fallback {
            font: query.font.map(|font| Arc::new(font.clone())),
            text: query.text.into(),
            language: query.language.map(Into::into),
            direction: query.direction,
            base: query.base.map(|face| face.instance_key().clone()),
            excluded: query.excluded.to_vec(),
        };
        let offered_native = std::cell::Cell::new(true);
        self.select(
            key,
            Stage::Fallback,
            control,
            policy,
            |state| self.fallback(state, *query, control, policy),
            &offered_native,
        )
    }

    /// Admits this catalog candidate exactly, bypassing family ranking. Hosts can use
    /// this with [`Catalog::faces`] to apply their own policy. Exact admission does not
    /// create a query selection record, but it shares the same source and byte budgets.
    pub fn admit(
        &self,
        candidate: CatalogFace<'_>,
        control: &dyn Checkpoint,
    ) -> Result<ResolvedFace, Error> {
        self.admit_candidate(
            candidate,
            &CandidateRequest::new(None, false),
            Stage::Load,
            control,
        )?
        .map(|selected| selected.face)
        .ok_or(Error::State("catalog candidate could not be admitted"))
    }

    /// Admits a candidate only if it is eligible for implicit fallback of this cluster.
    /// Like [`Self::admit`], this bypasses ranking and does not pin a query selection.
    #[cfg(feature = "cluster-fallback")]
    pub fn admit_for_cluster(
        &self,
        candidate: CatalogFace<'_>,
        query: &ClusterQuery<'_>,
        control: &dyn Checkpoint,
    ) -> Result<Option<FontMatch>, Error> {
        control.check(Stage::Fallback)?;
        self.check_cluster_size(query)?;
        if query.text.is_empty() {
            return Ok(None);
        }
        self.admit_candidate(
            candidate,
            &CandidateRequest::new(Some(*query), true),
            Stage::Fallback,
            control,
        )
    }

    fn admit_candidate(
        &self,
        candidate: CatalogFace<'_>,
        request: &CandidateRequest<'_>,
        stage: Stage,
        control: &dyn Checkpoint,
    ) -> Result<Option<FontMatch>, Error> {
        control.check(stage)?;
        if !Arc::ptr_eq(&self.catalog.0, &candidate.catalog.0) {
            return Err(Error::InvalidQuery(
                "font candidate belongs to another catalog",
            ));
        }
        self.with_state_cancellable(Some((control, stage)), |state| {
            let selected = self.prepare_static(state, candidate, request, false, control)?;
            control.check(stage)?;
            Ok(selected.map(|selected| state.publish(&self.catalog, selected).selected))
        })
    }

    #[cfg(test)]
    fn with_state<T>(&self, run: impl FnOnce(&mut State) -> Result<T, Error>) -> Result<T, Error> {
        self.with_state_cancellable(None, run)
    }

    fn with_state_cancellable<T>(
        &self,
        control: Option<(&dyn Checkpoint, Stage)>,
        run: impl FnOnce(&mut State) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let _operation = self.operation.acquire(control)?;
        // The operation owns the mutable state until publication. Keep the counters available
        // to readers while file and platform work calls the host's checkpoints.
        let (mut state, pending) = {
            let mut published = self
                .state
                .lock()
                .map_err(|_| Error::State("font registry state is poisoned"))?;
            published.active_operation = true;
            (
                std::mem::take(&mut published.state),
                std::mem::take(&mut published.pending_controls),
            )
        };
        if !pending.is_empty() {
            pending.apply(&mut state, &self.catalog).finish();
        }
        let mut active = ActiveState {
            catalog: &self.catalog,
            published: &self.state,
            state,
        };
        run(&mut active.state)
    }

    fn check_query(&self, bytes: usize) -> Result<(), Error> {
        check_limit(
            ResourceKind::QueryBytes,
            bytes,
            self.catalog.limits().max_query_bytes,
        )
    }

    fn check_cluster_size(&self, query: &ClusterQuery<'_>) -> Result<(), Error> {
        let mut bytes = query
            .text
            .len()
            .saturating_add(query.language.map_or(0, str::len))
            .saturating_add(query.font.map_or(0, FontQuery::heap_bytes))
            .saturating_add(std::mem::size_of_val(query.excluded));
        self.check_query(bytes)?;
        for key in query.excluded {
            bytes = bytes.saturating_add(key.heap_bytes());
        }
        if let Some(base) = query.base {
            bytes = bytes.saturating_add(base.instance_key().heap_bytes());
        }
        self.check_query(bytes)
    }

    fn select(
        &self,
        key: SelectionKey,
        stage: Stage,
        control: &dyn Checkpoint,
        policy: Option<&dyn HostSelectionPolicy>,
        prepare: impl FnOnce(&mut State) -> Result<Option<Pending>, Error>,
        offered_native: &std::cell::Cell<bool>,
    ) -> Result<Option<FontMatch>, Error> {
        let mut key = key;
        self.with_state_cancellable(Some((control, stage)), |state| {
            control.check(stage)?;
            if let Some(selected) = state.touch_selection(&key) {
                return Ok(Some(selected));
            }
            if state.touch_miss(&key) {
                return Ok(None);
            }
            let outcome = prepare(state);
            if !matches!(outcome, Err(Error::Aborted(_))) {
                control.check(stage)?;
            }
            let pending = outcome?;
            let limits = state.limits.clone();
            let stack_arc = if let Some(font) = key.font() {
                if let Some(interned) = state.authored_stacks.get(font) {
                    *font = Arc::clone(interned);
                }
                Some(Arc::clone(font))
            } else {
                None
            };
            let Some(mut pending) = pending else {
                let own_bytes = key.heap_bytes().saturating_add(size_of::<SelectionKey>());
                let is_new_miss_stack = stack_arc
                    .as_ref()
                    .is_some_and(|font| !state.miss_stacks.contains_key(font));
                let stack_bytes = if is_new_miss_stack {
                    stack_arc.as_ref().map_or(0, |font| {
                        size_of::<FontQuery>().saturating_add(font.heap_bytes())
                    })
                } else {
                    0
                };
                let total = state
                    .stats
                    .cached_miss_bytes
                    .saturating_add(own_bytes)
                    .saturating_add(stack_bytes);
                if state.misses.len() < limits.max_cache_entries && total <= limits.max_cache_bytes
                {
                    #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
                    let recheck_native_absence = state.platform.is_some()
                        && !offered_native.get()
                        && match &key {
                            SelectionKey::Primary(query) => query
                                .families
                                .iter()
                                .any(|fam| matches!(fam, FamilyName::Named(_))),
                            SelectionKey::PostScript(_) => true,
                            SelectionKey::Fallback { .. } => false,
                        };
                    #[cfg(not(all(feature = "platform-query", target_vendor = "apple")))]
                    let _ = offered_native;
                    let tick = state.next_tick();
                    state.stats.cached_miss_bytes = total;
                    state.misses.insert(
                        key,
                        MissRecord {
                            own_bytes,
                            last_used: tick,
                            #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
                            recheck_native_absence,
                        },
                    );
                    state.stats.cached_misses = state.misses.len();
                    if let Some(font) = stack_arc {
                        match state.miss_stacks.entry(Arc::clone(&font)) {
                            Entry::Occupied(mut entry) => entry.get_mut().0 += 1,
                            Entry::Vacant(entry) => {
                                entry.insert((1, stack_bytes));
                            }
                        }
                        state.authored_stacks.insert(font);
                    }
                }
                return Ok(None);
            };
            // The host adapter retains a materialized face even if pinning it exceeds a quota.
            // For the standalone registry, eviction, admission, and pinning are an atomic transaction.
            let tick = state.next_tick();
            if policy.is_some() {
                state.commit_admission(&self.catalog, &mut pending, tick);
            }
            let (base_entries, base_selection_bytes, stack_present) = if policy.is_none() {
                state.preview_selection_for_pending(&pending, stack_arc.as_ref())
            } else {
                (
                    state.selections.len(),
                    state.stats.pinned_selection_bytes,
                    stack_arc
                        .as_ref()
                        .is_some_and(|font| state.selection_stacks.contains_key(font)),
                )
            };
            let entries = base_entries.saturating_add(1);
            check_limit(
                ResourceKind::SelectionEntries,
                entries,
                limits.max_selection_entries,
            )?;
            let selected = &pending.record.selected;
            let native_origin_bytes = pending.record.native_origin_bytes();
            let charge_key = (
                selected.face.face_key(),
                selected.source == MatchSource::Explicit,
            );
            let is_new_selection_stack = stack_arc.is_some() && !stack_present;
            let default_stack_bytes = if is_new_selection_stack {
                stack_arc.as_ref().map_or(0, |font| {
                    size_of::<FontQuery>().saturating_add(font.heap_bytes())
                })
            } else {
                0
            };
            let is_new_face = policy.is_some() && !state.charged_faces.contains(&charge_key);
            let policy_shared = if policy.is_some() {
                let stack = is_new_selection_stack.then(|| stack_arc.clone()).flatten();
                let face = is_new_face.then_some(charge_key);
                (stack.is_some() || face.is_some()).then_some(PolicySharedDeps { stack, face })
            } else {
                None
            };
            let (own_bytes, stack_bytes) = if let Some(policy) = policy {
                let (fallback_bytes, excluded_instances) = key.fallback_charge();
                let post_script_bytes = key.post_script_charge();
                let total_charge = policy.selection_bytes(
                    SelectionCharge {
                        selected,
                        new_font: stack_arc.as_deref().filter(|_| is_new_selection_stack),
                        new_face: is_new_face,
                        fallback_bytes,
                        post_script_bytes,
                        excluded_instances,
                        native_origin_bytes: native_origin_bytes
                            + SelectionRecord::native_origin_size(),
                    },
                    control,
                )?;
                (total_charge, 0)
            } else {
                let own_bytes = key
                    .heap_bytes()
                    .saturating_add(size_of::<(SelectionKey, SelectionRecord)>())
                    .saturating_add(selected.face.instance_key().heap_bytes())
                    .saturating_add(std::mem::size_of_val(selected.face.variations()))
                    .saturating_add(native_origin_bytes);
                (own_bytes, default_stack_bytes)
            };
            let bytes = own_bytes.saturating_add(stack_bytes);
            let total = base_selection_bytes.saturating_add(bytes);
            check_limit(
                ResourceKind::SelectionBytes,
                total,
                limits.max_selection_bytes,
            )?;
            let mut record = state.publish_at(&self.catalog, pending, tick);
            record.own_bytes = own_bytes;
            record.last_used = tick;
            record.policy_shared = policy_shared;
            let selected = record.selected.clone();
            state.touch_admitted_face(&selected.face, tick);
            state.selections.insert(key, record);
            if let Some(font) = stack_arc {
                match state.selection_stacks.entry(Arc::clone(&font)) {
                    Entry::Occupied(mut entry) => entry.get_mut().0 += 1,
                    Entry::Vacant(entry) => {
                        entry.insert((1, stack_bytes));
                    }
                }
                state.authored_stacks.insert(font);
            }
            if policy.is_some() {
                state.charged_faces.insert(charge_key);
            }
            debug_assert_eq!(state.selections.len(), entries);
            debug_assert_eq!(
                state.stats.pinned_selection_bytes.saturating_add(bytes),
                total
            );
            state.stats.pinned_selections = state.selections.len();
            state.stats.pinned_selection_bytes =
                state.stats.pinned_selection_bytes.saturating_add(bytes);
            Ok(Some(selected))
        })
    }

    fn primary_position(
        &self,
        family: &FamilyName,
        font: &FontQuery,
        control: &dyn Checkpoint,
        stage: Stage,
    ) -> Result<Option<usize>, Error> {
        Ok(match family {
            FamilyName::Named(name) | FamilyName::SystemUiAlias(name) => {
                let implicit = matches!(family, FamilyName::SystemUiAlias(_));
                control.check(stage)?;
                let mut best = None;
                for &position in self.catalog.family_positions(name) {
                    control.check(stage)?;
                    let face = self
                        .catalog
                        .face(position)
                        .expect("family index position exists")
                        .metadata();
                    if !implicit || face.classification.allows_implicit_text() {
                        let rank = ranked_style(font, face);
                        if best.is_none_or(|(_, current)| rank < current) {
                            best = Some((position, rank));
                        }
                    }
                }
                best.map(|(position, _)| position)
            }
            FamilyName::Generic(_) => choose_family(
                self.catalog.faces().map(|face| face.metadata()),
                family,
                font,
                control,
                stage,
            )?,
        })
    }

    fn primary(
        &self,
        state: &mut State,
        query: &FontQuery,
        control: &dyn Checkpoint,
        policy: Option<&dyn HostSelectionPolicy>,
        offered_native: Option<&std::cell::Cell<bool>>,
    ) -> Result<Option<Pending>, Error> {
        self.match_stack(
            state,
            query,
            &CandidateRequest::new(None, false),
            &mut HashSet::new(),
            control,
            policy,
            offered_native,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn match_stack(
        &self,
        state: &mut State,
        font: &FontQuery,
        request: &CandidateRequest<'_>,
        attempted: &mut HashSet<usize>,
        control: &dyn Checkpoint,
        policy: Option<&dyn HostSelectionPolicy>,
        offered_native: Option<&std::cell::Cell<bool>>,
        mut first_resident_limit: Option<&mut Option<Error>>,
    ) -> Result<Option<Pending>, Error> {
        // With no scanned faces the native service ranks the complete pattern, including
        // aliases and language preferences. When a caller adds scan roots, exhaust each
        // authored family across the catalog and service before moving down the stack.
        let platform = state.has_native_queries();
        if platform && self.catalog.stats().scanned_faces == 0 {
            return self.match_platform(
                state,
                font,
                request,
                false,
                control,
                policy,
                offered_native,
                first_resident_limit,
            );
        }
        let stage = if request.cluster.is_some() {
            Stage::Fallback
        } else {
            Stage::Query
        };
        let generic = font
            .family_fallback
            .filter(|_| request.cluster.is_none())
            .map(FamilyName::Generic);
        let metadata = self.catalog.faces().map(|face| face.metadata());
        let presentation = request
            .cluster
            .map_or(crate::query::PresentationPreference::Neutral, |c| {
                crate::query::presentation_preference(c.text)
            });
        for (index, family) in font.families.iter().chain(generic.as_ref()).enumerate() {
            let family_fallback_used = index == font.families.len();
            let candidate_request = request.with_implicit(!matches!(family, FamilyName::Named(_)));
            if request.cluster.is_some() {
                let mut matches = Vec::new();
                match family {
                    FamilyName::Named(name) | FamilyName::SystemUiAlias(name) => {
                        let implicit = matches!(family, FamilyName::SystemUiAlias(_));
                        control.check(stage)?;
                        for &position in self.catalog.family_positions(name) {
                            control.check(stage)?;
                            let face = self
                                .catalog
                                .face(position)
                                .expect("family index position exists")
                                .metadata();
                            if !implicit || face.classification.allows_implicit_text() {
                                matches.push((
                                    crate::query::presentation_rank(
                                        presentation,
                                        face.color_tables,
                                    ),
                                    ranked_style(font, face),
                                    position,
                                ));
                            }
                        }
                    }
                    FamilyName::Generic(_) => {
                        visit_family(
                            metadata.clone(),
                            family,
                            control,
                            stage,
                            |position, face| {
                                matches.push((
                                    crate::query::presentation_rank(
                                        presentation,
                                        face.color_tables,
                                    ),
                                    ranked_style(font, face),
                                    position,
                                ));
                            },
                        )?;
                    }
                }
                matches.sort_unstable();
                for (_, _, position) in matches {
                    if attempted.insert(position) {
                        let res = self.prepare_static(
                            state,
                            CatalogFace {
                                catalog: &self.catalog,
                                position,
                            },
                            &candidate_request,
                            false,
                            control,
                        );
                        if let Some(pending) =
                            maybe_defer_resident_limit(res, first_resident_limit.as_deref_mut())?
                        {
                            return Ok(Some(pending));
                        }
                    }
                }
            } else {
                let chosen = self.primary_position(family, font, control, stage)?;
                if let Some(position) = chosen
                    && let Some(pending) = self.prepare_static(
                        state,
                        CatalogFace {
                            catalog: &self.catalog,
                            position,
                        },
                        &candidate_request,
                        family_fallback_used,
                        control,
                    )?
                {
                    return Ok(Some(pending));
                }
            }
            if platform {
                let single = FontQuery {
                    families: vec![family.clone()],
                    family_fallback: None,
                    ..font.clone()
                };
                if let Some(pending) = self.match_platform(
                    state,
                    &single,
                    request,
                    family_fallback_used,
                    control,
                    policy,
                    offered_native,
                    first_resident_limit.as_deref_mut(),
                )? {
                    return Ok(Some(pending));
                }
            }
        }
        Ok(None)
    }

    fn post_script(
        &self,
        state: &mut State,
        post_script_name: &str,
        control: &dyn Checkpoint,
        _offered_native: Option<&std::cell::Cell<bool>>,
    ) -> Result<Option<Pending>, Error> {
        let request = CandidateRequest::new(None, false);
        if let Some(candidate) = self.catalog.face_by_post_script_name(post_script_name)
            && let Some(pending) =
                self.prepare_static(state, candidate, &request, false, control)?
        {
            return Ok(Some(pending));
        }
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            )
        ))]
        if let Some(platform) = state.platform.clone() {
            let mut pending = None;
            let limits = state.limits.clone();
            let preflight = std::cell::Cell::new(state.stats.preflight_bytes);
            let res = platform.select_post_script_name(
                post_script_name,
                &limits,
                &preflight,
                control,
                &mut |candidate| {
                    if let Some(offered) = _offered_native {
                        offered.set(true);
                    }
                    prepare_native_synced(
                        state,
                        &self.catalog,
                        &preflight,
                        &mut pending,
                        candidate,
                        &request,
                        false,
                        &self.default_materialize_options,
                        control,
                    )
                },
            );
            state.stats.preflight_bytes = preflight.get();
            res?;
            return Ok(pending);
        }
        Ok(None)
    }

    #[allow(clippy::too_many_arguments)]
    fn match_platform(
        &self,
        _state: &mut State,
        _font: &FontQuery,
        _request: &CandidateRequest<'_>,
        _family_fallback_used: bool,
        _control: &dyn Checkpoint,
        _policy: Option<&dyn HostSelectionPolicy>,
        _offered_native: Option<&std::cell::Cell<bool>>,
        mut _first_resident_limit: Option<&mut Option<Error>>,
    ) -> Result<Option<Pending>, Error> {
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            )
        ))]
        if let Some(platform) = _state.platform.clone() {
            let mut pending = None;
            let limits = _state.limits.clone();
            let preflight = std::cell::Cell::new(_state.stats.preflight_bytes);
            let res = platform.select(
                _font,
                crate::platform::ExplicitFaces::new(self.catalog.initial_faces(), _policy),
                _request.fallback,
                &limits,
                &preflight,
                _control,
                &mut |selection, implicit| {
                    if let Some(offered) = _offered_native
                        && !matches!(
                            selection.candidate,
                            crate::platform::FontCandidate::Loaded(_)
                        )
                    {
                        offered.set(true);
                    }
                    let res = prepare_native_synced(
                        _state,
                        &self.catalog,
                        &preflight,
                        &mut pending,
                        selection.candidate,
                        &_request.with_implicit(implicit),
                        _family_fallback_used || selection.family_fallback_used,
                        &self.default_materialize_options,
                        _control,
                    );
                    maybe_defer_resident_limit(res, _first_resident_limit.as_deref_mut())
                },
            );
            _state.stats.preflight_bytes = preflight.get();
            res?;
            if let Some(pending) = pending.as_mut()
                && _policy.is_some()
            {
                pending.record.used_host_explicit_policy = true;
            }
            return Ok(pending);
        }
        Ok(None)
    }

    fn fallback(
        &self,
        state: &mut State,
        query: ClusterQuery<'_>,
        control: &dyn Checkpoint,
        policy: Option<&dyn HostSelectionPolicy>,
    ) -> Result<Option<Pending>, Error> {
        #[cfg(feature = "cluster-fallback")]
        let has_variation = crate::coverage::cluster::has_variation_sequence(query.text);
        #[cfg(not(feature = "cluster-fallback"))]
        let has_variation = false;

        let passes: &[bool] = if has_variation {
            &[true, false]
        } else {
            &[false]
        };
        let mut first_missing: Option<Error> = None;
        let mut first_resident_limit: Option<Error> = None;
        for &require_exact_variation in passes {
            let request = CandidateRequest::new(Some(query), true);
            #[cfg(feature = "cluster-fallback")]
            let request = request.with_exact_variation(require_exact_variation);
            #[cfg(not(feature = "cluster-fallback"))]
            let _ = require_exact_variation;

            match self.fallback_pass(
                state,
                query,
                &request,
                control,
                policy,
                &mut first_resident_limit,
            ) {
                Ok(Some(pending)) => return Ok(Some(pending)),
                Ok(None) => {}
                Err(error) if require_exact_variation && is_missing_source_error(&error) => {
                    if first_missing.is_none() {
                        first_missing = Some(error);
                    }
                }
                Err(error) => return Err(error),
            }
        }
        if let Some(error) = first_resident_limit {
            return Err(error);
        }
        if let Some(error) = first_missing {
            return Err(error);
        }
        Ok(None)
    }

    fn fallback_pass(
        &self,
        state: &mut State,
        query: ClusterQuery<'_>,
        request: &CandidateRequest<'_>,
        control: &dyn Checkpoint,
        policy: Option<&dyn HostSelectionPolicy>,
        first_resident_limit: &mut Option<Error>,
    ) -> Result<Option<Pending>, Error> {
        let mut attempted = HashSet::new();
        if let Some(font) = query.font
            && let Some(pending) = self.match_stack(
                state,
                font,
                request,
                &mut attempted,
                control,
                policy,
                None,
                Some(first_resident_limit),
            )?
        {
            return Ok(Some(pending));
        }
        let presentation = crate::query::presentation_preference(query.text);
        if presentation == crate::query::PresentationPreference::Neutral {
            let mut deferred = Vec::new();
            for (position, candidate) in self.catalog.faces().enumerate() {
                control.check(Stage::Fallback)?;
                if attempted.contains(&position) {
                    continue;
                }
                let metadata = candidate.metadata();
                if !state.has_native_queries()
                    && query.base.is_some_and(|base| {
                        let base = base.metadata();
                        base.style != metadata.style
                            && base.weight != metadata.weight
                            && base.stretch != metadata.stretch
                    })
                {
                    deferred.push(candidate);
                    continue;
                }
                let res = self.prepare_static(state, candidate, request, false, control);
                if let Some(face) = defer_resident_limit(res, first_resident_limit)? {
                    return Ok(Some(face));
                }
            }
            for candidate in deferred {
                control.check(Stage::Fallback)?;
                let res = self.prepare_static(state, candidate, request, false, control);
                if let Some(face) = defer_resident_limit(res, first_resident_limit)? {
                    return Ok(Some(face));
                }
            }
        } else {
            let mut ranked = Vec::new();
            for (position, candidate) in self.catalog.faces().enumerate() {
                control.check(Stage::Fallback)?;
                if attempted.contains(&position) {
                    continue;
                }
                let metadata = candidate.metadata();
                let is_deferred = !state.has_native_queries()
                    && query.base.is_some_and(|base| {
                        let base = base.metadata();
                        base.style != metadata.style
                            && base.weight != metadata.weight
                            && base.stretch != metadata.stretch
                    });
                let pres_rank =
                    crate::query::presentation_rank(presentation, metadata.color_tables);
                ranked.push((pres_rank, is_deferred, position));
            }
            ranked.sort_unstable();
            for (_, _, position) in ranked {
                control.check(Stage::Fallback)?;
                let candidate = CatalogFace {
                    catalog: &self.catalog,
                    position,
                };
                let res = self.prepare_static(state, candidate, request, false, control);
                if let Some(face) = defer_resident_limit(res, first_resident_limit)? {
                    return Ok(Some(face));
                }
            }
        }
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            )
        ))]
        if let (Some(_platform), Some(fallback)) = (state.platform.clone(), request.fallback) {
            let mut pending = None;
            let base = query.base.map(ResolvedFace::metadata);
            #[cfg(target_vendor = "apple")]
            let origin = match query.base {
                Some(base) => state.native_origin(query.font, base, control)?,
                None => None,
            };
            #[cfg(target_vendor = "apple")]
            coretext::fallback_candidates(
                fallback,
                base,
                origin.as_ref(),
                _platform.traditional_chinese_region(),
                _platform.display_density(),
                control,
                &mut |face| {
                    let res = state
                        .prepare_native(
                            &self.catalog,
                            FontCandidate::Native(face),
                            request,
                            false,
                            &self.default_materialize_options,
                            control,
                        )
                        .and_then(|prepared| offer(&mut pending, prepared));
                    defer_resident_limit(res, first_resident_limit)
                },
            )?;
            #[cfg(not(target_vendor = "apple"))]
            {
                let limits = state.limits.clone();
                let preflight = std::cell::Cell::new(state.stats.preflight_bytes);
                let res = _platform.fallback(
                    fallback,
                    base,
                    &limits,
                    &preflight,
                    control,
                    &mut |candidate| {
                        let res = prepare_native_synced(
                            state,
                            &self.catalog,
                            &preflight,
                            &mut pending,
                            candidate,
                            request,
                            false,
                            &self.default_materialize_options,
                            control,
                        );
                        defer_resident_limit(res, first_resident_limit)
                    },
                );
                state.stats.preflight_bytes = preflight.get();
                res?;
            }
            return Ok(pending);
        }
        Ok(None)
    }

    fn prepare_static(
        &self,
        state: &mut State,
        candidate: CatalogFace<'_>,
        request: &CandidateRequest<'_>,
        family_fallback_used: bool,
        control: &dyn Checkpoint,
    ) -> Result<Option<Pending>, Error> {
        control.check(if request.cluster.is_some() {
            Stage::Fallback
        } else {
            Stage::Query
        })?;
        if let Some(face) = candidate.initial_face() {
            if !request.supports(face) {
                return Ok(None);
            }
            let face =
                maybe_prune_explicit(state, face, &self.default_materialize_options, control)?;
            return Ok(
                Pending::matched(face, MatchSource::Explicit, family_fallback_used)
                    .eligible(request),
            );
        }
        #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
        if let Some(face) = candidate.scanned() {
            return state.prepare_scanned(
                &self.catalog,
                face,
                request,
                family_fallback_used,
                &self.default_materialize_options,
                control,
            );
        }
        Err(Error::State("font candidate is absent from its catalog"))
    }
}

fn maybe_prune_explicit(
    state: &mut State,
    face: &ResolvedFace,
    opts: &MaterializeOptions,
    control: &dyn Checkpoint,
) -> Result<ResolvedFace, Error> {
    if opts.is_default_full() {
        return Ok(face.clone());
    }
    let key = face.face_key();
    if let Some(cached) = state.pruned_explicit.get(&key) {
        return cached.with_instance(face.variations(), face.scale());
    }
    let Ok(raw) = crate::sfnt::RawFace::parse(face.bytes(), face.face_index()) else {
        return Ok(face.clone());
    };
    let filter_strips = opts.filter != TableSnapshotFilter::All
        && raw
            .table_records()
            .iter()
            .any(|rec| !opts.filter.retains(&rec.tag().to_be_bytes()));
    let has_bitmap = !opts.bitmap_strikes.is_all()
        && (raw.table(b"sbix").is_some()
            || (raw.table(b"CBLC").is_some() && raw.table(b"CBDT").is_some())
            || (raw.table(b"EBLC").is_some() && raw.table(b"EBDT").is_some()));
    if !filter_strips && !has_bitmap {
        return Ok(face.clone());
    }
    let path = face
        .provenance()
        .path()
        .unwrap_or_else(|| std::path::Path::new("font"));
    let budget = FontByteBudget::new(ResourceKind::ResidentBytes, 0, state.limits.max_bytes);
    let bytes = crate::materialize::assemble_from_bytes(
        face.bytes(),
        face.face_index(),
        path,
        &opts.filter,
        opts.bitmap_strikes,
        budget,
        control,
    )?;
    crate::materialize::validate_output(&bytes)?;
    let hash = crate::face::digest(&bytes, control, Stage::Repackage)?;
    let data = crate::face::FontData::new(bytes, hash);
    let base = ResolvedFace::new(
        data,
        0,
        Arc::new(face.metadata().clone()),
        face.provenance().clone(),
    );
    state.pruned_explicit.insert(key, base.clone());
    base.with_instance(face.variations(), face.scale())
}

fn is_resident_limit_error(error: &Error) -> bool {
    matches!(
        error,
        Error::Limit(crate::budget::LimitExceeded {
            resource: ResourceKind::ResidentBytes,
            ..
        })
    )
}

fn defer_resident_limit<T>(
    result: Result<Option<T>, Error>,
    first_resident_limit: &mut Option<Error>,
) -> Result<Option<T>, Error> {
    match result {
        Ok(value) => Ok(value),
        Err(error) if is_resident_limit_error(&error) => {
            first_resident_limit.get_or_insert(error);
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn maybe_defer_resident_limit<T>(
    result: Result<Option<T>, Error>,
    first_resident_limit: Option<&mut Option<Error>>,
) -> Result<Option<T>, Error> {
    match first_resident_limit {
        Some(slot) => defer_resident_limit(result, slot),
        None => result,
    }
}

fn is_missing_source_error(error: &Error) -> bool {
    #[cfg(not(target_family = "wasm"))]
    {
        let path = match error {
            Error::Io { path, .. }
            | Error::Source { path, .. }
            | Error::SourceChanged { path, .. } => path,
            _ => return false,
        };
        matches!(
            std::fs::symlink_metadata(path),
            Err(io_err) if io_err.kind() == std::io::ErrorKind::NotFound
        )
    }
    #[cfg(target_family = "wasm")]
    {
        let _ = error;
        false
    }
}

#[cfg(all(
    feature = "platform-query",
    not(target_family = "wasm"),
    any(
        windows,
        target_vendor = "apple",
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd",
        target_os = "android"
    )
))]
fn offer(slot: &mut Option<Pending>, pending: Option<Pending>) -> Result<Option<FontMatch>, Error> {
    let selected = pending
        .as_ref()
        .map(|pending| pending.record.selected.clone());
    *slot = pending;
    Ok(selected)
}

#[cfg(all(
    feature = "platform-query",
    not(target_family = "wasm"),
    any(
        windows,
        target_vendor = "apple",
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd",
        target_os = "android"
    )
))]
#[allow(clippy::too_many_arguments)]
fn prepare_native_synced(
    state: &mut State,
    catalog: &Catalog,
    preflight: &std::cell::Cell<usize>,
    pending: &mut Option<Pending>,
    candidate: crate::platform::FontCandidate,
    request: &CandidateRequest<'_>,
    family_fallback_used: bool,
    opts: &MaterializeOptions,
    control: &dyn Checkpoint,
) -> Result<Option<FontMatch>, Error> {
    state.stats.preflight_bytes = preflight.get();
    let prepared = state.prepare_native(
        catalog,
        candidate,
        request,
        family_fallback_used,
        opts,
        control,
    );
    // Always sync consumed preflight bytes back into the outer cell even when `prepare_native`
    // aborts, hits a limit, or detects `SourceChanged`, so the post-call restoration cannot
    // erase accounted discovery bytes.
    preflight.set(state.stats.preflight_bytes);
    offer(pending, prepared?)
}

fn selection_key_references_family(key: &SelectionKey, target: &str) -> bool {
    let query_matches = |query: &FontQuery| {
        query.families.iter().any(|family| match family {
            FamilyName::Named(name) | FamilyName::SystemUiAlias(name) => {
                unicase::eq(name.as_str(), target)
            }
            FamilyName::Generic(_) => false,
        })
    };
    match key {
        SelectionKey::Primary(query) => query_matches(query),
        SelectionKey::Fallback { font, .. } => font.as_deref().is_some_and(query_matches),
        SelectionKey::PostScript(_) => false,
    }
}

fn miss_invalidated_by_family_refresh(key: &SelectionKey, target: &str) -> bool {
    if selection_key_references_family(key, target) {
        return true;
    }
    match key {
        SelectionKey::Fallback { .. } | SelectionKey::PostScript(_) => true,
        SelectionKey::Primary(query) => {
            query.family_fallback.is_some()
                || query
                    .families
                    .iter()
                    .any(|family| matches!(family, FamilyName::Generic(_)))
        }
    }
}

impl State {
    fn has_native_queries(&self) -> bool {
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            )
        ))]
        return self.platform.is_some();
        #[cfg(not(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            )
        )))]
        false
    }

    fn next_tick(&mut self) -> u64 {
        self.access_tick = self.access_tick.wrapping_add(1);
        self.access_tick
    }

    fn bump_generation(&mut self) {
        self.generation = self.generation.saturating_add(1);
    }

    fn touch_admitted_face(&mut self, _face: &ResolvedFace, _tick: u64) {
        #[cfg(any(
            all(feature = "system-scan", not(target_family = "wasm")),
            all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    windows,
                    target_vendor = "apple",
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "freebsd",
                    target_os = "android"
                )
            )
        ))]
        self.sources.touch_face(_face, _tick);
    }

    fn touch_selection(&mut self, key: &SelectionKey) -> Option<FontMatch> {
        if !self.selections.contains_key(key) {
            return None;
        }
        let tick = self.next_tick();
        let selected = {
            let record = self.selections.get_mut(key)?;
            record.last_used = tick;
            record.selected.clone()
        };
        self.touch_admitted_face(&selected.face, tick);
        Some(selected)
    }

    fn touch_miss(&mut self, key: &SelectionKey) -> bool {
        if !self.misses.contains_key(key) {
            return false;
        }
        let tick = self.next_tick();
        if let Some(miss) = self.misses.get_mut(key) {
            miss.last_used = tick;
        }
        true
    }

    fn publish(&mut self, catalog: &Catalog, pending: Pending) -> SelectionRecord {
        let tick = self.next_tick();
        let mut record = self.publish_at(catalog, pending, tick);
        record.last_used = tick;
        self.touch_admitted_face(&record.selected.face, tick);
        record
    }

    fn publish_at(
        &mut self,
        catalog: &Catalog,
        mut pending: Pending,
        tick: u64,
    ) -> SelectionRecord {
        self.commit_admission(catalog, &mut pending, tick);
        pending.record
    }

    fn commit_admission(&mut self, _catalog: &Catalog, _pending: &mut Pending, _tick: u64) {
        #[cfg(any(
            all(feature = "system-scan", not(target_family = "wasm")),
            all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    windows,
                    target_vendor = "apple",
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "freebsd",
                    target_os = "android"
                )
            )
        ))]
        if let Some(mut admission) = _pending.admission.take() {
            if let Some(target) = admission
                .eviction
                .take()
                .and_then(|plan| plan.target_resident_bytes)
            {
                self.evict_resident_to(_catalog, target);
            }
            self.sources
                .commit(admission, _catalog, &mut self.stats, _tick);
        }
    }

    fn preview_selection_for_pending(
        &self,
        _pending: &Pending,
        query_stack: Option<&Arc<FontQuery>>,
    ) -> (usize, usize, bool) {
        #[cfg(any(
            all(feature = "system-scan", not(target_family = "wasm")),
            all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    windows,
                    target_vendor = "apple",
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "freebsd",
                    target_os = "android"
                )
            )
        ))]
        if let Some(plan) = _pending
            .admission
            .as_ref()
            .and_then(|admission| admission.eviction.as_ref())
            .filter(|plan| !plan.evicted_paths.is_empty() || !plan.evicted_faces.is_empty())
        {
            let mut kept_entries = 0usize;
            let mut removed_bytes = 0usize;
            let mut kept_stacks: HashSet<&Arc<FontQuery>> = HashSet::new();
            let mut kept_faces: HashSet<(FaceKey, bool)> = HashSet::new();
            let mut dropped_policy_shared: Vec<(usize, &PolicySharedDeps)> = Vec::new();
            for (key, record) in &self.selections {
                if Self::selection_survives_eviction(
                    record,
                    &plan.evicted_paths,
                    &plan.evicted_faces,
                ) {
                    kept_entries += 1;
                    if let Some(font) = key.font_ref() {
                        kept_stacks.insert(font);
                    }
                    kept_faces.insert((
                        record.selected.face.face_key(),
                        record.selected.source == MatchSource::Explicit,
                    ));
                } else if let Some(deps) = record.policy_shared.as_ref() {
                    dropped_policy_shared.push((record.own_bytes, deps));
                } else {
                    removed_bytes = removed_bytes.saturating_add(record.own_bytes);
                }
            }
            if kept_entries == self.selections.len() {
                return (
                    self.selections.len(),
                    self.stats.pinned_selection_bytes,
                    query_stack.is_some_and(|font| self.selection_stacks.contains_key(font)),
                );
            }
            if kept_entries == 0 {
                return (0, 0, false);
            }
            for (font, &(_, charged_bytes)) in &self.selection_stacks {
                if !kept_stacks.contains(font) {
                    removed_bytes = removed_bytes.saturating_add(charged_bytes);
                }
            }
            let retained_survives = |deps: &PolicySharedDeps| {
                deps.stack
                    .as_ref()
                    .is_some_and(|stack| kept_stacks.contains(stack))
                    || deps
                        .face
                        .as_ref()
                        .is_some_and(|face| kept_faces.contains(face))
            };
            for retained in &self.retained_policy_charges {
                if !retained_survives(&retained.deps) {
                    removed_bytes = removed_bytes.saturating_add(retained.bytes);
                }
            }
            for (bytes, deps) in dropped_policy_shared {
                if !retained_survives(deps) {
                    removed_bytes = removed_bytes.saturating_add(bytes);
                }
            }
            return (
                kept_entries,
                self.stats
                    .pinned_selection_bytes
                    .saturating_sub(removed_bytes),
                query_stack.is_some_and(|font| kept_stacks.contains(font)),
            );
        }
        (
            self.selections.len(),
            self.stats.pinned_selection_bytes,
            query_stack.is_some_and(|font| self.selection_stacks.contains_key(font)),
        )
    }

    fn prune_authored_stacks(&mut self) {
        let selections = &self.selection_stacks;
        let misses = &self.miss_stacks;
        self.authored_stacks
            .retain(|font| selections.contains_key(font) || misses.contains_key(font));
    }

    fn release_stack(
        stacks: &mut HashMap<Arc<FontQuery>, (usize, usize)>,
        font: &Arc<FontQuery>,
    ) -> usize {
        match stacks.entry(Arc::clone(font)) {
            Entry::Occupied(mut entry) => {
                let (count, charged_bytes) = entry.get_mut();
                if *count > 1 {
                    *count -= 1;
                    0
                } else {
                    let bytes = *charged_bytes;
                    entry.remove();
                    bytes
                }
            }
            Entry::Vacant(_) => 0,
        }
    }

    fn clear_misses(&mut self) -> bool {
        if self.misses.is_empty() {
            return false;
        }
        self.misses.clear();
        self.miss_stacks.clear();
        self.stats.cached_misses = 0;
        self.stats.cached_miss_bytes = 0;
        self.prune_authored_stacks();
        true
    }

    fn retain_misses(&mut self, mut keep: impl FnMut(&SelectionKey) -> bool) -> bool {
        let before = self.misses.len();
        if before == 0 {
            return false;
        }
        let mut removed_bytes = 0usize;
        let miss_stacks = &mut self.miss_stacks;
        self.misses.retain(|key, record| {
            if keep(key) {
                true
            } else {
                let released_stack = key
                    .font_ref()
                    .map_or(0, |font| Self::release_stack(miss_stacks, font));
                removed_bytes = removed_bytes
                    .saturating_add(record.own_bytes)
                    .saturating_add(released_stack);
                false
            }
        });
        if self.misses.len() == before {
            return false;
        }
        self.stats.cached_misses = self.misses.len();
        if self.misses.is_empty() {
            self.miss_stacks.clear();
            self.stats.cached_miss_bytes = 0;
        } else {
            self.stats.cached_miss_bytes =
                self.stats.cached_miss_bytes.saturating_sub(removed_bytes);
        }
        self.prune_authored_stacks();
        true
    }

    fn evict_misses_to(&mut self, max_entries: usize, max_bytes: usize) {
        if self.misses.len() <= max_entries && self.stats.cached_miss_bytes <= max_bytes {
            return;
        }
        if max_entries == 0 || max_bytes == 0 {
            self.clear_misses();
            return;
        }
        let mut order: Vec<(u64, SelectionKey)> = self
            .misses
            .iter()
            .map(|(key, record)| (record.last_used, key.clone()))
            .collect();
        order.sort_unstable_by_key(|(last_used, _)| *last_used);
        for (_, key) in order {
            if self.misses.len() <= max_entries && self.stats.cached_miss_bytes <= max_bytes {
                break;
            }
            let Some(record) = self.misses.remove(&key) else {
                continue;
            };
            let released_stack = key
                .font_ref()
                .map_or(0, |font| Self::release_stack(&mut self.miss_stacks, font));
            self.stats.cached_miss_bytes = self
                .stats
                .cached_miss_bytes
                .saturating_sub(record.own_bytes.saturating_add(released_stack));
        }
        self.stats.cached_misses = self.misses.len();
        if self.misses.is_empty() {
            self.miss_stacks.clear();
            self.stats.cached_miss_bytes = 0;
        }
        self.prune_authored_stacks();
    }

    fn retain_selections(
        &mut self,
        mut keep: impl FnMut(&SelectionKey, &SelectionRecord) -> bool,
    ) -> bool {
        let selections_before = self.selections.len();
        let mut removed_bytes = 0usize;
        let selection_stacks = &mut self.selection_stacks;
        let retained_policy_charges = &mut self.retained_policy_charges;
        self.selections.retain(|key, record| {
            if keep(key, record) {
                true
            } else {
                let released_stack = key
                    .font_ref()
                    .map_or(0, |font| Self::release_stack(selection_stacks, font));
                removed_bytes = removed_bytes.saturating_add(released_stack);
                if let Some(deps) = record.policy_shared.take() {
                    retained_policy_charges.push(RetainedPolicyCharge {
                        bytes: record.own_bytes,
                        deps,
                    });
                } else {
                    removed_bytes = removed_bytes.saturating_add(record.own_bytes);
                }
                false
            }
        });
        self.prune_authored_stacks();
        if self.selections.len() != selections_before {
            self.stats.pinned_selections = self.selections.len();
            if self.selections.is_empty() {
                self.selection_stacks.clear();
                self.retained_policy_charges.clear();
                self.charged_faces.clear();
                self.stats.pinned_selection_bytes = 0;
            } else {
                self.charged_faces.retain(|(face_key, is_explicit)| {
                    self.selections.values().any(|record| {
                        record.selected.face.face_key() == *face_key
                            && (record.selected.source == MatchSource::Explicit) == *is_explicit
                    })
                });
                let live_stacks = &self.selection_stacks;
                let live_faces = &self.charged_faces;
                self.retained_policy_charges.retain_mut(|retained| {
                    if retained
                        .deps
                        .stack
                        .as_ref()
                        .is_some_and(|stack| !live_stacks.contains_key(stack))
                    {
                        retained.deps.stack = None;
                    }
                    if retained
                        .deps
                        .face
                        .as_ref()
                        .is_some_and(|face| !live_faces.contains(face))
                    {
                        retained.deps.face = None;
                    }
                    if retained.deps.stack.is_some() || retained.deps.face.is_some() {
                        true
                    } else {
                        removed_bytes = removed_bytes.saturating_add(retained.bytes);
                        false
                    }
                });
                self.stats.pinned_selection_bytes = self
                    .stats
                    .pinned_selection_bytes
                    .saturating_sub(removed_bytes);
            }
            true
        } else {
            false
        }
    }

    #[cfg(any(
        all(feature = "system-scan", not(target_family = "wasm")),
        all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            )
        )
    ))]
    fn selection_survives_eviction(
        record: &SelectionRecord,
        evicted_paths: &HashSet<PathBuf>,
        evicted_faces: &HashSet<FaceKey>,
    ) -> bool {
        if record.selected.source == MatchSource::Explicit {
            return true;
        }
        if evicted_faces.contains(&record.selected.face.face_key()) {
            return false;
        }
        if record
            .selected
            .face
            .provenance()
            .path()
            .is_some_and(|path| evicted_paths.contains(path))
        {
            return false;
        }
        #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
        if record
            .origin
            .as_ref()
            .and_then(|origin| origin.path.as_deref())
            .is_some_and(|path| evicted_paths.contains(path))
        {
            return false;
        }
        true
    }

    fn evict_resident_to(&mut self, catalog: &Catalog, target_resident_bytes: usize) {
        self.evict_resident_into(catalog, target_resident_bytes, None);
    }

    fn evict_resident_into(
        &mut self,
        _catalog: &Catalog,
        _target_resident_bytes: usize,
        cleanup: Option<&mut ControlCleanup>,
    ) {
        #[cfg(not(any(
            all(feature = "system-scan", not(target_family = "wasm")),
            all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    windows,
                    target_vendor = "apple",
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "freebsd",
                    target_os = "android"
                )
            )
        )))]
        {
            let dropped =
                self.sources
                    .evict_lru_to(_target_resident_bytes, &mut self.stats, _catalog);
            if let Some(cleanup) = cleanup {
                cleanup.dropped_snapshots.extend(dropped);
            }
        }
        #[cfg(any(
            all(feature = "system-scan", not(target_family = "wasm")),
            all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    windows,
                    target_vendor = "apple",
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "freebsd",
                    target_os = "android"
                )
            )
        ))]
        {
            let evicted =
                self.sources
                    .evict_lru_to(_target_resident_bytes, &mut self.stats, _catalog);
            if !evicted.paths.is_empty() || !evicted.faces.is_empty() {
                self.retain_selections(|_, record| {
                    Self::selection_survives_eviction(record, &evicted.paths, &evicted.faces)
                });
            }
            if let Some(cleanup) = cleanup {
                cleanup.dropped_blobs.extend(evicted.dropped_blobs);
                cleanup.dropped_snapshots.extend(evicted.dropped_snapshots);
            }
        }
    }

    fn pruned_explicit_bytes(&self) -> usize {
        self.pruned_explicit
            .values()
            .fold(0usize, |acc, face| acc.saturating_add(face.bytes().len()))
    }

    fn trim_caches_gentle(&mut self, catalog: &Catalog, cleanup: &mut ControlCleanup) {
        if !self.misses.is_empty() {
            cleanup.misses.push(std::mem::take(&mut self.misses));
            self.miss_stacks.clear();
            self.stats.cached_misses = 0;
            self.stats.cached_miss_bytes = 0;
            self.prune_authored_stacks();
        }
        if !self.pruned_explicit.is_empty() {
            cleanup
                .pruned_explicit
                .push(std::mem::take(&mut self.pruned_explicit));
        }
        let floor = catalog.stats().initial_resident_bytes;
        let dynamic_bytes = self.stats.resident_font_bytes.saturating_sub(floor);
        if dynamic_bytes > 0 {
            self.evict_resident_into(
                catalog,
                floor.saturating_add(dynamic_bytes / 2),
                Some(cleanup),
            );
        }
        let target_selections = self.selections.len() / 2;
        if self.selections.len() > target_selections && self.selections.len() > 1 {
            let mut order: Vec<(u64, SelectionKey)> = self
                .selections
                .iter()
                .map(|(key, record)| (record.last_used, key.clone()))
                .collect();
            order.sort_unstable_by_key(|(last_used, _)| *last_used);
            let evict_count = self.selections.len().saturating_sub(target_selections);
            let evict_keys: HashSet<SelectionKey> = order
                .into_iter()
                .take(evict_count)
                .map(|(_, key)| key)
                .collect();
            self.retain_selections(|key, _| !evict_keys.contains(key));
        }
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            )
        ))]
        if let Some(platform) = self.platform.as_ref() {
            cleanup.record_platform_trim(platform, false);
        }
        #[cfg(all(feature = "fs", not(target_family = "wasm")))]
        cleanup.record_open_files_trim(catalog.open_files(), false);
    }

    fn clear_caches(&mut self, catalog: &Catalog, cleanup: &mut ControlCleanup) {
        if !self.misses.is_empty() {
            cleanup.misses.push(std::mem::take(&mut self.misses));
        }
        if !self.selections.is_empty() {
            cleanup
                .selections
                .push(std::mem::take(&mut self.selections));
        }
        if !self.pruned_explicit.is_empty() {
            cleanup
                .pruned_explicit
                .push(std::mem::take(&mut self.pruned_explicit));
        }
        self.authored_stacks.clear();
        self.selection_stacks.clear();
        self.miss_stacks.clear();
        self.charged_faces.clear();
        self.retained_policy_charges.clear();
        self.stats.cached_misses = 0;
        self.stats.cached_miss_bytes = 0;
        self.stats.pinned_selections = 0;
        self.stats.pinned_selection_bytes = 0;
        cleanup
            .sources
            .push(self.sources.take_cleared(&mut self.stats, catalog));
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            )
        ))]
        if let Some(platform) = self.platform.as_ref() {
            cleanup.record_platform_trim(platform, true);
        }
        #[cfg(all(feature = "fs", not(target_family = "wasm")))]
        cleanup.record_open_files_trim(catalog.open_files(), true);
        self.bump_generation();
    }

    #[cfg(not(target_family = "wasm"))]
    fn invalidate_paths(&mut self, catalog: &Catalog, path: &Path) -> bool {
        self.invalidate_paths_batch(catalog, &[path], None)
            .unwrap_or(false)
    }

    #[cfg(not(target_family = "wasm"))]
    fn invalidate_paths_batch(
        &mut self,
        catalog: &Catalog,
        paths: &[&Path],
        control: Option<&dyn Checkpoint>,
    ) -> Result<bool, Error> {
        let mut match_paths = HashSet::with_capacity(paths.len());
        for (idx, path) in paths.iter().enumerate() {
            if idx % 64 == 0
                && let Some(control) = control
            {
                control.check(Stage::Admission)?;
            }
            if match_paths.insert((*path).to_path_buf())
                && let Some(canon) = crate::catalog::canonicalize_or_parent(path)
            {
                match_paths.insert(canon);
            }
        }
        #[cfg(any(
            all(feature = "fs", not(target_family = "wasm")),
            all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    windows,
                    target_vendor = "apple",
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "freebsd",
                    target_os = "android"
                )
            )
        ))]
        loop {
            if let Some(control) = control {
                control.check(Stage::Admission)?;
            }
            let before = match_paths.len();
            for (alias, target) in &catalog.0.aliases {
                if match_paths.contains(alias) || match_paths.contains(target) {
                    match_paths.insert(alias.clone());
                    match_paths.insert(target.clone());
                }
            }
            if match_paths.len() == before {
                break;
            }
        }
        #[cfg(any(
            all(feature = "system-scan", not(target_family = "wasm")),
            all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    windows,
                    target_vendor = "apple",
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "freebsd",
                    target_os = "android"
                )
            )
        ))]
        self.sources.expand_aliases(&mut match_paths);

        if let Some(control) = control {
            control.check(Stage::Admission)?;
        }
        let mut changed = self
            .sources
            .remove_snapshots(catalog, &mut self.stats, |key, _| {
                key.path().is_some_and(|path| match_paths.contains(path))
            });
        #[cfg(any(
            all(feature = "system-scan", not(target_family = "wasm")),
            all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    windows,
                    target_vendor = "apple",
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "freebsd",
                    target_os = "android"
                )
            )
        ))]
        {
            changed |=
                self.sources
                    .invalidate_paths(&match_paths, &mut self.stats, catalog, control)?;
        }
        #[cfg(not(any(
            all(feature = "fs", not(target_family = "wasm")),
            all(feature = "system-scan", not(target_family = "wasm")),
            all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    windows,
                    target_vendor = "apple",
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "freebsd",
                    target_os = "android"
                )
            )
        )))]
        let _ = catalog;

        // Deduplicate canonicalization of repeated selection provenance paths (e.g., 1,000 weight
        // queries pinned against the same font file) and honor cooperative cancellation.
        let mut canon_cache: HashMap<PathBuf, Option<PathBuf>> = HashMap::new();
        let mut evict_keys: HashSet<SelectionKey> = HashSet::new();
        for (idx, (key, record)) in self.selections.iter().enumerate() {
            if idx % 64 == 0
                && let Some(control) = control
            {
                control.check(Stage::Admission)?;
            }
            let mut path_matches = |candidate: Option<&Path>| {
                candidate.is_some_and(|candidate| {
                    if match_paths.contains(candidate) {
                        return true;
                    }
                    if let Some(canon) = canon_cache.get(candidate) {
                        return canon
                            .as_ref()
                            .is_some_and(|canon| match_paths.contains(canon));
                    }
                    let canon = crate::catalog::canonicalize_or_parent(candidate);
                    let matched = canon
                        .as_ref()
                        .is_some_and(|canon| match_paths.contains(canon));
                    canon_cache.insert(candidate.to_path_buf(), canon);
                    matched
                })
            };
            let provenance_match = path_matches(record.selected.face.provenance().path());
            #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
            let origin_match = record
                .origin
                .as_ref()
                .and_then(|origin| origin.path.as_deref())
                .is_some_and(|candidate| path_matches(Some(candidate)));
            #[cfg(not(all(feature = "platform-query", target_vendor = "apple")))]
            let origin_match = false;
            if provenance_match || origin_match {
                evict_keys.insert(key.clone());
            }
        }
        changed |= self.clear_misses();
        if !evict_keys.is_empty() {
            changed |= self.retain_selections(|key, _| !evict_keys.contains(key));
        }
        Ok(changed)
    }
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
fn catalog_face_unchanged(old: CatalogFace<'_>, new: CatalogFace<'_>) -> bool {
    old.provenance() == new.provenance()
        && old.face_index() == new.face_index()
        && old.fingerprint_digest() == new.fingerprint_digest()
        && old.metadata() == new.metadata()
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
#[allow(clippy::too_many_arguments)]
fn selection_survives_catalog_refresh<'a>(
    key: &'a SelectionKey,
    record: &SelectionRecord,
    old_catalog: &Catalog,
    new_catalog: &Catalog,
    catalog_changed: bool,
    provenance_changed: bool,
    lazy_scanned_reprobed: bool,
    has_native_queries: bool,
    family_unchanged_cache: &mut HashMap<unicase::UniCase<&'a str>, bool>,
    control: &dyn Checkpoint,
) -> Result<bool, Error> {
    if !catalog_changed && !provenance_changed && !lazy_scanned_reprobed && !has_native_queries {
        return Ok(true);
    }
    if record.selected.source == MatchSource::Platform || record.used_platform_ranking() {
        return Ok(false);
    }
    if let SelectionKey::PostScript(name) = key {
        // Exact PostScript lookup always checks the local catalog (explicit + scanned) before
        // consulting native services, never invokes `HostSelectionPolicy::explicit_face`, and
        // cannot be altered by native family aliases.
        return Ok(
            match (
                old_catalog.face_by_post_script_name(name),
                new_catalog.face_by_post_script_name(name),
            ) {
                (Some(old_face), Some(new_face)) => {
                    let expected_source = if old_face.initial_face().is_some() {
                        MatchSource::Explicit
                    } else {
                        MatchSource::SystemScan
                    };
                    (old_face.initial_face().is_some() == new_face.initial_face().is_some())
                        && record.selected.source == expected_source
                        && catalog_face_unchanged(old_face, new_face)
                }
                _ => false,
            },
        );
    }
    if has_native_queries
        && ((old_catalog.stats().scanned_faces == 0) != (new_catalog.stats().scanned_faces == 0))
    {
        // `match_stack` dispatches through `match_platform` (including
        // `HostSelectionPolicy::explicit_face`) when `scanned_faces == 0`, vs local-first catalog
        // matching when `scanned_faces > 0`. Invalidate `Primary` selections across that boundary.
        return Ok(false);
    }
    if record.used_host_explicit_policy() && (catalog_changed || provenance_changed) {
        // `HostSelectionPolicy::explicit_face` can map arbitrary custom aliases by catalog index
        // independently of `family_index`, so conservatively invalidate policy-matched selections
        // whenever catalog faces or provenance changed.
        return Ok(false);
    }
    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd"
    ))]
    if has_native_queries && old_catalog.stats().scanned_faces == 0 {
        // When `scanned_faces == 0`, `match_stack` delegates named-family queries to Fontconfig
        // where strong `<alias>` rules can redirect a named family to another family whose
        // candidates changed in the catalog or on disk. When `scanned_faces > 0`, local catalog
        // lookup strictly precedes `match_platform`, so single-family local matches are decided
        // solely by `faces_by_family`.
        return Ok(false);
    }
    match key {
        SelectionKey::Primary(font) => {
            if record.selected.family_fallback_used || font.families.is_empty() {
                return Ok(false);
            }
            if has_native_queries && font.families.len() > 1 {
                // With a native provider attached, a multi-family stack such as `[A, B]` may have
                // resolved explicit `B` only because native `A` was absent earlier; conservatively
                // evict so newly installed higher-priority native families are discovered.
                return Ok(false);
            }
            for family in &font.families {
                match family {
                    FamilyName::Named(name) => {
                        let cache_key = unicase::UniCase::new(name.as_str());
                        let unchanged =
                            if let Some(&cached) = family_unchanged_cache.get(&cache_key) {
                                cached
                            } else {
                                let old_faces = old_catalog.faces_by_family(name);
                                let new_faces = new_catalog.faces_by_family(name);
                                let mut same = old_faces.len() == new_faces.len();
                                if same {
                                    for (idx, (old_face, new_face)) in
                                        old_faces.zip(new_faces).enumerate()
                                    {
                                        if idx.is_multiple_of(64) {
                                            control.check(Stage::Admission)?;
                                        }
                                        if !catalog_face_unchanged(old_face, new_face) {
                                            same = false;
                                            break;
                                        }
                                    }
                                }
                                family_unchanged_cache.insert(cache_key, same);
                                same
                            };
                        if !unchanged {
                            return Ok(false);
                        }
                    }
                    FamilyName::Generic(_) | FamilyName::SystemUiAlias(_) => return Ok(false),
                }
            }
            Ok(true)
        }
        SelectionKey::PostScript(_) => unreachable!("handled above"),
        SelectionKey::Fallback { .. } => Ok(false),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum SelectionKey {
    Primary(Arc<FontQuery>),
    PostScript(Box<str>),
    Fallback {
        font: Option<Arc<FontQuery>>,
        text: Box<str>,
        language: Option<Box<str>>,
        direction: TextDirection,
        base: Option<InstanceKey>,
        excluded: Vec<InstanceKey>,
    },
}

impl SelectionKey {
    fn fallback_charge(&self) -> (usize, usize) {
        let Self::Fallback {
            text,
            language,
            excluded,
            ..
        } = self
        else {
            return (0, 0);
        };
        let bytes = excluded.iter().fold(
            text.len()
                .saturating_add(language.as_deref().map_or(0, str::len)),
            |bytes, key| bytes.saturating_add(key.heap_bytes()),
        );
        (bytes, excluded.len())
    }

    fn post_script_charge(&self) -> usize {
        match self {
            Self::PostScript(name) => name.len(),
            _ => 0,
        }
    }

    fn font(&mut self) -> Option<&mut Arc<FontQuery>> {
        match self {
            Self::Primary(font) => Some(font),
            Self::PostScript(_) => None,
            Self::Fallback { font, .. } => font.as_mut(),
        }
    }

    fn font_ref(&self) -> Option<&Arc<FontQuery>> {
        match self {
            Self::Primary(font) => Some(font),
            Self::PostScript(_) => None,
            Self::Fallback { font, .. } => font.as_ref(),
        }
    }

    fn heap_bytes(&self) -> usize {
        match self {
            Self::Primary(_) => 0,
            Self::PostScript(name) => name.len(),
            Self::Fallback {
                text,
                language,
                base,
                excluded,
                ..
            } => {
                let key_bytes = excluded.iter().fold(
                    base.as_ref().map_or(0, InstanceKey::heap_bytes),
                    |sum, key| sum.saturating_add(key.heap_bytes()),
                );
                text.len()
                    .saturating_add(language.as_deref().map_or(0, str::len))
                    .saturating_add(std::mem::size_of_val(excluded.as_slice()))
                    .saturating_add(key_bytes)
            }
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod v051_tests {
    use super::*;
    use crate::{GenericFamily, NoopCheckpoint, test_font::font};

    #[test]
    fn refresh_family_evicts_fallback_postscript_and_generic_misses_only() {
        let catalog = Catalog::builder().build(&NoopCheckpoint).unwrap();
        let registry = FontRegistry::new(catalog);

        // Named-only miss unrelated to the refreshed family must survive.
        assert!(
            registry
                .resolve(&FontQuery::new(["MissingNamed"]), &NoopCheckpoint)
                .unwrap()
                .is_none()
        );
        // Generic-family primary miss and named+generic-fallback miss must be evicted.
        assert!(
            registry
                .resolve(
                    &FontQuery::new([FamilyName::Generic(GenericFamily::Cursive)]),
                    &NoopCheckpoint,
                )
                .unwrap()
                .is_none()
        );
        let mut with_generic_fallback = FontQuery::new(["MissingWithFallback"]);
        with_generic_fallback.family_fallback = Some(GenericFamily::Cursive);
        assert!(
            registry
                .resolve(&with_generic_fallback, &NoopCheckpoint)
                .unwrap()
                .is_none()
        );
        // PostScript miss must be evicted.
        assert!(
            registry
                .resolve_post_script_name("Missing-PostScript", &NoopCheckpoint)
                .unwrap()
                .is_none()
        );
        // Fallback miss must be evicted.
        assert!(
            registry
                .resolve_fallback(&ClusterQuery::new("Ω"), &NoopCheckpoint)
                .unwrap()
                .is_none()
        );
        assert_eq!(registry.stats().cached_misses, 5);

        registry
            .refresh_family("NewDownloadFam", &NoopCheckpoint)
            .unwrap();
        assert_eq!(registry.stats().cached_misses, 1);

        // Refreshing the surviving named family clears its miss too.
        registry
            .refresh_family("missingnamed", &NoopCheckpoint)
            .unwrap();
        assert_eq!(registry.stats().cached_misses, 0);
    }

    #[test]
    fn trim_caches_gentle_and_resident_limit_release_pruned_explicit() {
        let catalog = Catalog::builder()
            .with_source(font("PrunableExplicit", 400, &[('A', 1)]))
            .build(&NoopCheckpoint)
            .unwrap();
        let registry = FontRegistry::new(catalog)
            .with_default_materialize_options(MaterializeOptions::external_outlines_cached());

        let matched = registry
            .resolve(&FontQuery::new(["PrunableExplicit"]), &NoopCheckpoint)
            .unwrap()
            .expect("explicit face resolves");
        assert!(matched.face.bytes().len() < registry.resident_font_bytes());
        assert_eq!(
            registry
                .with_state(|state| Ok(state.pruned_explicit.len()))
                .unwrap(),
            1
        );

        // Gentle trim must release cached `pruned_explicit` snapshots.
        registry.trim_caches(false);
        assert_eq!(
            registry
                .with_state(|state| Ok(state.pruned_explicit.len()))
                .unwrap(),
            0
        );

        // Re-populate `pruned_explicit` (clearing selection first so resolve re-runs pruning).
        registry.clear_caches();
        assert!(
            registry
                .resolve(&FontQuery::new(["PrunableExplicit"]), &NoopCheckpoint)
                .unwrap()
                .is_some()
        );
        assert_eq!(
            registry
                .with_state(|state| Ok(state.pruned_explicit.len()))
                .unwrap(),
            1
        );

        // Raising the limit preserves `pruned_explicit`, shrinking below usage drops it.
        registry.set_resident_byte_limit(usize::MAX);
        assert_eq!(
            registry
                .with_state(|state| Ok(state.pruned_explicit.len()))
                .unwrap(),
            1
        );
        registry.set_resident_byte_limit(1);
        assert_eq!(
            registry
                .with_state(|state| Ok(state.pruned_explicit.len()))
                .unwrap(),
            0
        );
    }
}
