use super::SequenceEmitCheckpoints;
use super::arrowhead::ARROWHEAD_REF_X;
#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
use super::math_label::{sequence_katex_label, write_sequence_katex_foreign_object};
use super::model::{SequenceSvgMessagePayload, SequenceSvgModel};
use super::prelude::*;
use crate::activation::sequence_activation_stack_bounds;
#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
use crate::preparation::{
    SEQUENCE_MESSAGE_WRAP_PADDING_SIDES, SequenceDrawnTextNode, SequenceMathHeightMode,
    SequenceResolvedTypography, measure_sequence_drawn_line_height, sequence_drawn_text_style,
    sequence_drawn_text_y,
};
use crate::preparation::{
    SEQUENCE_SELF_MESSAGE_CURVE_ACROSS_PX, SequenceNativeStyle, self_message_return_y,
};
#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
use merman_model::families::sequence::{SequenceCentralDecoration, SequenceMessageStroke};
use merman_model::families::sequence::{
    SequenceMessage, SequenceMessageDirection, SequenceMessageKind, SequenceMessageMarker,
    SequenceSignalSemantics,
};
#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
use merman_render_core::text::line_break::split_mermaid_common_br_lines;
use merman_render_core::{
    LayoutEdge, number_format::canonicalize_number, theme_svg::marker::CanonicalMarkerSpec,
};
use rustc_hash::FxHashMap;
use std::collections::BTreeMap;

#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
const CENTRAL_CONNECTION_CIRCLE_OFFSET: f64 = 16.5;

/// Family-owned message geometry includes the line and its endpoint markers.
#[derive(Default)]
pub(super) struct SequenceMessagePaintPlan {
    pub(super) bounds: Option<Bounds>,
    pub(super) open_marker: Option<CanonicalMarkerSpec>,
    pub(super) uses_open_marker: bool,
}

impl SequenceMessagePaintPlan {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare(
        model: &SequenceSvgModel,
        nodes: &FxHashMap<&str, &LayoutNode>,
        edges: &FxHashMap<&str, &LayoutEdge>,
        native: Option<&SequenceNativeStyle>,
        right_angles: bool,
        actor_height: f64,
        checkpoints: SequenceEmitCheckpoints<'_>,
    ) -> Result<Self> {
        let Some(native) = native else {
            return Ok(Self::default());
        };
        let width = native.connector_width();
        let mut plan = Self {
            open_marker: native.open_marker(),
            ..Self::default()
        };
        for (index, message) in model.messages.iter().enumerate() {
            checkpoints.checkpoint_loop(index)?;
            let Some(semantics) = message.signal_semantics() else {
                continue;
            };
            let (Some(from), Some(to)) = (message.from.as_deref(), message.to.as_deref()) else {
                continue;
            };
            let Some(edge) = edges.get(format!("msg-{}", message.id).as_str()) else {
                continue;
            };
            let [p0, p1, ..] = edge.points.as_slice() else {
                continue;
            };
            let points = if from == to {
                self_message_points(edge, nodes, from, actor_height, right_angles)
            } else {
                // Each endpoint's tangent neighbor is the other end of the line.
                [(p0.x, p0.y), (p1.x, p1.y), (p0.x, p0.y), (p1.x, p1.y)]
            };
            plan.include_shaft(points, width, semantics);
        }
        Ok(plan)
    }

    pub(super) fn include_shaft(
        &mut self,
        points: [(f64, f64); 4],
        width: f64,
        semantics: SequenceSignalSemantics,
    ) {
        // The cubic's control hull bounds its curve; axis-aligned right-angle joins fit
        // inside the same rectangle expanded by half the stroke width.
        let mut bounds = Bounds::from_points(points).expect("four message points");
        bounds.min_x -= width / 2.0;
        bounds.min_y -= width / 2.0;
        bounds.max_x += width / 2.0;
        bounds.max_y += width / 2.0;
        for (marker, source, (marker_x, marker_y), (inner_x, inner_y)) in [
            (semantics.source_marker, true, points[0], points[1]),
            (semantics.target_marker, false, points[3], points[2]),
        ] {
            if let Some(spec) = self
                .open_marker
                .filter(|_| marker == SequenceMessageMarker::Filled)
            {
                self.uses_open_marker = true;
                let reference = [canonicalize_number(marker_x), canonicalize_number(marker_y)];
                let direction = [
                    reference[0] - canonicalize_number(inner_x),
                    reference[1] - canonicalize_number(inner_y),
                ];
                let direction = if direction == [0.0; 2] {
                    [if source { -1.0 } else { 1.0 }, 0.0]
                } else {
                    direction
                };
                if let Some(ink) = spec.bounds(reference, direction) {
                    self.include_bounds(ink);
                }
                continue;
            }
            // These hidden marker viewports are pinned in the Sequence defs. A rotation
            // radius also covers the cubic endpoint tangent, without guessing its angle.
            let radius = match endpoint_marker_local_id(marker, source) {
                Some("crosshead") => 11.0_f64.hypot(4.5) * width,
                Some("filled-head") => 15.5_f64.hypot(21.0) * width,
                Some("arrowhead") => ARROWHEAD_REF_X.hypot(7.0),
                Some("solidTopArrowHead") => 7.9_f64.hypot(7.25),
                Some("solidBottomArrowHead") => 7.9_f64.hypot(11.25),
                Some("stickTopArrowHead") => 7.5_f64.hypot(7.0),
                Some("stickBottomArrowHead") => 7.5_f64.hypot(12.0),
                _ => 0.0,
            };
            bounds.min_x = bounds.min_x.min(marker_x - radius);
            bounds.min_y = bounds.min_y.min(marker_y - radius);
            bounds.max_x = bounds.max_x.max(marker_x + radius);
            bounds.max_y = bounds.max_y.max(marker_y + radius);
        }
        self.include_bounds(bounds);
    }

    pub(super) fn include_bounds(&mut self, bounds: Bounds) {
        if let Some(total) = &mut self.bounds {
            total.min_x = total.min_x.min(bounds.min_x);
            total.min_y = total.min_y.min(bounds.min_y);
            total.max_x = total.max_x.max(bounds.max_x);
            total.max_y = total.max_y.max(bounds.max_y);
        } else {
            self.bounds = Some(bounds);
        }
    }
}

/// Shared control points keep self-message output and its paint bounds in agreement.
pub(super) fn self_message_points(
    edge: &LayoutEdge,
    nodes: &FxHashMap<&str, &LayoutNode>,
    from: &str,
    actor_height: f64,
    right_angles: bool,
) -> [(f64, f64); 4] {
    let p = &edge.points[0];
    let end_x = edge.points[1].x;
    if right_angles {
        let actor_w = nodes
            .get(format!("actor-top-{from}").as_str())
            .map(|n| n.width)
            .unwrap_or(actor_height);
        let text_dx = edge.label.as_ref().map(|l| l.width / 2.0).unwrap_or(0.0);
        let outer_x = p.x.max(end_x) + (actor_w / 2.0).max(text_dx);
        let return_y = self_message_return_y(p.y, right_angles);
        [
            (p.x, p.y),
            (outer_x, p.y),
            (outer_x, return_y),
            (end_x, return_y),
        ]
    } else {
        [
            (p.x, p.y),
            (p.x + SEQUENCE_SELF_MESSAGE_CURVE_ACROSS_PX, p.y - 10.0),
            (end_x + SEQUENCE_SELF_MESSAGE_CURVE_ACROSS_PX, p.y + 30.0),
            (end_x, self_message_return_y(p.y, right_angles)),
        ]
    }
}

#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
pub(super) struct SequenceMessageRenderContext<'a> {
    pub(super) model: &'a SequenceSvgModel,
    pub(super) nodes_by_id: &'a FxHashMap<&'a str, &'a LayoutNode>,
    pub(super) edges_by_id: &'a FxHashMap<&'a str, &'a LayoutEdge>,
    pub(super) math_sidecar: &'a crate::preparation::SequenceMathSidecar,
    pub(super) sanitize_config: &'a merman_model::presentation::PresentationConfig,
    pub(super) measurer: &'a dyn TextMeasurer,
    pub(super) message_align: &'a str,
    pub(super) diagram_id: SvgDiagramId<'a>,
    pub(super) actor_height: f64,
    pub(super) sequence_width: f64,
    pub(super) activation_width: f64,
    pub(super) wrap_padding: f64,
    pub(super) right_angles: bool,
    pub(super) message_text_style: &'a TextStyle,
    pub(super) message_typography: &'a crate::preparation::SequenceResolvedTypography,
    pub(super) checkpoints: SequenceEmitCheckpoints<'a>,
}

#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
fn marker_attr<'a>(
    attr_name: &'static str,
    diagram_id: SvgDiagramId<'a>,
    local_id: Option<&'static str>,
) -> impl std::fmt::Display + 'a {
    std::fmt::from_fn(move |formatter| {
        if let Some(local_id) = local_id {
            write!(
                formatter,
                r#" {attr_name}="{}""#,
                escape_attr_display(scoped_svg_url(diagram_id, local_id))
            )?;
        }
        Ok(())
    })
}

fn endpoint_marker_local_id(
    marker: SequenceMessageMarker,
    source_endpoint: bool,
) -> Option<&'static str> {
    use SequenceMessageMarker as Marker;

    match (marker, source_endpoint) {
        (Marker::None, _) => None,
        (Marker::Filled, _) => Some("arrowhead"),
        (Marker::Cross, _) => Some("crosshead"),
        (Marker::Point, _) => Some("filled-head"),
        (Marker::FilledHalfTop, false) | (Marker::FilledHalfBottom, true) => {
            Some("solidTopArrowHead")
        }
        (Marker::FilledHalfBottom, false) | (Marker::FilledHalfTop, true) => {
            Some("solidBottomArrowHead")
        }
        (Marker::OpenHalfTop, false) | (Marker::OpenHalfBottom, true) => Some("stickTopArrowHead"),
        (Marker::OpenHalfBottom, false) | (Marker::OpenHalfTop, true) => {
            Some("stickBottomArrowHead")
        }
    }
}

#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
fn message_data_attrs<'a>(
    msg_id: &'a str,
    from: &'a str,
    to: &'a str,
) -> impl std::fmt::Display + 'a {
    std::fmt::from_fn(move |formatter| {
        write!(
            formatter,
            r#" data-et="message" data-id="i{msg_id}" data-from="{}" data-to="{}""#,
            escape_attr_display(from),
            escape_attr_display(to)
        )
    })
}

fn is_reverse_arrow_type(msg: &merman_model::families::sequence::SequenceMessage) -> bool {
    msg.signal_semantics()
        .is_some_and(|semantics| semantics.direction == SequenceMessageDirection::Reverse)
}

fn actor_center_x(nodes: &FxHashMap<&str, &LayoutNode>, actor_id: &str) -> Option<f64> {
    nodes
        .get(format!("actor-top-{actor_id}").as_str())
        .map(|node| node.x)
}

pub(super) struct SequenceNumbering<'a> {
    always_visible: bool,
    autonumber_visible: bool,
    next: f64,
    step: f64,
    activation_width: f64,
    depths: BTreeMap<&'a str, usize>,
}

impl<'a> SequenceNumbering<'a> {
    pub(super) fn new(always_visible: bool, activation_width: f64) -> Self {
        Self {
            always_visible,
            autonumber_visible: false,
            next: 1.0,
            step: 1.0,
            activation_width,
            depths: BTreeMap::new(),
        }
    }

    pub(super) fn handle_directive(
        &mut self,
        message: &'a SequenceMessage,
        kind: SequenceMessageKind,
        nodes: &FxHashMap<&str, &LayoutNode>,
    ) {
        match kind {
            SequenceMessageKind::Autonumber => {
                if let SequenceSvgMessagePayload::Autonumber(autonumber) = &message.message {
                    self.autonumber_visible = autonumber.visible;
                    if let Some(start) = autonumber.start.filter(|start| *start != 0.0) {
                        self.next = start;
                    }
                    if let Some(step) = autonumber.step.filter(|step| *step != 0.0) {
                        self.step = step;
                    }
                }
            }
            SequenceMessageKind::ActivationStart => {
                if let Some(actor_id) = message.from.as_deref()
                    && actor_center_x(nodes, actor_id).is_some()
                {
                    let depth = self.depths.entry(actor_id).or_default();
                    *depth = depth.saturating_add(1);
                }
            }
            SequenceMessageKind::ActivationEnd => {
                if let Some(actor_id) = message.from.as_deref()
                    && let Some(depth) = self.depths.get_mut(actor_id)
                {
                    *depth = depth.saturating_sub(1);
                }
            }
            _ => {}
        }
    }

    pub(super) fn advance_signal(&mut self) -> Option<f64> {
        let current = self.next;
        // Mermaid advances the sequence index for every signal, even while autonumber is hidden.
        self.next = round_sequence_number(current + self.step);
        (self.autonumber_visible || self.always_visible).then_some(current)
    }

    fn actor_bounds(&self, actor_id: &str, center_x: f64) -> (f64, f64) {
        sequence_activation_stack_bounds(
            self.depths.get(actor_id).copied().unwrap_or_default(),
            center_x,
            self.activation_width,
        )
    }

    pub(super) fn marker_x(
        &self,
        nodes: &FxHashMap<&str, &LayoutNode>,
        message: &SequenceMessage,
        startx: f64,
        stopx: f64,
    ) -> Option<f64> {
        let from = message.from.as_deref()?;
        let to = message.to.as_deref()?;
        let from_center = actor_center_x(nodes, from)?;
        let to_center = actor_center_x(nodes, to)?;
        let (from_left, from_right) = self.actor_bounds(from, from_center);
        let (to_left, to_right) = self.actor_bounds(to, to_center);
        let from_bounds = from_left.min(from_right).min(to_left).min(to_right);
        let to_bounds = from_left.max(from_right).max(to_left).max(to_right);
        let is_self_message = from == to || (startx - stopx).abs() <= f64::EPSILON;
        let is_left_to_right = startx <= stopx;

        Some(if is_self_message {
            from_bounds + 1.0
        } else if is_reverse_arrow_type(message) {
            if is_left_to_right {
                to_bounds - 1.0
            } else {
                from_bounds + 1.0
            }
        } else if is_left_to_right {
            from_bounds + 1.0
        } else {
            to_bounds - 1.0
        })
    }
}

#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
fn write_central_connection_circles(
    out: &mut impl SvgOutput,
    ctx: &SequenceMessageRenderContext<'_>,
    msg: &merman_model::families::sequence::SequenceMessage,
    from: &str,
    to: &str,
    line_y: f64,
    autonumber_visible: bool,
) {
    let Some(decoration) = msg.central_decoration() else {
        return;
    };
    if decoration == SequenceCentralDecoration::None {
        return;
    }

    let (Some(mut from_center), Some(mut to_center)) = (
        actor_center_x(ctx.nodes_by_id, from),
        actor_center_x(ctx.nodes_by_id, to),
    ) else {
        return;
    };
    let is_left_to_right = from_center <= to_center;
    let is_reverse = is_reverse_arrow_type(msg);
    let circle_offset = |is_left_to_right: bool, is_reverse: bool| {
        let base_offset = if is_left_to_right {
            CENTRAL_CONNECTION_CIRCLE_OFFSET
        } else {
            -CENTRAL_CONNECTION_CIRCLE_OFFSET
        };
        if is_reverse {
            -base_offset
        } else {
            base_offset
        }
    };

    if autonumber_visible {
        match decoration {
            SequenceCentralDecoration::Target if is_reverse => {
                to_center += circle_offset(is_left_to_right, true);
            }
            SequenceCentralDecoration::Source if !is_reverse => {
                from_center += circle_offset(is_left_to_right, false);
            }
            SequenceCentralDecoration::Both => {
                if is_reverse {
                    to_center += circle_offset(is_left_to_right, true);
                } else {
                    from_center += circle_offset(is_left_to_right, false);
                }
            }
            _ => {}
        }
    }

    out.push_str("<g>");
    if matches!(
        decoration,
        SequenceCentralDecoration::Source | SequenceCentralDecoration::Both
    ) {
        let _ = write!(
            out,
            r#"<circle cx="{cx}" cy="{cy}" r="5" width="10" height="10"/>"#,
            cx = fmt(from_center),
            cy = fmt(line_y)
        );
    }
    if matches!(
        decoration,
        SequenceCentralDecoration::Target | SequenceCentralDecoration::Both
    ) {
        let _ = write!(
            out,
            r#"<circle cx="{cx}" cy="{cy}" r="5" width="10" height="10"/>"#,
            cx = fmt(to_center),
            cy = fmt(line_y)
        );
    }
    out.push_str("</g>");
}

#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
pub(super) fn render_sequence_messages(
    out: &mut impl SvgOutput,
    ctx: &SequenceMessageRenderContext<'_>,
) -> Result<()> {
    let show_sequence_numbers = ctx
        .sanitize_config
        .get_bool("sequence.showSequenceNumbers")
        .unwrap_or(false);
    let mut numbering = SequenceNumbering::new(show_sequence_numbers, ctx.activation_width);
    let mut text_paint = None;
    let prepare_text_paint = || {
        SequenceMessageTextPaint::new(
            ctx.message_text_style,
            ctx.sanitize_config,
            ctx.message_typography,
        )
    };

    for (decoration_index, _) in ctx
        .model
        .messages
        .iter()
        .filter(|msg| msg.semantic_kind() == SequenceMessageKind::CentralDecorationRecord)
        .enumerate()
    {
        ctx.checkpoints.checkpoint_loop(decoration_index)?;
        out.push_str("<g/>");
        out.checkpoint()?;
    }
    ctx.checkpoints.checkpoint()?;

    for (message_index, msg) in ctx.model.messages.iter().enumerate() {
        ctx.checkpoints.checkpoint_loop(message_index)?;
        out.checkpoint()?;
        let kind = msg.semantic_kind();
        match kind {
            SequenceMessageKind::Autonumber
            | SequenceMessageKind::ActivationStart
            | SequenceMessageKind::ActivationEnd => {
                numbering.handle_directive(msg, kind, ctx.nodes_by_id);
                continue;
            }
            SequenceMessageKind::Note => continue,
            // Central decoration records are routed through the activation drawing path by
            // upstream Mermaid, which leaves an empty group without a visible rectangle.
            SequenceMessageKind::CentralDecorationRecord => continue,
            SequenceMessageKind::Signal => {}
            SequenceMessageKind::Control | SequenceMessageKind::Unknown => continue,
        }

        let Some(signal_semantics) = msg.signal_semantics() else {
            continue;
        };
        let current_sequence_number = numbering.advance_signal();
        let sequence_number_visible = current_sequence_number.is_some();

        let (Some(from), Some(to)) = (msg.from.as_deref(), msg.to.as_deref()) else {
            continue;
        };
        let edge_id = format!("msg-{}", msg.id);
        let Some(edge) = ctx.edges_by_id.get(edge_id.as_str()).copied() else {
            continue;
        };
        if edge.points.len() < 2 {
            continue;
        }

        let p0 = &edge.points[0];
        let p1 = &edge.points[1];
        let sequence_number_x = if sequence_number_visible {
            numbering
                .marker_x(ctx.nodes_by_id, msg, p0.x, p1.x)
                .unwrap_or(p0.x)
        } else {
            p0.x
        };

        let text = msg.message_text();
        if let Some(lbl) = &edge.label {
            let bounded_width = (p0.x - p1.x).abs().max(0.0);
            // Mermaid aligns message label text based on `sequence.messageAlign`.
            let (label_x, label_anchor) = super::geometry::message_label_x(
                lbl.x,
                p0.x,
                p1.x,
                bounded_width,
                ctx.wrap_padding,
                ctx.message_align,
            );
            let message_occurrence =
                crate::preparation::SequenceMathOccurrence::Message(message_index);
            let prepared_math = ctx
                .math_sidecar
                .terminal_for_occurrence(&message_occurrence);
            if let Some(katex) = sequence_katex_label(
                prepared_math,
                ctx.message_text_style,
                SequenceMathHeightMode::Draw,
            ) {
                let center_x = (p0.x + p1.x) / 2.0;
                write_sequence_katex_foreign_object(
                    out,
                    &katex,
                    (center_x - katex.width / 2.0).round(),
                    (p0.y - katex.height).round(),
                );
            } else if msg.wrap && !text.is_empty() {
                let declined_occurrence =
                    ctx.math_sidecar.declined_occurrence_id(&message_occurrence);
                // Mermaid wraps message labels to
                // `max(boundedWidth + 2*wrapPadding, conf.width)`.
                let wrap_w = (bounded_width
                    + SEQUENCE_MESSAGE_WRAP_PADDING_SIDES * ctx.wrap_padding)
                    .max(ctx.sequence_width)
                    .max(1.0);
                let raw_lines = crate::preparation::wrap_sequence_label_like_mermaid_lines(
                    text,
                    ctx.measurer,
                    ctx.message_text_style,
                    wrap_w,
                    ctx.checkpoints.text(),
                )?;
                let line_count = raw_lines.len();
                render_sequence_message_text_lines(
                    out,
                    raw_lines.iter().map(String::as_str),
                    line_count,
                    SequenceMessageTextLayout {
                        label_y: lbl.y,
                        label_x,
                        label_anchor,
                        margin: ctx.wrap_padding,
                        measurer: ctx.measurer,
                    },
                    text_paint.get_or_insert_with(prepare_text_paint),
                    ctx.checkpoints,
                    declined_occurrence,
                )?;
            } else {
                let declined_occurrence =
                    ctx.math_sidecar.declined_occurrence_id(&message_occurrence);
                let raw_lines = split_mermaid_common_br_lines(text);
                let line_count = raw_lines.len();
                render_sequence_message_text_lines(
                    out,
                    raw_lines,
                    line_count,
                    SequenceMessageTextLayout {
                        label_y: lbl.y,
                        label_x,
                        label_anchor,
                        margin: ctx.wrap_padding,
                        measurer: ctx.measurer,
                    },
                    text_paint.get_or_insert_with(prepare_text_paint),
                    ctx.checkpoints,
                    declined_occurrence,
                )?;
            }
        }

        let (class, style) = if signal_semantics.stroke == SequenceMessageStroke::Dotted {
            (
                "messageLine1",
                r#" style="stroke-dasharray: 3, 3; fill: none;""#,
            )
        } else {
            ("messageLine0", r#" style="fill: none;""#)
        };
        let marker_start = endpoint_marker_local_id(signal_semantics.source_marker, true);
        let marker_end = endpoint_marker_local_id(signal_semantics.target_marker, false);
        ctx.checkpoints.checkpoint()?;
        let data_attrs = message_data_attrs(&msg.id, from, to);
        let marker_start_attr = marker_attr("marker-start", ctx.diagram_id, marker_start);
        let marker_end_attr = marker_attr("marker-end", ctx.diagram_id, marker_end);

        // Mermaid uses `stroke="none"` and assigns actual stroke via CSS.
        if from == to {
            let [(x, y), (x2, y2), (x3, y3), (x4, y4)] = self_message_points(
                edge,
                ctx.nodes_by_id,
                from,
                ctx.actor_height,
                ctx.right_angles,
            );
            let d = if ctx.right_angles {
                format!(
                    "M  {x},{y} H {hx} V {vy} H {end_x}",
                    x = fmt(x),
                    y = fmt(y),
                    hx = fmt(x2),
                    vy = fmt(y3),
                    end_x = fmt(x4),
                )
            } else {
                format!(
                    "M {x},{y} C {x2},{y2} {x3},{y3} {x4},{y4}",
                    x = fmt(x),
                    y = fmt(y),
                    x2 = fmt(x2),
                    y2 = fmt(y2),
                    x3 = fmt(x3),
                    y3 = fmt(y3),
                    x4 = fmt(x4),
                    y4 = fmt(y4)
                )
            };
            // Mermaid attaches an `x1` attribute to autonumbered self-reference paths even
            // though the geometry lives in the `d` attribute.
            let path_x1 = if sequence_number_visible {
                Some(if marker_start.is_some() {
                    p0.x + 6.0
                } else {
                    p0.x
                })
            } else {
                None
            };
            let _ = write!(
                out,
                r#"<path d="{d}" class="{class}"{data_attrs} stroke-width="2" stroke="none"{marker_start_attr}{marker_end_attr}{x1}{style}/>"#,
                x1 = path_x1
                    .map(|x1| format!(r#" x1="{x1}""#, x1 = fmt(x1)))
                    .unwrap_or_default(),
            );
            out.checkpoint()?;
            write_central_connection_circles(
                out,
                ctx,
                msg,
                from,
                to,
                y,
                numbering.autonumber_visible,
            );
        } else {
            let _ = write!(
                out,
                r#"<line x1="{x1}" y1="{y1}" x2="{x2}" y2="{y2}" class="{class}"{data_attrs} stroke-width="2" stroke="none"{marker_start_attr}{marker_end_attr}{style}/>"#,
                x1 = fmt(p0.x),
                y1 = fmt(p0.y),
                x2 = fmt(p1.x),
                y2 = fmt(p1.y)
            );
            out.checkpoint()?;
            write_central_connection_circles(
                out,
                ctx,
                msg,
                from,
                to,
                p0.y,
                numbering.autonumber_visible,
            );
        }

        if let Some(number) = current_sequence_number {
            let sequence_number_text = format_sequence_number(number);
            let font_size = sequence_number_font_size(sequence_number_text.len());
            let x = sequence_number_x;
            let y = p0.y;
            // Autonumbers keep Mermaid's size ladder, so they borrow only the resolved font
            // source attributes and do not participate in MessageLabel typography evidence.
            let sequence_number_style = ctx
                .message_typography
                .fixed_size_terminal_style()
                .map(|style| format!(r#" style="{}""#, escape_attr_display(&style)))
                .unwrap_or_default();
            let _ = write!(
                out,
                r#"<line x1="{x}" y1="{y}" x2="{x}" y2="{y}" stroke-width="0" marker-start="{marker_start}"/>"#,
                x = fmt(x),
                y = fmt(y),
                marker_start =
                    escape_attr_display(scoped_svg_url(ctx.diagram_id, "sequencenumber")),
            );
            ctx.checkpoints.checkpoint()?;
            let _ = write!(
                out,
                r#"<text x="{x}" y="{y}" font-family="sans-serif" font-size="{font_size}px" text-anchor="middle" class="sequenceNumber"{style}>{n}</text>"#,
                x = fmt(x),
                y = fmt(y + 4.0),
                style = sequence_number_style,
                n = sequence_number_text,
            );
        }

        let _ = (from, to);
        out.checkpoint()?;
    }

    ctx.checkpoints.checkpoint()
}

fn round_sequence_number(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

pub(super) fn format_sequence_number(value: f64) -> String {
    ryu_js::Buffer::new().format(value).to_owned()
}

pub(super) fn sequence_number_font_size(text_bytes: usize) -> u8 {
    match text_bytes {
        0..=3 => 12,
        4..=5 => 9,
        _ => 7,
    }
}

#[derive(Clone, Copy)]
#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
struct SequenceMessageTextLayout<'a> {
    label_y: f64,
    label_x: f64,
    label_anchor: &'a str,
    margin: f64,
    measurer: &'a dyn TextMeasurer,
}

#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
struct SequenceMessageTextPaint {
    drawn_style: TextStyle,
    css: String,
}

#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
impl SequenceMessageTextPaint {
    fn new(
        style: &TextStyle,
        config: &merman_model::presentation::PresentationConfig,
        typography: &SequenceResolvedTypography,
    ) -> Self {
        Self {
            drawn_style: sequence_drawn_text_style(style, config),
            css: typography
                .css_declarations()
                .unwrap_or_else(|| super::settings::sequence_text_style_attribute(style)),
        }
    }
}

#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
fn render_sequence_message_text_lines<'a>(
    out: &mut impl SvgOutput,
    raw_lines: impl IntoIterator<Item = &'a str>,
    line_count: usize,
    layout: SequenceMessageTextLayout<'_>,
    paint: &SequenceMessageTextPaint,
    checkpoints: SequenceEmitCheckpoints<'_>,
    declined_occurrence: Option<&merman_render_core::math::PreparedMathOccurrenceId>,
) -> Result<()> {
    let mut preceding_height = 0.0;
    // Attach the occurrence to the full label so fallback can update every line.
    let grouped = declined_occurrence.is_some() && line_count > 1;
    let line_declined = if grouped { None } else { declined_occurrence };
    if grouped {
        let _ = write!(
            out,
            "<g{}>",
            super::math_label::DeclinedMathAttrs(declined_occurrence)
        );
    }
    for (i, raw) in raw_lines.into_iter().enumerate() {
        checkpoints.checkpoint_loop(i)?;
        let y = sequence_drawn_text_y(layout.label_y, layout.margin, preceding_height);
        let decoded = crate::preparation::prepare_sequence_text_line(raw);
        let line = if decoded.as_ref().is_empty() {
            "\u{200B}"
        } else {
            decoded.as_ref()
        };
        let _ = write!(
            out,
            r#"<text x="{x}" y="{y}" text-anchor="{anchor}" dominant-baseline="middle" alignment-baseline="middle" class="messageText" dy="1em" style="{style}"{declined}>{text}</text>"#,
            x = fmt(layout.label_x.round()),
            y = fmt(y),
            anchor = layout.label_anchor,
            style = escape_attr_display(paint.css.as_str()),
            declined = super::math_label::DeclinedMathAttrs(line_declined),
            text = super::escape_prepared_text(line)
        );
        out.checkpoint()?;
        if layout.margin > 0.0 {
            preceding_height += measure_sequence_drawn_line_height(
                layout.measurer,
                line,
                &paint.drawn_style,
                SequenceDrawnTextNode::Direct,
                checkpoints.text(),
            )?;
        }
    }

    if grouped {
        out.push_str("</g>");
    }
    checkpoints.checkpoint()
}

#[cfg(all(test, feature = "diagram-sequence", feature = "svg"))]
fn default_sequence_typography(
    config: &merman_model::presentation::PresentationConfig,
) -> crate::preparation::SequenceTypographyPlan {
    crate::preparation::SequenceTypographyPlan::resolve(config)
}

#[cfg(all(test, feature = "diagram-sequence", feature = "svg"))]
mod tests {
    use super::*;
    use merman_render_core::{
        LayoutPoint,
        resources::{OperationWorkMeter, RenderResourcePolicy},
        svg_css::SvgDiagramIdProjection,
        text::DeterministicTextMeasurer,
    };
    use std::fmt;
    use std::ops::Range;

    #[derive(Default)]
    struct RejectingOutput {
        reject_fragment: Option<&'static str>,
        rejected: bool,
        retained: String,
    }

    impl RejectingOutput {
        fn record_write(&mut self, value: &str) -> fmt::Result {
            assert!(!self.rejected, "write after the first sink failure");
            if self
                .reject_fragment
                .is_none_or(|fragment| value == fragment)
            {
                self.rejected = true;
                return Err(fmt::Error);
            }
            self.retained.push_str(value);
            Ok(())
        }
    }

    impl fmt::Write for RejectingOutput {
        fn write_str(&mut self, value: &str) -> fmt::Result {
            self.record_write(value)
        }
    }

    impl SvgOutput for RejectingOutput {
        fn push_str(&mut self, value: &str) {
            let _ = self.record_write(value);
        }

        fn push(&mut self, value: char) {
            let mut encoded = [0u8; 4];
            let _ = self.record_write(value.encode_utf8(&mut encoded));
        }

        fn len(&self) -> usize {
            self.retained.len()
        }

        fn as_str(&self) -> &str {
            self.retained.as_str()
        }

        fn replace_range(&mut self, range: Range<usize>, replacement: &str) -> Result<()> {
            self.retained.replace_range(range, replacement);
            Ok(())
        }

        fn checkpoint(&mut self) -> Result<()> {
            if self.rejected {
                Err(Error::InvalidModel {
                    message: "test SVG sink rejected a write".to_string(),
                })
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn message_data_attributes_escape_endpoints_in_order() {
        assert_eq!(
            message_data_attrs("7", "A&\"\t", "B<'\n\r\0>").to_string(),
            r#" data-et="message" data-id="i7" data-from="A&amp;&quot;&#9;" data-to="B&lt;&#39;&#10;&#13;>""#,
        );
    }

    #[test]
    fn sequence_messages_stop_after_the_first_svg_sink_failure() {
        let actors = [
            (
                "Alice".to_string(),
                merman_model::families::sequence::SequenceActor {
                    name: "Alice".to_string(),
                    description: "Alice".to_string(),
                    actor_type: "participant".to_string(),
                    wrap: false,
                    links: Default::default(),
                    properties: serde_json::Map::new(),
                },
            ),
            (
                "Bob".to_string(),
                merman_model::families::sequence::SequenceActor {
                    name: "Bob".to_string(),
                    description: "Bob".to_string(),
                    actor_type: "participant".to_string(),
                    wrap: false,
                    links: Default::default(),
                    properties: serde_json::Map::new(),
                },
            ),
        ]
        .into_iter()
        .collect();
        let messages = (0..4)
            .map(|index| merman_model::families::sequence::SequenceMessage {
                id: index.to_string(),
                from: Some("Alice".to_string()),
                to: Some("Bob".to_string()),
                message_type: 0,
                message: SequenceSvgMessagePayload::Text(format!("Message {index}")),
                wrap: false,
                activate: false,
                placement: None,
                central_connection: 0,
            })
            .collect();
        let model = SequenceSvgModel {
            acc_title: None,
            acc_descr: None,
            title: None,
            actor_order: vec!["Alice".to_string(), "Bob".to_string()],
            actors,
            boxes: Vec::new(),
            messages,
            notes: Vec::new(),
            created_actors: BTreeMap::new(),
            destroyed_actors: BTreeMap::new(),
            actor_lifecycles: None,
        };
        let nodes = [
            LayoutNode {
                id: "actor-top-Alice".to_string(),
                x: 40.0,
                y: 0.0,
                width: 80.0,
                height: 65.0,
                is_cluster: false,
                label_width: None,
                label_height: None,
            },
            LayoutNode {
                id: "actor-top-Bob".to_string(),
                x: 240.0,
                y: 0.0,
                width: 80.0,
                height: 65.0,
                is_cluster: false,
                label_width: None,
                label_height: None,
            },
        ];
        let nodes_by_id = nodes
            .iter()
            .map(|node| (node.id.as_str(), node))
            .collect::<FxHashMap<_, _>>();
        let edges = (0..4)
            .map(|index| LayoutEdge {
                id: format!("msg-{index}"),
                from: "Alice".to_string(),
                to: "Bob".to_string(),
                from_cluster: None,
                to_cluster: None,
                points: vec![
                    LayoutPoint {
                        x: 80.0,
                        y: 100.0 + index as f64 * 30.0,
                    },
                    LayoutPoint {
                        x: 280.0,
                        y: 100.0 + index as f64 * 30.0,
                    },
                ],
                label: None,
                start_label_left: None,
                start_label_right: None,
                end_label_left: None,
                end_label_right: None,
                start_marker: None,
                end_marker: None,
                stroke_dasharray: None,
            })
            .collect::<Vec<_>>();
        let edges_by_id = edges
            .iter()
            .map(|edge| (edge.id.as_str(), edge))
            .collect::<FxHashMap<_, _>>();
        let sanitize_config = merman_model::presentation::PresentationConfig::default();
        let measurer = DeterministicTextMeasurer::default();
        let message_text_style = TextStyle::default();
        let math_sidecar = crate::preparation::SequenceMathSidecar::default();
        let typography = default_sequence_typography(&sanitize_config);
        let meter = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        let projection = SvgDiagramIdProjection::new(&meter);
        let ctx = SequenceMessageRenderContext {
            model: &model,
            nodes_by_id: &nodes_by_id,
            edges_by_id: &edges_by_id,
            math_sidecar: &math_sidecar,
            sanitize_config: &sanitize_config,
            measurer: &measurer,
            message_align: "center",
            diagram_id: SvgDiagramId::new("sequence-sink-failure")
                .unwrap()
                .with_projection(&projection),
            actor_height: 65.0,
            sequence_width: 150.0,
            activation_width: 10.0,
            wrap_padding: 10.0,
            right_angles: false,
            message_text_style: &message_text_style,
            message_typography: typography.message(),
            checkpoints: SequenceEmitCheckpoints::for_emit(&meter),
        };
        for reject_fragment in [None, Some("Bob"), Some("arrowhead")] {
            let mut out = RejectingOutput {
                reject_fragment,
                ..Default::default()
            };
            let error = render_sequence_messages(&mut out, &ctx)
                .expect_err("the rejecting sink must stop message rendering");

            assert!(matches!(error, Error::InvalidModel { .. }));
            assert!(out.rejected);
        }
    }
}

#[cfg(all(test, feature = "diagram-sequence", feature = "svg"))]
mod cancellation_tests {
    use super::{
        SequenceMessageTextPaint, default_sequence_typography, render_sequence_message_text_lines,
    };
    use merman_model::{OperationControl, OperationPhase};
    use merman_render_core::{
        Error,
        resources::{OperationWorkMeter, RenderResourcePolicy},
        text::{DeterministicTextMeasurer, TextMeasurer, TextMetrics, TextStyle},
    };

    struct CancellingLines {
        control: OperationControl,
        index: usize,
        len: usize,
    }

    impl Iterator for CancellingLines {
        type Item = &'static str;

        fn next(&mut self) -> Option<Self::Item> {
            if self.index >= self.len {
                return None;
            }
            if self.index == 64 {
                self.control.cancel();
            }
            self.index += 1;
            Some("message")
        }
    }

    #[test]
    fn message_text_emit_loop_observes_mid_loop_cancellation() {
        let control = OperationControl::new();
        let meter = OperationWorkMeter::new_with_control(
            RenderResourcePolicy::unbounded_for_trusted_input(),
            control.clone(),
        );
        let checkpoints = super::SequenceEmitCheckpoints::for_emit(&meter);
        let lines = CancellingLines {
            control,
            index: 0,
            len: 130,
        };
        let mut out = String::new();
        let config = merman_model::presentation::PresentationConfig::default();
        let typography = default_sequence_typography(&config);
        let paint =
            SequenceMessageTextPaint::new(&TextStyle::default(), &config, typography.message());

        let error = render_sequence_message_text_lines(
            &mut out,
            lines,
            130,
            super::SequenceMessageTextLayout {
                label_y: 10.0,
                label_x: 20.0,
                label_anchor: "middle",
                margin: 10.0,
                measurer: &DeterministicTextMeasurer::default(),
            },
            &paint,
            checkpoints,
            None,
        )
        .unwrap_err();
        let Error::Cancelled(error) = error else {
            panic!("expected Sequence message emit cancellation");
        };

        assert_eq!(error.phase, OperationPhase::Emit);
        assert_eq!(out.matches("<text ").count(), 64);
    }
    #[derive(Default)]
    struct RowProbe {
        calls: std::cell::RefCell<Vec<String>>,
        cancel: Option<OperationControl>,
    }

    impl TextMeasurer for RowProbe {
        fn measure(&self, _: &str, _: &TextStyle) -> TextMetrics {
            panic!("message rows must use the raw text height operation")
        }

        fn measure_svg_raw_text_bbox_height_px(&self, text: &str, style: &TextStyle) -> f64 {
            assert_eq!(style.font_family.as_deref(), Some("ThemeFont"));
            self.calls.borrow_mut().push(text.to_string());
            if let Some(control) = &self.cancel {
                control.cancel();
            }
            match text {
                "first" => 10.4,
                "\u{200b}" => 20.4,
                "&" => 8.0,
                _ => panic!("unexpected row"),
            }
        }
    }

    #[test]
    fn message_rows_accumulate_raw_heights_after_decoding_and_preserve_explicit_dy() {
        let meter = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        let style = TextStyle::default();
        let config = super::super::presentation_config(serde_json::json!({
            "themeVariables": {"fontFamily": "ThemeFont"}
        }));
        let typography = default_sequence_typography(&config);
        let paint = SequenceMessageTextPaint::new(&style, &config, typography.message());
        for margin in [5.0, 0.0, -5.0] {
            let probe = RowProbe::default();
            let first_y = crate::preparation::sequence_drawn_text_first_y(10.25, margin);
            let mut out = String::new();
            render_sequence_message_text_lines(
                &mut out,
                ["first", "", "#38;"],
                3,
                super::SequenceMessageTextLayout {
                    label_y: first_y,
                    label_x: 20.0,
                    label_anchor: "middle",
                    margin,
                    measurer: &probe,
                },
                &paint,
                super::SequenceEmitCheckpoints::for_emit(&meter),
                None,
            )
            .unwrap();
            let svg = format!("<svg>{out}</svg>");
            let document = roxmltree::Document::parse(&svg).unwrap();
            let ys: Vec<_> = document
                .descendants()
                .filter(|n| n.has_tag_name("text"))
                .map(|n| n.attribute("y").unwrap())
                .collect();
            assert_eq!(
                ys,
                if margin > 0.0 {
                    vec!["13", "23", "44"]
                } else {
                    vec!["10.25"; 3]
                }
            );
            assert_eq!(out.matches("dy=\"1em\"").count(), 3);
            assert!(out.contains("&amp;</text>"));
            if margin > 0.0 {
                assert_eq!(*probe.calls.borrow(), ["first", "\u{200b}", "&"]);
            } else {
                assert!(probe.calls.borrow().is_empty());
            }
        }
    }

    #[test]
    fn message_height_callback_cancellation_stops_before_the_next_row() {
        let control = OperationControl::new();
        let meter = OperationWorkMeter::new_with_control(
            RenderResourcePolicy::unbounded_for_trusted_input(),
            control.clone(),
        );
        let probe = RowProbe {
            cancel: Some(control),
            ..Default::default()
        };
        let config = super::super::presentation_config(serde_json::json!({
            "themeVariables": {"fontFamily": "ThemeFont"}
        }));
        let typography = default_sequence_typography(&config);
        let paint =
            SequenceMessageTextPaint::new(&TextStyle::default(), &config, typography.message());
        let mut out = String::new();
        let error = render_sequence_message_text_lines(
            &mut out,
            ["first", "first"],
            2,
            super::SequenceMessageTextLayout {
                label_y: 10.0,
                label_x: 20.0,
                label_anchor: "middle",
                margin: 5.0,
                measurer: &probe,
            },
            &paint,
            super::SequenceEmitCheckpoints::for_emit(&meter),
            None,
        )
        .unwrap_err();
        let Error::Cancelled(error) = error else {
            panic!("expected cancellation");
        };
        assert_eq!(error.phase, OperationPhase::Emit);
        assert_eq!(probe.calls.borrow().len(), 1);
        assert_eq!(out.matches("<text ").count(), 1);
    }
}
