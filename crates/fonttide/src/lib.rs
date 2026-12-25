//! Bounded OpenType discovery and immutable, on-demand font snapshots.
//!
//! Build a [`Catalog`] from explicit [`FontSource`] values and opt into a system
//! scanner or native service when needed. A [`FontRegistry`] resolves faces and
//! pins its selections. [`FontRegistry::fork_snapshot`] shares selected bytes
//! and records with a separate consumer of the same operation.

#![doc = include_str!("../README.md")]

pub mod budget;
pub mod catalog;
pub mod control;
pub mod coverage;
pub mod error;
pub mod external;
pub mod face;
pub mod materialize;
#[cfg(feature = "platform-query")]
#[cfg_attr(target_family = "wasm", path = "platform/unavailable.rs")]
pub mod platform;
pub mod preset;
pub mod query;
pub mod registry;
#[cfg(feature = "system-scan")]
pub mod scan;
pub mod source;

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
mod io_pool;
mod names;
#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
mod scan_cache;
mod sfnt;

#[cfg(test)]
mod test_font;

pub use budget::{FontLimits, LimitExceeded, ResourceKind};
pub use catalog::{Catalog, CatalogBuilder, CatalogFace, CatalogStats};
pub use control::{Abort, CancellationToken, Checkpoint, CheckpointFn, NoopCheckpoint, Stage};
pub use coverage::VariationCoverage;
pub use error::{Error, ErrorKind};
pub use external::{
    ExternalBitmapFormat, ExternalBitmapGlyph, ExternalBitmapMetrics, ExternalBitmapStrike,
    ExternalByteRange, ExternalCffVersion, ExternalGlyphLimits, ExternalGlyphReader,
    ExternalSvgDocument,
};
pub use face::{
    ColorTableFlags, ContentDigest, FaceKey, FaceMetadata, FaceProvenance, FamilyNameKind,
    FontClassification, FontData, FontStretch, FontStyle, FontWeight, InstanceKey,
    LocalizedFamilyName, ResolvedFace, SyntheticStyle, Variation, VariationAxis,
};
pub use materialize::{
    BitmapStrikeFilter, FontSnapshot, LocatedFace, MaterializeMode, MaterializeOptions,
    TableDirectoryEntry, TableSnapshotFilter,
};
#[cfg(feature = "platform-query")]
pub use platform::{AvailablePlatformFace, FaceAvailability, PlatformCatalog, PlatformFaceInfo};
pub use preset::{CjkFallbackPreset, CjkScript, DisplayDensity, TargetPlatform};
pub use query::{
    ClusterQuery, FamilyName, FontMatch, FontQuery, GenericFamily, LocatedClusterQuery,
    MatchSource, TextDirection, VariationMatch,
};
pub use registry::{FontRegistry, RegistryStats, ResidentEvictionPolicy};
#[cfg(feature = "system-scan")]
pub use scan::SystemScanner;
pub use source::FontSource;
