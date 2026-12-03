use merman_model::families::wardley::{WardleyDiagramModel, WardleyNode};
use merman_render_core::{
    Bounds, Result, entities::decode_mermaid_entities_for_render_text, text::TextMeasurer,
};

use crate::geometry_limits::{require_geometry, svg_bounds, svg_number};

use super::{
    WardleyAnnotationMeasurement, WardleyDiagramLayout, WardleyDominantBaseline, WardleyNodeLayout,
    WardleyNodeShapeLayout, WardleyPointLayout, WardleyRectLayout, WardleyStyle, WardleyTextAnchor,
    WardleyTextLayout, layout::build_annotations_box, theme::WardleyTextRole,
};

const LABEL_CLEARANCE: f64 = 4.0;
const LEGEND_GAP: f64 = 10.0;
const COLLISION_CHECKS_PER_ITEM: usize = 128;

pub(super) fn fit_native_geometry(
    model: &WardleyDiagramModel,
    layout: &mut WardleyDiagramLayout,
    style: &WardleyStyle,
    measurer: &dyn TextMeasurer,
    measure_annotation: impl FnMut(&str, f64, WardleyAnnotationMeasurement) -> f64,
) -> Result<()> {
    let canvas = Bounds {
        min_x: 0.0,
        min_y: 0.0,
        max_x: layout.width,
        max_y: layout.height,
    };
    let measure = |label: &WardleyTextLayout, role| text_footprint(label, role, style, measurer);
    let mut occupied = Vec::new();
    let mut reserve_label = |label, role| occupied.extend(measure(label, role));
    if let Some(title) = &layout.title {
        reserve_label(title, WardleyTextRole::Title);
    }
    for axis in [&layout.axes.x_label, &layout.axes.y_label] {
        reserve_label(axis, WardleyTextRole::AxisLabel);
    }
    for stage in &layout.stages {
        reserve_label(&stage.label, WardleyTextRole::StageLabel);
    }
    for note in &layout.notes {
        reserve_label(&note.text, WardleyTextRole::Note);
    }
    for point in layout.annotations.iter().flat_map(|entry| &entry.points) {
        reserve_label(&point.label, WardleyTextRole::AnnotationPoint);
    }
    for (arrows, role) in [
        (&layout.accelerators, WardleyTextRole::Accelerator),
        (&layout.deaccelerators, WardleyTextRole::Deaccelerator),
    ] {
        for arrow in arrows {
            reserve_label(&arrow.label, role);
        }
    }
    for (source, node) in model.nodes.iter().zip(&layout.nodes) {
        if !automatic_node_label(source) {
            reserve_label(&node.label_layout, WardleyTextRole::NodeLabel);
        }
    }
    let node_radius = layout.node_radius;
    occupied.extend(
        layout
            .nodes
            .iter()
            .map(|node| Footprint::axis_aligned(node_bounds(node, node_radius))),
    );
    occupied.extend(
        layout
            .annotations
            .iter()
            .flat_map(|entry| &entry.points)
            .map(|point| {
                let diameter = 2.0 * point.radius + 1.0;
                Footprint::axis_aligned(Bounds::from_center(
                    point.center.x,
                    point.center.y,
                    diameter,
                    diameter,
                ))
            }),
    );
    if let Some(rect) = layout
        .annotations_box
        .as_ref()
        .and_then(|legend| legend.rect)
    {
        occupied.push(Footprint::axis_aligned(rect_bounds(rect)));
    }

    // Bound the work of trying nearby positions in very dense fixed-coordinate maps.
    let mut checks = (occupied.len() + layout.nodes.len() + layout.links.len())
        .saturating_mul(COLLISION_CHECKS_PER_ITEM);
    for (source, node) in model.nodes.iter().zip(&mut layout.nodes) {
        if !automatic_node_label(source) {
            continue;
        }
        let Some(footprint) = measure(&node.label_layout, WardleyTextRole::NodeLabel) else {
            continue;
        };
        let bounds = &footprint.bounds;
        let glyph = node_bounds(node, node_radius);
        let center_dx = node.position.x - bounds.min_x.midpoint(bounds.max_x);
        let candidates = [
            (glyph.max_x + LABEL_CLEARANCE - bounds.min_x, 0.0),
            (glyph.min_x - LABEL_CLEARANCE - bounds.max_x, 0.0),
            (center_dx, glyph.max_y + LABEL_CLEARANCE - bounds.min_y),
            (center_dx, glyph.min_y - LABEL_CLEARANCE - bounds.max_y),
        ];
        place_label(
            &mut node.label_layout,
            footprint,
            candidates,
            &canvas,
            &mut occupied,
            &mut checks,
        );
    }
    for label in layout
        .links
        .iter_mut()
        .filter_map(|link| link.label.as_mut())
    {
        let Some(footprint) = measure(label, WardleyTextRole::LinkLabel) else {
            continue;
        };
        let angle = label.rotation.map_or(0.0, |rotation| rotation.degrees);
        let (sin, cos) = angle.to_radians().sin_cos();
        let step = label.font_size + LABEL_CLEARANCE;
        let candidates = [-1.0, 1.0, -2.0, 2.0].map(|offset| {
            let shift = offset * step;
            (-sin * shift, cos * shift)
        });
        place_label(
            label,
            footprint,
            candidates,
            &canvas,
            &mut occupied,
            &mut checks,
        );
    }

    let mut viewport = canvas.clone();
    for obstacle in &occupied {
        include_bounds(&mut viewport, &obstacle.bounds);
    }
    for pipeline in &layout.pipeline_boxes {
        include_bounds(&mut viewport, &rect_bounds(pipeline.rect));
    }
    if model.annotations_box.is_none()
        && model
            .annotations
            .iter()
            .any(|entry| entry.text.as_deref().is_some_and(|text| !text.is_empty()))
    {
        let legend = build_annotations_box(
            &model.annotations,
            style
                .font_size(WardleyTextRole::AnnotationBoxLine)
                .and_then(|size| size.used_px)
                .unwrap_or(11.0),
            measure_annotation,
            |_, _| WardleyPointLayout {
                x: layout.padding,
                y: viewport.max_y + LEGEND_GAP,
            },
        )?;
        if let Some(rect) = legend.rect {
            include_bounds(&mut viewport, &rect_bounds(rect));
        }
        layout.annotations_box = Some(legend);
    }
    if viewport != canvas {
        let pad_expanded_side = |edge, original, padding| {
            if edge == original {
                edge
            } else {
                edge + padding
            }
        };
        let padded = Bounds {
            min_x: pad_expanded_side(viewport.min_x, canvas.min_x, -LABEL_CLEARANCE),
            min_y: pad_expanded_side(viewport.min_y, canvas.min_y, -LABEL_CLEARANCE),
            max_x: pad_expanded_side(viewport.max_x, canvas.max_x, LABEL_CLEARANCE),
            max_y: pad_expanded_side(viewport.max_y, canvas.max_y, LABEL_CLEARANCE),
        };
        let viewport = if finite_bounds(&padded) {
            padded
        } else {
            viewport
        };
        require_geometry(svg_bounds(&viewport), "Wardley native viewport")?;
        layout.bounds = Some(viewport);
    }
    Ok(())
}

fn automatic_node_label(node: &WardleyNode) -> bool {
    node.class_name.as_deref() != Some("anchor")
        && node.label_offset_x.is_none()
        && node.label_offset_y.is_none()
}

fn node_bounds(node: &WardleyNodeLayout, radius: f64) -> Bounds {
    let half_size = if node.source_overlay.is_some() {
        radius * 2.0
    } else {
        match node.shape {
            WardleyNodeShapeLayout::Circle { circle } => circle.radius,
            WardleyNodeShapeLayout::PipelineSquare { rect } => rect.width / 2.0,
            WardleyNodeShapeLayout::Anchor | WardleyNodeShapeLayout::None => 0.0,
        }
    };
    let diameter = 2.0 * half_size + 1.0;
    Bounds::from_center(node.position.x, node.position.y, diameter, diameter)
}

fn rect_bounds(rect: WardleyRectLayout) -> Bounds {
    Bounds {
        min_x: rect.x,
        min_y: rect.y,
        max_x: rect.x + rect.width,
        max_y: rect.y + rect.height,
    }
}

pub(super) fn viewport_text_length(
    label: &WardleyTextLayout,
    role: WardleyTextRole,
    style: &WardleyStyle,
    measurer: &dyn TextMeasurer,
    viewport: &Bounds,
) -> Option<f64> {
    let (bounds, rotation, width) = measure_text_bounds(label, role, style, measurer)?;
    // textLength compensates for a different painting width along the text baseline.
    // A change in width cannot move an unrotated label past the top or bottom edge.
    let [horizontal, vertical] = rotation.map_or([true, false], |rotation| {
        [rotation.cos, rotation.sin].map(|projection| projection.abs() > f64::EPSILON)
    });
    (horizontal
        && (bounds.min_x <= (viewport.min_x + LABEL_CLEARANCE).next_up()
            || bounds.max_x >= (viewport.max_x - LABEL_CLEARANCE).next_down())
        || vertical
            && (bounds.min_y <= (viewport.min_y + LABEL_CLEARANCE).next_up()
                || bounds.max_y >= (viewport.max_y - LABEL_CLEARANCE).next_down()))
    .then_some(width)
}

fn text_footprint(
    label: &WardleyTextLayout,
    role: WardleyTextRole,
    style: &WardleyStyle,
    measurer: &dyn TextMeasurer,
) -> Option<Footprint> {
    let (bounds, rotated, _) = measure_text_bounds(label, role, style, measurer)?;
    Some(Footprint { bounds, rotated })
}

fn measure_text_bounds(
    label: &WardleyTextLayout,
    role: WardleyTextRole,
    style: &WardleyStyle,
    measurer: &dyn TextMeasurer,
) -> Option<(Bounds, Option<RotatedRect>, f64)> {
    if label.text.trim().is_empty()
        || !label.x.is_finite()
        || !label.y.is_finite()
        || (matches!(
            role,
            WardleyTextRole::NodeLabel | WardleyTextRole::AnchorLabel
        ) && !(svg_number(label.x) && svg_number(label.y)))
    {
        return None;
    }
    let text_style = style.native_text_style(role)?;
    let font_size = text_style.font_size;
    let text = decode_mermaid_entities_for_render_text(&label.text);
    let width = measurer.measure_svg_raw_text_bbox_width_px(&text, &text_style);
    let height = measurer.measure_svg_raw_text_bbox_height_px(&text, &text_style);
    if !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0) {
        return None;
    }
    let left = match label.text_anchor {
        WardleyTextAnchor::Start => label.x,
        WardleyTextAnchor::Middle => label.x - width / 2.0,
    };
    let (top, bottom) = match label.dominant_baseline {
        Some(WardleyDominantBaseline::Middle | WardleyDominantBaseline::Central) => {
            (label.y - height / 2.0, label.y + height / 2.0)
        }
        _ => (label.y - height, label.y + font_size / 4.0),
    };
    let right = left + width;
    let (bounds, rotated) = if let Some(rotation) = label.rotation {
        let (sin, cos) = rotation.degrees.to_radians().sin_cos();
        let bounds = Bounds::from_points(
            [(left, top), (right, top), (left, bottom), (right, bottom)].map(|(x, y)| {
                let dx = x - rotation.cx;
                let dy = y - rotation.cy;
                (
                    rotation.cx + dx * cos - dy * sin,
                    rotation.cy + dx * sin + dy * cos,
                )
            }),
        )?;
        (
            bounds,
            Some(RotatedRect {
                sin,
                cos,
                half_width: width / 2.0,
                half_height: (bottom - top) / 2.0,
            }),
        )
    } else {
        (
            Bounds {
                min_x: left,
                min_y: top,
                max_x: right,
                max_y: bottom,
            },
            None,
        )
    };
    finite_bounds(&bounds).then_some((bounds, rotated, width))
}

struct Footprint {
    bounds: Bounds,
    rotated: Option<RotatedRect>,
}

#[derive(Clone, Copy)]
struct RotatedRect {
    sin: f64,
    cos: f64,
    half_width: f64,
    half_height: f64,
}

impl Footprint {
    fn axis_aligned(bounds: Bounds) -> Self {
        Self {
            bounds,
            rotated: None,
        }
    }

    fn shifted(&self, dx: f64, dy: f64) -> Self {
        Self {
            bounds: Bounds {
                min_x: self.bounds.min_x + dx,
                min_y: self.bounds.min_y + dy,
                max_x: self.bounds.max_x + dx,
                max_y: self.bounds.max_y + dy,
            },
            rotated: self.rotated,
        }
    }

    fn overlaps(&self, other: &Self) -> bool {
        if !self.bounds.overlaps_strictly(&other.bounds) {
            return false;
        }
        // Axis-aligned boxes can overlap even when two rotated labels are on separate rows.
        let dx = self.bounds.min_x.midpoint(self.bounds.max_x)
            - other.bounds.min_x.midpoint(other.bounds.max_x);
        let dy = self.bounds.min_y.midpoint(self.bounds.max_y)
            - other.bounds.min_y.midpoint(other.bounds.max_y);
        self.rotated
            .iter()
            .chain(&other.rotated)
            .flat_map(|r| [(r.cos, r.sin), (-r.sin, r.cos)])
            .all(|(x, y)| {
                (dx * x + dy * y).abs()
                    < self.projected_half_extent(x, y) + other.projected_half_extent(x, y)
            })
    }

    fn projected_half_extent(&self, x: f64, y: f64) -> f64 {
        if let Some(rect) = self.rotated {
            rect.half_width * (x * rect.cos + y * rect.sin).abs()
                + rect.half_height * (-x * rect.sin + y * rect.cos).abs()
        } else {
            ((self.bounds.max_x - self.bounds.min_x) * x.abs()
                + (self.bounds.max_y - self.bounds.min_y) * y.abs())
                / 2.0
        }
    }
}

fn place_label(
    label: &mut WardleyTextLayout,
    footprint: Footprint,
    candidates: [(f64, f64); 4],
    canvas: &Bounds,
    occupied: &mut Vec<Footprint>,
    checks: &mut usize,
) {
    let mut placement = None;
    for (dx, dy) in std::iter::once((0.0, 0.0)).chain(candidates) {
        if *checks == 0 {
            break;
        }
        let shifted = footprint.shifted(dx, dy);
        let bounds = &shifted.bounds;
        if !finite_bounds(bounds) || !(label.x + dx).is_finite() || !(label.y + dy).is_finite() {
            continue;
        }
        let fits_canvas = bounds.min_x >= canvas.min_x
            && bounds.max_x <= canvas.max_x
            && bounds.min_y >= canvas.min_y
            && bounds.max_y <= canvas.max_y;
        if placement.is_some() && !fits_canvas {
            continue;
        }
        if occupied.iter().all(|obstacle| {
            if *checks == 0 {
                return false;
            }
            *checks -= 1;
            !shifted.overlaps(obstacle)
        }) {
            placement = Some((dx, dy, shifted));
            if fits_canvas {
                break;
            }
        }
    }
    let (dx, dy, placed) = placement.unwrap_or((0.0, 0.0, footprint));
    label.x += dx;
    label.y += dy;
    if let Some(rotation) = &mut label.rotation {
        rotation.cx += dx;
        rotation.cy += dy;
    }
    occupied.push(placed);
}

fn finite_bounds(bounds: &Bounds) -> bool {
    (bounds.max_x - bounds.min_x).is_finite() && (bounds.max_y - bounds.min_y).is_finite()
}

fn include_bounds(viewport: &mut Bounds, bounds: &Bounds) {
    let expanded = Bounds {
        min_x: viewport.min_x.min(bounds.min_x),
        min_y: viewport.min_y.min(bounds.min_y),
        max_x: viewport.max_x.max(bounds.max_x),
        max_y: viewport.max_y.max(bounds.max_y),
    };
    if finite_bounds(&expanded) {
        *viewport = expanded;
    }
}
