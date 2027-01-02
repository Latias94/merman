use super::super::actor::{self, ActorPlacement};
use super::*;
use merman_model::{OperationPhase, presentation::PresentationConfig};
use merman_render_core::{
    entities::decode_svg_text_content_entities,
    paint_scene::{positioned::*, *},
    text::{
        WrapMode, inline_html::MermaidMarkdownWordType, mermaid_markdown_to_wrapped_word_lines,
    },
};
use merman_theme_contract::v2::Color;

#[cfg(all(test, feature = "native-compact", feature = "layout-shoal"))]
mod tests {
    use super::*;
    use crate::usecase::{UsecaseDiagramLayout, UsecasePreparation, layout};
    use merman_model::{family::DiagramFamilyId, runtime::RuntimePolicy};
    use merman_render_core::{
        LayoutPoint, resources::RenderResourcePolicy, text::DeterministicTextMeasurer,
    };
    use serde_json::json;
    use std::sync::Arc;

    fn fixture<T>(
        label_type: &str,
        visit: impl FnOnce(&PaintScene<'_>, SceneEdgeLayers<'_>, SvgId<'_>) -> Result<T>,
    ) -> Result<T> {
        let model = serde_json::from_value(json!({
            "direction":"LR",
            "nodes":[
                {"id":"user","kind":"actor","label":"User","labelType":"text","actorType":"normal","business":false,"classes":[],"styles":[]},
                {"id":"login","kind":"useCaseEllipse","label":"Sign in","labelType":label_type,"actorType":"normal","parentId":"app","business":false,"classes":[],"styles":[]}
            ],
            "boundaries":[{"id":"app","label":"App","labelType":"text","members":["login"],"package":true,"classes":[],"styles":[]}],
            "relationships":[{"id":"login-edge","explicitId":true,"source":"user","target":"login","relationshipType":"association","arrowType":0,"dotted":false,"minlen":1,"classes":[],"styles":[],"animate":false}],
            "notes":[],"json_nodes":[],"class_defs":[]
        })).unwrap();
        let config = crate::test_support::presentation_config(
            json!({"layout":"shoal","look":"classic","htmlLabels":false}),
        );
        let meter = Arc::new(OperationWorkMeter::new(RenderResourcePolicy::constrained()));
        let measurer = DeterministicTextMeasurer::default();
        let route = [
            LayoutPoint { x: 61.0, y: 96.0 },
            LayoutPoint { x: 181.0, y: 96.0 },
        ];
        let (prepared, boundary_index, ()) = UsecasePreparation {
            model: &model,
            config: &config,
            native_theme: None,
            canvas_background: None,
            measurer: &measurer,
            math_renderer: None,
            work_meter: Arc::clone(&meter),
        }
        .prepare_canonical(|_, _, measured, _| {
            let boundary_index = measured
                .nodes
                .iter()
                .position(|plan| plan.is_boundary)
                .unwrap();
            let nodes = measured
                .nodes
                .iter()
                .map(|plan| match plan.id.as_str() {
                    "app" => layout::node(plan, 228.0, 96.0, 160.0, 140.0),
                    "user" => layout::node(plan, 40.0, 96.0, plan.width, plan.height),
                    _ => layout::node(plan, 228.0, 96.0, plan.width, plan.height),
                })
                .collect();
            let edge = &measured.edges[0];
            Ok((
                UsecaseDiagramLayout {
                    nodes,
                    edges: vec![layout::edge(edge, route.to_vec(), None)],
                    bounds: None,
                },
                boundary_index,
                (),
            ))
        })?;
        let diagram_id = SvgId::new("usecase-test").unwrap();
        let operation = RuntimePolicy::deterministic().begin_operation().unwrap();
        let painter = |_: &mut Bounds| {
            Ok(Some(vec![UsecasePaintedEdge {
                path: "M61,96L181,96".into(),
                rough_centerline: None,
                points: route.to_vec(),
                markers: [
                    prepared
                        .measured
                        .marker_for_edge(&prepared.measured.edges[0], true),
                    prepared
                        .measured
                        .marker_for_edge(&prepared.measured.edges[0], false),
                ],
                paint_bounds: Rect::new(60.0, 95.0, 182.0, 97.0),
                stroke_radius: 0.75,
            }]))
        };
        let titles = [(
            "app".to_owned(),
            (
                LayoutLabel {
                    x: 182.0,
                    y: 36.0,
                    width: 32.0,
                    height: 16.0,
                },
                false,
            ),
        )]
        .into_iter()
        .collect();
        let order = [(0, boundary_index)];
        let context = UsecaseSvgContext::new(
            diagram_id,
            RootViewportContext::new(DiagramFamilyId::USECASE, diagram_id),
            &meter,
            &operation,
            None,
            None,
        )
        .with_canonical(UsecaseCanonicalSvg {
            titles: &titles,
            boundary_order: &order,
            panel_captions: &[None],
            paint_edges: &painter,
        });
        with_native_compact_scene(
            UsecaseCompactRequest {
                prepared: &prepared,
                model: &model,
                config: &config,
                diagram_title: None,
                trusted_theme_css: false,
            },
            &measurer,
            &context,
            visit,
        )
    }

    #[test]
    fn compact_scene_paints_actor_ellipse_package_and_marker() {
        let meter = OperationWorkMeter::new(RenderResourcePolicy::constrained());
        fixture("text", |scene, layers, id| {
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
            assert_eq!(scene.markers.len(), 1);
            assert!(scene.viewport.width.is_finite() && scene.viewport.width > 0.0);
            assert!(scene.viewport.height.is_finite() && scene.viewport.height > 0.0);
            merman_render_core::paint_scene::draw_list::DrawList::from_paint_scene(
                "usecase", scene, layers, &meter,
            )?;
            let svg = write_svg_with_edge_layers(scene, id, &meter, layers)?;
            assert!(roxmltree::Document::parse(&svg).is_ok());
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn compact_scene_rejects_markdown_labels() {
        let result = fixture("markdown", |_, _, _| panic!("unsupported scene visited"));
        assert!(matches!(
            result,
            Err::<(), _>(Error::UnsupportedSvgOutputProfile {
                reason: "usecase-rich-label",
                ..
            })
        ));
    }
}

pub struct UsecaseCompactRequest<'a> {
    pub prepared: &'a UsecasePrepared,
    pub model: &'a UsecaseDiagramModel,
    pub config: &'a PresentationConfig,
    pub diagram_title: Option<&'a str>,
    pub trusted_theme_css: bool,
}

#[doc(hidden)]
pub fn with_native_compact_scene<T>(
    request: UsecaseCompactRequest<'_>,
    measurer: &dyn TextMeasurer,
    context: &UsecaseSvgContext<'_>,
    visit: impl FnOnce(&PaintScene<'_>, SceneEdgeLayers<'_>, SvgId<'_>) -> Result<T>,
) -> Result<T> {
    let UsecaseCompactRequest {
        prepared,
        model,
        config,
        diagram_title,
        trusted_theme_css,
    } = request;
    let meter = context.work_meter;
    meter.checkpoint(OperationPhase::Emit)?;
    let binding = &prepared.measured.css;
    merman_render_core::config::admit_compact_theme_css(
        config,
        trusted_theme_css,
        meter,
        "usecase-authored-css",
    )?;
    if binding.look == "handDrawn" || binding.edge_look == "handDrawn" || binding.sketches_edges() {
        merman_render_core::require_rough_svg("usecase", true)?;
        return Err(unsupported("usecase-hand-drawn"));
    }
    if binding
        .mermaid_look
        .as_ref()
        .is_some_and(|look| look.defs.uses_gradient())
        || context.native_theme.is_some_and(|native| {
            !matches!(native.elevation, merman_theme_contract::v2::Elevation::Flat)
        })
    {
        return Err(unsupported("usecase-material"));
    }
    if binding.rotate
        || !model.json_nodes.is_empty()
        || config_bool(config, &["lineHops"]).unwrap_or(false)
    {
        return Err(unsupported("usecase-special-paint"));
    }
    let layout = prepared.layout();
    let work = layout
        .nodes
        .len()
        .saturating_add(layout.edges.len())
        .saturating_add(model.nodes.len())
        .saturating_add(model.notes.len())
        .saturating_add(model.relationships.len())
        .saturating_add(prepared.measured.nodes.len())
        .saturating_add(prepared.measured.edges.len());
    meter.charge_emit_work(work)?;
    let nodes: HashMap<_, _> = layout
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect();
    let plan_nodes: HashMap<_, _> = prepared
        .measured
        .nodes
        .iter()
        .map(|plan| (plan.id.as_str(), plan))
        .collect();
    let source_nodes: HashMap<_, _> = model
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect();
    let notes: HashSet<_> = model.notes.iter().map(|note| note.id.as_str()).collect();
    let edges: HashMap<_, _> = layout
        .edges
        .iter()
        .map(|edge| (edge.id.as_str(), edge))
        .collect();
    let relationships: HashMap<_, _> = model
        .relationships
        .iter()
        .map(|edge| (edge.id.as_str(), edge))
        .collect();
    let html = config_bool(config, &["htmlLabels"]).unwrap_or(true);
    let mut rows = Vec::new();
    for plan in &prepared.measured.nodes {
        meter.charge_emit_work(1 + plan.source_style.len())?;
        if !plan.source_style.trim().is_empty() {
            return Err(unsupported("usecase-node-style"));
        }
        let name = plain_rows(&plan.label, measurer, html, meter)?;
        let stereo = plan
            .stereotype
            .as_ref()
            .map(|plan| plain_rows(plan, measurer, html, meter))
            .transpose()?;
        rows.push((name, stereo));
    }
    let mut edge_rows = Vec::new();
    for plan in &prepared.measured.edges {
        meter.charge_emit_work(1 + plan.source_style.len())?;
        if plan.animated || !plan.source_style.trim().is_empty() {
            return Err(unsupported("usecase-edge-style"));
        }
        edge_rows.push(
            plan.label
                .as_ref()
                .map(|plan| plain_rows(plan, measurer, html, meter))
                .transpose()?,
        );
    }
    let projection = layout.bounds.clone().unwrap_or(Bounds {
        min_x: 0.0,
        min_y: 0.0,
        max_x: 1.0,
        max_y: 1.0,
    });
    #[cfg_attr(
        not(any(
            feature = "layout-shoal",
            feature = "layout-grid",
            feature = "layout-layered"
        )),
        allow(unused_mut)
    )]
    let mut paint_bounds = projection;
    #[cfg(feature = "layout-shoal")]
    let canonical = match &context.canonical {
        Some(canonical) => (canonical.paint_edges)(&mut paint_bounds)?,
        None => None,
    };
    #[cfg(feature = "layout-shoal")]
    let is_canonical = canonical.is_some();
    #[cfg(not(feature = "layout-shoal"))]
    let is_canonical = false;
    #[cfg(feature = "layout-shoal")]
    if canonical
        .as_ref()
        .is_some_and(|edges| edges.len() != prepared.measured.edges.len())
    {
        return Err(unsupported("usecase-edge-projection"));
    }
    #[cfg(feature = "layout-grid")]
    let grid_edges = prepared
        .grid
        .as_ref()
        .map(|grid| {
            super::grid::paint_edges(
                prepared,
                grid,
                &nodes,
                &plan_nodes,
                &mut paint_bounds,
                meter,
            )
        })
        .transpose()?;
    #[cfg(feature = "layout-layered")]
    let layered_routes = prepared.layered.as_ref().and_then(|paint| match paint {
        super::super::layered::Paint::Axes(routes) => Some(routes),
        #[cfg(feature = "layout-dagre")]
        super::super::layered::Paint::DagreFallback => None,
    });
    #[cfg(feature = "layout-layered")]
    let layered_edges = layered_routes
        .map(|routes| {
            super::layered::paint_edges(
                prepared,
                routes,
                config,
                &nodes,
                &plan_nodes,
                &mut paint_bounds,
                context,
            )
        })
        .transpose()?;
    #[cfg(not(any(feature = "layout-grid", feature = "layout-layered")))]
    let _ = plan_nodes;
    #[cfg(feature = "layout-layered")]
    let label_offset = layered_routes.map_or(0.0, |routes| routes.label_y_offset);
    #[cfg(not(feature = "layout-layered"))]
    let label_offset = 0.0;
    let mut bounds = Rect::new(
        paint_bounds.min_x,
        paint_bounds.min_y,
        paint_bounds.max_x,
        paint_bounds.max_y,
    );
    let mut painted_ink = bounds;
    let mut groups = Vec::new();
    let mut captions = Vec::new();
    #[cfg(feature = "layout-shoal")]
    let mut title_frames = Vec::new();
    let canvas = context
        .compact_canvas_background
        .or(binding.canvas_background)
        .or_else(|| match &context.native_theme?.roles.canvas {
            merman_theme_contract::v2::Paint::Solid(color) => Some(*color),
            _ => None,
        });
    if canvas.is_none()
        && context.native_theme.is_some_and(|theme| {
            matches!(
                theme.roles.canvas,
                merman_theme_contract::v2::Paint::LinearGradient(_)
            )
        })
    {
        return Err(unsupported("usecase-canvas-paint"));
    }
    let boundary_indices = prepared
        .measured
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, plan)| plan.is_boundary)
        .enumerate()
        .map(|(color, (index, _))| (color, index));
    let mut order: Vec<_> = boundary_indices.collect();
    #[cfg(feature = "layout-shoal")]
    if let Some(canonical) = context.canonical.as_ref().filter(|_| is_canonical) {
        order = canonical.boundary_order.to_vec();
    }
    let _ = &mut order;
    for (color_index, index) in order {
        let plan = prepared
            .measured
            .nodes
            .get(index)
            .ok_or_else(|| unsupported("usecase-boundary-plan"))?;
        meter.charge_emit_work(1 + plan.id.len())?;
        let node = nodes
            .get(plan.id.as_str())
            .ok_or_else(|| unsupported("usecase-boundary-geometry"))?;
        #[cfg(feature = "layout-layered")]
        let height = if layered_routes.is_some() {
            super::layered::boundary_height(node, plan)
        } else {
            node.height
        };
        #[cfg(not(feature = "layout-layered"))]
        let height = node.height;
        let frame = Rect::from_center_size((node.x, node.y), (node.width, height));
        #[cfg(feature = "layout-shoal")]
        let placed_title = context
            .canonical
            .as_ref()
            .and_then(|geometry| geometry.titles.get(&plan.id))
            .map(|(label, _)| label);
        #[cfg(not(feature = "layout-shoal"))]
        let placed_title: Option<&LayoutLabel> = None;
        let mut group = PositionedGroup::new(plan.id.as_str(), SceneRole::Cluster);
        let fill = fill(
            binding
                .palette_background(color_index)
                .unwrap_or_else(|| binding.boundary.css()),
        )?;
        let border = binding
            .palette
            .get(
                color_index
                    .checked_rem(binding.palette.len())
                    .unwrap_or(usize::MAX),
            )
            .map_or(binding.boundary_border.css(), String::as_str);
        let paint = ScenePaint {
            fill,
            stroke: Some(SceneStroke::new(ink(border)?, 1.0)),
        };
        let (tab_x, tab_width, tab_height) = if plan.package {
            package_tab_geometry(frame.x0, frame.y0, frame.width(), &plan.label, placed_title)
        } else {
            (frame.x0, 0.0, 0.0)
        };
        let body = Rect::new(
            frame.x0,
            frame.y0 + if is_canonical { 0.0 } else { tab_height },
            frame.x1,
            frame.y1,
        );
        let tab = Rect::new(tab_x, frame.y0, tab_x + tab_width, frame.y0 + tab_height);
        if plan.package && !is_canonical {
            push_rect(&mut group, tab, paint, &mut bounds, &mut painted_ink);
        }
        push_rect(&mut group, body, paint, &mut bounds, &mut painted_ink);
        if plan.package && is_canonical {
            push_rect(&mut group, tab, paint, &mut bounds, &mut painted_ink);
        }
        let anchor = placed_title.map_or_else(
            || {
                if plan.package {
                    Point::new(tab.center().x, tab.center().y)
                } else {
                    Point::new(
                        node.x,
                        frame.y0
                            + plan.label.metrics.height / 2.0
                            + config_f64(config, &["flowchart", "subGraphTitleMargin", "top"])
                                .unwrap_or(0.0),
                    )
                }
            },
            |label| Point::new(label.x, label.y),
        );
        #[cfg(feature = "layout-shoal")]
        if is_canonical && !plan.label.text.trim().is_empty() {
            title_frames.push(Rect::from_center_size(
                anchor,
                (plan.label.metrics.width, plan.label.metrics.height),
            ));
        }
        paint_label(
            &mut group,
            &plan.label,
            &rows[index].0,
            anchor,
            ink(binding.title.css())?,
            html,
            measurer,
            meter,
            &mut bounds,
        )?;
        groups.push(group);
    }
    #[cfg(feature = "layout-shoal")]
    let title_cutouts = cutout::CaptionCutouts::new(title_frames, meter)?;
    let mut marker_data = Vec::new();
    for (index, plan) in prepared.measured.edges.iter().enumerate() {
        let edge = edges
            .get(plan.id.as_str())
            .ok_or_else(|| unsupported("usecase-edge-geometry"))?;
        meter.charge_emit_work(1 + edge.points.len())?;
        #[cfg(feature = "layout-shoal")]
        let painted = canonical.as_ref().map(|painted| &painted[index]);
        #[cfg(feature = "layout-shoal")]
        if painted.is_some_and(|painted| painted.rough_centerline.is_some()) {
            return Err(unsupported("usecase-rough-edge"));
        }
        let provider_path: Option<&str> = None;
        #[cfg(feature = "layout-grid")]
        let provider_path = grid_edges
            .as_ref()
            .map(|edges| edges[index].path.as_str())
            .or(provider_path);
        #[cfg(feature = "layout-layered")]
        let provider_path = layered_edges
            .as_ref()
            .map(|edges| edges[index].path.as_str())
            .or(provider_path);
        #[cfg(feature = "layout-shoal")]
        let provider_path = painted
            .map(|painted| painted.path.as_str())
            .or(provider_path);
        let legacy_path;
        let path = if let Some(path) = provider_path {
            path
        } else {
            let mut points = prepared.edge_points(edge);
            meter.charge_emit_work(points.len())?;
            let curve = binding.native_curve().unwrap_or_else(|| {
                if prepared.elk {
                    if edge.points.is_empty() {
                        "linear"
                    } else {
                        "rounded"
                    }
                } else {
                    config.get_str("flowchart.curve").unwrap_or("basis")
                }
            });
            plan.trim_themed_arrows(&mut points, binding.marker_style);
            legacy_path = edge_path::render_path(
                &mut points,
                curve,
                plan.legacy_marker_name(true, binding.marker_style),
                plan.legacy_marker_name(false, binding.marker_style),
            );
            &legacy_path
        };
        meter.charge_emit_work(path.len())?;
        if path.is_empty() {
            continue;
        }
        let path_source = path;
        let path = BezPath::from_svg(path_source).map_err(|_| unsupported("usecase-path"))?;
        let relation = relationships.get(plan.original_id.as_deref().unwrap_or(&plan.id));
        let (stroke, dashed) = match relation.map(|relation| relation.relationship_type) {
            Some(UsecaseRelationshipType::Include) => (binding.include.css(), true),
            Some(UsecaseRelationshipType::Extend) => (binding.extend.css(), true),
            None => (binding.line.css(), true),
            _ => (binding.line.css(), plan.dotted),
        };
        let stroke = SceneStroke {
            dash: dashed.then_some([3.0, 3.0]),
            ..SceneStroke::new(ink(stroke)?, plan.stroke_width())
        };
        let mut refs = [None; 2];
        #[cfg(feature = "layout-shoal")]
        if !title_cutouts
            .shaft_holes(
                path_source,
                path.bounding_box(),
                stroke.width / 2.0,
                Vec2::ZERO,
                meter,
            )?
            .is_empty()
        {
            return Err(unsupported("usecase-title-cutout"));
        }
        for (slot, name) in [plan.start_marker.as_deref(), plan.end_marker.as_deref()]
            .into_iter()
            .enumerate()
        {
            let start = slot == 0;
            #[cfg(feature = "layout-shoal")]
            let marker = if let Some(painted) = painted {
                painted.markers[slot]
                    .as_ref()
                    .map(|marker| canonical_marker(marker, ink(binding.line.css())?, stroke.color))
                    .transpose()?
            } else {
                legacy_marker(plan, name, start, binding, stroke.color)?
            };
            #[cfg(not(feature = "layout-shoal"))]
            let marker = legacy_marker(plan, name, start, binding, stroke.color)?;
            if let Some(marker) = marker {
                refs[slot] = Some(SceneMarkerRef(marker_data.len()));
                marker_data.push(marker);
            }
        }
        let mut group = PositionedGroup::new(plan.id.as_str(), SceneRole::Edge);
        group.path_with_markers(
            path_commands(&path, [0.0; 2]),
            ScenePaint {
                fill: None,
                stroke: Some(stroke),
            },
            refs[0],
            refs[1],
        );
        let outset = stroke.width / 2.0
            + if refs.iter().any(Option::is_some) {
                6.0
            } else {
                0.0
            };
        let path_box = path.bounding_box();
        bounds = bounds.union(path_box);
        painted_ink = painted_ink.union(path_box.inflate(outset, outset));
        groups.push(group);
        if let Some(((plan, rows), seat)) = plan
            .label
            .as_ref()
            .zip(edge_rows[index].as_ref())
            .zip(edge.label.as_ref())
        {
            let anchor = Point::new(seat.x, seat.y + label_offset);
            let frame = Rect::from_center_size(anchor, (seat.width, seat.height));
            let mut group =
                PositionedGroup::new(format!("{}-label", edge.id), SceneRole::EdgeLabel);
            #[cfg(feature = "layout-shoal")]
            if is_canonical
                && context
                    .native_theme
                    .is_none_or(|theme| theme.form.edge_label_bg == EdgeLabelBackground::Auto)
                && !config.explicit_config_owns_path("themeVariables.edgeLabelBackground")
                && context
                    .canonical
                    .as_ref()
                    .and_then(|canonical| canonical.panel_captions.get(index))
                    .is_some_and(Option::is_some)
            {
                return Err(unsupported("usecase-panel-caption"));
            }
            let background = fill(binding.edge_background.css())?.filter(|paint| paint.alpha > 0.0);
            if let Some(background) = background {
                push_rect(
                    &mut group,
                    frame,
                    ScenePaint {
                        fill: Some(background),
                        stroke: None,
                    },
                    &mut bounds,
                    &mut painted_ink,
                );
            } else {
                return Err(unsupported("usecase-transparent-caption"));
            }
            paint_label(
                &mut group,
                plan,
                rows,
                anchor,
                ink(binding.text.css())?,
                html,
                measurer,
                meter,
                &mut bounds,
            )?;
            captions.push(group);
        }
    }
    groups.extend(captions);
    for (color_index, (index, plan)) in prepared
        .measured
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, plan)| !plan.is_boundary)
        .enumerate()
    {
        if plan.dagre_helper {
            continue;
        }
        meter.charge_emit_work(1 + plan.id.len())?;
        let node = nodes
            .get(plan.id.as_str())
            .ok_or_else(|| unsupported("usecase-node-geometry"))?;
        let source = source_nodes.get(plan.id.as_str()).copied();
        let note = notes.contains(plan.id.as_str());
        let is_actor = source.is_some_and(|source| source.kind == UsecaseNodeKind::Actor);
        let role = if note {
            SceneRole::Note
        } else {
            SceneRole::Node
        };
        let mut group = PositionedGroup::new(plan.id.as_str(), role);
        let face = if is_actor {
            &binding.actor
        } else if note {
            &binding.note
        } else {
            &binding.body
        };
        let outline = if is_actor {
            binding.actor_outline(config, is_canonical)
        } else if note {
            &binding.note_border
        } else {
            &binding.border
        };
        let slot = color_index.checked_rem(binding.palette.len());
        let fill_value = slot
            .and_then(|slot| binding.palette_background(slot))
            .filter(|_| !note)
            .unwrap_or(face.css());
        let stroke_value = slot
            .and_then(|slot| binding.palette.get(slot))
            .filter(|_| !note)
            .map_or(outline.css(), String::as_str);
        let shape = paint(fill_value, stroke_value, if note { 1.3 } else { 2.0 })?;
        let text_color = ink(if is_actor {
            binding.actor_text.css()
        } else if note {
            binding.note_text.css()
        } else {
            binding.text.css()
        })?;
        let mut name_y = node.y;
        let stereo_height = plan
            .stereotype
            .as_ref()
            .map_or(0.0, |plan| plan.metrics.height);
        let gap = if plan.stereotype.is_some() && source.is_some_and(|source| source.business) {
            2.0
        } else {
            0.0
        };
        let mut stereo_y = node.y - (plan.label.metrics.height + gap) / 2.0;
        if let Some(source) = source.filter(|_| is_actor) {
            let placement = ActorPlacement::legacy(node.height);
            #[cfg(feature = "layout-shoal")]
            let placement = if is_canonical {
                ActorPlacement::canonical(plan, source.actor_type).placement
            } else {
                placement
            };
            let origin = [node.x, node.y + placement.glyph_y];
            let silhouette = match source.actor_type {
                UsecaseActorType::Normal => actor::NORMAL,
                UsecaseActorType::Awesome => actor::AWESOME,
                UsecaseActorType::Hollow => {
                    group.push(SceneItem::Circle(SceneCircle {
                        center: [origin[0], origin[1] + actor::HOLLOW_HEAD_Y],
                        radius: actor::HOLLOW_HEAD_RADIUS,
                        paint: ScenePaint {
                            fill: None,
                            ..shape
                        },
                    }));
                    actor::HOLLOW_BODY
                }
                UsecaseActorType::Icon => return Err(unsupported("usecase-icon")),
            };
            meter.charge_emit_work(silhouette.len())?;
            let path =
                BezPath::from_svg(silhouette).map_err(|_| unsupported("usecase-actor-path"))?;
            group.path(
                path_commands(&path, origin),
                if source.actor_type == UsecaseActorType::Hollow {
                    ScenePaint {
                        fill: None,
                        ..shape
                    }
                } else {
                    shape
                },
            );
            let actor_box = Rect::from_center_size((node.x, node.y), (node.width, node.height));
            bounds = bounds.union(actor_box);
            painted_ink = painted_ink.union(actor_box.inflate(1.0, 1.0));
            name_y = node.y + actor::name_bounds(plan, placement.caption_top).center().y;
            stereo_y = node.y + placement.caption_top + stereo_height / 2.0;
        } else {
            let size = node_shape_size(node, plan);
            let frame = Rect::from_center_size((node.x, node.y), size);
            if plan.ellipse {
                let [rx, ry] = [size.width / 2.0, size.height / 2.0];
                group.push(SceneItem::Ellipse(SceneEllipse {
                    center: [node.x, node.y],
                    radii: [rx, ry],
                    paint: shape,
                }));
                if source.is_some_and(|source| source.business)
                    && let Some(stroke) = shape.stroke
                {
                    let width = plan.label.metrics.width.max(
                        plan.stereotype
                            .as_ref()
                            .map_or(0.0, |label| label.metrics.width),
                    );
                    let [first, last] = [width / 2.0 + 2.0, rx - 2.0];
                    let seat = |x: f64| ry * (1.0 - (x / rx).powi(2)).max(0.0).sqrt();
                    group.line(
                        [node.x + first, node.y + seat(first)],
                        [node.x + last, node.y - seat(last)],
                        stroke,
                    );
                }
                bounds = bounds.union(frame);
                painted_ink = painted_ink.union(frame.inflate(1.0, 1.0));
            } else {
                push_rect(&mut group, frame, shape, &mut bounds, &mut painted_ink);
            }
            name_y += (stereo_height + gap) / 2.0;
        }
        if let Some((stereo, text)) = plan.stereotype.as_ref().zip(rows[index].1.as_ref()) {
            paint_label(
                &mut group,
                stereo,
                text,
                Point::new(node.x, stereo_y),
                text_color,
                html,
                measurer,
                meter,
                &mut bounds,
            )?;
        }
        paint_label(
            &mut group,
            &plan.label,
            &rows[index].0,
            Point::new(node.x, name_y),
            text_color,
            html,
            measurer,
            meter,
            &mut bounds,
        )?;
        groups.push(group);
    }
    let title = model
        .title
        .as_deref()
        .or(diagram_title)
        .filter(|text| !text.trim().is_empty());
    let title_text = title.map(decode_svg_text_content_entities);
    if let Some(text) = title_text.as_deref() {
        meter.charge_emit_work(text.len())?;
        let style = LabelStyle::from_text_style(
            binding
                .native_title_font
                .as_ref()
                .unwrap_or(&binding.root_font),
            ink(binding.title.css())?,
        )?;
        if let Some(label) = label(
            text,
            Point::new(bounds.center().x, bounds.y0 - 8.0),
            SceneTextAnchor::Middle,
            LabelBaseline::Bottom,
            style,
            measurer,
        )? {
            bounds = bounds.union(label.bounds());
            let mut group = PositionedGroup::new("title", SceneRole::Annotation);
            group.push_label(label);
            groups.push(group);
        }
    }
    let markers: Vec<_> = marker_data
        .iter()
        .map(|(marker, commands)| SceneMarker {
            commands: if commands.is_empty() {
                marker.commands
            } else {
                commands
            },
            ..*marker
        })
        .collect();
    let padding = usecase_diagram_padding(config);
    let canvas = canvas
        .map(|color: Color| ink(&color.to_string()))
        .transpose()?;
    with_scene_and_markers(
        &groups,
        &markers,
        viewport(
            bounds.inflate(padding, padding).union(painted_ink),
            &context.viewport,
            canvas,
        )?,
        SceneMetadata {
            title: model.acc_title.as_deref().or(title),
            description: model.acc_description.as_deref(),
        },
        meter,
        |scene| visit(scene, SceneEdgeLayers::default(), context.diagram_id),
    )
}

fn push_rect(
    group: &mut PositionedGroup<'_>,
    frame: Rect,
    paint: ScenePaint,
    bounds: &mut Rect,
    painted_ink: &mut Rect,
) {
    let outset = paint.stroke.map_or(0.0, |stroke| stroke.width / 2.0);
    *bounds = bounds.union(frame);
    *painted_ink = painted_ink.union(frame.inflate(outset, outset));
    group.push(SceneItem::Rect(SceneRect {
        bounds: scene_box(frame),
        radius: 0.0,
        paint,
    }));
}

fn plain_rows(
    plan: &UsecaseLabelPlan,
    measurer: &dyn TextMeasurer,
    html: bool,
    meter: &OperationWorkMeter,
) -> Result<Vec<String>> {
    meter.charge_emit_work(1 + plan.text.len())?;
    let text = super::super::normalize_plain_label_line_breaks(&plan.text);
    if plan.label_type != UsecaseLabelType::Text
        || (text.contains('<') && text.contains('>'))
        || text.contains("$$")
        || !plan.styles.is_empty()
    {
        return Err(unsupported("usecase-rich-label"));
    }
    let lines = mermaid_markdown_to_wrapped_word_lines(
        measurer,
        &text,
        &plan.style,
        plan.max_width,
        if html {
            WrapMode::HtmlLike
        } else {
            WrapMode::SvgLike
        },
    );
    lines
        .into_iter()
        .map(|line| {
            meter.charge_emit_work(1 + line.len())?;
            if line
                .iter()
                .any(|(_, kind)| *kind != MermaidMarkdownWordType::Normal)
            {
                return Err(unsupported("usecase-rich-label"));
            }
            let row = line
                .into_iter()
                .map(|(text, _)| text)
                .collect::<Vec<_>>()
                .join(" ");
            Ok(decode_svg_text_content_entities(&row).into_owned())
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn paint_label<'a>(
    group: &mut PositionedGroup<'a>,
    plan: &'a UsecaseLabelPlan,
    rows: &'a [String],
    anchor: Point,
    color: SceneColor,
    html: bool,
    measurer: &dyn TextMeasurer,
    meter: &OperationWorkMeter,
    bounds: &mut Rect,
) -> Result<()> {
    let style = StyledLabelStyle::from_text_style(&plan.style, color)?;
    for (index, text) in rows.iter().enumerate() {
        meter.charge_emit_work(1 + text.len())?;
        let y = anchor.y
            + (index as f64 - rows.len().saturating_sub(1) as f64 / 2.0)
                * style.base.size
                * if html { 1.5 } else { 1.1 };
        if let Some(label) = label_styled(
            text,
            Point::new(anchor.x, y),
            SceneTextAnchor::Middle,
            LabelBaseline::Middle,
            style,
            measurer,
        )? {
            *bounds = bounds.union(label.bounds());
            group.push_label(label);
        }
    }
    Ok(())
}

type OwnedMarker = (SceneMarker<'static>, Vec<ScenePathCommand>);

#[cfg(feature = "layout-shoal")]
fn canonical_marker(
    marker: &super::super::UsecaseMarker,
    line: SceneColor,
    themed: SceneColor,
) -> Result<OwnedMarker> {
    use super::super::marker::UsecaseMarkerShape;
    match &marker.shape {
        UsecaseMarkerShape::Themed(marker) => themed_marker(*marker, themed),
        UsecaseMarkerShape::Named(marker) => {
            let (width, height) = marker.dimensions();
            let commands = if let Some(radius) = marker.radius() {
                circle_commands([radius, radius], radius)
            } else {
                path_commands(&marker.path(), [0.0; 2])
            };
            Ok((
                SceneMarker {
                    view_box: None,
                    reference: [marker.ref_x, marker.ref_y()],
                    width,
                    height,
                    units: SceneMarkerUnits::UserSpaceOnUse,
                    orient: SceneMarkerOrient::Auto,
                    round_stroke: true,
                    commands: &[],
                    paint: ScenePaint {
                        fill: (!marker.is_extension()).then_some(line),
                        stroke: (marker.stroke_width > 0.0)
                            .then_some(SceneStroke::new(line, marker.stroke_width)),
                    },
                    extra_parts: &[],
                    overflow_visible: Some(true),
                },
                commands,
            ))
        }
    }
}

fn themed_marker(marker: ThemedArrow, color: SceneColor) -> Result<OwnedMarker> {
    let (spec, stem) = marker.compact_parts();
    if stem.is_some() {
        return Err(unsupported("usecase-marker-stem"));
    }
    Ok((spec.compact(color), Vec::new()))
}

fn legacy_marker(
    plan: &UsecaseEdgePlan,
    name: Option<&str>,
    start: bool,
    binding: &UsecaseCssBinding,
    color: SceneColor,
) -> Result<Option<OwnedMarker>> {
    let Some(name) = name else {
        return Ok(None);
    };
    if let Some(marker) = plan.themed_arrow(start, binding.marker_style) {
        return themed_marker(marker, color).map(Some);
    }
    let margin = binding.look == "neo";
    if name == "extension" {
        let width = if margin { 8.0 } else { 17.0 };
        let (tip, base) = if start { (0.0, width) } else { (width, 0.0) };
        return Ok(Some((
            SceneMarker {
                view_box: None,
                reference: [if start { width } else { 0.0 }, 6.0],
                width,
                height: 12.0,
                units: SceneMarkerUnits::UserSpaceOnUse,
                orient: SceneMarkerOrient::Auto,
                round_stroke: false,
                commands: &[],
                paint: ScenePaint {
                    fill: fill(binding.main.css())?,
                    stroke: Some(SceneStroke::new(
                        ink(binding.line.css())?,
                        if margin { 2.0 } else { 1.0 },
                    )),
                },
                extra_parts: &[],
                overflow_visible: Some(true),
            },
            vec![
                ScenePathCommand::MoveTo([base, 0.0]),
                ScenePathCommand::LineTo([tip, 6.0]),
                ScenePathCommand::LineTo([base, 12.0]),
                ScenePathCommand::Close,
            ],
        )));
    }
    let Some(kind) = base_marker_variant(Some(name), start, margin) else {
        return Err(unsupported("usecase-marker"));
    };
    let geometry = kind.geometry();
    let attr = |key| {
        geometry
            .attributes
            .iter()
            .find_map(|(name, value)| (*name == key).then_some(*value))
    };
    let shape = |key| {
        geometry
            .shape_attributes
            .iter()
            .find_map(|(name, value)| (*name == key).then_some(*value))
    };
    let number = |text: Option<&str>| {
        text.and_then(|value| value.parse::<f64>().ok())
            .ok_or_else(|| unsupported("usecase-marker-geometry"))
    };
    let view_box = attr("viewBox")
        .map(|value| -> Result<SceneBox> {
            let mut values = value.split_ascii_whitespace();
            Ok(SceneBox {
                x: number(values.next())?,
                y: number(values.next())?,
                width: number(values.next())?,
                height: number(values.next())?,
            })
        })
        .transpose()?;
    let commands = match geometry.shape {
        "path" => path_commands(
            &BezPath::from_svg(shape("d").unwrap_or_default())
                .map_err(|_| unsupported("usecase-marker-path"))?,
            [0.0; 2],
        ),
        "polygon" => {
            let path = format!("M{}Z", shape("points").unwrap_or_default());
            path_commands(
                &BezPath::from_svg(&path).map_err(|_| unsupported("usecase-marker-polygon"))?,
                [0.0; 2],
            )
        }
        "circle" => circle_commands(
            [number(shape("cx"))?, number(shape("cy"))?],
            number(shape("r"))?,
        ),
        _ => return Err(unsupported("usecase-marker-shape")),
    };
    let ink = ink(binding.line.css())?;
    let stroke_width = geometry
        .style
        .split(';')
        .find_map(|entry| entry.trim().strip_prefix("stroke-width:"))
        .and_then(|value| value.trim().parse::<f64>().ok())
        .unwrap_or(1.0);
    Ok(Some((
        SceneMarker {
            view_box,
            reference: [number(attr("refX"))?, number(attr("refY"))?],
            width: number(attr("markerWidth"))?,
            height: number(attr("markerHeight"))?,
            units: if attr("markerUnits") == Some("userSpaceOnUse") {
                SceneMarkerUnits::UserSpaceOnUse
            } else {
                SceneMarkerUnits::StrokeWidth
            },
            orient: SceneMarkerOrient::Auto,
            round_stroke: false,
            commands: &[],
            paint: ScenePaint {
                fill: (!kind.cross()).then_some(ink),
                stroke: (stroke_width > 0.0).then_some(SceneStroke::new(ink, stroke_width)),
            },
            extra_parts: &[],
            overflow_visible: None,
        },
        commands,
    )))
}

fn circle_commands([x, y]: [f64; 2], radius: f64) -> Vec<ScenePathCommand> {
    let arc = |end| ScenePathCommand::ArcTo {
        radii: [radius; 2],
        x_axis_rotation_deg: 0.0,
        large_arc: true,
        clockwise: true,
        end,
    };
    vec![
        ScenePathCommand::MoveTo([x + radius, y]),
        arc([x - radius, y]),
        arc([x + radius, y]),
        ScenePathCommand::Close,
    ]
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
