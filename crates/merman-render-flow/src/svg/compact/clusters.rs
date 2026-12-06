use std::sync::Arc;

use kurbo::{Point, Rect, Size, Vec2};
use merman_model::OperationPhase;
use merman_render_core::{
    LayoutCluster, Result,
    math::{NativeMathFallbackPolicy, contains_delimited_math},
    paint_scene::{
        SceneBox, SceneColor, SceneItem, ScenePaint, SceneRect, SceneStroke, SceneTextAnchor,
        SceneTextBaseline, SceneTextRun, SceneTextRuns, SceneTextStyle,
    },
    resources::OperationWorkMeter,
    svg_output::cutout::title_footprint,
    text::{
        literal_label::FlowchartSvgWidthMode,
        svg_label::{SVG_SOURCE_WORD_LINE_HEIGHT_EM, measured_svg_title_length},
        trim_html_collapsible_ascii_whitespace,
    },
};

use crate::{
    cluster_shell::{FlowchartClusterShape, cluster_container_radius, cluster_title_origin},
    svg::{
        agentflow::container_color_slot, cluster_geometry::painted_cluster_frame,
        render::cluster::cluster_svg,
    },
    svg_label::FlowchartSvgLabelRenderPlan,
};

use super::{
    FlowchartRenderCtx, admit_token, invalid, reserve, resolved_color, resolved_fill, scene_box,
    text::{MathLabel, RetainedRows},
    unsupported,
};

struct Title<'a> {
    rows: Option<RetainedRows>,
    math: Option<MathLabel<'a>>,
    origin: Point,
    size: f64,
    ink: SceneColor,
    text_length: Option<f64>,
    reserved_bounds: SceneBox,
}

pub(super) struct Clusters<'a> {
    shells: Vec<SceneItem<'static>>,
    titles: Vec<Title<'a>>,
    title_items: usize,
    font: SceneTextStyle<'a>,
    policy: NativeMathFallbackPolicy,
    title_cutouts: Vec<Rect>,
    rows: usize,
    geometry: Option<Rect>,
    strokes: Option<Rect>,
    title_ink: Option<SceneColor>,
}

fn include(bounds: &mut Option<Rect>, measured: Rect) {
    *bounds = Some(bounds.map_or(measured, |bounds| bounds.union(measured)));
}

impl<'a> Clusters<'a> {
    pub(super) fn new(
        count: usize,
        font: SceneTextStyle<'a>,
        policy: NativeMathFallbackPolicy,
    ) -> Result<Self> {
        let mut clusters = Self {
            shells: Vec::new(),
            titles: Vec::new(),
            title_items: 0,
            font,
            policy,
            title_cutouts: Vec::new(),
            rows: 0,
            geometry: None,
            strokes: None,
            title_ink: None,
        };
        reserve(&mut clusters.shells, count)?;
        Ok(clusters)
    }

    pub(super) fn push(
        &mut self,
        ctx: &FlowchartRenderCtx<'a>,
        cluster: &LayoutCluster,
        world_y: f64,
        work: &Arc<OperationWorkMeter>,
        elements: &mut usize,
        has_interaction: bool,
    ) -> Result<()> {
        work.checkpoint(OperationPhase::Emit)?;
        let id = cluster.id.as_str();
        let Some((&index, subgraph)) = ctx
            .subgraph_indices_by_id
            .get(id)
            .zip(ctx.subgraphs_by_id.get(id))
        else {
            return Err(invalid("missing Flowchart compact cluster owner"));
        };
        if ctx.model.is_subgraph_collapsed(id) || ctx.model.collapsed_replacement(id).is_some() {
            return Err(unsupported(work, "flowchart-collapsed-cluster"));
        }
        let terminal = ctx.prepared_nodes.cluster(id)?;
        let (classes, styles) = ctx.model.effective_subgraph_css(index, subgraph);
        if classes
            .iter()
            .any(|class| !has_interaction || class != "clickable")
            || !styles.is_empty()
            || !terminal.rect_style.is_empty()
            || !terminal.compiled.label_style.is_empty()
        {
            return Err(unsupported(work, "flowchart-cluster-style"));
        }

        let translation = Vec2::new(ctx.tx, ctx.ty + world_y);
        let frame = painted_cluster_frame(ctx, cluster).in_root(translation, Point::ORIGIN);
        let bounds = frame.bounds();
        if !bounds.is_finite() || frame.size.width <= 0.0 || frame.size.height <= 0.0 {
            return Err(unsupported(work, "flowchart-cluster-frame"));
        }
        let agentflow = ctx.diagram_type == "agentflow";
        let color_slot = container_color_slot(ctx, id);
        let raw_stroke = match color_slot {
            Some(slot) => ctx
                .palette
                .border_color(slot)
                .ok_or_else(|| unsupported(work, "flowchart-cluster-palette"))?,
            // The classic Agentflow shell's presentation stroke is overridden by `.cluster rect`.
            None if agentflow && ctx.native.is_none() => &ctx.compatibility.cluster_border,
            None => &terminal.stroke,
        };
        let raw_fill = if agentflow {
            FlowchartClusterShape::agentflow_fill(&terminal.fill, &ctx.palette, color_slot)
        } else if ctx
            .palette
            .inlines_flowchart_cluster_fill(ctx.layout.route_contract.is_canonical_axis())
        {
            &terminal.fill
        } else {
            color_slot
                .and_then(|slot| ctx.palette.background_color(slot))
                .unwrap_or(&terminal.fill)
        };
        let fill = resolved_fill(raw_fill, work)?;
        let stroke = resolved_color(raw_stroke, work)?;
        let width = ctx
            .native
            .map_or(if agentflow { 0.75 } else { 1.0 }, |native| {
                native.form.stroke_width
            });
        let radius = cluster_container_radius(
            ctx.native.map(|native| native.form.container_radius),
            agentflow,
            frame.size,
        );
        include(&mut self.geometry, bounds);
        if stroke.alpha > 0.0 {
            include(&mut self.strokes, bounds.inflate(width / 2.0, width / 2.0));
        }
        self.shells.push(SceneItem::Rect(SceneRect {
            bounds: scene_box(bounds),
            radius,
            paint: ScenePaint {
                fill,
                stroke: Some(SceneStroke::new(stroke, width)),
            },
        }));

        let raw = ctx.model.subgraph_title_for_render(index, subgraph);
        admit_token(raw, work)?;
        let kind = subgraph.label_type.as_deref().unwrap_or("text");
        let math = contains_delimited_math(raw);
        if !matches!(kind, "text" | "string") && !math {
            return Err(unsupported(work, "flowchart-cluster-title-text"));
        }
        let title_style = terminal.title_text_style.as_ref();
        let owner = ctx
            .svg_label_sidecar
            .and_then(|sidecar| sidecar.subgraph_title_owner(id));
        let plan = (!math).then(|| {
            FlowchartSvgLabelRenderPlan::new(
                ctx.svg_label_sidecar,
                owner,
                raw,
                ctx.measurer,
                title_style,
                None,
                true,
                FlowchartSvgWidthMode::Bbox,
            )
        });
        if plan.as_ref().is_some_and(|plan| {
            trim_html_collapsible_ascii_whitespace(plan.plain_text()).is_empty()
        }) {
            return Ok(());
        }
        let wrapped = plan
            .as_ref()
            .map(FlowchartSvgLabelRenderPlan::wrapped_lines);
        work.checkpoint(OperationPhase::Emit)?;
        let title = Size::new(cluster.title_label.width, cluster.title_label.height);
        let size = title_style.font_size;
        if wrapped.as_ref().is_some_and(|rows| rows.is_empty())
            || ![title.width, title.height, size]
                .into_iter()
                .all(f64::is_finite)
            || title.width < 0.0
            || title.height < 0.0
            || size <= 0.0
        {
            return Err(unsupported(work, "flowchart-cluster-title-metrics"));
        }
        let canonical = ctx.layout.route_contract.group_parents().is_some();
        let origin = cluster_title_origin(
            cluster,
            title,
            frame.origin.y,
            canonical,
            translation,
            Point::ORIGIN,
        );
        if !origin.is_finite() {
            return Err(unsupported(work, "flowchart-cluster-title-metrics"));
        }
        if super::edge_label_cutout::protects_group_titles(ctx)
            && let Some(window) = title_footprint(&cluster.title_label)
        {
            reserve(&mut self.title_cutouts, 1)?;
            self.title_cutouts.push(window + translation);
        }
        let reserved_bounds = scene_box(Rect::from_origin_size(origin, title));
        let adapted = if agentflow {
            let svg = cluster_svg(ctx, id, classes, frame)?;
            if svg.struck {
                return Err(unsupported(work, "agentflow-cluster-title-halo"));
            }
            svg.title_paint(terminal, ctx.canvas, work)?.1
        } else {
            None
        };
        let ink = match (adapted, self.title_ink) {
            (Some(ink), _) => resolved_color(ink, work)?,
            (None, Some(ink)) => ink,
            (None, None) => {
                let ink = resolved_color(&ctx.compatibility.title_color, work)?;
                self.title_ink = Some(ink);
                ink
            }
        };
        if math {
            let math = MathLabel::prepare(
                ctx,
                owner,
                raw,
                reserved_bounds,
                SceneTextAnchor::Start,
                SceneTextStyle {
                    size,
                    weight: Some(400),
                    fill: ink,
                    ..self.font
                },
                (self.policy, work),
            )?;
            self.title_items += math.len();
            *elements = elements
                .checked_add(math.len())
                .ok_or_else(|| work.arithmetic_overflow())?;
            work.preflight_svg_element_count(*elements, OperationPhase::Emit)?;
            include(&mut self.geometry, Rect::from_origin_size(origin, title));
            reserve(&mut self.titles, 1)?;
            self.titles.push(Title {
                rows: None,
                math: Some(math),
                origin,
                size,
                ink,
                text_length: None,
                reserved_bounds,
            });
            return Ok(());
        }
        let wrapped = wrapped.ok_or_else(|| invalid("missing Flowchart compact title rows"))?;
        let text_length = canonical
            .then(|| measured_svg_title_length(&wrapped, title.width))
            .flatten();
        let extra = wrapped
            .len()
            .checked_add(1)
            .ok_or_else(|| work.arithmetic_overflow())?;
        *elements = elements
            .checked_add(extra)
            .ok_or_else(|| work.arithmetic_overflow())?;
        work.preflight_svg_element_count(*elements, OperationPhase::Emit)?;
        work.charge_emit_work(extra)?;
        let rows = RetainedRows::from_source_words(&wrapped, work)?;
        self.rows = self
            .rows
            .checked_add(rows.len())
            .ok_or_else(|| work.arithmetic_overflow())?;
        let row_height = ((rows.len() - 1) as f64 * SVG_SOURCE_WORD_LINE_HEIGHT_EM + 1.0) * size;
        include(
            &mut self.geometry,
            Rect::from_origin_size(origin, (title.width, title.height.max(row_height))),
        );
        reserve(&mut self.titles, 1)?;
        self.titles.push(Title {
            rows: Some(rows),
            math: None,
            origin,
            size,
            ink,
            text_length,
            reserved_bounds,
        });
        self.title_items += 1;
        Ok(())
    }

    pub(super) fn shells(&self) -> &[SceneItem<'static>] {
        &self.shells
    }

    pub(super) fn title_count(&self) -> usize {
        self.title_items
    }

    pub(super) fn title_cutouts(&self) -> &[Rect] {
        &self.title_cutouts
    }

    pub(super) fn geometry(&self) -> Option<Rect> {
        self.geometry
    }

    pub(super) fn strokes(&self) -> Option<Rect> {
        self.strokes
    }

    pub(super) fn runs(&self, work: &OperationWorkMeter) -> Result<Vec<SceneTextRun<'_>>> {
        if self.titles.is_empty() {
            return Ok(Vec::new());
        }
        work.charge_emit_work(self.rows)?;
        let mut runs = Vec::new();
        reserve(&mut runs, self.rows)?;
        for title in &self.titles {
            for (index, text) in title.rows.iter().flat_map(RetainedRows::iter).enumerate() {
                if runs.len().is_multiple_of(64) {
                    work.checkpoint(OperationPhase::Emit)?;
                }
                runs.push(SceneTextRun {
                    text,
                    position: [
                        title.origin.x,
                        title.origin.y + index as f64 * SVG_SOURCE_WORD_LINE_HEIGHT_EM * title.size,
                    ],
                    dy: title.size,
                });
            }
        }
        Ok(runs)
    }

    pub(super) fn title_items<'scene>(
        &'scene self,
        runs: &'scene [SceneTextRun<'scene>],
        font: SceneTextStyle<'scene>,
        work: &OperationWorkMeter,
    ) -> Result<Vec<SceneItem<'scene>>> {
        work.charge_emit_work(self.title_items)?;
        let mut items = Vec::new();
        reserve(&mut items, self.title_items)?;
        let mut start = 0;
        for (index, title) in self.titles.iter().enumerate() {
            if index.is_multiple_of(64) {
                work.checkpoint(OperationPhase::Emit)?;
            }
            if let Some(math) = &title.math {
                items.extend(math.items());
                continue;
            }
            let end = start + title.rows.as_ref().map_or(0, RetainedRows::len);
            items.push(SceneItem::TextRuns(SceneTextRuns {
                runs: &runs[start..end],
                anchor: SceneTextAnchor::Start,
                baseline: SceneTextBaseline::Alphabetic,
                style: SceneTextStyle {
                    size: title.size,
                    fill: title.ink,
                    weight: Some(400),
                    ..font
                },
                text_length: title.text_length,
                reserved_bounds: Some(title.reserved_bounds),
            }));
            start = end;
        }
        Ok(items)
    }
}
