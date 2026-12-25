//! Grid shaft paint for measured rectangular outlines.

use merman_render_core::{
    LayoutPoint, Result,
    graph_layout::mermaid_grid::GridPaint,
    resources::OperationWorkMeter,
    svg_edge_parity::{curve, edge_path},
};

pub(crate) fn shaft(
    points: &[LayoutPoint],
    settings: GridPaint,
    work: &OperationWorkMeter,
) -> Result<String> {
    work.charge_emit_work(points.len())?;
    // Measured contacts already lie on the painted rectangular outline.
    Ok(match settings.curve {
        "linear" => curve::curve_linear_path_d(points),
        "rounded" => curve::curve_rounded_path_d(points, settings.corner_radius),
        interpolate => {
            let mut adjusted = points.to_vec();
            edge_path::maybe_fix_corners(&mut adjusted);
            curve::interpolated_path_d(&adjusted, interpolate)
        }
    })
}
