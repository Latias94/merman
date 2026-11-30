use super::*;
use kurbo::{Rect, Shape, Vec2};
use merman_model::OperationPhase;
use merman_render_core::{
    resources::ResourceLimitPhase,
    rough_svg::{
        RoughCenterlineAttribute, constrained_rough_edge_with_geometry, element_randomness,
    },
};
use merman_render_graph::usecase::UsecasePaintedEdge;
use serde_json::Value;

pub(super) fn prepare_edges(
    prepared: &UsecasePreparedArtifact,
    config: &Value,
    bounds: &mut Bounds,
    options: &SvgExecution<'_>,
) -> Result<Option<Vec<UsecasePaintedEdge>>> {
    let Some(routes) = prepared.canonical_routes() else {
        return Ok(None);
    };
    let measured = prepared.prepared.measured();
    let style = measured.canonical_route_style(config);
    let randomness = prepared
        .prepared
        .rough_edge_seed()
        .map(|seed| options.rough_randomness(seed, "usecase-edge"));
    let meter = options.work_meter();
    meter.charge(measured.edges.len())?;
    let mut painted = Vec::with_capacity(measured.edges.len());
    let mut path_bytes = 0usize;
    for (index, (edge, plan)) in prepared
        .layout()
        .edges
        .iter()
        .zip(&measured.edges)
        .enumerate()
    {
        options.checkpoint_emit()?;
        let width = plan.stroke_width();
        let stroke_radius = width / 2.0;
        meter.charge(edge.points.len())?;
        let geometry = routes.paint(edge, Vec2::ZERO, stroke_radius, style, meter)?;
        let (path, path_bounds, rough_centerline) = if let Some(randomness) = &randomness {
            meter.charge(geometry.path.d.len())?;
            let randomness =
                element_randomness(randomness, "usecase.edge", (index as u64).to_le_bytes());
            let (path, outline) = constrained_rough_edge_with_geometry(
                &geometry.path.d,
                geometry.markers,
                meter,
                &randomness,
            )?;
            (path, outline.bounding_box(), Some(geometry.path.d))
        } else {
            let bounds = geometry.path.bounds;
            (
                geometry.path.d,
                Rect::new(bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y),
                None,
            )
        };
        // These serialized paths are retained together until the root viewport is known.
        let metadata = RoughCenterlineAttribute(rough_centerline.as_deref()).serialized_len();
        path_bytes = path_bytes
            .checked_add(path.len())
            .and_then(|total| total.checked_add(metadata))
            .ok_or_else(|| {
                meter.terminate_svg_byte_count_overflow(
                    ResourceLimitPhase::SvgOutput,
                    OperationPhase::Emit,
                )
            })?;
        meter.preflight_svg_byte_count(
            path_bytes,
            ResourceLimitPhase::SvgOutput,
            OperationPhase::Emit,
        )?;
        let outset = 2.0 * width;
        let mut paint_bounds = path_bounds.inflate(outset, outset);
        let markers = [true, false].map(|start| measured.marker_for_edge(plan, start));
        let [start_ref, start_lead, end_lead, end_ref] = &geometry.marker_points;
        for (marker, reference, lead) in [
            (markers[0].as_ref(), start_ref, start_lead),
            (markers[1].as_ref(), end_ref, end_lead),
        ] {
            if let Some(marker) = marker {
                paint_bounds = paint_bounds.union(marker.paint_bounds(reference, lead));
            }
        }
        bounds.min_x = bounds.min_x.min(paint_bounds.x0);
        bounds.min_y = bounds.min_y.min(paint_bounds.y0);
        bounds.max_x = bounds.max_x.max(paint_bounds.x1);
        bounds.max_y = bounds.max_y.max(paint_bounds.y1);
        painted.push(UsecasePaintedEdge {
            path,
            rough_centerline,
            points: geometry.data_points,
            markers,
            paint_bounds,
            stroke_radius,
        });
    }
    Ok(Some(painted))
}
