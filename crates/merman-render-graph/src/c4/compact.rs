use std::borrow::Cow;

use euclid::default::{Box2D, Point2D};
#[cfg(feature = "layout-shoal")]
use kurbo::{BezPath, ParamCurve, PathEl, Rect};
use merman_model::{
    OperationPhase,
    families::c4::{C4DiagramModel, C4RelationOffset},
    text::is_xml_1_0_char,
};
use merman_render_core::{
    Result,
    config::{ConfigLookup, value_at},
    entities::{decode_mermaid_entities_for_render_text, decode_svg_text_content_entities},
    mermaid_style::{CssValueAnalysis, parse_css_absolute_length_px, strip_css_important},
    number_format::canonicalize_number,
    paint_scene::{
        PaintScene, SceneBox, SceneCircle, SceneColor, SceneInteraction, SceneItem, SceneLineJoin,
        SceneMarker, SceneMarkerOrient, SceneMarkerRef, SceneMarkerUnits, SceneMetadata,
        ScenePaint, ScenePathCommand, SceneRect, SceneRole, SceneStroke, SceneTextAnchor,
        SceneViewport,
        positioned::{
            LabelBaseline, LabelStyle, Point, PositionedGroup, StyledLabelStyle, fill, ink,
            label_styled, opacity_color, paint, unsupported, with_scene_and_markers,
        },
    },
    resources::OperationWorkMeter,
    text::{
        DeterministicTextMeasurer, FontStyle, TextMeasurer,
        line_break::split_mermaid_common_br_lines, parse_css_font_stack, resolve_css_font_weight,
        svg_title_bbox_vertical_extents_px,
    },
    theme_svg::{
        marker::CanonicalMarkerSpec,
        viewport::{MeasuredTitle, ViewportSolver},
    },
};
#[cfg(feature = "layout-shoal")]
use merman_render_core::{
    paint_scene::{SceneClipWindow, SceneLineCap, SceneMarkerPart, ScenePath},
    svg_output::cutout::{self, CaptionCutouts, is_transparent_paint},
};
use merman_theme_contract::v2::Color;
#[cfg(feature = "layout-shoal")]
use merman_theme_contract::v2::EdgeLabelBackground;
use serde_json::Value;

use super::{
    C4_FRAMED_FRAME_WIDTH, C4_ROUNDED_RADIUS, C4_TECHNOLOGY_GAP, C4ConfigView, C4ImageLayout,
    C4Look, C4NodeShape, C4PersonOutline, C4PreparedArtifact, C4ShapeLayout, C4SvgContext,
    C4TextBlockLayout, C4TypographyThemePlan, c4_cap_radius, c4_node_shape,
    c4_node_shape_input_bytes, c4_relation_markers, c4_sprite_is_shape, c4_text_row_offset,
    geometry::C4TextRenderPlan,
    layout::has_sprite,
    svg::{
        C4PaintItem, C4RelationShaft, RelationInk, c4_boundary_sections,
        c4_boundary_title_background_bounds, c4_include_title_plate, c4_initial_viewport,
        c4_is_external, c4_layout_bounds, c4_node_label_geometry, c4_node_label_sections,
        c4_paint_order, c4_relation_label_origin, c4_relation_shaft, c4_root_spec, c4_title,
        c4_unified_row_y_em, c4_unified_section_offset,
    },
    theme::{classic_canvas, literal_color},
    typography::C4PreparedFont,
};
#[cfg(feature = "layout-shoal")]
use super::{
    C4NativeStyle, CLASSIC_SHAFT_OUTLINE_WIDTH,
    boundary_tree::try_vec_with_capacity,
    svg::{relation_paint, routed},
    theme::readable_opaque_background,
};

#[cfg(test)]
mod tests;

/// Visits the prepared classic-look C4 paint (grid or Shoal-routed) in Parity order for
/// NativeCompact and DrawList output.
/// Uses the same viewport, canvas and optional text measurer as the C4 SVG writer.
/// Pass the model and effective config used to prepare the artifact.
pub fn with_c4_compact_scene<T>(
    artifact: &C4PreparedArtifact,
    model: &C4DiagramModel,
    effective_config: &(impl ConfigLookup + ?Sized),
    diagram_title: Option<&str>,
    context: &C4SvgContext<'_>,
    visit: impl FnOnce(&PaintScene<'_>) -> Result<T>,
) -> Result<T> {
    let work = context.work_meter;
    work.checkpoint(OperationPhase::Emit)?;
    let config = C4ConfigView::new(effective_config);
    admit(artifact, model, effective_config, &config, context)?;

    let layout = artifact.layout();
    let typography = &artifact.typography_theme;
    let cluster = &artifact.cluster_theme;
    let text_paint = &artifact.text_paint;
    let native = typography.native_style();
    let common = typography.common_css();
    work.charge_emit_work(
        1 + common.font_size_css().len().div_ceil(32) + common.font_family().len().div_ceil(32),
    )?;
    let root_size = parse_css_absolute_length_px(common.font_size_css())
        .ok_or_else(|| unsupported("C4 host-dependent root font size"))?;
    parse_css_font_stack(strip_css_important(common.font_family()))
        .ok_or_else(|| unsupported("C4 unresolved root font stack"))?;

    #[cfg(feature = "layout-shoal")]
    let shoal = context.shoal.as_ref();
    #[cfg(feature = "layout-shoal")]
    let is_shoal = shoal.is_some();
    #[cfg(not(feature = "layout-shoal"))]
    let is_shoal = false;

    let scene_canvas = cluster.resolve_canvas_background(context.canvas_background);
    let soften = native.is_some() && scene_canvas.is_some_and(|color| color.channels()[3] == 0);
    let shape_width = coordinate(native.map_or(2.0, |theme| theme.shape_width))?;
    let connector_width = coordinate(native.map_or(1.0, |theme| theme.connector_width))?;
    let radius = coordinate(native.map_or(C4_ROUNDED_RADIUS, |theme| theme.radius))?;
    let margins = {
        let padding = [config.diagram_margin_x(), config.diagram_margin_y()];
        #[cfg(feature = "layout-shoal")]
        let padding = shoal.and_then(|s| s.viewport_padding).unwrap_or(padding);
        padding
    };
    let padding = config.shape_padding();
    finite([margins[0], margins[1], padding, layout.width, layout.height])?;
    let bounds = c4_layout_bounds(layout, margins);
    finite([bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y])?;

    let fallback = DeterministicTextMeasurer::default();
    let measurer = context.legacy_boundary_measurer;
    #[cfg(feature = "layout-shoal")]
    let measurer = shoal.map(|shoal| shoal.text_measurer).or(measurer);
    let measurer = measurer.unwrap_or(&fallback);
    for title in [
        diagram_title,
        layout.title.as_deref(),
        model.title.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        work.charge_emit_work(title.len().div_ceil(32))?;
    }
    let title = c4_title(layout, model, diagram_title);
    let measured_title = title
        .filter(|_| is_shoal || native.is_some())
        .map(|title| {
            MeasuredTitle::prepare(
                title,
                &typography.title_text_style(),
                context.viewport.fit_ink_width(margins[0]),
                measurer,
                work,
            )
        })
        .transpose()?;
    let mut painted = measured_title.as_ref().map(|_| ViewportSolver::new(work));
    if let Some(viewport) = &mut painted {
        viewport.include(bounds.clone(), 0.0)?;
    }
    let (mut root, legacy_title_at) = c4_initial_viewport(
        &bounds,
        margins,
        title.is_some() && measured_title.is_none(),
        is_shoal || measured_title.is_some(),
        0.0,
    );
    let backdrop_canvas = if scene_canvas.is_none() && native.is_none() && is_shoal {
        for path in [
            ["themeVariables", "background"].as_slice(),
            ["theme"].as_slice(),
        ] {
            if let Some(value) = value_at(effective_config, path).and_then(Value::as_str) {
                work.charge_emit_work(1 + value.len().div_ceil(32))?;
            }
        }
        Some(classic_canvas(effective_config))
    } else {
        scene_canvas
    };
    let tree = cluster.tree();
    let mut backdrops = if is_shoal || native.is_some() {
        work.charge_emit_work(layout.boundaries.len())?;
        vec![backdrop_canvas.unwrap_or(Color::TRANSPARENT); layout.boundaries.len()]
    } else {
        Vec::new()
    };
    #[cfg(feature = "layout-shoal")]
    let mut relation_surfaces = (is_shoal && cluster.has_authored_background())
        .then(|| relation_paint::BoundarySurfaces::new(backdrop_canvas, work));
    #[cfg(feature = "layout-shoal")]
    let legacy_row_kind = if is_shoal {
        TextRowKind::Middle
    } else {
        TextRowKind::Mathematical
    };
    #[cfg(not(feature = "layout-shoal"))]
    let legacy_row_kind = TextRowKind::Mathematical;
    let mut texts = Vec::new();
    let mut groups = Vec::new();
    for item in c4_paint_order(tree, layout, work)? {
        work.charge_emit_work(1)?;
        let mut rows = Vec::new();
        let group = match item {
            C4PaintItem::BoundaryBackground(index) => {
                let b = &layout.boundaries[index];
                work.charge_emit_work(b.alias.len().div_ceil(32))?;
                let background = cluster.boundary_background(index, soften);
                if let Some(background) = &background {
                    work.charge_emit_work(background.fill.len().div_ceil(32))?;
                }
                let parent = tree.parent(index);
                if (is_shoal || native.is_some())
                    && let Some(parent) = parent
                {
                    let underlay = backdrops[parent];
                    backdrops[index] = background.as_ref().map_or(underlay, |background| {
                        literal_color(background.fill).map_or(Color::TRANSPARENT, |fill| {
                            fill.composite(underlay, background.opacity)
                        })
                    });
                }
                #[cfg(feature = "layout-shoal")]
                if let Some(surfaces) = &mut relation_surfaces {
                    if background.is_some() {
                        finite([b.x, b.y, b.width, b.height, b.x + b.width, b.y + b.height])?;
                    }
                    surfaces.push(index, parent, b, background.as_ref())?;
                }
                let Some(background) = background else {
                    continue;
                };
                let fill = fill(background.fill)?
                    .map(|color| opacity_color(color, background.opacity))
                    .transpose()?;
                let mut group = PositionedGroup::new(b.alias.as_str(), SceneRole::Cluster);
                group.push(rect(
                    [b.x, b.y],
                    b.width,
                    b.height,
                    boundary_radius(background.radius)?,
                    ScenePaint { fill, stroke: None },
                )?);
                group
            }
            C4PaintItem::Shape(index) => {
                let s = &layout.shapes[index];
                let source = &model.shapes[index];
                work.charge_emit_work(
                    s.alias
                        .len()
                        .saturating_add(c4_node_shape_input_bytes(source))
                        .div_ceil(32),
                )?;
                let tokens = text_paint
                    .element_paint(index)
                    .ok_or_else(|| unsupported("C4 missing element paint"))?;
                let kind = c4_node_shape(source);
                let mut group = PositionedGroup::new(s.alias.as_str(), SceneRole::Node);
                let mut surface =
                    checked_paint(&tokens.background, &tokens.border, shape_width, work)?;
                if let Some(stroke) = &mut surface.stroke {
                    // The C4 stylesheet's shape stroke-width selectors omit the framed polygon.
                    if kind == C4NodeShape::Framed {
                        stroke.width = 1.0;
                    }
                    if (is_shoal || native.is_some()) && c4_is_external(&s.type_c4_shape) {
                        stroke.dash = Some([4.0, 3.0]);
                    }
                }
                finite([s.x, s.y, s.width, s.height])?;
                let center = point([s.x + s.width / 2.0, s.y + s.height / 2.0])?;
                node_shape(
                    &mut group,
                    kind,
                    s.width.max(1.0),
                    s.height.max(1.0),
                    center,
                    radius,
                    surface,
                )?;
                let style = node_label_style(
                    s,
                    typography,
                    root_size,
                    checked_ink(&tokens.text, work)?,
                    work,
                )?;
                node_labels(&mut rows, s, kind, padding, center, style, work)?;
                group
            }
            C4PaintItem::Boundary(index) => {
                let b = &layout.boundaries[index];
                let (fill, stroke, radius) = cluster
                    .boundary_tokens(index)
                    .ok_or_else(|| unsupported("C4 missing boundary paint"))?;
                let fill = if cluster.has_separate_background(index) {
                    "none"
                } else {
                    fill
                };
                let width = native.map_or(1.0, |_| shape_width);
                let mut border = checked_paint(fill, stroke, width, work)?;
                if let Some(stroke) = &mut border.stroke
                    && model.boundaries[index].node_type.is_none()
                {
                    stroke.dash = Some([7.0, 7.0]);
                }
                let mut group = PositionedGroup::new(b.alias.as_str(), SceneRole::Cluster);
                group.push(rect(
                    [b.x, b.y],
                    b.width,
                    b.height,
                    boundary_radius(radius)?,
                    border,
                )?);
                let backdrop = backdrops.get(index).copied().unwrap_or(Color::TRANSPARENT);
                let theme_background = soften
                    .then(|| cluster.boundary_theme_background(index))
                    .flatten();
                let (color, plate) = text_paint
                    .boundary_title_paint(index, backdrop, theme_background)
                    .ok_or_else(|| unsupported("C4 missing boundary title paint"))?;
                for block in [&b.ty, &b.descr].into_iter().flatten() {
                    work.charge_emit_work(block.text.len().div_ceil(32))?;
                }
                #[cfg(feature = "layout-shoal")]
                let title_ink = if let Some(title) = shoal
                    .and_then(|shoal| shoal.routes.boundary_titles.get(index))
                    .and_then(Option::as_ref)
                {
                    let ink = title.bounds;
                    finite([ink.x0, ink.y0, ink.x1, ink.y1])?;
                    Some(Box2D::new(
                        Point2D::new(ink.x0, ink.y0),
                        Point2D::new(ink.x1, ink.y1),
                    ))
                } else {
                    None
                };
                #[cfg(not(feature = "layout-shoal"))]
                let title_ink: Option<Box2D<f64>> = None;
                let title_left =
                    title_ink.map_or(b.x, |ink| 0.5 * (ink.min.x + ink.max.x) - b.width / 2.0);
                let title_center_x = title_left + b.width / 2.0;
                let sections = c4_boundary_sections(b, typography);
                if let Some(color) = plate {
                    let plate = if let Some(ink) = title_ink {
                        Some(ink)
                    } else {
                        c4_boundary_title_background_bounds(
                            &sections,
                            Point2D::new(title_center_x, b.y),
                            context,
                        )?
                    };
                    if let Some(plate) = plate {
                        group.push(rect(
                            [plate.min.x, plate.min.y],
                            plate.width(),
                            plate.height(),
                            4.0,
                            ScenePaint {
                                fill: Some(solid(color)),
                                stroke: None,
                            },
                        )?);
                        c4_include_title_plate(&mut root, plate, painted.as_mut())?;
                    }
                }
                let fill = checked_ink(color, work)?;
                for (block, font, default_weight) in sections {
                    let Some(block) = block else { continue };
                    let font = LegacyFont::new(
                        font,
                        default_weight,
                        fill,
                        FontStyle::Normal,
                        legacy_row_kind,
                        work,
                    )?;
                    legacy_rows(
                        &mut rows,
                        block,
                        [title_center_x, b.y + block.y],
                        font,
                        block.boundary_row_widths(),
                        false,
                        work,
                    )?;
                }
                group
            }
        };
        groups.push(group);
        texts.push(GroupText::with_rows(rows));
    }

    let classic_shoal = is_shoal && native.is_none();
    let relationship_line = text_paint.relationship_line();
    #[cfg(feature = "layout-shoal")]
    let transparent_native = native.filter(|_| is_shoal && soften);
    #[cfg(feature = "layout-shoal")]
    let relation_background = transparent_native
        .filter(|theme| theme.edge_label_bg == EdgeLabelBackground::Auto)
        .map(|theme| theme.container_background);
    #[cfg(feature = "layout-shoal")]
    let relation_outline = if let Some(theme) = transparent_native {
        work.charge_emit_work(1 + relationship_line.len().div_ceil(32))?;
        Color::parse(relationship_line).ok().and_then(|stroke| {
            (stroke.channels()[3] == u8::MAX)
                .then(|| readable_opaque_background(theme.container_background, Some(stroke)))
        })
    } else {
        None
    };
    #[cfg(feature = "layout-shoal")]
    let caption_index = if let Some(geometry) = shoal {
        let mut holes = Vec::new();
        for (idx, (relation, route)) in layout
            .rels
            .iter()
            .zip(&geometry.routes.relations)
            .enumerate()
        {
            work.charge_emit_work(1)?;
            if let Some(origin) = &route.label_origin {
                finite([origin.x, origin.y])?;
            }
            if let Some(cutout) = route.shaft_cutout {
                finite([cutout.x0, cutout.y0, cutout.x1, cutout.y1])?;
            }
            let Some((ink_color, _)) = text_paint.relation_paint(idx) else {
                continue;
            };
            work.charge_emit_work(ink_color.len().div_ceil(32))?;
            if let Some(hole) =
                routed::caption_box(relation, route, relation_background.is_some(), ink_color)
            {
                finite([hole.x0, hole.y0, hole.x1, hole.y1])?;
                holes.push(hole);
            }
        }
        work.charge_emit_work(geometry.routes.boundary_titles.len())?;
        for (i, title) in geometry
            .routes
            .boundary_titles
            .iter()
            .take(layout.boundaries.len())
            .enumerate()
        {
            let Some(title) = title.as_ref().filter(|title| title.struck) else {
                continue;
            };
            finite([
                title.bounds.x0,
                title.bounds.y0,
                title.bounds.x1,
                title.bounds.y1,
            ])?;
            let backdrop = backdrops.get(i).copied().unwrap_or(Color::TRANSPARENT);
            let theme_background = soften
                .then(|| cluster.boundary_theme_background(i))
                .flatten();
            let Some((ink_color, _)) =
                text_paint.boundary_title_paint(i, backdrop, theme_background)
            else {
                continue;
            };
            work.charge_emit_work(ink_color.len().div_ceil(32))?;
            if !is_transparent_paint(ink_color) {
                holes.push(title.bounds);
            }
        }
        Some(CaptionCutouts::new(holes, work)?)
    } else {
        None
    };

    let canonical = native.and_then(|theme| theme.relation_marker());
    let mut owned_markers = Vec::new();
    let classic_markers = if native.is_none() && !layout.rels.is_empty() {
        let fill_color = if classic_shoal {
            checked_fill(relationship_line, work)?
        } else {
            Some(checked_ink(common.text_color(), work)?)
        };
        Some(classic_arrows(
            &mut owned_markers,
            ScenePaint {
                fill: fill_color,
                stroke: None,
            },
        ))
    } else {
        None
    };
    #[cfg(feature = "layout-shoal")]
    let outline_width = native.map_or(
        CLASSIC_SHAFT_OUTLINE_WIDTH,
        C4NativeStyle::routed_shaft_outline_width,
    );
    #[cfg(feature = "layout-shoal")]
    let marker_casing = canonical.and_then(|marker| marker.casing(outline_width));
    #[cfg(feature = "layout-shoal")]
    let marker_reach = marker_casing.map_or(12.0, |casing| {
        let marker = casing.routing();
        marker.depth.hypot(marker.width / 2.0)
    });
    let marker_ctx = MarkerContext {
        native: native.is_some(),
        is_shoal,
        classic_shoal,
        relationship_line,
        canonical,
        classic_markers,
        #[cfg(feature = "layout-shoal")]
        has_casing: marker_casing.is_some(),
        #[cfg(feature = "layout-shoal")]
        outline_width,
    };
    for (index, rel) in layout.rels.iter().enumerate() {
        work.charge_emit_work(1)?;
        let (text, stroke) = text_paint
            .relation_paint(index)
            .ok_or_else(|| unsupported("C4 missing relation paint"))?;
        let (marker_start, marker_end) = c4_relation_markers(&rel.rel_type);

        #[cfg(feature = "layout-shoal")]
        if let Some(shoal) = shoal {
            let route = &shoal.routes.relations[index];
            work.charge_emit_work(route.id.len().div_ceil(32))?;
            let (parsed_path, commands) = parse_shoal_path(&route.path, work)?;
            let surfaces = relation_surfaces.as_ref();
            let samples_shaft = surfaces.is_some() && text_paint.uses_default_line(index);
            let needs_geometry = samples_shaft
                || caption_index
                    .as_ref()
                    .is_some_and(|captions| !captions.is_empty());
            let geometry = if needs_geometry {
                if let Some(shafts) = shoal.shafts {
                    let shaft = &shafts[index];
                    work.charge_emit_work(shaft.segments.len())?;
                    if !shaft.bounds.is_finite()
                        || shaft.segments.iter().any(|segment| {
                            !segment.bounds.is_finite()
                                || match segment.path {
                                    kurbo::PathSeg::Line(line) => {
                                        !line.p0.is_finite() || !line.p1.is_finite()
                                    }
                                    kurbo::PathSeg::Quad(quad) => {
                                        !quad.p0.is_finite()
                                            || !quad.p1.is_finite()
                                            || !quad.p2.is_finite()
                                    }
                                    kurbo::PathSeg::Cubic(cubic) => {
                                        !cubic.p0.is_finite()
                                            || !cubic.p1.is_finite()
                                            || !cubic.p2.is_finite()
                                            || !cubic.p3.is_finite()
                                    }
                                }
                        })
                    {
                        return Err(unsupported("C4 non-finite geometry"));
                    }
                    Some(routed::ShaftGeometry::Recorded(shaft))
                } else {
                    Some(routed::ShaftGeometry::Parsed(parsed_path))
                }
            } else {
                None
            };
            let base_ink = RelationInk {
                color: stroke,
                outline: relation_outline.filter(|_| text_paint.uses_default_line(index)),
            };
            let (shaft_ink, marker_inks) = match (surfaces, geometry.as_ref()) {
                (Some(surfaces), Some(geometry)) if samples_shaft => surfaces.shaft_and_markers(
                    geometry,
                    base_ink,
                    outline_width / 2.0,
                    [marker_start, marker_end],
                    marker_casing,
                )?,
                _ => (base_ink, [base_ink; 2]),
            };
            let (label_ink, local_background) = {
                let base = RelationInk {
                    color: text,
                    outline: None,
                };
                match surfaces {
                    Some(surfaces) if text_paint.uses_default_text(index) => {
                        surfaces.caption(route, base, relation_background)?
                    }
                    _ => (base, relation_background),
                }
            };
            let shaft_paint = checked_paint("none", shaft_ink.color, connector_width, work)?;
            let rel_markers = marker_ctx.resolve(
                &mut owned_markers,
                [marker_start, marker_end],
                marker_inks,
                work,
            )?;
            let mut group = PositionedGroup::new(route.id.as_str(), SceneRole::Edge);
            let mut windowed_paths = Vec::new();
            if !commands.is_empty() {
                let holes = if let Some((captions, geometry)) = caption_index
                    .as_ref()
                    .filter(|captions| !captions.is_empty())
                    .zip(geometry.as_ref())
                {
                    let width = shaft_ink
                        .outline
                        .map_or(connector_width, |_| connector_width.max(outline_width));
                    captions.segment_holes(geometry.segments(), width / 2.0, work)?
                } else {
                    Vec::new()
                };
                let outline_paint = shaft_ink
                    .outline
                    .map(|outline_color| -> Result<_> {
                        Ok(ScenePaint {
                            fill: None,
                            stroke: Some(SceneStroke::new(
                                solid(outline_color),
                                coordinate(outline_width)?,
                            )),
                        })
                    })
                    .transpose()?;
                if holes.is_empty() {
                    if let Some(paint) = outline_paint {
                        work.charge_emit_work(commands.len())?;
                        group.path(commands.clone(), paint);
                    }
                    group.path_with_markers(commands, shaft_paint, rel_markers[0], rel_markers[1]);
                } else {
                    let bounds = Rect::new(
                        root.min_x,
                        root.min_y,
                        root.min_x + root.width,
                        root.min_y + root.height,
                    );
                    let frame = cutout_frame(bounds, &holes)?;
                    let separate_markers = if let Some(geometry) = geometry.as_ref()
                        && rel_markers.iter().any(Option::is_some)
                    {
                        let [first, last] = geometry.terminals();
                        let endpoints = [first.map(|seg| seg.start()), last.map(|seg| seg.end())];
                        rel_markers
                            .into_iter()
                            .zip(endpoints)
                            .any(|(marker, endpoint)| {
                                marker.is_some()
                                    && endpoint.is_some_and(|end| {
                                        cutout::marker_overlaps(&holes, end, marker_reach)
                                    })
                            })
                    } else {
                        false
                    };
                    if let Some(paint) = outline_paint {
                        work.charge_emit_work(commands.len().saturating_add(holes.len()))?;
                        windowed_paths.push(OwnedWindowedPath {
                            commands: commands.clone(),
                            paint,
                            start_marker: None,
                            end_marker: None,
                            frame,
                            cutouts: holes.clone(),
                            separate_markers: false,
                        });
                    }
                    work.charge_emit_work(commands.len().saturating_add(holes.len()))?;
                    windowed_paths.push(OwnedWindowedPath {
                        commands,
                        paint: shaft_paint,
                        start_marker: rel_markers[0],
                        end_marker: rel_markers[1],
                        frame,
                        cutouts: holes,
                        separate_markers,
                    });
                }
            }
            let mut rows = Vec::new();
            if let Some(origin) = &route.label_origin {
                finite([origin.x, origin.y])?;
                let backing = routed::label_backing(rel, route, local_background, label_ink.color);
                let label_outline = backing.as_ref().map_or(label_ink.outline, |backing| {
                    backing.outline_text.then_some(backing.fill)
                });
                if label_outline.is_some() {
                    return Err(unsupported("C4 Shoal stroked relation label"));
                }
                if let Some(backing) = backing {
                    let box_bounds = backing.bounds;
                    finite([box_bounds.x0, box_bounds.y0, box_bounds.x1, box_bounds.y1])?;
                    if box_bounds.width().is_finite()
                        && box_bounds.height().is_finite()
                        && box_bounds.width() > 0.0
                        && box_bounds.height() > 0.0
                    {
                        return Err(unsupported("C4 Shoal relation label backplate"));
                    }
                }
                let fill = checked_ink(label_ink.color, work)?;
                let font = LegacyFont::new(
                    typography.message_font(),
                    "normal",
                    fill,
                    FontStyle::Normal,
                    TextRowKind::Middle,
                    work,
                )?;
                if let Some(reference) = route.label_reference.as_deref() {
                    finite([reference.width, reference.y])?;
                    legacy_rows(
                        &mut rows,
                        reference,
                        [origin.x, origin.y + reference.y],
                        font,
                        &[],
                        false,
                        work,
                    )?;
                }
                finite([rel.label.width, rel.label.y])?;
                legacy_rows(
                    &mut rows,
                    &rel.label,
                    [origin.x, origin.y + rel.label.y],
                    font,
                    &[],
                    false,
                    work,
                )?;
                if let Some(tech) = &rel.techn {
                    work.charge_emit_work(tech.text.len().div_ceil(32))?;
                    if !tech.text.trim().is_empty() {
                        finite([tech.width, tech.y])?;
                        let italic = LegacyFont {
                            style: font.style.base.with_font_style(FontStyle::Italic),
                            ..font
                        };
                        legacy_rows(
                            &mut rows,
                            tech,
                            [origin.x, origin.y + tech.y],
                            italic,
                            &[],
                            true,
                            work,
                        )?;
                    }
                }
            }
            let tooltip = relation_tooltip(model, index, group.id.as_ref(), work)?;
            groups.push(group);
            texts.push(GroupText {
                windowed_paths,
                rows,
                tooltip,
            });
            continue;
        }

        let shaft_paint = checked_paint("none", stroke, connector_width, work)?;
        let shaft_ink = RelationInk {
            color: stroke,
            outline: None,
        };
        let [start_marker, end_marker] = marker_ctx.resolve(
            &mut owned_markers,
            [marker_start, marker_end],
            [shaft_ink; 2],
            work,
        )?;
        let id = format!("c4-rel-{index}");
        let mut group = PositionedGroup::new(id, SceneRole::Edge);
        let trim = canonical.map_or(0.0, |spec| spec.routing().trim);
        let trim = [marker_start, marker_end].map(|marked| if marked { trim } else { 0.0 });
        finite([
            rel.start_point.x,
            rel.start_point.y,
            rel.end_point.x,
            rel.end_point.y,
        ])?;
        let shaft = c4_relation_shaft(rel, index, native.map(|theme| theme.edge_style), trim);
        group.path_with_markers(
            shaft_commands(shaft)?,
            shaft_paint,
            start_marker,
            end_marker,
        );

        for offset in [&rel.offset_x, &rel.offset_y].into_iter().flatten() {
            match offset {
                C4RelationOffset::Number(offset) => finite([*offset])?,
                C4RelationOffset::String(offset) => {
                    work.charge_emit_work(1 + offset.len().div_ceil(32))?
                }
            }
        }
        let [x, y] = c4_relation_label_origin(rel);
        finite([x, y, rel.label.width])?;
        let mut rows = Vec::new();
        let fill = checked_ink(text, work)?;
        let font = LegacyFont::new(
            typography.message_font(),
            "normal",
            fill,
            FontStyle::Normal,
            TextRowKind::Mathematical,
            work,
        )?;
        legacy_rows(
            &mut rows,
            &rel.label,
            [x + rel.label.width / 2.0, y],
            font,
            &[],
            false,
            work,
        )?;
        if let Some(tech) = &rel.techn {
            work.charge_emit_work(tech.text.len().div_ceil(32))?;
            if !tech.text.trim().is_empty() {
                finite([tech.width])?;
                let at = [
                    x + rel.label.width.max(tech.width) / 2.0,
                    y + font.row_size + C4_TECHNOLOGY_GAP,
                ];
                let italic = LegacyFont {
                    style: font.style.base.with_font_style(FontStyle::Italic),
                    ..font
                };
                legacy_rows(&mut rows, tech, at, italic, &[], true, work)?;
            }
        }
        // The classic grid SVG only exposes relationship descriptions as native tooltip metadata.
        let tooltip = if native.is_some() {
            relation_tooltip(model, index, group.id.as_ref(), work)?
        } else {
            None
        };
        groups.push(group);
        texts.push(GroupText {
            #[cfg(feature = "layout-shoal")]
            windowed_paths: Vec::new(),
            rows,
            tooltip,
        });
    }

    if let Some(title) = title {
        let (family, weight, color) =
            native.map_or((common.font_family(), None, common.text_color()), |theme| {
                (
                    theme.title_family.as_str(),
                    Some(theme.title_weight),
                    theme.title_ink.as_str(),
                )
            });
        let style = label_style(family, root_size, weight, checked_ink(color, work)?);
        let mut rows = Vec::new();
        if let (Some(title), Some(viewport)) = (&measured_title, &mut painted) {
            let [x, y] = viewport.place_title(title.extents(), 12.0)?;
            for (i, (text, &width)) in title.lines().iter().zip(title.widths()).enumerate() {
                work.charge_emit_work(1 + text.len().div_ceil(32))?;
                rows.push(TextRow {
                    text: svg_whitespace(sanitize_xml(Cow::Borrowed(text))),
                    at: point([x, y + i as f64 * title.row_step()])?,
                    style,
                    anchor: SceneTextAnchor::Middle,
                    kind: TextRowKind::Alphabetic,
                    width: exact_width(width)?,
                    reserved_x: None,
                });
            }
        } else {
            rows.push(TextRow {
                text: visible_text(title, work)?,
                at: point(legacy_title_at)?,
                style,
                anchor: SceneTextAnchor::Start,
                kind: TextRowKind::Alphabetic,
                width: None,
                reserved_x: None,
            });
        }
        groups.push(PositionedGroup::new("title", SceneRole::Annotation));
        texts.push(GroupText::with_rows(rows));
    }

    let spec = c4_root_spec(root, painted, margins, layout.use_max_width);
    let view = context
        .viewport
        .plan(spec)?
        .view_box()
        .ok_or_else(|| unsupported("C4 missing viewBox"))?;
    let [x, y] = point([view.min_x, view.min_y])?;
    let [width, height] = point([view.width, view.height])?;
    if width <= 0.0 || height <= 0.0 {
        return Err(unsupported("C4 viewport dimensions"));
    }
    let viewport = SceneViewport {
        view_box: SceneBox {
            x,
            y,
            width,
            height,
        },
        width,
        height,
        canvas: scene_canvas
            .filter(|color| color.channels()[3] != 0)
            .map(solid),
    };
    let title = metadata_text(model.acc_title.as_deref(), true, work)?;
    let description = metadata_text(model.acc_descr.as_deref(), false, work)?;
    let metadata = SceneMetadata {
        title: title.as_deref(),
        description: description.as_deref(),
    };
    for (group, text) in groups.iter_mut().zip(&texts) {
        if let Some((owner_id, tooltip)) = &text.tooltip {
            group.interaction = Some(SceneInteraction {
                owner_id,
                href: None,
                target: None,
                tooltip: Some(tooltip),
            });
        }
        #[cfg(feature = "layout-shoal")]
        for path in &text.windowed_paths {
            group.push(SceneItem::WindowedPath {
                path: ScenePath {
                    commands: &path.commands,
                    paint: path.paint,
                    start_marker: path.start_marker,
                    end_marker: path.end_marker,
                },
                window: SceneClipWindow {
                    frame: path.frame,
                    cutouts: &path.cutouts,
                    circle_cutouts: &[],
                    separate_markers: path.separate_markers,
                },
            });
        }
        for row in &text.rows {
            row.position(group, measurer, work)?;
        }
    }
    let markers: Vec<SceneMarker<'_>> = owned_markers
        .iter()
        .map(|marker| {
            #[cfg(feature = "layout-shoal")]
            if let Some(foreground) = &marker.foreground {
                return SceneMarker {
                    commands: &marker.underlay,
                    extra_parts: std::slice::from_ref(foreground),
                    ..marker.spec
                };
            }
            marker.spec
        })
        .collect();
    with_scene_and_markers(&groups, &markers, viewport, metadata, work, visit)
}

fn admit(
    artifact: &C4PreparedArtifact,
    model: &C4DiagramModel,
    config: &(impl ConfigLookup + ?Sized),
    c4: &C4ConfigView<'_>,
    context: &C4SvgContext<'_>,
) -> Result<()> {
    let work = context.work_meter;
    crate::require_rough_svg(
        "c4",
        c4.look().is_hand_drawn()
            || artifact
                .typography_theme
                .native_style()
                .is_some_and(|style| {
                    style.edge_style == merman_theme_contract::v2::EdgeStyle::Sketch
                }),
    )?;
    if c4.look() != C4Look::Classic {
        return Err(unsupported("C4 non-classic look"));
    }
    #[cfg(feature = "layout-shoal")]
    {
        if artifact.uses_shoal && !context.has_shoal_routes() {
            return Err(unsupported("C4 missing Shoal routes"));
        }
        if let Some(shoal) = &context.shoal {
            let expected = artifact.layout().rels.len();
            if shoal.routes.relations.len() != expected
                || shoal.shafts.is_some_and(|shafts| shafts.len() != expected)
            {
                return Err(unsupported("C4 Shoal route count disagrees with layout"));
            }
            work.charge_emit_work(shoal.rough_centerlines.len())?;
            if shoal.rough_centerlines.iter().any(Option::is_some) {
                return Err(unsupported("C4 hand-drawn Shoal route"));
            }
        }
    }
    if let Some(css) = config.get("themeCSS").filter(|css| !css.is_null()) {
        let css = css
            .as_str()
            .ok_or_else(|| unsupported("C4 authored theme CSS"))?;
        work.charge_emit_work(1 + css.len().div_ceil(32))?;
        if !matches!(css.trim(), "" | "{ /* ERROR: Unbalanced CSS */ }") {
            return Err(unsupported("C4 authored theme CSS"));
        }
    }
    if let Some(theme) = artifact.typography_theme.native_style() {
        if !theme.flat_elevation {
            return Err(unsupported("C4 Theme v2 elevation"));
        }
        if theme.gradient_canvas && context.canvas_background.is_none() {
            return Err(unsupported("C4 gradient canvas"));
        }
    }
    // Preparation resolves an explicitly authored absolute `themeVariables.fontSize` before root
    // `fontSize`, so an overridden root relative size does not affect the prepared diagram.
    let theme_font_size_won = artifact.typography_theme.theme_font_size_overrides_root();
    for path in [
        ["fontSize"].as_slice(),
        &["themeVariables", "fontSize"],
        &["c4", "messageFontSize"],
        &["c4", "boundaryFontSize"],
    ] {
        if path == ["fontSize"] && theme_font_size_won {
            continue;
        }
        if let Some(size) = value_at(config, path).and_then(Value::as_str) {
            work.charge_emit_work(1 + size.len().div_ceil(32))?;
            if CssValueAnalysis::font_size_depends_on_root(size)
                || is_viewport_relative_font_size(size)
                || path == ["fontSize"] && strip_css_important(size).ends_with('%')
            {
                return Err(unsupported("C4 host-dependent font size"));
            }
        }
    }
    let layout = artifact.layout();
    if layout.shapes.len() != model.shapes.len()
        || layout.boundaries.len() != model.boundaries.len()
        || layout.rels.len() != model.rels.len()
    {
        return Err(unsupported("C4 layout and model record counts disagree"));
    }
    for (image, sprite, link, shape_sprite) in model
        .shapes
        .iter()
        .zip(&layout.shapes)
        .map(|(source, layout)| (Some(&layout.image), &source.sprite, &source.link, true))
        .chain(
            model
                .boundaries
                .iter()
                .zip(&layout.boundaries)
                .map(|(source, layout)| (Some(&layout.image), &source.sprite, &source.link, false)),
        )
        .chain(
            model
                .rels
                .iter()
                .map(|source| (None, &source.sprite, &source.link, false)),
        )
    {
        work.charge_emit_work(1)?;
        if let Some(C4ImageLayout { width, height, y }) = image {
            finite([*width, *height, *y])?;
            if *width != 0.0 || *height != 0.0 {
                return Err(unsupported("C4 image layout"));
            }
        }
        for value in [sprite, link] {
            if let Some(Value::String(text)) = value {
                work.charge_emit_work(text.len().div_ceil(32))?;
            }
        }
        if has_sprite(link) {
            return Err(unsupported("C4 navigation link"));
        }
        if has_sprite(sprite) && !(shape_sprite && sprite.as_ref().is_some_and(c4_sprite_is_shape))
        {
            return Err(unsupported("C4 external sprite image"));
        }
    }
    Ok(())
}

fn shaft_commands(shaft: C4RelationShaft) -> Result<Vec<ScenePathCommand>> {
    use ScenePathCommand::{LineTo, MoveTo, QuadTo};
    Ok(match shaft {
        C4RelationShaft::Line(a, b) => vec![MoveTo(point(a)?), LineTo(point(b)?)],
        C4RelationShaft::Quadratic(a, control, b) => vec![
            MoveTo(point(a)?),
            QuadTo {
                control: point(control)?,
                end: point(b)?,
            },
        ],
        C4RelationShaft::Orthogonal(a, mid, b) => vec![
            MoveTo(point(a)?),
            LineTo(point([mid, a[1]])?),
            LineTo(point([mid, b[1]])?),
            LineTo(point(b)?),
        ],
    })
}

struct OwnedMarker {
    spec: SceneMarker<'static>,
    #[cfg(feature = "layout-shoal")]
    underlay: Vec<ScenePathCommand>,
    #[cfg(feature = "layout-shoal")]
    foreground: Option<SceneMarkerPart<'static>>,
}

impl OwnedMarker {
    fn simple(spec: SceneMarker<'static>) -> Self {
        Self {
            spec,
            #[cfg(feature = "layout-shoal")]
            underlay: Vec::new(),
            #[cfg(feature = "layout-shoal")]
            foreground: None,
        }
    }
}

#[derive(Clone, Copy)]
struct MarkerContext<'a> {
    native: bool,
    is_shoal: bool,
    classic_shoal: bool,
    relationship_line: &'a str,
    canonical: Option<CanonicalMarkerSpec>,
    classic_markers: Option<[SceneMarkerRef; 2]>,
    #[cfg(feature = "layout-shoal")]
    has_casing: bool,
    #[cfg(feature = "layout-shoal")]
    outline_width: f64,
}

impl MarkerContext<'_> {
    fn resolve(
        &self,
        markers: &mut Vec<OwnedMarker>,
        active: [bool; 2],
        inks: [RelationInk<'_>; 2],
        work: &OperationWorkMeter,
    ) -> Result<[Option<SceneMarkerRef>; 2]> {
        let has_outline = inks.iter().any(|item| item.outline.is_some());
        let custom_classic = self.classic_shoal
            && (has_outline || inks.iter().any(|item| item.color != self.relationship_line));
        let mut resolved = [None; 2];
        for (index, ((enabled, start), marker_ink)) in
            active.into_iter().zip([true, false]).zip(inks).enumerate()
        {
            if !enabled {
                continue;
            }
            resolved[index] = Some(if let Some(spec) = self.canonical {
                #[cfg(feature = "layout-shoal")]
                if let Some(outline) = marker_ink.outline.filter(|_| self.has_casing) {
                    resolved[index] = Some(push_cased_canonical_marker(
                        markers,
                        spec,
                        marker_ink.color,
                        outline,
                        self.outline_width,
                        work,
                    )?);
                    continue;
                }
                let reference = SceneMarkerRef(markers.len());
                markers.push(OwnedMarker::simple(
                    spec.compact(checked_ink(marker_ink.color, work)?),
                ));
                reference
            } else if self.native || has_outline {
                classic_arrow_with_ink(
                    markers,
                    start,
                    marker_ink.color,
                    marker_ink.outline,
                    self.is_shoal,
                    work,
                )?
            } else if custom_classic {
                push_classic_arrow(
                    markers,
                    start,
                    if start { 1.0 } else { 9.0 },
                    None,
                    ScenePaint {
                        fill: checked_fill(marker_ink.color, work)?,
                        stroke: None,
                    },
                )
            } else {
                let refs = self
                    .classic_markers
                    .ok_or_else(|| unsupported("C4 missing relation marker"))?;
                refs[usize::from(!start)]
            });
        }
        Ok(resolved)
    }
}

fn push_classic_arrow(
    markers: &mut Vec<OwnedMarker>,
    start: bool,
    ref_x: f64,
    overflow_visible: Option<bool>,
    paint: ScenePaint,
) -> SceneMarkerRef {
    use ScenePathCommand::{Close, LineTo, MoveTo};
    const START: &[ScenePathCommand] = &[
        MoveTo([10.0, 0.0]),
        LineTo([0.0, 5.0]),
        LineTo([10.0, 10.0]),
        Close,
    ];
    const END: &[ScenePathCommand] = &[
        MoveTo([0.0, 0.0]),
        LineTo([10.0, 5.0]),
        LineTo([0.0, 10.0]),
        Close,
    ];
    let reference = SceneMarkerRef(markers.len());
    markers.push(OwnedMarker::simple(SceneMarker {
        reference: [ref_x, 5.0],
        width: 12.0,
        height: 12.0,
        view_box: None,
        units: SceneMarkerUnits::UserSpaceOnUse,
        orient: SceneMarkerOrient::Auto,
        round_stroke: false,
        overflow_visible,
        commands: if start { START } else { END },
        paint,
        extra_parts: &[],
    }));
    reference
}

fn classic_arrows(markers: &mut Vec<OwnedMarker>, paint: ScenePaint) -> [SceneMarkerRef; 2] {
    [
        push_classic_arrow(markers, true, 1.0, None, paint),
        push_classic_arrow(markers, false, 9.0, None, paint),
    ]
}

fn classic_arrow_with_ink(
    markers: &mut Vec<OwnedMarker>,
    start: bool,
    color: &str,
    outline: Option<Color>,
    is_shoal: bool,
    work: &OperationWorkMeter,
) -> Result<SceneMarkerRef> {
    let stroke = color.trim();
    let visible_stroke = !stroke.is_empty()
        && !stroke.eq_ignore_ascii_case("none")
        && !stroke.eq_ignore_ascii_case("transparent");
    let rounded = is_shoal && visible_stroke;
    let ref_x = match (start, rounded) {
        (true, true) => 0.5,
        (true, false) => 1.0,
        (false, true) => 9.5,
        (false, false) => 9.0,
    };
    let fill_color = checked_fill(color, work)?;
    let stroke_color = match outline {
        Some(outline) => Some(solid(outline)),
        None => fill_color,
    };
    let paint = ScenePaint {
        fill: fill_color,
        stroke: stroke_color.map(|color| SceneStroke {
            line_join: if rounded {
                SceneLineJoin::Round
            } else {
                SceneLineJoin::Miter
            },
            ..SceneStroke::new(color, 1.0)
        }),
    };
    Ok(push_classic_arrow(
        markers,
        start,
        ref_x,
        rounded.then_some(true),
        paint,
    ))
}

#[cfg(feature = "layout-shoal")]
fn push_cased_canonical_marker(
    markers: &mut Vec<OwnedMarker>,
    spec: CanonicalMarkerSpec,
    color: &str,
    outline: Color,
    outline_width: f64,
    work: &OperationWorkMeter,
) -> Result<SceneMarkerRef> {
    let mut compact = spec.compact(checked_ink(color, work)?);
    work.charge_emit_work(compact.commands.len())?;
    let scale = compact
        .view_box
        .map_or(1.0, |bounds| bounds.width / compact.width);
    let casing_width = coordinate(outline_width * scale)?;
    let stroke_width = compact.paint.stroke.map_or(0.0, |stroke| stroke.width);
    let setback = coordinate((casing_width - stroke_width) / 2.0)?;
    let underlay = translate_marker_commands(compact.commands, -setback)?;
    let foreground = SceneMarkerPart {
        commands: compact.commands,
        paint: compact.paint,
    };
    compact.paint = ScenePaint {
        fill: None,
        stroke: Some(SceneStroke {
            line_cap: SceneLineCap::Round,
            line_join: SceneLineJoin::Round,
            ..SceneStroke::new(solid(outline), casing_width)
        }),
    };
    compact.overflow_visible = Some(true);
    let reference = SceneMarkerRef(markers.len());
    markers.push(OwnedMarker {
        spec: compact,
        underlay,
        foreground: Some(foreground),
    });
    Ok(reference)
}

#[cfg(feature = "layout-shoal")]
fn translate_marker_commands(
    commands: &[ScenePathCommand],
    dx: f64,
) -> Result<Vec<ScenePathCommand>> {
    commands
        .iter()
        .map(|&command| {
            Ok(match command {
                ScenePathCommand::MoveTo(p) => ScenePathCommand::MoveTo(point([p[0] + dx, p[1]])?),
                ScenePathCommand::LineTo(p) => ScenePathCommand::LineTo(point([p[0] + dx, p[1]])?),
                ScenePathCommand::QuadTo { control, end } => ScenePathCommand::QuadTo {
                    control: point([control[0] + dx, control[1]])?,
                    end: point([end[0] + dx, end[1]])?,
                },
                ScenePathCommand::CubicTo {
                    control1,
                    control2,
                    end,
                } => ScenePathCommand::CubicTo {
                    control1: point([control1[0] + dx, control1[1]])?,
                    control2: point([control2[0] + dx, control2[1]])?,
                    end: point([end[0] + dx, end[1]])?,
                },
                ScenePathCommand::ArcTo {
                    radii,
                    x_axis_rotation_deg,
                    large_arc,
                    clockwise,
                    end,
                } => ScenePathCommand::ArcTo {
                    radii,
                    x_axis_rotation_deg,
                    large_arc,
                    clockwise,
                    end: point([end[0] + dx, end[1]])?,
                },
                ScenePathCommand::Close => ScenePathCommand::Close,
            })
        })
        .collect()
}

#[cfg(feature = "layout-shoal")]
fn parse_shoal_path(
    d: &str,
    work: &OperationWorkMeter,
) -> Result<(BezPath, Vec<ScenePathCommand>)> {
    work.charge_emit_work(1 + d.len().div_ceil(16))?;
    let path = BezPath::from_svg(d).map_err(|_| unsupported("C4 invalid Shoal relation path"))?;
    let elements = path.elements();
    work.charge_emit_work(elements.len())?;
    let mut commands = try_vec_with_capacity(elements.len())?;
    for (index, element) in elements.iter().enumerate() {
        if index.is_multiple_of(64) {
            work.checkpoint(OperationPhase::Emit)?;
        }
        let command = match *element {
            PathEl::MoveTo(end) => ScenePathCommand::MoveTo(point([end.x, end.y])?),
            PathEl::LineTo(end) => ScenePathCommand::LineTo(point([end.x, end.y])?),
            PathEl::QuadTo(control, end) => ScenePathCommand::QuadTo {
                control: point([control.x, control.y])?,
                end: point([end.x, end.y])?,
            },
            PathEl::CurveTo(first, second, end) => ScenePathCommand::CubicTo {
                control1: point([first.x, first.y])?,
                control2: point([second.x, second.y])?,
                end: point([end.x, end.y])?,
            },
            PathEl::ClosePath => ScenePathCommand::Close,
        };
        commands.push(command);
    }
    if !commands.is_empty() && !matches!(commands[0], ScenePathCommand::MoveTo(_)) {
        return Err(unsupported("C4 invalid Shoal relation path"));
    }
    Ok((path, commands))
}

#[cfg(feature = "layout-shoal")]
fn cutout_frame(bounds: Rect, holes: &[Rect]) -> Result<Rect> {
    finite([bounds.x0, bounds.y0, bounds.x1, bounds.y1])?;
    let frame = holes
        .iter()
        .copied()
        .filter(|gap| gap.is_finite() && gap.x0 < gap.x1 && gap.y0 < gap.y1)
        .fold(bounds.abs(), |acc, gap| acc.union(gap))
        .inflate(1.0, 1.0);
    finite([frame.x0, frame.y0, frame.x1, frame.y1])?;
    if canonicalize_number(frame.x0) >= canonicalize_number(frame.x1)
        || canonicalize_number(frame.y0) >= canonicalize_number(frame.y1)
    {
        return Err(unsupported("C4 invalid shaft cutout frame"));
    }
    Ok(frame)
}

fn relation_tooltip<'a>(
    model: &'a C4DiagramModel,
    index: usize,
    owner_id: &str,
    work: &OperationWorkMeter,
) -> Result<Option<(String, Cow<'a, str>)>> {
    let Some(text) = model.rels[index].descr.as_ref() else {
        return Ok(None);
    };
    let text = text.as_str();
    work.charge_emit_work(text.len().div_ceil(32))?;
    Ok(
        metadata_text((!text.trim().is_empty()).then_some(text), false, work)?
            .map(|text| (owner_id.to_owned(), text)),
    )
}

fn node_shape(
    group: &mut PositionedGroup<'_>,
    kind: C4NodeShape,
    width: f64,
    height: f64,
    center: [f64; 2],
    radius: f64,
    paint: ScenePaint,
) -> Result<()> {
    use ScenePathCommand::{ArcTo, LineTo, MoveTo};
    let at = |local| translated(center, local);
    match kind {
        C4NodeShape::Rounded => group.push(rect(
            at([-width / 2.0, -height / 2.0])?,
            width,
            height,
            radius,
            paint,
        )?),
        C4NodeShape::Framed => {
            let origin = at([-width / 2.0, height / 2.0])?;
            let inset = C4_FRAMED_FRAME_WIDTH;
            let inner = width - 2.0 * inset;
            let right = width - inset;
            let vertices = [
                [0.0, 0.0],
                [inner, 0.0],
                [inner, -height],
                [0.0, -height],
                [0.0, 0.0],
                [-inset, 0.0],
                [right, 0.0],
                [right, -height],
                [-inset, -height],
                [-inset, 0.0],
            ];
            group.polygon(
                vertices
                    .into_iter()
                    .map(|p| translated(origin, p))
                    .collect::<Result<_>>()?,
                paint,
            );
        }
        C4NodeShape::Person => {
            let outline = C4PersonOutline::new(width, height);
            group.push(rect(
                at([-width / 2.0, outline.body_top])?,
                width,
                outline.body_height,
                outline.body_radius,
                paint,
            )?);
            group.push(SceneItem::Circle(SceneCircle {
                center: at([0.0, outline.head_y])?,
                radius: coordinate(outline.head_radius)?,
                paint,
            }));
        }
        C4NodeShape::Cylinder => {
            let ry = c4_cap_radius(width);
            let body = (height - 2.0 * ry).max(1.0);
            let origin = at([-width / 2.0, -(body / 2.0 + ry)])?;
            let radii = point([width / 2.0, ry])?;
            let [width, body] = point([width, body])?;
            let ry = radii[1];
            let point = |x, y| translated(origin, [x, y]);
            let arc = |x, y| -> Result<_> {
                Ok(ArcTo {
                    radii,
                    x_axis_rotation_deg: 0.0,
                    large_arc: false,
                    clockwise: false,
                    end: point(x, y)?,
                })
            };
            group.path(
                vec![
                    MoveTo(point(0.0, ry)?),
                    arc(width, ry)?,
                    arc(0.0, ry)?,
                    LineTo(point(0.0, ry + body)?),
                    arc(width, ry + body)?,
                    LineTo(point(width, ry)?),
                ],
                paint,
            );
        }
        C4NodeShape::HorizontalCylinder => {
            let origin = at([-width / 2.0, height / 2.0])?;
            let radii = point([c4_cap_radius(height), height / 2.0])?;
            let [width, height] = point([width, height])?;
            let point = |x, y| translated(origin, [x, y]);
            let arc = |clockwise, x, y| -> Result<_> {
                Ok(ArcTo {
                    radii,
                    x_axis_rotation_deg: 0.0,
                    large_arc: false,
                    clockwise,
                    end: point(x, y)?,
                })
            };
            group.path(
                vec![
                    MoveTo(point(0.0, 0.0)?),
                    arc(true, 0.0, -height)?,
                    LineTo(point(width, -height)?),
                    arc(true, width, 0.0)?,
                    MoveTo(point(width, -height)?),
                    arc(false, width, 0.0)?,
                    LineTo(point(0.0, 0.0)?),
                ],
                paint,
            );
        }
    }
    Ok(())
}

fn node_label_style<'a>(
    shape: &C4ShapeLayout,
    typography: &'a C4TypographyThemePlan,
    root_size: f64,
    fill: SceneColor,
    work: &OperationWorkMeter,
) -> Result<LabelStyle<'a>> {
    let name = &shape.type_c4_shape;
    work.charge_emit_work(1 + name.len().div_ceil(32))?;
    if name
        .chars()
        .any(|c| c.is_ascii_whitespace() || !is_xml_1_0_char(c))
    {
        return Err(unsupported("C4 invalid element class"));
    }
    // Only standard types receive a font rule in the SVG stylesheet.
    if !super::C4_ELEMENT_TYPES.contains(&name.as_str()) {
        return Ok(LabelStyle {
            family: strip_css_important(typography.common_css().font_family()),
            size: root_size,
            weight: None,
            fill,
        });
    }
    let font = &typography
        .element_style(name)
        .ok_or_else(|| unsupported("C4 missing element font"))?
        .font;
    let family = font_family(font)?;
    if let Some(size) = font.element_font_size_css() {
        work.charge_emit_work(size.len().div_ceil(32))?;
    }
    let size = font
        .compact_element_size()
        .ok_or_else(|| unsupported("C4 host-dependent element font size"))?;
    let weight = font_weight(font.measurement_style.font_weight.as_deref(), work)?;
    Ok(LabelStyle {
        family: strip_css_important(family),
        size,
        weight,
        fill,
    })
}

fn node_labels<'a>(
    rows: &mut Vec<TextRow<'a>>,
    shape: &C4ShapeLayout,
    kind: C4NodeShape,
    padding: f64,
    center: [f64; 2],
    style: LabelStyle<'a>,
    work: &OperationWorkMeter,
) -> Result<()> {
    for block in [
        Some(&shape.label),
        Some(&shape.type_block),
        shape.descr.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        work.charge_emit_work(1 + block.text.len().div_ceil(32))?;
        finite([block.width, block.height])?;
    }
    let sections = c4_node_label_sections(shape);
    let (width, offset) = c4_node_label_geometry(shape, kind, padding, &sections);
    let origin = translated(center, offset)?;
    let styles = [
        LabelStyle {
            weight: Some(700),
            ..style
        },
        LabelStyle {
            size: 0.75 * style.size,
            ..style
        },
        LabelStyle {
            size: 0.82 * style.size,
            ..style
        },
    ]
    .map(|style| style.with_font_style(FontStyle::Normal));
    let mut section_y = 0.0;
    for (block, style) in sections.into_iter().zip(styles) {
        let Some(block) = block else { continue };
        if !block.text.trim().is_empty() {
            let Some(C4TextRenderPlan::Unified(plan)) = &block.render_plan else {
                return Err(unsupported("C4 missing unified text rows"));
            };
            let [x, y] = translated(
                origin,
                c4_unified_section_offset(block, plan, width, section_y),
            )?;
            for (index, row) in plan.rows.iter().enumerate() {
                let row_em = canonicalize_number(c4_unified_row_y_em(index)) + 1.1;
                rows.push(TextRow {
                    text: Cow::Owned(unified_row_text(&row.words, work)?),
                    at: point([x, y + row_em * style.base.size])?,
                    style,
                    anchor: SceneTextAnchor::Middle,
                    kind: TextRowKind::Alphabetic,
                    width: None,
                    reserved_x: row.reserved_x,
                });
            }
        }
        section_y += block.height + 3.0;
    }
    Ok(())
}

fn unified_row_text(words: &[String], work: &OperationWorkMeter) -> Result<String> {
    let mut row = String::new();
    for (index, word) in words.iter().enumerate() {
        work.charge_emit_work(1 + word.len().div_ceil(32))?;
        if index > 0 {
            row.push(' ');
        }
        // Parity decodes each inner tspan independently before emitting the outer row.
        let visible = decode_svg_text_content_entities(word);
        let decoded = decode_mermaid_entities_for_render_text(&visible);
        row.extend(decoded.chars().filter(|&ch| is_xml_1_0_char(ch)));
    }
    Ok(svg_whitespace(Cow::Owned(row)).into_owned())
}

#[derive(Clone, Copy)]
struct LegacyFont<'a> {
    row_size: f64,
    style: StyledLabelStyle<'a>,
    kind: TextRowKind,
}

impl<'a> LegacyFont<'a> {
    fn new(
        font: &'a C4PreparedFont,
        default_weight: &str,
        fill: SceneColor,
        slant: FontStyle,
        kind: TextRowKind,
        work: &OperationWorkMeter,
    ) -> Result<Self> {
        let row_size = font
            .css_font_size_px
            .ok_or_else(|| unsupported("C4 missing legacy text size"))?;
        finite([row_size, font.measurement_style.font_size])?;
        let family = font_family(font)?;
        let weight = font_weight(
            Some(
                font.measurement_style
                    .font_weight
                    .as_deref()
                    .unwrap_or(default_weight),
            ),
            work,
        )?;
        let style = label_style(family, font.measurement_style.font_size, weight, fill)
            .base
            .with_font_style(slant);
        Ok(Self {
            row_size,
            style,
            kind,
        })
    }
}

fn legacy_rows<'a>(
    rows: &mut Vec<TextRow<'a>>,
    block: &'a C4TextBlockLayout,
    [x, y]: [f64; 2],
    font: LegacyFont<'a>,
    widths: &[f64],
    bracketed: bool,
    work: &OperationWorkMeter,
) -> Result<()> {
    let line_count = block.line_count;
    work.charge_emit_work(line_count.saturating_add(block.text.len()))?;
    let lines = split_mermaid_common_br_lines(&block.text);
    if lines.len() != line_count {
        return Err(unsupported("C4 legacy text row count"));
    }
    let [x, y] = point([x, y])?;
    for (i, line) in lines.into_iter().enumerate() {
        let dy = coordinate(c4_text_row_offset(i, line_count, font.row_size))?;
        let prefix = if bracketed && i == 0 { "[" } else { "" };
        let suffix = if bracketed && i + 1 == line_count {
            "]"
        } else {
            ""
        };
        let text = if prefix.is_empty() && suffix.is_empty() {
            visible_text(line, work)?
        } else {
            Cow::Owned(visible_text(&format!("{prefix}{line}{suffix}"), work)?.into_owned())
        };
        rows.push(TextRow {
            text,
            at: point([x, y + dy])?,
            style: font.style,
            anchor: SceneTextAnchor::Middle,
            kind: font.kind,
            width: exact_width(widths.get(i).copied().unwrap_or(0.0))?,
            reserved_x: None,
        });
    }
    Ok(())
}

fn font_family(font: &C4PreparedFont) -> Result<&str> {
    font.measurement_style
        .font_family
        .as_deref()
        .ok_or_else(|| unsupported("C4 missing font family"))
}

fn font_weight(weight: Option<&str>, work: &OperationWorkMeter) -> Result<Option<u16>> {
    weight
        .map(|weight| {
            work.charge_emit_work(1 + weight.len().div_ceil(32))?;
            let weight = strip_css_important(weight);
            if weight.eq_ignore_ascii_case("inherit")
                || weight.eq_ignore_ascii_case("unset")
                || weight.eq_ignore_ascii_case("initial")
            {
                return Ok(400);
            }
            resolve_css_font_weight(weight, 400)
                .ok_or_else(|| unsupported("C4 unresolved font weight"))
        })
        .transpose()
}

fn label_style(
    family: &str,
    size: f64,
    weight: Option<u16>,
    fill: SceneColor,
) -> StyledLabelStyle<'_> {
    LabelStyle {
        family: strip_css_important(family),
        size,
        weight,
        fill,
    }
    .with_font_style(FontStyle::Normal)
}

#[cfg(feature = "layout-shoal")]
struct OwnedWindowedPath {
    commands: Vec<ScenePathCommand>,
    paint: ScenePaint,
    start_marker: Option<SceneMarkerRef>,
    end_marker: Option<SceneMarkerRef>,
    frame: Rect,
    cutouts: Vec<Rect>,
    separate_markers: bool,
}

struct GroupText<'a> {
    #[cfg(feature = "layout-shoal")]
    windowed_paths: Vec<OwnedWindowedPath>,
    rows: Vec<TextRow<'a>>,
    tooltip: Option<(String, Cow<'a, str>)>,
}

impl<'a> GroupText<'a> {
    fn with_rows(rows: Vec<TextRow<'a>>) -> Self {
        Self {
            #[cfg(feature = "layout-shoal")]
            windowed_paths: Vec::new(),
            rows,
            tooltip: None,
        }
    }
}

#[derive(Clone, Copy)]
enum TextRowKind {
    Alphabetic,
    Mathematical,
    #[cfg(feature = "layout-shoal")]
    Middle,
}

struct TextRow<'a> {
    text: Cow<'a, str>,
    at: [f64; 2],
    style: StyledLabelStyle<'a>,
    anchor: SceneTextAnchor,
    kind: TextRowKind,
    width: Option<f64>,
    reserved_x: Option<(f64, f64)>,
}

impl TextRow<'_> {
    fn position<'a>(
        &'a self,
        group: &mut PositionedGroup<'a>,
        measurer: &dyn TextMeasurer,
        work: &OperationWorkMeter,
    ) -> Result<()> {
        if self.text.is_empty() || self.style.base.size == 0.0 {
            return Ok(());
        }
        work.charge_emit_work(1 + self.text.len() + self.style.base.family.len().div_ceil(32))?;
        let [x, mut y] = self.at;
        let baseline = match self.kind {
            TextRowKind::Alphabetic => LabelBaseline::Alphabetic,
            #[cfg(feature = "layout-shoal")]
            TextRowKind::Middle => LabelBaseline::Middle,
            TextRowKind::Mathematical => {
                // The legacy tspan's mathematical alignment overrides the parent middle baseline.
                // Lower it to an alphabetic baseline using a font-constant half ascent so sibling
                // labels in the same font share one baseline even under per-glyph host measurers.
                let style = self.style.measurement_style();
                let ascent = measurer
                    .measure_svg_raw_text_bbox_y_offset_px("H", &style)
                    .map_or_else(|| svg_title_bbox_vertical_extents_px(&style).0, |top| -top);
                if !ascent.is_finite() || ascent < 0.0 {
                    return Err(unsupported("C4 invalid mathematical text baseline"));
                }
                y += ascent / 2.0;
                work.checkpoint(OperationPhase::Emit)?;
                LabelBaseline::Alphabetic
            }
        };
        if let Some(label) = label_styled(
            &self.text,
            Point::new(x, y),
            self.anchor,
            baseline,
            self.style,
            measurer,
        )? {
            let label = match self.reserved_x {
                Some((left, right)) => label.with_reserved_horizontal_extents(left, right)?,
                None => label,
            };
            let label = match self.width {
                Some(width) => label.with_exact_width(width)?,
                None => label,
            };
            let bounds = label.bounds();
            finite([bounds.x0, bounds.y0, bounds.x1, bounds.y1])?;
            group.push_label(label);
        }
        work.checkpoint(OperationPhase::Emit)?;
        Ok(())
    }
}

fn is_viewport_relative_font_size(raw: &str) -> bool {
    let trimmed = strip_css_important(raw).trim_end_matches(';').trim();
    let unit_start = trimmed
        .bytes()
        .rposition(|byte| !byte.is_ascii_alphabetic())
        .map_or(0, |index| index + 1);
    let (number, unit) = trimmed.split_at(unit_start);
    let Ok(value) = number.trim().parse::<f64>() else {
        return false;
    };
    value.is_finite()
        && value > 0.0
        && matches!(
            unit.to_ascii_lowercase().as_str(),
            "vw" | "vh"
                | "vmin"
                | "vmax"
                | "vi"
                | "vb"
                | "svw"
                | "svh"
                | "lvw"
                | "lvh"
                | "dvw"
                | "dvh"
        )
}

fn metadata_text<'a>(
    text: Option<&'a str>,
    trim: bool,
    work: &OperationWorkMeter,
) -> Result<Option<Cow<'a, str>>> {
    let Some(text) = text else { return Ok(None) };
    work.charge_emit_work(1 + text.len().div_ceil(32))?;
    let text = if trim { text.trim() } else { text };
    if text.is_empty() {
        return Ok(None);
    }
    let text = sanitize_xml(decode_mermaid_entities_for_render_text(text));
    Ok(Some(if text.contains('\r') {
        Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        text
    }))
}

fn visible_text<'a>(text: &'a str, work: &OperationWorkMeter) -> Result<Cow<'a, str>> {
    work.charge_emit_work(1 + text.len().div_ceil(32))?;
    Ok(svg_whitespace(sanitize_xml(
        decode_mermaid_entities_for_render_text(text),
    )))
}

fn sanitize_xml(mut text: Cow<'_, str>) -> Cow<'_, str> {
    if !text.chars().all(is_xml_1_0_char) {
        text.to_mut().retain(is_xml_1_0_char);
    }
    text
}

fn svg_whitespace(text: Cow<'_, str>) -> Cow<'_, str> {
    let bytes = text.as_bytes();
    if !bytes.contains(&b'\t')
        && !bytes.contains(&b'\r')
        && !bytes.contains(&b'\n')
        && bytes.first() != Some(&b' ')
        && bytes.last() != Some(&b' ')
        && !bytes.windows(2).any(|pair| pair == b"  ")
    {
        return text;
    }
    // SVG collapses XML whitespace. A nonbreaking space is still a visible character.
    let mut normalized = String::with_capacity(text.len());
    for word in text
        .split([' ', '\t', '\r', '\n'])
        .filter(|word| !word.is_empty())
    {
        if !normalized.is_empty() {
            normalized.push(' ');
        }
        normalized.push_str(word);
    }
    Cow::Owned(normalized)
}

fn rect(
    at: [f64; 2],
    width: f64,
    height: f64,
    radius: f64,
    paint: ScenePaint,
) -> Result<SceneItem<'static>> {
    let [x, y] = point(at)?;
    let [width, height] = point([width, height])?;
    finite([x + width, y + height, radius])?;
    if width < 0.0 || height < 0.0 || radius < 0.0 {
        return Err(unsupported("C4 negative rectangle geometry"));
    }
    Ok(SceneItem::Rect(SceneRect {
        bounds: SceneBox {
            x,
            y,
            width,
            height,
        },
        radius,
        paint,
    }))
}

fn boundary_radius(raw: &str) -> Result<f64> {
    coordinate(raw.parse().map_err(|_| unsupported("C4 boundary radius"))?)
}

fn exact_width(width: f64) -> Result<Option<f64>> {
    let width = coordinate(width)?;
    Ok((width > 0.0).then_some(width))
}

fn solid(color: Color) -> SceneColor {
    let [red, green, blue, alpha] = color.channels().map(f64::from);
    SceneColor {
        red,
        green,
        blue,
        alpha: alpha / 255.0,
    }
}

fn checked_paint(
    fill: &str,
    stroke: &str,
    width: f64,
    work: &OperationWorkMeter,
) -> Result<ScenePaint> {
    work.charge_emit_work(1 + fill.len().div_ceil(32) + stroke.len().div_ceil(32))?;
    paint(fill, stroke, width)
}

fn checked_fill(value: &str, work: &OperationWorkMeter) -> Result<Option<SceneColor>> {
    work.charge_emit_work(1 + value.len().div_ceil(32))?;
    fill(value)
}

fn checked_ink(value: &str, work: &OperationWorkMeter) -> Result<SceneColor> {
    work.charge_emit_work(1 + value.len().div_ceil(32))?;
    ink(value)
}

fn finite<const N: usize>(values: [f64; N]) -> Result<()> {
    if values.into_iter().all(f64::is_finite) {
        Ok(())
    } else {
        Err(unsupported("C4 non-finite geometry"))
    }
}

fn coordinate(value: f64) -> Result<f64> {
    finite([value])?;
    Ok(canonicalize_number(value))
}

fn point(at: [f64; 2]) -> Result<[f64; 2]> {
    finite(at)?;
    Ok(at.map(canonicalize_number))
}

fn translated([x, y]: [f64; 2], local: [f64; 2]) -> Result<[f64; 2]> {
    let [dx, dy] = point(local)?;
    point([x + dx, y + dy])
}
