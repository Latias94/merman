//! Flowchart v2 paper tape (flag) shape.

use super::super::document_shapes::{SINE_WAVE_POINT_COUNT, full_sine_wave_points};
use super::super::{NodeBodyGeometry, NodeBodySvg, escape_attr, prepare_node_path};
use merman_render_core::{
    rough_svg::{
        closed_path_d_from_points as path_from_points,
        paths::{RoughGeometryTarget, roughjs_paths_for_svg_path},
    },
    svg_output::SvgOutput,
    text::TextMetrics,
};

pub(crate) const PAPER_TAPE_POINT_COUNT: usize = 2 * SINE_WAVE_POINT_COUNT + 2;

pub(super) fn render_paper_tape(
    out: &mut impl SvgOutput,
    mut svg: NodeBodySvg<'_>,
    metrics: TextMetrics,
    padding: f64,
    neo: bool,
) {
    let path_data = path_from_points(&paper_tape_points(
        neo,
        (metrics.width, metrics.height),
        padding,
    ));
    if let Some((fill_d, stroke_d)) = svg.hand_drawn_path_pair(&path_data) {
        let _ = write!(
            out,
            r#"<g class="basic label-container" style="{}">"#,
            escape_attr(svg.hand_drawn_group_style()),
        );
        svg.write_hand_drawn_path_pair(out, &path_data, &fill_d, &stroke_d, 4.0);
        out.push_str("</g>");
    } else if svg.geometry.hand_drawn {
        let _ = write!(
            out,
            r#"<path d="{}" class="basic label-container" style="{}"/>"#,
            escape_attr(&path_data),
            escape_attr(svg.style),
        );
    } else if let Some((fill_d, stroke_d)) = svg.timed_rough(|geometry| {
        roughjs_paths_for_svg_path(
            &path_data,
            geometry.stroke_width,
            geometry.stroke_dasharray,
            geometry.work_meter,
            geometry.randomness,
        )
    }) {
        let styles = svg.path_layer_styles();
        let _ = write!(
            out,
            r#"<g class="basic label-container"{}>"#,
            styles.group_attr()
        );
        svg.write_solid_path_layers(out, (&fill_d, &stroke_d), &styles, false);
        out.push_str("</g>");
    } else {
        let _ = write!(
            out,
            r#"<path d="{}" class="basic label-container" style="{}"/>"#,
            escape_attr(&path_data),
            escape_attr(svg.style),
        );
    }
}

pub(crate) fn paper_tape_points(
    neo: bool,
    (label_width, label_height): (f64, f64),
    padding: f64,
) -> Vec<(f64, f64)> {
    let p = padding;
    let padding_x = if neo { 16.0 } else { p };
    let padding_y = if neo { 20.0 } else { p };
    let w = (label_width + 2.0 * padding_x).max(0.0);
    let h = (label_height + padding_y).max(0.0);
    let wave_amplitude = h / 8.0;
    let final_h = h + wave_amplitude * 2.0;

    let mut points = Vec::with_capacity(PAPER_TAPE_POINT_COUNT);
    points.push((-w / 2.0, final_h / 2.0));
    points.extend(full_sine_wave_points(
        -w / 2.0,
        final_h / 2.0,
        w / 2.0,
        final_h / 2.0,
        wave_amplitude,
        1.0,
    ));
    points.push((w / 2.0, -final_h / 2.0));
    points.extend(full_sine_wave_points(
        w / 2.0,
        -final_h / 2.0,
        -w / 2.0,
        -final_h / 2.0,
        wave_amplitude,
        -1.0,
    ));

    points
}

pub(super) fn advance_rough_geometry(
    geometry: NodeBodyGeometry<'_>,
    metrics: TextMetrics,
    padding: f64,
    neo: bool,
) {
    let path_data = path_from_points(&paper_tape_points(
        neo,
        (metrics.width, metrics.height),
        padding,
    ));
    let target = RoughGeometryTarget::Query;
    let _ = prepare_node_path(&geometry, &path_data, target);
}
