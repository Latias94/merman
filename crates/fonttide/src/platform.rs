//! Opt-in queries against the host's native font service.

#[cfg(any(
    windows,
    target_vendor = "apple",
    all(target_os = "linux", not(target_env = "ohos")),
    target_os = "freebsd",
    target_os = "android"
))]
use std::cell::Cell;
use std::path::PathBuf;

use crate::budget::FontLimits;
use crate::control::{Checkpoint, Stage};
use crate::error::Error;
#[cfg(any(
    windows,
    all(target_os = "linux", not(target_env = "ohos")),
    target_os = "freebsd",
    target_os = "android"
))]
use crate::face::FaceMetadata;
#[cfg(any(
    windows,
    target_vendor = "apple",
    all(target_os = "linux", not(target_env = "ohos")),
    target_os = "freebsd",
    target_os = "android"
))]
use crate::face::ResolvedFace;
use crate::face::{FontStretch, FontStyle, FontWeight, LocalizedFamilyName};
use crate::preset::DisplayDensity;
#[cfg(any(
    all(target_os = "linux", not(target_env = "ohos")),
    target_os = "freebsd",
    target_os = "android",
    test
))]
pub(crate) use crate::preset::parse_locale_parts;
#[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
use crate::preset::{CjkFallbackPreset, CjkScript, TargetPlatform};
#[cfg(any(windows, target_vendor = "apple"))]
use crate::query::style_rank;
#[cfg(any(
    windows,
    target_vendor = "apple",
    all(target_os = "linux", not(target_env = "ohos")),
    target_os = "freebsd",
    target_os = "android"
))]
use crate::query::{
    FamilyName, FontMatch, FontQuery, GlyphFallback, choose_family, ranked_style, visit_family,
};
#[cfg(any(
    windows,
    target_vendor = "apple",
    all(target_os = "linux", not(target_env = "ohos")),
    target_os = "freebsd",
    target_os = "android"
))]
use crate::registry::HostSelectionPolicy;
#[cfg(any(
    windows,
    all(target_os = "linux", not(target_env = "ohos")),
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
    all(target_os = "linux", not(target_env = "ohos")),
    target_os = "freebsd",
    target_os = "android"
))]
use std::path::Path;
#[cfg(any(
    all(target_os = "linux", not(target_env = "ohos")),
    target_os = "freebsd"
))]
use std::sync::OnceLock;
#[cfg(any(
    windows,
    target_vendor = "apple",
    all(target_os = "linux", not(target_env = "ohos")),
    target_os = "freebsd",
    target_os = "android"
))]
use std::sync::{Arc, Mutex};

#[cfg(target_os = "android")]
mod android;
#[cfg(all(test, not(target_os = "android")))]
#[path = "platform/android/xml.rs"]
mod android_xml_tests;
#[cfg(any(
    windows,
    target_vendor = "apple",
    all(target_os = "linux", not(target_env = "ohos")),
    target_os = "freebsd",
    target_os = "android"
))]
pub(crate) mod cache;
#[cfg(target_vendor = "apple")]
pub(crate) mod coretext;
#[cfg(windows)]
pub(crate) mod dwrite;
#[cfg(any(
    all(target_os = "linux", not(target_env = "ohos")),
    target_os = "freebsd"
))]
mod fontconfig;
#[cfg(all(target_os = "linux", target_env = "ohos"))]
pub(crate) mod ohos;
#[cfg(all(test, not(all(target_os = "linux", target_env = "ohos"))))]
#[path = "platform/ohos.rs"]
mod ohos_tests;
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

    #[cfg(any(
        windows,
        target_vendor = "apple",
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd",
        target_os = "android"
    ))]
    pub(crate) fn owned_metadata_bytes(&self) -> usize {
        let families_bytes: usize = self.families.iter().fold(0usize, |acc, item| {
            acc.saturating_add(size_of::<LocalizedFamilyName>())
                .saturating_add(item.name.len())
                .saturating_add(item.language.as_deref().map_or(0, str::len))
        });
        size_of::<Self>()
            .saturating_add(self.family.len())
            .saturating_add(families_bytes)
            .saturating_add(self.post_script_name.as_deref().map_or(0, str::len))
            .saturating_add(self.path.as_ref().map_or(0, |p| p.as_os_str().len()))
            .saturating_add(std::mem::size_of_val(self.variation_axes.as_slice()))
    }
}

/// Local installation status of a native platform font candidate.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum FaceAvailability {
    /// Installed locally and immediately usable without download or activation.
    #[default]
    Local,
    /// Advertised by the OS catalog as downloadable on demand; not locally present.
    Downloadable,
}

/// Lightweight native face metadata paired with its local/downloadable availability state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvailablePlatformFace {
    pub info: PlatformFaceInfo,
    pub availability: FaceAvailability,
}

#[cfg(any(
    all(target_os = "linux", not(target_env = "ohos")),
    target_os = "freebsd"
))]
struct FontconfigState {
    catalog: Arc<fontconfig::Catalog>,
    needs_reload: bool,
}

/// A handle to the native font service. Opening it performs no directory scan in Rust.
/// Service calls are synchronous, with cooperative checks between calls.
#[derive(Clone)]
pub struct PlatformCatalog {
    #[cfg(windows)]
    dwrite: Arc<dwrite::Catalog>,
    #[cfg(target_os = "android")]
    android: Arc<android::Catalog>,
    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd"
    ))]
    fontconfig: Arc<Mutex<FontconfigState>>,
    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd"
    ))]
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
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd",
        target_os = "android"
    ))]
    hant_region: Option<Arc<str>>,
    #[cfg(any(
        windows,
        target_vendor = "apple",
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd",
        target_os = "android"
    ))]
    display_density: DisplayDensity,
    #[cfg(not(any(
        windows,
        target_vendor = "apple",
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd",
        target_os = "android"
    )))]
    _unavailable: (),
}

impl PlatformCatalog {
    #[cfg(target_vendor = "apple")]
    pub(crate) fn recorded_stamp(
        &self,
        path: Option<&std::path::Path>,
        control: &dyn Checkpoint,
    ) -> Result<Option<crate::source::FileStamp>, Error> {
        match path {
            Some(path) => self.localized_aliases.recorded_stamp(path, control),
            None => Ok(None),
        }
    }

    /// Opens Core Text, DirectWrite, Fontconfig, or Android's native font service on the host.
    pub fn open(control: &dyn Checkpoint) -> Result<Self, Error> {
        control.check(Stage::Admission)?;
        #[cfg(any(
            windows,
            target_vendor = "apple",
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd",
            target_os = "android"
        ))]
        {
            #[cfg(any(
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd"
            ))]
            let config = Arc::new(fontconfig::Catalog::new_with_control(Some(control))?);
            #[cfg(target_vendor = "apple")]
            let (apple_collection, apple_stamp) = coretext::open_snapshot(control)?;
            let platform = Self {
                #[cfg(windows)]
                dwrite: Arc::new(dwrite::Catalog::new()?),
                #[cfg(target_os = "android")]
                android: Arc::new(android::Catalog::new()?),
                #[cfg(any(
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "freebsd"
                ))]
                fontconfig: Arc::new(Mutex::new(FontconfigState {
                    catalog: config.clone(),
                    needs_reload: false,
                })),
                #[cfg(any(
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "freebsd"
                ))]
                generation: Arc::new(OnceLock::from(config)),
                #[cfg(target_vendor = "apple")]
                inventory_stamp: Arc::new(Mutex::new(Some(apple_stamp))),
                #[cfg(target_vendor = "apple")]
                localized_aliases: Arc::new(coretext::LocalizedAliasIndex::with_snapshot(
                    apple_collection,
                    apple_stamp,
                )),
                #[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
                family_cache: Arc::default(),
                #[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
                post_script_cache: Arc::default(),
                #[cfg(any(
                    windows,
                    target_vendor = "apple",
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "freebsd",
                    target_os = "android"
                ))]
                hant_region: None,
                #[cfg(any(
                    windows,
                    target_vendor = "apple",
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "freebsd",
                    target_os = "android"
                ))]
                display_density: DisplayDensity::Standard,
            };
            control.check(Stage::Admission)?;
            Ok(platform)
        }
        #[cfg(not(any(
            windows,
            target_vendor = "apple",
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd",
            target_os = "android"
        )))]
        Err(Error::PlatformDiscoveryUnavailable {
            service: std::env::consts::OS,
        })
    }

    #[cfg(all(
        test,
        any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd"
        )
    ))]
    pub(in crate::platform) fn from_fontconfig_for_test(config: Arc<fontconfig::Catalog>) -> Self {
        Self {
            fontconfig: Arc::new(Mutex::new(FontconfigState {
                catalog: config.clone(),
                needs_reload: false,
            })),
            generation: Arc::new(OnceLock::from(config)),
            hant_region: None,
            display_density: DisplayDensity::Standard,
        }
    }

    pub fn service(&self) -> &'static str {
        #[cfg(windows)]
        return "DirectWrite";
        #[cfg(target_vendor = "apple")]
        return "Core Text";
        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd"
        ))]
        return "Fontconfig";
        #[cfg(target_os = "android")]
        return "Android";
        #[cfg(not(any(
            windows,
            target_vendor = "apple",
            all(target_os = "linux", not(target_env = "ohos")),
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
    #[cfg_attr(
        not(any(
            windows,
            target_vendor = "apple",
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd",
            target_os = "android"
        )),
        allow(unused_mut)
    )]
    pub fn with_traditional_chinese_region(mut self, region: Option<&str>) -> Self {
        #[cfg(any(
            windows,
            target_vendor = "apple",
            all(target_os = "linux", not(target_env = "ohos")),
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
            all(target_os = "linux", not(target_env = "ohos")),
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
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd",
            target_os = "android"
        ))]
        {
            self.hant_region.as_deref()
        }
        #[cfg(not(any(
            windows,
            target_vendor = "apple",
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd",
            target_os = "android"
        )))]
        {
            None
        }
    }

    /// Configures the display pixel density used when expanding language-aware CJK generic
    /// families on platforms backed by [`crate::CjkFallbackPreset`] (for example Windows
    /// DirectWrite, where [`DisplayDensity::Standard`] prioritizes ClearType-hinted
    /// `"Microsoft YaHei"` ahead of `"Noto Sans CJK SC"`).
    #[cfg_attr(
        not(any(
            windows,
            target_vendor = "apple",
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd",
            target_os = "android"
        )),
        allow(unused_mut)
    )]
    pub fn with_display_density(mut self, density: DisplayDensity) -> Self {
        #[cfg(any(
            windows,
            target_vendor = "apple",
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd",
            target_os = "android"
        ))]
        {
            self.display_density = density;
        }
        #[cfg(not(any(
            windows,
            target_vendor = "apple",
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd",
            target_os = "android"
        )))]
        let _ = density;
        self
    }

    /// Returns the configured [`DisplayDensity`] for generic-family CJK fallback ordering.
    pub fn display_density(&self) -> DisplayDensity {
        #[cfg(any(
            windows,
            target_vendor = "apple",
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd",
            target_os = "android"
        ))]
        {
            self.display_density
        }
        #[cfg(not(any(
            windows,
            target_vendor = "apple",
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd",
            target_os = "android"
        )))]
        {
            DisplayDensity::Standard
        }
    }

    /// Asks the host for a usable default family without retaining font bytes.
    pub fn default_family(&self, control: &dyn Checkpoint) -> Result<Option<String>, Error> {
        control.check(Stage::Query)?;
        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd"
        ))]
        return self.config(Some(control))?.default_family(control);
        #[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
        {
            for family in [GenericFamily::SansSerif, GenericFamily::Serif] {
                for name in family_names(
                    &FamilyName::Generic(family),
                    None,
                    self.hant_region.as_deref(),
                    self.display_density,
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
            all(target_os = "linux", not(target_env = "ohos")),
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

    /// Enumerates lightweight metadata for both locally installed and OS-downloadable faces
    /// under `family` without triggering auto-activation, on-demand download, or full-file reads.
    pub fn family_faces_with_availability(
        &self,
        family: &str,
        control: &dyn Checkpoint,
    ) -> Result<Vec<AvailablePlatformFace>, Error> {
        let mut preflight = 0;
        self.family_faces_with_availability_limits(
            family,
            &FontLimits::default(),
            &mut preflight,
            control,
        )
    }

    pub(crate) fn family_faces_with_availability_limits(
        &self,
        family: &str,
        limits: &FontLimits,
        preflight_bytes: &mut usize,
        control: &dyn Checkpoint,
    ) -> Result<Vec<AvailablePlatformFace>, Error> {
        control.check(Stage::Query)?;
        if family.is_empty() {
            return Ok(Vec::new());
        }
        #[cfg(target_vendor = "apple")]
        {
            coretext::family_faces_with_availability(
                family,
                Some(&self.localized_aliases),
                limits,
                preflight_bytes,
                control,
            )
        }
        #[cfg(windows)]
        {
            let _ = preflight_bytes;
            self.dwrite
                .family_faces_with_availability(family, limits, control)
        }
        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd",
            target_os = "android"
        ))]
        {
            Ok(self
                .family_faces_with_limits(family, limits, preflight_bytes, control)?
                .into_iter()
                .map(|info| AvailablePlatformFace {
                    info,
                    availability: FaceAvailability::Local,
                })
                .collect())
        }
        #[cfg(not(any(
            windows,
            target_vendor = "apple",
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd",
            target_os = "android"
        )))]
        {
            let _ = (limits, preflight_bytes);
            Err(Error::PlatformDiscoveryUnavailable {
                service: self.service(),
            })
        }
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
        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd"
        ))]
        return self.config(Some(control))?.family_face_infos(
            family,
            _limits,
            _preflight_bytes,
            control,
        );
        #[cfg(target_os = "android")]
        return self
            .android
            .family_face_infos(family, _limits, _preflight_bytes, control);
        #[cfg(not(any(
            windows,
            target_vendor = "apple",
            all(target_os = "linux", not(target_env = "ohos")),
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
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd",
        target_os = "android"
    ))]
    pub(crate) fn for_operation(&self) -> Self {
        Self {
            #[cfg(windows)]
            dwrite: Arc::new(self.dwrite.for_operation()),
            #[cfg(target_os = "android")]
            android: Arc::new(self.android.for_operation()),
            #[cfg(any(
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd"
            ))]
            fontconfig: self.fontconfig.clone(),
            #[cfg(any(
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd"
            ))]
            generation: Arc::default(),
            #[cfg(target_vendor = "apple")]
            inventory_stamp: Arc::new(Mutex::new(self.clone_inventory_stamp())),
            #[cfg(target_vendor = "apple")]
            localized_aliases: Arc::new(self.localized_aliases.for_operation()),
            #[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
            family_cache: Arc::default(),
            #[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
            post_script_cache: Arc::default(),
            hant_region: self.hant_region.clone(),
            display_density: self.display_density,
        }
    }

    #[cfg(target_vendor = "apple")]
    fn clone_inventory_stamp(&self) -> Option<u64> {
        recover_inventory_stamp(&self.inventory_stamp)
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
            all(target_os = "linux", not(target_env = "ohos")),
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
            all(target_os = "linux", not(target_env = "ohos")),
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
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd",
        target_os = "android"
    ))]
    pub(crate) fn refreshed(&self, control: &dyn Checkpoint) -> Result<(Self, bool), Error> {
        control.check(Stage::Admission)?;
        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd"
        ))]
        {
            // Snapshot state and release `self.fontconfig` BEFORE calling into Fontconfig refresh
            // (which invokes host `Checkpoint` callbacks) so re-entrant `PlatformCatalog` calls
            // from inside a checkpoint cannot deadlock. Compare-and-swap on re-lock so a slower
            // concurrent refresh can never regress shared state back to an older generation.
            let (fresh, changed) = loop {
                let (snapshot_catalog, snapshot_needs_reload) = {
                    let current = self.fontconfig.lock().map_err(|_| poisoned())?;
                    (current.catalog.clone(), current.needs_reload)
                };
                let fresh = if snapshot_needs_reload {
                    snapshot_catalog.reload_with_control(Some(control))?
                } else {
                    snapshot_catalog.refreshed(true, Some(control))?
                };
                let mut current = self.fontconfig.lock().map_err(|_| poisoned())?;
                if !Arc::ptr_eq(&current.catalog, &snapshot_catalog)
                    || current.needs_reload != snapshot_needs_reload
                {
                    drop(current);
                    control.check(Stage::Admission)?;
                    continue;
                }
                let changed = snapshot_needs_reload
                    || !Arc::ptr_eq(&snapshot_catalog, &fresh)
                    || self
                        .generation
                        .get()
                        .is_some_and(|pinned| !Arc::ptr_eq(pinned, &fresh));
                if !Arc::ptr_eq(&snapshot_catalog, &fresh) || snapshot_needs_reload {
                    current.catalog = fresh.clone();
                    current.needs_reload = false;
                }
                break (fresh, changed);
            };
            let next = Self {
                fontconfig: self.fontconfig.clone(),
                generation: Arc::new(OnceLock::from(fresh)),
                hant_region: self.hant_region.clone(),
                display_density: self.display_density,
            };
            Ok((next, changed))
        }
        #[cfg(windows)]
        {
            let (fresh, changed) = self.dwrite.refresh(control)?;
            if !changed {
                return Ok((self.clone(), false));
            }
            let next = Self {
                dwrite: Arc::new(fresh),
                family_cache: Arc::default(),
                post_script_cache: Arc::default(),
                hant_region: self.hant_region.clone(),
                display_density: self.display_density,
            };
            Ok((next, true))
        }
        #[cfg(target_vendor = "apple")]
        {
            let (fresh_collection, stamp) = coretext::open_snapshot(control)?;
            let prev = *self.inventory_stamp.lock().map_err(|_| poisoned())?;
            let mut changed = prev != Some(stamp);
            if !changed {
                // Re-check previously empty cached families / PostScript names and negative
                // family misses in case a font was temporarily unregistered and re-registered
                // with identical files (returning `inventory_stamp` to the same digest).
                changed = self.any_cached_negative_reappeared(control, &fresh_collection)?;
            }
            if !changed {
                // Atomically verify that any active post-invalidation generation (and its alias
                // index) matches `stamp` before advancing to `fresh_collection`.
                changed = self
                    .localized_aliases
                    .reconcile_refresh(Arc::clone(&fresh_collection), stamp);
            }
            if !changed {
                self.localized_aliases.clear_missing_families();
                self.clear_empty_candidate_caches()?;
                return Ok((self.for_operation(), false));
            }
            let next = Self {
                inventory_stamp: Arc::new(Mutex::new(Some(stamp))),
                localized_aliases: Arc::new(coretext::LocalizedAliasIndex::with_snapshot(
                    fresh_collection,
                    stamp,
                )),
                family_cache: Arc::default(),
                post_script_cache: Arc::default(),
                hant_region: self.hant_region.clone(),
                display_density: self.display_density,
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
                display_density: self.display_density,
            };
            Ok((next, true))
        }
    }

    #[cfg(any(
        windows,
        target_vendor = "apple",
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd",
        target_os = "android"
    ))]
    pub(crate) fn invalidate_caches_with_control(
        &self,
        control: Option<&dyn Checkpoint>,
    ) -> Result<Self, Error> {
        if let Some(control) = control {
            control.check(Stage::Admission)?;
        }
        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd"
        ))]
        {
            let current = self
                .fontconfig
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .catalog
                .clone();
            let next_state = match current.reload_with_control(control) {
                Ok(fresh) => FontconfigState {
                    catalog: fresh,
                    needs_reload: false,
                },
                Err(error @ Error::Aborted(_)) => return Err(error),
                Err(_) => FontconfigState {
                    catalog: current,
                    needs_reload: true,
                },
            };
            Ok(Self {
                fontconfig: Arc::new(Mutex::new(next_state)),
                generation: Arc::default(),
                hant_region: self.hant_region.clone(),
                display_density: self.display_density,
            })
        }
        #[cfg(windows)]
        {
            Ok(Self {
                dwrite: Arc::new(self.dwrite.without_localized_aliases()),
                family_cache: Arc::default(),
                post_script_cache: Arc::default(),
                hant_region: self.hant_region.clone(),
                display_density: self.display_density,
            })
        }
        #[cfg(target_vendor = "apple")]
        {
            Ok(Self {
                inventory_stamp: self.inventory_stamp.clone(),
                localized_aliases: Arc::default(),
                family_cache: Arc::default(),
                post_script_cache: Arc::default(),
                hant_region: self.hant_region.clone(),
                display_density: self.display_density,
            })
        }
        #[cfg(target_os = "android")]
        {
            Ok(Self {
                android: Arc::new(self.android.invalidate_cached_faces()),
                family_cache: Arc::default(),
                post_script_cache: Arc::default(),
                hant_region: self.hant_region.clone(),
                display_density: self.display_density,
            })
        }
    }

    /// Releases rebuildable in-memory lookup caches in response to memory pressure without
    /// dropping OS font service handles or triggering expensive full reloads (such as
    /// `FcInitLoadConfigAndFonts()`).
    ///
    /// When `aggressive` is `false`, clears query/negative lookup caches while retaining
    /// expensive alias/family indices. When `aggressive` is `true`, also releases rebuildable
    /// alias and family/PostScript indices so peak memory drops immediately.
    pub fn trim_caches(&self, aggressive: bool) {
        #[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
        {
            let evicted_families = {
                let mut cache = self
                    .family_cache
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                #[cfg(target_vendor = "apple")]
                {
                    cache.empty_generation = cache.empty_generation.wrapping_add(1);
                }
                cache.bytes = 0;
                #[cfg(windows)]
                {
                    cache.cmap_bytes = 0;
                }
                std::mem::take(&mut cache.entries)
            };
            let evicted_ps = {
                let mut cache = self
                    .post_script_cache
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                #[cfg(target_vendor = "apple")]
                {
                    cache.empty_generation = cache.empty_generation.wrapping_add(1);
                }
                cache.bytes = 0;
                std::mem::take(&mut cache.entries)
            };
            drop(evicted_families);
            drop(evicted_ps);
        }
        #[cfg(windows)]
        self.dwrite.trim_caches(aggressive);
        #[cfg(target_vendor = "apple")]
        self.localized_aliases.trim_caches(aggressive);
        #[cfg(target_os = "android")]
        self.android.trim_caches(aggressive);
        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd"
        ))]
        {
            let shared = self
                .fontconfig
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .catalog
                .clone();
            shared.trim_caches(aggressive);
            if let Some(pinned) = self.generation.get()
                && !Arc::ptr_eq(pinned, &shared)
            {
                pinned.trim_caches(aggressive);
            }
        }
        #[cfg(not(any(
            windows,
            target_vendor = "apple",
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd",
            target_os = "android"
        )))]
        let _ = aggressive;
    }

    /// Aggressively releases all rebuildable in-memory lookup caches while retaining OS service
    /// handles (equivalent to `self.trim_caches(true)`).
    pub fn clear_caches(&self) {
        self.trim_caches(true);
    }

    /// Invalidates cached lookup results and negative misses for a single `family`
    /// (case-insensitively) without clearing unrelated families or rebuilding the full catalog.
    ///
    /// Useful after an on-demand OS font download (such as Core Text downloadable CJK faces)
    /// completes so the newly available family resolves immediately while unrelated families stay
    /// warm.
    pub fn refresh_family(&self, family: &str, control: &dyn Checkpoint) -> Result<(), Error> {
        control.check(Stage::Admission)?;
        if family.is_empty() {
            return Ok(());
        }
        #[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
        {
            let mut evicted = Vec::new();
            {
                let mut cache = self
                    .family_cache
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let mut removed_any = false;
                let mut removed_bytes = 0usize;
                #[cfg(windows)]
                let mut removed_cmap_bytes = 0usize;
                cache.entries.retain(|query, entry| {
                    #[cfg(target_os = "android")]
                    let matches = unicase::eq(query.name.as_str(), family)
                        || family_names_match_normalized(query.name.as_str(), family);
                    #[cfg(not(target_os = "android"))]
                    let matches = unicase::eq(query.name.as_str(), family);
                    if matches {
                        removed_any = true;
                        removed_bytes = removed_bytes.saturating_add(entry.bytes);
                        #[cfg(windows)]
                        {
                            removed_cmap_bytes =
                                removed_cmap_bytes.saturating_add(entry.cmap_bytes);
                        }
                        evicted.push(entry.clone());
                        false
                    } else {
                        true
                    }
                });
                if removed_any {
                    #[cfg(target_vendor = "apple")]
                    {
                        cache.empty_generation = cache.empty_generation.wrapping_add(1);
                    }
                    cache.bytes = cache.bytes.saturating_sub(removed_bytes);
                    #[cfg(windows)]
                    {
                        cache.cmap_bytes = cache.cmap_bytes.saturating_sub(removed_cmap_bytes);
                    }
                }
            }
            drop(evicted);
        }
        #[cfg(windows)]
        self.dwrite.refresh_family(family, control)?;
        #[cfg(target_os = "android")]
        self.android.refresh_family();
        #[cfg(target_vendor = "apple")]
        {
            self.localized_aliases.remove_missing_family(family);
            let (fresh_collection, stamp) = coretext::open_snapshot(control)?;
            let prev_stamp = recover_inventory_stamp(&self.inventory_stamp);
            let stamp_changed = prev_stamp != Some(stamp);
            let generation_changed = self
                .localized_aliases
                .reconcile_refresh(Arc::clone(&fresh_collection), stamp);
            if stamp_changed || generation_changed {
                {
                    let mut guard = self
                        .inventory_stamp
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    *guard = Some(stamp);
                }
                self.localized_aliases
                    .install_fresh_snapshot(fresh_collection, stamp);
                let _ = self.clear_empty_candidate_caches();
            }
        }
        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd"
        ))]
        {
            let shared = self
                .fontconfig
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .catalog
                .clone();
            shared.refresh_family(family);
            if let Some(pinned) = self.generation.get()
                && !Arc::ptr_eq(pinned, &shared)
            {
                pinned.refresh_family(family);
            }
        }
        Ok(())
    }

    /// Resets native lookup caches and operation generation for explicit invalidation paths
    /// (`invalidate_path`, `refresh_path`) without mutating existing forks.
    #[cfg(any(
        windows,
        target_vendor = "apple",
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd",
        target_os = "android"
    ))]
    pub(crate) fn reset_for_invalidation(&self) -> Self {
        self.reset_for_invalidation_with_control(None)
            .expect("non-cancellable reset_for_invalidation cannot abort")
    }

    #[cfg(any(
        windows,
        target_vendor = "apple",
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd",
        target_os = "android"
    ))]
    pub(crate) fn reset_for_invalidation_with_control(
        &self,
        control: Option<&dyn Checkpoint>,
    ) -> Result<Self, Error> {
        if let Some(control) = control {
            control.check(Stage::Admission)?;
        }
        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd"
        ))]
        let fontconfig = {
            let current = self
                .fontconfig
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .catalog
                .clone();
            let next_state = match current.reload_with_control(control) {
                Ok(fresh) => FontconfigState {
                    catalog: fresh,
                    needs_reload: false,
                },
                Err(error @ Error::Aborted(_)) => return Err(error),
                Err(_) => FontconfigState {
                    catalog: current,
                    needs_reload: true,
                },
            };
            Arc::new(Mutex::new(next_state))
        };
        Ok(Self {
            #[cfg(windows)]
            dwrite: Arc::new(self.dwrite.reset_for_invalidation()),
            #[cfg(target_os = "android")]
            android: Arc::new(self.android.reset_for_invalidation()),
            #[cfg(any(
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd"
            ))]
            fontconfig,
            #[cfg(any(
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd"
            ))]
            generation: Arc::default(),
            #[cfg(target_vendor = "apple")]
            inventory_stamp: Arc::new(Mutex::new(self.clone_inventory_stamp())),
            #[cfg(target_vendor = "apple")]
            localized_aliases: Arc::default(),
            #[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
            family_cache: Arc::default(),
            #[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
            post_script_cache: Arc::default(),
            hant_region: self.hant_region.clone(),
            display_density: self.display_density,
        })
    }

    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd"
    ))]
    fn config(&self, control: Option<&dyn Checkpoint>) -> Result<&fontconfig::Catalog, Error> {
        if let Some(config) = self.generation.get() {
            return Ok(config);
        }
        let fresh = loop {
            if let Some(config) = self.generation.get() {
                return Ok(config);
            }
            let (snapshot_catalog, snapshot_needs_reload) = {
                let current = self.fontconfig.lock().map_err(|_| poisoned())?;
                (current.catalog.clone(), current.needs_reload)
            };
            let fresh = if snapshot_needs_reload {
                snapshot_catalog.reload_with_control(control)?
            } else {
                snapshot_catalog.refreshed(false, control)?
            };
            let mut current = self.fontconfig.lock().map_err(|_| poisoned())?;
            if !Arc::ptr_eq(&current.catalog, &snapshot_catalog)
                || current.needs_reload != snapshot_needs_reload
            {
                drop(current);
                if let Some(control) = control {
                    control.check(Stage::Admission)?;
                }
                continue;
            }
            if !Arc::ptr_eq(&snapshot_catalog, &fresh) || snapshot_needs_reload {
                current.catalog = fresh.clone();
                current.needs_reload = false;
            }
            break fresh;
        };
        Ok(self.generation.get_or_init(|| fresh))
    }

    #[cfg(any(
        windows,
        target_vendor = "apple",
        all(target_os = "linux", not(target_env = "ohos")),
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
        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd"
        ))]
        return self.config(Some(control))?.select_with_limits(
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
            false,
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
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd",
        target_os = "android"
    ))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn locate(
        &self,
        font: &FontQuery,
        explicit: ExplicitFaces<'_>,
        fallback: Option<GlyphFallback<'_>>,
        limits: &FontLimits,
        preflight: &Cell<usize>,
        control: &dyn Checkpoint,
        accept: &mut AcceptFont<'_, crate::LocatedFace>,
    ) -> Result<Option<crate::LocatedFace>, Error> {
        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd"
        ))]
        {
            let config = self.config(Some(control))?;
            config.select_with_limits(
                font,
                explicit,
                fallback,
                self.hant_region.as_deref(),
                limits,
                preflight,
                control,
                &mut |mut selection, implicit| {
                    if let FontCandidate::File { path, expected, .. } = &mut selection.candidate {
                        Arc::make_mut(expected).expected_file_stamp =
                            config.recorded_file_stamp(path);
                    }
                    accept(selection, implicit)
                },
            )
        }
        #[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
        self.select_families(
            true, font, explicit, fallback, limits, preflight, control, accept,
        )
    }

    #[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
    fn lazy_family(
        &self,
        query: &FamilyQuery,
        limits: &FontLimits,
        _preflight: &Cell<usize>,
        control: &dyn Checkpoint,
    ) -> Result<Arc<[FamilyFace]>, Error> {
        #[cfg(windows)]
        let faces = self.dwrite.lazy_family(query, limits, control)?;
        #[cfg(target_os = "android")]
        let faces = self
            .android
            .family_candidates(query, limits, _preflight, true, control)?
            .0;
        #[cfg(target_vendor = "apple")]
        let faces: Vec<_> =
            coretext::locate_family(query, &self.localized_aliases, limits, control)?
                .into_iter()
                .map(|face| FamilyFace {
                    candidate: FontCandidate::Native(face),
                })
                .collect();
        Ok(faces.into())
    }

    #[cfg(any(
        windows,
        target_vendor = "apple",
        target_os = "android",
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd"
    ))]
    pub(crate) fn locate_family_candidates(
        &self,
        family: &str,
        limits: &FontLimits,
        preflight: &Cell<usize>,
        control: &dyn Checkpoint,
    ) -> Result<Vec<FontCandidate>, Error> {
        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd"
        ))]
        {
            let mut bytes = preflight.get();
            let result = self
                .config(Some(control))?
                .locate_family_candidates(family, limits, &mut bytes, control);
            preflight.set(bytes);
            result
        }
        #[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
        {
            let query = FamilyQuery::new(family, &FontQuery::default(), None);
            Ok(self
                .lazy_family(&query, limits, preflight, control)?
                .iter()
                .map(|face| face.candidate.clone())
                .collect())
        }
    }

    #[cfg(any(
        windows,
        target_vendor = "apple",
        target_os = "android",
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd"
    ))]
    pub(crate) fn locate_post_script(
        &self,
        name: &str,
        _limits: &FontLimits,
        _preflight: &Cell<usize>,
        control: &dyn Checkpoint,
        accept: &mut AcceptFallback<'_, crate::LocatedFace>,
    ) -> Result<Option<crate::LocatedFace>, Error> {
        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd"
        ))]
        return self
            .config(Some(control))?
            .select_post_script_name(name, _limits, control, accept);
        #[cfg(target_vendor = "apple")]
        return match coretext::locate_post_script(name, &self.localized_aliases, control)? {
            Some(face) => accept(FontCandidate::Native(face)),
            None => Ok(None),
        };
        #[cfg(any(windows, target_os = "android"))]
        {
            #[cfg(windows)]
            let faces = self.dwrite.post_script_faces(name, control, true)?;
            #[cfg(target_os = "android")]
            let faces = self
                .android
                .post_script_candidates(name, _limits, _preflight, true, control)?
                .0;
            for face in faces {
                if let Some(found) = accept(face.candidate)? {
                    return Ok(Some(found));
                }
            }
            Ok(None)
        }
    }

    #[cfg(any(
        windows,
        target_vendor = "apple",
        target_os = "android",
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd"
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
        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd"
        ))]
        {
            let _ = preflight_bytes;
            return self.config(Some(control))?.select_post_script_name(
                post_script_name,
                limits,
                control,
                accept,
            );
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
        all(target_os = "linux", not(target_env = "ohos")),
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
        self.fallback_with_mode(
            false,
            request,
            base,
            limits,
            preflight_bytes,
            control,
            accept,
        )
    }

    #[cfg(any(
        windows,
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd",
        target_os = "android"
    ))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn fallback_with_mode<T>(
        &self,
        lazy: bool,
        request: GlyphFallback<'_>,
        base: Option<&FaceMetadata>,
        limits: &FontLimits,
        preflight_bytes: &Cell<usize>,
        control: &dyn Checkpoint,
        accept: &mut AcceptFallback<'_, T>,
    ) -> Result<Option<T>, Error> {
        control.check(Stage::Fallback)?;
        #[cfg(windows)]
        {
            let _ = (limits, preflight_bytes);
            self.dwrite.fallback_with_mode(
                lazy,
                request,
                base,
                self.hant_region.as_deref(),
                self.display_density,
                control,
                accept,
            )
        }
        #[cfg(target_os = "android")]
        {
            self.android.fallback(
                lazy,
                request,
                base,
                self.hant_region.as_deref(),
                limits,
                preflight_bytes,
                control,
                accept,
            )
        }
        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd"
        ))]
        {
            let (weight, stretch, style) = request.style(base);
            let family = base.and_then(FaceMetadata::family);
            let mut first_missing = None;
            let config = self.config(Some(control))?;
            let result = config.candidates_with_limits(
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
                |mut candidate, _| {
                    if lazy && let FontCandidate::File { path, expected, .. } = &mut candidate {
                        Arc::make_mut(expected).expected_file_stamp =
                            config.recorded_file_stamp(path);
                    }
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
    all(target_os = "linux", not(target_env = "ohos")),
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
    all(target_os = "linux", not(target_env = "ohos")),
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

    fn candidates(
        self,
        family: &FamilyName,
        query: &FontQuery,
        control: &dyn Checkpoint,
        stage: Stage,
    ) -> Result<Vec<ResolvedFace>, Error> {
        if self.policy.is_some() {
            return Ok(self
                .best(family, query, control, stage)?
                .into_iter()
                .collect());
        }
        let mut matches = Vec::new();
        visit_family(
            self.faces.iter().map(ResolvedFace::metadata),
            family,
            control,
            stage,
            |position, face| {
                matches.push((ranked_style(query, face), position));
            },
        )?;
        matches.sort_by_key(|(rank, _)| *rank);
        Ok(matches
            .into_iter()
            .map(|(_, position)| self.faces[position].clone())
            .collect())
    }
}

#[cfg(any(
    windows,
    target_vendor = "apple",
    all(target_os = "linux", not(target_env = "ohos")),
    target_os = "freebsd",
    target_os = "android"
))]
fn poisoned() -> Error {
    Error::State("native font catalog state is poisoned")
}

#[cfg(any(target_vendor = "apple", test))]
fn recover_inventory_stamp(lock: &Mutex<Option<u64>>) -> Option<u64> {
    match lock.lock() {
        Ok(stamp) => *stamp,
        Err(poisoned) => {
            let mut stamp = poisoned.into_inner();
            *stamp = None;
            lock.clear_poison();
            None
        }
    }
}

#[cfg(any(
    windows,
    target_vendor = "apple",
    all(target_os = "linux", not(target_env = "ohos")),
    target_os = "freebsd",
    target_os = "android"
))]
pub(crate) type AcceptFallback<'a, T = FontMatch> =
    dyn FnMut(FontCandidate) -> Result<Option<T>, Error> + 'a;
#[cfg(any(
    windows,
    target_vendor = "apple",
    all(target_os = "linux", not(target_env = "ohos")),
    target_os = "freebsd",
    target_os = "android"
))]
pub(crate) type AcceptFont<'a, T = FontMatch> =
    dyn FnMut(FontSelection, bool) -> Result<Option<T>, Error> + 'a;

#[cfg(any(
    windows,
    target_vendor = "apple",
    all(target_os = "linux", not(target_env = "ohos")),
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
    all(target_os = "linux", not(target_env = "ohos")),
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
        all(target_os = "linux", not(target_env = "ohos")),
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
    target_vendor = "apple",
    all(target_os = "linux", not(target_env = "ohos")),
    target_os = "freebsd",
    target_os = "android"
))]
pub(crate) const MAX_FVAR_TABLE_BYTES: usize = 1024 * 1024;

// Independent proofs let a filtered read validate exactly the retained tables.
#[cfg(windows)]
#[derive(PartialEq, Eq, Hash)]
pub(crate) struct DwriteLocationIdentity {
    pub(crate) last_write_time: u64,
    pub(crate) metrics: [Option<(usize, crate::ContentDigest)>; 3],
    pub(crate) fvar: Option<crate::ContentDigest>,
}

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
    all(target_os = "linux", not(target_env = "ohos")),
    target_os = "freebsd",
    target_os = "android"
))]
#[derive(Clone)]
pub(crate) struct PlatformFace {
    pub(crate) location_metadata: Option<Arc<FaceMetadata>>,
    #[cfg(windows)]
    pub(crate) location_identity: Option<Arc<DwriteLocationIdentity>>,
    #[cfg(windows)]
    pub(crate) pathless: Option<windows::Win32::Graphics::DirectWrite::IDWriteFontFace>,
    index: u32,
    family: String,
    pub(crate) post_script_name: Option<String>,
    other_families: Vec<String>,
    pub(crate) variations: Vec<Variation>,
    pub(crate) fallback_scale: f32,
    #[cfg(windows)]
    pub(crate) dwrite_identity: Option<DwriteFileIdentity>,
    #[cfg(windows)]
    pub(crate) fvar_digest: Option<[u8; 32]>,
    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd"
    ))]
    pub(crate) named_instance: Option<u16>,
    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd"
    ))]
    pub(crate) post_script_alias_filter: bool,
    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd",
        target_os = "android"
    ))]
    pub(crate) expected_file_stamp: Option<crate::source::FileStamp>,
    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd"
    ))]
    // An empty list requires any exact UVS. Otherwise each listed pair needs a variant glyph.
    pub(crate) required_uvs: Option<Vec<(char, char)>>,
    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd"
    ))]
    pub(crate) unmapped_uvs_marks: Vec<char>,
    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd"
    ))]
    pub(crate) allowed_symbol_pages: Option<[bool; 2]>,
}

#[cfg(any(
    windows,
    all(target_os = "linux", not(target_env = "ohos")),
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
        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd"
        ))]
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
#[derive(Clone)]
struct CachedCandidates {
    faces: Arc<[FamilyFace]>,
    index_metadata_bytes: usize,
    bytes: usize,
    #[cfg(windows)]
    cmap_bytes: usize,
}

#[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
#[derive(Default)]
struct FamilyCache {
    entries: HashMap<FamilyQuery, CachedCandidates>,
    bytes: usize,
    #[cfg(windows)]
    cmap_bytes: usize,
    #[cfg(target_vendor = "apple")]
    empty_generation: u64,
}

#[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
#[derive(Default)]
struct PostScriptCache {
    entries: HashMap<String, CachedCandidates>,
    bytes: usize,
    #[cfg(target_vendor = "apple")]
    empty_generation: u64,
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
    #[cfg(target_vendor = "apple")]
    fn any_cached_negative_reappeared(
        &self,
        control: &dyn Checkpoint,
        live_collection: &coretext::SharedCollection,
    ) -> Result<bool, Error> {
        let empty_families: Vec<String> = {
            let cache = self.family_cache.lock().map_err(|_| poisoned())?;
            cache
                .entries
                .iter()
                .filter(|(q, entry)| !q.system_ui && entry.faces.is_empty())
                .map(|(q, _)| q.name.clone())
                .collect()
        };
        for name in empty_families {
            if coretext::family_is_present(
                &name,
                Some(live_collection),
                Some(&self.localized_aliases),
                control,
            )? {
                return Ok(true);
            }
        }
        let empty_post_scripts: Vec<String> = {
            let cache = self.post_script_cache.lock().map_err(|_| poisoned())?;
            cache
                .entries
                .iter()
                .filter(|(_, entry)| entry.faces.is_empty())
                .map(|(ps, _)| ps.clone())
                .collect()
        };
        for ps in empty_post_scripts {
            if coretext::post_script_is_present(&ps, control)? {
                return Ok(true);
            }
        }
        for name in self.localized_aliases.missing_family_names() {
            if coretext::family_is_present(
                &name,
                Some(live_collection),
                Some(&self.localized_aliases),
                control,
            )? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    #[cfg(target_vendor = "apple")]
    pub(crate) fn family_or_post_script_reappeared<'a>(
        &self,
        families: impl IntoIterator<Item = &'a str>,
        post_scripts: impl IntoIterator<Item = &'a str>,
        control: &dyn Checkpoint,
    ) -> Result<bool, Error> {
        let mut live_collection = None;
        for family in families {
            let collection = live_collection.get_or_insert_with(coretext::SharedCollection::open);
            if coretext::family_is_present(
                family,
                Some(collection),
                Some(&self.localized_aliases),
                control,
            )? {
                return Ok(true);
            }
        }
        for ps in post_scripts {
            if coretext::post_script_is_present(ps, control)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    #[cfg(target_vendor = "apple")]
    fn clear_empty_candidate_caches(&self) -> Result<(), Error> {
        {
            let mut cache = self.family_cache.lock().map_err(|_| poisoned())?;
            cache.empty_generation = cache.empty_generation.wrapping_add(1);
            let mut freed = 0usize;
            cache.entries.retain(|_, entry| {
                if entry.faces.is_empty() {
                    freed = freed.saturating_add(entry.bytes);
                    false
                } else {
                    true
                }
            });
            cache.bytes = cache.bytes.saturating_sub(freed);
        }
        {
            let mut cache = self.post_script_cache.lock().map_err(|_| poisoned())?;
            cache.empty_generation = cache.empty_generation.wrapping_add(1);
            let mut freed = 0usize;
            cache.entries.retain(|_, entry| {
                if entry.faces.is_empty() {
                    freed = freed.saturating_add(entry.bytes);
                    false
                } else {
                    true
                }
            });
            cache.bytes = cache.bytes.saturating_sub(freed);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn select_families<T>(
        &self,
        lazy: bool,
        font: &FontQuery,
        explicit: ExplicitFaces<'_>,
        fallback: Option<GlyphFallback<'_>>,
        limits: &FontLimits,
        preflight_bytes: &Cell<usize>,
        control: &dyn Checkpoint,
        accept: &mut AcceptFont<'_, T>,
    ) -> Result<Option<T>, Error> {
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
            if fallback.is_some() {
                for face in explicit.candidates(family, font, control, stage)? {
                    if let Some(selected) = try_candidate(FontCandidate::Loaded(face))? {
                        return Ok(Some(selected));
                    }
                }
            } else if let Some(face) = explicit.best(family, font, control, stage)?
                && let Some(selected) = try_candidate(FontCandidate::Loaded(face))?
            {
                return Ok(Some(selected));
            }
            let native_family = match family {
                FamilyName::SystemUiAlias(_) => &FamilyName::Generic(GenericFamily::SystemUi),
                family => family,
            };
            #[cfg(target_vendor = "apple")]
            let apple_ui_design = match family {
                FamilyName::SystemUiAlias(alias) => {
                    coretext::SystemUiDesign::from_family_name(alias)
                }
                FamilyName::Named(name) => coretext::SystemUiDesign::from_named_ui_family(name),
                FamilyName::Generic(GenericFamily::SystemUi) => {
                    Some(coretext::SystemUiDesign::Default)
                }
                FamilyName::Generic(_) => None,
            };
            #[cfg(target_vendor = "apple")]
            if let Some(design) = apple_ui_design
                && design != coretext::SystemUiDesign::Default
            {
                let query = FamilyQuery {
                    system_ui: true,
                    ..FamilyQuery::new(design.canonical_name(), font, language)
                };
                let candidates = if lazy {
                    self.lazy_family(&query, limits, preflight_bytes, control)?
                } else {
                    self.family_candidates(query, limits, preflight_bytes, control)?
                };
                for face in &*candidates {
                    control.check(stage)?;
                    if let Some(selected) = try_candidate(face.candidate.clone())? {
                        return Ok(Some(selected));
                    }
                }
            }
            #[cfg(target_vendor = "apple")]
            let native_family = match family {
                FamilyName::Named(name)
                    if coretext::SystemUiDesign::from_named_ui_family(name)
                        == Some(coretext::SystemUiDesign::Default) =>
                {
                    &FamilyName::Generic(GenericFamily::SystemUi)
                }
                _ => native_family,
            };
            for name in family_names(
                native_family,
                language,
                self.hant_region.as_deref(),
                self.display_density,
            ) {
                let query = FamilyQuery::new(name, font, language);
                #[cfg(target_vendor = "apple")]
                let query = FamilyQuery {
                    system_ui: name == "system-ui"
                        && matches!(native_family, FamilyName::Generic(GenericFamily::SystemUi)),
                    ..query
                };
                let candidates = if lazy {
                    self.lazy_family(&query, limits, preflight_bytes, control)?
                } else {
                    self.family_candidates(query, limits, preflight_bytes, control)?
                };
                for face in &*candidates {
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
        limits: &FontLimits,
        _preflight_bytes: &Cell<usize>,
        control: &dyn Checkpoint,
    ) -> Result<Arc<[FamilyFace]>, Error> {
        const MAX_ENTRIES: usize = 512;
        const MAX_BYTES: usize = 512 * 1024;

        control.check(Stage::Query)?;
        let cache = self.post_script_cache.lock().map_err(|_| poisoned())?;
        if let Some(cached) = cache.entries.get(post_script_name) {
            let cached = cached.clone();
            drop(cache);
            crate::budget::check_limit(
                crate::budget::ResourceKind::MetadataBytes,
                cached.index_metadata_bytes,
                limits.max_metadata_bytes,
            )?;
            return Ok(cached.faces);
        }
        #[cfg(target_vendor = "apple")]
        let empty_gen = cache.empty_generation;
        drop(cache);

        #[cfg(windows)]
        let (candidates, index_metadata_bytes): (Arc<[FamilyFace]>, usize) = (
            self.dwrite
                .post_script_candidates(post_script_name, control)?
                .into(),
            0,
        );
        #[cfg(target_os = "android")]
        let (candidates, index_metadata_bytes): (Arc<[FamilyFace]>, usize) = {
            let (faces, meta) = self.android.post_script_candidates(
                post_script_name,
                limits,
                _preflight_bytes,
                false,
                control,
            )?;
            (faces.into(), meta)
        };
        #[cfg(target_vendor = "apple")]
        let (candidates, index_metadata_bytes): (Arc<[FamilyFace]>, usize) = (
            coretext::post_script_candidate(
                post_script_name,
                Some(&self.localized_aliases),
                control,
            )?
            .into_iter()
            .map(|face| FamilyFace {
                candidate: FontCandidate::Native(face),
            })
            .collect(),
            0,
        );
        control.check(Stage::Query)?;
        let bytes = candidates.iter().fold(
            size_of::<String>()
                .saturating_add(size_of::<CachedCandidates>())
                .saturating_add(post_script_name.len()),
            |sum, face| {
                sum.saturating_add(size_of::<FamilyFace>())
                    .saturating_add(candidate_metadata_bytes(&face.candidate))
            },
        );
        let entry = CachedCandidates {
            faces: candidates.clone(),
            index_metadata_bytes,
            bytes,
            #[cfg(windows)]
            cmap_bytes: 0,
        };
        let mut cache = self.post_script_cache.lock().map_err(|_| poisoned())?;
        if let Some(cached) = cache.entries.get(post_script_name) {
            let cached = cached.clone();
            drop(cache);
            crate::budget::check_limit(
                crate::budget::ResourceKind::MetadataBytes,
                cached.index_metadata_bytes,
                limits.max_metadata_bytes,
            )?;
            return Ok(cached.faces);
        }
        #[cfg(target_vendor = "apple")]
        let stale_empty = candidates.is_empty() && cache.empty_generation != empty_gen;
        #[cfg(not(target_vendor = "apple"))]
        let stale_empty = false;
        if !stale_empty
            && cache.entries.len() < MAX_ENTRIES
            && bytes <= MAX_BYTES.saturating_sub(cache.bytes)
        {
            cache.bytes += bytes;
            cache.entries.insert(post_script_name.to_owned(), entry);
        }
        Ok(candidates)
    }

    fn family_candidates(
        &self,
        query: FamilyQuery,
        limits: &FontLimits,
        _preflight_bytes: &Cell<usize>,
        control: &dyn Checkpoint,
    ) -> Result<Arc<[FamilyFace]>, Error> {
        const MAX_ENTRIES: usize = 512;
        const MAX_BYTES: usize = 512 * 1024;
        #[cfg(windows)]
        const MAX_CMAP_BYTES: usize = 512 * 1024;

        control.check(Stage::Query)?;
        let cache = self.family_cache.lock().map_err(|_| poisoned())?;
        if let Some(cached) = cache.entries.get(&query) {
            let cached = cached.clone();
            drop(cache);
            crate::budget::check_limit(
                crate::budget::ResourceKind::MetadataBytes,
                cached.index_metadata_bytes,
                limits.max_metadata_bytes,
            )?;
            return Ok(cached.faces);
        }
        #[cfg(windows)]
        let available = if cache.entries.len() < MAX_ENTRIES {
            MAX_CMAP_BYTES.saturating_sub(cache.cmap_bytes)
        } else {
            0
        };
        #[cfg(target_vendor = "apple")]
        let empty_gen = cache.empty_generation;
        drop(cache);
        #[cfg(windows)]
        let mut remaining = available;
        #[cfg(windows)]
        let (candidates, index_metadata_bytes): (Arc<[FamilyFace]>, usize) = {
            let (faces, meta) =
                self.dwrite
                    .family_candidates(&query, limits, control, &mut remaining)?;
            (faces.into(), meta)
        };
        #[cfg(target_os = "android")]
        let (candidates, index_metadata_bytes): (Arc<[FamilyFace]>, usize) = {
            let (faces, meta) =
                self.android
                    .family_candidates(&query, limits, _preflight_bytes, false, control)?;
            (faces.into(), meta)
        };
        #[cfg(target_vendor = "apple")]
        let (candidates, index_metadata_bytes): (Arc<[FamilyFace]>, usize) = {
            let (faces, meta) = if query.system_ui {
                (
                    coretext::system_ui_with_design(
                        coretext::SystemUiDesign::from_family_name(&query.name)
                            .unwrap_or(coretext::SystemUiDesign::Default),
                        query.weight,
                        query.stretch,
                        query.style,
                        query.language.as_deref(),
                        control,
                    )?
                    .into_iter()
                    .collect(),
                    0,
                )
            } else {
                coretext::named_candidates_with_aliases(
                    &query.name,
                    query.weight,
                    query.stretch,
                    query.style,
                    &query.preferred_axes,
                    Some(&self.localized_aliases),
                    limits,
                    control,
                )?
            };
            (
                faces
                    .into_iter()
                    .map(|face| FamilyFace {
                        candidate: FontCandidate::Native(face),
                    })
                    .collect(),
                meta,
            )
        };
        control.check(Stage::Query)?;
        let bytes = candidates.iter().fold(
            size_of::<FamilyQuery>()
                .saturating_add(size_of::<CachedCandidates>())
                .saturating_add(query.name.len())
                .saturating_add(query.language.as_ref().map_or(0, String::len))
                .saturating_add(std::mem::size_of_val(query.preferred_axes.as_slice())),
            |sum, face| {
                sum.saturating_add(size_of::<FamilyFace>())
                    .saturating_add(candidate_metadata_bytes(&face.candidate))
            },
        );
        #[cfg(windows)]
        let entry_cmap_bytes = available.saturating_sub(remaining);
        let entry = CachedCandidates {
            faces: candidates.clone(),
            index_metadata_bytes,
            bytes,
            #[cfg(windows)]
            cmap_bytes: entry_cmap_bytes,
        };
        let mut cache = self.family_cache.lock().map_err(|_| poisoned())?;
        if let Some(cached) = cache.entries.get(&query) {
            let cached = cached.clone();
            drop(cache);
            crate::budget::check_limit(
                crate::budget::ResourceKind::MetadataBytes,
                cached.index_metadata_bytes,
                limits.max_metadata_bytes,
            )?;
            return Ok(cached.faces);
        }
        #[cfg(target_vendor = "apple")]
        let stale_empty = candidates.is_empty() && cache.empty_generation != empty_gen;
        #[cfg(not(target_vendor = "apple"))]
        let stale_empty = false;
        let fits = !stale_empty
            && cache.entries.len() < MAX_ENTRIES
            && bytes <= MAX_BYTES.saturating_sub(cache.bytes);
        #[cfg(windows)]
        let fits = fits
            && available.saturating_sub(remaining)
                <= MAX_CMAP_BYTES.saturating_sub(cache.cmap_bytes);
        if fits {
            cache.bytes += bytes;
            #[cfg(windows)]
            {
                cache.cmap_bytes += available.saturating_sub(remaining);
            }
            cache.entries.insert(query, entry);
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
        FontCandidate::File { path, expected, .. } => path
            .as_os_str()
            .len()
            .saturating_add(size_of::<PlatformFace>())
            .saturating_add(expected.metadata_bytes()),
    }
}

#[cfg(any(
    target_os = "android",
    all(target_os = "linux", target_env = "ohos"),
    test
))]
pub(crate) fn normalize_family_lookup_key(name: &str) -> Option<unicase::UniCase<String>> {
    let normalized: String = name
        .chars()
        .filter(|ch| !ch.is_ascii_whitespace() && !matches!(ch, '-' | '_'))
        .collect();
    (!normalized.is_empty()).then(|| unicase::UniCase::new(normalized))
}

#[cfg(any(
    target_os = "android",
    all(target_os = "linux", target_env = "ohos"),
    test
))]
pub(crate) fn family_names_match_normalized(left: &str, right: &str) -> bool {
    let mut a = left
        .chars()
        .filter(|ch| !ch.is_ascii_whitespace() && !matches!(ch, '-' | '_'));
    let mut b = right
        .chars()
        .filter(|ch| !ch.is_ascii_whitespace() && !matches!(ch, '-' | '_'));
    let mut matched_any = false;
    loop {
        match (a.next(), b.next()) {
            (Some(ca), Some(cb)) => {
                matched_any = true;
                if ca.is_ascii() && cb.is_ascii() {
                    if !ca.eq_ignore_ascii_case(&cb) {
                        return false;
                    }
                } else {
                    let mut buf_a = [0u8; 4];
                    let mut buf_b = [0u8; 4];
                    if !unicase::eq(ca.encode_utf8(&mut buf_a), cb.encode_utf8(&mut buf_b)) {
                        return false;
                    }
                }
            }
            (None, None) => return matched_any,
            _ => return false,
        }
    }
}

#[cfg(any(target_os = "android", test))]
pub(crate) fn locale_match_rank(
    requested: Option<&str>,
    candidate: Option<&str>,
    hant_region: Option<&str>,
) -> u8 {
    let (Some(wanted), Some(candidate)) = (requested, candidate) else {
        return 7;
    };
    let mut best = 7u8;
    for wanted_tag in wanted
        .split(|ch: char| ch == ',' || ch.is_ascii_whitespace())
        .filter(|part| !part.is_empty())
    {
        for candidate_tag in candidate
            .split(|ch: char| ch == ',' || ch.is_ascii_whitespace())
            .filter(|part| !part.is_empty())
        {
            best = best.min(locale_match_rank_single(
                wanted_tag,
                candidate_tag,
                hant_region,
            ));
            if best == 0 {
                return 0;
            }
        }
    }
    best
}

#[cfg(any(target_os = "android", test))]
fn locale_match_rank_single(wanted: &str, candidate: &str, hant_region: Option<&str>) -> u8 {
    // Normalize BCP 47 / POSIX locale tags (separators `-` / `_`, `.encoding`, `@modifier`, and
    // likely Chinese scripts) before comparing so equivalent tags like `zh-Hant` and `zh_Hant`
    // always produce identical regional rankings.
    let (w_lang, w_script, w_region) = parse_locale_parts(wanted);
    let (c_lang, c_script, c_region) = parse_locale_parts(candidate);
    if !w_lang
        .zip(c_lang)
        .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
    {
        return 7;
    }
    let effective_w_region = if w_region.is_none()
        && w_lang.is_some_and(|l| l.eq_ignore_ascii_case("zh"))
        && w_script.is_some_and(|s| s.eq_ignore_ascii_case("hant"))
    {
        hant_region
    } else {
        w_region
    };
    let script_match = match (w_script, c_script) {
        (Some(a), Some(b)) if a.eq_ignore_ascii_case(b) => Some(true),
        (Some(_), Some(_)) => Some(false),
        _ => None,
    };
    let region_match = match (effective_w_region, c_region) {
        (Some(a), Some(b)) if a.eq_ignore_ascii_case(b) => Some(true),
        (Some(_), Some(_)) => Some(false),
        _ => None,
    };
    let neither_script = w_script.is_none() && c_script.is_none();
    match (script_match, neither_script, region_match) {
        // Exact language + script + region match (or exact match when neither side specifies script).
        (Some(true), _, Some(true)) => 0,
        (Some(true), _, None) if effective_w_region.is_none() && c_region.is_none() => 0,
        (None, true, Some(true)) => 0,
        (None, true, None) if effective_w_region.is_none() && c_region.is_none() => 0,
        // Matching script (or both script-neutral) with region omitted on one side.
        (Some(true), _, None) | (None, true, None) => 1,
        // Matching script (or both script-neutral) with regional fallback (e.g. zh-HK -> zh-Hant-TW).
        (Some(true), _, Some(false)) | (None, true, Some(false)) => 2,
        // One side specified a script while the other omitted it: always rank below confirmed
        // script matches (including same-script regional fallbacks), preferring matching region.
        (None, false, Some(true)) => 3,
        (None, false, None) => 4,
        (None, false, Some(false)) => 5,
        // Explicit script conflict (e.g. zh-Hant vs zh-Hans, sr-Latn vs sr-Cyrl).
        (Some(false), _, _) => 6,
    }
}

#[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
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
    density: DisplayDensity,
) -> Vec<&'a str> {
    let generic = match family {
        FamilyName::Named(name) => return vec![name],
        FamilyName::SystemUiAlias(_) => unreachable!("UI alias is resolved before host lookup"),
        FamilyName::Generic(generic) => *generic,
    };
    use GenericFamily::{Cursive, Fantasy, Monospace, SansSerif, Serif, SystemUi};
    let latin_tail: &[&str] = {
        #[cfg(windows)]
        {
            match generic {
                SystemUi => &["Segoe UI", "Arial"],
                SansSerif => &["Arial", "Segoe UI", "Tahoma"],
                Serif => &["Times New Roman", "Georgia", "Cambria"],
                Monospace => &["Consolas", "Courier New", "Lucida Console"],
                Cursive => &["Segoe Script", "Comic Sans MS", "Segoe UI"],
                Fantasy => &["Impact", "Segoe UI"],
            }
        }
        #[cfg(target_vendor = "apple")]
        {
            match generic {
                SystemUi => &["system-ui", "Helvetica", "Arial"],
                SansSerif => &["Helvetica", "Arial", "Helvetica Neue"],
                Serif => &["Times", "Times New Roman", "Georgia"],
                Monospace => &["Courier", "Menlo", "Courier New"],
                Cursive => &["Apple Chancery", "Helvetica"],
                Fantasy => &["Papyrus", "Helvetica"],
            }
        }
        #[cfg(target_os = "android")]
        {
            match generic {
                SystemUi | SansSerif => &[
                    "sans-serif",
                    "Roboto",
                    "Roboto Flex",
                    "Noto Sans",
                    "Droid Sans",
                ],
                Serif => &["serif", "Noto Serif", "Droid Serif", "Roboto"],
                Monospace => &["monospace", "Droid Sans Mono", "Roboto Mono", "Cutive Mono"],
                Cursive => &["cursive", "Dancing Script", "Roboto"],
                Fantasy => &["fantasy", "Roboto", "Noto Sans"],
            }
        }
    };
    let Some(script) =
        language.and_then(|lang| CjkScript::from_language_with_hant_region(lang, hant_region))
    else {
        return latin_tail.to_vec();
    };
    #[cfg(any(windows, target_vendor = "apple"))]
    if generic == Fantasy {
        return latin_tail.to_vec();
    }
    #[cfg(target_os = "android")]
    if matches!(generic, Monospace | Cursive | Fantasy) {
        return latin_tail.to_vec();
    }

    let cjk_families =
        CjkFallbackPreset::new(TargetPlatform::current(), density).families(script, generic);
    let mut names = Vec::with_capacity(cjk_families.len() + latin_tail.len() + 1);
    #[cfg(target_vendor = "apple")]
    if generic == SystemUi {
        names.push("system-ui");
    }
    names.extend_from_slice(cjk_families);
    for &fallback in latin_tail {
        if !names
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(fallback))
        {
            names.push(fallback);
        }
    }
    names
}

#[cfg(any(windows, target_vendor = "apple", target_os = "android"))]
fn css_width(stretch: Stretch) -> f32 {
    stretch.percentage()
}

#[cfg(any(windows, target_os = "android"))]
pub(crate) fn stretch_from_percentage(width: f32) -> Stretch {
    const TABLE: [(f32, Stretch); 9] = [
        (50.0, Stretch::UltraCondensed),
        (62.5, Stretch::ExtraCondensed),
        (75.0, Stretch::Condensed),
        (87.5, Stretch::SemiCondensed),
        (100.0, Stretch::Normal),
        (112.5, Stretch::SemiExpanded),
        (125.0, Stretch::Expanded),
        (150.0, Stretch::ExtraExpanded),
        (200.0, Stretch::UltraExpanded),
    ];
    TABLE
        .into_iter()
        .min_by(|(a, _), (b, _)| (a - width).abs().total_cmp(&(b - width).abs()))
        .map_or(Stretch::Normal, |(_, stretch)| stretch)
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
    all(target_os = "linux", not(target_env = "ohos")),
    target_os = "freebsd",
    target_os = "android"
))]
fn matches_post_script_name(face: &ResolvedFace, expected: &str) -> bool {
    face.metadata().post_script_name.as_deref() == Some(expected)
        || face
            .parser_face()
            .and_then(|face| face.table(b"name"))
            .is_some_and(|table| crate::names::has_post_script_name(table, expected))
}

#[cfg(any(
    windows,
    target_vendor = "apple",
    all(target_os = "linux", not(target_env = "ohos")),
    target_os = "freebsd",
    target_os = "android"
))]
fn matches_family(face: &ResolvedFace, expected: &str) -> bool {
    crate::sfnt::RawFace::parse(face.bytes(), face.face_index())
        .ok()
        .and_then(|raw| raw.table(b"name"))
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
        CjkScript::from_language_with_hant_region("zh-Hant-u-ca-chinese", Some("HK")),
        Some(CjkScript::TraditionalChineseHk)
    );
    assert_eq!(
        CjkScript::from_language("zh_Hans"),
        Some(CjkScript::SimplifiedChinese)
    );
    assert_eq!(
        CjkScript::from_language("zh_Hant_HK"),
        Some(CjkScript::TraditionalChineseHk)
    );
    assert_eq!(
        CjkScript::from_language_with_hant_region("zh-Hant", Some("hk")),
        Some(CjkScript::TraditionalChineseHk)
    );
    assert_eq!(
        CjkScript::from_language_with_hant_region("zh-Hant", None),
        Some(CjkScript::TraditionalChinese)
    );
    assert_eq!(CjkScript::from_language("ja_JP"), Some(CjkScript::Japanese));
    assert_eq!(CjkScript::from_language("ko_KR"), Some(CjkScript::Korean));

    let zh_serif = family_names(
        &FamilyName::Generic(GenericFamily::Serif),
        Some("zh-Hans"),
        None,
        DisplayDensity::Standard,
    );
    let en_serif = family_names(
        &FamilyName::Generic(GenericFamily::Serif),
        Some("en-US"),
        None,
        DisplayDensity::Standard,
    );
    assert_ne!(zh_serif[0], en_serif[0]);

    let ja_serif = family_names(
        &FamilyName::Generic(GenericFamily::Serif),
        Some("ja"),
        None,
        DisplayDensity::Standard,
    );
    assert_ne!(ja_serif[0], en_serif[0]);

    let hk_sans = family_names(
        &FamilyName::Generic(GenericFamily::SansSerif),
        Some("zh_Hant_HK"),
        None,
        DisplayDensity::Standard,
    );
    let cn_sans = family_names(
        &FamilyName::Generic(GenericFamily::SansSerif),
        Some("zh_CN"),
        None,
        DisplayDensity::Standard,
    );
    assert_ne!(hk_sans[0], cn_sans[0]);

    #[cfg(windows)]
    {
        let cn_sans_high = family_names(
            &FamilyName::Generic(GenericFamily::SansSerif),
            Some("zh_CN"),
            None,
            DisplayDensity::High,
        );
        assert_eq!(cn_sans[0], "Microsoft YaHei");
        assert_eq!(cn_sans_high[0], "Noto Sans CJK SC");
        assert!(cn_sans_high.contains(&"Microsoft YaHei"));
    }

    #[cfg(target_os = "android")]
    {
        for (generic, expected_first) in [
            (GenericFamily::SystemUi, "sans-serif"),
            (GenericFamily::SansSerif, "sans-serif"),
            (GenericFamily::Serif, "serif"),
            (GenericFamily::Monospace, "monospace"),
            (GenericFamily::Cursive, "cursive"),
            (GenericFamily::Fantasy, "fantasy"),
        ] {
            let names = family_names(
                &FamilyName::Generic(generic),
                None,
                None,
                DisplayDensity::Standard,
            );
            assert_eq!(names[0], expected_first, "{generic:?}");
        }
    }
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
            let parsed = crate::sfnt::ParsedFace::parse(&bytes, idx).unwrap_or_else(|err| {
                panic!("Face::parse failed for {path:?}#{idx}: {err}");
            });
            if let Some(ps) = info.post_script_name.as_deref() {
                let raw_name = parsed.table(b"name").unwrap();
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

#[cfg(all(test, target_vendor = "apple"))]
#[test]
fn macos_shared_collection_and_alias_index_survive_for_operation_and_refresh() {
    use crate::NoopCheckpoint;

    let mut platform = PlatformCatalog::open(&NoopCheckpoint).unwrap();
    // Native families (including case-folded and Core Text localized CJK names) must resolve
    // through the retained `SharedCollection` without triggering the full alias scan.
    for family in ["Helvetica", "aRiAl", "PingFang SC"] {
        let faces = platform
            .for_operation()
            .family_faces(family, &NoopCheckpoint)
            .unwrap();
        if family == "Helvetica" {
            assert!(!faces.is_empty());
        }
    }
    assert_eq!(
        platform.localized_aliases.alias_build_count(),
        0,
        "direct Core Text collection matches must not trigger build_localized_alias_map"
    );

    // Consecutive missing family lookups across `for_operation()` must build the localized alias
    // map at most once and preserve it across an idempotent `refresh()`.
    for missing in [
        "FonttideMacMissing-MicrosoftYaHei-1",
        "FonttideMacMissing-SimSun-2",
        "FonttideMacMissing-MicrosoftYaHei-1",
    ] {
        let faces = platform
            .for_operation()
            .family_faces(missing, &NoopCheckpoint)
            .unwrap();
        assert!(faces.is_empty());
    }
    assert_eq!(platform.localized_aliases.alias_build_count(), 1);
    assert!(!platform.refresh(&NoopCheckpoint).unwrap());
    assert!(
        platform
            .for_operation()
            .family_faces("FonttideMacMissing-AfterRefresh-3", &NoopCheckpoint)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        platform.localized_aliases.alias_build_count(),
        1,
        "idempotent refresh must preserve the warm localized alias index"
    );

    // If a post-invalidation query pinned an active generation with a different stamp than the
    // historical baseline (for example a temporarily registered font later unregistered back to
    // the original inventory), `refresh()` must detect the active-generation mismatch.
    let mut drifted = platform.clone();
    drifted
        .localized_aliases
        .replace_generation_stamp_for_test(0);
    assert!(
        drifted.refresh(&NoopCheckpoint).unwrap(),
        "refresh must report changed when the active generation stamp diverges from live Core Text"
    );

    // An idempotent `refresh()` invoked concurrently/re-entrantly while `build_localized_alias_map`
    // is in progress for the exact same stamp must NOT detach or restart the build (no livelock).
    let fresh = PlatformCatalog::open(&NoopCheckpoint).unwrap();
    let refreshed_mid_build = std::cell::Cell::new(false);
    let cp = crate::control::CheckpointFn::new(|stage| {
        if stage == Stage::Query
            && fresh.localized_aliases.alias_build_count() == 1
            && !refreshed_mid_build.replace(true)
        {
            let mut refresh_peer = fresh.clone();
            assert!(
                !refresh_peer.refresh(&NoopCheckpoint).unwrap(),
                "idempotent refresh during same-stamp alias build must report unchanged"
            );
        }
        Ok(())
    });
    assert!(
        fresh
            .for_operation()
            .family_faces("FonttideMacMidBuildRefreshMissing", &cp)
            .unwrap()
            .is_empty()
    );
    assert!(refreshed_mid_build.get());
    assert_eq!(
        fresh.localized_aliases.alias_build_count(),
        1,
        "idempotent refresh must not restart an in-flight alias build for the same stamp"
    );

    // Even a *changed* `refresh()` on a cloned catalog while an older catalog is mid-build must
    // let the pinned older catalog finish its single build cleanly without restarting it.
    let old_cat = PlatformCatalog::open(&NoopCheckpoint).unwrap();
    let changed_mid_build = std::cell::Cell::new(false);
    let cp_changed = crate::control::CheckpointFn::new(|stage| {
        if stage == Stage::Query
            && old_cat.localized_aliases.alias_build_count() == 1
            && !changed_mid_build.replace(true)
        {
            let mut peer = old_cat.clone();
            *peer.inventory_stamp.lock().unwrap() = Some(0);
            assert!(
                peer.refresh(&NoopCheckpoint).unwrap(),
                "peer refresh with diverged stamp must report changed"
            );
        }
        Ok(())
    });
    assert!(
        old_cat
            .for_operation()
            .family_faces("FonttideMacMidBuildChangedRefreshMissing", &cp_changed)
            .unwrap()
            .is_empty()
    );
    assert!(changed_mid_build.get());
    assert_eq!(
        old_cat.localized_aliases.alias_build_count(),
        1,
        "changed refresh on a clone must not livelock or restart an in-flight build on the old generation"
    );

    // A PostScript-only query after explicit invalidation must pin `CoreTextGeneration` so
    // subsequent `refresh()` detects generation drift.
    let invalidated = fresh.reset_for_invalidation();
    assert!(!invalidated.localized_aliases.has_generation());
    let preflight = Cell::new(0);
    let _ = invalidated
        .select_post_script_name(
            "Helvetica",
            &FontLimits::default(),
            &preflight,
            &NoopCheckpoint,
            &mut |_| Ok(None),
        )
        .unwrap();
    assert!(
        invalidated.localized_aliases.has_generation(),
        "PostScript-only query after invalidation must record the active CoreTextGeneration"
    );

    // A pinned `CoreTextGeneration` must reject live PostScript matches absent from its captured
    // snapshot membership (preventing post-snapshot dynamic registrations from polluting the
    // positive PostScript cache across all Apple targets).
    let mut pinned = PlatformCatalog::open(&NoopCheckpoint).unwrap();
    let baseline_ps = pinned
        .post_script_candidates(
            "Helvetica",
            &FontLimits::default(),
            &preflight,
            &NoopCheckpoint,
        )
        .unwrap();
    assert!(
        !baseline_ps.is_empty(),
        "baseline macOS snapshot must include Helvetica"
    );
    let mut simulated_pre_registration = PlatformCatalog::open(&NoopCheckpoint).unwrap();
    simulated_pre_registration
        .localized_aliases
        .remove_member_for_test("Helvetica");
    assert!(
        simulated_pre_registration
            .post_script_candidates(
                "Helvetica",
                &FontLimits::default(),
                &preflight,
                &NoopCheckpoint,
            )
            .unwrap()
            .is_empty(),
        "post-snapshot PostScript match absent from captured generation members must be rejected"
    );
    assert!(
        simulated_pre_registration.refresh(&NoopCheckpoint).unwrap(),
        "refresh must detect that previously missed Helvetica is present in the live snapshot"
    );
    assert!(
        !simulated_pre_registration
            .post_script_candidates(
                "Helvetica",
                &FontLimits::default(),
                &preflight,
                &NoopCheckpoint,
            )
            .unwrap()
            .is_empty(),
        "after refresh, the updated CoreTextGeneration must resolve Helvetica"
    );
    assert!(!pinned.refresh(&NoopCheckpoint).unwrap());
}

#[cfg(all(test, target_vendor = "apple"))]
#[test]
fn macos_refresh_family_recovers_from_active_generation_drift_and_missing_members() {
    use crate::NoopCheckpoint;

    // 1. Active generation stamp drift even while `inventory_stamp` already equals live stamp:
    //    `refresh_family` must reconcile the active generation so a subsequent `refresh()` sees
    //    no remaining drift.
    let mut drifted = PlatformCatalog::open(&NoopCheckpoint).unwrap();
    drifted
        .localized_aliases
        .replace_generation_stamp_for_test(0);
    drifted
        .refresh_family("Helvetica", &NoopCheckpoint)
        .unwrap();
    assert!(
        !drifted.refresh(&NoopCheckpoint).unwrap(),
        "refresh_family must reconcile active generation drift against live Core Text"
    );

    // 2. Member removed from active generation while `inventory_stamp` matches live stamp:
    //    `refresh_family` must install a fresh snapshot and clear empty candidate caches so the
    //    member resolves again immediately.
    let preflight = Cell::new(0);
    let pre_download = PlatformCatalog::open(&NoopCheckpoint).unwrap();
    pre_download
        .localized_aliases
        .remove_member_for_test("Helvetica");
    assert!(
        pre_download
            .post_script_candidates(
                "Helvetica",
                &FontLimits::default(),
                &preflight,
                &NoopCheckpoint,
            )
            .unwrap()
            .is_empty()
    );
    pre_download
        .refresh_family("Helvetica", &NoopCheckpoint)
        .unwrap();
    assert!(
        !pre_download
            .post_script_candidates(
                "Helvetica",
                &FontLimits::default(),
                &preflight,
                &NoopCheckpoint,
            )
            .unwrap()
            .is_empty(),
        "refresh_family must install fresh snapshot when active collection members differ"
    );
}

#[cfg(test)]
#[test]
fn locale_match_rank_prefers_traditional_chinese_regions() {
    // Generic zh-Hant with TW region prefers zh-TW over zh-HK and zh-Hans.
    assert!(
        locale_match_rank(Some("zh-Hant"), Some("zh-Hant-TW"), Some("TW"))
            < locale_match_rank(Some("zh-Hant"), Some("zh-Hant-HK"), Some("TW"))
    );
    assert!(
        locale_match_rank(Some("zh-Hant"), Some("zh-Hant-HK"), Some("TW"))
            < locale_match_rank(Some("zh-Hant"), Some("zh-Hans"), Some("TW"))
    );
    // Generic zh-Hant with HK region prefers zh-HK over zh-TW.
    assert!(
        locale_match_rank(Some("zh-Hant"), Some("zh-HK"), Some("HK"))
            < locale_match_rank(Some("zh-Hant"), Some("zh-TW"), Some("HK"))
    );
    // Explicit zh-HK overrides TW hant_region preference.
    assert!(
        locale_match_rank(Some("zh-HK"), Some("zh-Hant-HK"), Some("TW"))
            < locale_match_rank(Some("zh-HK"), Some("zh-Hant-TW"), Some("TW"))
    );
    // Equivalent tags with `-` vs `_` and POSIX `.UTF-8` suffixes must rank identically.
    assert_eq!(
        locale_match_rank(Some("zh-Hant"), Some("zh-Hant"), Some("HK")),
        locale_match_rank(Some("zh_Hant.UTF-8"), Some("zh-Hant"), Some("HK"))
    );
    assert!(
        locale_match_rank(Some("zh-Hant"), Some("zh-HK"), Some("HK"))
            < locale_match_rank(Some("zh-Hant"), Some("zh-Hant"), Some("HK"))
    );
    assert!(
        locale_match_rank(Some("zh_Hant"), Some("zh-HK"), Some("HK"))
            < locale_match_rank(Some("zh_Hant"), Some("zh-Hant"), Some("HK"))
    );
    // zh-Hant with no region override still prefers zh-Hant over zh-Hans and neutral.
    assert!(
        locale_match_rank(Some("zh-Hant"), Some("zh-Hant"), None)
            < locale_match_rank(Some("zh-Hant"), Some("zh-Hans"), None)
    );
    assert!(
        locale_match_rank(Some("ja"), Some("ja-JP"), None)
            < locale_match_rank(Some("ja"), Some("zh-Hans"), None)
    );
    // Round 14 P2-6: Script-matched candidates (including same-script regional fallbacks) must
    // strictly outrank script-unspecified candidates (e.g. zh-HK -> zh-Hant-TW < zh;
    // sr-Latn-RS -> sr-Latn-RS < sr-Latn < sr-Latn-ME < sr-RS < sr < sr-Cyrl-RS).
    assert!(
        locale_match_rank(Some("zh-HK"), Some("zh-Hant-TW"), None)
            < locale_match_rank(Some("zh-HK"), Some("zh"), None)
    );
    assert!(
        locale_match_rank(Some("sr-Latn-RS"), Some("sr-Latn-RS"), None)
            < locale_match_rank(Some("sr-Latn-RS"), Some("sr-RS"), None)
    );
    assert!(
        locale_match_rank(Some("sr-Latn-RS"), Some("sr-Latn-ME"), None)
            < locale_match_rank(Some("sr-Latn-RS"), Some("sr-RS"), None)
    );
    assert!(
        locale_match_rank(Some("sr-Latn-RS"), Some("sr-RS"), None)
            < locale_match_rank(Some("sr-Latn-RS"), Some("sr-Cyrl-RS"), None)
    );
    // Multi-value Android `lang="zh-Hant,zh-Bopo"` / `"und-Jpan,ja"` lists must be split on
    // commas/whitespace so zh-TW picks Traditional Chinese over zh-Hans.
    assert!(
        locale_match_rank(Some("zh-TW"), Some("zh-Hant,zh-Bopo"), None)
            < locale_match_rank(Some("zh-TW"), Some("zh-Hans"), None)
    );
    assert!(
        locale_match_rank(Some("zh-Hant-TW"), Some("zh-Hant, zh-Bopo"), Some("TW"))
            < locale_match_rank(Some("zh-Hant-TW"), Some("zh-Hans"), Some("TW"))
    );
    assert_eq!(locale_match_rank(Some("ja"), Some("und-Jpan,ja"), None), 0);
    assert!(
        locale_match_rank(Some("zh-HK"), Some("zh-Hans zh-Hant"), None)
            < locale_match_rank(Some("zh-HK"), Some("zh-Hans"), None)
    );
    assert!(family_names_match_normalized("XiaomiSans", "Xiaomi Sans"));
    assert!(family_names_match_normalized("Xiaomi-Sans", "Xiaomi Sans"));
    assert!(family_names_match_normalized("xiaomi_sans", "Xiaomi Sans"));
    assert!(!family_names_match_normalized("---", "   "));
    assert!(normalize_family_lookup_key("---").is_none());
}

#[cfg(all(test, any(windows, target_os = "android")))]
#[test]
fn candidate_cache_accounting_includes_cached_value_and_platform_face_struct() {
    let face = PlatformFace {
        location_metadata: None,
        #[cfg(windows)]
        location_identity: None,
        #[cfg(windows)]
        pathless: None,
        index: 0,
        family: "TestFam".to_owned(),
        post_script_name: Some("TestFam-Regular".to_owned()),
        other_families: vec!["AliasFam".to_owned()],
        variations: Vec::new(),
        #[cfg(windows)]
        dwrite_identity: None,
        #[cfg(windows)]
        fvar_digest: None,
        #[cfg(target_os = "android")]
        expected_file_stamp: None,
        fallback_scale: 1.0,
    };
    let expected_meta = face.metadata_bytes();
    let candidate = face.into_file(PathBuf::from("C:\\Fonts\\test.ttf"));
    let charged = candidate_metadata_bytes(&candidate);
    assert!(
        charged >= size_of::<PlatformFace>() + expected_meta + "C:\\Fonts\\test.ttf".len(),
        "candidate_metadata_bytes ({charged}) must include Arc<PlatformFace> struct overhead"
    );
    assert!(
        size_of::<CachedCandidates>() > 0,
        "CachedCandidates overhead must be non-zero"
    );
}

#[cfg(test)]
#[test]
fn recover_inventory_stamp_clears_poison_and_invalidates_stale_stamp() {
    let lock = Mutex::new(Some(0x1234_5678));
    assert_eq!(recover_inventory_stamp(&lock), Some(0x1234_5678));
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = lock.lock().unwrap();
        panic!("poison inventory stamp");
    }));
    assert!(lock.is_poisoned());
    assert_eq!(recover_inventory_stamp(&lock), None);
    assert!(!lock.is_poisoned());
    assert_eq!(*lock.lock().unwrap(), None);
}
