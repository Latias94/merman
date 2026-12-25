//! Project Flowchart and Agentflow occurrences into Shoal geometry and rank constraints.

mod groups;

use super::config::FlowchartConfigView;
use super::measured::{FlowchartMeasurement, MeasuredNode as LeafSize};
use super::{
    FlowchartEdgeOwners, FlowchartPreparedTheme, FlowchartRenderModelRef, FlowchartSvgLabelOwner,
    FlowchartSvgLabelSidecarBuilder,
};
use crate::graph_layout::axis_clearance::AxisClearance;
use crate::graph_layout::contour::{ShapePortProfile, shoal_contour};
use crate::graph_layout::ir::{
    Axis, Direction, Endpoint, MeasuredEdge, MeasuredGraph, MeasuredNode, Side, Size, SolvedGraph,
};
use crate::graph_layout::placement::layered as placement;
use crate::graph_layout::{
    AxisRoutes, FlowchartSvgEdgeGeometry, FlowchartSvgEdges, RouteContract, RouteTopology,
};
use crate::layout_frame::GraphPlacement;
use crate::layout_work::OperationLayoutWorkControl;
use crate::model::{Bounds, FlowchartLayout, LayoutEdge, LayoutLabel, LayoutNode, LayoutPoint};
use crate::{Error, LayoutAdaptation, LayoutExecution, Result};
use merman_layout_shoal::{PORT_INK_GAP, RankConstraint};
use merman_model::families::flowchart::{
    FlowEdgeStroke, FlowEdgeVisibility, FlowchartRenderContext,
    render_graph::RenderGraph as FlowchartModel, render_graph::RenderNode as FlowNode,
};
use merman_model::presentation::PresentationConfig;
use merman_render_core::graph_layout::ResolvedMetric;
use merman_render_core::graph_layout::shoal::project_endpoint;
use merman_render_flow::edge_labels::HTML_EDGE_LABEL_INSET_PX;
use merman_render_flow::node_geometry::contour as flow_contour;
use merman_render_flow::projection::{FlowchartEdgeKey, ProjectedFlowchartEdge};
use rustc_hash::FxHashMap;
use serde::ser::{Serialize, SerializeSeq, Serializer};
use std::collections::HashMap;

struct BundleFace<'a> {
    source: &'a FlowNode,
    radii: Option<(f64, f64)>,
    stadium: bool,
}

#[derive(Clone, Copy)]
struct NativePortWidths {
    markers: [f64; 2],
    shaft: f64,
}

impl NativePortWidths {
    fn bundle(self) -> [f64; 2] {
        self.markers.map(|width| width.max(self.shaft))
    }
}

struct BundleDemand {
    can_grow_faces: bool,
    count: usize,
    sum: [f64; 2],
    narrowest: [[f64; 2]; 2],
    widest: [f64; 2],
    shaft_sum: f64,
    shaft_pair_widths: [f64; 2],
    widest_shaft: f64,
}

impl Default for BundleDemand {
    fn default() -> Self {
        Self {
            can_grow_faces: false,
            count: 0,
            sum: [0.0; 2],
            narrowest: [[f64::INFINITY; 2]; 2],
            widest: [0.0; 2],
            shaft_sum: 0.0,
            shaft_pair_widths: [0.0; 2],
            widest_shaft: 0.0,
        }
    }
}

impl BundleDemand {
    fn add(&mut self, markers: [f64; 2], native: Option<NativePortWidths>, minimum: f64) {
        let widths = native.map_or(markers, |widths| {
            self.widest_shaft = self.widest_shaft.max(widths.shaft);
            if self.count < 2 {
                self.shaft_sum += widths.shaft;
                for (sum, marker) in self.shaft_pair_widths.iter_mut().zip(markers) {
                    *sum += marker.max(widths.shaft);
                }
            }
            widths.bundle()
        });
        for (i, width) in widths.into_iter().enumerate() {
            if native.is_some() {
                // Shoal's marker_pair_clearance adds 4px to the adjacent half-widths.
                let width = minimum.max(width + PORT_INK_GAP);
                self.sum[i] += width;
                let [first, second] = &mut self.narrowest[i];
                if width < *first {
                    *second = *first;
                    *first = width;
                } else {
                    *second = second.min(width);
                }
            } else {
                self.widest[i] = self.widest[i].max(width.max(minimum));
            }
        }
        self.count += 1;
    }

    fn reserves_shafts(&self, port_pitch: f64) -> bool {
        match self.count {
            0 | 1 => false,
            2 => self.shaft_sum / 2.0 + PORT_INK_GAP > port_pitch,
            _ => !self.can_grow_faces && self.widest_shaft + PORT_INK_GAP > port_pitch,
        }
    }

    fn reserves_bundle_faces(&self) -> bool {
        self.can_grow_faces && self.count >= 3
    }

    fn span(&self, native: bool) -> [f64; 2] {
        if native {
            // Peer ranks can reorder ports after measurement. Bounding each gap by the
            // mean of its two padded widths counts interior ports twice and extremes once.
            // Use the two narrowest possible extremes to cover every order.
            std::array::from_fn(|i| {
                self.sum[i] - self.narrowest[i][0].midpoint(self.narrowest[i][1])
            })
        } else {
            self.widest.map(|width| (self.count - 1) as f64 * width)
        }
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "The adapter receives prepared measurement inputs and the family output purpose."
)]
pub(crate) fn layout(
    model: &FlowchartModel,
    render_context: &FlowchartRenderContext,
    class_defs: &super::FlowchartClassDefinitions<'_>,
    config: &PresentationConfig,
    execution: &LayoutExecution<'_>,
    labels: Option<&FlowchartSvgLabelSidecarBuilder>,
    edge_styles: &crate::svg::FlowchartEdgeStylePlan,
    prepared_theme: &FlowchartPreparedTheme,
    prepare_for_svg: bool,
) -> Result<FlowchartLayout> {
    layout_with_title(
        model,
        render_context,
        class_defs,
        config,
        execution,
        labels,
        edge_styles,
        prepared_theme,
        None,
        prepare_for_svg,
    )
}

#[allow(
    clippy::too_many_arguments,
    reason = "The adapter receives prepared measurement inputs and the family output purpose."
)]
pub(crate) fn layout_with_title(
    model: &FlowchartModel,
    render_context: &FlowchartRenderContext,
    class_defs: &super::FlowchartClassDefinitions<'_>,
    config: &PresentationConfig,
    execution: &LayoutExecution<'_>,
    labels: Option<&FlowchartSvgLabelSidecarBuilder>,
    edge_styles: &crate::svg::FlowchartEdgeStylePlan,
    prepared_theme: &FlowchartPreparedTheme,
    diagram_title: Option<&str>,
    prepare_for_svg: bool,
) -> Result<FlowchartLayout> {
    OperationLayoutWorkControl::scope(execution.work_meter(), |work| {
        work.charge_adapter(0)?;
        let config_view = FlowchartConfigView::new(config);
        let fit_width = execution.adaptation == LayoutAdaptation::FitWidth;
        let agentflow = model.keyword == "agentflow-beta";
        let defaults = merman_layout_shoal::Spacing::default();
        let native = prepared_theme.native.as_ref();
        let spacing_scale = native.map_or(1.0, |theme| {
            merman_render_flow::layout_config::density_scales(theme.form.density).1
        });
        let authored =
            config_view.shoal_authored_spacing(agentflow, native.is_none() && !fit_width);
        let resolved_spacing = std::array::from_fn(|index| {
            let fallback = [defaults.node, defaults.rank][index];
            ResolvedMetric::new(
                authored[index].unwrap_or(fallback),
                authored[index].is_some(),
            )
            .scaled(spacing_scale)
        });
        let view = FlowchartRenderModelRef::new(model, render_context).with_shoal_svg_text(
            config_view.node_html_labels(),
            config_view.effective_html_labels(),
        );
        let measurement = FlowchartMeasurement::new(
            view,
            class_defs,
            config,
            execution.text_measurer(),
            execution.math_renderer(),
            labels,
            edge_styles,
        )
        .with_shoal_svg_node_wrapping();
        if prepared_theme.native.is_some() {
            edge_styles.bind_shoal_path_sources(&prepared_theme.compatibility, work)?;
        }
        let (mut graph, mut bindings) = measure(
            view,
            &measurement,
            config,
            edge_styles,
            prepared_theme,
            fit_width,
            work,
        )?;
        let canvas_padding = execution
            .family
            .session()
            .native_theme()
            .map_or(0.0, |theme| theme.resolved().canvas().padding_px);
        let diagram_padding = config_view.render_diagram_padding();
        let viewport_x_outset = if fit_width {
            let insets = if native.is_some() {
                merman_render_flow::document::shoal_viewport_x_insets(
                    prepared_theme,
                    &config_view,
                    agentflow,
                    bindings.edge_stroke_outset,
                )
            } else {
                [diagram_padding; 2]
            };
            work.charge_adapter(bindings.node_stroke_outsets.len())?;
            let mut has_outset = false;
            for stroke in &mut bindings.node_stroke_outsets {
                for (side, inset) in stroke.iter_mut().zip(insets) {
                    *side = (*side - inset).max(0.0);
                    has_outset |= *side > 0.0;
                }
            }
            if !has_outset {
                bindings.node_stroke_outsets.clear();
            }
            canvas_padding + insets[0].midpoint(insets[1])
        } else {
            0.0
        };
        let node_ids = || bindings.nodes.iter().map(|node| node.id.as_str());
        let group_ids = || {
            bindings
                .groups
                .iter()
                .map(|&i| view.semantic.subgraphs[i].id.as_str())
        };
        let constraints = || placement::Constraints {
            flow_relative_nodes: &bindings.flow_relative_nodes,
            rank_constraints: &bindings.rank_constraints,
            edge_shaft_widths: &bindings.edge_shaft_widths,
            allow_turn: true,
            viewport_x_outset,
            fit_width_node_outsets: &bindings.node_stroke_outsets,
            resolved_spacing: Some(resolved_spacing),
            ..Default::default()
        };
        let is_agentflow = view.keyword == "agentflow-beta";
        let editor_solve =
            execution.capture_shoal_frame || execution.previous_shoal_frame.is_some();
        let ((solved, arena), mut placement) = if is_agentflow || editor_solve {
            let solve = |graph: &MeasuredGraph, work: &mut OperationLayoutWorkControl| {
                placement::solve(
                    graph,
                    node_ids(),
                    group_ids(),
                    Some(execution),
                    constraints(),
                    work,
                )
            };
            let (mut solved, mut placement) = solve(&graph, work)?;
            if is_agentflow
                && let Some(candidate) =
                    groups::protect_agentflow_titles(&mut graph, &solved, solve, work)?
            {
                (solved, placement) = candidate;
            }
            ((solved, None), placement)
        } else {
            let (solved, placement) = placement::solve_arena(
                &graph,
                node_ids(),
                group_ids(),
                execution,
                constraints(),
                work,
            )?;
            let (graph, arena, ranges) = solved.into_parts();
            ((graph, Some((arena, ranges))), placement)
        };
        if let (Some(observation), Some(title)) = (
            placement.adaptation,
            diagram_title
                .map(str::trim)
                .filter(|title| !title.is_empty()),
        ) {
            let title_style = merman_render_flow::document::diagram_title_style(
                native,
                &config_view.font_family(),
            );
            let width = merman_render_flow::document::shoal_title_viewport_width(
                title,
                &title_style,
                observation.requested_width(),
                diagram_padding + canvas_padding,
                execution.text_measurer(),
                work,
            )?;
            placement.adaptation = Some(crate::LayoutAdaptationObservation::fit_width(
                observation.requested_width(),
                observation.actual_width().max(width),
            ));
        }
        bindings.project(
            view,
            &measurement,
            graph.nodes,
            ((solved, arena), placement),
            prepare_for_svg,
            work,
        )
    })
}

/// Nodes and edge keys follow measured occurrence order. The keys carry the original semantic
/// indices through collapse and rank-constraint admission, including edges with shared public IDs.
struct FlowchartBindings {
    nodes: Vec<LayoutNode>,
    profiles: Vec<ShapePortProfile>,
    groups: Vec<usize>,
    edge_keys: Vec<FlowchartEdgeKey>,
    rank_constraints: Vec<RankConstraint>,
    flow_relative_nodes: Vec<(usize, Axis)>,
    edge_shaft_widths: Vec<f64>,
    edge_stroke_outset: f64,
    node_stroke_outsets: Vec<[f64; 2]>,
}

type SolvedRoutes = (merman_layout_shoal::RouteArena, Vec<std::ops::Range<usize>>);

// Keep the solver allocation behind the renderer's arena interface. The SVG family crate can
// consume RoutePoint through render-core without depending on the solver crate directly.
#[derive(Debug)]
struct ShoalRouteArena(merman_layout_shoal::RouteArena);

impl merman_render_flow::graph::FlowchartRouteArena for ShoalRouteArena {
    fn get(
        &self,
        range: std::ops::Range<usize>,
    ) -> Option<&[merman_render_core::route_types::RoutePoint]> {
        self.0.get(range)
    }
}

fn direction(value: &str) -> Result<Direction> {
    match value.trim().to_ascii_uppercase().as_str() {
        "LR" => Ok(Direction::Right),
        "RL" => Ok(Direction::Left),
        "BT" => Ok(Direction::Up),
        "TB" | "TD" => Ok(Direction::Down),
        other => Err(Error::InvalidModel {
            message: format!("Unsupported Shoal Flowchart direction `{other}`"),
        }),
    }
}

fn direction_name(dir: Direction) -> &'static str {
    match dir {
        Direction::Down => "TB",
        Direction::Up => "BT",
        Direction::Left => "RL",
        Direction::Right => "LR",
    }
}

fn index(value: usize, work: &OperationLayoutWorkControl) -> Result<u32> {
    u32::try_from(value).map_err(|_| work.record_arithmetic_overflow().into())
}

fn layout_node(id: &str, size: LeafSize) -> LayoutNode {
    LayoutNode {
        id: id.to_owned(),
        x: 0.0,
        y: 0.0,
        width: size.width,
        height: size.height,
        is_cluster: false,
        label_width: Some(size.label.width),
        label_height: Some(size.label.height),
    }
}

fn measure(
    view: FlowchartRenderModelRef<'_>,
    measurement: &FlowchartMeasurement<'_>,
    config: &PresentationConfig,
    edge_styles: &crate::svg::FlowchartEdgeStylePlan,
    prepared_theme: &FlowchartPreparedTheme,
    fit_width: bool,
    work: &mut OperationLayoutWorkControl,
) -> Result<(MeasuredGraph, FlowchartBindings)> {
    let direction = direction(view.direction.as_deref().unwrap_or("TB"))?;
    work.charge_adapter(view.nodes.len())?;
    work.charge_adapter(view.edges.len())?;
    let config_view = FlowchartConfigView::new(config);
    let native = prepared_theme.native.as_ref();
    let curve = native
        .and_then(|theme| super::native_theme::default_curve(theme.form.edge_style, &view, config))
        .unwrap_or_else(|| config_view.effective_edge_interpolation(&view, false));
    let look_is_neo = crate::config::mermaid_config_diagram_look(config).is_neo();
    let marker_style = native.map_or(merman_theme_contract::v2::MarkerStyle::Classic, |theme| {
        theme.form.marker_style
    });
    let theme_radius = crate::config::config_f64(config, &["themeVariables", "radius"])
        .map(|r| (r.max(0.), r.max(0.)));
    let process_radius = (look_is_neo && config.explicit_config_owns_path("themeVariables.radius"))
        .then_some(theme_radius)
        .flatten();
    let mut graph = MeasuredGraph {
        direction,
        routing: crate::graph_layout::route_paint::RouteStyle::from_interpolate(curve, 0.0)
            .routing_style(),
        node_spacing: measurement.settings.nodesep,
        rank_spacing: measurement.settings.ranksep,
        component_spacing: measurement.settings.nodesep,
        inherit_crossed_group_direction: true,
        nodes: work.try_vec_with_capacity(view.nodes.len())?,
        groups: Vec::new(),
        edges: work.try_vec_with_capacity(view.edges.len())?,
    };
    // Indexed vertex slots survive unchanged in flat graphs. Compound layout can
    // skip anchors and hidden leaves, so record only that ordinal translation.
    // Groups and redirected endpoints still have a separate name domain.
    let indexed = view.indexed_endpoints();
    let capacity = work.checked_add(view.nodes.len(), view.subgraphs.len())?;
    let mut endpoints = work.try_hash_map(if indexed.is_some() {
        view.subgraphs.len()
    } else {
        capacity
    })?;
    let mut visible = if indexed.is_some() && !view.subgraphs.is_empty() {
        work.try_filled(view.nodes.len(), None)?
    } else {
        Vec::new()
    };
    let groups = groups::measure(
        view,
        measurement,
        config,
        prepared_theme,
        &mut graph,
        &mut endpoints,
        work,
    )?;
    let mut bindings = FlowchartBindings {
        nodes: work.try_vec_with_capacity(view.nodes.len())?,
        profiles: work.try_vec_with_capacity(view.nodes.len())?,
        groups: groups.declarations,
        edge_keys: work.try_vec_with_capacity(view.edges.len())?,
        rank_constraints: Vec::new(),
        flow_relative_nodes: Vec::new(),
        edge_shaft_widths: Vec::new(),
        edge_stroke_outset: 0.0,
        node_stroke_outsets: Vec::new(),
    };
    let mut parallel_faces = work.try_vec_with_capacity(view.nodes.len())?;
    for (ordinal, node) in view.nodes.iter().enumerate() {
        if matches!(endpoints.get(node.id.as_str()), Some(Endpoint::Group(_)))
            || view.collapsed_replacement(&node.id).is_some()
            || view.is_subgraph_collapsed(&node.id)
        {
            continue;
        }
        work.charge_adapter(node.id.len())?;
        let seq = index(ordinal, work)?;
        let endpoint = Endpoint::Node(index(graph.nodes.len(), work)?);
        if let Some(slot) = visible.get_mut(ordinal) {
            *slot = Some(endpoint);
        }
        if indexed.is_none() && endpoints.insert(node.id.as_str(), endpoint).is_some() {
            return Err(Error::InvalidModel {
                message: format!("Duplicate Shoal Flowchart node `{}`", node.id),
            });
        }
        let shape = merman_render_flow::node_geometry::validated_flowchart_node_shape(node)?;
        let parent = groups.parents.get(node.id.as_str()).copied();
        let dir = parent.map_or(direction, |group| groups.directions[group as usize]);
        let measured = measurement.shoal_node(
            node,
            FlowchartSvgLabelOwner::Node(ordinal),
            direction_name(dir),
            shape,
            (prepared_theme, fit_width),
            |units| work.charge_adapter(units),
        )?;
        let geometry = measured.node.geometry;
        let layout_node = layout_node(&node.id, measured.node);
        let rectangle_radii = match shape {
            super::FlowchartShape::Process => measured.rectangle_radii.or(process_radius),
            super::FlowchartShape::RoundedRectangle => measured.rectangle_radii.or(theme_radius),
            _ => None,
        };
        let profile = if shape == super::FlowchartShape::Diamond {
            flow_contour::decision(layout_node.width, layout_node.height)
        } else {
            flow_contour::from_resolved_paint_metrics(
                node,
                shape,
                &layout_node,
                measurement.settings.node_padding,
                look_is_neo,
                geometry,
                rectangle_radii,
            )?
        };
        if let Some(pen) = &measured.authored_stroke {
            if bindings.node_stroke_outsets.is_empty() {
                let count = work.checked_add(view.nodes.len(), groups.collapsed.len())?;
                work.charge_adapter(count)?;
                bindings.node_stroke_outsets = work.try_filled(count, [0.0; 2])?;
            }
            bindings.node_stroke_outsets[graph.nodes.len()] =
                flow_contour::horizontal_stroke_outsets(
                    profile.outline(),
                    pen,
                    layout_node.width,
                    &mut |units| work.charge_adapter(units),
                )?;
        }
        if shape == super::FlowchartShape::ForkJoin {
            let axis = match dir {
                Direction::Down | Direction::Up => Axis::Vertical,
                Direction::Left | Direction::Right => Axis::Horizontal,
            };
            bindings.flow_relative_nodes.push((graph.nodes.len(), axis));
        }
        parallel_faces.push(
            (geometry.is_none()
                && matches!(
                    shape,
                    super::FlowchartShape::Process
                        | super::FlowchartShape::RoundedRectangle
                        | super::FlowchartShape::Stadium
                ))
            .then_some(BundleFace {
                source: node,
                radii: rectangle_radii,
                stadium: shape == super::FlowchartShape::Stadium,
            }),
        );
        bindings.push_leaf(&mut graph, layout_node, profile, shape, seq, parent);
    }

    for ordinal in groups.collapsed {
        let group = &view.subgraphs[ordinal];
        let parent = groups.parents.get(group.id.as_str()).copied();
        let metrics =
            measurement.subgraph_title(group, ordinal, |units| work.charge_adapter(units))?;
        let (width, height) = super::flowchart_node_render_dimensions(
            Some("collapsedGroup"),
            metrics,
            measurement.settings.cluster_padding,
            look_is_neo,
        );
        let node = layout_node(
            &group.id,
            LeafSize {
                width,
                height,
                label: super::measured::MeasuredLabel {
                    width: metrics.width,
                    height: metrics.height,
                },
                geometry: None,
            },
        );
        let radius = if view.keyword == "agentflow-beta" {
            10.0
        } else {
            8.0
        };
        let profile = ShapePortProfile::rounded_rectangle(width, height, radius, radius);
        let seq = index(work.checked_add(view.nodes.len(), ordinal)?, work)?;
        endpoints.insert(&group.id, Endpoint::Node(index(graph.nodes.len(), work)?));
        parallel_faces.push(None);
        bindings.push_leaf(
            &mut graph,
            node,
            profile,
            super::FlowchartShape::CollapsedGroup,
            seq,
            parent,
        );
    }

    let html_label_inset = if measurement.settings.edge_html_labels && native.is_none() {
        HTML_EDGE_LABEL_INSET_PX
    } else {
        0.0
    };
    let mut native_port_widths = native
        .filter(|_| view.edges.len() >= 2)
        .map(|_| work.try_vec_with_capacity(view.edges.len()))
        .transpose()?;
    let port_pitch = merman_layout_shoal::Spacing::default().port_pitch;
    let mut has_wide_shaft = false;
    for (key, projected) in view.projected_edges() {
        let endpoint = |side: usize, id: &str| {
            let direct = indexed.and_then(|pairs| {
                let slot = pairs[key.semantic_index()][side];
                if visible.is_empty() {
                    ((slot as usize) < view.nodes.len()).then_some(Endpoint::Node(slot))
                } else {
                    visible.get(slot as usize).copied().flatten()
                }
            });
            direct
                .or_else(|| endpoints.get(id).copied())
                .ok_or_else(|| Error::InvalidModel {
                    message: format!(
                        "Missing endpoint `{id}` for Shoal Flowchart edge `{}`",
                        projected.semantic.id
                    ),
                })
        };
        work.charge_adapter(1)?;
        let edge = projected.semantic;
        let source = endpoint(0, projected.from)?;
        let target = endpoint(1, projected.to)?;
        let min_rank_span = index(edge.length.max(1), work)?;
        if edge.visibility == FlowEdgeVisibility::Invisible {
            bindings.rank_constraints.push(RankConstraint::new(
                project_endpoint(source),
                project_endpoint(target),
                min_rank_span,
            ));
            continue;
        }
        let label = measurement.edge_label(edge, key)?;
        let markers =
            edge_styles.themed_marker_metrics_for(key, edge, look_is_neo, marker_style)?;
        if native_port_widths.is_some() || (fit_width && native.is_some()) {
            let shaft_outset = edge_styles.stroke_outset_for(key)?.unwrap_or_default();
            bindings.edge_stroke_outset = bindings.edge_stroke_outset.max(shaft_outset);
            if let Some(widths) = &mut native_port_widths {
                let shaft = 2.0 * shaft_outset;
                has_wide_shaft |= shaft + PORT_INK_GAP > port_pitch;
                widths.push(NativePortWidths {
                    markers: [markers.0.width, markers.1.width],
                    shaft,
                });
            }
        }
        let (start_marker, end_marker) =
            edge_styles.reserve_marker_stroke(key, edge, look_is_neo, markers)?;
        graph.edges.push(MeasuredEdge {
            source,
            target,
            min_rank_span,
            weight: if edge.stroke_kind == FlowEdgeStroke::Dotted {
                0.5
            } else {
                1.0
            },
            label: label.map(|label| Size {
                width: label.width + 2.0 * html_label_inset,
                height: label.height,
            }),
            start_label: None,
            end_label: None,
            start_marker,
            end_marker,
        });
        bindings.edge_keys.push(key);
    }
    bindings.node_stroke_outsets.truncate(graph.nodes.len());
    bindings.reserve_node_faces(
        &mut graph,
        &parallel_faces,
        native_port_widths.as_deref(),
        has_wide_shaft,
        fit_width,
        work,
    )?;

    Ok((graph, bindings))
}

impl FlowchartBindings {
    fn reserve_node_faces(
        &mut self,
        graph: &mut MeasuredGraph,
        faces: &[Option<BundleFace<'_>>],
        native_port_widths: Option<&[NativePortWidths]>,
        has_wide_shaft: bool,
        fit_width: bool,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<()> {
        const MAX_FACE_GROWTH: f64 = 64.0;
        const MAX_STADIUM_HEIGHT: f64 = 80.0;
        const MAX_STADIUM_HEIGHT_SCALE: f64 = 1.5;
        const MIN_STADIUM_ASPECT: f64 = 1.5;
        if graph.edges.len() < 2 || (graph.edges.len() == 2 && !has_wide_shaft) {
            return Ok(());
        }
        let spacing = merman_layout_shoal::Spacing::default();
        work.charge_adapter(graph.edges.len())?;
        let node_count = graph.nodes.len();
        // A parallel bundle needs at least three edges between the same nodes.
        // Prove its absence using dense incident counts before building pair demands.
        if !has_wide_shaft && !faces.iter().flatten().any(|face| face.stadium) {
            let mut degrees = work.try_filled(node_count, 0_u8)?;
            let mut may_bundle = false;
            for (ordinal, edge) in graph.edges.iter().enumerate() {
                if ordinal.is_multiple_of(128) {
                    work.charge_adapter(0)?;
                }
                if let (Endpoint::Node(a), Endpoint::Node(b)) = (edge.source, edge.target)
                    && a != b
                    && graph.nodes[a as usize].parent == graph.nodes[b as usize].parent
                {
                    for id in [a, b] {
                        let degree = &mut degrees[id as usize];
                        *degree = degree.saturating_add(1);
                    }
                    may_bundle |= degrees[a as usize] >= 3 && degrees[b as usize] >= 3;
                }
            }
            if !may_bundle {
                return Ok(());
            }
        }
        let mut pairs: FxHashMap<[usize; 2], BundleDemand> =
            work.try_hash_map(graph.edges.len())?;
        let mut has_bundle = false;
        let mut stadium_ports = Vec::new();
        let endpoint_index = |endpoint| match endpoint {
            Endpoint::Node(id) => id as usize,
            Endpoint::Group(id) => node_count + id as usize,
        };
        for (ordinal, edge) in graph.edges.iter().enumerate() {
            if edge.source != edge.target {
                for (role, (endpoint, marker)) in [
                    (edge.source, edge.start_marker),
                    (edge.target, edge.end_marker),
                ]
                .into_iter()
                .enumerate()
                {
                    let Endpoint::Node(id) = endpoint else {
                        continue;
                    };
                    let index = id as usize;
                    if faces[index].as_ref().is_some_and(|face| face.stadium) {
                        if stadium_ports.is_empty() {
                            work.charge_adapter(faces.len())?;
                            stadium_ports = work.try_filled(faces.len(), [(0usize, 0.0_f64); 2])?;
                        }
                        let (degree, width) = &mut stadium_ports[index][role];
                        *degree += 1;
                        *width = width.max(marker.width);
                        has_bundle |= *degree >= 3;
                    }
                }
            }
            let mut ids = [edge.source, edge.target].map(endpoint_index);
            let can_grow_faces = match ids {
                [a, b] if a < node_count && b < node_count => {
                    graph.nodes[a].parent == graph.nodes[b].parent
                        && [a, b].into_iter().any(|i| faces[i].is_some())
                }
                _ => false,
            };
            if edge.source == edge.target || (!can_grow_faces && !has_wide_shaft) {
                continue;
            }
            let mut markers = [edge.start_marker.width, edge.end_marker.width];
            let mut widths = native_port_widths.map(|widths| widths[ordinal]);
            if ids[0] > ids[1] {
                ids.swap(0, 1);
                markers.swap(0, 1);
                if let Some(widths) = &mut widths {
                    widths.markers.swap(0, 1);
                }
            }
            let demand = pairs.entry(ids).or_insert_with(|| BundleDemand {
                can_grow_faces,
                ..BundleDemand::default()
            });
            demand.add(markers, widths, spacing.min_port_pitch);
            has_bundle |=
                demand.reserves_bundle_faces() || demand.reserves_shafts(spacing.port_pitch);
        }
        if !has_bundle {
            return Ok(());
        }
        work.charge_adapter(pairs.len())?;
        let group_axes = groups::bundle_faces(graph, fit_width, work)?;
        let horizontal = matches!(graph.direction, Direction::Left | Direction::Right);
        let root_axes = [!horizontal || fit_width, horizontal];
        work.charge_adapter(faces.len())?;
        let mut demand = work.try_filled(faces.len(), 0.0_f64)?;
        if let Some(port_widths) = native_port_widths {
            // Route each bundle with the same lateral footprints used to size its faces.
            // Preserve the longer Neo shaft clearance and the existing fan-out corridors.
            work.charge_adapter(graph.edges.len())?;
            for (ordinal, (edge, &widths)) in graph.edges.iter_mut().zip(port_widths).enumerate() {
                let [a, b] = [edge.source, edge.target].map(endpoint_index);
                if let Some(demand) = pairs.get(&[a.min(b), a.max(b)]) {
                    if demand.reserves_shafts(spacing.port_pitch) {
                        if self.edge_shaft_widths.is_empty() {
                            work.charge_adapter(port_widths.len())?;
                            self.edge_shaft_widths = work.try_filled(port_widths.len(), 0.0)?;
                        }
                        self.edge_shaft_widths[ordinal] = widths.shaft;
                    } else if demand.reserves_bundle_faces() {
                        let [start, end] = widths.bundle();
                        edge.start_marker.width = start;
                        edge.end_marker.width = end;
                    }
                }
            }
        }
        for (ids, bundle) in pairs {
            if !bundle.can_grow_faces {
                continue;
            }
            let spans = if bundle.reserves_shafts(spacing.port_pitch) {
                bundle.shaft_pair_widths.map(|sum| sum / 2.0 + PORT_INK_GAP)
            } else if bundle.count >= 3 {
                bundle.span(native_port_widths.is_some())
            } else {
                continue;
            };
            for (i, span) in ids.into_iter().zip(spans) {
                demand[i] = demand[i].max(span);
            }
        }
        for (target, ports) in demand.iter_mut().zip(stadium_ports) {
            *target = ports.into_iter().fold(*target, |size, (degree, width)| {
                if degree >= 3 {
                    size.max((degree - 1) as f64 * width.max(spacing.min_port_pitch))
                } else {
                    size
                }
            });
        }
        for (i, (face, required)) in faces.iter().zip(demand).enumerate() {
            let Some(BundleFace {
                source,
                radii,
                stadium,
            }) = face.as_ref().filter(|_| required > 0.0)
            else {
                continue;
            };
            let measured = &mut graph.nodes[i];
            let axes = measured
                .parent
                .map_or(root_axes, |group| group_axes[group as usize]);
            let measure_profile = |node: &LayoutNode| {
                flow_contour::from_paint_metrics(source, node, 0.0, false, None, *radii)
            };
            let original = &self.profiles[i];
            let node = &mut self.nodes[i];
            let (width, height) = if *stadium {
                let height = if axes[1] {
                    let demanded =
                        required / merman_render_core::graph_layout::contour::ROUNDED_PORT_FRACTION;
                    node.height.max(
                        demanded
                            .min(node.height * MAX_STADIUM_HEIGHT_SCALE)
                            .min(MAX_STADIUM_HEIGHT),
                    )
                } else {
                    node.height
                };
                // Taller end caps consume part of the long faces. Keep their natural
                // straight span available to the solver when both routing axes are tried.
                let flat_span =
                    original
                        .port_span(Side::Top)
                        .max(if axes[0] { required } else { 0.0 });
                let demanded_width = (height + flat_span)
                    .max(height * MIN_STADIUM_ASPECT)
                    .min(node.width + MAX_FACE_GROWTH);
                let width = node.width.max(demanded_width);
                (width - node.width, height - node.height)
            } else {
                let largest = LayoutNode {
                    id: String::new(),
                    x: 0.0,
                    y: 0.0,
                    width: node.width + MAX_FACE_GROWTH,
                    height: node.height + MAX_FACE_GROWTH,
                    is_cluster: false,
                    label_width: None,
                    label_height: None,
                };
                let capacity = measure_profile(&largest)?;
                let growth = |axis: usize, side: Side| {
                    let span = capacity.port_span(side);
                    if axes[axis]
                        && required > original.port_span(side)
                        && span > original.port_span(side)
                    {
                        // Usable straight span grows one-for-one once the authored radius fits.
                        MAX_FACE_GROWTH - (span - required).max(0.0)
                    } else {
                        0.0
                    }
                };
                (growth(0, Side::Top), growth(1, Side::Left))
            };
            if width == 0.0 && height == 0.0 {
                continue;
            }
            node.width += width;
            node.height += height;
            let profile = measure_profile(node)?;
            let size = Size {
                width: node.width,
                height: node.height,
            };
            let sides = if horizontal {
                [Side::Left, Side::Top]
            } else {
                [Side::Top, Side::Left]
            };
            measured.size = size;
            if !*stadium {
                measured.contour = shoal_contour(&profile, size);
            }
            measured.port_span = Some(profile.port_span(sides[0]));
            measured.perpendicular_port_span = Some(profile.port_span(sides[1]));
            self.profiles[i] = profile;
        }
        Ok(())
    }

    fn push_leaf(
        &mut self,
        graph: &mut MeasuredGraph,
        node: LayoutNode,
        profile: ShapePortProfile,
        shape: super::FlowchartShape,
        seq: u32,
        parent: Option<u32>,
    ) {
        let (face, perpendicular) = match graph.direction {
            Direction::Down | Direction::Up => (Side::Top, Side::Left),
            Direction::Left | Direction::Right => (Side::Left, Side::Top),
        };
        let size = Size {
            width: node.width,
            height: node.height,
        };
        graph.nodes.push(MeasuredNode {
            size,
            contour: if shape == super::FlowchartShape::Stadium {
                merman_layout_shoal::ShapeContourHint::Stadium
            } else {
                shoal_contour(&profile, size)
            },
            seq,
            parent,
            port_span: Some(profile.port_span(face)),
            perpendicular_port_span: Some(profile.port_span(perpendicular)),
            anchor_y: profile.anchor_y(),
        });
        self.nodes.push(node);
        self.profiles.push(profile);
    }

    fn project(
        mut self,
        model: FlowchartRenderModelRef<'_>,
        measurement: &FlowchartMeasurement<'_>,
        measured_nodes: Vec<MeasuredNode>,
        ((solved, arena), placement): ((SolvedGraph, Option<SolvedRoutes>), GraphPlacement),
        prepare_for_svg: bool,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<FlowchartLayout> {
        let edge_count = solved.edges.len();
        if self.edge_keys.len() != edge_count {
            return Err(Error::InvalidModel {
                message: format!(
                    "Shoal returned {edge_count} routes for {} Flowchart edge occurrences",
                    self.edge_keys.len(),
                ),
            });
        }
        work.charge_adapter(self.flow_relative_nodes.len())?;
        for &(index, _) in &self.flow_relative_nodes {
            let rect = solved.nodes[index];
            self.profiles[index] = flow_contour::fork_join(rect.width, rect.height);
        }
        work.charge_adapter(self.nodes.len())?;
        let mut node_parents = work.try_vec_with_capacity(self.nodes.len())?;
        for ((node, rect), measured) in self.nodes.iter_mut().zip(solved.nodes).zip(measured_nodes)
        {
            let center = rect.center();
            node.x = center.x;
            node.y = center.y;
            node.width = rect.width;
            node.height = rect.height;
            node_parents.push(measured.parent);
        }
        work.charge_adapter(self.groups.len())?;
        let mut group_parents = work.try_vec_with_capacity(self.groups.len())?;
        group_parents.extend(solved.groups.iter().map(|group| group.parent));
        let (clusters, struck_group_titles) =
            groups::project(&self.groups, solved.groups, model, &measurement.settings);
        work.charge_adapter(model.edges.len())?;
        let mut routes = work.try_filled(model.edges.len(), None)?;
        work.charge_adapter(edge_count)?;
        let mut svg_edges = prepare_for_svg
            .then(|| work.try_vec_with_capacity(edge_count))
            .transpose()?;
        let mut svg_points = Vec::new();
        let mut edges = work.try_vec_with_capacity(if prepare_for_svg { 0 } else { edge_count })?;
        for (slot, (&key, route)) in self.edge_keys.iter().zip(solved.edges).enumerate() {
            let arena_range = arena.as_ref().map(|(_, ranges)| ranges[slot].clone());
            let solved_points = match (&arena, &arena_range) {
                (Some((arena, _)), Some(range)) => {
                    arena.get(range.clone()).expect("solver route range")
                }
                _ => route.points.as_slice(),
            };
            work.charge_adapter(solved_points.len())?;
            let knots = if let Some(svg_edges) = &mut svg_edges {
                let range = if let Some(range) = arena_range {
                    range
                } else {
                    let start = svg_points.len();
                    work.try_reserve_vec(&mut svg_points, solved_points.len())?;
                    svg_points.extend_from_slice(solved_points);
                    start..svg_points.len()
                };
                svg_edges.push(FlowchartSvgEdgeGeometry {
                    range,
                    label: route.label,
                });
                Vec::new()
            } else {
                let mut points = work.try_vec_with_capacity(solved_points.len())?;
                let mut knots = work.try_vec_with_capacity(solved_points.len())?;
                for point in solved_points {
                    points.push(LayoutPoint {
                        x: point.x,
                        y: point.y,
                    });
                    knots.push((point.axis, point.kind));
                }
                edges.push(layout_edge(
                    project_owned_edge(model, key)?,
                    points,
                    route.label,
                ));
                knots
            };
            routes[key.semantic_index()] = Some(RouteTopology {
                endpoints: (route.source, route.target),
                ports: route.ports,
                knots,
                corridor_clearance: route.corridor_clearance,
            });
        }
        let bounds = (!self.nodes.is_empty() || !clusters.is_empty()).then_some(Bounds {
            min_x: 0.0,
            min_y: 0.0,
            max_x: solved.bounds.width,
            max_y: solved.bounds.height,
        });
        let mut border_stitches = solved.border_stitches;
        work.charge_adapter(border_stitches.len())?;
        for stitch in &mut border_stitches {
            stitch.edge = self.edge_keys[stitch.edge].semantic_index();
        }
        let mut dom_node_order_by_root = HashMap::new();
        if !model.subgraphs.is_empty() {
            work.charge_adapter(work.checked_add(self.nodes.len(), 1)?)?;
            let mut order = work.try_vec_with_capacity(self.nodes.len())?;
            for node in &self.nodes {
                work.charge_adapter(node.id.len())?;
                order.push(work.try_string(&node.id)?);
            }
            dom_node_order_by_root = work.try_hash_map(1)?;
            dom_node_order_by_root.insert(String::new(), order);
        }
        Ok(FlowchartLayout {
            nodes: self.nodes,
            shape_geometries: Vec::new(),
            edges,
            clusters,
            edge_owners: FlowchartEdgeOwners::new(self.edge_keys)
                .with_solved_node_parents(node_parents),
            bounds,
            dom_node_order_by_root,
            uses_elk_adapter_dom: false,
            placement,
            route_contract: RouteContract::CanonicalAxis(
                AxisRoutes {
                    nodes: self.profiles,
                    group_parents,
                    struck_group_titles,
                    border_stitches,
                    clearance: AxisClearance::default(),
                    routes,
                    svg_edges: svg_edges.map(|edges| FlowchartSvgEdges {
                        arena: match arena {
                            Some((arena, _)) => Box::new(ShoalRouteArena(arena)),
                            None => Box::new(svg_points),
                        },
                        edges,
                    }),
                }
                .into(),
            ),
        })
    }
}

fn layout_edge(
    edge: ProjectedFlowchartEdge<'_>,
    points: Vec<LayoutPoint>,
    label: Option<LayoutLabel>,
) -> LayoutEdge {
    LayoutEdge {
        id: edge.semantic.id.to_string(),
        from: edge.from.to_owned(),
        to: edge.to.to_owned(),
        from_cluster: None,
        to_cluster: None,
        points,
        label,
        start_label_left: None,
        start_label_right: None,
        end_label_left: None,
        end_label_right: None,
        start_marker: None,
        end_marker: None,
        stroke_dasharray: None,
    }
}

fn project_owned_edge(
    model: FlowchartRenderModelRef<'_>,
    key: FlowchartEdgeKey,
) -> Result<ProjectedFlowchartEdge<'_>> {
    super::project_flowchart_edge(
        &model.semantic.edges[key.semantic_index()],
        model.render_context,
    )
    .ok_or_else(|| Error::InvalidModel {
        message: format!("Flowchart layout contains hidden edge occurrence {key:?}"),
    })
}

pub(crate) struct BorrowedLayoutEdges<'a> {
    model: FlowchartRenderModelRef<'a>,
    owners: &'a FlowchartEdgeOwners,
    geometry: &'a FlowchartSvgEdges,
}

impl<'a> BorrowedLayoutEdges<'a> {
    pub(crate) fn new(
        model: FlowchartRenderModelRef<'a>,
        owners: &'a FlowchartEdgeOwners,
        geometry: &'a FlowchartSvgEdges,
    ) -> Result<Self> {
        owners.validate_projected(geometry.edges.len(), &model.edges)?;
        for key in owners.iter() {
            project_owned_edge(model, key)?;
        }
        Ok(Self {
            model,
            owners,
            geometry,
        })
    }
}

#[derive(serde::Serialize)]
struct BorrowedLayoutEdge<'a> {
    id: &'a str,
    from: &'a str,
    to: &'a str,
    from_cluster: Option<&'a str>,
    to_cluster: Option<&'a str>,
    points: BorrowedRoutePoints<'a>,
    label: Option<&'a LayoutLabel>,
    start_label_left: Option<&'a LayoutLabel>,
    start_label_right: Option<&'a LayoutLabel>,
    end_label_left: Option<&'a LayoutLabel>,
    end_label_right: Option<&'a LayoutLabel>,
    start_marker: Option<&'a str>,
    end_marker: Option<&'a str>,
    stroke_dasharray: Option<&'a str>,
}

struct BorrowedRoutePoints<'a>(&'a [merman_render_core::route_types::RoutePoint]);

impl Serialize for BorrowedRoutePoints<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.collect_seq(self.0.iter().map(|point| LayoutPoint {
            x: point.x,
            y: point.y,
        }))
    }
}

impl Serialize for BorrowedLayoutEdges<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let mut sequence = serializer.serialize_seq(Some(self.geometry.edges.len()))?;
        for (slot, key) in self.owners.iter().enumerate() {
            let (points, label) = self.geometry.edge(slot);
            let edge = project_owned_edge(self.model, key).map_err(serde::ser::Error::custom)?;
            sequence.serialize_element(&BorrowedLayoutEdge {
                id: &edge.semantic.id,
                from: edge.from,
                to: edge.to,
                from_cluster: None,
                to_cluster: None,
                points: BorrowedRoutePoints(points),
                label,
                start_label_left: None,
                start_label_right: None,
                end_label_left: None,
                end_label_right: None,
                start_marker: None,
                end_marker: None,
                stroke_dasharray: None,
            })?;
        }
        sequence.end()
    }
}

#[cfg(all(test, feature = "diagram-flowchart"))]
mod tests {
    use super::*;
    use crate::{LayoutOptions, environment::RenderEnvironment, family};
    use merman_core::{MermaidEngine, ParseOptions};

    use std::fmt::Write as _;

    #[test]
    fn stadium_contour_is_present_without_face_growth() {
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(
                "flowchart LR\nA([Pill]) --> B[Box]\n",
                ParseOptions::strict(),
            )
            .unwrap()
            .unwrap()
            .into_presentation();
        let Some(model) = parsed.render_graph() else {
            panic!("expected Flowchart model");
        };
        let config = &parsed.metadata().effective_config;
        let context = FlowchartRenderContext::from_render_graph(model);
        let view = FlowchartRenderModelRef::new(model, &context);
        let class_defs = super::super::FlowchartClassDefinitions::new(&model.class_defs);
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let meter = session.work_meter();
        let theme = crate::flowchart::FlowchartPreparedTheme::resolve(
            config,
            None,
            session.canvas_background(),
        );
        let edge_styles =
            crate::test_support::prepare_flowchart_edge_style_plan(model, config, false, meter)
                .unwrap()
                .with_resolved_stroke_widths(model, &theme.compatibility, meter)
                .unwrap();
        let measurer = session.text_measurer(crate::environment::TextMeasurementPhase::Layout);
        let measurement = FlowchartMeasurement::new(
            view,
            &class_defs,
            config,
            &measurer,
            None,
            None,
            &edge_styles,
        );
        let mut work = OperationLayoutWorkControl::new(meter.clone());
        let (graph, bindings) = measure(
            view,
            &measurement,
            config,
            &edge_styles,
            &theme,
            false,
            &mut work,
        )
        .unwrap();
        assert_eq!(graph.edges.len(), 1);
        let contours: Vec<_> = bindings
            .nodes
            .iter()
            .zip(&graph.nodes)
            .map(|(node, measured)| (node.id.as_str(), measured.contour))
            .collect();
        assert_eq!(
            contours,
            [
                ("A", merman_layout_shoal::ShapeContourHint::Stadium),
                ("B", merman_layout_shoal::ShapeContourHint::Rectangle),
            ]
        );
    }

    #[test]
    fn stadiums_keep_their_flat_faces_with_dense_labeled_fans() {
        for direction in ["LR", "RL"] {
            let mut source = format!(
                "---\nconfig:\n  layout: shoal\n  htmlLabels: false\n---\n\
                 flowchart {direction}\nHub([Central Dispatcher])\nSink([Aggregator Sink])\n"
            );
            for worker in 1..=16 {
                writeln!(
                    source,
                    "Hub -->|shard {worker:02}| W{worker:02}[Worker {worker:02}]"
                )
                .unwrap();
                writeln!(source, "W{worker:02} -->|ack {worker:02}| Sink").unwrap();
            }
            let parsed = MermaidEngine::new()
                .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
                .unwrap()
                .unwrap();
            for adaptation in [LayoutAdaptation::None, LayoutAdaptation::FitWidth] {
                let options = LayoutOptions::default()
                    .with_adaptation(adaptation)
                    .with_container_size(420.0, 600.0);
                let session = RenderEnvironment::deterministic().begin_session().unwrap();
                let artifact = family::prepare(parsed.presentation(), &options, session).unwrap();
                let layout = artifact.layout_json().unwrap();
                let layout: FlowchartLayout =
                    serde_json::from_value(layout["layout"]["FlowchartV2"].clone()).unwrap();
                assert_eq!(layout.edges.len(), 32);
                for (id, outgoing, min_pitch) in [("Hub", true, 8.0), ("Sink", false, 14.0)] {
                    let node = layout.nodes.iter().find(|node| node.id == id).unwrap();
                    assert!(
                        node.height <= 80.0 && node.width >= node.height * 1.5,
                        "{direction} {adaptation:?} {id}: {} × {}",
                        node.width,
                        node.height,
                    );
                    let contacts: Vec<_> = layout
                        .edges
                        .iter()
                        .filter_map(|edge| {
                            if outgoing && edge.from == id {
                                edge.points.first()
                            } else if !outgoing && edge.to == id {
                                edge.points.last()
                            } else {
                                None
                            }
                        })
                        .collect();
                    assert_eq!(contacts.len(), 16);
                    for (i, a) in contacts.iter().enumerate() {
                        for b in &contacts[i + 1..] {
                            assert!(
                                (a.x - b.x).hypot(a.y - b.y) >= min_pitch - 1e-6,
                                "{direction} {adaptation:?} {id}: {a:?} and {b:?} are too close",
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    #[cfg(all(feature = "parity-svg", feature = "rough-svg"))]
    fn hand_drawn_paper_cut_keeps_the_layered_node_shadows() {
        use crate::theme::{BuiltinPreset, NativeTheme, ThemeCompiler};

        let source = "---\nconfig:\n  layout: shoal\n  look: handDrawn\n  htmlLabels: false\n---\n\
                      flowchart TD\nsubgraph Edge[Paper-Cut Elevation]\n\
                      A([Client]) --> B{Gate}\nend\n";
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
            .unwrap()
            .unwrap();
        let theme = ThemeCompiler::new()
            .compile_preset(BuiltinPreset::PaperCut, None)
            .unwrap();
        let session = RenderEnvironment::deterministic()
            .begin_session_with_native_theme(NativeTheme::new(theme))
            .unwrap();
        let artifact =
            family::prepare(parsed.presentation(), &LayoutOptions::default(), session).unwrap();
        let rendered = artifact
            .render_svg(&Default::default(), &Default::default())
            .unwrap();
        let svg = roxmltree::Document::parse(rendered.svg()).unwrap();
        let layers: Vec<_> = svg
            .descendants()
            .filter(|node| node.attribute("data-merman-theme-depth") == Some("node"))
            .filter_map(|node| node.children().find(|child| child.has_tag_name("path")))
            .collect();
        assert_eq!(layers.len(), 6);
        assert_eq!(
            layers
                .iter()
                .filter(|layer| layer.attribute("filter").is_none())
                .count(),
            4,
        );
    }

    #[test]
    #[cfg(feature = "parity-svg")]
    fn rendered_point_markers_follow_authored_css_color_and_width() {
        let looks: &[&str] = &[
            #[cfg(feature = "rough-svg")]
            "handDrawn",
            "neo",
        ];
        for &look in looks {
            let source = format!(
                "---\nconfig:\n  layout: shoal\n  look: {look}\n---\n\
                 flowchart LR\n\
                 A <--> B --> C --> D <--> E --> F --> G\n\
                 linkStyle 0 stroke:orange,stroke-width:3px\n\
                 linkStyle 1 stroke:#f90,stroke-width:3px\n\
                 linkStyle 2 stroke:rgb(255 165 0),stroke-width:3px\n\
                 linkStyle 3,4 stroke:#f59e0b80,stroke-width:8px\n\
                 linkStyle 5 stroke-width:8px\n"
            );
            let parsed = MermaidEngine::new()
                .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
                .unwrap()
                .unwrap();
            let session = RenderEnvironment::deterministic().begin_session().unwrap();
            let artifact =
                family::prepare(parsed.presentation(), &LayoutOptions::default(), session).unwrap();
            let rendered = artifact
                .render_svg(&Default::default(), &Default::default())
                .unwrap();
            let svg = roxmltree::Document::parse(rendered.svg()).unwrap();
            let marker = |edge_id, attribute| {
                let id = svg
                    .descendants()
                    .find(|node| {
                        node.has_tag_name("path") && node.attribute("data-id") == Some(edge_id)
                    })
                    .unwrap()
                    .attribute(attribute)
                    .unwrap()
                    .strip_prefix("url(#")
                    .and_then(|value| value.strip_suffix(')'))
                    .unwrap();
                svg.descendants()
                    .find(|node| node.has_tag_name("marker") && node.attribute("id") == Some(id))
                    .unwrap()
            };
            let normal = marker("L_A_B_0", "marker-end");
            let normal_width = normal
                .attribute("markerWidth")
                .unwrap()
                .parse::<f64>()
                .unwrap();
            for (marker, rgb, alpha) in [
                (marker("L_A_B_0", "marker-start"), "#FFA500", 1.0),
                (normal, "#FFA500", 1.0),
                (marker("L_B_C_0", "marker-end"), "#FF9900", 1.0),
                (marker("L_C_D_0", "marker-end"), "#FFA500", 1.0),
                (marker("L_D_E_0", "marker-start"), "#F59E0B", 128.0 / 255.0),
                (marker("L_D_E_0", "marker-end"), "#F59E0B", 128.0 / 255.0),
            ] {
                let shape = marker.first_element_child().unwrap();
                for (paint, opacity) in [("stroke", "stroke-opacity"), ("fill", "fill-opacity")] {
                    assert_eq!(shape.attribute(paint), Some(rgb), "{look}");
                    let actual = shape
                        .attribute(opacity)
                        .map_or(1.0, |value| value.parse::<f64>().unwrap());
                    assert!((actual - alpha).abs() < 1e-9, "{look}: {actual}");
                }
            }
            let thick = marker("L_D_E_0", "marker-end");
            assert_eq!(thick, marker("L_E_F_0", "marker-end"));
            for marker in [thick, marker("L_F_G_0", "marker-end")] {
                let width = marker
                    .attribute("markerWidth")
                    .unwrap()
                    .parse::<f64>()
                    .unwrap();
                assert!((width - normal_width * (8.0 / 3.0)).abs() < 1e-9, "{look}");
                assert_eq!(marker.attribute("markerUnits"), Some("userSpaceOnUse"));
            }
        }
    }
}
