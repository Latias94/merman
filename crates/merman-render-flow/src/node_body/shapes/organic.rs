//! Mermaid 11.16 bang and cloud path renderers.

#[cfg(feature = "rough-svg")]
use merman_render_core::rough_svg::paths::{RoughGeometryTarget, prepare_hachure_svg_path};
use std::fmt::Write as _;

#[cfg(feature = "canonical-edge-paint")]
use kurbo::{Affine, BezPath, Size};
use merman_render_core::{number_format::canonical_number as fmt, svg_output::SvgOutput};

use crate::shapes::{OrganicShapeGeometry, RelativeArc, bang_geometry, cloud_geometry};

#[cfg(feature = "rough-svg")]
use super::super::NodeBodyGeometry;
use super::super::{NodeBodySvg, escape_attr};

#[cfg(feature = "rough-svg")]
const HAND_DRAWN_ROUGHNESS: f32 = 0.7;
#[cfg(feature = "rough-svg")]
const HAND_DRAWN_FILL_WEIGHT: f32 = 1.5;
#[cfg(feature = "rough-svg")]
const HAND_DRAWN_HACHURE_GAP: f32 = 1.5;

fn path_data(arcs: &[RelativeArc]) -> String {
    let mut path = String::from("M0 0\n");
    for arc in arcs {
        let _ = writeln!(
            path,
            "a{},{} {} {},{} {},{}",
            fmt(arc.rx),
            fmt(arc.ry),
            fmt(arc.x_axis_rotation_deg),
            u8::from(arc.large_arc),
            u8::from(arc.sweep),
            fmt(arc.dx),
            fmt(arc.dy),
        );
    }
    path.push_str("H0 V0 Z");
    path
}

#[cfg(feature = "canonical-edge-paint")]
pub(in crate::node_body) fn organic_silhouette(
    cloud: bool,
    label_size: Size,
    padding: f64,
) -> Option<BezPath> {
    let geometry = organic_geometry(cloud, label_size, padding);
    let outline = BezPath::from_svg(&path_data(&geometry.arcs)).ok()?;
    Some(Affine::translate((geometry.translate_x, geometry.translate_y)) * outline)
}

pub(super) fn render_organic_shape(
    out: &mut impl SvgOutput,
    #[cfg_attr(not(feature = "rough-svg"), allow(unused_mut))] mut svg: NodeBodySvg<'_>,
    geometry: &OrganicShapeGeometry,
) {
    let path = path_data(&geometry.arcs);
    #[cfg(feature = "rough-svg")]
    if svg.geometry.hand_drawn
        && let Some((fill_d, stroke_d)) = svg.timed_rough(|geometry| {
            prepare_hachure_svg_path(
                RoughGeometryTarget::Svg,
                &path,
                geometry.stroke_width,
                geometry.stroke_dasharray,
                geometry.hachure(
                    HAND_DRAWN_FILL_WEIGHT,
                    HAND_DRAWN_HACHURE_GAP,
                    HAND_DRAWN_ROUGHNESS,
                ),
                geometry.work_meter,
                geometry.randomness,
            )
            .and_then(|paths| geometry.write_rough_paths(paths))
        })
    {
        let _ = write!(
            out,
            r#"<g class="basic label-container" style="{}" transform="translate({},{})">"#,
            escape_attr(svg.hand_drawn_group_style()),
            fmt(geometry.translate_x),
            fmt(geometry.translate_y),
        );
        svg.write_hand_drawn_path_pair(
            out,
            &path,
            &fill_d,
            &stroke_d,
            f64::from(HAND_DRAWN_FILL_WEIGHT),
        );
        out.push_str("</g>");
        return;
    }

    let _ = write!(
        out,
        r#"<path class="basic label-container" style="{}" d="{}" transform="translate({},{})"/>"#,
        escape_attr(svg.style),
        escape_attr(&path),
        fmt(geometry.translate_x),
        fmt(geometry.translate_y),
    );
}

#[cfg(feature = "rough-svg")]
pub(super) fn advance_rough_geometry(
    geometry: NodeBodyGeometry<'_>,
    cloud: bool,
    label_size: kurbo::Size,
    padding: f64,
) {
    if !geometry.hand_drawn {
        return;
    }
    let outline = organic_geometry(cloud, label_size, padding);
    let path = path_data(&outline.arcs);
    let _ = prepare_hachure_svg_path(
        RoughGeometryTarget::Query,
        &path,
        geometry.stroke_width,
        geometry.stroke_dasharray,
        geometry.hachure(
            HAND_DRAWN_FILL_WEIGHT,
            HAND_DRAWN_HACHURE_GAP,
            HAND_DRAWN_ROUGHNESS,
        ),
        geometry.work_meter,
        geometry.randomness,
    );
}

pub(super) fn organic_geometry(
    cloud: bool,
    label_size: kurbo::Size,
    padding: f64,
) -> OrganicShapeGeometry {
    if cloud {
        cloud_geometry(label_size.width, label_size.height, padding)
    } else {
        bang_geometry(label_size.width, label_size.height, padding)
    }
}
