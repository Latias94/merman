//! Lazy selection under the registry operation gate.
use super::{
    Catalog, CatalogFace, FontRegistry, HostSelectionPolicy, RegistryStats, ResidentEvictionPolicy,
    State, admission::Sources, is_missing_source_error,
};
use crate::{
    Checkpoint, ContentDigest, Error, FamilyName, FontQuery, FontSnapshot, LocatedClusterQuery,
    LocatedFace, MatchSource, MaterializeMode, MaterializeOptions, ResolvedFace, Stage,
    TableSnapshotFilter,
    budget::{FontByteBudget, ResourceKind},
    error::source_changed,
    materialize::{FaceInfo, LocatedSource, SourceIdentity, validate_output},
    query::{ranked_style, visit_family},
};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::Arc,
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
mod native;

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct SnapshotKey {
    identity: SourceIdentity,
    index: u32,
    filter: TableSnapshotFilter,
    bitmap_strikes: crate::BitmapStrikeFilter,
}

impl SnapshotKey {
    #[cfg(not(target_family = "wasm"))]
    pub(super) fn path(&self) -> Option<&Path> {
        match &self.identity {
            SourceIdentity::Memory(_) => None,
            #[cfg(all(feature = "platform-query", windows))]
            SourceIdentity::DirectWrite(_) => None,
            #[cfg(feature = "fs")]
            SourceIdentity::Disk { path, .. } => Some(path),
            #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
            SourceIdentity::CoreText(face, _) => face.path.as_deref(),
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
    pub(super) fn changed(&self) -> bool {
        match &self.identity {
            SourceIdentity::Disk { path, stamp, .. } => crate::source::FileStamp::probe(path)
                .indicates_change_from(crate::source::FileStampProbe::Present(*stamp)),
            #[cfg(target_vendor = "apple")]
            SourceIdentity::CoreText(face, Some(stamp)) => {
                face.path.as_deref().is_some_and(|path| {
                    crate::source::FileStamp::probe(path)
                        .indicates_change_from(crate::source::FileStampProbe::Present(*stamp))
                })
            }
            _ => false,
        }
    }
}

#[derive(Clone)]
pub(super) struct CachedSnapshot {
    pub(super) bytes: Arc<[u8]>,
    pub(super) digest: ContentDigest,
    pub(super) last_used: u64,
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
    pub(super) platform: bool,
}

pub(super) type SnapshotCache = HashMap<SnapshotKey, CachedSnapshot>;

impl Sources {
    pub(super) fn unique_snapshot_bytes(&self, catalog: &Catalog) -> usize {
        let mut seen = HashSet::new();
        self.snapshot_cache
            .values()
            .filter(|entry| {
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
                if self.blobs.contains_key(&entry.digest) {
                    return false;
                }
                !catalog.0.blobs.contains_key(&entry.digest) && seen.insert(entry.digest)
            })
            .map(|entry| entry.bytes.len())
            .sum()
    }

    pub(super) fn recount_snapshots(&self, catalog: &Catalog, stats: &mut RegistryStats) {
        let floor = catalog.stats().initial_resident_bytes;
        stats.resident_font_bytes = floor.saturating_add(self.snapshot_charged_bytes);
        stats.unique_resident_font_bytes =
            floor.saturating_add(self.unique_snapshot_bytes(catalog));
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
            stats.unique_resident_font_bytes += self
                .blobs
                .values()
                .map(|data| data.as_bytes().len())
                .sum::<usize>();
        }
    }

    #[cfg(not(target_family = "wasm"))]
    pub(super) fn remove_snapshots(
        &mut self,
        catalog: &Catalog,
        stats: &mut RegistryStats,
        remove: impl Fn(&SnapshotKey, &CachedSnapshot) -> bool,
    ) -> bool {
        let before = self.snapshot_charged_bytes;
        self.snapshot_cache.retain(|key, value| {
            if !remove(key, value) {
                return true;
            }
            self.snapshot_charged_bytes -= value.bytes.len();
            false
        });
        if before == self.snapshot_charged_bytes {
            return false;
        }
        self.recount_snapshots(catalog, stats);
        true
    }
}

fn evaluate_located_fallback(
    mut located: LocatedFace,
    query: &LocatedClusterQuery<'_>,
    implicit: bool,
    require_exact_variation: bool,
    control: &dyn Checkpoint,
) -> Result<Option<LocatedFace>, Error> {
    if query.excludes_located(&located) {
        return Ok(None);
    }
    let variation_match = match located.supports_located_fallback(
        query,
        implicit,
        require_exact_variation,
        control,
    ) {
        Ok(Some(variation_match)) => variation_match,
        Ok(None) | Err(Error::InvalidFont { .. }) => return Ok(None),
        Err(error) => return Err(error),
    };
    located.variation_match = variation_match;
    Ok(Some(located))
}

impl FontRegistry {
    /// Select a primary face using the registry's normal family and style ranking.
    /// No font is admitted and no selection is pinned.
    pub fn locate(
        &self,
        query: &FontQuery,
        control: &dyn Checkpoint,
    ) -> Result<Option<LocatedFace>, Error> {
        self.locate_primary(query, control, None)
    }

    /// Select a primary face using an adapter's explicit matching policy without admitting
    /// full font bytes or pinning a selection.
    pub fn locate_with_policy(
        &self,
        query: &FontQuery,
        control: &dyn Checkpoint,
        policy: &dyn HostSelectionPolicy,
    ) -> Result<Option<LocatedFace>, Error> {
        self.locate_primary(query, control, Some(policy))
    }

    fn locate_primary(
        &self,
        query: &FontQuery,
        control: &dyn Checkpoint,
        policy: Option<&dyn HostSelectionPolicy>,
    ) -> Result<Option<LocatedFace>, Error> {
        self.with_state_cancellable(Some((control, Stage::Query)), |state| {
            self.check_query(query.heap_bytes())?;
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
            if self.catalog.stats().scanned_faces == 0 && state.platform.is_some() {
                return self.locate_native(state, query, policy, None, control);
            }
            let generic = query.family_fallback.map(FamilyName::Generic);
            let initial_len = self.catalog.initial_faces().len();
            for (index, family) in query.families.iter().chain(generic.as_ref()).enumerate() {
                control.check(Stage::Query)?;
                let fallback = index == query.families.len();
                let position = if let Some(policy) = policy {
                    policy
                        .explicit_face(family, query)
                        .filter(|&pos| pos < initial_len)
                        .or(self.primary_scanned_position(family, query, control, Stage::Query)?)
                } else {
                    self.primary_position(family, query, control, Stage::Query)?
                };
                if let Some(face) = position.and_then(|pos| self.catalog.face(pos)) {
                    let mut located = self.local_face(state, face)?;
                    located.fallback = fallback;
                    return Ok(Some(located));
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
                if state.platform.is_some() {
                    let single = FontQuery {
                        families: vec![family.clone()],
                        family_fallback: None,
                        ..query.clone()
                    };
                    if let Some(mut located) =
                        self.locate_native(state, &single, policy, None, control)?
                    {
                        located.fallback |= fallback;
                        return Ok(Some(located));
                    }
                }
            }
            Ok(None)
        })
    }

    /// Select an alternative [`LocatedFace`] for a caller-segmented cluster using the
    /// registry's full two-pass (`ExactVariation -> Nominal`) ranking across the authored
    /// family stack, catalog, and native cascade without admitting full font bytes.
    ///
    /// Without `cluster-fallback`, only single-scalar requests are supported.
    pub fn locate_fallback(
        &self,
        query: &LocatedClusterQuery<'_>,
        control: &dyn Checkpoint,
    ) -> Result<Option<LocatedFace>, Error> {
        self.locate_cluster(query, control, None)
    }

    /// Select an alternative [`LocatedFace`] using the same adapter policy as
    /// [`Self::locate_with_policy`] without admitting full font bytes.
    pub fn locate_fallback_with_policy(
        &self,
        query: &LocatedClusterQuery<'_>,
        control: &dyn Checkpoint,
        policy: &dyn HostSelectionPolicy,
    ) -> Result<Option<LocatedFace>, Error> {
        self.locate_cluster(query, control, Some(policy))
    }

    fn check_located_cluster_size(&self, query: &LocatedClusterQuery<'_>) -> Result<(), Error> {
        let mut bytes = query
            .text
            .len()
            .saturating_add(query.language.map_or(0, str::len))
            .saturating_add(query.font.map_or(0, FontQuery::heap_bytes))
            .saturating_add(std::mem::size_of_val(query.excluded))
            .saturating_add(std::mem::size_of_val(query.excluded_instances));
        self.check_query(bytes)?;
        for key in query.excluded_instances {
            bytes = bytes.saturating_add(key.heap_bytes());
        }
        if let Some(base) = query.resolved_base {
            bytes = bytes.saturating_add(base.instance_key().heap_bytes());
        }
        self.check_query(bytes)
    }

    fn locate_cluster(
        &self,
        query: &LocatedClusterQuery<'_>,
        control: &dyn Checkpoint,
        policy: Option<&dyn HostSelectionPolicy>,
    ) -> Result<Option<LocatedFace>, Error> {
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
        self.check_located_cluster_size(query)?;
        self.with_state_cancellable(Some((control, Stage::Fallback)), |state| {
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
                match self.locate_fallback_pass(
                    state,
                    *query,
                    require_exact_variation,
                    control,
                    policy,
                ) {
                    Ok(Some(located)) => return Ok(Some(located)),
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
        })
    }

    fn locate_fallback_pass(
        &self,
        state: &mut State,
        query: LocatedClusterQuery<'_>,
        require_exact_variation: bool,
        control: &dyn Checkpoint,
        policy: Option<&dyn HostSelectionPolicy>,
    ) -> Result<Option<LocatedFace>, Error> {
        let mut attempted = HashSet::new();
        if let Some(font) = query.font
            && let Some(located) = self.locate_match_stack(
                state,
                font,
                &query,
                require_exact_variation,
                &mut attempted,
                control,
                policy,
            )?
        {
            return Ok(Some(located));
        }
        let presentation = crate::query::presentation_preference(query.text);
        let base_meta = query.base_metadata();
        if presentation == crate::query::PresentationPreference::Neutral {
            let mut deferred = Vec::new();
            for (position, candidate) in self.catalog.faces().enumerate() {
                control.check(Stage::Fallback)?;
                if attempted.contains(&position) {
                    continue;
                }
                let metadata = candidate.metadata();
                if !state.has_native_queries()
                    && base_meta.is_some_and(|base| {
                        base.style != metadata.style
                            && base.weight != metadata.weight
                            && base.stretch != metadata.stretch
                    })
                {
                    deferred.push(candidate);
                    continue;
                }
                let located = self.local_face(state, candidate)?;
                if let Some(found) = evaluate_located_fallback(
                    located,
                    &query,
                    true,
                    require_exact_variation,
                    control,
                )? {
                    return Ok(Some(found));
                }
            }
            for candidate in deferred {
                control.check(Stage::Fallback)?;
                let located = self.local_face(state, candidate)?;
                if let Some(found) = evaluate_located_fallback(
                    located,
                    &query,
                    true,
                    require_exact_variation,
                    control,
                )? {
                    return Ok(Some(found));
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
                    && base_meta.is_some_and(|base| {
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
                let located = self.local_face(state, candidate)?;
                if let Some(found) = evaluate_located_fallback(
                    located,
                    &query,
                    true,
                    require_exact_variation,
                    control,
                )? {
                    return Ok(Some(found));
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
        if state.platform.is_some() {
            return self.locate_native_fallback(state, &query, require_exact_variation, control);
        }
        Ok(None)
    }

    #[allow(clippy::too_many_arguments)]
    fn locate_match_stack(
        &self,
        state: &mut State,
        font: &FontQuery,
        query: &LocatedClusterQuery<'_>,
        require_exact_variation: bool,
        attempted: &mut HashSet<usize>,
        control: &dyn Checkpoint,
        policy: Option<&dyn HostSelectionPolicy>,
    ) -> Result<Option<LocatedFace>, Error> {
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
        let platform = state.has_native_queries();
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
        if platform && self.catalog.stats().scanned_faces == 0 {
            return self.locate_native(
                state,
                font,
                policy,
                Some((query, require_exact_variation)),
                control,
            );
        }
        let presentation = crate::query::presentation_preference(query.text);
        let metadata = self.catalog.faces().map(|face| face.metadata());
        let initial_len = self.catalog.initial_faces().len();
        for family in &font.families {
            control.check(Stage::Fallback)?;
            let implicit = !matches!(family, FamilyName::Named(_));
            let mut matches = Vec::new();
            if let Some(policy) = policy
                && let Some(pos) = policy.explicit_face(family, font)
                && pos < initial_len
            {
                let face = self.catalog.face(pos).expect("initial face exists");
                if attempted.insert(pos) {
                    let located = self.local_face(state, face)?;
                    if let Some(found) = evaluate_located_fallback(
                        located,
                        query,
                        implicit,
                        require_exact_variation,
                        control,
                    )? {
                        return Ok(Some(found));
                    }
                }
            }
            match family {
                FamilyName::Named(name) | FamilyName::SystemUiAlias(name) => {
                    for &position in self.catalog.family_positions(name) {
                        control.check(Stage::Fallback)?;
                        if policy.is_some() && position < initial_len {
                            continue;
                        }
                        let face = self
                            .catalog
                            .face(position)
                            .expect("family index position exists")
                            .metadata();
                        if !implicit || face.classification.allows_implicit_text() {
                            matches.push((
                                crate::query::presentation_rank(presentation, face.color_tables),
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
                        Stage::Fallback,
                        |position, face| {
                            if policy.is_none() || position >= initial_len {
                                matches.push((
                                    crate::query::presentation_rank(
                                        presentation,
                                        face.color_tables,
                                    ),
                                    ranked_style(font, face),
                                    position,
                                ));
                            }
                        },
                    )?;
                }
            }
            matches.sort_unstable();
            for (_, _, position) in matches {
                if attempted.insert(position) {
                    let located = self.local_face(
                        state,
                        CatalogFace {
                            catalog: &self.catalog,
                            position,
                        },
                    )?;
                    if let Some(found) = evaluate_located_fallback(
                        located,
                        query,
                        implicit,
                        require_exact_variation,
                        control,
                    )? {
                        return Ok(Some(found));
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
            if platform {
                let single = FontQuery {
                    families: vec![family.clone()],
                    family_fallback: None,
                    ..font.clone()
                };
                if let Some(located) = self.locate_native(
                    state,
                    &single,
                    policy,
                    Some((query, require_exact_variation)),
                    control,
                )? {
                    return Ok(Some(located));
                }
            }
        }
        Ok(None)
    }

    fn primary_scanned_position(
        &self,
        family: &FamilyName,
        font: &FontQuery,
        control: &dyn Checkpoint,
        stage: Stage,
    ) -> Result<Option<usize>, Error> {
        let initial_len = self.catalog.initial_faces().len();
        if self.catalog.face_count() <= initial_len {
            return Ok(None);
        }
        Ok(match family {
            FamilyName::Named(name) | FamilyName::SystemUiAlias(name) => {
                let implicit = matches!(family, FamilyName::SystemUiAlias(_));
                control.check(stage)?;
                let mut best = None;
                for &position in self.catalog.family_positions(name) {
                    control.check(stage)?;
                    if position < initial_len {
                        continue;
                    }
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
                let mut best = None;
                visit_family(
                    self.catalog.faces().skip(initial_len).map(|f| f.metadata()),
                    family,
                    control,
                    stage,
                    |offset, face| {
                        let rank = ranked_style(font, face);
                        if best.is_none_or(|(_, current)| rank < current) {
                            best = Some((initial_len + offset, rank));
                        }
                    },
                )?;
                best.map(|(position, _)| position)
            }
        })
    }

    /// Look up an exact physical PostScript name without admitting the selected face.
    pub fn locate_post_script_name(
        &self,
        post_script_name: &str,
        control: &dyn Checkpoint,
    ) -> Result<Option<LocatedFace>, Error> {
        self.with_state_cancellable(Some((control, Stage::Query)), |state| {
            self.check_query(post_script_name.len())?;
            if post_script_name.is_empty() {
                return Ok(None);
            }
            if let Some(face) = self.catalog.face_by_post_script_name(post_script_name) {
                return self.local_face(state, face).map(Some);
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
                let limits = state.limits.clone();
                let preflight = std::cell::Cell::new(state.stats.preflight_bytes);
                let res = platform.locate_post_script(
                    post_script_name,
                    &limits,
                    &preflight,
                    control,
                    &mut |candidate| {
                        self.native_face(state, candidate, false, None, &preflight, control)
                    },
                );
                state.stats.preflight_bytes = preflight.get();
                return res;
            }
            Ok(None)
        })
    }

    /// Enumerate local and native variants. Inspect their metadata before loading coverage.
    pub fn locate_family_faces(
        &self,
        family: &str,
        control: &dyn Checkpoint,
    ) -> Result<Vec<LocatedFace>, Error> {
        self.with_state_cancellable(Some((control, Stage::Query)), |state| {
            self.check_query(family.len())?;
            let mut faces = Vec::new();
            for face in self.catalog.faces_by_family(family) {
                control.check(Stage::Query)?;
                faces.push(self.local_face(state, face)?);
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
                let limits = state.limits.clone();
                let preflight = std::cell::Cell::new(state.stats.preflight_bytes);
                let candidates =
                    platform.locate_family_candidates(family, &limits, &preflight, control);
                state.stats.preflight_bytes = preflight.get();
                for candidate in candidates? {
                    control.check(Stage::Query)?;
                    let res = self.native_face(state, candidate, false, None, &preflight, control);
                    state.stats.preflight_bytes = preflight.get();
                    if let Some(located) = res? {
                        faces.push(located);
                    }
                }
            }
            Ok(faces)
        })
    }

    fn explicit_location(&self, state: &State, face: &ResolvedFace) -> Result<LocatedFace, Error> {
        let info = FaceInfo {
            metadata: Arc::new(face.metadata().clone()),
            provenance: face.provenance().clone(),
            variations: face.variations().to_vec(),
            scale: face.scale(),
        };
        let backing = LocatedSource::Memory(face.data().clone());
        #[cfg(all(feature = "fs", not(target_family = "wasm")))]
        let backing = if let Some(path) = face.provenance().path() {
            let (canonical_path, stamp) = self
                .catalog
                .location_file(path)
                .ok_or_else(|| source_changed(path, "missing explicit file identity"))?;
            LocatedSource::Disk {
                path: canonical_path,
                strict_symlinks: true,
                loaded: Some(Arc::downgrade(&face.data().shared_bytes())),
                stamp: stamp.into(),
                pool: self.catalog.open_files(),
                #[cfg(feature = "system-scan")]
                scanned: None,
                #[cfg(all(
                    feature = "platform-query",
                    any(
                        windows,
                        all(target_os = "linux", not(target_env = "ohos")),
                        target_os = "freebsd",
                        target_os = "android"
                    )
                ))]
                expected: None,
            }
        } else {
            backing
        };
        Ok(LocatedFace::new(
            info,
            face.face_index(),
            Some(face.face_key()),
            MatchSource::Explicit,
            backing,
            state.location_owner.clone(),
            Arc::new(state.limits.clone()),
        ))
    }

    fn local_face(&self, state: &State, face: CatalogFace<'_>) -> Result<LocatedFace, Error> {
        if let Some(initial) = face.initial_face() {
            return self.explicit_location(state, initial);
        }
        #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
        if let Some(scanned) = face.scanned() {
            let info = FaceInfo {
                metadata: scanned.metadata.clone(),
                provenance: scanned.provenance.clone(),
                variations: Vec::new(),
                scale: 1.0,
            };
            let path = scanned.provenance.path().unwrap().to_owned();
            let backing = LocatedSource::Disk {
                path,
                strict_symlinks: true,
                loaded: None,
                stamp: scanned
                    .stamp
                    .ok_or_else(|| {
                        source_changed(face.provenance().path().unwrap(), "missing scan stamp")
                    })?
                    .into(),
                pool: self.catalog.open_files(),
                scanned: Some(crate::materialize::IndexedCoverage {
                    cmap: scanned.cmap.clone(),
                    glyph_count: scanned.glyph_count,
                    probe: scanned.probe.clone(),
                    #[cfg(feature = "cluster-fallback")]
                    os2: scanned.os2,
                }),
                #[cfg(all(
                    feature = "platform-query",
                    any(
                        windows,
                        all(target_os = "linux", not(target_env = "ohos")),
                        target_os = "freebsd",
                        target_os = "android"
                    )
                ))]
                expected: None,
            };
            return Ok(LocatedFace::new(
                info,
                face.face_index(),
                face.face_key(),
                MatchSource::SystemScan,
                backing,
                state.location_owner.clone(),
                Arc::new(state.limits.clone()),
            ));
        }
        Err(Error::State("missing catalog face"))
    }

    /// Build an index-zero SFNT under the resident byte ceiling. Uncached requests
    /// leave registry counters untouched. Cached requests share bytes across instances.
    pub fn materialize(
        &self,
        located: &LocatedFace,
        options: &MaterializeOptions,
        control: &dyn Checkpoint,
    ) -> Result<FontSnapshot, Error> {
        self.with_state_cancellable(Some((control, Stage::Load)), |state| {
            if !Arc::ptr_eq(&state.location_owner, &located.owner) {
                return Err(source_changed(
                    located.provenance().path().unwrap_or(Path::new("font")),
                    "different registry generation",
                ));
            }
            located.verify(control)?;
            let cached = options.mode == MaterializeMode::Cached;
            let key = SnapshotKey {
                identity: located.identity(),
                index: located.index,
                filter: options.filter.canonical(),
                bitmap_strikes: options.bitmap_strikes,
            };
            let snapshot = |bytes: Arc<[u8]>, digest| -> Result<FontSnapshot, Error> {
                let info = located.info.clone();
                #[cfg(all(
                    feature = "platform-query",
                    not(target_family = "wasm"),
                    any(
                        all(target_os = "linux", not(target_env = "ohos")),
                        target_os = "freebsd"
                    )
                ))]
                let info = FaceInfo {
                    variations: located
                        .instance_coordinates(Some(&bytes), control)?
                        .to_vec(),
                    ..info
                };
                Ok(FontSnapshot {
                    bytes,
                    digest,
                    info,
                    filter: options.filter.clone(),
                    bitmap_strikes: options.bitmap_strikes,
                })
            };
            if cached && let Some(entry) = state.sources.snapshot_cache.get(&key) {
                control.check(Stage::Repackage)?;
                let result = snapshot(entry.bytes.clone(), entry.digest)?;
                located.verify(control)?;
                let tick = state.next_tick();
                state
                    .sources
                    .snapshot_cache
                    .get_mut(&key)
                    .unwrap()
                    .last_used = tick;
                return Ok(result);
            }
            let used = if !cached {
                0
            } else if state.resident_eviction == ResidentEvictionPolicy::EvictLru {
                self.catalog.stats().initial_resident_bytes
            } else {
                state.stats.resident_font_bytes
            };
            let budget =
                FontByteBudget::new(ResourceKind::ResidentBytes, used, state.limits.max_bytes);
            let data = located.build(&key.filter, key.bitmap_strikes, budget, control)?;
            validate_output(&data)?;
            let digest = crate::face::digest(&data, control, Stage::Repackage)?;
            let bytes: Arc<[u8]> = data.into();
            let result = snapshot(bytes.clone(), digest)?;
            control.check(Stage::Admission)?;
            located.verify(control)?;
            if cached {
                let target = state.limits.max_bytes.saturating_sub(bytes.len());
                if state.stats.resident_font_bytes > target {
                    state.evict_resident_to(&self.catalog, target);
                }
                let entry = CachedSnapshot {
                    bytes: bytes.clone(),
                    digest,
                    last_used: state.next_tick(),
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
                    platform: located.source() == MatchSource::Platform,
                };
                state.sources.snapshot_charged_bytes += bytes.len();
                state.sources.snapshot_cache.insert(key, entry);
                state
                    .sources
                    .recount_snapshots(&self.catalog, &mut state.stats);
            }
            Ok(result)
        })
    }

    /// Opens an on-demand glyph and color-bitmap reader for `located` using default
    /// [`crate::ExternalGlyphLimits`], validating that `located` belongs to this registry
    /// generation and reusing the backing catalog's bounded open-file pool.
    pub fn open_glyph_reader(
        &self,
        located: &LocatedFace,
        control: &dyn Checkpoint,
    ) -> Result<crate::ExternalGlyphReader, Error> {
        self.open_glyph_reader_with_limits(located, crate::ExternalGlyphLimits::default(), control)
    }

    /// Opens an on-demand glyph and color-bitmap reader for `located` with explicit
    /// [`crate::ExternalGlyphLimits`], validating that `located` belongs to this registry
    /// generation.
    pub fn open_glyph_reader_with_limits(
        &self,
        located: &LocatedFace,
        limits: crate::ExternalGlyphLimits,
        control: &dyn Checkpoint,
    ) -> Result<crate::ExternalGlyphReader, Error> {
        self.with_state_cancellable(Some((control, Stage::Load)), |state| {
            if !Arc::ptr_eq(&state.location_owner, &located.owner) {
                return Err(source_changed(
                    located.provenance().path().unwrap_or(Path::new("font")),
                    "different registry generation",
                ));
            }
            located.open_glyph_reader(limits, control)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ColorTableFlags, FaceMetadata, FaceProvenance, FamilyNameKind, FontClassification,
        FontData, FontLimits, FontStretch, FontStyle, FontWeight, LocalizedFamilyName,
        NoopCheckpoint,
        materialize::{FaceInfo, LocatedSource},
        test_font::{sfnt, tables},
    };

    #[test]
    fn evaluate_located_fallback_skips_invalid_font_coverage_error() {
        // Build a synthetic SFNT missing its `maxp` table so `load_coverage` returns
        // `Err(Error::InvalidFont { .. })`, matching corrupt or bitmap-only system fonts.
        let mut raw_tables = tables("BrokenFallback", 400, &[('A', 1)]);
        raw_tables.retain(|(tag, _)| tag != b"maxp");
        let broken_bytes = sfnt(&raw_tables);
        let data = FontData::new(broken_bytes, [7u8; 32]);
        let metadata = Arc::new(FaceMetadata {
            families: vec![LocalizedFamilyName {
                name: "BrokenFallback".to_owned(),
                language: Some("en-US".to_owned()),
                kind: FamilyNameKind::Legacy,
            }],
            post_script_name: Some("BrokenFallback-400".to_owned()),
            weight: FontWeight::NORMAL,
            stretch: FontStretch::Normal,
            style: FontStyle::Normal,
            monospaced: false,
            classification: FontClassification::Sans,
            color_tables: ColorTableFlags::NONE,
            variation_axes: Vec::new(),
        });
        let info = FaceInfo {
            metadata,
            provenance: FaceProvenance::Memory,
            variations: Vec::new(),
            scale: 1.0,
        };
        let located = LocatedFace::new(
            info,
            0,
            None,
            MatchSource::Explicit,
            LocatedSource::Memory(data),
            Arc::new(()),
            Arc::new(FontLimits::default()),
        );
        let query = LocatedClusterQuery::new("A");
        assert!(matches!(
            located.supports_located_fallback(&query, true, false, &NoopCheckpoint),
            Err(Error::InvalidFont { .. })
        ));
        assert!(
            evaluate_located_fallback(located, &query, true, false, &NoopCheckpoint)
                .expect("invalid candidate must be skipped rather than aborting locate_fallback")
                .is_none()
        );
    }
}
