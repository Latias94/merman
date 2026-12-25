//! Bounded acquisition for codec builds that use `system-fonts` without `native-fonts`.

use super::{NativeFontError, limit_error, source_error};
use merman_model::{OperationControl, OperationPhase};
use std::path::{Path, PathBuf};
use std::{fs, io::Read};

pub(crate) const MAX_DIRECTORY_ENTRIES: usize = 16_384;
pub(crate) const MAX_DIRECTORY_DEPTH: usize = 16;
pub(crate) const MAX_SYSTEM_FILES: usize = 4096;
pub(crate) const MAX_SYSTEM_SCAN_BYTES: usize = 2 * 1024 * 1024 * 1024;
pub(crate) const MAX_SYSTEM_FACES: usize = 16_384;

pub(crate) fn is_font_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            ["ttf", "otf", "ttc", "otc"]
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
}

/// Checks a growing source against the remaining allowance, reporting operation-wide totals.
#[derive(Clone, Copy)]
pub(crate) struct FontByteBudget {
    resource: &'static str,
    used: usize,
    maximum: usize,
}

impl FontByteBudget {
    pub(crate) fn new(resource: &'static str, used: usize, maximum: usize) -> Self {
        Self {
            resource,
            used,
            maximum,
        }
    }

    pub(crate) fn remaining(self) -> usize {
        self.maximum.saturating_sub(self.used)
    }

    pub(crate) fn check(self, source_bytes: u64) -> Result<(), NativeFontError> {
        if source_bytes > self.remaining() as u64 {
            let actual = self
                .used
                .saturating_add(usize::try_from(source_bytes).unwrap_or(usize::MAX));
            return Err(limit_error(self.resource, actual, self.maximum));
        }
        Ok(())
    }
}

pub(crate) fn check_limit(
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

pub(crate) fn open_font_file(path: &Path) -> Result<(fs::File, u64), NativeFontError> {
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

pub(crate) fn read_bounded_into(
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

pub(crate) fn read_bounded_file(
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

fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_type().is_symlink()
            || (metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn is_dir_entry_link(entry: &fs::DirEntry) -> std::io::Result<bool> {
    #[cfg(windows)]
    {
        Ok(is_link(&entry.metadata()?))
    }
    #[cfg(not(windows))]
    {
        Ok(entry.file_type()?.is_symlink())
    }
}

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
        let ancestor_meta =
            fs::symlink_metadata(ancestor).map_err(|error| source_error(ancestor, error))?;
        if is_link(&ancestor_meta) {
            return Err(source_error(path, "font source or ancestor is a symlink"));
        }
    }
    let metadata = fs::symlink_metadata(path).map_err(|error| source_error(path, error))?;
    if !metadata.is_file() {
        return Err(source_error(path, "expected a regular font file"));
    }
    Ok(())
}

pub(crate) fn system_font_roots() -> Vec<PathBuf> {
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

pub(crate) fn visit_system_font_files(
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

struct SystemDirectoryWalk<'a> {
    control: &'a OperationControl,
    max_entries: usize,
    max_depth: usize,
    entries: usize,
}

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
        if is_link(&metadata) || !metadata.is_dir() {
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
            if is_dir_entry_link(&entry).map_err(|error| source_error(&path, error))? {
                continue;
            }
            let kind = entry
                .file_type()
                .map_err(|error| source_error(&path, error))?;
            if kind.is_dir() {
                self.directory(&path, depth.saturating_add(1), visit)?;
            } else if kind.is_file() && is_font_path(&path) {
                visit(&path)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn system_font_walk_stops_before_visiting_the_next_file_at_deadline() {
    use merman_model::OperationLedgerError;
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
