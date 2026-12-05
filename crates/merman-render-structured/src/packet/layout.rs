use merman_model::{
    OperationControl, OperationLedgerError, OperationPhase,
    families::packet::{PacketDiagramModel, checked_packet_label_bytes},
    presentation::PresentationConfig,
};
use merman_render_core::{
    Bounds, Error, Result, entities::decode_mermaid_entities_for_render_text,
    resources::OperationWorkMeter, text::TextMeasurer,
};

use super::{
    PacketBlockLayout, PacketDiagramLayout, PacketStyle, PacketWordLayout,
    config::{PacketBitOrder, PacketConfigView, PacketLayoutSettings},
    terminal_title,
};

pub fn layout_packet_diagram_typed(
    model: &PacketDiagramModel,
    diagram_title: Option<&str>,
    effective_config: &PresentationConfig,
) -> Result<PacketDiagramLayout> {
    layout_packet_diagram_typed_controlled(
        model,
        diagram_title,
        effective_config,
        &OperationControl::new(),
    )
}

pub fn layout_packet_diagram_typed_controlled(
    model: &PacketDiagramModel,
    diagram_title: Option<&str>,
    effective_config: &PresentationConfig,
    control: &OperationControl,
) -> Result<PacketDiagramLayout> {
    layout_packet_diagram_inner(model, diagram_title, effective_config, control, None)
}

/// Applies width and host typography before computing the native packet grid.
pub fn prepare_packet_diagram(
    model: &PacketDiagramModel,
    diagram_title: Option<&str>,
    effective_config: &PresentationConfig,
    style: &PacketStyle,
    measurer: Option<&dyn TextMeasurer>,
    fit_width: Option<f64>,
    meter: &OperationWorkMeter,
) -> Result<PacketDiagramLayout> {
    layout_packet_diagram_inner(
        model,
        diagram_title,
        effective_config,
        meter.control(),
        Some(PacketAdaptation {
            style,
            measurer,
            fit_width,
            meter,
        }),
    )
}

struct PacketAdaptation<'a> {
    style: &'a PacketStyle,
    measurer: Option<&'a dyn TextMeasurer>,
    fit_width: Option<f64>,
    meter: &'a OperationWorkMeter,
}

fn layout_packet_diagram_inner(
    model: &PacketDiagramModel,
    diagram_title: Option<&str>,
    effective_config: &PresentationConfig,
    control: &OperationControl,
    adaptation: Option<PacketAdaptation<'_>>,
) -> Result<PacketDiagramLayout> {
    let checkpoint = || {
        control
            .terminal_checkpoint_at(OperationPhase::Layout)
            .map_err(packet_operation_error)
    };
    checkpoint()?;
    let mut cfg = PacketConfigView::new(effective_config)
        .layout_settings()
        .map_err(|error| Error::InvalidModel {
            message: error.to_string(),
        })?;
    let mut label_bytes = 0;
    for (index, block) in model.packet.iter().flatten().enumerate() {
        if index.is_multiple_of(128) {
            checkpoint()?;
        }
        label_bytes = checked_packet_label_bytes(
            label_bytes,
            block.label.len(),
            1,
            OperationPhase::Layout,
            control,
        )
        .map_err(packet_operation_error)?;
    }

    if let Some(adaptation) = adaptation {
        adaptation.apply(&mut cfg, model, terminal_title(model, diagram_title))?;
    }
    let total_row_height = cfg.row_height + cfg.padding_y;
    let has_title = terminal_title(model, diagram_title).is_some();

    let words_count = model.packet.len();
    let svg_height = total_row_height * ((words_count + 1) as f64)
        - if has_title { 0.0 } else { cfg.row_height };
    let svg_width = cfg.bit_width * cfg.bits_per_row + 2.0;

    let mut words: Vec<PacketWordLayout> = Vec::new();
    let mut smallest_span = f64::INFINITY;
    for (row_number, word) in model.packet.iter().enumerate() {
        if row_number.is_multiple_of(128) {
            checkpoint()?;
        }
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

impl PacketAdaptation<'_> {
    fn apply(
        self,
        cfg: &mut PacketLayoutSettings,
        model: &PacketDiagramModel,
        title: Option<&str>,
    ) -> Result<()> {
        if let Some(measurer) = self.measurer {
            let styles = self.style.text_styles();
            for block in model.packet.iter().flatten() {
                self.meter.charge(1 + block.label.len().div_ceil(32))?;
                let label = decode_mermaid_entities_for_render_text(&block.label);
                let metrics = measurer.measure(&label, &styles.label);
                let mut required_width = metrics.width + 2.0;
                cfg.row_height = cfg.row_height.max(metrics.height + 2.0);
                if cfg.show_bits {
                    let mut buffer = ryu_js::Buffer::new();
                    for bit in [block.start, block.end] {
                        let text = buffer.format(bit);
                        let metrics = measurer.measure(text, &styles.byte);
                        // A multi-bit field has an index at both ends.
                        required_width = required_width.max(metrics.width * 2.0 + 2.0);
                        cfg.padding_y = cfg.padding_y.max(metrics.height + 2.0);
                    }
                }
                let bits = block.end - block.start + 1.0;
                if bits > 0.0 {
                    cfg.bit_width = cfg.bit_width.max((required_width + cfg.padding_x) / bits);
                }
            }
            if let Some(title) = title {
                cfg.row_height = cfg
                    .row_height
                    .max(measurer.measure(title, &styles.title).height + 2.0);
            }
            self.meter.checkpoint(OperationPhase::Layout)?;
        }
        if let Some(width) = self.fit_width {
            // Row membership comes from the parser. Fit the existing columns while retaining
            // the same inclusive bit ranges and per-field spacing.
            cfg.bit_width = cfg
                .bit_width
                .min(((width - 2.0) / cfg.bits_per_row).max(1.0));
        }
        Ok(())
    }
}

fn packet_operation_error(error: OperationLedgerError) -> Error {
    match error {
        OperationLedgerError::Cancelled(error) => Error::Cancelled(error),
        error => Error::OperationResourceTerminal(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_model::{
        OperationLedgerError, OperationResourceDomain,
        families::packet::{
            MAX_PACKET_EXPANDED_LABEL_BYTES, PACKET_EXPANDED_LABEL_BYTES_LIMIT_ID, PacketBlock,
        },
    };

    #[test]
    fn packet_layout_rejects_over_budget_owned_labels_from_manual_models() {
        let model = PacketDiagramModel {
            packet: vec![vec![PacketBlock {
                start: 0.0,
                end: 0.0,
                bits: 1.0,
                label: "é".repeat(MAX_PACKET_EXPANDED_LABEL_BYTES / 2 + 1),
            }]],
            ..PacketDiagramModel::default()
        };
        let control = OperationControl::new();
        let config = PresentationConfig::empty_object();
        let error =
            layout_packet_diagram_typed_controlled(&model, None, &config, &control).unwrap_err();
        let Error::OperationResourceTerminal(OperationLedgerError::ResourceLimitExceeded(details)) =
            error
        else {
            panic!("expected typed Packet resource limit, got {error:?}");
        };
        assert_eq!(details.id, PACKET_EXPANDED_LABEL_BYTES_LIMIT_ID);
        assert_eq!(details.phase, OperationPhase::Layout);
        assert_eq!(details.provenance.domain, OperationResourceDomain::Render);
        assert_eq!(details.limit, MAX_PACKET_EXPANDED_LABEL_BYTES as u64);
        assert_eq!(details.consumed + details.requested, details.limit + 2);
        let terminal = OperationLedgerError::ResourceLimitExceeded(details);
        control.cancel();
        assert_eq!(
            control.terminal_checkpoint_at(OperationPhase::Emit),
            Err(terminal.clone())
        );
        let replay = layout_packet_diagram_typed_controlled(
            &PacketDiagramModel::default(),
            None,
            &config,
            &control,
        )
        .unwrap_err();
        assert!(matches!(replay, Error::OperationResourceTerminal(error) if error == terminal));
    }
}
