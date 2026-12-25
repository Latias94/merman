//! Explicit memory, file, and directory sources.

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
use crate::{
    budget::{FontByteBudget, ResourceKind, check_limit},
    control::{Checkpoint, Stage},
    error::{Error, io_error, source_error},
};
#[cfg(feature = "fs")]
use std::path::PathBuf;
#[cfg(all(feature = "fs", not(target_family = "wasm")))]
use std::{fs, io::Read, path::Path};

#[cfg(all(
    any(feature = "fs", feature = "system-scan", feature = "platform-query"),
    not(target_family = "wasm")
))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct FileStamp {
    pub(crate) len: u64,
    pub(crate) modified: Option<std::time::SystemTime>,
    #[cfg(unix)]
    pub(crate) dev: u64,
    #[cfg(unix)]
    pub(crate) ino: u64,
    #[cfg(unix)]
    pub(crate) ctime: i64,
    #[cfg(unix)]
    pub(crate) ctime_nsec: i64,
    #[cfg(windows)]
    pub(crate) creation_time: u64,
    #[cfg(windows)]
    pub(crate) last_write_time: u64,
}

#[cfg(all(
    any(feature = "fs", feature = "system-scan", feature = "platform-query"),
    not(target_family = "wasm")
))]
impl FileStamp {
    pub(crate) fn from_metadata(meta: &std::fs::Metadata) -> Option<Self> {
        if !meta.is_file() {
            return None;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            Some(Self {
                len: meta.len(),
                modified: meta.modified().ok(),
                dev: meta.dev(),
                ino: meta.ino(),
                ctime: meta.ctime(),
                ctime_nsec: meta.ctime_nsec(),
            })
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt as _;
            Some(Self {
                len: meta.len(),
                modified: meta.modified().ok(),
                creation_time: meta.creation_time(),
                last_write_time: meta.last_write_time(),
            })
        }
        #[cfg(not(any(unix, windows)))]
        {
            Some(Self {
                len: meta.len(),
                modified: meta.modified().ok(),
            })
        }
    }

    pub(crate) fn of(path: &std::path::Path) -> Option<Self> {
        Self::probe(path).stamp()
    }

    pub(crate) fn probe(path: &std::path::Path) -> FileStampProbe {
        match std::fs::metadata(path) {
            Ok(meta) => {
                Self::from_metadata(&meta).map_or(FileStampProbe::Other, FileStampProbe::Present)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => FileStampProbe::Missing,
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                FileStampProbe::PermissionDenied
            }
            Err(_) => FileStampProbe::Other,
        }
    }

    pub(crate) fn of_file(file: &std::fs::File) -> Option<Self> {
        let meta = file.metadata().ok()?;
        Self::from_metadata(&meta)
    }
}

/// Outcome of probing a filesystem path for staleness checks without conflating sandbox
/// `PermissionDenied` errors (e.g. iOS App Extensions reading Core Text system font URLs)
/// with missing or replaced files.
#[cfg(all(
    any(feature = "fs", feature = "system-scan", feature = "platform-query"),
    not(target_family = "wasm")
))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum FileStampProbe {
    Present(FileStamp),
    Missing,
    PermissionDenied,
    Other,
}

#[cfg(all(
    any(feature = "fs", feature = "system-scan", feature = "platform-query"),
    not(target_family = "wasm")
))]
impl FileStampProbe {
    pub(crate) fn stamp(self) -> Option<FileStamp> {
        match self {
            Self::Present(stamp) => Some(stamp),
            Self::Missing | Self::PermissionDenied | Self::Other => None,
        }
    }

    /// Returns `true` when this live probe proves the path changed or disappeared relative to
    /// `recorded`. A `PermissionDenied` probe never indicates change so sandboxed native font
    /// handles remain valid across verification and refresh checks.
    #[cfg(any(feature = "platform-query", test))]
    pub(crate) fn indicates_change_from(self, recorded: Self) -> bool {
        match (recorded, self) {
            (_, Self::PermissionDenied) => false,
            (Self::PermissionDenied, Self::Present(_)) => false,
            (Self::Present(prev), Self::Present(cur)) => prev != cur,
            _ => true,
        }
    }
}

/// A caller-provided OpenType source.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FontSource {
    /// A complete TTF, OTF, TTC, or OTC file in memory.
    Bytes(Vec<u8>),
    /// A regular file. The final path component must be a regular file rather than an alias.
    #[cfg(feature = "fs")]
    File(PathBuf),
    /// A directory root. Root aliases are resolved before traversal and entries are visited in
    /// filename order. Symlinks encountered during traversal are skipped.
    #[cfg(feature = "fs")]
    Directory(PathBuf),
}

impl From<Vec<u8>> for FontSource {
    fn from(bytes: Vec<u8>) -> Self {
        Self::Bytes(bytes)
    }
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
pub(crate) fn is_font_path(path: &Path) -> bool {
    path.extension().is_some_and(|ext| {
        ["ttf", "otf", "ttc", "otc"]
            .iter()
            .any(|candidate| ext.eq_ignore_ascii_case(candidate))
    })
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
pub(crate) fn open_font_file(path: &Path) -> Result<(fs::File, u64), Error> {
    let mut options = fs::File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;

        // A source can be replaced after directory discovery or explicit path validation.
        options.custom_flags(unix_nonblock_flag());
    }
    let file = options.open(path).map_err(|error| io_error(path, error))?;
    let metadata = file.metadata().map_err(|error| io_error(path, error))?;
    if !metadata.is_file() {
        return Err(source_error(path, "expected a regular font file"));
    }
    Ok((file, metadata.len()))
}

#[cfg(all(feature = "fs", unix, not(target_family = "wasm")))]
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

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
pub(crate) fn read_bounded_file(
    path: &Path,
    file: &mut fs::File,
    length: u64,
    budget: FontByteBudget,
    control: &dyn Checkpoint,
    stage: Stage,
    bytes: &mut Vec<u8>,
) -> Result<(), Error> {
    control.check(stage)?;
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
    let mut total = 0usize;
    const CHUNK_BYTES: usize = 64 * 1024;
    loop {
        control.check(stage)?;
        if total < size {
            // Read directly into the pre-reserved buffer in bounded 64 KiB slices so large
            // CJK/TTC files avoid an intermediate stack copy and extra allocation while staying
            // cooperatively cancellable at 64 KiB boundaries.
            let target_chunk = (size - total).min(CHUNK_BYTES);
            bytes.resize(total + target_chunk, 0);
            let count = match file.read(&mut bytes[total..total + target_chunk]) {
                Ok(count) => count,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {
                    bytes.truncate(total);
                    continue;
                }
                Err(error) => {
                    bytes.truncate(total);
                    return Err(io_error(path, error));
                }
            };
            total += count;
            bytes.truncate(total);
            if count == 0 {
                break;
            }
            budget.check(total as u64)?;
        } else {
            // Probe for unexpected file growth past `length` without over-allocating `bytes` on
            // the normal EOF path.
            let mut probe = [0u8; 64 * 1024];
            let count = match file.read(&mut probe) {
                Ok(count) => count,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(io_error(path, error)),
            };
            if count == 0 {
                break;
            }
            let next_total = total.saturating_add(count);
            budget.check(next_total as u64)?;
            bytes
                .try_reserve_exact(count)
                .map_err(|error| source_error(path, error))?;
            bytes.extend_from_slice(&probe[..count]);
            total = next_total;
        }
    }
    Ok(())
}

/// Returns `true` when `metadata` (obtained via [`fs::symlink_metadata`]) refers to a
/// symbolic link or, on Windows, any NTFS reparse point (including unprivileged directory
/// junctions and mount points, where `FileType::is_symlink()` returns `false`).
#[cfg(all(feature = "fs", not(target_family = "wasm")))]
pub fn is_link(metadata: &fs::Metadata) -> bool {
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

/// Returns `true` when `entry` refers to a symbolic link or, on Windows, any NTFS reparse
/// point (including unprivileged directory junctions and mount points).
#[cfg(all(feature = "fs", not(target_family = "wasm")))]
pub fn is_dir_entry_link(entry: &fs::DirEntry) -> std::io::Result<bool> {
    #[cfg(windows)]
    {
        Ok(is_link(&entry.metadata()?))
    }
    #[cfg(not(windows))]
    {
        Ok(entry.file_type()?.is_symlink())
    }
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
pub(crate) fn verify_font_file(
    path: &Path,
    control: &dyn Checkpoint,
    stage: Stage,
) -> Result<(), Error> {
    control.check(stage)?;
    // Recheck ancestors as well as the leaf when delayed materialization opens a source.
    for ancestor in path.ancestors() {
        if ancestor.as_os_str().is_empty() {
            continue;
        }
        let ancestor_meta =
            fs::symlink_metadata(ancestor).map_err(|error| io_error(ancestor, error))?;
        if is_link(&ancestor_meta) {
            return Err(source_error(path, "font source or ancestor is a symlink"));
        }
    }
    let metadata = fs::symlink_metadata(path).map_err(|error| io_error(path, error))?;
    if !metadata.is_file() {
        return Err(source_error(path, "expected a regular font file"));
    }
    Ok(())
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
pub(crate) struct DirectoryWalk<'a> {
    pub(crate) control: &'a dyn Checkpoint,
    pub(crate) stage: Stage,
    pub(crate) max_entries: usize,
    pub(crate) max_depth: usize,
    pub(crate) entries: usize,
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
impl DirectoryWalk<'_> {
    pub(crate) fn visit_canonical_root_with_dirs(
        &mut self,
        canon_root: &Path,
        skip_unreadable: bool,
        mut visit_dir: impl FnMut(&Path, usize, &[PathBuf]) -> Result<(), Error>,
        mut visit: impl FnMut(&Path) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.visit(canon_root, 0, skip_unreadable, &mut visit_dir, &mut visit)
    }

    #[cfg(all(test, unix))]
    pub(crate) fn visit_root_with_dirs(
        &mut self,
        root: &Path,
        skip_missing: bool,
        skip_unreadable: bool,
        mut visit_dir: impl FnMut(&Path, usize, &[PathBuf]) -> Result<(), Error>,
        mut visit: impl FnMut(&Path) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.control.check(self.stage)?;
        match fs::canonicalize(root) {
            Ok(path) => self.visit(&path, 0, skip_unreadable, &mut visit_dir, &mut visit),
            Err(error) if skip_missing && error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error)
                if skip_unreadable && error.kind() == std::io::ErrorKind::PermissionDenied =>
            {
                Ok(())
            }
            Err(error) => Err(io_error(root, error)),
        }
    }

    fn visit(
        &mut self,
        path: &Path,
        depth: usize,
        skip_unreadable_root: bool,
        visit_dir: &mut impl FnMut(&Path, usize, &[PathBuf]) -> Result<(), Error>,
        visit: &mut impl FnMut(&Path) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.control.check(self.stage)?;
        let (depth_kind, entries_kind) = if self.stage == Stage::Discovery {
            (
                ResourceKind::SystemDirectoryDepth,
                ResourceKind::SystemDirectoryEntries,
            )
        } else {
            (ResourceKind::DirectoryDepth, ResourceKind::DirectoryEntries)
        };
        check_limit(depth_kind, depth, self.max_depth)?;
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error)
                if depth == 0
                    && skip_unreadable_root
                    && error.kind() == std::io::ErrorKind::PermissionDenied =>
            {
                return Ok(());
            }
            Err(error) => return Err(io_error(path, error)),
        };
        if is_link(&metadata) || !metadata.is_dir() {
            return Err(source_error(path, "expected a regular directory"));
        }
        let read_dir = match fs::read_dir(path) {
            Ok(read_dir) => read_dir,
            Err(error)
                if depth == 0
                    && skip_unreadable_root
                    && error.kind() == std::io::ErrorKind::PermissionDenied =>
            {
                return Ok(());
            }
            Err(error) => return Err(io_error(path, error)),
        };
        let mut entries = Vec::new();
        for entry in read_dir {
            self.control.check(self.stage)?;
            self.entries = self.entries.saturating_add(1);
            check_limit(entries_kind, self.entries, self.max_entries)?;
            let entry = entry.map_err(|error| io_error(path, error))?;
            entries.push((entry.file_name(), entry));
        }
        entries.sort_unstable_by(|left, right| left.0.cmp(&right.0));
        let mut other_entries = 0usize;
        let mut other_paths = Vec::new();
        let mut subdirs = Vec::new();
        let mut font_files = Vec::new();
        for (_, entry) in entries {
            self.control.check(self.stage)?;
            let child = entry.path();
            if is_dir_entry_link(&entry).map_err(|error| io_error(&child, error))? {
                other_entries = other_entries.saturating_add(1);
                other_paths.push(child);
                continue;
            }
            let kind = entry.file_type().map_err(|error| io_error(&child, error))?;
            if kind.is_dir() {
                subdirs.push(child);
            } else if kind.is_file() && is_font_path(&child) {
                font_files.push(child);
            } else {
                other_entries = other_entries.saturating_add(1);
                other_paths.push(child);
            }
        }
        visit_dir(path, other_entries, &other_paths)?;
        // Preserve sorted entry visitation order (interleaved subdirs and font files by name).
        let mut sub_iter = subdirs.into_iter().peekable();
        let mut file_iter = font_files.into_iter().peekable();
        loop {
            match (sub_iter.peek(), file_iter.peek()) {
                (Some(sub), Some(file)) => {
                    if sub.file_name() <= file.file_name() {
                        let sub = sub_iter.next().unwrap();
                        self.visit(&sub, depth.saturating_add(1), false, visit_dir, visit)?;
                    } else {
                        let file = file_iter.next().unwrap();
                        visit(&file)?;
                    }
                }
                (Some(_), None) => {
                    let sub = sub_iter.next().unwrap();
                    self.visit(&sub, depth.saturating_add(1), false, visit_dir, visit)?;
                }
                (None, Some(_)) => {
                    let file = file_iter.next().unwrap();
                    visit(&file)?;
                }
                (None, None) => break,
            }
        }
        Ok(())
    }
}

#[cfg(all(
    test,
    any(feature = "fs", feature = "system-scan", feature = "platform-query"),
    not(target_family = "wasm")
))]
mod tests {
    use super::{FileStamp, FileStampProbe};
    use crate::test_font::TempDir;

    #[test]
    fn file_stamp_probe_distinguishes_missing_present_and_permission_denied() {
        let dir = TempDir::new();
        let file = dir.path().join("sample.ttf");
        let missing = dir.path().join("missing.ttf");
        std::fs::write(&file, b"abc").unwrap();

        let present = FileStamp::probe(&file);
        assert!(matches!(present, FileStampProbe::Present(_)));
        assert_eq!(FileStamp::probe(&missing), FileStampProbe::Missing);
        assert_eq!(FileStamp::probe(dir.path()), FileStampProbe::Other);

        // Identical stamp or sandbox PermissionDenied never indicates a stale file.
        assert!(!present.indicates_change_from(present));
        assert!(!FileStampProbe::PermissionDenied.indicates_change_from(present));
        assert!(
            !FileStampProbe::PermissionDenied
                .indicates_change_from(FileStampProbe::PermissionDenied)
        );
        assert!(!present.indicates_change_from(FileStampProbe::PermissionDenied));

        // Actual disappearance or non-file replacement does indicate change.
        assert!(FileStampProbe::Missing.indicates_change_from(present));
        assert!(FileStampProbe::Missing.indicates_change_from(FileStampProbe::PermissionDenied));
        assert!(FileStampProbe::Other.indicates_change_from(present));
        assert!(present.indicates_change_from(FileStampProbe::Other));
    }
}
