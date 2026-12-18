//! Child SVG for the Flowchart divided rectangle and shaded process.

use crate::node_body::closed_path_d_from_points;
#[cfg(feature = "rough-svg")]
use crate::node_body::prepare_node_path;
#[cfg(feature = "rough-svg")]
use merman_render_core::rough_svg::paths::{
    RoughGeometryTarget, roughjs_paths_for_polygon, roughjs_prepare_paths_for_polygon,
};
use merman_render_core::svg_output::SvgOutput;

use super::{NodeBodyGeometry, NodeBodySvg, escape_attr, write_raw_filled_stroked_path};

/// The divided rectangle and shaded process, both drawn from the layout bounds.
#[derive(Clone, Copy)]
pub enum RectangleWithDivider {
    Divided { authored_padding: f64, neo: bool },
    Shaded,
}

impl RectangleWithDivider {
    fn prepare(
        self,
        geometry: &NodeBodyGeometry<'_>,
        label_dx: &mut f64,
        label_dy: &mut f64,
    ) -> ([(f64, f64); 7], String) {
        let points = self.points(geometry.width, geometry.height, label_dx, label_dy);
        let path = closed_path_d_from_points(&points);
        (points, path)
    }

    pub(crate) fn points(
        self,
        width: f64,
        height: f64,
        label_dx: &mut f64,
        label_dy: &mut f64,
    ) -> [(f64, f64); 7] {
        let out_w = width.max(1.0);
        let out_h = height.max(1.0);
        match self {
            Self::Divided {
                authored_padding,
                neo,
            } => {
                // Mermaid's rendered bbox is 1.2 times the polygon's base height.
                let h = out_h / 1.2;
                let rect_offset = h * 0.2;
                let x = -out_w / 2.0;
                let y = -h / 2.0 - rect_offset / 2.0;

                // The label transform retains the authored padding when Neo uses fixed padding.
                let shape_padding = if neo { 16.0 } else { authored_padding };
                let padding_delta = (authored_padding - shape_padding) / 2.0;
                *label_dx = padding_delta;
                *label_dy = padding_delta + rect_offset / 2.0;

                [
                    (x, y + rect_offset),
                    (-x, y + rect_offset),
                    (-x, -y),
                    (x, -y),
                    (x, y),
                    (-x, y),
                    (-x, y + rect_offset),
                ]
            }
            Self::Shaded => {
                // The outer bbox includes an extra 8px on each side of Mermaid's base width.
                let w = (out_w - 16.0).max(1.0);
                let x = -out_w / 2.0 + 8.0;
                let y = -out_h / 2.0;
                *label_dx = 4.0;

                [
                    (x, y),
                    (x + w + 8.0, y),
                    (x + w + 8.0, y + out_h),
                    (x - 8.0, y + out_h),
                    (x - 8.0, y),
                    (x, y),
                    (x, y + out_h),
                ]
            }
        }
    }

    /// Writes the complete body and updates the existing label's placement.
    pub fn write(
        self,
        out: &mut impl SvgOutput,
        mut body: NodeBodySvg<'_>,
        label_dx: &mut f64,
        label_dy: &mut f64,
    ) {
        let (_points, path) = self.prepare(&body.geometry, label_dx, label_dy);
        if let Some((fill_d, stroke_d)) = body.hand_drawn_path_pair(&path) {
            let _ = write!(
                out,
                r#"<g class="basic label-container outer-path" style="{}">"#,
                escape_attr(body.hand_drawn_group_style()),
            );
            body.write_hand_drawn_path_pair(out, &path, &fill_d, &stroke_d, 4.0);
            out.push_str("</g>");
            return;
        }
        if body.geometry.hand_drawn {
            match self {
                Self::Divided { .. } => {
                    let _ = write!(
                        out,
                        r#"<path d="{}" class="basic label-container outer-path" style="{}"/>"#,
                        escape_attr(&path),
                        escape_attr(body.style),
                    );
                }
                Self::Shaded => {
                    let _ = write!(out, r#"<g class="basic label-container outer-path">"#);
                    write_raw_filled_stroked_path(out, &path, &body);
                    out.push_str("</g>");
                }
            }
            return;
        }

        #[cfg(feature = "rough-svg")]
        let (fill_d, stroke_d) = body
            .timed_rough(|geometry| {
                roughjs_paths_for_polygon(
                    &_points,
                    geometry.stroke_width,
                    geometry.work_meter,
                    geometry.randomness,
                )
            })
            .unwrap_or_else(|| (path.clone(), path));
        #[cfg(not(feature = "rough-svg"))]
        let (fill_d, stroke_d) = (path.clone(), path);

        let styles = body.path_layer_styles();
        if matches!(self, Self::Shaded) && body.rough_backing.is_none() {
            out.push_str(r#"<g class="basic label-container outer-path" style="">"#);
        } else {
            let _ = write!(
                out,
                r#"<g class="basic label-container outer-path"{}>"#,
                styles.group_attr()
            );
        }
        body.write_solid_path_layers(out, (&fill_d, &stroke_d), &styles, true);
        out.push_str("</g>");
    }

    /// Advances the layout-phase Rough stream and updates the existing label's placement.
    #[cfg(feature = "rough-svg")]
    pub fn advance_rough_geometry(
        self,
        geometry: NodeBodyGeometry<'_>,
        label_dx: &mut f64,
        label_dy: &mut f64,
    ) {
        let (points, path) = self.prepare(&geometry, label_dx, label_dy);
        let target = RoughGeometryTarget::Query;
        let _ = if geometry.hand_drawn {
            prepare_node_path(&geometry, &path, target)
        } else {
            roughjs_prepare_paths_for_polygon(
                target,
                &points,
                geometry.stroke_width,
                geometry.work_meter,
                geometry.randomness,
            )
        };
    }
}
