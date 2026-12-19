//! Lazy selection under the registry operation gate.
use super::{
    Catalog, CatalogFace, FontRegistry, RegistryStats, ResidentEvictionPolicy, State,
    admission::Sources,
};
use crate::{
    Checkpoint, ContentDigest, Error, FamilyName, FontQuery, FontSnapshot, LocatedFace,
    MatchSource, MaterializeMode, MaterializeOptions, ResolvedFace, Stage, TableSnapshotFilter,
    budget::{FontByteBudget, ResourceKind},
    error::source_changed,
    materialize::{FaceInfo, LocatedSource, SourceIdentity, validate_output},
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
        target_os = "linux",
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
            target_os = "linux",
            target_os = "freebsd",
            target_os = "android"
        )
    ))]
    pub(super) fn changed(&self) -> bool {
        match &self.identity {
            SourceIdentity::Disk { path, stamp, .. } => {
                crate::source::FileStamp::of(path) != Some(*stamp)
            }
            #[cfg(target_vendor = "apple")]
            SourceIdentity::CoreText(face, Some(stamp)) => {
                face.path.as_deref().and_then(crate::source::FileStamp::of) != Some(*stamp)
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
            target_os = "linux",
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
                            target_os = "linux",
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
                    target_os = "linux",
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

impl FontRegistry {
    /// Select a primary face using the registry's normal family and style ranking.
    /// No font is admitted and no selection is pinned.
    pub fn locate(
        &self,
        query: &FontQuery,
        control: &dyn Checkpoint,
    ) -> Result<Option<LocatedFace>, Error> {
        self.with_state_cancellable(Some((control, Stage::Query)), |state| {
            self.check_query(query.heap_bytes())?;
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
            if self.catalog.stats().scanned_faces == 0 && state.platform.is_some() {
                return self.locate_native(state, query, control);
            }
            let generic = query.family_fallback.map(FamilyName::Generic);
            for (index, family) in query.families.iter().chain(generic.as_ref()).enumerate() {
                control.check(Stage::Query)?;
                let position = self.primary_position(family, query, control, Stage::Query)?;
                let fallback = index == query.families.len();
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
                        target_os = "linux",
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
                    if let Some(mut located) = self.locate_native(state, &single, control)? {
                        located.fallback |= fallback;
                        return Ok(Some(located));
                    }
                }
            }
            Ok(None)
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
                    target_os = "linux",
                    target_os = "freebsd",
                    target_os = "android"
                )
            ))]
            if let Some(platform) = &state.platform {
                return platform.locate_post_script(
                    post_script_name,
                    &state.limits,
                    control,
                    &mut |candidate| self.native_face(state, candidate, false, control),
                );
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
                    target_os = "linux",
                    target_os = "freebsd",
                    target_os = "android"
                )
            ))]
            if let Some(platform) = &state.platform {
                for candidate in
                    platform.locate_family_candidates(family, &state.limits, control)?
                {
                    control.check(Stage::Query)?;
                    if let Some(located) = self.native_face(state, candidate, false, control)? {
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
                #[cfg(feature = "system-scan")]
                scanned: None,
                #[cfg(all(
                    feature = "platform-query",
                    any(
                        windows,
                        target_os = "linux",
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
                        target_os = "linux",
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
            };
            let snapshot = |bytes: Arc<[u8]>, digest| -> Result<FontSnapshot, Error> {
                let info = located.info.clone();
                #[cfg(all(
                    feature = "platform-query",
                    not(target_family = "wasm"),
                    any(target_os = "linux", target_os = "freebsd")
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
            let data = located.build(&key.filter, budget, control)?;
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
                            target_os = "linux",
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
}
