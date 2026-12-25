#![cfg(feature = "diagram-mindmap")]

use merman_core::{MermaidEngine, ParseOptions};
use merman_render::LayoutOptions;
use merman_render::environment::RenderEnvironment;
use merman_render::family;
use merman_render::model::MindmapDiagramLayout;
use merman_render::svg::{SvgDebugOptions, SvgRenderOptions};
use svgtypes::{PathParser, PathSegment};

fn render(source: &str, diagram_id: &str) -> (String, MindmapDiagramLayout) {
    render_with_environment(source, diagram_id, &RenderEnvironment::deterministic())
}

fn render_with_environment(
    source: &str,
    diagram_id: &str,
    environment: &RenderEnvironment,
) -> (String, MindmapDiagramLayout) {
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let session = environment.begin_session().unwrap();
    let artifact =
        family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session).unwrap();
    let projection = artifact.layout_json().unwrap();
    let layout = serde_json::from_value(projection["layout"]["MindmapDiagram"].clone()).unwrap();
    let svg = artifact
        .render_svg(
            &SvgRenderOptions {
                diagram_id: Some(diagram_id.to_string()),
                ..SvgRenderOptions::default()
            },
            &SvgDebugOptions::default(),
        )
        .unwrap()
        .svg()
        .to_owned();
    (svg, layout)
}

fn node<'a, 'input>(
    document: &'a roxmltree::Document<'input>,
    dom_id: &str,
) -> roxmltree::Node<'a, 'input> {
    document
        .descendants()
        .find(|element| element.has_tag_name("g") && element.attribute("id") == Some(dom_id))
        .unwrap()
}

#[test]
fn mindmap_tidy_tree_basis_never_turns_against_branch_direction() {
    let source = "---\nconfig:\n  layout: tidy-tree\n  look: classic\n---\nmindmap\n  Root\n    A\n      B\n        C\n          D\n            E\n              F\n    G\n      H\n      I\n";
    let (svg, layout) = render(source, "mindmap-monotonic");
    let doc = roxmltree::Document::parse(&svg).unwrap();
    let paths: Vec<_> = doc
        .descendants()
        .filter(|n| n.has_tag_name("path") && n.attribute("data-et") == Some("edge"))
        .collect();
    assert_eq!(paths.len(), layout.edges.len());
    for (path, edge) in paths.iter().zip(&layout.edges) {
        let direction = (edge.points.last().unwrap().x - edge.points[0].x).signum();
        assert!(
            edge.points
                .windows(2)
                .all(|p| direction * (p[1].x - p[0].x) >= 0.0)
        );
        let mut points = Vec::new();
        for segment in PathParser::from(path.attribute("d").unwrap()) {
            match segment.unwrap() {
                PathSegment::MoveTo { abs: true, x, .. }
                | PathSegment::LineTo { abs: true, x, .. } => points.push(x),
                PathSegment::CurveTo {
                    abs: true,
                    x1,
                    x2,
                    x,
                    ..
                } => points.extend([x1, x2, x]),
                segment => panic!("unexpected tidy tree segment {segment:?}"),
            }
        }
        assert!(
            points
                .windows(2)
                .all(|p| direction * (p[1] - p[0]) >= -0.000_01)
        );
    }
    let css = doc
        .descendants()
        .find(|n| n.has_tag_name("style"))
        .unwrap()
        .text()
        .unwrap();
    assert!(css.contains(".edge-depth-6{stroke-width:2;}"));
    assert!(!css.contains("stroke-width:-"));
}

#[test]
fn mindmap_frontmatter_title_reserves_viewport_and_names_the_svg() {
    let title = "A deliberately wide Mindmap title with examples & details";
    let source =
        "---\nconfig:\n  layout: tidy-tree\n  htmlLabels: false\n---\nmindmap\n  root[R]\n";
    let (untitled, _) = render(source, "mindmap-title-tested");
    let (titled, layout) = render(
        &source.replacen("---\n", &format!("---\ntitle: '{title}'\n"), 1),
        "mindmap-title-tested",
    );
    let untitled = roxmltree::Document::parse(&untitled).unwrap();
    let titled = roxmltree::Document::parse(&titled).unwrap();
    let root = titled.root_element();
    let viewport = |root: roxmltree::Node<'_, '_>| {
        root.attribute("viewBox")
            .unwrap()
            .split_ascii_whitespace()
            .map(|component| component.parse::<f64>().unwrap())
            .collect::<Vec<_>>()
    };
    let a11y = root.attribute("aria-labelledby").unwrap();
    assert!(root.children().any(|element| element.has_tag_name("title")
        && element.attribute("id") == Some(a11y)
        && element.text() == Some(title)));
    let visible = root
        .children()
        .find(|element| element.attribute("class") == Some("mindmap-title"))
        .unwrap();
    assert_eq!(visible.text(), Some(title));
    let viewport_titled = viewport(root);
    assert!(viewport_titled[2] > viewport(untitled.root_element())[2]);
    let baseline = visible.attribute("y").unwrap().parse::<f64>().unwrap();
    assert!(viewport_titled[1] < baseline && baseline < layout.bounds.unwrap().min_y);
}

#[test]
fn mindmap_registered_icons_reserve_room_and_scope_internal_ids() {
    use merman_render::svg::{IconPack, IconRegistry};

    let pack = br##"{
        "prefix":"audit",
        "icons":{"star":{"body":"<defs><clipPath id=\"clip\"><rect width=\"16\" height=\"16\"/></clipPath></defs><path fill=\"#a13272\" clip-path=\"url(#clip)\" d=\"M0 0H16V16H0Z\"/>"}}
    }"##;
    let registry = IconRegistry::from_packs([IconPack::new(pack)]).unwrap();
    let environment = RenderEnvironment::deterministic().with_icon_registry(registry);
    for html_labels in [false, true] {
        let source = format!(
            "---\nconfig:\n  layout: tidy-tree\n  htmlLabels: {html_labels}\n---\nmindmap\n  root[R]\n    a[First]\n    ::icon(audit:star)\n    b[Second]\n    ::icon(audit:star)\n"
        );
        let (_, baseline) = render(&source, "mindmap-icons");
        let (svg, with_icons) = render_with_environment(&source, "mindmap-icons", &environment);
        let document = roxmltree::Document::parse(&svg).unwrap();
        let icons: Vec<_> = document
            .descendants()
            .filter(|node| {
                node.attribute("class")
                    .is_some_and(|class| class.starts_with("mindmap-icon "))
            })
            .collect();
        assert_eq!(icons.len(), 2);
        assert_eq!(baseline.nodes[0].width, with_icons.nodes[0].width);
        let mut clip_ids = std::collections::BTreeSet::new();
        for ((icon, before), after) in icons
            .iter()
            .zip(&baseline.nodes[1..])
            .zip(&with_icons.nodes[1..])
        {
            assert_eq!(after.width - before.width, 48.0);
            assert!(after.height >= 40.0);
            assert_eq!(icon.attribute("aria-hidden"), Some("true"));
            let clip = icon
                .descendants()
                .find(|node| node.has_tag_name("clipPath"))
                .unwrap();
            let id = clip.attribute("id").unwrap();
            assert!(clip_ids.insert(id));
            let reference = format!("url(#{id})");
            assert!(icon.descendants().any(|node| {
                node.has_tag_name("path")
                    && node.attribute("fill") == Some("#a13272")
                    && node.attribute("clip-path") == Some(reference.as_str())
            }));
        }
    }
}

#[test]
fn mindmap_only_paints_unregistered_icon_backings_in_mermaid_parity() {
    use merman_render::svg::{SvgGeneration, SvgOutputProfile};
    use merman_render::theme::NativeTheme;
    use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};

    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, None)
        .unwrap();
    for html_labels in [false, true] {
        let source = format!(
            "---\nconfig:\n  layout: tidy-tree\n  htmlLabels: {html_labels}\n---\nmindmap\n  root((Merman Core))\n    ::icon(fa fa-cubes)\n    Layout\n"
        );
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
            .unwrap()
            .unwrap();
        for (generation, native, retain_backing) in [
            (SvgGeneration::Full, true, false),
            (SvgGeneration::Static, false, false),
            (SvgGeneration::Full, false, true),
        ] {
            let env = RenderEnvironment::deterministic();
            let session = if native {
                env.begin_session_with_native_theme(NativeTheme::new(theme.clone()))
            } else {
                env.begin_session()
            }
            .unwrap();
            let rendered =
                family::prepare(parsed.presentation(), &LayoutOptions::default(), session)
                    .unwrap()
                    .render_svg_for_target(
                        &SvgRenderOptions::default(),
                        &SvgDebugOptions::default(),
                        None,
                        generation,
                        SvgOutputProfile::MermaidV12Parity,
                    )
                    .unwrap();
            let document = roxmltree::Document::parse(rendered.svg()).unwrap();
            if !retain_backing {
                let mut ids = std::collections::HashSet::new();
                assert!(
                    document
                        .descendants()
                        .filter_map(|element| element.attribute("id"))
                        .all(|id| ids.insert(id))
                );
            }
            let root = node(&document, "mindmap-node_0");
            assert_eq!(
                root.descendants()
                    .filter(roxmltree::Node::is_text)
                    .filter_map(|element| element.text())
                    .collect::<String>(),
                "Merman Core"
            );
            assert_eq!(
                root.descendants()
                    .any(|element| match element.attribute("class") {
                        Some("labelBkg") => true,
                        Some("background") if element.has_tag_name("rect") =>
                            element.attribute("width").is_some(),
                        _ => false,
                    }),
                retain_backing
            );
        }
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn mindmap_mermaid_12_3_neo_default_has_a_square_bottom() {
    // MM-001: defaultMindmapNode.ts selects this topology before browser measurement.
    for (look, quadratic_count) in [("neo", 2), ("classic", 4)] {
        let source = format!(
            "---\nconfig:\n  theme: default\n  look: {look}\n  layout: dagre\n  htmlLabels: false\n---\nmindmap\n  Root\n"
        );
        let (svg, layout) = render(&source, "mindmap-12-3-bottom");
        let document = roxmltree::Document::parse(&svg).unwrap();
        let root = node(&document, "mindmap-12-3-bottom-node_0");
        let path = root
            .children()
            .find(|element| element.attribute("class") == Some("node-bkg node-0"))
            .unwrap();
        let segments = PathParser::from(path.attribute("d").unwrap())
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            segments
                .iter()
                .filter(|segment| matches!(segment, PathSegment::Quadratic { .. }))
                .count(),
            quadratic_count
        );
        if look == "neo" {
            assert_eq!(root.attribute("data-look"), Some("neo"));
            let tail = &segments[segments.len() - 3..];
            let [
                PathSegment::VerticalLineTo { abs: false, y },
                PathSegment::HorizontalLineTo { abs: true, x },
                PathSegment::ClosePath { .. },
            ] = tail
            else {
                panic!("Neo must end with a straight vertical, absolute H and Z: {tail:?}");
            };
            assert!((*y - (layout.nodes[0].height - 5.0)).abs() < 0.001);
            assert!((*x + layout.nodes[0].width / 2.0).abs() < 0.001);
        }
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn mindmap_mermaid_12_3_fractional_padding_reaches_circle_geometry() {
    // MM-002: compare each render with its own label diagonal, independent of font metrics.
    for html_labels in [false, true] {
        let mut integer_label = None;
        let mut integer_radius = None;
        for padding in [10.0, 10.5] {
            let source = format!(
                "---\nconfig:\n  layout: dagre\n  look: classic\n  htmlLabels: {html_labels}\n  mindmap:\n    padding: {padding}\n---\nmindmap\n  root((R))\n"
            );
            let (svg, layout) = render(&source, "mindmap-12-3-padding");
            let document = roxmltree::Document::parse(&svg).unwrap();
            let root = node(&document, "mindmap-12-3-padding-node_0");
            let circle = root
                .children()
                .find(|element| element.has_tag_name("circle"))
                .unwrap();
            let radius: f64 = circle.attribute("r").unwrap().parse().unwrap();
            let label = root
                .children()
                .find(|element| element.attribute("class") == Some("label"))
                .unwrap();
            let (x, y) = label
                .attribute("transform")
                .unwrap()
                .strip_prefix("translate(")
                .unwrap()
                .strip_suffix(')')
                .unwrap()
                .split_once(',')
                .unwrap();
            let label_center = (
                x.trim().parse::<f64>().unwrap(),
                y.trim().parse::<f64>().unwrap(),
            );
            // Radius and both translations are independently serialized to subpixel precision.
            assert!((radius - label_center.0.hypot(label_center.1) - padding).abs() < 0.002);
            let dimensions = &layout.nodes[0];
            assert!((dimensions.width - 2.0 * radius).abs() < 0.002);
            assert!((dimensions.height - 2.0 * radius).abs() < 0.002);
            if padding == 10.0 {
                integer_label = Some(label_center);
                integer_radius = Some(radius);
            } else {
                assert_eq!(Some(label_center), integer_label);
                assert!((radius - integer_radius.unwrap() - 0.5).abs() < 0.001);
            }
        }
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn mindmap_mermaid_12_3_bare_percent_text_survives_both_label_modes() {
    // MM-003: NODE_ID consumes the complete bare line, including its internal percent pair.
    for html_labels in [false, true] {
        let source = format!(
            "---\nconfig:\n  layout: dagre\n  htmlLabels: {html_labels}\n---\nmindmap\n  Root %% literal\n"
        );
        let (svg, _) = render(&source, "mindmap-12-3-percent");
        let document = roxmltree::Document::parse(&svg).unwrap();
        let root = node(&document, "mindmap-12-3-percent-node_0");
        let label = root
            .children()
            .find(|element| element.attribute("class") == Some("label"))
            .unwrap();
        let text: String = label
            .descendants()
            .filter(roxmltree::Node::is_text)
            .filter_map(|element| element.text())
            .collect();
        assert_eq!(text, "Root %% literal");
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn mindmap_mermaid_12_3_mixed_closer_renders_a_cloud_with_safe_label_content() {
    // MM-004: the generic closing token selects CLOUD for an opening '(' and ending ']'.
    for html_labels in [false, true] {
        let source = format!(
            "---\nconfig:\n  layout: dagre\n  htmlLabels: {html_labels}\n  securityLevel: strict\n---\nmindmap\n  root(Label]\n    child(\"Text %% &lt;unsafe&gt; &amp; value<script>bad</script>\"]\n"
        );
        let (svg, _) = render(&source, "mindmap-12-3-cloud");
        let document = roxmltree::Document::parse(&svg).unwrap();
        let root = node(&document, "mindmap-12-3-cloud-node_0");
        let path = root
            .descendants()
            .find(|element| element.has_tag_name("path"))
            .unwrap();
        assert!(
            PathParser::from(path.attribute("d").unwrap())
                .map(Result::unwrap)
                .any(|segment| matches!(segment, PathSegment::EllipticalArc { .. }))
        );
        let child = node(&document, "mindmap-12-3-cloud-node_1");
        let text: String = child
            .descendants()
            .filter(roxmltree::Node::is_text)
            .filter_map(|element| element.text())
            .collect();
        assert!(text.contains("Text %% "));
        assert!(text.contains("unsafe"));
        assert!(text.contains("value"));
        assert!(
            !document.descendants().any(|element| {
                element.has_tag_name("script") || element.has_tag_name("unsafe")
            })
        );
        assert!(!text.contains("bad"));
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn mindmap_mermaid_12_3_shape_resets_share_flowchart_wrapping_in_layout_and_svg() {
    // MM-006: mindmapRenderer.ts clears rect/rounded/hexagon widths, so labelHelper uses
    // flowchart.wrappingWidth (120px by default). Saved upstream controls confirm 160px.
    let text = "This long label needs several wrapped lines with words";
    for html_labels in [false, true] {
        for flowchart_width in [None, Some(160)] {
            let mut config = serde_json::json!({
                "layout": "dagre", "look": "classic", "htmlLabels": html_labels,
                "mindmap": {"maxNodeWidth": 80.5}
            });
            if let Some(width) = flowchart_width {
                config["flowchart"] = serde_json::json!({"wrappingWidth": width});
            }
            let source = format!(
                "---\nconfig: {config}\n---\nmindmap\n  {text}\n    rect[{text}]\n    rounded({text})\n    hexagon{{{{{text}}}}}\n"
            );
            let (svg, layout) = render(&source, "mindmap-12-3-wrapping");
            let expected_width = flowchart_width.unwrap_or(120) as f64;
            config["mindmap"]["maxNodeWidth"] = serde_json::json!(expected_width);
            let control = format!("---\nconfig: {config}\n---\nmindmap\n  {text}\n");
            let (control_svg, _) = render(&control, "mindmap-12-3-control");
            let document = roxmltree::Document::parse(&svg).unwrap();
            let control_document = roxmltree::Document::parse(&control_svg).unwrap();
            let control_node = node(&control_document, "mindmap-12-3-control-node_0");
            let control_label = control_node
                .children()
                .find(|element| element.attribute("class") == Some("label"))
                .unwrap();
            assert_eq!(layout.nodes.len(), 4);
            for index in 1..layout.nodes.len() {
                let group = node(&document, &format!("mindmap-12-3-wrapping-node_{index}"));
                let label = group
                    .children()
                    .find(|element| element.attribute("class") == Some("label"))
                    .unwrap();
                // Compare emitted bounds and label content in both HTML and SVG modes.
                assert_eq!(&svg[label.range()], &control_svg[control_label.range()]);
                if html_labels {
                    let foreign_object = group
                        .descendants()
                        .find(|element| element.has_tag_name("foreignObject"))
                        .unwrap();
                    assert_eq!(
                        foreign_object
                            .attribute("width")
                            .unwrap()
                            .parse::<f64>()
                            .unwrap(),
                        expected_width
                    );
                    let style = foreign_object
                        .children()
                        .find(roxmltree::Node::is_element)
                        .unwrap()
                        .attribute("style")
                        .unwrap();
                    assert!(style.contains(&format!("max-width: {expected_width}px;")));
                    assert!(style.contains(&format!("width: {expected_width}px;")));
                }
            }
            if html_labels {
                let root = node(&document, "mindmap-12-3-wrapping-node_0");
                let foreign_object = root
                    .descendants()
                    .find(|element| element.has_tag_name("foreignObject"))
                    .unwrap();
                assert_eq!(foreign_object.attribute("width"), Some("80.5"));
            }
        }
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn mindmap_mermaid_12_3_default_node_retains_fractional_wrapping_width() {
    // The saved controls retain fractional visible width in both runtimes; MM-006 must
    // not turn the earlier projection defect into a universal visible-width claim.
    let text = "This long label needs several wrapped lines with words";
    for html_labels in [false, true] {
        for width in [80.0, 80.5] {
            let source = format!(
                "---\nconfig:\n  layout: dagre\n  look: classic\n  htmlLabels: {html_labels}\n  mindmap:\n    maxNodeWidth: {width}\n---\nmindmap\n  {text}\n"
            );
            let (svg, layout) = render(&source, "mindmap-12-3-default-width");
            // Rectangles reset the node width and obtain the same wrap limit from Flowchart.
            let control = format!(
                "---\nconfig:\n  layout: dagre\n  look: classic\n  htmlLabels: {html_labels}\n  flowchart:\n    wrappingWidth: {width}\n---\nmindmap\n  root[{text}]\n"
            );
            let (control_svg, control_layout) = render(&control, "mindmap-12-3-width-control");
            let document = roxmltree::Document::parse(&svg).unwrap();
            let control_document = roxmltree::Document::parse(&control_svg).unwrap();
            let root = node(&document, "mindmap-12-3-default-width-node_0");
            let label = root
                .children()
                .find(|element| element.attribute("class") == Some("label"))
                .unwrap();
            let control_node = node(&control_document, "mindmap-12-3-width-control-node_0");
            let control_label = control_node
                .children()
                .find(|element| element.attribute("class") == Some("label"))
                .unwrap();
            assert_eq!(&svg[label.range()], &control_svg[control_label.range()]);
            // Classic default and rect nodes have 40px horizontal padding, but 10/20px vertical.
            assert!((layout.nodes[0].width - control_layout.nodes[0].width).abs() < 1e-10);
            assert!((layout.nodes[0].height + 10.0 - control_layout.nodes[0].height).abs() < 1e-10);
            if html_labels {
                let foreign_object = label
                    .descendants()
                    .find(|element| element.has_tag_name("foreignObject"))
                    .unwrap();
                assert_eq!(
                    foreign_object
                        .attribute("width")
                        .unwrap()
                        .parse::<f64>()
                        .unwrap(),
                    width
                );
            }
        }
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn mindmap_mermaid_12_3_authored_section_classes_keep_literal_dom_and_source_paint() {
    // mindmapDb.ts appends authored classes verbatim; styles.ts emits only sections -1..10.
    for html_labels in [false, true] {
        let mut control_css: Option<String> = None;
        for classes in ["", "section-12 section-edge-12"] {
            let decoration = if classes.is_empty() {
                String::new()
            } else {
                format!("    :::{classes}\n")
            };
            let source = format!(
                "---\nconfig:\n  theme: default\n  look: classic\n  layout: dagre\n  htmlLabels: {html_labels}\n  themeVariables:\n    cScale1: '#cc0000'\n    cScale2: '#0000cc'\n---\nmindmap\n  R\n    A[A]\n{decoration}"
            );
            let (svg, _) = render(&source, "mindmap-12-3-authored");
            let document = roxmltree::Document::parse(&svg).unwrap();
            let child = node(&document, "mindmap-12-3-authored-node_1");
            let mut expected = vec!["node", "mindmap-node", "section-0"];
            expected.extend(classes.split_whitespace());
            assert_eq!(
                child
                    .attribute("class")
                    .unwrap()
                    .split_whitespace()
                    .collect::<Vec<_>>(),
                expected
            );
            assert!(child.children().any(|element| {
                element.has_tag_name("rect")
                    && element.attribute("class") == Some("basic label-container")
            }));
            let css = document
                .descendants()
                .find(|element| element.has_tag_name("style"))
                .unwrap()
                .text()
                .unwrap();
            assert!(css.contains(".section-0 path{fill:#cc0000;}"));
            assert!(css.contains(".section-1 path{fill:#0000cc;}"));
            assert!(!css.contains(".section-12 "));
            assert!(!css.contains(".section-edge-12{"));
            // Matching classes and unchanged generated rules keep the probe's fill red.
            if let Some(control) = &control_css {
                assert_eq!(css, control.as_str());
            } else {
                control_css = Some(css.to_string());
            }
        }
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn mindmap_mermaid_12_3_generated_branch_and_depth_sections_still_cycle() {
    for color_by in ["branch", "depth"] {
        let mut source = format!(
            "---\nconfig:\n  look: classic\n  layout: dagre\n  mindmap:\n    colorBy: {color_by}\n---\nmindmap\n  root[Root]\n"
        );
        for index in 0..12 {
            let indent = if color_by == "depth" {
                4 + index * 2
            } else {
                4
            };
            source.push_str(&format!("{}n{index}[N{index}]\n", " ".repeat(indent)));
        }
        let (svg, _) = render(&source, "mindmap-12-3-cycle");
        let document = roxmltree::Document::parse(&svg).unwrap();
        for index in 0..12 {
            let section = index % 11;
            let dom_id = format!("mindmap-12-3-cycle-node_{}", index + 1);
            assert_eq!(
                node(&document, &dom_id).attribute("class"),
                Some(format!("node mindmap-node section-{section}").as_str())
            );
            let parent = if color_by == "depth" { index } else { 0 };
            let edge_id = format!("mindmap-12-3-cycle-edge_{parent}_{}", index + 1);
            let edge = document
                .descendants()
                .find(|element| {
                    element.has_tag_name("path")
                        && element.attribute("id") == Some(edge_id.as_str())
                })
                .unwrap();
            let edge_class = format!("section-edge-{section}");
            assert!(
                edge.attribute("class")
                    .unwrap()
                    .split_whitespace()
                    .any(|class| class == edge_class)
            );
        }
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn mindmap_mermaid_12_3_icon_state_controls_real_label_backgrounds() {
    for html_labels in [false, true] {
        for (decoration, has_icon) in [
            ("  ::icon(fa\n  fa-star)\n", true),
            ("  ::icon(fa\n  %% removed comment\n  fa-star)\n", true),
            ("  ::icon(\n )\n", true),
            ("  ::icon()\n", false),
            ("  ::icon(star)\n  ::icon()\n", true),
        ] {
            let source = format!(
                "---\nconfig:\n  look: classic\n  layout: dagre\n  htmlLabels: {html_labels}\n---\nmindmap\n  root[R]\n{decoration}    child[C]\n"
            );
            let (svg, layout) = render(&source, "mindmap-12-3-icon");
            assert_eq!(layout.nodes.len(), 2);
            let document = roxmltree::Document::parse(&svg).unwrap();
            let root = node(&document, "mindmap-12-3-icon-node_0");
            let background_present = if html_labels {
                root.descendants()
                    .any(|element| element.attribute("class") == Some("labelBkg"))
            } else {
                let background = root
                    .descendants()
                    .find(|element| {
                        element.has_tag_name("rect")
                            && element.attribute("class") == Some("background")
                    })
                    .unwrap();
                background.attribute("width").is_some() && background.attribute("height").is_some()
            };
            assert_eq!(
                background_present, has_icon,
                "{decoration:?} html={html_labels}"
            );
        }
    }
}

#[test]
fn mindmap_svg_icon_background_uses_the_host_bbox_and_inherited_font() {
    use merman_render::environment::{
        HostMeasurementResult, HostTextMeasurement, HostTextMeasurementRequest, HostTextMeasurer,
        MeasurementProfileId, TextMeasurementOperation, TextMeasurementPhase,
        TextMeasurementPolicy, TextMeasurementProfileIdentity,
    };

    struct IconBBox;
    impl HostTextMeasurer for IconBBox {
        fn measure(&self, request: HostTextMeasurementRequest<'_>) -> HostMeasurementResult {
            Ok(
                (request.operation == TextMeasurementOperation::CreateTextBBoxYOffset
                    && request.text == "Host label"
                    && request.style.font_size == 27.0
                    && request.style.font_family.as_deref() == Some("Probe Sans,monospace"))
                .then_some(HostTextMeasurement::Length(-37.25)),
            )
        }
    }

    let identity = TextMeasurementProfileIdentity::new(
        MeasurementProfileId::new("test.mindmap-icon-bbox").unwrap(),
        "1",
    )
    .unwrap();
    let environment = RenderEnvironment::deterministic().with_text_measurement_policy(
        TextMeasurementPolicy::host_display(
            identity,
            std::sync::Arc::new(IconBBox),
            [TextMeasurementPhase::SvgBBox],
        ),
    );
    let source = concat!(
        "---\nconfig:\n  layout: tidy-tree\n  look: classic\n  htmlLabels: false\n",
        "  themeVariables:\n    fontFamily: 'Probe Sans, monospace'\n    fontSize: 27px\n---\n",
        "mindmap\n  root[Host label]\n  ::icon(star)\n",
    );
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let artifact = family::prepare(
        &parsed,
        &LayoutOptions::headless_svg_defaults(),
        environment.begin_session().unwrap(),
    )
    .unwrap();
    let rendered = artifact
        .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
        .unwrap();
    let document = roxmltree::Document::parse(rendered.svg()).unwrap();
    let background = document
        .descendants()
        .find(|element| {
            element.has_tag_name("rect") && element.attribute("class") == Some("background")
        })
        .unwrap();
    assert_eq!(background.attribute("y"), Some("-39.25"));
}
