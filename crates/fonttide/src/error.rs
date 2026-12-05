//! Structured errors for acquiring and selecting fonts.

use std::fmt;
use std::io;
use std::path::PathBuf;

use crate::budget::LimitExceeded;
use crate::control::Abort;

/// A stable classification for font operations.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    Unavailable,
    Io,
    InvalidSource,
    InvalidFont,
    InvalidQuery,
    SourceChanged,
    LimitExceeded,
    Cancelled,
    DeadlineExceeded,
    Host,
    Platform,
    State,
}

/// A failed font operation. Exhausting eligible candidates is `Ok(None)`.
#[non_exhaustive]
#[derive(Debug)]
pub enum Error {
    PlatformDiscoveryUnavailable {
        service: &'static str,
    },
    FilesystemUnavailable,
    Io {
        path: PathBuf,
        source: io::Error,
    },
    Source {
        path: PathBuf,
        message: String,
    },
    InvalidFont {
        path: Option<PathBuf>,
        message: String,
    },
    InvalidQuery(&'static str),
    SourceChanged {
        path: PathBuf,
        message: String,
    },
    Limit(LimitExceeded),
    Aborted(Abort),
    Platform(String),
    State(&'static str),
}

impl Error {
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::PlatformDiscoveryUnavailable { .. } | Self::FilesystemUnavailable => {
                ErrorKind::Unavailable
            }
            Self::Io { .. } => ErrorKind::Io,
            Self::Source { .. } => ErrorKind::InvalidSource,
            Self::InvalidFont { .. } => ErrorKind::InvalidFont,
            Self::InvalidQuery(_) => ErrorKind::InvalidQuery,
            Self::SourceChanged { .. } => ErrorKind::SourceChanged,
            Self::Limit(_) => ErrorKind::LimitExceeded,
            Self::Aborted(Abort::Cancelled) => ErrorKind::Cancelled,
            Self::Aborted(Abort::DeadlineExceeded) => ErrorKind::DeadlineExceeded,
            Self::Aborted(Abort::Host(_)) => ErrorKind::Host,
            Self::Platform(_) => ErrorKind::Platform,
            Self::State(_) => ErrorKind::State,
        }
    }

    pub fn resource_limit(&self) -> Option<&LimitExceeded> {
        match self {
            Self::Limit(limit) => Some(limit),
            _ => None,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PlatformDiscoveryUnavailable { service } => {
                write!(f, "native font discovery is unavailable ({service})")
            }
            Self::FilesystemUnavailable => {
                f.write_str("font filesystem access is unavailable on this target")
            }
            Self::Io { path, source } => write!(f, "{}: {source}", path.display()),
            Self::Source { path, message } | Self::SourceChanged { path, message } => {
                write!(f, "{}: {message}", path.display())
            }
            Self::InvalidFont {
                path: Some(path),
                message,
            } => write!(f, "{}: {message}", path.display()),
            Self::InvalidFont {
                path: None,
                message,
            }
            | Self::Platform(message) => f.write_str(message),
            Self::InvalidQuery(message) | Self::State(message) => f.write_str(message),
            Self::Limit(error) => error.fmt(f),
            Self::Aborted(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Limit(error) => Some(error),
            Self::Aborted(error) => Some(error),
            _ => None,
        }
    }
}

impl From<Abort> for Error {
    fn from(error: Abort) -> Self {
        Self::Aborted(error)
    }
}

impl From<LimitExceeded> for Error {
    fn from(error: LimitExceeded) -> Self {
        Self::Limit(error)
    }
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
pub(crate) fn source_error(path: &std::path::Path, error: impl fmt::Display) -> Error {
    Error::Source {
        path: path.to_owned(),
        message: error.to_string(),
    }
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
pub(crate) fn io_error(path: &std::path::Path, source: io::Error) -> Error {
    Error::Io {
        path: path.to_owned(),
        source,
    }
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
pub(crate) fn source_changed(path: &std::path::Path, error: impl fmt::Display) -> Error {
    Error::SourceChanged {
        path: path.to_owned(),
        message: format!("{error}; retry the operation"),
    }
}
