//! Verified directory identities and race-checked directory creation.

#[cfg(feature = "journal")]
use std::ffi::OsString;
#[cfg(any(unix, all(windows, feature = "journal")))]
use std::fs::File;
use std::io;
use std::path::Path;
#[cfg(feature = "journal")]
use std::path::PathBuf;
#[cfg(feature = "journal")]
use std::sync::Arc;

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
struct FileSystemIdentity(u64);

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
            Self::from_unix_file(File::open(path)?)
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
        let current =
            DirectoryIdentity::open(&self.path).map_err(|source| RootVerificationError::Io {
                path: self.path.clone(),
                source,
            })?;
        if !current.same_file(&self.identity) {
            return Err(RootVerificationError::IdentityChanged {
                path: self.path.clone(),
            });
        }
        Ok(())
    }

    pub fn verify_same_filesystem(&self, path: &Path) -> Result<(), RootVerificationError> {
        let current =
            DirectoryIdentity::open(path).map_err(|source| RootVerificationError::Io {
                path: path.to_path_buf(),
                source,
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

    if components.is_empty() {
        return Err(ProjectedDirectoryError::EmptyComponents {
            path: expected.to_path_buf(),
        });
    }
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
    if components.is_empty() {
        return Err(ProjectedDirectoryError::EmptyComponents {
            path: expected.to_path_buf(),
        });
    }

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

#[cfg(all(test, feature = "journal", windows))]
mod tests {
    use super::*;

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
