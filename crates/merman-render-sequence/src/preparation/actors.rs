use super::SequenceLayoutCheckpoints;
use super::constants::{SEQUENCE_ACTOR_POPUP_PANEL_BASE_HEIGHT, SEQUENCE_ACTOR_POPUP_ROW_HEIGHT};
use super::message_metrics::{
    SequenceMessageBoundMetrics, SequenceMessageMetricSidecar, SequenceMessageOwner,
};
use super::metrics::wrap_prepaid_sequence_actor_label;
use super::metrics::{
    SequenceMathHeightMode, measure_sequence_label_for_layout_with_prepared,
    measure_typed_actor_label_for_layout,
};
use super::notes::single_actor_note_width;
use super::wrap_sequence_label_like_mermaid_lines;
use crate::actor::{
    SequenceActorLabelFootprint, SequenceActorLabelKind, sequence_actor_lifeline_start_y,
    sequence_actor_popup_rect_height, sequence_actor_stack_height, sequence_actor_visual_height,
};
use merman_model::families::sequence::SequenceActor;
use merman_model::families::sequence::SequenceDiagramModel;
use merman_model::presentation::PresentationConfig;
use merman_render_core::{
    Error, LayoutEdge, LayoutNode, LayoutPoint, Result,
    text::{TextMeasurer, TextStyle},
};
use std::collections::{BTreeMap, HashMap};

use super::metrics::measure_svg_like_with_html_br;
pub(super) struct SequenceActorLayoutPlanContext<'a> {
    pub(super) model: &'a SequenceDiagramModel,
    pub(super) source_actor_order: &'a [String],
    pub(super) measurer: &'a dyn TextMeasurer,
    pub(super) actor_text_style: &'a TextStyle,
    pub(super) note_text_style: &'a TextStyle,
    pub(super) msg_text_style: &'a TextStyle,
    pub(super) math_config: &'a PresentationConfig,
    pub(super) typography: &'a super::SequenceTypographyPlan,
    pub(super) math_sidecar: &'a dyn super::SequenceMathArtifactStore,
    pub(super) actor_width_min: f64,
    pub(super) actor_height: f64,
    pub(super) is_neo: bool,
    pub(super) actor_margin: f64,
    pub(super) note_margin: f64,
    pub(super) right_angles: bool,
    pub(super) label_box_height: f64,
    pub(super) box_margin: f64,
    pub(super) box_text_margin: f64,
    pub(super) wrap_padding: f64,
    pub(super) checkpoints: SequenceLayoutCheckpoints<'a>,
}

pub(super) struct SequenceActorLayoutPlan<'a> {
    pub(super) actor_index: HashMap<&'a str, usize>,
    pub(super) actor_widths: Vec<f64>,
    pub(super) actor_popup_layouts: HashMap<String, SequenceActorPopupLayout>,
    pub(super) actor_base_heights: Vec<f64>,
    pub(super) actor_label_footprints: Vec<Option<SequenceActorLabelFootprint>>,
    pub(super) actor_text_heights: Vec<f64>,
    pub(super) actor_centers_x: Vec<f64>,
    pub(super) box_layouts: Vec<super::SequenceBoxLayout>,
    pub(super) box_title_height: f64,
    pub(super) actor_top_offset_y: f64,
    pub(super) max_actor_layout_height: f64,
    pub(super) has_boxes: bool,
    pub(super) message_metrics: SequenceMessageMetricSidecar,
}

pub(super) struct SequenceActorLifecycleContext<'a> {
    pub(super) model: &'a SequenceDiagramModel,
    pub(super) actor_index: &'a HashMap<&'a str, usize>,
    pub(super) actor_base_heights: &'a [f64],
    pub(super) actor_widths: &'a [f64],
    pub(super) actor_label_footprints: &'a [Option<SequenceActorLabelFootprint>],
    pub(super) actor_height: f64,
    pub(super) classic_label_box_height: Option<f64>,
    pub(super) mirror_actors: bool,
    pub(super) checkpoints: SequenceLayoutCheckpoints<'a>,
}

pub(super) fn plan_sequence_actors<'a>(
    ctx: SequenceActorLayoutPlanContext<'a>,
) -> Result<SequenceActorLayoutPlan<'a>> {
    let has_boxes = !ctx.model.boxes.is_empty();

    if ctx.model.actor_order.is_empty()
        && ctx.math_config.get_bool("sequence.hideUnusedParticipants") != Some(true)
    {
        return Err(Error::InvalidModel {
            message: "sequence model has no actorOrder".to_string(),
        });
    }

    let actor_index = index_actors(&ctx.model.actor_order, ctx.checkpoints)?;
    let hidden = ctx.source_actor_order.len() != ctx.model.actor_order.len();
    let source_actor_index = hidden
        .then(|| index_actors(ctx.source_actor_order, ctx.checkpoints))
        .transpose()?;
    let measurement_index = source_actor_index.as_ref().unwrap_or(&actor_index);
    // Mermaid measures all source actors and boxes before filtering actorKeys.
    let (
        mut actor_widths,
        mut actor_base_heights,
        mut actor_text_heights,
        mut actor_label_footprints,
    ) = measure_actor_boxes(&ctx, &actor_index)?;
    let max_actor_layout_height = if actor_index.is_empty() {
        1.0
    } else {
        max_actor_layout_height(&ctx, &actor_base_heights)?
    };
    // Resolve the shared row before popup origins without reordering host text measurements.
    actor_base_heights.fill(max_actor_layout_height);
    let actor_popup_layouts = actor_popup_layouts(
        &ctx,
        measurement_index,
        &actor_widths,
        &actor_base_heights,
        &actor_label_footprints,
    )?;
    let ActorMessageWidths {
        adjacent,
        spans,
        metrics: message_metrics,
    } = actor_message_widths(&ctx, measurement_index, &actor_index, &actor_widths)?;
    let mut actor_margins = actor_margins(&ctx, &actor_widths, &adjacent)?;
    let (mut box_layouts, box_title_height) = measure_boxes(
        &ctx,
        measurement_index,
        &actor_widths,
        &actor_margins,
        &adjacent,
    )?;
    if hidden {
        let mut retained = 0;
        for (source_slot, id) in ctx.source_actor_order.iter().enumerate() {
            ctx.checkpoints.checkpoint_loop(source_slot)?;
            if actor_index.contains_key(id.as_str()) {
                actor_widths[retained] = actor_widths[source_slot];
                actor_base_heights[retained] = actor_base_heights[source_slot];
                actor_text_heights[retained] = actor_text_heights[source_slot];
                actor_label_footprints[retained] = actor_label_footprints[source_slot];
                actor_margins[retained] = actor_margins[source_slot];
                retained += 1;
            }
        }
        actor_widths.truncate(retained);
        actor_base_heights.truncate(retained);
        actor_text_heights.truncate(retained);
        actor_label_footprints.truncate(retained);
        actor_margins.truncate(retained);
    }
    let actor_top_offset_y = if has_boxes {
        ctx.box_margin + box_title_height
    } else {
        0.0
    };
    let actor_box = actor_box(&ctx, &actor_index)?;
    let actor_left_x = actor_left_x(
        &ctx,
        &actor_widths,
        &actor_margins,
        &actor_box,
        &spans,
        &mut box_layouts,
    )?;
    let actor_centers_x = actor_centers_x(&ctx, &actor_left_x, &actor_widths)?;
    ctx.checkpoints.checkpoint()?;

    Ok(SequenceActorLayoutPlan {
        actor_index,
        actor_widths,
        actor_popup_layouts,
        actor_base_heights,
        actor_label_footprints,
        actor_text_heights,
        actor_centers_x,
        box_layouts,
        box_title_height,
        actor_top_offset_y,
        max_actor_layout_height,
        has_boxes,
        message_metrics,
    })
}

/// Popup geometry prepared once with the same effective actor typography as the terminal SVG.
#[derive(Debug)]
pub struct SequenceActorPopupLayout {
    pub width: f64,
    pub height: f64,
    pub origin_y: f64,
    row_height: f64,
}

impl SequenceActorPopupLayout {
    pub fn text_y_offset(&self, row_index: usize) -> f64 {
        SEQUENCE_ACTOR_POPUP_ROW_HEIGHT
            + (self.row_height - SEQUENCE_ACTOR_POPUP_ROW_HEIGHT) / 2.0
            + row_index as f64 * self.row_height
    }
}

fn actor_popup_layouts(
    ctx: &SequenceActorLayoutPlanContext<'_>,
    actor_index: &HashMap<&str, usize>,
    actor_widths: &[f64],
    actor_base_heights: &[f64],
    actor_label_footprints: &[Option<SequenceActorLabelFootprint>],
) -> Result<HashMap<String, SequenceActorPopupLayout>> {
    let horizontal_padding = 2.0 * ctx.wrap_padding + 2.0 * ctx.box_margin;
    let mut popups = HashMap::new();
    let typed_style = ctx.typography.actor().native_terminal_style();
    for (actor_position, actor_id) in ctx.model.actor_order.iter().enumerate() {
        ctx.checkpoints.checkpoint_loop(actor_position)?;
        let Some(actor) = ctx.model.actors.get(actor_id) else {
            continue;
        };
        if actor.links.is_empty() {
            continue;
        }
        let index = actor_index[actor_id.as_str()];
        let actor_width = actor_widths[index];
        let base_height = actor_base_heights[index];
        let visual_height = if ctx.is_neo {
            base_height
        } else {
            sequence_actor_visual_height(
                &actor.actor_type,
                actor_width,
                base_height,
                ctx.label_box_height,
                actor_label_footprints[index].as_ref(),
            )
        };
        // drawPopup uses the last drawActor's rectData: pre-shape row height at the top,
        // post-shape visual height after mirrored drawing. Raw Mermaid keeps its old path.
        let popup_base_height = if typed_style.is_some() {
            base_height
        } else {
            ctx.actor_height
        };
        let origin_y = sequence_actor_popup_rect_height(
            &actor.actor_type,
            visual_height,
            popup_base_height,
            ctx.is_neo,
            ctx.math_config.get_bool("sequence.mirrorActors") != Some(false),
        );
        let mut required_width = 0.0_f64;
        let mut row_height = SEQUENCE_ACTOR_POPUP_ROW_HEIGHT;
        for (link_index, label) in actor.links.keys().enumerate() {
            ctx.checkpoints.checkpoint_loop(link_index)?;
            let width = if let Some(style) = typed_style {
                // Popup labels are literal SVG text, unlike participant labels: neither HTML
                // breaks, Mermaid entities nor math delimiters are transformed by this writer.
                ctx.checkpoints.checkpoint()?;
                let width = ctx
                    .measurer
                    .measure_svg_tspan_text_bbox_width_px(label, style);
                ctx.checkpoints.checkpoint()?;
                let height = ctx
                    .measurer
                    .measure_svg_tspan_text_bbox_height_px(label, style);
                ctx.checkpoints.checkpoint()?;
                row_height = row_height.max(height.max(0.0) + 10.0);
                width.max(0.0)
            } else {
                measure_svg_like_with_html_br(
                    ctx.measurer,
                    label,
                    ctx.actor_text_style,
                    ctx.checkpoints.text(),
                )?
                .0
            };
            required_width = required_width.max(width + horizontal_padding);
        }
        popups.insert(
            actor_id.clone(),
            SequenceActorPopupLayout {
                width: actor_width.max(required_width),
                height: SEQUENCE_ACTOR_POPUP_PANEL_BASE_HEIGHT
                    + actor.links.len() as f64 * row_height,
                origin_y,
                row_height,
            },
        );
    }
    Ok(popups)
}

#[allow(
    clippy::type_complexity,
    reason = "Parallel actor-indexed vectors are the existing layout result contract"
)]
fn measure_actor_boxes(
    ctx: &SequenceActorLayoutPlanContext<'_>,
    visible_actor_index: &HashMap<&str, usize>,
) -> Result<(
    Vec<f64>,
    Vec<f64>,
    Vec<f64>,
    Vec<Option<SequenceActorLabelFootprint>>,
)> {
    // Measure participant boxes.
    let mut actor_widths: Vec<f64> = Vec::with_capacity(ctx.source_actor_order.len());
    let mut actor_base_heights: Vec<f64> = Vec::with_capacity(ctx.source_actor_order.len());
    let mut actor_label_footprints = Vec::with_capacity(ctx.source_actor_order.len());
    let mut actor_text_heights = Vec::with_capacity(ctx.source_actor_order.len());
    for (actor_position, id) in ctx.source_actor_order.iter().enumerate() {
        ctx.checkpoints.checkpoint_loop(actor_position)?;
        let a = ctx
            .model
            .actors
            .get(id)
            .ok_or_else(|| Error::InvalidModel {
                message: format!("missing actor {id}"),
            })?;
        let description = if a.wrap {
            // calculateActorMargins measures the wrapped description before sizing the row.
            let wrap_w = (ctx.actor_width_min - 2.0 * ctx.wrap_padding).max(1.0);
            let wrapped_lines = wrap_prepaid_sequence_actor_label(
                &a.description,
                ctx.measurer,
                ctx.actor_text_style,
                wrap_w,
                ctx.checkpoints.text(),
            )?;
            std::borrow::Cow::Owned(wrapped_lines.join("<br>"))
        } else {
            std::borrow::Cow::Borrowed(a.description.as_str())
        };
        let occurrence = visible_actor_index.get(id.as_str()).map_or(
            super::SequenceMathOccurrence::HiddenActor(actor_position),
            |index| super::SequenceMathOccurrence::Actor(*index),
        );
        let prepared_math = ctx.math_sidecar.prepare_or_get(
            occurrence,
            &description,
            ctx.typography
                .terminal_text_style(super::SequenceTextSurface::ParticipantLabel),
        );
        let has_prepared_math = prepared_math.is_some();
        let terminal_size = measure_typed_actor_label_for_layout(
            ctx.measurer,
            &description,
            ctx.typography.actor().native_terminal_style(),
            ctx.math_config,
            ctx.checkpoints.text(),
        )?;
        let (text_w, text_h) = if let Some(size) = terminal_size {
            size
        } else {
            measure_sequence_label_for_layout_with_prepared(
                prepared_math.as_deref(),
                ctx.measurer,
                &description,
                ctx.actor_text_style,
                ctx.math_config,
                None,
                SequenceMathHeightMode::Actor,
                ctx.checkpoints.text(),
            )?
        };
        let width = if a.wrap && terminal_size.is_none() {
            ctx.actor_width_min
        } else {
            // Keep the writer's pinned wrap decisions, but reserve the actual styled ink.
            (text_w + 2.0 * ctx.wrap_padding).max(ctx.actor_width_min)
        };
        let stack_height = if ctx.is_neo {
            sequence_actor_stack_height(text_h)
        } else if a.wrap || terminal_size.is_some() {
            text_h
        } else {
            0.0
        };
        let footprint = if !ctx.is_neo && (has_prepared_math || terminal_size.is_some()) {
            Some(SequenceActorLabelFootprint::resolve(
                if has_prepared_math {
                    SequenceActorLabelKind::PreparedMath
                } else {
                    SequenceActorLabelKind::TypedText
                },
                a.actor_type.as_str(),
                width,
                ctx.actor_height,
                ctx.label_box_height,
                text_h,
            ))
        } else {
            None
        };
        let stack_height = footprint.as_ref().map_or(stack_height, |label| {
            stack_height.max(label.layout_height())
        });
        actor_label_footprints.push(footprint);
        actor_text_heights.push(text_h);
        actor_base_heights.push(ctx.actor_height.max(stack_height).max(1.0));
        actor_widths.push(width.max(1.0));
    }
    Ok((
        actor_widths,
        actor_base_heights,
        actor_text_heights,
        actor_label_footprints,
    ))
}

fn index_actors<'a>(
    actor_order: &'a [String],
    checkpoints: SequenceLayoutCheckpoints<'_>,
) -> Result<HashMap<&'a str, usize>> {
    let mut actor_index: HashMap<&str, usize> = HashMap::new();
    for (i, id) in actor_order.iter().enumerate() {
        checkpoints.checkpoint_loop(i)?;
        actor_index.insert(id.as_str(), i);
    }
    Ok(actor_index)
}

type ActorSpanDemands = Vec<Vec<(usize, f64)>>;

struct ActorMessageWidths {
    adjacent: Vec<f64>,
    spans: ActorSpanDemands,
    metrics: SequenceMessageMetricSidecar,
}

fn actor_message_widths(
    ctx: &SequenceActorLayoutPlanContext<'_>,
    actor_index: &HashMap<&str, usize>,
    visible_index: &HashMap<&str, usize>,
    actor_widths: &[f64],
) -> Result<ActorMessageWidths> {
    let mut actor_to_message_width: Vec<f64> = vec![0.0; ctx.source_actor_order.len()];
    let mut spans = ActorSpanDemands::new();
    let native = ctx.typography.actor().native_terminal_style().is_some();
    let hidden = ctx.source_actor_order.len() != ctx.model.actor_order.len();
    if native || hidden {
        // A signal contributes at most two demands. Index them by their later visible actor.
        let meter = ctx.checkpoints.work_meter;
        let work = ctx
            .model
            .messages
            .len()
            .checked_mul(2)
            .and_then(|work| work.checked_add(ctx.model.actor_order.len()))
            .ok_or_else(|| meter.arithmetic_overflow())?;
        meter.charge(work)?;
        spans.resize_with(ctx.model.actor_order.len(), Vec::new);
    }
    let mut message_metrics =
        SequenceMessageMetricSidecar::new(ctx.model, ctx.msg_text_style, ctx.measurer);
    for (message_index, msg) in ctx.model.messages.iter().enumerate() {
        ctx.checkpoints.checkpoint_loop(message_index)?;
        let (Some(from), Some(to)) = (msg.from.as_deref(), msg.to.as_deref()) else {
            continue;
        };
        let Some(&from_idx) = actor_index.get(from) else {
            continue;
        };
        let Some(&to_idx) = actor_index.get(to) else {
            continue;
        };

        let placement = msg.placement;
        let visible = visible_index.get(from).copied();
        let displaced_neighbors = if hidden
            && from_idx == to_idx
            && let (Some(position @ 0..=2), Some(slot)) = (placement, visible)
        {
            [
                slot.checked_sub(1).filter(|_| position != 1),
                slot.checked_add(1).filter(|_| position != 0),
            ]
            .map(|peer| {
                let peer = peer?;
                let id = ctx.model.actor_order.get(peer)?;
                let source = actor_index[id.as_str()];
                (source.abs_diff(from_idx) > 1).then_some((peer, actor_widths[source]))
            })
        } else {
            [None; 2]
        };
        let has_displaced_neighbor = displaced_neighbors.iter().any(Option::is_some);
        // If this is the first actor, and the note is left of it, no need to calculate the margin.
        if placement == Some(0) && to_idx == 0 {
            continue;
        }
        // If this is the last actor, and the note is right of it, no need to calculate the margin.
        if placement == Some(1) && to_idx + 1 == ctx.source_actor_order.len() {
            continue;
        }

        let is_note = placement.is_some();
        let is_message = !is_note;
        let style = if is_note {
            ctx.note_text_style
        } else {
            ctx.msg_text_style
        };
        let text = msg.message_text();
        if text.is_empty()
            && !has_displaced_neighbor
            && (!native || is_note || from_idx != to_idx || msg.signal_semantics().is_none())
        {
            continue;
        }

        let is_math = text.contains("$$");
        let displaced_side_note = has_displaced_neighbor && matches!(placement, Some(0 | 1));
        let measure_note_math = !msg.wrap
            && (has_displaced_neighbor || (native && placement == Some(2) && from_idx != to_idx));
        let (w0, h0) = if text.is_empty() {
            (0.0, 0.0)
        } else if is_math && (is_message || measure_note_math) {
            let (occurrence, surface) = if is_message {
                (
                    super::SequenceMathOccurrence::Message(message_index),
                    super::SequenceTextSurface::MessageLabel,
                )
            } else {
                (
                    super::SequenceMathOccurrence::Note(message_index),
                    super::SequenceTextSurface::NoteLabel,
                )
            };
            let prepared_math = ctx.math_sidecar.prepare_or_get(
                occurrence,
                text,
                ctx.typography.terminal_text_style(surface),
            );
            measure_sequence_label_for_layout_with_prepared(
                prepared_math.as_deref(),
                ctx.measurer,
                text,
                style,
                ctx.math_config,
                None,
                SequenceMathHeightMode::Bound,
                ctx.checkpoints.text(),
            )?
        } else if is_math && !displaced_side_note {
            // Wrapped notes bind prepared math only after their final effective source is known.
            measure_svg_like_with_html_br(ctx.measurer, text, style, ctx.checkpoints.text())?
        } else {
            let measured_text = if msg.wrap {
                // Upstream uses `wrapLabel(message, conf.width - 2*wrapPadding, ...)` when
                // computing max per-actor message widths for spacing.
                let wrap_w = if displaced_side_note {
                    // Side notes size their box using SVG wrap at the full default width,
                    // including wrapped math notes whose prepared label is built later.
                    ctx.actor_width_min
                } else {
                    ctx.actor_width_min - 2.0 * ctx.wrap_padding
                }
                .max(1.0);
                let lines = wrap_sequence_label_like_mermaid_lines(
                    text,
                    ctx.measurer,
                    style,
                    wrap_w,
                    ctx.checkpoints.text(),
                )?;
                lines.join("<br>")
            } else {
                text.to_string()
            };
            measure_svg_like_with_html_br(
                ctx.measurer,
                &measured_text,
                style,
                ctx.checkpoints.text(),
            )?
        };
        if is_message && !msg.wrap && !is_math && !text.is_empty() {
            // Final direct `<text>` drawing is a distinct DOM probe and deliberately does not use
            // this bound-metric sidecar.
            message_metrics.record(
                SequenceMessageOwner::from_model_index(message_index),
                SequenceMessageBoundMetrics::new(w0.max(0.0), h0.max(0.0)),
            );
        }
        if let (Some(position), Some(slot)) = (placement, visible)
            && has_displaced_neighbor
        {
            let width = single_actor_note_width(
                position,
                actor_widths[from_idx],
                ctx.actor_width_min,
                ctx.note_margin,
                msg.wrap && !text.is_empty(),
                w0.max(0.0),
            );
            let half_margin = ctx.actor_margin / 2.0;
            let reach = if position == 2 {
                width / 2.0
            } else {
                width + half_margin
            };
            // Keep the note attached to its actor and reserve space toward the visible neighbor.
            for (peer, peer_width) in displaced_neighbors.into_iter().flatten() {
                spans[slot.max(peer)]
                    .push((slot.min(peer), reach + peer_width / 2.0 + half_margin));
            }
        }
        // Empty notes reserve their visible span without contributing to source actor margins.
        if is_note && text.is_empty() {
            continue;
        }
        let message_w = (w0 + 2.0 * ctx.wrap_padding).max(0.0);
        if native
            && let (Some(&start), Some(&end)) = (visible_index.get(from), visible_index.get(to))
        {
            let (left, right) = (start.min(end), start.max(end));
            if placement == Some(2) && left < right {
                let width = w0 + 2.0 * ctx.note_margin;
                spans[right].push((left, (width - ctx.actor_margin).max(0.0)));
            } else if is_message && left < right && from_idx.abs_diff(to_idx) > 1 {
                // Only source-adjacent messages contribute to the measured actor margins.
                // This span can become adjacent when an unused middle actor is hidden.
                spans[right].push((left, message_w + ctx.actor_margin));
            } else if is_message && left == right {
                let half = message_w / 2.0 + 1.0;
                let peer_half = |slot| {
                    let id: &String = &ctx.model.actor_order[slot];
                    actor_widths[actor_index[id.as_str()]] / 2.0
                };
                if left > 0 {
                    spans[left].push((left - 1, half + peer_half(left - 1) + ctx.actor_margin));
                }
                if right + 1 < spans.len() {
                    let reach = if ctx.right_angles {
                        peer_half(right)
                    } else {
                        super::SEQUENCE_SELF_MESSAGE_CURVE_ACROSS_PX
                    };
                    spans[right + 1].push((
                        right,
                        half.max(reach + 1.0) + peer_half(right + 1) + ctx.actor_margin,
                    ));
                }
            }
        }

        let prev_idx = if to_idx > 0 { Some(to_idx - 1) } else { None };
        let next_idx = if to_idx + 1 < ctx.source_actor_order.len() {
            Some(to_idx + 1)
        } else {
            None
        };

        if is_message && next_idx.is_some_and(|n| n == from_idx) {
            actor_to_message_width[to_idx] = actor_to_message_width[to_idx].max(message_w);
        } else if is_message && prev_idx.is_some_and(|p| p == from_idx) {
            actor_to_message_width[from_idx] = actor_to_message_width[from_idx].max(message_w);
        } else if is_message && from_idx == to_idx {
            let half = message_w / 2.0;
            actor_to_message_width[from_idx] = actor_to_message_width[from_idx].max(half);
            actor_to_message_width[to_idx] = actor_to_message_width[to_idx].max(half);
        } else if placement == Some(1) {
            // RIGHTOF
            if displaced_neighbors[1].is_none() {
                actor_to_message_width[from_idx] = actor_to_message_width[from_idx].max(message_w);
            }
        } else if placement == Some(0) {
            // LEFTOF
            if let Some(p) = prev_idx.filter(|_| displaced_neighbors[0].is_none()) {
                actor_to_message_width[p] = actor_to_message_width[p].max(message_w);
            }
        } else if placement == Some(2) {
            // OVER
            if let Some(p) = prev_idx.filter(|_| displaced_neighbors[0].is_none()) {
                actor_to_message_width[p] = actor_to_message_width[p].max(message_w / 2.0);
            }
            if next_idx.is_some() && displaced_neighbors[1].is_none() {
                actor_to_message_width[from_idx] =
                    actor_to_message_width[from_idx].max(message_w / 2.0);
            }
        }
    }
    Ok(ActorMessageWidths {
        adjacent: actor_to_message_width,
        spans,
        metrics: message_metrics,
    })
}

fn actor_margins(
    ctx: &SequenceActorLayoutPlanContext<'_>,
    actor_widths: &[f64],
    actor_to_message_width: &[f64],
) -> Result<Vec<f64>> {
    let mut actor_margins: Vec<f64> = vec![ctx.actor_margin; actor_to_message_width.len()];
    for i in 0..actor_to_message_width.len() {
        ctx.checkpoints.checkpoint_loop(i)?;
        let msg_w = actor_to_message_width[i];
        if msg_w <= 0.0 {
            continue;
        }
        let w0 = actor_widths[i];
        let actor_w = if i + 1 < actor_to_message_width.len() {
            let w1 = actor_widths[i + 1];
            msg_w + ctx.actor_margin - (w0 / 2.0) - (w1 / 2.0)
        } else {
            msg_w + ctx.actor_margin - (w0 / 2.0)
        };
        actor_margins[i] = actor_w.max(ctx.actor_margin);
    }
    Ok(actor_margins)
}

fn measure_boxes(
    ctx: &SequenceActorLayoutPlanContext<'_>,
    actor_index: &HashMap<&str, usize>,
    actor_widths: &[f64],
    actor_margins: &[f64],
    actor_to_message_width: &[f64],
) -> Result<(Vec<super::SequenceBoxLayout>, f64)> {
    // Mermaid's `calculateActorMargins(...)` computes per-box `box.margin` based on total actor
    // widths/margins and the box title width. For totalWidth, Mermaid only counts `actor.margin`
    // if it was set (actors without messages have `margin === undefined` until render-time).
    // Upstream measures box titles with message typography. Native box titles share
    // the actor typography used by the SVG renderer.
    let box_text_style = if ctx.typography.actor().native_terminal_style().is_some() {
        ctx.actor_text_style
    } else {
        ctx.msg_text_style
    };
    let mut box_layouts = Vec::with_capacity(ctx.model.boxes.len());
    let mut max_title_height = 0.0_f64;
    let mut membership_index = 0usize;
    for (box_idx, b) in ctx.model.boxes.iter().enumerate() {
        ctx.checkpoints.checkpoint_loop(box_idx)?;
        let mut total_width = 0.0;
        for actor_key in &b.actor_keys {
            ctx.checkpoints.checkpoint_loop(membership_index)?;
            membership_index = membership_index.saturating_add(1);
            let Some(&i) = actor_index.get(actor_key.as_str()) else {
                continue;
            };
            let actor_margin_for_box = if actor_to_message_width[i] > 0.0 {
                actor_margins[i]
            } else {
                0.0
            };
            total_width += actor_widths[i] + actor_margin_for_box;
        }

        total_width += ctx.box_margin * 8.0;
        total_width -= 2.0 * ctx.box_text_margin;

        let mut layout = super::SequenceBoxLayout {
            label: b.name.clone(),
            margin: ctx.box_text_margin,
            x: None,
            width: 0.0,
        };
        let text_width = if let Some(name) = layout.label.as_mut() {
            if b.wrap {
                *name = wrap_sequence_label_like_mermaid_lines(
                    name,
                    ctx.measurer,
                    box_text_style,
                    (total_width - 2.0 * ctx.wrap_padding).max(1.0),
                    ctx.checkpoints.text(),
                )?
                .join("<br>");
            }
            // Box titles always use calculateTextDimensions, even when they contain math.
            let (text_w, text_h) = measure_svg_like_with_html_br(
                ctx.measurer,
                name,
                box_text_style,
                ctx.checkpoints.text(),
            )?;
            max_title_height = max_title_height.max(text_h);
            text_w
        } else {
            0.0
        };
        let min_width = total_width.max(text_width + 2.0 * ctx.wrap_padding);
        if total_width < min_width {
            layout.margin += (min_width - total_width) / 2.0;
        }
        box_layouts.push(layout);
    }
    Ok((box_layouts, max_title_height))
}

fn actor_box(
    ctx: &SequenceActorLayoutPlanContext<'_>,
    actor_index: &HashMap<&str, usize>,
) -> Result<Vec<Option<usize>>> {
    // Assign each actor to at most one box (Mermaid's db assigns a single `actor.box` reference).
    let mut actor_box: Vec<Option<usize>> = vec![None; ctx.model.actor_order.len()];
    let mut membership_index = 0usize;
    for (box_idx, b) in ctx.model.boxes.iter().enumerate() {
        ctx.checkpoints.checkpoint_loop(box_idx)?;
        for actor_key in &b.actor_keys {
            ctx.checkpoints.checkpoint_loop(membership_index)?;
            membership_index = membership_index.saturating_add(1);
            let Some(&i) = actor_index.get(actor_key.as_str()) else {
                continue;
            };
            actor_box[i] = Some(box_idx);
        }
    }
    Ok(actor_box)
}

fn actor_left_x(
    ctx: &SequenceActorLayoutPlanContext<'_>,
    actor_widths: &[f64],
    actor_margins: &[f64],
    actor_box: &[Option<usize>],
    span_demands: &[Vec<(usize, f64)>],
    box_layouts: &mut [super::SequenceBoxLayout],
) -> Result<Vec<f64>> {
    let mut actor_left_x: Vec<f64> = Vec::with_capacity(ctx.model.actor_order.len());
    let mut prev_width = 0.0;
    let mut prev_margin = 0.0;
    let mut prev_box: Option<usize> = None;
    for i in 0..ctx.model.actor_order.len() {
        ctx.checkpoints.checkpoint_loop(i)?;
        let w = actor_widths[i];
        let cur_box = actor_box[i];

        // end of box
        if prev_box.is_some()
            && prev_box != cur_box
            && let Some(prev) = prev_box
        {
            prev_margin += ctx.box_margin + box_layouts[prev].margin;
        }

        // new box
        if cur_box.is_some()
            && cur_box != prev_box
            && let Some(bi) = cur_box
        {
            box_layouts[bi].x = Some(prev_width + prev_margin);
            prev_margin += box_layouts[bi].margin;
        }

        // Mermaid widens the margin before a created actor by `actor.width / 2`.
        if ctx.model.created_actor_message_index_at(i).is_some() {
            prev_margin += w / 2.0;
        }
        if let Some(demands) = span_demands.get(i) {
            // Every left actor is already placed. Satisfy all approaching spans by opening
            // this gap once, while the following actors still have their natural constraints.
            let center = prev_width + prev_margin + w / 2.0;
            let mut minimum = center;
            for (index, &(left, width)) in demands.iter().enumerate() {
                ctx.checkpoints.checkpoint_loop(index)?;
                minimum = minimum.max(actor_left_x[left] + actor_widths[left] / 2.0 + width);
            }
            let extra = (minimum - center).max(0.0);
            prev_margin += extra;
            if cur_box != prev_box
                && let Some(bi) = cur_box
            {
                box_layouts[bi].x = box_layouts[bi].x.map(|x| x + extra);
            }
        }
        let x = prev_width + prev_margin;
        actor_left_x.push(x);
        prev_width += w + prev_margin;
        if let Some(bi) = cur_box {
            let box_layout = &mut box_layouts[bi];
            box_layout.width = prev_width + box_layout.margin - box_layout.x.unwrap_or(0.0);
        }
        prev_margin = actor_margins[i];
        prev_box = cur_box;
    }
    Ok(actor_left_x)
}

fn actor_centers_x(
    ctx: &SequenceActorLayoutPlanContext<'_>,
    actor_left_x: &[f64],
    actor_widths: &[f64],
) -> Result<Vec<f64>> {
    let mut actor_centers_x: Vec<f64> = Vec::with_capacity(actor_left_x.len());
    for i in 0..actor_left_x.len() {
        ctx.checkpoints.checkpoint_loop(i)?;
        actor_centers_x.push(actor_left_x[i] + actor_widths[i] / 2.0);
    }
    Ok(actor_centers_x)
}

fn max_actor_layout_height(
    ctx: &SequenceActorLayoutPlanContext<'_>,
    actor_base_heights: &[f64],
) -> Result<f64> {
    let mut max_height = 0.0_f64;
    for (actor_position, height) in actor_base_heights.iter().copied().enumerate() {
        ctx.checkpoints.checkpoint_loop(actor_position)?;
        max_height = max_height.max(height);
    }
    Ok(max_height.max(1.0))
}

pub(super) struct SequenceActorLifecycle<'a> {
    ctx: SequenceActorLifecycleContext<'a>,
    created_top_center_y: BTreeMap<String, f64>,
    destroyed_bottom_top_y: BTreeMap<String, f64>,
}

pub(super) struct SequenceMessageEnd {
    pub(super) cursor_y: f64,
    pub(super) frame_bottom_y: f64,
    pub(super) rect_bottom_y: f64,
}

pub(super) struct SequenceFooterActorContext<'a, 'b> {
    pub(super) actor_order: &'a [String],
    pub(super) actors: &'a BTreeMap<String, SequenceActor>,
    pub(super) actor_widths: &'a [f64],
    pub(super) actor_centers_x: &'a [f64],
    pub(super) actor_base_heights: &'a [f64],
    pub(super) actor_label_footprints: &'a [Option<SequenceActorLabelFootprint>],
    pub(super) actor_text_heights: &'a [f64],
    pub(super) is_neo: bool,
    pub(super) actor_lifecycle: &'b SequenceActorLifecycle<'a>,
    pub(super) actor_top_offset_y: f64,
    pub(super) bottom_box_top_y: f64,
    pub(super) mirror_actors: bool,
    pub(super) label_box_height: f64,
    pub(super) box_text_margin: f64,
    pub(super) checkpoints: SequenceLayoutCheckpoints<'a>,
}

pub(super) struct SequenceTopActorContext<'a> {
    pub(super) actor_order: &'a [String],
    pub(super) actors: &'a BTreeMap<String, SequenceActor>,
    pub(super) actor_widths: &'a [f64],
    pub(super) actor_centers_x: &'a [f64],
    pub(super) actor_base_heights: &'a [f64],
    pub(super) actor_label_footprints: &'a [Option<SequenceActorLabelFootprint>],
    pub(super) actor_text_heights: &'a [f64],
    pub(super) is_neo: bool,
    pub(super) actor_top_offset_y: f64,
    pub(super) label_box_height: f64,
    pub(super) checkpoints: SequenceLayoutCheckpoints<'a>,
}

impl<'a> SequenceActorLifecycle<'a> {
    pub(super) fn new(ctx: SequenceActorLifecycleContext<'a>) -> Self {
        Self {
            ctx,
            created_top_center_y: BTreeMap::new(),
            destroyed_bottom_top_y: BTreeMap::new(),
        }
    }

    pub(super) fn created_actor_index(&self, actor_id: &str) -> Option<usize> {
        let actor_index = self.ctx.actor_index.get(actor_id).copied()?;
        self.ctx.model.created_actor_message_index_at(actor_index)
    }

    pub(super) fn destroyed_actor_index(&self, actor_id: &str) -> Option<usize> {
        let actor_index = self.ctx.actor_index.get(actor_id).copied()?;
        self.ctx.model.destroyed_actor_message_index_at(actor_index)
    }

    pub(super) fn created_top_center_y(&self, actor_id: &str) -> Option<f64> {
        self.created_top_center_y.get(actor_id).copied()
    }

    pub(super) fn destroyed_bottom_top_y(&self, actor_id: &str) -> Option<f64> {
        self.destroyed_bottom_top_y.get(actor_id).copied()
    }

    pub(super) fn place_message_end(
        &mut self,
        msg_idx: usize,
        message: &super::messages::SequenceMessageLayout,
        cursor_y: f64,
    ) -> SequenceMessageEnd {
        let (from, to) = (message.edge.from.as_str(), message.edge.to.as_str());
        let line_y = message.line_y;
        let advanced = |advance| SequenceMessageEnd {
            cursor_y: cursor_y + advance,
            frame_bottom_y: message.inserted_bottom_y + advance,
            rect_bottom_y: message.inserted_bottom_y,
        };
        // Creation and ordinary mirrored destruction use the actor's pre-render height,
        // as in Mermaid. A hidden footer has no height to reserve.
        if self.created_actor_index(to) == Some(msg_idx) {
            self.created_top_center_y.insert(to.to_string(), line_y);
            return advanced(self.actor_lifecycle_height(to) / 2.0);
        }
        let actor = if self.destroyed_actor_index(from) == Some(msg_idx) {
            from
        } else if self.destroyed_actor_index(to) == Some(msg_idx) {
            to
        } else {
            return advanced(0.0);
        };
        let height = self.actor_lifecycle_height(actor);
        let (footer_y, end) = match (self.ctx.mirror_actors, from == to) {
            (false, false) => (line_y, advanced(0.0)),
            (false, true) => (message.edge.points[1].y, advanced(0.0)),
            (true, false) => (line_y - height / 2.0, advanced(height / 2.0)),
            (true, true) => {
                // The self-message has a reserved envelope that includes its return marker.
                // A visible footer starts after it and participates in cursor advancement.
                let top = message.inserted_bottom_y;
                let height = self.visible_footer_height(actor, height);
                let bottom = top + height;
                (
                    top,
                    SequenceMessageEnd {
                        cursor_y: cursor_y.max(top) + height,
                        frame_bottom_y: bottom,
                        rect_bottom_y: bottom,
                    },
                )
            }
        };
        self.destroyed_bottom_top_y
            .insert(actor.to_string(), footer_y);
        end
    }

    fn visible_footer_height(&self, actor: &str, base_height: f64) -> f64 {
        let (Some(&index), Some(label_box_height)) = (
            self.ctx.actor_index.get(actor),
            self.ctx.classic_label_box_height,
        ) else {
            return base_height;
        };
        let actor_type = self
            .ctx
            .model
            .actors
            .get(actor)
            .map_or("participant", |actor| actor.actor_type.as_str());
        sequence_actor_visual_height(
            actor_type,
            self.ctx.actor_widths[index],
            base_height,
            label_box_height,
            self.ctx.actor_label_footprints[index].as_ref(),
        )
    }

    pub(super) fn apply_created_top_actor_positions(&self, nodes: &mut [LayoutNode]) -> Result<()> {
        // Created actors render from `lineStartY - actor.height / 2` in Mermaid's
        // `adjustCreatedDestroyedData(...)`. Type-specific drawing can use a taller visual node,
        // but that visual height does not move the creation anchor.
        for (node_index, node) in nodes.iter_mut().enumerate() {
            self.ctx.checkpoints.checkpoint_loop(node_index)?;
            let Some(actor_id) = node.id.strip_prefix("actor-top-") else {
                continue;
            };
            if let Some(y) = self.created_top_center_y(actor_id) {
                let h = self.actor_lifecycle_height(actor_id);
                node.y = y - h / 2.0 + node.height / 2.0;
            }
        }
        Ok(())
    }

    fn actor_lifecycle_height(&self, actor_id: &str) -> f64 {
        let Some(idx) = self.ctx.actor_index.get(actor_id).copied() else {
            return self.ctx.actor_height.max(1.0);
        };
        self.ctx
            .actor_base_heights
            .get(idx)
            .copied()
            .unwrap_or(self.ctx.actor_height)
            .max(1.0)
    }
}

pub(super) fn sequence_actor_is_type_width_limited(
    actors: &BTreeMap<String, SequenceActor>,
    actor_id: &str,
) -> bool {
    actors
        .get(actor_id)
        .map(|a| {
            matches!(
                a.actor_type.as_str(),
                "actor" | "control" | "entity" | "database"
            )
        })
        .unwrap_or(false)
}

pub(super) fn append_sequence_top_actors(
    nodes: &mut Vec<LayoutNode>,
    ctx: SequenceTopActorContext<'_>,
) -> Result<()> {
    for (idx, id) in ctx.actor_order.iter().enumerate() {
        ctx.checkpoints.checkpoint_loop(idx)?;
        let w = ctx.actor_widths[idx];
        let cx = ctx.actor_centers_x[idx];
        let base_h = ctx.actor_base_heights[idx];
        let label_footprint = ctx.actor_label_footprints[idx].as_ref();
        let actor_type = ctx
            .actors
            .get(id)
            .map(|a| a.actor_type.as_str())
            .unwrap_or("participant");
        let visual_h = if ctx.is_neo {
            base_h
        } else {
            sequence_actor_visual_height(
                actor_type,
                w,
                base_h,
                ctx.label_box_height,
                label_footprint,
            )
        };
        let top_y = ctx.actor_top_offset_y + visual_h / 2.0;
        nodes.push(LayoutNode {
            id: format!("actor-top-{id}"),
            x: cx,
            y: top_y,
            width: w,
            height: visual_h,
            is_cluster: false,
            label_width: None,
            label_height: ctx.is_neo.then_some(ctx.actor_text_heights[idx]),
        });
    }
    Ok(())
}

pub(super) fn append_sequence_footer_actors(
    nodes: &mut Vec<LayoutNode>,
    edges: &mut Vec<LayoutEdge>,
    ctx: SequenceFooterActorContext<'_, '_>,
) -> Result<()> {
    for (idx, id) in ctx.actor_order.iter().enumerate() {
        ctx.checkpoints.checkpoint_loop(idx)?;
        let w = ctx.actor_widths[idx];
        let cx = ctx.actor_centers_x[idx];
        let base_h = ctx.actor_base_heights[idx];
        let label_footprint = ctx.actor_label_footprints[idx].as_ref();
        let actor_type = ctx
            .actors
            .get(id)
            .map(|a| a.actor_type.as_str())
            .unwrap_or("participant");
        let visual_h = if ctx.is_neo {
            base_h
        } else {
            sequence_actor_visual_height(
                actor_type,
                w,
                base_h,
                ctx.label_box_height,
                label_footprint,
            )
        };
        let bottom_top_y = ctx
            .actor_lifecycle
            .destroyed_bottom_top_y(id)
            .unwrap_or(ctx.bottom_box_top_y);
        let bottom_visual_h = if ctx.mirror_actors { visual_h } else { 0.0 };
        nodes.push(LayoutNode {
            id: format!("actor-bottom-{id}"),
            x: cx,
            y: bottom_top_y + bottom_visual_h / 2.0,
            width: w,
            height: bottom_visual_h,
            is_cluster: false,
            label_width: None,
            label_height: ctx.is_neo.then_some(ctx.actor_text_heights[idx]),
        });

        let top_center_y = ctx
            .actor_lifecycle
            .created_top_center_y(id)
            .unwrap_or(ctx.actor_top_offset_y + visual_h / 2.0);
        let top_left_y = top_center_y - visual_h / 2.0;
        let lifeline_start_y = top_left_y
            + if ctx.is_neo {
                base_h
            } else {
                sequence_actor_lifeline_start_y(actor_type, base_h, ctx.box_text_margin)
            };

        edges.push(LayoutEdge {
            id: format!("lifeline-{id}"),
            from: format!("actor-top-{id}"),
            to: format!("actor-bottom-{id}"),
            from_cluster: None,
            to_cluster: None,
            points: vec![
                LayoutPoint {
                    x: cx,
                    y: lifeline_start_y,
                },
                LayoutPoint {
                    x: cx,
                    y: bottom_top_y,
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
        });
    }
    Ok(())
}
