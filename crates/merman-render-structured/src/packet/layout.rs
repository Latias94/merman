use merman_model::{families::packet::PacketDiagramModel, presentation::PresentationConfig};
use merman_render_core::{Bounds, Error, Result};

use super::{
    PacketBlockLayout, PacketDiagramLayout, PacketWordLayout,
    config::{PacketBitOrder, PacketConfigView},
    terminal_title,
};

pub fn layout_packet_diagram_typed(
    model: &PacketDiagramModel,
    diagram_title: Option<&str>,
    effective_config: &PresentationConfig,
) -> Result<PacketDiagramLayout> {
    let cfg = PacketConfigView::new(effective_config)
        .layout_settings()
        .map_err(|error| Error::InvalidModel {
            message: error.to_string(),
        })?;

    let total_row_height = cfg.row_height + cfg.padding_y;
    let has_title = terminal_title(model, diagram_title).is_some();

    let words_count = model.packet.len();
    let svg_height = total_row_height * ((words_count + 1) as f64)
        - if has_title { 0.0 } else { cfg.row_height };
    let svg_width = cfg.bit_width * cfg.bits_per_row + 2.0;

    let mut words: Vec<PacketWordLayout> = Vec::new();
    let mut smallest_span = f64::INFINITY;
    for (row_number, word) in model.packet.iter().enumerate() {
        let word_y = (row_number as f64) * total_row_height + cfg.padding_y;
        let mut blocks: Vec<PacketBlockLayout> = Vec::new();
        for block in word {
            if !block.start.is_finite()
                || !block.end.is_finite()
                || block.start < 0.0
                || block.end < 0.0
            {
                return Err(Error::InvalidModel {
                    message: "Packet geometry requires finite, nonnegative block endpoints"
                        .to_string(),
                });
            }
            // Mermaid draws the inclusive range, independently of the DB's retained `bits`.
            let bits = block.end - block.start + 1.0;
            let first_column = block.start % cfg.bits_per_row;
            // Fractional row boundaries may have end < start while their inclusive extent is
            // positive. Remainders also retain binary64 drift; a second row-containment check
            // would reject valid source fragments and change the selected positioning formula.
            if !bits.is_finite() || bits <= 0.0 {
                return Err(Error::InvalidModel {
                    message: "Packet geometry requires a finite, positive inclusive extent"
                        .to_string(),
                });
            }
            let column = match cfg.bit_order {
                PacketBitOrder::Ascending => first_column,
                PacketBitOrder::Descending => cfg.bits_per_row - first_column - bits,
            };
            let block_x = column * cfg.bit_width + 1.0;
            let width = bits * cfg.bit_width;
            if !block_x.is_finite() || !width.is_finite() {
                return Err(Error::InvalidModel {
                    message: "Packet block geometry must be finite".to_string(),
                });
            }
            smallest_span = smallest_span.min(width);
            blocks.push(PacketBlockLayout {
                start: block.start,
                end: block.end,
                label: block.label.clone(),
                x: block_x,
                y: word_y,
                width,
                height: cfg.row_height,
            });
        }
        words.push(PacketWordLayout { blocks });
    }

    // Keep one gap across the grid. Leave a pixel in the smallest field when possible, or half
    // its span for narrow fractional fields. next_down also reserves space at large magnitudes.
    let padding_x = if cfg.padding_x < smallest_span {
        cfg.padding_x
    } else {
        let reserved_width = (smallest_span / 2.0).min(1.0);
        (smallest_span - reserved_width).min(smallest_span.next_down())
    };
    for block in words.iter_mut().flat_map(|word| &mut word.blocks) {
        block.width -= padding_x;
    }

    Ok(PacketDiagramLayout {
        bounds: Some(Bounds {
            min_x: 0.0,
            min_y: 0.0,
            max_x: svg_width,
            max_y: svg_height.max(1.0),
        }),
        width: svg_width,
        height: svg_height.max(1.0),
        row_height: cfg.row_height,
        padding_x,
        padding_y: cfg.padding_y,
        bit_width: cfg.bit_width,
        bits_per_row: cfg.bits_per_row,
        show_bits: cfg.show_bits,
        words,
    })
}
