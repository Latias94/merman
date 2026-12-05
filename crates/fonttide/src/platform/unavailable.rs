//! Native font discovery on WebAssembly.

use crate::{Checkpoint, Error, Stage};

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
}
