use std::ops::Range;

use kurbo::{Point, Rect, Vec2};
use merman_model::OperationPhase;
use merman_render_core::{
    LayoutNode, Result,
    math::contains_delimited_math,
    paint_scene::{
        SceneBox, SceneCircle, SceneItem, ScenePaint, ScenePath, ScenePathCommand, ScenePolygon,
        SceneRect, SceneStroke, SceneText, SceneTextAnchor, SceneTextBaseline, SceneTextStyle,
    },
    resources::OperationWorkMeter,
    text::svg_label::SVG_SOURCE_WORD_LINE_HEIGHT_EM,
    theme_svg::elevation::HardShadows,
};
#[cfg(feature = "layout-shoal")]
use merman_render_core::{
    LayoutPoint,
    graph_layout::contour::{Outline, ShapePortProfile},
    number_format::canonicalize_number,
    route_types::{Axis, Endpoint, RoutePoint, Side},
};

use crate::{
    bpmn,
    node_body::{CylinderBody, RectangleStyle, basic},
    node_geometry::{
        HexagonGeometry, StadiumGeometry, flowchart_node_label_min_width,
        flowchart_node_svg_width_mode,
    },
    shapes::FlowchartShape,
    style::node::PreparedNodeSelection,
    svg_label::FlowchartSvgLabelRenderPlan,
};
#[cfg(feature = "layout-shoal")]
use crate::{graph::AxisRoutes, projection::FlowchartEdgeKey};

use super::{
    FlowchartRenderCtx, SVG_DEFAULT_MITER_LIMIT, admit_token, invalid, reserve, resolved_color,
    scene_box, unsupported,
};

#[derive(Default)]
struct Contours {
    points: Vec<[f64; 2]>,
    cylinders: Vec<[ScenePathCommand; 6]>,
}

struct NodeContour {
    bounds: SceneBox,
    geometry: Geometry,
}

enum Geometry {
    Rect(f64),
    Circle { center: Point, radius: f64 },
    Diamond(usize),
    Hexagon(usize),
    Cylinder(usize),
}

impl NodeContour {
    fn item<'a>(&self, contours: &'a Contours, paint: ScenePaint, offset: Vec2) -> SceneItem<'a> {
        match self.geometry {
            Geometry::Rect(radius) => SceneItem::Rect(SceneRect {
                bounds: SceneBox {
                    x: self.bounds.x + offset.x,
                    y: self.bounds.y + offset.y,
                    ..self.bounds
                },
                radius,
                paint,
            }),
            Geometry::Circle { center, radius } => SceneItem::Circle(SceneCircle {
                center: [center.x + offset.x, center.y + offset.y],
                radius,
                paint,
            }),
            Geometry::Diamond(start) | Geometry::Hexagon(start) => {
                let count = if matches!(self.geometry, Geometry::Diamond(_)) {
                    4
                } else {
                    6
                };
                SceneItem::Polygon(ScenePolygon {
                    points: &contours.points[start..start + count],
                    offset: [offset.x, offset.y],
                    paint,
                })
            }
            Geometry::Cylinder(start) => SceneItem::Path(ScenePath {
                commands: &contours.cylinders[start],
                paint,
                start_marker: None,
                end_marker: None,
            }),
        }
    }

    fn has_native_silhouette(&self) -> bool {
        matches!(
            self.geometry,
            Geometry::Rect(_) | Geometry::Circle { .. } | Geometry::Diamond(_)
        )
    }

    fn bounds(&self) -> Rect {
        let surface = self.bounds;
        Rect::from_origin_size((surface.x, surface.y), (surface.width, surface.height))
    }

    fn stroke_bounds(&self, contours: &Contours, stroke: Option<SceneStroke>) -> Rect {
        let bounds = self.bounds();
        let Some(stroke) = stroke.filter(|stroke| stroke.color.alpha > 0.0) else {
            return bounds;
        };
        let radius = stroke.width / 2.0;
        let points = match self.geometry {
            Geometry::Diamond(start) => &contours.points[start..start + 4],
            Geometry::Hexagon(start) => &contours.points[start..start + 6],
            _ => return bounds.inflate(radius, radius),
        };
        polygon_stroke_bounds(points, bounds, radius)
    }
}

fn polygon_stroke_bounds(points: &[[f64; 2]], bounds: Rect, radius: f64) -> Rect {
    let mut bounds = bounds.inflate(radius, radius);
    let point = |index: usize| Point::new(points[index][0], points[index][1]);
    for index in 0..points.len() {
        let vertex = point(index);
        let previous = point((index + points.len() - 1) % points.len());
        let next = point((index + 1) % points.len());
        let incoming = (vertex - previous).normalize();
        let outgoing = (next - vertex).normalize();
        let turn = incoming.cross(outgoing);
        let divisor = 1.0 + incoming.dot(outgoing);
        if turn == 0.0 || !(2.0 / SVG_DEFAULT_MITER_LIMIT.powi(2)..).contains(&divisor) {
            continue;
        }
        let joined = incoming + outgoing;
        let offset = Vec2::new(joined.y, -joined.x) * (radius * turn.signum() / divisor);
        bounds = bounds.union_pt(vertex + offset);
    }
    bounds
}

fn rectangle_radius(
    ctx: &FlowchartRenderCtx<'_>,
    shape: FlowchartShape,
    selection: &PreparedNodeSelection,
) -> Result<f64> {
    let meter = ctx.work_meter;
    let style = RectangleStyle {
        source_radii: selection.source_radii,
        native_radius: selection.native_radius.map(f64::from),
        configured_radius: selection.configured_radius,
        effect_filter_style: "",
    };
    let radius = if shape == FlowchartShape::Process {
        style.process_radius()
    } else {
        let radius = style.rounded_radius(ctx.compatibility);
        if radius.is_none() && ctx.compatibility.rounded_rect_radius_truthy {
            return Err(unsupported(meter, "flowchart-rectangle-radius"));
        }
        radius
    }
    .unwrap_or_default();
    if !radius.is_finite() || radius < 0.0 {
        return Err(unsupported(meter, "flowchart-rectangle-radius"));
    }
    Ok(radius)
}

#[cfg(feature = "layout-shoal")]
fn same_rectangle_contact(
    solved: &ShapePortProfile,
    radius: f64,
    center: LayoutPoint,
    side: Side,
    point: &LayoutPoint,
) -> bool {
    let &Outline::Box { cx, cy, hw, hh, .. } = solved.outline() else {
        return false;
    };
    let outline = Outline::rect_at((cx, cy), 2.0 * hw, 2.0 * hh, radius, radius);
    if &outline == solved.outline() {
        return true;
    }
    let painted = ShapePortProfile::new(outline, 0.0, 0.0);
    let axis = match side {
        Side::Top | Side::Bottom => Axis::Vertical,
        Side::Left | Side::Right => Axis::Horizontal,
    };
    let endpoint = RoutePoint::new(point.x, point.y, axis);
    let contact = |profile: &ShapePortProfile| {
        profile
            .try_contact(&center, side, endpoint)
            .map(|point| [canonicalize_number(point.x), canonicalize_number(point.y)])
    };
    contact(solved) == contact(&painted)
}

#[cfg(feature = "layout-shoal")]
pub(super) fn admit_shoal_rectangle_contacts(
    ctx: &FlowchartRenderCtx<'_>,
    axis: &AxisRoutes,
    key: FlowchartEdgeKey,
) -> Result<()> {
    let Some(route) = axis
        .routes
        .get(key.semantic_index())
        .and_then(Option::as_ref)
    else {
        return Ok(());
    };
    let Some((first, last)) = ctx
        .layout_edges_by_key
        .get(&key)
        .and_then(|edge| edge.points().first().zip(edge.points().last()))
    else {
        return Ok(());
    };
    ctx.work_meter.charge_emit_work(2)?;
    for (endpoint, side, point) in [
        (route.endpoints.0, route.ports.0, first),
        (route.endpoints.1, route.ports.1, last),
    ] {
        let Endpoint::Node(index) = endpoint else {
            continue;
        };
        let index = index as usize;
        let Some((layout, profile)) = ctx.layout.nodes.get(index).zip(axis.nodes.get(index)) else {
            return Err(invalid("missing Flowchart canonical node"));
        };
        let Some(node) = ctx.nodes_by_id.get(layout.id.as_str()) else {
            return Err(invalid("missing Flowchart node"));
        };
        let Some(shape @ (FlowchartShape::Process | FlowchartShape::RoundedRectangle)) =
            FlowchartShape::resolve(node.layout_shape.as_deref().unwrap_or("squareRect"))
        else {
            continue;
        };
        let terminal = ctx
            .prepared_nodes
            .node(&layout.id)
            .ok_or_else(|| invalid("missing Flowchart terminal node style"))?;
        let radius = rectangle_radius(ctx, shape, &terminal.selection)?;
        let center = LayoutPoint {
            x: layout.x,
            y: layout.y,
        };
        if !same_rectangle_contact(profile, radius, center, side, point) {
            return Err(unsupported(ctx.work_meter, "flowchart-shoal-node-contour"));
        }
    }
    Ok(())
}

impl Contours {
    fn prepare(
        &mut self,
        ctx: &FlowchartRenderCtx<'_>,
        layout: &LayoutNode,
        shape: FlowchartShape,
        selection: &PreparedNodeSelection,
        (label, label_height): (&str, f64),
        position: Point,
    ) -> Result<NodeContour> {
        let meter = ctx.work_meter;
        if layout.is_cluster
            || ![position.x, position.y, layout.width, layout.height]
                .into_iter()
                .all(f64::is_finite)
            || layout.width <= 0.0
            || layout.height <= 0.0
        {
            return Err(unsupported(meter, "flowchart-node-geometry"));
        }
        let local_box = |bounds: Rect| SceneBox {
            x: position.x + bounds.x0,
            y: position.y + bounds.y0,
            width: bounds.width(),
            height: bounds.height(),
        };
        let centered = |width, height| SceneBox {
            x: position.x - width / 2.0,
            y: position.y - height / 2.0,
            width,
            height,
        };
        let (bounds, geometry) = match shape {
            FlowchartShape::Process | FlowchartShape::RoundedRectangle => {
                let rectangle = ctx.rectangle_geometry(layout);
                let rect = rectangle.shape;
                if rect.width() <= 0.0
                    || rect.height() <= 0.0
                    || !rect.is_finite()
                    || !rectangle.group.is_finite()
                {
                    return Err(unsupported(meter, "flowchart-rectangle-geometry"));
                }
                let radius = rectangle_radius(ctx, shape, selection)?;
                (local_box(rect), Geometry::Rect(radius))
            }
            FlowchartShape::Stadium => {
                let width = layout
                    .label_width
                    .filter(|width| width.is_finite() && *width >= 0.0)
                    .ok_or_else(|| unsupported(meter, "flowchart-label-metrics"))?
                    .max(flowchart_node_label_min_width(
                        label,
                        Some("stadium"),
                        ctx.config,
                    ));
                let stadium =
                    StadiumGeometry::from_label(width, label_height, ctx.node_padding, false);
                (
                    centered(stadium.width, stadium.height),
                    Geometry::Rect(stadium.height / 2.0),
                )
            }
            FlowchartShape::Circle => {
                let radius = basic::circle_radius(layout.width, layout.height);
                (
                    centered(2.0 * radius, 2.0 * radius),
                    Geometry::Circle {
                        center: position,
                        radius,
                    },
                )
            }
            FlowchartShape::Diamond => {
                let width = layout.width.max(1.0);
                let height = layout.height.max(1.0);
                let [dx, dy] = basic::diamond_translation(
                    width,
                    height,
                    ctx.layout.route_contract.is_canonical_axis(),
                );
                let center = position + Vec2::new(dx, dy);
                let start = self.push_points(
                    ctx,
                    center,
                    [
                        [width / 2.0, 0.0],
                        [width, -height / 2.0],
                        [width / 2.0, -height],
                        [0.0, -height / 2.0],
                    ],
                )?;
                (
                    local_box(Rect::new(dx, dy - height, dx + width, dy)),
                    Geometry::Diamond(start),
                )
            }
            FlowchartShape::Hexagon => {
                let hexagon = HexagonGeometry::from_bounds(layout.width, layout.height, false);
                let center = position + Vec2::new(-hexagon.width / 2.0, hexagon.height / 2.0);
                let start =
                    self.push_points(ctx, center, hexagon.points.map(|(px, py)| [px, py]))?;
                (
                    centered(hexagon.width, hexagon.height),
                    Geometry::Hexagon(start),
                )
            }
            FlowchartShape::Cylinder => {
                let (bounds, commands) =
                    CylinderBody::vertical_scene_path(layout.width, layout.height, position);
                meter.charge_emit_work(commands.len())?;
                reserve(&mut self.cylinders, 1)?;
                let start = self.cylinders.len();
                self.cylinders.push(commands);
                (scene_box(bounds), Geometry::Cylinder(start))
            }
            _ => return Err(invalid("unadmitted Flowchart compact node shape")),
        };
        if ![bounds.x, bounds.y, bounds.width, bounds.height]
            .into_iter()
            .all(f64::is_finite)
        {
            return Err(unsupported(meter, "flowchart-node-geometry"));
        }
        Ok(NodeContour { bounds, geometry })
    }

    fn push_points<const COUNT: usize>(
        &mut self,
        ctx: &FlowchartRenderCtx<'_>,
        origin: Point,
        points: [[f64; 2]; COUNT],
    ) -> Result<usize> {
        ctx.work_meter.charge_emit_work(COUNT)?;
        reserve(&mut self.points, COUNT)?;
        let start = self.points.len();
        self.points
            .extend(points.map(|[px, py]| [origin.x + px, origin.y + py]));
        Ok(start)
    }
}

struct NodePaint {
    contour: NodeContour,
    surface: ScenePaint,
    rows: Range<usize>,
}

pub(super) struct NodeExtents {
    pub geometry: Rect,
    pub strokes: Rect,
}

#[derive(Default)]
pub(super) struct PreparedNodes<'a> {
    contours: Contours,
    nodes: Vec<NodePaint>,
    rows: Vec<SceneText<'a>>,
    depth_surfaces: usize,
    non_solid_emphasis: bool,
}

impl<'a> PreparedNodes<'a> {
    pub(super) fn new(count: usize, non_solid_emphasis: bool) -> Result<Self> {
        let mut prepared = Self {
            non_solid_emphasis,
            ..Self::default()
        };
        reserve(&mut prepared.nodes, count)?;
        reserve(&mut prepared.rows, count)?;
        Ok(prepared)
    }

    pub(super) fn push(
        &mut self,
        ctx: &'a FlowchartRenderCtx<'_>,
        id: &str,
        world_y: f64,
        font: SceneTextStyle<'a>,
        width: f64,
        element_count: &mut usize,
    ) -> Result<()> {
        let meter = ctx.work_meter;
        meter.checkpoint(OperationPhase::Emit)?;
        let node = ctx
            .nodes_by_id
            .get(id)
            .ok_or_else(|| invalid("missing Flowchart node"))?;
        let shape_name = node.layout_shape.as_deref().unwrap_or("squareRect");
        let shape = match FlowchartShape::resolve(shape_name) {
            Some(
                shape @ (FlowchartShape::Process
                | FlowchartShape::RoundedRectangle
                | FlowchartShape::Stadium
                | FlowchartShape::Circle
                | FlowchartShape::Diamond
                | FlowchartShape::Hexagon
                | FlowchartShape::Cylinder),
            ) => shape,
            _ => {
                return Err(unsupported(
                    meter,
                    "flowchart-node-shape-style-or-interaction",
                ));
            }
        };
        if node.is_subgraph_anchor()
            || node.link.is_some()
            || node.link_target.is_some()
            || node.have_callback
            || node.icon.is_some()
            || node.img.is_some()
            || !node.classes.is_empty()
            || !node.styles.is_empty()
            || node
                .label_type
                .as_deref()
                .is_some_and(|kind| kind != "text")
        {
            return Err(unsupported(
                meter,
                "flowchart-node-shape-style-or-interaction",
            ));
        }
        let label = ctx.model.node_label_for_render(node).unwrap_or(&node.id);
        admit_token(label, meter)?;
        if label.is_empty()
            || label.chars().any(|ch| {
                (ch.is_whitespace() && ch != ' ')
                    || ch.is_control()
                    || matches!(ch, '&' | '<' | '>')
            })
            || contains_delimited_math(label)
        {
            return Err(unsupported(meter, "flowchart-literal-label"));
        }
        let layout = ctx
            .layout_nodes_by_id
            .get(id)
            .ok_or_else(|| invalid("missing Flowchart layout node"))?;
        let terminal = ctx
            .prepared_nodes
            .node(id)
            .ok_or_else(|| invalid("missing Flowchart terminal node style"))?;
        if self.non_solid_emphasis
            && matches!(
                shape,
                FlowchartShape::Stadium | FlowchartShape::Circle | FlowchartShape::Diamond
            )
            && !terminal.selection.theme_style().is_empty()
        {
            return Err(unsupported(meter, "flowchart-native-material"));
        }
        let height = layout
            .label_height
            .filter(|height| height.is_finite() && *height > 0.0)
            .ok_or_else(|| unsupported(meter, "flowchart-label-metrics"))?;
        let plan = FlowchartSvgLabelRenderPlan::new(
            ctx.svg_label_sidecar,
            ctx.svg_label_sidecar
                .and_then(|sidecar| sidecar.node_owner(id, false)),
            label,
            ctx.measurer,
            terminal.source_text_style.as_ref(),
            Some(bpmn::wrapping_width(Some(shape_name), ctx.wrapping_width)),
            true,
            flowchart_node_svg_width_mode(label, "text", ctx.node_wrap_mode, shape_name),
        );
        let wrapped = plan.wrapped_lines();
        meter.checkpoint(OperationPhase::Emit)?;
        // A literal label can lend its row text when the prepared wrapping only moved
        // whole words between rows and the parity writer separates them with one space.
        if wrapped.is_empty()
            || wrapped.iter().any(Vec::is_empty)
            || !wrapped
                .iter()
                .flatten()
                .map(String::as_str)
                .eq(label.split(' '))
        {
            return Err(unsupported(meter, "flowchart-literal-label"));
        }
        let position = Point::new(layout.x + ctx.tx, layout.y + ctx.ty + world_y);
        let contour = self.contours.prepare(
            ctx,
            layout,
            shape,
            &terminal.selection,
            (label, height),
            position,
        )?;
        let fill = resolved_color(terminal.fill_color(ctx.compatibility), meter)?;
        let border = resolved_color(terminal.stroke_color(ctx.compatibility), meter)?;
        let text_fill = match terminal.selection.native_label_color.as_deref() {
            Some(color) => resolved_color(color, meter)?,
            None => font.fill,
        };
        let extra_rows = wrapped.len() - 1;
        if extra_rows != 0 {
            *element_count = element_count
                .checked_add(extra_rows)
                .ok_or_else(|| meter.arithmetic_overflow())?;
            meter.preflight_svg_element_count(*element_count, OperationPhase::Emit)?;
            meter.charge_emit_work(extra_rows)?;
        }
        reserve(&mut self.rows, wrapped.len())?;
        let row_start = self.rows.len();
        let label_offset = if shape == FlowchartShape::Cylinder {
            CylinderBody::vertical_label_offset(ctx.node_padding)
        } else {
            0.0
        };
        let label_top = position.y + (-height / 2.0 + label_offset);
        let line_step = font.size * SVG_SOURCE_WORD_LINE_HEIGHT_EM;
        let mut start = 0;
        for (index, words) in wrapped.iter().enumerate() {
            let end = start + words.iter().map(|word| word.len() + 1).sum::<usize>() - 1;
            let row_y = if index == 0 {
                label_top
            } else {
                label_top + index as f64 * line_step
            };
            self.rows.push(SceneText {
                text: &label[start..end],
                position: [position.x, row_y],
                dy: font.size,
                anchor: SceneTextAnchor::Middle,
                baseline: SceneTextBaseline::Alphabetic,
                style: SceneTextStyle {
                    fill: text_fill,
                    ..font
                },
            });
            start = end + 1;
        }
        self.depth_surfaces += usize::from(contour.has_native_silhouette());
        self.nodes.push(NodePaint {
            contour,
            surface: ScenePaint {
                fill: Some(fill),
                stroke: Some(SceneStroke {
                    color: border,
                    width,
                    dash: None,
                }),
            },
            rows: row_start..self.rows.len(),
        });
        Ok(())
    }

    pub(super) fn depth_surfaces(&self) -> usize {
        self.depth_surfaces
    }

    pub(super) fn row_count(&self) -> usize {
        self.rows.len()
    }

    pub(super) fn append_to<'scene>(
        &'scene self,
        foreground: &mut Vec<SceneItem<'scene>>,
        depth: &mut Vec<SceneItem<'scene>>,
        shadows: HardShadows<'_>,
        meter: &OperationWorkMeter,
        mut node_items_end: impl FnMut(super::layers::NodeItemEnds),
    ) -> Result<Option<NodeExtents>> {
        let mut bounds: Option<NodeExtents> = None;
        for (index, node) in self.nodes.iter().enumerate() {
            if index.is_multiple_of(64) {
                meter.checkpoint(OperationPhase::Emit)?;
            }
            let contour = &node.contour;
            foreground.push(contour.item(&self.contours, node.surface, Vec2::ZERO));
            foreground.extend(
                self.rows[node.rows.clone()]
                    .iter()
                    .copied()
                    .map(SceneItem::Text),
            );
            let geometry = if contour.has_native_silhouette() {
                depth.extend(
                    shadows
                        .layers()
                        .map(|(offset, paint)| contour.item(&self.contours, paint, offset)),
                );
                shadows.bounds(contour.bounds)
            } else {
                contour.bounds()
            };
            let strokes = contour.stroke_bounds(&self.contours, node.surface.stroke);
            node_items_end(super::layers::NodeItemEnds {
                foreground: foreground.len(),
                depth: depth.len(),
            });
            bounds = Some(
                bounds.map_or(NodeExtents { geometry, strokes }, |bounds| NodeExtents {
                    geometry: bounds.geometry.union(geometry),
                    strokes: bounds.strokes.union(strokes),
                }),
            );
        }
        Ok(bounds)
    }
}

#[cfg(all(test, feature = "layout-shoal"))]
mod tests {
    use super::*;

    #[test]
    fn compact_shoal_checks_contacts_when_a_resolved_radius_differs() {
        let solved = ShapePortProfile::rectangle(100.0, 60.0);
        let at = |local_y| LayoutPoint {
            x: 125.0,
            y: 80.0 + local_y,
        };
        let center = || LayoutPoint { x: 75.0, y: 80.0 };
        assert!(same_rectangle_contact(
            &solved,
            20.0,
            center(),
            Side::Right,
            &at(10.0),
        ));
        assert!(!same_rectangle_contact(
            &solved,
            20.0,
            center(),
            Side::Right,
            &at(15.0),
        ));
        assert!(same_rectangle_contact(
            &solved,
            0.0,
            center(),
            Side::Right,
            &at(15.0),
        ));
    }

    #[test]
    fn compact_shoal_keeps_the_fixed_port_when_both_outlines_miss() {
        let solved = ShapePortProfile::rectangle(100.0, 60.0);
        let painted = ShapePortProfile::rounded_rectangle(100.0, 60.0, 20.0, 20.0);
        assert_ne!(solved.outline(), painted.outline());
        let center = LayoutPoint { x: 75.0, y: 80.0 };
        let point = LayoutPoint { x: 125.0, y: 111.0 };
        let port = RoutePoint::new(point.x, point.y, Axis::Horizontal);
        for profile in [&solved, &painted] {
            assert!(profile.try_contact(&center, Side::Right, port).is_none());
            assert_eq!(profile.contact(&center, Side::Right, port), port);
        }
        assert!(same_rectangle_contact(
            &solved,
            20.0,
            center,
            Side::Right,
            &point,
        ));
    }
}
