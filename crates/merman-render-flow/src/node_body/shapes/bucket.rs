//! Flowchart v2 bucket shape.

use super::super::{NodeBodyGeometry, NodeBodySvg, escape_attr};
use crate::node_body::closed_path_d_from_points as path_from_points;
#[cfg(feature = "rough-svg")]
use crate::node_body::prepare_node_path;
use crate::shape_geometry::details::BucketGeometry;
#[cfg(feature = "rough-svg")]
use merman_render_core::rough_svg::paths::RoughGeometryTarget;
use merman_render_core::{
    number_format::canonical_number as fmt, svg_output::SvgOutput, text::TextMetrics,
};
use std::fmt::Write as _;

fn bucket_points(w: f64, top_y: f64, bottom_y: f64, bottom_w: f64, rim_ry: f64) -> Vec<(f64, f64)> {
    const ARC_SEGMENTS: usize = 12;

    let mut points = vec![(-w / 2.0, top_y), (-bottom_w / 2.0, bottom_y)];
    for step in 1..=ARC_SEGMENTS {
        // The SVG arc travels from the left rim to the right rim with sweep=0. In the
        // y-down coordinate system this is the lower half of the ellipse, so sample the
        // angle from PI down to zero to keep x monotonic and avoid a self-folding polygon.
        let angle = std::f64::consts::PI - std::f64::consts::PI * step as f64 / ARC_SEGMENTS as f64;
        points.push((
            bottom_w / 2.0 * angle.cos(),
            bottom_y + rim_ry * angle.sin(),
        ));
    }
    points.push((w / 2.0, top_y));
    for step in 1..=ARC_SEGMENTS {
        let angle = std::f64::consts::PI * step as f64 / ARC_SEGMENTS as f64;
        points.push((w / 2.0 * angle.cos(), top_y - rim_ry * angle.sin()));
    }
    points
}
pub(super) fn render_bucket(
    out: &mut impl SvgOutput,
    mut svg: NodeBodySvg<'_>,
    metrics: TextMetrics,
    padding: f64,
    accent: &str,
) -> f64 {
    let (frame, hand_drawn_body) = prepare_bucket_geometry(&svg.geometry, metrics, padding);
    let BucketGeometry {
        width: w,
        ry: rim_ry,
        top: top_y,
        bottom: bottom_y,
    } = frame;
    let bottom_w = frame.bottom_width();
    let mut body = String::new();
    let _ = write!(
        &mut body,
        "M{},{} L{},{} A {} {} 0 0 0 {},{} L{},{} A {} {} 0 0 0 {},{} Z",
        fmt(-w / 2.0),
        fmt(top_y),
        fmt(-bottom_w / 2.0),
        fmt(bottom_y),
        fmt(bottom_w / 2.0),
        fmt(rim_ry),
        fmt(bottom_w / 2.0),
        fmt(bottom_y),
        fmt(w / 2.0),
        fmt(top_y),
        fmt(w / 2.0),
        fmt(rim_ry),
        fmt(-w / 2.0),
        fmt(top_y),
    );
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
        if let Some((fill_d, stroke_d)) = svg.hand_drawn_path_pair(&hand_drawn_body) {
            svg.write_hand_drawn_path_pair(out, &hand_drawn_body, &fill_d, &stroke_d, 4.0);
        } else {
            let _ = write!(
                out,
                r#"<path d="{}" style="{}"/>"#,
                escape_attr(&body),
                escape_attr(&svg.grouped_child_style()),
            );
        }
    } else {
        let _ = write!(
            out,
            r#"<path d="{}" style="{}"/>"#,
            escape_attr(&body),
            escape_attr(svg.style),
        );
    }

    let _ = write!(
        out,
        r#"<ellipse cx="0" cy="{}" rx="{}" ry="{}" style="fill:none;stroke:{};stroke-width:1px"/>"#,
        fmt(top_y),
        fmt(w / 2.0),
        fmt(rim_ry),
        escape_attr(accent),
    );
    out.push_str("</g>");

    frame.label_y()
}

fn prepare_bucket_geometry(
    geometry: &NodeBodyGeometry<'_>,
    metrics: TextMetrics,
    padding: f64,
) -> (BucketGeometry, String) {
    let frame = BucketGeometry::new(
        (geometry.width, geometry.height).into(),
        (metrics.width, metrics.height).into(),
        padding,
    );
    let hand_drawn_body = path_from_points(&bucket_points(
        frame.width,
        frame.top,
        frame.bottom,
        frame.bottom_width(),
        frame.ry,
    ));
    (frame, hand_drawn_body)
}

#[cfg(feature = "rough-svg")]
pub(super) fn advance_rough_geometry(
    geometry: NodeBodyGeometry<'_>,
    metrics: TextMetrics,
    padding: f64,
) {
    let (_, hand_drawn_body) = prepare_bucket_geometry(&geometry, metrics, padding);
    let target = RoughGeometryTarget::Query;
    let _ = prepare_node_path(&geometry, &hand_drawn_body, target);
}

#[cfg(test)]
mod tests {
    use super::bucket_points;

    #[test]
    fn hand_drawn_bucket_points_follow_both_rims_without_backtracking() {
        let points = bucket_points(100.0, -30.0, 30.0, 72.0, 8.0);

        assert_eq!(points.len(), 27);
        assert_eq!(points[0], (-50.0, -30.0));
        assert_eq!(points[1], (-36.0, 30.0));
        assert_eq!(points[13], (36.0, 30.0));
        assert_eq!(points[14], (50.0, -30.0));
        assert_eq!(points[26], (-50.0, -30.0));

        assert!(points[1..=13].windows(2).all(|pair| pair[0].0 <= pair[1].0));
        assert!(
            points[14..=26]
                .windows(2)
                .all(|pair| pair[0].0 >= pair[1].0)
        );
    }
}
