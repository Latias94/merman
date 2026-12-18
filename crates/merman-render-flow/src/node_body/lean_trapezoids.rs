//! Flowchart v2 lean and trapezoid polygon shapes.

#[cfg(feature = "rough-svg")]
use crate::node_body::closed_path_d_from_points as path_from_points;
#[cfg(feature = "rough-svg")]
use merman_render_core::rough_svg::paths::{RoughGeometryTarget, prepare_hachure_svg_path};
use std::fmt::Write as _;

use merman_render_core::{number_format::canonical_number as fmt_display, svg_output::SvgOutput};

#[cfg(feature = "rough-svg")]
use super::{NodeBodyGeometry, escape_attr};
use super::{NodeBodySvg, OptionalStyleAttr};

#[cfg(feature = "rough-svg")]
const FLOWCHART_POLYGON_HAND_DRAWN_ROUGHNESS: f32 = 0.7;
#[cfg(feature = "rough-svg")]
const FLOWCHART_POLYGON_HAND_DRAWN_FILL_WEIGHT: f32 = 1.5;
#[cfg(feature = "rough-svg")]
const FLOWCHART_POLYGON_HAND_DRAWN_HACHURE_GAP: f32 = 1.5;

pub fn write_lean(
    out: &mut impl SvgOutput,
    #[cfg_attr(not(feature = "rough-svg"), allow(unused_mut))] mut body: NodeBodySvg<'_>,
    pts: &[(f64, f64); 4],
    tx: f64,
    ty: f64,
) {
    #[cfg(feature = "rough-svg")]
    if body.geometry.hand_drawn {
        let path_data = path_from_points(pts);
        if let Some((fill_d, stroke_d)) = body.timed_rough(|geometry| {
            prepare_hachure_svg_path(
                RoughGeometryTarget::Svg,
                &path_data,
                geometry.stroke_width,
                geometry.stroke_dasharray,
                geometry.hachure(
                    FLOWCHART_POLYGON_HAND_DRAWN_FILL_WEIGHT,
                    FLOWCHART_POLYGON_HAND_DRAWN_HACHURE_GAP,
                    FLOWCHART_POLYGON_HAND_DRAWN_ROUGHNESS,
                ),
                geometry.work_meter,
                geometry.randomness,
            )
            .and_then(|paths| geometry.write_rough_paths(paths))
        }) {
            let _ = write!(
                out,
                r#"<g transform="translate({},{})" style="{}">"#,
                fmt_display(tx),
                fmt_display(ty),
                escape_attr(body.hand_drawn_group_style()),
            );
            body.write_hand_drawn_path_pair(
                out,
                &path_data,
                &fill_d,
                &stroke_d,
                f64::from(FLOWCHART_POLYGON_HAND_DRAWN_FILL_WEIGHT),
            );
            out.push_str("</g>");
            return;
        }
    }

    let mut points_attr = String::new();
    for (idx, (px, py)) in pts.iter().copied().enumerate() {
        if idx > 0 {
            points_attr.push(' ');
        }
        let _ = write!(&mut points_attr, "{},{}", fmt_display(px), fmt_display(py));
    }
    let _ = write!(
        out,
        r#"<polygon points="{}" class="label-container" transform="translate({},{})"{} />"#,
        points_attr,
        fmt_display(tx),
        fmt_display(ty),
        OptionalStyleAttr(body.style)
    );
}

/// Advances the rough stream for the caller's hand-drawn lean or trapezoid geometry.
#[cfg(feature = "rough-svg")]
pub fn advance_lean_hand_drawn(geometry: NodeBodyGeometry<'_>, points: &[(f64, f64); 4]) {
    let path = path_from_points(points);
    let _ = prepare_hachure_svg_path(
        RoughGeometryTarget::Query,
        &path,
        geometry.stroke_width,
        geometry.stroke_dasharray,
        geometry.hachure(
            FLOWCHART_POLYGON_HAND_DRAWN_FILL_WEIGHT,
            FLOWCHART_POLYGON_HAND_DRAWN_HACHURE_GAP,
            FLOWCHART_POLYGON_HAND_DRAWN_ROUGHNESS,
        ),
        geometry.work_meter,
        geometry.randomness,
    );
}
