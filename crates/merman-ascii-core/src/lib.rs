//! Shared terminal geometry, text, model views, and resource accounting for Merman's ASCII renderer.

#![forbid(unsafe_code)]

#[doc(hidden)]
pub mod canvas;
#[doc(hidden)]
pub mod capability;
#[doc(hidden)]
pub mod color;
#[doc(hidden)]
pub mod error;
#[doc(hidden)]
pub mod layout_selection;
#[doc(hidden)]
pub mod model;
#[doc(hidden)]
pub mod operation;
#[doc(hidden)]
pub mod options;
#[doc(hidden)]
pub mod output;
#[doc(hidden)]
pub mod primitives;
#[doc(hidden)]
pub mod reading;
#[doc(hidden)]
pub mod resource;
#[doc(hidden)]
pub mod safe_text;
#[doc(hidden)]
pub mod sectioned_text;
#[doc(hidden)]
pub mod style_color;
#[doc(hidden)]
pub mod terminal;
#[doc(hidden)]
pub mod text;
#[doc(hidden)]
pub mod tree_outline;

pub use capability::{
    AsciiCapability, AsciiCapabilityEvidence, AsciiEvidenceKind, AsciiPrimaryProjection,
    AsciiSemanticCoverage, AsciiSupportLevel,
};
pub use color::{AsciiColorMode, AsciiColorRole, AsciiColorTheme, AsciiRgb, AsciiTerminalPalette};
pub use error::{AsciiError, Result};
pub use model::{AsciiDiagram, AsciiSourceContext};
pub use options::{
    AsciiCharset, AsciiDirection, AsciiGraphPresentation, AsciiGraphRoutingSpace,
    AsciiLayoutProfile, AsciiOptionParseError, AsciiRenderOptions, TerminalWidthProfile,
};
pub use output::{
    ASCII_OUTPUT_SCHEMA_VERSION, AsciiExtent, AsciiFallbackReason, AsciiOutputEncoding,
    AsciiOverflowPolicy, AsciiProjection, AsciiTrimPolicy, AsciiViewportPolicy, OverflowPolicy,
};
pub use resource::{
    ASCII_RESOURCE_LIMIT_COUNT, ASCII_RESOURCE_LIMIT_DESCRIPTORS, AsciiResourceLimitCause,
    AsciiResourceLimitDescriptor, AsciiResourceLimitExceeded, AsciiResourceLimitId,
    AsciiResourceLimitOverrideError, AsciiResourceLimitPhase, AsciiResourcePolicy,
    MAX_ASCII_DOCUMENT_CELLS_RESOURCE_LIMIT_ID, MAX_ASCII_GRAPHEME_BYTES_RESOURCE_LIMIT_ID,
    MAX_ASCII_GRID_CELLS_RESOURCE_LIMIT_ID, MAX_ASCII_LAYOUT_WORK_UNITS_RESOURCE_LIMIT_ID,
    MAX_ASCII_NESTING_DEPTH_RESOURCE_LIMIT_ID, MAX_ASCII_OUTPUT_BYTES_RESOURCE_LIMIT_ID,
    ascii_resource_profile_value,
};
pub use safe_text::{normalize_terminal_diagnostic, normalize_terminal_text};
