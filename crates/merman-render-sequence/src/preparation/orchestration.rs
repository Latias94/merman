use super::actors::{
    SequenceActorLifecycle, SequenceActorLifecycleContext, SequenceFooterActorContext,
    SequenceTopActorContext, append_sequence_footer_actors, append_sequence_top_actors,
    sequence_actor_is_type_width_limited,
};
use super::block_steps::{
    BlockStepPlanContext, SequenceBlockPlan, is_block_end, is_block_section, is_block_start,
    plan_sequence_blocks,
};
use super::message_metrics::{SequenceMessageMetricView, SequenceMessageOwner};
use super::messages::{SequenceMessageLayoutContext, layout_sequence_message};
use super::native_theme::SequenceOpenMarkerLayout;
use super::notes::{SequenceNoteLayoutContext, layout_sequence_note};
use super::rect::SequenceRectOpen;
use super::{SEQUENCE_FRAME_SIDE_PAD_PX, SequenceLayoutCheckpoints};
use crate::activation::{
    SequenceActivationGeometryBuilder, SequenceActivationState, SequencePreparedActivationGeometry,
};
use crate::frame::SequenceBlockLayout;
use crate::model::SequenceActivationLayout;
use merman_model::families::sequence::{
    SequenceControlKind, SequenceControlRole, SequenceDiagramModel, SequenceMessage,
    SequenceMessageKind,
};
use merman_model::presentation::PresentationConfig;
use merman_render_core::{
    Bounds, LayoutEdge, LayoutNode, Result,
    text::{TextMeasurer, TextStyle},
};
use std::collections::HashMap;

pub(super) struct SequenceLayoutGraphContext<'a> {
    pub(super) model: &'a SequenceDiagramModel,
    pub(super) actor_index: &'a HashMap<&'a str, usize>,
    pub(super) actor_centers_x: &'a [f64],
    pub(super) actor_widths: &'a [f64],
    pub(super) actor_base_heights: &'a [f64],
    pub(super) actor_label_footprints: &'a [Option<super::SequenceActorLabelFootprint>],
    pub(super) actor_text_heights: &'a [f64],
    pub(super) actor_top_offset_y: f64,
    pub(super) max_actor_layout_height: f64,
    pub(super) sequence_default_width: f64,
    pub(super) actor_height: f64,
    pub(super) actor_margin: f64,
    pub(super) box_margin: f64,
    pub(super) note_margin: f64,
    pub(super) box_text_margin: f64,
    pub(super) label_box_height: f64,
    pub(super) block_label_box_height: f64,
    pub(super) block_label_box_width: f64,
    pub(super) right_angles: bool,
    pub(super) is_neo: bool,
    pub(super) open_marker: Option<SequenceOpenMarkerLayout>,
    pub(super) wrap_padding: f64,
    pub(super) mirror_actors: bool,
    pub(super) activation_width: f64,
    pub(super) measurer: &'a dyn TextMeasurer,
    pub(super) msg_text_style: &'a TextStyle,
    pub(super) msg_terminal_text_style: &'a TextStyle,
    pub(super) note_text_style: &'a TextStyle,
    pub(super) note_terminal_text_style: &'a TextStyle,
    pub(super) loop_text_style: &'a TextStyle,
    pub(super) math_config: &'a PresentationConfig,
    pub(super) typography: &'a super::SequenceTypographyPlan,
    pub(super) math_sidecar: &'a dyn super::SequenceMathArtifactStore,
    pub(super) message_metrics: SequenceMessageMetricView<'a>,
    pub(super) checkpoints: SequenceLayoutCheckpoints<'a>,
}

pub(super) struct SequenceLayoutGraph {
    pub(super) nodes: Vec<LayoutNode>,
    pub(super) edges: Vec<LayoutEdge>,
    pub(super) block_layouts_by_id: rustc_hash::FxHashMap<String, SequenceBlockLayout>,
    pub(super) block_widths_by_id: rustc_hash::FxHashMap<String, f64>,
    pub(super) activations: Vec<SequenceActivationLayout>,
    pub(super) activation_geometry: SequencePreparedActivationGeometry,
    pub(super) bottom_box_top_y: f64,
    pub(super) box_height: f64,
    pub(super) bounds_start_x: f64,
    pub(super) bounds_stop_x: f64,
}

struct OpenSequenceBlockLayout {
    id: String,
    start_y: f64,
    /// Position of this control block in Mermaid's active `sequenceItems` stack.
    sequence_item_index: usize,
    resolved_x: [Option<f64>; 2],
    section_ys_by_id: rustc_hash::FxHashMap<String, f64>,
}

struct OpenSequenceRectLayout {
    geometry: SequenceRectOpen,
    empty_descendant_bounds: Option<Bounds>,
}

fn union_rect_bounds(bounds: &mut Bounds, child: &Bounds) {
    bounds.min_x = bounds.min_x.min(child.min_x);
    bounds.min_y = bounds.min_y.min(child.min_y);
    bounds.max_x = bounds.max_x.max(child.max_x);
    bounds.max_y = bounds.max_y.max(child.max_y);
}

fn include_rect_node_bounds(node: &mut LayoutNode, child_bounds: &Bounds) {
    let original = Bounds::from_center(node.x, node.y, node.width, node.height);
    let mut union = original.clone();
    union_rect_bounds(&mut union, child_bounds);
    if union.min_x != original.min_x || union.max_x != original.max_x {
        node.x = (union.min_x + union.max_x) / 2.0;
        node.width = union.max_x - union.min_x;
    }
    if union.min_y != original.min_y || union.max_y != original.max_y {
        node.y = (union.min_y + union.max_y) / 2.0;
        node.height = union.max_y - union.min_y;
    }
}

#[derive(Default)]
struct SequenceItemBounds {
    stop_y: Option<f64>,
    horizontal: Option<(f64, f64)>,
    frame_content: Option<(f64, f64)>,
    frame_descendants: FrameEnvelope,
}

impl SequenceItemBounds {
    fn include_horizontal(&mut self, min_x: f64, max_x: f64) {
        extend_horizontal(&mut self.horizontal, min_x, max_x);
    }
}

fn extend_horizontal(bounds: &mut Option<(f64, f64)>, min_x: f64, max_x: f64) {
    *bounds = Some(bounds.map_or((min_x, max_x), |(left, right)| {
        (left.min(min_x), right.max(max_x))
    }));
}

type FrameEnvelope = [Option<FrameEndpoint>; 2];

#[derive(Clone, Copy)]
enum FrameSide {
    Left,
    Right,
}

impl FrameSide {
    const BOTH: [Self; 2] = [Self::Left, Self::Right];

    fn apply_margin(self, x: f64, margin: f64) -> f64 {
        match self {
            Self::Left => x - margin,
            Self::Right => x + margin,
        }
    }

    fn outermost(self, first: f64, second: f64) -> f64 {
        match self {
            Self::Left => first.min(second),
            Self::Right => first.max(second),
        }
    }

    fn ordered_x(self, x: f64) -> f64 {
        match self {
            Self::Left => x,
            Self::Right => -x,
        }
    }

    fn include(self, resolved: &mut Option<f64>, x: f64) {
        *resolved = Some(resolved.map_or(x, |current| self.outermost(current, x)));
    }
}

#[derive(Clone, Copy)]
struct FrameEndpoint {
    x: f64,
    depth: usize,
}

impl FrameEndpoint {
    fn at(self, side: FrameSide, block_index: usize, box_margin: f64) -> f64 {
        side.apply_margin(
            self.x,
            self.depth.saturating_sub(block_index) as f64 * box_margin,
        )
    }

    /// Compares unrounded endpoints after cancelling the margin common to both depths.
    /// When the margin products are exact, FastTwoSum breaks ties in the translated sum.
    /// Otherwise, an uncertain order must be resolved at each ancestor's own depth.
    fn outermost(
        self,
        other: Self,
        side: FrameSide,
        box_margin: f64,
        margin_error: f64,
    ) -> Option<Self> {
        let (shallow, deep) = if self.depth <= other.depth {
            (self, other)
        } else {
            (other, self)
        };
        if shallow.depth == deep.depth || box_margin == 0.0 {
            return Some(
                if side.outermost(shallow.x, deep.x).to_bits() == shallow.x.to_bits() {
                    shallow
                } else {
                    deep
                },
            );
        }
        if shallow.x == deep.x && shallow.x.is_finite() {
            return Some(if box_margin > 0.0 { deep } else { shallow });
        }

        let shallow_x = side.ordered_x(shallow.x);
        let deep_x = side.ordered_x(deep.x);
        let offset = -((deep.depth - shallow.depth) as f64 * box_margin);
        let shifted = deep_x + offset;
        if margin_error == 0.0 {
            let deep_wins = if shifted == shallow_x {
                let residual = if deep_x.abs() >= offset.abs() {
                    offset - (shifted - deep_x)
                } else {
                    deep_x - (shifted - offset)
                };
                residual < 0.0
            } else {
                shallow_x.is_nan() || shifted < shallow_x
            };
            return Some(if deep_wins { deep } else { shallow });
        }

        if shifted.next_up() < (shallow_x - margin_error).next_down() {
            Some(deep)
        } else if shifted.next_down() > (shallow_x + margin_error).next_up() {
            Some(shallow)
        } else {
            None
        }
    }
}

/// Bounds the rounding error of the three depth-margin products in an endpoint comparison.
fn frame_margin_error(box_margin: f64, depth_bound: usize) -> f64 {
    const FRACTION_MASK: u64 = (1 << 52) - 1;
    let bits = box_margin.to_bits();
    let fraction = bits & FRACTION_MASK;
    let significand = if box_margin.abs() < f64::MIN_POSITIVE {
        fraction
    } else {
        fraction | (1 << 52)
    };
    let depth_margin = depth_bound as f64 * box_margin.abs();
    let odd_significand = significand >> significand.trailing_zeros().min(63);
    if depth_margin.is_finite() && u128::from(odd_significand) * depth_bound as u128 <= 1 << 53 {
        0.0
    } else {
        depth_margin * (4.0 * f64::EPSILON)
    }
}

#[derive(Clone, Copy)]
enum FrameEnvelopeMode {
    Deferred { margin_error: f64 },
    Legacy,
}

fn frame_envelope_mode(
    messages: &[SequenceMessage],
    box_margin: f64,
    checkpoints: SequenceLayoutCheckpoints<'_>,
) -> Result<FrameEnvelopeMode> {
    let mut stack = Vec::new();
    let mut max_depth = 0;
    for (index, message) in messages.iter().enumerate() {
        checkpoints.checkpoint_loop(index)?;
        if let Some(control) = message.control_semantics() {
            let is_rect = control.kind == SequenceControlKind::Rect;
            match control.role {
                SequenceControlRole::Start => {
                    stack.push(is_rect);
                    max_depth = max_depth.max(stack.len());
                }
                SequenceControlRole::End if stack.pop() != Some(is_rect) => {
                    return Ok(FrameEnvelopeMode::Legacy);
                }
                _ => {}
            }
        }
    }
    if !box_margin.is_finite() || !(max_depth as f64 * box_margin.abs()).is_finite() {
        return Ok(FrameEnvelopeMode::Legacy);
    }
    Ok(FrameEnvelopeMode::Deferred {
        margin_error: frame_margin_error(box_margin, max_depth),
    })
}

#[cfg(test)]
thread_local! {
    pub(super) static FRAME_HORIZONTAL_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn record_frame_horizontal_visit() {
    FRAME_HORIZONTAL_VISITS.set(FRAME_HORIZONTAL_VISITS.get() + 1);
}

fn visit_open_frame_bounds(
    open_blocks: &mut [OpenSequenceBlockLayout],
    checkpoints: SequenceLayoutCheckpoints<'_>,
    mut visit: impl FnMut(&mut OpenSequenceBlockLayout),
) -> Result<()> {
    checkpoints.work_meter.charge(open_blocks.len())?;
    for (index, block) in open_blocks.iter_mut().enumerate() {
        checkpoints.checkpoint_loop(index)?;
        #[cfg(test)]
        record_frame_horizontal_visit();
        visit(block);
    }
    Ok(())
}

fn merge_frame_envelopes(
    current: &mut FrameEnvelope,
    incoming: FrameEnvelope,
    open_blocks: &mut [OpenSequenceBlockLayout],
    box_margin: f64,
    margin_error: f64,
    checkpoints: SequenceLayoutCheckpoints<'_>,
) -> Result<()> {
    for (side_index, (slot, incoming)) in current.iter_mut().zip(incoming).enumerate() {
        let Some(incoming) = incoming else { continue };
        let Some(current) = *slot else {
            *slot = Some(incoming);
            continue;
        };
        let side = FrameSide::BOTH[side_index];
        *slot = current.outermost(incoming, side, box_margin, margin_error);
        if slot.is_none() {
            visit_open_frame_bounds(open_blocks, checkpoints, |block| {
                let endpoint = side.outermost(
                    current.at(side, block.sequence_item_index, box_margin),
                    incoming.at(side, block.sequence_item_index, box_margin),
                );
                side.include(&mut block.resolved_x[side_index], endpoint);
            })?;
        }
    }
    Ok(())
}

struct SequenceLayoutLoopState<'a> {
    cursor_y: f64,
    sequence_items: Vec<SequenceItemBounds>,
    open_sequence_blocks: Vec<OpenSequenceBlockLayout>,
    block_layouts_by_id: rustc_hash::FxHashMap<String, SequenceBlockLayout>,
    rect_stack: Vec<OpenSequenceRectLayout>,
    activation_state: SequenceActivationState,
    activation_geometry: SequenceActivationGeometryBuilder,
    actor_lifecycle: SequenceActorLifecycle<'a>,
    actor_center_bounds: (f64, f64),
    frame_envelope_mode: FrameEnvelopeMode,
    bounds_start_x: f64,
    bounds_stop_x: f64,
}

impl<'a> SequenceLayoutLoopState<'a> {
    fn new(ctx: &SequenceLayoutGraphContext<'a>) -> Result<Self> {
        let activation_state = SequenceActivationState::new(ctx.activation_width);
        let actor_lifecycle = SequenceActorLifecycle::new(SequenceActorLifecycleContext {
            model: ctx.model,
            actor_index: ctx.actor_index,
            actor_base_heights: ctx.actor_base_heights,
            actor_widths: ctx.actor_widths,
            actor_label_footprints: ctx.actor_label_footprints,
            actor_height: ctx.actor_height,
            classic_label_box_height: (!ctx.is_neo).then_some(ctx.label_box_height),
            mirror_actors: ctx.mirror_actors,
            checkpoints: ctx.checkpoints,
        });
        let mut bounds = None;
        let mut actor_center_bounds = None;
        for (actor_position, (center_x, width)) in ctx
            .actor_centers_x
            .iter()
            .copied()
            .zip(ctx.actor_widths.iter().copied())
            .enumerate()
        {
            ctx.checkpoints.checkpoint_loop(actor_position)?;
            let actor_bounds = (center_x - width / 2.0, center_x + width / 2.0);
            bounds = Some(bounds.map_or(actor_bounds, |current: (f64, f64)| {
                (current.0.min(actor_bounds.0), current.1.max(actor_bounds.1))
            }));
            actor_center_bounds = Some(
                actor_center_bounds.map_or((center_x, center_x), |current: (f64, f64)| {
                    (current.0.min(center_x), current.1.max(center_x))
                }),
            );
        }
        let (bounds_start_x, bounds_stop_x) =
            bounds.unwrap_or((0.0, ctx.sequence_default_width.max(1.0)));
        let actor_center_bounds = actor_center_bounds.unwrap_or((bounds_start_x, bounds_stop_x));

        Ok(Self {
            cursor_y: ctx.actor_top_offset_y + ctx.max_actor_layout_height,
            sequence_items: Vec::new(),
            open_sequence_blocks: Vec::new(),
            block_layouts_by_id: rustc_hash::FxHashMap::default(),
            rect_stack: Vec::new(),
            activation_state,
            activation_geometry: SequenceActivationGeometryBuilder::new(
                ctx.typography.compat_binding().svg_activation_width,
            ),
            actor_lifecycle,
            actor_center_bounds,
            frame_envelope_mode: frame_envelope_mode(
                &ctx.model.messages,
                ctx.box_margin,
                ctx.checkpoints,
            )?,
            bounds_start_x,
            bounds_stop_x,
        })
    }

    fn open_content_block(&mut self) {
        self.sequence_items.push(SequenceItemBounds::default());
    }

    fn open_sequence_block(&mut self, id: &str, start_y: f64) {
        let sequence_item_index = self.sequence_items.len();
        self.open_content_block();
        self.open_sequence_blocks.push(OpenSequenceBlockLayout {
            id: id.to_string(),
            start_y,
            sequence_item_index,
            resolved_x: [None; 2],
            section_ys_by_id: rustc_hash::FxHashMap::default(),
        });
    }

    fn add_sequence_section(&mut self, id: &str, y: f64) {
        if let Some(open) = self.open_sequence_blocks.last_mut() {
            open.section_ys_by_id.insert(id.to_string(), y);
        }
    }

    fn include_inserted_bottom(&mut self, inserted_bottom_y: f64, box_margin: f64) {
        include_block_stopy(&mut self.sequence_items, inserted_bottom_y, box_margin);
    }

    fn include_inserted_horizontal(
        &mut self,
        min_x: f64,
        max_x: f64,
        ctx: &SequenceLayoutGraphContext<'_>,
    ) -> Result<()> {
        let box_margin = ctx.box_margin;
        let sequence_item_depth = self.sequence_items.len();
        let nested_margin = sequence_item_depth as f64 * box_margin;
        self.bounds_start_x = self.bounds_start_x.min(min_x - nested_margin);
        self.bounds_stop_x = self.bounds_stop_x.max(max_x + nested_margin);

        // A rect uses the same insertions as a control frame. Closing an item propagates
        // its horizontal bounds to the parent with one more box margin.
        if let Some(item) = self.sequence_items.last_mut() {
            if !self.rect_stack.is_empty() {
                item.include_horizontal(min_x - box_margin, max_x + box_margin);
            }
            if !self.open_sequence_blocks.is_empty()
                && matches!(self.frame_envelope_mode, FrameEnvelopeMode::Deferred { .. })
            {
                #[cfg(test)]
                record_frame_horizontal_visit();
                extend_horizontal(&mut item.frame_content, min_x, max_x);
            }
        }

        if !self.open_sequence_blocks.is_empty()
            && matches!(self.frame_envelope_mode, FrameEnvelopeMode::Legacy)
        {
            include_legacy_frame_horizontal(
                &mut self.open_sequence_blocks,
                sequence_item_depth,
                [min_x, max_x],
                box_margin,
                ctx.checkpoints,
            )?;
        }
        Ok(())
    }

    fn close_content_block(
        &mut self,
        box_margin: f64,
        checkpoints: SequenceLayoutCheckpoints<'_>,
    ) -> Result<(Option<(f64, f64)>, FrameEnvelope)> {
        let depth = self.sequence_items.len();
        let (stop_y, horizontal, closed) =
            close_content_bounds(&mut self.sequence_items, self.cursor_y, box_margin);
        self.cursor_y = stop_y;
        let FrameEnvelopeMode::Deferred { margin_error } = self.frame_envelope_mode else {
            return Ok((horizontal, [None; 2]));
        };
        let content = closed.frame_content.map_or([None; 2], |(left, right)| {
            [left, right].map(|x| Some(FrameEndpoint { x, depth }))
        });
        let mut envelope = closed.frame_descendants;
        merge_frame_envelopes(
            &mut envelope,
            content,
            &mut self.open_sequence_blocks,
            box_margin,
            margin_error,
            checkpoints,
        )?;
        Ok((horizontal, envelope))
    }

    fn propagate_frame_envelope(
        &mut self,
        envelope: FrameEnvelope,
        box_margin: f64,
        checkpoints: SequenceLayoutCheckpoints<'_>,
    ) -> Result<()> {
        if let FrameEnvelopeMode::Deferred { margin_error } = self.frame_envelope_mode
            && let Some(parent) = self.sequence_items.last_mut()
        {
            #[cfg(test)]
            record_frame_horizontal_visit();
            merge_frame_envelopes(
                &mut parent.frame_descendants,
                envelope,
                &mut self.open_sequence_blocks,
                box_margin,
                margin_error,
                checkpoints,
            )?;
        }
        Ok(())
    }

    fn close_sequence_block(&mut self, ctx: &SequenceLayoutGraphContext<'_>) -> Result<()> {
        let (_, envelope) = self.close_content_block(ctx.box_margin, ctx.checkpoints)?;
        if let Some(mut open) = self.open_sequence_blocks.pop() {
            #[cfg(test)]
            record_frame_horizontal_visit();
            for (side, (resolved, endpoint)) in FrameSide::BOTH
                .into_iter()
                .zip(open.resolved_x.iter_mut().zip(envelope))
            {
                if let Some(endpoint) = endpoint {
                    side.include(
                        resolved,
                        endpoint.at(side, open.sequence_item_index, ctx.box_margin),
                    );
                }
            }
            let [left, right] = open.resolved_x;
            self.block_layouts_by_id.insert(
                open.id,
                SequenceBlockLayout {
                    start_y: open.start_y,
                    stop_y: self.cursor_y,
                    start_x: left,
                    stop_x: right,
                    section_ys_by_id: open.section_ys_by_id,
                },
            );
        }
        self.propagate_frame_envelope(envelope, ctx.box_margin, ctx.checkpoints)
    }
}

fn include_legacy_frame_horizontal(
    open_blocks: &mut [OpenSequenceBlockLayout],
    depth: usize,
    horizontal: [f64; 2],
    box_margin: f64,
    checkpoints: SequenceLayoutCheckpoints<'_>,
) -> Result<()> {
    visit_open_frame_bounds(open_blocks, checkpoints, |block| {
        let margin = depth.saturating_sub(block.sequence_item_index) as f64 * box_margin;
        for (side, (resolved, x)) in FrameSide::BOTH
            .into_iter()
            .zip(block.resolved_x.iter_mut().zip(horizontal))
        {
            side.include(resolved, side.apply_margin(x, margin));
        }
    })
}

fn include_block_stopy(
    sequence_items: &mut [SequenceItemBounds],
    inserted_bottom_y: f64,
    box_margin: f64,
) {
    if let Some(item) = sequence_items.last_mut() {
        let candidate = inserted_bottom_y + box_margin;
        item.stop_y = Some(
            item.stop_y
                .map_or(candidate, |current| current.max(candidate)),
        );
    }
}

fn close_content_bounds(
    sequence_items: &mut Vec<SequenceItemBounds>,
    cursor_y: f64,
    box_margin: f64,
) -> (f64, Option<(f64, f64)>, SequenceItemBounds) {
    let closed = sequence_items.pop().unwrap_or_default();
    let horizontal = closed
        .horizontal
        .filter(|(left, right)| left.is_finite() && right.is_finite());
    if let Some(parent) = sequence_items.last_mut() {
        if let Some(stop_y) = closed.stop_y {
            let candidate = stop_y + box_margin;
            parent.stop_y = Some(
                parent
                    .stop_y
                    .map_or(candidate, |current| current.max(candidate)),
            );
        }
        if let Some((left, right)) = horizontal {
            parent.include_horizontal(left - box_margin, right + box_margin);
        }
    }
    (
        closed.stop_y.unwrap_or(cursor_y + box_margin),
        horizontal,
        closed,
    )
}

fn handle_sequence_directive<'a>(
    msg: &'a SequenceMessage,
    directive_steps: &HashMap<String, f64>,
    state: &mut SequenceLayoutLoopState<'a>,
    ctx: &SequenceLayoutGraphContext<'a>,
) -> Result<bool> {
    if state
        .activation_state
        .handle_directive(msg, ctx.actor_index, ctx.actor_centers_x)
    {
        let Some((actor_id, actor_index, center_x)) = msg.from.as_deref().and_then(|actor_id| {
            let actor_index = *ctx.actor_index.get(actor_id)?;
            Some((
                actor_id,
                actor_index,
                *ctx.actor_centers_x.get(actor_index)?,
            ))
        }) else {
            return Ok(true);
        };
        match msg.semantic_kind() {
            SequenceMessageKind::ActivationStart => {
                state.activation_geometry.start(
                    &msg.id,
                    actor_id,
                    actor_index,
                    center_x,
                    state.cursor_y,
                );
            }
            SequenceMessageKind::ActivationEnd => {
                let bounds = state
                    .activation_geometry
                    .end(actor_index, state.cursor_y)
                    .map(|rect| (rect.x, rect.x + rect.width, rect.y + rect.height));
                if let Some((start_x, stop_x, stop_y)) = bounds {
                    state.activation_geometry.include_inserted_top(
                        stop_y - 10.0,
                        ctx.box_margin,
                        ctx.checkpoints.work_meter,
                    )?;
                    include_rect_stack_bounds(&mut state.rect_stack, start_x, stop_x, stop_y);
                    state.include_inserted_horizontal(start_x, stop_x, ctx)?;
                    state.include_inserted_bottom(stop_y, ctx.box_margin);
                }
            }
            _ => {}
        }
        return Ok(true);
    }

    if is_block_start(msg) {
        let start_y = state.cursor_y + ctx.box_margin;
        state.open_sequence_block(&msg.id, start_y);
        state.cursor_y += directive_steps
            .get(msg.id.as_str())
            .copied()
            .unwrap_or_default();
        return Ok(true);
    }
    if is_block_end(msg) {
        state.close_sequence_block(ctx)?;
        return Ok(true);
    }
    if is_block_section(msg) {
        let section_y = state.cursor_y + ctx.box_margin + ctx.box_text_margin;
        state.add_sequence_section(&msg.id, section_y);
        state.cursor_y += directive_steps
            .get(msg.id.as_str())
            .copied()
            .unwrap_or_default();
        return Ok(true);
    }
    Ok(false)
}

fn handle_sequence_rect(
    msg: &SequenceMessage,
    state: &mut SequenceLayoutLoopState<'_>,
    ctx: &SequenceLayoutGraphContext<'_>,
    rect_step_start: f64,
    nodes: &mut Vec<LayoutNode>,
) -> Result<bool> {
    let box_margin = ctx.box_margin;
    match msg.control_semantics() {
        Some(semantics)
            if semantics.kind == SequenceControlKind::Rect
                && semantics.role == SequenceControlRole::Start =>
        {
            state.rect_stack.push(OpenSequenceRectLayout {
                geometry: SequenceRectOpen::new(msg.id.clone(), state.cursor_y + box_margin),
                empty_descendant_bounds: None,
            });
            state.cursor_y += rect_step_start;
            state.open_content_block();
            Ok(true)
        }
        Some(semantics)
            if semantics.kind == SequenceControlKind::Rect
                && semantics.role == SequenceControlRole::End =>
        {
            let (horizontal, envelope) = state.close_content_block(box_margin, ctx.checkpoints)?;
            state.propagate_frame_envelope(envelope, box_margin, ctx.checkpoints)?;
            if let Some(open) = state.rect_stack.pop() {
                let mut closed = open.geometry.close(state.actor_center_bounds);
                if let Some((left, right)) = horizontal {
                    closed.node.x = (left + right) / 2.0;
                    closed.node.width = (right - left).max(1.0);
                }
                if let Some(bounds) = &open.empty_descendant_bounds {
                    include_rect_node_bounds(&mut closed.node, bounds);
                }
                if let Some(parent) = state.rect_stack.last_mut() {
                    parent.geometry.include_min_max(
                        closed.left - SEQUENCE_FRAME_SIDE_PAD_PX,
                        closed.right + SEQUENCE_FRAME_SIDE_PAD_PX,
                        closed.bottom,
                    );
                    if horizontal.is_none() || open.empty_descendant_bounds.is_some() {
                        let bounds = Bounds::from_center(
                            closed.node.x,
                            closed.node.y,
                            closed.node.width,
                            closed.node.height,
                        );
                        if let Some(parent_bounds) = &mut parent.empty_descendant_bounds {
                            union_rect_bounds(parent_bounds, &bounds);
                        } else {
                            parent.empty_descendant_bounds = Some(bounds);
                        }
                    }
                }
                nodes.push(closed.node);
            }
            Ok(true)
        }
        _ => Ok(false),
    }
}

fn handle_sequence_note(
    msg: &SequenceMessage,
    message_index: usize,
    state: &mut SequenceLayoutLoopState<'_>,
    ctx: &SequenceLayoutGraphContext<'_>,
    nodes: &mut Vec<LayoutNode>,
) -> Result<bool> {
    if msg.semantic_kind() != SequenceMessageKind::Note {
        return Ok(false);
    }

    let Some(note) = layout_sequence_note(
        msg,
        SequenceNoteLayoutContext {
            actor_index: ctx.actor_index,
            actor_centers_x: ctx.actor_centers_x,
            actor_widths: ctx.actor_widths,
            actor_margin: ctx.actor_margin,
            note_default_width: ctx.sequence_default_width,
            note_margin: ctx.note_margin,
            wrap_padding: ctx.wrap_padding,
            box_margin: ctx.box_margin,
            cursor_y: state.cursor_y,
            measurer: ctx.measurer,
            note_text_style: ctx.note_text_style,
            note_terminal_text_style: ctx.note_terminal_text_style,
            math_config: ctx.math_config,
            math_terminal_style: ctx
                .typography
                .terminal_text_style(super::SequenceTextSurface::NoteLabel),
            math_sidecar: ctx.math_sidecar,
            message_index,
            checkpoints: ctx.checkpoints,
        },
    )?
    else {
        return Ok(true);
    };

    include_rect_stack_bounds(
        &mut state.rect_stack,
        note.rect_min_x,
        note.rect_max_x,
        note.rect_max_y,
    );
    let left = note.node.x - note.node.width / 2.0;
    let right = note.node.x + note.node.width / 2.0;
    state.include_inserted_horizontal(left, right, ctx)?;
    state.include_inserted_bottom(note.rect_max_y, ctx.box_margin);
    state.activation_geometry.include_inserted_top(
        note.node.y - note.node.height / 2.0,
        ctx.box_margin,
        ctx.checkpoints.work_meter,
    )?;

    nodes.push(note.node);
    state.cursor_y += note.cursor_step;
    Ok(true)
}

fn handle_sequence_message(
    msg: &SequenceMessage,
    msg_idx: usize,
    state: &mut SequenceLayoutLoopState<'_>,
    ctx: &SequenceLayoutGraphContext<'_>,
    edges: &mut Vec<LayoutEdge>,
    actor_is_type_width_limited: &dyn Fn(&str) -> bool,
) -> Result<bool> {
    let Some(message) = layout_sequence_message(
        msg,
        SequenceMessageLayoutContext {
            actor_index: ctx.actor_index,
            actor_centers_x: ctx.actor_centers_x,
            actor_widths: ctx.actor_widths,
            activation_state: &state.activation_state,
            msg_idx,
            actor_width_min: ctx.sequence_default_width,
            box_margin: ctx.box_margin,
            wrap_padding: ctx.wrap_padding,
            is_neo: ctx.is_neo,
            open_marker: ctx.open_marker,
            right_angles: ctx.right_angles,
            message_font_size: ctx.msg_text_style.font_size,
            cursor_y: state.cursor_y,
            measurer: ctx.measurer,
            msg_text_style: ctx.msg_text_style,
            msg_terminal_text_style: ctx.msg_terminal_text_style,
            math_config: ctx.math_config,
            math_terminal_style: ctx
                .typography
                .terminal_text_style(super::SequenceTextSurface::MessageLabel),
            math_sidecar: ctx.math_sidecar,
            premeasured_bound: ctx
                .message_metrics
                .get(SequenceMessageOwner::from_model_index(msg_idx), msg),
            created_actor_index: msg
                .to
                .as_deref()
                .and_then(|to| state.actor_lifecycle.created_actor_index(to)),
            destroyed_from_index: msg
                .from
                .as_deref()
                .and_then(|from| state.actor_lifecycle.destroyed_actor_index(from)),
            destroyed_to_index: msg
                .to
                .as_deref()
                .and_then(|to| state.actor_lifecycle.destroyed_actor_index(to)),
            mirror_actors: ctx.mirror_actors,
            actor_is_type_width_limited,
            checkpoints: ctx.checkpoints,
        },
    )?
    else {
        return Ok(false);
    };
    let message_end = state.actor_lifecycle.place_message_end(
        msg_idx,
        &message,
        state.cursor_y + message.cursor_step,
    );
    let super::messages::SequenceMessageLayout {
        edge,
        from_x,
        to_x,
        inserted_min_x,
        inserted_max_x,
        inserted_top_y,
        ..
    } = message;

    include_rect_stack_bounds(
        &mut state.rect_stack,
        from_x.min(to_x) - SEQUENCE_FRAME_SIDE_PAD_PX,
        from_x.max(to_x) + SEQUENCE_FRAME_SIDE_PAD_PX,
        message_end.rect_bottom_y,
    );
    state.include_inserted_horizontal(inserted_min_x, inserted_max_x, ctx)?;
    state.activation_geometry.include_inserted_top(
        inserted_top_y,
        ctx.box_margin,
        ctx.checkpoints.work_meter,
    )?;
    state.cursor_y = message_end.cursor_y;
    state.include_inserted_bottom(message_end.frame_bottom_y, ctx.box_margin);
    edges.push(edge);
    Ok(true)
}

pub(super) fn build_sequence_layout_graph(
    ctx: SequenceLayoutGraphContext<'_>,
) -> Result<SequenceLayoutGraph> {
    #[cfg(feature = "benchmark-stages")]
    let _stage =
        merman_model::benchmark_stages::enter(merman_model::benchmark_stages::Stage::LayoutSolve);
    let mut nodes: Vec<LayoutNode> = Vec::new();
    let mut edges: Vec<LayoutEdge> = Vec::new();

    append_sequence_top_actors(
        &mut nodes,
        SequenceTopActorContext {
            actor_order: &ctx.model.actor_order,
            actors: &ctx.model.actors,
            actor_widths: ctx.actor_widths,
            actor_centers_x: ctx.actor_centers_x,
            actor_base_heights: ctx.actor_base_heights,
            actor_label_footprints: ctx.actor_label_footprints,
            actor_text_heights: ctx.actor_text_heights,
            is_neo: ctx.is_neo,
            actor_top_offset_y: ctx.actor_top_offset_y,
            label_box_height: ctx.label_box_height,
            checkpoints: ctx.checkpoints,
        },
    )?;

    let SequenceBlockPlan {
        directive_steps,
        widths_by_id: block_widths_by_id,
    } = plan_sequence_blocks(BlockStepPlanContext {
        model: ctx.model,
        actor_index: ctx.actor_index,
        actor_centers_x: ctx.actor_centers_x,
        actor_widths: ctx.actor_widths,
        actor_margin: ctx.actor_margin,
        activation_width: ctx.activation_width,
        box_margin: ctx.box_margin,
        box_text_margin: ctx.box_text_margin,
        label_box_height: ctx.block_label_box_height,
        label_box_width: ctx.block_label_box_width,
        sequence_default_width: ctx.sequence_default_width,
        wrap_padding: ctx.wrap_padding,
        note_margin: ctx.note_margin,
        is_neo: ctx.is_neo,
        open_marker: ctx.open_marker,
        measurer: ctx.measurer,
        msg_text_style: ctx.msg_text_style,
        note_text_style: ctx.note_text_style,
        loop_text_style: ctx.loop_text_style,
        math_config: ctx.math_config,
        math_terminal_style: ctx
            .typography
            .terminal_text_style(super::SequenceTextSurface::ControlPrimaryTitle),
        note_math_terminal_style: ctx
            .typography
            .terminal_text_style(super::SequenceTextSurface::NoteLabel),
        math_sidecar: ctx.math_sidecar,
        message_metrics: ctx.message_metrics,
        checkpoints: ctx.checkpoints,
    })?;

    let rect_step_start = 2.0 * ctx.box_margin;
    let mut state = SequenceLayoutLoopState::new(&ctx)?;
    let actor_is_type_width_limited = |actor_id: &str| -> bool {
        sequence_actor_is_type_width_limited(&ctx.model.actors, actor_id)
    };

    for (msg_idx, msg) in ctx.model.messages.iter().enumerate() {
        ctx.checkpoints.checkpoint_loop(msg_idx)?;
        if handle_sequence_directive(msg, &directive_steps, &mut state, &ctx)? {
            continue;
        }

        if handle_sequence_rect(msg, &mut state, &ctx, rect_step_start, &mut nodes)? {
            continue;
        }

        if handle_sequence_note(msg, msg_idx, &mut state, &ctx, &mut nodes)? {
            continue;
        }

        if handle_sequence_message(
            msg,
            msg_idx,
            &mut state,
            &ctx,
            &mut edges,
            &actor_is_type_width_limited,
        )? {
            continue;
        }
    }

    let bottom_margin = 2.0 * ctx.box_margin;
    let bottom_box_top_y = state.cursor_y + bottom_margin;

    state
        .actor_lifecycle
        .apply_created_top_actor_positions(&mut nodes)?;

    append_sequence_footer_actors(
        &mut nodes,
        &mut edges,
        SequenceFooterActorContext {
            actor_order: &ctx.model.actor_order,
            actors: &ctx.model.actors,
            actor_widths: ctx.actor_widths,
            actor_centers_x: ctx.actor_centers_x,
            actor_base_heights: ctx.actor_base_heights,
            actor_label_footprints: ctx.actor_label_footprints,
            actor_text_heights: ctx.actor_text_heights,
            is_neo: ctx.is_neo,
            actor_lifecycle: &state.actor_lifecycle,
            actor_top_offset_y: ctx.actor_top_offset_y,
            bottom_box_top_y,
            mirror_actors: ctx.mirror_actors,
            label_box_height: ctx.label_box_height,
            box_text_margin: ctx.box_text_margin,
            checkpoints: ctx.checkpoints,
        },
    )?;
    ctx.checkpoints.checkpoint()?;

    // drawActors advances one shared footer cursor, including destroyed actors' heights.
    let box_height = if ctx.mirror_actors {
        let mut max_footer_height = 0.0_f64;
        for (index, node) in nodes.iter().enumerate() {
            ctx.checkpoints.checkpoint_loop(index)?;
            if node.id.starts_with("actor-bottom-") {
                max_footer_height = max_footer_height.max(node.height);
            }
        }
        bottom_box_top_y + max_footer_height + ctx.box_margin
    } else {
        state.cursor_y
    };
    let (activations, activation_geometry) = state
        .activation_geometry
        .finish(ctx.checkpoints.work_meter)?;
    Ok(SequenceLayoutGraph {
        nodes,
        edges,
        block_layouts_by_id: state.block_layouts_by_id,
        block_widths_by_id,
        activations,
        activation_geometry,
        bottom_box_top_y,
        box_height,
        bounds_start_x: state.bounds_start_x,
        bounds_stop_x: state.bounds_stop_x,
    })
}

fn include_rect_stack_bounds(
    rect_stack: &mut [OpenSequenceRectLayout],
    min_x: f64,
    max_x: f64,
    max_y: f64,
) {
    if let Some(open) = rect_stack.last_mut() {
        open.geometry.include_min_max(min_x, max_x, max_y);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        FRAME_HORIZONTAL_VISITS, FrameEndpoint, FrameEnvelopeMode, FrameSide,
        OpenSequenceBlockLayout, SequenceItemBounds, SequenceLayoutCheckpoints,
        close_content_bounds, frame_envelope_mode, frame_margin_error, include_block_stopy,
        include_legacy_frame_horizontal, merge_frame_envelopes,
    };
    use crate::frame::SEQUENCE_CHECKPOINT_INTERVAL;
    use crate::preparation::{
        prepare_sequence_diagram_typed_with_title_and_work_meter, sequence_layout_work_units,
        test_support::presentation_config,
    };
    use merman_core::{MermaidEngine, ParseOptions};
    use merman_model::families::sequence::{
        LINETYPE_LOOP_END, LINETYPE_LOOP_START, LINETYPE_RECT_END, LINETYPE_RECT_START,
        SequenceControlKind, SequenceControlRole, SequenceDiagramModel, SequenceMessage,
        SequenceMessagePayload,
    };
    use merman_model::presentation::RenderSemanticModel;
    use merman_model::{OperationControl, OperationPhase};
    use merman_render_core::Error;
    use merman_render_core::resources::{
        OperationWorkMeter, RenderResourcePolicy, ResourceLimitId,
    };
    use merman_render_core::text::{
        DeterministicTextMeasurer, TextMeasurer, TextMetrics, TextStyle,
    };
    use serde_json::json;
    use std::collections::HashMap;
    use std::sync::Arc;

    fn sequence_model(source: &str) -> SequenceDiagramModel {
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let RenderSemanticModel::Sequence(model) = parsed.model() else {
            panic!("expected Sequence model");
        };
        model.clone()
    }

    #[test]
    fn rect_contains_empty_nested_rect() {
        let model = sequence_model(
            "sequenceDiagram\n\
             participant A\n\
             participant B\n\
             participant C\n\
             A->>C: before\n\
             rect rgb(220,221,222)\n\
             A->>B: inside\n\
             rect rgb(222,221,220)\n\
             end\n\
             end\n\
             A->>B: after\n",
        );
        for margin in [10.0, -40.0] {
            let rects = prepared_rects(&model, margin);
            let [inner, outer] = rects.as_slice() else {
                panic!("expected two rects in close order");
            };
            assert!(outer.x - outer.width / 2.0 <= inner.x - inner.width / 2.0);
            assert!(outer.x + outer.width / 2.0 >= inner.x + inner.width / 2.0);
            assert!(outer.y - outer.height / 2.0 <= inner.y - inner.height / 2.0);
            assert!(outer.y + outer.height / 2.0 >= inner.y + inner.height / 2.0);
        }
    }

    #[test]
    fn empty_rect_does_not_accrue_enclosing_loop_margins() {
        let diagram = |inner: &str| {
            sequence_model(&format!(
                "sequenceDiagram\nrect rgb(220,221,222)\nA->>B: inside\n{}{inner}{}end\n",
                "loop repeat\n".repeat(20),
                "end\n".repeat(20),
            ))
        };
        let baseline = prepared_rects(&diagram(""), 10.0);
        let nested = prepared_rects(&diagram("rect rgb(222,221,220)\nend\n"), 10.0);
        let [baseline] = baseline.as_slice() else {
            panic!("expected one baseline rect");
        };
        let [inner, outer] = nested.as_slice() else {
            panic!("expected two nested rects in close order");
        };
        assert_eq!((outer.x, outer.width), (baseline.x, baseline.width));
        assert!(outer.y + outer.height / 2.0 >= inner.y + inner.height / 2.0);
    }

    fn prepared_rects(
        model: &SequenceDiagramModel,
        margin: f64,
    ) -> Vec<merman_render_core::LayoutNode> {
        prepare_sequence_diagram_typed_with_title_and_work_meter(
            model,
            None,
            &presentation_config(json!({"sequence": {"boxMargin": margin}})),
            None,
            &DeterministicTextMeasurer::default(),
            None,
            Arc::new(OperationWorkMeter::new(
                RenderResourcePolicy::unbounded_for_trusted_input(),
            )),
        )
        .unwrap()
        .layout()
        .nodes
        .iter()
        .filter(|node| node.id.starts_with("rect-"))
        .cloned()
        .collect()
    }

    #[test]
    fn deep_mixed_frames_match_per_insertion_bounds_with_linear_visits() {
        const GROUPS: usize = 28;
        const CONTROL_BLOCKS_PER_GROUP: usize = 6;
        const SIGNALS_PER_GROUP: usize = 3;
        const INNER_MESSAGES: usize = 2_048;
        let model = sequence_model(&format!(
            "sequenceDiagram\nparticipant A\nparticipant B\nparticipant C\n{}{}{}",
            "loop repeat\nA->>B: outer\nalt branch\nopt optional\npar first\n\
             critical primary\nbreak interrupt\nrect rgb(220,221,222)\n"
                .repeat(GROUPS),
            "B->>C: inner\n".repeat(INNER_MESSAGES),
            "end\nend\noption fallback\nB->>C: fallback\nend\nand parallel\n\
             B->>C: parallel\nend\nend\nend\nend\n"
                .repeat(GROUPS),
        ));
        let base_work = sequence_layout_work_units(&model).unwrap();
        let policy = RenderResourcePolicy::trusted_native()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, base_work)
            .unwrap();

        for margin in [10.0, 7.3] {
            FRAME_HORIZONTAL_VISITS.set(0);
            let meter = Arc::new(OperationWorkMeter::new(policy));
            let prepared = prepare_sequence_diagram_typed_with_title_and_work_meter(
                &model,
                None,
                &presentation_config(json!({"sequence": {"boxMargin": margin}})),
                None,
                &DeterministicTextMeasurer::default(),
                None,
                Arc::clone(&meter),
            )
            .unwrap();
            let layout = prepared.layout();
            assert_eq!(meter.used(), base_work);
            assert_eq!(
                FRAME_HORIZONTAL_VISITS.get(),
                INNER_MESSAGES
                    + SIGNALS_PER_GROUP * GROUPS
                    + CONTROL_BLOCKS_PER_GROUP * GROUPS
                    + ((CONTROL_BLOCKS_PER_GROUP + 1) * GROUPS - 1)
            );

            let actors: HashMap<_, _> = layout
                .nodes
                .iter()
                .filter_map(|node| Some((node.id.strip_prefix("actor-top-")?, node)))
                .collect();
            let mut stack = Vec::new();
            let mut expected = HashMap::new();
            for message in &model.messages {
                if let Some(control) = message.control_semantics() {
                    match control.role {
                        SequenceControlRole::Start => {
                            stack.push((message.id.as_str(), control.kind))
                        }
                        SequenceControlRole::End => {
                            stack.pop().unwrap();
                        }
                        _ => {}
                    }
                } else if let (Some(from), Some(to)) =
                    (message.from.as_deref(), message.to.as_deref())
                {
                    let (from, to) = (actors[from], actors[to]);
                    let left = from.x.min(to.x) - 1.0;
                    let right = from.x.max(to.x) + 1.0;
                    let actor_left = (from.x - from.width / 2.0).min(to.x - to.width / 2.0);
                    let (mut rect_left, mut rect_right) = (left, right);
                    for (offset, &(id, kind)) in stack.iter().rev().enumerate() {
                        rect_left -= margin;
                        rect_right += margin;
                        let (mut left, right) = if kind == SequenceControlKind::Rect {
                            (rect_left, rect_right)
                        } else {
                            let depth_margin = (offset + 1) as f64 * margin;
                            (left - depth_margin, right + depth_margin)
                        };
                        if kind == SequenceControlKind::Critical {
                            left = left.min(actor_left - 9.0);
                        }
                        let bounds = expected.entry(id).or_insert((left, right));
                        *bounds = (bounds.0.min(left), bounds.1.max(right));
                    }
                }
            }
            assert_eq!(layout.frames.len(), CONTROL_BLOCKS_PER_GROUP * GROUPS);
            for frame in &layout.frames {
                let (left, right) = expected[frame.id.as_str()];
                assert_eq!((frame.x, frame.width), (left, right - left));
                if matches!(
                    frame.kind,
                    SequenceControlKind::Par | SequenceControlKind::Critical
                ) {
                    assert_eq!(frame.sections.len(), 1);
                }
            }
            let rects: Vec<_> = layout
                .nodes
                .iter()
                .filter_map(|node| Some((node.id.strip_prefix("rect-")?, node)))
                .collect();
            assert_eq!(rects.len(), GROUPS);
            for (id, node) in rects {
                let (left, right) = expected[id];
                assert_eq!((node.x, node.width), ((left + right) / 2.0, right - left));
            }
        }
    }

    #[test]
    fn deep_frame_layout_observes_cancellation_between_insertions() {
        struct CancelDuringLayout {
            control: OperationControl,
            inner: DeterministicTextMeasurer,
        }

        impl TextMeasurer for CancelDuringLayout {
            fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
                self.inner.measure(text, style)
            }

            fn measure_svg_raw_text_bbox_height_px(&self, text: &str, style: &TextStyle) -> f64 {
                if text == "trigger" && FRAME_HORIZONTAL_VISITS.get() == 1 {
                    self.control.cancel_after_checkpoints(2);
                }
                self.inner.measure_svg_raw_text_bbox_height_px(text, style)
            }
        }

        let depth = 3 * SEQUENCE_CHECKPOINT_INTERVAL - 2;
        let model = sequence_model(&format!(
            "sequenceDiagram\n{}A->>B: first\nA->>B: trigger\n{}{}",
            "loop repeat\n".repeat(depth),
            "A->>B:\n".repeat(2_048),
            "end\n".repeat(depth),
        ));
        assert!(model.messages[depth + 2].message_text().is_empty());
        let control = OperationControl::new();
        let measurer = CancelDuringLayout {
            control: control.clone(),
            inner: DeterministicTextMeasurer::default(),
        };
        FRAME_HORIZONTAL_VISITS.set(0);
        let error = prepare_sequence_diagram_typed_with_title_and_work_meter(
            &model,
            None,
            &presentation_config(json!({})),
            None,
            &measurer,
            None,
            Arc::new(OperationWorkMeter::new_with_control(
                RenderResourcePolicy::trusted_native(),
                control,
            )),
        )
        .unwrap_err();
        assert!(matches!(error, Error::Cancelled(error) if error.phase == OperationPhase::Layout));
        assert_eq!(FRAME_HORIZONTAL_VISITS.get(), 2);
    }

    fn typed_message(message_type: i32) -> SequenceMessage {
        SequenceMessage {
            id: String::new(),
            from: None,
            to: None,
            message_type,
            message: SequenceMessagePayload::Text(String::new()),
            wrap: false,
            activate: false,
            placement: None,
            central_connection: 0,
        }
    }

    #[test]
    fn exact_frame_margin_keeps_the_unrounded_winner() {
        let margin = 10.0;
        let shallow = FrameEndpoint { x: -10.0, depth: 3 };
        let deep = FrameEndpoint {
            x: -f64::EPSILON,
            depth: 4,
        };
        assert_eq!(frame_margin_error(margin, 200), 0.0);
        let side = FrameSide::Left;
        assert_eq!(deep.at(side, shallow.depth, margin), shallow.x);
        let minimum = shallow.outermost(deep, side, margin, 0.0).unwrap();
        assert_eq!(minimum.depth, deep.depth);
        for index in 0..shallow.depth {
            assert_eq!(
                minimum.at(side, index, margin),
                shallow
                    .at(side, index, margin)
                    .min(deep.at(side, index, margin))
            );
        }
    }

    #[test]
    fn rounded_frame_margin_can_reverse_endpoint_order_between_ancestors() {
        let margin = 7.3;
        let side = FrameSide::Left;
        let shallow = FrameEndpoint { x: 0.0, depth: 2 };
        let deep = FrameEndpoint { x: 29.2, depth: 6 };
        assert!(shallow.at(side, 0, margin) < deep.at(side, 0, margin));
        assert!(shallow.at(side, 1, margin) > deep.at(side, 1, margin));

        let mut blocks = [0, 1].map(|sequence_item_index| OpenSequenceBlockLayout {
            id: String::new(),
            start_y: 0.0,
            sequence_item_index,
            resolved_x: [None; 2],
            section_ys_by_id: Default::default(),
        });
        for limit in [1, 2] {
            let meter = OperationWorkMeter::new(
                RenderResourcePolicy::unbounded_for_trusted_input()
                    .with_limit(ResourceLimitId::MaxLayoutWorkUnits, limit)
                    .unwrap(),
            );
            let mut envelope = [Some(shallow), None];
            let result = merge_frame_envelopes(
                &mut envelope,
                [Some(deep), None],
                &mut blocks,
                margin,
                frame_margin_error(margin, 6),
                SequenceLayoutCheckpoints::new(&meter),
            );
            if limit == 1 {
                assert!(result.is_err());
                assert_eq!(meter.used(), 0);
                assert!(blocks.iter().all(|block| block.resolved_x == [None; 2]));
            } else {
                result.unwrap();
                assert_eq!(meter.used(), blocks.len());
                assert!(envelope.iter().all(Option::is_none));
                assert_eq!(
                    blocks[0].resolved_x,
                    [Some(shallow.at(side, 0, margin)), None]
                );
                assert_eq!(blocks[1].resolved_x, [Some(deep.at(side, 1, margin)), None]);
            }
        }
    }

    #[test]
    fn right_frame_endpoint_translates_to_positive_zero() {
        let endpoint = FrameEndpoint { x: -10.0, depth: 1 };
        assert_eq!(
            endpoint.at(FrameSide::Right, 0, 10.0).to_bits(),
            0.0_f64.to_bits()
        );
    }

    #[test]
    fn frame_endpoints_match_direct_arithmetic_with_signed_zero_margins() {
        for box_margin in [0.0_f64, -0.0] {
            for x in [0.0_f64, -0.0] {
                let endpoint = FrameEndpoint { x, depth: 3 };
                let depth_margin = 2.0 * box_margin;
                assert_eq!(
                    endpoint.at(FrameSide::Left, 1, box_margin).to_bits(),
                    (x - depth_margin).to_bits()
                );
                assert_eq!(
                    endpoint.at(FrameSide::Right, 1, box_margin).to_bits(),
                    (x + depth_margin).to_bits()
                );
            }
        }
    }

    #[test]
    fn equal_finite_frame_endpoints_follow_margin_direction() {
        let shallow = FrameEndpoint { x: 42.0, depth: 4 };
        let deep = FrameEndpoint { x: 42.0, depth: 19 };
        for side in FrameSide::BOTH {
            for (margin, expected_depth) in [(1e-20, deep.depth), (-1e-20, shallow.depth)] {
                let winner = shallow
                    .outermost(deep, side, margin, frame_margin_error(margin, 19))
                    .unwrap();
                assert_eq!(winner.depth, expected_depth);
                for ancestor in 0..shallow.depth {
                    assert_eq!(
                        winner.at(side, ancestor, margin).to_bits(),
                        side.outermost(
                            shallow.at(side, ancestor, margin),
                            deep.at(side, ancestor, margin)
                        )
                        .to_bits()
                    );
                }
            }
        }
    }

    #[test]
    fn frame_prescan_uses_legacy_when_rect_closes_before_inner_block() {
        let messages =
            [LINETYPE_RECT_START, LINETYPE_LOOP_START, LINETYPE_RECT_END].map(typed_message);
        let meter = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        assert!(matches!(
            frame_envelope_mode(&messages, 10.0, SequenceLayoutCheckpoints::new(&meter)).unwrap(),
            FrameEnvelopeMode::Legacy
        ));
    }

    #[test]
    fn frame_prescan_uses_legacy_when_block_closes_before_inner_rect() {
        let messages =
            [LINETYPE_LOOP_START, LINETYPE_RECT_START, LINETYPE_LOOP_END].map(typed_message);
        let meter = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        assert!(matches!(
            frame_envelope_mode(&messages, 10.0, SequenceLayoutCheckpoints::new(&meter)).unwrap(),
            FrameEnvelopeMode::Legacy
        ));
    }

    #[test]
    fn frame_fallback_scans_checkpoint_after_multiple_intervals() {
        let visited = 2 * SEQUENCE_CHECKPOINT_INTERVAL;
        let depth = visited + 1;
        for legacy in [true, false] {
            let mut blocks: Vec<_> = (0..depth)
                .map(|sequence_item_index| OpenSequenceBlockLayout {
                    id: String::new(),
                    start_y: 0.0,
                    sequence_item_index,
                    resolved_x: [None; 2],
                    section_ys_by_id: Default::default(),
                })
                .collect();
            let control = OperationControl::new();
            control.cancel_after_checkpoints(3);
            let meter = OperationWorkMeter::new_with_control(
                RenderResourcePolicy::unbounded_for_trusted_input(),
                control,
            );
            let checkpoints = SequenceLayoutCheckpoints::new(&meter);
            let result = if legacy {
                include_legacy_frame_horizontal(&mut blocks, depth, [0.0, 0.0], 7.3, checkpoints)
            } else {
                let shallow = FrameEndpoint { x: 0.0, depth };
                let deep = FrameEndpoint {
                    x: 29.2,
                    depth: depth + 4,
                };
                merge_frame_envelopes(
                    &mut [Some(shallow), None],
                    [Some(deep), None],
                    &mut blocks,
                    7.3,
                    frame_margin_error(7.3, deep.depth),
                    checkpoints,
                )
            };
            assert!(matches!(
                result,
                Err(merman_render_core::Error::Cancelled(_))
            ));
            assert_eq!(meter.used(), depth);
            assert!(
                blocks[..visited]
                    .iter()
                    .all(|block| block.resolved_x[0].is_some())
            );
            assert_eq!(blocks[visited].resolved_x, [None; 2]);
        }
    }

    #[test]
    fn legacy_frames_translate_before_extrema_with_non_finite_margins() {
        let meter = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        let checkpoints = SequenceLayoutCheckpoints::new(&meter);
        let messages = [
            LINETYPE_LOOP_START,
            LINETYPE_LOOP_START,
            LINETYPE_LOOP_END,
            LINETYPE_LOOP_END,
        ]
        .map(typed_message);
        assert!(matches!(
            frame_envelope_mode(&messages, f64::MAX / 2.0, checkpoints).unwrap(),
            FrameEnvelopeMode::Deferred { .. }
        ));
        for margin in [f64::MAX, -f64::MAX, f64::INFINITY, f64::NAN] {
            assert!(matches!(
                frame_envelope_mode(&messages, margin, checkpoints).unwrap(),
                FrameEnvelopeMode::Legacy
            ));
        }

        let mut blocks = [0, 1].map(|sequence_item_index| OpenSequenceBlockLayout {
            id: String::new(),
            start_y: 0.0,
            sequence_item_index,
            resolved_x: [None; 2],
            section_ys_by_id: Default::default(),
        });
        include_legacy_frame_horizontal(&mut blocks, 1, [0.0, 0.0], f64::MAX, checkpoints).unwrap();
        include_legacy_frame_horizontal(
            &mut blocks,
            2,
            [f64::INFINITY, f64::NEG_INFINITY],
            f64::MAX,
            checkpoints,
        )
        .unwrap();
        assert_eq!(blocks[0].resolved_x, [Some(-f64::MAX), Some(f64::MAX)]);
        assert_eq!(blocks[1].resolved_x, [Some(0.0), Some(0.0)]);
        include_legacy_frame_horizontal(&mut blocks, 1, [0.0, 0.0], f64::INFINITY, checkpoints)
            .unwrap();
        assert_eq!(
            blocks[0].resolved_x,
            [Some(f64::NEG_INFINITY), Some(f64::INFINITY)]
        );
        assert_eq!(blocks[1].resolved_x, [Some(0.0), Some(0.0)]);
        assert_eq!(meter.used(), 6);
    }

    #[test]
    fn block_stopy_uses_configured_margin_and_self_message_bounds() {
        let mut ordinary = vec![SequenceItemBounds::default()];
        include_block_stopy(&mut ordinary, 100.0, 7.0);
        assert_eq!(close_content_bounds(&mut ordinary, 100.0, 7.0).0, 107.0);

        let mut self_message = vec![SequenceItemBounds::default()];
        include_block_stopy(&mut self_message, 160.0, 7.0);
        assert_eq!(close_content_bounds(&mut self_message, 130.0, 7.0).0, 167.0);
    }

    #[test]
    fn nested_blocks_keep_numeric_depth_margins() {
        let mut stack = vec![SequenceItemBounds::default(), SequenceItemBounds::default()];
        include_block_stopy(&mut stack, 160.0, 7.0);

        assert_eq!(close_content_bounds(&mut stack, 130.0, 7.0).0, 167.0);
        assert_eq!(close_content_bounds(&mut stack, 167.0, 7.0).0, 174.0);
    }

    #[test]
    fn empty_nested_block_does_not_replace_parent_content_bounds() {
        let mut stack = vec![SequenceItemBounds::default(), SequenceItemBounds::default()];
        stack[0].stop_y = Some(107.0);

        assert_eq!(close_content_bounds(&mut stack, 200.0, 7.0).0, 207.0);
        assert_eq!(stack.len(), 1);
        assert_eq!(stack[0].stop_y, Some(107.0));
    }

    #[test]
    fn later_content_consumes_an_earlier_self_message_overhang() {
        let mut stack = vec![SequenceItemBounds::default()];
        include_block_stopy(&mut stack, 160.0, 10.0);
        include_block_stopy(&mut stack, 220.0, 10.0);

        assert_eq!(close_content_bounds(&mut stack, 220.0, 10.0).0, 230.0);
    }
}
