//! Flowchart v2 console shape.

use super::super::{NodeBodyGeometry, NodeBodySvg, escape_attr};
use super::rounded_rect_points;
use crate::node_body::closed_path_d_from_points as path_from_points;
#[cfg(feature = "rough-svg")]
use crate::node_body::prepare_node_path;
use crate::shape_geometry::details::{BandFrame, CONSOLE_FONT_SIZE, CONSOLE_PROMPT};
#[cfg(feature = "rough-svg")]
use merman_render_core::rough_svg::paths::RoughGeometryTarget;
use merman_render_core::{
    number_format::canonical_number as fmt, svg_output::SvgOutput, text::TextMetrics,
    xml::escape_xml_display,
};

pub(super) fn render_console(
    out: &mut impl SvgOutput,
    mut svg: NodeBodySvg<'_>,
    metrics: TextMetrics,
    padding: f64,
    accent: &str,
) -> f64 {
    let (frame, body_path) = prepare_console_geometry(&svg.geometry, metrics, padding);
    let bounds = frame.bounds;
    if svg.geometry.hand_drawn {
        let _ = write!(
            out,
            r#"<g class="basic label-container" style="{}">"#,
            escape_attr(svg.hand_drawn_group_style())
        );
    } else {
        out.push_str(r#"<g class="basic label-container">"#);
    }
    if svg.geometry.hand_drawn {
        if let Some((fill_d, stroke_d)) = svg.hand_drawn_path_pair(&body_path) {
            svg.write_hand_drawn_path_pair(out, &body_path, &fill_d, &stroke_d, 4.0);
        } else {
            let _ = write!(
                out,
                r#"<path d="{}" style="{}"/>"#,
                escape_attr(&body_path),
                escape_attr(&svg.grouped_child_style()),
            );
        }
    } else {
        let _ = write!(
            out,
            r#"<rect x="{}" y="{}" width="{}" height="{}" rx="{}" ry="{}" style="{}"/>"#,
            fmt(bounds.x0),
            fmt(bounds.y0),
            fmt(bounds.width()),
            fmt(bounds.height()),
            fmt(frame.radius),
            fmt(frame.radius),
            escape_attr(svg.style),
        );
    }

    let [x, y] = frame.prompt();
    let _ = write!(
        out,
        r#"<text x="{}" y="{}" class="console-glyph" style="font-family:monospace;font-weight:bold;font-size:{}px;fill:{}">{}</text>"#,
        fmt(x),
        fmt(y),
        fmt(CONSOLE_FONT_SIZE),
        escape_attr(accent),
        escape_xml_display(CONSOLE_PROMPT),
    );
    out.push_str("</g>");

    frame.label_y()
}

fn prepare_console_geometry(
    geometry: &NodeBodyGeometry<'_>,
    metrics: TextMetrics,
    padding: f64,
) -> (BandFrame, String) {
    let frame = BandFrame::new(
        (geometry.width, geometry.height).into(),
        (metrics.width, metrics.height).into(),
        padding,
        false,
    );
    let bounds = frame.bounds;
    let body_path = path_from_points(&rounded_rect_points(
        bounds.x0,
        bounds.y0,
        bounds.width(),
        bounds.height(),
        frame.radius,
    ));
    (frame, body_path)
}

#[cfg(feature = "rough-svg")]
pub(super) fn advance_rough_geometry(
    geometry: NodeBodyGeometry<'_>,
    metrics: TextMetrics,
    padding: f64,
) {
    let (_, body_path) = prepare_console_geometry(&geometry, metrics, padding);
    let target = RoughGeometryTarget::Query;
    let _ = prepare_node_path(&geometry, &body_path, target);
}
