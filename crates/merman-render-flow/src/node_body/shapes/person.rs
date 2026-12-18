//! Flowchart v2 person shape.

use crate::node_body::closed_path_d_from_points as path_from_points;
#[cfg(feature = "rough-svg")]
use crate::node_body::prepare_node_path;
use kurbo::Size;
#[cfg(feature = "canonical-edge-paint")]
use kurbo::{BezPath, Circle, Rect, Shape};
#[cfg(feature = "rough-svg")]
use merman_render_core::rough_svg::paths::RoughGeometryTarget;

#[cfg(feature = "rough-svg")]
use super::super::circle_backing;
use super::super::{NodeBodyGeometry, NodeBodySvg, escape_attr};
use super::rounded_rect_points;
use merman_render_core::{
    number_format::canonical_number as fmt, svg_output::SvgOutput, text::TextMetrics,
};

pub(super) fn render_person(
    out: &mut impl SvgOutput,
    mut svg: NodeBodySvg<'_>,
    metrics: TextMetrics,
    padding: f64,
) -> f64 {
    let person = PersonGeometry::new(&svg.geometry, metrics, padding);
    let PersonGeometry {
        w,
        head_radius,
        body_height,
        body_radius,
        body_top,
        head_center_y,
    } = person;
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
        let body_path = person.rough_body_path();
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
        #[cfg(feature = "rough-svg")]
        if let Some((fill_d, stroke_d)) = svg.timed_rough(|geometry| {
            geometry
                .rough_circle(
                    RoughGeometryTarget::Svg,
                    head_radius * 2.0,
                    geometry.stroke_width,
                    0.7,
                )
                .and_then(|paths| geometry.write_rough_paths(paths))
        }) {
            let _ = write!(
                out,
                r#"<g transform="translate(0,{})">"#,
                fmt(head_center_y),
            );
            let outline = circle_backing(&svg, head_radius);
            svg.write_hand_drawn_path_pair(out, &outline, &fill_d, &stroke_d, 4.0);
            out.push_str("</g>");
        } else {
            let _ = write!(
                out,
                r#"<circle cx="0" cy="{}" r="{}" style="{}"/>"#,
                fmt(head_center_y),
                fmt(head_radius),
                escape_attr(&svg.grouped_child_style()),
            );
        }
    } else {
        let _ = write!(
            out,
            r#"<rect x="{}" y="{}" width="{}" height="{}" rx="{}" ry="{}" style="{}"/><circle cx="0" cy="{}" r="{}" style="{}"/>"#,
            fmt(-w / 2.0),
            fmt(body_top),
            fmt(w),
            fmt(body_height),
            fmt(body_radius),
            fmt(body_radius),
            escape_attr(svg.style),
            fmt(head_center_y),
            fmt(head_radius),
            escape_attr(svg.style),
        );
    }
    out.push_str("</g>");

    body_top + body_height / 2.0
}

#[derive(Clone, Copy)]
pub(crate) struct PersonGeometry {
    pub(crate) w: f64,
    pub(crate) head_radius: f64,
    pub(crate) body_height: f64,
    pub(crate) body_radius: f64,
    pub(crate) body_top: f64,
    pub(crate) head_center_y: f64,
}

impl PersonGeometry {
    fn new(geometry: &NodeBodyGeometry<'_>, metrics: TextMetrics, padding: f64) -> Self {
        Self::from_sizes(
            Size::new(geometry.width, geometry.height),
            Size::new(metrics.width, metrics.height),
            padding,
        )
    }

    pub(crate) fn from_sizes(size: Size, label: Size, padding: f64) -> Self {
        let p = padding.max(0.0);
        let w = (label.width + 2.0 * p).max(size.width.max(0.0)).max(100.0);
        let head_radius = (w * 0.23).clamp(16.0, 56.0);
        let overlap = head_radius * 0.27;
        let body_height =
            (label.height + 2.0 * p).max((size.height - (2.0 * head_radius - overlap)).max(0.0));
        let body_radius = (w * 0.177).min(body_height * 0.45);
        let total_height = body_height + 2.0 * head_radius - overlap;
        let top = -total_height / 2.0;
        Self {
            w,
            head_radius,
            body_height,
            body_radius,
            body_top: top + 2.0 * head_radius - overlap,
            head_center_y: top + head_radius,
        }
    }

    fn rough_body_path(&self) -> String {
        path_from_points(&rounded_rect_points(
            -self.w / 2.0,
            self.body_top,
            self.w,
            self.body_height,
            self.body_radius,
        ))
    }

    #[cfg(feature = "canonical-edge-paint")]
    pub(in crate::node_body) fn silhouette(&self, hand_drawn: bool) -> Option<BezPath> {
        let mut path = if hand_drawn {
            BezPath::from_svg(&self.rough_body_path()).ok()?
        } else {
            Rect::from_origin_size((-self.w / 2.0, self.body_top), (self.w, self.body_height))
                .to_rounded_rect(self.body_radius)
                .to_path(0.05)
        };
        // Both contours wind in the same direction, so the shadow fills their union.
        path.extend(Circle::new((0.0, self.head_center_y), self.head_radius).path_elements(0.05));
        Some(path)
    }
}

#[cfg(feature = "rough-svg")]
pub(super) fn advance_rough_geometry(
    geometry: NodeBodyGeometry<'_>,
    metrics: TextMetrics,
    padding: f64,
) {
    let person = PersonGeometry::new(&geometry, metrics, padding);
    let target = RoughGeometryTarget::Query;
    let _ = prepare_node_path(&geometry, &person.rough_body_path(), target);
    let _ = geometry.rough_circle(target, person.head_radius * 2.0, geometry.stroke_width, 0.7);
}
