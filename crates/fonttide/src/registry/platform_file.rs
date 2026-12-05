//! Opens and preflights regular native font files before bounded snapshot reads.

use crate::{
    control::{Checkpoint, Stage},
    error::{Error, io_error, source_error},
    source::open_font_file,
};
use std::{fs, path::Path};

#[cfg(any(windows, target_os = "linux", target_os = "freebsd"))]
mod probe;
#[cfg(any(windows, target_os = "linux", target_os = "freebsd"))]
pub(super) use probe::axes;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
pub(super) use probe::matches_fontconfig_coverage;
#[cfg(windows)]
pub(super) use probe::validate_dwrite_metrics;

pub(crate) struct OpenPlatformFont<'a> {
    pub(crate) file: fs::File,
    pub(crate) len: u64,
    #[cfg(any(windows, target_os = "linux", target_os = "freebsd"))]
    path: &'a Path,
    #[cfg(any(windows, target_os = "linux", target_os = "freebsd"))]
    control: &'a dyn Checkpoint,
    #[cfg(target_os = "macos")]
    _path: &'a Path,
}

impl<'a> OpenPlatformFont<'a> {
    pub(crate) fn new(path: &'a Path, control: &'a dyn Checkpoint) -> Result<Self, Error> {
        control.check(Stage::Load)?;
        if !fs::metadata(path)
            .map_err(|error| io_error(path, error))?
            .is_file()
        {
            return Err(source_error(path, "expected a regular font file"));
        }
        let (file, len) = open_font_file(path)?;
        Ok(Self {
            file,
            len,
            #[cfg(any(windows, target_os = "linux", target_os = "freebsd"))]
            path,
            #[cfg(any(windows, target_os = "linux", target_os = "freebsd"))]
            control,
            #[cfg(target_os = "macos")]
            _path: path,
        })
    }
}
