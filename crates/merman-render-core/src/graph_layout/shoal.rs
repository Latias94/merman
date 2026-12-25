//! Solve a measured graph in its family's occurrence order.

use super::{
    Axis, BorderStitch, Endpoint, Marker, MeasuredGraph, Point, RoutePoint, Size, SolvedEdge,
    SolvedGraph, SolvedGroup,
};
use crate::LayoutLabel;
use crate::layout_work::OperationLayoutWorkControl;
use crate::{Error, Result};
use merman_layout_shoal as shoal;
pub use shoal::{OrderHint, WidthPolicy};

#[derive(Clone, Copy)]
pub struct NodeHint {
    pub order: OrderHint,
    pub direction: shoal::Direction,
    pub position: Option<(shoal::PositionHint, u64)>,
}

#[derive(Clone, Copy)]
pub struct GroupPackingHint {
    pub ordinal: u32,
    pub packing: shoal::PackingPolicy,
}

#[derive(Default)]
pub struct Constraints<'a> {
    pub flow_relative_nodes: &'a [(usize, Axis)],
    pub edge_ports: &'a [(shoal::PortSideHint, shoal::PortSideHint)],
    /// Shaft footprints in measured edge order, when the family reserves them at ports.
    pub edge_shaft_widths: &'a [f64],
    pub fit_width_node_outsets: &'a [[f64; 2]],
    /// Rank-only relations in the measured graph's node and group index space.
    pub rank_constraints: &'a [shoal::RankConstraint],
    pub group_packing: &'a [GroupPackingHint],
    /// Groups whose measured padding belongs to the author.
    pub fixed_group_padding: &'a [u32],
    pub lane_order: &'a [u32],
    pub lane_boundaries: &'a [u32],
    pub capture_ranks: bool,
    pub flush_top_left_titles: bool,
}

#[derive(Default)]
pub struct Placement<'a> {
    pub width: WidthPolicy,
    pub spacing: Option<(f64, f64, f64)>,
    pub capture_ranks: bool,
    pub reuse_components: bool,
    pub hints: &'a [Option<NodeHint>],
    pub incident_signatures: &'a [u64],
    pub constraints: Constraints<'a>,
}

/// Preserves analytic contours Shoal can route against directly.
pub fn contour_hint(
    profile: &super::contour::ShapePortProfile,
    size: Size,
) -> shoal::ShapeContourHint {
    use super::contour::Outline;
    use merman_layout_shoal::ShapeContourHint;

    let (width, height) = (size.width / 2.0, size.height / 2.0);
    match profile.outline() {
        &Outline::Box {
            cx: 0.0,
            cy: 0.0,
            hw,
            hh,
            rx,
            ry,
        } if hw == width && hh == height => {
            if rx == hw && ry == hh {
                ShapeContourHint::Ellipse
            } else if rx == 0.0 || ry == 0.0 {
                ShapeContourHint::Rectangle
            } else if rx == ry && rx == hw.min(hh) {
                ShapeContourHint::Stadium
            } else {
                ShapeContourHint::Rounded { rx, ry }
            }
        }
        Outline::Polygon(points) => {
            if let &[(x, top), (right, y), (bottom_x, bottom), (left, left_y)] = points.as_slice()
                && [top, right, bottom, left, bottom_x, left_y]
                    == [y - height, x + width, y + height, x - width, x, y]
            {
                if x == 0.0 && y == 0.0 {
                    ShapeContourHint::Diamond
                } else {
                    ShapeContourHint::OffsetDiamond { x, y }
                }
            } else {
                polygon_contour_hint(points, width, height)
            }
        }
        _ => ShapeContourHint::Rectangle,
    }
}

fn polygon_contour_hint(points: &[(f64, f64)], hw: f64, hh: f64) -> shoal::ShapeContourHint {
    use merman_layout_shoal::ShapeContourHint;

    if hw <= 0.0 || hh <= 0.0 {
        return ShapeContourHint::Rectangle;
    }
    let eps = 1e-6_f64.max(1e-6 * hw.max(hh));
    let near = |a: f64, b: f64| (a - b).abs() <= eps;

    match points {
        // Vertical triangle (apex on top or bottom face, full-width base on opposite face).
        &[(x0, y0), (x1, y1), (x2, y2)] => {
            let verts = [(x0, y0), (x1, y1), (x2, y2)];
            let at_top: Vec<f64> = verts
                .iter()
                .filter(|&&(_, y)| near(y, -hh))
                .map(|&(x, _)| x)
                .collect();
            let at_bottom: Vec<f64> = verts
                .iter()
                .filter(|&&(_, y)| near(y, hh))
                .map(|&(x, _)| x)
                .collect();
            if at_top.len() == 1
                && at_bottom.len() == 2
                && near(at_top[0], 0.0)
                && near(at_bottom[0].min(at_bottom[1]), -hw)
                && near(at_bottom[0].max(at_bottom[1]), hw)
            {
                ShapeContourHint::Slanted {
                    top_left: hw as f32,
                    top_right: hw as f32,
                    bottom_left: 0.0,
                    bottom_right: 0.0,
                }
            } else if at_bottom.len() == 1
                && at_top.len() == 2
                && near(at_bottom[0], 0.0)
                && near(at_top[0].min(at_top[1]), -hw)
                && near(at_top[0].max(at_top[1]), hw)
            {
                ShapeContourHint::Slanted {
                    top_left: 0.0,
                    top_right: 0.0,
                    bottom_left: hw as f32,
                    bottom_right: hw as f32,
                }
            } else {
                ShapeContourHint::Rectangle
            }
        }
        // Convex quadrilateral with horizontal top and bottom faces (parallelograms, trapezoids).
        [_, _, _, _] => {
            let mut top = [f64::INFINITY, f64::NEG_INFINITY];
            let mut bot = [f64::INFINITY, f64::NEG_INFINITY];
            let (mut top_n, mut bot_n) = (0usize, 0usize);
            for &(x, y) in points {
                if near(y, -hh) {
                    top[0] = top[0].min(x);
                    top[1] = top[1].max(x);
                    top_n += 1;
                } else if near(y, hh) {
                    bot[0] = bot[0].min(x);
                    bot[1] = bot[1].max(x);
                    bot_n += 1;
                }
            }
            if top_n == 2 && bot_n == 2 && top[0] < top[1] && bot[0] < bot[1] {
                let tl = (top[0] + hw).max(0.0);
                let tr = (hw - top[1]).max(0.0);
                let bl = (bot[0] + hw).max(0.0);
                let br = (hw - bot[1]).max(0.0);
                if tl > eps || tr > eps || bl > eps || br > eps {
                    return ShapeContourHint::Slanted {
                        top_left: tl as f32,
                        top_right: tr as f32,
                        bottom_left: bl as f32,
                        bottom_right: br as f32,
                    };
                }
            }
            ShapeContourHint::Rectangle
        }
        // Five-vertex left-notched flag (`Odd`).
        [_, _, _, _, _] => {
            let mut notch = None;
            let (mut top_n, mut bot_n) = (0usize, 0usize);
            for &(x, y) in points {
                if near(y, -hh) {
                    top_n += 1;
                } else if near(y, hh) {
                    bot_n += 1;
                } else if near(y, 0.0) && x > -hw + eps && x < hw - eps {
                    notch = Some(x + hw);
                }
            }
            if top_n == 2
                && bot_n == 2
                && let Some(depth) = notch
            {
                ShapeContourHint::Slanted {
                    top_left: depth as f32,
                    top_right: 0.0,
                    bottom_left: depth as f32,
                    bottom_right: 0.0,
                }
            } else {
                ShapeContourHint::Rectangle
            }
        }
        // Symmetric 6-vertex horizontal hexagon.
        [_, _, _, _, _, _] => {
            let mut top = [f64::INFINITY, f64::NEG_INFINITY];
            let mut bot = [f64::INFINITY, f64::NEG_INFINITY];
            let (mut top_n, mut bot_n, mut left_tip, mut right_tip) =
                (0usize, 0usize, false, false);
            for &(x, y) in points {
                if near(y, -hh) {
                    top[0] = top[0].min(x);
                    top[1] = top[1].max(x);
                    top_n += 1;
                } else if near(y, hh) {
                    bot[0] = bot[0].min(x);
                    bot[1] = bot[1].max(x);
                    bot_n += 1;
                } else if near(y, 0.0) && near(x, -hw) {
                    left_tip = true;
                } else if near(y, 0.0) && near(x, hw) {
                    right_tip = true;
                }
            }
            if top_n == 2 && bot_n == 2 && left_tip && right_tip {
                let s_tl = (top[0] + hw).max(0.0);
                let s_tr = (hw - top[1]).max(0.0);
                let s_bl = (bot[0] + hw).max(0.0);
                let s_br = (hw - bot[1]).max(0.0);
                if near(s_tl, s_tr) && near(s_tl, s_bl) && near(s_tl, s_br) && s_tl > eps {
                    return ShapeContourHint::Hexagon { shoulder: s_tl };
                }
            }
            ShapeContourHint::Rectangle
        }
        _ => ShapeContourHint::Rectangle,
    }
}

fn marker_metrics(marker: Marker) -> shoal::MarkerMetrics {
    shoal::MarkerMetrics {
        length: marker.trim + marker.depth,
        width: marker.width,
    }
}

/// Projects a measured endpoint while preserving its node or group index.
pub fn project_endpoint(endpoint: Endpoint) -> shoal::Endpoint {
    match endpoint {
        Endpoint::Node(index) => shoal::Endpoint::Node(shoal::NodeId(index)),
        Endpoint::Group(index) => shoal::Endpoint::Group(shoal::GroupId(index)),
    }
}

fn physical_endpoint(endpoint: shoal::Endpoint) -> Endpoint {
    match endpoint {
        shoal::Endpoint::Node(id) => Endpoint::Node(id.0),
        shoal::Endpoint::Group(id) => Endpoint::Group(id.0),
    }
}

/// Admit one row per occurrence before reserving storage, then keep large transfers cancellable.
fn project_rows<I: ExactSizeIterator, T>(
    rows: I,
    work: &mut OperationLayoutWorkControl,
    mut project: impl FnMut(I::Item) -> Result<T>,
) -> Result<Vec<T>> {
    const CHECK_INTERVAL: usize = 128;
    work.charge_adapter(rows.len())?;
    let mut output = work.try_vec_with_capacity(rows.len())?;
    for (index, row) in rows.enumerate() {
        if index.is_multiple_of(CHECK_INTERVAL) {
            work.charge_adapter(0)?;
        }
        output.push(project(row)?);
    }
    Ok(output)
}

pub fn project_input(
    measured: &MeasuredGraph,
    placement: &Placement<'_>,
    work: &mut OperationLayoutWorkControl,
) -> Result<shoal::Graph> {
    let mut graph = shoal::Graph::default();
    graph.direction = measured.direction;
    graph.nodes = project_rows(measured.nodes.iter().enumerate(), work, |(index, node)| {
        let mut spec = shoal::NodeSpec::new(node.size, node.seq);
        spec.parent = node.parent.map(shoal::GroupId);
        spec.contour = node.contour;
        spec.port_span = node.port_span;
        spec.perpendicular_port_span = node.perpendicular_port_span;
        spec.anchor_y = node.anchor_y;
        if let Some(&signature) = placement.incident_signatures.get(index) {
            spec.set_current_incident_signature(Some(signature));
        }
        if let Some(hint) = placement.hints.get(index).copied().flatten() {
            spec.order_hint = Some(hint.order);
            spec.order_hint_direction = Some(hint.direction);
            if let Some((position, current_signature)) = hint.position {
                spec.set_position_hint(position, Some(current_signature));
            }
        }
        Ok(spec)
    })?;
    let outsets = placement.constraints.fit_width_node_outsets;
    if !outsets.is_empty() {
        graph.fit_width_node_outsets = project_rows(outsets.iter().copied(), work, Ok)?;
    }
    work.charge_adapter(placement.constraints.flow_relative_nodes.len())?;
    for &(index, axis) in placement.constraints.flow_relative_nodes {
        let node = graph
            .nodes
            .get_mut(index)
            .ok_or_else(|| Error::InvalidModel {
                message: "Shoal relative axis hint does not match a measured node occurrence"
                    .into(),
            })?;
        node.flow_relative_axis = Some(axis);
    }
    graph.groups = project_rows(measured.groups.iter(), work, |group| {
        let mut spec = shoal::GroupSpec::new(group.seq);
        spec.parent = group.parent.map(shoal::GroupId);
        spec.direction = group.direction;
        spec.padding = shoal::Insets {
            top: group.padding.y0,
            right: group.padding.x1,
            bottom: group.padding.y1,
            left: group.padding.x0,
        };
        spec.min_size = group.min_size;
        spec.title = group.title;
        spec.title_position = group.title_position;
        Ok(spec)
    })?;
    work.charge_adapter(placement.constraints.fixed_group_padding.len())?;
    for &ordinal in placement.constraints.fixed_group_padding {
        work.charge_adapter(0)?;
        let group = graph
            .groups
            .get_mut(ordinal as usize)
            .ok_or_else(|| Error::InvalidModel {
                message: "Shoal padding hint does not match a measured group occurrence".into(),
            })?;
        group.preserve_padding_in_fit_width = true;
    }
    work.charge_adapter(placement.constraints.group_packing.len())?;
    for hint in placement.constraints.group_packing {
        work.charge_adapter(0)?;
        let group =
            graph
                .groups
                .get_mut(hint.ordinal as usize)
                .ok_or_else(|| Error::InvalidModel {
                    message: "Shoal packing hint does not match a measured group occurrence".into(),
                })?;
        group.packing = Some(hint.packing);
    }
    if !placement.constraints.rank_constraints.is_empty() {
        graph.rank_constraints = project_rows(
            placement.constraints.rank_constraints.iter().copied(),
            work,
            Ok,
        )?;
    }
    if !placement.constraints.lane_order.is_empty() {
        graph.lane_order = project_rows(placement.constraints.lane_order.iter(), work, |&id| {
            Ok(shoal::GroupId(id))
        })?;
    }
    work.charge_adapter(placement.constraints.lane_boundaries.len())?;
    for &id in placement.constraints.lane_boundaries {
        let group = graph
            .groups
            .get_mut(id as usize)
            .ok_or_else(|| Error::InvalidModel {
                message: "Shoal lane boundary does not match a measured group occurrence".into(),
            })?;
        group.lane_boundary_only = true;
    }
    let ports = placement.constraints.edge_ports;
    if !ports.is_empty() && ports.len() != measured.edges.len() {
        return Err(Error::InvalidModel {
            message: "Shoal port hints do not match measured edge occurrences".into(),
        });
    }
    let shaft_widths = placement.constraints.edge_shaft_widths;
    if !shaft_widths.is_empty() && shaft_widths.len() != measured.edges.len() {
        return Err(Error::InvalidModel {
            message: "Shoal shaft widths do not match measured edge occurrences".into(),
        });
    }
    graph.edges = project_rows(measured.edges.iter().enumerate(), work, |(index, edge)| {
        let mut spec =
            shoal::EdgeSpec::new(project_endpoint(edge.source), project_endpoint(edge.target));
        spec.min_rank_span = edge.min_rank_span;
        spec.weight = edge.weight;
        spec.label = edge.label;
        spec.start_label = edge.start_label;
        spec.end_label = edge.end_label;
        spec.start_marker = marker_metrics(edge.start_marker);
        spec.end_marker = marker_metrics(edge.end_marker);
        spec.shaft_width = shaft_widths.get(index).copied().unwrap_or_default();
        spec.set_marker_runways([edge.start_marker, edge.end_marker].map(Marker::smooth_runway));
        if let Some(&(source, target)) = ports.get(index) {
            spec.source_port = source;
            spec.target_port = target;
        }
        Ok(spec)
    })?;
    Ok(graph)
}

impl Placement<'_> {
    pub fn options_for(&self, measured: &MeasuredGraph) -> shoal::Options {
        let mut options = shoal::Options::default();
        options.routing = measured.routing;
        (
            options.spacing.node,
            options.spacing.rank,
            options.spacing.component,
        ) = self.spacing.unwrap_or((
            measured.node_spacing,
            measured.rank_spacing,
            measured.component_spacing,
        ));
        options.group_policy.inherit_crossed_direction = measured.inherit_crossed_group_direction;
        options.group_policy.flush_top_left_titles = self.constraints.flush_top_left_titles;
        options.width_policy = self.width;
        options.capture_node_ranks = self.capture_ranks || self.constraints.capture_ranks;
        options.reuse_unchanged_components = self.reuse_components;
        options
    }
}

fn placed_label(
    size: Option<Size>,
    center: Option<Point>,
    kind: &str,
    index: usize,
) -> Result<Option<LayoutLabel>> {
    let Some(size) = size else { return Ok(None) };
    let center = center.ok_or_else(|| Error::InvalidModel {
        message: format!("Shoal omitted the {kind} anchor at input occurrence {index}"),
    })?;
    Ok(Some(LayoutLabel {
        x: center.x,
        y: center.y,
        width: size.width,
        height: size.height,
    }))
}

/// Projects the result of solving the same measured graph. Shoal returns node, group, and edge
/// geometry in input order and lists truncated route occurrences in strictly increasing order.
pub fn project_output(
    measured: &MeasuredGraph,
    solved: shoal::LayoutGeometry,
    work: &mut OperationLayoutWorkControl,
) -> Result<SolvedGraph> {
    project_geometry(measured, solved, |points| points, work)
}

/// Graph metadata plus an immutable arena in measured edge order.
pub struct ArenaSolvedGraph {
    /// Nodes, groups and edge metadata. Use [`Self::points`] for edge knots.
    pub graph: SolvedGraph,
    routes: shoal::RouteArena,
    ranges: Vec<std::ops::Range<usize>>,
}

impl ArenaSolvedGraph {
    /// Borrows the complete route for one edge occurrence.
    pub fn points(&self, edge: usize) -> &[RoutePoint] {
        self.routes
            .get(self.ranges[edge].clone())
            .expect("solver route range")
    }

    /// Splits the graph metadata from its contiguous route storage.
    pub fn into_parts(self) -> (SolvedGraph, shoal::RouteArena, Vec<std::ops::Range<usize>>) {
        (self.graph, self.routes, self.ranges)
    }
}

impl AsRef<SolvedGraph> for ArenaSolvedGraph {
    fn as_ref(&self) -> &SolvedGraph {
        &self.graph
    }
}

impl AsRef<SolvedGraph> for SolvedGraph {
    fn as_ref(&self) -> &SolvedGraph {
        self
    }
}

/// Transfers the arena without materializing the legacy per-edge point vectors.
pub fn project_arena_output(
    measured: &MeasuredGraph,
    solved: shoal::ArenaLayoutGeometry,
    work: &mut OperationLayoutWorkControl,
) -> Result<ArenaSolvedGraph> {
    work.charge_adapter(solved.geometry.edges.len())?;
    let mut ranges = work.try_vec_with_capacity(solved.geometry.edges.len())?;
    let graph = project_geometry(
        measured,
        solved.geometry,
        |range| {
            ranges.push(range);
            Vec::new()
        },
        work,
    )?;
    Ok(ArenaSolvedGraph {
        graph,
        routes: solved.routes,
        ranges,
    })
}

fn project_geometry<P>(
    measured: &MeasuredGraph,
    solved: shoal::LayoutGeometry<P>,
    mut project_points: impl FnMut(P) -> Vec<RoutePoint>,
    work: &mut OperationLayoutWorkControl,
) -> Result<SolvedGraph> {
    if measured.nodes.len() != solved.nodes.len()
        || measured.groups.len() != solved.groups.len()
        || measured.edges.len() != solved.edges.len()
    {
        return Err(Error::InvalidModel {
            message: format!(
                "Shoal returned {} nodes, {} groups and {} edges for an input with {}, {} and {}",
                solved.nodes.len(),
                solved.groups.len(),
                solved.edges.len(),
                measured.nodes.len(),
                measured.groups.len(),
                measured.edges.len(),
            ),
        });
    }
    let groups = project_rows(
        measured.groups.iter().zip(solved.groups).enumerate(),
        work,
        |(index, (group, geometry))| {
            let inset = geometry.effective_padding;
            Ok(SolvedGroup {
                parent: geometry.parent.map(|id| id.0),
                rect: geometry.rect,
                padding: kurbo::Insets::new(inset.left, inset.top, inset.right, inset.bottom),
                title: placed_label(group.title, geometry.title_center, "group title", index)?,
                title_struck: geometry.title_struck,
                direction: geometry.effective_direction,
            })
        },
    )?;
    let mut truncated = solved.truncated_routes.into_iter().peekable();
    let edges = project_rows(
        measured.edges.iter().zip(solved.edges).enumerate(),
        work,
        |(index, (edge, route))| {
            let (source, target) = truncated
                .next_if(|row| row.edge.0 as usize == index)
                .map_or((edge.source, edge.target), |row| {
                    (physical_endpoint(row.source), physical_endpoint(row.target))
                });
            Ok(SolvedEdge {
                source,
                target,
                points: project_points(route.points),
                ports: route.ports,
                label: placed_label(edge.label, route.label_center, "edge label", index)?,
                start_label: placed_label(
                    edge.start_label,
                    route.start_label_center,
                    "edge start label",
                    index,
                )?,
                end_label: placed_label(
                    edge.end_label,
                    route.end_label_center,
                    "edge end label",
                    index,
                )?,
                corridor_clearance: route.corridor_clearance,
                reversed_for_ranking: route.reversed_for_ranking,
            })
        },
    )?;
    Ok(SolvedGraph {
        nodes: solved.nodes,
        node_ranks: solved.node_ranks,
        groups,
        edges,
        border_stitches: project_rows(solved.border_stitches.into_iter(), work, |stitch| {
            Ok(BorderStitch {
                edge: stitch.edge.0 as usize,
                point: stitch.point,
                group: stitch.group.0,
                side: stitch.side,
            })
        })?,
        direction: solved.direction,
        bounds: solved.bounds,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::{OperationWorkMeter, RenderResourcePolicy};
    use std::sync::Arc;

    #[test]
    fn measured_marker_runway_keeps_the_setback_separate_from_the_footprint() {
        let marker = |trim, depth, width| Marker { trim, depth, width };
        for (marker, footprint, runway) in [
            (marker(0.0, 0.0, 0.0), 0.0, 0.0),
            (marker(0.0, 0.0, 10.0), 0.0, 6.0),
            (marker(4.0, 10.0, 10.0), 14.0, 14.0),
            (marker(12.0, 0.0, 10.0), 12.0, 24.0),
        ] {
            assert_eq!(marker_metrics(marker).length, footprint);
            assert_eq!(marker.smooth_runway(), runway);
        }
    }

    #[test]
    fn relative_axis_hints_must_refer_to_measured_nodes() {
        let graph = MeasuredGraph {
            direction: shoal::Direction::Down,
            routing: shoal::RoutingStyle::Curved,
            node_spacing: 0.0,
            rank_spacing: 0.0,
            component_spacing: 0.0,
            inherit_crossed_group_direction: false,
            nodes: Vec::new(),
            groups: Vec::new(),
            edges: Vec::new(),
        };
        let placement = Placement {
            constraints: Constraints {
                flow_relative_nodes: &[(0, Axis::Horizontal)],
                ..Constraints::default()
            },
            ..Placement::default()
        };
        let meter = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        let mut work = OperationLayoutWorkControl::new(Arc::new(meter));
        assert!(matches!(
            project_input(&graph, &placement, &mut work),
            Err(Error::InvalidModel { .. })
        ));
    }

    #[test]
    fn polygon_contour_hints_match_shape_port_profile_contacts() {
        use crate::LayoutPoint;
        use crate::graph_layout::contour::{Outline, ShapePortProfile};
        use crate::route_types::RoutePoint;

        let w = 120.0;
        let h = 48.0;
        let hw = w / 2.0;
        let hh = h / 2.0;
        let dx = h / 2.0;
        let m = h / 4.0;

        let cases = [
            (
                "hexagon",
                ShapePortProfile::new(
                    Outline::Polygon(vec![
                        (-hw + m, -hh),
                        (hw - m, -hh),
                        (hw, 0.0),
                        (hw - m, hh),
                        (-hw + m, hh),
                        (-hw, 0.0),
                    ]),
                    w - 2.0 * m,
                    0.0,
                ),
                shoal::ShapeContourHint::Hexagon { shoulder: m },
            ),
            (
                "lean_right",
                ShapePortProfile::new(
                    Outline::Polygon(vec![(-hw + dx, -hh), (hw, -hh), (hw - dx, hh), (-hw, hh)]),
                    w - dx,
                    h * 0.35,
                ),
                shoal::ShapeContourHint::Slanted {
                    top_left: dx as f32,
                    top_right: 0.0,
                    bottom_left: 0.0,
                    bottom_right: dx as f32,
                },
            ),
            (
                "trapezoid",
                ShapePortProfile::new(
                    Outline::Polygon(vec![(-hw + dx, -hh), (hw - dx, -hh), (hw, hh), (-hw, hh)]),
                    w - 2.0 * dx,
                    h * 0.35,
                ),
                shoal::ShapeContourHint::Slanted {
                    top_left: dx as f32,
                    top_right: dx as f32,
                    bottom_left: 0.0,
                    bottom_right: 0.0,
                },
            ),
            (
                "odd",
                ShapePortProfile::new(
                    Outline::Polygon(vec![
                        (-hw, -hh),
                        (hw, -hh),
                        (hw, hh),
                        (-hw, hh),
                        (-hw + m, 0.0),
                    ]),
                    w - 16.0,
                    0.0,
                ),
                shoal::ShapeContourHint::Slanted {
                    top_left: m as f32,
                    top_right: 0.0,
                    bottom_left: m as f32,
                    bottom_right: 0.0,
                },
            ),
        ];

        let size = shoal::Size {
            width: w,
            height: h,
        };
        let center = LayoutPoint { x: 0.0, y: 0.0 };
        for (name, profile, expected) in cases {
            let hint = contour_hint(&profile, size);
            assert_eq!(hint, expected, "{name}");
            // Verify inset_at matches ShapePortProfile::contact on key face samples.
            for (side, offset) in [
                (shoal::Side::Top, 0.0),
                (shoal::Side::Bottom, 0.0),
                (shoal::Side::Left, 0.0),
                (shoal::Side::Right, 0.0),
                (shoal::Side::Left, 8.0),
                (shoal::Side::Right, -8.0),
            ] {
                if name == "odd" && side == shoal::Side::Left && offset != 0.0 {
                    continue;
                }
                let inset = hint.inset_at(size, side, offset);
                let raw_port = match side {
                    shoal::Side::Top => RoutePoint::new(offset, -hh, shoal::Axis::Vertical),
                    shoal::Side::Bottom => RoutePoint::new(offset, hh, shoal::Axis::Vertical),
                    shoal::Side::Left => RoutePoint::new(-hw, offset, shoal::Axis::Horizontal),
                    shoal::Side::Right => RoutePoint::new(hw, offset, shoal::Axis::Horizontal),
                };
                let contacted = profile.contact(&center, side, raw_port);
                let actual_inset = match side {
                    shoal::Side::Top => contacted.y - (-hh),
                    shoal::Side::Bottom => hh - contacted.y,
                    shoal::Side::Left => contacted.x - (-hw),
                    shoal::Side::Right => hw - contacted.x,
                };
                assert!(
                    (inset - actual_inset).abs() < 1e-4,
                    "{name} {side:?} offset={offset}: hint={inset} vs contact={actual_inset}"
                );
            }
        }

        // F10: Diamond port profile has a non-zero central span so antiparallel edges separate.
        let diamond = ShapePortProfile::diamond(60.0, 60.0);
        assert!(diamond.port_span(shoal::Side::Top) > 20.0);
        assert!(diamond.port_span(shoal::Side::Left) > 20.0);
    }
}
