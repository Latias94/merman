//! Flowchart v2 browser shape.

use super::super::{NodeBodyGeometry, NodeBodySvg, escape_attr};
use super::rounded_rect_points;
use crate::node_body::closed_path_d_from_points as path_from_points;
#[cfg(feature = "rough-svg")]
use crate::node_body::prepare_node_path;
use crate::shape_geometry::details::{BROWSER_ADDRESS_RADIUS, BROWSER_DOT_RADIUS, BandFrame};
#[cfg(feature = "rough-svg")]
use merman_render_core::rough_svg::paths::RoughGeometryTarget;
use merman_render_core::{
    number_format::canonical_number as fmt, svg_output::SvgOutput, text::TextMetrics,
};

pub(super) fn render_browser(
    out: &mut impl SvgOutput,
    mut svg: NodeBodySvg<'_>,
    metrics: TextMetrics,
    padding: f64,
    accent: &str,
) -> f64 {
    let (frame, body_path) = prepare_browser_geometry(&svg.geometry, metrics, padding);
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

    let _ = write!(
        out,
        r#"<line x1="{}" y1="{}" x2="{}" y2="{}" style="stroke:{};stroke-width:1px"/>"#,
        fmt(bounds.x0),
        fmt(frame.divider_y()),
        fmt(bounds.x1),
        fmt(frame.divider_y()),
        escape_attr(accent),
    );
    for [x, y] in frame.browser_dots() {
        let _ = write!(
            out,
            r#"<circle cx="{}" cy="{}" r="{}" style="fill:{};stroke:none"/>"#,
            fmt(x),
            fmt(y),
            fmt(BROWSER_DOT_RADIUS),
            escape_attr(accent),
        );
    }
    let [x, y, width, height] = frame.address();
    let _ = write!(
        out,
        r#"<rect class="browser-address-bar" x="{}" y="{}" width="{}" height="{}" rx="{}" ry="{}" style="fill:none;stroke:{};stroke-width:1px;opacity:0.6"/>"#,
        fmt(x),
        fmt(y),
        fmt(width),
        fmt(height),
        fmt(BROWSER_ADDRESS_RADIUS),
        fmt(BROWSER_ADDRESS_RADIUS),
        escape_attr(accent),
    );
    out.push_str("</g>");

    frame.label_y()
}

fn prepare_browser_geometry(
    geometry: &NodeBodyGeometry<'_>,
    metrics: TextMetrics,
    padding: f64,
) -> (BandFrame, String) {
    let frame = BandFrame::new(
        (geometry.width, geometry.height).into(),
        (metrics.width, metrics.height).into(),
        padding,
        true,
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
    let (_, body_path) = prepare_browser_geometry(&geometry, metrics, padding);
    let target = RoughGeometryTarget::Query;
    let _ = prepare_node_path(&geometry, &body_path, target);
}
