use super::{
    C4_FRAMED_FRAME_WIDTH, C4_NEO_FRAMED_LABEL_PADDING_X, C4_NEO_FRAMED_LABEL_PADDING_Y, C4Conf,
    C4ConfigView, C4Look, C4Model, C4NodeShape, c4_cap_radius, c4_node_shape,
    c4_node_shape_input_bytes, c4_person_head_radius, c4_stereotype_text,
    geometry::C4TextRenderPlan, measure_c4_unified_text_with_work, prepare_c4_legacy_text,
};
use super::{
    C4BoundaryLayout, C4DiagramLayout, C4ImageLayout, C4RelLayout, C4ShapeLayout,
    C4TextBlockLayout, boundary_tree::try_vec_with_capacity,
};
use euclid::{
    default::{Point2D, Size2D},
    point2,
};
use merman_model::{
    OperationPhase,
    families::c4::{C4Boundary, C4Relation, C4Shape},
};
use merman_render_core::resources::OperationWorkMeter;
use merman_render_core::text::TextMeasurer;
use merman_render_core::{Bounds, LayoutPoint};
use merman_render_core::{Error, Result};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Debug, Clone, Default)]
struct BoundsData {
    startx: Option<f64>,
    stopx: Option<f64>,
    starty: Option<f64>,
    stopy: Option<f64>,
    width_limit: f64,
}

#[derive(Debug, Clone, Default)]
struct BoundsNext {
    startx: f64,
    stopx: f64,
    starty: f64,
    stopy: f64,
    cnt: usize,
}

#[derive(Debug, Clone, Default)]
struct BoundsState {
    data: BoundsData,
    next: BoundsNext,
}

impl BoundsState {
    fn set_data(&mut self, startx: f64, stopx: f64, starty: f64, stopy: f64) {
        self.next.startx = startx;
        self.data.startx = Some(startx);
        self.next.stopx = stopx;
        self.data.stopx = Some(stopx);
        self.next.starty = starty;
        self.data.starty = Some(starty);
        self.next.stopy = stopy;
        self.data.stopy = Some(stopy);
    }

    fn bump_last_margin(&mut self, margin: f64) {
        if let Some(v) = self.data.stopx.as_mut() {
            *v += margin;
        }
        if let Some(v) = self.data.stopy.as_mut() {
            *v += margin;
        }
    }

    fn update_val_opt(target: &mut Option<f64>, val: f64, fun: fn(f64, f64) -> f64) {
        match target {
            None => *target = Some(val),
            Some(existing) => *existing = fun(val, *existing),
        }
    }

    fn update_val(target: &mut f64, val: f64, fun: fn(f64, f64) -> f64) {
        *target = fun(val, *target);
    }

    fn insert_rect(&mut self, rect: &mut Rect, c4_shape_in_row: f64, conf: &C4Conf) {
        self.next.cnt += 1;

        let startx = if self.next.startx == self.next.stopx {
            self.next.stopx + rect.margin
        } else {
            self.next.stopx + rect.margin * 2.0
        };
        let mut stopx = startx + rect.size.width;
        let starty = self.next.starty + rect.margin * 2.0;
        let mut stopy = starty + rect.size.height;

        if startx >= self.data.width_limit
            || stopx >= self.data.width_limit
            || self.next.cnt as f64 > c4_shape_in_row
        {
            let startx2 = self.next.startx + rect.margin + conf.next_line_padding_x;
            let starty2 = self.next.stopy + rect.margin * 2.0;

            stopx = startx2 + rect.size.width;
            stopy = starty2 + rect.size.height;

            self.next.stopx = stopx;
            self.next.starty = self.next.stopy;
            self.next.stopy = stopy;
            self.next.cnt = 1;

            rect.origin.x = startx2;
            rect.origin.y = starty2;
        } else {
            rect.origin.x = startx;
            rect.origin.y = starty;
        }

        Self::update_val_opt(&mut self.data.startx, rect.origin.x, f64::min);
        Self::update_val_opt(&mut self.data.starty, rect.origin.y, f64::min);
        Self::update_val_opt(&mut self.data.stopx, stopx, f64::max);
        Self::update_val_opt(&mut self.data.stopy, stopy, f64::max);

        Self::update_val(&mut self.next.startx, rect.origin.x, f64::min);
        Self::update_val(&mut self.next.starty, rect.origin.y, f64::min);
        Self::update_val(&mut self.next.stopx, stopx, f64::max);
        Self::update_val(&mut self.next.stopy, stopy, f64::max);
    }
}

#[derive(Debug, Clone)]
struct Rect {
    origin: Point2D<f64>,
    size: Size2D<f64>,
    margin: f64,
}

pub struct C4Measurement<'a> {
    pub typography: &'a super::C4TypographyThemePlan,
    pub conf: &'a C4Conf,
    pub measurer: &'a dyn TextMeasurer,
    pub work: &'a OperationWorkMeter,
}

struct C4LayoutContext<'a> {
    model: &'a C4Model,
    measure: C4Measurement<'a>,
    c4_shape_in_row: f64,
    c4_boundary_in_row: f64,
    tree: &'a super::C4BoundaryTree,
}

struct C4LayoutState {
    boundaries: Vec<Option<C4BoundaryLayout>>,
    shapes: Vec<Option<C4ShapeLayout>>,
    global_max_x: f64,
    global_max_y: f64,
}

impl C4LayoutState {
    fn new(boundary_count: usize, shape_count: usize, conf: &C4Conf) -> Result<Self> {
        let mut boundaries = try_vec_with_capacity(boundary_count)?;
        boundaries.resize_with(boundary_count, || None);
        let mut shapes = try_vec_with_capacity(shape_count)?;
        shapes.resize_with(shape_count, || None);
        Ok(Self {
            boundaries,
            shapes,
            global_max_x: conf.diagram_margin_x,
            global_max_y: conf.diagram_margin_y,
        })
    }
}

fn placed_records<T>(
    slots: Vec<Option<T>>,
    kind: &str,
    work: &OperationWorkMeter,
) -> Result<Vec<T>> {
    let mut records = try_vec_with_capacity(slots.len())?;
    for slot in slots {
        work.checkpoint(OperationPhase::Layout)?;
        records.push(slot.ok_or_else(|| Error::InvalidModel {
            message: format!("c4: missing {kind} layout"),
        })?);
    }
    Ok(records)
}

pub(super) fn has_sprite(v: &Option<Value>) -> bool {
    v.as_ref().is_some_and(|v| match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(_) => true,
        Value::String(s) => !s.trim().is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    })
}

fn intersect_rect_point(rect: &Rect, target: LayoutPoint) -> LayoutPoint {
    // Mermaid's unified shapes and C4 boundaries use the same centre-based intersect.rect.
    // The grid stores top-left coordinates; convert once before finding the ray intersection.
    let center_x = rect.origin.x + rect.size.width / 2.0;
    let center_y = rect.origin.y + rect.size.height / 2.0;
    let dx = target.x - center_x;
    let dy = target.y - center_y;
    let mut half_width = rect.size.width / 2.0;
    let mut half_height = rect.size.height / 2.0;
    let (x, y) = if dy.abs() * half_width > dx.abs() * half_height {
        if dy < 0.0 {
            half_height = -half_height;
        }
        (
            if dy == 0.0 {
                0.0
            } else {
                half_height * dx / dy
            },
            half_height,
        )
    } else {
        if dx < 0.0 {
            half_width = -half_width;
        }
        (
            half_width,
            if dx == 0.0 { 0.0 } else { half_width * dy / dx },
        )
    };
    LayoutPoint {
        x: center_x + x,
        y: center_y + y,
    }
}

fn intersect_cylinder_point(from: &Rect, end_point: LayoutPoint) -> LayoutPoint {
    let mut point = intersect_rect_point(from, end_point.clone());
    let center_x = from.origin.x + from.size.width / 2.0;
    let center_y = from.origin.y + from.size.height / 2.0;
    let x = point.x - center_x;
    let width = from.size.width.max(1.0);
    let rx = width / 2.0;
    let ry = rx / (2.5 + width / 50.0);

    if rx != 0.0
        && (x.abs() < width / 2.0
            || ((x.abs() - width / 2.0).abs() < 1e-12
                && (point.y - center_y).abs() > from.size.height / 2.0 - ry))
    {
        let mut cap = ry * ry * (1.0 - (x * x) / (rx * rx));
        cap = cap.max(0.0).sqrt();
        cap = ry - cap;
        if end_point.y - center_y > 0.0 {
            cap = -cap;
        }
        point.y += cap;
    }

    point
}

fn intersect_horizontal_cylinder_point(from: &Rect, end_point: LayoutPoint) -> LayoutPoint {
    let mut point = intersect_rect_point(from, end_point.clone());
    let center_x = from.origin.x + from.size.width / 2.0;
    let center_y = from.origin.y + from.size.height / 2.0;
    let y = point.y - center_y;
    let half_height = from.size.height / 2.0;
    let ry = half_height;
    let rx = if ry == 0.0 {
        0.0
    } else {
        ry / (2.5 + from.size.height / 50.0)
    };
    if ry != 0.0
        && (y.abs() < half_height
            || (y.abs() - half_height).abs() < 1e-12
                && (point.x - center_x).abs() > from.size.width / 2.0 - rx)
    {
        let mut cap = rx * rx * (1.0 - (y * y) / (ry * ry));
        cap = cap.abs().sqrt();
        cap = rx - cap;
        if end_point.x - center_x > 0.0 {
            cap = -cap;
        }
        point.x += cap;
    }
    point
}

fn cross(a: LayoutPoint, b: LayoutPoint) -> f64 {
    a.x * b.y - a.y * b.x
}

fn line_polygon_intersection(
    origin: LayoutPoint,
    target: LayoutPoint,
    polygon: &[LayoutPoint],
) -> Option<LayoutPoint> {
    let direction = LayoutPoint {
        x: target.x - origin.x,
        y: target.y - origin.y,
    };
    if direction.x.abs() < 1e-12 && direction.y.abs() < 1e-12 {
        return None;
    }

    let mut nearest: Option<(f64, LayoutPoint)> = None;
    for (a, b) in polygon
        .iter()
        .zip(polygon.iter().cycle().skip(1))
        .take(polygon.len())
    {
        let edge = LayoutPoint {
            x: b.x - a.x,
            y: b.y - a.y,
        };
        let origin_to_a = LayoutPoint {
            x: a.x - origin.x,
            y: a.y - origin.y,
        };
        let denominator = cross(direction.clone(), edge.clone());
        if denominator.abs() < 1e-12 {
            continue;
        }
        let t = cross(origin_to_a.clone(), edge) / denominator;
        let u = cross(origin_to_a, direction.clone()) / denominator;
        if !(0.0..=1.0).contains(&u) {
            continue;
        }
        let point = LayoutPoint {
            x: origin.x + direction.x * t,
            y: origin.y + direction.y * t,
        };
        // Mermaid intersects the complete center/target line, then picks the nearest boundary
        // point. A containing boundary can place its target inside the person; in that case
        // the nearest intersection can be opposite the center-to-target direction.
        let distance = (point.x - target.x).hypot(point.y - target.y);
        if nearest.as_ref().is_none_or(|(best, _)| distance < *best) {
            nearest = Some((distance, point));
        }
    }
    nearest.map(|(_, point)| point)
}

fn person_polygon(width: f64, height: f64) -> Vec<LayoutPoint> {
    fn append_arc(
        points: &mut Vec<LayoutPoint>,
        center_x: f64,
        center_y: f64,
        radius: f64,
        count: usize,
        start_deg: f64,
        end_deg: f64,
    ) {
        // Same sampling and coordinate orientation as Mermaid's generateCirclePoints.
        let start = start_deg.to_radians();
        let step = (end_deg.to_radians() - start) / (count - 1) as f64;
        for index in 0..count {
            let angle = start + index as f64 * step;
            points.push(LayoutPoint {
                x: -(center_x + radius * angle.cos()),
                y: -(center_y + radius * angle.sin()),
            });
        }
    }

    let head_radius = (width * 0.23).clamp(16.0, 56.0);
    let overlap = head_radius * 0.27;
    let body_height = (height - 2.0 * head_radius + overlap).max(0.0);
    let body_radius = (width * 0.177).min(body_height * 0.45);
    let top = -height / 2.0;
    let body_top = top + 2.0 * head_radius - overlap;
    let head_center_y = top + head_radius;
    let phi_right_deg = ((body_top - head_center_y) / head_radius)
        .min(1.0)
        .asin()
        .to_degrees();

    // person.ts uses 24 samples for the exposed head and 12 for each body corner.
    let mut points = Vec::with_capacity(72);
    append_arc(
        &mut points,
        0.0,
        -head_center_y,
        head_radius,
        24,
        180.0 + phi_right_deg,
        -phi_right_deg,
    );
    for (center_x, center_y, start, end) in [
        (
            width / 2.0 - body_radius,
            -(body_top + body_radius),
            90.0,
            0.0,
        ),
        (
            width / 2.0 - body_radius,
            -(height / 2.0 - body_radius),
            360.0,
            270.0,
        ),
        (
            -(width / 2.0 - body_radius),
            -(height / 2.0 - body_radius),
            270.0,
            180.0,
        ),
        (
            -(width / 2.0 - body_radius),
            -(body_top + body_radius),
            180.0,
            90.0,
        ),
    ] {
        append_arc(&mut points, center_x, center_y, body_radius, 12, start, end);
    }

    points
}

fn intersect_polygon_point(
    from: &Rect,
    end_point: LayoutPoint,
    polygon: &[LayoutPoint],
) -> LayoutPoint {
    let center = LayoutPoint {
        x: from.origin.x + from.size.width / 2.0,
        y: from.origin.y + from.size.height / 2.0,
    };
    // intersect.polygon aligns the sampled outline's minimum coordinates to the node box.
    // Query in the polygon's coordinates; the person samples need not hit the exact circle top.
    let origin = LayoutPoint {
        x: from.size.width / 2.0
            + polygon
                .iter()
                .map(|point| point.x)
                .fold(f64::INFINITY, f64::min),
        y: from.size.height / 2.0
            + polygon
                .iter()
                .map(|point| point.y)
                .fold(f64::INFINITY, f64::min),
    };
    let target = LayoutPoint {
        x: origin.x + (end_point.x - center.x),
        y: origin.y + (end_point.y - center.y),
    };
    if let Some(point) = line_polygon_intersection(origin.clone(), target, polygon) {
        return LayoutPoint {
            x: center.x + point.x - origin.x,
            y: center.y + point.y - origin.y,
        };
    }
    center
}

fn intersect_framed_point(from: &Rect, end_point: LayoutPoint) -> LayoutPoint {
    // subroutine.ts exposes the inner frame and the outer perimeter to intersect.polygon.
    let inner_width = from.size.width - 16.0;
    let height = from.size.height;
    let polygon = [
        (0.0, 0.0),
        (inner_width, 0.0),
        (inner_width, -height),
        (0.0, -height),
        (0.0, 0.0),
        (-8.0, 0.0),
        (inner_width + 8.0, 0.0),
        (inner_width + 8.0, -height),
        (-8.0, -height),
        (-8.0, 0.0),
    ]
    .map(|(x, y)| LayoutPoint { x, y });
    intersect_polygon_point(from, end_point, &polygon)
}

fn intersect_shape_point(shape: C4NodeShape, from: &Rect, end_point: LayoutPoint) -> LayoutPoint {
    match shape {
        C4NodeShape::Rounded => intersect_rect_point(from, end_point),
        C4NodeShape::Framed => intersect_framed_point(from, end_point),
        C4NodeShape::Person => {
            let polygon = person_polygon(from.size.width, from.size.height);
            intersect_polygon_point(from, end_point, &polygon)
        }
        C4NodeShape::Cylinder => intersect_cylinder_point(from, end_point),
        C4NodeShape::HorizontalCylinder => intersect_horizontal_cylinder_point(from, end_point),
    }
}

#[cfg(feature = "layout-shoal")]
/// Measures a Shoal shape inside a direct-meter handoff that propagates the sticky terminal.
pub fn measure_c4_shape(shape: &C4Shape, ctx: &C4Measurement<'_>) -> C4ShapeLayout {
    measure_c4_shape_precharged(shape, ctx).unwrap_or_else(|_| C4ShapeLayout {
        alias: String::new(),
        parent_boundary: String::new(),
        type_c4_shape: String::new(),
        x: 0.0,
        y: 0.0,
        width: 0.0,
        height: 0.0,
        margin: 0.0,
        image: C4ImageLayout {
            width: 0.0,
            height: 0.0,
            y: 0.0,
        },
        type_block: empty_shape_text(),
        label: empty_shape_text(),
        ty: None,
        techn: None,
        descr: None,
    })
}

#[cfg(feature = "layout-shoal")]
fn empty_shape_text() -> C4TextBlockLayout {
    C4TextBlockLayout {
        text: String::new(),
        y: 0.0,
        width: 0.0,
        height: 0.0,
        line_count: 0,
        render_plan: None,
    }
}

fn measure_c4_shape_precharged(shape: &C4Shape, ctx: &C4Measurement<'_>) -> Result<C4ShapeLayout> {
    ctx.work.checkpoint(OperationPhase::Layout)?;
    let type_c4_shape = shape.type_c4_shape.as_str().to_string();
    let shape_kind = c4_node_shape(shape);
    let look = ctx.conf.look;
    // The 11.17 unified C4 label helper reads the diagram-local `c4.wrap` setting.  The
    // parser's per-object `wrap` field belongs to the legacy boundary/relationship path and
    // is not consulted by the unified shape renderer.
    let text_wrap = ctx.conf.wrap;
    let text_limit_width = match shape_kind {
        // Mermaid's cylinder handlers subtract one padding unit from the requested node
        // width before c4LabelHelper derives its inner wrapping width.
        C4NodeShape::Cylinder => {
            let label_padding = if look.is_neo() {
                24.0
            } else {
                ctx.conf.c4_shape_padding
            };
            (ctx.conf.width - label_padding - ctx.conf.c4_shape_padding * 2.0).max(32.0)
        }
        C4NodeShape::HorizontalCylinder => {
            // `tiltedCylinder` first subtracts half the padding from the target width;
            // the label helper then subtracts the full node padding for its wrap probe.
            let label_padding = if look.is_neo() {
                12.0
            } else {
                ctx.conf.c4_shape_padding / 2.0
            };
            (ctx.conf.width - label_padding - ctx.conf.c4_shape_padding * 2.0).max(32.0)
        }
        _ => (ctx.conf.width - ctx.conf.c4_shape_padding * 2.0).max(32.0),
    };
    let text_conf = ctx
        .typography
        .element_style(&type_c4_shape)
        .expect("C4 preparation binds every model shape type before layout")
        .font
        .measurement_style
        .clone();

    // Unified C4 labels are measured as stacked name/stereotype/description sections.
    // Their CSS font sizes are part of the geometry contract, so measure each section with
    // the same scale that the SVG renderer emits.
    let label_text = shape.label.as_str().to_string();
    let has_label = !label_text.trim().is_empty();
    let label_m = if !has_label {
        None
    } else {
        let mut name_conf = text_conf.clone();
        name_conf.font_weight = Some("bold".to_string());
        Some(measure_c4_unified_text_with_work(
            ctx.measurer,
            &label_text,
            &name_conf,
            text_wrap,
            text_limit_width,
            ctx.work,
        )?)
    };
    let label = C4TextBlockLayout {
        text: label_text,
        y: 0.0,
        width: label_m.as_ref().map_or(0.0, |m| m.metrics.width),
        height: label_m.as_ref().map_or(0.0, |m| m.metrics.height),
        line_count: label_m.as_ref().map_or(0, |m| m.metrics.line_count),
        render_plan: label_m.map(|m| C4TextRenderPlan::Unified(m.render_plan)),
    };

    // Mermaid's unified C4 shape adapter derives the node stereotype exclusively from
    // `typeC4Shape` and the optional technology. A named `$type` argument may remain in the
    // legacy source model, but unlike boundary `type` it is not a node label override.
    let stereotype_text = c4_stereotype_text(shape);
    let mut stereotype_conf = text_conf.clone();
    stereotype_conf.font_size *= 0.75;
    let stereotype_m = measure_c4_unified_text_with_work(
        ctx.measurer,
        &stereotype_text,
        &stereotype_conf,
        text_wrap,
        text_limit_width,
        ctx.work,
    )?;
    let type_block = C4TextBlockLayout {
        text: stereotype_text,
        y: 0.0,
        width: stereotype_m.metrics.width,
        height: stereotype_m.metrics.height,
        line_count: stereotype_m.metrics.line_count,
        render_plan: Some(C4TextRenderPlan::Unified(stereotype_m.render_plan)),
    };

    let descr_block = shape
        .descr
        .as_ref()
        .filter(|text| !text.as_str().is_empty())
        .map(|descr| -> Result<_> {
            let text = descr.as_str().to_string();
            let mut descr_conf = text_conf.clone();
            descr_conf.font_size *= 0.82;
            let measured = measure_c4_unified_text_with_work(
                ctx.measurer,
                &text,
                &descr_conf,
                text_wrap,
                text_limit_width,
                ctx.work,
            )?;
            Ok(C4TextBlockLayout {
                text,
                y: 0.0,
                width: measured.metrics.width,
                height: measured.metrics.height,
                line_count: measured.metrics.line_count,
                render_plan: Some(C4TextRenderPlan::Unified(measured.render_plan)),
            })
        })
        .transpose()?;

    let section_gap = 3.0;
    let has_descr = descr_block.is_some();
    let section_count = usize::from(has_label) + 1 + usize::from(has_descr);
    let content_width = label
        .width
        .max(type_block.width)
        .max(descr_block.as_ref().map(|block| block.width).unwrap_or(0.0));
    let content_height = label.height
        + type_block.height
        + descr_block
            .as_ref()
            .map(|block| block.height)
            .unwrap_or(0.0)
        + section_gap * section_count.saturating_sub(1) as f64;

    // Store section centre positions relative to the top-left layout box. The SVG renderer
    // translates the unified shape to its centre and uses these values to place each label.
    let label_padding_y = match (shape_kind, look) {
        // `section_y` is a per-side offset, while Mermaid's subroutine padding is the total
        // vertical addition to the label bounds.
        (C4NodeShape::Framed, C4Look::Neo) => C4_NEO_FRAMED_LABEL_PADDING_Y / 2.0,
        (C4NodeShape::HorizontalCylinder, C4Look::Neo) => 6.0,
        (C4NodeShape::Cylinder, C4Look::Neo) => 24.0,
        _ => ctx.conf.c4_shape_padding,
    };
    let mut section_y =
        (ctx.conf.height.max(content_height + 2.0 * label_padding_y) - content_height) / 2.0;
    let mut label = label;
    if has_label {
        label.y = section_y + label.height / 2.0;
        section_y += label.height + section_gap;
    }
    let mut type_block = type_block;
    type_block.y = section_y + type_block.height / 2.0;
    section_y += type_block.height + section_gap;
    let mut descr_block = descr_block;
    if let Some(descr) = descr_block.as_mut() {
        descr.y = section_y + descr.height / 2.0;
    }

    let image = C4ImageLayout {
        width: 0.0,
        height: 0.0,
        y: 0.0,
    };
    let padding = ctx.conf.c4_shape_padding;
    let base_width = (content_width + 2.0 * padding).max(ctx.conf.width);
    // Unified shapes receive the configured width as a target, but no legacy minimum
    // height. Their self-sized label bounds determine the vertical extent.
    let base_height = content_height + 2.0 * padding;
    let (width, height) = match shape_kind {
        C4NodeShape::Rounded => (base_width, base_height),
        C4NodeShape::Framed => {
            let label_padding_x = if look.is_neo() {
                C4_NEO_FRAMED_LABEL_PADDING_X
            } else {
                padding
            };
            let label_padding_y = if look.is_neo() {
                C4_NEO_FRAMED_LABEL_PADDING_Y
            } else {
                padding
            };
            (
                (content_width + 2.0 * C4_FRAMED_FRAME_WIDTH + label_padding_x).max(ctx.conf.width),
                content_height + label_padding_y,
            )
        }
        C4NodeShape::Person => {
            let width = base_width.max(100.0);
            let head_radius = c4_person_head_radius(width);
            let overlap = head_radius * 0.27;
            let body_height = base_height;
            (width, body_height + 2.0 * head_radius - overlap)
        }
        C4NodeShape::Cylinder => {
            // The unified cylinder reserves one padding unit around the label, while the
            // legacy `c4.width` remains a lower bound for the full shape.
            let label_padding = if look.is_neo() { 24.0 } else { padding };
            let width = (content_width + label_padding).max(ctx.conf.width).max(1.0);
            let ry = c4_cap_radius(width);
            // `cylinder`'s path extends one cap radius beyond its vertical body on both
            // sides; the legacy grid stores the resulting outer bounding-box height.
            (width, content_height + label_padding + 3.0 * ry)
        }
        C4NodeShape::HorizontalCylinder => {
            // Mermaid's `h-cyl` resolves to `tiltedCylinder`: the requested width is
            // reduced by half-padding for the wrap probe, then the rendered path adds that
            // half-padding and a horizontal cap radius back. Its returned height is the
            // path height itself (the path's vertical capsule is centered by a transform).
            let label_padding = if look.is_neo() { 12.0 } else { padding / 2.0 };
            let inner_width = (ctx.conf.width - label_padding).max(10.0);
            let body_height = content_height + label_padding;
            let rx = c4_cap_radius(body_height);
            let width = inner_width.max(content_width) + rx + label_padding;
            (width, body_height)
        }
    };
    let margin = ctx.conf.c4_shape_margin;

    Ok(C4ShapeLayout {
        alias: shape.alias.clone(),
        parent_boundary: shape.parent_boundary.clone(),
        type_c4_shape,
        x: 0.0,
        y: 0.0,
        width,
        height,
        margin,
        image,
        type_block,
        label,
        ty: None,
        techn: None,
        descr: descr_block,
    })
}

fn layout_c4_shape_array(
    current_bounds: &mut BoundsState,
    shape_indices: &[usize],
    ctx: &C4LayoutContext<'_>,
    state: &mut C4LayoutState,
) -> Result<()> {
    for &idx in shape_indices {
        let source = &ctx.model.shapes[idx];
        let text_bytes = source
            .label
            .as_str()
            .len()
            .saturating_add(source.descr.as_ref().map_or(0, |text| text.as_str().len()))
            .saturating_add(source.techn.as_ref().map_or(0, |text| text.as_str().len()));
        ctx.measure.work.charge(
            text_bytes
                .saturating_add(source.alias.len())
                .saturating_add(source.parent_boundary.len())
                .saturating_add(c4_node_shape_input_bytes(source)),
        )?;
        let mut shape = measure_c4_shape_precharged(source, &ctx.measure)?;
        let mut rect = Rect {
            origin: point2(0.0, 0.0),
            size: Size2D::new(shape.width, shape.height),
            margin: shape.margin,
        };
        current_bounds.insert_rect(&mut rect, ctx.c4_shape_in_row, ctx.measure.conf);
        shape.x = rect.origin.x;
        shape.y = rect.origin.y;
        state.shapes[idx] = Some(shape);
    }

    current_bounds.bump_last_margin(ctx.measure.conf.c4_shape_margin);
    Ok(())
}

struct C4BoundaryFrame<'a> {
    boundary_indices: &'a [usize],
    next_index: usize,
    parent_bounds: BoundsState,
    current_bounds: BoundsState,
    pending: Option<(usize, C4BoundaryLayout)>,
}

impl<'a> C4BoundaryFrame<'a> {
    fn new(
        boundary_indices: &'a [usize],
        parent_bounds: BoundsState,
        ctx: &C4LayoutContext<'_>,
    ) -> Self {
        let denom = ctx
            .c4_boundary_in_row
            .min(boundary_indices.len().max(1) as f64);
        let width_limit = parent_bounds.data.width_limit / denom;
        let mut current_bounds = BoundsState::default();
        current_bounds.data.width_limit = width_limit;

        Self {
            boundary_indices,
            next_index: 0,
            parent_bounds,
            current_bounds,
            pending: None,
        }
    }
}

pub fn prepare_c4_boundary_layout(
    boundary: &C4Boundary,
    width_limit: f64,
    ctx: &C4Measurement<'_>,
) -> Result<(C4BoundaryLayout, f64)> {
    let mut y = 0.0;

    let mut image = C4ImageLayout {
        width: 0.0,
        height: 0.0,
        y: 0.0,
    };
    if has_sprite(&boundary.sprite) {
        image.width = 48.0;
        image.height = 48.0;
        image.y = y;
        y = image.y + image.height;
    }

    // Legacy Mermaid boundaries carry their own root-wrap snapshot. A global
    // boundary has no such field and therefore does not wrap when it is absent;
    // do not substitute the diagram model's root directive here.
    let text_wrap = boundary.wrap.unwrap_or(false) && ctx.conf.wrap;
    let fonts = ctx.typography.boundary_fonts();

    let mut label = prepare_c4_legacy_text(
        ctx.measurer,
        boundary.label.as_str(),
        &fonts.name.measurement_style,
        text_wrap,
        Some(width_limit),
        ctx.work,
    )?;
    label.y = y + 8.0;
    y = label.y + label.height;

    let mut ty: Option<C4TextBlockLayout> = None;
    if let Some(boundary_ty) = boundary.ty.as_ref().filter(|t| !t.as_str().is_empty()) {
        let ty_text = format!("[{}]", boundary_ty.as_str());
        let mut block = prepare_c4_legacy_text(
            ctx.measurer,
            &ty_text,
            &fonts.ty.measurement_style,
            text_wrap,
            Some(width_limit),
            ctx.work,
        )?;
        block.y = y + 5.0;
        y = block.y + block.height;
        ty = Some(block);
    }

    let mut descr: Option<C4TextBlockLayout> = None;
    if let Some(boundary_descr) = boundary.descr.as_ref().filter(|t| !t.as_str().is_empty()) {
        let mut block = prepare_c4_legacy_text(
            ctx.measurer,
            boundary_descr.as_str(),
            &fonts.descr.measurement_style,
            text_wrap,
            Some(width_limit),
            ctx.work,
        )?;
        block.y = y + 20.0;
        y = block.y + block.height;
        descr = Some(block);
    }

    Ok((
        C4BoundaryLayout {
            alias: boundary.alias.clone(),
            parent_boundary: boundary.parent_boundary.clone(),
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
            image,
            label,
            ty,
            descr,
        },
        y,
    ))
}

fn finish_c4_boundary_layout(
    parent_bounds: &mut BoundsState,
    current_bounds: &BoundsState,
    (index, mut pending): (usize, C4BoundaryLayout),
    ctx: &C4LayoutContext<'_>,
    state: &mut C4LayoutState,
) {
    let startx = current_bounds.data.startx.unwrap_or(0.0);
    let stopx = current_bounds.data.stopx.unwrap_or(startx);
    let starty = current_bounds.data.starty.unwrap_or(0.0);
    let stopy = current_bounds.data.stopy.unwrap_or(starty);

    pending.x = startx;
    pending.y = starty;
    pending.width = stopx - startx;
    pending.height = stopy - starty;
    state.boundaries[index] = Some(pending);

    let stopx_with_margin = stopx + ctx.measure.conf.c4_shape_margin;
    let stopy_with_margin = stopy + ctx.measure.conf.c4_shape_margin;
    parent_bounds.data.stopx = Some(
        parent_bounds
            .data
            .stopx
            .unwrap_or(stopx_with_margin)
            .max(stopx_with_margin),
    );
    parent_bounds.data.stopy = Some(
        parent_bounds
            .data
            .stopy
            .unwrap_or(stopy_with_margin)
            .max(stopy_with_margin),
    );

    state.global_max_x = state
        .global_max_x
        .max(parent_bounds.data.stopx.unwrap_or(state.global_max_x));
    state.global_max_y = state
        .global_max_y
        .max(parent_bounds.data.stopy.unwrap_or(state.global_max_y));
}

fn layout_inside_boundary(
    parent_bounds: &mut BoundsState,
    boundary_indices: &[usize],
    ctx: &C4LayoutContext<'_>,
    state: &mut C4LayoutState,
) -> Result<()> {
    let work = ctx.measure.work;
    let mut stack = try_vec_with_capacity(1)?;
    stack.push(C4BoundaryFrame::new(
        boundary_indices,
        parent_bounds.clone(),
        ctx,
    ));

    while let Some(frame) = stack.last_mut() {
        work.charge(1)?;
        let i = frame.next_index;
        let idx = frame.boundary_indices[i];
        frame.next_index += 1;

        let boundary = &ctx.model.boundaries[idx];
        let width_limit = frame.current_bounds.data.width_limit;
        let (pending, y) = prepare_c4_boundary_layout(boundary, width_limit, &ctx.measure)?;

        let parent_startx = frame
            .parent_bounds
            .data
            .startx
            .ok_or_else(|| Error::InvalidModel {
                message: "c4: parent bounds missing startx".to_string(),
            })?;
        let parent_stopy = frame
            .parent_bounds
            .data
            .stopy
            .ok_or_else(|| Error::InvalidModel {
                message: "c4: parent bounds missing stopy".to_string(),
            })?;

        if i == 0 || i as f64 % ctx.c4_boundary_in_row == 0.0 {
            let x = parent_startx + ctx.measure.conf.diagram_margin_x;
            let y0 = parent_stopy + ctx.measure.conf.diagram_margin_y + y;
            frame.current_bounds.set_data(x, x, y0, y0);
        } else {
            let startx = frame.current_bounds.data.startx.unwrap_or(parent_startx);
            let stopx = frame.current_bounds.data.stopx.unwrap_or(startx);
            let x = if stopx != startx {
                stopx + ctx.measure.conf.diagram_margin_x
            } else {
                startx
            };
            let y0 = frame.current_bounds.data.starty.unwrap_or(parent_stopy);
            frame.current_bounds.set_data(x, x, y0, y0);
        }

        let shape_indices = &ctx.tree.shapes[idx];
        if !shape_indices.is_empty() {
            layout_c4_shape_array(&mut frame.current_bounds, shape_indices, ctx, state)?;
        }

        let next_boundaries = &ctx.tree.boundaries[idx];
        if !next_boundaries.is_empty() {
            work.charge(1)?;
            frame.pending = Some((idx, pending));
            let child_parent_bounds = frame.current_bounds.clone();
            stack
                .try_reserve(1)
                .map_err(|_| Error::layout_allocation_failed("c4"))?;
            stack.push(C4BoundaryFrame::new(
                next_boundaries,
                child_parent_bounds,
                ctx,
            ));
            continue;
        }

        finish_c4_boundary_layout(
            &mut frame.parent_bounds,
            &frame.current_bounds,
            (idx, pending),
            ctx,
            state,
        );

        while stack
            .last()
            .is_some_and(|frame| frame.next_index == frame.boundary_indices.len())
        {
            work.checkpoint(OperationPhase::Layout)?;
            let finished = stack.pop().expect("a completed C4 boundary frame");
            let Some(parent) = stack.last_mut() else {
                *parent_bounds = finished.parent_bounds;
                break;
            };
            parent.current_bounds = finished.parent_bounds;
            finish_c4_boundary_layout(
                &mut parent.parent_bounds,
                &parent.current_bounds,
                parent
                    .pending
                    .take()
                    .expect("a C4 boundary awaiting its children"),
                ctx,
                state,
            );
        }
    }

    Ok(())
}

pub fn measure_c4_relation(
    rel: &C4Relation,
    index: usize,
    c4_type: &str,
    ctx: &C4Measurement<'_>,
    measure_caption_ink_later: bool,
) -> Result<C4RelLayout> {
    let rel_font = &ctx.typography.message_font().measurement_style;
    let mut label_text = rel.label.as_str().to_string();
    if c4_type == "C4Dynamic" {
        label_text = format!("{}: {}", index + 1, label_text);
    }

    let rel_text_wrap = rel.wrap && ctx.conf.wrap;
    let prepare = |text: &str, measure_ink_later: bool| {
        if measure_ink_later && !rel_text_wrap {
            ctx.work.charge(text.len().saturating_add(1))?;
            let line_count = if text.contains('<') {
                merman_render_core::text::line_break::split_mermaid_common_br_lines(text).len()
            } else {
                1
            };
            return Ok(C4TextBlockLayout {
                text: text.to_owned(),
                line_count,
                y: 0.0,
                width: 0.0,
                height: 0.0,
                render_plan: None,
            });
        }
        prepare_c4_legacy_text(ctx.measurer, text, rel_font, rel_text_wrap, None, ctx.work)
    };

    let label = prepare(&label_text, measure_caption_ink_later)?;

    let techn = rel
        .techn
        .as_ref()
        .filter(|t| !t.as_str().is_empty())
        .map(|t| {
            prepare(
                t.as_str(),
                measure_caption_ink_later && !t.as_str().trim().is_empty(),
            )
        })
        .transpose()?;

    let descr = rel
        .descr
        .as_ref()
        .filter(|t| !t.as_str().is_empty())
        .map(|t| prepare(t.as_str(), false))
        .transpose()?;

    Ok(C4RelLayout {
        from: rel.from_alias.clone(),
        to: rel.to_alias.clone(),
        rel_type: rel.rel_type.clone(),
        start_point: LayoutPoint { x: 0.0, y: 0.0 },
        end_point: LayoutPoint { x: 0.0, y: 0.0 },
        offset_x: rel.offset_x.clone(),
        offset_y: rel.offset_y.clone(),
        label,
        techn,
        descr,
    })
}

/// Lays out a typed C4 render model without a compatibility-JSON round trip.
pub(super) fn layout_c4_diagram_typed(
    preparation: &super::C4Preparation<'_>,
    typography: &super::C4TypographyThemePlan,
    tree: &super::C4BoundaryTree,
) -> Result<C4DiagramLayout> {
    let &super::C4Preparation {
        model,
        config,
        measurer,
        container,
        screen_available_width,
        work_meter: work,
        ..
    } = preparation;
    work.checkpoint(OperationPhase::Layout)?;
    let c4_cfg = C4ConfigView::new(config);
    let mut conf = c4_cfg.layout_settings();
    if let Some(native) = typography.native_style() {
        conf.apply_density(native.density, Some(config));
    }

    let c4_shape_in_row = model.layout.c4_shape_in_row.max(1.0);
    let c4_boundary_in_row = model.layout.c4_boundary_in_row.max(1.0);

    work.preflight(model.boundaries.len().saturating_add(model.shapes.len()))?;
    let mut state = C4LayoutState::new(model.boundaries.len(), model.shapes.len(), &conf)?;

    let mut screen_bounds = BoundsState::default();
    screen_bounds.set_data(
        conf.diagram_margin_x,
        conf.diagram_margin_x,
        conf.diagram_margin_y,
        conf.diagram_margin_y,
    );
    screen_bounds.data.width_limit = screen_available_width.unwrap_or(container.width);

    let ctx = C4LayoutContext {
        model,
        measure: C4Measurement {
            typography,
            conf: &conf,
            measurer,
            work,
        },
        c4_shape_in_row,
        c4_boundary_in_row,
        tree,
    };

    layout_inside_boundary(&mut screen_bounds, &[tree.root()], &ctx, &mut state)?;

    screen_bounds.data.stopx = Some(state.global_max_x);
    screen_bounds.data.stopy = Some(state.global_max_y);

    let box_startx = screen_bounds.data.startx.unwrap_or(0.0);
    let box_starty = screen_bounds.data.starty.unwrap_or(0.0);
    let box_stopx = screen_bounds.data.stopx.unwrap_or(conf.diagram_margin_x);
    let box_stopy = screen_bounds.data.stopy.unwrap_or(conf.diagram_margin_y);

    let width = (box_stopx - box_startx) + 2.0 * conf.diagram_margin_x;
    let height = (box_stopy - box_starty) + 2.0 * conf.diagram_margin_y;

    let bounds = Some(Bounds {
        min_x: box_startx,
        min_y: box_starty,
        max_x: box_stopx,
        max_y: box_stopy,
    });

    let boundaries = placed_records(state.boundaries, "boundary", work)?;
    let shapes = placed_records(state.shapes, "shape", work)?;
    let rels_out = layout_c4_relations(&ctx, &shapes, &boundaries)?;

    Ok(C4DiagramLayout {
        bounds,
        width,
        height,
        container_width: container.width,
        container_height: container.height,
        screen_available_width,
        c4_type: model.c4_type.clone(),
        title: model.title.clone(),
        use_max_width: conf.use_max_width,
        boundaries,
        shapes,
        rels: rels_out,
    })
}

fn layout_c4_relations(
    ctx: &C4LayoutContext<'_>,
    shapes: &[C4ShapeLayout],
    boundaries: &[C4BoundaryLayout],
) -> Result<Vec<C4RelLayout>> {
    let model = ctx.model;
    if model.rels.is_empty() {
        return Ok(Vec::new());
    }
    let work = ctx.measure.work;
    let mut endpoint_rects: HashMap<&str, (Rect, Option<C4NodeShape>)> = HashMap::new();
    endpoint_rects
        .try_reserve(shapes.len().saturating_add(boundaries.len()))
        .map_err(|_| Error::layout_allocation_failed("c4"))?;
    for (shape, placed) in model.shapes.iter().zip(shapes) {
        work.charge(
            shape
                .alias
                .len()
                .saturating_add(c4_node_shape_input_bytes(shape)),
        )?;
        endpoint_rects
            .entry(shape.alias.as_str())
            .or_insert_with(|| {
                (
                    Rect {
                        origin: point2(placed.x, placed.y),
                        size: Size2D::new(placed.width, placed.height),
                        margin: placed.margin,
                    },
                    Some(c4_node_shape(shape)),
                )
            });
    }

    // Mermaid's getC4Shape resolves a shape first, then falls back to a boundary.
    for layout in boundaries {
        work.charge(layout.alias.len())?;
        endpoint_rects
            .entry(layout.alias.as_str())
            .or_insert_with(|| {
                (
                    Rect {
                        origin: point2(layout.x, layout.y),
                        size: Size2D::new(layout.width, layout.height),
                        margin: 0.0,
                    },
                    None,
                )
            });
    }

    let mut rels_out = try_vec_with_capacity(model.rels.len())?;
    for (i, rel) in model.rels.iter().enumerate() {
        work.charge(rel.from_alias.len().saturating_add(rel.to_alias.len()))?;
        let mut measured = measure_c4_relation(rel, i, &model.c4_type, &ctx.measure, false)?;
        let (from, from_shape) =
            endpoint_rects
                .get(rel.from_alias.as_str())
                .ok_or_else(|| Error::InvalidModel {
                    message: format!(
                        "c4: relationship references missing from element {}",
                        rel.from_alias
                    ),
                })?;
        let (to, to_shape) =
            endpoint_rects
                .get(rel.to_alias.as_str())
                .ok_or_else(|| Error::InvalidModel {
                    message: format!(
                        "c4: relationship references missing to element {}",
                        rel.to_alias
                    ),
                })?;

        let from_center = LayoutPoint {
            x: to.origin.x + to.size.width / 2.0,
            y: to.origin.y + to.size.height / 2.0,
        };
        let to_center = LayoutPoint {
            x: from.origin.x + from.size.width / 2.0,
            y: from.origin.y + from.size.height / 2.0,
        };
        let start_point = match from_shape {
            Some(shape) => intersect_shape_point(*shape, from, from_center),
            None => intersect_rect_point(from, from_center),
        };
        let end_point = match to_shape {
            Some(shape) => intersect_shape_point(*shape, to, to_center),
            None => intersect_rect_point(to, to_center),
        };

        measured.start_point = start_point;
        measured.end_point = end_point;
        rels_out.push(measured);
    }

    Ok(rels_out)
}

#[cfg(test)]
mod tests {
    use merman_model::{OperationControl, families::c4::C4DiagramModel};
    use merman_render_core::{
        resources::{RenderResourcePolicy, ResourceLimitId},
        text::DeterministicTextMeasurer,
    };
    use serde_json::json;

    use super::*;
    use crate::c4::{C4BoundaryTree, C4Preparation, C4TypographyThemePlan, test_config};

    #[test]
    fn c4_grid_record_tables_report_capacity_overflow() {
        let config = json!({});
        let conf = C4ConfigView::new(&config).layout_settings();
        for (boundaries, shapes) in [(usize::MAX, 0), (0, usize::MAX)] {
            assert!(matches!(
                C4LayoutState::new(boundaries, shapes, &conf),
                Err(Error::LayoutAllocationFailed { backend: "c4" })
            ));
        }
    }

    fn layout_test_boundaries(
        boundaries: Vec<C4Boundary>,
        work: &OperationWorkMeter,
    ) -> Result<C4DiagramLayout> {
        let model = C4DiagramModel {
            boundaries,
            ..serde_json::from_value(json!({"c4Type": "C4Context"})).unwrap()
        };
        layout_test_model(&model, work)
    }

    fn layout_test_model(
        model: &C4DiagramModel,
        work: &OperationWorkMeter,
    ) -> Result<C4DiagramLayout> {
        let tree = C4BoundaryTree::new(model, work)?;
        layout_test_tree(model, &tree, work)
    }

    fn layout_test_tree(
        model: &C4DiagramModel,
        tree: &C4BoundaryTree,
        work: &OperationWorkMeter,
    ) -> Result<C4DiagramLayout> {
        let config = test_config(json!({"layout": "dagre"}));
        let typography = C4TypographyThemePlan::resolve(None, &config, model);
        layout_c4_diagram_typed(
            &C4Preparation {
                model,
                config: &config,
                native_theme: None,
                measurer: &DeterministicTextMeasurer::default(),
                container: Size2D::new(640.0, 480.0),
                screen_available_width: None,
                work_meter: work,
            },
            &typography,
            tree,
        )
    }

    fn boundary(alias: &str, parent: &str) -> C4Boundary {
        C4Boundary {
            alias: alias.to_owned(),
            parent_boundary: parent.to_owned(),
            ..Default::default()
        }
    }

    #[test]
    fn c4_grid_rejects_self_parenting_root_before_measuring() {
        let work = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        let error = layout_test_boundaries(vec![boundary("", "")], &work).unwrap_err();
        assert!(
            matches!(error, Error::InvalidModel { message } if message.contains("self-parenting"))
        );
        assert_eq!(work.used(), 1);
    }

    #[test]
    fn c4_grid_rejects_alias_and_record_parent_cycles() {
        for (boundaries, reason) in [
            (
                vec![
                    boundary("global", ""),
                    boundary("a", "b"),
                    boundary("b", "a"),
                ],
                "cycle in boundary parents",
            ),
            (
                vec![
                    boundary("global", ""),
                    boundary("a", "\u{0}2"),
                    boundary("a", "\u{0}1"),
                ],
                "cycle in boundary parents",
            ),
            (
                vec![boundary("global", ""), boundary("a", "\u{0}1")],
                "self-parenting",
            ),
        ] {
            let work = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
            let error = layout_test_boundaries(boundaries, &work).unwrap_err();
            assert!(matches!(error, Error::InvalidModel { message } if message.contains(reason)));
        }
    }

    #[test]
    fn c4_grid_duplicate_parents_keep_their_own_children() {
        let policy = RenderResourcePolicy::unbounded_for_trusted_input();
        let work = OperationWorkMeter::new(policy);
        let mut model: C4DiagramModel = serde_json::from_value(json!({
            "c4Type": "C4Context",
            "boundaries": [
                {"alias": "global"},
                {"alias": "region", "parentBoundary": "global"},
                {"alias": "region", "parentBoundary": "global"},
                {"alias": "leaf", "parentBoundary": "region"},
                {"alias": "leaf", "parentBoundary": "\u{0}2"}
            ],
            "shapes": [
                {"alias": "card", "parentBoundary": "leaf", "typeC4Shape": "system"},
                {"alias": "card", "parentBoundary": "\u{0}4", "typeC4Shape": "system"}
            ]
        }))
        .unwrap();
        let duplicates = layout_test_model(&model, &work).unwrap();

        model.boundaries[2].alias = "second_region".into();
        model.boundaries[4].alias = "second_leaf".into();
        model.shapes[1].alias = "second_card".into();
        let distinct = layout_test_model(&model, &work).unwrap();

        let xy = |shape: &C4ShapeLayout| (shape.x, shape.y);
        assert_ne!(xy(&duplicates.shapes[0]), xy(&duplicates.shapes[1]));
        for (duplicate, distinct) in duplicates.shapes.iter().zip(&distinct.shapes) {
            assert_eq!(xy(duplicate), xy(distinct));
        }
        for (duplicate, distinct) in duplicates.boundaries.iter().zip(&distinct.boundaries) {
            assert_eq!((duplicate.x, duplicate.y), (distinct.x, distinct.y));
        }
    }

    #[test]
    fn c4_grid_charges_large_shape_identifiers_once_per_record() {
        let alias = "a".repeat(10_000);
        let mut model: C4DiagramModel = serde_json::from_value(json!({
            "c4Type": "C4Context",
            "boundaries": [
                {"alias": "global"},
                {"alias": "leaf", "parentBoundary": "global"},
                {"alias": "leaf", "parentBoundary": "global"}
            ],
            "shapes": [{"alias": alias, "parentBoundary": "leaf", "typeC4Shape": "system"}]
        }))
        .unwrap();
        let limit = alias.len() + 1_000;
        let policy = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, limit)
            .unwrap();
        let work = OperationWorkMeter::new(policy);
        let layout = layout_test_model(&model, &work).unwrap();
        assert_eq!(layout.shapes.len(), 1);
        assert!((alias.len()..limit).contains(&work.used()));

        let mut second = model.shapes[0].clone();
        second.parent_boundary = "\u{0}2".into();
        model.shapes.push(second);
        let work = OperationWorkMeter::new(policy);
        let error = layout_test_model(&model, &work).unwrap_err();
        assert!(matches!(error, Error::ResourceLimitExceeded(error)
            if error.limit == "max_layout_work_units" && error.actual >= 2 * alias.len()));
        assert!((alias.len()..limit).contains(&work.used()));
    }

    #[test]
    fn c4_grid_preserves_deep_boundary_coordinates_and_checks_cancellation() {
        let depth = 2048;
        let boundaries = (0..depth)
            .map(|index| C4Boundary {
                alias: format!("boundary_{index}"),
                parent_boundary: if index == 0 {
                    String::new()
                } else {
                    format!("boundary_{}", index - 1)
                },
                ..Default::default()
            })
            .collect::<Vec<_>>();
        let policy = RenderResourcePolicy::unbounded_for_trusted_input();
        let work = OperationWorkMeter::new(policy);
        let layout = layout_test_boundaries(boundaries.clone(), &work).unwrap();
        assert_eq!(layout.boundaries.len(), depth);
        for (index, laid_out) in layout.boundaries.iter().enumerate() {
            assert_eq!(laid_out.alias, boundaries[index].alias);
            assert_eq!(laid_out.x, 50.0 * (index + 2) as f64);
            assert_eq!(laid_out.y, 10.0 + 18.0 * (index + 1) as f64);
            assert_eq!(laid_out.width, 100.0 * (depth - index - 1) as f64);
            assert_eq!(laid_out.height, 68.0 * (depth - index - 1) as f64);
        }

        let model = C4DiagramModel {
            boundaries,
            ..serde_json::from_value(json!({"c4Type": "C4Context"})).unwrap()
        };
        let control = OperationControl::new();
        let work = OperationWorkMeter::new_with_control(policy, control.clone());
        let tree = C4BoundaryTree::new(&model, &work).unwrap();
        let index_work = work.used();
        control.cancel_after_checkpoints(100);
        let error = layout_test_tree(&model, &tree, &work).unwrap_err();
        assert!(matches!(error, Error::Cancelled(error) if error.phase == OperationPhase::Layout));
        assert!((index_work + 1..index_work + depth).contains(&work.used()));
    }

    #[test]
    fn c4_grid_duplicate_layouts_keep_order_without_copying_other_records() {
        let description = "WWWWWWWW ".repeat(64);
        let model = serde_json::from_value(json!({
            "c4Type": "C4Context",
            "boundaries": [
                {"alias": "global"},
                {"alias": "region", "parentBoundary": "global"},
                {"alias": "other", "parentBoundary": "global"},
                {"alias": "region", "parentBoundary": "global", "descr": description},
            ],
            "shapes": [
                {"alias": "card", "parentBoundary": "global", "typeC4Shape": "system"},
                {"alias": "unique", "parentBoundary": "global", "typeC4Shape": "system"},
                {"alias": "card", "parentBoundary": "global", "typeC4Shape": "system", "descr": description},
            ],
        })).unwrap();
        let policy = RenderResourcePolicy::unbounded_for_trusted_input();
        let work = OperationWorkMeter::new(
            policy
                .with_limit(
                    ResourceLimitId::MaxPreparedTextRetainedBytes,
                    description.len(),
                )
                .unwrap(),
        );
        let layout = layout_test_model(&model, &work).unwrap();
        assert_eq!(
            layout
                .boundaries
                .iter()
                .map(|boundary| boundary.alias.as_str())
                .collect::<Vec<_>>(),
            ["global", "region", "other", "region"]
        );
        assert_eq!(
            layout
                .shapes
                .iter()
                .map(|shape| shape.alias.as_str())
                .collect::<Vec<_>>(),
            ["card", "unique", "card"]
        );
        assert!(layout.boundaries[1].descr.is_none());
        assert!(layout.shapes[0].descr.is_none());
        assert_eq!(
            layout.boundaries[3].descr.as_ref().unwrap().text,
            description
        );
        let block = layout.shapes[2].descr.as_ref().unwrap();
        assert_eq!(block.text, description);
        assert!(
            matches!(&block.render_plan, Some(C4TextRenderPlan::Unified(plan)) if plan.rows.len() > 1)
        );
    }

    #[test]
    fn c4_output_moves_text_allocations_in_record_order() {
        let slots = ["first payload", "second payload"].map(|value| Some(value.to_owned()));
        let pointers = slots.each_ref().map(|slot| slot.as_ref().unwrap().as_ptr());
        let work = OperationWorkMeter::new(RenderResourcePolicy::constrained());
        let output = placed_records(Vec::from(slots), "test", &work).unwrap();
        assert_eq!(output, ["first payload", "second payload"]);
        for (record, pointer) in output.iter().zip(pointers) {
            assert_eq!(record.as_ptr(), pointer);
        }
    }
}
