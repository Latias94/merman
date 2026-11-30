use super::super::UsecaseMarker;
use super::{RELATIONSHIP_DASH, SvgId, SvgOutput, fmt, paint::MarkerPaint, write_marker_paint};
use kurbo::Rect;
use merman_render_core::LayoutPoint;

pub struct UsecasePaintedEdge {
    pub path: String,
    pub rough_centerline: Option<String>,
    pub points: Vec<LayoutPoint>,
    pub markers: [Option<UsecaseMarker>; 2],
    pub paint_bounds: Rect,
    /// Half the effective shaft stroke width used to paint the route.
    pub stroke_radius: f64,
}

pub(super) fn write_marker(
    out: &mut impl SvgOutput,
    diagram_id: SvgId<'_>,
    marker: &UsecaseMarker,
    start: bool,
    index: usize,
    paint: MarkerPaint<'_>,
) -> String {
    let name = marker.name();
    let side = if start { "Start" } else { "End" };
    let id = format!("{diagram_id}_usecase-{name}{side}-shoal-{index}");
    let (width, height) = marker.dimensions();
    let _ = write!(
        out,
        r#"<defs><marker id="{id}" class="marker {name} usecase" refX="{}" refY="{}" markerWidth="{}" markerHeight="{}" markerUnits="userSpaceOnUse" orient="auto" overflow="visible">"#,
        fmt(marker.ref_x),
        fmt(marker.ref_y()),
        fmt(width),
        fmt(height)
    );
    if let Some(radius) = marker.radius() {
        let _ = write!(
            out,
            r#"<circle cx="{}" cy="{}" r="{}""#,
            fmt(radius),
            fmt(radius),
            fmt(radius)
        );
    } else {
        let _ = write!(out, r#"<path d="{}""#, marker.path().to_svg());
    }
    let _ = write!(
        out,
        r#" style="stroke-width:{};stroke-dasharray:0;stroke-linecap:round;stroke-linejoin:round;"#,
        fmt(marker.stroke_width),
    );
    if marker.is_hollow() {
        if let Some(fill) = paint.extension_fill {
            let _ = write!(out, "fill:{fill};");
        } else {
            out.push_str("fill:none;");
        }
    }
    out.push('"');
    write_marker_paint(out, paint.stroke, !marker.is_hollow());
    out.push_str("/>");
    if marker.is_open()
        && let Some(width) = paint.solid_stem_width
    {
        // The final dash can end up to one dash length from the open tip.
        let gap = f64::from(RELATIONSHIP_DASH);
        let end = marker.ref_x + if start { gap } else { -gap };
        let _ = write!(
            out,
            r#"<path d="M{} {}H{}" style="fill:none;stroke-width:{};stroke-dasharray:none""#,
            fmt(marker.ref_x),
            fmt(marker.ref_y()),
            fmt(end),
            fmt(width),
        );
        write_marker_paint(out, paint.stroke, false);
        out.push_str("/>");
    }
    out.push_str("</marker></defs>");
    format!("url(#{id})")
}
