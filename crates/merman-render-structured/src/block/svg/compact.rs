use std::{borrow::Cow, collections::BTreeMap};

#[cfg(feature = "layout-shoal")]
use kurbo::ParamCurve;
use kurbo::{BezPath, PathEl, Shape};
use merman_model::{
    OperationPhase,
    families::block::{BlockDiagramRenderModel, BlockEdgePattern, BlockEdgeThickness},
    presentation::PresentationConfig,
};
use merman_render_core::{
    Error, Result,
    entities::decode_mermaid_entities_for_render_text,
    mermaid_style::parse_svg_number_or_px,
    paint_scene::{positioned::*, *},
    resources::OperationWorkMeter,
    svg_edge_parity::{curve::curve_basis_path_d, markers::BaseEdgeMarkerKind},
};
use merman_theme_contract::v2::{EdgeStyle, Elevation};

use super::BlockSvgContext;
use crate::block::{
    BlockDiagramLayout, BlockPreparedLabels, BlockRectangleKind, BlockShapeBoundary,
    BlockShapeGeometry, BlockSvgRoutes, BlockTypographyThemePlan,
    edge_geometry::{block_render_marked_edge_points, native_stroke_width},
};

/// Visits the native scene projected from the prepared Block grid and routed edges.
#[allow(clippy::too_many_arguments)]
pub fn with_block_compact_scene<T>(
    layout: &BlockDiagramLayout,
    model: &BlockDiagramRenderModel,
    routes: BlockSvgRoutes<'_>,
    theme: &BlockTypographyThemePlan,
    labels: &BlockPreparedLabels,
    config: &PresentationConfig,
    options: &BlockSvgContext<'_>,
    visit: impl FnOnce(&PaintScene<'_>) -> Result<T>,
) -> Result<T> {
    let meter = options.work_meter;
    meter.checkpoint(OperationPhase::Emit)?;
    let css = theme.css_binding();
    let native = theme.native();
    let edge_style = native.map(|style| style.form.edge_style);
    #[cfg(not(feature = "rough-svg"))]
    if css.is_hand_drawn() || edge_style == Some(EdgeStyle::Sketch) {
        return Err(super::missing_rough_svg());
    }
    if let Some(authored) = config.get_str("themeCSS") {
        meter.charge_emit_work(authored.len().div_ceil(32))?;
        if !matches!(authored.trim(), "" | "{ /* ERROR: Unbalanced CSS */ }") {
            return Err(unsupported("block authored CSS"));
        }
    }
    if !matches!(css.look.as_str(), "classic" | "default" | "") {
        return Err(unsupported("block look"));
    }
    if css.html_labels {
        return Err(unsupported("block HTML labels"));
    }
    if !model.class_defs.is_empty() {
        return Err(unsupported("block authored CSS"));
    }
    if native.is_some_and(|style| !matches!(style.elevation, Elevation::Flat))
        || edge_style == Some(EdgeStyle::Sketch)
    {
        return Err(unsupported("block native material or sketch"));
    }
    labels.validate(model, layout, false, meter)?;
    let node_text = layout
        .node_records
        .iter()
        .map(|&record| {
            let node = &model.blocks_flat[record];
            meter.charge_emit_work(1 + node.styles.len())?;
            if !node.styles.is_empty() {
                return Err(unsupported("block authored CSS"));
            }
            plain_text(&node.label, meter)
        })
        .collect::<Result<Vec<_>>>()?;
    let edge_text = layout
        .edge_occurrences
        .iter()
        .map(|&occurrence| plain_text(&model.edges[occurrence].label, meter))
        .collect::<Result<Vec<_>>>()?;
    #[cfg(feature = "layout-shoal")]
    if options.shoal
        && edge_text.iter().any(|text| !text.is_empty())
        && (theme.transparent_edge_labels(options.canvas_background)
            || theme.canvas_caption(options.canvas_background).is_some())
    {
        return Err(unsupported("block edge label cutout"));
    }

    let mut groups = Vec::new();
    let mut bounds = None;
    let mut painted_ink = None;
    let mut shapes = std::collections::HashMap::new();
    let node_width = theme.default_node_stroke_width();
    let mut ordinal = 0;
    for (((&record, placed), shape), text) in layout
        .node_records
        .iter()
        .zip(&layout.nodes)
        .zip(&layout.shape_geometries)
        .zip(&node_text)
    {
        meter.charge_emit_work(1)?;
        shapes.insert(shape.id.as_str(), shape);
        let node = &model.blocks_flat[record];
        if node.block_type == "space" {
            let allocation = shape.allocated;
            include(
                &mut bounds,
                Rect::from_center_size(
                    (allocation.x, allocation.y),
                    (allocation.width, allocation.height),
                ),
            );
            continue;
        }
        let composite = matches!(
            shape.boundary,
            BlockShapeBoundary::Rectangle {
                kind: BlockRectangleKind::Composite,
                ..
            }
        );
        let palette = (!composite)
            .then(|| {
                let slot = ordinal;
                ordinal += 1;
                native
                    .and_then(|style| style.node_palette.as_ref())
                    .map(|palette| {
                        [
                            palette.fill(slot).to_string(),
                            palette.ink(slot).to_string(),
                            palette.fill_ink(slot).to_string(),
                        ]
                    })
            })
            .flatten();
        let mut group = PositionedGroup::new(
            shape.id.as_str(),
            if composite {
                SceneRole::Cluster
            } else {
                SceneRole::Node
            },
        );
        let (fill, stroke, text_ink) = if let Some([fill, stroke, text]) = &palette {
            (fill, stroke, text)
        } else if composite {
            (&css.cluster_bkg, &css.cluster_border, &css.title_color)
        } else {
            (&css.main_bkg, &css.node_border, &css.node_text_color)
        };
        let paint = paint(
            fill,
            stroke,
            if composite && native.is_none() {
                1.0
            } else {
                node_width
            },
        )?;
        shape_items(&mut group, shape, paint, meter)?;
        let (left, top, right, bottom) = shape.rendered_extents();
        let frame = Rect::new(left, top, right, bottom);
        let outset = paint.stroke.map_or(0.0, |stroke| stroke.width / 2.0);
        include(&mut bounds, frame);
        include(&mut painted_ink, frame.inflate(outset, outset));
        let offset = shape.label_offset(
            node.block_type.as_str(),
            placed.label_height.unwrap_or_default(),
            options.shoal.then(|| theme.padding()),
        );
        let center = Point::new(shape.allocated.x + offset.x, shape.allocated.y + offset.y);
        push_label(
            &mut group,
            text,
            center,
            &labels.node_label(record).typography.style,
            ink(text_ink)?,
            options,
            &mut bounds,
        )?;
        groups.push(group);
    }

    let mut marker_refs = BTreeMap::new();
    let mut markers = Vec::new();
    let line = ink(&css.line_color)?;
    let arrow = ink(&css.arrowhead_color)?;
    let css_width = parse_svg_number_or_px(&css.stroke_width)
        .filter(|width| *width >= 0.0)
        .ok_or_else(|| unsupported("block stroke width"))?;
    let marker_theme = theme.edge_marker_theme();
    for ((&occurrence, placed), text) in layout
        .edge_occurrences
        .iter()
        .zip(&layout.edges)
        .zip(&edge_text)
    {
        meter.charge_emit_work(1)?;
        let edge = &model.edges[occurrence];
        let mut kinds = [
            BaseEdgeMarkerKind::from_arrow(edge.arrow_type_start.as_deref(), true),
            BaseEdgeMarkerKind::from_arrow(edge.arrow_type_end.as_deref(), false),
        ];
        let path = if let Some(route) = routes.edges.get(occurrence).and_then(Option::as_ref) {
            #[cfg(feature = "layout-shoal")]
            if let Some(shaft) = routes
                .shafts
                .get(occurrence)
                .filter(|shaft| !shaft.is_empty())
            {
                meter.charge_emit_work(shaft.len())?;
                let mut path = BezPath::new();
                for segment in shaft {
                    if path.current_position() != Some(segment.start()) {
                        path.move_to(segment.start());
                    }
                    path.push(segment.as_path_el());
                }
                path
            } else {
                read_route(&route.path, meter)?
            }
            #[cfg(not(feature = "layout-shoal"))]
            read_route(&route.path, meter)?
        } else {
            meter.charge_emit_work(placed.points.len())?;
            let points =
                block_render_marked_edge_points(edge, placed, &shapes, edge_style, marker_theme);
            for (kind, suppressed) in kinds.iter_mut().zip(points.suppressed_markers) {
                if suppressed {
                    *kind = None;
                }
            }
            if matches!(edge_style, None | Some(EdgeStyle::Curved)) {
                read_route(&curve_basis_path_d(&points.rendered_points), meter)?
            } else {
                points
                    .rendered_points
                    .iter()
                    .enumerate()
                    .map(|(index, point)| {
                        let point = Point::new(point.x, point.y);
                        if index == 0 {
                            PathEl::MoveTo(point)
                        } else {
                            PathEl::LineTo(point)
                        }
                    })
                    .collect()
            }
        };
        if path.elements().len() > 1 {
            let mut references = [None; 2];
            for (reference, kind) in references.iter_mut().zip(kinds) {
                if let Some(kind) = kind {
                    let thick = edge.thickness == BlockEdgeThickness::Thick;
                    *reference = Some(*marker_refs.entry((kind, thick)).or_insert_with(|| {
                        let reference = SceneMarkerRef(markers.len());
                        markers.push(marker_theme.spec(kind, edge.thickness).map_or_else(
                            || legacy_marker(kind, arrow),
                            |spec| spec.compact(arrow),
                        ));
                        reference
                    }));
                }
            }
            let width = native.map_or(
                if edge.thickness == BlockEdgeThickness::Thick {
                    3.5
                } else {
                    css_width
                },
                |style| native_stroke_width(style.form.connector_width, edge.thickness),
            );
            let mut stroke = SceneStroke::new(line, width);
            stroke.dash = (edge.pattern == BlockEdgePattern::Dotted).then_some([2.0, 2.0]);
            let marker_outset = references
                .iter()
                .flatten()
                .map(|reference| {
                    let marker = &markers[reference.0];
                    marker.width.max(marker.height) / 2.0
                })
                .fold(width / 2.0, f64::max);
            let path_box = path.bounding_box();
            include(&mut bounds, path_box);
            include(
                &mut painted_ink,
                path_box.inflate(marker_outset, marker_outset),
            );
            let mut group = PositionedGroup::new(placed.id.as_str(), SceneRole::Edge);
            group.path_with_markers(
                commands(&path),
                ScenePaint {
                    fill: None,
                    stroke: Some(stroke),
                },
                references[0],
                references[1],
            );
            groups.push(group);
        }
        if let Some(label) = &placed.label
            && !text.is_empty()
        {
            let mut group =
                PositionedGroup::new(format!("{}-label", placed.id), SceneRole::EdgeLabel);
            let backplate = Rect::from_center_size((label.x, label.y), (label.width, label.height));
            if let Some(color) = fill(&css.edge_label_background)? {
                group.push(rect_item(
                    backplate,
                    0.0,
                    ScenePaint {
                        fill: Some(color),
                        stroke: None,
                    },
                ));
                include(&mut bounds, backplate);
            }
            push_label(
                &mut group,
                text,
                backplate.center(),
                &labels.edge_label(occurrence).typography.style,
                ink(&css.node_text_color)?,
                options,
                &mut bounds,
            )?;
            groups.push(group);
        }
    }
    let canvas = options
        .canvas_background
        .map(|color| ink(&color.to_string()))
        .transpose()?;
    let ordinary_outset = if !layout.edges.is_empty() || !layout.shape_geometries.is_empty() {
        css_width / 2.0
    } else {
        0.0
    };
    let padded = bounds
        .unwrap_or(Rect::new(0.0, 0.0, 100.0, 100.0))
        .inflate(ordinary_outset, ordinary_outset)
        .inflate(5.0, 5.0);
    let final_bounds = painted_ink.map_or(padded, |ink| padded.union(ink));
    let viewport = viewport(final_bounds, &options.viewport, canvas)?;
    with_scene_and_markers(
        &groups,
        &markers,
        viewport,
        SceneMetadata::default(),
        meter,
        visit,
    )
}

fn plain_text<'a>(raw: &'a str, meter: &OperationWorkMeter) -> Result<Cow<'a, str>> {
    meter.charge_emit_work(1 + raw.len().div_ceil(32))?;
    if raw.contains(['\n', '\r'])
        || raw.contains('<') && raw.contains('>')
        || raw.match_indices("$$").nth(1).is_some()
    {
        return Err(unsupported("block rich or math label"));
    }
    Ok(decode_mermaid_entities_for_render_text(raw.trim()))
}

fn push_label<'a>(
    group: &mut PositionedGroup<'a>,
    text: &'a str,
    center: Point,
    font: &'a merman_render_core::text::TextStyle,
    color: SceneColor,
    options: &BlockSvgContext<'_>,
    bounds: &mut Option<Rect>,
) -> Result<()> {
    if let Some(label) = label_styled(
        text,
        center,
        SceneTextAnchor::Middle,
        LabelBaseline::Middle,
        StyledLabelStyle::from_text_style(font, color)?,
        options.text_measurer,
    )? {
        options.checkpoint_emit()?;
        include(bounds, label.bounds());
        group.push_label(label);
    }
    Ok(())
}

fn include(bounds: &mut Option<Rect>, rect: Rect) {
    *bounds = Some(bounds.map_or(rect, |bounds| bounds.union(rect)));
}

#[cfg(all(test, feature = "native-compact"))]
mod tests;

fn rect_item(bounds: Rect, radius: f64, paint: ScenePaint) -> SceneItem<'static> {
    SceneItem::Rect(SceneRect {
        bounds: scene_box(bounds),
        radius,
        paint,
    })
}

fn shape_items(
    group: &mut PositionedGroup<'_>,
    shape: &BlockShapeGeometry,
    paint: ScenePaint,
    meter: &OperationWorkMeter,
) -> Result<()> {
    use ScenePathCommand::*;
    let center = (shape.allocated.x, shape.allocated.y);
    let circle = |radius, paint| {
        SceneItem::Circle(SceneCircle {
            center: [center.0, center.1],
            radius,
            paint,
        })
    };
    match &shape.boundary {
        BlockShapeBoundary::Rectangle {
            width,
            height,
            radius,
            ..
        } => {
            group.push(rect_item(
                Rect::from_center_size(center, (*width, *height)),
                *radius,
                paint,
            ));
        }
        BlockShapeBoundary::Stadium { width, height } => {
            group.push(rect_item(
                Rect::from_center_size(center, (*width, *height)),
                height / 2.0,
                paint,
            ));
        }
        BlockShapeBoundary::Circle { radius, .. } => group.push(circle(*radius, paint)),
        BlockShapeBoundary::DoubleCircle {
            outer_radius,
            inner_radius,
            ..
        } => {
            group.push(circle(*outer_radius, paint));
            group.push(circle(
                *inner_radius,
                ScenePaint {
                    fill: None,
                    ..paint
                },
            ));
        }
        BlockShapeBoundary::Polygon {
            points,
            translation,
        } => {
            meter.charge_emit_work(points.len())?;
            group.polygon(
                points
                    .iter()
                    .map(|p| {
                        [
                            center.0 + translation.x + p.x,
                            center.1 + translation.y + p.y,
                        ]
                    })
                    .collect(),
                paint,
            );
        }
        BlockShapeBoundary::Cylinder {
            width,
            body_height,
            radius_x,
            radius_y,
        } => {
            let left = center.0 - width / 2.0;
            let right = center.0 + width / 2.0;
            let top = center.1 - body_height / 2.0;
            let bottom = center.1 + body_height / 2.0;
            let arc = |x, y| ArcTo {
                radii: [*radius_x, *radius_y],
                x_axis_rotation_deg: 0.0,
                large_arc: false,
                clockwise: true,
                end: [x, y],
            };
            group.path(
                vec![
                    MoveTo([left, top]),
                    arc(right, top),
                    LineTo([right, bottom]),
                    arc(left, bottom),
                    Close,
                ],
                paint,
            );
            group.path(
                vec![MoveTo([right, top]), arc(left, top)],
                ScenePaint {
                    fill: None,
                    ..paint
                },
            );
        }
    }
    Ok(())
}

fn commands(path: &BezPath) -> Vec<ScenePathCommand> {
    path.elements()
        .iter()
        .map(|element| match *element {
            PathEl::MoveTo(to) => ScenePathCommand::MoveTo([to.x, to.y]),
            PathEl::LineTo(to) => ScenePathCommand::LineTo([to.x, to.y]),
            PathEl::QuadTo(control, end) => ScenePathCommand::QuadTo {
                control: [control.x, control.y],
                end: [end.x, end.y],
            },
            PathEl::CurveTo(control1, control2, end) => ScenePathCommand::CubicTo {
                control1: [control1.x, control1.y],
                control2: [control2.x, control2.y],
                end: [end.x, end.y],
            },
            PathEl::ClosePath => ScenePathCommand::Close,
        })
        .collect()
}

fn read_route(path: &str, work: &OperationWorkMeter) -> Result<BezPath> {
    work.charge_emit_work(1 + path.len().div_ceil(16))?;
    BezPath::from_svg(path).map_err(|_| Error::InvalidModel {
        message: "invalid prepared Block route".into(),
    })
}

fn legacy_marker(kind: BaseEdgeMarkerKind, color: SceneColor) -> SceneMarker<'static> {
    use ScenePathCommand::*;
    let (commands, reference, size, view_size): (&[_], _, _, _) = match kind {
        BaseEdgeMarkerKind::PointStart => (
            &[
                MoveTo([0.0, 5.0]),
                LineTo([10.0, 10.0]),
                LineTo([10.0, 0.0]),
                Close,
            ],
            [4.5, 5.0],
            8.0,
            10.0,
        ),
        BaseEdgeMarkerKind::CircleStart | BaseEdgeMarkerKind::CircleEnd => (
            &[
                MoveTo([0.0, 5.0]),
                ArcTo {
                    radii: [5.0, 5.0],
                    x_axis_rotation_deg: 0.0,
                    large_arc: false,
                    clockwise: true,
                    end: [10.0, 5.0],
                },
                ArcTo {
                    radii: [5.0, 5.0],
                    x_axis_rotation_deg: 0.0,
                    large_arc: false,
                    clockwise: true,
                    end: [0.0, 5.0],
                },
                Close,
            ],
            [
                if kind == BaseEdgeMarkerKind::CircleStart {
                    -1.0
                } else {
                    11.0
                },
                5.0,
            ],
            11.0,
            10.0,
        ),
        BaseEdgeMarkerKind::CrossStart | BaseEdgeMarkerKind::CrossEnd => (
            &[
                MoveTo([1.0, 1.0]),
                LineTo([10.0, 10.0]),
                MoveTo([10.0, 1.0]),
                LineTo([1.0, 10.0]),
            ],
            [
                if kind == BaseEdgeMarkerKind::CrossStart {
                    -1.0
                } else {
                    12.0
                },
                5.2,
            ],
            11.0,
            11.0,
        ),
        _ => (
            &[
                MoveTo([0.0, 0.0]),
                LineTo([10.0, 5.0]),
                LineTo([0.0, 10.0]),
                Close,
            ],
            [5.0, 5.0],
            8.0,
            10.0,
        ),
    };
    SceneMarker {
        view_box: Some(SceneBox {
            x: 0.0,
            y: 0.0,
            width: view_size,
            height: view_size,
        }),
        reference,
        width: size,
        height: size,
        units: SceneMarkerUnits::UserSpaceOnUse,
        orient: SceneMarkerOrient::Auto,
        round_stroke: false,
        commands,
        extra_parts: &[],
        overflow_visible: Some(false),
        paint: ScenePaint {
            fill: (!kind.cross()).then_some(color),
            stroke: Some(SceneStroke::new(
                color,
                if kind.cross() { 2.0 } else { 1.0 },
            )),
        },
    }
}
