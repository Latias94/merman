//! Public native-font diagnostics and their translation at the font library boundary.

use merman_model::OperationLedgerError;
#[cfg(feature = "native-fonts")]
use merman_model::{OperationControl, OperationPhase};
use std::fmt;
use std::path::{Path, PathBuf};

#[cfg(not(feature = "native-fonts"))]
mod system_only;
#[cfg(not(feature = "native-fonts"))]
pub(crate) use system_only::*;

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
    /// A native font acquisition, residency, or shaping quota was exceeded.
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

#[cfg(feature = "native-fonts")]
pub(super) fn checkpoint(
    control: &OperationControl,
    phase: OperationPhase,
) -> impl fonttide::Checkpoint + '_ {
    fonttide::CheckpointFn::new(move |_| {
        control
            .terminal_checkpoint_at(phase)
            .map_err(|error| fonttide::Abort::Host(Box::new(error)))
    })
}

#[cfg(feature = "native-fonts")]
impl From<fonttide::Error> for NativeFontError {
    fn from(error: fonttide::Error) -> Self {
        use fonttide::{Abort, Error};
        match error {
            Error::PlatformDiscoveryUnavailable { service } => {
                Self::PlatformDiscoveryUnavailable { service }
            }
            Error::FilesystemUnavailable => Self::SystemDiscoveryUnavailable,
            Error::Io { path, source } => source_error(&path, source),
            Error::Source { path, message } => Self::Source { path, message },
            Error::SourceChanged { path, message } => {
                source_error(&path, format!("{message}; retry the operation"))
            }
            Error::InvalidFont { path, message } => Self::Source {
                path: path.unwrap_or_else(|| "<memory-font-1>".into()),
                message,
            },
            Error::Limit(limit) => limit_error(limit.resource.as_str(), limit.actual, limit.limit),
            Error::Aborted(Abort::Host(error)) => match error.downcast::<OperationLedgerError>() {
                Ok(error) => Self::Operation(*error),
                Err(error) => match error.downcast::<Self>() {
                    Ok(error) => *error,
                    Err(error) => Self::Measurement(error.to_string()),
                },
            },
            error => Self::Measurement(error.to_string()),
        }
    }
}
