//! Opens and preflights regular native font files before bounded snapshot reads.

use crate::{
    budget::{FontByteBudget, FontLimits, ResourceKind},
    control::{Checkpoint, Stage},
    error::{Error, io_error, source_error},
    source::open_font_file,
};
use std::{
    fs,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

#[cfg(any(
    windows,
    all(target_os = "linux", not(target_env = "ohos")),
    target_os = "freebsd",
    target_os = "android"
))]
mod probe;
#[cfg(any(
    windows,
    all(target_os = "linux", not(target_env = "ohos")),
    target_os = "freebsd",
    target_os = "android"
))]
pub(super) use probe::axes;
#[cfg(any(
    all(target_os = "linux", not(target_env = "ohos")),
    target_os = "freebsd"
))]
pub(super) use probe::matches_fontconfig_coverage;
#[cfg(windows)]
pub(super) use probe::validate_dwrite_metrics;

pub(crate) struct OpenPlatformFont<'a> {
    pub(crate) file: fs::File,
    pub(crate) len: u64,
    path: &'a Path,
    control: &'a dyn Checkpoint,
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
            path,
            control,
        })
    }
}

pub(crate) struct Probe<'a, 'file> {
    source: &'a mut OpenPlatformFont<'file>,
    limits: &'a FontLimits,
    scan_bytes: &'a mut usize,
}

pub(crate) struct Directory(Vec<u8>);

impl Directory {
    pub(super) fn entry(&self, tag: &[u8; 4]) -> Option<(u64, usize)> {
        self.0
            .as_chunks::<16>()
            .0
            .iter()
            .find(|entry| &entry[..4] == tag)
            .map(|entry| {
                (
                    u64::from(be_u32(&entry[8..12])),
                    be_u32(&entry[12..16]) as usize,
                )
            })
    }

    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd",
        target_os = "android"
    ))]
    pub(crate) fn color_tables(&self) -> crate::face::ColorTableFlags {
        crate::face::ColorTableFlags::from_raw_directory(&self.0)
    }
}

impl<'a, 'file> Probe<'a, 'file> {
    pub(crate) fn new(
        source: &'a mut OpenPlatformFont<'file>,
        limits: &'a FontLimits,
        scan_bytes: &'a mut usize,
    ) -> Self {
        Self {
            source,
            limits,
            scan_bytes,
        }
    }

    pub(super) fn contains(&self, offset: u64, len: usize) -> bool {
        self.source
            .len
            .checked_sub(offset)
            .is_some_and(|remaining| remaining >= len as u64)
    }

    fn check_range(&self, offset: u64, len: usize) -> Result<(), Error> {
        if !self.contains(offset, len) {
            return Err(source_error(
                self.source.path,
                "font table extends beyond the source",
            ));
        }
        Ok(())
    }

    fn reserve_read(&mut self, offset: u64, len: usize) -> Result<(), Error> {
        self.source.control.check(Stage::Load)?;
        self.check_range(offset, len)?;
        FontByteBudget::new(
            ResourceKind::SystemDiscoveryBytes,
            *self.scan_bytes,
            self.limits.max_system_scan_bytes,
        )
        .check(len as u64)?;
        *self.scan_bytes += len;
        Ok(())
    }

    pub(super) fn read(&mut self, offset: u64, data: &mut [u8]) -> Result<(), Error> {
        self.reserve_read(offset, data.len())?;
        self.seek(offset)?;
        self.read_exact(data)
    }

    pub(super) fn read_vec(&mut self, offset: u64, len: usize) -> Result<Vec<u8>, Error> {
        self.reserve_read(offset, len)?;
        let mut data = Vec::new();
        data.try_reserve_exact(len)
            .map_err(|error| source_error(self.source.path, error))?;
        self.seek(offset)?;
        const CHUNK_BYTES: usize = 64 * 1024;
        for start in (0..len).step_by(CHUNK_BYTES) {
            data.resize(start.saturating_add(CHUNK_BYTES).min(len), 0);
            self.read_exact(&mut data[start..])?;
        }
        Ok(data)
    }

    fn seek(&mut self, offset: u64) -> Result<(), Error> {
        self.source
            .file
            .seek(SeekFrom::Start(offset))
            .map(|_| ())
            .map_err(|error| io_error(self.source.path, error))
    }

    fn read_exact(&mut self, data: &mut [u8]) -> Result<(), Error> {
        self.source.control.check(Stage::Load)?;
        self.source
            .file
            .read_exact(data)
            .map_err(|error| io_error(self.source.path, error))
    }

    pub(super) fn directory_from_header(
        &mut self,
        offset: u64,
        header: &[u8; 12],
    ) -> Result<Option<Directory>, Error> {
        if !crate::sfnt::is_sfnt_version(&header[..4]) {
            return Ok(None);
        }
        let entries = usize::from(be_u16(&header[4..6]));
        self.read_vec(offset + 12, entries * 16)
            .map(Directory)
            .map(Some)
    }
}

fn be_u16(bytes: &[u8]) -> u16 {
    u16::from_be_bytes(bytes.try_into().expect("two-byte SFNT field"))
}

pub(super) fn be_u32(bytes: &[u8]) -> u32 {
    u32::from_be_bytes(bytes.try_into().expect("four-byte SFNT field"))
}
