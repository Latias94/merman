//! Native font discovery on WebAssembly.

use std::path::PathBuf;

use crate::face::{FontStretch, FontStyle, FontWeight, LocalizedFamilyName, VariationAxis};
use crate::preset::DisplayDensity;
use crate::{Checkpoint, Error, Stage};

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
    pub variation_axes: Vec<VariationAxis>,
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

    pub fn variation_axis(&self, tag: [u8; 4]) -> Option<VariationAxis> {
        self.variation_axes
            .iter()
            .copied()
            .find(|axis| axis.tag == tag)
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

/// A handle to the native font service.
#[derive(Clone)]
pub struct PlatformCatalog {
    _unavailable: (),
}

impl PlatformCatalog {
    pub fn open(control: &dyn Checkpoint) -> Result<Self, Error> {
        control.check(Stage::Admission)?;
        Err(Error::PlatformDiscoveryUnavailable {
            service: std::env::consts::OS,
        })
    }

    pub fn service(&self) -> &'static str {
        std::env::consts::OS
    }

    pub fn with_traditional_chinese_region(self, _region: Option<&str>) -> Self {
        self
    }

    pub fn traditional_chinese_region(&self) -> Option<&str> {
        None
    }

    pub fn with_display_density(self, _density: DisplayDensity) -> Self {
        self
    }

    pub fn display_density(&self) -> DisplayDensity {
        DisplayDensity::Standard
    }

    pub fn default_family(&self, control: &dyn Checkpoint) -> Result<Option<String>, Error> {
        control.check(Stage::Query)?;
        Err(Error::PlatformDiscoveryUnavailable {
            service: self.service(),
        })
    }

    pub fn family_faces(
        &self,
        _family: &str,
        control: &dyn Checkpoint,
    ) -> Result<Vec<PlatformFaceInfo>, Error> {
        control.check(Stage::Query)?;
        Err(Error::PlatformDiscoveryUnavailable {
            service: self.service(),
        })
    }

    pub fn family_faces_with_availability(
        &self,
        _family: &str,
        control: &dyn Checkpoint,
    ) -> Result<Vec<AvailablePlatformFace>, Error> {
        control.check(Stage::Query)?;
        Err(Error::PlatformDiscoveryUnavailable {
            service: self.service(),
        })
    }

    pub fn refresh(&mut self, control: &dyn Checkpoint) -> Result<bool, Error> {
        control.check(Stage::Admission)?;
        Err(Error::PlatformDiscoveryUnavailable {
            service: self.service(),
        })
    }

    pub fn trim_caches(&self, _aggressive: bool) {}

    pub fn clear_caches(&self) {
        self.trim_caches(true);
    }

    pub fn refresh_family(&self, _family: &str, control: &dyn Checkpoint) -> Result<(), Error> {
        control.check(Stage::Admission)?;
        Ok(())
    }
}
