//! Fixed bit coordinates. Authored labels never participate in field geometry.

use super::{PacketSettings, ResourceContext};
use crate::operation::AsciiExecution;
use crate::safe_text::terminal_single_line_text_requires_normalization;
use crate::text::display_width_with_profile;
use crate::{AsciiError, AsciiRenderOptions, AsciiResourceLimitId, Result};
use merman_ascii_core::{
    AsciiColorRole as Role,
    canvas::Canvas,
    primitives::{Glyphs, label},
};
use merman_model::OperationPhase;
use merman_model::families::packet::{PacketBlock, PacketDiagramModel};

const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
const CELLS_PER_BIT: usize = 2;

/// Numeric DB values outside this domain remain exact records, never allocation counts.
pub(super) fn last_bit(
    model: &PacketDiagramModel,
    settings: PacketSettings,
    resources: &ResourceContext,
) -> Result<Option<u64>> {
    resources.checkpoint()?;
    if settings.bits_per_row.is_none() {
        return Ok(None);
    }
    let mut last = None;
    for row in &model.packet {
        resources.charge_layout_work(1)?;
        for block in row {
            resources.charge_layout_work(1)?;
            if !coordinate(block.start)
                || !coordinate(block.end)
                || block.end < block.start
                || !block.bits.is_finite()
                || block.bits < 0.0
                || block.bits.fract() != 0.0
            {
                return Ok(None);
            }
            let start = block.start as u64;
            if last.is_some_and(|last| start <= last) {
                return Ok(None);
            }
            last = Some(block.end as u64);
        }
    }
    Ok(last)
}

fn coordinate(value: f64) -> bool {
    (0.0..=MAX_SAFE_INTEGER).contains(&value) && value.fract() == 0.0
}

struct Span<'a> {
    start: u64,
    end: u64,
    block: Option<&'a PacketBlock>,
    inline_width: Option<usize>,
}

impl Span<'_> {
    fn interior_width(&self) -> usize {
        (self.end - self.start + 1) as usize * CELLS_PER_BIT - 1
    }
}

pub(super) fn draw(
    model: &PacketDiagramModel,
    last_bit: u64,
    settings: PacketSettings,
    options: &AsciiRenderOptions,
    resources: &ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    let bits_per_row = settings.bits_per_row.expect("admitted spatial settings");

    let rows = usize::try_from(last_bit / bits_per_row as u64 + 1)
        .map_err(|_| resources.overflow(AsciiResourceLimitId::MaxGridCells))?;
    let width = bits_per_row * CELLS_PER_BIT + 1;
    let digits = resources
        .checked_grid_mul(rows, bits_per_row)?
        .saturating_sub(1)
        .to_string()
        .len()
        .max(2);
    // Large absolute offsets fit more compactly as a range than as a row per digit.
    let range_header = digits > 2 && 2 * digits + 2 <= width;
    let number_rows = if !settings.show_bits {
        0
    } else if range_header {
        1
    } else {
        digits
    };
    let height = resources.checked_grid_mul(rows, 3 + number_rows)?;
    resources.grid_extent(width, height)?;
    resources.charge_layout_work_product(rows, bits_per_row)?;

    let mut plan: Vec<Vec<Span<'_>>> = Vec::new();
    plan.try_reserve_exact(rows)
        .map_err(|_| AsciiError::allocation_failed("ascii_packet_grid"))?;
    let mut blocks = model.packet.iter().flatten().peekable();
    let mut inline_width = None;
    for row in 0..rows {
        execution.checkpoint_loop(OperationPhase::Layout, row)?;
        let mut spans = Vec::new();
        let mut cursor = row as u64 * bits_per_row as u64;
        let row_end = cursor + bits_per_row as u64;
        while cursor < row_end {
            let (end, block) = match blocks.peek() {
                Some(block) if cursor >= block.start as u64 => {
                    ((block.end as u64 + 1).min(row_end), Some(*block))
                }
                next => (
                    next.map_or(row_end, |block| block.start as u64)
                        .min(row_end),
                    None,
                ),
            };
            let span_width = if let Some(block) = block {
                if cursor == block.start as u64 {
                    let last = block.end as u64;
                    let max_bits = match last / bits_per_row as u64 - row as u64 {
                        0 => end - cursor,
                        1 => (row_end - cursor).max(last % bits_per_row as u64 + 1),
                        _ => bits_per_row as u64,
                    };
                    inline_width = inline_label_width(
                        &block.label,
                        max_bits as usize * CELLS_PER_BIT - 1,
                        options,
                        resources,
                    )?;
                }
                inline_width
            } else {
                None
            };
            spans
                .try_reserve(1)
                .map_err(|_| AsciiError::allocation_failed("ascii_packet_grid"))?;
            spans.push(Span {
                start: cursor,
                end: end - 1,
                block,
                inline_width: span_width,
            });
            if block.is_some_and(|block| end > block.end as u64) {
                blocks.next();
            }
            cursor = end;
        }
        if settings.descending {
            spans.reverse();
        }
        plan.push(spans);
    }

    let glyphs = Glyphs::new(options);
    let mut notes = Vec::new();
    let mut legend = Vec::new();
    let mut top = 0;
    if let Some(title) = &model.title {
        notes = label::wrap(title, width, options, resources)?;
        top = notes.len();
    }
    for row in &plan {
        for span in row {
            if let Some(block) = span.block
                && span.start == block.start as u64
                && (span.inline_width.is_none() || block.bits != block.end - block.start + 1.0)
            {
                let note = format!(
                    "* {}..{} ({} bits)  {}",
                    span.start,
                    block.end,
                    ryu_js::Buffer::new().format(block.bits),
                    block.label.replace('\n', "\\n")
                );
                legend.extend(label::wrap(&note, width, options, resources)?);
            }
        }
    }
    let stride = 3 + number_rows;
    let grid_height = resources.checked_grid_mul(rows, stride)?;
    let height = resources.checked_grid_add(grid_height, top + legend.len())?;
    execution.admit_primary_extent(width, height, options.terminal_width_profile)?;
    let mut canvas = Canvas::try_with_controlled_resources(
        width,
        height,
        options.terminal_width_profile,
        resources,
    )?;
    for (y, note) in notes.iter().enumerate() {
        canvas.write_text_role(0, y, note, Role::Title)?;
    }
    for (index, row) in plan.iter().enumerate() {
        resources.checkpoint()?;
        let mut y = top + index * stride;
        if settings.show_bits && range_header {
            let first = index * bits_per_row;
            let last = first + bits_per_row - 1;
            let (left, right) = if settings.descending {
                (last, first)
            } else {
                (first, last)
            };
            canvas.write_text_role(0, y, &format!("{left}..{right}"), Role::ChartAxis)?;
            y += 1;
        } else if settings.show_bits {
            for bit in 0..bits_per_row {
                let number = if settings.descending {
                    bits_per_row - 1 - bit
                } else {
                    bit
                };
                let mut absolute = index * bits_per_row + number;
                let x = 1 + bit * CELLS_PER_BIT;
                for digit in (0..digits).rev() {
                    canvas.try_set_role(
                        x,
                        y + digit,
                        char::from(b'0' + (absolute % 10) as u8),
                        Role::ChartAxis,
                    )?;
                    absolute /= 10;
                }
            }
            y += digits;
        }
        let mut x = 0;
        for span in row {
            let available = span.interior_width();
            let right = x + available + 1;
            let role = Role::NodeBorder;
            for (offset, line) in [(0, y), (2, y + 2)] {
                canvas.try_set_role(
                    x,
                    line,
                    if x == 0 {
                        glyphs.sharp[offset]
                    } else {
                        glyphs.tees[offset + 1]
                    },
                    role,
                )?;
                for col in x + 1..right {
                    canvas.try_set_role(col, line, glyphs.horizontal, role)?;
                }
                canvas.try_set_role(right, line, glyphs.sharp[offset + 1], role)?;
            }
            for col in [x, right] {
                canvas.try_set_role(col, y + 1, glyphs.vertical, role)?;
            }
            if let Some(block) = span.block {
                let (text, used) =
                    if let Some(used) = span.inline_width.filter(|&used| used <= available) {
                        (block.label.as_str(), used)
                    } else {
                        ("*", 1)
                    };
                canvas.write_text_role(
                    x + 1 + (available - used) / 2,
                    y + 1,
                    text,
                    Role::ChartSeries(span.start as usize),
                )?;
            } else {
                for col in x + 1..right {
                    canvas.try_set_role(col, y + 1, '.', Role::MutedText)?;
                }
            }
            x = right;
        }
    }
    for (index, note) in legend.iter().enumerate() {
        canvas.write_text_role(0, top + grid_height + index, note, Role::EdgeLabel)?;
    }
    let document_cells = canvas.surface_rows().map(|(cells, _)| cells.len()).sum();
    resources.charge_document_cells(document_cells)?;
    canvas.finish_with_options_with_execution(options, execution.with_trimmed_canvas())
}

fn inline_label_width(
    label: &str,
    available: usize,
    options: &AsciiRenderOptions,
    resources: &ResourceContext,
) -> Result<Option<usize>> {
    if terminal_single_line_text_requires_normalization(label, resources)?
        || label.contains(['|', '│', '┌', '┬', '┐', '└', '┴', '┘', '├', '┼', '┤'])
    {
        return Ok(None);
    }
    let width = display_width_with_profile(label, options.terminal_width_profile);
    Ok((width <= available).then_some(width))
}
