//! Flowchart v2 subroutine shape.

#[cfg(feature = "rough-svg")]
use merman_render_core::rough_svg::{
    ops_to_svg_path_d,
    paths::{
        RoughGeometryTarget, RoughPathPair, prepare_hachure_rect,
        roughjs_prepare_hand_drawn_line_path,
    },
};
use std::fmt::Write as _;

use merman_render_core::{number_format::canonical_number as fmt_display, svg_output::SvgOutput};

#[cfg(feature = "rough-svg")]
use super::{NodeBodyGeometry, escape_attr};
use super::{NodeBodySvg, OptionalStyleAttr};

use crate::classic_geometry::{FRAME_WIDTH, inner_width};
#[cfg(feature = "rough-svg")]
const HAND_DRAWN_FILL_WEIGHT: f32 = 1.5;
#[cfg(feature = "rough-svg")]
const HAND_DRAWN_HACHURE_GAP: f32 = 1.5;
#[cfg(feature = "rough-svg")]
const HAND_DRAWN_ROUGHNESS: f32 = 0.7;

pub fn write_subroutine(
    out: &mut impl SvgOutput,
    #[cfg_attr(not(feature = "rough-svg"), allow(unused_mut))] mut body: NodeBodySvg<'_>,
) {
    let total_w = body.geometry.width.max(1.0);
    let h = body.geometry.height.max(1.0);
    #[cfg(feature = "rough-svg")]
    if body.geometry.hand_drawn
        && let Some(((fill, outline), side_strokes)) = body.timed_rough(|geometry| {
            let target = RoughGeometryTarget::Svg;
            let frame = geometry.write_rough_paths(prepare_frame(geometry, target, total_w, h)?)?;
            let sides = prepare_side_strokes(geometry, target, total_w, h)?;
            Some((frame, sides))
        })
    {
        let _ = write!(
            out,
            r#"<g class="basic label-container" style="{}">"#,
            escape_attr(body.hand_drawn_group_style()),
        );
        let frame = super::rectangle_backing(&body, total_w, h);
        body.write_hachure(out, &frame, &fill, f64::from(HAND_DRAWN_FILL_WEIGHT));
        write_outline(out, &body, &outline);
        if body.rough_backing.is_none() {
            out.push_str("</g>");
        }
        // Mermaid generates the left rule first, then inserts the right rule ahead of it.
        for stroke in side_strokes.iter().rev() {
            out.push_str("<g>");
            #[cfg(feature = "layout-shoal-flat")]
            let d = if body.geometry.compact_rough() {
                merman_render_core::rough_svg::ops_to_compact_svg_path_d(stroke)
            } else {
                ops_to_svg_path_d(stroke)
            };
            #[cfg(not(feature = "layout-shoal-flat"))]
            let d = ops_to_svg_path_d(stroke);
            write_outline(out, &body, &d);
            out.push_str("</g>");
        }
        if body.rough_backing.is_some() {
            out.push_str("</g>");
        }
        return;
    }

    let w = inner_width(total_w);

    let pts = [
        (0.0, 0.0),
        (w, 0.0),
        (w, -h),
        (0.0, -h),
        (0.0, 0.0),
        (-FRAME_WIDTH, 0.0),
        (w + FRAME_WIDTH, 0.0),
        (w + FRAME_WIDTH, -h),
        (-FRAME_WIDTH, -h),
        (-FRAME_WIDTH, 0.0),
    ];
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
        fmt_display(-w / 2.0),
        fmt_display(h / 2.0),
        OptionalStyleAttr(body.style)
    );
}

#[cfg(feature = "canonical-edge-paint")]
pub(super) fn silhouette(width: f64, height: f64, hand_drawn: bool) -> kurbo::Rect {
    let width = if hand_drawn {
        width.max(1.0)
    } else {
        inner_width(width) + 2.0 * FRAME_WIDTH
    };
    kurbo::Rect::from_center_size((0.0, 0.0), (width, height.max(1.0)))
}

#[cfg(feature = "rough-svg")]
fn write_outline(out: &mut impl SvgOutput, body: &NodeBodySvg<'_>, path: &str) {
    let _ = write!(
        out,
        r#"<path d="{}" stroke="{}" stroke-width="{}" fill="none" stroke-dasharray="{}"/>"#,
        escape_attr(path),
        escape_attr(body.stroke_color),
        body.geometry.stroke_width,
        escape_attr(body.geometry.stroke_dasharray),
    );
}

#[cfg(feature = "rough-svg")]
pub fn advance_subroutine(geometry: NodeBodyGeometry<'_>) {
    if geometry.hand_drawn {
        let width = geometry.width.max(1.0);
        let height = geometry.height.max(1.0);
        let target = RoughGeometryTarget::Query;
        if prepare_frame(&geometry, target, width, height).is_some() {
            let _ = prepare_side_strokes(&geometry, target, width, height);
        }
    }
}

#[cfg(feature = "rough-svg")]
fn prepare_frame(
    geometry: &NodeBodyGeometry<'_>,
    target: RoughGeometryTarget,
    width: f64,
    height: f64,
) -> Option<RoughPathPair> {
    prepare_hachure_rect(
        target,
        [-width / 2.0, -height / 2.0, width, height],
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
}

#[cfg(feature = "rough-svg")]
fn prepare_side_strokes(
    geometry: &NodeBodyGeometry<'_>,
    target: RoughGeometryTarget,
    width: f64,
    height: f64,
) -> Option<[roughr::core::OpSet<f64>; 2]> {
    let inset = width / 2.0 - FRAME_WIDTH;
    let side = |x| {
        roughjs_prepare_hand_drawn_line_path(
            target,
            (x, -height / 2.0),
            (x, height / 2.0),
            geometry.stroke_width,
            geometry.stroke_dasharray,
            geometry.work_meter,
            geometry.randomness,
        )
    };
    Some([side(-inset)?, side(inset)?])
}
