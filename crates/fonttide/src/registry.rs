//! Operation-local lazy admission and atomic selection snapshots.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use crate::budget::{ResourceKind, check_limit};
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
        target_os = "linux",
        target_os = "freebsd",
        target_os = "macos"
    )
))]
use crate::platform::PlatformCatalog;
#[cfg(all(feature = "platform-query", target_os = "macos"))]
use crate::platform::{FontCandidate, coretext};

#[cfg(any(
    all(feature = "system-scan", not(target_family = "wasm")),
    all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(
            windows,
            target_os = "linux",
            target_os = "freebsd",
            target_os = "macos"
        )
    )
))]
mod admission;
#[cfg(all(
    feature = "platform-query",
    not(target_family = "wasm"),
    any(
        windows,
        target_os = "linux",
        target_os = "freebsd",
        target_os = "macos"
    )
))]
mod platform_file;
#[cfg(all(feature = "platform-query", target_os = "macos"))]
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
    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(
            windows,
            target_os = "linux",
            target_os = "freebsd",
            target_os = "macos"
        )
    ))]
    platform: Option<PlatformCatalog>,
}

#[derive(Clone, Default)]
struct State {
    stats: RegistryStats,
    selections: HashMap<SelectionKey, SelectionRecord>,
    misses: HashSet<SelectionKey>,
    authored_stacks: HashSet<Arc<FontQuery>>,
    charged_faces: HashSet<(FaceKey, bool)>,
    #[cfg(any(
        all(feature = "system-scan", not(target_family = "wasm")),
        all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_os = "linux",
                target_os = "freebsd",
                target_os = "macos"
            )
        )
    ))]
    sources: admission::Sources,
}

struct PublishedState {
    stats: RegistryStats,
    state: State,
}

impl PublishedState {
    fn new(state: State) -> Mutex<Self> {
        Mutex::new(Self {
            stats: state.stats,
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
        published.state = std::mem::take(&mut self.state);
    }
}

#[derive(Clone)]
struct SelectionRecord {
    selected: FontMatch,
    #[cfg(all(feature = "platform-query", target_os = "macos"))]
    origin: Option<coretext::NativeFace>,
}

impl SelectionRecord {
    fn native_origin_bytes(&self) -> usize {
        #[cfg(all(feature = "platform-query", target_os = "macos"))]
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
        #[cfg(all(feature = "platform-query", target_os = "macos"))]
        return size_of::<Option<coretext::NativeFace>>();
        #[cfg(not(all(feature = "platform-query", target_os = "macos")))]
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
                target_os = "linux",
                target_os = "freebsd",
                target_os = "macos"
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
                },
                #[cfg(all(feature = "platform-query", target_os = "macos"))]
                origin: None,
            },
            #[cfg(any(
                all(feature = "system-scan", not(target_family = "wasm")),
                all(
                    feature = "platform-query",
                    not(target_family = "wasm"),
                    any(
                        windows,
                        target_os = "linux",
                        target_os = "freebsd",
                        target_os = "macos"
                    )
                )
            ))]
            admission: None,
        }
    }

    fn eligible(self, request: &CandidateRequest<'_>) -> Option<Self> {
        let key = self.record.selected.face.instance_key();
        (request.cluster.is_none_or(|cluster| {
            !cluster.excluded.contains(key)
                && cluster.base.is_none_or(|face| face.instance_key() != key)
        }))
        .then_some(self)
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
        Self {
            #[cfg(all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    windows,
                    target_os = "linux",
                    target_os = "freebsd",
                    target_os = "macos"
                )
            ))]
            platform: catalog.platform().cloned(),
            catalog,
            operation: Mutex::new(()),
            state: PublishedState::new(State {
                stats: RegistryStats {
                    input_files: stats.input_files,
                    input_bytes: stats.input_bytes,
                    admitted_faces: stats.initial_faces,
                    resident_font_bytes: stats.initial_resident_bytes,
                    unique_resident_font_bytes: stats.initial_resident_bytes,
                    ..RegistryStats::default()
                },
                ..State::default()
            }),
        }
    }

    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    pub fn stats(&self) -> RegistryStats {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .stats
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
                target_os = "linux",
                target_os = "freebsd",
                target_os = "macos"
            )
        ))]
        let registry = Self {
            platform: self.platform.as_ref().map(PlatformCatalog::for_operation),
            ..registry
        };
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
                #[cfg(all(
                    feature = "platform-query",
                    not(target_family = "wasm"),
                    any(
                        windows,
                        target_os = "linux",
                        target_os = "freebsd",
                        target_os = "macos"
                    )
                ))]
                platform: self.platform.clone(),
            })
        })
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
            if let Some(record) = state.selections.get(&key) {
                return Ok(Some(record.selected.clone()));
            }
            if state.misses.contains(&key) {
                return Ok(None);
            }
            let outcome = prepare(state);
            if !matches!(outcome, Err(Error::Aborted(_))) {
                control.check(stage)?;
            }
            let pending = outcome?;
            let limits = self.catalog.limits();
            let mut bytes = key.heap_bytes();
            let mut new_stack = None;
            if let Some(font) = key.font() {
                if let Some(interned) = state.authored_stacks.get(font) {
                    *font = Arc::clone(interned);
                } else {
                    bytes = bytes
                        .saturating_add(size_of::<FontQuery>())
                        .saturating_add(font.heap_bytes());
                    new_stack = Some(Arc::clone(font));
                }
            }
            let Some(mut pending) = pending else {
                let total = state
                    .stats
                    .cached_miss_bytes
                    .saturating_add(bytes)
                    .saturating_add(size_of::<SelectionKey>());
                if state.misses.len() < limits.max_cache_entries && total <= limits.max_cache_bytes
                {
                    state.stats.cached_miss_bytes = total;
                    state.misses.insert(key);
                    state.stats.cached_misses = state.misses.len();
                    state.authored_stacks.extend(new_stack);
                }
                return Ok(None);
            };
            // The host adapter retains a materialized face even if pinning it exceeds a quota.
            // For the standalone registry, admission and pinning are an atomic transaction.
            if policy.is_some() {
                state.commit_admission(&mut pending);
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
            bytes = if let Some(policy) = policy {
                let (fallback_bytes, excluded_instances) = key.fallback_charge();
                policy.selection_bytes(
                    SelectionCharge {
                        selected,
                        new_font: new_stack.as_deref(),
                        new_face: !state.charged_faces.contains(&charge_key),
                        fallback_bytes,
                        excluded_instances,
                        native_origin_bytes: native_origin_bytes
                            + SelectionRecord::native_origin_size(),
                    },
                    control,
                )?
            } else {
                bytes
                    .saturating_add(size_of::<(SelectionKey, SelectionRecord)>())
                    .saturating_add(selected.face.instance_key().heap_bytes())
                    .saturating_add(std::mem::size_of_val(selected.face.variations()))
                    .saturating_add(native_origin_bytes)
            };
            let total = state.stats.pinned_selection_bytes.saturating_add(bytes);
            check_limit(
                ResourceKind::SelectionBytes,
                total,
                limits.max_selection_bytes,
            )?;
            let record = state.publish(pending);
            let selected = record.selected.clone();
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
        let platform = self.has_native_queries();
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
            let candidate_request =
                CandidateRequest::new(request.cluster, !matches!(family, FamilyName::Named(_)));
            if request.cluster.is_some() {
                let mut matches = Vec::new();
                visit_family(
                    metadata.clone(),
                    family,
                    control,
                    stage,
                    |position, face| {
                        matches.push((ranked_style(font, face), position));
                    },
                )?;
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
            } else if let Some(position) =
                choose_family(metadata.clone(), family, font, control, stage)?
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
                target_os = "linux",
                target_os = "freebsd",
                target_os = "macos"
            )
        ))]
        if let Some(platform) = &self.platform {
            let mut pending = None;
            platform.select(
                _font,
                crate::platform::ExplicitFaces::new(self.catalog.initial_faces(), _policy),
                _request.fallback,
                _control,
                &mut |selection, implicit| {
                    offer(
                        &mut pending,
                        _state.prepare_native(
                            &self.catalog,
                            selection.candidate,
                            &CandidateRequest::new(_request.cluster, implicit),
                            _family_fallback_used || selection.family_fallback_used,
                            _control,
                        )?,
                    )
                },
            )?;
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
        let request = CandidateRequest::new(Some(query), true);
        let mut attempted = HashSet::new();
        if let Some(font) = query.font
            && let Some(pending) =
                self.match_stack(state, font, &request, &mut attempted, control, policy)?
        {
            return Ok(Some(pending));
        }
        for (position, candidate) in self.catalog.faces().enumerate() {
            control.check(Stage::Fallback)?;
            if attempted.contains(&position) {
                continue;
            }
            let metadata = candidate.metadata();
            if !self.has_native_queries()
                && query.base.is_some_and(|base| {
                    let base = base.metadata();
                    base.style != metadata.style
                        && base.weight != metadata.weight
                        && base.stretch != metadata.stretch
                })
            {
                continue;
            }
            if let Some(face) = self.prepare_static(state, candidate, &request, false, control)? {
                return Ok(Some(face));
            }
        }
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_os = "linux",
                target_os = "freebsd",
                target_os = "macos"
            )
        ))]
        if let (Some(_platform), Some(fallback)) = (&self.platform, request.fallback) {
            let mut pending = None;
            let base = query.base.map(ResolvedFace::metadata);
            #[cfg(target_os = "macos")]
            let origin = match query.base {
                Some(base) => state.native_origin(query.font, base, control)?,
                None => None,
            };
            let mut accept = |candidate| {
                offer(
                    &mut pending,
                    state.prepare_native(&self.catalog, candidate, &request, false, control)?,
                )
            };
            #[cfg(target_os = "macos")]
            coretext::fallback_candidates(fallback, base, origin.as_ref(), control, &mut |face| {
                accept(FontCandidate::Native(face))
            })?;
            #[cfg(not(target_os = "macos"))]
            _platform.fallback(fallback, base, control, &mut accept)?;
            return Ok(pending);
        }
        Ok(None)
    }

    fn has_native_queries(&self) -> bool {
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_os = "linux",
                target_os = "freebsd",
                target_os = "macos"
            )
        ))]
        return self.platform.is_some();
        #[cfg(not(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_os = "linux",
                target_os = "freebsd",
                target_os = "macos"
            )
        )))]
        false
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

#[cfg(all(
    feature = "platform-query",
    not(target_family = "wasm"),
    any(
        windows,
        target_os = "linux",
        target_os = "freebsd",
        target_os = "macos"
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
    fn publish(&mut self, mut pending: Pending) -> SelectionRecord {
        self.commit_admission(&mut pending);
        pending.record
    }

    fn commit_admission(&mut self, _pending: &mut Pending) {
        #[cfg(any(
            all(feature = "system-scan", not(target_family = "wasm")),
            all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    windows,
                    target_os = "linux",
                    target_os = "freebsd",
                    target_os = "macos"
                )
            )
        ))]
        if let Some(admission) = _pending.admission.take() {
            self.sources.commit(admission, &mut self.stats);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum SelectionKey {
    Primary(Arc<FontQuery>),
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

    fn font(&mut self) -> Option<&mut Arc<FontQuery>> {
        match self {
            Self::Primary(font) => Some(font),
            Self::Fallback { font, .. } => font.as_mut(),
        }
    }

    fn heap_bytes(&self) -> usize {
        match self {
            Self::Primary(_) => 0,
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
