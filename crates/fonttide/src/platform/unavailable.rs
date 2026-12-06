//! Native font discovery on WebAssembly.

use std::path::PathBuf;

use crate::face::{FontStretch, FontStyle, FontWeight};
use crate::{Checkpoint, Error, Stage};

/// Lightweight metadata for a native face candidate discovered without reading full font bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformFaceInfo {
    pub family: String,
    pub post_script_name: Option<String>,
    pub path: Option<PathBuf>,
    pub face_index: Option<u32>,
    pub weight: FontWeight,
    pub stretch: FontStretch,
    pub style: FontStyle,
    pub variation_axes: Vec<[u8; 4]>,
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
}
