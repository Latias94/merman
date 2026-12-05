//! Operation-local lazy admission and atomic selection snapshots.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::budget::{ResourceKind, check_limit};
use crate::catalog::{Catalog, CatalogFace};
use crate::control::{Checkpoint, NoopCheckpoint, Stage};
use crate::error::Error;
use crate::face::{InstanceKey, ResolvedFace};
use crate::query::{
    ClusterQuery, FamilyName, FontMatch, FontQuery, MatchSource, TextDirection, choose_family,
};

#[cfg(all(
    feature = "platform-query",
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

/// An operation-local resolver. Cold selection, admission, and pinning are serialized.
///
/// Checkpoints may collect host accounting and return typed errors. They must
/// not call back into the same registry, which can be locked at a checkpoint.
pub struct FontRegistry {
    catalog: Catalog,
    state: Mutex<State>,
    #[cfg(all(
        feature = "platform-query",
        any(
            windows,
            target_os = "linux",
            target_os = "freebsd",
            target_os = "macos"
        )
    ))]
    platform: Option<PlatformCatalog>,
}

#[derive(Clone)]
struct State {
    stats: RegistryStats,
    selections: HashMap<SelectionKey, SelectionRecord>,
    misses: HashSet<SelectionKey>,
    authored_stacks: HashSet<Arc<FontQuery>>,
    #[cfg(any(
        all(feature = "system-scan", not(target_family = "wasm")),
        all(
            feature = "platform-query",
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

#[derive(Clone)]
struct SelectionRecord {
    selected: FontMatch,
    #[cfg(all(feature = "platform-query", target_os = "macos"))]
    origin: Option<coretext::NativeFace>,
}

struct Pending {
    record: SelectionRecord,
    #[cfg(any(
        all(feature = "system-scan", not(target_family = "wasm")),
        all(
            feature = "platform-query",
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
                any(
                    windows,
                    target_os = "linux",
                    target_os = "freebsd",
                    target_os = "macos"
                )
            ))]
            platform: catalog.platform().map(PlatformCatalog::for_operation),
            catalog,
            state: Mutex::new(State {
                stats: RegistryStats {
                    input_files: stats.input_files,
                    input_bytes: stats.input_bytes,
                    admitted_faces: stats.initial_faces,
                    resident_font_bytes: stats.initial_resident_bytes,
                    unique_resident_font_bytes: stats.initial_resident_bytes,
                    ..RegistryStats::default()
                },
                selections: HashMap::new(),
                misses: HashSet::new(),
                authored_stacks: HashSet::new(),
                #[cfg(any(
                    all(feature = "system-scan", not(target_family = "wasm")),
                    all(
                        feature = "platform-query",
                        any(
                            windows,
                            target_os = "linux",
                            target_os = "freebsd",
                            target_os = "macos"
                        )
                    )
                ))]
                sources: admission::Sources::default(),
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
        Self::new(self.catalog.clone())
    }

    /// Copies this operation's admissions and selections, sharing their immutable bytes.
    /// Future admissions and selection records belong only to the registry making them.
    pub fn fork_snapshot(&self) -> Result<Self, Error> {
        self.fork_snapshot_with(&NoopCheckpoint)
    }

    /// Checks the active host policy under the same gate as selection and admission.
    pub fn fork_snapshot_with(&self, control: &dyn Checkpoint) -> Result<Self, Error> {
        control.check(Stage::Load)?;
        let state = self.lock()?;
        control.check(Stage::Load)?;
        Ok(Self {
            catalog: self.catalog.clone(),
            state: Mutex::new(state.clone()),
            #[cfg(all(
                feature = "platform-query",
                any(
                    windows,
                    target_os = "linux",
                    target_os = "freebsd",
                    target_os = "macos"
                )
            ))]
            platform: self.platform.clone(),
        })
    }

    /// Resolves a preferred family and pins the selected instance for this operation.
    pub fn resolve(
        &self,
        query: &FontQuery,
        control: &dyn Checkpoint,
    ) -> Result<Option<FontMatch>, Error> {
        control.check(Stage::Query)?;
        self.check_query(query.heap_bytes())?;
        self.select(
            SelectionKey::Primary(Arc::new(query.clone())),
            Stage::Query,
            control,
            |state| self.primary(state, query, control),
        )
    }

    /// Selects an alternative instance for a caller-segmented cluster.
    /// Without `cluster-fallback`, only single-scalar requests are supported.
    pub fn resolve_fallback(
        &self,
        query: &ClusterQuery<'_>,
        control: &dyn Checkpoint,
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
        self.check_query(bytes)?;
        let key = SelectionKey::Fallback {
            font: query.font.map(|font| Arc::new(font.clone())),
            text: query.text.into(),
            language: query.language.map(Into::into),
            direction: query.direction,
            base: query.base.map(|face| face.instance_key().clone()),
            excluded: query.excluded.to_vec(),
        };
        self.select(key, Stage::Fallback, control, |state| {
            self.fallback(state, *query, control)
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
        control.check(Stage::Load)?;
        if !Arc::ptr_eq(&self.catalog.0, &candidate.catalog.0) {
            return Err(Error::InvalidQuery(
                "font candidate belongs to another catalog",
            ));
        }
        let mut state = self.lock()?;
        let selected = self
            .prepare_static(
                &mut state,
                candidate,
                &CandidateRequest::new(None, false),
                false,
                control,
            )?
            .ok_or(Error::State("catalog candidate could not be admitted"))?;
        control.check(Stage::Load)?;
        Ok(state.publish(selected).selected.face)
    }

    fn lock(&self) -> Result<MutexGuard<'_, State>, Error> {
        self.state
            .lock()
            .map_err(|_| Error::State("font registry state is poisoned"))
    }

    fn check_query(&self, bytes: usize) -> Result<(), Error> {
        check_limit(
            ResourceKind::QueryBytes,
            bytes,
            self.catalog.limits().max_query_bytes,
        )
    }

    fn select(
        &self,
        mut key: SelectionKey,
        stage: Stage,
        control: &dyn Checkpoint,
        prepare: impl FnOnce(&mut State) -> Result<Option<Pending>, Error>,
    ) -> Result<Option<FontMatch>, Error> {
        let mut state = self.lock()?;
        control.check(stage)?;
        if let Some(record) = state.selections.get(&key) {
            return Ok(Some(record.selected.clone()));
        }
        if state.misses.contains(&key) {
            return Ok(None);
        }
        let outcome = prepare(&mut state);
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
        let Some(pending) = pending else {
            let total = state
                .stats
                .cached_miss_bytes
                .saturating_add(bytes)
                .saturating_add(size_of::<SelectionKey>());
            if state.misses.len() < limits.max_cache_entries && total <= limits.max_cache_bytes {
                state.stats.cached_miss_bytes = total;
                state.misses.insert(key);
                state.stats.cached_misses = state.misses.len();
                state.authored_stacks.extend(new_stack);
            }
            return Ok(None);
        };
        let entries = state.selections.len().saturating_add(1);
        check_limit(
            ResourceKind::SelectionEntries,
            entries,
            limits.max_selection_entries,
        )?;
        bytes = bytes
            .saturating_add(size_of::<(SelectionKey, SelectionRecord)>())
            .saturating_add(pending.record.selected.face.instance_key().heap_bytes())
            .saturating_add(std::mem::size_of_val(
                pending.record.selected.face.variations(),
            ));
        #[cfg(all(feature = "platform-query", target_os = "macos"))]
        if let Some(origin) = &pending.record.origin {
            bytes = bytes
                .saturating_add(origin.diagnostic_path().as_os_str().len())
                .saturating_add(origin.family.len())
                .saturating_add(origin.post_script_name.len())
                .saturating_add(std::mem::size_of_val(origin.variations.as_slice()));
        }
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
        state.stats.pinned_selections = entries;
        state.stats.pinned_selection_bytes = total;
        Ok(Some(selected))
    }

    fn primary(
        &self,
        state: &mut State,
        query: &FontQuery,
        control: &dyn Checkpoint,
    ) -> Result<Option<Pending>, Error> {
        #[cfg(all(
            feature = "platform-query",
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
                query,
                self.catalog.initial_faces(),
                None,
                control,
                &mut |selection, implicit| {
                    offer(
                        &mut pending,
                        state.prepare_native(
                            &self.catalog,
                            selection.candidate,
                            &CandidateRequest::new(None, implicit),
                            selection.family_fallback_used,
                            control,
                        )?,
                    )
                },
            )?;
            if pending.is_some() {
                return Ok(pending);
            }
            if self.catalog.stats().scanned_faces == 0 {
                return Ok(None);
            }
        }
        let generic = query.family_fallback.map(FamilyName::Generic);
        for (index, family) in query.families.iter().chain(generic.as_ref()).enumerate() {
            let Some(position) = choose_family(
                self.catalog.faces().map(|face| face.metadata()),
                family,
                query,
                control,
                Stage::Query,
            )?
            else {
                continue;
            };
            let candidate = CatalogFace {
                catalog: &self.catalog,
                position,
            };
            let family_fallback_used = index == query.families.len();
            if let Some(pending) = self.prepare_static(
                state,
                candidate,
                &CandidateRequest::new(None, false),
                family_fallback_used,
                control,
            )? {
                return Ok(Some(pending));
            }
        }
        Ok(None)
    }

    fn fallback(
        &self,
        state: &mut State,
        query: ClusterQuery<'_>,
        control: &dyn Checkpoint,
    ) -> Result<Option<Pending>, Error> {
        let request = CandidateRequest::new(Some(query), true);
        #[cfg(all(
            feature = "platform-query",
            any(
                windows,
                target_os = "linux",
                target_os = "freebsd",
                target_os = "macos"
            )
        ))]
        if let Some(platform) = &self.platform
            && let Some(font) = query.font
        {
            let mut pending = None;
            platform.select(
                font,
                self.catalog.initial_faces(),
                request.fallback,
                control,
                &mut |selection, implicit| {
                    offer(
                        &mut pending,
                        state.prepare_native(
                            &self.catalog,
                            selection.candidate,
                            &CandidateRequest::new(Some(query), implicit),
                            selection.family_fallback_used,
                            control,
                        )?,
                    )
                },
            )?;
            if pending.is_some() {
                return Ok(pending);
            }
        }
        for candidate in self.catalog.faces() {
            control.check(Stage::Fallback)?;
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
            any(
                windows,
                target_os = "linux",
                target_os = "freebsd",
                target_os = "macos"
            )
        ))]
        if let (Some(_platform), Some(base), Some(fallback)) =
            (&self.platform, query.base, request.fallback)
        {
            let mut pending = None;
            #[cfg(target_os = "macos")]
            let origin = state.native_origin(query.font, base, control)?;
            let mut accept = |candidate| {
                offer(
                    &mut pending,
                    state.prepare_native(&self.catalog, candidate, &request, false, control)?,
                )
            };
            #[cfg(target_os = "macos")]
            coretext::fallback_candidates(
                fallback,
                base.metadata(),
                origin.as_ref(),
                control,
                &mut |face| accept(FontCandidate::Native(face)),
            )?;
            #[cfg(not(target_os = "macos"))]
            _platform.fallback(fallback, base, control, &mut accept)?;
            return Ok(pending);
        }
        Ok(None)
    }

    fn has_native_queries(&self) -> bool {
        #[cfg(all(
            feature = "platform-query",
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
    fn publish(&mut self, pending: Pending) -> SelectionRecord {
        #[cfg(any(
            all(feature = "system-scan", not(target_family = "wasm")),
            all(
                feature = "platform-query",
                any(
                    windows,
                    target_os = "linux",
                    target_os = "freebsd",
                    target_os = "macos"
                )
            )
        ))]
        if let Some(admission) = pending.admission {
            self.sources.commit(admission, &mut self.stats);
        }
        pending.record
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
