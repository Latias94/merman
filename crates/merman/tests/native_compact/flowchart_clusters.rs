#![cfg(feature = "parity-svg")]
use super::*;

fn translation(node: roxmltree::Node<'_, '_>) -> [f64; 2] {
    let mut translation = [0.0, 0.0];
    for transform in node
        .ancestors()
        .filter_map(|node| node.attribute("transform"))
    {
        let values = transform
            .strip_prefix("translate(")
            .and_then(|body| body.strip_suffix(')'))
            .unwrap_or_else(|| panic!("expected a translation, got {transform}"));
        for (sum, value) in translation
            .iter_mut()
            .zip(values.split([',', ' ']).filter(|value| !value.is_empty()))
        {
            *sum += value.parse::<f64>().unwrap();
        }
    }
    translation
}

fn position(node: roxmltree::Node<'_, '_>, attribute: &str) -> f64 {
    node.attribute(attribute).unwrap().parse().unwrap()
}

fn assert_axes(actual: &[f64], expected: &[f64]) {
    assert_eq!(actual.len(), expected.len());
    for (actual, expected) in actual.iter().zip(expected) {
        assert!(
            (actual - expected).abs() < 1e-6,
            "geometry differs: {actual} vs {expected}"
        );
    }
}

#[cfg(feature = "layout-dagre")]
fn world_shafts(root: roxmltree::Node<'_, '_>) -> Vec<Vec<f64>> {
    shaft_nodes(root)
        .zip(shafts(root))
        .map(|(node, mut points)| {
            let [left, top] = translation(node);
            for point in points.as_chunks_mut::<2>().0 {
                point[0] += left;
                point[1] += top;
            }
            points
        })
        .collect()
}

#[cfg(feature = "layout-dagre")]
fn assert_world_shafts(parity: roxmltree::Node<'_, '_>, compact: roxmltree::Node<'_, '_>) {
    let parity = world_shafts(parity);
    let compact = world_shafts(compact);
    assert_eq!(compact.len(), parity.len());
    for (actual, expected) in compact.iter().zip(&parity) {
        assert_axes(actual, expected);
    }
}

fn label_text(text: roxmltree::Node<'_, '_>) -> String {
    text.descendants()
        .filter(roxmltree::Node::is_text)
        .filter_map(|word| word.text())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn text_element<'a, 'input>(
    root: roxmltree::Node<'a, 'input>,
    label: &str,
) -> roxmltree::Node<'a, 'input> {
    root.descendants()
        .find(|node| node.has_tag_name("text") && label_text(*node) == label)
        .unwrap_or_else(|| panic!("missing text {label}"))
}

fn assert_text_position(
    parity: roxmltree::Node<'_, '_>,
    compact: roxmltree::Node<'_, '_>,
    label: &str,
) {
    let parity = text_element(parity, label);
    let compact = text_element(compact, label);
    let parity_row = parity.first_element_child().unwrap();
    let [left, top] = translation(parity_row);
    let compact_row = compact.first_element_child().unwrap_or(compact);
    let size: f64 = compact
        .attribute("font-size")
        .unwrap()
        .trim_end_matches("px")
        .parse()
        .unwrap();
    let em = |name| {
        parity_row
            .attribute(name)
            .unwrap()
            .trim_end_matches("em")
            .parse::<f64>()
            .unwrap()
    };
    assert_axes(
        &[
            position(compact_row, "x"),
            position(compact_row, "y") + position(compact_row, "dy"),
        ],
        &[left, top + (em("y") + em("dy")) * size],
    );
}

#[cfg(feature = "layout-dagre")]
#[test]
fn compact_flowchart_subgraphs_keep_nested_dagre_world_geometry_and_paint_order() {
    let config = FLOWCHART_CONFIG.replace(
        "    diagramPadding: 0",
        "    diagramPadding: 0\n    subGraphTitleMargin:\n      top: 12\n      bottom: 4",
    );
    let body = "\
flowchart LR
Outside[Origin] -->|Outside link| Destination[Finish]
subgraph Outer[Outer section]
  direction TB
  OuterStart[Setup] -->|Setup link| OuterEnd[Close]
  subgraph Inner[Inner section]
    direction LR
    InnerStart[Draft] -->|Inner link| InnerEnd[Ship]
  end
end";
    let parity = render_with_config(
        &config,
        body,
        SvgRequest::default().with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity),
    )
    .unwrap();
    let compact = render_with_config(&config, body, compact_request()).unwrap();
    let parity = roxmltree::Document::parse(&parity).unwrap();
    let compact = roxmltree::Document::parse(&compact).unwrap();
    let parity = parity.root_element();
    let compact = compact.root_element();
    assert_eq!(
        parity
            .descendants()
            .filter(|node| node.attribute("class") == Some("root"))
            .count(),
        3,
        "fixture must enter two extracted roots"
    );
    assert_world_shafts(parity, compact);
    for label in [
        "Outer section",
        "Inner section",
        "Outside link",
        "Setup link",
        "Inner link",
    ] {
        assert_text_position(parity, compact, label);
    }

    let order = |root| {
        let shafts: Vec<_> = shaft_nodes(root).collect();
        root.descendants()
            .filter_map(|node| {
                if shafts.contains(&node) {
                    Some("<shaft>".to_owned())
                } else if node.has_tag_name("text") {
                    Some(label_text(node))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(order(compact), order(parity));
}

#[cfg(feature = "layout-dagre")]
#[test]
fn compact_flowchart_subgraphs_keep_clipped_dagre_routes_and_captions() {
    let body = "\
flowchart LR
subgraph Outer
  direction TB
  subgraph Inner
    direction LR
    a --> b
  end
  b --> c
end
c -->|Parent| Outer";
    let parity = render(
        body,
        SvgRequest::default().with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity),
    )
    .unwrap();
    let compact = render(body, compact_request()).unwrap();
    let parity = roxmltree::Document::parse(&parity).unwrap();
    let compact = roxmltree::Document::parse(&compact).unwrap();
    assert_world_shafts(parity.root_element(), compact.root_element());
    assert_text_position(parity.root_element(), compact.root_element(), "Parent");
}

#[test]
fn compact_flowchart_subgraphs_reuse_frames_and_fit_exact_svg_limits() {
    let body = "\
flowchart LR
subgraph Group[Review section]
  A[Plan] -->|Review| B[Ship]
end";
    for (backend, config) in [
        #[cfg(feature = "layout-dagre")]
        ("Dagre", FLOWCHART_CONFIG),
        #[cfg(feature = "layout-elk")]
        ("ELK", ELK_CONFIG),
        #[cfg(feature = "layout-shoal")]
        ("Shoal", SHOAL_CONFIG),
    ] {
        let parity_svg = render_with_config(
            config,
            body,
            SvgRequest::default()
                .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity),
        )
        .unwrap();
        let compact_svg = render_with_config(config, body, compact_request())
            .unwrap_or_else(|error| panic!("{backend}: {error}"));
        let parity = roxmltree::Document::parse(&parity_svg).unwrap();
        let compact = roxmltree::Document::parse(&compact_svg).unwrap();
        let source_cluster = parity
            .descendants()
            .find(|node| node.attribute("data-et") == Some("cluster"))
            .unwrap();
        let frame = source_cluster
            .children()
            .find(|node| node.has_tag_name("rect"))
            .unwrap();
        let cluster_layer = compact
            .root_element()
            .children()
            .find(|node| node.attribute("data-scene-role") == Some("cluster"))
            .unwrap();
        let shell = cluster_layer.first_element_child().unwrap();
        assert!(shell.has_tag_name("rect"), "{backend}");
        let [left, top] = translation(frame);
        assert_axes(
            &[
                position(shell, "x"),
                position(shell, "y"),
                position(shell, "width"),
                position(shell, "height"),
            ],
            &[
                position(frame, "x") + left,
                position(frame, "y") + top,
                position(frame, "width"),
                position(frame, "height"),
            ],
        );
        let parity_title = text_element(parity.root_element(), "Review section");
        let compact_title = text_element(cluster_layer, "Review section");
        assert_eq!(
            parity_title.attribute("textLength"),
            compact_title.attribute("textLength")
        );
        assert_ne!(parity_title.attribute("text-anchor"), Some("middle"));
        assert_eq!(compact_title.attribute("text-anchor"), Some("start"));
        assert_text_position(parity.root_element(), cluster_layer, "Review section");
        assert!(
            !compact
                .descendants()
                .any(|node| node.has_tag_name("style") || node.has_tag_name("foreignObject")),
            "{backend}"
        );

        let elements = compact
            .descendants()
            .filter(roxmltree::Node::is_element)
            .count();
        for (limit, maximum, expected) in [
            (
                ResourceLimitId::MaxSvgElements,
                elements,
                "max_svg_elements",
            ),
            (
                ResourceLimitId::MaxSvgBytes,
                compact_svg.len(),
                "max_svg_bytes",
            ),
        ] {
            let capped = |maximum| {
                let mut request = compact_request();
                request.environment = request.environment.with_resource_policy(
                    RenderResourcePolicy::unbounded_for_trusted_input()
                        .with_limit(limit, maximum)
                        .unwrap(),
                );
                render_with_config(config, body, request)
            };
            assert_eq!(capped(maximum).unwrap(), compact_svg);
            assert!(matches!(
                capped(maximum - 1),
                Err(RenderError::ResourceLimitExceeded(limit)) if limit.id == expected
            ));
        }
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn compact_flowchart_subgraphs_keep_native_container_form_and_depth_order() {
    let theme = ThemeCompiler::new()
        .compile_json(
            br##"{
                "schema_version":2,"extends":"cyberpunk",
                "roles":{"surface.container":"#ABCDEF","stroke.border":"#765432"},
                "typography":{"label_weight":600},
                "form":{"stroke_width":2.5,"container_radius":9}
            }"##,
            None,
        )
        .unwrap();
    let body = "flowchart LR\nsubgraph Group[Delivery]\nA[Plan] --> B[Ship]\nend";
    let themed = SvgRequest::default()
        .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity)
        .with_native_theme(ThemeSelection::compiled(theme))
        .with_background(Color::TRANSPARENT);
    let parity_svg = render(body, themed.clone()).unwrap();
    let parity = roxmltree::Document::parse(&parity_svg).unwrap();
    let svg = render(
        body,
        themed.with_output_profile(SvgOutputProfile::NativeCompact),
    )
    .unwrap();
    let document = roxmltree::Document::parse(&svg).unwrap();
    let root = document.root_element();
    let roles: Vec<_> = root
        .children()
        .filter_map(|child| child.attribute("data-scene-role"))
        .collect();
    assert_eq!(roles, ["cluster", "depth", "annotation", "edge", "node"]);
    let shell = root
        .children()
        .find(|child| child.attribute("data-scene-role") == Some("cluster"))
        .unwrap()
        .first_element_child()
        .unwrap();
    assert_eq!(shell.attribute("rx"), Some("9"));
    assert_eq!(shell.attribute("stroke-width"), Some("2.5"));
    assert_eq!(shell.attribute("fill"), Some("#ABCDEF"));
    assert_eq!(shell.attribute("stroke"), Some("#765432"));
    let title = text_element(root, "Delivery");
    assert!(
        text_element(parity.root_element(), "Delivery")
            .descendants()
            .any(|word| word.attribute("font-weight") == Some("normal"))
    );
    assert_eq!(inherited_attr(title, "font-weight"), Some("400"));
    assert_eq!(
        inherited_attr(text_element(root, "Plan"), "font-weight"),
        Some("600")
    );
    assert_eq!(
        title.parent().unwrap().attribute("data-scene-role"),
        Some("annotation")
    );
}

#[cfg(feature = "layout-shoal")]
#[test]
fn compact_flowchart_subgraphs_keep_the_classic_shoal_inline_palette_fill() {
    let config = SHOAL_CONFIG.replace(
        "  flowchart:",
        "  theme: redux-color\n  themeVariables:\n    clusterBkg: '#123456'\n    bkgColorArray: ['#F0ABC0']\n    borderColorArray: ['#654321']\n  flowchart:",
    );
    let body = "flowchart LR\nsubgraph Group[Delivery]\nA[Plan] --- B[Ship]\nend";
    let parity = render_with_config(
        &config,
        body,
        SvgRequest::default().with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity),
    )
    .unwrap();
    let compact = render_with_config(&config, body, compact_request()).unwrap();
    let parity = roxmltree::Document::parse(&parity).unwrap();
    let compact = roxmltree::Document::parse(&compact).unwrap();
    let frame = parity
        .descendants()
        .find(|node| node.attribute("data-et") == Some("cluster"))
        .unwrap()
        .first_element_child()
        .unwrap();
    assert_eq!(frame.attribute("style"), Some("fill:#123456;"));
    let shell = compact
        .descendants()
        .find(|node| node.attribute("data-scene-role") == Some("cluster"))
        .unwrap()
        .first_element_child()
        .unwrap();
    assert_eq!(shell.attribute("fill"), Some("#123456"));
    assert_eq!(shell.attribute("stroke"), Some("#654321"));
}
