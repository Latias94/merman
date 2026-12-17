//! Mermaid 11.17 folder/directory flowchart shape.

use super::super::{NodeBodyGeometry, NodeBodySvg, escape_attr};
use crate::node_body::closed_path_d_from_points as path_from_points;
#[cfg(feature = "rough-svg")]
use crate::node_body::prepare_node_path;
use crate::shape_geometry::details::folder_geometry;
#[cfg(feature = "rough-svg")]
use merman_render_core::rough_svg::paths::RoughGeometryTarget;
use merman_render_core::{svg_output::SvgOutput, text::TextMetrics};

pub(super) fn render_folder(
    out: &mut impl SvgOutput,
    mut svg: NodeBodySvg<'_>,
    metrics: TextMetrics,
    padding: f64,
) -> f64 {
    let (label_y, path_data) = prepare_folder_geometry(&svg.geometry, metrics, padding);
    if let Some((fill_d, stroke_d)) = svg.hand_drawn_path_pair(&path_data) {
        let _ = write!(
            out,
            r#"<g class="basic label-container" style="{}">"#,
            escape_attr(svg.hand_drawn_group_style()),
        );
        svg.write_hand_drawn_path_pair(out, &path_data, &fill_d, &stroke_d, 4.0);
        out.push_str("</g>");
    } else {
        let _ = write!(
            out,
            r#"<path d="{}" class="basic label-container" style="{}"/>"#,
            escape_attr(&path_data),
            escape_attr(svg.style),
        );
    }

    label_y
}

fn prepare_folder_geometry(
    geometry: &NodeBodyGeometry<'_>,
    metrics: TextMetrics,
    padding: f64,
) -> (f64, String) {
    let (points, label_y) = folder_geometry(
        (geometry.width, geometry.height).into(),
        (metrics.width, metrics.height).into(),
        padding,
    );
    (label_y, path_from_points(&points))
}

#[cfg(feature = "rough-svg")]
pub(super) fn advance_rough_geometry(
    geometry: NodeBodyGeometry<'_>,
    metrics: TextMetrics,
    padding: f64,
) {
    let (_, path_data) = prepare_folder_geometry(&geometry, metrics, padding);
    let target = RoughGeometryTarget::Query;
    let _ = prepare_node_path(&geometry, &path_data, target);
}
