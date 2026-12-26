//! Zero-peak-RAM streaming bitmap strike pruning for `sbix`, `CBLC`/`CBDT`, and `EBLC`/`EBDT`.
//!
//! Reads only compact strike/index headers via positional I/O (`pread`/`seek_read`) and emits
//! a [`PrunedStreamPlan`] whose copy spans stream kept strike payloads straight into
//! [`crate::sfnt::from_ranges`] without allocating a full-table staging buffer.

use std::collections::BTreeSet;

use crate::control::{Checkpoint, Stage};
use crate::error::Error;
use crate::materialize::{BitmapStrikeFilter, invalid};

const MAX_STRIKES: usize = 1024;
pub(crate) const MAX_CBLC_TABLE_BYTES: usize = 8 * 1024 * 1024;
const MAX_INDEX_SUBTABLES: usize = 65_536;

/// One contiguous source byte range copied into the rebuilt bitmap table at `dst_offset`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CopySpan {
    pub(crate) dst_offset: usize,
    pub(crate) src_offset: u32,
    pub(crate) len: usize,
}

/// Streaming rebuild plan for a single pruned bitmap payload table (`sbix`, `CBDT`, or `EBDT`).
#[derive(Debug, Clone)]
pub(crate) struct PrunedStreamPlan {
    pub(crate) header: Vec<u8>,
    pub(crate) spans: Vec<CopySpan>,
    pub(crate) total_len: usize,
}

impl PrunedStreamPlan {
    /// Populates `dest` representing `[part..part + dest.len())` of the rebuilt table, reading
    /// only the overlapping source spans through `read_src`.
    pub(crate) fn read_chunk(
        &self,
        part: usize,
        dest: &mut [u8],
        mut read_src: impl FnMut(u32, &mut [u8]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let req_end = part
            .checked_add(dest.len())
            .ok_or_else(|| invalid("pruned bitmap range overflow"))?;
        if req_end > self.total_len {
            return Err(invalid("pruned bitmap chunk exceeds planned length"));
        }
        // Zero-fill so any inter-strike 4-byte alignment padding is deterministically zero.
        dest.fill(0);

        if part < self.header.len() {
            let ov_end = req_end.min(self.header.len());
            let count = ov_end - part;
            dest[..count].copy_from_slice(&self.header[part..ov_end]);
        }

        // `self.spans` are strictly ordered by non-overlapping `dst_offset`.
        let first = self
            .spans
            .partition_point(|span| span.dst_offset.saturating_add(span.len) <= part);
        for span in &self.spans[first..] {
            if span.dst_offset >= req_end {
                break;
            }
            let span_end = span.dst_offset + span.len;
            let ov_start = part.max(span.dst_offset);
            let ov_end = req_end.min(span_end);
            if ov_start >= ov_end {
                continue;
            }
            let delta = u32::try_from(ov_start - span.dst_offset)
                .map_err(|_| invalid("pruned bitmap span offset overflow"))?;
            let src_pos = span
                .src_offset
                .checked_add(delta)
                .ok_or_else(|| invalid("pruned bitmap source offset overflow"))?;
            let dst_slice = &mut dest[ov_start - part..ov_end - part];
            read_src(src_pos, dst_slice)?;
        }
        Ok(())
    }

    /// Materializes this plan into an owned `Vec<u8>` from an in-memory source table slice,
    /// enforcing `budget` against `base_size + padded(self.total_len)` before allocating.
    #[cfg(any(test, all(feature = "platform-query", target_vendor = "apple")))]
    pub(crate) fn materialize_from_slice(
        &self,
        source: &[u8],
        base_size: usize,
        budget: crate::budget::FontByteBudget,
        control: &dyn Checkpoint,
    ) -> Result<Vec<u8>, Error> {
        let padded = self
            .total_len
            .checked_add(3)
            .map(|len| len & !3)
            .ok_or_else(|| invalid("pruned bitmap table alignment overflow"))?;
        let projected = base_size
            .checked_add(padded)
            .ok_or_else(|| invalid("pruned bitmap table budget overflow"))?;
        budget.check(projected as u64)?;
        if self.total_len > isize::MAX as usize {
            return Err(invalid("pruned bitmap table exceeds addressable memory"));
        }
        let mut out = Vec::new();
        out.try_reserve_exact(self.total_len)
            .map_err(|_| invalid("failed to allocate pruned bitmap table"))?;
        out.resize(self.total_len, 0);
        const CHUNK: usize = 64 * 1024;
        for (idx, chunk) in out.chunks_mut(CHUNK).enumerate() {
            control.check(Stage::Repackage)?;
            let part = idx * CHUNK;
            self.read_chunk(part, chunk, |src_off, dst| {
                let start = src_off as usize;
                let end = start
                    .checked_add(dst.len())
                    .ok_or_else(|| invalid("pruned bitmap slice overflow"))?;
                let slice = source
                    .get(start..end)
                    .ok_or_else(|| invalid("pruned bitmap slice outside source"))?;
                dst.copy_from_slice(slice);
                Ok(())
            })?;
        }
        Ok(out)
    }
}

/// Outcome of planning `sbix` strike pruning.
pub(crate) enum SbixPlan {
    KeepOriginal,
    Pruned(PrunedStreamPlan),
}

/// Outcome of planning `CBLC`/`CBDT` or `EBLC`/`EBDT` strike pruning.
pub(crate) enum BitmapPairPlan {
    KeepOriginal,
    Pruned {
        loc_bytes: Vec<u8>,
        data_plan: PrunedStreamPlan,
    },
}

/// Plans streaming `sbix` strike pruning using only positional reads of the `sbix` header,
/// `strikeOffsets`, and 4-byte `(ppem, ppi)` strike headers.
///
/// Handles unsorted `strikeOffsets` by deriving each strike's end offset from the sorted set of
/// distinct offsets. Strike-internal `glyphDataOffsets` are strike-relative, so kept strikes
/// stream verbatim with zero per-glyph re-encoding.
pub(crate) fn plan_sbix_prune(
    table_len: u32,
    filter: BitmapStrikeFilter,
    control: &dyn Checkpoint,
    mut read_range: impl FnMut(u32, &mut [u8]) -> Result<(), Error>,
) -> Result<SbixPlan, Error> {
    control.check(Stage::Repackage)?;
    if filter.is_all() || table_len < 8 {
        return Ok(SbixPlan::KeepOriginal);
    }
    let mut hdr = [0u8; 8];
    read_range(0, &mut hdr)?;
    let version = u16::from_be_bytes([hdr[0], hdr[1]]);
    let flags = u16::from_be_bytes([hdr[2], hdr[3]]);
    let num_strikes_u32 = u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
    if version != 1 || num_strikes_u32 == 0 {
        return Ok(SbixPlan::KeepOriginal);
    }
    let num_strikes =
        usize::try_from(num_strikes_u32).map_err(|_| invalid("invalid sbix strikes"))?;
    if num_strikes > MAX_STRIKES {
        return Err(invalid("sbix strike count exceeds safety limit"));
    }
    let offsets_bytes_len = num_strikes
        .checked_mul(4)
        .ok_or_else(|| invalid("sbix strike offset table overflow"))?;
    let header_end_u32 = u32::try_from(8usize.saturating_add(offsets_bytes_len))
        .map_err(|_| invalid("sbix header overflow"))?;
    if header_end_u32 > table_len {
        return Err(invalid("truncated sbix strike offset array"));
    }
    let mut offsets_raw = Vec::new();
    offsets_raw
        .try_reserve_exact(offsets_bytes_len)
        .map_err(|_| invalid("failed to allocate sbix offset buffer"))?;
    offsets_raw.resize(offsets_bytes_len, 0);
    read_range(8, &mut offsets_raw)?;

    let mut strike_offsets = Vec::with_capacity(num_strikes);
    let mut unique_sorted = BTreeSet::new();
    for chunk in offsets_raw.as_chunks::<4>().0 {
        let off = u32::from_be_bytes(*chunk);
        if off < header_end_u32 || off.checked_add(4).is_none_or(|end| end > table_len) {
            return Err(invalid("sbix strike offset out of bounds"));
        }
        strike_offsets.push(off);
        unique_sorted.insert(off);
    }
    let sorted_offsets: Vec<u32> = unique_sorted.into_iter().collect();

    let mut ppems = Vec::with_capacity(num_strikes);
    for &off in &strike_offsets {
        control.check(Stage::Repackage)?;
        let mut strike_hdr = [0u8; 4];
        read_range(off, &mut strike_hdr)?;
        ppems.push(u16::from_be_bytes([strike_hdr[0], strike_hdr[1]]));
    }

    let kept_indices = filter.select_indices(&ppems);
    if kept_indices.is_empty() || kept_indices.len() == num_strikes {
        return Ok(SbixPlan::KeepOriginal);
    }

    let new_header_len = 8 + kept_indices.len() * 4;
    let mut new_header = Vec::with_capacity(new_header_len);
    new_header.extend_from_slice(&version.to_be_bytes());
    new_header.extend_from_slice(&flags.to_be_bytes());
    new_header.extend_from_slice(&(kept_indices.len() as u32).to_be_bytes());

    let mut cursor = new_header_len;
    let mut spans = Vec::with_capacity(kept_indices.len());
    for idx in kept_indices {
        control.check(Stage::Repackage)?;
        let src_off = strike_offsets[idx];
        let pos = sorted_offsets
            .binary_search(&src_off)
            .map_err(|_| invalid("sbix strike offset lookup failed"))?;
        let src_end = sorted_offsets.get(pos + 1).copied().unwrap_or(table_len);
        if src_end < src_off {
            return Err(invalid("invalid sbix strike range"));
        }
        let strike_len = (src_end - src_off) as usize;
        // Align each copied strike cleanly to 4 bytes.
        cursor = cursor
            .checked_add(3)
            .map(|c| c & !3)
            .ok_or_else(|| invalid("pruned sbix offset overflow"))?;
        let new_off_u32 =
            u32::try_from(cursor).map_err(|_| invalid("pruned sbix offset exceeds u32"))?;
        new_header.extend_from_slice(&new_off_u32.to_be_bytes());
        spans.push(CopySpan {
            dst_offset: cursor,
            src_offset: src_off,
            len: strike_len,
        });
        cursor = cursor
            .checked_add(strike_len)
            .ok_or_else(|| invalid("pruned sbix size overflow"))?;
    }
    u32::try_from(cursor).map_err(|_| invalid("pruned sbix exceeds u32 length"))?;
    Ok(SbixPlan::Pruned(PrunedStreamPlan {
        header: new_header,
        spans,
        total_len: cursor,
    }))
}

/// Plans streaming `CBLC`/`CBDT` or `EBLC`/`EBDT` strike pruning.
///
/// Parses the compact `loc_bytes` (`CBLC` or `EBLC`) table and the 4-byte `data_header`
/// (`CBDT` or `EBDT` version header), selects strikes by `ppemY.max(ppemX)`, rebuilds the
/// pruned location table with rebased `indexSubTableArrayOffset` and `imageDataOffset` across
/// IndexSubTable formats 1–5, and emits a streaming [`PrunedStreamPlan`] for `CBDT`/`EBDT`.
///
/// Never reads glyph image payloads during planning. Falls back cleanly to
/// [`BitmapPairPlan::KeepOriginal`] if a kept strike uses an unknown future IndexSubTable format
/// (`!matches!(1..=5)`), and returns `Err(Error::InvalidFont)` on corrupt or out-of-bounds offsets.
pub(crate) fn plan_eblc_cbdt_prune(
    loc_bytes: &[u8],
    data_header: [u8; 4],
    data_table_len: u32,
    filter: BitmapStrikeFilter,
    budget: crate::budget::FontByteBudget,
    control: &dyn Checkpoint,
) -> Result<BitmapPairPlan, Error> {
    control.check(Stage::Repackage)?;
    if filter.is_all()
        || loc_bytes.len() < 8
        || loc_bytes.len() > MAX_CBLC_TABLE_BYTES
        || data_table_len < 4
    {
        return Ok(BitmapPairPlan::KeepOriginal);
    }

    let major = u16::from_be_bytes([loc_bytes[0], loc_bytes[1]]);
    let minor = u16::from_be_bytes([loc_bytes[2], loc_bytes[3]]);
    if !matches!(major, 2 | 3) {
        return Ok(BitmapPairPlan::KeepOriginal);
    }
    let num_sizes_u32 =
        u32::from_be_bytes([loc_bytes[4], loc_bytes[5], loc_bytes[6], loc_bytes[7]]);
    if num_sizes_u32 == 0 {
        return Ok(BitmapPairPlan::KeepOriginal);
    }
    let num_sizes =
        usize::try_from(num_sizes_u32).map_err(|_| invalid("invalid CBLC/EBLC strike count"))?;
    if num_sizes > MAX_STRIKES {
        return Err(invalid("CBLC/EBLC strike count exceeds safety limit"));
    }
    let size_tables_end = 8usize
        .checked_add(
            num_sizes
                .checked_mul(48)
                .ok_or_else(|| invalid("CBLC/EBLC size table overflow"))?,
        )
        .ok_or_else(|| invalid("CBLC/EBLC header overflow"))?;
    if size_tables_end > loc_bytes.len() {
        return Err(invalid("truncated CBLC/EBLC BitmapSizeTable array"));
    }

    let mut ppems = Vec::with_capacity(num_sizes);
    for i in 0..num_sizes {
        let base = 8 + i * 48;
        let ppem_x = loc_bytes[base + 44];
        let ppem_y = loc_bytes[base + 45];
        ppems.push(u16::from(ppem_y.max(ppem_x)));
    }

    let kept_indices = filter.select_indices(&ppems);
    if kept_indices.is_empty() || kept_indices.len() == num_sizes {
        return Ok(BitmapPairPlan::KeepOriginal);
    }

    let max_loc_bytes = MAX_CBLC_TABLE_BYTES.min(budget.remaining());
    let check_loc_and_data = |total_loc: usize, total_data: usize| -> Result<(), Error> {
        if total_loc > max_loc_bytes {
            if total_loc > budget.remaining() && budget.remaining() < MAX_CBLC_TABLE_BYTES {
                budget.check(total_loc as u64)?;
            }
            return Err(invalid("rebuilt CBLC/EBLC exceeds safety limit"));
        }
        let combined = total_loc
            .checked_add(total_data)
            .ok_or_else(|| invalid("pruned bitmap table size overflow"))?;
        budget.check(combined as u64)?;
        Ok(())
    };

    let new_header_end = 8 + kept_indices.len() * 48;
    let mut data_cursor: usize = 4; // After 4-byte CBDT/EBDT version header.
    check_loc_and_data(new_header_end, data_cursor)?;
    let mut new_loc = Vec::new();
    new_loc
        .try_reserve_exact(new_header_end)
        .map_err(|_| invalid("failed to allocate rebuilt CBLC/EBLC"))?;
    new_loc.extend_from_slice(&major.to_be_bytes());
    new_loc.extend_from_slice(&minor.to_be_bytes());
    new_loc.extend_from_slice(&(kept_indices.len() as u32).to_be_bytes());
    // Reserve placeholder BitmapSizeTable records; filled after rebuilding each kept strike's
    // IndexSubTableArray + IndexSubTables.
    new_loc.resize(new_header_end, 0);

    let mut data_spans: Vec<CopySpan> = Vec::new();
    let mut total_subtables = 0usize;

    for (out_idx, &strike_idx) in kept_indices.iter().enumerate() {
        control.check(Stage::Repackage)?;
        let src_rec_off = 8 + strike_idx * 48;
        let src_rec = &loc_bytes[src_rec_off..src_rec_off + 48];
        let src_array_off = be_u32(src_rec, 0)? as usize;
        let num_subtables_u32 = be_u32(src_rec, 8)?;
        let num_subtables = usize::try_from(num_subtables_u32)
            .map_err(|_| invalid("invalid CBLC/EBLC index subtable count"))?;
        total_subtables = total_subtables.saturating_add(num_subtables);
        if total_subtables > MAX_INDEX_SUBTABLES {
            return Err(invalid(
                "CBLC/EBLC index subtable count exceeds safety limit",
            ));
        }
        let array_bytes_len = num_subtables
            .checked_mul(8)
            .ok_or_else(|| invalid("CBLC/EBLC index subtable array overflow"))?;
        let array_end = src_array_off
            .checked_add(array_bytes_len)
            .ok_or_else(|| invalid("CBLC/EBLC index subtable array offset overflow"))?;
        if array_end > loc_bytes.len() {
            return Err(invalid("truncated CBLC/EBLC IndexSubTableArray"));
        }

        // Align this strike's rebuilt IndexSubTableArray to 4 bytes.
        let aligned_loc = new_loc
            .len()
            .checked_add(3)
            .map(|n| n & !3)
            .ok_or_else(|| invalid("rebuilt CBLC/EBLC alignment overflow"))?;
        let base_after_array = aligned_loc
            .checked_add(array_bytes_len)
            .ok_or_else(|| invalid("rebuilt CBLC/EBLC size overflow"))?;
        check_loc_and_data(base_after_array, data_cursor)?;
        if aligned_loc > new_loc.len() {
            new_loc
                .try_reserve(aligned_loc - new_loc.len())
                .map_err(|_| invalid("failed to allocate rebuilt CBLC/EBLC"))?;
            new_loc.resize(aligned_loc, 0);
        }
        let dst_array_off = new_loc.len();
        let dst_array_off_u32 = u32::try_from(dst_array_off)
            .map_err(|_| invalid("rebuilt CBLC/EBLC offset exceeds u32"))?;

        // Reserve IndexSubTableArray entries, then append each rebuilt IndexSubTable.
        let mut strike_block = Vec::new();
        strike_block
            .try_reserve(array_bytes_len)
            .map_err(|_| invalid("failed to allocate CBLC/EBLC strike block"))?;
        strike_block.resize(array_bytes_len, 0);
        for sub_idx in 0..num_subtables {
            control.check(Stage::Repackage)?;
            let arr_pos = src_array_off + sub_idx * 8;
            let first_glyph = be_u16(loc_bytes, arr_pos)?;
            let last_glyph = be_u16(loc_bytes, arr_pos + 2)?;
            let add_off = be_u32(loc_bytes, arr_pos + 4)? as usize;
            if last_glyph < first_glyph {
                return Err(invalid("CBLC/EBLC index subtable has inverted glyph range"));
            }
            let glyph_count = usize::from(last_glyph - first_glyph) + 1;
            let sub_pos = src_array_off
                .checked_add(add_off)
                .ok_or_else(|| invalid("CBLC/EBLC index subtable offset overflow"))?;
            if sub_pos
                .checked_add(8)
                .is_none_or(|end| end > loc_bytes.len())
            {
                return Err(invalid("truncated CBLC/EBLC IndexSubHeader"));
            }
            let index_format = be_u16(loc_bytes, sub_pos)?;
            let image_format = be_u16(loc_bytes, sub_pos + 2)?;
            let src_image_data_off = be_u32(loc_bytes, sub_pos + 4)?;

            // Align rebuilt IndexSubTable within `strike_block` to 4 bytes.
            let sub_dst_rel = strike_block
                .len()
                .checked_add(3)
                .map(|n| n & !3)
                .ok_or_else(|| invalid("rebuilt CBLC/EBLC subtable alignment overflow"))?;
            let pad_len = sub_dst_rel - strike_block.len();
            let sub_dst_rel_u32 = u32::try_from(sub_dst_rel)
                .map_err(|_| invalid("rebuilt CBLC/EBLC subtable offset exceeds u32"))?;

            let dst_image_data_off_u32 = u32::try_from(data_cursor)
                .map_err(|_| invalid("pruned CBDT/EBDT offset exceeds u32"))?;

            let reserve_subtable = |strike_block: &mut Vec<u8>,
                                    data_spans: &mut Vec<CopySpan>,
                                    data_cursor: &mut usize,
                                    subtable_loc_bytes: usize,
                                    src_offset: u32,
                                    span_len: usize|
             -> Result<(), Error> {
                let next_strike_len = sub_dst_rel
                    .checked_add(subtable_loc_bytes)
                    .ok_or_else(|| invalid("rebuilt CBLC/EBLC strike block overflow"))?;
                let next_loc = new_loc
                    .len()
                    .checked_add(next_strike_len)
                    .ok_or_else(|| invalid("rebuilt CBLC/EBLC size overflow"))?;
                let next_data = data_cursor
                    .checked_add(span_len)
                    .ok_or_else(|| invalid("pruned CBDT/EBDT length overflow"))?;
                u32::try_from(next_data).map_err(|_| invalid("pruned CBDT/EBDT exceeds u32"))?;
                check_loc_and_data(next_loc, next_data)?;

                let grow = pad_len
                    .checked_add(subtable_loc_bytes)
                    .ok_or_else(|| invalid("rebuilt CBLC/EBLC subtable growth overflow"))?;
                strike_block
                    .try_reserve(grow)
                    .map_err(|_| invalid("failed to allocate CBLC/EBLC subtable"))?;
                if span_len > 0 {
                    data_spans
                        .try_reserve(1)
                        .map_err(|_| invalid("failed to allocate pruned bitmap spans"))?;
                    data_spans.push(CopySpan {
                        dst_offset: *data_cursor,
                        src_offset,
                        len: span_len,
                    });
                    *data_cursor = next_data;
                }
                strike_block.resize(sub_dst_rel, 0);
                // Write IndexSubTableArray entry.
                let dst_arr_entry = sub_idx * 8;
                strike_block[dst_arr_entry..dst_arr_entry + 2]
                    .copy_from_slice(&first_glyph.to_be_bytes());
                strike_block[dst_arr_entry + 2..dst_arr_entry + 4]
                    .copy_from_slice(&last_glyph.to_be_bytes());
                strike_block[dst_arr_entry + 4..dst_arr_entry + 8]
                    .copy_from_slice(&sub_dst_rel_u32.to_be_bytes());
                Ok(())
            };

            match index_format {
                1 => {
                    let count_plus_one = glyph_count + 1;
                    let offsets_bytes = count_plus_one
                        .checked_mul(4)
                        .ok_or_else(|| invalid("CBLC/EBLC format 1 overflow"))?;
                    let subtable_loc_bytes = 8usize
                        .checked_add(offsets_bytes)
                        .ok_or_else(|| invalid("CBLC/EBLC format 1 overflow"))?;
                    let table_end = sub_pos
                        .checked_add(subtable_loc_bytes)
                        .ok_or_else(|| invalid("CBLC/EBLC format 1 overflow"))?;
                    if table_end > loc_bytes.len() {
                        return Err(invalid("truncated CBLC/EBLC format 1 offsets"));
                    }
                    let mut min_off = u32::MAX;
                    let mut max_off = 0u32;
                    for i in 0..count_plus_one {
                        let off = be_u32(loc_bytes, sub_pos + 8 + i * 4)?;
                        min_off = min_off.min(off);
                        max_off = max_off.max(off);
                    }
                    if min_off > max_off {
                        min_off = 0;
                    }
                    let src_start = src_image_data_off
                        .checked_add(min_off)
                        .ok_or_else(|| invalid("CBDT/EBDT format 1 start overflow"))?;
                    let src_end = src_image_data_off
                        .checked_add(max_off)
                        .ok_or_else(|| invalid("CBDT/EBDT format 1 end overflow"))?;
                    if src_end > data_table_len {
                        return Err(invalid("CBDT/EBDT format 1 payload outside table"));
                    }
                    let span_len = (src_end - src_start) as usize;
                    reserve_subtable(
                        &mut strike_block,
                        &mut data_spans,
                        &mut data_cursor,
                        subtable_loc_bytes,
                        src_start,
                        span_len,
                    )?;
                    strike_block.extend_from_slice(&index_format.to_be_bytes());
                    strike_block.extend_from_slice(&image_format.to_be_bytes());
                    strike_block.extend_from_slice(&dst_image_data_off_u32.to_be_bytes());
                    for i in 0..count_plus_one {
                        let off = be_u32(loc_bytes, sub_pos + 8 + i * 4)? - min_off;
                        strike_block.extend_from_slice(&off.to_be_bytes());
                    }
                }
                2 => {
                    let table_end = sub_pos
                        .checked_add(20)
                        .ok_or_else(|| invalid("CBLC/EBLC format 2 overflow"))?;
                    if table_end > loc_bytes.len() {
                        return Err(invalid("truncated CBLC/EBLC format 2 subtable"));
                    }
                    let image_size = be_u32(loc_bytes, sub_pos + 8)?;
                    let span_len_u64 = u64::from(image_size)
                        .checked_mul(glyph_count as u64)
                        .ok_or_else(|| invalid("CBDT/EBDT format 2 size overflow"))?;
                    let src_end = u64::from(src_image_data_off)
                        .checked_add(span_len_u64)
                        .ok_or_else(|| invalid("CBDT/EBDT format 2 end overflow"))?;
                    if src_end > u64::from(data_table_len) {
                        return Err(invalid("CBDT/EBDT format 2 payload outside table"));
                    }
                    let span_len = usize::try_from(span_len_u64)
                        .map_err(|_| invalid("CBDT/EBDT format 2 exceeds addressable memory"))?;
                    reserve_subtable(
                        &mut strike_block,
                        &mut data_spans,
                        &mut data_cursor,
                        20,
                        src_image_data_off,
                        span_len,
                    )?;
                    strike_block.extend_from_slice(&index_format.to_be_bytes());
                    strike_block.extend_from_slice(&image_format.to_be_bytes());
                    strike_block.extend_from_slice(&dst_image_data_off_u32.to_be_bytes());
                    strike_block.extend_from_slice(&loc_bytes[sub_pos + 8..sub_pos + 20]);
                }
                3 => {
                    let count_plus_one = glyph_count + 1;
                    let offsets_bytes = count_plus_one
                        .checked_mul(2)
                        .ok_or_else(|| invalid("CBLC/EBLC format 3 overflow"))?;
                    let subtable_loc_bytes = 8usize
                        .checked_add(offsets_bytes)
                        .ok_or_else(|| invalid("CBLC/EBLC format 3 overflow"))?;
                    let table_end = sub_pos
                        .checked_add(subtable_loc_bytes)
                        .ok_or_else(|| invalid("CBLC/EBLC format 3 overflow"))?;
                    if table_end > loc_bytes.len() {
                        return Err(invalid("truncated CBLC/EBLC format 3 offsets"));
                    }
                    let mut min_off = u16::MAX;
                    let mut max_off = 0u16;
                    for i in 0..count_plus_one {
                        let off = be_u16(loc_bytes, sub_pos + 8 + i * 2)?;
                        min_off = min_off.min(off);
                        max_off = max_off.max(off);
                    }
                    if min_off > max_off {
                        min_off = 0;
                    }
                    let src_start = src_image_data_off
                        .checked_add(u32::from(min_off))
                        .ok_or_else(|| invalid("CBDT/EBDT format 3 start overflow"))?;
                    let src_end = src_image_data_off
                        .checked_add(u32::from(max_off))
                        .ok_or_else(|| invalid("CBDT/EBDT format 3 end overflow"))?;
                    if src_end > data_table_len {
                        return Err(invalid("CBDT/EBDT format 3 payload outside table"));
                    }
                    let span_len = (src_end - src_start) as usize;
                    reserve_subtable(
                        &mut strike_block,
                        &mut data_spans,
                        &mut data_cursor,
                        subtable_loc_bytes,
                        src_start,
                        span_len,
                    )?;
                    strike_block.extend_from_slice(&index_format.to_be_bytes());
                    strike_block.extend_from_slice(&image_format.to_be_bytes());
                    strike_block.extend_from_slice(&dst_image_data_off_u32.to_be_bytes());
                    for i in 0..count_plus_one {
                        let off = be_u16(loc_bytes, sub_pos + 8 + i * 2)? - min_off;
                        strike_block.extend_from_slice(&off.to_be_bytes());
                    }
                }
                4 => {
                    if sub_pos
                        .checked_add(12)
                        .is_none_or(|end| end > loc_bytes.len())
                    {
                        return Err(invalid("truncated CBLC/EBLC format 4 header"));
                    }
                    let num_glyphs = usize::try_from(be_u32(loc_bytes, sub_pos + 8)?)
                        .map_err(|_| invalid("invalid CBLC/EBLC format 4 count"))?;
                    let count_plus_one = num_glyphs
                        .checked_add(1)
                        .ok_or_else(|| invalid("CBLC/EBLC format 4 count overflow"))?;
                    let pairs_bytes = count_plus_one
                        .checked_mul(4)
                        .ok_or_else(|| invalid("CBLC/EBLC format 4 overflow"))?;
                    let subtable_loc_bytes = 12usize
                        .checked_add(pairs_bytes)
                        .ok_or_else(|| invalid("CBLC/EBLC format 4 overflow"))?;
                    let table_end = sub_pos
                        .checked_add(subtable_loc_bytes)
                        .ok_or_else(|| invalid("CBLC/EBLC format 4 overflow"))?;
                    if table_end > loc_bytes.len() {
                        return Err(invalid("truncated CBLC/EBLC format 4 pair array"));
                    }
                    let mut min_off = u16::MAX;
                    let mut max_off = 0u16;
                    for i in 0..count_plus_one {
                        let off = be_u16(loc_bytes, sub_pos + 12 + i * 4 + 2)?;
                        min_off = min_off.min(off);
                        max_off = max_off.max(off);
                    }
                    if min_off > max_off {
                        min_off = 0;
                    }
                    let src_start = src_image_data_off
                        .checked_add(u32::from(min_off))
                        .ok_or_else(|| invalid("CBDT/EBDT format 4 start overflow"))?;
                    let src_end = src_image_data_off
                        .checked_add(u32::from(max_off))
                        .ok_or_else(|| invalid("CBDT/EBDT format 4 end overflow"))?;
                    if src_end > data_table_len {
                        return Err(invalid("CBDT/EBDT format 4 payload outside table"));
                    }
                    let span_len = (src_end - src_start) as usize;
                    reserve_subtable(
                        &mut strike_block,
                        &mut data_spans,
                        &mut data_cursor,
                        subtable_loc_bytes,
                        src_start,
                        span_len,
                    )?;
                    strike_block.extend_from_slice(&index_format.to_be_bytes());
                    strike_block.extend_from_slice(&image_format.to_be_bytes());
                    strike_block.extend_from_slice(&dst_image_data_off_u32.to_be_bytes());
                    strike_block.extend_from_slice(&(num_glyphs as u32).to_be_bytes());
                    for i in 0..count_plus_one {
                        let gid = be_u16(loc_bytes, sub_pos + 12 + i * 4)?;
                        let off = be_u16(loc_bytes, sub_pos + 12 + i * 4 + 2)? - min_off;
                        strike_block.extend_from_slice(&gid.to_be_bytes());
                        strike_block.extend_from_slice(&off.to_be_bytes());
                    }
                }
                5 => {
                    if sub_pos
                        .checked_add(24)
                        .is_none_or(|end| end > loc_bytes.len())
                    {
                        return Err(invalid("truncated CBLC/EBLC format 5 header"));
                    }
                    let image_size = be_u32(loc_bytes, sub_pos + 8)?;
                    let num_glyphs = usize::try_from(be_u32(loc_bytes, sub_pos + 20)?)
                        .map_err(|_| invalid("invalid CBLC/EBLC format 5 count"))?;
                    let glyphs_bytes = num_glyphs
                        .checked_mul(2)
                        .ok_or_else(|| invalid("CBLC/EBLC format 5 overflow"))?;
                    let subtable_loc_bytes = 24usize
                        .checked_add(glyphs_bytes)
                        .ok_or_else(|| invalid("CBLC/EBLC format 5 overflow"))?;
                    let table_end = sub_pos
                        .checked_add(subtable_loc_bytes)
                        .ok_or_else(|| invalid("CBLC/EBLC format 5 overflow"))?;
                    if table_end > loc_bytes.len() {
                        return Err(invalid("truncated CBLC/EBLC format 5 glyph array"));
                    }
                    let span_len_u64 = u64::from(image_size)
                        .checked_mul(num_glyphs as u64)
                        .ok_or_else(|| invalid("CBDT/EBDT format 5 size overflow"))?;
                    let src_end = u64::from(src_image_data_off)
                        .checked_add(span_len_u64)
                        .ok_or_else(|| invalid("CBDT/EBDT format 5 end overflow"))?;
                    if src_end > u64::from(data_table_len) {
                        return Err(invalid("CBDT/EBDT format 5 payload outside table"));
                    }
                    let span_len = usize::try_from(span_len_u64)
                        .map_err(|_| invalid("CBDT/EBDT format 5 exceeds addressable memory"))?;
                    reserve_subtable(
                        &mut strike_block,
                        &mut data_spans,
                        &mut data_cursor,
                        subtable_loc_bytes,
                        src_image_data_off,
                        span_len,
                    )?;
                    strike_block.extend_from_slice(&index_format.to_be_bytes());
                    strike_block.extend_from_slice(&image_format.to_be_bytes());
                    strike_block.extend_from_slice(&dst_image_data_off_u32.to_be_bytes());
                    strike_block.extend_from_slice(&loc_bytes[sub_pos + 8..table_end]);
                }
                _ => {
                    // Unknown future IndexSubTable format: fall back conservatively without corrupting offsets.
                    return Ok(BitmapPairPlan::KeepOriginal);
                }
            }
        }

        let strike_block_len_u32 = u32::try_from(strike_block.len())
            .map_err(|_| invalid("rebuilt CBLC/EBLC strike block exceeds u32"))?;
        let final_loc_len = new_loc
            .len()
            .checked_add(strike_block.len())
            .ok_or_else(|| invalid("rebuilt CBLC/EBLC size overflow"))?;
        check_loc_and_data(final_loc_len, data_cursor)?;
        new_loc
            .try_reserve(strike_block.len())
            .map_err(|_| invalid("failed to allocate rebuilt CBLC/EBLC"))?;
        new_loc.extend_from_slice(&strike_block);

        let dst_rec_off = 8 + out_idx * 48;
        new_loc[dst_rec_off..dst_rec_off + 48].copy_from_slice(src_rec);
        new_loc[dst_rec_off..dst_rec_off + 4].copy_from_slice(&dst_array_off_u32.to_be_bytes());
        new_loc[dst_rec_off + 4..dst_rec_off + 8]
            .copy_from_slice(&strike_block_len_u32.to_be_bytes());
    }

    u32::try_from(new_loc.len()).map_err(|_| invalid("rebuilt CBLC/EBLC exceeds u32"))?;
    u32::try_from(data_cursor).map_err(|_| invalid("pruned CBDT/EBDT exceeds u32"))?;
    Ok(BitmapPairPlan::Pruned {
        loc_bytes: new_loc,
        data_plan: PrunedStreamPlan {
            header: data_header.to_vec(),
            spans: data_spans,
            total_len: data_cursor,
        },
    })
}

/// Estimates the minimum `CBDT`/`EBDT` byte length required by the strikes selected under
/// `filter`, inspecting only the compact `CBLC`/`EBLC` table without touching `CBDT`/`EBDT`.
///
/// When `filter` keeps all strikes (or falls back to keeping the original table), returns the
/// highest referenced byte offset across all parsed strikes (a strict lower bound on the raw
/// `CBDT`/`EBDT` length). When pruning a strict subset of strikes, returns the exact pruned
/// `CBDT`/`EBDT` table length (`4 + sum(kept_span_lens)`). Returns `Ok(None)` conservatively if
/// the table is malformed or uses an unknown IndexSubTable format.
#[cfg(any(test, all(feature = "platform-query", target_vendor = "apple")))]
pub(crate) fn estimate_eblc_cbdt_min_data_bytes(
    loc_bytes: &[u8],
    filter: BitmapStrikeFilter,
    control: &dyn Checkpoint,
    stage: Stage,
) -> Result<Option<usize>, Error> {
    control.check(stage)?;
    if loc_bytes.len() < 8 || loc_bytes.len() > MAX_CBLC_TABLE_BYTES {
        return Ok(None);
    }
    let major = u16::from_be_bytes([loc_bytes[0], loc_bytes[1]]);
    if !matches!(major, 2 | 3) {
        return Ok(None);
    }
    let num_sizes_u32 =
        u32::from_be_bytes([loc_bytes[4], loc_bytes[5], loc_bytes[6], loc_bytes[7]]);
    if num_sizes_u32 == 0 {
        return Ok(None);
    }
    let Ok(num_sizes) = usize::try_from(num_sizes_u32) else {
        return Ok(None);
    };
    if num_sizes > MAX_STRIKES {
        return Ok(None);
    }
    let Some(size_tables_end) = num_sizes
        .checked_mul(48)
        .and_then(|n| 8usize.checked_add(n))
    else {
        return Ok(None);
    };
    if size_tables_end > loc_bytes.len() {
        return Ok(None);
    }

    let mut ppems = Vec::with_capacity(num_sizes);
    for i in 0..num_sizes {
        let base = 8 + i * 48;
        let ppem_x = loc_bytes[base + 44];
        let ppem_y = loc_bytes[base + 45];
        ppems.push(u16::from(ppem_y.max(ppem_x)));
    }
    let kept_indices = if filter.is_all() {
        (0..num_sizes).collect::<Vec<_>>()
    } else {
        let selected = filter.select_indices(&ppems);
        if selected.is_empty() {
            (0..num_sizes).collect::<Vec<_>>()
        } else {
            selected
        }
    };
    let pruning = !filter.is_all() && kept_indices.len() < num_sizes;
    let mut pruned_total: usize = 4;
    let mut max_raw_end: u64 = 4;
    let mut total_subtables = 0usize;

    for strike_idx in kept_indices {
        control.check(stage)?;
        let src_rec_off = 8 + strike_idx * 48;
        let src_rec = &loc_bytes[src_rec_off..src_rec_off + 48];
        let Ok(src_array_off_u32) = be_u32(src_rec, 0) else {
            return Ok(None);
        };
        let Ok(num_subtables_u32) = be_u32(src_rec, 8) else {
            return Ok(None);
        };
        let Ok(num_subtables) = usize::try_from(num_subtables_u32) else {
            return Ok(None);
        };
        total_subtables = total_subtables.saturating_add(num_subtables);
        if total_subtables > MAX_INDEX_SUBTABLES {
            return Ok(None);
        }
        let src_array_off = src_array_off_u32 as usize;
        let Some(array_end) = num_subtables
            .checked_mul(8)
            .and_then(|n| src_array_off.checked_add(n))
        else {
            return Ok(None);
        };
        if array_end > loc_bytes.len() {
            return Ok(None);
        }

        for sub_idx in 0..num_subtables {
            control.check(stage)?;
            let arr_pos = src_array_off + sub_idx * 8;
            let Ok(first_glyph) = be_u16(loc_bytes, arr_pos) else {
                return Ok(None);
            };
            let Ok(last_glyph) = be_u16(loc_bytes, arr_pos + 2) else {
                return Ok(None);
            };
            let Ok(add_off) = be_u32(loc_bytes, arr_pos + 4) else {
                return Ok(None);
            };
            if last_glyph < first_glyph {
                return Ok(None);
            }
            let glyph_count = usize::from(last_glyph - first_glyph) + 1;
            let Some(sub_pos) = src_array_off.checked_add(add_off as usize) else {
                return Ok(None);
            };
            if sub_pos
                .checked_add(8)
                .is_none_or(|end| end > loc_bytes.len())
            {
                return Ok(None);
            }
            let Ok(index_format) = be_u16(loc_bytes, sub_pos) else {
                return Ok(None);
            };
            let Ok(src_image_data_off) = be_u32(loc_bytes, sub_pos + 4) else {
                return Ok(None);
            };
            let (span_len, raw_end): (usize, u64) = match index_format {
                1 => {
                    let count_plus_one = glyph_count + 1;
                    let Some(table_end) = count_plus_one
                        .checked_mul(4)
                        .and_then(|n| sub_pos.checked_add(8)?.checked_add(n))
                    else {
                        return Ok(None);
                    };
                    if table_end > loc_bytes.len() {
                        return Ok(None);
                    }
                    let mut min_off = u32::MAX;
                    let mut max_off = 0u32;
                    for i in 0..count_plus_one {
                        let Ok(off) = be_u32(loc_bytes, sub_pos + 8 + i * 4) else {
                            return Ok(None);
                        };
                        min_off = min_off.min(off);
                        max_off = max_off.max(off);
                    }
                    if min_off > max_off {
                        min_off = 0;
                    }
                    let Some(end) = u64::from(src_image_data_off).checked_add(u64::from(max_off))
                    else {
                        return Ok(None);
                    };
                    ((max_off - min_off) as usize, end)
                }
                2 => {
                    if sub_pos
                        .checked_add(20)
                        .is_none_or(|end| end > loc_bytes.len())
                    {
                        return Ok(None);
                    }
                    let Ok(image_size) = be_u32(loc_bytes, sub_pos + 8) else {
                        return Ok(None);
                    };
                    let Some(span_u64) = u64::from(image_size).checked_mul(glyph_count as u64)
                    else {
                        return Ok(None);
                    };
                    let Some(end) = u64::from(src_image_data_off).checked_add(span_u64) else {
                        return Ok(None);
                    };
                    let Ok(span_len) = usize::try_from(span_u64) else {
                        return Ok(None);
                    };
                    (span_len, end)
                }
                3 => {
                    let count_plus_one = glyph_count + 1;
                    let Some(table_end) = count_plus_one
                        .checked_mul(2)
                        .and_then(|n| sub_pos.checked_add(8)?.checked_add(n))
                    else {
                        return Ok(None);
                    };
                    if table_end > loc_bytes.len() {
                        return Ok(None);
                    }
                    let mut min_off = u16::MAX;
                    let mut max_off = 0u16;
                    for i in 0..count_plus_one {
                        let Ok(off) = be_u16(loc_bytes, sub_pos + 8 + i * 2) else {
                            return Ok(None);
                        };
                        min_off = min_off.min(off);
                        max_off = max_off.max(off);
                    }
                    if min_off > max_off {
                        min_off = 0;
                    }
                    let Some(end) = u64::from(src_image_data_off).checked_add(u64::from(max_off))
                    else {
                        return Ok(None);
                    };
                    (usize::from(max_off - min_off), end)
                }
                4 => {
                    if sub_pos
                        .checked_add(12)
                        .is_none_or(|end| end > loc_bytes.len())
                    {
                        return Ok(None);
                    }
                    let Ok(num_glyphs) = be_u32(loc_bytes, sub_pos + 8).and_then(|n| {
                        usize::try_from(n).map_err(|_| invalid("format 4 glyph count"))
                    }) else {
                        return Ok(None);
                    };
                    let Some(count_plus_one) = num_glyphs.checked_add(1) else {
                        return Ok(None);
                    };
                    let Some(table_end) = count_plus_one
                        .checked_mul(4)
                        .and_then(|n| sub_pos.checked_add(12)?.checked_add(n))
                    else {
                        return Ok(None);
                    };
                    if table_end > loc_bytes.len() {
                        return Ok(None);
                    }
                    let mut min_off = u16::MAX;
                    let mut max_off = 0u16;
                    for i in 0..count_plus_one {
                        let Ok(off) = be_u16(loc_bytes, sub_pos + 12 + i * 4 + 2) else {
                            return Ok(None);
                        };
                        min_off = min_off.min(off);
                        max_off = max_off.max(off);
                    }
                    if min_off > max_off {
                        min_off = 0;
                    }
                    let Some(end) = u64::from(src_image_data_off).checked_add(u64::from(max_off))
                    else {
                        return Ok(None);
                    };
                    (usize::from(max_off - min_off), end)
                }
                5 => {
                    if sub_pos
                        .checked_add(24)
                        .is_none_or(|end| end > loc_bytes.len())
                    {
                        return Ok(None);
                    }
                    let Ok(image_size) = be_u32(loc_bytes, sub_pos + 8) else {
                        return Ok(None);
                    };
                    let Ok(num_glyphs) = be_u32(loc_bytes, sub_pos + 20).and_then(|n| {
                        usize::try_from(n).map_err(|_| invalid("format 5 glyph count"))
                    }) else {
                        return Ok(None);
                    };
                    let Some(table_end) = num_glyphs
                        .checked_mul(2)
                        .and_then(|n| sub_pos.checked_add(24)?.checked_add(n))
                    else {
                        return Ok(None);
                    };
                    if table_end > loc_bytes.len() {
                        return Ok(None);
                    }
                    let Some(span_u64) = u64::from(image_size).checked_mul(num_glyphs as u64)
                    else {
                        return Ok(None);
                    };
                    let Some(end) = u64::from(src_image_data_off).checked_add(span_u64) else {
                        return Ok(None);
                    };
                    let Ok(span_len) = usize::try_from(span_u64) else {
                        return Ok(None);
                    };
                    (span_len, end)
                }
                _ => return Ok(None),
            };
            max_raw_end = max_raw_end.max(raw_end);
            pruned_total = pruned_total.saturating_add(span_len);
        }
    }

    if pruning {
        Ok(Some(pruned_total))
    } else {
        Ok(usize::try_from(max_raw_end).ok())
    }
}

fn be_u16(bytes: &[u8], offset: usize) -> Result<u16, Error> {
    let slice = bytes
        .get(offset..offset + 2)
        .ok_or_else(|| invalid("truncated CBLC/EBLC u16"))?;
    Ok(u16::from_be_bytes([slice[0], slice[1]]))
}

fn be_u32(bytes: &[u8], offset: usize) -> Result<u32, Error> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| invalid("truncated CBLC/EBLC u32"))?;
    Ok(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::budget::{FontByteBudget, ResourceKind};
    use crate::control::NoopCheckpoint;

    fn synthetic_two_strike_cblc_cbdt() -> (Vec<u8>, Vec<u8>) {
        // Strike 0 (ppem=32, format 2, 1 glyph x 64 bytes at offset 4)
        // Strike 1 (ppem=128, format 2, 1 glyph x 4096 bytes at offset 68)
        let mut cblc = Vec::new();
        cblc.extend_from_slice(&3u16.to_be_bytes());
        cblc.extend_from_slice(&0u16.to_be_bytes());
        cblc.extend_from_slice(&2u32.to_be_bytes());

        let header_end = 8 + 2 * 48;
        let strike0_arr_off = header_end as u32;
        let strike_block_len = 8 + 20; // 1 IndexSubTableArray entry + format 2 subtable
        let strike1_arr_off = (header_end + strike_block_len) as u32;

        for (arr_off, ppem) in [(strike0_arr_off, 32u8), (strike1_arr_off, 128u8)] {
            let mut rec = [0u8; 48];
            rec[0..4].copy_from_slice(&arr_off.to_be_bytes());
            rec[4..8].copy_from_slice(&(strike_block_len as u32).to_be_bytes());
            rec[8..12].copy_from_slice(&1u32.to_be_bytes());
            rec[44] = ppem;
            rec[45] = ppem;
            cblc.extend_from_slice(&rec);
        }

        for (img_off, img_size) in [(4u32, 64u32), (68u32, 4096u32)] {
            // IndexSubTableArray: firstGlyph=1, lastGlyph=1, additionalOffset=8
            cblc.extend_from_slice(&1u16.to_be_bytes());
            cblc.extend_from_slice(&1u16.to_be_bytes());
            cblc.extend_from_slice(&8u32.to_be_bytes());
            // IndexSubTable Format 2: indexFormat=2, imageFormat=17, imageDataOffset, imageSize, bigMetrics[8]
            cblc.extend_from_slice(&2u16.to_be_bytes());
            cblc.extend_from_slice(&17u16.to_be_bytes());
            cblc.extend_from_slice(&img_off.to_be_bytes());
            cblc.extend_from_slice(&img_size.to_be_bytes());
            cblc.extend_from_slice(&[0u8; 8]);
        }

        let mut cbdt = vec![0x00, 0x03, 0x00, 0x00];
        cbdt.extend(std::iter::repeat_n(0xAA, 64));
        cbdt.extend(std::iter::repeat_n(0xBB, 4096));
        (cblc, cbdt)
    }

    #[test]
    fn estimate_eblc_cbdt_and_materialize_from_slice_enforce_budget_before_allocating() {
        let (cblc, cbdt) = synthetic_two_strike_cblc_cbdt();
        let all_min = estimate_eblc_cbdt_min_data_bytes(
            &cblc,
            BitmapStrikeFilter::All,
            &NoopCheckpoint,
            Stage::Load,
        )
        .unwrap();
        assert_eq!(all_min, Some(4 + 64 + 4096));

        let pruned_min = estimate_eblc_cbdt_min_data_bytes(
            &cblc,
            BitmapStrikeFilter::NearestSingle { target_ppem: 32 },
            &NoopCheckpoint,
            Stage::Repackage,
        )
        .unwrap();
        assert_eq!(pruned_min, Some(4 + 64));

        let unbounded = FontByteBudget::new(ResourceKind::ResidentBytes, 0, usize::MAX);
        let BitmapPairPlan::Pruned { data_plan, .. } = plan_eblc_cbdt_prune(
            &cblc,
            [0x00, 0x03, 0x00, 0x00],
            cbdt.len() as u32,
            BitmapStrikeFilter::NearestSingle { target_ppem: 128 },
            unbounded,
            &NoopCheckpoint,
        )
        .unwrap() else {
            panic!("expected pruned plan");
        };
        assert_eq!(data_plan.total_len, 4 + 4096);

        // Reject BEFORE allocating when base_size + padded(total_len) exceeds budget.
        let tight = FontByteBudget::new(ResourceKind::ResidentBytes, 0, 1024);
        let err = data_plan
            .materialize_from_slice(&cbdt, 64, tight, &NoopCheckpoint)
            .unwrap_err();
        assert_eq!(
            err.resource_limit().map(|l| l.resource),
            Some(ResourceKind::ResidentBytes)
        );

        // Succeeds when budget covers base_size + padded(total_len).
        let roomy = FontByteBudget::new(ResourceKind::ResidentBytes, 0, 8192);
        let out = data_plan
            .materialize_from_slice(&cbdt, 64, roomy, &NoopCheckpoint)
            .unwrap();
        assert_eq!(out.len(), 4 + 4096);
        assert!(out[4..].iter().all(|&b| b == 0xBB));
    }

    #[test]
    fn aliased_subtable_cblc_amplification_bomb_is_rejected_before_oom() {
        // Craft a ~68 KiB CBLC with 2 strikes where kept strike 0 has 200 IndexSubTableArray
        // entries all aliasing the SAME 64 KiB format-1 subtable (16,384 glyphs -> 12.8 MiB
        // expanded, exceeding MAX_CBLC_TABLE_BYTES = 8 MiB).
        let num_aliased_subtables: u32 = 200;
        let glyph_count: u16 = 16_384; // first=1, last=16384 -> 16385 * 4 = 65,540 bytes
        let header_end = 8usize + 2 * 48;
        let arr0_off = header_end as u32;
        let sub0_rel = (num_aliased_subtables as usize * 8) as u32;
        let sub0_bytes = 8 + (usize::from(glyph_count) + 1) * 4;
        let strike0_size = (sub0_rel as usize + sub0_bytes) as u32;
        let arr1_off = arr0_off + strike0_size;

        let mut cblc = Vec::new();
        cblc.extend_from_slice(&3u16.to_be_bytes());
        cblc.extend_from_slice(&0u16.to_be_bytes());
        cblc.extend_from_slice(&2u32.to_be_bytes());

        // Strike 0 (ppem 32): 200 aliased subtables.
        let mut rec0 = [0u8; 48];
        rec0[0..4].copy_from_slice(&arr0_off.to_be_bytes());
        rec0[4..8].copy_from_slice(&strike0_size.to_be_bytes());
        rec0[8..12].copy_from_slice(&num_aliased_subtables.to_be_bytes());
        rec0[44] = 32;
        rec0[45] = 32;
        cblc.extend_from_slice(&rec0);

        // Strike 1 (ppem 128): 1 minimal format-2 subtable (dropped by filter).
        let mut rec1 = [0u8; 48];
        rec1[0..4].copy_from_slice(&arr1_off.to_be_bytes());
        rec1[4..8].copy_from_slice(&(28u32).to_be_bytes());
        rec1[8..12].copy_from_slice(&1u32.to_be_bytes());
        rec1[44] = 128;
        rec1[45] = 128;
        cblc.extend_from_slice(&rec1);

        // Strike 0 IndexSubTableArray: 200 entries pointing to the same `sub0_rel`.
        for _ in 0..num_aliased_subtables {
            cblc.extend_from_slice(&1u16.to_be_bytes());
            cblc.extend_from_slice(&glyph_count.to_be_bytes());
            cblc.extend_from_slice(&sub0_rel.to_be_bytes());
        }
        // Single shared format-1 IndexSubTable (all glyphs zero-length at CBDT offset 4).
        cblc.extend_from_slice(&1u16.to_be_bytes());
        cblc.extend_from_slice(&17u16.to_be_bytes());
        cblc.extend_from_slice(&4u32.to_be_bytes());
        cblc.resize(cblc.len() + (usize::from(glyph_count) + 1) * 4, 0);

        // Strike 1 IndexSubTableArray + format-2 subtable.
        cblc.extend_from_slice(&1u16.to_be_bytes());
        cblc.extend_from_slice(&1u16.to_be_bytes());
        cblc.extend_from_slice(&8u32.to_be_bytes());
        cblc.extend_from_slice(&2u16.to_be_bytes());
        cblc.extend_from_slice(&17u16.to_be_bytes());
        cblc.extend_from_slice(&4u32.to_be_bytes());
        cblc.extend_from_slice(&0u32.to_be_bytes());
        cblc.extend_from_slice(&[0u8; 8]);

        assert!(cblc.len() < 128 * 1024);

        // Tight resident budget fails fast with LimitExceeded(ResidentBytes).
        let tight = FontByteBudget::new(ResourceKind::ResidentBytes, 0, 256 * 1024);
        let err = plan_eblc_cbdt_prune(
            &cblc,
            [0x00, 0x03, 0x00, 0x00],
            64,
            BitmapStrikeFilter::NearestSingle { target_ppem: 32 },
            tight,
            &NoopCheckpoint,
        )
        .err()
        .expect("tight budget must reject aliased CBLC expansion");
        assert_eq!(
            err.resource_limit().map(|l| l.resource),
            Some(ResourceKind::ResidentBytes)
        );

        // Unbounded resident budget still hits MAX_CBLC_TABLE_BYTES with InvalidFont.
        let unbounded = FontByteBudget::new(ResourceKind::ResidentBytes, 0, usize::MAX);
        let err = plan_eblc_cbdt_prune(
            &cblc,
            [0x00, 0x03, 0x00, 0x00],
            64,
            BitmapStrikeFilter::NearestSingle { target_ppem: 32 },
            unbounded,
            &NoopCheckpoint,
        )
        .err()
        .expect("safety cap must reject aliased CBLC expansion above 8 MiB");
        assert_eq!(err.kind(), crate::ErrorKind::InvalidFont);
    }

    #[test]
    fn unsupported_sbix_and_cblc_versions_fall_back_conservatively() {
        // Unsupported sbix version = 2 -> KeepOriginal.
        let mut sbix = Vec::new();
        sbix.extend_from_slice(&2u16.to_be_bytes()); // unsupported version
        sbix.extend_from_slice(&1u16.to_be_bytes()); // flags
        sbix.extend_from_slice(&2u32.to_be_bytes()); // numStrikes
        sbix.extend_from_slice(&16u32.to_be_bytes());
        sbix.extend_from_slice(&24u32.to_be_bytes());
        sbix.extend_from_slice(&[0u8; 16]);
        let sbix_plan = plan_sbix_prune(
            sbix.len() as u32,
            BitmapStrikeFilter::NearestSingle { target_ppem: 32 },
            &NoopCheckpoint,
            |off, dest| {
                let start = off as usize;
                dest.copy_from_slice(&sbix[start..start + dest.len()]);
                Ok(())
            },
        )
        .unwrap();
        assert!(matches!(sbix_plan, SbixPlan::KeepOriginal));

        // Unsupported CBLC major version = 4 -> KeepOriginal & Ok(None).
        let (mut cblc, cbdt) = synthetic_two_strike_cblc_cbdt();
        cblc[0..2].copy_from_slice(&4u16.to_be_bytes());
        let unbounded = FontByteBudget::new(ResourceKind::ResidentBytes, 0, usize::MAX);
        let pair_plan = plan_eblc_cbdt_prune(
            &cblc,
            [0x00, 0x03, 0x00, 0x00],
            cbdt.len() as u32,
            BitmapStrikeFilter::NearestSingle { target_ppem: 32 },
            unbounded,
            &NoopCheckpoint,
        )
        .unwrap();
        assert!(matches!(pair_plan, BitmapPairPlan::KeepOriginal));
        assert_eq!(
            estimate_eblc_cbdt_min_data_bytes(
                &cblc,
                BitmapStrikeFilter::All,
                &NoopCheckpoint,
                Stage::Load,
            )
            .unwrap(),
            None
        );
    }
}
