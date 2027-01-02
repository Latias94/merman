use super::*;

#[cfg(all(test, feature = "native-compact", feature = "layout-shoal"))]
mod tests {
    use super::*;
    use crate::requirement::{
        RequirementDiagramLayout, measure_requirement, measure_requirement_relationship,
    };
    use merman_model::family::DiagramFamilyId;
    use merman_render_core::{resources::RenderResourcePolicy, text::DeterministicTextMeasurer};
    use serde_json::json;
    use std::{collections::HashMap, sync::Arc};

    fn fixture<T>(
        look: &str,
        visit: impl FnOnce(&PaintScene<'_>, SceneEdgeLayers<'_>, SvgId<'_>) -> Result<T>,
    ) -> Result<T> {
        let config = crate::test_support::presentation_config(
            json!({"layout":"shoal","look":look,"htmlLabels":false}),
        );
        let model = serde_json::from_value(json!({
            "requirements":[{"name":"Login","type":"requirement","text":"Check credentials"}],
            "elements":[{"name":"Gateway","type":"service"}],
            "relationships":[{"src":"Gateway","dst":"Login","type":"satisfies"}]
        }))
        .unwrap();
        let meter = Arc::new(OperationWorkMeter::new(RenderResourcePolicy::constrained()));
        let measurer = DeterministicTextMeasurer::default();
        let theme = RequirementPaintThemePlan::resolve(None, &config, &model, &meter)?;
        let measured = measure_requirement(
            &model,
            config.as_config(),
            &measurer,
            &theme.css().layout,
            &meter,
        )?;
        let relationship = measure_requirement_relationship(
            &model.relationships[0],
            0,
            &measurer,
            &measured.styles,
        )?;
        let mut edge: LayoutEdge = serde_json::from_value(json!({"id":relationship.identity().name,"from":"Gateway","to":"Login","points":[],"label":null})).unwrap();
        edge.label = Some(merman_render_core::LayoutLabel {
            x: 290.0,
            y: 80.0,
            width: relationship.label_size.width,
            height: relationship.label_size.height,
        });
        let mut layout_nodes = Vec::new();
        let mut plans = HashMap::new();
        for (id, plan) in measured.nodes {
            let center = if id == "Login" { 470.0 } else { 110.0 };
            let frame = Rect::from_center_size((center, 80.0), (plan.width, plan.height));
            if id == "Login" {
                edge.points.push(LayoutPoint {
                    x: frame.x0,
                    y: 80.0,
                });
            } else {
                edge.points.insert(
                    0,
                    LayoutPoint {
                        x: frame.x1,
                        y: 80.0,
                    },
                );
            }
            layout_nodes.push(crate::requirement::requirement_layout_node(
                id.to_string(),
                merman_render_core::graph_layout::Rect {
                    x: frame.x0,
                    y: frame.y0,
                    width: frame.width(),
                    height: frame.height(),
                },
            ));
            plans.insert(id.into_owned(), plan.into_render_plan());
        }
        let edge_plans = [(
            RequirementEdgeIdentity::from(&edge).into_owned(),
            relationship.plan,
        )]
        .into_iter()
        .collect();
        let prepared = RequirementPreparedArtifact::from_shoal(
            RequirementDiagramLayout {
                nodes: layout_nodes,
                edges: vec![edge],
                bounds: None,
            },
            plans,
            edge_plans,
            measured.binding,
        );
        let diagram_id = SvgId::new("requirement-test").unwrap();
        let randomness = merman_render_core::rough_svg::operation_randomness(
            &merman_model::runtime::RuntimePolicy::deterministic()
                .begin_operation()
                .unwrap(),
            1.0,
            "render.requirement.roughjs",
        );
        let painter = |edge: &LayoutEdge, _, _| {
            let start = &edge.points[0];
            let end = &edge.points[1];
            Ok((
                format!("M{},{}L{},{}", start.x, start.y, end.x, end.y),
                RequirementCanonicalEdge {
                    points: edge.points.clone(),
                    bounds: Bounds {
                        min_x: start.x,
                        max_x: end.x,
                        min_y: start.y,
                        max_y: end.y,
                    },
                },
            ))
        };
        let context = RequirementSvgContext::new(
            diagram_id,
            root_svg::RootViewportContext::new(DiagramFamilyId::REQUIREMENT, diagram_id),
            &meter,
            &randomness,
        )
        .with_canonical_routes(&painter);
        with_native_compact_scene(
            RequirementCompactRequest {
                prepared: &prepared,
                model: &model,
                paint_theme: &theme,
                config: &config,
                diagram_title: None,
                canvas: None,
                trusted_theme_css: false,
            },
            &measurer,
            &context,
            visit,
        )
    }

    #[test]
    fn compact_scene_paints_cards_and_relation_marker() {
        let meter = OperationWorkMeter::new(RenderResourcePolicy::constrained());
        fixture("classic", |scene, layers, id| {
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
            assert_eq!(count(SceneRole::EdgeLabel), 1);
            assert!(!scene.markers.is_empty());
            assert!(scene.viewport.width.is_finite() && scene.viewport.width > 0.0);
            assert!(scene.viewport.height.is_finite() && scene.viewport.height > 0.0);
            merman_render_core::paint_scene::draw_list::DrawList::from_paint_scene(
                "requirement",
                scene,
                layers,
                &meter,
            )?;
            let svg = write_svg_with_edge_layers(scene, id, &meter, layers)?;
            let document = roxmltree::Document::parse(&svg).unwrap();
            assert!(
                document
                    .descendants()
                    .any(|node| node.is_text() && node.text() == Some("<<satisfies>>"))
            );
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn compact_scene_rejects_hand_drawn_requirements() {
        let result = fixture("handDrawn", |_, _, _| panic!("unsupported scene visited"));
        #[cfg(not(feature = "rough-svg"))]
        assert!(
            matches!(result,Err::<(),_>(Error::MissingCapability{capability:merman_render_core::RenderCapability::RoughSvg,diagram_type}) if diagram_type=="requirement")
        );
        #[cfg(feature = "rough-svg")]
        assert!(matches!(
            result,
            Err::<(), _>(Error::UnsupportedSvgOutputProfile {
                reason: "requirement-hand-drawn",
                ..
            })
        ));
    }
}
use crate::requirement::{
    RequirementNodeRenderPlan, RequirementPaintThemePlan, RequirementPreparedArtifact,
};
use kurbo::{BezPath, Shape};
use merman_model::presentation::PresentationConfig;
use merman_render_core::{
    entities::decode_svg_text_content_entities,
    paint_scene::{positioned::*, *},
    text::{
        WrapMode, inline_html::MermaidMarkdownWordType, mermaid_markdown_to_wrapped_word_lines,
    },
};
use merman_theme_contract::v2::Color;

pub struct RequirementCompactRequest<'a> {
    pub prepared: &'a RequirementPreparedArtifact,
    pub model: &'a RequirementDiagramModel,
    pub paint_theme: &'a RequirementPaintThemePlan,
    pub config: &'a PresentationConfig,
    pub diagram_title: Option<&'a str>,
    pub canvas: Option<Color>,
    pub trusted_theme_css: bool,
}

#[doc(hidden)]
pub fn with_native_compact_scene<T>(
    request: RequirementCompactRequest<'_>,
    measurer: &dyn TextMeasurer,
    context: &RequirementSvgContext<'_>,
    visit: impl FnOnce(&PaintScene<'_>, SceneEdgeLayers<'_>, SvgId<'_>) -> Result<T>,
) -> Result<T> {
    let RequirementCompactRequest {
        prepared,
        model,
        paint_theme,
        config,
        diagram_title,
        canvas,
        trusted_theme_css,
    } = request;
    let meter = context.work_meter;
    meter.checkpoint(OperationPhase::Emit)?;
    merman_render_core::config::admit_compact_theme_css(
        config,
        trusted_theme_css,
        meter,
        "requirement-authored-css",
    )?;
    let binding = paint_theme.css();
    let config_view = super::super::RequirementConfigView::new(config);
    let settings = config_view.render_settings_with_binding(binding);
    let native = binding.native.as_ref();
    let edge_style = binding.edge_style();
    if settings.look.is_hand_drawn() || edge_style == Some(EdgeStyle::Sketch) {
        merman_render_core::require_rough_svg("requirement", true)?;
        return Err(unsupported("requirement-hand-drawn"));
    }
    if PreparedLookDefs::new(config).uses_gradient()
        || native.is_none()
            && binding.common.references_builtin_drop_shadow()
            && settings.look.is_neo()
    {
        return Err(unsupported("requirement-material"));
    }
    if merman_render_core::config::config_bool(config, &["lineHops"]).unwrap_or(false) {
        return Err(unsupported("requirement-line-hops"));
    }
    let (layout, nodes, edges) = prepared.render_parts();
    let measurement = prepared.label_measurements_for_render_with_typography(measurer, binding);
    let base_style = TextStyle {
        font_family: Some(settings.font_family.clone()),
        font_size: settings.font_size,
        ..TextStyle::default()
    };
    let mut rows = Vec::new();
    for node in &layout.nodes {
        meter.charge_emit_work(1 + node.id.len())?;
        let prepared_node = nodes
            .get(&node.id)
            .ok_or_else(|| unsupported("requirement-node-geometry"))?;
        let (ordinal, label_plan) = match prepared_node {
            RequirementNodeRenderPlan::Semantic {
                source_ordinal,
                label,
            } => (*source_ordinal, label),
            #[cfg(feature = "layout-dagre")]
            RequirementNodeRenderPlan::EdgeLabelAnchor => continue,
        };
        let declaration = model
            .requirements
            .get(ordinal)
            .map(|req| (&req.css_styles, &req.classes))
            .or_else(|| {
                model
                    .elements
                    .get(ordinal.saturating_sub(model.requirements.len()))
                    .map(|element| (&element.css_styles, &element.classes))
            })
            .ok_or_else(|| unsupported("requirement-node-plan"))?;
        meter.charge_emit_work(declaration.0.len().saturating_add(declaration.1.len()))?;
        if !declaration.0.is_empty()
            || declaration
                .1
                .iter()
                .any(|class| model.classes.contains_key(class))
            || model.classes.contains_key("default")
        {
            return Err(unsupported("requirement-node-style"));
        }
        for line in &label_plan.lines {
            meter.charge_emit_work(1 + line.display_text.len())?;
        }
        let label_plan = measurement.node_plan_for_render(label_plan)?;
        let mut lines = Vec::new();
        for line in &label_plan.lines {
            let style = label_plan.typography.resolve_text_style(&TextStyle {
                font_weight: line.bold.then(|| "bold".to_owned()),
                ..base_style.clone()
            });
            let text = plain_rows(
                &line.display_text,
                &style,
                measurer,
                settings.html_labels,
                line.metrics.max_width_px as f64,
                meter,
            )?;
            lines.push((style, text));
        }
        rows.push((node, ordinal, label_plan, lines));
    }
    let mut groups = Vec::new();
    let mut labels = Vec::new();
    let captions = layout
        .edges
        .iter()
        .map(|edge| {
            meter.charge_emit_work(1)?;
            let plan = edges
                .get(&RequirementEdgeIdentity::from(edge))
                .ok_or_else(|| unsupported("requirement-edge-plan"))?;
            let text = if edge.label.is_some() && plan.has_label {
                meter.charge_emit_work(plan.display_text.len())?;
                Some(decode_svg_text_content_entities(&plan.display_text))
            } else {
                None
            };
            Ok((plan, text))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut bounds = layout.bounds.as_ref().map_or(Rect::ZERO, |bounds| {
        Rect::new(bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y)
    });
    let mut painted_ink = bounds;
    let connector = binding.canonical_stroke_width(&config_view);
    let edge_ink = ink(&binding.relation_color)?;
    #[cfg(feature = "layout-shoal")]
    let canonical = context.canonical_routes.is_some();
    #[cfg(not(feature = "layout-shoal"))]
    let canonical = false;
    let markers = markers(
        edge_ink,
        connector,
        canonical || native.is_some(),
        settings.look.is_neo(),
    );
    #[cfg(feature = "layout-shoal")]
    let markers = if canonical {
        let native_markers = binding.native_relation_markers();
        std::array::from_fn(|index| {
            native_markers[index].map_or(markers[index], |marker| marker.compact(edge_ink))
        })
    } else {
        markers
    };
    for (index, (edge, (plan, caption))) in layout.edges.iter().zip(&captions).enumerate() {
        meter.charge_emit_work(1 + edge.points.len())?;
        let mut group =
            PositionedGroup::new(format!("{}-{index}", plan.rendered_id), SceneRole::Edge);
        let d = edge_geometry(
            prepared,
            edge,
            index,
            edge_style,
            connector,
            &config_view,
            context,
        )?;
        meter.charge_emit_work(d.len())?;
        if d.is_empty() {
            continue;
        }
        let path = BezPath::from_svg(&d).map_err(|_| unsupported("requirement-path"))?;
        let commands = path_commands(&path, [0.0; 2]);
        if commands.len() < 2 {
            continue;
        }
        let stroke = SceneStroke {
            dash: (plan.relationship_type != "contains").then_some([10.0, 7.0]),
            ..SceneStroke::new(edge_ink, connector)
        };
        group.path_with_markers(
            commands,
            ScenePaint {
                fill: None,
                stroke: Some(stroke),
            },
            plan.marker_start.then_some(SceneMarkerRef(0)),
            plan.marker_end.then_some(SceneMarkerRef(1)),
        );
        let outset = if plan.marker_start || plan.marker_end {
            connector / 2.0 + 10.0
        } else {
            connector / 2.0
        };
        let path_box = path.bounding_box();
        bounds = bounds.union(path_box);
        painted_ink = painted_ink.union(path_box.inflate(outset, outset));
        groups.push(group);
        if let Some((seat, caption)) = edge.label.as_ref().zip(caption.as_deref()) {
            #[cfg(feature = "layout-shoal")]
            if canonical && native.is_some_and(|style| style.automatic_caption.is_some()) {
                return Err(unsupported("requirement-automatic-caption"));
            }
            let mut group = PositionedGroup::new(
                format!("{}-label-{index}", plan.rendered_id),
                SceneRole::EdgeLabel,
            );
            let anchor = edge_label_anchor(prepared, edge, &d, canonical, &config_view, seat);
            let frame = Rect::from_center_size((anchor.x, anchor.y), (seat.width, seat.height));
            let background = if settings.edge_html_labels {
                &binding.requirement_edge_label_background
            } else {
                &binding.edge_label_background
            };
            if let Some(fill) = fill(background)?.filter(|fill| fill.alpha > 0.0) {
                group.push(SceneItem::Rect(SceneRect {
                    bounds: scene_box(frame),
                    radius: 0.0,
                    paint: ScenePaint {
                        fill: Some(fill),
                        stroke: None,
                    },
                }));
            } else if canonical {
                return Err(unsupported("requirement-transparent-caption"));
            }
            let style = StyledLabelStyle::from_text_style(
                &base_style,
                ink(&binding.relation_label_color)?,
            )?;
            if let Some(text) = label_styled(
                caption,
                Point::new(anchor.x, anchor.y),
                SceneTextAnchor::Middle,
                LabelBaseline::Middle,
                style,
                measurer,
            )? {
                bounds = bounds.union(text.bounds()).union(frame);
                group.push_label(text);
            }
            labels.push(group);
        }
    }
    groups.extend(labels);
    for (node, ordinal, plan, lines) in &rows {
        meter.charge_emit_work(1)?;
        let visual = paint_theme
            .node_visual(*ordinal)
            .ok_or_else(|| unsupported("requirement-node-paint"))?;
        let frame = rect(node.x, node.y, node.width, node.height)?;
        let radius = native
            .map_or(0.0, |style| style.radius)
            .min(node.width.min(node.height) / 2.0);
        let mut group = PositionedGroup::new(node.id.as_str(), SceneRole::Node);
        group.push(SceneItem::Rect(SceneRect {
            bounds: scene_box(frame),
            radius,
            paint: paint(&visual.fill, &visual.stroke, visual.stroke_width)?,
        }));
        bounds = bounds.union(frame);
        painted_ink =
            painted_ink.union(frame.inflate(visual.stroke_width / 2.0, visual.stroke_width / 2.0));
        let divider = plan.divider_y_offset.map(|offset| node.y + offset);
        if let Some((native, bottom)) = native.zip(divider).filter(|_| !visual.source_owns_fill) {
            let inset = visual.stroke_width / 2.0;
            let [left, top, right] = [frame.x0 + inset, frame.y0 + inset, frame.x1 - inset];
            let corner = (radius - inset)
                .max(0.0)
                .min((right - left) / 2.0)
                .min(bottom - top);
            if right > left && bottom > top {
                group.path(
                    vec![
                        ScenePathCommand::MoveTo([left, top + corner]),
                        ScenePathCommand::QuadTo {
                            control: [left, top],
                            end: [left + corner, top],
                        },
                        ScenePathCommand::LineTo([right - corner, top]),
                        ScenePathCommand::QuadTo {
                            control: [right, top],
                            end: [right, top + corner],
                        },
                        ScenePathCommand::LineTo([right, bottom]),
                        ScenePathCommand::LineTo([left, bottom]),
                        ScenePathCommand::Close,
                    ],
                    ScenePaint {
                        fill: fill(&native.emphasis)?,
                        stroke: None,
                    },
                );
            }
        }
        let padding = super::super::REQUIREMENT_BOX_PADDING;
        for (line, (style, rows)) in plan.lines.iter().zip(lines) {
            let row_ink = native
                .and_then(|native| {
                    if line.keep_centered && divider.is_some() {
                        Some(native.emphasis_ink.as_str())
                    } else if line.source_index == 4 {
                        model
                            .requirements
                            .get(*ordinal)
                            .filter(|req| !req.risk.trim().is_empty())
                            .map(|req| native.risk_ink(&req.risk))
                    } else {
                        None
                    }
                })
                .unwrap_or(&binding.node_text_color);
            let label_style = StyledLabelStyle::from_text_style(style, ink(row_ink)?)?;
            let align_start = !line.keep_centered && settings.body_text_start;
            let x = if line.keep_centered {
                frame.center().x
            } else {
                node.x
                    + padding / 2.0
                    + if align_start {
                        0.0
                    } else {
                        line.metrics.width / 2.0
                    }
            };
            let top =
                node.y + line.y_offset - line.metrics.height / 2.0 + padding + line.metrics.bbox_y;
            for (index, text) in rows.iter().enumerate() {
                meter.charge_emit_work(1 + text.len())?;
                let at = Point::new(
                    x,
                    top + index as f64
                        * style.font_size
                        * if settings.html_labels { 1.5 } else { 1.1 },
                );
                if let Some(label) = label_styled(
                    text,
                    at,
                    if align_start {
                        SceneTextAnchor::Start
                    } else {
                        SceneTextAnchor::Middle
                    },
                    LabelBaseline::Top,
                    label_style,
                    measurer,
                )? {
                    bounds = bounds.union(label.bounds());
                    group.push_label(label);
                }
            }
        }
        if let Some(y) = divider {
            group.line(
                [frame.x0, y],
                [frame.x1, y],
                SceneStroke::new(
                    ink(native.map_or(visual.stroke.as_str(), |native| native.guide.as_str()))?,
                    visual.stroke_width,
                ),
            );
        }
        groups.push(group);
    }
    let title = diagram_title
        .map(str::trim)
        .filter(|title| !title.is_empty());
    let title_text = title.map(decode_svg_text_content_entities);
    let title_style = TextStyle {
        font_family: native
            .map(|native| native.title_family.clone())
            .or_else(|| base_style.font_family.clone()),
        font_weight: native.map(|native| native.title_weight.clone()),
        ..base_style.clone()
    };
    if let Some(text) = title_text.as_deref() {
        meter.charge_emit_work(text.len())?;
        let style = LabelStyle::from_text_style(
            &title_style,
            ink(native.map_or(binding.common.text_color(), |native| {
                native.title_ink.as_str()
            }))?,
        )?;
        if let Some(label) = label(
            text,
            Point::new(bounds.center().x, bounds.y0 - settings.title_top_margin),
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
    let canvas = canvas.map(|color| ink(&color.to_string())).transpose()?;
    let padding = settings.viewport_padding;
    let final_bounds = bounds.inflate(padding, padding).union(painted_ink);
    with_scene_and_markers(
        &groups,
        &markers,
        viewport(final_bounds, &context.viewport, canvas)?,
        SceneMetadata {
            title: model.acc_title.as_deref().or(title),
            description: model.acc_descr.as_deref(),
        },
        meter,
        |scene| visit(scene, SceneEdgeLayers::default(), context.diagram_id),
    )
}

fn plain_rows(
    source: &str,
    style: &TextStyle,
    measurer: &dyn TextMeasurer,
    html: bool,
    width: f64,
    meter: &OperationWorkMeter,
) -> Result<Vec<String>> {
    if (source.contains('<') && source.contains('>'))
        || source.contains(char::from(96))
        || source.contains("$$")
    {
        return Err(unsupported("requirement-rich-label"));
    }
    let lines = mermaid_markdown_to_wrapped_word_lines(
        measurer,
        source,
        style,
        Some(width),
        if html {
            WrapMode::HtmlLike
        } else {
            WrapMode::SvgLike
        },
    );
    lines
        .into_iter()
        .map(|row| {
            meter.charge_emit_work(1 + row.len())?;
            if row
                .iter()
                .any(|(_, kind)| *kind != MermaidMarkdownWordType::Normal)
            {
                return Err(unsupported("requirement-rich-label"));
            }
            let text = row
                .into_iter()
                .map(|(text, _)| text)
                .collect::<Vec<_>>()
                .join(" ");
            Ok(decode_svg_text_content_entities(&text).into_owned())
        })
        .collect()
}

fn edge_geometry(
    prepared: &RequirementPreparedArtifact,
    edge: &merman_render_core::LayoutEdge,
    _index: usize,
    style: Option<EdgeStyle>,
    _width: f64,
    _config: &super::super::RequirementConfigView<'_, PresentationConfig>,
    _context: &RequirementSvgContext<'_>,
) -> Result<String> {
    #[cfg(feature = "layout-shoal")]
    if let Some(paint) = _context.canonical_routes {
        return paint(edge, _width / 2.0, style).map(|(d, _)| d);
    }
    #[cfg(feature = "layout-layered")]
    if let Some(super::super::layered::Paint::Axes { routing, routes }) = &prepared.layered {
        let authored = match style {
            Some(EdgeStyle::Straight) => "linear",
            Some(EdgeStyle::Orthogonal) => "step",
            _ => "basis",
        };
        let curve = if *routing == EdgeRouting::Curved && style.is_none() {
            Curve::from_mermaid(_config.flowchart_curve())
        } else {
            Curve::for_edge_routing(*routing, authored)
        };
        return layered_route::path(&routes[_index].points, curve, 0.0, 0.0, _context.work_meter);
    }
    #[cfg(feature = "layout-grid")]
    if let Some(grid) = &prepared.grid {
        let mut settings = grid.settings;
        if matches!(style, Some(EdgeStyle::Orthogonal | EdgeStyle::Straight)) {
            settings.curve = "linear";
        }
        return crate::grid_edges::shaft(&edge.points, settings, _context.work_meter);
    }
    Ok(match style {
        Some(EdgeStyle::Orthogonal) => curve::curve_step_path_d_and_bounds(&edge.points).0,
        Some(EdgeStyle::Straight) => curve::curve_linear_path_d(&edge.points),
        None if prepared.uses_elk() && edge.points.len() <= 2 => {
            curve::curve_linear_path_d(&edge.points)
        }
        None if prepared.uses_elk() => curve::curve_rounded_path_d(&edge.points, 5.0),
        _ => curve::curve_basis_path_d(&edge.points),
    })
}

fn edge_label_anchor(
    prepared: &RequirementPreparedArtifact,
    edge: &merman_render_core::LayoutEdge,
    path: &str,
    canonical: bool,
    _config: &super::super::RequirementConfigView<'_, PresentationConfig>,
    seat: &merman_render_core::LayoutLabel,
) -> LayoutPoint {
    let anchor = LayoutPoint {
        x: seat.x,
        y: seat.y,
    };
    #[cfg(feature = "layout-layered")]
    if matches!(
        prepared.layered,
        Some(super::super::layered::Paint::Axes { .. })
    ) {
        return LayoutPoint {
            y: anchor.y + _config.layered_edge_label_y_offset(),
            ..anchor
        };
    }
    #[cfg(feature = "layout-grid")]
    if prepared.grid.is_some() {
        return anchor;
    }
    let _ = prepared;
    if canonical {
        anchor
    } else {
        edge_label_geometry::position_edge_label(
            anchor,
            Some(&edge.points),
            &edge.points,
            path,
            false,
        )
    }
}

fn markers(
    color: SceneColor,
    width: f64,
    user_space: bool,
    neo: bool,
) -> [SceneMarker<'static>; 2] {
    use ScenePathCommand::*;
    const CONTAINS: &[ScenePathCommand] = &[
        MoveTo([19.0, 10.0]),
        ArcTo {
            radii: [9.0, 9.0],
            x_axis_rotation_deg: 0.0,
            large_arc: true,
            clockwise: true,
            end: [1.0, 10.0],
        },
        ArcTo {
            radii: [9.0, 9.0],
            x_axis_rotation_deg: 0.0,
            large_arc: true,
            clockwise: true,
            end: [19.0, 10.0],
        },
        Close,
        MoveTo([1.0, 10.0]),
        LineTo([19.0, 10.0]),
        MoveTo([10.0, 1.0]),
        LineTo([10.0, 19.0]),
    ];
    const ARROW: &[ScenePathCommand] = &[
        MoveTo([0.0, 0.0]),
        LineTo([20.0, 10.0]),
        MoveTo([20.0, 10.0]),
        LineTo([0.0, 20.0]),
    ];
    std::array::from_fn(|index| SceneMarker {
        view_box: (neo && index == 1).then_some(SceneBox {
            x: 0.0,
            y: 0.0,
            width: 25.0,
            height: 20.0,
        }),
        reference: [20.0 * index as f64, 10.0],
        width: 20.0,
        height: 20.0,
        units: if user_space || neo {
            SceneMarkerUnits::UserSpaceOnUse
        } else {
            SceneMarkerUnits::StrokeWidth
        },
        orient: SceneMarkerOrient::Auto,
        round_stroke: false,
        commands: [CONTAINS, ARROW][index],
        paint: ScenePaint {
            fill: None,
            stroke: Some(SceneStroke::new(color, width)),
        },
        extra_parts: &[],
        overflow_visible: Some(user_space),
    })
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
