//! Independent ceilings for font inputs, snapshots, discovery, and selection.

use std::fmt;

use crate::control::{Checkpoint, Stage};
use crate::error::Error;

/// Resource ceilings applied to a catalog build and to each registry using it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontLimits {
    /// Explicit inputs, including duplicates, plus newly admitted system sources.
    pub max_files: usize,
    /// Bytes read from explicit sources before deduplication, and separately resident bytes.
    pub max_bytes: usize,
    /// Admitted faces and, separately, the declared cardinality of a selected collection.
    pub max_faces: usize,
    pub max_directory_entries: usize,
    pub max_directory_depth: usize,
    /// Entry and byte ceilings for the optional miss cache.
    pub max_cache_entries: usize,
    pub max_cache_bytes: usize,
    /// Entry and byte ceilings for pinned successful selections.
    pub max_selection_entries: usize,
    pub max_selection_bytes: usize,
    /// Maximum size of one family stack or cluster request, including exclusion keys.
    pub max_query_bytes: usize,
    /// Font files visited by a bounded system scan, including duplicates and unusable files.
    pub max_system_files: usize,
    /// Bytes read during a system scan, and separately bytes read for native table preflight.
    pub max_system_scan_bytes: usize,
    /// Maximum size of a single font file considered during a system scan.
    /// Files larger than this ceiling are skipped before reserving or reading scan bytes.
    pub max_single_source_bytes: usize,
    /// The system scan's face ceiling includes the initial explicit catalog.
    pub max_system_faces: usize,
    pub max_system_cmap_bytes: usize,
    pub max_system_cmap_table_bytes: usize,
    /// Encoding records per cmap, including records sharing the same subtable.
    pub max_system_cmap_subtables: usize,
    /// Owned face metadata per catalog build and per registry admission session.
    pub max_metadata_bytes: usize,
    /// Maximum distinct disk font file descriptors retained simultaneously in the open-file
    /// pool (set to `0` to disable FD pooling and open/close per read).
    ///
    /// Defaults to `32` so mobile targets stay safely below iOS's 256-FD soft limit.
    pub max_open_files: usize,
}

impl Default for FontLimits {
    fn default() -> Self {
        Self {
            max_files: 256,
            max_bytes: 256 * 1024 * 1024,
            max_faces: 1024,
            max_directory_entries: 16_384,
            max_directory_depth: 16,
            max_cache_entries: 1024,
            max_cache_bytes: 4 * 1024 * 1024,
            max_selection_entries: 16_384,
            max_selection_bytes: 4 * 1024 * 1024,
            max_query_bytes: 64 * 1024,
            max_system_files: 4096,
            max_system_scan_bytes: 2 * 1024 * 1024 * 1024,
            max_single_source_bytes: 256 * 1024 * 1024,
            max_system_faces: 16_384,
            max_system_cmap_bytes: 64 * 1024 * 1024,
            max_system_cmap_table_bytes: 1024 * 1024,
            max_system_cmap_subtables: 32,
            max_metadata_bytes: 64 * 1024 * 1024,
            max_open_files: 32,
        }
    }
}

impl FontLimits {
    /// Conservative preset tuned for mobile document/e-book readers (iOS, Android, HarmonyOS).
    ///
    /// Caps resident font bytes to `resident_bytes` and pooled open file descriptors to `32`
    /// (well below iOS's 256-FD soft limit) while keeping `max_single_source_bytes` high enough
    /// (`256 MiB`) that multi-megabyte CJK and emoji TTC collections can still be discovered and
    /// stripped into compact snapshots via [`crate::TableSnapshotFilter::ExternalOutlines`] and
    /// [`crate::ExternalGlyphReader`].
    pub fn mobile_reader(resident_bytes: usize) -> Self {
        Self {
            max_bytes: resident_bytes,
            max_files: 128,
            max_faces: 512,
            max_cache_entries: 512,
            max_cache_bytes: 1024 * 1024,
            max_selection_entries: 4096,
            max_selection_bytes: 1024 * 1024,
            max_system_cmap_bytes: 32 * 1024 * 1024,
            max_metadata_bytes: 16 * 1024 * 1024,
            max_single_source_bytes: 256 * 1024 * 1024,
            max_open_files: 32,
            ..Self::default()
        }
    }

    /// Ultra-tight preset tuned for memory-constrained mobile app extensions (such as iOS Share,
    /// QuickLook, or Widget extensions with tight Jetsam ceilings).
    ///
    /// Caps resident font bytes to `resident_bytes`, pooled open file descriptors to `16`, and
    /// lookup/metadata caches to minimal footprints while still allowing strip-before-budget
    /// materialization of large system font collections.
    pub fn mobile_extension(resident_bytes: usize) -> Self {
        Self {
            max_bytes: resident_bytes,
            max_files: 64,
            max_faces: 256,
            max_cache_entries: 256,
            max_cache_bytes: 256 * 1024,
            max_selection_entries: 1024,
            max_selection_bytes: 256 * 1024,
            max_system_cmap_bytes: 8 * 1024 * 1024,
            max_metadata_bytes: 4 * 1024 * 1024,
            max_single_source_bytes: 256 * 1024 * 1024,
            max_open_files: 16,
            ..Self::default()
        }
    }
}

/// The exact counter that exceeded its ceiling.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ResourceKind {
    Files,
    FontBytes,
    FontFaces,
    FontTables,
    CollectionFaces,
    DirectoryEntries,
    DirectoryDepth,
    SystemFiles,
    SystemDirectoryEntries,
    SystemDirectoryDepth,
    SystemScanBytes,
    SystemDiscoveryBytes,
    SystemFaces,
    SystemSnapshotFiles,
    ResidentBytes,
    SystemCmapBytes,
    SystemCmapTableBytes,
    SystemCmapSubtables,
    SystemTableBytes,
    MetadataBytes,
    QueryBytes,
    SelectionEntries,
    SelectionBytes,
    CompositeDepth,
    CompositeGlyphs,
}

impl fmt::Display for ResourceKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl ResourceKind {
    /// Stable identifier for this resource in diagnostics.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Files => "files",
            Self::FontBytes => "font-bytes",
            Self::FontFaces => "font-faces",
            Self::FontTables => "font-tables",
            Self::CollectionFaces => "font-collection-faces",
            Self::DirectoryEntries => "directory-entries",
            Self::DirectoryDepth => "directory-depth",
            Self::SystemFiles => "system-files",
            Self::SystemDirectoryEntries => "system-directory-entries",
            Self::SystemDirectoryDepth => "system-directory-depth",
            Self::SystemScanBytes => "system-scan-bytes",
            Self::SystemDiscoveryBytes => "system-discovery-bytes",
            Self::SystemFaces => "system-font-faces",
            Self::SystemSnapshotFiles => "system-snapshot-files",
            Self::ResidentBytes => "system-font-bytes",
            Self::SystemCmapBytes => "system-cmap-bytes",
            Self::SystemCmapTableBytes => "system-cmap-table-bytes",
            Self::SystemCmapSubtables => "system-cmap-subtables",
            Self::SystemTableBytes => "system-font-table-bytes",
            Self::MetadataBytes => "font-metadata-bytes",
            Self::QueryBytes => "font-query-bytes",
            Self::SelectionEntries => "font-selections",
            Self::SelectionBytes => "font-selection-bytes",
            Self::CompositeDepth => "glyph-composite-depth",
            Self::CompositeGlyphs => "glyph-composite-count",
        }
    }
}

/// A structured limit failure. `actual` is the requested cumulative amount.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LimitExceeded {
    pub resource: ResourceKind,
    pub actual: usize,
    pub limit: usize,
}

impl fmt::Display for LimitExceeded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} limit exceeded ({} > {})",
            self.resource, self.actual, self.limit
        )
    }
}

impl std::error::Error for LimitExceeded {}

pub(crate) fn check_limit(
    resource: ResourceKind,
    actual: usize,
    limit: usize,
) -> Result<(), Error> {
    if actual > limit {
        Err(LimitExceeded {
            resource,
            actual,
            limit,
        }
        .into())
    } else {
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(crate) struct FontByteBudget {
    resource: ResourceKind,
    used: usize,
    maximum: usize,
}

impl FontByteBudget {
    pub(crate) const fn new(resource: ResourceKind, used: usize, maximum: usize) -> Self {
        Self {
            resource,
            used,
            maximum,
        }
    }

    pub(crate) fn remaining(self) -> usize {
        self.maximum.saturating_sub(self.used)
    }

    pub(crate) fn check(self, bytes: u64) -> Result<(), Error> {
        if bytes > self.remaining() as u64 {
            return Err(LimitExceeded {
                resource: self.resource,
                actual: self
                    .used
                    .saturating_add(usize::try_from(bytes).unwrap_or(usize::MAX)),
                limit: self.maximum,
            }
            .into());
        }
        Ok(())
    }
}

pub(crate) fn checked_cmap_bytes(
    table: &[u8],
    control: &dyn Checkpoint,
    stage: Stage,
    used: usize,
    limits: &FontLimits,
) -> Result<usize, Error> {
    control.check(stage)?;
    check_limit(
        ResourceKind::SystemCmapTableBytes,
        table.len(),
        limits.max_system_cmap_table_bytes,
    )?;
    if let Some(subtable_count) = crate::sfnt::cmap_subtable_count(table) {
        check_limit(
            ResourceKind::SystemCmapSubtables,
            subtable_count,
            limits.max_system_cmap_subtables,
        )?;
    }
    let actual = used.saturating_add(table.len());
    check_limit(
        ResourceKind::SystemCmapBytes,
        actual,
        limits.max_system_cmap_bytes,
    )?;
    Ok(actual)
}
