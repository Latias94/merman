//! Validates a discovered source and prepares immutable bytes before publishing it.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use super::{CandidateRequest, Pending, RegistryStats, State};
#[cfg(all(
    feature = "platform-query",
    any(
        windows,
        target_os = "linux",
        target_os = "freebsd",
        target_os = "macos"
    )
))]
use crate::face::FaceProvenance;
#[cfg(all(
    feature = "platform-query",
    any(
        windows,
        target_os = "linux",
        target_os = "freebsd",
        target_os = "macos"
    )
))]
use crate::platform::FontCandidate;
use crate::{
    budget::{FontByteBudget, ResourceKind, check_limit, checked_cmap_bytes},
    catalog::{Catalog, cmap_table, face_count},
    control::{Checkpoint, Stage},
    error::{Error, source_changed},
    face::{ContentDigest, FaceMetadata, FontData, ResolvedFace, digest},
    query::MatchSource,
};
#[cfg(all(
    feature = "platform-query",
    any(windows, target_os = "linux", target_os = "freebsd")
))]
use crate::{
    error::io_error,
    face::Variation,
    platform::PlatformFace,
    registry::platform_file::{self, OpenPlatformFont},
};
#[cfg(all(feature = "platform-query", target_os = "macos"))]
use crate::{
    face::FaceKey,
    platform::coretext::{self, NativeFace},
    query::FontQuery,
    registry::SelectionKey,
};
#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
use crate::{
    scan::ScannedFace,
    source::{open_font_file, verify_font_file},
};

#[derive(Clone, Default)]
pub(super) struct Sources {
    blobs: HashMap<ContentDigest, FontData>,
    aliases: HashMap<PathBuf, PathBuf>,
    files: HashMap<PathBuf, FileSnapshot>,
    path_faces: HashMap<(PathBuf, u32), ResolvedFace>,
    #[cfg(all(feature = "platform-query", target_os = "macos"))]
    native_faces: HashMap<NativeFace, (Option<PathBuf>, ResolvedFace)>,
    #[cfg(all(feature = "platform-query", target_os = "macos"))]
    registered: HashMap<FaceKey, Option<NativeFace>>,
}

#[derive(Clone)]
enum FileSnapshot {
    Whole(FontData),
    #[cfg(all(feature = "platform-query", target_os = "macos"))]
    Repackaged,
}

#[derive(Default)]
pub(super) struct Admission {
    alias: Option<(PathBuf, PathBuf)>,
    new_file: Option<(PathBuf, FileSnapshot)>,
    new_blob: Option<FontData>,
    physical: Option<ResolvedFace>,
    #[cfg(any(
        all(feature = "system-scan", not(target_family = "wasm")),
        all(
            feature = "platform-query",
            any(windows, target_os = "linux", target_os = "freebsd")
        )
    ))]
    physical_path: Option<(PathBuf, u32)>,
    #[cfg(all(feature = "platform-query", target_os = "macos"))]
    native: Option<(NativeFace, Option<PathBuf>, ResolvedFace)>,
    #[cfg(all(feature = "platform-query", target_os = "macos"))]
    anonymous: bool,
    charged_bytes: usize,
    cmap_bytes: usize,
    metadata_bytes: usize,
}

impl Sources {
    pub(super) fn commit(&mut self, admission: Admission, stats: &mut RegistryStats) {
        if let Some((alias, source)) = admission.alias {
            self.aliases.insert(alias, source);
        }
        if let Some((path, snapshot)) = admission.new_file {
            self.files.insert(path, snapshot);
            stats.snapshot_files += 1;
        }
        #[cfg(all(feature = "platform-query", target_os = "macos"))]
        if admission.anonymous {
            stats.snapshot_files += 1;
        }
        if let Some(data) = admission.new_blob {
            stats.unique_resident_font_bytes += data.as_bytes().len();
            self.blobs.insert(data.content_digest(), data);
        }
        if let Some(face) = admission.physical {
            #[cfg(any(
                all(feature = "system-scan", not(target_family = "wasm")),
                all(
                    feature = "platform-query",
                    any(windows, target_os = "linux", target_os = "freebsd")
                )
            ))]
            if let Some(key) = admission.physical_path {
                self.path_faces.insert(key, face);
            }
            #[cfg(all(
                feature = "platform-query",
                target_os = "macos",
                not(feature = "system-scan")
            ))]
            let _ = face;
            stats.admitted_faces += 1;
            stats.snapshot_cmap_bytes = admission.cmap_bytes;
            stats.snapshot_metadata_bytes += admission.metadata_bytes;
        }
        #[cfg(all(feature = "platform-query", target_os = "macos"))]
        if let Some((origin, key, face)) = admission.native {
            self.native_faces.insert(origin, (key, face));
        }
        stats.resident_font_bytes += admission.charged_bytes;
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
    fn source_key(&self, catalog: &Catalog, path: &Path) -> std::io::Result<PathBuf> {
        if let Some(key) = catalog
            .0
            .aliases
            .get(path)
            .or_else(|| self.aliases.get(path))
        {
            Ok(key.clone())
        } else if catalog.0.files.contains_key(path) || self.files.contains_key(path) {
            Ok(path.to_owned())
        } else {
            std::fs::canonicalize(path)
        }
    }

    fn known_data(&self, catalog: &Catalog, key: &Path) -> Option<FontData> {
        view_snapshot(catalog, &self.files, key).cloned()
    }

    fn intern(
        &self,
        catalog: &Catalog,
        bytes: Vec<u8>,
        hash: ContentDigest,
    ) -> (FontData, Option<FontData>) {
        if let Some(old) = catalog.0.blobs.get(&hash).or_else(|| self.blobs.get(&hash)) {
            return (old.clone(), None);
        }
        let data = FontData::new(bytes, hash);
        (data.clone(), Some(data))
    }
}

fn view_snapshot<'a>(
    catalog: &'a Catalog,
    files: &'a HashMap<PathBuf, FileSnapshot>,
    key: &Path,
) -> Option<&'a FontData> {
    catalog.0.files.get(key).or_else(|| match files.get(key)? {
        FileSnapshot::Whole(data) => Some(data),
        #[cfg(all(feature = "platform-query", target_os = "macos"))]
        FileSnapshot::Repackaged => None,
    })
}

impl State {
    fn check_file_limit(&self, catalog: &Catalog, new: bool) -> Result<(), Error> {
        let actual = self
            .stats
            .input_files
            .saturating_add(self.stats.snapshot_files)
            .saturating_add(usize::from(new));
        check_limit(
            ResourceKind::SystemSnapshotFiles,
            actual,
            catalog.limits().max_files,
        )
    }

    fn check_face_limit(&self, catalog: &Catalog) -> Result<(), Error> {
        check_limit(
            ResourceKind::FontFaces,
            self.stats.admitted_faces.saturating_add(1),
            catalog.limits().max_faces,
        )
    }

    fn resident_budget(&self, catalog: &Catalog) -> FontByteBudget {
        FontByteBudget::new(
            ResourceKind::ResidentBytes,
            self.stats.resident_font_bytes,
            catalog.limits().max_bytes,
        )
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
    fn read_metadata(
        &self,
        catalog: &Catalog,
        path: &Path,
        face: &ttf_parser::Face<'_>,
        control: &dyn Checkpoint,
    ) -> Result<Arc<FaceMetadata>, Error> {
        let used = self.stats.snapshot_metadata_bytes;
        let limit = catalog.limits().max_metadata_bytes;
        if catalog.0.primary_names {
            FaceMetadata::parse_primary(
                face.raw_face(),
                Some(face),
                used,
                limit,
                control,
                Stage::Load,
            )
        } else {
            FaceMetadata::parse(face, used, limit, control, Stage::Load)
        }?
        .map(Arc::new)
        .ok_or_else(|| source_changed(path, "selected face has no usable family name"))
    }

    fn set_new_face(
        &self,
        catalog: &Catalog,
        parsed: &ttf_parser::Face<'_>,
        face: &ResolvedFace,
        admission: &mut Admission,
        control: &dyn Checkpoint,
    ) -> Result<(), Error> {
        self.check_face_limit(catalog)?;
        let limits = catalog.limits();
        admission.cmap_bytes = checked_cmap_bytes(
            cmap_table(parsed),
            control,
            Stage::Load,
            self.stats.snapshot_cmap_bytes,
            limits,
        )?;
        admission.metadata_bytes =
            size_of::<FaceMetadata>().saturating_add(face.metadata().heap_bytes());
        check_limit(
            ResourceKind::MetadataBytes,
            self.stats
                .snapshot_metadata_bytes
                .saturating_add(admission.metadata_bytes),
            limits.max_metadata_bytes,
        )?;
        admission.physical = Some(face.clone());
        Ok(())
    }

    #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
    pub(super) fn prepare_scanned(
        &mut self,
        catalog: &Catalog,
        record: &ScannedFace,
        request: &CandidateRequest<'_>,
        family_fallback_used: bool,
        control: &dyn Checkpoint,
    ) -> Result<Option<Pending>, Error> {
        let path = record
            .provenance
            .path()
            .expect("scanned faces always have a path");
        if let Some(query) = request.cluster {
            let key = record.key;
            if query
                .base
                .is_some_and(|base| base.instance_key().is_default_for(key))
                || query.excluded.iter().any(|tried| tried.is_default_for(key))
            {
                return Ok(None);
            }
            #[cfg(feature = "cluster-fallback")]
            let covered = crate::coverage::cluster::cmap_may_cover_with_os2(
                &record.cmap,
                record.os2.as_ref().map(<[u8; 78]>::as_slice),
                record.glyph_count,
                query.text,
                query.direction == crate::TextDirection::RightToLeft,
            );
            #[cfg(not(feature = "cluster-fallback"))]
            let covered = query
                .text
                .chars()
                .next()
                .is_some_and(|ch| record.covers_scalar(ch));
            if !covered
                || (request.implicit && !record.metadata.classification.allows_implicit_text())
            {
                return Ok(None);
            }
        }
        control.check(Stage::Load)?;
        let key = (path.to_owned(), record.key.face_index);
        if let Some(face) = self.sources.path_faces.get(&key) {
            let pending =
                Pending::matched(face.clone(), MatchSource::SystemScan, family_fallback_used);
            return Ok(if request.supports(face) {
                pending.eligible(request)
            } else {
                None
            });
        }
        let mut admission = Admission::default();
        let data = if let Some(data) = self.sources.known_data(catalog, path) {
            data
        } else {
            self.check_file_limit(catalog, !self.sources.files.contains_key(path))?;
            verify_font_file(path, control, Stage::Load).map_err(|error| match error {
                Error::Source { .. } => {
                    source_changed(path, "indexed font or an ancestor is not a regular source")
                }
                other => other,
            })?;
            let mut bytes = Vec::new();
            let (mut file, length) = open_font_file(path)?;
            crate::source::read_bounded_file(
                path,
                &mut file,
                length,
                self.resident_budget(catalog),
                control,
                Stage::Load,
                &mut bytes,
            )?;
            let hash = digest(&bytes, control, Stage::Load)?;
            if hash != record.key.content_digest {
                return Err(source_changed(
                    path,
                    "font bytes changed after metadata discovery",
                ));
            }
            admission.charged_bytes = bytes.len();
            let (data, blob) = self.sources.intern(catalog, bytes, hash);
            admission.new_blob = blob;
            admission.new_file = Some((path.to_owned(), FileSnapshot::Whole(data.clone())));
            data
        };
        if data.content_digest() != record.key.content_digest {
            return Err(source_changed(
                path,
                "admitted bytes differ from the metadata index",
            ));
        }
        let index = record.key.face_index;
        check_limit(
            ResourceKind::CollectionFaces,
            face_count(data.as_bytes()) as usize,
            catalog.limits().max_faces,
        )?;
        let face = ResolvedFace::new(
            data,
            index,
            Arc::clone(&record.metadata),
            record.provenance.clone(),
        );
        let parsed = face
            .parser_face()
            .ok_or_else(|| source_changed(path, "indexed face is missing in snapshot"))?;
        if !request.supports_parsed(&face.metadata().classification, || Some(parsed.clone())) {
            return Ok(None);
        }
        self.set_new_face(catalog, &parsed, &face, &mut admission, control)?;
        admission.physical_path = Some(key);
        let mut pending = Pending::matched(face, MatchSource::SystemScan, family_fallback_used);
        pending.admission = Some(admission);
        Ok(pending.eligible(request))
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
    pub(super) fn prepare_native(
        &mut self,
        catalog: &Catalog,
        candidate: FontCandidate,
        request: &CandidateRequest<'_>,
        family_fallback_used: bool,
        control: &dyn Checkpoint,
    ) -> Result<Option<Pending>, Error> {
        control.check(Stage::Load)?;
        match candidate {
            FontCandidate::Loaded(face) => {
                if request.supports(&face) {
                    Ok(
                        Pending::matched(face, MatchSource::Explicit, family_fallback_used)
                            .eligible(request),
                    )
                } else {
                    Ok(None)
                }
            }
            #[cfg(all(
                feature = "platform-query",
                any(windows, target_os = "linux", target_os = "freebsd")
            ))]
            FontCandidate::File {
                path,
                index,
                expected,
            } => self.prepare_platform_file(
                catalog,
                &expected,
                (&path, index),
                request,
                family_fallback_used,
                control,
            ),
            #[cfg(target_os = "macos")]
            FontCandidate::Native(face) => {
                self.prepare_coretext(catalog, face, request, family_fallback_used, control)
            }
        }
    }

    #[cfg(all(
        feature = "platform-query",
        any(windows, target_os = "linux", target_os = "freebsd")
    ))]
    fn prepare_platform_file(
        &mut self,
        catalog: &Catalog,
        expected: &PlatformFace,
        (path, index): (&Path, u32),
        request: &CandidateRequest<'_>,
        family_fallback_used: bool,
        control: &dyn Checkpoint,
    ) -> Result<Option<Pending>, Error> {
        let key = self
            .sources
            .source_key(catalog, path)
            .map_err(|error| io_error(path, error))?;
        let mut admission = Admission::default();
        let mut preflight = None;
        let data = if let Some(data) = self.sources.known_data(catalog, &key) {
            data
        } else {
            let mut opened = OpenPlatformFont::new(&key, control)?;
            let Some(axes) = opened.probe(
                expected,
                index,
                request,
                catalog.limits(),
                &mut self.stats.preflight_bytes,
            )?
            else {
                return Ok(None);
            };
            preflight = Some(axes);
            self.check_file_limit(catalog, true)?;
            let mut bytes = Vec::new();
            opened.rewind()?;
            crate::source::read_bounded_file(
                path,
                &mut opened.file,
                opened.len,
                self.resident_budget(catalog),
                control,
                Stage::Load,
                &mut bytes,
            )?;
            #[cfg(windows)]
            opened.validate_dwrite_file_identity(expected)?;
            let hash = digest(&bytes, control, Stage::Load)?;
            admission.charged_bytes = bytes.len();
            let (data, blob) = self.sources.intern(catalog, bytes, hash);
            admission.new_blob = blob;
            admission.new_file = Some((key.clone(), FileSnapshot::Whole(data.clone())));
            data
        };
        let parsed = ttf_parser::Face::parse(data.as_bytes(), index)
            .map_err(|error| source_changed(path, error))?;
        let axes = file_axes(expected, &parsed).map_err(|reason| source_changed(path, reason))?;
        if preflight.is_some_and(|preflight| preflight != axes) {
            return Err(source_changed(
                path,
                "font instance changed during snapshot acquisition",
            ));
        }
        #[cfg(windows)]
        if let Some(identity) = expected.dwrite_identity {
            platform_file::validate_dwrite_metrics(identity, parsed.raw_face(), path)?;
        }
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        if !platform_file::matches_fontconfig_coverage(expected, &parsed, request) {
            return Ok(None);
        }
        let path_key = (key.clone(), index);
        let initial = catalog
            .0
            .files
            .contains_key(&key)
            .then(|| initial_face(catalog, &data, index))
            .flatten();
        let face = if let Some(known) = initial.or_else(|| self.sources.path_faces.get(&path_key)) {
            known.clone()
        } else {
            check_limit(
                ResourceKind::CollectionFaces,
                face_count(data.as_bytes()) as usize,
                catalog.limits().max_faces,
            )?;
            self.check_face_limit(catalog)?;
            let metadata = self.read_metadata(catalog, path, &parsed, control)?;
            let face = ResolvedFace::new(
                data.clone(),
                index,
                metadata,
                FaceProvenance::Platform {
                    service: catalog
                        .platform()
                        .expect("platform candidate has a service")
                        .service(),
                    path: Some(key.clone()),
                },
            );
            self.set_new_face(catalog, &parsed, &face, &mut admission, control)?;
            admission.physical_path = Some(path_key);
            face
        };
        expected.validate(&face, path)?;
        if !request.supports_parsed(&face.metadata().classification, || Some(parsed)) {
            return Ok(None);
        }
        let face = face
            .with_instance(&axes, expected.fallback_scale)
            .map_err(|error| source_changed(path, error))?;
        let mut pending = Pending::matched(face, MatchSource::Platform, family_fallback_used);
        if path != key {
            admission.alias = Some((path.to_owned(), key));
        }
        pending.admission = Some(admission);
        Ok(pending.eligible(request))
    }

    #[cfg(all(feature = "platform-query", target_os = "macos"))]
    fn prepare_coretext(
        &mut self,
        catalog: &Catalog,
        candidate: NativeFace,
        request: &CandidateRequest<'_>,
        family_fallback_used: bool,
        control: &dyn Checkpoint,
    ) -> Result<Option<Pending>, Error> {
        let matched = |face: &ResolvedFace| -> Result<Pending, Error> {
            let face = face
                .with_instance(&candidate.variations, 1.0)
                .map_err(|error| source_changed(candidate.diagnostic_path(), error))?;
            let mut pending = Pending::matched(face, MatchSource::Platform, family_fallback_used);
            pending.record.origin = Some(candidate.clone());
            Ok(pending)
        };
        if let Some((_, face)) = self.sources.native_faces.get(&candidate) {
            return Ok(if request.supports(face) {
                matched(face)?.eligible(request)
            } else {
                None
            });
        }
        if !candidate.check_eligibility(request.fallback, request.implicit, control)? {
            return Ok(None);
        }
        let path = candidate.diagnostic_path();
        let key = candidate.path.as_ref().map(|path| {
            self.sources
                .source_key(catalog, path)
                .unwrap_or_else(|_| path.clone())
        });
        let limits = catalog.limits();
        let mut admission = Admission::default();
        let mut cached = None;
        for (origin, (source, face)) in &self.sources.native_faces {
            control.check(Stage::Load)?;
            if source == &key
                && origin.post_script_name == candidate.post_script_name
                && candidate.matches_data(face.bytes(), face.face_index(), control)?
            {
                cached = Some(face.clone());
                break;
            }
        }
        let face = if let Some(face) = cached {
            face
        } else {
            let (data, index) = if let Some(data) = key
                .as_ref()
                .and_then(|key| self.sources.known_data(catalog, key))
            {
                let count = face_count(data.as_bytes());
                check_limit(
                    ResourceKind::CollectionFaces,
                    count as usize,
                    limits.max_faces,
                )?;
                let mut found = None;
                for index in 0..count {
                    if candidate.matches_data(data.as_bytes(), index, control)? {
                        found = Some(index);
                        break;
                    }
                }
                let index = found.ok_or_else(|| {
                    source_changed(path, "native selection differs from admitted bytes")
                })?;
                (data, index)
            } else {
                let new_source = key
                    .as_ref()
                    .is_none_or(|key| !self.sources.files.contains_key(key));
                self.check_file_limit(catalog, new_source)?;
                self.check_face_limit(catalog)?;
                let budget = self.resident_budget(catalog);
                let shared = if let Some(key) = key.as_ref().filter(|_| new_source) {
                    super::shared_collection::shared_collection(
                        &candidate,
                        key,
                        budget,
                        limits.max_faces,
                        control,
                    )?
                } else {
                    None
                };
                let is_collection = shared.is_some();
                let (bytes, index) = match shared {
                    Some(collection) => collection,
                    None => (candidate.snapshot(budget, control)?, 0),
                };
                let hash = digest(&bytes, control, Stage::Load)?;
                admission.charged_bytes = bytes.len();
                let (data, blob) = self.sources.intern(catalog, bytes, hash);
                admission.new_blob = blob;
                admission.anonymous = key.is_none();
                if let Some(key) = key.as_ref().filter(|_| new_source) {
                    let snapshot = if is_collection {
                        FileSnapshot::Whole(data.clone())
                    } else {
                        FileSnapshot::Repackaged
                    };
                    admission.new_file = Some((key.clone(), snapshot));
                }
                (data, index)
            };
            if let Some(face) = key
                .as_ref()
                .filter(|key| catalog.0.files.contains_key(*key))
                .and_then(|_| initial_face(catalog, &data, index))
                .or_else(|| {
                    key.as_ref()
                        .and_then(|key| self.sources.path_faces.get(&(key.clone(), index)))
                        .filter(|face| face.content_digest() == data.content_digest())
                })
            {
                face.clone()
            } else {
                let parsed = ttf_parser::Face::parse(data.as_bytes(), index)
                    .map_err(|error| source_changed(path, error))?;
                let metadata = self.read_metadata(catalog, path, &parsed, control)?;
                let face = ResolvedFace::new(
                    data.clone(),
                    index,
                    metadata,
                    FaceProvenance::Platform {
                        service: "Core Text",
                        path: key.clone(),
                    },
                );
                self.set_new_face(catalog, &parsed, &face, &mut admission, control)?;
                face
            }
        };
        candidate.validate(&face)?;
        if !request.supports(&face) {
            return Ok(None);
        }
        let Some(mut pending) = matched(&face)?.eligible(request) else {
            return Ok(None);
        };
        if let Some((alias, canonical)) = candidate
            .path
            .as_ref()
            .zip(key.as_ref())
            .filter(|(alias, canonical)| alias != canonical)
        {
            admission.alias = Some((alias.clone(), canonical.clone()));
        }
        if admission.physical.is_some()
            || self.sources.native_faces.len() < limits.max_faces.saturating_mul(2)
        {
            admission.native = Some((candidate, key, face));
        }
        pending.admission = Some(admission);
        Ok(Some(pending))
    }

    #[cfg(all(feature = "platform-query", target_os = "macos"))]
    pub(super) fn native_origin(
        &mut self,
        font: Option<&FontQuery>,
        base: &ResolvedFace,
        control: &dyn Checkpoint,
    ) -> Result<Option<NativeFace>, Error> {
        if let Some(font) = font
            && let Some(primary) = self
                .selections
                .get(&SelectionKey::Primary(Arc::new(font.clone())))
            && primary.selected.face.instance_key() == base.instance_key()
            && let Some(origin) = &primary.origin
        {
            return Ok(Some(origin.clone()));
        }
        let key = base.face_key();
        if let Some(origin) = self.sources.registered.get(&key) {
            return Ok(origin.clone());
        }
        let origin = coretext::registered_base(base, control)?;
        if self.sources.registered.len() < 1024 {
            self.sources.registered.insert(key, origin.clone());
        }
        Ok(origin)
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
fn initial_face<'a>(catalog: &'a Catalog, data: &FontData, index: u32) -> Option<&'a ResolvedFace> {
    catalog
        .initial_faces()
        .iter()
        .find(|face| face.face_index() == index && face.content_digest() == data.content_digest())
}

#[cfg(all(
    feature = "platform-query",
    any(windows, target_os = "linux", target_os = "freebsd")
))]
fn file_axes(
    expected: &PlatformFace,
    face: &ttf_parser::Face<'_>,
) -> Result<Vec<Variation>, &'static str> {
    let table = expected
        .has_variations()
        .then(|| face.raw_face().table(ttf_parser::Tag::from_bytes(b"fvar")))
        .flatten();
    platform_file::axes(expected, table)
}
