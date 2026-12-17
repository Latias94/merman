//! Flowchart v2 note shape.

#[cfg(feature = "rough-svg")]
use crate::node_body::prepare_node_path;
#[cfg(feature = "rough-svg")]
use merman_render_core::rough_svg::{
    RoughRectSpec, paths::RoughGeometryTarget, roughjs_paths_for_rect, roughjs_rect_operations,
};
use merman_render_core::{
    mermaid_style::visit_parsed_style_declarations, number_format::canonical_number as fmt,
    svg_output::SvgOutput,
};

use super::super::{NodeBodyGeometry, NodeBodySvg, escape_attr, write_hand_drawn_hachure};

pub(super) fn write(
    out: &mut impl SvgOutput,
    mut svg: NodeBodySvg<'_>,
    note_fill: &str,
    note_stroke: &str,
) {
    let (w, h, x, y) = note_geometry(&svg.geometry);

    let outline = note_outline(w, h, x, y);
    if let Some((fill_d, stroke_d)) = svg.hand_drawn_path_pair(&outline) {
        let _ = write!(
            out,
            r#"<g class="basic label-container outer-path" style="{}">"#,
            escape_attr(svg.hand_drawn_group_style())
        );
        let (mut fill, mut stroke) = (note_fill, note_stroke);
        if svg.rough_backing.is_some() {
            visit_parsed_style_declarations(svg.style, |decl| match decl.property() {
                "fill" => fill = svg.fill_color,
                "stroke" => stroke = svg.stroke_color,
                _ => {}
            });
        }
        write_hand_drawn_hachure(
            out,
            &outline,
            &fill_d,
            4.0,
            (fill, stroke),
            svg.rough_backing,
        );
        let _ = write!(
            out,
            r#"<path d="{}" stroke="{}" stroke-width="{}" fill="none" stroke-dasharray="{}"/></g>"#,
            escape_attr(&stroke_d),
            escape_attr(stroke),
            fmt(svg.geometry.stroke_width as f64),
            escape_attr(svg.geometry.stroke_dasharray),
        );
    } else if svg.geometry.hand_drawn {
        let _ = write!(
            out,
            r#"<rect class="basic label-container outer-path" style="{}" x="{}" y="{}" width="{}" height="{}" fill="{}" stroke="{}" stroke-width="{}"/>"#,
            escape_attr(svg.style),
            fmt(x),
            fmt(y),
            fmt(w),
            fmt(h),
            escape_attr(note_fill),
            escape_attr(note_stroke),
            fmt(svg.geometry.stroke_width as f64),
        );
    } else {
        #[cfg(not(feature = "rough-svg"))]
        let paths = Some((outline.clone(), outline));
        #[cfg(feature = "rough-svg")]
        let paths = svg.timed_rough(|geometry| {
            roughjs_paths_for_rect(RoughRectSpec {
                x,
                y,
                w,
                h,
                stroke_width: geometry.stroke_width,
                work_meter: geometry.work_meter,
                phase: merman_model::OperationPhase::Emit,
                randomness: geometry.randomness,
            })
        });
        if let Some((fill_d, stroke_d)) = paths {
            let styles = svg.path_layer_styles();
            let _ = write!(
                out,
                r#"<g class="basic label-container outer-path"{}>"#,
                styles.group_attr()
            );
            styles.write(
                out,
                (&fill_d, note_fill),
                (&stroke_d, note_stroke),
                (
                    f64::from(svg.geometry.stroke_width),
                    svg.geometry.stroke_dasharray,
                ),
                false,
            );
            out.push_str("</g>");
        } else {
            // Fallback: basic rect.
            let _ = write!(
                out,
                r#"<rect class="basic label-container outer-path" style="{}" x="{}" y="{}" width="{}" height="{}"/>"#,
                escape_attr(svg.style),
                fmt(x),
                fmt(y),
                fmt(w),
                fmt(h)
            );
        }
    }
}

fn note_geometry(geometry: &NodeBodyGeometry<'_>) -> (f64, f64, f64, f64) {
    let w = geometry.width.max(1.0);
    let h = geometry.height.max(1.0);
    let x = -w / 2.0;
    let y = -h / 2.0;

    (w, h, x, y)
}

fn note_outline(w: f64, h: f64, x: f64, y: f64) -> String {
    format!("M{x} {y} H{} V{} H{x} Z", x + w, y + h)
}

#[cfg(feature = "rough-svg")]
pub(super) fn advance_rough_geometry(geometry: NodeBodyGeometry<'_>) {
    let (w, h, x, y) = note_geometry(&geometry);
    if geometry.hand_drawn {
        let path = note_outline(w, h, x, y);
        let _ = prepare_node_path(&geometry, &path, RoughGeometryTarget::Query);
    } else {
        let _ = roughjs_rect_operations(RoughRectSpec {
            x,
            y,
            w,
            h,
            stroke_width: geometry.stroke_width,
            work_meter: geometry.work_meter,
            phase: merman_model::OperationPhase::Layout,
            randomness: geometry.randomness,
        });
    }
}
