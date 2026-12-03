//! Verified filesystem identities and race-checked directory creation.

#[cfg(all(
    feature = "journal",
    any(
        windows,
        all(
            unix,
            not(any(target_os = "espidf", target_os = "horizon", target_os = "redox"))
        )
    )
))]
use std::ffi::OsStr;
#[cfg(feature = "journal")]
use std::ffi::OsString;
use std::fs::File;
use std::io;
#[cfg(all(
    feature = "journal",
    any(
        windows,
        all(
            unix,
            not(any(target_os = "espidf", target_os = "horizon", target_os = "redox"))
        )
    )
))]
use std::path::Component;
use std::path::Path;
#[cfg(feature = "journal")]
use std::path::PathBuf;
#[cfg(feature = "journal")]
use std::sync::Arc;

/// Opens a readable handle without waiting for a FIFO writer on Unix. Inspect the opened
/// handle's type before reading from paths that are required to name regular files.
pub fn open_file_nonblocking(path: &Path) -> io::Result<File> {
    #[cfg(unix)]
    {
        use rustix::fs::{Mode, OFlags, open};

        let fd = open(
            path,
            OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|source| io::Error::from_raw_os_error(source.raw_os_error()))?;
        Ok(File::from(fd))
    }
    #[cfg(not(unix))]
    {
        File::open(path)
    }
}

#[derive(Debug)]
pub struct DirectoryIdentity {
    handle: same_file::Handle,
    #[cfg(feature = "journal")]
    filesystem: FileSystemIdentity,
    #[cfg_attr(all(windows, feature = "journal"), allow(dead_code))]
    #[cfg(all(feature = "journal", any(unix, windows)))]
    // Keep the directory handle alive on Windows so the identity cannot be replaced mid-check.
    directory_handle: File,
}

#[cfg(feature = "journal")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FileSystemIdentity(u64);

#[cfg(all(test, feature = "journal", windows))]
impl FileSystemIdentity {
    pub(crate) const fn distinct_for_test(self) -> Self {
        Self(self.0.wrapping_add(1))
    }
}

#[cfg(feature = "journal")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FileIdentity {
    volume: u64,
    index: [u64; 2],
}

#[cfg(feature = "journal")]
impl FileIdentity {
    pub(crate) const MAX_ENCODED: Self = Self {
        volume: u64::MAX,
        index: [u64::MAX, if cfg!(windows) { u64::MAX } else { 0 }],
    };

    #[cfg(unix)]
    pub(crate) fn from_metadata(metadata: &std::fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;

        Self {
            volume: metadata.dev(),
            index: [metadata.ino(), 0],
        }
    }

    #[cfg(unix)]
    pub(crate) fn from_file(file: &File) -> io::Result<Self> {
        file.metadata()
            .map(|metadata| Self::from_metadata(&metadata))
    }

    #[cfg(windows)]
    pub(crate) fn from_file(file: &File) -> io::Result<Self> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::{
            ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED,
        };
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx,
        };

        let mut information = FILE_ID_INFO::default();
        let succeeded = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle().cast(),
                FileIdInfo,
                (&raw mut information).cast(),
                size_of::<FILE_ID_INFO>() as u32,
            )
        };
        if succeeded != 0 {
            let [low, high] = information.FileId.Identifier.as_chunks::<8>().0 else {
                unreachable!("a 128-bit file ID contains two 64-bit words");
            };
            return Ok(Self {
                volume: information.VolumeSerialNumber,
                index: [u64::from_le_bytes(*low), u64::from_le_bytes(*high)],
            });
        }
        let error = io::Error::last_os_error();
        if !error.raw_os_error().is_some_and(|code| {
            matches!(
                code as u32,
                ERROR_INVALID_FUNCTION | ERROR_INVALID_PARAMETER | ERROR_NOT_SUPPORTED
            )
        }) {
            return Err(error);
        }

        let information = windows_file_information(file)?;
        Ok(Self {
            volume: u64::from(information.dwVolumeSerialNumber),
            index: [
                (u64::from(information.nFileIndexHigh) << 32)
                    | u64::from(information.nFileIndexLow),
                0,
            ],
        })
    }

    #[cfg(not(any(unix, windows)))]
    pub(crate) fn from_file(_file: &std::fs::File) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

impl DirectoryIdentity {
    pub fn open(path: &Path) -> io::Result<Self> {
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;

            const FILE_SHARE_READ: u32 = 0x0000_0001;
            const FILE_SHARE_WRITE: u32 = 0x0000_0002;
            const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;

            let guard = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
                .open(path)?;
            #[cfg(feature = "journal")]
            let filesystem = windows_filesystem_identity(&guard)?;
            let handle = same_file::Handle::from_file(guard.try_clone()?)?;
            Ok(Self {
                handle,
                #[cfg(feature = "journal")]
                filesystem,
                #[cfg(feature = "journal")]
                directory_handle: guard,
            })
        }

        #[cfg(unix)]
        {
            use rustix::fs::{Mode, OFlags, open};

            let fd = open(
                path,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|source| io::Error::from_raw_os_error(source.raw_os_error()))?;
            Self::from_unix_file(File::from(fd))
        }

        #[cfg(not(any(unix, windows)))]
        {
            Ok(Self {
                handle: same_file::Handle::from_path(path)?,
                #[cfg(feature = "journal")]
                filesystem: FileSystemIdentity(0),
            })
        }
    }

    #[cfg(unix)]
    pub fn from_unix_file(directory_handle: File) -> io::Result<Self> {
        #[cfg(feature = "journal")]
        use std::os::unix::fs::MetadataExt;

        #[cfg(feature = "journal")]
        let metadata = directory_handle.metadata()?;
        let handle = same_file::Handle::from_file(directory_handle.try_clone()?)?;
        Ok(Self {
            handle,
            #[cfg(feature = "journal")]
            filesystem: FileSystemIdentity(metadata.dev()),
            #[cfg(feature = "journal")]
            directory_handle,
        })
    }

    pub fn handle(&self) -> &same_file::Handle {
        &self.handle
    }

    pub fn same_file(&self, other: &Self) -> bool {
        self.handle == other.handle
    }

    #[cfg(feature = "journal")]
    pub fn same_filesystem(&self, other: &Self) -> bool {
        self.filesystem == other.filesystem
    }

    #[cfg(all(feature = "journal", unix))]
    pub fn directory_handle(&self) -> &File {
        &self.directory_handle
    }

    #[cfg(feature = "journal")]
    fn open_canonical_nofollow(path: &Path) -> io::Result<Self> {
        #[cfg(unix)]
        {
            use rustix::fs::{Mode, OFlags, open};

            let fd = open(
                path,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|source| io::Error::from_raw_os_error(source.raw_os_error()))?;
            Self::from_unix_file(File::from(fd))
        }
        #[cfg(not(unix))]
        {
            Self::open(path)
        }
    }
}

#[cfg(all(windows, feature = "journal"))]
pub(crate) fn windows_path_filesystem_identity(path: &Path) -> io::Result<FileSystemIdentity> {
    use std::os::windows::fs::OpenOptionsExt;

    const FILE_SHARE_READ: u32 = 0x0000_0001;
    const FILE_SHARE_WRITE: u32 = 0x0000_0002;
    const FILE_SHARE_DELETE: u32 = 0x0000_0004;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;

    let file = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    windows_filesystem_identity(&file)
}

#[cfg(all(windows, feature = "journal"))]
fn windows_filesystem_identity(file: &File) -> io::Result<FileSystemIdentity> {
    Ok(FileSystemIdentity(u64::from(
        windows_file_information(file)?.dwVolumeSerialNumber,
    )))
}

#[cfg(all(windows, feature = "journal"))]
fn windows_file_information(
    file: &File,
) -> io::Result<windows_sys::Win32::Storage::FileSystem::BY_HANDLE_FILE_INFORMATION> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };

    let mut information = BY_HANDLE_FILE_INFORMATION::default();
    // The handle remains owned by `file`; Windows writes only the fixed-size output structure.
    let succeeded =
        unsafe { GetFileInformationByHandle(file.as_raw_handle().cast(), &mut information) };
    if succeeded == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(information)
}

#[cfg(feature = "journal")]
#[derive(Debug, thiserror::Error)]
pub enum RootVerificationError {
    #[error("failed to verify transaction root {path:?}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("transaction root directory identity changed after local preflight: {path:?}")]
    IdentityChanged { path: PathBuf },
    #[error("transaction path {path:?} is on a different filesystem than root {root:?}")]
    DifferentFilesystem { path: PathBuf, root: PathBuf },
}

#[cfg(feature = "journal")]
#[derive(Debug, Clone)]
pub struct ApprovedTransactionRoot {
    path: PathBuf,
    identity: Arc<DirectoryIdentity>,
}

#[cfg(feature = "journal")]
impl ApprovedTransactionRoot {
    pub fn new(path: PathBuf, identity: Arc<DirectoryIdentity>) -> Self {
        Self { path, identity }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn identity(&self) -> &Arc<DirectoryIdentity> {
        &self.identity
    }

    pub fn verify(&self) -> Result<(), RootVerificationError> {
        let canonical =
            std::fs::canonicalize(&self.path).map_err(|source| RootVerificationError::Io {
                path: self.path.clone(),
                source,
            })?;
        if canonical != self.path {
            return Err(RootVerificationError::IdentityChanged {
                path: self.path.clone(),
            });
        }
        let current = DirectoryIdentity::open_canonical_nofollow(&self.path).map_err(|source| {
            RootVerificationError::Io {
                path: self.path.clone(),
                source,
            }
        })?;
        if !current.same_file(&self.identity) {
            return Err(RootVerificationError::IdentityChanged {
                path: self.path.clone(),
            });
        }
        Ok(())
    }

    pub fn verify_same_filesystem(&self, path: &Path) -> Result<(), RootVerificationError> {
        let current = DirectoryIdentity::open_canonical_nofollow(path).map_err(|source| {
            RootVerificationError::Io {
                path: path.to_path_buf(),
                source,
            }
        })?;
        if !current.same_filesystem(&self.identity) {
            return Err(RootVerificationError::DifferentFilesystem {
                path: path.to_path_buf(),
                root: self.path.clone(),
            });
        }
        Ok(())
    }

    pub fn open_for_test(path: &Path) -> io::Result<Self> {
        let path = std::fs::canonicalize(path)?;
        let identity = Arc::new(DirectoryIdentity::open(&path)?);
        Ok(Self { path, identity })
    }
}

#[cfg(feature = "journal")]
#[derive(Debug, thiserror::Error)]
pub enum ProjectedDirectoryError {
    #[error("failed to create directory {path:?}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("output directory identity changed while creating {path:?}")]
    IdentityChanged { path: PathBuf },
    #[error("creating missing output directory {path:?} is not supported on this target")]
    UnsupportedTarget { path: PathBuf },
    #[error("projected output directory {path:?} requires at least one relative component")]
    EmptyComponents { path: PathBuf },
}

#[cfg(all(
    feature = "journal",
    any(
        windows,
        all(
            unix,
            not(any(target_os = "espidf", target_os = "horizon", target_os = "redox"))
        )
    )
))]
fn validate_projected_components(
    expected: &Path,
    components: &[OsString],
) -> Result<(), ProjectedDirectoryError> {
    if components.is_empty() {
        return Err(ProjectedDirectoryError::EmptyComponents {
            path: expected.to_path_buf(),
        });
    }
    for component in components {
        validate_projected_component(expected, component)?;
    }
    Ok(())
}

#[cfg(all(
    feature = "journal",
    any(
        windows,
        all(
            unix,
            not(any(target_os = "espidf", target_os = "horizon", target_os = "redox"))
        )
    )
))]
fn validate_projected_component(
    expected: &Path,
    component: &OsStr,
) -> Result<(), ProjectedDirectoryError> {
    let invalid = |reason: String| ProjectedDirectoryError::Io {
        path: expected.to_path_buf(),
        source: io::Error::new(io::ErrorKind::InvalidInput, reason),
    };

    if component.is_empty() {
        return Err(invalid(
            "projected directory component must not be empty".to_owned(),
        ));
    }
    let mut parsed = Path::new(component).components();
    if !matches!(parsed.next(), Some(Component::Normal(name)) if name == component)
        || parsed.next().is_some()
    {
        return Err(invalid(format!(
            "projected directory component must be a single relative normal component: {component:?}"
        )));
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;

        let bytes = component.as_bytes();
        if bytes.contains(&0) || bytes.contains(&b'/') {
            return Err(invalid(format!(
                "projected directory component contains a NUL byte or path separator: {component:?}"
            )));
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;

        let units = component.encode_wide().collect::<Vec<_>>();
        if units.contains(&0)
            || units.iter().any(|unit| {
                *unit < 0x20
                    || matches!(
                        *unit,
                        value
                            if value == b'/' as u16
                                || value == b'\\' as u16
                                || value == b':' as u16
                                || value == b'<' as u16
                                || value == b'>' as u16
                                || value == b'"' as u16
                                || value == b'|' as u16
                                || value == b'?' as u16
                                || value == b'*' as u16
                    )
            })
            || units
                .last()
                .is_some_and(|unit| *unit == b'.' as u16 || *unit == b' ' as u16)
        {
            return Err(invalid(format!(
                "projected directory component contains an unsafe Windows name: {component:?}"
            )));
        }
        let component_text = component.to_string_lossy();
        if crate::is_windows_reserved_device_name(&component_text) {
            return Err(invalid(format!(
                "projected directory component uses a reserved Windows device name: {component:?}"
            )));
        }
    }
    Ok(())
}

#[cfg(all(
    feature = "journal",
    unix,
    not(any(target_os = "espidf", target_os = "horizon", target_os = "redox"))
))]
pub fn create_projected_directory(
    anchor_path: &Path,
    anchor_identity: &DirectoryIdentity,
    expected: &Path,
    components: &[OsString],
) -> Result<Arc<DirectoryIdentity>, ProjectedDirectoryError> {
    use rustix::fs::{Mode, OFlags, mkdirat, openat};

    validate_projected_components(expected, components)?;
    let mut current_path = anchor_path.to_path_buf();
    let mut current = anchor_identity
        .directory_handle()
        .try_clone()
        .map_err(|source| ProjectedDirectoryError::Io {
            path: anchor_path.to_path_buf(),
            source,
        })?;

    for component in components {
        current_path.push(component);
        match mkdirat(&current, component, Mode::from_bits_truncate(0o777)) {
            Ok(()) | Err(rustix::io::Errno::EXIST) => {}
            Err(source) => {
                return Err(ProjectedDirectoryError::Io {
                    path: current_path,
                    source: io::Error::from(source),
                });
            }
        }

        let child = openat(
            &current,
            component,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|source| ProjectedDirectoryError::Io {
            path: current_path.clone(),
            source: io::Error::from(source),
        })?;
        current = File::from(child);
    }

    DirectoryIdentity::from_unix_file(current)
        .map(Arc::new)
        .map_err(|source| ProjectedDirectoryError::Io {
            path: expected.to_path_buf(),
            source,
        })
}

#[cfg(all(feature = "journal", windows))]
pub fn create_projected_directory(
    anchor_path: &Path,
    anchor_identity: &DirectoryIdentity,
    expected: &Path,
    components: &[OsString],
) -> Result<Arc<DirectoryIdentity>, ProjectedDirectoryError> {
    validate_projected_components(expected, components)?;

    // Verify and pin the preflight anchor before creating any child directory so a swapped
    // anchor path cannot redirect `create_dir` into a different directory.
    let anchor_metadata =
        std::fs::symlink_metadata(anchor_path).map_err(|source| ProjectedDirectoryError::Io {
            path: anchor_path.to_path_buf(),
            source,
        })?;
    if anchor_metadata.file_type().is_symlink() || !anchor_metadata.is_dir() {
        return Err(ProjectedDirectoryError::IdentityChanged {
            path: anchor_path.to_path_buf(),
        });
    }
    let current_anchor = Arc::new(DirectoryIdentity::open(anchor_path).map_err(|source| {
        ProjectedDirectoryError::Io {
            path: anchor_path.to_path_buf(),
            source,
        }
    })?);
    let canonical_anchor =
        std::fs::canonicalize(anchor_path).map_err(|source| ProjectedDirectoryError::Io {
            path: anchor_path.to_path_buf(),
            source,
        })?;
    if canonical_anchor != anchor_path || !current_anchor.same_file(anchor_identity) {
        return Err(ProjectedDirectoryError::IdentityChanged {
            path: anchor_path.to_path_buf(),
        });
    }

    let mut current_path = anchor_path.to_path_buf();
    let mut ancestors = Vec::with_capacity(components.len() + 1);
    ancestors.push(current_anchor);

    for component in components {
        current_path.push(component);
        match std::fs::create_dir(&current_path) {
            Ok(()) => {}
            Err(source) if source.kind() == io::ErrorKind::AlreadyExists => {}
            Err(source) => {
                return Err(ProjectedDirectoryError::Io {
                    path: current_path,
                    source,
                });
            }
        }

        let metadata = std::fs::symlink_metadata(&current_path).map_err(|source| {
            ProjectedDirectoryError::Io {
                path: current_path.clone(),
                source,
            }
        })?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(ProjectedDirectoryError::Io {
                path: current_path,
                source: io::Error::other(
                    "output directory component became a link or non-directory",
                ),
            });
        }

        let identity = Arc::new(DirectoryIdentity::open(&current_path).map_err(|source| {
            ProjectedDirectoryError::Io {
                path: current_path.clone(),
                source,
            }
        })?);
        let canonical =
            std::fs::canonicalize(&current_path).map_err(|source| ProjectedDirectoryError::Io {
                path: current_path.clone(),
                source,
            })?;
        let current_identity = DirectoryIdentity::open(&current_path).map_err(|source| {
            ProjectedDirectoryError::Io {
                path: current_path.clone(),
                source,
            }
        })?;
        if canonical != current_path || !current_identity.same_file(&identity) {
            return Err(ProjectedDirectoryError::IdentityChanged { path: current_path });
        }
        ancestors.push(identity);
    }

    ancestors
        .pop()
        .ok_or_else(|| ProjectedDirectoryError::EmptyComponents {
            path: expected.to_path_buf(),
        })
}

#[cfg(all(
    feature = "journal",
    not(any(
        windows,
        all(
            unix,
            not(any(target_os = "espidf", target_os = "horizon", target_os = "redox"))
        )
    ))
))]
pub fn create_projected_directory(
    _anchor_path: &Path,
    _anchor_identity: &DirectoryIdentity,
    expected: &Path,
    _components: &[OsString],
) -> Result<Arc<DirectoryIdentity>, ProjectedDirectoryError> {
    Err(ProjectedDirectoryError::UnsupportedTarget {
        path: expected.to_path_buf(),
    })
}

#[cfg(all(
    test,
    feature = "journal",
    any(
        windows,
        all(
            unix,
            not(any(target_os = "espidf", target_os = "horizon", target_os = "redox"))
        )
    )
))]
mod tests {
    use super::*;

    #[test]
    fn create_projected_directory_rejects_traversal_and_multi_segment_components_before_writing() {
        let temp = tempfile::tempdir().expect("tempdir");
        let anchor = temp.path().join("anchor");
        std::fs::create_dir(&anchor).expect("create anchor");
        let anchor = std::fs::canonicalize(&anchor).expect("canonicalize anchor");
        let anchor_identity = DirectoryIdentity::open(&anchor).expect("open anchor");
        let expected = anchor.join("expected");

        let err = create_projected_directory(&anchor, &anchor_identity, &expected, &[])
            .expect_err("empty components must fail");
        assert!(
            matches!(err, ProjectedDirectoryError::EmptyComponents { ref path } if path == &expected),
            "expected EmptyComponents, got {err:?}"
        );

        let forbidden_single = ["", ".", "..", "/tmp/pwn", "a/b", "a/", "sub\0name"];
        for bad in forbidden_single {
            let components = [OsString::from("should-not-exist"), OsString::from(bad)];
            let err = create_projected_directory(&anchor, &anchor_identity, &expected, &components)
                .expect_err(&format!("component {bad:?} must be rejected"));
            assert!(
                matches!(
                    err,
                    ProjectedDirectoryError::Io { ref path, ref source }
                        if path == &expected && source.kind() == io::ErrorKind::InvalidInput
                ),
                "expected InvalidInput Io error for {bad:?}, got {err:?}"
            );
            assert!(
                !anchor.join("should-not-exist").exists(),
                "prefix directory must not be created before validating component {bad:?}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn create_projected_directory_rejects_windows_separators_prefixes_and_reserved_names() {
        let temp = tempfile::tempdir().expect("tempdir");
        let anchor = temp.path().join("anchor");
        std::fs::create_dir(&anchor).expect("create anchor");
        let anchor = std::fs::canonicalize(&anchor).expect("canonicalize anchor");
        let anchor_identity = DirectoryIdentity::open(&anchor).expect("open anchor");
        let expected = anchor.join("expected");

        let forbidden_windows = [
            "C:\\pwn", "\\pwn", "a\\b", "a\\", "a:b", "a?b", "a*b", "foo.", "foo ", "CON",
            "con.txt", "PRN", "AUX", "NUL", "CLOCK$", "CONIN$", "CONOUT$", "COM1", "LPT²",
        ];
        for bad in forbidden_windows {
            let components = [OsString::from("should-not-exist"), OsString::from(bad)];
            let err = create_projected_directory(&anchor, &anchor_identity, &expected, &components)
                .expect_err(&format!("Windows component {bad:?} must be rejected"));
            assert!(
                matches!(
                    err,
                    ProjectedDirectoryError::Io { ref path, ref source }
                        if path == &expected && source.kind() == io::ErrorKind::InvalidInput
                ),
                "expected InvalidInput Io error for {bad:?}, got {err:?}"
            );
            assert!(
                !anchor.join("should-not-exist").exists(),
                "prefix directory must not be created before validating Windows component {bad:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn create_projected_directory_rejects_symlink_traversal_on_unix() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().expect("tempdir");
        let anchor = temp.path().join("anchor");
        let outside = temp.path().join("outside");
        std::fs::create_dir(&anchor).expect("create anchor");
        std::fs::create_dir(&outside).expect("create outside");
        let anchor = std::fs::canonicalize(&anchor).expect("canonicalize anchor");
        let outside = std::fs::canonicalize(&outside).expect("canonicalize outside");
        let anchor_identity = DirectoryIdentity::open(&anchor).expect("open anchor");

        symlink(&outside, anchor.join("link")).expect("create directory symlink");

        // Multi-segment symlink path must be rejected before any mkdirat/openat call.
        let escaped_multi = anchor.join("link").join("escaped");
        let err = create_projected_directory(
            &anchor,
            &anchor_identity,
            &escaped_multi,
            &[OsString::from("link/escaped")],
        )
        .expect_err("multi-segment symlink component must be rejected");
        assert!(
            matches!(
                err,
                ProjectedDirectoryError::Io { ref source, .. }
                    if source.kind() == io::ErrorKind::InvalidInput
            ),
            "expected InvalidInput for multi-segment symlink component, got {err:?}"
        );
        assert!(
            !outside.join("escaped").exists(),
            "outside directory must not receive escaped subdirectory"
        );

        // Single-segment symlink component must be rejected by openat(O_NOFOLLOW).
        let err = create_projected_directory(
            &anchor,
            &anchor_identity,
            &escaped_multi,
            &[OsString::from("link"), OsString::from("escaped")],
        )
        .expect_err("symlink directory component must be rejected");
        assert!(
            matches!(err, ProjectedDirectoryError::Io { .. }),
            "expected Io error when traversing symlink component, got {err:?}"
        );
        assert!(
            !outside.join("escaped").exists(),
            "outside directory must not receive escaped subdirectory via symlink"
        );

        // Valid components succeed and create the expected nested directory.
        let expected = anchor.join("child").join("leaf");
        let created = create_projected_directory(
            &anchor,
            &anchor_identity,
            &expected,
            &[OsString::from("child"), OsString::from("leaf")],
        )
        .expect("valid relative components should succeed");
        let actual = DirectoryIdentity::open(&expected).expect("open created leaf");
        assert!(created.same_file(&actual));
    }

    #[cfg(unix)]
    #[test]
    fn directory_identity_open_rejects_fifo_and_canonical_verification_rejects_symlinks() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().expect("tempdir");
        let real_dir = temp.path().join("real-dir");
        std::fs::create_dir(&real_dir).expect("create real dir");
        let canonical_dir = std::fs::canonicalize(&real_dir).expect("canonicalize real dir");

        let fifo = temp.path().join("not-a-dir.fifo");
        let status = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .expect("invoke mkfifo");
        assert!(status.success(), "mkfifo failed with {status}");
        assert!(
            DirectoryIdentity::open(&fifo).is_err(),
            "DirectoryIdentity::open must reject FIFOs with O_DIRECTORY without blocking"
        );

        let dir_link = temp.path().join("dir-link");
        symlink(&canonical_dir, &dir_link).expect("create directory symlink");
        let via_link = DirectoryIdentity::open(&dir_link)
            .expect("DirectoryIdentity::open should allow user-supplied symlinked directories");
        let direct = DirectoryIdentity::open(&canonical_dir).expect("open canonical dir");
        assert!(via_link.same_file(&direct));

        let approved = ApprovedTransactionRoot::open_for_test(&canonical_dir).expect("open root");
        assert!(
            approved.verify_same_filesystem(&dir_link).is_err(),
            "canonical filesystem verification must reject symlink paths via O_NOFOLLOW"
        );
        assert!(
            approved.verify_same_filesystem(&fifo).is_err(),
            "canonical filesystem verification must reject FIFOs without blocking"
        );
    }

    #[cfg(windows)]
    #[test]
    fn create_projected_directory_rejects_swapped_anchor_without_writing() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dir_a = temp.path().join("anchor-a");
        let dir_b = temp.path().join("anchor-b");
        std::fs::create_dir(&dir_a).expect("create anchor-a");
        std::fs::create_dir(&dir_b).expect("create anchor-b");
        let dir_a = std::fs::canonicalize(&dir_a).expect("canonicalize anchor-a");
        let dir_b = std::fs::canonicalize(&dir_b).expect("canonicalize anchor-b");

        let wrong_identity = DirectoryIdentity::open(&dir_b).expect("open anchor-b");
        let expected = dir_a.join("child").join("leaf");
        let components = [OsString::from("child"), OsString::from("leaf")];

        let err = create_projected_directory(&dir_a, &wrong_identity, &expected, &components)
            .expect_err("mismatched anchor identity must fail before creating directories");
        assert!(
            matches!(err, ProjectedDirectoryError::IdentityChanged { ref path } if path == &dir_a),
            "expected IdentityChanged for anchor-a, got {err:?}"
        );
        assert!(
            !dir_a.join("child").exists(),
            "anchor-a must not receive any created subdirectory"
        );
        assert!(
            !dir_b.join("child").exists(),
            "anchor-b must not receive any created subdirectory"
        );

        let matching_identity = DirectoryIdentity::open(&dir_a).expect("open anchor-a");
        let created =
            create_projected_directory(&dir_a, &matching_identity, &expected, &components)
                .expect("matching anchor identity should create projected directory");
        let actual = DirectoryIdentity::open(&expected).expect("open created leaf");
        assert!(created.same_file(&actual));
    }
}
