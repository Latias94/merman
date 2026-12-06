use std::cell::RefCell;

use merman_model::{
    MermaidConfig, OperationControl, families::tree_view::TreeViewNode, family::DiagramFamilyId,
    resources::InputResourcePolicy,
};
use merman_render_core::{
    Error,
    number_format::canonical_number,
    paint_scene::draw_list::{DRAW_LIST_SCHEMA_VERSION, DrawList},
    resources::{RenderResourcePolicy, ResourceLimitId},
    svg_css::SvgId,
    text::{DeterministicTextMeasurer, FontStyle, TextMetrics, TextStyle},
};
use merman_theme_contract::v2::{Appearance, BuiltinPreset, ThemeCompiler};
use roxmltree::Node;

use super::*;
use crate::tree_view::{
    TreeViewSvgContext, prepare_tree_view_diagram, render_tree_view_diagram_svg_model,
};

fn config(value: serde_json::Value) -> PresentationConfig {
    PresentationConfig::from_config_controlled(
        MermaidConfig::from_value(value),
        &InputResourcePolicy::default(),
        &OperationControl::new(),
    )
    .unwrap()
    .unwrap()
}

fn meter() -> OperationWorkMeter {
    OperationWorkMeter::new(RenderResourcePolicy::default())
}

fn file(id: i64, name: &str) -> TreeViewNode {
    TreeViewNode {
        id,
        name: name.into(),
        node_type: "file".into(),
        ..Default::default()
    }
}

fn model() -> TreeViewDiagramModel {
    TreeViewDiagramModel {
        acc_title: Some("Project & files".into()),
        acc_descr: Some("The < root > and its children".into()),
        root: TreeViewNode {
            children: vec![
                TreeViewNode {
                    id: 1,
                    name: "source dir".into(),
                    css_class: Some("important highlight".into()),
                    description: Some("Build input".into()),
                    children: vec![file(2, "main.rs")],
                    ..Default::default()
                },
                TreeViewNode {
                    css_class: Some("highlight".into()),
                    description: Some("Read me".into()),
                    ..file(3, "Read & write.md")
                },
            ],
            ..Default::default()
        },
        ..Default::default()
    }
}

#[derive(Default)]
struct RecordingMeasurer {
    styles: RefCell<Vec<(String, TextStyle)>>,
    delegate: DeterministicTextMeasurer,
}

impl TextMeasurer for RecordingMeasurer {
    fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
        self.styles
            .borrow_mut()
            .push((text.to_owned(), style.clone()));
        self.delegate.measure(text, style)
    }
}

fn number(node: Node<'_, '_>, attr: &str) -> f64 {
    node.attribute(attr).unwrap().parse().unwrap()
}

fn assert_painter_order(scene: &PaintScene<'_>, root: Node<'_, '_>) {
    let view_box = scene.viewport.view_box;
    let actual = [view_box.x, view_box.y, view_box.width, view_box.height]
        .map(|value| canonical_number(value).to_string())
        .join(" ");
    assert_eq!(Some(actual.as_str()), root.attribute("viewBox"));
    assert_eq!(
        scene.metadata.title,
        root.children()
            .find(|node| node.has_tag_name("title"))
            .and_then(|node| node.text())
    );
    assert_eq!(
        scene.metadata.description,
        root.children()
            .find(|node| node.has_tag_name("desc"))
            .and_then(|node| node.text())
    );

    let mut items = scene.groups.iter().flat_map(|group| group.items);
    for node in root.descendants().filter(|node| {
        node.is_element() && matches!(node.tag_name().name(), "text" | "line" | "rect")
    }) {
        let item = items
            .next()
            .expect("paint matching each visible SVG element");
        match (item, node.tag_name().name()) {
            (SceneItem::Text(text), "text") => {
                assert_eq!(Some(text.text), node.text());
                assert_eq!(text.position, [number(node, "x"), number(node, "y")]);
                assert_eq!(text.anchor, SceneTextAnchor::Start);
                assert!(matches!(text.baseline, SceneTextBaseline::Middle));
                let classes = node.attribute("class").unwrap();
                let expected_style = if classes == "treeView-node-description" {
                    FontStyle::Italic
                } else {
                    FontStyle::Normal
                };
                assert_eq!(text.style.style, expected_style);
            }
            (SceneItem::Path(path), "line") => {
                let [ScenePathCommand::MoveTo(from), ScenePathCommand::LineTo(to)] = path.commands
                else {
                    panic!("expected line geometry")
                };
                assert_eq!(*from, [number(node, "x1"), number(node, "y1")]);
                assert_eq!(*to, [number(node, "x2"), number(node, "y2")]);
                let stroke = path.paint.stroke.unwrap();
                assert_eq!(stroke.width, number(node, "stroke-width"));
                assert_eq!(stroke.line_cap, SceneLineCap::Butt);
            }
            (SceneItem::Rect(rect), "rect") => {
                assert_eq!(
                    rect.bounds,
                    SceneBox {
                        x: number(node, "x"),
                        y: number(node, "y"),
                        width: number(node, "width"),
                        height: number(node, "height")
                    }
                );
                assert_eq!(
                    rect.radius,
                    node.attribute("rx")
                        .map_or(0.0, |value| value.parse().unwrap())
                );
            }
            _ => panic!("paint order diverged at {node:?}: {item:?}"),
        }
    }
    assert!(items.next().is_none());
}

#[test]
fn iconless_tree_matches_svg_order_styles_and_viewport() {
    let config =
        config(serde_json::json!({ "treeView": { "showIcons": false, "lineThickness": 2.5 } }));
    let model = model();
    let measurer = RecordingMeasurer::default();
    let id = SvgId::new("tree-view-compact").unwrap();
    let viewport =
        RootViewportContext::new(DiagramFamilyId::TREE_VIEW, id).with_canvas_padding(3.0);
    let native = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Dark))
        .unwrap();
    for family in [None, Some(native.family("treeView"))] {
        let (layout, theme) =
            prepare_tree_view_diagram(&model, &config, family, &measurer).unwrap();
        let meter = meter();
        let svg = render_tree_view_diagram_svg_model(
            &layout,
            &model,
            &theme,
            &config,
            &TreeViewSvgContext {
                diagram_id: id,
                viewport: viewport.clone(),
                icon_registry: None,
                work_meter: &meter,
                require_portable: true,
            },
        )
        .unwrap();
        let document = roxmltree::Document::parse(svg.as_str()).unwrap();
        measurer.styles.borrow_mut().clear();
        with_tree_view_compact_scene(&layout, &model, &theme, &config, true, &measurer, &viewport, None, &meter, |scene| {
            assert_painter_order(scene, document.root_element());
            if let Some(family) = family {
                assert!(scene.viewport.view_box.width > layout.total_width + 6.0);
                assert!(matches!(scene.groups[0].items[0], SceneItem::Rect(rect) if rect.paint.fill == ink(&family.roles.surface_node.to_string()).ok()));
            } else {
                assert_eq!(scene.viewport.view_box.x, -layout.line_thickness / 2.0 - 3.0);
                assert_eq!(scene.viewport.view_box.width, layout.total_width + 6.0);
            }
            let [SceneItem::Rect(highlight), SceneItem::Text(directory), SceneItem::Text(description)] = scene.groups[2].items else { panic!("missing highlighted directory") };
            assert_eq!(highlight.paint.fill, ink(&theme.highlight_bg).ok());
            assert_eq!(highlight.paint.stroke.unwrap().color, ink(&theme.highlight_stroke)?);
            assert_eq!(highlight.paint.stroke.unwrap().width, 1.0);
            assert_eq!(directory.style.weight, Some(family.map_or(700, |family| family.typography.title_weight)));
            let expected_description_color = family.map_or_else(|| theme.description_color.clone(), |family| family.roles.text_on_emphasis.to_string());
            assert_eq!(description.style.fill, ink(&expected_description_color)?);

            let file = scene.groups[4].items.last().unwrap();
            assert!(matches!(file, SceneItem::Text(text) if text.text == "main.rs" && text.style.weight == family.map(|family| family.typography.label_weight)));
            let measured = measurer.styles.borrow();
            assert!(measured.iter().any(|(text, style)| text == "Build input" && style.font_style.as_deref() == Some("italic")));
            assert!(measured.iter().any(|(text, style)| text == "source dir" && style.font_weight == directory.style.weight.map(|weight| weight.to_string())));

            let draw = DrawList::from_paint_scene("treeView", scene, SceneEdgeLayers::default(), &meter)?;
            assert_eq!(draw.schema_version(), DRAW_LIST_SCHEMA_VERSION);
            let compact = write_svg(scene, id, &meter)?;
            assert!(compact.contains(r#"font-style="italic""#));
            Ok(())
        }).unwrap();
    }
}

fn compact_result(
    model: &TreeViewDiagramModel,
    config: &PresentationConfig,
    require_portable: bool,
) -> Result<usize> {
    let measurer = DeterministicTextMeasurer::default();
    let (layout, theme) = prepare_tree_view_diagram(model, config, None, &measurer).unwrap();
    let viewport = RootViewportContext::new(DiagramFamilyId::TREE_VIEW, "tree-view-gates");
    with_tree_view_compact_scene(
        &layout,
        model,
        &theme,
        config,
        require_portable,
        &measurer,
        &viewport,
        None,
        &meter(),
        |scene| Ok(scene.groups.len()),
    )
}

#[test]
fn explicit_icons_override_hidden_defaults() {
    let config = config(serde_json::json!({ "treeView": { "showIcons": false } }));
    for icon in [
        "file",
        "folder",
        "mermaid-treeview:open-folder",
        "logos:rust",
        "missing:unknown",
    ] {
        let mut model = model();
        model.root.children[1].icon = Some(icon.into());
        assert!(
            matches!(
                compact_result(&model, &config, true),
                Err(Error::UnsupportedSvgOutputProfile {
                    reason: "treeView node icons",
                    ..
                })
            ),
            "{icon}"
        );
    }
}

#[test]
fn default_icons_are_rejected_and_per_node_none_is_admitted() {
    let config = config(serde_json::json!({ "treeView": { "showIcons": true } }));
    assert!(matches!(
        compact_result(&model(), &config, true),
        Err(Error::UnsupportedSvgOutputProfile {
            reason: "treeView node icons",
            ..
        })
    ));
    let model = TreeViewDiagramModel {
        root: TreeViewNode {
            icon: Some("none".into()),
            children: vec![TreeViewNode {
                icon: Some("none".into()),
                ..file(1, "main.rs")
            }],
            ..Default::default()
        },
        ..Default::default()
    };
    assert_eq!(compact_result(&model, &config, true).unwrap(), 5);
}

#[test]
fn whitespace_preserved_by_parity_requires_fallback() {
    let config = config(serde_json::json!({ "treeView": { "showIcons": false } }));
    for name in [
        "a  b.txt",
        " leading.txt",
        "trailing.txt ",
        "a\tb.txt",
        "a\nb.txt",
    ] {
        let mut model = model();
        model.root.children[1].name = name.into();
        assert!(
            matches!(
                compact_result(&model, &config, true),
                Err(Error::UnsupportedSvgOutputProfile {
                    reason: "treeView preserved whitespace",
                    ..
                })
            ),
            "{name:?}"
        );
    }
    let mut model = model();
    model.root.children[1].description = Some("two  spaces".into());
    assert!(matches!(
        compact_result(&model, &config, true),
        Err(Error::UnsupportedSvgOutputProfile {
            reason: "treeView preserved whitespace",
            ..
        })
    ));
}

#[test]
fn portable_unverified_size_returns_the_same_error_as_svg() {
    let config = config(
        serde_json::json!({ "themeVariables": { "treeView": { "labelFontSize": "var(--tree-size)" } } }),
    );
    assert!(matches!(
        compact_result(&model(), &config, true),
        Err(Error::UnsupportedNativeThemeFeature {
            family_id: DiagramFamilyId::TREE_VIEW,
            message: "themeVariables.treeView.labelFontSize must resolve to a measurable size.",
        })
    ));
    assert!(matches!(
        compact_result(&model(), &config, false),
        Err(Error::UnsupportedSvgOutputProfile {
            reason: "treeView font size",
            ..
        })
    ));
}

#[test]
fn meter_interrupts_tree_emission_before_the_visitor() {
    let model = model();
    let config = PresentationConfig::empty_object();
    let measurer = DeterministicTextMeasurer::default();
    let (layout, theme) = prepare_tree_view_diagram(&model, &config, None, &measurer).unwrap();
    let viewport = RootViewportContext::new(DiagramFamilyId::TREE_VIEW, "tree-view-limit");
    let run = |measurer, meter| {
        with_tree_view_compact_scene::<()>(
            &layout,
            &model,
            &theme,
            &config,
            true,
            measurer,
            &viewport,
            None,
            meter,
            |_| panic!("partial scene"),
        )
    };
    let limited = OperationWorkMeter::new(
        RenderResourcePolicy::default()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 20)
            .unwrap(),
    );
    assert!(
        matches!(run(&measurer, &limited), Err(Error::ResourceLimitExceeded(error)) if error.limit == "max_layout_work_units")
    );
    assert!(limited.used() > layout.nodes.len());
    struct CancellingMeasurer<'a>(&'a OperationControl);

    impl TextMeasurer for CancellingMeasurer<'_> {
        fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
            assert_eq!(text, "/");
            self.0.cancel();
            DeterministicTextMeasurer::default().measure(text, style)
        }
    }

    let control = OperationControl::new();
    let cancelled =
        OperationWorkMeter::new_with_control(RenderResourcePolicy::default(), control.clone());
    assert!(
        matches!(run(&CancellingMeasurer(&control), &cancelled), Err(Error::Cancelled(error)) if error.phase == OperationPhase::Emit)
    );
    assert!(cancelled.used() > layout.nodes.len());
}

#[test]
fn explicit_builtin_tree_view_css_class_falls_back() {
    let config = config(serde_json::json!({ "treeView": { "showIcons": false } }));
    for class_name in [
        "treeView-node-description",
        "treeView-node-dir",
        "highlight treeView-node-description",
    ] {
        let mut model = model();
        model.root.children[0].children[0].css_class = Some(class_name.into());
        assert!(
            matches!(
                compact_result(&model, &config, true),
                Err(Error::UnsupportedSvgOutputProfile {
                    reason: "treeView built-in css class",
                    ..
                })
            ),
            "expected built-in class `{class_name}` to fall back"
        );
    }
}
