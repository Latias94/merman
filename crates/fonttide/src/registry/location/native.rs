use super::*;
use crate::{
    FaceProvenance, LocatedClusterQuery,
    platform::{ExplicitFaces, FontCandidate},
};

impl FontRegistry {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn locate_native(
        &self,
        state: &mut State,
        query: &FontQuery,
        policy: Option<&dyn crate::registry::HostSelectionPolicy>,
        cluster: Option<(&LocatedClusterQuery<'_>, bool)>,
        control: &dyn Checkpoint,
    ) -> Result<Option<LocatedFace>, Error> {
        let Some(platform) = state.platform.clone() else {
            return Ok(None);
        };
        let limits = state.limits.clone();
        let preflight = std::cell::Cell::new(state.stats.preflight_bytes);
        #[cfg(feature = "cluster-fallback")]
        let fallback = cluster.map(|(q, exact)| q.glyph_fallback().with_exact_variation(exact));
        #[cfg(not(feature = "cluster-fallback"))]
        let fallback = None;
        let res = platform.locate(
            query,
            ExplicitFaces::new(self.catalog.initial_faces(), policy),
            fallback,
            &limits,
            &preflight,
            control,
            &mut |selection, implicit| {
                let Some(mut face) = self.native_face(
                    state,
                    selection.candidate,
                    implicit,
                    fallback,
                    &preflight,
                    control,
                )?
                else {
                    return Ok(None);
                };
                if let Some((cluster_query, require_exact_variation)) = cluster {
                    evaluate_located_fallback(
                        face,
                        cluster_query,
                        implicit,
                        require_exact_variation,
                        control,
                    )
                } else {
                    face.fallback = selection.family_fallback_used;
                    Ok(Some(face))
                }
            },
        );
        state.stats.preflight_bytes = preflight.get();
        res
    }

    pub(super) fn locate_native_fallback(
        &self,
        state: &mut State,
        query: &LocatedClusterQuery<'_>,
        require_exact_variation: bool,
        control: &dyn Checkpoint,
    ) -> Result<Option<LocatedFace>, Error> {
        let Some(platform) = state.platform.clone() else {
            return Ok(None);
        };
        let fallback = query
            .glyph_fallback()
            .with_exact_variation(require_exact_variation);
        let base = query.base_metadata();
        let preflight = std::cell::Cell::new(state.stats.preflight_bytes);
        #[cfg(target_vendor = "apple")]
        let res = {
            let origin = if let Some(LocatedSource::CoreText(native, _)) =
                query.base.map(|face| face.backing.as_ref())
            {
                Some(native.as_ref().clone())
            } else if let Some(resolved_base) = query.resolved_base {
                state.native_origin(query.font, resolved_base, control)?
            } else {
                None
            };
            crate::platform::coretext::fallback_candidates(
                fallback,
                base,
                origin.as_ref(),
                platform.traditional_chinese_region(),
                platform.display_density(),
                control,
                &mut |face| {
                    let Some(located) = self.native_face(
                        state,
                        FontCandidate::Native(face),
                        true,
                        Some(fallback),
                        &preflight,
                        control,
                    )?
                    else {
                        return Ok(None);
                    };
                    evaluate_located_fallback(
                        located,
                        query,
                        true,
                        require_exact_variation,
                        control,
                    )
                },
            )
        };
        #[cfg(not(target_vendor = "apple"))]
        let res = {
            let limits = state.limits.clone();
            platform.fallback_with_mode(
                true,
                fallback,
                base,
                &limits,
                &preflight,
                control,
                &mut |candidate| {
                    let Some(located) = self.native_face(
                        state,
                        candidate,
                        true,
                        Some(fallback),
                        &preflight,
                        control,
                    )?
                    else {
                        return Ok(None);
                    };
                    evaluate_located_fallback(
                        located,
                        query,
                        true,
                        require_exact_variation,
                        control,
                    )
                },
            )
        };
        state.stats.preflight_bytes = preflight.get();
        res
    }

    pub(super) fn native_face(
        &self,
        state: &State,
        candidate: FontCandidate,
        implicit: bool,
        fallback: Option<crate::query::GlyphFallback<'_>>,
        _preflight: &std::cell::Cell<usize>,
        control: &dyn Checkpoint,
    ) -> Result<Option<LocatedFace>, Error> {
        control.check(if fallback.is_some() {
            Stage::Fallback
        } else {
            Stage::Query
        })?;
        let service = state.platform.as_ref().unwrap().service();
        let limits = Arc::new(state.limits.clone());
        let owner = state.location_owner.clone();
        let located = match candidate {
            FontCandidate::Loaded(face) => self.explicit_location(state, &face)?,
            #[cfg(target_vendor = "apple")]
            FontCandidate::Native(face) => {
                if implicit && !face.check_eligibility(fallback, true, control)? {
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
                    LocatedSource::CoreText(Arc::new(face), self.catalog.open_files()),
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
                #[cfg(any(
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "freebsd"
                ))]
                let Some((metadata, variations)) = fontconfig_face(
                    &path, index, &expected, &stamp, &limits, _preflight, control,
                )?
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
                    pool: self.catalog.open_files(),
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
        if implicit
            && fallback.is_none()
            && !located.metadata().classification.allows_implicit_text()
        {
            return Ok(None);
        }
        Ok(Some(located))
    }
}

#[cfg(any(
    all(target_os = "linux", not(target_env = "ohos")),
    target_os = "freebsd"
))]
type MetadataAndAxes = (Arc<crate::FaceMetadata>, Vec<crate::Variation>);

#[cfg(any(
    all(target_os = "linux", not(target_env = "ohos")),
    target_os = "freebsd"
))]
fn fontconfig_face(
    path: &Path,
    index: u32,
    expected: &crate::platform::PlatformFace,
    stamp: &std::sync::OnceLock<crate::source::FileStamp>,
    limits: &crate::FontLimits,
    preflight: &std::cell::Cell<usize>,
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
    let mut used = preflight.get();
    let probe_res = (|| -> Result<Option<MetadataAndAxes>, Error> {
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
        if expected.allowed_symbol_pages.is_some_and(|pages| {
            !os2_bytes
                .as_deref()
                .and_then(crate::coverage::PlatformCmap::legacy_arabic_page)
                .is_some_and(|page| pages[page])
        }) {
            return Ok(None);
        }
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
            color_tables: directory.color_tables(),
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
    })();
    preflight.set(used);
    probe_res
}

#[cfg(any(
    all(target_os = "linux", not(target_env = "ohos")),
    target_os = "freebsd"
))]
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
