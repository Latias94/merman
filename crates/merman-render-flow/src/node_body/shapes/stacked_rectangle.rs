//! Flowchart v2 stacked rectangle shape.

use crate::node_body::closed_path_d_from_points as path_from_points;
#[cfg(feature = "rough-svg")]
use crate::node_body::prepare_node_path;
#[cfg(feature = "rough-svg")]
use merman_render_core::rough_svg::paths::RoughGeometryTarget;
use merman_render_core::{number_format::canonical_number as fmt, svg_output::SvgOutput};

use super::super::{NodeBodyGeometry, NodeBodySvg, OptionalStyleAttr, escape_attr};

fn write_stacked_rectangle_path_group(
    out: &mut impl SvgOutput,
    svg: &NodeBodySvg<'_>,
    fill_d: &str,
    stroke_d: &str,
    style: &str,
) {
    let _ = write!(
        out,
        r#"<g><path d="{} {}" fill="{}" fill-opacity="1" stroke="{}" stroke-opacity="1" stroke-width="{}"{} /></g>"#,
        escape_attr(fill_d),
        escape_attr(stroke_d),
        escape_attr(svg.fill_color),
        escape_attr(svg.stroke_color),
        fmt(svg.geometry.stroke_width as f64),
        OptionalStyleAttr(style),
    );
}

pub(super) fn write(
    out: &mut impl SvgOutput,
    mut svg: NodeBodySvg<'_>,
    neo: bool,
    label_dx: &mut f64,
    label_dy: &mut f64,
) {
    let (outer_path, inner_path) =
        prepare_stacked_rectangle_geometry(&svg.geometry, neo, label_dx, label_dy);
    if svg.geometry.hand_drawn {
        let _ = write!(
            out,
            r#"<g class="basic label-container outer-path" style="{}">"#,
            escape_attr(svg.hand_drawn_group_style()),
        );
    } else {
        out.push_str(r#"<g class="basic label-container outer-path">"#);
    }
    for path_data in [&outer_path, &inner_path] {
        if svg.geometry.hand_drawn {
            if let Some((fill_d, stroke_d)) = svg.hand_drawn_path_pair(path_data) {
                out.push_str("<g>");
                svg.write_hand_drawn_path_pair(out, path_data, &fill_d, &stroke_d, 4.0);
                out.push_str("</g>");
            } else {
                let style = svg.grouped_child_style();
                write_stacked_rectangle_path_group(out, &svg, path_data, path_data, &style);
            }
        } else if let Some((fill_d, stroke_d)) = svg.solid_path_pair(path_data) {
            write_stacked_rectangle_path_group(out, &svg, &fill_d, &stroke_d, svg.style);
        }
    }
    out.push_str("</g>");
}

fn prepare_stacked_rectangle_geometry(
    geometry: &NodeBodyGeometry<'_>,
    neo: bool,
    label_dx: &mut f64,
    label_dy: &mut f64,
) -> (String, String) {
    let stack = StackedRectangleGeometry::new(geometry.width, geometry.height, neo);
    (*label_dx, *label_dy) = stack.label_offset;
    (
        path_from_points(&stack.back),
        path_from_points(&stack.front),
    )
}

pub(crate) struct StackedRectangleGeometry {
    pub(crate) back: [(f64, f64); 12],
    pub(crate) front: [(f64, f64); 6],
    pub(crate) label_offset: (f64, f64),
}

impl StackedRectangleGeometry {
    pub(crate) fn new(width: f64, height: f64, neo: bool) -> Self {
        let rect_offset = if neo { 10.0 } else { 5.0 };
        let total_w = width.max(1.0);
        let total_h = height.max(1.0);
        let w = (total_w - 2.0 * rect_offset).max(1.0);
        let h = (total_h - 2.0 * rect_offset).max(1.0);
        let x = -w / 2.0;
        let y = -h / 2.0;

        let outer_points = [
            (x - rect_offset, y + rect_offset),
            (x - rect_offset, y + h + rect_offset),
            (x + w - rect_offset, y + h + rect_offset),
            (x + w - rect_offset, y + h),
            (x + w, y + h),
            (x + w, y + h - rect_offset),
            (x + w + rect_offset, y + h - rect_offset),
            (x + w + rect_offset, y - rect_offset),
            (x + rect_offset, y - rect_offset),
            (x + rect_offset, y),
            (x, y),
            (x, y + rect_offset),
        ];

        let inner_points = [
            (x, y + rect_offset),
            (x + w - rect_offset, y + rect_offset),
            (x + w - rect_offset, y + h),
            (x + w, y + h),
            (x + w, y),
            (x, y),
        ];

        Self {
            back: outer_points,
            front: inner_points,
            label_offset: (-rect_offset, rect_offset),
        }
    }
}

#[cfg(feature = "rough-svg")]
pub(super) fn advance_rough_geometry(
    geometry: NodeBodyGeometry<'_>,
    neo: bool,
    label_dx: &mut f64,
    label_dy: &mut f64,
) {
    let (outer_path, inner_path) =
        prepare_stacked_rectangle_geometry(&geometry, neo, label_dx, label_dy);
    let target = RoughGeometryTarget::Query;
    for path in [&outer_path, &inner_path] {
        let _ = prepare_node_path(&geometry, path, target);
    }
}
