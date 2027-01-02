use super::{
    ArchitecturePlacedText, ArchitectureSvgContext, SvgDiagramId,
    settings::ArchitectureRenderSettings,
};
use crate::architecture::{
    ArchitecturePreparedArtifact, labels::SvgWordType, metrics::ARCHITECTURE_SHOAL_CAPTION_PADDING,
};
use kurbo::{BezPath, Shape};
use merman_model::{
    OperationPhase,
    families::architecture::{ArchitectureDiagramModel, ArchitectureNodeKind},
    presentation::PresentationConfig,
};
use merman_render_core::{
    Result,
    config::ResolvedRootConfig,
    entities::decode_svg_text_content_entities,
    paint_scene::{positioned::*, *},
    resources::OperationWorkMeter,
    route_paint::CanonicalPaintScratch,
    svg_output::cutout::CaptionCutouts,
};
use merman_theme_contract::v2::{EdgeStyle, Elevation};

#[cfg(all(test, feature = "native-compact"))]
mod tests {
    use super::super::{
        ArchitectureCanonicalEdge, ArchitectureCanonicalGroup, ArchitectureCanonicalSvg,
    };
    use super::*;
    use crate::architecture::ArchitectureDiagramLayout;
    use merman_model::{family::DiagramFamilyId, runtime::RuntimePolicy};
    use merman_render_core::Error;
    use merman_render_core::{
        Bounds, LayoutEdge, LayoutLabel, resources::RenderResourcePolicy,
        root_svg::RootViewportContext, rough_svg::RoughRandomness, route_paint::PaintedRoute,
        route_types::Marker, svg_output::timing::RenderTiming, text::DeterministicTextMeasurer,
    };
    use serde_json::json;

    struct Geometry;

    impl ArchitectureCanonicalSvg for Geometry {
        fn group_count(&self) -> usize {
            1
        }
        fn group(&self, _: usize) -> ArchitectureCanonicalGroup {
            ArchitectureCanonicalGroup {
                parent: None,
                x: 15.0,
                y: 15.0,
                width: 260.0,
                height: 150.0,
                icon_origin: None,
            }
        }
        fn service_title(&self, _: usize) -> Option<ArchitecturePlacedText<'_>> {
            None
        }
        fn group_title(&self, _: usize) -> Option<ArchitecturePlacedText<'_>> {
            None
        }
        fn edge_label(
            &self,
            _: usize,
            _: Option<&LayoutLabel>,
        ) -> Option<ArchitecturePlacedText<'_>> {
            None
        }
        fn junction_diameter(&self, ordinal: usize) -> Option<f64> {
            (ordinal == 1).then_some(10.0)
        }
        fn paint_edge<'points>(
            &self,
            edge: &LayoutEdge,
            _: &OperationWorkMeter,
            _: Option<&RoughRandomness>,
            _: &'points mut CanonicalPaintScratch,
        ) -> Result<ArchitectureCanonicalEdge<'points>> {
            let marker = Marker {
                trim: 0.0,
                depth: 0.0,
                width: 0.0,
            };
            Ok(ArchitectureCanonicalEdge {
                path: PaintedRoute {
                    d: "M 114 90 L 215 90".into(),
                    bounds: Bounds {
                        min_x: 114.0,
                        max_x: 215.0,
                        min_y: 90.0,
                        max_y: 90.0,
                    },
                },
                data_points: &[],
                marker_points: std::array::from_fn(|_| edge.points[0].clone()),
                markers: (marker, marker),
                sketch: None,
            })
        }
    }

    fn fixture<T>(
        icon: &str,
        visit: impl FnOnce(&PaintScene<'_>, SceneEdgeLayers<'_>, SvgDiagramId<'_>) -> Result<T>,
    ) -> Result<T> {
        let model = serde_json::from_value(json!({
            "nodes":[{"id":"api","type":"service","icon":icon,"in":"net"},{"id":"wire","type":"junction","in":"net"}],
            "groups":[{"id":"net"}],
            "edges":[{"lhsId":"api","lhsDir":"R","rhsId":"wire","rhsDir":"L"}]
        })).unwrap();
        let layout: ArchitectureDiagramLayout = serde_json::from_value(json!({
            "nodes":[{"id":"api","x":50,"y":58,"width":64,"height":64,"is_cluster":false},{"id":"wire","x":215,"y":85,"width":10,"height":10,"is_cluster":false}],
            "edges":[{"id":"wire-edge","from":"api","to":"wire","points":[{"x":114,"y":90},{"x":215,"y":90}],"label":null}]
        })).unwrap();
        let config =
            crate::test_support::presentation_config(json!({"layout":"shoal","look":"classic"}));
        let (artifact, geometry) =
            ArchitecturePreparedArtifact::prepare_canonical(&config, None, |_| {
                Ok((layout, Geometry))
            })?;
        let operation = RuntimePolicy::deterministic().begin_operation().unwrap();
        let measurer = DeterministicTextMeasurer::default();
        let meter = OperationWorkMeter::new(RenderResourcePolicy::constrained());
        let diagram_id = SvgDiagramId::new("architecture-test").unwrap();
        let context = ArchitectureSvgContext::new(
            diagram_id,
            RootViewportContext::new(DiagramFamilyId::ARCHITECTURE, diagram_id),
            &meter,
            &measurer,
            None,
            RenderTiming::disabled(),
        )
        .with_shoal(&geometry, &operation, None);
        with_native_compact_scene(&artifact, &model, &config, &context, false, visit)
    }

    #[test]
    fn compact_scene_paints_groups_services_and_junctions() {
        let meter = OperationWorkMeter::new(RenderResourcePolicy::constrained());
        fixture("server", |scene, layers, id| {
            let count = |role| {
                scene
                    .groups
                    .iter()
                    .filter(|group| {
                        std::mem::discriminant(&group.role) == std::mem::discriminant(&role)
                    })
                    .count()
            };
            assert_eq!(count(SceneRole::Node), 2);
            assert_eq!(count(SceneRole::Edge), 1);
            assert_eq!(count(SceneRole::Cluster), 1);
            assert!(scene.viewport.width.is_finite() && scene.viewport.width > 0.0);
            assert!(scene.viewport.height.is_finite() && scene.viewport.height > 0.0);
            merman_render_core::paint_scene::draw_list::DrawList::from_paint_scene(
                "architecture",
                scene,
                layers,
                &meter,
            )?;
            let svg = write_svg_with_edge_layers(scene, id, &meter, layers)?;
            assert!(roxmltree::Document::parse(&svg).is_ok());
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn compact_scene_rejects_custom_icons() {
        let result = fixture("custom:api", |_, _, _| panic!("unsupported scene visited"));
        assert!(matches!(
            result,
            Err::<(), _>(Error::UnsupportedSvgOutputProfile { .. })
        ));
    }
}

#[doc(hidden)]
pub fn with_native_compact_scene<T>(
    artifact: &ArchitecturePreparedArtifact,
    model: &ArchitectureDiagramModel,
    config: &PresentationConfig,
    context: &ArchitectureSvgContext<'_>,
    trusted_theme_css: bool,
    visit: impl FnOnce(&PaintScene<'_>, SceneEdgeLayers<'_>, SvgDiagramId<'_>) -> Result<T>,
) -> Result<T> {
    let meter = context.work_meter;
    meter.checkpoint(OperationPhase::Emit)?;
    let root_config = ResolvedRootConfig::from_presentation(config);
    merman_render_core::config::admit_compact_theme_css(
        config,
        trusted_theme_css,
        meter,
        "architecture-authored-css",
    )?;
    let shoal = context
        .shoal
        .as_ref()
        .ok_or_else(|| unsupported("architecture-layout"))?;
    let geometry = shoal.geometry;
    let layout = artifact.layout();
    let theme = artifact.group_theme();
    let typography = theme.typography_theme();
    let css = typography.css_binding();
    let native = theme.native_style();
    if root_config.look().is_hand_drawn()
        || native.is_some_and(|theme| theme.edge_style == EdgeStyle::Sketch)
    {
        merman_render_core::require_rough_svg("architecture", true)?;
        return Err(unsupported("architecture-hand-drawn"));
    }
    if native.is_some_and(|theme| !matches!(theme.elevation, Elevation::Flat))
        || native.is_none()
            && (root_config.look().as_str() == "neo"
                || css.common.references_builtin_drop_shadow()
                || matches!(config.get_str("theme"), Some("neo" | "neo-dark"))
                    && !config.explicit_config_owns_path("look"))
    {
        return Err(unsupported("architecture-material"));
    }
    // The layout lists the groups too, after the services and junctions.
    if model.nodes.len() != layout.nodes.iter().filter(|node| !node.is_cluster).count()
        || model.groups.len() != geometry.group_count()
        || model.edges.len() != layout.edges.len()
    {
        return Err(unsupported("architecture-scene-geometry"));
    }
    meter.charge_emit_work(
        model
            .nodes
            .len()
            .saturating_add(model.groups.len())
            .saturating_add(model.edges.len()),
    )?;
    let settings = ArchitectureRenderSettings::from_prepared(typography, native);
    let settings = if native.is_some() {
        let size = model
            .nodes
            .iter()
            .zip(layout.nodes.iter().filter(|node| !node.is_cluster))
            .find(|(node, _)| node.node_type == ArchitectureNodeKind::Service)
            .map(|(_, node)| node.width);
        settings.with_native_shoal_layout(css, size)
    } else {
        settings
    };
    let text_style = LabelStyle::from_text_style(
        &settings.text_style,
        ink(native.map_or(css.common.text_color(), |theme| &theme.text_ink))?,
    )?;
    let title_font = merman_render_core::text::TextStyle {
        font_family: native
            .map(|theme| theme.title_family.clone())
            .or_else(|| settings.text_style.font_family.clone()),
        font_weight: native.map(|theme| theme.title_weight.to_string()),
        ..settings.text_style.clone()
    };
    let title_style = LabelStyle::from_text_style(
        &title_font,
        ink(native.map_or(css.common.text_color(), |theme| &theme.title_ink))?,
    )?;
    let services = (0..model.nodes.len())
        .map(|index| rows(geometry.service_title(index), meter))
        .collect::<Result<Vec<_>>>()?;
    let headings = (0..model.groups.len())
        .map(|index| rows(geometry.group_title(index), meter))
        .collect::<Result<Vec<_>>>()?;
    let captions = layout
        .edges
        .iter()
        .enumerate()
        .map(|(index, edge)| rows(geometry.edge_label(index, edge.label.as_ref()), meter))
        .collect::<Result<Vec<_>>>()?;
    let canvas = shoal
        .canvas_background
        .map(|color| ink(&color.to_string()))
        .transpose()?;
    let caption_fill =
        super::render::shoal_caption_fill(config, &root_config, native, shoal.canvas_background);
    let caption_fill = fill(&caption_fill)?.filter(|color| color.alpha > 0.0);
    let stroke = SceneStroke::new(ink(&css.edge_color)?, 2.0 * settings.edge_stroke_outset);
    let arrow_ink = ink(&css.arrow_color)?;
    let arrow = native
        .and_then(|theme| css.arrow_marker_for_icon(theme.marker_style, settings.icon_size_px));
    let markers: Vec<_> = arrow
        .into_iter()
        .map(|marker| marker.compact(arrow_ink))
        .collect();
    let mut groups = Vec::new();
    let mut bounds = None;
    let mut painted_ink = None;
    let mut group_paths = Vec::new();
    let mut emitted = vec![false; model.groups.len()];
    let group_stroke = SceneStroke {
        dash: native.is_none().then_some([8.0, 8.0]),
        ..SceneStroke::new(
            ink(&css.group_border_color)?,
            2.0 * settings.group_stroke_outset,
        )
    };
    for index in 0..model.groups.len() {
        meter.checkpoint(OperationPhase::Emit)?;
        let mut next = Some(index);
        while let Some(index) = next {
            meter.charge_emit_work(1)?;
            let seen = emitted
                .get_mut(index)
                .ok_or_else(|| unsupported("architecture-group-parent"))?;
            if *seen {
                break;
            }
            *seen = true;
            group_paths.push(index);
            next = geometry.group(index).parent.map(|parent| parent as usize);
        }
        for index in group_paths.drain(..).rev() {
            let frame = geometry.group(index);
            let frame = rect(
                frame.x,
                frame.y,
                frame.width.max(1.0),
                frame.height.max(1.0),
            )?;
            let mut group =
                PositionedGroup::new(model.groups[index].id.as_str(), SceneRole::Cluster);
            group.push(SceneItem::Rect(SceneRect {
                bounds: scene_box(frame),
                radius: native
                    .map_or(0.0, |theme| theme.group_radius)
                    .min(frame.width().min(frame.height()) / 2.0),
                paint: ScenePaint {
                    fill: fill(native.map_or("none", |theme| &theme.group_fill))?,
                    stroke: Some(group_stroke),
                },
            }));
            let stroked = frame.inflate(settings.group_stroke_outset, settings.group_stroke_outset);
            include(&mut bounds, stroked);
            include(&mut painted_ink, stroked);
            groups.push(group);
        }
    }
    let (padding_x, padding_y) = ARCHITECTURE_SHOAL_CAPTION_PADDING;
    let cutouts = CaptionCutouts::new(
        (0..model.groups.len())
            .filter_map(|index| geometry.struck_heading(index).as_ref().map(bounds_rect))
            .chain(
                captions
                    .iter()
                    .flatten()
                    .filter(|_| caption_fill.is_none())
                    .map(|caption| caption.bounds.inflate(padding_x, padding_y)),
            ),
        meter,
    )?;
    let mut scratch = CanonicalPaintScratch::default();
    let mut edge_labels = Vec::new();
    for (index, edge) in layout.edges.iter().enumerate() {
        meter.charge_emit_work(1 + edge.points.len())?;
        let painted = geometry.paint_edge(edge, meter, None, &mut scratch)?;
        if painted.sketch.is_some() {
            return Err(unsupported("architecture-rough-edge"));
        }
        meter.charge_emit_work(painted.path.d.len())?;
        let mut group = PositionedGroup::new(edge.id.as_str(), SceneRole::Edge);
        let path = parse_path(&painted.path.d)?;
        if !cutouts
            .shaft_holes(
                &painted.path.d,
                path.bounding_box(),
                stroke.width / 2.0,
                kurbo::Vec2::ZERO,
                meter,
            )?
            .is_empty()
        {
            return Err(unsupported("architecture-caption-cutout"));
        }
        let commands = path_commands(&path, [0.0; 2]);
        if commands.len() >= 2 {
            group.path(
                commands,
                ScenePaint {
                    fill: None,
                    stroke: Some(stroke),
                },
            );
            let path_box = path.bounding_box();
            let stroked = path_box.inflate(stroke.width / 2.0, stroke.width / 2.0);
            include(&mut bounds, stroked);
            include(&mut painted_ink, stroked);
        }
        for (width, tip, lead, reference) in [
            (
                painted.markers.0.width,
                painted.data_points.first(),
                &painted.marker_points[1],
                &painted.marker_points[0],
            ),
            (
                painted.markers.1.width,
                painted.data_points.last(),
                &painted.marker_points[2],
                &painted.marker_points[3],
            ),
        ] {
            if width <= 0.0 {
                continue;
            }
            if let Some(marker) = arrow {
                if let Some(bounds_marker) = marker
                    .at_reference([reference.x, reference.y], [lead.x, lead.y])
                    .and_then(|mark| mark.bounds())
                {
                    let length = (reference.x - lead.x).hypot(reference.y - lead.y);
                    let carrier = markers[0].width.max(1e-3) / length;
                    group.path_with_markers(
                        vec![
                            ScenePathCommand::MoveTo([
                                reference.x - (reference.x - lead.x) * carrier,
                                reference.y - (reference.y - lead.y) * carrier,
                            ]),
                            ScenePathCommand::LineTo([reference.x, reference.y]),
                        ],
                        ScenePaint::default(),
                        None,
                        Some(SceneMarkerRef(0)),
                    );
                    include(&mut bounds, bounds_rect(&bounds_marker));
                }
            } else if let Some(tip) = tip {
                let (dx, dy) = if lead.x < tip.x {
                    (1.0, 0.0)
                } else if lead.x > tip.x {
                    (-1.0, 0.0)
                } else if lead.y < tip.y {
                    (0.0, 1.0)
                } else {
                    (0.0, -1.0)
                };
                let base = [tip.x - dx * width, tip.y - dy * width];
                group.polygon(
                    vec![
                        [tip.x, tip.y],
                        [base[0] + dy * width / 2.0, base[1] - dx * width / 2.0],
                        [base[0] - dy * width / 2.0, base[1] + dx * width / 2.0],
                    ],
                    ScenePaint {
                        fill: Some(arrow_ink),
                        stroke: None,
                    },
                );
                let arrow_box = Rect::from_points((tip.x, tip.y), (base[0], base[1]))
                    .inflate(dy.abs() * width / 2.0, dx.abs() * width / 2.0);
                include(&mut bounds, arrow_box);
                include(&mut painted_ink, arrow_box);
            }
        }
        groups.push(group);
        if let Some(caption) = &captions[index] {
            let mut group =
                PositionedGroup::new(format!("{}-label", edge.id), SceneRole::EdgeLabel);
            let (px, py) = ARCHITECTURE_SHOAL_CAPTION_PADDING;
            let plate = caption.bounds.inflate(px, py);
            if let Some(fill) = caption_fill {
                group.push(SceneItem::Rect(SceneRect {
                    bounds: scene_box(plate),
                    radius: 0.0,
                    paint: ScenePaint {
                        fill: Some(fill),
                        stroke: None,
                    },
                }));
                include(&mut bounds, plate);
            }
            paint_rows(
                &mut group,
                caption,
                (SceneTextAnchor::Middle, LabelBaseline::Middle),
                text_style,
                &[],
                context,
                &mut bounds,
                &mut painted_ink,
            )?;
            edge_labels.push(group);
        }
    }
    groups.extend(edge_labels);
    let mut service_index = 0;
    for (index, (source, node)) in model
        .nodes
        .iter()
        .zip(layout.nodes.iter().filter(|node| !node.is_cluster))
        .enumerate()
    {
        meter.charge_emit_work(1 + node.id.len())?;
        if node.id != source.id {
            return Err(unsupported("architecture-node-geometry"));
        }
        let mut group = PositionedGroup::new(source.id.as_str(), SceneRole::Node);
        if source.node_type == ArchitectureNodeKind::Junction {
            let diameter = geometry.junction_diameter(index).unwrap_or(0.0);
            if diameter > 0.0 {
                let frame = rect(node.x, node.y, node.width, node.height)?;
                group.push(SceneItem::Rect(SceneRect {
                    bounds: scene_box(frame),
                    radius: diameter / 2.0,
                    paint: ScenePaint {
                        fill: Some(stroke.color),
                        stroke: None,
                    },
                }));
                include(&mut bounds, frame);
            }
        } else {
            if source
                .icon_text
                .as_deref()
                .is_some_and(|text| !text.trim().is_empty())
                && source.icon.is_none()
            {
                return Err(unsupported("architecture-icon-text"));
            }
            let size = settings.icon_size_px;
            let frame = rect(node.x, node.y, size, size)?;
            let mut icon_ink = None;
            if let Some(theme) = native {
                let palette = theme.node_palette.as_ref();
                let fill = palette.map(|palette| palette.fill(service_index).to_string());
                let stroke = palette.map(|palette| palette.ink(service_index).to_string());
                icon_ink = Some(ink(&palette.map_or_else(
                    || theme.icon_ink.clone(),
                    |palette| palette.fill_ink(service_index).to_string(),
                ))?);
                group.push(SceneItem::Rect(SceneRect {
                    bounds: scene_box(frame),
                    radius: theme.radius.min(size / 2.0),
                    paint: paint(
                        fill.as_deref().unwrap_or(&theme.node_fill),
                        stroke.as_deref().unwrap_or(&theme.node_stroke),
                        theme.stroke_width,
                    )?,
                }));
                let stroked = frame.inflate(theme.stroke_width / 2.0, theme.stroke_width / 2.0);
                include(&mut bounds, stroked);
                include(&mut painted_ink, stroked);
            }
            if native.is_none() || source.icon.is_some() {
                builtin_icon(
                    &mut group,
                    source.icon.as_deref().unwrap_or("blank"),
                    [node.x, node.y],
                    size,
                    icon_ink,
                    context,
                )?;
                include(&mut bounds, frame);
            }
            if let Some(title) = &services[index] {
                paint_rows(
                    &mut group,
                    title,
                    (SceneTextAnchor::Middle, LabelBaseline::Middle),
                    text_style,
                    &[],
                    context,
                    &mut bounds,
                    &mut painted_ink,
                )?;
            }
            service_index += 1;
        }
        groups.push(group);
    }
    for (index, source) in model.groups.iter().enumerate() {
        meter.charge_emit_work(1 + source.id.len())?;
        let frame = geometry.group(index);
        if frame.icon_origin.is_none() && headings[index].is_none() {
            continue;
        }
        let mut group = PositionedGroup::new(format!("{}-heading", source.id), SceneRole::Cluster);
        if let Some((icon, at)) = source
            .icon
            .as_deref()
            .filter(|icon| !icon.trim().is_empty())
            .zip(frame.icon_origin)
        {
            let size = settings.group_icon_size_px;
            builtin_icon(
                &mut group,
                icon,
                [at.x, at.y],
                size,
                native.map(|theme| ink(&theme.icon_ink)).transpose()?,
                context,
            )?;
            include(&mut bounds, rect(at.x, at.y, size, size)?);
        }
        if let Some(title) = &headings[index] {
            paint_rows(
                &mut group,
                title,
                (SceneTextAnchor::Start, LabelBaseline::Alphabetic),
                text_style,
                geometry.group_title_row_widths(index),
                context,
                &mut bounds,
                &mut painted_ink,
            )?;
        }
        groups.push(group);
    }
    let mut bounds =
        bounds.unwrap_or_else(|| Rect::new(0.0, 0.0, settings.icon_size_px, settings.icon_size_px));
    let title = model
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .or(context.frontmatter_title);
    let title_text = title.map(decode_svg_text_content_entities);
    if let Some(text) = title_text.as_deref() {
        meter.charge_emit_work(text.len())?;
        if let Some(label) = label(
            text,
            Point::new(bounds.center().x, bounds.y0 - 8.0),
            SceneTextAnchor::Middle,
            LabelBaseline::Bottom,
            title_style,
            context.text_measurer,
        )? {
            bounds = bounds.union(label.bounds());
            let mut group = PositionedGroup::new("title", SceneRole::Annotation);
            group.push_label(label);
            groups.push(group);
        }
    }
    let padding = settings.viewport_padding_px;
    let padded = bounds.inflate(padding, padding);
    let final_bounds = painted_ink.map_or(padded, |ink| padded.union(ink));
    let metadata = SceneMetadata {
        title: model.acc_title.as_deref().or(title),
        description: model.acc_descr.as_deref(),
    };
    with_scene_and_markers(
        &groups,
        &markers,
        viewport(final_bounds, &context.viewport, canvas)?,
        metadata,
        meter,
        |scene| visit(scene, SceneEdgeLayers::default(), context.diagram_id),
    )
}

fn bounds_rect(bounds: &merman_render_core::Bounds) -> Rect {
    Rect::new(bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y)
}
fn include(bounds: &mut Option<Rect>, rect: Rect) {
    *bounds = Some(bounds.map_or(rect, |bounds| bounds.union(rect)));
}

struct Caption {
    rows: Vec<String>,
    anchor: Point,
    bounds: Rect,
}

fn rows(
    text: Option<ArchitecturePlacedText<'_>>,
    meter: &OperationWorkMeter,
) -> Result<Option<Caption>> {
    let Some(text) = text else {
        return Ok(None);
    };
    let mut rows = Vec::new();
    let mut has_lt = false;
    let mut has_gt = false;
    for line in text.lines {
        meter.charge_emit_work(1 + line.len())?;
        let mut row = String::new();
        for word in line {
            meter.charge_emit_work(1 + word.content.len())?;
            has_lt |= word.content.contains('<');
            has_gt |= word.content.contains('>');
            if word.word_type != SvgWordType::Normal
                || (has_lt && has_gt)
                || word.content.contains("$$")
            {
                return Err(unsupported("architecture-rich-label"));
            }
            if !row.is_empty() {
                row.push(' ');
            }
            row.push_str(&word.content);
        }
        rows.push(row);
    }
    Ok(Some(Caption {
        rows,
        anchor: Point::new(text.anchor.x, text.anchor.y),
        bounds: bounds_rect(&text.bounds),
    }))
}

#[allow(clippy::too_many_arguments)]
fn paint_rows<'a>(
    group: &mut PositionedGroup<'a>,
    caption: &'a Caption,
    (anchor, baseline): (SceneTextAnchor, LabelBaseline),
    style: LabelStyle<'a>,
    widths: &[f64],
    context: &ArchitectureSvgContext<'_>,
    bounds: &mut Option<Rect>,
    painted_ink: &mut Option<Rect>,
) -> Result<()> {
    for (row, text) in caption.rows.iter().enumerate() {
        context.work_meter.charge_emit_work(1 + text.len())?;
        let at = Point::new(
            caption.anchor.x,
            caption.anchor.y + (1.0 + row as f64 * 1.1) * style.size,
        );
        if let Some(mut label) = label(text, at, anchor, baseline, style, context.text_measurer)? {
            if let Some(&width) = widths.get(row).filter(|width| **width > 0.0) {
                label = label.with_exact_width(width)?;
            }
            include(painted_ink, label.bounds());
            group.push_label(label);
        }
    }
    include(bounds, caption.bounds);
    Ok(())
}

fn builtin_icon<'a>(
    group: &mut PositionedGroup<'a>,
    name: &str,
    origin: [f64; 2],
    size: f64,
    color: Option<SceneColor>,
    context: &ArchitectureSvgContext<'_>,
) -> Result<()> {
    context.work_meter.charge_emit_work(1 + name.len())?;
    if context.icon_registry.is_some() && !matches!(name, "mermaid-architecture:blank" | "blank") {
        return Err(unsupported("architecture-icon-registry"));
    }
    let scale = size / 80.0;
    let at = |[x, y]: [f64; 2]| [origin[0] + x * scale, origin[1] + y * scale];
    let icon_rect =
        |group: &mut PositionedGroup<'a>, [x, y, w, h]: [f64; 4], radius, paint| -> Result<()> {
            let [x, y] = at([x, y]);
            group.push(SceneItem::Rect(SceneRect {
                bounds: scene_box(rect(x, y, w * scale, h * scale)?),
                radius: radius * scale,
                paint,
            }));
            Ok(())
        };
    let icon_path = |group: &mut PositionedGroup<'a>, d: &str, paint| -> Result<()> {
        context.work_meter.charge_emit_work(d.len())?;
        let path = kurbo::Affine::scale(scale) * parse_path(d)?;
        group.path(path_commands(&path, origin), paint);
        Ok(())
    };
    if color.is_none() {
        icon_rect(
            group,
            [0.0, 0.0, 80.0, 80.0],
            0.0,
            ScenePaint {
                fill: Some(ink("#087ebf")?),
                stroke: None,
            },
        )?;
    }
    let color = color.unwrap_or(ink("#fff")?);
    let stroke = |width| SceneStroke::new(color, width * scale);
    let outline = |width| ScenePaint {
        fill: None,
        stroke: Some(stroke(width)),
    };
    let solid = ScenePaint {
        fill: Some(color),
        stroke: None,
    };
    match name.strip_prefix("mermaid-architecture:").unwrap_or(name) {
        "blank" => {}
        "database" => {
            icon_path(
                group,
                "m20,57.86c0,3.94,8.95,7.14,20,7.14s20-3.2,20-7.14",
                outline(2.0),
            )?;
            icon_path(
                group,
                "m20,45.95c0,3.94,8.95,7.14,20,7.14s20-3.2,20-7.14",
                outline(2.0),
            )?;
            icon_path(
                group,
                "m20,34.05c0,3.94,8.95,7.14,20,7.14s20-3.2,20-7.14",
                outline(2.0),
            )?;
            group.push(SceneItem::Ellipse(SceneEllipse {
                center: at([40.0, 22.14]),
                radii: [20.0 * scale, 7.14 * scale],
                paint: outline(2.0),
            }));
            group.line(at([20.0, 57.86]), at([20.0, 22.14]), stroke(2.0));
            group.line(at([60.0, 57.86]), at([60.0, 22.14]), stroke(2.0));
        }
        "server" => {
            icon_rect(group, [17.5, 17.5, 45.0, 45.0], 2.0, outline(2.0))?;
            group.line(at([17.5, 32.5]), at([62.5, 32.5]), stroke(2.0));
            group.line(at([17.5, 47.5]), at([62.5, 47.5]), stroke(2.0));
            icon_path(
                group,
                "m56.25,25c0,.27-.45.5-1,.5h-10.5c-.55,0-1-.23-1-.5s.45-.5,1-.5h10.5c.55,0,1,.23,1,.5Z",
                solid,
            )?;
            icon_path(
                group,
                "m56.25,25c0,.27-.45.5-1,.5h-10.5c-.55,0-1-.23-1-.5s.45-.5,1-.5h10.5c.55,0,1,.23,1,.5Z",
                outline(1.0),
            )?;
            icon_path(
                group,
                "m56.25,40c0,.27-.45.5-1,.5h-10.5c-.55,0-1-.23-1-.5s.45-.5,1-.5h10.5c.55,0,1,.23,1,.5Z",
                solid,
            )?;
            icon_path(
                group,
                "m56.25,40c0,.27-.45.5-1,.5h-10.5c-.55,0-1-.23-1-.5s.45-.5,1-.5h10.5c.55,0,1,.23,1,.5Z",
                outline(1.0),
            )?;
            icon_path(
                group,
                "m56.25,55c0,.27-.45.5-1,.5h-10.5c-.55,0-1-.23-1-.5s.45-.5,1-.5h10.5c.55,0,1,.23,1,.5Z",
                solid,
            )?;
            icon_path(
                group,
                "m56.25,55c0,.27-.45.5-1,.5h-10.5c-.55,0-1-.23-1-.5s.45-.5,1-.5h10.5c.55,0,1,.23,1,.5Z",
                outline(1.0),
            )?;
            group.push(SceneItem::Circle(SceneCircle {
                center: at([32.5, 25.0]),
                radius: 0.75 * scale,
                paint: ScenePaint {
                    fill: Some(color),
                    stroke: Some(stroke(1.0)),
                },
            }));
            group.push(SceneItem::Circle(SceneCircle {
                center: at([27.5, 25.0]),
                radius: 0.75 * scale,
                paint: ScenePaint {
                    fill: Some(color),
                    stroke: Some(stroke(1.0)),
                },
            }));
            group.push(SceneItem::Circle(SceneCircle {
                center: at([22.5, 25.0]),
                radius: 0.75 * scale,
                paint: ScenePaint {
                    fill: Some(color),
                    stroke: Some(stroke(1.0)),
                },
            }));
            group.push(SceneItem::Circle(SceneCircle {
                center: at([32.5, 40.0]),
                radius: 0.75 * scale,
                paint: ScenePaint {
                    fill: Some(color),
                    stroke: Some(stroke(1.0)),
                },
            }));
            group.push(SceneItem::Circle(SceneCircle {
                center: at([27.5, 40.0]),
                radius: 0.75 * scale,
                paint: ScenePaint {
                    fill: Some(color),
                    stroke: Some(stroke(1.0)),
                },
            }));
            group.push(SceneItem::Circle(SceneCircle {
                center: at([22.5, 40.0]),
                radius: 0.75 * scale,
                paint: ScenePaint {
                    fill: Some(color),
                    stroke: Some(stroke(1.0)),
                },
            }));
            group.push(SceneItem::Circle(SceneCircle {
                center: at([32.5, 55.0]),
                radius: 0.75 * scale,
                paint: ScenePaint {
                    fill: Some(color),
                    stroke: Some(stroke(1.0)),
                },
            }));
            group.push(SceneItem::Circle(SceneCircle {
                center: at([27.5, 55.0]),
                radius: 0.75 * scale,
                paint: ScenePaint {
                    fill: Some(color),
                    stroke: Some(stroke(1.0)),
                },
            }));
            group.push(SceneItem::Circle(SceneCircle {
                center: at([22.5, 55.0]),
                radius: 0.75 * scale,
                paint: ScenePaint {
                    fill: Some(color),
                    stroke: Some(stroke(1.0)),
                },
            }));
        }
        "disk" => {
            icon_rect(group, [20.0, 15.0, 40.0, 50.0], 1.0, outline(2.0))?;
            group.push(SceneItem::Ellipse(SceneEllipse {
                center: at([24.0, 19.17]),
                radii: [0.8 * scale, 0.83 * scale],
                paint: outline(2.0),
            }));
            group.push(SceneItem::Ellipse(SceneEllipse {
                center: at([56.0, 19.17]),
                radii: [0.8 * scale, 0.83 * scale],
                paint: outline(2.0),
            }));
            group.push(SceneItem::Ellipse(SceneEllipse {
                center: at([24.0, 60.83]),
                radii: [0.8 * scale, 0.83 * scale],
                paint: outline(2.0),
            }));
            group.push(SceneItem::Ellipse(SceneEllipse {
                center: at([56.0, 60.83]),
                radii: [0.8 * scale, 0.83 * scale],
                paint: outline(2.0),
            }));
            group.push(SceneItem::Ellipse(SceneEllipse {
                center: at([40.0, 33.75]),
                radii: [14.0 * scale, 14.58 * scale],
                paint: outline(2.0),
            }));
            group.push(SceneItem::Ellipse(SceneEllipse {
                center: at([40.0, 33.75]),
                radii: [4.0 * scale, 4.17 * scale],
                paint: ScenePaint {
                    fill: Some(color),
                    stroke: Some(stroke(2.0)),
                },
            }));
            icon_path(
                group,
                "m37.51,42.52l-4.83,13.22c-.26.71-1.1,1.02-1.76.64l-4.18-2.42c-.66-.38-.81-1.26-.33-1.84l9.01-10.8c.88-1.05,2.56-.08,2.09,1.2Z",
                solid,
            )?;
        }
        "internet" => {
            group.push(SceneItem::Circle(SceneCircle {
                center: at([40.0, 40.0]),
                radius: 22.5 * scale,
                paint: outline(2.0),
            }));
            group.line(at([40.0, 17.5]), at([40.0, 62.5]), stroke(2.0));
            group.line(at([17.5, 40.0]), at([62.5, 40.0]), stroke(2.0));
            icon_path(
                group,
                "m39.99,17.51c-15.28,11.1-15.28,33.88,0,44.98",
                outline(2.0),
            )?;
            icon_path(
                group,
                "m40.01,17.51c15.28,11.1,15.28,33.88,0,44.98",
                outline(2.0),
            )?;
            group.line(at([19.75, 30.1]), at([60.25, 30.1]), stroke(2.0));
            group.line(at([19.75, 49.9]), at([60.25, 49.9]), stroke(2.0));
        }
        "cloud" => {
            icon_path(
                group,
                "m65,47.5c0,2.76-2.24,5-5,5H20c-2.76,0-5-2.24-5-5,0-1.87,1.03-3.51,2.56-4.36-.04-.21-.06-.42-.06-.64,0-2.6,2.48-4.74,5.65-4.97,1.65-4.51,6.34-7.76,11.85-7.76.86,0,1.69.08,2.5.23,2.09-1.57,4.69-2.5,7.5-2.5,6.1,0,11.19,4.38,12.28,10.17,2.14.56,3.72,2.51,3.72,4.83,0,.03,0,.07-.01.1,2.29.46,4.01,2.48,4.01,4.9Z",
                outline(2.0),
            )?;
        }
        _ => return Err(unsupported("architecture-custom-icon")),
    }
    Ok(())
}

fn parse_path(path: &str) -> Result<BezPath> {
    BezPath::from_svg(path).map_err(|_| unsupported("architecture-path"))
}

fn path_commands(path: &kurbo::BezPath, offset: [f64; 2]) -> Vec<ScenePathCommand> {
    use kurbo::PathEl;
    let at = |point: kurbo::Point| [point.x + offset[0], point.y + offset[1]];
    path.elements()
        .iter()
        .map(|element| match *element {
            PathEl::MoveTo(end) => ScenePathCommand::MoveTo(at(end)),
            PathEl::LineTo(end) => ScenePathCommand::LineTo(at(end)),
            PathEl::QuadTo(control, end) => ScenePathCommand::QuadTo {
                control: at(control),
                end: at(end),
            },
            PathEl::CurveTo(first, second, end) => ScenePathCommand::CubicTo {
                control1: at(first),
                control2: at(second),
                end: at(end),
            },
            PathEl::ClosePath => ScenePathCommand::Close,
        })
        .collect()
}
