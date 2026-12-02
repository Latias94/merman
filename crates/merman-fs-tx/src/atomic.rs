//! Atomic file staging and parent-directory verification primitives.

use crate::identity::DirectoryIdentity;
#[cfg(unix)]
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;

pub use atomic_write_file::AtomicWriteFile;

pub trait AtomicBackend {
    type Stage: Write;

    fn open(&self, path: &Path) -> io::Result<Self::Stage>;
    fn verify_parent(
        &self,
        stage: &Self::Stage,
        path: &Path,
        expected: &DirectoryIdentity,
    ) -> io::Result<()>;
    fn commit(&self, stage: Self::Stage) -> io::Result<()>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemAtomicBackend {
    Normal,
    /// Stages the replacement file with owner-only permissions (`0o600` on Unix)
    /// without inheriting an existing target's permissions.
    PrivateMode,
}

impl AtomicBackend for SystemAtomicBackend {
    type Stage = AtomicWriteFile;

    fn open(&self, path: &Path) -> io::Result<Self::Stage> {
        #[cfg(unix)]
        if matches!(self, Self::PrivateMode) {
            use atomic_write_file::unix::OpenOptionsExt as _;
            use std::os::unix::fs::OpenOptionsExt as _;

            return atomic_write_file::OpenOptions::new()
                .preserve_mode(false)
                .mode(0o600)
                .open(path);
        }
        AtomicWriteFile::open(path)
    }

    fn verify_parent(
        &self,
        stage: &Self::Stage,
        path: &Path,
        expected: &DirectoryIdentity,
    ) -> io::Result<()> {
        verify_atomic_parent(stage, path, expected)
    }

    fn commit(&self, stage: Self::Stage) -> io::Result<()> {
        stage.commit()
    }
}

#[cfg(unix)]
pub fn verify_atomic_parent(
    stage: &AtomicWriteFile,
    path: &Path,
    expected: &DirectoryIdentity,
) -> io::Result<()> {
    use std::os::fd::AsFd;

    let directory = stage.directory().ok_or_else(|| {
        io::Error::other("atomic staging did not expose its parent directory handle")
    })?;
    let owned = directory.as_fd().try_clone_to_owned()?;
    let actual = same_file::Handle::from_file(File::from(owned))?;
    if actual != *expected.handle() {
        return Err(io::Error::other(
            "atomic staging opened a different parent directory than local preflight",
        ));
    }
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("output target has no parent directory"))?;
    let current = DirectoryIdentity::open(parent)?;
    if !current.same_file(expected) {
        return Err(io::Error::other(
            "output parent directory changed after atomic staging opened",
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn verify_atomic_parent(
    _stage: &AtomicWriteFile,
    path: &Path,
    expected: &DirectoryIdentity,
) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("output target has no parent directory"))?;
    let actual = DirectoryIdentity::open(parent)?;
    if !actual.same_file(expected) {
        return Err(io::Error::other(
            "atomic staging opened a different parent directory than local preflight",
        ));
    }
    Ok(())
}
