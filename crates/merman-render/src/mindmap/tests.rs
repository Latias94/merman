fn independent_tidy_tree_presentation(
    edges: &[(usize, usize)],
) -> merman_model::presentation::PresentationDiagram {
    use merman_model::presentation::{
        AuthoredPresentationMetadata, PresentationContext, PresentationDiagram, RenderSemanticModel,
    };
    use merman_model::resources::InputResourcePolicy;
    use merman_model::{MermaidConfig, OperationControl};
    use serde_json::json;

    let nodes = [0, 1, 1, 2]
        .into_iter()
        .enumerate()
        .map(|(index, level)| {
            json!({
                "id": index.to_string(),
                "domId": format!("node_{index}"),
                "label": "Repeated",
                "shape": "rect",
                "cssClasses": if index == 0 {
                    "mindmap-node section-root section--1"
                } else {
                    "mindmap-node section-0"
                },
                "nodeId": "repeated-authored-name",
                "level": level
            })
        })
        .collect::<Vec<_>>();
    let edges = edges
        .iter()
        .enumerate()
        .map(|(index, (start, end))| {
            json!({
                "id": format!("edge_{index}"),
                "start": start.to_string(),
                "end": end.to_string()
            })
        })
        .collect::<Vec<_>>();
    let model = serde_json::from_value(json!({ "nodes": nodes, "edges": edges }))
        .expect("independent Mindmap full data");
    let config = MermaidConfig::from_value(json!({
        "layout": "tidy-tree",
        "htmlLabels": false
    }));
    PresentationDiagram::try_new(
        AuthoredPresentationMetadata {
            diagram_type: "mindmap".to_string(),
            config: config.clone(),
            effective_config: config,
            title: None,
        },
        RenderSemanticModel::Mindmap(model),
        PresentationContext::None,
        &InputResourcePolicy::default(),
        &OperationControl::new(),
    )
    .expect("presentation construction should not cancel")
    .expect("construction leaves layout-specific graph admission to the renderer")
}

#[test]
fn mindmap_model_admission_rejects_multiple_incoming_edges() {
    for (edges, target) in [
        ([(0, 1), (0, 2), (1, 3), (2, 3)].as_slice(), "3"),
        ([(0, 1), (0, 1)].as_slice(), "1"),
    ] {
        let parsed = independent_tidy_tree_presentation(edges);
        let session = crate::environment::RenderEnvironment::deterministic()
            .begin_session()
            .expect("begin independent render session");
        let result = crate::family::prepare(&parsed, &crate::LayoutOptions::default(), session);
        let Err(crate::Error::InvalidModel { message }) = result else {
            panic!("tidy-tree must reject multiple incoming edges before subtree expansion");
        };
        assert_eq!(
            message,
            format!("tidy-tree node {target} has more than one parent edge")
        );
    }
}

#[test]
#[cfg(feature = "parity-svg")]
fn mindmap_model_admission_accepts_tree_with_repeated_authored_names_and_labels() {
    let parsed = independent_tidy_tree_presentation(&[(0, 1), (0, 2), (1, 3)]);
    let session = crate::environment::RenderEnvironment::deterministic()
        .begin_session()
        .expect("begin independent render session");
    let artifact = crate::family::prepare(&parsed, &crate::LayoutOptions::default(), session)
        .expect("distinct internal IDs form a valid tree despite repeated authored data");
    let rendered = artifact
        .render_svg(
            &crate::svg::SvgRenderOptions {
                diagram_id: Some("independent-mindmap".to_string()),
                ..Default::default()
            },
            &crate::svg::SvgDebugOptions::default(),
        )
        .expect("render independent Mindmap without a compatibility JSON projection");
    let document = roxmltree::Document::parse(rendered.svg()).expect("valid Mindmap SVG");
    let labels = document
        .descendants()
        .filter(|node| node.is_text() && node.text() == Some("Repeated"))
        .count();
    assert_eq!(
        labels, 4,
        "every distinct node must retain its authored label"
    );
}

#[test]
fn mindmap_declined_math_measurement_keeps_markdown_fallback() {
    let parsed = merman_core::MermaidEngine::new().parse_diagram_for_render_model_sync(
        "---\nconfig:\n  layout: tidy-tree\n---\nmindmap\n  root[Root]\n    child[\"**Bold** $$x$$\"]",
        merman_core::ParseOptions::strict(),
    ).unwrap().unwrap().into_presentation();
    let merman_model::presentation::RenderSemanticModel::Mindmap(model) = parsed.model() else {
        panic!("Mindmap render model");
    };
    let padding = model.nodes[1].padding;
    let session = crate::environment::RenderEnvironment::deterministic()
        .with_math_renderer(std::sync::Arc::new(crate::math::NoopMathRenderer))
        .begin_session()
        .unwrap();
    let artifact =
        crate::family::prepare(&parsed, &crate::LayoutOptions::default(), session).unwrap();
    let layout = artifact.layout_json().unwrap();
    let nodes = layout["layout"]["MindmapDiagram"]["nodes"]
        .as_array()
        .unwrap();
    assert_eq!(nodes.len(), 2);
    let child = nodes
        .iter()
        .find(|node| node["id"] == "1")
        .expect("Markdown child node");
    let config = serde_json::json!({});
    let style = crate::text::TextStyle {
        font_family: Some(crate::config::config_font_family_css(&config)),
        font_size: crate::config::config_theme_font_size_css_or_root_number_px(&config, 16.0)
            .max(1.0),
        font_weight: None,
        font_style: None,
    };
    let measurer = crate::text::DeterministicTextMeasurer::default();
    let html = crate::text::mermaid_markdown_to_html_label_fragment("**Bold** $$x$$", true);
    let expected = crate::text::measure_html_with_inline_styles(
        &measurer,
        &html,
        &style,
        Some(120.0),
        crate::text::WrapMode::HtmlLike,
    );
    assert_eq!(
        child["width"].as_f64(),
        Some(expected.width + 2.0 * padding)
    );
    assert_eq!(child["height"].as_f64(), Some(expected.height + padding));
}

#[test]
#[cfg(feature = "parity-svg")]
fn mindmap_swimlane_keeps_its_routes_and_lane_without_an_optional_backend() {
    let parsed = merman_core::MermaidEngine::new()
        .parse_diagram_for_render_model_sync(
            "---\nconfig:\n  layout: swimlane\n  htmlLabels: false\n---\nmindmap\n  Root\n    Plan\n      Check\n    Ship\n",
            merman_core::ParseOptions::strict(),
        )
        .unwrap()
        .unwrap()
        .into_presentation();
    let session = crate::environment::RenderEnvironment::deterministic()
        .with_capability_policy(
            crate::RenderCapabilityPolicy::deny_all()
                .with_allowed(crate::RenderCapability::ParitySvg),
        )
        .begin_session()
        .unwrap();
    let plan = crate::family::plan_render(&parsed, &session).unwrap();
    assert!(plan.is_ready());
    assert!(plan.required_capabilities().is_empty());
    let artifact =
        crate::family::prepare(&parsed, &crate::LayoutOptions::default(), session).unwrap();
    let layout_json = artifact.layout_json().unwrap();
    let layout: crate::model::MindmapDiagramLayout =
        serde_json::from_value(layout_json["layout"]["MindmapDiagram"].clone()).unwrap();
    assert_eq!(layout.nodes.len(), 4);
    assert_eq!(layout.edges.len(), 3);
    for edge in &layout.edges {
        assert!(edge.points.len() >= 2);
        assert!(
            edge.points
                .iter()
                .all(|point| point.x.is_finite() && point.y.is_finite())
        );
    }

    let svg = artifact
        .render_svg(&Default::default(), &Default::default())
        .unwrap();
    let document = roxmltree::Document::parse(svg.svg()).unwrap();
    assert!(document.descendants().any(|node| {
        node.attribute("data-id") == Some("__swimlane_default__")
            && node.attribute("class") == Some("cluster swimlane")
    }));
    let shafts = document
        .descendants()
        .filter(|node| node.has_tag_name("path") && node.attribute("data-edge") == Some("true"))
        .collect::<Vec<_>>();
    assert_eq!(shafts.len(), 3);
    for (shaft, edge) in shafts.into_iter().zip(&layout.edges) {
        assert_eq!(shaft.attribute("data-id"), Some(edge.id.as_str()));
        assert!(shaft.attribute("marker-start").is_none());
        assert!(shaft.attribute("marker-end").is_none());
    }
}

#[test]
#[cfg(all(feature = "layout-shoal-flat", feature = "parity-svg"))]
fn mindmap_shoal_lays_out_balanced_bilateral_tree_and_fit_width_outline() {
    let source = "\
---
config:
  layout: shoal
  htmlLabels: false
---
mindmap
  root((Core))
    Alpha
      A1
      A2
    Beta
      B1
    Gamma
      G1
      G2
    Delta
      D1
";
    let parsed = merman_core::MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, merman_core::ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();

    // 1. Default (unauthored direction) -> balanced two-sided left/right tree.
    let session = crate::environment::RenderEnvironment::deterministic()
        .begin_session()
        .unwrap();
    let artifact =
        crate::family::prepare(&parsed, &crate::LayoutOptions::default(), session).unwrap();
    let layout: crate::model::MindmapDiagramLayout =
        serde_json::from_value(artifact.layout_json().unwrap()["layout"]["MindmapDiagram"].clone())
            .unwrap();
    let root = &layout.nodes[0];
    let left_count = layout.nodes[1..]
        .iter()
        .filter(|n| n.x < root.x - 1.0)
        .count();
    let right_count = layout.nodes[1..]
        .iter()
        .filter(|n| n.x > root.x + 1.0)
        .count();
    assert!(
        left_count >= 2 && right_count >= 2,
        "expected balanced bilateral split around root x={}, got left={left_count} right={right_count}",
        root.x
    );
    let svg = artifact
        .render_svg(&Default::default(), &Default::default())
        .unwrap();
    assert!(
        svg.svg().contains("C"),
        "bilateral mindmap should emit smooth cubic branch curves"
    );

    // 2. Narrow FitWidth -> indented vertical outline (monotonic y, root at top-left).
    let session_fit = crate::environment::RenderEnvironment::deterministic()
        .begin_session()
        .unwrap();
    let fit_opts = crate::LayoutOptions {
        adaptation: crate::LayoutAdaptation::FitWidth,
        container_width: 260.0,
        ..Default::default()
    };
    let fit_artifact = crate::family::prepare(&parsed, &fit_opts, session_fit).unwrap();
    let fit_layout: crate::model::MindmapDiagramLayout = serde_json::from_value(
        fit_artifact.layout_json().unwrap()["layout"]["MindmapDiagram"].clone(),
    )
    .unwrap();
    let fit_root = &fit_layout.nodes[0];
    assert!(
        fit_layout.nodes[1..].iter().all(|n| n.y > fit_root.y),
        "indented outline must place all descendants below root"
    );
    let natural_bounds = layout.bounds.as_ref().unwrap();
    let fit_bounds = fit_layout.bounds.as_ref().unwrap();
    let natural_w = natural_bounds.max_x - natural_bounds.min_x;
    let fit_w = fit_bounds.max_x - fit_bounds.min_x;
    assert!(
        fit_w < natural_w,
        "vertical outline width ({fit_w}) should be narrower than bilateral width ({natural_w})"
    );
}
