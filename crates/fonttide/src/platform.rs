//! Opt-in queries against the host's native font service.

use std::cell::Cell;
use std::path::PathBuf;

use crate::budget::FontLimits;
use crate::control::{Checkpoint, Stage};
use crate::error::Error;
#[cfg(any(
    windows,
    target_os = "linux",
    target_os = "freebsd",
    target_os = "android"
))]
use crate::face::FaceMetadata;
#[cfg(any(
    windows,
    target_vendor = "apple",
    target_os = "linux",
    target_os = "freebsd",
    target_os = "android"
))]
use crate::face::ResolvedFace;
use crate::face::{FontStretch, FontStyle, FontWeight, LocalizedFamilyName};
#[cfg(any(windows, target_vendor = "apple"))]
use crate::query::style_rank;
#[cfg(any(
    windows,
    target_vendor = "apple",
    target_os = "linux",
    target_os = "freebsd",
    target_os = "android"
))]
use crate::query::{FamilyName, FontMatch, FontQuery, GlyphFallback, choose_family};
#[cfg(any(
    windows,
    target_vendor = "apple",
    target_os = "linux",
    target_os = "freebsd",
    target_os = "android"
))]
use crate::registry::HostSelectionPolicy;
#[cfg(any(
    windows,
    target_os = "linux",
    target_os = "freebsd",
    target_os = "android"
))]
use crate::{error::source_changed, face::Variation};
#[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
use crate::{
    face::{FontStretch as Stretch, FontStyle as Style, FontWeight as Weight},
    query::GenericFamily,
};
#[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
use std::collections::HashMap;
#[cfg(any(
    windows,
    target_os = "linux",
    target_os = "freebsd",
    target_os = "android"
))]
use std::path::Path;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
use std::sync::OnceLock;
#[cfg(any(
    windows,
    target_vendor = "apple",
    target_os = "linux",
    target_os = "freebsd",
    target_os = "android"
))]
use std::sync::{Arc, Mutex};

#[cfg(target_os = "android")]
mod android;
#[cfg(target_vendor = "apple")]
pub(crate) mod coretext;
#[cfg(windows)]
mod dwrite;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod fontconfig;
#[cfg(target_vendor = "apple")]
pub(crate) mod sfnt;

/// Lightweight metadata for a native face candidate discovered without reading full font bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformFaceInfo {
    pub family: String,
    /// Localized OpenType family names (typographic, legacy, and WWS) reported for this face.
    pub families: Vec<LocalizedFamilyName>,
    pub post_script_name: Option<String>,
    pub path: Option<PathBuf>,
    pub face_index: Option<u32>,
    pub weight: FontWeight,
    pub stretch: FontStretch,
    pub style: FontStyle,
    /// OpenType `fvar` variation axes exposed by this face, in table order.
    pub variation_axes: Vec<crate::face::VariationAxis>,
}

impl PlatformFaceInfo {
    pub fn matches_family(&self, requested: &str) -> bool {
        unicase::eq(self.family.as_str(), requested)
            || self
                .families
                .iter()
                .any(|family| unicase::eq(family.name.as_str(), requested))
    }

    pub fn has_variation_axis(&self, tag: [u8; 4]) -> bool {
        self.variation_axes.iter().any(|axis| axis.tag == tag)
    }

    pub fn variation_axis(&self, tag: [u8; 4]) -> Option<crate::face::VariationAxis> {
        self.variation_axes
            .iter()
            .copied()
            .find(|axis| axis.tag == tag)
    }
}

/// A handle to the native font service. Opening it performs no directory scan in Rust.
/// Service calls are synchronous, with cooperative checks between calls.
#[derive(Clone)]
pub struct PlatformCatalog {
    #[cfg(windows)]
    dwrite: Arc<dwrite::Catalog>,
    #[cfg(target_os = "android")]
    android: Arc<android::Catalog>,
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fontconfig: Arc<Mutex<Arc<fontconfig::Catalog>>>,
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    generation: Arc<OnceLock<Arc<fontconfig::Catalog>>>,
    #[cfg(target_vendor = "apple")]
    inventory_stamp: Arc<Mutex<Option<u64>>>,
    #[cfg(target_vendor = "apple")]
    localized_aliases: Arc<coretext::LocalizedAliasIndex>,
    #[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
    family_cache: Arc<Mutex<FamilyCache>>,
    #[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
    post_script_cache: Arc<Mutex<PostScriptCache>>,
    #[cfg(any(
        windows,
        target_vendor = "apple",
        target_os = "linux",
        target_os = "freebsd",
        target_os = "android"
    ))]
    hant_region: Option<Arc<str>>,
    #[cfg(not(any(
        windows,
        target_vendor = "apple",
        target_os = "linux",
        target_os = "freebsd",
        target_os = "android"
    )))]
    _unavailable: (),
}

impl PlatformCatalog {
    /// Opens Core Text, DirectWrite, Fontconfig, or Android's native font service on the host.
    pub fn open(control: &dyn Checkpoint) -> Result<Self, Error> {
        control.check(Stage::Admission)?;
        #[cfg(any(
            windows,
            target_vendor = "apple",
            target_os = "linux",
            target_os = "freebsd",
            target_os = "android"
        ))]
        {
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            let config = Arc::new(fontconfig::Catalog::new()?);
            #[cfg(target_vendor = "apple")]
            let inventory_stamp = Some(coretext::inventory_stamp(control)?);
            let platform = Self {
                #[cfg(windows)]
                dwrite: Arc::new(dwrite::Catalog::new()?),
                #[cfg(target_os = "android")]
                android: Arc::new(android::Catalog::new()?),
                #[cfg(any(target_os = "linux", target_os = "freebsd"))]
                fontconfig: Arc::new(Mutex::new(config.clone())),
                #[cfg(any(target_os = "linux", target_os = "freebsd"))]
                generation: Arc::new(OnceLock::from(config)),
                #[cfg(target_vendor = "apple")]
                inventory_stamp: Arc::new(Mutex::new(inventory_stamp)),
                #[cfg(target_vendor = "apple")]
                localized_aliases: Arc::default(),
                #[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
                family_cache: Arc::default(),
                #[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
                post_script_cache: Arc::default(),
                #[cfg(any(
                    windows,
                    target_vendor = "apple",
                    target_os = "linux",
                    target_os = "freebsd",
                    target_os = "android"
                ))]
                hant_region: None,
            };
            control.check(Stage::Admission)?;
            Ok(platform)
        }
        #[cfg(not(any(
            windows,
            target_vendor = "apple",
            target_os = "linux",
            target_os = "freebsd",
            target_os = "android"
        )))]
        Err(Error::PlatformDiscoveryUnavailable {
            service: std::env::consts::OS,
        })
    }

    pub fn service(&self) -> &'static str {
        #[cfg(windows)]
        return "DirectWrite";
        #[cfg(target_vendor = "apple")]
        return "Core Text";
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        return "Fontconfig";
        #[cfg(target_os = "android")]
        return "Android";
        #[cfg(not(any(
            windows,
            target_vendor = "apple",
            target_os = "linux",
            target_os = "freebsd",
            target_os = "android"
        )))]
        std::env::consts::OS
    }

    /// Configures an optional regional preference (for example `"TW"`, `"HK"`, or `"MO"`) used
    /// when a query specifies regionless Traditional Chinese (`"zh-Hant"`).
    ///
    /// When unset (`None`), Linux Fontconfig keeps regionless `"zh-Hant"` non-destructive (honoring
    /// explicit Fontconfig rules and the host locale's Traditional Chinese region if present, rather
    /// than unconditionally rewriting to `"zh-tw"`).
    pub fn with_traditional_chinese_region(mut self, region: Option<&str>) -> Self {
        #[cfg(any(
            windows,
            target_vendor = "apple",
            target_os = "linux",
            target_os = "freebsd",
            target_os = "android"
        ))]
        {
            self.hant_region = region
                .map(str::trim)
                .filter(|r| r.len() == 2 && r.bytes().all(|b| b.is_ascii_alphabetic()))
                .map(|r| Arc::<str>::from(r.to_ascii_lowercase()));
        }
        #[cfg(not(any(
            windows,
            target_vendor = "apple",
            target_os = "linux",
            target_os = "freebsd",
            target_os = "android"
        )))]
        let _ = region;
        self
    }

    /// Returns the configured regional preference for regionless Traditional Chinese (`"zh-Hant"`),
    /// if any.
    pub fn traditional_chinese_region(&self) -> Option<&str> {
        #[cfg(any(
            windows,
            target_vendor = "apple",
            target_os = "linux",
            target_os = "freebsd",
            target_os = "android"
        ))]
        {
            self.hant_region.as_deref()
        }
        #[cfg(not(any(
            windows,
            target_vendor = "apple",
            target_os = "linux",
            target_os = "freebsd",
            target_os = "android"
        )))]
        {
            None
        }
    }

    /// Asks the host for a usable default family without retaining font bytes.
    pub fn default_family(&self, control: &dyn Checkpoint) -> Result<Option<String>, Error> {
        control.check(Stage::Query)?;
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        return self.config()?.default_family(control);
        #[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
        {
            for family in [GenericFamily::SansSerif, GenericFamily::Serif] {
                for name in family_names(
                    &FamilyName::Generic(family),
                    None,
                    self.hant_region.as_deref(),
                ) {
                    let query = FamilyQuery::new(name, &FontQuery::default(), None);
                    let preflight = Cell::new(0);
                    let candidates =
                        self.family_candidates(query, &FontLimits::default(), &preflight, control)?;
                    if default_family_eligible(&candidates, control)? {
                        control.check(Stage::Query)?;
                        return Ok(Some(name.to_owned()));
                    }
                    control.check(Stage::Query)?;
                }
            }
            Ok(None)
        }
        #[cfg(not(any(
            windows,
            target_vendor = "apple",
            target_os = "linux",
            target_os = "freebsd",
            target_os = "android"
        )))]
        Err(Error::PlatformDiscoveryUnavailable {
            service: self.service(),
        })
    }

    /// Enumerates lightweight metadata for every local face installed under `family`
    /// without reading full font files or retaining font bytes.
    pub fn family_faces(
        &self,
        family: &str,
        control: &dyn Checkpoint,
    ) -> Result<Vec<PlatformFaceInfo>, Error> {
        let mut preflight = 0;
        self.family_faces_with_limits(family, &FontLimits::default(), &mut preflight, control)
    }

    pub(crate) fn family_faces_with_limits(
        &self,
        family: &str,
        _limits: &FontLimits,
        _preflight_bytes: &mut usize,
        control: &dyn Checkpoint,
    ) -> Result<Vec<PlatformFaceInfo>, Error> {
        control.check(Stage::Query)?;
        if family.is_empty() {
            return Ok(Vec::new());
        }
        #[cfg(target_vendor = "apple")]
        return coretext::family_face_infos(
            family,
            Some(&self.localized_aliases),
            _limits,
            _preflight_bytes,
            control,
        );
        #[cfg(windows)]
        return self.dwrite.family_face_infos(family, _limits, control);
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        return self
            .config()?
            .family_face_infos(family, _limits, _preflight_bytes, control);
        #[cfg(target_os = "android")]
        return self
            .android
            .family_face_infos(family, _limits, _preflight_bytes, control);
        #[cfg(not(any(
            windows,
            target_vendor = "apple",
            target_os = "linux",
            target_os = "freebsd",
            target_os = "android"
        )))]
        Err(Error::PlatformDiscoveryUnavailable {
            service: self.service(),
        })
    }

    #[cfg(any(
        windows,
        target_vendor = "apple",
        target_os = "linux",
        target_os = "freebsd",
        target_os = "android"
    ))]
    pub(crate) fn for_operation(&self) -> Self {
        Self {
            #[cfg(windows)]
            dwrite: Arc::new(self.dwrite.for_operation()),
            #[cfg(target_os = "android")]
            android: Arc::new(self.android.for_operation()),
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            fontconfig: self.fontconfig.clone(),
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            generation: Arc::default(),
            #[cfg(target_vendor = "apple")]
            inventory_stamp: Arc::new(Mutex::new(
                self.inventory_stamp.lock().ok().and_then(|stamp| *stamp),
            )),
            #[cfg(target_vendor = "apple")]
            localized_aliases: Arc::clone(&self.localized_aliases),
            #[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
            family_cache: Arc::default(),
            #[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
            post_script_cache: Arc::default(),
            hant_region: self.hant_region.clone(),
        }
    }

    /// Checks the host's native font service for installed/uninstalled font changes and returns
    /// `(refreshed_catalog, changed)`.
    ///
    /// When `changed` is `false`, the host service reported no change and caches remain intact.
    pub fn refresh(&mut self, control: &dyn Checkpoint) -> Result<bool, Error> {
        control.check(Stage::Admission)?;
        #[cfg(any(
            windows,
            target_vendor = "apple",
            target_os = "linux",
            target_os = "freebsd",
            target_os = "android"
        ))]
        {
            let (next, changed) = self.refreshed(control)?;
            if changed {
                *self = next;
            }
            Ok(changed)
        }
        #[cfg(not(any(
            windows,
            target_vendor = "apple",
            target_os = "linux",
            target_os = "freebsd",
            target_os = "android"
        )))]
        Err(Error::PlatformDiscoveryUnavailable {
            service: self.service(),
        })
    }

    #[cfg(any(
        windows,
        target_vendor = "apple",
        target_os = "linux",
        target_os = "freebsd",
        target_os = "android"
    ))]
    pub(crate) fn refreshed(&self, control: &dyn Checkpoint) -> Result<(Self, bool), Error> {
        control.check(Stage::Admission)?;
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        {
            let mut current = self.fontconfig.lock().map_err(|_| poisoned())?;
            let fresh = current.refreshed()?;
            let changed = !Arc::ptr_eq(&current, &fresh)
                || self
                    .generation
                    .get()
                    .is_some_and(|pinned| !Arc::ptr_eq(pinned, &fresh));
            if changed {
                *current = fresh.clone();
            }
            let next = Self {
                fontconfig: self.fontconfig.clone(),
                generation: Arc::new(OnceLock::from(fresh)),
                hant_region: self.hant_region.clone(),
            };
            Ok((next, changed))
        }
        #[cfg(windows)]
        {
            let (fresh, changed) = self.dwrite.refresh()?;
            if !changed {
                return Ok((self.clone(), false));
            }
            let next = Self {
                dwrite: Arc::new(fresh),
                family_cache: Arc::default(),
                post_script_cache: Arc::default(),
                hant_region: self.hant_region.clone(),
            };
            Ok((next, true))
        }
        #[cfg(target_vendor = "apple")]
        {
            let stamp = coretext::inventory_stamp(control)?;
            let prev = *self.inventory_stamp.lock().map_err(|_| poisoned())?;
            let changed = prev != Some(stamp);
            if !changed {
                return Ok((self.clone(), false));
            }
            let next = Self {
                inventory_stamp: Arc::new(Mutex::new(Some(stamp))),
                localized_aliases: Arc::default(),
                family_cache: Arc::default(),
                post_script_cache: Arc::default(),
                hant_region: self.hant_region.clone(),
            };
            Ok((next, true))
        }
        #[cfg(target_os = "android")]
        {
            let (fresh, changed) = self.android.refresh(control)?;
            if !changed {
                return Ok((self.clone(), false));
            }
            let next = Self {
                android: Arc::new(fresh),
                family_cache: Arc::default(),
                post_script_cache: Arc::default(),
                hant_region: self.hant_region.clone(),
            };
            Ok((next, true))
        }
    }

    #[cfg(any(
        windows,
        target_vendor = "apple",
        target_os = "linux",
        target_os = "freebsd",
        target_os = "android"
    ))]
    pub(crate) fn invalidate_caches(&self) -> Self {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        {
            self.clone()
        }
        #[cfg(windows)]
        {
            Self {
                dwrite: Arc::new(self.dwrite.without_localized_aliases()),
                family_cache: Arc::default(),
                post_script_cache: Arc::default(),
                hant_region: self.hant_region.clone(),
            }
        }
        #[cfg(target_vendor = "apple")]
        {
            Self {
                inventory_stamp: self.inventory_stamp.clone(),
                localized_aliases: Arc::default(),
                family_cache: Arc::default(),
                post_script_cache: Arc::default(),
                hant_region: self.hant_region.clone(),
            }
        }
        #[cfg(target_os = "android")]
        {
            Self {
                android: Arc::new(self.android.invalidate_cached_faces()),
                family_cache: Arc::default(),
                post_script_cache: Arc::default(),
                hant_region: self.hant_region.clone(),
            }
        }
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn config(&self) -> Result<&fontconfig::Catalog, Error> {
        if let Some(config) = self.generation.get() {
            return Ok(config);
        }
        let mut current = self.fontconfig.lock().map_err(|_| poisoned())?;
        if let Some(config) = self.generation.get() {
            return Ok(config);
        }
        let fresh = current.refreshed()?;
        *current = fresh.clone();
        Ok(self.generation.get_or_init(|| fresh))
    }

    #[cfg(any(
        windows,
        target_vendor = "apple",
        target_os = "linux",
        target_os = "freebsd",
        target_os = "android"
    ))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn select(
        &self,
        font: &FontQuery,
        explicit: ExplicitFaces<'_>,
        fallback: Option<GlyphFallback<'_>>,
        limits: &FontLimits,
        preflight_bytes: &Cell<usize>,
        control: &dyn Checkpoint,
        accept: &mut AcceptFont<'_>,
    ) -> Result<Option<FontMatch>, Error> {
        control.check(if fallback.is_some() {
            Stage::Fallback
        } else {
            Stage::Query
        })?;
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        return self.config()?.select_with_limits(
            font,
            explicit,
            fallback,
            self.hant_region.as_deref(),
            limits,
            preflight_bytes,
            control,
            accept,
        );
        #[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
        self.select_families(
            font,
            explicit,
            fallback,
            limits,
            preflight_bytes,
            control,
            accept,
        )
    }

    #[cfg(any(
        windows,
        target_vendor = "apple",
        target_os = "linux",
        target_os = "freebsd",
        target_os = "android"
    ))]
    pub(crate) fn select_post_script_name(
        &self,
        post_script_name: &str,
        limits: &FontLimits,
        preflight_bytes: &Cell<usize>,
        control: &dyn Checkpoint,
        accept: &mut AcceptFallback<'_>,
    ) -> Result<Option<FontMatch>, Error> {
        control.check(Stage::Query)?;
        if post_script_name.is_empty() {
            return Ok(None);
        }
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        {
            let _ = (limits, preflight_bytes);
            return self
                .config()?
                .select_post_script_name(post_script_name, control, accept);
        }
        #[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
        {
            for face in
                &*self.post_script_candidates(post_script_name, limits, preflight_bytes, control)?
            {
                control.check(Stage::Query)?;
                if let Some(selected) = accept(face.candidate.clone())? {
                    return Ok(Some(selected));
                }
            }
            Ok(None)
        }
    }

    #[cfg(any(
        windows,
        target_os = "linux",
        target_os = "freebsd",
        target_os = "android"
    ))]
    pub(crate) fn fallback(
        &self,
        request: GlyphFallback<'_>,
        base: Option<&FaceMetadata>,
        limits: &FontLimits,
        preflight_bytes: &Cell<usize>,
        control: &dyn Checkpoint,
        accept: &mut AcceptFallback<'_>,
    ) -> Result<Option<FontMatch>, Error> {
        control.check(Stage::Fallback)?;
        #[cfg(windows)]
        {
            let _ = (limits, preflight_bytes);
            self.dwrite
                .fallback(request, base, self.hant_region.as_deref(), control, accept)
        }
        #[cfg(target_os = "android")]
        {
            self.android
                .fallback(request, base, limits, preflight_bytes, control, accept)
        }
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        {
            let (weight, stretch, style) = request.style(base);
            let family = base.and_then(FaceMetadata::family);
            let mut first_missing = None;
            let result = self.config()?.candidates_with_limits(
                fontconfig::Query {
                    families: family.as_slice(),
                    weight,
                    stretch,
                    style,
                    preferred_axes: &[],
                    text: Some(request.text),
                    language: request.language,
                    hant_region: self.hant_region.as_deref(),
                    rtl: request.rtl,
                    variation_pass: if request.require_exact_variation {
                        fontconfig::VariationPass::ExactOnly
                    } else {
                        fontconfig::VariationPass::NominalOnly
                    },
                },
                limits,
                preflight_bytes,
                control,
                None,
                |candidate, _| {
                    accept(candidate).or_else(|error| {
                        fontconfig::defer_missing_source(error, &mut first_missing)
                    })
                },
            )?;
            match (result, first_missing) {
                (None, Some(error)) => Err(error),
                (selected, _) => Ok(selected),
            }
        }
    }
}

#[cfg(any(
    windows,
    target_vendor = "apple",
    target_os = "linux",
    target_os = "freebsd",
    target_os = "android"
))]
#[derive(Clone, Copy)]
pub(crate) struct ExplicitFaces<'a> {
    faces: &'a [ResolvedFace],
    policy: Option<&'a dyn HostSelectionPolicy>,
}

#[cfg(any(
    windows,
    target_vendor = "apple",
    target_os = "linux",
    target_os = "freebsd",
    target_os = "android"
))]
impl<'a> ExplicitFaces<'a> {
    pub(crate) fn new(
        faces: &'a [ResolvedFace],
        policy: Option<&'a dyn HostSelectionPolicy>,
    ) -> Self {
        Self { faces, policy }
    }

    fn best(
        self,
        family: &FamilyName,
        query: &FontQuery,
        control: &dyn Checkpoint,
        stage: Stage,
    ) -> Result<Option<ResolvedFace>, Error> {
        if let Some(policy) = self.policy {
            control.check(stage)?;
            return Ok(policy
                .explicit_face(family, query)
                .and_then(|index| self.faces.get(index))
                .cloned());
        }
        let position = choose_family(
            self.faces.iter().map(ResolvedFace::metadata),
            family,
            query,
            control,
            stage,
        )?;
        Ok(position.map(|position| self.faces[position].clone()))
    }
}

#[cfg(any(
    windows,
    target_vendor = "apple",
    target_os = "linux",
    target_os = "freebsd",
    target_os = "android"
))]
fn poisoned() -> Error {
    Error::State("native font catalog state is poisoned")
}

#[cfg(any(
    windows,
    target_vendor = "apple",
    target_os = "linux",
    target_os = "freebsd",
    target_os = "android"
))]
pub(crate) type AcceptFallback<'a> =
    dyn FnMut(FontCandidate) -> Result<Option<FontMatch>, Error> + 'a;
#[cfg(any(
    windows,
    target_vendor = "apple",
    target_os = "linux",
    target_os = "freebsd",
    target_os = "android"
))]
pub(crate) type AcceptFont<'a> =
    dyn FnMut(FontSelection, bool) -> Result<Option<FontMatch>, Error> + 'a;

#[cfg(any(
    windows,
    target_vendor = "apple",
    target_os = "linux",
    target_os = "freebsd",
    target_os = "android"
))]
pub(crate) struct FontSelection {
    pub(crate) candidate: FontCandidate,
    pub(crate) family_fallback_used: bool,
}

#[cfg(any(
    windows,
    target_vendor = "apple",
    target_os = "linux",
    target_os = "freebsd",
    target_os = "android"
))]
#[derive(Clone)]
pub(crate) enum FontCandidate {
    Loaded(ResolvedFace),
    #[cfg(target_vendor = "apple")]
    Native(coretext::NativeFace),
    #[cfg(any(
        windows,
        target_os = "linux",
        target_os = "freebsd",
        target_os = "android"
    ))]
    File {
        path: PathBuf,
        index: u32,
        expected: Arc<PlatformFace>,
    },
}

#[cfg(any(
    windows,
    target_os = "linux",
    target_os = "freebsd",
    target_os = "android"
))]
pub(crate) const MAX_FVAR_TABLE_BYTES: usize = 1024 * 1024;

#[cfg(windows)]
#[derive(Clone, Copy)]
pub(crate) struct DwriteFileIdentity {
    pub(crate) last_write_time: u64,
    pub(crate) hmtx_len: usize,
    pub(crate) hvar_len: Option<usize>,
    pub(crate) avar_len: Option<usize>,
    pub(crate) metrics_digest: [u8; 32],
}

#[cfg(windows)]
impl DwriteFileIdentity {
    pub(crate) fn metric_tables(self) -> [(&'static [u8; 4], Option<usize>); 3] {
        [
            (b"hmtx", Some(self.hmtx_len)),
            (b"HVAR", self.hvar_len),
            (b"avar", self.avar_len),
        ]
    }
}

#[cfg(any(
    windows,
    target_os = "linux",
    target_os = "freebsd",
    target_os = "android"
))]
#[derive(Clone)]
pub(crate) struct PlatformFace {
    index: u32,
    family: String,
    post_script_name: Option<String>,
    other_families: Vec<String>,
    pub(crate) variations: Vec<Variation>,
    pub(crate) fallback_scale: f32,
    #[cfg(windows)]
    pub(crate) dwrite_identity: Option<DwriteFileIdentity>,
    #[cfg(windows)]
    pub(crate) fvar_digest: Option<[u8; 32]>,
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub(crate) named_instance: Option<u16>,
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    // An empty list requires any exact UVS. Otherwise each listed pair needs a variant glyph.
    pub(crate) required_uvs: Option<Vec<(char, char)>>,
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub(crate) unmapped_uvs_marks: Vec<char>,
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub(crate) allowed_symbol_pages: Option<[bool; 2]>,
}

#[cfg(any(
    windows,
    target_os = "linux",
    target_os = "freebsd",
    target_os = "android"
))]
impl PlatformFace {
    fn into_file(self, path: PathBuf) -> FontCandidate {
        FontCandidate::File {
            path,
            index: self.index,
            expected: Arc::new(self),
        }
    }

    pub(crate) fn has_variations(&self) -> bool {
        #[cfg(windows)]
        if self.fvar_digest.is_some() {
            return true;
        }
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        if self.named_instance.is_some() {
            return true;
        }
        !self.variations.is_empty()
    }

    #[cfg(any(windows, target_os = "android"))]
    pub(crate) fn metadata_bytes(&self) -> usize {
        self.family.len()
            + self.post_script_name.as_ref().map_or(0, String::len)
            + self
                .other_families
                .iter()
                .map(|name| size_of::<String>() + name.len())
                .sum::<usize>()
            + self.variations.len() * size_of::<Variation>()
    }

    pub(crate) fn validate(&self, face: &ResolvedFace, path: &Path) -> Result<(), Error> {
        if face.face_index() != self.index
            || !self
                .post_script_name
                .as_deref()
                .is_none_or(|name| matches_post_script_name(face, name))
            || !(matches_family(face, &self.family)
                || self
                    .other_families
                    .iter()
                    .any(|name| matches_family(face, name)))
        {
            return Err(source_changed(
                path,
                "font identity changed after platform lookup",
            ));
        }
        Ok(())
    }
}

#[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
#[derive(PartialEq, Eq, Hash)]
struct FamilyQuery {
    name: String,
    #[cfg(target_vendor = "apple")]
    system_ui: bool,
    weight: Weight,
    stretch: Stretch,
    style: Style,
    language: Option<String>,
    preferred_axes: Vec<[u8; 4]>,
}

#[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
impl FamilyQuery {
    fn new(name: &str, font: &FontQuery, language: Option<&str>) -> Self {
        Self {
            name: name.to_owned(),
            #[cfg(target_vendor = "apple")]
            system_ui: false,
            weight: font.weight,
            stretch: font.stretch,
            style: font.style,
            language: language.map(str::to_owned),
            preferred_axes: font.preferred_axes.clone(),
        }
    }
}

#[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
#[derive(Default)]
struct FamilyCache {
    entries: HashMap<FamilyQuery, Arc<[FamilyFace]>>,
    bytes: usize,
    #[cfg(windows)]
    cmap_bytes: usize,
}

#[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
#[derive(Default)]
struct PostScriptCache {
    entries: HashMap<String, Arc<[FamilyFace]>>,
    bytes: usize,
}

#[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
struct FamilyFace {
    candidate: FontCandidate,
    #[cfg(windows)]
    coverage: Option<dwrite::FamilyCoverage>,
}

#[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
fn default_family_eligible(
    candidates: &[FamilyFace],
    _control: &dyn Checkpoint,
) -> Result<bool, Error> {
    #[cfg(any(windows, target_os = "android"))]
    return Ok(!candidates.is_empty());
    #[cfg(target_vendor = "apple")]
    {
        for face in candidates {
            if let FontCandidate::Native(native) = &face.candidate
                && native.check_eligibility(None, true, _control)?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

#[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
impl PlatformCatalog {
    #[allow(clippy::too_many_arguments)]
    fn select_families(
        &self,
        font: &FontQuery,
        explicit: ExplicitFaces<'_>,
        fallback: Option<GlyphFallback<'_>>,
        limits: &FontLimits,
        preflight_bytes: &Cell<usize>,
        control: &dyn Checkpoint,
        accept: &mut AcceptFont<'_>,
    ) -> Result<Option<FontMatch>, Error> {
        let language = fallback
            .and_then(|request| request.language)
            .or(font.language.as_deref());
        let generic = font
            .family_fallback
            .filter(|_| fallback.is_none())
            .map(FamilyName::Generic);
        let stage = if fallback.is_some() {
            Stage::Fallback
        } else {
            Stage::Query
        };
        for (index, family) in font.families.iter().chain(generic.as_ref()).enumerate() {
            control.check(stage)?;
            let family_fallback_used = index == font.families.len();
            let implicit = !matches!(family, FamilyName::Named(_));
            let mut try_candidate = |candidate| {
                accept(
                    FontSelection {
                        candidate,
                        family_fallback_used,
                    },
                    implicit,
                )
            };
            if let Some(face) = explicit.best(family, font, control, stage)?
                && let Some(selected) = try_candidate(FontCandidate::Loaded(face))?
            {
                return Ok(Some(selected));
            }
            let native_family = match family {
                FamilyName::SystemUiAlias(_) => &FamilyName::Generic(GenericFamily::SystemUi),
                family => family,
            };
            for name in family_names(native_family, language, self.hant_region.as_deref()) {
                let query = FamilyQuery::new(name, font, language);
                #[cfg(target_vendor = "apple")]
                let query = FamilyQuery {
                    system_ui: name == "system-ui"
                        && matches!(native_family, FamilyName::Generic(GenericFamily::SystemUi)),
                    ..query
                };
                for face in &*self.family_candidates(query, limits, preflight_bytes, control)? {
                    control.check(stage)?;
                    #[cfg(windows)]
                    if let Some(fallback) = fallback
                        && face.coverage.as_ref().is_some_and(|coverage| {
                            !coverage.may_cover(
                                fallback.text,
                                fallback.rtl,
                                fallback.require_exact_variation,
                            )
                        })
                    {
                        continue;
                    }
                    if let Some(selected) = try_candidate(face.candidate.clone())? {
                        return Ok(Some(selected));
                    }
                }
            }
        }
        Ok(None)
    }

    fn post_script_candidates(
        &self,
        post_script_name: &str,
        _limits: &FontLimits,
        _preflight_bytes: &Cell<usize>,
        control: &dyn Checkpoint,
    ) -> Result<Arc<[FamilyFace]>, Error> {
        const MAX_ENTRIES: usize = 512;
        const MAX_BYTES: usize = 512 * 1024;

        control.check(Stage::Query)?;
        let cache = self.post_script_cache.lock().map_err(|_| poisoned())?;
        if let Some(candidates) = cache.entries.get(post_script_name) {
            return Ok(candidates.clone());
        }
        drop(cache);

        #[cfg(windows)]
        let candidates: Arc<[FamilyFace]> = self
            .dwrite
            .post_script_candidates(post_script_name, control)?
            .into();
        #[cfg(target_os = "android")]
        let candidates: Arc<[FamilyFace]> = self
            .android
            .post_script_candidates(post_script_name, _limits, _preflight_bytes, control)?
            .into();
        #[cfg(target_vendor = "apple")]
        let candidates: Arc<[FamilyFace]> =
            coretext::post_script_candidate(post_script_name, control)?
                .into_iter()
                .map(|face| FamilyFace {
                    candidate: FontCandidate::Native(face),
                })
                .collect();
        control.check(Stage::Query)?;
        let bytes =
            candidates
                .iter()
                .fold(size_of::<String>() + post_script_name.len(), |sum, face| {
                    sum.saturating_add(size_of::<FamilyFace>())
                        .saturating_add(candidate_metadata_bytes(&face.candidate))
                });
        let mut cache = self.post_script_cache.lock().map_err(|_| poisoned())?;
        if let Some(candidates) = cache.entries.get(post_script_name) {
            return Ok(candidates.clone());
        }
        if cache.entries.len() < MAX_ENTRIES && bytes <= MAX_BYTES.saturating_sub(cache.bytes) {
            cache.bytes += bytes;
            cache
                .entries
                .insert(post_script_name.to_owned(), candidates.clone());
        }
        Ok(candidates)
    }

    fn family_candidates(
        &self,
        query: FamilyQuery,
        _limits: &FontLimits,
        _preflight_bytes: &Cell<usize>,
        control: &dyn Checkpoint,
    ) -> Result<Arc<[FamilyFace]>, Error> {
        const MAX_ENTRIES: usize = 512;
        const MAX_BYTES: usize = 512 * 1024;
        #[cfg(windows)]
        const MAX_CMAP_BYTES: usize = 512 * 1024;

        control.check(Stage::Query)?;
        let cache = self.family_cache.lock().map_err(|_| poisoned())?;
        if let Some(candidates) = cache.entries.get(&query) {
            return Ok(candidates.clone());
        }
        #[cfg(windows)]
        let available = if cache.entries.len() < MAX_ENTRIES {
            MAX_CMAP_BYTES - cache.cmap_bytes
        } else {
            0
        };
        drop(cache);
        #[cfg(windows)]
        let mut remaining = available;
        #[cfg(windows)]
        let candidates: Arc<[FamilyFace]> = self
            .dwrite
            .family_candidates(&query, control, &mut remaining)?
            .into();
        #[cfg(target_os = "android")]
        let candidates: Arc<[FamilyFace]> = self
            .android
            .family_candidates(&query, _limits, _preflight_bytes, control)?
            .into();
        #[cfg(target_vendor = "apple")]
        let candidates: Arc<[FamilyFace]> = {
            let faces = if query.system_ui {
                coretext::system_ui(
                    query.weight,
                    query.stretch,
                    query.style,
                    query.language.as_deref(),
                    control,
                )?
                .into_iter()
                .collect()
            } else {
                coretext::named_candidates_with_aliases(
                    &query.name,
                    query.weight,
                    query.stretch,
                    query.style,
                    &query.preferred_axes,
                    Some(&self.localized_aliases),
                    control,
                )?
            };
            faces
                .into_iter()
                .map(|face| FamilyFace {
                    candidate: FontCandidate::Native(face),
                })
                .collect()
        };
        control.check(Stage::Query)?;
        let bytes = candidates.iter().fold(
            size_of::<FamilyQuery>()
                + query.name.len()
                + query.language.as_ref().map_or(0, String::len)
                + std::mem::size_of_val(query.preferred_axes.as_slice()),
            |sum, face| {
                sum.saturating_add(size_of::<FamilyFace>())
                    .saturating_add(candidate_metadata_bytes(&face.candidate))
            },
        );
        let mut cache = self.family_cache.lock().map_err(|_| poisoned())?;
        if let Some(candidates) = cache.entries.get(&query) {
            return Ok(candidates.clone());
        }
        let fits = cache.entries.len() < MAX_ENTRIES && bytes <= MAX_BYTES - cache.bytes;
        #[cfg(windows)]
        let fits = fits && available - remaining <= MAX_CMAP_BYTES - cache.cmap_bytes;
        if fits {
            cache.bytes += bytes;
            #[cfg(windows)]
            {
                cache.cmap_bytes += available - remaining;
            }
            cache.entries.insert(query, candidates.clone());
        }
        Ok(candidates)
    }
}

#[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
fn candidate_metadata_bytes(candidate: &FontCandidate) -> usize {
    match candidate {
        FontCandidate::Loaded(_) => 0,
        #[cfg(target_vendor = "apple")]
        FontCandidate::Native(face) => {
            face.diagnostic_path().as_os_str().len()
                + face.family.len()
                + face.post_script_name.len()
                + std::mem::size_of_val(face.variations.as_slice())
        }
        #[cfg(any(windows, target_os = "android"))]
        FontCandidate::File { path, expected, .. } => {
            path.as_os_str().len() + expected.metadata_bytes()
        }
    }
}

#[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LanguageScript {
    ZhHans,
    ZhHantHk,
    ZhHantTw,
    ZhHant,
    Ja,
    Ko,
    Other,
}

/// Parses BCP 47 or POSIX locale tags (accepting both `'-'` and `'_'` separators and ignoring
/// `.encoding` / `@modifier` suffixes and BCP 47 extension/private-use subtags such as `-u-ca-*`
/// or `-x-*`) into `(language, script, region)`.
#[cfg(any(
    windows,
    target_vendor = "apple",
    target_os = "linux",
    target_os = "freebsd",
    target_os = "android"
))]
pub(crate) fn parse_locale_parts(tag: &str) -> (Option<&str>, Option<&str>, Option<&str>) {
    let trimmed = tag
        .trim()
        .split(['.', '@'])
        .next()
        .unwrap_or_default()
        .trim();
    if trimmed.is_empty() {
        return (None, None, None);
    }
    let mut parts = trimmed.split(['-', '_']).filter(|part| !part.is_empty());
    let lang = parts.next();
    let mut script = None;
    let mut region = None;
    for part in parts {
        // Any single-character BCP 47 singleton (`-u-`, `-t-`, `-x-`, etc.) introduces extension
        // or private-use subtags that must never be mistaken for script or region identifiers.
        if part.len() == 1 {
            break;
        }
        if region.is_none()
            && script.is_none()
            && part.len() == 4
            && part.bytes().all(|b| b.is_ascii_alphabetic())
        {
            script = Some(part);
        } else if region.is_none()
            && ((part.len() == 2 && part.bytes().all(|b| b.is_ascii_alphabetic()))
                || (part.len() == 3 && part.bytes().all(|b| b.is_ascii_digit())))
        {
            region = Some(part);
            break;
        }
    }
    if script.is_none() && lang.is_some_and(|l| l.eq_ignore_ascii_case("zh")) {
        script = match region {
            Some(r)
                if r.eq_ignore_ascii_case("tw")
                    || r.eq_ignore_ascii_case("hk")
                    || r.eq_ignore_ascii_case("mo") =>
            {
                Some("Hant")
            }
            Some(r) if r.eq_ignore_ascii_case("cn") || r.eq_ignore_ascii_case("sg") => Some("Hans"),
            _ => None,
        };
    }
    (lang, script, region)
}

#[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
pub(crate) fn classify_language(
    language: Option<&str>,
    hant_region: Option<&str>,
) -> LanguageScript {
    let Some(language) = language else {
        return LanguageScript::Other;
    };
    let (lang, script, region) = parse_locale_parts(language);
    let Some(lang) = lang else {
        return LanguageScript::Other;
    };
    if lang.eq_ignore_ascii_case("ja") {
        return LanguageScript::Ja;
    }
    if lang.eq_ignore_ascii_case("ko") {
        return LanguageScript::Ko;
    }
    if lang.eq_ignore_ascii_case("zh") {
        if script.is_some_and(|s| s.eq_ignore_ascii_case("hant")) {
            let effective_region = region.or(hant_region);
            return match effective_region {
                Some(r) if r.eq_ignore_ascii_case("hk") || r.eq_ignore_ascii_case("mo") => {
                    LanguageScript::ZhHantHk
                }
                Some(r) if r.eq_ignore_ascii_case("tw") => LanguageScript::ZhHantTw,
                _ => LanguageScript::ZhHant,
            };
        }
        // `zh`, `zh-Hans`, `zh-CN`, `zh-SG` default to Simplified Chinese.
        return LanguageScript::ZhHans;
    }
    LanguageScript::Other
}

#[cfg(any(windows, target_vendor = "apple"))]
pub(crate) fn requested_generic(font: Option<&FontQuery>) -> Option<GenericFamily> {
    let font = font?;
    font.families
        .iter()
        .find_map(|family| match family {
            FamilyName::Generic(generic) => Some(*generic),
            FamilyName::SystemUiAlias(_) => Some(GenericFamily::SystemUi),
            FamilyName::Named(_) => None,
        })
        .or(font.family_fallback)
}

#[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
pub(crate) fn family_names<'a>(
    family: &'a FamilyName,
    language: Option<&str>,
    hant_region: Option<&str>,
) -> Vec<&'a str> {
    let generic = match family {
        FamilyName::Named(name) => return vec![name],
        FamilyName::SystemUiAlias(_) => unreachable!("UI alias is resolved before host lookup"),
        FamilyName::Generic(generic) => generic,
    };
    let script = classify_language(language, hant_region);
    use GenericFamily::{Cursive, Fantasy, Monospace, SansSerif, Serif, SystemUi};
    use LanguageScript::{Ja, Ko, ZhHans, ZhHant, ZhHantHk, ZhHantTw};
    #[cfg(windows)]
    return match (script, generic) {
        (ZhHans, Serif) => vec![
            "SimSun",
            "NSimSun",
            "FangSong",
            "Times New Roman",
            "Georgia",
            "Cambria",
        ],
        (ZhHans, SansSerif) => vec![
            "Microsoft YaHei",
            "DengXian",
            "SimHei",
            "Arial",
            "Segoe UI",
            "Tahoma",
        ],
        (ZhHans, Monospace) => vec![
            "Noto Sans Mono CJK SC",
            "NSimSun",
            "Consolas",
            "Courier New",
            "Lucida Console",
        ],
        (ZhHans, SystemUi) => vec!["Microsoft YaHei UI", "Segoe UI", "Arial"],
        (ZhHans, Cursive) => vec!["KaiTi", "FangSong", "Segoe Script", "Segoe UI"],
        (ZhHantHk, Serif) => vec![
            "MingLiU_HKSCS",
            "PMingLiU",
            "MingLiU",
            "Times New Roman",
            "Georgia",
            "Cambria",
        ],
        (ZhHantHk, SansSerif) => vec!["Microsoft JhengHei", "Arial", "Segoe UI", "Tahoma"],
        (ZhHantHk, Monospace) => vec![
            "Noto Sans Mono CJK HK",
            "MingLiU_HKSCS",
            "MingLiU",
            "Consolas",
            "Courier New",
            "Lucida Console",
        ],
        (ZhHantHk, SystemUi) => vec!["Microsoft JhengHei UI", "Segoe UI", "Arial"],
        (ZhHantHk, Cursive) => vec!["DFKai-SB", "Segoe Script", "Segoe UI"],
        (ZhHantTw | ZhHant, Serif) => vec![
            "PMingLiU",
            "MingLiU",
            "Times New Roman",
            "Georgia",
            "Cambria",
        ],
        (ZhHantTw | ZhHant, SansSerif) => vec!["Microsoft JhengHei", "Arial", "Segoe UI", "Tahoma"],
        (ZhHantTw | ZhHant, Monospace) => vec![
            "Noto Sans Mono CJK TC",
            "MingLiU",
            "Consolas",
            "Courier New",
            "Lucida Console",
        ],
        (ZhHantTw | ZhHant, SystemUi) => vec!["Microsoft JhengHei UI", "Segoe UI", "Arial"],
        (ZhHantTw | ZhHant, Cursive) => vec!["DFKai-SB", "Segoe Script", "Segoe UI"],
        (Ja, Serif) => vec![
            "Yu Mincho",
            "MS PMincho",
            "MS Mincho",
            "Times New Roman",
            "Georgia",
            "Cambria",
        ],
        (Ja, SansSerif) => vec![
            "Yu Gothic",
            "Meiryo",
            "MS PGothic",
            "Arial",
            "Segoe UI",
            "Tahoma",
        ],
        (Ja, Monospace) => vec![
            "Noto Sans Mono CJK JP",
            "MS Gothic",
            "BIZ UDGothic",
            "Consolas",
            "Courier New",
            "Lucida Console",
        ],
        (Ja, SystemUi) => vec!["Yu Gothic UI", "Meiryo UI", "Segoe UI", "Arial"],
        (Ko, Serif) => vec!["Batang", "Gungsuh", "Times New Roman", "Georgia", "Cambria"],
        (Ko, SansSerif) => vec![
            "Malgun Gothic",
            "Gulim",
            "Dotum",
            "Arial",
            "Segoe UI",
            "Tahoma",
        ],
        (Ko, Monospace) => vec![
            "Noto Sans Mono CJK KR",
            "BatangChe",
            "GulimChe",
            "Consolas",
            "Courier New",
            "Lucida Console",
        ],
        (Ko, SystemUi) => vec!["Malgun Gothic", "Segoe UI", "Arial"],
        (_, SystemUi) => vec!["Segoe UI", "Arial"],
        (_, SansSerif) => vec!["Arial", "Segoe UI", "Tahoma"],
        (_, Serif) => vec!["Times New Roman", "Georgia", "Cambria"],
        (_, Monospace) => vec!["Consolas", "Courier New", "Lucida Console"],
        (_, Cursive) => vec!["Segoe Script", "Comic Sans MS", "Segoe UI"],
        (_, Fantasy) => vec!["Impact", "Segoe UI"],
    };
    #[cfg(target_vendor = "apple")]
    return match (script, generic) {
        (ZhHans, Serif) => vec!["Songti SC", "STSong", "Times", "Times New Roman", "Georgia"],
        (ZhHans, SansSerif) => vec![
            "PingFang SC",
            "Hiragino Sans GB",
            "Heiti SC",
            "Helvetica",
            "Arial",
            "Helvetica Neue",
        ],
        (ZhHans, Monospace) => vec!["Noto Sans Mono CJK SC", "Menlo", "Courier", "Courier New"],
        (ZhHans, SystemUi) => vec!["system-ui", "PingFang SC", "Helvetica", "Arial"],
        (ZhHans, Cursive) => vec!["Kaiti SC", "STKaiti", "Apple Chancery", "Helvetica"],
        (ZhHantHk, Serif) => vec!["Songti TC", "STSong", "Times", "Times New Roman", "Georgia"],
        (ZhHantHk, SansSerif) => vec![
            "PingFang HK",
            "PingFang TC",
            "Heiti TC",
            "Helvetica",
            "Arial",
            "Helvetica Neue",
        ],
        (ZhHantHk, Monospace) => vec!["Noto Sans Mono CJK HK", "Menlo", "Courier", "Courier New"],
        (ZhHantHk, SystemUi) => vec![
            "system-ui",
            "PingFang HK",
            "PingFang TC",
            "Helvetica",
            "Arial",
        ],
        (ZhHantHk, Cursive) => vec!["Kaiti TC", "Apple Chancery", "Helvetica"],
        (ZhHantTw | ZhHant, Serif) => {
            vec!["Songti TC", "STSong", "Times", "Times New Roman", "Georgia"]
        }
        (ZhHantTw | ZhHant, SansSerif) => vec![
            "PingFang TC",
            "Heiti TC",
            "Helvetica",
            "Arial",
            "Helvetica Neue",
        ],
        (ZhHantTw | ZhHant, Monospace) => {
            vec!["Noto Sans Mono CJK TC", "Menlo", "Courier", "Courier New"]
        }
        (ZhHantTw | ZhHant, SystemUi) => vec!["system-ui", "PingFang TC", "Helvetica", "Arial"],
        (ZhHantTw | ZhHant, Cursive) => vec!["Kaiti TC", "Apple Chancery", "Helvetica"],
        (Ja, Serif) => vec![
            "Hiragino Mincho ProN",
            "YuMincho",
            "Times",
            "Times New Roman",
            "Georgia",
        ],
        (Ja, SansSerif) => vec![
            "Hiragino Sans",
            "Hiragino Kaku Gothic ProN",
            "YuGothic",
            "Helvetica",
            "Arial",
            "Helvetica Neue",
        ],
        (Ja, Monospace) => vec![
            "Osaka-Mono",
            "Noto Sans Mono CJK JP",
            "Menlo",
            "Courier",
            "Courier New",
        ],
        (Ja, SystemUi) => vec!["system-ui", "Hiragino Sans", "Helvetica", "Arial"],
        (Ja, Cursive) => vec!["YuKyokasho", "Apple Chancery", "Helvetica"],
        (Ko, Serif) => vec!["AppleMyungjo", "Times", "Times New Roman", "Georgia"],
        (Ko, SansSerif) => vec![
            "Apple SD Gothic Neo",
            "AppleGothic",
            "Helvetica",
            "Arial",
            "Helvetica Neue",
        ],
        (Ko, Monospace) => vec!["Noto Sans Mono CJK KR", "Menlo", "Courier", "Courier New"],
        (Ko, SystemUi) => vec!["system-ui", "Apple SD Gothic Neo", "Helvetica", "Arial"],
        (_, SystemUi) => vec!["system-ui", "Helvetica", "Arial"],
        (_, SansSerif) => vec!["Helvetica", "Arial", "Helvetica Neue"],
        (_, Serif) => vec!["Times", "Times New Roman", "Georgia"],
        (_, Monospace) => vec!["Courier", "Menlo", "Courier New"],
        (_, Cursive) => vec!["Apple Chancery", "Helvetica"],
        (_, Fantasy) => vec!["Papyrus", "Helvetica"],
    };
    #[cfg(target_os = "android")]
    match (script, generic) {
        (ZhHans, Serif) => vec!["Noto Serif CJK SC", "Noto Serif", "Droid Serif", "Roboto"],
        (ZhHans, SansSerif | SystemUi) => {
            vec!["Noto Sans CJK SC", "Roboto", "Noto Sans", "Droid Sans"]
        }
        (ZhHantHk, Serif) => vec![
            "Noto Serif CJK HK",
            "Noto Serif CJK TC",
            "Noto Serif",
            "Droid Serif",
            "Roboto",
        ],
        (ZhHantHk, SansSerif | SystemUi) => vec![
            "Noto Sans CJK HK",
            "Noto Sans CJK TC",
            "Roboto",
            "Noto Sans",
            "Droid Sans",
        ],
        (ZhHantTw | ZhHant, Serif) => {
            vec!["Noto Serif CJK TC", "Noto Serif", "Droid Serif", "Roboto"]
        }
        (ZhHantTw | ZhHant, SansSerif | SystemUi) => {
            vec!["Noto Sans CJK TC", "Roboto", "Noto Sans", "Droid Sans"]
        }
        (Ja, Serif) => vec!["Noto Serif CJK JP", "Noto Serif", "Droid Serif", "Roboto"],
        (Ja, SansSerif | SystemUi) => vec!["Noto Sans CJK JP", "Roboto", "Noto Sans", "Droid Sans"],
        (Ko, Serif) => vec!["Noto Serif CJK KR", "Noto Serif", "Droid Serif", "Roboto"],
        (Ko, SansSerif | SystemUi) => vec!["Noto Sans CJK KR", "Roboto", "Noto Sans", "Droid Sans"],
        (_, SystemUi | SansSerif) => vec!["Roboto", "Noto Sans", "Droid Sans"],
        (_, Serif) => vec!["Noto Serif", "Droid Serif", "Roboto"],
        (_, Monospace) => vec!["Droid Sans Mono", "Roboto Mono", "Cutive Mono"],
        (_, Cursive) => vec!["Dancing Script", "Roboto"],
        (_, Fantasy) => vec!["Roboto", "Noto Sans"],
    }
}

#[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
fn css_width(stretch: Stretch) -> f32 {
    stretch.percentage()
}

#[cfg(target_vendor = "apple")]
fn ranked_faces<T>(
    faces: Vec<(T, Weight, Stretch, Style)>,
    weight: Weight,
    stretch: Stretch,
    style: Style,
) -> Vec<T> {
    ranked_axis_faces(
        faces
            .into_iter()
            .map(|(face, weight, stretch, style)| {
                (face, f32::from(weight.0), css_width(stretch), style)
            })
            .collect(),
        f32::from(weight.0),
        css_width(stretch),
        style,
    )
}

#[cfg(any(windows, target_vendor = "apple"))]
fn ranked_axis_faces<T>(
    mut faces: Vec<(T, f32, f32, Style)>,
    weight: f32,
    width: f32,
    style: Style,
) -> Vec<T> {
    faces.sort_by_key(|&(_, candidate_weight, candidate_width, candidate_style)| {
        style_rank(
            weight,
            width,
            style,
            candidate_weight,
            candidate_width,
            candidate_style,
        )
    });
    faces.into_iter().map(|(face, ..)| face).collect()
}

#[cfg(any(
    windows,
    target_vendor = "apple",
    target_os = "linux",
    target_os = "freebsd",
    target_os = "android"
))]
fn matches_post_script_name(face: &ResolvedFace, expected: &str) -> bool {
    face.metadata().post_script_name.as_deref() == Some(expected)
        || face
            .parser_face()
            .and_then(|face| face.raw_face().table(ttf_parser::Tag::from_bytes(b"name")))
            .is_some_and(|table| crate::names::has_post_script_name(table, expected))
}

#[cfg(any(
    windows,
    target_vendor = "apple",
    target_os = "linux",
    target_os = "freebsd",
    target_os = "android"
))]
fn matches_family(face: &ResolvedFace, expected: &str) -> bool {
    ttf_parser::RawFace::parse(face.bytes(), face.face_index())
        .ok()
        .and_then(|raw| raw.table(ttf_parser::Tag::from_bytes(b"name")))
        .is_some_and(|table| crate::names::has_family_name(table, expected))
}

#[cfg(all(test, target_vendor = "apple"))]
#[test]
fn literal_system_ui_does_not_reuse_the_core_text_ui_query() {
    use crate::NoopCheckpoint;

    let catalog = PlatformCatalog::open(&NoopCheckpoint).unwrap();
    for (family, system_ui) in [
        (FamilyName::from("system-ui"), false),
        (FamilyName::Generic(GenericFamily::SystemUi), true),
    ] {
        let preflight = Cell::new(0);
        catalog
            .select(
                &FontQuery::new([family]),
                ExplicitFaces::new(&[], None),
                None,
                &FontLimits::default(),
                &preflight,
                &NoopCheckpoint,
                &mut |_, _| Ok(None),
            )
            .unwrap();
        let cache = catalog.family_cache.lock().unwrap();
        assert_eq!(
            cache
                .entries
                .keys()
                .filter(|key| key.name == "system-ui")
                .count(),
            usize::from(system_ui) + 1
        );
        assert!(
            cache
                .entries
                .keys()
                .any(|key| key.name == "system-ui" && key.system_ui == system_ui)
        );
    }
}

#[cfg(all(test, any(windows, target_vendor = "apple", target_os = "android")))]
#[test]
fn language_aware_generic_families_respect_script_region_and_underscore_separators() {
    assert_eq!(
        parse_locale_parts("zh_Hant_HK.UTF-8"),
        (Some("zh"), Some("Hant"), Some("HK"))
    );
    assert_eq!(
        parse_locale_parts("zh_CN@euro"),
        (Some("zh"), Some("Hans"), Some("CN"))
    );
    // BCP 47 extension / private-use singletons must never be mistaken for regions.
    assert_eq!(
        parse_locale_parts("zh-Hant-u-ca-chinese"),
        (Some("zh"), Some("Hant"), None)
    );
    assert_eq!(
        parse_locale_parts("zh-Hans-x-tw"),
        (Some("zh"), Some("Hans"), None)
    );
    assert_eq!(
        classify_language(Some("zh-Hant-u-ca-chinese"), Some("HK")),
        LanguageScript::ZhHantHk
    );
    assert_eq!(
        classify_language(Some("zh_Hans"), None),
        LanguageScript::ZhHans
    );
    assert_eq!(
        classify_language(Some("zh_Hant_HK"), None),
        LanguageScript::ZhHantHk
    );
    assert_eq!(
        classify_language(Some("zh-Hant"), Some("hk")),
        LanguageScript::ZhHantHk
    );
    assert_eq!(
        classify_language(Some("zh-Hant"), None),
        LanguageScript::ZhHant
    );
    assert_eq!(classify_language(Some("ja_JP"), None), LanguageScript::Ja);
    assert_eq!(classify_language(Some("ko_KR"), None), LanguageScript::Ko);

    let zh_serif = family_names(
        &FamilyName::Generic(GenericFamily::Serif),
        Some("zh-Hans"),
        None,
    );
    let en_serif = family_names(
        &FamilyName::Generic(GenericFamily::Serif),
        Some("en-US"),
        None,
    );
    assert_ne!(zh_serif[0], en_serif[0]);

    let ja_serif = family_names(&FamilyName::Generic(GenericFamily::Serif), Some("ja"), None);
    assert_ne!(ja_serif[0], en_serif[0]);

    let hk_sans = family_names(
        &FamilyName::Generic(GenericFamily::SansSerif),
        Some("zh_Hant_HK"),
        None,
    );
    let cn_sans = family_names(
        &FamilyName::Generic(GenericFamily::SansSerif),
        Some("zh_CN"),
        None,
    );
    assert_ne!(hk_sans[0], cn_sans[0]);
}

#[cfg(all(test, target_vendor = "apple"))]
#[test]
fn macos_generic_serif_for_cjk_resolves_cjk_serif_family() {
    use crate::{Catalog, FontRegistry, NoopCheckpoint};

    let platform = PlatformCatalog::open(&NoopCheckpoint).unwrap();
    let registry = FontRegistry::new(
        Catalog::builder()
            .with_platform(platform)
            .build(&NoopCheckpoint)
            .unwrap(),
    );
    let mut query = FontQuery::new([GenericFamily::Serif]);
    query.language = Some("zh-Hans".to_owned());
    let matched = registry
        .resolve(&query, &NoopCheckpoint)
        .unwrap()
        .expect("macOS resolves zh-Hans serif");
    let family = matched.face.metadata().family().unwrap_or_default();
    assert!(
        family != "Times" && family != "Times New Roman",
        "expected CJK serif for zh-Hans on macOS, got {family}"
    );
}

#[cfg(all(test, target_vendor = "apple"))]
#[test]
fn macos_family_faces_populates_face_index_and_localized_families() {
    use crate::NoopCheckpoint;

    let platform = PlatformCatalog::open(&NoopCheckpoint).unwrap();
    for probe_family in ["Helvetica", "PingFang SC"] {
        let faces = platform
            .family_faces(probe_family, &NoopCheckpoint)
            .unwrap();
        if faces.is_empty() {
            continue;
        }
        let file_backed: Vec<_> = faces.iter().filter(|info| info.path.is_some()).collect();
        assert!(
            !file_backed.is_empty(),
            "expected at least one file-backed face for {probe_family}"
        );
        for info in file_backed {
            let idx = info
                .face_index
                .unwrap_or_else(|| panic!("missing face_index for {:?}", info.path));
            assert!(
                !info.families.is_empty(),
                "expected localized families for {probe_family}"
            );
            assert!(info.matches_family(probe_family));
            let path = info.path.as_ref().unwrap();
            let bytes = std::fs::read(path).unwrap();
            let parsed = ttf_parser::Face::parse(&bytes, idx).unwrap_or_else(|err| {
                panic!("Face::parse failed for {path:?}#{idx}: {err:?}");
            });
            if let Some(ps) = info.post_script_name.as_deref() {
                let raw_name = parsed
                    .raw_face()
                    .table(ttf_parser::Tag::from_bytes(b"name"))
                    .unwrap();
                assert!(
                    crate::names::has_post_script_name(raw_name, ps),
                    "face_index {idx} in {path:?} did not match PostScript name {ps}"
                );
            }
        }
    }

    // Verify TTC face_index probing obeys FontLimits::max_system_scan_bytes and charges preflight.
    let zero_limits = FontLimits {
        max_system_scan_bytes: 0,
        ..FontLimits::default()
    };
    let mut preflight = 0;
    let err = platform
        .family_faces_with_limits("Helvetica", &zero_limits, &mut preflight, &NoopCheckpoint)
        .unwrap_err();
    assert_eq!(err.kind(), crate::ErrorKind::LimitExceeded);
}

#[cfg(all(test, target_vendor = "apple"))]
#[test]
fn macos_localized_cjk_family_alias_resolves_natively() {
    use crate::{Catalog, FontRegistry, NoopCheckpoint};

    let platform = PlatformCatalog::open(&NoopCheckpoint).unwrap();
    let mut alias_pair = None;
    for english in ["PingFang SC", "Songti SC", "Hiragino Sans", "STHeiti"] {
        let faces = platform.family_faces(english, &NoopCheckpoint).unwrap();
        if let Some(localized) = faces
            .iter()
            .flat_map(|info| &info.families)
            .find(|name| !name.name.is_ascii() && !unicase::eq(name.name.as_str(), english))
        {
            alias_pair = Some((english.to_owned(), localized.name.clone()));
            break;
        }
    }
    let Some((english, localized)) = alias_pair else {
        return;
    };
    let via_alias = platform.family_faces(&localized, &NoopCheckpoint).unwrap();
    assert!(
        !via_alias.is_empty(),
        "expected platform.family_faces({localized:?}) to match {english:?}"
    );
    assert!(via_alias.iter().any(|info| info.matches_family(&english)));

    let registry = FontRegistry::new(
        Catalog::builder()
            .with_platform(platform)
            .build(&NoopCheckpoint)
            .unwrap(),
    );
    let matched = registry
        .resolve(&FontQuery::new([localized.as_str()]), &NoopCheckpoint)
        .unwrap()
        .unwrap_or_else(|| panic!("expected registry to resolve localized alias {localized:?}"));
    assert!(
        matched.face.metadata().matches_family(&english)
            || matched.face.metadata().matches_family(&localized),
        "resolved unexpected family {:?}",
        matched.face.metadata().families
    );
}
