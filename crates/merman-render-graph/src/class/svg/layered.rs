//! Paint Class's axis-tagged routes through Mermaid's shared Layered SVG path.

use merman_render_core::{
    Error, LayoutEdge, LayoutPoint, Result,
    resources::OperationWorkMeter,
    route_types::{Axis, RoutePoint},
    svg_edge_parity::{
        edge_path::rounded_line_with_marker_offsets_points,
        layered_route::{self, Curve},
    },
};

use super::{ClassSvgRelation, edge::class_arrow_type_for_relation_end};

#[derive(Clone, Copy)]
pub(super) struct ClassLayeredSvg<'a> {
    pub(super) axes: &'a [Vec<Axis>],
    pub(super) cluster_order: &'a [usize],
    pub(super) curve: Curve,
    pub(super) label_y_offset: f64,
}

impl ClassLayeredSvg<'_> {
    pub(super) fn validate(&self, edges: &[LayoutEdge], cluster_count: usize) -> Result<()> {
        if self.axes.len() != edges.len() || self.cluster_order.len() != cluster_count {
            return Err(Error::invalid_projection(
                "Class Layered",
                "SVG sidecar does not match the Class layout",
            ));
        }
        Ok(())
    }
}

pub(super) fn arrows(
    relation: Option<ClassSvgRelation<'_>>,
) -> (Option<&'static str>, Option<&'static str>) {
    relation.map_or((None, None), |rel| {
        (
            class_arrow_type_for_relation_end(rel.relation.type1),
            class_arrow_type_for_relation_end(rel.relation.type2),
        )
    })
}

pub(super) fn shaft(
    points: &[LayoutPoint],
    axes: &[Axis],
    curve: Curve,
    (start, end): (Option<&str>, Option<&str>),
    scratch: &mut Vec<RoutePoint>,
    marker_points: &mut Vec<LayoutPoint>,
    work: &OperationWorkMeter,
) -> Result<String> {
    if points.len() != axes.len() {
        return Err(Error::invalid_projection(
            "Class Layered",
            "axis tags do not match their Class relation",
        ));
    }
    work.charge_emit_work(points.len())?;
    work.charge_emit_work(points.len())?;
    scratch.clear();
    scratch
        .try_reserve(points.len())
        .map_err(|_| Error::layout_allocation_failed("layered"))?;
    scratch.extend(
        points
            .iter()
            .zip(axes)
            .map(|(p, &axis)| RoutePoint::new(p.x, p.y, axis)),
    );
    // RoutePath owns the visible path and marker trim. Reuse the existing marker bounds
    // estimate for the Class viewport, where solver contacts have axis-aligned leads.
    *marker_points = rounded_line_with_marker_offsets_points(points, start, end);
    layered_route::path(
        scratch,
        curve,
        layered_route::marker_trim(start),
        layered_route::marker_trim(end),
        work,
    )
}
