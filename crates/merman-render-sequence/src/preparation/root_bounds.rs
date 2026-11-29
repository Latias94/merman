use super::SequenceLayoutCheckpoints;
use super::actors::SequenceActorPopupLayout;
use super::message_metrics::{SequenceMessageMetricView, SequenceMessageOwner};
use super::metrics::{SequenceMathHeightMode, measure_sequence_label_for_layout_with_prepared};
use crate::frame::SequenceFrameLayout;
use crate::model::SequenceTextLayout;
use merman_model::families::sequence::{SequenceDiagramModel, SequenceMessageKind};
use merman_model::presentation::PresentationConfig;
use merman_render_core::{
    Bounds, Error, LayoutEdge, LayoutNode, Result,
    config::config_f64,
    text::{
        TextMeasurer, TextStyle, svg_text_vertical_extents_px, svg_title_bbox_vertical_extents_px,
    },
};
use std::collections::HashMap;

pub(super) struct SequenceRootBoundsContext<'a> {
    pub(super) model: &'a SequenceDiagramModel,
    pub(super) diagram_title: Option<&'a str>,
    pub(super) nodes: &'a [LayoutNode],
    pub(super) edges: &'a [LayoutEdge],
    pub(super) frames: &'a [SequenceFrameLayout],
    pub(super) bounds_start_x: f64,
    pub(super) bounds_stop_x: f64,
    pub(super) actor_index: &'a HashMap<&'a str, usize>,
    pub(super) actor_centers_x: &'a [f64],
    pub(super) actor_popup_layouts: &'a HashMap<String, SequenceActorPopupLayout>,
    pub(super) box_layouts: &'a [super::SequenceBoxLayout],
    pub(super) actor_width_min: f64,
    pub(super) actor_height: f64,
    pub(super) bottom_box_top_y: f64,
    pub(super) diagram_margin_x: f64,
    pub(super) diagram_margin_y: f64,
    pub(super) bottom_margin_adj: f64,
    pub(super) box_margin: f64,
    pub(super) has_boxes: bool,
    pub(super) mirror_actors: bool,
    pub(super) native_title: bool,
    pub(super) measurer: &'a dyn TextMeasurer,
    pub(super) base_text_style: &'a TextStyle,
    pub(super) msg_text_style: &'a TextStyle,
    pub(super) math_config: &'a PresentationConfig,
    pub(super) math_sidecar: &'a super::SequenceMathSidecarBuilder<'a>,
    pub(super) message_metrics: SequenceMessageMetricView<'a>,
    pub(super) block_label_box_metrics: super::SequenceBlockLabelBoxMetrics,
    pub(super) checkpoints: SequenceLayoutCheckpoints<'a>,
}

#[derive(Debug, Clone, PartialEq)]
struct SequenceDiagramTitleGeometry {
    placement: SequenceTextLayout,
    lines: Vec<SequenceTextLayout>,
    bounds: Bounds,
}

pub(super) struct SequenceRootGeometry {
    pub(super) bounds: Bounds,
    pub(super) diagram_title: Option<SequenceTextLayout>,
    pub(super) diagram_title_lines: Vec<SequenceTextLayout>,
}

pub(super) fn prepare_sequence_root_geometry(
    ctx: SequenceRootBoundsContext<'_>,
) -> Result<SequenceRootGeometry> {
    let mut content = sequence_content_bounds(&ctx)?;

    include_actor_popup_bounds(&mut content, &ctx)?;

    // Mermaid (11.12.2) expands the viewBox vertically when a sequence title is present.
    // See `sequenceRenderer.ts`: `extraVertForTitle = title ? 40 : 0`.
    let extra_vert_for_title = if ctx.diagram_title.is_some() {
        40.0
    } else {
        0.0
    };

    // Mermaid's sequence renderer sets the viewBox y origin to
    // `-(diagramMarginY + extraVertForTitle)` regardless of diagram contents.
    let vb_min_y = -(ctx.diagram_margin_y + extra_vert_for_title);

    // Mermaid's sequence renderer uses a bounds box with `starty = 0` and computes `height` from
    // `stopy - starty`. Our headless layout models message spacing in content coordinates, but for
    // viewBox parity we must follow the upstream formula.
    let mut bounds_box_stopy = if ctx.mirror_actors {
        content.max_y + ctx.bottom_margin_adj
    } else {
        content.max_y
    }
    .max(0.0);

    // When boxes exist, Mermaid's bounds logic extends the vertical bounds by `boxMargin`
    // (diagramMarginY covers the remaining box padding), so include it here.
    if ctx.has_boxes {
        bounds_box_stopy += ctx.box_margin;
    }

    let mut bounds_box = ActorHorizontalBounds::from_content(ctx.bounds_start_x, ctx.bounds_stop_x);
    bounds_box.include(content.min_x, content.max_x);
    bounds_box.include_actor_boxes(&ctx)?;
    include_self_message_bounds(&mut bounds_box, &ctx)?;
    include_resolved_block_label_box_bounds(&mut bounds_box, &ctx)?;
    ctx.checkpoints.checkpoint()?;

    let diagram_title = prepare_diagram_title_geometry(&ctx, &bounds_box)?;
    let mut bounds = Bounds {
        min_x: bounds_box.start_x - ctx.diagram_margin_x,
        min_y: vb_min_y,
        max_x: bounds_box.stop_x + ctx.diagram_margin_x,
        max_y: bounds_box_stopy + ctx.diagram_margin_y,
    };
    if let Some(title) = diagram_title.as_ref() {
        bounds.min_x = bounds.min_x.min(title.bounds.min_x);
        let top_margin = if ctx.native_title {
            ctx.diagram_margin_y.max(0.0)
        } else {
            0.0
        };
        bounds.min_y = bounds.min_y.min(title.bounds.min_y - top_margin);
        bounds.max_x = bounds.max_x.max(title.bounds.max_x);
        bounds.max_y = bounds.max_y.max(title.bounds.max_y);
    }

    let (diagram_title, diagram_title_lines) = diagram_title
        .map(|title| (Some(title.placement), title.lines))
        .unwrap_or_default();
    Ok(SequenceRootGeometry {
        bounds,
        diagram_title,
        diagram_title_lines,
    })
}

fn prepare_diagram_title_geometry(
    ctx: &SequenceRootBoundsContext<'_>,
    bounds_box: &ActorHorizontalBounds,
) -> Result<Option<SequenceDiagramTitleGeometry>> {
    let Some(text) = ctx.diagram_title else {
        return Ok(None);
    };
    if ctx.native_title {
        return prepare_native_title(ctx, bounds_box, text).map(Some);
    }
    let x = (bounds_box.stop_x - bounds_box.start_x) / 2.0 - 2.0 * ctx.diagram_margin_x;
    let y = -25.0;
    ctx.checkpoints.checkpoint()?;
    let (left, right) = ctx
        .measurer
        .measure_svg_title_bbox_x(text, ctx.base_text_style);
    ctx.checkpoints.checkpoint()?;
    // TitleBBoxX is center-relative; the pinned title has the default start anchor.
    let center = x + ctx
        .measurer
        .measure_svg_text_computed_length_px(text, ctx.base_text_style)
        / 2.0;
    ctx.checkpoints.checkpoint()?;
    let (ascent, descent) = svg_text_vertical_extents_px(
        ctx.measurer,
        text,
        ctx.base_text_style,
        svg_title_bbox_vertical_extents_px(ctx.base_text_style),
    );

    Ok(Some(SequenceDiagramTitleGeometry {
        placement: SequenceTextLayout {
            text: text.to_owned(),
            x,
            y,
        },
        lines: Vec::new(),
        bounds: Bounds {
            min_x: center - left,
            min_y: y - ascent,
            max_x: center + right,
            max_y: y + descent,
        },
    }))
}

fn prepare_native_title(
    ctx: &SequenceRootBoundsContext<'_>,
    horizontal: &ActorHorizontalBounds,
    text: &str,
) -> Result<SequenceDiagramTitleGeometry> {
    let x = horizontal.start_x.midpoint(horizontal.stop_x);
    let width = (horizontal.stop_x - horizontal.start_x).max(ctx.actor_width_min);
    let (left, right) = ctx
        .measurer
        .measure_svg_title_bbox_x(text, ctx.base_text_style);
    ctx.checkpoints.checkpoint()?;
    let mut lines = if left + right > width {
        // The Mermaid wrapper can measure growing prefixes. Reserve its existing work bound
        // before the first wrapped pass, only when the title actually requires wrapping.
        let meter = ctx.checkpoints.work_meter;
        let work = text
            .len()
            .checked_mul(text.len())
            .ok_or_else(|| meter.arithmetic_overflow())?;
        meter.charge(work)?;
        super::wrap_sequence_label_like_mermaid_lines(
            text,
            ctx.measurer,
            ctx.base_text_style,
            width,
            ctx.checkpoints.text(),
        )?
    } else {
        vec![text.to_owned()]
    };
    if lines.is_empty() {
        lines.push(text.to_owned());
    }
    let mut top: f64 = 0.0;
    for (index, node) in ctx.nodes.iter().enumerate() {
        ctx.checkpoints.checkpoint_loop(index)?;
        top = top.min(node.y - node.height / 2.0);
    }
    let gap = ctx.diagram_margin_y.max(6.0);
    let mut bottom = top - gap;
    let compatibility = svg_title_bbox_vertical_extents_px(ctx.base_text_style);
    let mut bounds = Bounds {
        min_x: x,
        max_x: x,
        min_y: bottom,
        max_y: bottom,
    };
    let mut placements = Vec::with_capacity(lines.len());
    for line in lines.into_iter().rev() {
        ctx.checkpoints.checkpoint()?;
        let (left, right) = ctx
            .measurer
            .measure_svg_title_bbox_x(&line, ctx.base_text_style);
        ctx.checkpoints.checkpoint()?;
        let (ascent, descent) =
            svg_text_vertical_extents_px(ctx.measurer, &line, ctx.base_text_style, compatibility);
        let y = bottom - descent;
        bounds.min_x = bounds.min_x.min(x - left);
        bounds.max_x = bounds.max_x.max(x + right);
        bounds.min_y = bounds.min_y.min(y - ascent);
        placements.push(SequenceTextLayout { text: line, x, y });
        bottom = y - ascent - gap / 2.0;
    }
    placements.reverse();
    let y = placements.first().map_or(bottom, |line| line.y);
    Ok(SequenceDiagramTitleGeometry {
        placement: SequenceTextLayout {
            text: text.to_owned(),
            x,
            y,
        },
        bounds,
        lines: placements,
    })
}

fn include_resolved_block_label_box_bounds(
    bounds_box: &mut ActorHorizontalBounds,
    ctx: &SequenceRootBoundsContext<'_>,
) -> Result<()> {
    if !ctx.block_label_box_metrics.typography_expanded() {
        return Ok(());
    }

    for (index, frame) in ctx.frames.iter().enumerate() {
        ctx.checkpoints.checkpoint_loop(index)?;
        bounds_box.include(
            frame.x,
            frame.x + frame.width.max(ctx.block_label_box_metrics.drawn_width()),
        );
    }
    Ok(())
}

fn sequence_content_bounds(ctx: &SequenceRootBoundsContext<'_>) -> Result<ContentBounds> {
    let mut content = ContentBounds::new();

    for (node_index, n) in ctx.nodes.iter().enumerate() {
        ctx.checkpoints.checkpoint_loop(node_index)?;
        let left = n.x - n.width / 2.0;
        let right = n.x + n.width / 2.0;
        let bottom = n.y + n.height / 2.0;
        content.include_x(left, right);
        // When `mirrorActors=false`, Mermaid does not draw footer actor boxes. The internal
        // bottom actor placeholders still anchor lifelines in our layout, but upstream root
        // sizing ignores those invisible placeholders and uses message/popup geometry instead.
        if ctx.mirror_actors || !n.id.starts_with("actor-bottom-") {
            content.include_y(bottom);
        }
    }

    include_footer_row_height(&mut content, ctx)?;

    if !ctx.mirror_actors {
        for (edge_index, e) in ctx.edges.iter().enumerate() {
            ctx.checkpoints.checkpoint_loop(edge_index)?;
            if e.id.starts_with("lifeline-") {
                continue;
            }
            for (point_index, p) in e.points.iter().enumerate() {
                ctx.checkpoints.checkpoint_loop(point_index)?;
                content.include_y(p.y);
            }
            if let Some(label) = e.label.as_ref() {
                let margin =
                    config_f64(ctx.math_config, &["sequence", "wrapPadding"]).unwrap_or(10.0);
                let first_y = super::sequence_drawn_text_y(label.y, margin, 0.0);
                content.include_y(first_y + label.height / 2.0);
            }
        }
    }

    Ok(content.or_fallback(
        ctx.actor_width_min.max(1.0),
        (ctx.bottom_box_top_y + ctx.actor_height).max(1.0),
    ))
}

fn include_footer_row_height(
    content: &mut ContentBounds,
    ctx: &SequenceRootBoundsContext<'_>,
) -> Result<()> {
    if !ctx.mirror_actors {
        return Ok(());
    }

    // Mermaid's footer draw pass bumps the shared bounds cursor by the maximum rendered actor
    // height for the whole footer row, even when some actors were destroyed earlier and have their
    // own `stopy`. The root viewport follows that cursor, not just each individual footer node.
    let mut max_footer_height = 0.0_f64;
    for (node_index, node) in ctx.nodes.iter().enumerate() {
        ctx.checkpoints.checkpoint_loop(node_index)?;
        if node.id.starts_with("actor-bottom-") {
            max_footer_height = max_footer_height.max(node.height);
        }
    }
    if max_footer_height > 0.0 {
        content.include_y(ctx.bottom_box_top_y + max_footer_height);
    }
    Ok(())
}

fn include_actor_popup_bounds(
    content: &mut ContentBounds,
    ctx: &SequenceRootBoundsContext<'_>,
) -> Result<()> {
    let node_prefix = if ctx.mirror_actors {
        "actor-bottom-"
    } else {
        "actor-top-"
    };
    for (node_index, node) in ctx.nodes.iter().enumerate() {
        ctx.checkpoints.checkpoint_loop(node_index)?;
        let Some(actor_id) = node.id.strip_prefix(node_prefix) else {
            continue;
        };
        let Some(actor) = ctx.model.actors.get(actor_id) else {
            continue;
        };
        if actor.links.is_empty() {
            continue;
        }
        let Some(popup) = ctx.actor_popup_layouts.get(actor_id) else {
            return Err(Error::InvalidModel {
                message: format!("missing prepared Sequence popup for {actor_id}"),
            });
        };
        let left = node.x - node.width / 2.0;
        content.include_x(left, left + popup.width);
        // Upstream includes hidden popup panels in root bounds as well as visible menus.
        let popup_bottom = popup.origin_y + popup.height;
        // Undo the shared group adjustment for this already-complete panel. Mirrored roots
        // subtract boxMargin independently of diagramMarginY, matching the upstream formula.
        let popup_content_bottom = popup_bottom
            - if ctx.mirror_actors {
                ctx.box_margin
            } else {
                0.0
            }
            - if ctx.has_boxes { ctx.box_margin } else { 0.0 };
        content.include_y(popup_content_bottom.max(0.0));
    }
    Ok(())
}

fn include_self_message_bounds(
    bounds_box: &mut ActorHorizontalBounds,
    ctx: &SequenceRootBoundsContext<'_>,
) -> Result<()> {
    // Mermaid's self-message bounds insert expands horizontally by
    // `dx = max(textWidth/2, conf.width/2)`, where `conf.width` is the configured actor width
    // (150 by default). This can increase `box.stopx` by ~1px due to `from_x + 1` rounding
    // behavior in message geometry, affecting viewBox width.
    for (message_index, msg) in ctx.model.messages.iter().enumerate() {
        ctx.checkpoints.checkpoint_loop(message_index)?;
        let (Some(from), Some(to)) = (msg.from.as_deref(), msg.to.as_deref()) else {
            continue;
        };
        if from != to {
            continue;
        }
        // Notes can use `from==to` for `rightOf`/`leftOf`; ignore them here.
        if msg.semantic_kind() == SequenceMessageKind::Note {
            continue;
        }
        let Some(&i) = ctx.actor_index.get(from) else {
            continue;
        };
        let center_x = ctx.actor_centers_x[i] + 1.0;
        let text = msg.message_text();
        let premeasured_bound = ctx
            .message_metrics
            .get(SequenceMessageOwner::from_model_index(message_index), msg);
        let (text_w, _text_h) = if text.is_empty() {
            (1.0, 1.0)
        } else if let Some(metrics) = premeasured_bound {
            (metrics.width(), 0.0)
        } else {
            let prepared_math = ctx
                .math_sidecar
                .get(&super::SequenceMathOccurrence::Message(message_index), text);
            measure_sequence_label_for_layout_with_prepared(
                prepared_math.as_deref(),
                ctx.measurer,
                text,
                ctx.msg_text_style,
                ctx.math_config,
                None,
                SequenceMathHeightMode::Bound,
                ctx.checkpoints.text(),
            )?
        };
        let dx = (text_w.max(1.0) / 2.0).max(ctx.actor_width_min / 2.0);
        bounds_box.include(center_x - dx, center_x + dx);
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct ContentBounds {
    min_x: f64,
    max_x: f64,
    max_y: f64,
}

impl ContentBounds {
    fn new() -> Self {
        Self {
            min_x: f64::INFINITY,
            max_x: f64::NEG_INFINITY,
            max_y: f64::NEG_INFINITY,
        }
    }

    fn include_x(&mut self, left: f64, right: f64) {
        self.min_x = self.min_x.min(left);
        self.max_x = self.max_x.max(right);
    }

    fn include_y(&mut self, y: f64) {
        self.max_y = self.max_y.max(y);
    }

    fn or_fallback(mut self, fallback_width: f64, fallback_max_y: f64) -> Self {
        if !self.min_x.is_finite() {
            self.min_x = 0.0;
            self.max_x = fallback_width;
            self.max_y = fallback_max_y;
        }
        self
    }
}

struct ActorHorizontalBounds {
    start_x: f64,
    stop_x: f64,
}

impl ActorHorizontalBounds {
    fn from_content(min_x: f64, max_x: f64) -> Self {
        Self {
            start_x: min_x,
            stop_x: max_x,
        }
    }

    fn include_actor_boxes(&mut self, ctx: &SequenceRootBoundsContext<'_>) -> Result<()> {
        // addActorRenderingData records box coordinates before created-actor spacing.
        for (index, box_layout) in ctx.box_layouts.iter().enumerate() {
            ctx.checkpoints.checkpoint_loop(index)?;
            if let Some(x) = box_layout.x {
                self.include(x, x + box_layout.width);
            }
        }
        Ok(())
    }

    fn include(&mut self, left: f64, right: f64) {
        self.start_x = self.start_x.min(left);
        self.stop_x = self.stop_x.max(right);
    }
}
