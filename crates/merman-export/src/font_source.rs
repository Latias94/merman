//! Shared bounded, cooperative acquisition of font files.

use merman_model::OperationLedgerError;
#[cfg(not(target_family = "wasm"))]
use merman_model::{OperationControl, OperationPhase};
use std::fmt;
use std::path::{Path, PathBuf};
#[cfg(not(target_family = "wasm"))]
use std::{fs, io::Read};

#[cfg(feature = "native-fonts")]
pub(super) const MAX_FONT_BYTES: usize = 256 * 1024 * 1024;
pub(super) const MAX_DIRECTORY_ENTRIES: usize = 16_384;
pub(super) const MAX_DIRECTORY_DEPTH: usize = 16;
pub(super) const MAX_SYSTEM_FILES: usize = 4096;
pub(super) const MAX_SYSTEM_SCAN_BYTES: usize = 2 * 1024 * 1024 * 1024;
pub(super) const MAX_SYSTEM_FACES: usize = 16_384;

/// Error returned while discovering, loading, or shaping native font assets.
#[derive(Debug, Clone, thiserror::Error)]
pub enum NativeFontError {
    /// Bounded system font discovery was requested in a build or target where it is unavailable.
    #[error(
        "bounded system font discovery is unavailable; provide font bytes or supported explicit files"
    )]
    #[cfg(feature = "native-fonts")]
    SystemDiscoveryUnavailable,
    /// Platform-managed system font query service could not be initialized.
    #[error(
        "platform system font service {service} is unavailable; select bounded discovery or provide explicit fonts"
    )]
    #[cfg(feature = "native-fonts")]
    PlatformDiscoveryUnavailable {
        /// Platform font service identifier.
        service: &'static str,
    },
    /// Selected explicit or system font sources contained zero loadable font faces.
    #[error("selected font sources contain no usable font faces")]
    #[cfg(feature = "native-fonts")]
    EmptyFontSet,
    /// Reading or decoding an explicit font file or directory failed.
    #[error("font source {path}: {message}")]
    Source {
        /// Font file or directory path.
        path: PathBuf,
        /// Sanitized failure message.
        message: String,
    },
    /// A [`crate::NativeFontLimits`] acquisition, residency, or shaping quota was exceeded.
    #[error("native font limit {resource} exceeded: {actual} > {limit}")]
    Limit {
        /// Quota resource identifier (for example `"font-bytes"` or `"measurements"`).
        resource: &'static str,
        /// Observed consumption.
        actual: usize,
        /// Configured ceiling.
        limit: usize,
    },
    /// The enclosing operation was cancelled or reached a terminal ledger limit.
    #[error(transparent)]
    Operation(#[from] OperationLedgerError),
    /// Native text measurement failed due to an invalid configuration or backend conflict.
    #[error("native font measurement: {0}")]
    #[cfg(feature = "native-fonts")]
    Measurement(String),
    /// None of the loaded font faces cover the glyphs required to shape the label.
    #[error("the selected fonts cannot shape this label")]
    #[cfg(feature = "native-fonts")]
    MissingGlyphCoverage,
}

#[cfg(feature = "native-fonts")]
/// The action a caller can take for a native font failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum NativeFontErrorKind {
    /// Resident or scanned font byte budget exceeded.
    ByteBudget,
    /// Non-byte discovery ceiling (files, faces, directory depth/entries, selections) exceeded.
    DiscoveryLimit,
    /// No usable font faces were loaded.
    EmptyFontSet,
    /// System or platform font discovery is unavailable on this build/target.
    PlatformUnavailable,
    /// Filesystem I/O or font-file parsing error on an explicit source.
    SourceIo,
    /// Text shaping, glyph coverage, or measurement-limit error.
    Measurement,
    /// Operation cancellation or terminal operation-ledger error.
    Operation,
}

#[cfg(feature = "native-fonts")]
impl NativeFontError {
    /// Classifies a failure independently of a backend's resource and service names.
    pub fn kind(&self) -> NativeFontErrorKind {
        match self {
            Self::Limit {
                resource: "font-bytes" | "system-font-bytes",
                ..
            } => NativeFontErrorKind::ByteBudget,
            Self::Limit {
                resource: "measurements" | "label-bytes",
                ..
            }
            | Self::Measurement(_)
            | Self::MissingGlyphCoverage => NativeFontErrorKind::Measurement,
            Self::Limit { .. } => NativeFontErrorKind::DiscoveryLimit,
            Self::EmptyFontSet => NativeFontErrorKind::EmptyFontSet,
            Self::SystemDiscoveryUnavailable | Self::PlatformDiscoveryUnavailable { .. } => {
                NativeFontErrorKind::PlatformUnavailable
            }
            Self::Source { .. } => NativeFontErrorKind::SourceIo,
            Self::Operation(_) => NativeFontErrorKind::Operation,
        }
    }

    /// Stable resource ID, first rejected total, and configured ceiling for a quota failure.
    pub fn resource_limit(&self) -> Option<(&'static str, u64, u64)> {
        let Self::Limit {
            resource,
            actual,
            limit,
        } = self
        else {
            return None;
        };
        let id = match *resource {
            "font-bytes" | "system-font-bytes" => "native_font_bytes",
            "label-bytes" => "native_font_label_bytes",
            "measurements" => "native_font_measurements",
            _ => "native_font_resources",
        };
        Some((id, *actual as u64, *limit as u64))
    }
}

#[cfg(not(target_family = "wasm"))]
pub(super) fn is_font_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            ["ttf", "otf", "ttc", "otc"]
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
}

pub(super) fn source_error(path: &Path, error: impl fmt::Display) -> NativeFontError {
    NativeFontError::Source {
        path: path.to_path_buf(),
        message: error.to_string(),
    }
}

pub(super) fn limit_error(resource: &'static str, actual: usize, limit: usize) -> NativeFontError {
    NativeFontError::Limit {
        resource,
        actual,
        limit,
    }
}

/// Checks a growing source against the remaining allowance, reporting operation-wide totals.
#[derive(Clone, Copy)]
pub(super) struct FontByteBudget {
    resource: &'static str,
    used: usize,
    maximum: usize,
}

impl FontByteBudget {
    pub(super) fn new(resource: &'static str, used: usize, maximum: usize) -> Self {
        Self {
            resource,
            used,
            maximum,
        }
    }

    pub(super) fn remaining(self) -> usize {
        self.maximum.saturating_sub(self.used)
    }

    pub(super) fn check(self, source_bytes: u64) -> Result<(), NativeFontError> {
        if source_bytes > self.remaining() as u64 {
            let actual = self
                .used
                .saturating_add(usize::try_from(source_bytes).unwrap_or(usize::MAX));
            return Err(limit_error(self.resource, actual, self.maximum));
        }
        Ok(())
    }
}

pub(super) fn check_limit(
    resource: &'static str,
    actual: usize,
    limit: usize,
) -> Result<(), NativeFontError> {
    if actual > limit {
        Err(limit_error(resource, actual, limit))
    } else {
        Ok(())
    }
}

#[cfg(not(target_family = "wasm"))]
pub(super) fn open_font_file(path: &Path) -> Result<(fs::File, u64), NativeFontError> {
    let mut options = fs::File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;

        // A source can be replaced after directory discovery or explicit path validation.
        options.custom_flags(unix_nonblock_flag());
    }
    let file = options
        .open(path)
        .map_err(|error| source_error(path, error))?;
    let metadata = file.metadata().map_err(|error| source_error(path, error))?;
    if !metadata.is_file() {
        return Err(source_error(path, "expected a regular font file"));
    }
    Ok((file, metadata.len()))
}

#[cfg(unix)]
const fn unix_nonblock_flag() -> i32 {
    // OpenOptionsExt takes the platform ABI value. This crate has no runtime libc dependency.
    if cfg!(target_os = "linux")
        && cfg!(any(
            target_arch = "mips",
            target_arch = "mips32r6",
            target_arch = "mips64",
            target_arch = "mips64r6"
        ))
    {
        0x80
    } else if cfg!(all(
        target_os = "linux",
        any(target_arch = "sparc", target_arch = "sparc64")
    )) {
        0x4000
    } else if cfg!(any(
        target_os = "linux",
        target_os = "android",
        target_os = "emscripten",
        target_os = "l4re",
        target_os = "nuttx",
        target_os = "qurt"
    )) {
        0x800
    } else if cfg!(any(
        target_os = "illumos",
        target_os = "solaris",
        target_os = "haiku",
        target_os = "nto"
    )) {
        0x80
    } else if cfg!(any(
        target_os = "vxworks",
        target_os = "cygwin",
        target_os = "horizon",
        target_os = "vita",
        target_os = "espidf",
        target_os = "rtems"
    )) {
        0x4000
    } else if cfg!(target_os = "redox") {
        0x40000
    } else if cfg!(target_os = "fuchsia") {
        0x10
    } else if cfg!(target_os = "hurd") {
        8
    } else {
        // Darwin, the BSDs, and AIX.
        4
    }
}

#[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
pub(super) fn read_bounded_into(
    path: &Path,
    budget: FontByteBudget,
    control: &OperationControl,
    phase: OperationPhase,
    bytes: &mut Vec<u8>,
) -> Result<(), NativeFontError> {
    verify_font_file(path, control, phase)?;
    let (mut file, length) = open_font_file(path)?;
    read_bounded_file(path, &mut file, length, budget, control, phase, bytes)
}

#[cfg(not(target_family = "wasm"))]
pub(super) fn read_bounded_file(
    path: &Path,
    file: &mut fs::File,
    length: u64,
    budget: FontByteBudget,
    control: &OperationControl,
    phase: OperationPhase,
    bytes: &mut Vec<u8>,
) -> Result<(), NativeFontError> {
    budget.check(length)?;
    let size = length as usize;
    // Keep at most one file length of spare capacity. Release an unsuitable buffer before
    // reserving so growth never needs to copy the previous font or keep two fonts live.
    if bytes.capacity() < size || bytes.capacity() > size.saturating_mul(2) {
        *bytes = Vec::new();
    } else {
        bytes.clear();
    }
    bytes
        .try_reserve_exact(size)
        .map_err(|error| source_error(path, error))?;
    let mut chunk = [0; 64 * 1024];
    loop {
        control.terminal_checkpoint_at(phase)?;
        let count = file
            .read(&mut chunk)
            .map_err(|error| source_error(path, error))?;
        if count == 0 {
            break;
        }
        budget.check((bytes.len() as u64).saturating_add(count as u64))?;
        bytes
            .try_reserve_exact(count)
            .map_err(|error| source_error(path, error))?;
        bytes.extend_from_slice(&chunk[..count]);
    }
    Ok(())
}

#[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
fn verify_font_file(
    path: &Path,
    control: &OperationControl,
    phase: OperationPhase,
) -> Result<(), NativeFontError> {
    control.terminal_checkpoint_at(phase)?;
    // Recheck ancestors as well as the leaf when delayed materialization opens a source.
    for ancestor in path.ancestors() {
        if ancestor.as_os_str().is_empty() {
            continue;
        }
        if fs::symlink_metadata(ancestor)
            .map_err(|error| source_error(ancestor, error))?
            .is_symlink()
        {
            return Err(source_error(path, "font source or ancestor is a symlink"));
        }
    }
    let metadata = fs::symlink_metadata(path).map_err(|error| source_error(path, error))?;
    if !metadata.is_file() {
        return Err(source_error(path, "expected a regular font file"));
    }
    Ok(())
}

#[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
pub(super) fn system_font_roots() -> Vec<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let mut roots = Vec::new();
        if let Some(root) = std::env::var_os("WINDIR") {
            roots.push(PathBuf::from(root).join("Fonts"));
        }
        if let Some(root) = std::env::var_os("LOCALAPPDATA") {
            roots.push(PathBuf::from(root).join("Microsoft/Windows/Fonts"));
        }
        roots
    }
    #[cfg(target_os = "macos")]
    {
        let mut roots = vec![
            PathBuf::from("/System/Library/Fonts"),
            PathBuf::from("/Library/Fonts"),
        ];
        if let Some(home) = std::env::var_os("HOME") {
            roots.push(PathBuf::from(home).join("Library/Fonts"));
        }
        roots
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        // Custom fontconfig search paths are not interpreted; use explicit font directories.
        let mut roots = vec![
            PathBuf::from("/usr/share/fonts"),
            PathBuf::from("/usr/local/share/fonts"),
        ];
        if let Some(home) = std::env::var_os("HOME") {
            let home = PathBuf::from(home);
            roots.push(home.join(".fonts"));
            let data = std::env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".local/share"));
            roots.push(data.join("fonts"));
        }
        roots
    }
    #[cfg(not(any(unix, target_os = "windows")))]
    {
        Vec::new()
    }
}

#[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
pub(super) fn visit_system_font_files(
    roots: &[PathBuf],
    control: &OperationControl,
    max_entries: usize,
    max_depth: usize,
    mut visit: impl FnMut(&Path) -> Result<(), NativeFontError>,
) -> Result<(), NativeFontError> {
    let mut walk = SystemDirectoryWalk {
        control,
        max_entries,
        max_depth,
        entries: 0,
    };
    for root in roots {
        control.terminal_checkpoint_at(OperationPhase::Admission)?;
        // Platform roots can be aliases. Resolve each once and skip discovered symlinks.
        match fs::canonicalize(root) {
            Ok(path) => walk.directory(&path, 0, &mut visit)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(source_error(root, error)),
        }
    }
    Ok(())
}

#[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
struct SystemDirectoryWalk<'a> {
    control: &'a OperationControl,
    max_entries: usize,
    max_depth: usize,
    entries: usize,
}

#[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
impl SystemDirectoryWalk<'_> {
    fn directory(
        &mut self,
        path: &Path,
        depth: usize,
        visit: &mut impl FnMut(&Path) -> Result<(), NativeFontError>,
    ) -> Result<(), NativeFontError> {
        self.control
            .terminal_checkpoint_at(OperationPhase::Admission)?;
        check_limit("system-directory-depth", depth, self.max_depth)?;
        let metadata = fs::symlink_metadata(path).map_err(|error| source_error(path, error))?;
        if metadata.is_symlink() || !metadata.is_dir() {
            return Err(source_error(path, "expected a directory, not a symlink"));
        }
        let mut entries = Vec::new();
        for entry in fs::read_dir(path).map_err(|error| source_error(path, error))? {
            self.control
                .terminal_checkpoint_at(OperationPhase::Admission)?;
            self.entries = self.entries.saturating_add(1);
            check_limit("system-directory-entries", self.entries, self.max_entries)?;
            entries.push(entry.map_err(|error| source_error(path, error))?);
        }
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            self.control
                .terminal_checkpoint_at(OperationPhase::Admission)?;
            let path = entry.path();
            let kind = entry
                .file_type()
                .map_err(|error| source_error(&path, error))?;
            if kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                self.directory(&path, depth.saturating_add(1), visit)?;
            } else if kind.is_file() && is_font_path(&path) {
                visit(&path)?;
            }
        }
        Ok(())
    }
}

#[cfg(all(test, feature = "system-fonts", not(target_family = "wasm")))]
#[test]
fn system_font_walk_stops_before_visiting_the_next_file_at_deadline() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use std::time::{Duration, Instant};

    let root = tempfile::tempdir().unwrap();
    for name in ["first.ttf", "second.ttf"] {
        fs::write(root.path().join(name), []).unwrap();
    }
    let start = Instant::now();
    let timeout = Duration::from_secs(1);
    let elapsed = Arc::new(AtomicBool::new(false));
    let clock = Arc::clone(&elapsed);
    let control = OperationControl::with_test_clock(Arc::new(move || {
        if clock.load(Ordering::Relaxed) {
            start + timeout
        } else {
            start
        }
    }))
    .with_deadline(timeout);

    let mut visited = Vec::new();
    let error = visit_system_font_files(
        &[root.path().to_owned()],
        &control,
        MAX_DIRECTORY_ENTRIES,
        MAX_DIRECTORY_DEPTH,
        |path| {
            visited.push(path.file_name().unwrap().to_owned());
            elapsed.store(true, Ordering::Relaxed);
            Ok(())
        },
    )
    .unwrap_err();
    assert_eq!(visited, ["first.ttf"]);
    assert!(matches!(error,
        NativeFontError::Operation(OperationLedgerError::Cancelled(cancelled))
            if cancelled.phase == OperationPhase::Admission
            && cancelled.reason == merman_model::CancelReason::DeadlineExceeded));
}

#[cfg(all(test, unix, not(target_family = "wasm")))]
#[test]
fn opening_a_replaced_font_source_rejects_its_fifo_handle_without_blocking() {
    use std::sync::mpsc;
    use std::time::Duration;

    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("swapped.ttf");
    fs::write(&path, []).unwrap();
    assert!(fs::symlink_metadata(&path).unwrap().is_file());
    fs::remove_file(&path).unwrap();
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&path)
            .status()
            .unwrap()
            .success()
    );

    let (sender, receiver) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        sender.send(open_font_file(&path)).unwrap();
    });
    let error = receiver
        .recv_timeout(Duration::from_secs(3))
        .expect("opening a FIFO must not wait for its writer")
        .unwrap_err();
    worker.join().unwrap();
    assert!(matches!(error, NativeFontError::Source { message, .. }
        if message.contains("expected a regular font file")));
}
