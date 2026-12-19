use super::*;
use crate::{
    FaceProvenance,
    platform::{ExplicitFaces, FontCandidate},
};

impl FontRegistry {
    pub(super) fn locate_native(
        &self,
        state: &State,
        query: &FontQuery,
        control: &dyn Checkpoint,
    ) -> Result<Option<LocatedFace>, Error> {
        let Some(platform) = &state.platform else {
            return Ok(None);
        };
        platform.locate(
            query,
            ExplicitFaces::new(self.catalog.initial_faces(), None),
            &state.limits,
            control,
            &mut |selection, implicit| {
                let mut face = self.native_face(state, selection.candidate, implicit, control)?;
                if let Some(face) = &mut face {
                    face.fallback = selection.family_fallback_used;
                }
                Ok(face)
            },
        )
    }

    pub(super) fn native_face(
        &self,
        state: &State,
        candidate: FontCandidate,
        implicit: bool,
        control: &dyn Checkpoint,
    ) -> Result<Option<LocatedFace>, Error> {
        control.check(Stage::Query)?;
        let service = state.platform.as_ref().unwrap().service();
        let limits = Arc::new(state.limits.clone());
        let owner = state.location_owner.clone();
        let located = match candidate {
            FontCandidate::Loaded(face) => self.explicit_location(state, &face)?,
            #[cfg(target_vendor = "apple")]
            FontCandidate::Native(face) => {
                if implicit && !face.check_eligibility(None, true, control)? {
                    return Ok(None);
                }
                let info = FaceInfo {
                    metadata: Arc::new(face.location_metadata(&limits, control)?),
                    provenance: FaceProvenance::Platform {
                        service,
                        path: face.path.clone(),
                    },
                    variations: face.variations.clone(),
                    scale: 1.0,
                };
                let stamp = state
                    .platform
                    .as_ref()
                    .unwrap()
                    .recorded_stamp(face.path.as_deref(), control)?;
                let mut located = LocatedFace::new(
                    info,
                    0,
                    None,
                    MatchSource::Platform,
                    LocatedSource::CoreText(Arc::new(face)),
                    owner,
                    limits,
                );
                located.native_stamp = stamp;
                located
            }
            #[cfg(not(target_vendor = "apple"))]
            FontCandidate::File {
                path,
                index,
                expected,
            } => {
                #[cfg(windows)]
                if let Some(native) = &expected.pathless {
                    let info = FaceInfo {
                        metadata: expected
                            .location_metadata
                            .clone()
                            .ok_or(Error::State("missing native metadata"))?,
                        provenance: FaceProvenance::Platform {
                            service,
                            path: None,
                        },
                        variations: expected.variations.clone(),
                        scale: expected.fallback_scale,
                    };
                    return Ok(Some(LocatedFace::new(
                        info,
                        index,
                        None,
                        MatchSource::Platform,
                        LocatedSource::DirectWrite(native.clone()),
                        owner,
                        limits,
                    )));
                }
                #[cfg(windows)]
                let stamp = std::sync::OnceLock::new();
                #[cfg(not(windows))]
                let stamp = expected
                    .expected_file_stamp
                    .map(std::sync::OnceLock::from)
                    .unwrap_or_default();
                #[cfg(any(target_os = "linux", target_os = "freebsd"))]
                let Some((metadata, variations)) =
                    fontconfig_face(&path, index, &expected, &stamp, &limits, control)?
                else {
                    return Ok(None);
                };
                #[cfg(any(windows, target_os = "android"))]
                let (metadata, variations) = (
                    expected
                        .location_metadata
                        .clone()
                        .ok_or(Error::State("missing native face metadata"))?,
                    expected.variations.clone(),
                );
                let info = FaceInfo {
                    metadata,
                    provenance: FaceProvenance::Platform {
                        service,
                        path: Some(path.clone()),
                    },
                    variations,
                    scale: expected.fallback_scale,
                };
                let backing = LocatedSource::Disk {
                    path,
                    strict_symlinks: false,
                    loaded: None,
                    stamp,
                    #[cfg(feature = "system-scan")]
                    scanned: None,
                    expected: Some(expected),
                };
                LocatedFace::new(
                    info,
                    index,
                    None,
                    MatchSource::Platform,
                    backing,
                    owner,
                    limits,
                )
            }
        };
        crate::budget::check_limit(
            crate::ResourceKind::MetadataBytes,
            size_of::<crate::FaceMetadata>().saturating_add(located.metadata().heap_bytes()),
            state.limits.max_metadata_bytes,
        )?;
        if implicit && !located.metadata().classification.allows_implicit_text() {
            return Ok(None);
        }
        Ok(Some(located))
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
type MetadataAndAxes = (Arc<crate::FaceMetadata>, Vec<crate::Variation>);

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn fontconfig_face(
    path: &Path,
    index: u32,
    expected: &crate::platform::PlatformFace,
    stamp: &std::sync::OnceLock<crate::source::FileStamp>,
    limits: &crate::FontLimits,
    control: &dyn Checkpoint,
) -> Result<Option<MetadataAndAxes>, Error> {
    use crate::error::source_changed;
    use crate::registry::platform_file::{OpenPlatformFont, Probe, axes};
    if let Some(metadata) = &expected.location_metadata {
        return Ok(Some((metadata.clone(), expected.variations.clone())));
    }
    control.check(Stage::Query)?;
    let mut opened = OpenPlatformFont::new(path, control)?;
    let opened_stamp = crate::source::FileStamp::of_file(&opened.file)
        .ok_or_else(|| source_changed(path, "missing Fontconfig file identity"))?;
    if *stamp.get_or_init(|| opened_stamp) != opened_stamp {
        return Err(source_changed(path, "Fontconfig file changed"));
    }
    let mut used = 0;
    let mut probe = Probe::new(&mut opened, limits, &mut used);
    let Some(directory) = probe.directory(index)? else {
        return Ok(None);
    };
    let Some(names) = probe.table(&directory, b"name", limits.max_metadata_bytes)? else {
        return Ok(None);
    };
    if expected.post_script_alias_filter
        && expected
            .post_script_name
            .as_deref()
            .is_some_and(|name| !crate::names::has_post_script_name(&names, name))
    {
        return Ok(None);
    }
    let fvar = probe.table(&directory, b"fvar", crate::platform::MAX_FVAR_TABLE_BYTES)?;
    let variations = axes(expected, fvar.as_deref(), path, control)?;
    let (families, post_script_name) =
        crate::names::read(&names, 0, limits.max_metadata_bytes, control, Stage::Query)?;
    let head = probe.prefix(&directory, b"head", 54)?;
    let os2_bytes = probe.prefix(&directory, b"OS/2", 100)?;
    let os2 = os2_bytes.as_deref().and_then(crate::sfnt::parse_os2);
    let post = probe
        .prefix(&directory, b"post", 32)?
        .as_deref()
        .and_then(crate::sfnt::parse_post_header);
    let mut style = os2.map(|v| v.style).unwrap_or_default();
    if style == crate::FontStyle::Normal && post.is_some_and(|(angle, _)| angle != 0.0) {
        style = crate::FontStyle::Italic;
    }
    let monospaced = post.is_some_and(|(_, mono)| mono);
    let metadata = crate::FaceMetadata {
        families,
        post_script_name,
        weight: os2.map(|v| v.weight).unwrap_or_default(),
        stretch: os2.map(|v| v.width).unwrap_or_default(),
        style,
        monospaced,
        classification: crate::coverage::classify_lightweight(
            head.as_deref(),
            os2_bytes.as_deref(),
            monospaced,
        ),
        variation_axes: fvar
            .as_deref()
            .and_then(crate::sfnt::FvarTable::parse)
            .map(crate::face::parse_fvar_table_axes)
            .unwrap_or_default(),
    };
    control.check(Stage::Query)?;
    if crate::source::FileStamp::of_file(&opened.file) != Some(opened_stamp)
        || crate::source::FileStamp::of(path) != Some(opened_stamp)
    {
        return Err(source_changed(
            path,
            "Fontconfig file changed during lookup",
        ));
    }
    Ok(Some((Arc::new(metadata), variations)))
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
impl LocatedFace {
    /// Defer named-instance coordinates until requested. Listing a family only
    /// consults Fontconfig's pattern index, even for hundreds of named styles.
    pub(crate) fn instance_coordinates(
        &self,
        snapshot: Option<&[u8]>,
        control: &dyn Checkpoint,
    ) -> Result<&[crate::Variation], Error> {
        let LocatedSource::Disk {
            expected: Some(expected),
            ..
        } = self.backing.as_ref()
        else {
            return Ok(&self.info.variations);
        };
        if expected.location_metadata.is_none() || !expected.has_variations() {
            return Ok(&self.info.variations);
        }
        if let Some(axes) = self.instance.get() {
            return Ok(axes);
        }
        let extra;
        let fvar = if let Some(table) = snapshot
            .and_then(|bytes| crate::sfnt::RawFace::parse(bytes, 0).ok())
            .and_then(|face| face.table(b"fvar"))
        {
            table
        } else {
            extra = self.read_fvar(control)?;
            &extra
        };
        let axes = crate::registry::platform_file::axes(
            expected,
            Some(fvar),
            self.provenance().path().unwrap(),
            control,
        )?;
        Ok(self.instance.get_or_init(|| axes))
    }
}
