use super::super::metrics::{
    ARCHITECTURE_CREATE_TEXT_DEFAULT_WRAP_WIDTH_PX, ARCHITECTURE_SERVICE_LABEL_BOTTOM_EXTENSION_PX,
    architecture_create_text_middle_bbox_y_range_px,
};
use merman_model::families::architecture::{ArchitectureDiagramModel, ArchitectureEdgeModel};
use merman_render_core::svg_css::{scoped_svg_id, scoped_svg_url};
use merman_render_core::text::TextMeasurer;
use merman_render_core::theme_svg::marker::{CanonicalMarkerSpec, PositionedMarker};
use merman_render_core::xml::is_xml_1_0_char;
use merman_render_core::{Bounds, LayoutPoint, Result, resources::OperationWorkMeter};
use merman_theme_contract::v2::EdgeStyle;
use std::borrow::Cow;

#[cfg(feature = "layout-shoal")]
mod canonical;

use super::super::labels::{
    SvgLine, svg_line_formatted_bbox_width_px, svg_line_plain_text, svg_lines_have_visible_text,
    svg_service_title_bounds, wrap_svg_words_to_lines,
};
#[cfg(feature = "layout-shoal")]
use super::ArchitectureCanonicalSvg;
use super::ArchitectureEmitCheckpoints;
use super::geometry::{arrow_shift, bounds_from_rect, extend_bounds, is_arch_dir_x, is_arch_dir_y};
use super::labels::write_svg_text_lines;
use super::settings::ArchitectureRenderSettings;
use super::viewport::ArchitectureViewport;
use super::{SvgDiagramId, SvgOutput, escape_attr_into, fmt, fmt_into, fmt_string};
use crate::architecture::ArchitectureDiagramLayout;

pub(super) struct ArchitectureEdgeRenderContext<'a, 'work, O: SvgOutput> {
    pub(super) out: &'a mut O,
    pub(super) diagram_id: SvgDiagramId<'a>,
    pub(super) layout: &'a ArchitectureDiagramLayout,
    #[cfg(feature = "layout-shoal")]
    pub(super) shoal: Option<ArchitectureShoalPaint<'a>>,
    pub(super) model: &'a ArchitectureDiagramModel,
    pub(super) node_xy: &'a rustc_hash::FxHashMap<&'a str, (f64, f64)>,
    pub(super) settings: &'a ArchitectureRenderSettings,
    pub(super) binding: &'a super::super::ArchitectureCssBinding,
    pub(super) native: Option<&'a super::super::ArchitectureNativeStyle>,
    pub(super) text_measurer: &'a dyn TextMeasurer,
    pub(super) viewport: &'a mut ArchitectureViewport<'work>,
    pub(super) junction_bounds: &'a rustc_hash::FxHashMap<&'a str, Bounds>,
    pub(super) checkpoints: ArchitectureEmitCheckpoints<'a>,
}

#[cfg(feature = "layout-shoal")]
pub(super) struct ArchitectureShoalPaint<'a> {
    pub(super) geometry: &'a dyn ArchitectureCanonicalSvg,
    pub(super) operation: &'a merman_model::runtime::OperationContext,
    pub(super) seed: f64,
    pub(super) hand_drawn: bool,
    pub(super) caption_fill: Cow<'a, str>,
}

struct ArchitectureEdgeLabelPlan<'a> {
    lines: Cow<'a, [SvgLine]>,
    bounds: Bounds,
    dominant_baseline: &'static str,
    transform: String,
    #[cfg(feature = "layout-shoal")]
    backplate: Option<ArchitectureCaptionPlate>,
}

#[cfg(feature = "layout-shoal")]
#[derive(Clone, Copy)]
struct ArchitectureCaptionPlate {
    bounds: kurbo::Rect,
    origin: kurbo::Vec2,
}

#[derive(Clone, Copy)]
struct ArchitectureEdgePoints {
    start_x: f64,
    start_y: f64,
    mid_x: f64,
    mid_y: f64,
    end_x: f64,
    end_y: f64,
}

struct ArchitectureArrowPoints {
    left: String,
    right: String,
    top: String,
    bottom: String,
}

impl ArchitectureArrowPoints {
    fn new(arrow_size: f64) -> Self {
        let s = fmt_string(arrow_size);
        let hs = fmt_string(arrow_size / 2.0);
        Self {
            left: format!("{s},{hs} 0,{s} 0,0"),
            right: format!("0,{hs} {s},0 {s},{s}"),
            top: format!("0,0 {s},0 {hs},{s}"),
            bottom: format!("{hs},0 {s},{s} 0,{s}"),
        }
    }

    fn get(&self, dir: char) -> &str {
        match dir {
            'L' => self.left.as_str(),
            'R' => self.right.as_str(),
            'T' => self.top.as_str(),
            'B' => self.bottom.as_str(),
            _ => self.right.as_str(),
        }
    }
}

#[derive(Clone, Copy)]
enum ArchitectureEdgeRoute<'a> {
    Straight,
    Curved,
    Orthogonal { first: (f64, f64), last: (f64, f64) },
    Segments,
    Loop(&'a [LayoutPoint]),
}

impl ArchitectureEdgeRoute<'_> {
    fn resolve(
        edge: &ArchitectureEdgeModel,
        points: ArchitectureEdgePoints,
        style: Option<EdgeStyle>,
    ) -> Self {
        match style {
            Some(EdgeStyle::Straight) => Self::Straight,
            Some(EdgeStyle::Curved) => Self::Curved,
            Some(EdgeStyle::Orthogonal) => {
                let (first, last) = match (is_arch_dir_x(edge.lhs_dir), is_arch_dir_x(edge.rhs_dir))
                {
                    (true, true) => {
                        let x = (points.start_x + points.end_x) / 2.0;
                        ((x, points.start_y), (x, points.end_y))
                    }
                    (false, false) => {
                        let y = (points.start_y + points.end_y) / 2.0;
                        ((points.start_x, y), (points.end_x, y))
                    }
                    (true, false) => {
                        let bend = (points.end_x, points.start_y);
                        (bend, bend)
                    }
                    (false, true) => {
                        let bend = (points.start_x, points.end_y);
                        (bend, bend)
                    }
                };
                Self::Orthogonal { first, last }
            }
            Some(EdgeStyle::Sketch) | None => Self::Segments,
        }
    }

    fn arrow_neighbors(self, points: ArchitectureEdgePoints) -> ((f64, f64), (f64, f64)) {
        match self {
            Self::Straight => (
                (points.end_x, points.end_y),
                (points.start_x, points.start_y),
            ),
            Self::Orthogonal { first, last } => (first, last),
            Self::Curved | Self::Segments => {
                ((points.mid_x, points.mid_y), (points.mid_x, points.mid_y))
            }
            Self::Loop(knots) => {
                let (first, last) = (&knots[0], &knots[knots.len() - 1]);
                ((first.x, first.y), (last.x, last.y))
            }
        }
    }
}

#[derive(Clone, Copy)]
enum ArchitectureArrowTransform {
    Translate {
        x: f64,
        y: f64,
    },
    TranslateRotate {
        x: f64,
        y: f64,
        angle: f64,
        cx: f64,
        cy: f64,
    },
}

struct ArchitectureArrowGeometry<'a> {
    points: &'a str,
    transform: ArchitectureArrowTransform,
    bounds: Bounds,
    classic_port_bounds: Option<Bounds>,
}

enum EdgeArrows<'a> {
    Classic([Option<ArchitectureArrowGeometry<'a>>; 2]),
    Native(CanonicalMarkerSpec, [Option<PositionedMarker>; 2]),
}

impl EdgeArrows<'_> {
    fn write(
        self,
        out: &mut impl SvgOutput,
        viewport: &mut ArchitectureViewport<'_>,
        diagram_id: SvgDiagramId<'_>,
        color: &str,
        defined: &mut bool,
    ) -> merman_render_core::Result<()> {
        const MARKER: &str = "architecture-arrow";
        match self {
            Self::Classic(arrows) => {
                for arrow in arrows.into_iter().flatten() {
                    write_architecture_arrow_polygon(out, &arrow);
                    viewport.include(arrow.bounds, 0.0)?;
                    if let (Some(content), Some(port)) =
                        (viewport.classic_bounds(), arrow.classic_port_bounds)
                    {
                        extend_bounds(content, port);
                    }
                }
            }
            Self::Native(spec, arrows) => {
                for arrow in arrows.into_iter().flatten() {
                    if !*defined {
                        out.push_str("<defs>");
                        spec.write_definition(out, scoped_svg_id(diagram_id, MARKER), color)?;
                        out.push_str("</defs>");
                        *defined = true;
                    }
                    arrow.write_reference(out, scoped_svg_url(diagram_id, MARKER))?;
                    if let Some(bounds) = arrow.bounds() {
                        viewport.include(bounds, 0.0)?;
                    }
                }
            }
        }
        Ok(())
    }
}

struct ArchitectureEdgeSvgId<'a> {
    diagram: SvgDiagramId<'a>,
    prefix: &'a str,
    occurrence: usize,
}

fn write_edge_id_prefix(prefix: &mut String, from: &str, to: &str) -> Result<()> {
    prefix.clear();
    prefix
        .try_reserve(from.len().saturating_add(to.len()).saturating_add(3))
        .map_err(super::super::group_frames::allocation_failed)?;
    prefix.push_str("L_");
    prefix.extend(from.chars().filter(|&ch| is_xml_1_0_char(ch)));
    prefix.push('_');
    prefix.extend(to.chars().filter(|&ch| is_xml_1_0_char(ch)));
    Ok(())
}

impl ArchitectureEdgeSvgId<'_> {
    fn write(&self, out: &mut impl SvgOutput) {
        let _ = write!(out, "{}-", self.diagram);
        escape_attr_into(out, self.prefix);
        let _ = write!(out, "_{}", self.occurrence);
    }
}

fn write_architecture_edge_path(
    out: &mut impl SvgOutput,
    id: ArchitectureEdgeSvgId<'_>,
    points: ArchitectureEdgePoints,
    route: ArchitectureEdgeRoute<'_>,
) {
    out.push_str(r#"<path d="M "#);
    fmt_into(out, points.start_x);
    out.push(',');
    fmt_into(out, points.start_y);
    match route {
        ArchitectureEdgeRoute::Straight => out.push_str(" L"),
        ArchitectureEdgeRoute::Curved => {
            let _ = write!(out, " Q{},{} ", fmt(points.mid_x), fmt(points.mid_y));
        }
        ArchitectureEdgeRoute::Orthogonal { first, last } => {
            let _ = write!(
                out,
                " L{},{} L{},{} L",
                fmt(first.0),
                fmt(first.1),
                fmt(last.0),
                fmt(last.1)
            );
        }
        ArchitectureEdgeRoute::Segments => {
            out.push_str(" L ");
            fmt_into(out, points.mid_x);
            out.push(',');
            fmt_into(out, points.mid_y);
            out.push_str(" L");
        }
        ArchitectureEdgeRoute::Loop(knots) => {
            for knot in knots {
                let _ = write!(out, " L{},{}", fmt(knot.x), fmt(knot.y));
            }
            out.push_str(" L");
        }
    }
    fmt_into(out, points.end_x);
    out.push(',');
    fmt_into(out, points.end_y);
    out.push_str(r#" " class="edge" id=""#);
    id.write(out);
    out.push('"');
    out.push_str("/>");
}

fn write_architecture_arrow_transform(
    out: &mut impl SvgOutput,
    transform: ArchitectureArrowTransform,
) {
    match transform {
        ArchitectureArrowTransform::Translate { x, y } => {
            out.push_str("translate(");
            fmt_into(out, x);
            out.push(',');
            fmt_into(out, y);
            out.push(')');
        }
        ArchitectureArrowTransform::TranslateRotate {
            x,
            y,
            angle,
            cx,
            cy,
        } => {
            out.push_str("translate(");
            fmt_into(out, x);
            out.push(',');
            fmt_into(out, y);
            out.push_str(") rotate(");
            fmt_into(out, angle);
            out.push(',');
            fmt_into(out, cx);
            out.push(',');
            fmt_into(out, cy);
            out.push(')');
        }
    }
}

fn write_architecture_arrow_polygon(
    out: &mut impl SvgOutput,
    arrow: &ArchitectureArrowGeometry<'_>,
) {
    out.push_str(r#"<polygon points=""#);
    out.push_str(arrow.points);
    out.push_str(r#"" transform=""#);
    write_architecture_arrow_transform(out, arrow.transform);
    out.push_str(r#"" class="arrow"/>"#);
}

fn architecture_dir_unit(dir: char) -> (f64, f64) {
    match dir {
        'L' => (1.0, 0.0),
        'R' => (-1.0, 0.0),
        'T' => (0.0, 1.0),
        'B' => (0.0, -1.0),
        _ => (1.0, 0.0),
    }
}

fn native_arrows(
    marker: CanonicalMarkerSpec,
    points: &mut ArchitectureEdgePoints,
    route: &mut ArchitectureEdgeRoute<'_>,
    edge: &ArchitectureEdgeModel,
) -> [Option<PositionedMarker>; 2] {
    if edge.lhs_into != Some(true) && edge.rhs_into != Some(true) {
        return [None, None];
    }
    let start = (points.start_x, points.start_y);
    let end = (points.end_x, points.end_y);
    match route {
        ArchitectureEdgeRoute::Orthogonal { first, last } => {
            if *first == start {
                *first = *last;
            }
            if *last == end {
                *last = *first;
            }
        }
        ArchitectureEdgeRoute::Curved | ArchitectureEdgeRoute::Segments => {
            let mid = (points.mid_x, points.mid_y);
            if mid == start || mid == end {
                points.mid_x = start.0.midpoint(end.0);
                points.mid_y = start.1.midpoint(end.1);
            }
        }
        ArchitectureEdgeRoute::Straight | ArchitectureEdgeRoute::Loop(_) => {}
    }
    let (start_lead, end_lead) = route.arrow_neighbors(*points);
    let trim = marker.routing().trim;
    let place = |at: (f64, f64), lead: (f64, f64), into, side| {
        if into != Some(true) {
            return (None, at);
        }
        let distance = (at.0 - lead.0).hypot(at.1 - lead.1);
        let (ux, uy) = architecture_dir_unit(side);
        let marker_lead = if distance > 0.0 {
            lead
        } else {
            (at.0 - ux, at.1 - uy)
        };
        let placed = marker.at_contact(at.into(), marker_lead.into());
        let trimmed = if distance > 0.0 {
            let fraction = (trim / distance).min(0.5);
            (
                at.0 + (lead.0 - at.0) * fraction,
                at.1 + (lead.1 - at.1) * fraction,
            )
        } else {
            at
        };
        (placed, trimmed)
    };
    let (lhs, (start_x, start_y)) = place(start, start_lead, edge.lhs_into, edge.lhs_dir);
    let (rhs, (end_x, end_y)) = place(end, end_lead, edge.rhs_into, edge.rhs_dir);
    *points = ArchitectureEdgePoints {
        start_x,
        start_y,
        end_x,
        end_y,
        ..*points
    };
    [lhs, rhs]
}

fn architecture_arrow_geometry<'a>(
    dir: char,
    anchor_x: f64,
    anchor_y: f64,
    adjacent_x: f64,
    adjacent_y: f64,
    arrow_size: f64,
    arrow_points: &'a ArchitectureArrowPoints,
) -> ArchitectureArrowGeometry<'a> {
    let half_arrow_size = arrow_size / 2.0;
    let dx = anchor_x - adjacent_x;
    let dy = anchor_y - adjacent_y;
    let len = (dx * dx + dy * dy).sqrt();
    let (ux, uy) = if len > 1e-6 {
        (dx / len, dy / len)
    } else {
        architecture_dir_unit(dir)
    };

    let port_x_shift = if is_arch_dir_x(dir) {
        arrow_shift(dir, anchor_x, arrow_size)
    } else {
        anchor_x - half_arrow_size
    };
    let port_y_shift = if is_arch_dir_y(dir) {
        arrow_shift(dir, anchor_y, arrow_size)
    } else {
        anchor_y - half_arrow_size
    };

    if ux.abs() < 1e-6 || uy.abs() < 1e-6 {
        return ArchitectureArrowGeometry {
            points: arrow_points.get(dir),
            transform: ArchitectureArrowTransform::Translate {
                x: port_x_shift,
                y: port_y_shift,
            },
            bounds: bounds_from_rect(port_x_shift, port_y_shift, arrow_size, arrow_size),
            classic_port_bounds: None,
        };
    }

    // Mermaid positions Architecture arrows as standalone polygons rather than SVG markers.
    // Rotate that polygon by the actual final segment, so diagonal crosslinks point along the
    // edge instead of only following the requested port side.
    let tip_x = anchor_x + 2.0 * ux;
    let tip_y = anchor_y + 2.0 * uy;
    let base_x = tip_x - arrow_size * ux;
    let base_y = tip_y - arrow_size * uy;
    let perp_x = -uy * half_arrow_size;
    let perp_y = ux * half_arrow_size;
    let p0 = (base_x + perp_x, base_y + perp_y);
    let p1 = (base_x - perp_x, base_y - perp_y);
    let p2 = (tip_x, tip_y);
    let exact_bounds = Bounds {
        min_x: p0.0.min(p1.0).min(p2.0),
        min_y: p0.1.min(p1.1).min(p2.1),
        max_x: p0.0.max(p1.0).max(p2.0),
        max_y: p0.1.max(p1.1).max(p2.1),
    };
    let angle = (-ux).atan2(uy).to_degrees();

    ArchitectureArrowGeometry {
        points: arrow_points.get('T'),
        transform: ArchitectureArrowTransform::TranslateRotate {
            x: tip_x - half_arrow_size,
            y: tip_y - arrow_size,
            angle,
            cx: half_arrow_size,
            cy: arrow_size,
        },
        bounds: exact_bounds,
        classic_port_bounds: Some(bounds_from_rect(
            port_x_shift,
            port_y_shift,
            arrow_size,
            arrow_size,
        )),
    }
}

fn architecture_edge_segment_bounds(points: ArchitectureEdgePoints) -> Bounds {
    Bounds {
        min_x: points.start_x.min(points.mid_x).min(points.end_x),
        min_y: points.start_y.min(points.mid_y).min(points.end_y),
        max_x: points.start_x.max(points.mid_x).max(points.end_x),
        max_y: points.start_y.max(points.mid_y).max(points.end_y),
    }
}

fn architecture_edge_label_plan(
    edge: &ArchitectureEdgeModel,
    points: ArchitectureEdgePoints,
    settings: &ArchitectureRenderSettings,
    text_measurer: &dyn TextMeasurer,
    classic: bool,
    work_meter: &OperationWorkMeter,
) -> Result<Option<ArchitectureEdgeLabelPlan<'static>>> {
    let Some(label) = edge
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    else {
        return Ok(None);
    };
    let self_loop = edge.lhs_id == edge.rhs_id;
    let axis = match (
        self_loop,
        is_arch_dir_x(edge.lhs_dir),
        is_arch_dir_x(edge.rhs_dir),
    ) {
        (true, _, _) | (_, true, true) => "X",
        (_, false, false) => "Y",
        _ => "XY",
    };

    let wrap_width = match (self_loop, axis) {
        (true, _) => ARCHITECTURE_CREATE_TEXT_DEFAULT_WRAP_WIDTH_PX,
        (_, "X") => (points.start_x - points.end_x).abs(),
        (_, "Y") => (points.start_y - points.end_y).abs() / 1.5,
        _ => (points.start_x - points.end_x).abs() / 2.0,
    };
    let wrap_width = if wrap_width.is_finite() && wrap_width > 0.0 {
        wrap_width
    } else {
        ARCHITECTURE_CREATE_TEXT_DEFAULT_WRAP_WIDTH_PX
    };
    let lines = wrap_svg_words_to_lines(
        label,
        wrap_width,
        text_measurer,
        &settings.text_style,
        |bytes| work_meter.charge_emit_work(bytes),
    )?;

    if self_loop {
        work_meter.charge_emit_work(label.len().saturating_mul(4))?;
        let bounds = svg_service_title_bounds(&lines, text_measurer, &settings.text_style)
            .unwrap_or_else(|| bounds_from_rect(0.0, 0.0, 0.0, 0.0));
        return Ok(Some(ArchitectureEdgeLabelPlan {
            lines: Cow::Owned(lines),
            bounds: Bounds {
                min_x: points.mid_x + bounds.min_x,
                min_y: points.mid_y + bounds.min_y,
                max_x: points.mid_x + bounds.max_x,
                max_y: points.mid_y + bounds.max_y,
            },
            dominant_baseline: "middle",
            transform: format!(r#"translate({}, {})"#, fmt(points.mid_x), fmt(points.mid_y)),
            #[cfg(feature = "layout-shoal")]
            backplate: None,
        }));
    }

    let mut bbox_w = 0.0f64;
    let mut first_line_text = None;
    let line_count = lines.len().max(1);
    let (bbox_y_min, bbox_y_max) =
        if svg_lines_have_visible_text(&lines, settings.text_style.font_size) {
            for line in &lines {
                let s = svg_line_plain_text(line);
                bbox_w = bbox_w.max(svg_line_formatted_bbox_width_px(
                    line,
                    text_measurer,
                    &settings.text_style,
                ));
                first_line_text.get_or_insert(s);
            }
            let (top, first_line_bottom) = architecture_create_text_middle_bbox_y_range_px(
                first_line_text.as_deref().unwrap_or(label),
                &settings.text_style,
                1,
                text_measurer,
            );
            (
                top,
                first_line_bottom + settings.text_style.font_size * (line_count - 1) as f64 * 1.1,
            )
        } else {
            (0.0, 0.0)
        };
    let bbox_h = bbox_y_max - bbox_y_min;
    let half_bbox_h = bbox_h / 2.0;
    let half_bbox_w = bbox_w / 2.0;

    let (dominant_baseline, transform, bounds) = match axis {
        "Y" => (
            "middle",
            format!(
                r#"translate({}, {}) rotate(-90)"#,
                fmt(points.mid_x),
                fmt(points.mid_y)
            ),
            Bounds {
                min_x: points.mid_x + bbox_y_min,
                min_y: points.mid_y - half_bbox_w,
                max_x: points.mid_x + bbox_y_max,
                max_y: points.mid_y + half_bbox_w,
            },
        ),
        "XY" => {
            let pair = format!("{}{}", edge.lhs_dir, edge.rhs_dir);
            let (xf, yf): (f64, f64) = match pair.as_str() {
                "LT" | "TL" => (1.0, 1.0),
                "BL" | "LB" => (1.0, -1.0),
                "BR" | "RB" => (-1.0, -1.0),
                _ => (-1.0, 1.0),
            };
            let angle = (-xf * yf * 45.0f64).round() as i64;

            // Rotated bbox at 45° (w' == h' == (w+h)*sqrt(2)/2).
            let diag = (bbox_w + bbox_h) * std::f64::consts::FRAC_1_SQRT_2;
            let t2x = xf * diag / 2.0;
            let t2y = yf * diag / 2.0;
            // Mermaid CLI serializes newline characters inside attribute values as XML entities
            // (`&#10;`). Emit those explicitly so our SVG matches the upstream baselines.
            let sep = "&#10;";
            let bounds = if classic {
                Bounds {
                    min_x: points.mid_x - diag / 2.0,
                    min_y: points.mid_y - diag / 2.0,
                    max_x: points.mid_x + diag / 2.0,
                    max_y: points.mid_y + diag / 2.0,
                }
            } else {
                use kurbo::{Affine, Point, Rect, Vec2};

                // The diagonal label uses the default baseline before rotating about its center.
                let top = first_line_text.as_deref().map_or(0.0, |line| {
                    text_measurer
                        .measure_svg_create_text_bbox_y_offset_px(line, &settings.text_style)
                });
                let local = Rect::new(-half_bbox_w, top, half_bbox_w, top + bbox_h);
                let to_world = Affine::translate(Vec2::new(
                    points.mid_x + t2x,
                    points.mid_y - half_bbox_h + t2y,
                )) * Affine::rotate_about(
                    (angle as f64).to_radians(),
                    Point::new(0.0, half_bbox_h),
                );
                let ink = to_world.transform_rect_bbox(local);
                bounds_from_rect(ink.x0, ink.y0, ink.width(), ink.height())
            };

            (
                "auto",
                format!(
                    "translate({}, {}){sep}                translate({}, {}){sep}                rotate({}, 0, {})",
                    fmt(points.mid_x),
                    fmt(points.mid_y - half_bbox_h),
                    fmt(t2x),
                    fmt(t2y),
                    angle,
                    fmt(half_bbox_h),
                    sep = sep
                ),
                bounds,
            )
        }
        _ => (
            "middle",
            format!(r#"translate({}, {})"#, fmt(points.mid_x), fmt(points.mid_y)),
            Bounds {
                min_x: points.mid_x - half_bbox_w,
                min_y: points.mid_y + bbox_y_min,
                max_x: points.mid_x + half_bbox_w,
                max_y: points.mid_y + bbox_y_max,
            },
        ),
    };

    Ok(Some(ArchitectureEdgeLabelPlan {
        lines: Cow::Owned(lines),
        bounds,
        dominant_baseline,
        transform,
        #[cfg(feature = "layout-shoal")]
        backplate: None,
    }))
}

enum ArchitectureShaft<'a> {
    Legacy(ArchitectureEdgePoints, ArchitectureEdgeRoute<'a>),
    #[cfg(feature = "layout-shoal")]
    Shoal(canonical::Shaft<'a>),
}

impl ArchitectureShaft<'_> {
    fn centerline_bounds(&self, classic: bool) -> Bounds {
        use kurbo::{Point, QuadBez, Shape};

        match self {
            Self::Legacy(points, route) => {
                let start = (points.start_x, points.start_y);
                let middle = (points.mid_x, points.mid_y);
                let end = (points.end_x, points.end_y);
                match route {
                    ArchitectureEdgeRoute::Loop(knots) => Bounds::from_points(
                        [start, end]
                            .into_iter()
                            .chain(knots.iter().map(|point| (point.x, point.y))),
                    )
                    .expect("loop route has endpoints"),
                    _ if classic => architecture_edge_segment_bounds(*points),
                    ArchitectureEdgeRoute::Straight => Bounds::from_points([start, end]).unwrap(),
                    ArchitectureEdgeRoute::Orthogonal { first, last } => {
                        Bounds::from_points([start, *first, *last, end]).unwrap()
                    }
                    ArchitectureEdgeRoute::Curved => {
                        let rect =
                            QuadBez::new(Point::from(start), Point::from(middle), Point::from(end))
                                .bounding_box();
                        bounds_from_rect(rect.x0, rect.y0, rect.width(), rect.height())
                    }
                    ArchitectureEdgeRoute::Segments => architecture_edge_segment_bounds(*points),
                }
            }
            #[cfg(feature = "layout-shoal")]
            Self::Shoal(shaft) => shaft.painted.path.bounds.clone(),
        }
    }

    fn write(
        &self,
        out: &mut impl SvgOutput,
        id: ArchitectureEdgeSvgId<'_>,
        #[cfg(feature = "layout-shoal")] points_json: &mut Vec<u8>,
        #[cfg(feature = "layout-shoal")] points_base64: &mut String,
        #[cfg(feature = "layout-shoal")] clip_id: Option<&str>,
    ) -> merman_render_core::Result<()> {
        match self {
            Self::Legacy(points, route) => write_architecture_edge_path(out, id, *points, *route),
            #[cfg(feature = "layout-shoal")]
            Self::Shoal(shaft) => shaft.write(out, id, points_json, points_base64, clip_id)?,
        }
        Ok(())
    }
}

pub(super) fn push_architecture_edges<O: SvgOutput>(
    ctx: &mut ArchitectureEdgeRenderContext<'_, '_, O>,
) -> merman_render_core::Result<()> {
    let checkpoints = ctx.checkpoints;
    checkpoints.checkpoint()?;
    let out = &mut *ctx.out;
    let diagram_id = ctx.diagram_id;
    let layout = ctx.layout;
    let model = ctx.model;
    let node_xy = ctx.node_xy;
    let settings = ctx.settings;
    let text_measurer = ctx.text_measurer;
    let viewport = &mut *ctx.viewport;
    let classic = matches!(viewport, ArchitectureViewport::Classic(_));
    let junction_bounds = ctx.junction_bounds;

    let group_edge_shift = settings.padding_px + 4.0;
    let group_edge_label_bottom_px = ARCHITECTURE_SERVICE_LABEL_BOTTOM_EXTENSION_PX;
    let is_junction = |id: &str| junction_bounds.contains_key(id);

    let edge_points = |edge_idx: usize, edge: &ArchitectureEdgeModel| -> ArchitectureEdgePoints {
        // Prefer layout-provided points: this is where we model Mermaid/Cytoscape edge routing.
        //
        // The layout points represent raw Cytoscape endpoints; Mermaid applies group/junction
        // endpoint shifts later, during SVG emission.
        let (raw_start_x, raw_start_y, mid_x, mid_y, raw_end_x, raw_end_y) = layout
            .edges
            .get(edge_idx)
            .map(|layout_edge| {
                // A present layout edge keeps zero fallbacks for missing polyline points.
                let points = &layout_edge.points;
                let p0 = points.first().map(|p| (p.x, p.y)).unwrap_or((0.0, 0.0));
                let pm = points.get(1).map(|p| (p.x, p.y)).unwrap_or((0.0, 0.0));
                let p2 = points.last().map(|p| (p.x, p.y)).unwrap_or((0.0, 0.0));
                (p0.0, p0.1, pm.0, pm.1, p2.0, p2.1)
            })
            .unwrap_or_else(|| {
                let (sx, sy) = node_xy
                    .get(edge.lhs_id.as_str())
                    .copied()
                    .unwrap_or((0.0, 0.0));
                let (tx, ty) = node_xy
                    .get(edge.rhs_id.as_str())
                    .copied()
                    .unwrap_or((0.0, 0.0));

                let (sx, sy) = match edge.lhs_dir {
                    'L' => (sx, sy + settings.half_icon),
                    'R' => (sx + settings.icon_size_px, sy + settings.half_icon),
                    'T' => (sx + settings.half_icon, sy),
                    'B' => (sx + settings.half_icon, sy + settings.icon_size_px),
                    _ => (sx + settings.half_icon, sy + settings.half_icon),
                };
                let (tx, ty) = match edge.rhs_dir {
                    'L' => (tx, ty + settings.half_icon),
                    'R' => (tx + settings.icon_size_px, ty + settings.half_icon),
                    'T' => (tx + settings.half_icon, ty),
                    'B' => (tx + settings.half_icon, ty + settings.icon_size_px),
                    _ => (tx + settings.half_icon, ty + settings.half_icon),
                };

                let (mx, my) = if (sx - tx).abs() > 1e-6 && (sy - ty).abs() > 1e-6 {
                    // Match upstream Mermaid: choose the bend based on the *source* dir.
                    if is_arch_dir_y(edge.lhs_dir) {
                        (sx, ty)
                    } else {
                        (tx, sy)
                    }
                } else {
                    ((sx + tx) / 2.0, (sy + ty) / 2.0)
                };
                (sx, sy, mx, my, tx, ty)
            });

        let mut start_x = raw_start_x;
        let mut start_y = raw_start_y;
        let mut end_x = raw_end_x;
        let mut end_y = raw_end_y;

        let lhs_group = edge.lhs_group.unwrap_or(false);
        if lhs_group {
            if is_arch_dir_x(edge.lhs_dir) {
                start_x += if edge.lhs_dir == 'L' {
                    -group_edge_shift
                } else {
                    group_edge_shift
                };
            } else {
                start_y += if edge.lhs_dir == 'T' {
                    -group_edge_shift
                } else {
                    group_edge_shift + group_edge_label_bottom_px
                };
            }
        }
        if !lhs_group && is_junction(&edge.lhs_id) {
            if is_arch_dir_x(edge.lhs_dir) {
                start_x += if edge.lhs_dir == 'L' {
                    settings.half_icon
                } else {
                    -settings.half_icon
                };
            } else {
                start_y += if edge.lhs_dir == 'T' {
                    settings.half_icon
                } else {
                    -settings.half_icon
                };
            }
        }

        let rhs_group = edge.rhs_group.unwrap_or(false);
        if rhs_group {
            if is_arch_dir_x(edge.rhs_dir) {
                end_x += if edge.rhs_dir == 'L' {
                    -group_edge_shift
                } else {
                    group_edge_shift
                };
            } else {
                end_y += if edge.rhs_dir == 'T' {
                    -group_edge_shift
                } else {
                    group_edge_shift + group_edge_label_bottom_px
                };
            }
        }
        if !rhs_group && is_junction(&edge.rhs_id) {
            if is_arch_dir_x(edge.rhs_dir) {
                end_x += if edge.rhs_dir == 'L' {
                    settings.half_icon
                } else {
                    -settings.half_icon
                };
            } else {
                end_y += if edge.rhs_dir == 'T' {
                    settings.half_icon
                } else {
                    -settings.half_icon
                };
            }
        }

        ArchitectureEdgePoints {
            start_x,
            start_y,
            mid_x,
            mid_y,
            end_x,
            end_y,
        }
    };

    // Edges (including conservative label bounds).
    if !model.edges.is_empty() {
        let arrow_size = settings.icon_size_px / 6.0;
        let native_marker = ctx.native.and_then(|native| {
            ctx.binding
                .arrow_marker_for_icon(native.marker_style, settings.icon_size_px)
        });
        let arrow_points = native_marker
            .is_none()
            .then(|| ArchitectureArrowPoints::new(arrow_size));
        let mut marker_defined = false;
        let edge_style = ctx.native.map(|native| native.edge_style);
        #[cfg(feature = "layout-shoal")]
        let sketch = ctx
            .shoal
            .as_ref()
            .filter(|shoal| shoal.hand_drawn || edge_style == Some(EdgeStyle::Sketch))
            .map(|shoal| {
                merman_render_core::rough_svg::operation_randomness(
                    shoal.operation,
                    shoal.seed,
                    "render.architecture.roughjs",
                )
            });
        #[cfg(feature = "layout-shoal")]
        let visible_caption_plate = ctx.shoal.as_ref().is_some_and(|shoal| {
            !merman_render_core::svg_output::cutout::is_transparent_paint(&shoal.caption_fill)
        });
        #[cfg(feature = "layout-shoal")]
        let mut paint_scratch = merman_render_core::route_paint::CanonicalPaintScratch::default();
        #[cfg(feature = "layout-shoal")]
        let (mut points_json, mut points_base64) = (Vec::new(), String::new());
        #[cfg(feature = "layout-shoal")]
        let title_cutouts = ctx
            .shoal
            .as_ref()
            .map(|shoal| {
                let count = shoal.geometry.group_count();
                checkpoints.work_meter.charge_emit_work(count)?;
                let titles = (0..count).filter_map(|i| {
                    shoal
                        .geometry
                        .struck_heading(i)
                        .as_ref()
                        .map(canonical::ink_rect)
                });
                merman_render_core::svg_output::cutout::CaptionCutouts::new(
                    titles,
                    checkpoints.work_meter,
                )
            })
            .transpose()?;
        let mut occurrences = rustc_hash::FxHashMap::<String, usize>::default();
        let mut prefix = String::new();
        for (edge_idx, edge) in model.edges.iter().enumerate() {
            checkpoints.work_meter.charge_emit_work(1)?;
            let legacy = || {
                let layout_loop = (edge.lhs_id == edge.rhs_id)
                    .then(|| layout.edges.get(edge_idx))
                    .flatten()
                    .filter(|edge| edge.points.len() >= 4);
                let (mut points, mut route) = if let Some(edge) = layout_loop {
                    let start = &edge.points[0];
                    let end = &edge.points[edge.points.len() - 1];
                    let knots = &edge.points[1..edge.points.len() - 1];
                    let middle = [&knots[(knots.len() - 1) / 2], &knots[knots.len() / 2]];
                    (
                        ArchitectureEdgePoints {
                            start_x: start.x,
                            start_y: start.y,
                            mid_x: middle[0].x.midpoint(middle[1].x),
                            mid_y: middle[0].y.midpoint(middle[1].y),
                            end_x: end.x,
                            end_y: end.y,
                        },
                        ArchitectureEdgeRoute::Loop(knots),
                    )
                } else {
                    let points = edge_points(edge_idx, edge);
                    (
                        points,
                        ArchitectureEdgeRoute::resolve(edge, points, edge_style),
                    )
                };
                let label = architecture_edge_label_plan(
                    edge,
                    points,
                    settings,
                    text_measurer,
                    classic,
                    checkpoints.work_meter,
                )?;
                let arrows = if let Some(marker) = native_marker {
                    EdgeArrows::Native(marker, native_arrows(marker, &mut points, &mut route, edge))
                } else {
                    let ((lhs_x, lhs_y), (rhs_x, rhs_y)) = route.arrow_neighbors(points);
                    EdgeArrows::Classic(arrow_points.as_ref().map_or(
                        [None, None],
                        |arrow_points| {
                            [
                                (edge.lhs_into == Some(true)).then(|| {
                                    architecture_arrow_geometry(
                                        edge.lhs_dir,
                                        points.start_x,
                                        points.start_y,
                                        lhs_x,
                                        lhs_y,
                                        arrow_size,
                                        arrow_points,
                                    )
                                }),
                                (edge.rhs_into == Some(true)).then(|| {
                                    architecture_arrow_geometry(
                                        edge.rhs_dir,
                                        points.end_x,
                                        points.end_y,
                                        rhs_x,
                                        rhs_y,
                                        arrow_size,
                                        arrow_points,
                                    )
                                }),
                            ]
                        },
                    ))
                };
                Ok::<_, merman_render_core::Error>((
                    ArchitectureShaft::Legacy(points, route),
                    arrows,
                    label,
                ))
            };
            #[cfg(feature = "layout-shoal")]
            let (shaft, arrows, label_plan) = if let Some(shoal) = &ctx.shoal {
                let randomness = sketch.as_ref().map(|randomness| {
                    merman_render_core::rough_svg::element_randomness(
                        randomness,
                        "architecture.edge",
                        (edge_idx as u64).to_le_bytes(),
                    )
                });
                let shaft = canonical::Shaft::new(
                    shoal.geometry,
                    layout,
                    edge_idx,
                    checkpoints.work_meter,
                    randomness.as_ref(),
                    &mut paint_scratch,
                )?;
                let arrows = shaft.arrows(native_marker, arrow_points.as_ref());
                let label = shaft.label(shoal.geometry, edge_idx);
                (ArchitectureShaft::Shoal(shaft), arrows, label)
            } else {
                legacy()?
            };
            #[cfg(not(feature = "layout-shoal"))]
            let (shaft, arrows, label_plan) = legacy()?;

            let (from, to) = match &shaft {
                ArchitectureShaft::Legacy(..) => (edge.lhs_id.as_str(), edge.rhs_id.as_str()),
                #[cfg(feature = "layout-shoal")]
                ArchitectureShaft::Shoal(shaft) => {
                    (shaft.edge.from.as_str(), shaft.edge.to.as_str())
                }
            };
            let prefix_len = from.len().saturating_add(to.len()).saturating_add(3);
            checkpoints.work_meter.charge_emit_work(prefix_len)?;
            write_edge_id_prefix(&mut prefix, from, to)?;
            let occurrence = if let Some(count) = occurrences.get_mut(prefix.as_str()) {
                let occurrence = *count;
                *count += 1;
                occurrence
            } else {
                occurrences
                    .try_reserve(1)
                    .map_err(super::super::group_frames::allocation_failed)?;
                0
            };
            let centerline_bounds = shaft.centerline_bounds(classic);

            out.push_str("<g>");
            #[cfg(feature = "layout-shoal")]
            let clip_id = if let ArchitectureShaft::Shoal(shaft) = &shaft {
                let caption = label_plan
                    .as_ref()
                    .and_then(|label| label.backplate)
                    .map(|plate| plate.bounds);
                let centerline = canonical::ink_rect(&centerline_bounds);
                let stroke = settings.edge_stroke_outset;
                let mut title_holes = if let Some(titles) = &title_cutouts {
                    if let Some((_, geometry)) = &shaft.painted.sketch {
                        titles.path_holes(geometry, stroke, checkpoints.work_meter)?
                    } else {
                        titles.shaft_holes(
                            &shaft.painted.path.d,
                            centerline,
                            stroke,
                            kurbo::Vec2::ZERO,
                            checkpoints.work_meter,
                        )?
                    }
                } else {
                    Vec::new()
                };
                let gaps = if title_holes.is_empty() {
                    caption.as_slice()
                } else {
                    title_holes.extend(caption);
                    &title_holes
                };
                (!gaps.is_empty())
                    .then(|| {
                        canonical::write_shaft_cutouts(
                            out,
                            diagram_id,
                            edge_idx,
                            centerline.inflate(stroke, stroke),
                            gaps,
                            checkpoints.work_meter,
                        )
                    })
                    .transpose()?
            } else {
                None
            };
            shaft.write(
                out,
                ArchitectureEdgeSvgId {
                    diagram: diagram_id,
                    prefix: &prefix,
                    occurrence,
                },
                #[cfg(feature = "layout-shoal")]
                &mut points_json,
                #[cfg(feature = "layout-shoal")]
                &mut points_base64,
                #[cfg(feature = "layout-shoal")]
                clip_id.as_deref(),
            )?;
            if occurrence == 0 {
                occurrences.insert(std::mem::take(&mut prefix), 1);
            }
            checkpoints.checkpoint()?;
            viewport.include(centerline_bounds, settings.edge_stroke_outset)?;

            arrows.write(
                out,
                viewport,
                diagram_id,
                &ctx.binding.arrow_color,
                &mut marker_defined,
            )?;

            if let Some(label_plan) = label_plan {
                let _ = write!(
                    out,
                    r#"<g dy="1em" alignment-baseline="middle" dominant-baseline="{baseline}" text-anchor="middle" transform="{transform}""#,
                    baseline = label_plan.dominant_baseline,
                    transform = label_plan.transform.as_str()
                );
                #[cfg(feature = "layout-shoal")]
                if let ArchitectureShaft::Shoal(shaft) = &shaft {
                    super::write_geometry_attrs(out, "edge-label", &shaft.edge.id);
                }
                out.push('>');
                out.push_str("<g>");
                #[cfg(feature = "layout-shoal")]
                let backplate = label_plan.backplate.zip(ctx.shoal.as_ref());
                #[cfg(not(feature = "layout-shoal"))]
                out.push_str(r#"<rect class="background" style="stroke: none"/>"#);
                #[cfg(feature = "layout-shoal")]
                if let Some((plate, shoal)) = backplate {
                    let rect = plate.bounds - plate.origin;
                    let _ = write!(
                        out,
                        r#"<rect class="background" x="{}" y="{}" width="{}" height="{}" fill=""#,
                        fmt(rect.x0),
                        fmt(rect.y0),
                        fmt(rect.width()),
                        fmt(rect.height())
                    );
                    escape_attr_into(out, &shoal.caption_fill);
                    out.push_str(r#"" stroke="none"/>"#);
                    if visible_caption_plate {
                        let bounds = plate.bounds;
                        viewport.include(
                            bounds_from_rect(bounds.x0, bounds.y0, bounds.width(), bounds.height()),
                            0.0,
                        )?;
                    }
                } else {
                    out.push_str(r#"<rect class="background" style="stroke: none"/>"#);
                }
                write_svg_text_lines(out, &label_plan.lines);
                viewport.include(label_plan.bounds, 0.0)?;
                out.push_str("</g></g>");
            }

            out.push_str("</g>");
            out.checkpoint()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::architecture::renderer::with_test_svg_id;
    use merman_model::families::architecture::{ArchitectureDiagramModel, ArchitectureEdgeModel};
    use merman_render_core::text::DeterministicTextMeasurer;
    use merman_render_core::{LayoutEdge, LayoutPoint};
    use std::fmt;
    use std::ops::Range;

    #[derive(Default)]
    struct RejectAtFirstCheckpoint {
        checkpoint_attempts: usize,
        retained: String,
    }

    impl fmt::Write for RejectAtFirstCheckpoint {
        fn write_str(&mut self, value: &str) -> fmt::Result {
            self.retained.push_str(value);
            Ok(())
        }
    }

    impl SvgOutput for RejectAtFirstCheckpoint {
        fn push_str(&mut self, value: &str) {
            self.retained.push_str(value);
        }

        fn push(&mut self, value: char) {
            self.retained.push(value);
        }

        fn len(&self) -> usize {
            self.retained.len()
        }

        fn as_str(&self) -> &str {
            self.retained.as_str()
        }

        fn replace_range(
            &mut self,
            range: Range<usize>,
            replacement: &str,
        ) -> merman_render_core::Result<()> {
            self.retained.replace_range(range, replacement);
            Ok(())
        }

        fn checkpoint(&mut self) -> merman_render_core::Result<()> {
            self.checkpoint_attempts += 1;
            Err(merman_render_core::Error::InvalidModel {
                message: "test SVG sink rejected the first Architecture edge".to_string(),
            })
        }
    }

    fn layout_edge(id: &str) -> LayoutEdge {
        LayoutEdge {
            id: id.to_string(),
            from: "api".to_string(),
            to: "db".to_string(),
            from_cluster: None,
            to_cluster: None,
            points: vec![
                LayoutPoint { x: 0.0, y: 0.0 },
                LayoutPoint { x: 40.0, y: 0.0 },
                LayoutPoint { x: 80.0, y: 0.0 },
            ],
            label: None,
            start_label_left: None,
            start_label_right: None,
            end_label_left: None,
            end_label_right: None,
            start_marker: None,
            end_marker: None,
            stroke_dasharray: None,
        }
    }

    fn render_edge(title: &str) -> ArchitectureEdgeModel {
        ArchitectureEdgeModel {
            lhs_id: "api".to_string(),
            lhs_dir: 'R',
            lhs_into: None,
            lhs_group: None,
            rhs_id: "db".to_string(),
            rhs_dir: 'L',
            rhs_into: None,
            rhs_group: None,
            title: Some(title.to_string()),
        }
    }

    #[test]
    fn architecture_edges_preserve_missing_and_short_layout_point_fallbacks() {
        let mut edge = render_edge("");
        edge.title = None;
        let model = ArchitectureDiagramModel {
            title: None,
            acc_title: None,
            acc_descr: None,
            nodes: Vec::new(),
            groups: Vec::new(),
            edges: vec![edge],
            layout_hints: Vec::new(),
        };
        with_test_svg_id("architecture", |diagram_id, work_meter| {
            let typography =
                crate::architecture::renderer::ArchitectureTypographyThemePlan::resolve(
                    &merman_model::presentation::PresentationConfig::empty_object(),
                    None,
                );
            let mut settings = ArchitectureRenderSettings::from_prepared(&typography, None);
            settings.icon_size_px = 20.0;
            settings.half_icon = 10.0;
            let node_xy =
                rustc_hash::FxHashMap::from_iter([("api", (10.0, 20.0)), ("db", (110.0, 80.0))]);
            let junction_bounds = rustc_hash::FxHashMap::default();
            let measurer = DeterministicTextMeasurer::default();

            for (points, expected_path) in [
                (None, "M 30,30 L 110,30 L110,90 "),
                (Some(Vec::new()), "M 0,0 L 0,0 L0,0 "),
                (Some(vec![(3.0, 5.0)]), "M 3,5 L 0,0 L3,5 "),
                (Some(vec![(3.0, 5.0), (7.0, 11.0)]), "M 3,5 L 7,11 L7,11 "),
                (
                    Some(vec![(3.0, 5.0), (7.0, 11.0), (13.0, 17.0)]),
                    "M 3,5 L 7,11 L13,17 ",
                ),
            ] {
                let layout = ArchitectureDiagramLayout {
                    nodes: Vec::new(),
                    edges: points
                        .into_iter()
                        .map(|points| {
                            let mut edge = layout_edge("edge-0");
                            edge.points = points
                                .into_iter()
                                .map(|(x, y)| LayoutPoint { x, y })
                                .collect();
                            edge
                        })
                        .collect(),
                    cytoscape_service_bounds: Vec::new(),
                    fcose_compound_bounds: Vec::new(),
                    bounds: None,
                };
                let mut viewport = ArchitectureViewport::Classic(None);
                let mut out = String::new();
                let mut ctx = ArchitectureEdgeRenderContext {
                    out: &mut out,
                    diagram_id,
                    layout: &layout,
                    #[cfg(feature = "layout-shoal")]
                    shoal: None,
                    model: &model,
                    node_xy: &node_xy,
                    settings: &settings,
                    binding: typography.css_binding(),
                    native: None,
                    text_measurer: &measurer,
                    viewport: &mut viewport,
                    junction_bounds: &junction_bounds,
                    checkpoints: ArchitectureEmitCheckpoints::new(work_meter),
                };

                push_architecture_edges(&mut ctx).unwrap();

                assert!(
                    out.contains(&format!(r#"<path d="{expected_path}""#)),
                    "{out}"
                );
            }
        });
    }

    #[test]
    fn architecture_edges_stop_after_the_first_svg_sink_failure() {
        let model = ArchitectureDiagramModel {
            title: None,
            acc_title: None,
            acc_descr: None,
            nodes: Vec::new(),
            groups: Vec::new(),
            edges: vec![render_edge("first"), render_edge("second")],
            layout_hints: Vec::new(),
        };
        let layout = ArchitectureDiagramLayout {
            nodes: Vec::new(),
            edges: vec![layout_edge("edge-0"), layout_edge("edge-1")],
            cytoscape_service_bounds: Vec::new(),
            fcose_compound_bounds: Vec::new(),
            bounds: None,
        };
        with_test_svg_id("architecture", |diagram_id, work_meter| {
            let typography =
                crate::architecture::renderer::ArchitectureTypographyThemePlan::resolve(
                    &merman_model::presentation::PresentationConfig::empty_object(),
                    None,
                );
            let settings = ArchitectureRenderSettings::from_prepared(&typography, None);
            let mut node_xy = rustc_hash::FxHashMap::default();
            node_xy.insert("api", (0.0, 0.0));
            node_xy.insert("db", (80.0, 0.0));
            let junction_bounds = rustc_hash::FxHashMap::default();
            let measurer = DeterministicTextMeasurer::default();
            let mut viewport = ArchitectureViewport::Classic(None);
            let mut out = RejectAtFirstCheckpoint::default();
            let mut ctx = ArchitectureEdgeRenderContext {
                out: &mut out,
                diagram_id,
                layout: &layout,
                #[cfg(feature = "layout-shoal")]
                shoal: None,
                model: &model,
                node_xy: &node_xy,
                settings: &settings,
                binding: typography.css_binding(),
                native: None,
                text_measurer: &measurer,
                viewport: &mut viewport,
                junction_bounds: &junction_bounds,
                checkpoints: ArchitectureEmitCheckpoints::new(work_meter),
            };

            let error = push_architecture_edges(&mut ctx)
                .expect_err("the rejecting sink must stop Architecture edge emission");

            assert!(matches!(
                error,
                merman_render_core::Error::InvalidModel { .. }
            ));
            assert_eq!(out.checkpoint_attempts, 1);
            assert_eq!(
                out.retained.matches(r#"class="edge""#).count(),
                1,
                "Architecture must not emit a second edge after the first sink failure"
            );
            assert!(out.retained.contains("first"));
            assert!(!out.retained.contains("second"));
        });
    }

    #[test]
    fn architecture_typed_edges_count_ids_after_xml_character_filtering() {
        let mut first = render_edge("");
        first.lhs_id = "a\0pi".into();
        first.title = None;
        let mut second = first.clone();
        second.lhs_id = "api".into();
        let model = ArchitectureDiagramModel {
            title: None,
            acc_title: None,
            acc_descr: None,
            nodes: Vec::new(),
            groups: Vec::new(),
            edges: vec![first, second],
            layout_hints: Vec::new(),
        };
        let layout = ArchitectureDiagramLayout {
            nodes: Vec::new(),
            edges: vec![layout_edge("edge-0"), layout_edge("edge-1")],
            cytoscape_service_bounds: Vec::new(),
            fcose_compound_bounds: Vec::new(),
            bounds: None,
        };
        with_test_svg_id("architecture", |diagram_id, work_meter| {
            let typography =
                crate::architecture::renderer::ArchitectureTypographyThemePlan::resolve(
                    &merman_model::presentation::PresentationConfig::empty_object(),
                    None,
                );
            let settings = ArchitectureRenderSettings::from_prepared(&typography, None);
            let mut viewport = ArchitectureViewport::Classic(None);
            let mut out = String::new();
            push_architecture_edges(&mut ArchitectureEdgeRenderContext {
                out: &mut out,
                diagram_id,
                layout: &layout,
                #[cfg(feature = "layout-shoal")]
                shoal: None,
                model: &model,
                node_xy: &Default::default(),
                settings: &settings,
                binding: typography.css_binding(),
                native: None,
                text_measurer: &DeterministicTextMeasurer::default(),
                viewport: &mut viewport,
                junction_bounds: &Default::default(),
                checkpoints: ArchitectureEmitCheckpoints::new(work_meter),
            })
            .unwrap();
            for id in ["architecture-L_api_db_0", "architecture-L_api_db_1"] {
                assert_eq!(out.matches(&format!(r#"id="{id}""#)).count(), 1, "{out}");
            }
        });
    }
}
