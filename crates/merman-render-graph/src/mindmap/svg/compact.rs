use super::*;

#[cfg(all(test, feature = "native-compact"))]
mod tests {
    use super::*;
    use crate::mindmap::{MindmapLayoutBackend, MindmapLayoutContext, prepare_mindmap_diagram};
    use merman_model::{family::DiagramFamilyId, presentation::RenderSemanticModel};
    use merman_render_core::{
        resources::RenderResourcePolicy,
        text::{DeterministicTextMeasurer, html_label_layout::CreateTextLayoutPolicy},
    };
    use std::sync::Arc;

    fn fixture<T>(
        source: &str,
        visit: impl FnOnce(&PaintScene<'_>, SceneEdgeLayers<'_>, SvgId<'_>) -> Result<T>,
    ) -> Result<T> {
        let parsed = merman_core::MermaidEngine::new()
            .parse_diagram_for_render_model_sync(source, merman_core::ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let RenderSemanticModel::Mindmap(model) = parsed.model() else {
            panic!("Mindmap fixture");
        };
        let config = &parsed.metadata().effective_config;
        let measurer = DeterministicTextMeasurer::default();
        let meter = Arc::new(OperationWorkMeter::new(RenderResourcePolicy::constrained()));
        let prepared = prepare_mindmap_diagram(
            model,
            config,
            None,
            MindmapLayoutContext {
                backend: MindmapLayoutBackend::TidyTree,
                text_measurer: &measurer,
                math_renderer: None,
                create_text_layout: CreateTextLayoutPolicy::NominalImages,
                work_meter: &meter,
            },
        )?;
        let diagram_id = SvgId::new("mindmap-test").unwrap();
        let context = MindmapSvgContext {
            diagram_id,
            viewport: root_svg::RootViewportContext::new(DiagramFamilyId::MINDMAP, diagram_id),
            text_measurer: &measurer,
            math_renderer: None,
            work_meter: &meter,
            timing: RenderTiming::disabled(),
        };
        with_native_compact_scene(model, config, &prepared, &context, None, None, false, visit)
    }

    #[test]
    fn tidy_tree_compact_scene_paints_all_standard_shapes() {
        let meter = OperationWorkMeter::new(RenderResourcePolicy::constrained());
        fixture("mindmap\n  root((Root))\n    square[Square]\n    rounded(Rounded)\n    hex{{Hexagon}}\n    bang))Bang((\n    cloud)Cloud(\n    plain\n", |scene,layers,id| {
    let count = |role| scene.groups.iter().filter(|group| std::mem::discriminant(&group.role) == std::mem::discriminant(&role)).count();
    assert_eq!(count(SceneRole::Node), 7);
    assert_eq!(count(SceneRole::Edge), 6);
    assert!(scene.viewport.width.is_finite() && scene.viewport.width > 0.0);
    assert!(scene.viewport.height.is_finite() && scene.viewport.height > 0.0);
            merman_render_core::paint_scene::draw_list::DrawList::from_paint_scene("mindmap", scene, layers, &meter)?;
    let svg = write_svg_with_edge_layers(scene, id, &meter, layers)?;
    assert!(roxmltree::Document::parse(&svg).is_ok());
    Ok(())
        }).unwrap();
    }

    #[test]
    fn compact_scene_rejects_rich_labels() {
        let result = fixture("mindmap\n  root[\"\x60**Bold**\x60\"]\n", |_, _, _| {
            panic!("unsupported scene visited")
        });
        assert!(matches!(
            result,
            Err::<(), _>(Error::UnsupportedSvgOutputProfile {
                reason: "mindmap-rich-label",
                ..
            })
        ));
    }
}
use merman_render_core::{
    mermaid_style::parse_css_absolute_length_px,
    paint_scene::{
        positioned::{
            LabelBaseline, LabelStyle, Point, PositionedGroup, Rect, ink, label, paint, scene_box,
            unsupported, viewport, with_scene,
        },
        *,
    },
    text::{
        WrapMode, inline_html::MermaidMarkdownWordType, mermaid_markdown_to_wrapped_word_lines,
    },
};
use merman_theme_contract::v2::Color;
use rustc_hash::FxHashMap;

#[doc(hidden)]
#[allow(clippy::too_many_arguments)]
pub fn with_native_compact_scene<T>(
    model: &MindmapDiagramRenderModel,
    config: &PresentationConfig,
    prepared: &MindmapPreparedArtifact,
    context: &MindmapSvgContext<'_>,
    diagram_title: Option<&str>,
    canvas: Option<Color>,
    trusted_theme_css: bool,
    visit: impl FnOnce(&PaintScene<'_>, SceneEdgeLayers<'_>, SvgId<'_>) -> Result<T>,
) -> Result<T> {
    let meter = context.work_meter;
    meter.checkpoint(OperationPhase::Emit)?;
    crate::require_rough_svg(
        "mindmap",
        merman_render_core::config::config_diagram_look(config).is_hand_drawn(),
    )?;
    if let Some(css) = config.get_str("themeCSS") {
        meter.charge_emit_work(css.len())?;
        if !matches!(css.trim(), "" | "{ /* ERROR: Unbalanced CSS */ }") {
            return Err(if trusted_theme_css {
                unsupported("mindmap-authored-css")
            } else {
                Error::UntrustedThemeCss
            });
        }
    }
    let routing_supported = match prepared.routing {
        MindmapEdgeRouting::TidyTree => true,
        #[cfg(feature = "layout-shoal")]
        MindmapEdgeRouting::Shoal { .. } => true,
        _ => false,
    };
    if !routing_supported {
        return Err(unsupported("mindmap-layout"));
    }
    let layout = &prepared.layout;
    let style = prepared.appearance.text_style();
    let (binding, native) = match &prepared.appearance {
        MindmapAppearance::Mermaid(binding) => (Some(binding.as_ref()), None),
        MindmapAppearance::Native(native) => (None, Some(native)),
    };
    let html = config::config_effective_html_labels(config);
    if binding.is_some_and(|b| {
        b.use_gradient || b.drop_shadow.trim() != "none" && b.look.as_ref() == "neo"
    }) {
        return Err(unsupported("mindmap-material"));
    }
    let mut rows = Vec::new();
    for node in &model.nodes {
        meter.charge_emit_work(1 + node.label.len() + node.css_classes.len())?;
        if node.icon.is_some() || !node.css_styles.is_empty() || node.is_group {
            return Err(unsupported("mindmap-node-decoration"));
        }
        admit_look(&node.look, config, binding)?;
        if node.label.contains(['<', '\0']) || math::contains_delimited_math(&node.label) {
            return Err(unsupported("mindmap-rich-label"));
        }
        let source = super::super::mindmap_svg_label_source(&node.label);
        let lines = mermaid_markdown_to_wrapped_word_lines(
            context.text_measurer,
            &source,
            style,
            Some(super::super::mindmap_label_wrapping_width_px(node, config)),
            if html {
                WrapMode::HtmlLike
            } else {
                WrapMode::SvgLike
            },
        );
        let mut plain = Vec::new();
        for line in lines {
            meter.charge_emit_work(1 + line.len())?;
            if line
                .iter()
                .any(|(_, kind)| *kind != MermaidMarkdownWordType::Normal)
            {
                return Err(unsupported("mindmap-rich-label"));
            }
            let text = line
                .into_iter()
                .map(|(word, _)| word)
                .collect::<Vec<_>>()
                .join(" ");
            plain.push(decode_svg_text_content_entities(&text).into_owned());
        }
        rows.push(plain);
    }
    meter.charge_emit_work(layout.nodes.len().saturating_add(layout.edges.len()))?;
    let nodes: FxHashMap<_, _> = layout
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect();
    let edges: FxHashMap<_, _> = layout
        .edges
        .iter()
        .map(|edge| (edge.id.as_str(), edge))
        .collect();
    let sections: FxHashMap<_, _> = model
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node.section))
        .collect();
    let mut groups = Vec::new();
    for edge in &model.edges {
        meter.charge_emit_work(1 + edge.id.len() + edge.classes.len())?;
        let neo = admit_look(&edge.look, config, binding)?;
        let geometry = edges
            .get(edge.id.as_str())
            .ok_or_else(|| unsupported("mindmap-edge-geometry"))?;
        meter.charge_emit_work(geometry.points.len())?;
        let section = edge
            .section
            .or_else(|| sections.get(edge.end.as_str()).copied().flatten());
        let (color, width) = if let Some(theme) = native {
            (
                ink(&theme
                    .branch_slot(section)
                    .map_or(theme.connector, |slot| theme.data.ink(slot))
                    .to_string())?,
                theme.connector_width,
            )
        } else if let Some(binding) = binding {
            let slot = section_slot(section, binding);
            let depth = edge.depth as f64;
            let color = if neo
                && (binding.theme.contains("redux") || binding.theme.as_ref() == "neo-dark")
            {
                &binding.node_border
            } else {
                &binding.sections[slot].fill
            };
            (
                ink(color)?,
                if neo {
                    (10.0 - 2.0 * depth).max(2.0)
                } else {
                    (14.0 - 3.0 * depth).max(2.0)
                },
            )
        } else {
            unreachable!()
        };
        let d = mindmap_edge_path_d(&prepared.routing, &edge.curve, &geometry.points);
        let mut group = PositionedGroup::new(edge.id.as_str(), SceneRole::Edge);
        let commands = commands(&d, [0.0; 2])?;
        if commands.len() >= 2 {
            group.path(
                commands,
                ScenePaint {
                    fill: None,
                    stroke: Some(SceneStroke::new(color, width)),
                },
            );
            groups.push(group);
        }
    }
    for (ordinal, (node, rows)) in model.nodes.iter().zip(&rows).enumerate() {
        meter.charge_emit_work(1)?;
        let geometry = nodes
            .get(node.id.as_str())
            .ok_or_else(|| unsupported("mindmap-node-geometry"))?;
        let root = super::super::mindmap_node_is_root(node);
        let neo = admit_look(&node.look, config, binding)?;
        let (fill, stroke, underline, text, width, radius) = if let Some(theme) = native {
            let slot = theme.node_slot(node.section, ordinal);
            let fill = if root {
                theme.emphasis
            } else {
                slot.map_or(theme.node, |slot| theme.data.fill(slot))
            };
            let border = slot
                .filter(|_| theme.node_ordinal_palette && !root)
                .map_or(theme.border, |slot| theme.data.ink(slot));
            (
                fill.to_string(),
                border.to_string(),
                border.to_string(),
                theme.node_ink(root, node.section, ordinal).to_string(),
                theme.stroke_width,
                theme.radius,
            )
        } else if let Some(binding) = binding {
            let slot = section_slot(node.section, binding);
            let theme = binding.theme.as_ref();
            let branch = &binding.sections[slot];
            let fill = if neo && (theme.contains("redux") || (!root && theme == "neutral")) {
                &binding.main_background
            } else if root {
                &binding.root_fill
            } else {
                &branch.fill
            };
            let border = if !neo {
                "none"
            } else if matches!(theme, "redux" | "redux-dark") {
                &binding.node_border
            } else {
                &branch.fill
            };
            let text = if root {
                if neo || html {
                    binding.root_html_label_ink(neo)
                } else {
                    &binding.root_label
                }
            } else {
                binding.branch_label_ink(slot, neo)
            };
            let width = if neo {
                parse_css_absolute_length_px(&binding.stroke_width)
                    .ok_or_else(|| unsupported("mindmap-stroke-width"))?
            } else {
                3.0
            };
            (
                fill.clone(),
                border.to_owned(),
                branch.inverse.clone(),
                text.to_owned(),
                width,
                5.0,
            )
        } else {
            unreachable!()
        };
        let mut group = PositionedGroup::new(node.id.as_str(), SceneRole::Node);
        let node_paint = paint(&fill, &stroke, width)?;
        let [x, y] = [geometry.x, geometry.y];
        let [w, h] = [geometry.width.max(1.0), geometry.height.max(1.0)];
        let [left, top, right, bottom] = [x - w / 2.0, y - h / 2.0, x + w / 2.0, y + h / 2.0];
        let radius = radius.min(w / 2.0).min(h / 2.0);
        let half_padding = node.padding.max(0.0) / 2.0;
        match node.shape.as_str() {
            "mindmapCircle" => group.push(SceneItem::Circle(SceneCircle {
                center: [x, y],
                radius: (w.max(h) / 2.0).max(1.0),
                paint: node_paint,
            })),
            "cloud" | "bang" => {
                let (shape_w, shape_h, d) = if node.shape == "cloud" {
                    let shape_w = geometry
                        .label_width
                        .map_or(w, |size| size + 2.0 * half_padding)
                        .max(1.0);
                    let shape_h = geometry
                        .label_height
                        .map_or(h, |size| size + 2.0 * half_padding)
                        .max(1.0);
                    (
                        shape_w,
                        shape_h,
                        mindmap_cloud_path_d(shape_w, shape_h, MindmapPathNumberFormat::D3Path),
                    )
                } else {
                    let base = geometry
                        .label_width
                        .map_or(w, |size| size + 10.0 * half_padding);
                    (
                        w,
                        h,
                        mindmap_bang_path_d(base, w, h, MindmapPathNumberFormat::D3Path),
                    )
                };
                group.path(
                    commands(&d, [x - shape_w / 2.0, y - shape_h / 2.0])?,
                    node_paint,
                );
            }
            "hexagon" => {
                let inset = h / 4.0;
                group.polygon(
                    vec![
                        [left + inset, bottom],
                        [right - inset, bottom],
                        [right, y],
                        [right - inset, top],
                        [left + inset, top],
                        [left, y],
                    ],
                    node_paint,
                );
            }
            "defaultMindmapNode" => {
                let mut path = vec![
                    ScenePathCommand::MoveTo([left, bottom - radius]),
                    ScenePathCommand::LineTo([left, top + radius]),
                    ScenePathCommand::QuadTo {
                        control: [left, top],
                        end: [left + radius, top],
                    },
                    ScenePathCommand::LineTo([right - radius, top]),
                    ScenePathCommand::QuadTo {
                        control: [right, top],
                        end: [right, top + radius],
                    },
                ];
                if neo {
                    path.extend([
                        ScenePathCommand::LineTo([right, bottom]),
                        ScenePathCommand::LineTo([left, bottom]),
                    ]);
                } else {
                    path.extend([
                        ScenePathCommand::LineTo([right, bottom - radius]),
                        ScenePathCommand::QuadTo {
                            control: [right, bottom],
                            end: [right - radius, bottom],
                        },
                        ScenePathCommand::LineTo([left + radius, bottom]),
                        ScenePathCommand::QuadTo {
                            control: [left, bottom],
                            end: [left, bottom - radius],
                        },
                    ]);
                }
                path.push(ScenePathCommand::Close);
                group.path(path, node_paint);
                group.line(
                    [left, bottom],
                    [right, bottom],
                    SceneStroke::new(
                        ink(&underline)?,
                        native.map_or(3.0, |theme| theme.stroke_width),
                    ),
                );
            }
            "rounded" | "rect" => group.push(SceneItem::Rect(SceneRect {
                bounds: scene_box(Rect::new(left, top, right, bottom)),
                radius: if node.shape == "rounded" { radius } else { 0.0 },
                paint: node_paint,
            })),
            _ => return Err(unsupported("mindmap-shape")),
        }
        let label_style = LabelStyle::from_text_style(style, ink(&text)?)?;
        let line_height = style.font_size * if html { 1.5 } else { 1.1 };
        for (row, text) in rows.iter().enumerate() {
            meter.charge_emit_work(1 + text.len())?;
            let position = Point::new(
                x,
                y + (row as f64 - rows.len().saturating_sub(1) as f64 / 2.0) * line_height,
            );
            if let Some(label) = label(
                text,
                position,
                SceneTextAnchor::Middle,
                LabelBaseline::Middle,
                label_style,
                context.text_measurer,
            )? {
                group.push_label(label);
            }
        }
        groups.push(group);
    }
    let mut bounds = mindmap_viewport_bounds_from_layout(layout, model)
        .or_else(|| layout.bounds.clone())
        .map_or(Rect::new(0.0, 0.0, 100.0, 100.0), |bounds| {
            Rect::new(bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y)
        });
    let padding = config::config_f64(config, &["mindmap", "padding"]).unwrap_or(10.0);
    let title = diagram_title.filter(|title| !title.trim().is_empty());
    let title_text = title.map(decode_svg_text_content_entities);
    if let Some(title) = title_text.as_deref() {
        meter.charge_emit_work(title.len())?;
        let color = native.map(|theme| theme.title.to_string());
        let title_style =
            LabelStyle::from_text_style(style, ink(color.as_deref().unwrap_or("black"))?)?;
        if let Some(label) = label(
            title,
            Point::new(bounds.center().x, bounds.y0 - padding.max(6.0)),
            SceneTextAnchor::Middle,
            LabelBaseline::Bottom,
            title_style,
            context.text_measurer,
        )? {
            bounds = bounds.union(label.bounds());
            let mut title = PositionedGroup::new("title", SceneRole::Annotation);
            title.push_label(label);
            groups.push(title);
        }
    }
    let canvas = canvas.map(|color| ink(&color.to_string())).transpose()?;
    with_scene(
        &groups,
        viewport(bounds.inflate(padding, padding), &context.viewport, canvas)?,
        SceneMetadata {
            title: title_text.as_deref(),
            description: None,
        },
        meter,
        |scene| visit(scene, SceneEdgeLayers::default(), context.diagram_id),
    )
}

fn admit_look(
    look: &str,
    config: &PresentationConfig,
    binding: Option<&MindmapCssBinding>,
) -> Result<bool> {
    let resolved = super::super::mindmap_node_look(look, config);
    let look = binding.map_or(resolved.as_str(), |binding| binding.model_look(look));
    match look {
        "classic" => Ok(false),
        "neo" if binding.is_none_or(|binding| binding.drop_shadow.trim() == "none") => Ok(true),
        _ => Err(unsupported("mindmap-look")),
    }
}

fn section_slot(section: Option<i32>, binding: &MindmapCssBinding) -> usize {
    usize::try_from(i64::from(section.unwrap_or(-1)) + 1).unwrap_or_default()
        % binding.sections.len()
}

fn commands(d: &str, offset: [f64; 2]) -> Result<Vec<ScenePathCommand>> {
    let path = kurbo::BezPath::from_svg(d).map_err(|_| unsupported("mindmap-path"))?;
    Ok(path_commands(&path, offset))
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
