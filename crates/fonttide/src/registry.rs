//! Operation-local lazy admission and atomic selection snapshots.

use std::collections::{HashMap, HashSet};
#[cfg(not(target_family = "wasm"))]
use std::path::Path;
use std::sync::{Arc, Mutex};

use crate::budget::{FontLimits, ResourceKind, check_limit};
use crate::catalog::{Catalog, CatalogFace};
use crate::control::{Checkpoint, NoopCheckpoint, Stage};
use crate::error::Error;
use crate::face::{FaceKey, InstanceKey, ResolvedFace};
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
        target_os = "linux",
        target_os = "freebsd",
        target_os = "android"
    )
))]
use crate::platform::PlatformCatalog;
#[cfg(all(feature = "platform-query", target_vendor = "apple"))]
use crate::platform::{FontCandidate, coretext};

#[cfg(any(
    all(feature = "system-scan", not(target_family = "wasm")),
    all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(
            windows,
            target_vendor = "apple",
            target_os = "linux",
            target_os = "freebsd",
            target_os = "android"
        )
    )
))]
mod admission;
#[cfg(all(
    feature = "platform-query",
    not(target_family = "wasm"),
    any(
        windows,
        target_vendor = "apple",
        target_os = "linux",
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

/// An operation-local resolver. Cold selection, admission, and pinning are serialized.
///
/// Checkpoints can read the last published counters. They must not start another
/// selection, admission, or snapshot fork on the same registry.
pub struct FontRegistry {
    catalog: Catalog,
    operation: Mutex<()>,
    state: Mutex<PublishedState>,
}

#[derive(Clone, Default)]
struct State {
    limits: FontLimits,
    generation: u64,
    access_tick: u64,
    stats: RegistryStats,
    selections: HashMap<SelectionKey, SelectionRecord>,
    misses: HashMap<SelectionKey, MissRecord>,
    authored_stacks: HashSet<Arc<FontQuery>>,
    charged_faces: HashSet<(FaceKey, bool)>,
    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(
            windows,
            target_vendor = "apple",
            target_os = "linux",
            target_os = "freebsd",
            target_os = "android"
        )
    ))]
    platform: Option<PlatformCatalog>,
    #[cfg(any(
        all(feature = "system-scan", not(target_family = "wasm")),
        all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                target_os = "linux",
                target_os = "freebsd",
                target_os = "android"
            )
        )
    ))]
    sources: admission::Sources,
}

struct PublishedState {
    stats: RegistryStats,
    generation: u64,
    limits: FontLimits,
    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(
            windows,
            target_vendor = "apple",
            target_os = "linux",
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
            #[cfg(all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    windows,
                    target_vendor = "apple",
                    target_os = "linux",
                    target_os = "freebsd",
                    target_os = "android"
                )
            ))]
            platform: state.platform.clone(),
            state,
        })
    }
}

struct ActiveState<'a> {
    published: &'a Mutex<PublishedState>,
    state: State,
}

impl Drop for ActiveState<'_> {
    fn drop(&mut self) {
        let mut published = self
            .published
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        published.stats = self.state.stats;
        published.generation = self.state.generation;
        published.limits = self.state.limits.clone();
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                target_os = "linux",
                target_os = "freebsd",
                target_os = "android"
            )
        ))]
        {
            published.platform = self.state.platform.clone();
        }
        published.state = std::mem::take(&mut self.state);
    }
}

#[derive(Clone, Copy)]
struct MissRecord {
    own_bytes: usize,
    stack_bytes: usize,
    last_used: u64,
}

#[derive(Clone)]
struct SelectionRecord {
    selected: FontMatch,
    own_bytes: usize,
    stack_bytes: usize,
    last_used: u64,
    #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
    origin: Option<coretext::NativeFace>,
}

impl SelectionRecord {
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
                target_os = "linux",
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
                stack_bytes: 0,
                last_used: 0,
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
                        target_os = "linux",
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
        parse: impl FnOnce() -> Option<ttf_parser::Face<'font>>,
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
                let table = |tag| face.raw_face().table(ttf_parser::Tag::from_bytes(tag));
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
                target_os = "linux",
                target_os = "freebsd",
                target_os = "android"
            )
        ))]
        let platform = catalog.platform().cloned();
        let limits = catalog.limits().clone();
        Self {
            catalog,
            operation: Mutex::new(()),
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
                        target_os = "linux",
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

    /// Returns the effective runtime resource ceilings for this registry.
    pub fn limits(&self) -> FontLimits {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .limits
            .clone()
    }

    /// Updates the runtime resident font byte ceiling (`max_bytes`) and immediately evicts the
    /// least-recently-used dynamically admitted system or platform font sources (along with
    /// selections referencing them) until resident bytes fit within `max_bytes` or only immutable
    /// explicit [`Catalog`] sources remain.
    ///
    /// Existing caller-held [`ResolvedFace`] handles remain valid and unaffected.
    pub fn set_resident_byte_limit(&self, max_bytes: usize) {
        let _ = self.with_state(|state| {
            state.limits.max_bytes = max_bytes;
            state.evict_resident_to(&self.catalog, max_bytes);
            Ok(())
        });
    }

    /// Updates the runtime negative-lookup (miss) cache ceilings (`max_cache_entries` and
    /// `max_cache_bytes`) and immediately evicts the least-recently-used cached misses to fit.
    pub fn set_cache_limits(&self, max_entries: usize, max_bytes: usize) {
        let _ = self.with_state(|state| {
            state.limits.max_cache_entries = max_entries;
            state.limits.max_cache_bytes = max_bytes;
            state.evict_misses_to(max_entries, max_bytes);
            Ok(())
        });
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
        let _ = self.with_state(|state| {
            if aggressive {
                state.clear_caches(&self.catalog);
            } else {
                state.trim_caches_gentle(&self.catalog);
            }
            Ok(())
        });
    }

    /// Evicts all dynamically admitted font byte caches, pinned selections, and miss entries
    /// while preserving the backing [`Catalog`] metadata.
    pub fn clear_caches(&self) {
        self.trim_caches(true);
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
        let registry = Self::new(self.catalog.clone());
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                target_os = "linux",
                target_os = "freebsd",
                target_os = "android"
            )
        ))]
        let (parent_limits, parent_generation, parent_platform) = {
            let guard = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            (
                guard.limits.clone(),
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
                target_os = "linux",
                target_os = "freebsd",
                target_os = "android"
            )
        )))]
        let (parent_limits, parent_generation) = {
            let guard = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            (guard.limits.clone(), guard.generation)
        };
        {
            let mut dst = registry
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            dst.limits = parent_limits.clone();
            dst.state.limits = parent_limits;
            dst.generation = parent_generation;
            dst.state.generation = parent_generation;
            #[cfg(all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    windows,
                    target_vendor = "apple",
                    target_os = "linux",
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
        self.with_state(|state| {
            control.check(Stage::Load)?;
            Ok(Self {
                catalog: self.catalog.clone(),
                operation: Mutex::new(()),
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
    /// `Ok(false)` when unchanged or when no native [`PlatformCatalog`] is attached.
    pub fn refresh_platform(&self, control: &dyn Checkpoint) -> Result<bool, Error> {
        control.check(Stage::Admission)?;
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                target_os = "linux",
                target_os = "freebsd",
                target_os = "android"
            )
        ))]
        {
            self.with_state(|state| {
                control.check(Stage::Admission)?;
                let Some(platform) = state.platform.clone() else {
                    return Ok(false);
                };
                let (next_platform, platform_changed) = platform.refreshed(control)?;
                let files_changed = state
                    .sources
                    .prune_changed_files(&mut state.stats, &self.catalog);
                if !platform_changed && !files_changed {
                    return Ok(false);
                }
                if platform_changed {
                    state.platform = Some(next_platform);
                } else {
                    // Files changed on disk while the platform inventory stamp stayed identical:
                    // rebuild platform lookup/alias caches without dropping unchanged admitted bytes.
                    state.platform = Some(platform.invalidate_caches());
                }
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
                target_os = "linux",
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
        self.with_state(|state| {
            #[allow(unused_mut)]
            let mut changed = state.invalidate_paths(&self.catalog, path);
            #[cfg(all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    windows,
                    target_vendor = "apple",
                    target_os = "linux",
                    target_os = "freebsd",
                    target_os = "android"
                )
            ))]
            if let Some(platform) = state.platform.as_ref() {
                state.platform = Some(platform.for_operation());
                changed = true;
            }
            if changed {
                state.bump_generation();
            }
            Ok(changed)
        })
    }

    /// Re-indexes `path` in the backing [`Catalog`] and returns an updated registry that retains
    /// untouched admitted faces and selections while dropping stale entries for `path`.
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    pub fn refresh_path(&self, path: &Path, control: &dyn Checkpoint) -> Result<Self, Error> {
        control.check(Stage::Admission)?;
        let old_catalog_stats = self.catalog.stats();
        let catalog = self.catalog.refresh_path(path, control)?;
        let new_catalog_stats = catalog.stats();
        self.with_state(|state| {
            control.check(Stage::Admission)?;
            let mut next = state.clone();
            next.invalidate_paths(&self.catalog, path);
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
                        target_os = "linux",
                        target_os = "freebsd",
                        target_os = "android"
                    )
                )
            ))]
            next.sources
                .reconcile_catalog(&catalog, &next.limits, &mut next.stats)?;
            #[cfg(not(any(
                all(feature = "system-scan", not(target_family = "wasm")),
                all(
                    feature = "platform-query",
                    not(target_family = "wasm"),
                    any(
                        windows,
                        target_vendor = "apple",
                        target_os = "linux",
                        target_os = "freebsd",
                        target_os = "android"
                    )
                )
            )))]
            {
                next.stats.resident_font_bytes = new_catalog_stats.initial_resident_bytes;
                next.stats.unique_resident_font_bytes = new_catalog_stats.initial_resident_bytes;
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
                    target_os = "linux",
                    target_os = "freebsd",
                    target_os = "android"
                )
            ))]
            {
                next.platform = next.platform.as_ref().map(PlatformCatalog::for_operation);
            }
            next.bump_generation();
            Ok(Self {
                catalog,
                operation: Mutex::new(()),
                state: PublishedState::new(next),
            })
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
        self.select(
            SelectionKey::PostScript(post_script_name.into()),
            Stage::Query,
            control,
            policy,
            |state| self.post_script(state, post_script_name, control),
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
                target_os = "linux",
                target_os = "freebsd",
                target_os = "android"
            )
        ))]
        return self.with_state(|state| {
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
                target_os = "linux",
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
        self.select(
            SelectionKey::Primary(Arc::new(query.clone())),
            Stage::Query,
            control,
            policy,
            |state| self.primary(state, query, control, policy),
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
        self.select(key, Stage::Fallback, control, policy, |state| {
            self.fallback(state, *query, control, policy)
        })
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
        self.with_state(|state| {
            let selected = self.prepare_static(state, candidate, request, false, control)?;
            control.check(stage)?;
            Ok(selected.map(|selected| state.publish(selected).selected))
        })
    }

    fn with_state<T>(&self, run: impl FnOnce(&mut State) -> Result<T, Error>) -> Result<T, Error> {
        let _operation = self
            .operation
            .lock()
            .map_err(|_| Error::State("font registry operation is poisoned"))?;
        // The operation owns the mutable state until publication. Keep the counters available
        // to readers while file and platform work calls the host's checkpoints.
        let state = std::mem::take(
            &mut self
                .state
                .lock()
                .map_err(|_| Error::State("font registry state is poisoned"))?
                .state,
        );
        let mut active = ActiveState {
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
    ) -> Result<Option<FontMatch>, Error> {
        let mut key = key;
        self.with_state(|state| {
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
            let mut bytes = key.heap_bytes();
            let mut new_stack = None;
            let mut default_stack_bytes = 0usize;
            if let Some(font) = key.font() {
                if let Some(interned) = state.authored_stacks.get(font) {
                    *font = Arc::clone(interned);
                } else {
                    default_stack_bytes = size_of::<FontQuery>().saturating_add(font.heap_bytes());
                    bytes = bytes.saturating_add(default_stack_bytes);
                    new_stack = Some(Arc::clone(font));
                }
            }
            let Some(mut pending) = pending else {
                let own_bytes = key.heap_bytes().saturating_add(size_of::<SelectionKey>());
                let stack_bytes = default_stack_bytes;
                let total = state
                    .stats
                    .cached_miss_bytes
                    .saturating_add(own_bytes)
                    .saturating_add(stack_bytes);
                if state.misses.len() < limits.max_cache_entries && total <= limits.max_cache_bytes
                {
                    let tick = state.next_tick();
                    state.stats.cached_miss_bytes = total;
                    state.misses.insert(
                        key,
                        MissRecord {
                            own_bytes,
                            stack_bytes,
                            last_used: tick,
                        },
                    );
                    state.stats.cached_misses = state.misses.len();
                    state.authored_stacks.extend(new_stack);
                }
                return Ok(None);
            };
            // The host adapter retains a materialized face even if pinning it exceeds a quota.
            // For the standalone registry, admission and pinning are an atomic transaction.
            let tick = state.next_tick();
            if policy.is_some() {
                state.commit_admission(&mut pending, tick);
            }
            let entries = state.selections.len().saturating_add(1);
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
            let (own_bytes, stack_bytes) = if let Some(policy) = policy {
                let (fallback_bytes, excluded_instances) = key.fallback_charge();
                let post_script_bytes = key.post_script_charge();
                let total_charge = policy.selection_bytes(
                    SelectionCharge {
                        selected,
                        new_font: new_stack.as_deref(),
                        new_face: !state.charged_faces.contains(&charge_key),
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
                let total_charge = bytes
                    .saturating_add(size_of::<(SelectionKey, SelectionRecord)>())
                    .saturating_add(selected.face.instance_key().heap_bytes())
                    .saturating_add(std::mem::size_of_val(selected.face.variations()))
                    .saturating_add(native_origin_bytes);
                (
                    total_charge.saturating_sub(default_stack_bytes),
                    default_stack_bytes,
                )
            };
            bytes = own_bytes.saturating_add(stack_bytes);
            let total = state.stats.pinned_selection_bytes.saturating_add(bytes);
            check_limit(
                ResourceKind::SelectionBytes,
                total,
                limits.max_selection_bytes,
            )?;
            let mut record = state.publish_at(pending, tick);
            record.own_bytes = own_bytes;
            record.stack_bytes = stack_bytes;
            record.last_used = tick;
            let selected = record.selected.clone();
            state.touch_admitted_face(&selected.face, tick);
            state.selections.insert(key, record);
            state.authored_stacks.extend(new_stack);
            if policy.is_some() {
                state.charged_faces.insert(charge_key);
            }
            state.stats.pinned_selections = entries;
            state.stats.pinned_selection_bytes = total;
            Ok(Some(selected))
        })
    }

    fn primary(
        &self,
        state: &mut State,
        query: &FontQuery,
        control: &dyn Checkpoint,
        policy: Option<&dyn HostSelectionPolicy>,
    ) -> Result<Option<Pending>, Error> {
        self.match_stack(
            state,
            query,
            &CandidateRequest::new(None, false),
            &mut HashSet::new(),
            control,
            policy,
        )
    }

    fn match_stack(
        &self,
        state: &mut State,
        font: &FontQuery,
        request: &CandidateRequest<'_>,
        attempted: &mut HashSet<usize>,
        control: &dyn Checkpoint,
        policy: Option<&dyn HostSelectionPolicy>,
    ) -> Result<Option<Pending>, Error> {
        // With no scanned faces the native service ranks the complete pattern, including
        // aliases and language preferences. When a caller adds scan roots, exhaust each
        // authored family across the catalog and service before moving down the stack.
        let platform = state.has_native_queries();
        if platform && self.catalog.stats().scanned_faces == 0 {
            return self.match_platform(state, font, request, false, control, policy);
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
                                matches.push((ranked_style(font, face), position));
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
                                matches.push((ranked_style(font, face), position));
                            },
                        )?;
                    }
                }
                matches.sort_unstable();
                for (_, position) in matches {
                    if attempted.insert(position)
                        && let Some(pending) = self.prepare_static(
                            state,
                            CatalogFace {
                                catalog: &self.catalog,
                                position,
                            },
                            &candidate_request,
                            false,
                            control,
                        )?
                    {
                        return Ok(Some(pending));
                    }
                }
            } else {
                let chosen = match family {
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
                    FamilyName::Generic(_) => {
                        choose_family(metadata.clone(), family, font, control, stage)?
                    }
                };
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
                target_os = "linux",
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
                    state.stats.preflight_bytes = preflight.get();
                    let result = offer(
                        &mut pending,
                        state.prepare_native(&self.catalog, candidate, &request, false, control)?,
                    );
                    preflight.set(state.stats.preflight_bytes);
                    result
                },
            );
            state.stats.preflight_bytes = preflight.get();
            res?;
            return Ok(pending);
        }
        Ok(None)
    }

    fn match_platform(
        &self,
        _state: &mut State,
        _font: &FontQuery,
        _request: &CandidateRequest<'_>,
        _family_fallback_used: bool,
        _control: &dyn Checkpoint,
        _policy: Option<&dyn HostSelectionPolicy>,
    ) -> Result<Option<Pending>, Error> {
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                target_os = "linux",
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
                    _state.stats.preflight_bytes = preflight.get();
                    let result = offer(
                        &mut pending,
                        _state.prepare_native(
                            &self.catalog,
                            selection.candidate,
                            &_request.with_implicit(implicit),
                            _family_fallback_used || selection.family_fallback_used,
                            _control,
                        )?,
                    );
                    preflight.set(_state.stats.preflight_bytes);
                    result
                },
            );
            _state.stats.preflight_bytes = preflight.get();
            res?;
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
        for &require_exact_variation in passes {
            let request = CandidateRequest::new(Some(query), true);
            #[cfg(feature = "cluster-fallback")]
            let request = request.with_exact_variation(require_exact_variation);
            #[cfg(not(feature = "cluster-fallback"))]
            let _ = require_exact_variation;

            match self.fallback_pass(state, query, &request, control, policy) {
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
    ) -> Result<Option<Pending>, Error> {
        let mut attempted = HashSet::new();
        if let Some(font) = query.font
            && let Some(pending) =
                self.match_stack(state, font, request, &mut attempted, control, policy)?
        {
            return Ok(Some(pending));
        }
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
                continue;
            }
            if let Some(face) = self.prepare_static(state, candidate, request, false, control)? {
                return Ok(Some(face));
            }
        }
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                target_os = "linux",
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
                control,
                &mut |face| {
                    offer(
                        &mut pending,
                        state.prepare_native(
                            &self.catalog,
                            FontCandidate::Native(face),
                            request,
                            false,
                            control,
                        )?,
                    )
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
                        state.stats.preflight_bytes = preflight.get();
                        let result = offer(
                            &mut pending,
                            state.prepare_native(
                                &self.catalog,
                                candidate,
                                request,
                                false,
                                control,
                            )?,
                        );
                        preflight.set(state.stats.preflight_bytes);
                        result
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
        _state: &mut State,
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
            return Ok(if request.supports(face) {
                Pending::matched(face.clone(), MatchSource::Explicit, family_fallback_used)
                    .eligible(request)
            } else {
                None
            });
        }
        #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
        if let Some(face) = candidate.scanned() {
            return _state.prepare_scanned(
                &self.catalog,
                face,
                request,
                family_fallback_used,
                control,
            );
        }
        Err(Error::State("font candidate is absent from its catalog"))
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
        target_os = "linux",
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

impl State {
    fn has_native_queries(&self) -> bool {
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                target_os = "linux",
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
                target_os = "linux",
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
                    target_os = "linux",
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

    fn publish(&mut self, pending: Pending) -> SelectionRecord {
        let tick = self.next_tick();
        self.publish_at(pending, tick)
    }

    fn publish_at(&mut self, mut pending: Pending, tick: u64) -> SelectionRecord {
        self.commit_admission(&mut pending, tick);
        pending.record
    }

    fn commit_admission(&mut self, _pending: &mut Pending, _tick: u64) {
        #[cfg(any(
            all(feature = "system-scan", not(target_family = "wasm")),
            all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    windows,
                    target_vendor = "apple",
                    target_os = "linux",
                    target_os = "freebsd",
                    target_os = "android"
                )
            )
        ))]
        if let Some(admission) = _pending.admission.take() {
            self.sources.commit(admission, &mut self.stats, _tick);
        }
    }

    fn rebuild_authored_stacks(&mut self) {
        let mut surviving_stacks: HashSet<Arc<FontQuery>> = HashSet::new();
        for key in self.selections.keys().chain(self.misses.keys()) {
            if let Some(font) = key.font_ref() {
                surviving_stacks.insert(Arc::clone(font));
            }
        }
        self.authored_stacks = surviving_stacks;
    }

    fn clear_misses(&mut self) -> bool {
        if self.misses.is_empty() {
            return false;
        }
        self.misses.clear();
        self.stats.cached_misses = 0;
        self.stats.cached_miss_bytes = 0;
        self.rebuild_authored_stacks();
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
        order.sort_by_key(|(last_used, _)| *last_used);
        for (_, key) in order {
            if self.misses.len() <= max_entries && self.stats.cached_miss_bytes <= max_bytes {
                break;
            }
            let Some(record) = self.misses.remove(&key) else {
                continue;
            };
            self.stats.cached_miss_bytes = self
                .stats
                .cached_miss_bytes
                .saturating_sub(record.own_bytes);
            if record.stack_bytes > 0
                && let Some(font) = key.font_ref()
            {
                if let Some((_, survivor)) = self
                    .misses
                    .iter_mut()
                    .find(|(other_key, _)| other_key.font_ref() == Some(font))
                {
                    survivor.stack_bytes = survivor.stack_bytes.saturating_add(record.stack_bytes);
                } else {
                    self.stats.cached_miss_bytes = self
                        .stats
                        .cached_miss_bytes
                        .saturating_sub(record.stack_bytes);
                }
            } else if record.stack_bytes > 0 {
                self.stats.cached_miss_bytes = self
                    .stats
                    .cached_miss_bytes
                    .saturating_sub(record.stack_bytes);
            }
        }
        self.stats.cached_misses = self.misses.len();
        if self.misses.is_empty() {
            self.stats.cached_miss_bytes = 0;
        }
        self.rebuild_authored_stacks();
    }

    fn retain_selections(
        &mut self,
        mut keep: impl FnMut(&SelectionKey, &SelectionRecord) -> bool,
    ) -> bool {
        let selections_before = self.selections.len();
        let mut removed_own_bytes = 0usize;
        let mut evicted_stack_charges: Vec<(Arc<FontQuery>, usize)> = Vec::new();
        self.selections.retain(|key, record| {
            if keep(key, record) {
                true
            } else {
                removed_own_bytes = removed_own_bytes.saturating_add(record.own_bytes);
                if record.stack_bytes > 0
                    && let Some(font) = key.font_ref()
                {
                    evicted_stack_charges.push((Arc::clone(font), record.stack_bytes));
                }
                false
            }
        });
        let mut removed_stack_bytes = 0usize;
        for (font, stack_bytes) in evicted_stack_charges {
            if let Some((_, survivor)) = self
                .selections
                .iter_mut()
                .find(|(key, _)| key.font_ref() == Some(&font))
            {
                survivor.stack_bytes = survivor.stack_bytes.saturating_add(stack_bytes);
            } else {
                removed_stack_bytes = removed_stack_bytes.saturating_add(stack_bytes);
            }
        }
        self.rebuild_authored_stacks();
        if self.selections.len() != selections_before {
            self.stats.pinned_selections = self.selections.len();
            if self.selections.is_empty() {
                self.stats.pinned_selection_bytes = 0;
            } else {
                self.stats.pinned_selection_bytes = self
                    .stats
                    .pinned_selection_bytes
                    .saturating_sub(removed_own_bytes.saturating_add(removed_stack_bytes));
            }
            self.charged_faces.retain(|(face_key, is_explicit)| {
                self.selections.values().any(|record| {
                    record.selected.face.face_key() == *face_key
                        && (record.selected.source == MatchSource::Explicit) == *is_explicit
                })
            });
            true
        } else {
            false
        }
    }

    fn evict_resident_to(&mut self, _catalog: &Catalog, _target_resident_bytes: usize) {
        #[cfg(any(
            all(feature = "system-scan", not(target_family = "wasm")),
            all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    windows,
                    target_vendor = "apple",
                    target_os = "linux",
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
                    if record.selected.source == MatchSource::Explicit {
                        return true;
                    }
                    if evicted.faces.contains(&record.selected.face.face_key()) {
                        return false;
                    }
                    if record
                        .selected
                        .face
                        .provenance()
                        .path()
                        .is_some_and(|path| evicted.paths.contains(path))
                    {
                        return false;
                    }
                    #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
                    if record
                        .origin
                        .as_ref()
                        .and_then(|origin| origin.path.as_deref())
                        .is_some_and(|path| evicted.paths.contains(path))
                    {
                        return false;
                    }
                    true
                });
            }
        }
    }

    fn trim_caches_gentle(&mut self, catalog: &Catalog) {
        self.clear_misses();
        let floor = catalog.stats().initial_resident_bytes;
        let dynamic_bytes = self.stats.resident_font_bytes.saturating_sub(floor);
        if dynamic_bytes > 0 {
            self.evict_resident_to(catalog, floor.saturating_add(dynamic_bytes / 2));
        }
        let target_selections = self.selections.len() / 2;
        if self.selections.len() > target_selections && self.selections.len() > 1 {
            let mut order: Vec<(u64, SelectionKey)> = self
                .selections
                .iter()
                .map(|(key, record)| (record.last_used, key.clone()))
                .collect();
            order.sort_by_key(|(last_used, _)| *last_used);
            let evict_count = self.selections.len().saturating_sub(target_selections);
            let evict_keys: HashSet<SelectionKey> = order
                .into_iter()
                .take(evict_count)
                .map(|(_, key)| key)
                .collect();
            self.retain_selections(|key, _| !evict_keys.contains(key));
        }
    }

    fn clear_caches(&mut self, catalog: &Catalog) {
        self.misses.clear();
        self.selections.clear();
        self.authored_stacks.clear();
        self.charged_faces.clear();
        self.stats.cached_misses = 0;
        self.stats.cached_miss_bytes = 0;
        self.stats.pinned_selections = 0;
        self.stats.pinned_selection_bytes = 0;
        #[cfg(any(
            all(feature = "system-scan", not(target_family = "wasm")),
            all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    windows,
                    target_vendor = "apple",
                    target_os = "linux",
                    target_os = "freebsd",
                    target_os = "android"
                )
            )
        ))]
        self.sources.clear(&mut self.stats, catalog);
        #[cfg(not(any(
            all(feature = "system-scan", not(target_family = "wasm")),
            all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    windows,
                    target_vendor = "apple",
                    target_os = "linux",
                    target_os = "freebsd",
                    target_os = "android"
                )
            )
        )))]
        let _ = catalog;
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                target_os = "linux",
                target_os = "freebsd",
                target_os = "android"
            )
        ))]
        if let Some(platform) = self.platform.as_ref() {
            self.platform = Some(platform.for_operation());
        }
        self.bump_generation();
    }

    #[cfg(not(target_family = "wasm"))]
    fn invalidate_paths(&mut self, catalog: &Catalog, path: &Path) -> bool {
        let mut match_paths = HashSet::new();
        match_paths.insert(path.to_path_buf());
        if let Some(canon) = crate::catalog::canonicalize_or_parent(path) {
            match_paths.insert(canon);
        }
        #[cfg(any(
            all(feature = "fs", not(target_family = "wasm")),
            all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    windows,
                    target_vendor = "apple",
                    target_os = "linux",
                    target_os = "freebsd",
                    target_os = "android"
                )
            )
        ))]
        loop {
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
                    target_os = "linux",
                    target_os = "freebsd",
                    target_os = "android"
                )
            )
        ))]
        self.sources.expand_aliases(&mut match_paths);

        let mut changed = false;
        #[cfg(any(
            all(feature = "system-scan", not(target_family = "wasm")),
            all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    windows,
                    target_vendor = "apple",
                    target_os = "linux",
                    target_os = "freebsd",
                    target_os = "android"
                )
            )
        ))]
        {
            changed |= self
                .sources
                .invalidate_paths(&match_paths, &mut self.stats, catalog);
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
                    target_os = "linux",
                    target_os = "freebsd",
                    target_os = "android"
                )
            )
        )))]
        let _ = catalog;

        let path_matches = |candidate: Option<&Path>| {
            candidate.is_some_and(|candidate| {
                match_paths.contains(candidate)
                    || crate::catalog::canonicalize_or_parent(candidate)
                        .is_some_and(|canon| match_paths.contains(&canon))
            })
        };
        changed |= self.clear_misses();
        changed |= self.retain_selections(|_, record| {
            let provenance_match = path_matches(record.selected.face.provenance().path());
            #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
            let origin_match = record
                .origin
                .as_ref()
                .and_then(|origin| origin.path.as_deref())
                .is_some_and(|candidate| path_matches(Some(candidate)));
            #[cfg(not(all(feature = "platform-query", target_vendor = "apple")))]
            let origin_match = false;
            !(provenance_match || origin_match)
        });
        changed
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
