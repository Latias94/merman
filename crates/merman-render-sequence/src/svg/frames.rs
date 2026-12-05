use super::SequenceEmitCheckpoints;
use super::geometry::node_left_top;
use super::model::SequenceSvgModel;
use super::prelude::*;
use crate::frame::SequenceFrameLayout;
use crate::preparation::SequenceNativeStyle;
#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
use crate::preparation::{SequenceCompatBinding, prepare_sequence_text_line};
use merman_model::families::sequence::{SequenceControlKind, SequenceControlRole, SequenceMessage};
#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
use merman_render_core::text::line_break::split_mermaid_common_br_lines;
use rustc_hash::FxHashMap;

#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
#[derive(Debug, Clone, Copy)]
pub(super) struct SequenceFrameRenderOptions<'a> {
    pub(super) actor_text_style: &'a TextStyle,
    pub(super) boxes: &'a [crate::model::SequenceParticipantBoxLayout],
    pub(super) box_indices: &'a [Option<usize>],
    pub(super) rect_default_fill: &'a str,
    pub(super) native_frames: Option<(&'a SequenceNativeStyle, &'a [SequenceFrameLayout])>,
}

#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
pub(super) fn builtin_box_paint_bounds(
    boxes: &[crate::model::SequenceParticipantBoxLayout],
    theme: &SequenceCompatBinding,
    checkpoints: SequenceEmitCheckpoints<'_>,
) -> Result<Option<Bounds>> {
    if !theme.is_neo || theme.drop_shadow.as_str() != "url(#drop-shadow)" {
        return Ok(None);
    }
    let mut bounds: Option<Bounds> = None;
    for (index, box_layout) in boxes.iter().enumerate() {
        checkpoints.checkpoint_loop(index)?;
        let [x, y, width, height] = [
            box_layout.x,
            box_layout.y,
            box_layout.width,
            box_layout.height,
        ];
        // Box frames use SVG's default one-pixel stroke and the emitted zero-blur Neo filter.
        let paint =
            super::actor_effect::builtin_neo_rect_paint_bounds([x, y, width, height], 1.0, true);
        if let Some(bounds) = &mut bounds {
            bounds.min_x = bounds.min_x.min(paint.min_x);
            bounds.min_y = bounds.min_y.min(paint.min_y);
            bounds.max_x = bounds.max_x.max(paint.max_x);
            bounds.max_y = bounds.max_y.max(paint.max_y);
        } else {
            bounds = Some(paint);
        }
    }
    Ok(bounds)
}

#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
pub(super) fn render_sequence_backgrounds(
    out: &mut impl SvgOutput,
    model: &SequenceSvgModel,
    nodes_by_id: &FxHashMap<&str, &LayoutNode>,
    options: SequenceFrameRenderOptions<'_>,
    label_ctx: &super::actor_shapes::ActorLabelContext<'_>,
    checkpoints: SequenceEmitCheckpoints<'_>,
) -> Result<()> {
    let actor_typography = label_ctx.typography;
    // Mermaid renders "box" frames as root-level `<g><rect class="rect"/>...</g>` nodes before actors.
    // Mermaid renders boxes "behind" other elements; multiple boxes end up reversed in DOM order.
    checkpoints.checkpoint()?;
    for (emission_index, (_, box_index)) in model
        .boxes
        .iter()
        .zip(options.box_indices)
        .rev()
        .enumerate()
    {
        checkpoints.checkpoint_loop(emission_index)?;
        let Some(box_index) = *box_index else {
            continue;
        };
        let box_layout = &options.boxes[box_index];
        out.push_str("<g>");
        let stroke = if options.native_frames.is_some() {
            "rgba(0, 0, 0, 0.5)"
        } else {
            "rgb(0,0,0, 0.5)"
        };
        let _ = write!(
            out,
            r#"<rect x="{x}" y="{y}" fill="{fill}" stroke="{stroke}" width="{w}" height="{h}" class="rect"/>"#,
            x = fmt(box_layout.x),
            y = fmt(box_layout.y),
            w = fmt(box_layout.width),
            h = fmt(box_layout.height),
            fill = escape_attr_display(&box_layout.fill),
        );
        if let Some(title) = box_layout.title.as_ref() {
            let cx = title.x;
            let text_y = title.y;
            let lines = split_mermaid_common_br_lines(&title.text);
            let count = lines.len().max(1) as f64;
            for (index, raw) in lines.into_iter().enumerate() {
                checkpoints.checkpoint_loop(index)?;
                let decoded = prepare_sequence_text_line(raw);
                let name = decoded.as_ref();
                let dy = (index as f64 - (count - 1.0) / 2.0) * options.actor_text_style.font_size;
                let style = actor_typography.terminal_style(
                    "text-anchor: middle",
                    format!(
                        "text-anchor: middle; {}",
                        super::settings::sequence_text_style_attribute(options.actor_text_style)
                    ),
                );
                let _ = write!(
                    out,
                    r#"<text x="{x}" y="{y}" dominant-baseline="central" alignment-baseline="central" class="text" style="{style}"><tspan x="{x}" dy="{dy}">{text}</tspan></text>"#,
                    x = fmt(cx),
                    y = fmt(text_y),
                    dy = fmt(dy),
                    style = escape_attr_display(&style),
                    text = super::escape_prepared_text(name)
                );
                out.checkpoint()?;
            }
        }
        out.push_str("</g>");
    }

    visit_block_backgrounds(
        model,
        nodes_by_id,
        options.rect_default_fill,
        options.native_frames,
        checkpoints,
        |background| {
            background.write(out);
            Ok(())
        },
    )
}

pub(super) fn visit_block_backgrounds<'a, E: From<Error>>(
    model: &'a SequenceSvgModel,
    nodes_by_id: &FxHashMap<&str, &LayoutNode>,
    rect_default_fill: &'a str,
    native_frames: Option<(&'a SequenceNativeStyle, &'a [SequenceFrameLayout])>,
    checkpoints: SequenceEmitCheckpoints<'_>,
    mut visit: impl FnMut(Background<'a>) -> std::result::Result<(), E>,
) -> std::result::Result<(), E> {
    let mut native_frames =
        native_frames.map(|(native, frames)| (native, frames.iter().peekable()));
    let mut layers = vec![BackgroundLayer::default()];
    let mut parents = vec![0];
    for (index, message) in model.messages.iter().enumerate() {
        checkpoints.checkpoint_loop(index)?;
        let Some(control) = message.control_semantics() else {
            continue;
        };
        match control.role {
            SequenceControlRole::Start => {
                let background = if control.kind == SequenceControlKind::Rect {
                    RectBlock::for_message(message, nodes_by_id, rect_default_fill)
                        .map(Background::Rect)
                } else if let Some((native, frames)) = &mut native_frames {
                    frames
                        .next_if(|frame| frame.id == message.id)
                        .map(|frame| Background::Control(frame, native))
                } else {
                    None
                };
                let parent = *parents.last().expect("background root");
                let layer = if background.is_some() {
                    let layer = layers.len();
                    let previous_sibling = layers[parent].last_child.replace(layer);
                    layers.push(BackgroundLayer {
                        background,
                        previous_sibling,
                        last_child: None,
                    });
                    layer
                } else {
                    parent
                };
                parents.push(layer);
            }
            SequenceControlRole::End if parents.len() > 1 => {
                parents.pop();
            }
            _ => {}
        }
    }

    // Paint a parent before its children. Paint siblings from last to first so an earlier
    // rect keeps priority where two adjacent backgrounds overlap.
    let mut pending: Vec<_> = layers[0].last_child.into_iter().collect();
    while let Some(index) = pending.pop() {
        checkpoints.checkpoint()?;
        let layer = &mut layers[index];
        visit(layer.background.take().expect("visible background layer"))?;
        pending.extend(layer.previous_sibling);
        pending.extend(layer.last_child);
    }
    checkpoints.checkpoint().map_err(E::from)
}

pub(super) enum Background<'a> {
    Control(&'a SequenceFrameLayout, &'a SequenceNativeStyle),
    Rect(RectBlock<'a>),
}

#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
impl Background<'_> {
    #[cfg(all(feature = "diagram-sequence", feature = "svg"))]
    fn write(self, out: &mut impl SvgOutput) {
        match self {
            Self::Control(frame, native) => {
                let _ = write!(
                    out,
                    r#"<rect class="merman-sequence-frame-surface" x="{}" y="{}" width="{}" height="{}" rx="{}" fill="{}"/>"#,
                    fmt(frame.x),
                    fmt(frame.y),
                    fmt(frame.width),
                    fmt(frame.height),
                    fmt(native.form.container_radius),
                    native.container,
                );
            }
            Self::Rect(rect) => rect.write(out),
        }
    }
}

#[derive(Default)]
struct BackgroundLayer<'a> {
    background: Option<Background<'a>>,
    previous_sibling: Option<usize>,
    last_child: Option<usize>,
}

pub(super) struct RectBlock<'a> {
    pub(super) fill: &'a str,
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) width: f64,
    pub(super) height: f64,
}

impl<'a> RectBlock<'a> {
    fn for_message(
        message: &'a SequenceMessage,
        nodes_by_id: &FxHashMap<&str, &LayoutNode>,
        default_fill: &'a str,
    ) -> Option<Self> {
        let control = message.control_semantics()?;
        if control.kind != SequenceControlKind::Rect || control.role != SequenceControlRole::Start {
            return None;
        }
        let node_id = format!("rect-{}", message.id);
        let node = nodes_by_id.get(node_id.as_str()).copied()?;
        let (x, y) = node_left_top(node);
        let explicit_fill = message.message_text();
        let fill = if explicit_fill.is_empty() {
            default_fill
        } else {
            explicit_fill
        };
        Some(Self {
            fill,
            x,
            y,
            width: node.width,
            height: node.height,
        })
    }

    #[cfg(all(feature = "diagram-sequence", feature = "svg"))]
    fn write(self, out: &mut impl SvgOutput) {
        let _ = write!(
            out,
            r#"<rect x="{x}" y="{y}" fill="{fill}" width="{w}" height="{h}" class="rect"/>"#,
            x = fmt(self.x),
            y = fmt(self.y),
            w = fmt(self.width),
            h = fmt(self.height),
            fill = escape_attr_display(self.fill)
        );
    }
}

#[cfg(all(test, feature = "diagram-sequence", feature = "svg"))]
mod tests {
    use super::*;
    use merman_core::{MermaidEngine, ParseOptions};
    use merman_model::presentation::RenderSemanticModel;
    use merman_render_core::{
        resources::{OperationWorkMeter, RenderResourcePolicy},
        root_svg::RootViewportContext,
        text::DeterministicTextMeasurer,
    };
    use std::sync::Arc;

    const NESTED_RECTS: &str = "sequenceDiagram\nparticipant A\nparticipant B\nrect red\nA->>A: Outer\nrect blue\nend\nend\nrect green\nA->>B: Sibling\nend";

    #[test]
    fn sequence_rect_paint_order_handles_the_geometric_comparison_cycle() {
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(NESTED_RECTS, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let RenderSemanticModel::Sequence(model) = parsed.model() else {
            panic!("expected Sequence model");
        };
        let nodes: Vec<_> = model
            .messages
            .iter()
            .filter(|message| {
                message.control_semantics().is_some_and(|control| {
                    control.kind == SequenceControlKind::Rect
                        && control.role == SequenceControlRole::Start
                })
            })
            .zip([
                [0.0, 0.0, 10.0, 10.0],
                [2.0, 6.0, 2.0, 2.0],
                [8.0, 3.0, 5.0, 4.0],
            ])
            .map(|(message, [left, top, width, height])| LayoutNode {
                id: format!("rect-{}", message.id),
                x: left + width / 2.0,
                y: top + height / 2.0,
                width,
                height,
                is_cluster: false,
                label_width: None,
                label_height: None,
            })
            .collect();
        let nodes_by_id = nodes.iter().map(|node| (node.id.as_str(), node)).collect();
        let meter = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        let mut fills = Vec::new();
        visit_block_backgrounds::<Error>(
            model,
            &nodes_by_id,
            "white",
            None,
            SequenceEmitCheckpoints::for_emit(&meter),
            |background| {
                if let Background::Rect(rect) = background {
                    fills.push(rect.fill);
                }
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(fills, ["green", "red", "blue"]);
    }

    #[test]
    fn sequence_renders_nested_empty_rect_and_overlapping_sibling_as_valid_svg() {
        use crate::{
            preparation::prepare_sequence_diagram_typed_with_title_and_work_meter,
            svg::{SequenceSvgRequest, render_parity},
        };
        use merman_model::family::DiagramFamilyId;

        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(NESTED_RECTS, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let RenderSemanticModel::Sequence(model) = parsed.model() else {
            panic!("expected Sequence model");
        };
        let config = &parsed.metadata().effective_config;
        let meter = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input(),
        ));
        let measurer = DeterministicTextMeasurer::default();
        let prepared = prepare_sequence_diagram_typed_with_title_and_work_meter(
            model,
            None,
            config,
            None,
            &measurer,
            None,
            Arc::clone(&meter),
        )
        .unwrap();
        let diagram_id = SvgDiagramId::new("nested-rects").unwrap();
        let svg = render_parity(SequenceSvgRequest {
            prepared: &prepared,
            semantic: model,
            config,
            measurer: &measurer,
            diagram_id,
            viewport: RootViewportContext::new(DiagramFamilyId::SEQUENCE, diagram_id),
            work_meter: &meter,
            canvas_background: None,
        })
        .unwrap();
        let document = roxmltree::Document::parse(svg.as_str()).unwrap();
        let fills: Vec<_> = document
            .root_element()
            .children()
            .filter(|node| node.has_tag_name("rect") && node.attribute("class") == Some("rect"))
            .filter_map(|node| node.attribute("fill"))
            .collect();
        assert_eq!(fills, ["green", "red", "blue"]);
    }
}
