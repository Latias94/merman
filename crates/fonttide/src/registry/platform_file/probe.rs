//! Bounded table checks for DirectWrite and Fontconfig file candidates.

#[cfg(windows)]
use crate::sfnt::RawFace;
#[cfg(any(
    all(target_os = "linux", not(target_env = "ohos")),
    target_os = "freebsd"
))]
use crate::sfnt::name_id;
use crate::sfnt::{FvarTable, ParsedFace as Face};
#[cfg(windows)]
use sha2::{Digest, Sha256};
use std::io::Seek;
use std::path::Path;
#[cfg(windows)]
use std::{
    io::{Read, SeekFrom},
    os::windows::fs::MetadataExt,
};

use super::{Directory, OpenPlatformFont, Probe, be_u16, be_u32};
use crate::{
    budget::{FontLimits, ResourceKind, check_limit},
    control::{Checkpoint, Stage},
    coverage::cluster,
    error::{Error, io_error, source_changed, source_error},
    face::Variation,
    platform,
    query::GlyphFallback,
    registry::CandidateRequest,
};

impl OpenPlatformFont<'_> {
    pub(in crate::registry) fn rewind(&mut self) -> Result<(), Error> {
        self.file
            .rewind()
            .map_err(|error| io_error(self.path, error))
    }

    #[cfg(windows)]
    pub(in crate::registry) fn validate_dwrite_file_identity(
        &self,
        expected: &platform::PlatformFace,
    ) -> Result<(), Error> {
        if let Some(identity) = expected.dwrite_identity {
            self.control.check(Stage::Load)?;
            let metadata = self
                .file
                .metadata()
                .map_err(|error| io_error(self.path, error))?;
            if metadata.last_write_time() != identity.last_write_time || metadata.len() != self.len
            {
                return Err(source_changed(
                    self.path,
                    "font file metadata changed after DirectWrite lookup",
                ));
            }
        }
        Ok(())
    }

    pub(in crate::registry) fn probe(
        &mut self,
        expected: &platform::PlatformFace,
        index: u32,
        request: &CandidateRequest<'_>,
        limits: &FontLimits,
        scan_bytes: &mut usize,
    ) -> Result<Option<Vec<Variation>>, Error> {
        #[cfg(windows)]
        self.validate_dwrite_file_identity(expected)?;
        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd",
            target_os = "android"
        ))]
        if let Some(expected_stamp) = expected.expected_file_stamp {
            let current_stamp = crate::source::FileStamp::of_file(&self.file);
            if current_stamp != Some(expected_stamp) {
                return Err(source_changed(
                    self.path,
                    "font file changed after platform discovery",
                ));
            }
        }
        let mut probe = Probe::new(self, limits, scan_bytes);
        let Some(directory) = probe.directory(index)? else {
            return Ok(None);
        };
        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd"
        ))]
        if expected.post_script_alias_filter
            && let Some(ps_name) = expected.post_script_name.as_deref()
            && !probe.has_post_script_name(&directory, ps_name)?
        {
            return Ok(None);
        }
        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd"
        ))]
        if let Some(required) = &expected.required_uvs
            && !probe.has_variation_subtable(&directory, request.fallback, required)?
        {
            return Ok(None);
        }
        let Some(head) = probe.prefix(&directory, b"head", 54)? else {
            return Ok(None);
        };
        if request.implicit && crate::coverage::is_last_resort_head(&head) {
            return Ok(None);
        }
        let Some(hhea) = probe.prefix(&directory, b"hhea", 36)? else {
            return Ok(None);
        };
        let Some(maxp) = probe.prefix(&directory, b"maxp", 6)? else {
            return Ok(None);
        };
        let Ok(headers) = Face::from_raw_tables(&head, &hhea, &maxp, None, None, None, None) else {
            return Ok(None);
        };
        // A named bitmap or unsupported format can fall through to the next family.
        // Actual bounds errors after discovery are reported separately as source errors.
        let Some((offset, len)) = directory.entry(b"cmap") else {
            return Ok(None);
        };
        // Guard against speculative multi-hundred-MB cmap allocations on malformed fonts while
        // preserving candidate coverage/exclusion precedence for ordinary fonts when callers set
        // tight admission cmap caps.
        const MAX_PREFLIGHT_CMAP_BYTES: usize = 16 * 1024 * 1024;
        if len
            > limits
                .max_system_cmap_table_bytes
                .max(MAX_PREFLIGHT_CMAP_BYTES)
        {
            check_limit(
                ResourceKind::SystemCmapTableBytes,
                len,
                limits.max_system_cmap_table_bytes,
            )?;
        }
        let cmap = probe.read_vec(offset, len)?;
        let glyph_count = headers.number_of_glyphs();
        if !required_variation_matches(expected, Some(&cmap), glyph_count, request.fallback) {
            return Ok(None);
        }
        let os2 = if request.fallback.is_some() || request.implicit {
            // Include the full version-zero prefix used by legacy symbol fonts.
            probe.prefix(&directory, b"OS/2", 78)?
        } else {
            None
        };
        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd"
        ))]
        if !matches_symbol_page(expected, os2.as_deref()) {
            return Ok(None);
        }
        if request.implicit
            && !crate::coverage::allows_font_tables(
                &head,
                os2.as_deref(),
                &cmap,
                &maxp,
                request
                    .fallback
                    .map(|fallback| (fallback.text, fallback.rtl)),
            )
        {
            return Ok(None);
        }
        if let Some(fallback) = request.fallback {
            if !cluster::cmap_may_cover_with_os2(
                &cmap,
                os2.as_deref(),
                glyph_count,
                fallback.text,
                fallback.rtl,
                fallback.require_exact_variation,
            ) {
                return Ok(None);
            }
            let tags = cluster::SHAPING_TABLES;
            let cap = cluster::MAX_SHAPING_TABLE_BYTES;
            if cluster::needs_isolated_shaping_probe(fallback)
                && tags
                    .iter()
                    .all(|tag| directory.entry(tag).is_none_or(|(_, len)| len <= cap))
            {
                // A speculative shape uses bounded layout tables and no outlines.
                let layout = tags
                    .into_iter()
                    .map(|tag| probe.table(&directory, tag, cap))
                    .collect::<Result<Vec<_>, _>>()?;
                let mut tables = vec![
                    (b"head", head.as_slice()),
                    (b"maxp", maxp.as_slice()),
                    (b"cmap", cmap.as_slice()),
                ];
                if let Some(os2) = os2.as_deref() {
                    tables.push((b"OS/2", os2));
                }
                tables.extend(
                    tags.into_iter()
                        .zip(layout.iter())
                        .filter_map(|(tag, table)| table.as_deref().map(|table| (tag, table))),
                );
                if !cluster::may_shape_after_cmap(fallback, &tables) {
                    return Ok(None);
                }
            }
        }
        #[cfg(windows)]
        if let Some(identity) = expected.dwrite_identity {
            let mut digest = Sha256::new();
            for (tag, expected_len) in identity.metric_tables() {
                match (directory.entry(tag), expected_len) {
                    (None, None) => {}
                    (Some((offset, len)), Some(expected_len)) if len == expected_len => {
                        probe.hash_table(offset, len, &mut digest)?;
                    }
                    _ => return Err(dwrite_metrics_changed(probe.source.path)),
                }
            }
            if <[u8; 32]>::from(digest.finalize()) != identity.metrics_digest {
                return Err(dwrite_metrics_changed(probe.source.path));
            }
        }
        let fvar = if expected.has_variations() {
            probe.table(&directory, b"fvar", platform::MAX_FVAR_TABLE_BYTES)?
        } else {
            None
        };
        axes(
            expected,
            fvar.as_deref(),
            probe.source.path,
            probe.source.control,
        )
        .map(Some)
    }
}

#[cfg(windows)]
pub(in crate::registry) fn validate_dwrite_metrics(
    identity: platform::DwriteFileIdentity,
    face: &RawFace<'_>,
    path: &Path,
) -> Result<(), Error> {
    let mut digest = Sha256::new();
    for (tag, expected_len) in identity.metric_tables() {
        let table = face.table(tag);
        if table.map(<[u8]>::len) != expected_len {
            return Err(dwrite_metrics_changed(path));
        }
        digest.update(table.unwrap_or_default());
    }
    if <[u8; 32]>::from(digest.finalize()) != identity.metrics_digest {
        return Err(dwrite_metrics_changed(path));
    }
    Ok(())
}

#[cfg(windows)]
fn dwrite_metrics_changed(path: &Path) -> Error {
    source_changed(
        path,
        "font horizontal metrics changed after DirectWrite lookup",
    )
}

#[cfg(any(
    all(target_os = "linux", not(target_env = "ohos")),
    target_os = "freebsd"
))]
pub(in crate::registry) fn matches_fontconfig_coverage(
    expected: &platform::PlatformFace,
    face: &Face<'_>,
    request: &CandidateRequest<'_>,
) -> bool {
    matches_symbol_page(expected, face.table(b"OS/2"))
        && required_variation_matches(
            expected,
            face.table(b"cmap"),
            face.number_of_glyphs(),
            request.fallback,
        )
}

#[cfg(any(
    all(target_os = "linux", not(target_env = "ohos")),
    target_os = "freebsd"
))]
fn matches_symbol_page(expected: &platform::PlatformFace, os2: Option<&[u8]>) -> bool {
    expected.allowed_symbol_pages.is_none_or(|pages| {
        os2.and_then(crate::coverage::PlatformCmap::legacy_arabic_page)
            .is_some_and(|page| pages[page])
    })
}

fn required_variation_matches(
    expected: &platform::PlatformFace,
    mapping: Option<&[u8]>,
    glyph_count: u16,
    fallback: Option<GlyphFallback<'_>>,
) -> bool {
    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd"
    ))]
    if expected.required_uvs.is_some() || !expected.unmapped_uvs_marks.is_empty() {
        return mapping.zip(fallback).is_some_and(|(cmap, request)| {
            crate::coverage::PlatformCmap::parse(cmap, glyph_count).is_some_and(|cmap| {
                expected
                    .unmapped_uvs_marks
                    .iter()
                    .all(|&mark| !cmap.maps_directional(mark, request.rtl))
                    && expected.required_uvs.as_ref().is_none_or(|required| {
                        if required.is_empty() {
                            cluster::variation_sequences(request.text)
                                .any(cmap.maps_variation(request.rtl, true))
                        } else {
                            required
                                .iter()
                                .copied()
                                .all(cmap.maps_variation(request.rtl, false))
                        }
                    })
            })
        });
    }
    let _ = (expected, mapping, glyph_count, fallback);
    true
}

impl Probe<'_, '_> {
    #[cfg(windows)]
    fn hash_table(&mut self, offset: u64, len: usize, digest: &mut Sha256) -> Result<(), Error> {
        self.reserve_read(offset, len)?;
        let mut buffer = [0; 64 * 1024];
        let mut remaining = len;
        let file = &mut self.source.file;
        file.seek(SeekFrom::Start(offset))
            .map_err(|error| io_error(self.source.path, error))?;
        while remaining > 0 {
            self.source.control.check(Stage::Load)?;
            let count = remaining.min(buffer.len());
            file.read_exact(&mut buffer[..count])
                .map_err(|error| io_error(self.source.path, error))?;
            digest.update(&buffer[..count]);
            remaining -= count;
        }
        Ok(())
    }

    pub(crate) fn directory(&mut self, index: u32) -> Result<Option<Directory>, Error> {
        if self.source.len < 12 {
            return Ok(None);
        }
        let mut header = [0; 12];
        self.read(0, &mut header)?;
        let offset = if &header[..4] == b"ttcf" {
            let file_len = self.source.len;
            let face_offset = crate::sfnt::read_ttc_face_offset(&header, file_len, index, |pos| {
                let mut word = [0; 4];
                self.read(pos, &mut word)?;
                Ok(be_u32(&word))
            })
            .map_err(|err| match err {
                crate::sfnt::TtcError::Invalid(msg) => source_error(self.source.path, msg),
                crate::sfnt::TtcError::Reader(err) => err,
            })?;
            self.read(face_offset, &mut header)?;
            face_offset
        } else if index == 0 {
            0
        } else {
            return Err(source_error(
                self.source.path,
                "selected collection face is missing",
            ));
        };
        self.directory_from_header(offset, &header)
    }

    pub(crate) fn prefix(
        &mut self,
        directory: &Directory,
        tag: &[u8; 4],
        size: usize,
    ) -> Result<Option<Vec<u8>>, Error> {
        let Some((offset, len)) = directory.entry(tag) else {
            return Ok(None);
        };
        self.check_range(offset, len)?;
        self.read_vec(offset, size.min(len)).map(Some)
    }

    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd"
    ))]
    fn has_variation_subtable(
        &mut self,
        directory: &Directory,
        fallback: Option<GlyphFallback<'_>>,
        required: &[(char, char)],
    ) -> Result<bool, Error> {
        let Some(request) = fallback else {
            return Ok(false);
        };
        let Some((offset, len)) = directory.entry(b"cmap") else {
            return Ok(false);
        };
        // An invalid cmap cannot supply a UVS. Ordinary admission still checks
        // the source range and reports the error for a selected candidate.
        if len < 4 || !self.contains(offset, len) {
            return Ok(false);
        }
        let mut header = [0; 4];
        self.read(offset, &mut header)?;
        let count = usize::from(be_u16(&header[2..]));
        if header[..2] != [0, 0] || 4 + count * 8 > len {
            return Ok(false);
        }
        let records = self.read_vec(offset + 4, count * 8)?;
        let mut selected = None;
        for record in records.as_chunks::<8>().0.iter().rev() {
            if record[..4] != [0, 0, 0, 5] {
                continue;
            }
            let start = be_u32(&record[4..]) as usize;
            let start_offset = offset + start as u64;
            let remaining = len.saturating_sub(start);
            if remaining < 2 || !self.contains(start_offset, 2) {
                continue;
            }
            if remaining < 10 {
                continue;
            }
            let mut header = [0; 10];
            self.read(start_offset, &mut header)?;
            let glyph_width = match be_u16(&header[..2]) {
                14 => 5,
                15 => 6,
                _ => continue,
            };
            let length = be_u32(&header[2..6]) as usize;
            let count = be_u32(&header[6..]) as usize;
            let table = UvsTable {
                offset: start_offset,
                length,
                count,
                glyph_width,
            };
            // Use the same reverse search and format 15 precedence as read-fonts.
            let table = (table, remaining);
            if glyph_width == 6 {
                selected = Some(table);
                break;
            }
            selected.get_or_insert(table);
        }
        let Some((table, remaining)) = selected else {
            return Ok(false);
        };
        if !(10..=remaining).contains(&table.length) || table.count > (table.length - 10) / 11 {
            return Ok(false);
        }

        let allow_default = required.is_empty();
        let variants = cluster::variation_sequences(request.text)
            .take_while(|_| allow_default)
            .chain(required.iter().copied());
        for (base, selector) in variants {
            let mut found = self.has_uvs_pair(&table, base, selector, allow_default)?;
            // The effective base depends on the preferred nominal cmap. Keep
            // either possibility here and resolve the direction after parsing it.
            if !found
                && request.rtl
                && let Some(mirror) = unicode_bidi_mirroring::get_mirrored(base)
            {
                found = self.has_uvs_pair(&table, mirror, selector, allow_default)?;
            }
            if found == allow_default {
                return Ok(found);
            }
        }
        Ok(!allow_default)
    }

    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd"
    ))]
    fn has_uvs_pair(
        &mut self,
        table: &UvsTable,
        base: char,
        selector: char,
        allow_default: bool,
    ) -> Result<bool, Error> {
        let mut left = 0;
        let mut right = table.count;
        while left < right {
            let mid = left + (right - left) / 2;
            let mut record = [0; 11];
            self.read(table.offset + 10 + 11 * mid as u64, &mut record)?;
            match be_u24(&record).cmp(&u32::from(selector)) {
                std::cmp::Ordering::Less => left = mid + 1,
                std::cmp::Ordering::Greater => right = mid,
                std::cmp::Ordering::Equal => {
                    let non_default = be_u32(&record[7..]) as usize;
                    let default = be_u32(&record[3..7]) as usize;
                    return Ok(
                        (allow_default && self.has_uvs_mapping(table, default, base, 4)?)
                            || self.has_uvs_mapping(table, non_default, base, table.glyph_width)?,
                    );
                }
            }
        }
        Ok(false)
    }

    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd"
    ))]
    fn has_uvs_mapping(
        &mut self,
        table: &UvsTable,
        start: usize,
        base: char,
        width: usize,
    ) -> Result<bool, Error> {
        let Some(remaining) = table.length.checked_sub(start) else {
            return Ok(false);
        };
        if start == 0 || remaining < 4 {
            return Ok(false);
        }
        let offset = table.offset + start as u64;
        let mut count = [0; 4];
        self.read(offset, &mut count)?;
        let mut right = be_u32(&count) as usize;
        if right > (remaining - 4) / width {
            return Ok(false);
        }
        let base = u32::from(base);
        let mut left = 0;
        while left < right {
            let mid = left + (right - left) / 2;
            let mut record = [0; 6];
            self.read(offset + 4 + (width * mid) as u64, &mut record[..width])?;
            let first = be_u24(&record);
            let last = first + if width == 4 { u32::from(record[3]) } else { 0 };
            if base < first {
                right = mid;
            } else if base > last {
                left = mid + 1;
            } else {
                return Ok(width == 4 || record[3..width].iter().any(|&byte| byte != 0));
            }
        }
        Ok(false)
    }

    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd"
    ))]
    fn has_post_script_name(
        &mut self,
        directory: &Directory,
        expected: &str,
    ) -> Result<bool, Error> {
        // Seek-read ONLY the `name` header, NameRecord directory (at most `u16::MAX * 12` bytes),
        // and ID 6 string slices whose exact byte length matches `expected`. All reads remain
        // bounded and charged against `limits.max_system_scan_bytes`, returning `Error::Limit`
        // rather than a silent false miss if scan budget is exhausted, while never reading large
        // unrelated license/description strings in other name IDs.
        let Some((table_offset, table_len)) = directory.entry(b"name") else {
            return Ok(false);
        };
        if table_len < 6 || !self.contains(table_offset, table_len) {
            return Ok(false);
        }
        let mut header = [0u8; 6];
        self.read(table_offset, &mut header)?;
        let format = be_u16(&header[0..2]);
        if format > 1 {
            return Ok(false);
        }
        let records_len = usize::from(be_u16(&header[2..4])) * 12;
        let storage_offset = usize::from(be_u16(&header[4..6]));
        if records_len == 0 || storage_offset > table_len || storage_offset < 6 + records_len {
            return Ok(false);
        }
        if format == 1 {
            let lang_tag_offset = 6 + records_len;
            if lang_tag_offset + 2 > storage_offset {
                return Ok(false);
            }
            let mut lang_count = [0u8; 2];
            self.read(table_offset + lang_tag_offset as u64, &mut lang_count)?;
            let lang_bytes = 2 + usize::from(be_u16(&lang_count)) * 4;
            if lang_tag_offset + lang_bytes > storage_offset {
                return Ok(false);
            }
        }
        let records = self.read_vec(table_offset + 6, records_len)?;
        let expected_utf16_bytes = expected.encode_utf16().count().saturating_mul(2);
        let expected_mac_roman_bytes = expected.chars().count();
        let mut string_buf = Vec::new();
        for (idx, record) in records.as_chunks::<12>().0.iter().enumerate() {
            if idx % 64 == 0 {
                self.source.control.check(Stage::Load)?;
            }
            if be_u16(&record[6..8]) != name_id::POST_SCRIPT_NAME {
                continue;
            }
            let platform_id = be_u16(&record[0..2]);
            let encoding_id = be_u16(&record[2..4]);
            let str_len = usize::from(be_u16(&record[8..10]));
            let str_offset = usize::from(be_u16(&record[10..12]));
            let expected_len = match (platform_id, encoding_id) {
                (0, _) | (3, 0 | 1 | 10) => expected_utf16_bytes,
                (1, 0) => expected_mac_roman_bytes,
                _ => continue,
            };
            if str_len == 0 || str_len != expected_len {
                continue;
            }
            let Some(rel_end) = storage_offset
                .checked_add(str_offset)
                .and_then(|start| start.checked_add(str_len))
            else {
                continue;
            };
            if rel_end > table_len {
                continue;
            }
            string_buf.resize(str_len, 0);
            self.read(
                table_offset + (storage_offset + str_offset) as u64,
                &mut string_buf,
            )?;
            if crate::names::post_script_record_matches(
                platform_id,
                encoding_id,
                &string_buf,
                expected,
            ) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(crate) fn table(
        &mut self,
        directory: &Directory,
        tag: &[u8; 4],
        max: usize,
    ) -> Result<Option<Vec<u8>>, Error> {
        let Some((offset, len)) = directory.entry(tag) else {
            return Ok(None);
        };
        check_limit(ResourceKind::SystemTableBytes, len, max)?;
        self.read_vec(offset, len).map(Some)
    }
}

#[cfg(any(
    all(target_os = "linux", not(target_env = "ohos")),
    target_os = "freebsd"
))]
struct UvsTable {
    offset: u64,
    length: usize,
    count: usize,
    glyph_width: usize,
}

#[cfg(any(
    all(target_os = "linux", not(target_env = "ohos")),
    target_os = "freebsd"
))]
fn be_u24(bytes: &[u8]) -> u32 {
    u32::from_be_bytes([0, bytes[0], bytes[1], bytes[2]])
}

pub(in crate::registry) fn axes(
    expected: &platform::PlatformFace,
    table: Option<&[u8]>,
    path: &Path,
    control: &dyn Checkpoint,
) -> Result<Vec<Variation>, Error> {
    let changed = |reason| source_changed(path, reason);
    #[cfg(windows)]
    if let Some(digest) = expected.fvar_digest
        && table.is_none_or(|data| <[u8; 32]>::from(Sha256::digest(data)) != digest)
    {
        return Err(changed(
            "font no longer has the variation axes selected by the platform",
        ));
    }
    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd"
    ))]
    let named = expected.named_instance;
    #[cfg(not(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd"
    )))]
    let named = None;
    if named.is_none() && expected.variations.is_empty() {
        return Ok(Vec::new());
    }
    let Some((data, table)) = table.and_then(|data| Some((data, FvarTable::parse(data)?))) else {
        return if named.is_some() {
            Err(changed("font has no valid named instance"))
        } else if cfg!(windows) {
            Err(changed(
                "font no longer has the variation axes selected by the platform",
            ))
        } else {
            // Fontconfig render rules can supply axis hints for a static face.
            Ok(Vec::new())
        };
    };
    let coordinates = match named {
        Some(index) => Some(
            instance_coordinates(data, index, table.len())
                .ok_or_else(|| changed("selected named instance is missing"))?,
        ),
        None => None,
    };
    let axes = selected_axes(table, &expected.variations, coordinates, path, control)?;
    if cfg!(windows) && axes != expected.variations {
        return Err(changed(
            "font no longer has the variation axes selected by the platform",
        ));
    }
    Ok(axes)
}

fn selected_axes(
    table: FvarTable<'_>,
    overrides: &[Variation],
    coordinates: Option<&[u8]>,
    path: &Path,
    control: &dyn Checkpoint,
) -> Result<Vec<Variation>, Error> {
    let mut axes = Vec::new();
    for (index, axis) in table.iter().enumerate() {
        if index % 64 == 0 {
            control.check(Stage::Load)?;
        }
        let tag = axis.tag;
        let value = overrides
            .iter()
            .rev()
            .find(|value| value.tag == tag && value.value.is_finite())
            .map(|value| value.value)
            .or_else(|| coordinates.map(|data| fixed(&data[index * 4..][..4])));
        if let Some(value) = value {
            if axes.len() == 256 {
                return Err(source_changed(
                    path,
                    "font instance has more than 256 coordinates",
                ));
            }
            let value = value.clamp(axis.min_value, axis.max_value);
            axes.push(Variation::new(tag, value + 0.0));
        }
    }
    axes.sort_unstable_by_key(|axis| axis.tag);
    Ok(axes)
}

// fvar instance indices in Fontconfig are one-based. Coordinates start after
// subfamilyNameID and flags in each fixed-size instance record.
fn instance_coordinates(data: &[u8], index: u16, axis_count: u16) -> Option<&[u8]> {
    let header = data.get(..16)?;
    let axis_offset = usize::from(be_u16(&header[4..6]));
    let axis_size = usize::from(be_u16(&header[10..12]));
    let instance_count = be_u16(&header[12..14]);
    let instance_size = usize::from(be_u16(&header[14..16]));
    let index = usize::from(index.checked_sub(1)?);
    let coords_size = usize::from(axis_count) * 4;
    if axis_size != 20 || index >= usize::from(instance_count) || instance_size < 4 + coords_size {
        return None;
    }
    let offset = axis_offset + usize::from(axis_count) * axis_size;
    let offset = offset
        .checked_add(index.checked_mul(instance_size)?)?
        .checked_add(4)?;
    data.get(offset..offset.checked_add(coords_size)?)
}

fn fixed(bytes: &[u8]) -> f32 {
    i32::from_be_bytes(bytes.try_into().expect("four-byte SFNT coordinate")) as f32 / 65536.0
}

#[cfg(all(
    test,
    any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd"
    )
))]
mod tests {
    use std::{cell::Cell, path::Path};

    use super::{Variation, selected_axes};
    use crate::sfnt::FvarTable;
    use crate::{Abort, CheckpointFn, ErrorKind, NoopCheckpoint, Stage};

    #[test]
    fn axis_limit_applies_only_to_coordinates_returned() {
        let count = 257_u16;
        let mut table = vec![0, 1, 0, 0, 0, 16, 0, 2];
        table.extend(count.to_be_bytes());
        table.extend([0, 20, 0, 0, 0, 0]);
        for index in 0..count {
            table.extend([
                b'a',
                b'x',
                b'a' + (index / 26) as u8,
                b'a' + (index % 26) as u8,
            ]);
            table.extend([0; 8]);
            table.extend(0x0001_0000_i32.to_be_bytes());
            table.extend([0, 0, 1, 0]);
        }
        let path = Path::new("many-axes.ttf");
        let selected = [Variation::new(*b"axjw", 0.5)];
        let axes = |control: &dyn crate::Checkpoint| {
            selected_axes(
                FvarTable::parse(&table).unwrap(),
                &selected,
                None,
                path,
                control,
            )
        };
        assert_eq!(axes(&NoopCheckpoint).unwrap(), selected);
        let all_coordinates = vec![0; usize::from(count) * 4];
        assert_eq!(
            selected_axes(
                FvarTable::parse(&table).unwrap(),
                &selected,
                Some(&all_coordinates),
                path,
                &NoopCheckpoint,
            )
            .unwrap_err()
            .kind(),
            ErrorKind::SourceChanged
        );
        let checkpoints = Cell::new(0);
        let control = CheckpointFn::new(|stage| {
            assert_eq!(stage, Stage::Load);
            checkpoints.set(checkpoints.get() + 1);
            if checkpoints.get() == 2 {
                return Err(Abort::DeadlineExceeded);
            }
            Ok(())
        });
        assert_eq!(
            axes(&control).unwrap_err().kind(),
            ErrorKind::DeadlineExceeded
        );
    }
}
