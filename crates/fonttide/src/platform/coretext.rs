//! Retained Core Text selections and bounded snapshots of their immutable tables.
//! Fallback checks the selected font's Unicode mapping before snapshot admission.

use std::{
    collections::HashSet,
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    ptr,
    sync::Arc,
};

use objc2_core_foundation::{
    CFArray, CFData, CFRange, CFRetained, CFString, CFURL, CFURLPathStyle,
};
use objc2_core_text::{
    CTFont, CTFontDescriptor, CTFontOptions, CTFontTableOptions, kCTFontURLAttribute,
};

use crate::budget::{FontByteBudget, FontLimits, ResourceKind, check_limit};
use crate::control::{Checkpoint, Stage};
use crate::error::{Error, source_changed, source_error};
use crate::face::{
    FaceMetadata, FontStretch as Stretch, FontStyle as Style, FontWeight as Weight, ResolvedFace,
    Variation as FontVariation,
};
use crate::names::{Records, has_post_script_name};
use crate::platform::{
    PlatformFaceInfo, family_names, matches_family, matches_post_script_name, requested_generic,
    sfnt,
};
use crate::preset::DisplayDensity;
use crate::query::{FamilyName, GenericFamily, GlyphFallback};
use variations::MatchingAxes;

mod coverage;
mod query;
#[cfg(test)]
mod tests;
mod variations;

pub(in crate::platform) use query::SystemUiDesign;

const DSIG: u32 = u32::from_be_bytes(*b"DSIG");
const FVAR: u32 = u32::from_be_bytes(*b"fvar");
const HVGL: u32 = u32::from_be_bytes(*b"hvgl");
const HEAD: u32 = u32::from_be_bytes(*b"head");
const NAME: u32 = u32::from_be_bytes(*b"name");
const MAXP: u32 = u32::from_be_bytes(*b"maxp");
const LOCA: u32 = u32::from_be_bytes(*b"loca");
const GLYF: u32 = u32::from_be_bytes(*b"glyf");
const CBLC: u32 = u32::from_be_bytes(*b"CBLC");
const CBDT: u32 = u32::from_be_bytes(*b"CBDT");
const EBLC: u32 = u32::from_be_bytes(*b"EBLC");
const EBDT: u32 = u32::from_be_bytes(*b"EBDT");
const SBIX: u32 = u32::from_be_bytes(*b"sbix");
const REQUIRED_TABLES: [u32; 5] = [
    HEAD,
    NAME,
    u32::from_be_bytes(*b"cmap"),
    u32::from_be_bytes(*b"hhea"),
    MAXP,
];
const LOCAL_FONT_OPTIONS: CTFontOptions =
    CTFontOptions::PreventAutoActivation.union(CTFontOptions::PreventAutoDownload);

/// An immutable selection created exclusively through Core Text.
///
/// Keep the handle private: neither a raw CTFont nor its toll-free NSFont bridge may
/// escape this adapter. Paths and names are metadata, not native object identity.
#[derive(Clone, Debug)]
pub(crate) struct NativeFace {
    font: CFRetained<CTFont>,
    pub(crate) path: Option<PathBuf>,
    pub(crate) family: String,
    pub(crate) post_script_name: String,
    pub(crate) variations: Vec<FontVariation>,
}

// SAFETY: Apple's CTFont.h "Thread Safety Information" states that its functions
// are thread safe unless otherwise specified. core-text 21.0.0's font.rs likewise
// marks its retained CTFont wrapper Send + Sync. Here the guarantee is narrower:
// only Core Text constructors create this private, immutable handle, and no API
// exposes it to NSFont/AppKit or accepts a caller-owned (possibly bridged) CTFont.
// CFRetain/CFRelease are thread safe; the remaining fields are owned Rust values.
unsafe impl Send for NativeFace {}
// SAFETY: The same closed-handle invariant applies to shared access. Every method
// uses immutable Core Text/CF accessors; no mutable native aliases are exposed.
unsafe impl Sync for NativeFace {}

impl PartialEq for NativeFace {
    fn eq(&self, other: &Self) -> bool {
        // objc2-core-foundation forwards retained CTFont equality to CFEqual.
        self.font == other.font
            && self
                .variations
                .iter()
                .map(variation_key)
                .eq(other.variations.iter().map(variation_key))
    }
}

impl Eq for NativeFace {}

impl Hash for NativeFace {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // The CTFont Hash implementation uses CFHash, consistent with CFEqual.
        self.font.hash(state);
        self.variations.len().hash(state);
        for axis in &self.variations {
            variation_key(axis).hash(state);
        }
    }
}

fn variation_key(axis: &FontVariation) -> ([u8; 4], u32) {
    (axis.tag, axis.value.to_bits())
}

pub(super) use query::{LocalizedAliasIndex, SharedCollection};

/// Matches a named family without reconstructing the selection from its name or URL.
#[cfg(test)]
pub(crate) fn named(
    family: &str,
    weight: Weight,
    stretch: Stretch,
    style: Style,
) -> Option<NativeFace> {
    let mut ignored_alias_bytes = 0usize;
    query::match_family(
        false,
        family,
        (weight, stretch, style),
        &[],
        None,
        FontLimits::default().max_metadata_bytes,
        &mut ignored_alias_bytes,
        None,
        Stage::Query,
        |face| Ok(Some(face)),
    )
    .ok()
    .flatten()
}

#[cfg(test)]
pub(super) fn named_candidates(
    family: &str,
    weight: Weight,
    stretch: Stretch,
    style: Style,
    preferred_axes: &[[u8; 4]],
    control: &dyn Checkpoint,
) -> Result<Vec<NativeFace>, Error> {
    named_candidates_with_aliases(
        family,
        weight,
        stretch,
        style,
        preferred_axes,
        None,
        &FontLimits::default(),
        control,
    )
    .map(|(faces, _)| faces)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn named_candidates_with_aliases(
    family: &str,
    weight: Weight,
    stretch: Stretch,
    style: Style,
    preferred_axes: &[[u8; 4]],
    aliases: Option<&LocalizedAliasIndex>,
    limits: &FontLimits,
    control: &dyn Checkpoint,
) -> Result<(Vec<NativeFace>, usize), Error> {
    let mut candidates = Vec::new();
    let mut alias_metadata_bytes = 0usize;
    query::match_family(
        false,
        family,
        (weight, stretch, style),
        preferred_axes,
        aliases,
        limits.max_metadata_bytes,
        &mut alias_metadata_bytes,
        Some(control),
        Stage::Query,
        |face| {
            candidates.push(face);
            Ok(None::<()>)
        },
    )?;
    Ok((candidates, alias_metadata_bytes))
}

pub(super) fn locate_post_script(
    name: &str,
    aliases: &LocalizedAliasIndex,
    control: &dyn Checkpoint,
) -> Result<Option<NativeFace>, Error> {
    query::match_post_script_name(name, Some(aliases), Some(control), Stage::Query, true)
}

pub(super) fn locate_family(
    query: &super::FamilyQuery,
    aliases: &LocalizedAliasIndex,
    limits: &FontLimits,
    control: &dyn Checkpoint,
) -> Result<Vec<NativeFace>, Error> {
    if query.system_ui {
        return Ok(system_ui_with_design(
            SystemUiDesign::from_family_name(&query.name).unwrap_or(SystemUiDesign::Default),
            query.weight,
            query.stretch,
            query.style,
            query.language.as_deref(),
            control,
        )?
        .into_iter()
        .collect());
    }
    let mut faces = Vec::new();
    query::match_family(
        true,
        &query.name,
        (query.weight, query.stretch, query.style),
        &query.preferred_axes,
        Some(aliases),
        limits.max_metadata_bytes,
        &mut 0,
        Some(control),
        Stage::Query,
        |face| {
            faces.push(face);
            Ok(None::<()>)
        },
    )?;
    Ok(faces)
}

pub(super) fn post_script_candidate(
    post_script_name: &str,
    aliases: Option<&LocalizedAliasIndex>,
    control: &dyn Checkpoint,
) -> Result<Option<NativeFace>, Error> {
    query::match_post_script_name(
        post_script_name,
        aliases,
        Some(control),
        Stage::Query,
        false,
    )
}

pub(super) fn family_face_infos(
    family: &str,
    aliases: Option<&LocalizedAliasIndex>,
    limits: &FontLimits,
    preflight_bytes: &mut usize,
    control: &dyn Checkpoint,
) -> Result<Vec<PlatformFaceInfo>, Error> {
    query::family_face_infos(family, aliases, limits, preflight_bytes, control)
}

pub(super) fn family_faces_with_availability(
    family: &str,
    aliases: Option<&LocalizedAliasIndex>,
    limits: &FontLimits,
    preflight_bytes: &mut usize,
    control: &dyn Checkpoint,
) -> Result<Vec<crate::platform::AvailablePlatformFace>, Error> {
    query::family_faces_with_availability(family, aliases, limits, preflight_bytes, control)
}

pub(super) fn open_snapshot(
    control: &dyn Checkpoint,
) -> Result<(Arc<SharedCollection>, u64), Error> {
    query::open_snapshot(control)
}

pub(super) fn family_is_present(
    family: &str,
    live_collection: Option<&SharedCollection>,
    aliases: Option<&LocalizedAliasIndex>,
    control: &dyn Checkpoint,
) -> Result<bool, Error> {
    query::family_is_present(family, live_collection, aliases, control)
}

pub(super) fn post_script_is_present(
    post_script_name: &str,
    control: &dyn Checkpoint,
) -> Result<bool, Error> {
    query::post_script_is_present(post_script_name, control)
}

pub(super) fn system_ui_with_design(
    design: SystemUiDesign,
    weight: Weight,
    stretch: Stretch,
    style: Style,
    language: Option<&str>,
    control: &dyn Checkpoint,
) -> Result<Option<NativeFace>, Error> {
    query::system_ui_with_design(design, (weight, stretch, style), language, Some(control))
}

pub(super) fn is_admittable_font(
    font: &CTFont,
    control: Option<&dyn Checkpoint>,
    stage: Stage,
) -> Result<bool, Error> {
    let Some(tags) = table_tags(font, control, stage)? else {
        return Ok(false);
    };
    Ok(!tags.contains(&HVGL)
        && REQUIRED_TABLES.iter().all(|tag| tags.contains(tag))
        && coverage::has_minimum_tables(font, control, stage)?)
}

impl NativeFace {
    /// Accept only handles from this module's immutable Core Text constructors.
    /// The original selection descriptor can retain explicit default-valued axes.
    fn from_font(
        font: CFRetained<CTFont>,
        selection_descriptor: Option<&CTFontDescriptor>,
        css_axes: MatchingAxes,
        control: Option<&dyn Checkpoint>,
        stage: Stage,
    ) -> Result<Option<Self>, Error> {
        Self::from_font_with_coverage(font, selection_descriptor, css_axes, control, stage, true)
    }

    fn from_font_with_coverage(
        font: CFRetained<CTFont>,
        selection_descriptor: Option<&CTFontDescriptor>,
        css_axes: MatchingAxes,
        control: Option<&dyn Checkpoint>,
        stage: Stage,
        check_coverage: bool,
    ) -> Result<Option<Self>, Error> {
        checkpoint(control, stage)?;
        // SAFETY: The font and its returned descriptor are retained through the test.
        let resolved = unsafe { font.font_descriptor() };
        if !query::descriptor_is_available(&resolved) {
            return Ok(None);
        }
        // SAFETY: The retained font is live and both accessors return owned strings.
        let (family, native_name) = unsafe { (font.family_name(), font.post_script_name()) };
        let family = family.to_string();
        let native_name = native_name.to_string();
        if family.is_empty()
            || native_name.is_empty()
            || is_last_resort(&family)
            || is_last_resort(&native_name)
        {
            return Ok(None);
        }

        let Some(tags) = table_tags(&font, control, stage)? else {
            return Ok(None);
        };
        if tags.contains(&HVGL)
            || !REQUIRED_TABLES.iter().all(|tag| tags.contains(tag))
            || (check_coverage && !coverage::has_minimum_tables(&font, control, stage)?)
        {
            return Ok(None);
        }

        let name = read_table(&font, NAME, control, stage)?;
        let Some(names) = name.as_deref().map(table_bytes).and_then(Records::parse) else {
            return Ok(None);
        };
        let find_name = |id| names.find_name(id, false, |name| !is_last_resort(name));
        // A named variable instance can report its resolved name. Use a stable
        // PostScript name from the physical face for snapshots and comparisons.
        let Some(post_script_name) = find_name(crate::sfnt::name_id::POST_SCRIPT_NAME) else {
            return Ok(None);
        };
        let family = if names.has_family_name(&family) {
            family
        } else {
            // Some UI handles report a family alias that exists only in Core Text.
            find_name(crate::sfnt::name_id::TYPOGRAPHIC_FAMILY)
                .or_else(|| find_name(crate::sfnt::name_id::FAMILY))
                .unwrap_or(family)
        };
        let css_axes = if tags.contains(&FVAR) {
            css_axes
        } else {
            MatchingAxes::default()
        };
        let Some(variations) =
            variations::read(&font, selection_descriptor, css_axes, control, stage)?
        else {
            return Ok(None);
        };

        Ok(Some(Self {
            path: font_path(&font),
            font,
            family,
            post_script_name,
            variations,
        }))
    }

    pub(crate) fn is_same_physical_face(&self, other: &Self) -> bool {
        self.font == other.font
            || (self.path.is_some()
                && self.path == other.path
                && self.post_script_name == other.post_script_name)
    }

    pub(crate) fn diagnostic_path(&self) -> &Path {
        self.path
            .as_deref()
            .unwrap_or_else(|| Path::new(&self.post_script_name))
    }

    pub(crate) fn table_directory(
        &self,
        control: &dyn Checkpoint,
    ) -> Result<Vec<crate::TableDirectoryEntry>, Error> {
        let path = self.diagnostic_path();
        let mut tags = table_tags(&self.font, Some(control), Stage::Load)?
            .ok_or_else(|| source_error(path, "Core Text exposed no tables"))?;
        tags.sort_unstable();
        if tags.len() > sfnt::MAX_TABLES || tags.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(source_error(path, "invalid Core Text table directory"));
        }
        Ok(tags
            .into_iter()
            .map(|tag| crate::TableDirectoryEntry {
                tag: tag.to_be_bytes(),
                length: None,
            })
            .collect())
    }

    pub(crate) fn has_table(&self, tag: &[u8; 4], control: &dyn Checkpoint) -> Result<bool, Error> {
        let wanted = u32::from_be_bytes(*tag);
        Ok(table_tags(&self.font, Some(control), Stage::Load)?
            .is_some_and(|tags| tags.contains(&wanted)))
    }

    pub(crate) fn table_len(
        &self,
        tag: &[u8; 4],
        control: &dyn Checkpoint,
    ) -> Result<Option<usize>, Error> {
        let data = read_table(
            &self.font,
            u32::from_be_bytes(*tag),
            Some(control),
            Stage::Load,
        )?;
        Ok(data.map(|d| d.len()))
    }

    pub(crate) fn read_table_bounded(
        &self,
        tag: &[u8; 4],
        max_bytes: usize,
        control: &dyn Checkpoint,
    ) -> Result<Option<Vec<u8>>, Error> {
        if !self.has_table(tag, control)? {
            return Ok(None);
        }
        let tag_u32 = u32::from_be_bytes(*tag);
        if tag_u32 == GLYF
            && let Some(min_glyf) =
                self.estimate_glyf_min_bytes_via_coretext(Some(control), Stage::Load)?
        {
            check_limit(ResourceKind::SystemTableBytes, min_glyf, max_bytes)?;
        } else if matches!(tag_u32, CBDT | EBDT) {
            let loc_tag = if tag_u32 == CBDT { CBLC } else { EBLC };
            if let Some(loc_data) = read_table(&self.font, loc_tag, Some(control), Stage::Load)?
                && let Some(min_data) =
                    crate::materialize::bitmap::estimate_eblc_cbdt_min_data_bytes(
                        table_bytes(&loc_data),
                        crate::BitmapStrikeFilter::All,
                        control,
                        Stage::Load,
                    )?
            {
                check_limit(ResourceKind::SystemTableBytes, min_data, max_bytes)?;
            }
        }
        let Some(data) = read_table(&self.font, tag_u32, Some(control), Stage::Load)? else {
            return Ok(None);
        };
        let bytes = table_bytes(&data);
        check_limit(ResourceKind::SystemTableBytes, bytes.len(), max_bytes)?;
        let mut out = Vec::new();
        out.try_reserve_exact(bytes.len())
            .map_err(|err| source_error(self.diagnostic_path(), err))?;
        out.extend_from_slice(bytes);
        Ok(Some(out))
    }

    fn estimate_glyf_min_bytes_via_coretext(
        &self,
        control: Option<&dyn Checkpoint>,
        stage: Stage,
    ) -> Result<Option<usize>, Error> {
        let Some(head) = read_table(&self.font, HEAD, control, stage)? else {
            return Ok(None);
        };
        let Some(maxp) = read_table(&self.font, MAXP, control, stage)? else {
            return Ok(None);
        };
        let Some(loca) = read_table(&self.font, LOCA, control, stage)? else {
            return Ok(None);
        };
        Ok(crate::sfnt::estimate_glyf_min_bytes(
            table_bytes(&head),
            table_bytes(&maxp),
            table_bytes(&loca),
        ))
    }

    pub(crate) fn read_table_range(
        &self,
        tag: &[u8; 4],
        offset: u32,
        len: usize,
        control: &dyn Checkpoint,
    ) -> Result<Option<Vec<u8>>, Error> {
        let Some(data) = read_table(
            &self.font,
            u32::from_be_bytes(*tag),
            Some(control),
            Stage::Load,
        )?
        else {
            return Ok(None);
        };
        let bytes = table_bytes(&data);
        let start =
            usize::try_from(offset).map_err(|_| Error::InvalidQuery("table offset overflow"))?;
        let end = start
            .checked_add(len)
            .ok_or(Error::InvalidQuery("table range overflow"))?;
        let Some(slice) = bytes.get(start..end) else {
            return Err(Error::InvalidQuery(
                "requested table range exceeds table length",
            ));
        };
        let mut out = Vec::new();
        out.try_reserve_exact(slice.len())
            .map_err(|err| source_error(self.diagnostic_path(), err))?;
        out.extend_from_slice(slice);
        Ok(Some(out))
    }

    pub(crate) fn table_prefix(
        &self,
        tag: &[u8; 4],
        limit: usize,
        control: &dyn Checkpoint,
    ) -> Result<Vec<u8>, Error> {
        let data = read_table(
            &self.font,
            u32::from_be_bytes(*tag),
            Some(control),
            Stage::Load,
        )?;
        let bytes = data.as_deref().map(table_bytes).unwrap_or_default();
        Ok(bytes[..limit.min(bytes.len())].to_vec())
    }

    pub(crate) fn location_metadata(
        &self,
        limits: &FontLimits,
        control: &dyn Checkpoint,
    ) -> Result<FaceMetadata, Error> {
        let names = self.table_prefix(b"name", limits.max_metadata_bytes, control)?;
        let (families, _) =
            crate::names::read(&names, 0, limits.max_metadata_bytes, control, Stage::Query)?;
        let head = self.table_prefix(b"head", 54, control)?;
        let os2_bytes = self.table_prefix(b"OS/2", 100, control)?;
        let os2 = crate::sfnt::parse_os2(&os2_bytes);
        let post = crate::sfnt::parse_post_header(&self.table_prefix(b"post", 32, control)?);
        let axes = self.table_prefix(b"fvar", super::MAX_FVAR_TABLE_BYTES, control)?;
        let mut style = os2.map(|m| m.style).unwrap_or_default();
        if style == Style::Normal && post.is_some_and(|(angle, _)| angle != 0.0) {
            style = Style::Italic;
        }
        let monospaced = post.is_some_and(|(_, mono)| mono);
        let color_tables = crate::face::ColorTableFlags::from_table_tags(
            table_tags(&self.font, Some(control), Stage::Query)?
                .unwrap_or_default()
                .into_iter()
                .map(u32::to_be_bytes),
        );
        Ok(FaceMetadata {
            families,
            post_script_name: Some(self.post_script_name.clone()),
            weight: os2.map(|m| m.weight).unwrap_or_default(),
            stretch: os2.map(|m| m.width).unwrap_or_default(),
            style,
            monospaced,
            classification: crate::coverage::classify_lightweight(
                (!head.is_empty()).then_some(head.as_slice()),
                (!os2_bytes.is_empty()).then_some(os2_bytes.as_slice()),
                monospaced,
            ),
            color_tables,
            variation_axes: crate::sfnt::FvarTable::parse(&axes)
                .map(crate::face::parse_fvar_table_axes)
                .unwrap_or_default(),
        })
    }

    /// Rebuilds this face at index zero under `filter` and `bitmap_strikes`.
    ///
    /// Whenever `self.path` is readable on disk and matches this face's `head` + PostScript
    /// identity, streams kept tables (and pruned bitmap strikes) straight from disk via
    /// [`crate::io_pool::OpenFilePool`] `pread` without ever invoking `CTFontCopyTable` on
    /// multi-megabyte tables such as `sbix`. Falls back cleanly to `CTFontCopyTable` (still
    /// applying `filter` and `bitmap_strikes`) on pathless or sandboxed (`PermissionDenied`)
    /// handles.
    pub(crate) fn snapshot_with_options(
        &self,
        filter: &crate::TableSnapshotFilter,
        bitmap_strikes: crate::BitmapStrikeFilter,
        disk_pool: Option<(
            &crate::io_pool::OpenFilePool,
            usize,
            Option<crate::source::FileStamp>,
        )>,
        budget: FontByteBudget,
        control: &dyn Checkpoint,
    ) -> Result<Vec<u8>, Error> {
        let path = self.diagnostic_path();
        if let Some(disk_path) = self.path.as_deref() {
            let transient_pool;
            let (pool, max_open_files, expected_stamp) = match disk_pool {
                Some((pool, max_open, stamp)) => (pool, max_open, stamp),
                None => {
                    transient_pool = crate::io_pool::OpenFilePool::new();
                    (&transient_pool, 0usize, None)
                }
            };
            if let Some(stamp) = expected_stamp.or_else(|| crate::source::FileStamp::of(disk_path))
                && let Some((file, directory)) = crate::materialize::try_coretext_disk_directory(
                    self,
                    disk_path,
                    stamp,
                    pool,
                    max_open_files,
                    control,
                )?
            {
                let assembled = crate::materialize::assemble_from_pooled_file(
                    file.clone(),
                    directory,
                    disk_path,
                    filter,
                    bitmap_strikes,
                    budget,
                    control,
                    #[cfg(feature = "system-scan")]
                    None,
                )?;
                if !file.verify_open_stamp() {
                    pool.evict_entry(disk_path, stamp);
                    return Err(source_changed(disk_path, "font changed while reading"));
                }
                return Ok(assembled);
            }
        }

        // Sandboxed (PermissionDenied) or pathless Core Text handle fallback.
        let mut tags = table_tags(&self.font, Some(control), Stage::Repackage)?
            .ok_or_else(|| source_error(path, "Core Text exposed no tables"))?;
        tags.sort_unstable();
        if tags.len() > sfnt::MAX_TABLES
            || tags.windows(2).any(|pair| pair[0] == pair[1])
            || tags.contains(&HVGL)
        {
            return Err(source_error(path, "invalid Core Text table directory"));
        }
        filter.validate(|tag| tags.binary_search(&u32::from_be_bytes(*tag)).is_ok())?;
        tags.retain(|tag| filter.retains(&tag.to_be_bytes()));
        let count = snapshot_table_count(&tags)?;
        let header_and_dir = sfnt::HEADER_LEN + count * sfnt::TABLE_RECORD_LEN;
        budget.check(header_and_dir as u64)?;
        if bitmap_strikes.is_all() {
            check_disk_snapshot_budget(&self.font, self.path.as_deref(), &tags, budget, control)?;
        } else {
            let non_bitmap_tags: Vec<u32> = tags
                .iter()
                .copied()
                .filter(|tag| !matches!(*tag, SBIX | CBLC | CBDT | EBLC | EBDT))
                .collect();
            check_disk_snapshot_budget(
                &self.font,
                self.path.as_deref(),
                &non_bitmap_tags,
                budget,
                control,
            )?;
        }
        tags.sort_unstable_by_key(|&tag| (is_large_artwork_or_outline_table(tag), tag));
        enum HeldTable {
            Cf(CFRetained<CFData>),
            Owned(Vec<u8>),
        }
        impl HeldTable {
            fn bytes(&self) -> &[u8] {
                match self {
                    Self::Cf(data) => table_bytes(data),
                    Self::Owned(bytes) => bytes.as_slice(),
                }
            }
        }
        let mut held: Vec<(u32, HeldTable)> = Vec::with_capacity(count);
        let mut size = header_and_dir;
        let has_cbdt_pair = tags.contains(&CBLC) && tags.contains(&CBDT);
        let has_ebdt_pair = tags.contains(&EBLC) && tags.contains(&EBDT);

        for tag in tags {
            // Preflight single-table budget BEFORE invoking `CTFontCopyTable` on multi-megabyte
            // `glyf` or `CBDT`/`EBDT` tables on pathless/sandboxed Core Text handles.
            if tag == GLYF {
                let held_bytes = |wanted: u32| {
                    held.iter()
                        .find(|(t, _)| *t == wanted)
                        .map(|(_, entry)| entry.bytes())
                };
                let min_glyf = match (held_bytes(HEAD), held_bytes(MAXP), held_bytes(LOCA)) {
                    (Some(head), Some(maxp), Some(loca)) => {
                        crate::sfnt::estimate_glyf_min_bytes(head, maxp, loca)
                    }
                    _ => {
                        self.estimate_glyf_min_bytes_via_coretext(Some(control), Stage::Repackage)?
                    }
                };
                if let Some(min_glyf) = min_glyf {
                    let projected = checked_add_padded(size, min_glyf, path)?;
                    budget.check(projected as u64)?;
                }
            } else if matches!(tag, CBDT | EBDT) {
                let loc_tag = if tag == CBDT { CBLC } else { EBLC };
                let paired = (tag == CBDT && has_cbdt_pair) || (tag == EBDT && has_ebdt_pair);
                // When unpaired (e.g. Custom filter kept `CBDT`/`EBDT` without `CBLC`/`EBLC`),
                // strike pruning will not run on this table, so estimate the full raw minimum.
                let preflight_filter = if paired {
                    bitmap_strikes
                } else {
                    crate::BitmapStrikeFilter::All
                };
                let min_data =
                    if let Some((_, loc_entry)) = held.iter().find(|(t, _)| *t == loc_tag) {
                        crate::materialize::bitmap::estimate_eblc_cbdt_min_data_bytes(
                            loc_entry.bytes(),
                            preflight_filter,
                            control,
                            Stage::Repackage,
                        )?
                    } else if let Some(loc_data) =
                        read_table(&self.font, loc_tag, Some(control), Stage::Repackage)?
                    {
                        crate::materialize::bitmap::estimate_eblc_cbdt_min_data_bytes(
                            table_bytes(&loc_data),
                            preflight_filter,
                            control,
                            Stage::Repackage,
                        )?
                    } else {
                        None
                    };
                if let Some(min_data) = min_data {
                    let projected = checked_add_padded(size, min_data, path)?;
                    budget.check(projected as u64)?;
                }
            }

            let data = read_table(&self.font, tag, Some(control), Stage::Repackage)?
                .ok_or_else(|| source_error(path, "missing advertised Core Text table"))?;

            // Defer charging `CBLC`/`EBLC` raw bytes when strike pruning is active and its paired
            // `CBDT`/`EBDT` is also retained, so a multi-strike location table is budgeted at its
            // pruned length (while rejecting oversized unprunable tables immediately).
            if !bitmap_strikes.is_all()
                && ((tag == CBLC && has_cbdt_pair) || (tag == EBLC && has_ebdt_pair))
            {
                let loc_len = table_bytes(&data).len();
                if loc_len > crate::materialize::bitmap::MAX_CBLC_TABLE_BYTES {
                    let projected = checked_add_padded(size, loc_len, path)?;
                    budget.check(projected as u64)?;
                }
                held.push((tag, HeldTable::Cf(data)));
                continue;
            }

            if !bitmap_strikes.is_all()
                && ((tag == CBDT && has_cbdt_pair) || (tag == EBDT && has_ebdt_pair))
            {
                let loc_tag = if tag == CBDT { CBLC } else { EBLC };
                let Some(loc_idx) = held.iter().position(|(t, _)| *t == loc_tag) else {
                    return Err(source_error(path, "missing paired Core Text bitmap index"));
                };
                let data_slice = table_bytes(&data);
                let pruned = if data_slice.len() >= 4
                    && let Ok(data_len_u32) = u32::try_from(data_slice.len())
                {
                    match crate::materialize::bitmap::plan_eblc_cbdt_prune(
                        held[loc_idx].1.bytes(),
                        [data_slice[0], data_slice[1], data_slice[2], data_slice[3]],
                        data_len_u32,
                        bitmap_strikes,
                        budget,
                        control,
                    )? {
                        crate::materialize::bitmap::BitmapPairPlan::Pruned {
                            loc_bytes,
                            data_plan,
                        } => Some((loc_bytes, data_plan)),
                        crate::materialize::bitmap::BitmapPairPlan::KeepOriginal => None,
                    }
                } else {
                    None
                };
                if let Some((loc_bytes, data_plan)) = pruned {
                    let size_with_loc = checked_add_padded(size, loc_bytes.len(), path)?;
                    budget.check(size_with_loc as u64)?;
                    let projected = checked_add_padded(size_with_loc, data_plan.total_len, path)?;
                    budget.check(projected as u64)?;
                    let pruned_data = data_plan.materialize_from_slice(
                        data_slice,
                        size_with_loc,
                        budget,
                        control,
                    )?;
                    held[loc_idx].1 = HeldTable::Owned(loc_bytes);
                    held.push((tag, HeldTable::Owned(pruned_data)));
                    size = projected;
                } else {
                    let raw_loc_len = held[loc_idx].1.bytes().len();
                    size = checked_add_padded(size, raw_loc_len, path)?;
                    size = checked_add_padded(size, data_slice.len(), path)?;
                    budget.check(size as u64)?;
                    held.push((tag, HeldTable::Cf(data)));
                }
                continue;
            }

            if !bitmap_strikes.is_all() && tag == SBIX {
                let slice = table_bytes(&data);
                let plan = if let Ok(len_u32) = u32::try_from(slice.len()) {
                    match crate::materialize::bitmap::plan_sbix_prune(
                        len_u32,
                        bitmap_strikes,
                        control,
                        |off, dest| {
                            let start = off as usize;
                            let end = start
                                .checked_add(dest.len())
                                .ok_or_else(|| source_error(path, "sbix slice overflow"))?;
                            let src = slice.get(start..end).ok_or_else(|| {
                                source_error(path, "sbix slice outside Core Text table")
                            })?;
                            dest.copy_from_slice(src);
                            Ok(())
                        },
                    )? {
                        crate::materialize::bitmap::SbixPlan::Pruned(plan) => Some(plan),
                        crate::materialize::bitmap::SbixPlan::KeepOriginal => None,
                    }
                } else {
                    None
                };
                if let Some(plan) = plan {
                    let projected = checked_add_padded(size, plan.total_len, path)?;
                    budget.check(projected as u64)?;
                    let pruned = plan.materialize_from_slice(slice, size, budget, control)?;
                    size = projected;
                    held.push((tag, HeldTable::Owned(pruned)));
                } else {
                    size = checked_add_padded(size, slice.len(), path)?;
                    budget.check(size as u64)?;
                    held.push((tag, HeldTable::Cf(data)));
                }
                continue;
            }

            size = checked_add_padded(size, table_bytes(&data).len(), path)?;
            budget.check(size as u64)?;
            held.push((tag, HeldTable::Cf(data)));
        }
        sfnt::from_tables(
            held.iter().map(|(tag, data)| (*tag, data.bytes())),
            budget,
            control,
            path,
        )
    }

    /// Returns the largest outline table available in the retained face, preferring the disk
    /// SFNT directory when readable to avoid copying large `glyf`/`CFF ` tables via Core Text.
    pub(crate) fn largest_outline(
        &self,
        control: &dyn Checkpoint,
    ) -> Result<Option<(crate::sfnt::Tag, usize)>, Error> {
        if let Some(disk_path) = self.path.as_deref()
            && let Some(stamp) = crate::source::FileStamp::of(disk_path)
        {
            let pool = crate::io_pool::OpenFilePool::new();
            if let Some((_file, directory)) = crate::materialize::try_coretext_disk_directory(
                self, disk_path, stamp, &pool, 0, control,
            )? {
                let mut largest = None;
                for tag in [b"glyf", b"CFF ", b"CFF2"] {
                    if let Some(&(_, length)) = directory.get(tag)
                        && length > 0
                        && largest.is_none_or(|(_, previous)| length > previous)
                    {
                        largest = Some((crate::sfnt::Tag::new(tag), length));
                    }
                }
                return Ok(largest);
            }
        }
        let mut largest = None;
        for raw in [b"glyf", b"CFF ", b"CFF2"] {
            if let Some(length) = self.table_len(raw, control)?
                && length > 0
                && largest.is_none_or(|(_, previous)| length > previous)
            {
                largest = Some((crate::sfnt::Tag::new(raw), length));
            }
        }
        Ok(largest)
    }

    /// Repackages this selection at index zero, preferring pooled disk `pread` when readable.
    #[cfg(test)]
    pub(crate) fn snapshot(
        &self,
        budget: FontByteBudget,
        control: &dyn Checkpoint,
    ) -> Result<Vec<u8>, Error> {
        self.snapshot_with_options(
            &crate::TableSnapshotFilter::All,
            crate::BitmapStrikeFilter::All,
            None,
            budget,
            control,
        )
    }

    #[cfg(test)]
    pub(crate) fn covers_cluster(&self, request: GlyphFallback<'_>) -> bool {
        coverage::check(&self.font, Some(request), false, None, Stage::Fallback).unwrap_or(false)
    }

    /// Applies the shared suitability policy to the selected face's small tables.
    pub(crate) fn implicit_eligible(&self, fallback: Option<GlyphFallback<'_>>) -> bool {
        self.check_eligibility_at(fallback, true, None, Stage::Query)
            .unwrap_or(false)
    }

    pub(crate) fn check_eligibility(
        &self,
        fallback: Option<GlyphFallback<'_>>,
        implicit: bool,
        control: &dyn Checkpoint,
    ) -> Result<bool, Error> {
        let stage = if fallback.is_some() {
            Stage::Fallback
        } else {
            Stage::Admission
        };
        self.check_eligibility_at(fallback, implicit, Some(control), stage)
    }

    fn check_eligibility_at(
        &self,
        fallback: Option<GlyphFallback<'_>>,
        implicit: bool,
        control: Option<&dyn Checkpoint>,
        stage: Stage,
    ) -> Result<bool, Error> {
        checkpoint(control, stage)?;
        let eligible = coverage::check(&self.font, fallback, implicit, control, stage)?;
        checkpoint(control, stage)?;
        Ok(eligible)
    }

    /// Proves that already admitted bytes describe this selected physical face.
    /// Collections may supply a nonzero index; only new snapshots use index zero.
    pub(crate) fn matches_data(
        &self,
        data: &[u8],
        index: u32,
        control: &dyn Checkpoint,
    ) -> Result<bool, Error> {
        self.matches_data_at(data, index, control, Stage::Admission)
    }

    /// Lightweight identity proof for pruned or bitmap-strike-compacted standalone snapshots:
    /// checks only compact core tables (`head`, `hhea`, `maxp`, `name`, `OS/2`, `cmap`, `hmtx`)
    /// so reusing a cached pruned face never triggers `CTFontCopyTable` on giant artwork/outline
    /// tables such as `sbix` or `glyf`.
    pub(crate) fn matches_pruned_data(
        &self,
        data: &[u8],
        index: u32,
        control: &dyn Checkpoint,
    ) -> Result<bool, Error> {
        let stage = Stage::Admission;
        control.check(stage)?;
        let Ok(source) = crate::sfnt::RawFace::parse(data, index) else {
            return Ok(false);
        };
        if !source
            .table(&NAME.to_be_bytes())
            .is_some_and(|table| has_post_script_name(table, &self.post_script_name))
        {
            return Ok(false);
        }
        let path = self.diagnostic_path();
        const IDENTITY_TAGS: [u32; 7] = [
            u32::from_be_bytes(*b"head"),
            u32::from_be_bytes(*b"hhea"),
            u32::from_be_bytes(*b"maxp"),
            NAME,
            u32::from_be_bytes(*b"OS/2"),
            u32::from_be_bytes(*b"cmap"),
            u32::from_be_bytes(*b"hmtx"),
        ];
        for tag in IDENTITY_TAGS {
            let Some(source_table) = source.table(&tag.to_be_bytes()) else {
                continue;
            };
            let native_table = read_table(&self.font, tag, Some(control), stage)?
                .ok_or_else(|| source_error(path, "Core Text omitted an advertised font table"))?;
            if !table_matches_snapshot(tag, table_bytes(&native_table), source_table) {
                return Ok(false);
            }
        }
        control.check(stage)?;
        Ok(true)
    }

    fn matches_data_at(
        &self,
        data: &[u8],
        index: u32,
        control: &dyn Checkpoint,
        stage: Stage,
    ) -> Result<bool, Error> {
        control.check(stage)?;
        let Ok(source) = crate::sfnt::RawFace::parse(data, index) else {
            return Ok(false);
        };
        if !source
            .table(&NAME.to_be_bytes())
            .is_some_and(|table| has_post_script_name(table, &self.post_script_name))
        {
            return Ok(false);
        }
        let source_count = source
            .table_records()
            .iter()
            .filter(|record| u32::from_be_bytes(record.tag().to_be_bytes()) != DSIG)
            .count();
        let path = self.diagnostic_path();
        let tags = table_tags(&self.font, Some(control), stage)?
            .ok_or_else(|| source_error(path, "selected Core Text face exposes no tables"))?;
        if tags.contains(&HVGL) || tags.iter().filter(|&&tag| tag != DSIG).count() != source_count {
            return Ok(false);
        }
        for tag in tags.into_iter().filter(|&tag| tag != DSIG) {
            let Some(source_table) = source.table(&tag.to_be_bytes()) else {
                return Ok(false);
            };
            // Compare one retained table at a time, without a second SFNT allocation.
            let native_table = read_table(&self.font, tag, Some(control), stage)?
                .ok_or_else(|| source_error(path, "Core Text omitted an advertised font table"))?;
            if !table_matches_snapshot(tag, table_bytes(&native_table), source_table) {
                return Ok(false);
            }
        }
        control.check(stage)?;
        Ok(true)
    }

    /// Checks metadata against admitted bytes, using their actual collection index.
    /// The registry, which knows whether the data was rebuilt, owns the index-zero check.
    pub(crate) fn validate(&self, face: &ResolvedFace) -> Result<(), Error> {
        if !matches_post_script_name(face, &self.post_script_name)
            || !matches_family(face, &self.family)
        {
            return Err(source_changed(
                self.diagnostic_path(),
                "font properties changed after Core Text lookup",
            ));
        }
        Ok(())
    }
}

/// Tries the retained native origin first, then the ordered Core Text cascade.
///
/// `accept` owns admission and may return `Ok(None)` to reject one candidate and
/// continue. Its errors, including cancellation and resource limits, stop the
/// cascade and are returned unchanged. No system font directory is enumerated.
pub(crate) fn fallback_candidates<T>(
    request: GlyphFallback<'_>,
    base: Option<&FaceMetadata>,
    origin: Option<&NativeFace>,
    hant_region: Option<&str>,
    display_density: DisplayDensity,
    control: &dyn Checkpoint,
    accept: &mut dyn FnMut(NativeFace) -> Result<Option<T>, Error>,
) -> Result<Option<T>, Error> {
    let stage = Stage::Fallback;
    control.check(stage)?;
    if request.text.is_empty() {
        return Ok(None);
    }
    let control = Some(control);
    let style = request.style(base);
    let language = request.language.map(CFString::from_str);
    let default_base;
    let base_font = if let Some(origin) = origin {
        &origin.font
    } else {
        default_base = cascade_base_font(request, style, hant_region, display_density, control)?;
        &default_base
    };
    let mut seen = HashSet::new();
    let mut consider = |candidate: NativeFace| {
        checkpoint(control, stage)?;
        if seen.insert(CascadeAttempt::from(&candidate)) {
            accept(candidate)
        } else {
            Ok(None)
        }
    };
    checkpoint(control, stage)?;
    let font = fallback_from_font(base_font, request.text, language.as_deref());
    let direct =
        NativeFace::from_font(font.clone(), None, MatchingAxes::default(), control, stage)?;
    // Refine a static native result within its actual family when CSS calls for
    // another style. Keep the native result as an alternative, including when
    // it is the only covering face or Core Text selected a variable instance.
    if direct
        .as_ref()
        .is_none_or(|face| face.variations.is_empty())
        && let Some(family) = query::fallback_family(&font, style, direct.is_none())
        && let Some(selected) = query::match_family(
            false,
            &family,
            style,
            &[],
            None,
            FontLimits::default().max_metadata_bytes,
            &mut 0,
            control,
            stage,
            &mut consider,
        )?
    {
        return Ok(Some(selected));
    }
    if let Some(candidate) = direct
        && let Some(selected) = consider(candidate)?
    {
        return Ok(Some(selected));
    }

    checkpoint(control, stage)?;
    let languages = language
        .as_deref()
        .map(|language| CFArray::from_objects(&[language]));
    // SAFETY: A supplied language list contains only retained CFString objects.
    let Some(cascade) = (unsafe {
        base_font
            .default_cascade_list_for_languages(languages.as_deref().map(|list| list.as_opaque()))
    }) else {
        checkpoint(control, stage)?;
        return Ok(None);
    };
    checkpoint(control, stage)?;
    // Core Text documents this result as an array of CTFontDescriptorRef values.
    // The typed view lets CFArray retain each descriptor before its next iteration.
    let cascade: CFRetained<CFArray<CTFontDescriptor>> =
        unsafe { CFRetained::cast_unchecked(cascade) };
    for index in 0..cascade.len() {
        checkpoint(control, stage)?;
        let Some(descriptor) = cascade.get(index) else {
            continue;
        };
        let Some(font) = query::font_from_descriptor(&descriptor, control, stage)? else {
            continue;
        };
        let Some(candidate) = NativeFace::from_font(
            font,
            Some(&descriptor),
            MatchingAxes::default(),
            control,
            stage,
        )?
        else {
            continue;
        };
        if let Some(selected) = consider(candidate)? {
            return Ok(Some(selected));
        }
    }
    checkpoint(control, stage)?;
    Ok(None)
}

#[derive(PartialEq, Eq, Hash)]
enum CascadeAttempt {
    File(PathBuf, String, Vec<([u8; 4], u32)>),
    TableOnly(NativeFace),
}

impl From<&NativeFace> for CascadeAttempt {
    fn from(face: &NativeFace) -> Self {
        // A registered file URL and physical SFNT name identify duplicate cascade
        // entries across Core Text point sizes. The registry verifies the bytes.
        match &face.path {
            Some(path) => Self::File(
                path.clone(),
                face.post_script_name.clone(),
                face.variations.iter().map(variation_key).collect(),
            ),
            None => Self::TableOnly(face.clone()),
        }
    }
}

fn cascade_base_font(
    request: GlyphFallback<'_>,
    style: (Weight, Stretch, Style),
    hant_region: Option<&str>,
    display_density: DisplayDensity,
    control: Option<&dyn Checkpoint>,
) -> Result<CFRetained<CTFont>, Error> {
    let generic = requested_generic(request.font).unwrap_or(GenericFamily::SansSerif);
    if generic == GenericFamily::SystemUi
        && let Some(face) = query::system_ui(style, request.language, control)?
    {
        return Ok(face.font);
    }
    for family in family_names(
        &FamilyName::Generic(generic),
        request.language,
        hant_region,
        display_density,
    ) {
        if family == "system-ui" {
            if let Some(face) = query::system_ui(style, request.language, control)? {
                return Ok(face.font);
            }
            continue;
        }
        if let Some(face) = query::match_family(
            false,
            family,
            style,
            &[],
            None,
            FontLimits::default().max_metadata_bytes,
            &mut 0,
            control,
            Stage::Fallback,
            |face| Ok(Some(face)),
        )? {
            return Ok(face.font);
        }
    }
    let fallback_name = match generic {
        GenericFamily::Serif => "Times",
        GenericFamily::Monospace => "Menlo",
        _ => "Helvetica",
    };
    let name = CFString::from_str(fallback_name);
    // SAFETY: The name is live and a null matrix requests identity.
    Ok(unsafe { CTFont::with_name_and_options(&name, 0.0, ptr::null(), LOCAL_FONT_OPTIONS) })
}

/// Resolve a caller-owned base to a native handle only after proving table identity.
/// The registry can cache this result by physical source and face index.
pub(crate) fn registered_base(
    base: &ResolvedFace,
    control: &dyn Checkpoint,
) -> Result<Option<NativeFace>, Error> {
    let stage = Stage::Fallback;
    control.check(stage)?;
    let Some(font) = base
        .metadata()
        .post_script_name
        .as_deref()
        .and_then(registered_base_font)
    else {
        return Ok(None);
    };
    let Some(candidate) =
        NativeFace::from_font(font, None, MatchingAxes::default(), Some(control), stage)?
    else {
        return Ok(None);
    };
    // A caller's subset or replacement may share the registered PostScript name.
    Ok(candidate
        .matches_data_at(base.bytes(), base.face_index(), control, stage)?
        .then_some(candidate))
}

fn registered_base_font(post_script_name: &str) -> Option<CFRetained<CTFont>> {
    if post_script_name.is_empty() || post_script_name.starts_with('.') {
        return None;
    }
    let name = CFString::from_str(post_script_name);
    // SAFETY: The retained name is live and a null matrix requests identity.
    let font =
        unsafe { CTFont::with_name_and_options(&name, 0.0, ptr::null(), LOCAL_FONT_OPTIONS) };
    // CTFontCreateWithName may substitute an unknown name. Check the result's identity.
    // SAFETY: The retained font is live; the accessor returns an owned string.
    let actual_name = unsafe { font.post_script_name() };
    (actual_name.to_string() == post_script_name).then_some(font)
}

fn font_path(font: &CTFont) -> Option<PathBuf> {
    // SAFETY: Core Text defines this attribute as a CFURL; downcast checks its type.
    // Converting its URL to a path does not access or canonicalize the source file.
    let url = unsafe { font.attribute(kCTFontURLAttribute) }?
        .downcast::<CFURL>()
        .ok()?;
    if !url.scheme()?.to_string().eq_ignore_ascii_case("file")
        || url.host_name().is_some_and(|host| {
            let host = host.to_string();
            !host.is_empty() && !host.eq_ignore_ascii_case("localhost")
        })
    {
        return None;
    }
    url.file_system_path(CFURLPathStyle::CFURLPOSIXPathStyle)
        .map(|path| PathBuf::from(path.to_string()))
        .filter(|path| path.is_absolute())
}

fn table_matches_snapshot(tag: u32, native: &[u8], source: &[u8]) -> bool {
    native == source
        || (tag == HEAD
            && native.len() == source.len()
            && native.len() >= 12
            // Only head.checkSumAdjustment changes when repackaging an SFNT.
            && native[..8] == source[..8]
            && native[12..] == source[12..])
}

fn snapshot_table_count(tags: &[u32]) -> Result<usize, Error> {
    let count = tags.iter().filter(|&&tag| tag != DSIG).count();
    check_limit(ResourceKind::FontTables, count, sfnt::MAX_TABLES)?;
    Ok(count)
}

fn checked_add_padded(size: usize, len: usize, path: &Path) -> Result<usize, Error> {
    len.checked_add(3)
        .and_then(|padded| size.checked_add(padded & !3))
        .ok_or_else(|| source_error(path, "Core Text table size overflow"))
}

fn is_large_artwork_or_outline_table(tag: u32) -> bool {
    matches!(
        &tag.to_be_bytes(),
        b"sbix" | b"CBDT" | b"EBDT" | b"SVG " | b"glyf" | b"CFF " | b"CFF2" | b"gvar"
    )
}

fn check_disk_snapshot_budget(
    font: &CTFont,
    disk_path: Option<&Path>,
    retained_tags: &[u32],
    budget: FontByteBudget,
    control: &dyn Checkpoint,
) -> Result<(), Error> {
    let Some(path) = disk_path else {
        return Ok(());
    };
    let Ok((mut file, file_len)) = crate::source::open_font_file(path) else {
        return Ok(());
    };
    let Some(head_data) = read_table(font, HEAD, Some(control), Stage::Repackage)? else {
        return Ok(());
    };
    if let Some(projected) = crate::sfnt::projected_disk_face_bytes(
        &mut file,
        file_len,
        table_bytes(&head_data),
        retained_tags,
        control,
        Stage::Repackage,
    )? {
        budget.check(projected as u64)?;
    }
    Ok(())
}

fn checkpoint(control: Option<&dyn Checkpoint>, stage: Stage) -> Result<(), Error> {
    if let Some(control) = control {
        control.check(stage)?;
    }
    Ok(())
}

fn table_tags(
    font: &CTFont,
    control: Option<&dyn Checkpoint>,
    stage: Stage,
) -> Result<Option<Vec<u32>>, Error> {
    checkpoint(control, stage)?;
    // SAFETY: The live font returns an owned array of unboxed tags.
    let tags = unsafe { font.available_tables(CTFontTableOptions::NoOptions) };
    checkpoint(control, stage)?;
    let Some(tags) = tags else {
        return Ok(None);
    };
    let count = tags.count();
    check_limit(
        ResourceKind::FontTables,
        count as usize,
        usize::from(u16::MAX),
    )?;
    Ok((0..count)
        .map(|index| {
            // SAFETY: The index is in bounds. The integer slot is never dereferenced.
            u32::try_from(unsafe { tags.value_at_index(index) } as usize).ok()
        })
        .collect())
}

fn read_table(
    font: &CTFont,
    tag: u32,
    control: Option<&dyn Checkpoint>,
    stage: Stage,
) -> Result<Option<CFRetained<CFData>>, Error> {
    checkpoint(control, stage)?;
    // SAFETY: The font is live; Core Text returns immutable retained table data.
    let table = unsafe { font.table(tag, CTFontTableOptions::NoOptions) };
    checkpoint(control, stage)?;
    Ok(table)
}

fn read_tables<const N: usize>(
    font: &CTFont,
    tags: [&[u8; 4]; N],
    control: Option<&dyn Checkpoint>,
    stage: Stage,
) -> Result<[Option<CFRetained<CFData>>; N], Error> {
    let mut tables = [const { None }; N];
    for (slot, tag) in tables.iter_mut().zip(tags) {
        *slot = read_table(font, u32::from_be_bytes(*tag), control, stage)?;
    }
    Ok(tables)
}

fn table_bytes(table: &CFData) -> &[u8] {
    // SAFETY: This adapter only reads immutable data returned by Core Text.
    unsafe { table.as_bytes_unchecked() }
}

fn fallback_from_font(
    base: &CTFont,
    text: &str,
    language: Option<&CFString>,
) -> CFRetained<CTFont> {
    let text = CFString::from_str(text);
    let range = CFRange {
        location: 0,
        length: text.length(),
    };
    // SAFETY: The retained base and string are live and the range covers the complete
    // CFString in UTF-16 code units, including both halves of a surrogate pair.
    unsafe { CTFont::for_string_with_language(base, &text, range, language) }
}

fn is_last_resort(name: &str) -> bool {
    let name = name.trim_start_matches('.');
    name.eq_ignore_ascii_case("LastResort") || name.eq_ignore_ascii_case("Last Resort")
}

#[test]
fn snapshot_table_count_excludes_dsig_and_reports_the_limit() {
    use crate::budget::LimitExceeded;

    let limit = 4095;
    let mut tags: Vec<_> = (0..limit as u32).chain([DSIG]).collect();
    assert_eq!(snapshot_table_count(&tags).unwrap(), limit);
    tags.push(HEAD);
    let actual = limit + 1;
    assert_eq!(
        snapshot_table_count(&tags).unwrap_err().resource_limit(),
        Some(&LimitExceeded {
            resource: ResourceKind::FontTables,
            actual,
            limit,
        })
    );
}
