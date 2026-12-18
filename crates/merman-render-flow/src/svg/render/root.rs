//! Paint the prepared Flow graph in traversal order.

use crate::graph::{FlowchartClusterPass, FlowchartGraph, FlowchartGraphTimings, StepBadges};

use super::super::edge_fill::FlowchartEdgeFillPlan;
use super::super::paint::FlowchartEdgeLabels;
#[cfg(feature = "rough-svg")]
use super::super::paint::prepare_rough_edge_paths;
use super::super::render_input::FlowchartRenderEdgeRef;
use super::super::*;
use super::cluster::render_flowchart_cluster_pass;
use super::edge_label::render_swimlane_edge_label_node;
#[cfg(feature = "canonical-edge-paint")]
use super::node::paint_bounds::NodePaintBounds;
use super::node::{render_flowchart_node_depth, render_node_with_paint};
use crate::markers::FlowchartMarkerEmissionPlan;
use merman_render_core::svg_output::timing::RenderTiming;
#[cfg(feature = "canonical-edge-paint")]
use merman_render_core::theme_svg::viewport::ViewportSolver;

pub(crate) struct FlowchartRootPaint<'a, 'data> {
    pub ctx: &'a FlowchartRenderCtx<'data>,
    pub timing: RenderTiming,
    pub details: &'a mut FlowchartRenderDetails,
    pub node_label_div_style: String,
    pub edge_cache: &'a mut FlowchartEdgePathCache,
    pub hierarchy_plan: &'a FlowchartHierarchyPlan<'data>,
    pub marker_plan: &'a FlowchartMarkerEmissionPlan<'a>,
    pub(in crate::svg) edge_fills: &'a FlowchartEdgeFillPlan,
    pub(in crate::svg) label_cutouts: &'a FxHashMap<
        crate::projection::FlowchartEdgeKey,
        super::super::edge_label_cutout::FlowchartCaptionClip,
    >,
    pub edge_labels: &'a mut FlowchartEdgeLabels,
    pub step_badges: &'a StepBadges<'a>,
    pub depth_filters: merman_render_core::theme_svg::elevation::DepthFilters,
    #[cfg(feature = "canonical-edge-paint")]
    pub(in crate::svg) node_paint: Option<NodePaintBounds<'data>>,
    #[cfg(feature = "canonical-edge-paint")]
    pub(in crate::svg) cluster_paint: ViewportSolver<'data>,
}

impl FlowchartRootPaint<'_, '_> {
    pub(in crate::svg) fn write_graph(
        &mut self,
        out: &mut impl SvgOutput,
        graph_timings: &mut FlowchartGraphTimings,
    ) -> Result<()> {
        let ctx = self.ctx;
        let hierarchy = self.hierarchy_plan;
        let timing = self.timing;
        FlowchartGraph {
            hierarchy,
            model: ctx.model,
            work_meter: ctx.work_meter,
            markers: self.marker_plan,
            step_badges: self.step_badges,
            struck_group_titles: ctx.layout.route_contract.struck_group_titles(),
            subgraphs_by_id: &ctx.subgraphs_by_id,
            subgraph_ids_with_children: &ctx.subgraph_ids_with_children,
            recursive_clusters: &ctx.recursive_clusters,
            swimlane_label_edges: &ctx.swimlane_edge_label_edges_by_node_id,
            swimlane: ctx.swimlane_direction.is_some(),
            has_depth: ctx.native.is_some_and(|style| style.has_depth()),
            edge_html_labels: ctx.edge_html_labels,
            dagre_merges_self_loop_segments:
                crate::projection::flowchart_dagre_merges_self_loop_segments(&ctx.model.keyword),
        }
        .write(out, self, timing, graph_timings)
    }

    pub(crate) fn write_cluster(
        &mut self,
        out: &mut impl SvgOutput,
        cluster: &LayoutCluster,
        (x, y): (f64, f64),
        pass: FlowchartClusterPass,
    ) -> Result<()> {
        let bounds = render_flowchart_cluster_pass(out, self.ctx, cluster, x, y, pass)?;
        #[cfg(feature = "canonical-edge-paint")]
        if let Some(bounds) = bounds {
            let id = cluster.id.as_str();
            let root = if self.ctx.recursive_clusters.contains(id) {
                Some(id)
            } else {
                self.hierarchy_plan.effective_parent(id)
            };
            let world_y = root
                .and_then(|root| self.hierarchy_plan.root_offsets(root))
                .map_or(0.0, |root| root.abs_top_transform);
            self.cluster_paint.include(
                Bounds {
                    min_x: bounds.x0 + x,
                    min_y: bounds.y0 + world_y,
                    max_x: bounds.x1 + x,
                    max_y: bounds.y1 + world_y,
                },
                0.0,
            )?;
        }
        #[cfg(not(feature = "canonical-edge-paint"))]
        let _ = bounds;
        Ok(())
    }

    pub(in crate::svg) fn into_paint_bounds(self) -> Option<Bounds> {
        #[cfg(feature = "canonical-edge-paint")]
        {
            Bounds::from_points(
                self.node_paint
                    .and_then(NodePaintBounds::finish)
                    .into_iter()
                    .chain(self.cluster_paint.into_bounds())
                    .flat_map(|bounds| bounds.corner_points()),
            )
        }
        #[cfg(not(feature = "canonical-edge-paint"))]
        {
            None
        }
    }

    pub(crate) fn prepare_edges(&mut self, edges: &[FlowchartRenderEdgeRef<'_>]) -> Result<()> {
        #[cfg(not(feature = "rough-svg"))]
        let _ = edges;
        #[cfg(feature = "rough-svg")]
        prepare_rough_edge_paths(self.ctx, edges, self.edge_cache)?;
        #[cfg(feature = "rough-svg")]
        if self.ctx.hand_drawn_seed.seed().may_use_math_random() {
            self.edge_labels
                .update(self.ctx, self.hierarchy_plan, self.edge_cache, edges)?;
        }
        Ok(())
    }

    pub(crate) fn write_edge(
        &self,
        out: &mut impl SvgOutput,
        edge: FlowchartRenderEdgeRef<'_>,
        (x, y): (f64, f64),
        scratch: &mut FlowchartEdgeDataPointsScratch,
    ) -> Result<()> {
        render_flowchart_edge_path(
            out,
            self.ctx,
            self.marker_plan,
            self.edge_fills,
            self.label_cutouts.get(&edge.key).copied(),
            edge,
            x,
            y,
            scratch,
            self.edge_cache,
        )
    }

    pub(crate) fn write_edge_label(
        &self,
        out: &mut impl SvgOutput,
        edge: FlowchartRenderEdgeRef<'_>,
        (x, y): (f64, f64),
    ) -> Result<()> {
        render_flowchart_edge_label(
            out,
            self.ctx,
            edge,
            x,
            y,
            self.hierarchy_plan,
            self.edge_labels,
        )
    }

    #[cfg(feature = "layout-grid")]
    pub(crate) fn paints_grid_edge_label_nodes(&self) -> bool {
        self.ctx.layout.route_contract.grid_paint().is_some()
    }

    #[cfg(feature = "layout-grid")]
    pub(crate) fn write_grid_edge_label_nodes(
        &self,
        out: &mut impl SvgOutput,
        edges: &[FlowchartRenderEdgeRef<'_>],
    ) -> Result<()> {
        super::grid_label::write_grid_edge_label_nodes(out, self.ctx, edges, self.hierarchy_plan)
    }

    pub(crate) fn write_swimlane_edge_label(
        &self,
        out: &mut impl SvgOutput,
        id: &str,
        edge: FlowchartRenderEdgeRef<'_>,
        origin: (f64, f64),
    ) -> Result<()> {
        render_swimlane_edge_label_node(
            out,
            self.ctx,
            id,
            edge,
            origin,
            self.hierarchy_plan,
            self.edge_labels,
        )
    }

    pub(crate) fn write_node(
        &mut self,
        out: &mut impl SvgOutput,
        id: &str,
        (x, y): (f64, f64),
        depth: bool,
    ) -> Result<()> {
        #[cfg(feature = "canonical-edge-paint")]
        let root_translation = self.node_paint.as_ref().map(|_| {
            let absolute_y = self
                .hierarchy_plan
                .effective_parent(id)
                .and_then(|parent| self.hierarchy_plan.root_offsets(parent))
                .map_or(0.0, |offset| offset.abs_top_transform);
            // The nested group's emitted y transform can differ from its layout origin.
            kurbo::Vec2::new(x, absolute_y)
        });
        if depth {
            #[cfg(feature = "canonical-edge-paint")]
            let collect_paint = root_translation.is_some();
            #[cfg(not(feature = "canonical-edge-paint"))]
            let collect_paint = false;
            let bounds = render_flowchart_node_depth(
                out,
                self.ctx,
                id,
                x,
                y,
                &mut self.depth_filters,
                collect_paint,
            )?;
            #[cfg(feature = "canonical-edge-paint")]
            if let (Some(paint), Some(translate), Some(bounds)) =
                (&mut self.node_paint, root_translation, bounds)
            {
                paint.include(bounds + translate);
            }
            #[cfg(not(feature = "canonical-edge-paint"))]
            let _ = bounds;
        } else {
            render_node_with_paint(
                out,
                self.ctx,
                id,
                (x, y),
                self.timing,
                self.details,
                &mut self.node_label_div_style,
                #[cfg(feature = "canonical-edge-paint")]
                self.node_paint.as_mut().zip(root_translation),
            )?;
        }
        Ok(())
    }
}
