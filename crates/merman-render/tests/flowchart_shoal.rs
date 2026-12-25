#![cfg(any(feature = "diagram-flowchart", feature = "diagram-agentflow"))]

use merman_core::{MermaidEngine, ParseOptions};
use merman_model::presentation::PresentationDiagram;
use merman_render::environment::RenderEnvironment;
use merman_render::{Error, LayoutOptions, RenderCapability, RenderCapabilityPolicy, family};

fn parse(source: &str) -> PresentationDiagram {
    MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation()
}

fn assert_shoal_capability(source: &str) {
    let parsed = parse(source);
    for (policy, available) in [
        (
            RenderCapabilityPolicy::unrestricted(),
            cfg!(feature = "layout-shoal"),
        ),
        (RenderCapabilityPolicy::deny_all(), false),
    ] {
        let session = RenderEnvironment::deterministic()
            .with_capability_policy(policy)
            .begin_session()
            .unwrap();
        let plan = family::plan_render(&parsed, &session).unwrap();
        assert_eq!(
            plan.required_capabilities(),
            &[RenderCapability::LayoutShoal]
        );
        assert_eq!(plan.is_ready(), available);
        let result = family::prepare(&parsed, &LayoutOptions::default(), session);
        if available {
            assert_eq!(
                result
                    .unwrap()
                    .render_svg(&Default::default(), &Default::default())
                    .unwrap()
                    .required_capabilities(),
                &[RenderCapability::LayoutShoal]
            );
        } else {
            assert!(matches!(
                result,
                Err(Error::MissingCapability {
                    capability: RenderCapability::LayoutShoal,
                    ..
                })
            ));
        }
    }
}

#[cfg(feature = "diagram-flowchart")]
#[test]
fn explicit_shoal_selection_respects_build_and_session_capability() {
    assert_shoal_capability(
        "---\nconfig:\n  flowchart:\n    layout: shoal\n---\nflowchart LR\nsubgraph G\nA --> B\nend",
    );
}

#[cfg(feature = "diagram-agentflow")]
#[test]
fn agentflow_explicit_shoal_selection_respects_build_and_session_capability() {
    assert_shoal_capability("---\nconfig:\n  layout: shoal\n---\nagentflow-beta LR\nA --> B");
    let parsed = parse("agentflow-beta LR\nA --> B");
    let session = RenderEnvironment::deterministic()
        .with_capability_policy(RenderCapabilityPolicy::deny_all())
        .begin_session()
        .unwrap();
    let plan = family::plan_render(&parsed, &session).unwrap();
    assert!(
        !plan
            .required_capabilities()
            .contains(&RenderCapability::LayoutShoal)
    );
}

#[cfg(feature = "layout-shoal")]
fn svg_literal_wrap_fixture(layout: &str, keyword: &str, config_key: &str) -> PresentationDiagram {
    parse(&format!(
        "---\nconfig:\n  layout: {layout}\n  look: classic\n  htmlLabels: false\n  {config_key}:\n    wrappingWidth: 44\n    minNodeWidth: 0\n---\n\
         {keyword} TB\n\
         A(\"甲乙丙、丁戊己。\")\nB(\"甲乙（丙丁）戊\")\nC(\"inter\u{00ad}face\")\nD(\"in\u{00ad}side\")\n\
         X(\"甲乙<br/>丙、丁<br/>戊己。\")\nY(\"甲乙<br/>（丙<br/>丁）戊\")\nZ(\"inter-<br/>face\")\n\
         A --> B --> C\n"
    ))
}

#[cfg(feature = "layout-shoal")]
fn svg_node_literal_rows(document: &roxmltree::Document<'_>, id: &str) -> Vec<String> {
    let node = document
        .descendants()
        .find(|node| {
            node.attribute("data-et") == Some("node") && node.attribute("data-id") == Some(id)
        })
        .unwrap();
    node.descendants()
        .filter(|span| {
            span.has_tag_name("tspan")
                && span.attribute("class").is_some_and(|classes| {
                    classes
                        .split_ascii_whitespace()
                        .any(|class| class == "text-outer-tspan")
                })
        })
        .map(|row| {
            row.descendants()
                .filter(roxmltree::Node::is_text)
                .filter_map(|text| text.text())
                .collect()
        })
        .collect()
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_svg_literal_nodes_use_uax14_in_layout_and_paint() {
    let session = || RenderEnvironment::deterministic().begin_session().unwrap();
    let options = LayoutOptions::default();
    for (keyword, config_key, layout_key) in [
        #[cfg(feature = "diagram-flowchart")]
        ("flowchart", "flowchart", "FlowchartV2"),
        #[cfg(feature = "diagram-agentflow")]
        ("agentflow-beta", "agentflow", "AgentflowDiagram"),
    ] {
        let parsed = svg_literal_wrap_fixture("shoal", keyword, config_key);
        let layout_only = family::prepare_layout(&parsed, &options, session()).unwrap();
        let artifact = family::prepare(&parsed, &options, session()).unwrap();
        let geometry = artifact.layout_geometry_json().unwrap();
        let layout = &geometry["layout"][layout_key];
        let nodes = layout["nodes"].as_array().unwrap();
        assert_eq!(
            layout_only.layout_geometry_json().unwrap()["layout"][layout_key]["nodes"],
            layout["nodes"],
        );
        let size = |id: &str| {
            let node = nodes.iter().find(|node| node["id"] == id).unwrap();
            [
                node["width"].as_f64().unwrap(),
                node["height"].as_f64().unwrap(),
            ]
        };
        let svg = artifact
            .render_svg(&Default::default(), &Default::default())
            .unwrap();
        let svg = roxmltree::Document::parse(svg.svg()).unwrap();
        for (node, explicit, expected) in [
            ("A", "X", &["甲乙", "丙、丁", "戊己。"][..]),
            ("B", "Y", &["甲乙", "（丙", "丁）戊"][..]),
            ("C", "Z", &["inter-", "face"][..]),
        ] {
            assert_eq!(
                svg_node_literal_rows(&svg, node),
                expected,
                "{keyword} {node}"
            );
            assert_eq!(svg_node_literal_rows(&svg, explicit), expected);
            assert_eq!(size(node), size(explicit), "{keyword} {node}");
        }
        assert_eq!(svg_node_literal_rows(&svg, "D"), ["in\u{00ad}side"]);
    }
}

#[cfg(all(
    feature = "layout-shoal",
    any(
        all(
            feature = "diagram-flowchart",
            any(feature = "layout-dagre", feature = "layout-elk")
        ),
        feature = "diagram-swimlane"
    )
))]
#[test]
fn svg_literal_node_wrap_keeps_classic_backends_and_shoal_swimlane() {
    for (layout, keyword) in [
        #[cfg(all(feature = "diagram-flowchart", feature = "layout-dagre"))]
        ("dagre", "flowchart"),
        #[cfg(all(feature = "diagram-flowchart", feature = "layout-elk"))]
        ("elk", "flowchart"),
        #[cfg(feature = "diagram-swimlane")]
        ("shoal", "swimlane-beta"),
    ] {
        let parsed = svg_literal_wrap_fixture(layout, keyword, "flowchart");
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let svg = family::prepare(&parsed, &LayoutOptions::default(), session)
            .unwrap()
            .render_svg(&Default::default(), &Default::default())
            .unwrap();
        let svg = roxmltree::Document::parse(svg.svg()).unwrap();
        assert_eq!(
            svg_node_literal_rows(&svg, "A"),
            ["甲乙丙", "、丁戊", "己。"]
        );
        assert_eq!(svg_node_literal_rows(&svg, "B"), ["甲乙（", "丙丁）", "戊"]);
        assert_eq!(svg_node_literal_rows(&svg, "C"), ["inter\u{00ad}fa", "ce"]);
        assert_eq!(svg_node_literal_rows(&svg, "D"), ["in\u{00ad}side"]);
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn native_shoal_processes_and_decisions_honor_author_minimum_in_layout_and_svg() {
    use merman_render::theme::NativeTheme;
    use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};

    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, None)
        .unwrap();
    for (kind, body, layout_key) in [
        #[cfg(feature = "diagram-flowchart")]
        ("flowchart", "flowchart LR\nA{Q} --> B[Next]", "FlowchartV2"),
        #[cfg(feature = "diagram-agentflow")]
        (
            "agentflow",
            "agentflow LR\nA[Q]@{ shape: decision } --> B[Next]",
            "AgentflowDiagram",
        ),
    ] {
        for html in [false, true] {
            let render = |minimum: Option<u32>| {
                let config = minimum.map_or_else(String::new, |minimum| {
                    format!("  {kind}: {{ minNodeWidth: {minimum} }}\n")
                });
                let source = format!(
                    "---\nconfig:\n  layout: shoal\n  htmlLabels: {html}\n{config}---\n{body}"
                );
                let parsed = parse(&source);
                let session = RenderEnvironment::deterministic()
                    .begin_session_with_native_theme(NativeTheme::new(theme.clone()))
                    .unwrap();
                let artifact =
                    family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
                let layout = artifact.layout_json().unwrap();
                let nodes = layout["layout"][layout_key]["nodes"].as_array().unwrap();
                let size = |id| {
                    let node = nodes.iter().find(|node| node["id"] == id).unwrap();
                    [
                        node["width"].as_f64().unwrap(),
                        node["height"].as_f64().unwrap(),
                    ]
                };
                let svg = artifact
                    .render_svg(&Default::default(), &Default::default())
                    .unwrap();
                let doc = roxmltree::Document::parse(svg.svg()).unwrap();
                let decision = doc
                    .descendants()
                    .find(|node| node.attribute("data-id") == Some("A"))
                    .unwrap();
                assert!(decision.descendants().any(|node| node.text() == Some("Q")));
                let polygon = decision
                    .children()
                    .find(|node| node.has_tag_name("polygon"))
                    .unwrap();
                // The second vertex is the right tip and the left tip is at x=0.
                let painted_width: f64 = polygon
                    .attribute("points")
                    .unwrap()
                    .split_ascii_whitespace()
                    .nth(1)
                    .unwrap()
                    .split_once(',')
                    .unwrap()
                    .0
                    .parse()
                    .unwrap();
                let decision_size = size("A");
                assert!((painted_width - decision_size[0]).abs() < 1e-6);
                assert!((decision_size[0] / decision_size[1] - 1.6).abs() < 1e-6);
                let label_width = decision
                    .descendants()
                    .find(|node| node.has_tag_name("foreignObject"))
                    .map(|label| label.attribute("width").unwrap().parse::<f64>().unwrap());
                (decision_size, size("B"), label_width)
            };
            let (natural, natural_process, natural_label) = render(Some(0));
            let (default, _, default_label) = render(None);
            assert_eq!(default, natural, "{kind}, html={html}");
            assert_eq!(default_label, natural_label, "{kind}, html={html}");
            let mut previous_width = natural[0];
            for minimum in [120, 300] {
                let (decision, process, label) = render(Some(minimum));
                assert!(process[0] > natural_process[0]);
                assert!(process[0] >= f64::from(minimum));
                assert!(decision[0] > f64::from(minimum));
                assert!(decision[0] > previous_width);
                previous_width = decision[0];
                if html {
                    assert_eq!(label, Some(f64::from(minimum)));
                }
            }
        }
    }
}

#[cfg(all(feature = "layout-shoal", feature = "diagram-flowchart"))]
#[test]
fn shoal_triangles_route_to_the_measured_paint_outline() {
    use kurbo::{Affine, BezPath, ParamCurve, ParamCurveNearest, Shape};
    use merman_render::model::FlowchartLayout;
    use merman_render::theme::NativeTheme;
    use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};

    let transform = |element: roxmltree::Node<'_, '_>| {
        element
            .ancestors()
            .filter_map(|ancestor| ancestor.attribute("transform"))
            .map(|value| {
                let transform = value.parse::<svgtypes::Transform>().unwrap();
                Affine::new([
                    transform.a,
                    transform.b,
                    transform.c,
                    transform.d,
                    transform.e,
                    transform.f,
                ])
            })
            .fold(Affine::IDENTITY, |child, parent| parent * child)
    };
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, None)
        .unwrap();
    for html in [false, true] {
        let parsed = parse(&format!(
            "---\nconfig:\n  layout: shoal\n  look: classic\n  htmlLabels: {html}\n  flowchart:\n    minNodeWidth: 120\n    curve: linear\n---\nflowchart LR\nA[Start] into_tri@--- T@{{shape: tri, label: Tri}} between@--- F@{{shape: flip-tri, label: Flip}} out_flip@--- B[End]"
        ));
        let session = RenderEnvironment::deterministic()
            .begin_session_with_native_theme(NativeTheme::new(theme.clone()))
            .unwrap();
        let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
        let layout_json = artifact.layout_json().unwrap();
        let flowchart = &layout_json["layout"]["FlowchartV2"];
        let layout: FlowchartLayout = serde_json::from_value(flowchart.clone()).unwrap();
        let measured = |id| layout.nodes.iter().find(|node| node.id == id).unwrap();
        assert!(measured("A").width >= 120.0);
        let svg = artifact
            .render_svg(&Default::default(), &Default::default())
            .unwrap();
        let document = roxmltree::Document::parse(svg.svg()).unwrap();
        for (id, incoming, outgoing) in [("T", "into_tri", "between"), ("F", "between", "out_flip")]
        {
            let node = document
                .descendants()
                .find(|node| node.attribute("data-id") == Some(id))
                .unwrap();
            let outline = node
                .descendants()
                .find(|child| {
                    child.attribute("class").is_some_and(|classes| {
                        classes
                            .split_whitespace()
                            .any(|class| class == "outer-path")
                    })
                })
                .unwrap();
            let body = outline
                .descendants()
                .find(|path| path.attribute("d").is_some())
                .unwrap();
            let mut painted = BezPath::from_svg(body.attribute("d").unwrap()).unwrap();
            painted.apply_affine(transform(body));
            let bounds = painted.bounding_box();
            let size = measured(id);
            assert!(size.width > 120.0, "{id}: {html}, {bounds:?}");
            assert!(
                (bounds.width() - size.width).abs() <= 1.0,
                "{id}: {bounds:?}"
            );
            assert!(
                (bounds.height() - size.height).abs() <= 1.0,
                "{id}: {bounds:?}"
            );
            for (edge_id, incoming) in [(incoming, true), (outgoing, false)] {
                let edge = document
                    .descendants()
                    .find(|path| {
                        path.attribute("data-edge") == Some("true")
                            && path.attribute("data-id") == Some(edge_id)
                    })
                    .unwrap();
                let route = BezPath::from_svg(edge.attribute("d").unwrap()).unwrap();
                let contact = transform(edge)
                    * if incoming {
                        route.segments().last().unwrap().end()
                    } else {
                        route.segments().next().unwrap().start()
                    };
                let distance_sq = painted
                    .segments()
                    .map(|segment| segment.nearest(contact, 1e-6).distance_sq)
                    .fold(f64::INFINITY, f64::min);
                assert!(
                    distance_sq < 1.0,
                    "{id}, {edge_id}, html={html}: {contact:?} vs {bounds:?}"
                );
            }
            let geometry = flowchart["shapeGeometries"]
                .as_array()
                .unwrap()
                .iter()
                .find(|geometry| geometry["id"] == id)
                .unwrap();
            let points = geometry["boundary"]["points"].as_array().unwrap();
            let (left, right) = points
                .iter()
                .map(|point| point[0].as_f64().unwrap())
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(left, right), x| {
                    (left.min(x), right.max(x))
                });
            assert!((right - left - size.width).abs() <= 1.0, "{id}: {geometry}");
        }
    }
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn shoal_density_changes_only_implicit_flowchart_padding() {
    use merman_render::theme::NativeTheme;
    use merman_theme_contract::v2::{Density, ThemeCompiler};

    let measure = |density, padding: &str| {
        let theme = ThemeCompiler::new()
            .compile_json(
                format!(
                    r#"{{"schema_version":2,"extends":"studio","form":{{"density":"{density}"}}}}"#
                )
                .as_bytes(),
                None,
            )
            .unwrap();
        assert_eq!(
            theme.family("flowchart").form.density,
            if density == "airy" {
                Density::Airy
            } else {
                Density::Balanced
            }
        );
        let source = format!(
            "---\nconfig:\n  layout: shoal\n  look: classic\n  htmlLabels: false\n  flowchart:\n    minNodeWidth: 0\n{padding}---\nflowchart LR\nA[Pad]"
        );
        let parsed = parse(&source);
        let config = &parsed.metadata().effective_config;
        assert_eq!(config.as_value()["look"], "classic");
        assert_eq!(
            config.explicit_config_owns_path("flowchart.padding"),
            !padding.is_empty()
        );
        let session = RenderEnvironment::deterministic()
            .begin_session_with_native_theme(NativeTheme::new(theme))
            .unwrap();
        let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
        let layout = artifact.layout_geometry_json().unwrap();
        let node = &layout["layout"]["FlowchartV2"]["nodes"][0];
        let size = ["width", "height"].map(|axis| node[axis].as_f64().unwrap());
        let svg = artifact
            .render_svg(&Default::default(), &Default::default())
            .unwrap();
        let doc = roxmltree::Document::parse(svg.svg()).unwrap();
        let rect = doc
            .descendants()
            .find(|node| node.attribute("data-id") == Some("A"))
            .unwrap()
            .children()
            .find(|child| child.has_tag_name("rect"))
            .unwrap();
        for (axis, expected) in ["width", "height"].into_iter().zip(size) {
            let painted = rect.attribute(axis).unwrap().parse::<f64>().unwrap();
            assert!((painted - expected).abs() < 1e-6);
        }
        size
    };
    let zero = measure("balanced", "    padding: '0'\n");
    assert_eq!(measure("airy", "    padding: '0'\n"), zero);
    for (density, scale) in [("balanced", 1.0), ("airy", 1.25)] {
        for (padding, effective) in [
            ("", 15.0 * scale),
            ("    padding: 0\n", 8.0 * scale),
            ("    padding: 20\n", 20.0),
        ] {
            let actual = measure(density, padding);
            for (size, expected) in actual
                .into_iter()
                .zip([zero[0] + 4.0 * effective, zero[1] + 2.0 * effective])
            {
                assert!(
                    (size - expected).abs() < 1e-6,
                    "{density}, {padding}: {actual:?}"
                );
            }
        }
    }
}

#[cfg(all(
    feature = "layout-shoal",
    feature = "diagram-flowchart",
    feature = "native-compact"
))]
#[test]
fn shoal_compact_triangles_route_to_the_measured_paint_outline() {
    use kurbo::{BezPath, ParamCurve, ParamCurveNearest, Shape};
    use merman_render::svg::{SvgGeneration, SvgOutputProfile};

    for (min_node_width, expect_wider) in [("", false), ("    minNodeWidth: 120\n", true)] {
        let parsed = parse(&format!(
            "---\nconfig:\n  layout: shoal\n  look: classic\n  htmlLabels: false\n  flowchart:\n    curve: linear\n{min_node_width}---\nflowchart LR\nA[Start] --- T[Tri] --- F[Flip]\nT@{{shape: tri}}\nF@{{shape: flip-tri}}"
        ));
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let artifact =
            family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session).unwrap();
        let svg = artifact
            .render_svg_for_target(
                &Default::default(),
                &Default::default(),
                None,
                SvgGeneration::Full,
                SvgOutputProfile::NativeCompact,
            )
            .unwrap();
        let doc = roxmltree::Document::parse(svg.svg()).unwrap();
        let items = |role| {
            doc.descendants()
                .filter(move |node| node.attribute("data-scene-role") == Some(role))
                .flat_map(|group| group.children().filter(roxmltree::Node::is_element))
        };
        let routes: Vec<_> = items("edge")
            .map(|item| BezPath::from_svg(item.attribute("d").unwrap()).unwrap())
            .collect();
        assert_eq!(routes.len(), 2);
        let outlines: Vec<_> = items("node")
            .filter(|item| item.has_tag_name("polygon"))
            .collect();
        assert_eq!(outlines.len(), 2);
        for (route, outline) in routes.iter().zip(outlines) {
            let mut path = BezPath::new();
            for (index, point) in outline
                .attribute("points")
                .unwrap()
                .split_whitespace()
                .enumerate()
            {
                let (x, y) = point.split_once(',').unwrap();
                let point = kurbo::Point::new(x.parse().unwrap(), y.parse().unwrap());
                if index == 0 {
                    path.move_to(point);
                } else {
                    path.line_to(point);
                }
            }
            path.close_path();
            if expect_wider {
                assert!(path.bounding_box().width() > 120.0);
            } else {
                assert!(path.bounding_box().width() < 120.0);
            }
            let end = route.segments().last().unwrap().end();
            assert!(
                path.segments()
                    .any(|segment| segment.nearest(end, 1e-6).distance_sq < 1e-10),
                "{end:?} misses {path:?}"
            );
        }
    }
}

#[cfg(feature = "diagram-flowchart")]
#[test]
fn fit_width_admission_follows_the_selected_flowchart_backend() {
    use merman_render::LayoutAdaptation;

    let options = LayoutOptions::default()
        .with_adaptation(LayoutAdaptation::FitWidth)
        .with_container_size(240.0, 600.0);
    for (layout, expected) in [
        (
            "shoal",
            &[LayoutAdaptation::None, LayoutAdaptation::FitWidth][..],
        ),
        ("dagre", &[LayoutAdaptation::None][..]),
        ("elk", &[LayoutAdaptation::None][..]),
    ] {
        let source = format!("---\nconfig:\n  layout: {layout}\n---\nflowchart TB\nA --> B");
        let parsed = parse(&source);
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let plan = family::plan_render(&parsed, &session).unwrap();
        assert_eq!(plan.supported_layout_adaptations(), expected);
        match (layout, cfg!(feature = "layout-shoal")) {
            ("shoal", true) => {
                let result = family::prepare(&parsed, &options, session).unwrap();
                let width = result.layout_adaptation().unwrap();
                assert_eq!(width.requested_width(), 240.0);
                assert!(!width.overflowed());
                assert!(width.actual_width() > 0.0);
            }
            ("shoal", false) => {
                assert!(matches!(
                    family::prepare(&parsed, &options, session),
                    Err(Error::MissingCapability {
                        capability: RenderCapability::LayoutShoal,
                        ..
                    })
                ));
            }
            _ => assert!(matches!(
                family::prepare(&parsed, &options, session),
                Err(Error::UnsupportedLayoutAdaptation { .. })
            )),
        }
    }
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn shoal_fit_width_reserves_paint_for_a_packed_disconnected_flowchart() {
    use kurbo::PathEl;
    use merman_render::{LayoutAdaptation, theme::NativeTheme};
    use merman_theme_contract::v2::{Appearance, BuiltinPreset, ThemeCompiler};

    let source = include_str!(
        "../../../fixtures/_verification/shoal-stress/mmd/G05_flow_disconnected_pack_fit420.mmd"
    );
    let parsed = parse(source);
    let options = LayoutOptions::headless_svg_defaults()
        .with_adaptation(LayoutAdaptation::FitWidth)
        .with_container_size(420.0, 600.0)
        .with_fold_wide_ranks(true);
    let compiler = ThemeCompiler::new();
    for theme in [
        compiler.compile_preset(BuiltinPreset::Studio, Some(Appearance::Light)),
        compiler.compile_json(
            br#"{"schema_version":2,"extends":"studio","appearances":{"light":{"canvas":{"padding_px":12}}}}"#,
            Some(Appearance::Light),
        ),
    ] {
        let session = RenderEnvironment::deterministic()
            .begin_session_with_native_theme(NativeTheme::new(theme.unwrap()))
            .unwrap();
        let artifact = family::prepare(&parsed, &options, session).unwrap();
        let observation = artifact.layout_adaptation().unwrap();
        let svg = artifact
            .render_svg(&Default::default(), &Default::default())
            .unwrap();
        let doc = roxmltree::Document::parse(svg.svg()).unwrap();
        let viewport_width: f64 = doc
            .root_element()
            .attribute("viewBox")
            .unwrap()
            .split_ascii_whitespace()
            .nth(2)
            .unwrap()
            .parse()
            .unwrap();
        assert!(viewport_width <= 420.0, "{viewport_width}: {observation:?}");
        assert!(!observation.overflowed(), "{observation:?}");
        assert!(viewport_width <= observation.actual_width() + 1e-6);

        let shafts: Vec<_> = doc
            .descendants()
            .filter(|node| node.has_tag_name("path") && node.attribute("data-edge") == Some("true"))
            .collect();
        assert_eq!(shafts.len(), 13);
        let mut hub_origins = Vec::new();
        for shaft in shafts.into_iter().filter(|shaft| {
            shaft
                .attribute("data-id")
                .is_some_and(|id| id.starts_with("L_H0_H"))
        }) {
            let route = kurbo::BezPath::from_svg(shaft.attribute("d").unwrap()).unwrap();
            let [PathEl::MoveTo(hub), PathEl::LineTo(spine), ..] = route.elements() else {
                panic!("expected a straight hub departure: {route:?}");
            };
            assert!((hub.x - spine.x).abs() < 1e-6 && spine.y > hub.y);
            hub_origins.push(*hub);
        }
        assert_eq!(hub_origins.len(), 4);
        assert!(hub_origins.windows(2).all(|pair| pair[0] == pair[1]));
    }
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn shoal_fit_width_reserves_authored_node_strokes_at_381px() {
    use merman_render::{LayoutAdaptation, theme::NativeTheme};
    use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};

    let parsed = parse(
        "---\nconfig: {layout: shoal, look: neo}\n---\n\
         flowchart TB\nA[Alpha]\nB[Beta]\nC[Gamma]\nclassDef default stroke-width:48px\n",
    );
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, None)
        .unwrap();
    let session = RenderEnvironment::deterministic()
        .begin_session_with_native_theme(NativeTheme::new(theme))
        .unwrap();
    let options = LayoutOptions::headless_svg_defaults()
        .with_adaptation(LayoutAdaptation::FitWidth)
        .with_container_size(381.0, 600.0);
    let artifact = family::prepare(&parsed, &options, session).unwrap();
    let observation = artifact.layout_adaptation().unwrap();
    let rendered = artifact
        .render_svg(&Default::default(), &Default::default())
        .unwrap();
    let doc = roxmltree::Document::parse(rendered.svg()).unwrap();
    let viewport_width: f64 = doc
        .root_element()
        .attribute("viewBox")
        .unwrap()
        .split_ascii_whitespace()
        .nth(2)
        .unwrap()
        .parse()
        .unwrap();
    let rectangles = doc
        .descendants()
        .filter(|node| node.attribute("data-et") == Some("node"))
        .flat_map(|node| node.children().filter(|child| child.has_tag_name("rect")));
    assert_eq!(
        rectangles
            .filter(|node| node
                .attribute("style")
                .unwrap_or("")
                .contains("stroke-width:48px"))
            .count(),
        3
    );
    assert!(viewport_width <= 381.0, "{viewport_width}: {observation:?}");
    assert!(!observation.overflowed(), "{observation:?}");
    assert!(viewport_width <= observation.actual_width() + 1e-6);
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn shoal_fit_width_contains_strokes_from_the_nodes_selector() {
    use merman_render::{LayoutAdaptation, theme::NativeTheme};
    use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};

    let parsed = parse(
        "---\nconfig: {layout: shoal, look: neo, htmlLabels: false}\n---\n\
         flowchart TB\nA[Alpha]\nB[Beta]\nC[Gamma]\nclassDef nodes stroke-width:48px\n",
    );
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, None)
        .unwrap();
    let session = RenderEnvironment::deterministic()
        .begin_session_with_native_theme(NativeTheme::new(theme))
        .unwrap();
    let options = LayoutOptions::headless_svg_defaults()
        .with_adaptation(LayoutAdaptation::FitWidth)
        .with_container_size(381.0, 600.0);
    let artifact = family::prepare(&parsed, &options, session).unwrap();
    let observation = artifact.layout_adaptation().unwrap();
    let svg = artifact
        .render_svg(&Default::default(), &Default::default())
        .unwrap();
    assert!(
        svg.svg()
            .contains(".nodes rect{stroke-width:48px!important;}")
    );
    let doc = roxmltree::Document::parse(svg.svg()).unwrap();
    let viewport = doc
        .root_element()
        .attribute("viewBox")
        .unwrap()
        .parse::<svgtypes::ViewBox>()
        .unwrap();
    assert!(
        viewport.w <= 381.0 && !observation.overflowed(),
        "{observation:?}"
    );
    assert!(viewport.w <= observation.actual_width() + 1e-6);

    let mut bodies = 0;
    for node in doc
        .descendants()
        .filter(|node| node.attribute("data-et") == Some("node"))
    {
        let translate = node
            .attribute("transform")
            .unwrap()
            .parse::<svgtypes::Transform>()
            .unwrap();
        let body = node
            .children()
            .find(|child| child.has_tag_name("rect"))
            .unwrap();
        let dimension = |name| body.attribute(name).unwrap().parse::<f64>().unwrap();
        let left = translate.e + dimension("x") - 24.0;
        let right = translate.e + dimension("x") + dimension("width") + 24.0;
        assert!(
            viewport.x <= left + 1e-6,
            "left stroke is clipped at {left}"
        );
        assert!(
            viewport.x + viewport.w + 1e-6 >= right,
            "right stroke is clipped at {right}"
        );
        bodies += 1;
    }
    assert_eq!(bodies, 3);
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn shoal_fit_width_keeps_a_horizontal_chain_with_a_thick_interior_stroke() {
    use merman_render::{LayoutAdaptation, model::FlowchartLayout, theme::NativeTheme};
    use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};

    let parsed = parse(
        "---\nconfig: {layout: shoal, htmlLabels: false}\n---\n\
         flowchart LR\nA --> B[Beta] --> C[Gamma]\nstyle B stroke-width:80px\n",
    );
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, None)
        .unwrap();
    let natural = LayoutOptions::headless_svg_defaults();
    let fitted = LayoutOptions::headless_svg_defaults()
        .with_adaptation(LayoutAdaptation::FitWidth)
        .with_container_size(340.0, 600.0);
    let widths = [&natural, &fitted].map(|options| {
        let session = RenderEnvironment::deterministic()
            .begin_session_with_native_theme(NativeTheme::new(theme.clone()))
            .unwrap();
        let artifact = family::prepare(&parsed, options, session).unwrap();
        let layout: FlowchartLayout = serde_json::from_value(
            artifact.layout_geometry_json().unwrap()["layout"]["FlowchartV2"].clone(),
        )
        .unwrap();
        let center = |id| layout.nodes.iter().find(|node| node.id == id).unwrap();
        let (a, b, c) = (center("A"), center("B"), center("C"));
        assert!(a.x < b.x && b.x < c.x, "chain turned into a column");
        assert!((a.y - b.y).abs() < 1e-6 && (c.y - b.y).abs() < 1e-6);
        let observation = artifact.layout_adaptation();
        let svg = artifact
            .render_svg(&Default::default(), &Default::default())
            .unwrap();
        let doc = roxmltree::Document::parse(svg.svg()).unwrap();
        let viewport = doc
            .root_element()
            .attribute("viewBox")
            .unwrap()
            .parse::<svgtypes::ViewBox>()
            .unwrap();
        assert!(viewport.w <= 340.0, "{viewport:?}");
        if let Some(observation) = observation {
            assert!(!observation.overflowed(), "{observation:?}");
            assert!(viewport.w <= observation.actual_width() + 1e-6);
        }
        viewport.w
    });
    assert!((widths[0] - widths[1]).abs() < 1e-6);
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn shoal_reserves_parallel_shaft_widths_at_subgraph_endpoints() {
    use kurbo::{BezPath, Shape};
    use merman_render::theme::NativeTheme;
    use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};

    let parsed = parse(
        "---\nconfig: {layout: shoal, look: neo, htmlLabels: false}\n---\n\
         flowchart TB\nsubgraph G[Subsystem]\nA[Alpha]\nend\n\
         G --- B[Beta]\nG --- B\nlinkStyle 0,1 stroke-width:24px\n",
    );
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, None)
        .unwrap();
    let session = RenderEnvironment::deterministic()
        .begin_session_with_native_theme(NativeTheme::new(theme))
        .unwrap();
    let artifact =
        family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session).unwrap();
    let svg = artifact
        .render_svg(&Default::default(), &Default::default())
        .unwrap();
    let doc = roxmltree::Document::parse(svg.svg()).unwrap();
    let mut shafts = Vec::new();
    for edge in doc
        .descendants()
        .filter(|node| node.attribute("data-edge") == Some("true"))
    {
        assert!(
            edge.attribute("style")
                .unwrap()
                .contains("stroke-width:24px")
        );
        let bounds = BezPath::from_svg(edge.attribute("d").unwrap())
            .unwrap()
            .bounding_box();
        assert!(
            (bounds.x1 - bounds.x0).abs() < 1e-6 && bounds.height() > 0.0,
            "{bounds:?}"
        );
        shafts.push(bounds.x0);
    }
    assert_eq!(shafts.len(), 2);
    assert!(
        (shafts[0] - shafts[1]).abs() >= 24.0 + 4.0 - 1e-6,
        "{shafts:?}"
    );
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn shoal_fit_width_uses_the_host_for_turning_and_reserves_canvas_margin_once() {
    use merman_render::{LayoutAdaptation, model::FlowchartLayout};

    let parsed = parse(
        "---\nconfig:\n  layout: shoal\n  htmlLabels: false\n\
           flowchart: {diagramPadding: 20, minNodeWidth: 180}\n---\n\
         flowchart LR\nA --> B --> C --> D\n",
    );
    for (host_width, must_turn) in [(650.0, false), (630.0, true)] {
        let options = LayoutOptions::headless_svg_defaults()
            .with_adaptation(LayoutAdaptation::FitWidth)
            .with_container_size(host_width, 800.0);
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let artifact = family::prepare(&parsed, &options, session).unwrap();
        let layout: FlowchartLayout = serde_json::from_value(
            artifact.layout_geometry_json().unwrap()["layout"]["FlowchartV2"].clone(),
        )
        .unwrap();
        let node = |id| layout.nodes.iter().find(|node| node.id == id).unwrap();
        let (start, finish) = (node("A"), node("D"));
        assert_eq!((finish.x - start.x).abs() < 1e-6, must_turn);
        let observation = artifact.layout_adaptation().unwrap();
        assert_eq!(observation.requested_width(), host_width);
        assert_eq!(observation.overflowed(), !must_turn);
        let bounds = layout.bounds.unwrap();
        assert!(
            (observation.actual_width() - (bounds.max_x - bounds.min_x) - 40.0).abs() < 1e-6,
            "{observation:?}, {bounds:?}"
        );
    }
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn shoal_fit_width_keeps_authored_flowchart_gaps_through_a_turn() {
    use merman_render::{LayoutAdaptation, model::FlowchartLayout, theme::NativeTheme};
    use merman_theme_contract::v2::ThemeCompiler;

    let parsed = parse(
        "---\nconfig:\n  layout: shoal\n  flowchart: {nodeSpacing: 64, rankSpacing: 82}\n---\n\
         flowchart LR\nA --> B\nB --> C & D\nC & D --> E",
    );
    let theme = ThemeCompiler::new()
        .compile_json(
            br#"{"schema_version":2,"extends":"studio","form":{"density":"compact"}}"#,
            None,
        )
        .unwrap();
    let session = RenderEnvironment::deterministic()
        .begin_session_with_native_theme(NativeTheme::new(theme))
        .unwrap();
    let options = LayoutOptions::headless_svg_defaults()
        .with_adaptation(LayoutAdaptation::FitWidth)
        .with_container_size(260.0, 600.0);
    let artifact = family::prepare(&parsed, &options, session).unwrap();
    let layout: FlowchartLayout = serde_json::from_value(
        artifact.layout_geometry_json().unwrap()["layout"]["FlowchartV2"].clone(),
    )
    .unwrap();
    let node = |id| layout.nodes.iter().find(|node| node.id == id).unwrap();
    let (a, b, c, d) = (node("A"), node("B"), node("C"), node("D"));
    assert!(a.y < b.y && b.y < c.y && (c.y - d.y).abs() < 1e-6);
    assert!(((c.x - d.x).abs() - (c.width + d.width) / 2.0 - 64.0).abs() < 1e-6);
    assert!((b.y - a.y - (a.height + b.height) / 2.0 - 82.0).abs() < 1e-6);
    assert!(artifact.layout_adaptation().unwrap().overflowed());
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn shoal_fit_width_accounts_for_explicit_group_frame_and_classic_diagram_padding() {
    use merman_render::LayoutAdaptation;

    let fit = |config: &str, body: &str, size| {
        let parsed = parse(&format!(
            "---\nconfig:\n  layout: shoal\n{config}---\n{body}"
        ));
        let options = LayoutOptions::default()
            .with_adaptation(LayoutAdaptation::FitWidth)
            .with_container_size(size, 800.0);
        family::prepare(
            &parsed,
            &options,
            RenderEnvironment::deterministic().begin_session().unwrap(),
        )
        .unwrap()
        .layout_adaptation()
        .unwrap()
    };
    let implicit = fit("", "flowchart TB\nA", 320.0);
    let zero = fit(
        "  flowchart: {diagramPadding: 0}\n",
        "flowchart TB\nA",
        320.0,
    );
    let authored = fit(
        "  flowchart: {diagramPadding: 45}\n",
        "flowchart TB\nA",
        320.0,
    );
    assert_eq!(authored.requested_width(), 320.0);
    assert!((implicit.actual_width() - zero.actual_width() - 16.0).abs() < 1e-6);
    assert!((authored.actual_width() - zero.actual_width() - 90.0).abs() < 1e-6);
    let fixed = fit(
        "  flowchart: {diagramPadding: 18}\n",
        "flowchart TB\nsubgraph G\nA\nend\nstyle G width:380px,height:640px",
        400.0,
    );
    assert_eq!(fixed.requested_width(), 400.0);
    assert!(fixed.overflowed());
    assert!(fixed.actual_width() >= 416.0);
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn shoal_classic_group_structural_dimensions_match_frame_port_and_rect() {
    for html in [false, true] {
        let source = format!(
            "---\nconfig: {{layout: shoal, look: classic, htmlLabels: {html}}}\n---\n\
             flowchart LR\nsubgraph G[Group]\nA\nend\nG --- B\n\
             classDef cluster width:380px,height:640px\n"
        );
        let (layout, svg) = render(&source, "FlowchartV2");
        let frame = &layout.clusters[0];
        assert_eq!((frame.width, frame.height), (380.0, 640.0));

        let edge = layout.edges.iter().find(|edge| edge.to == "B").unwrap();
        let port = &edge.points[0];
        assert!((port.x - (frame.x + frame.width / 2.0)).abs() < 1e-6);
        assert!((port.y - frame.y).abs() <= frame.height / 2.0);

        let doc = roxmltree::Document::parse(&svg).unwrap();
        let rect = doc
            .descendants()
            .find(|node| node.attribute("data-id") == Some("G"))
            .unwrap()
            .children()
            .find(|node| node.has_tag_name("rect"))
            .unwrap();
        assert_eq!(rect.attribute("width"), Some("380"));
        assert_eq!(rect.attribute("height"), Some("640"));
        assert!(
            rect.attribute("style")
                .unwrap_or_default()
                .contains("width:380px !important;height:640px !important"),
            "unexpected style: {:?}",
            rect.attribute("style")
        );
    }
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn native_shoal_group_css_cannot_shrink_the_solved_port_frame() {
    use kurbo::{BezPath, PathEl};

    let svg = render_studio_shoal(
        "---\nconfig: {layout: shoal, htmlLabels: false}\n---\n\
         flowchart LR\nsubgraph G[Group]\nA\nend\nG --- B\nstyle G width:1px,height:1px\n",
    );
    let doc = roxmltree::Document::parse(&svg).unwrap();
    let rect = doc
        .descendants()
        .find(|node| node.attribute("data-merman-theme-depth") == Some("container"))
        .unwrap()
        .children()
        .find(|node| node.has_tag_name("rect"))
        .unwrap();
    let number = |attribute| rect.attribute(attribute).unwrap().parse::<f64>().unwrap();
    let (width, height) = (number("width"), number("height"));
    assert!(width > 1.0 && height > 1.0);
    let style = rect.attribute("style").unwrap();
    for axis in ["width", "height"] {
        assert!(
            style.contains(&format!(
                "{axis}:{}px !important",
                rect.attribute(axis).unwrap()
            )),
            "{style}"
        );
    }
    let edge = doc
        .descendants()
        .find(|node| node.attribute("data-edge") == Some("true"))
        .unwrap();
    let path = BezPath::from_svg(edge.attribute("d").unwrap()).unwrap();
    let PathEl::MoveTo(start) = path.elements()[0] else {
        panic!("edge starts without a contact");
    };
    let (x, y) = (number("x"), number("y"));
    assert!((start.x - (x + width)).abs() < 1e-6, "{start:?}");
    assert!((y..=y + height).contains(&start.y), "{start:?}");
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_fit_width_observes_the_top_level_title_ink() {
    use merman_render::LayoutAdaptation;

    for (family, keyword) in [
        #[cfg(feature = "diagram-flowchart")]
        ("flowchart", "flowchart"),
        #[cfg(feature = "diagram-agentflow")]
        ("agentflow", "agentflow-beta"),
    ] {
        let fit = |title: &str| {
            let parsed = parse(&format!(
                "---\n{title}config:\n  layout: shoal\n  htmlLabels: false\n  {family}: {{diagramPadding: 10, minNodeWidth: 0}}\n---\n{keyword} TB\nA[Q]"
            ));
            let options = LayoutOptions::default()
                .with_adaptation(LayoutAdaptation::FitWidth)
                .with_container_size(320.0, 700.0);
            let artifact = family::prepare(
                &parsed,
                &options,
                RenderEnvironment::deterministic().begin_session().unwrap(),
            )
            .unwrap();
            let observation = artifact.layout_adaptation().unwrap();
            let svg = artifact
                .render_svg(&Default::default(), &Default::default())
                .unwrap();
            let doc = roxmltree::Document::parse(svg.svg()).unwrap();
            let svg_width = doc
                .root_element()
                .attribute("viewBox")
                .unwrap()
                .split_whitespace()
                .nth(2)
                .unwrap()
                .parse::<f64>()
                .unwrap();
            (observation, svg_width)
        };
        let (body, _) = fit("");
        let (with_title, width) = fit("title: The long control room heading for a tiny node\n");
        assert_eq!(with_title.requested_width(), 320.0);
        assert!(with_title.actual_width() > body.actual_width());
        assert!((with_title.actual_width() - width).abs() < 1e-6, "{family}");
    }
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn shoal_containment_reuses_the_accepted_parent_order_for_svg() {
    use kurbo::Rect;

    let (layout, svg) = render(
        "---\nconfig: {layout: shoal, htmlLabels: false}\n---\n\
         flowchart TD\nsubgraph C\nD\nInnerLeaf\nend\n\
         subgraph D\nC\nOuterLeaf\nend\nstyle C fill:#eebb77\nstyle D fill:#ddeeff\n",
        "FlowchartV2",
    );
    let group = |id| {
        let group = layout.clusters.iter().find(|group| group.id == id).unwrap();
        Rect::from_center_size((group.x, group.y), (group.width, group.height))
    };
    let leaf = |id| {
        let node = layout.nodes.iter().find(|node| node.id == id).unwrap();
        kurbo::Point::new(node.x, node.y)
    };
    assert_eq!(layout.nodes.len(), 2);
    assert!(group("D").contains(group("C").center()));
    assert!(group("C").contains(leaf("InnerLeaf")));
    assert!(group("D").contains(leaf("OuterLeaf")));
    assert!(!group("C").contains(leaf("OuterLeaf")));
    let doc = roxmltree::Document::parse(&svg).unwrap();
    let ordered = doc
        .descendants()
        .filter(|node| node.attribute("data-et") == Some("cluster"))
        .filter_map(|node| node.attribute("data-id"))
        .collect::<Vec<_>>();
    assert_eq!(ordered, ["D", "C"]);
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn shoal_invisible_crossing_ranks_the_group_and_keeps_its_local_direction() {
    use merman_render::model::FlowchartLayout;

    let session = || RenderEnvironment::deterministic().begin_session().unwrap();
    for html_labels in [false, true] {
        let parsed = parse(&format!(
            "---\nconfig: {{layout: shoal, htmlLabels: {html_labels}}}\n---\n\
             flowchart TB\nsubgraph S [Scope]\n  direction LR\n  A --> B\nend\nX ~~~ A\n"
        ));
        let options = LayoutOptions::default();
        let direct = family::prepare_layout(&parsed, &options, session()).unwrap();
        let snapshot = direct.layout_json().unwrap();
        let semantic_edges = snapshot["semantic"]["edges"].as_array().unwrap();
        assert_eq!(semantic_edges.len(), 2);
        assert_eq!(semantic_edges[1]["id"], "L_X_A_0");
        assert_eq!(semantic_edges[1]["stroke"], "invisible");
        assert_eq!(semantic_edges[1]["length"], 1);

        let geometry = &snapshot["layout"]["FlowchartV2"];
        let layout: FlowchartLayout = serde_json::from_value(geometry.clone()).unwrap();
        let [scope] = layout.clusters.as_slice() else {
            panic!("expected one cluster")
        };
        let [edge] = layout.edges.as_slice() else {
            panic!("expected one physical edge")
        };
        assert_eq!(scope.requested_dir.as_deref(), Some("LR"));
        assert_eq!(scope.effective_dir, "LR");
        assert_eq!(edge.id, "L_A_B_0");
        let node = |id| layout.nodes.iter().find(|node| node.id == id).unwrap();
        let x = node("X");
        assert!(x.y + x.height / 2.0 < scope.y - scope.height / 2.0);
        assert!(node("A").x < node("B").x);

        let prepare = || family::prepare(&parsed, &options, session()).unwrap();
        let artifact = prepare();
        assert_eq!(
            artifact.layout_geometry_json().unwrap()["layout"]["FlowchartV2"],
            *geometry
        );
        let painted = prepare().edge_geometry_json().unwrap();
        assert_eq!(painted.len(), 1);
        assert_eq!(painted[0].id, edge.id);
        assert!(
            painted[0]
                .points
                .as_ref()
                .is_some_and(|points| points.len() >= 2)
        );
        let svg = artifact
            .render_svg(&Default::default(), &Default::default())
            .unwrap();
        let document = roxmltree::Document::parse(svg.svg()).unwrap();
        let paths: Vec<_> = document
            .descendants()
            .filter(|node| node.has_tag_name("path") && node.attribute("data-edge") == Some("true"))
            .collect();
        assert_eq!(paths.len(), 1);
        assert_eq!(paths[0].attribute("data-id"), Some(edge.id.as_str()));
        assert!(paths[0].attribute("marker-end").is_some());
    }
}

#[cfg(all(
    feature = "diagram-flowchart",
    feature = "layout-shoal",
    feature = "native-compact"
))]
#[test]
fn shoal_compact_uses_only_physical_routes() {
    use merman_render::svg::{SvgGeneration, SvgOutputProfile};

    let parsed = parse(
        "---\nconfig: {layout: shoal, look: classic, htmlLabels: false, flowchart: {curve: linear}}\n---\n\
         flowchart LR\nX ~~~ A\nA --> B\n",
    );
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let svg = family::prepare(&parsed, &LayoutOptions::default(), session)
        .unwrap()
        .render_svg_for_target(
            &Default::default(),
            &Default::default(),
            None,
            SvgGeneration::Full,
            SvgOutputProfile::NativeCompact,
        )
        .unwrap();
    let document = roxmltree::Document::parse(svg.svg()).unwrap();
    let shafts: Vec<_> = document
        .descendants()
        .filter(|node| {
            node.has_tag_name("path")
                && node
                    .ancestors()
                    .any(|group| group.attribute("data-scene-role") == Some("edge"))
        })
        .collect();
    assert_eq!(shafts.len(), 1);
    assert!(shafts[0].attribute("marker-end").is_some());
}

#[cfg(all(
    feature = "diagram-flowchart",
    feature = "layout-shoal",
    feature = "native-compact"
))]
#[test]
fn shoal_compact_open_markers_anchor_at_the_tip_and_scale_thick_edges() {
    use kurbo::{BezPath, ParamCurve};
    use merman_render::svg::{SvgGeneration, SvgOutputProfile};
    use merman_render::theme::NativeTheme;
    use merman_theme_contract::v2::Color;
    use merman_theme_contract::v2::ThemeCompiler;

    let parsed = parse(concat!(
        "---\nconfig: {layout: shoal, look: classic, htmlLabels: false, flowchart: {curve: linear}}\n---\n",
        "flowchart LR\nA <--> B\nB ==> C\n",
    ));
    let theme = ThemeCompiler::new().compile_json(
        br#"{"schema_version":2,"extends":"paper","form":{"marker_style":"open","edge_style":"straight","connector_width":3}}"#,
        None,
    ).unwrap();
    let session = RenderEnvironment::deterministic()
        .begin_session_with_native_theme(NativeTheme::new(theme))
        .unwrap()
        .with_canvas_background(Color::TRANSPARENT);
    let svg = family::prepare(&parsed, &LayoutOptions::default(), session)
        .unwrap()
        .render_svg_for_target(
            &Default::default(),
            &Default::default(),
            None,
            SvgGeneration::Full,
            SvgOutputProfile::NativeCompact,
        )
        .unwrap();
    let doc = roxmltree::Document::parse(svg.svg()).unwrap();
    let numeric =
        |node: roxmltree::Node<'_, '_>, key| node.attribute(key).unwrap().parse::<f64>().unwrap();
    let mut marker_widths = Vec::new();
    for edge in doc
        .descendants()
        .filter(|node| node.has_tag_name("path") && node.attribute("marker-end").is_some())
    {
        let find_marker = |attr| {
            let id = edge
                .attribute(attr)?
                .strip_prefix("url(#")?
                .strip_suffix(')')?;
            doc.descendants()
                .find(|node| node.attribute("id") == Some(id))
        };
        let marker = find_marker("marker-end").unwrap();
        assert_eq!(marker.attribute("refX"), Some("10"));
        assert_eq!(marker.attribute("overflow"), Some("visible"));
        if let Some(start) = find_marker("marker-start") {
            assert_eq!(start.attribute("refX"), Some("10"));
            assert_eq!(start.attribute("orient"), Some("auto-start-reverse"));
            assert_eq!(start.attribute("overflow"), Some("visible"));
        }
        let path = BezPath::from_svg(edge.attribute("d").unwrap()).unwrap();
        let tip = path.segments().last().unwrap().end();
        let left = doc
            .descendants()
            .filter(|node| {
                node.has_tag_name("rect")
                    && node
                        .ancestors()
                        .any(|owner| owner.attribute("data-scene-role") == Some("node"))
            })
            .map(|rect| numeric(rect, "x"))
            .filter(|&x| x >= tip.x)
            .min_by(f64::total_cmp)
            .unwrap();
        let width = numeric(marker, "markerWidth");
        let glyph = marker.first_element_child().unwrap();
        let radius =
            width.min(numeric(marker, "markerHeight")) * numeric(glyph, "stroke-width") / 20.0;
        assert!((2.0 * radius - numeric(edge, "stroke-width")).abs() < 1e-6);
        assert!(
            (left - tip.x - radius).abs() < 1e-6,
            "{left} {tip:?} {radius}"
        );
        marker_widths.push(width);
    }
    assert_eq!(marker_widths.len(), 2);
    assert!(marker_widths[1] > marker_widths[0], "{marker_widths:?}");
}

#[cfg(all(
    feature = "diagram-flowchart",
    feature = "layout-shoal",
    feature = "native-compact"
))]
#[test]
fn shoal_compact_checks_uax14_rows_against_borrowed_text() {
    use merman_render::svg::{SvgGeneration, SvgOutputProfile};

    let render = |label: &str| {
        let parsed = parse(&format!(
            "---\nconfig: {{layout: shoal, look: classic, htmlLabels: false, flowchart: {{curve: linear, wrappingWidth: 44}}}}\n---\n\
             flowchart TB\nA[{label}]\n"
        ));
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        family::prepare(&parsed, &LayoutOptions::default(), session)
            .unwrap()
            .render_svg_for_target(
                &Default::default(),
                &Default::default(),
                None,
                SvgGeneration::Full,
                SvgOutputProfile::NativeCompact,
            )
    };
    let svg = render("a b c d e f g").unwrap();
    let document = roxmltree::Document::parse(svg.svg()).unwrap();
    let rows: Vec<_> = document
        .descendants()
        .filter(|node| node.has_tag_name("text"))
        .filter_map(|node| node.text())
        .collect();
    assert_eq!(rows, ["a b c", "d e f g"]);

    assert!(matches!(
        render("甲 乙丙丁"),
        Err(Error::UnsupportedSvgOutputProfile {
            profile: SvgOutputProfile::NativeCompact,
            reason: "flowchart-literal-label",
        })
    ));
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn shoal_reserves_parallel_contacts_on_crossed_and_width_turned_faces() {
    use merman_render::{LayoutAdaptation, model::FlowchartLayout};

    let source = |diagram: &str, html_labels| {
        format!(
            "---\nconfig:\n  layout: shoal\n  htmlLabels: {html_labels}\n  flowchart:\n    minNodeWidth: 0\n---\n{diagram}"
        )
    };
    let session = || RenderEnvironment::deterministic().begin_session().unwrap();
    let solve = |diagram: &str, html_labels, options: LayoutOptions| -> FlowchartLayout {
        let parsed = parse(&source(diagram, html_labels));
        let artifact = family::prepare_layout(&parsed, &options, session()).unwrap();
        serde_json::from_value(
            artifact.layout_geometry_json().unwrap()["layout"]["FlowchartV2"].clone(),
        )
        .unwrap()
    };
    let bundle = "A --> B\n".repeat(8);
    let prefix = "flowchart TB\nsubgraph G\ndirection LR\n";
    let suffix = "end\nOutside --> A\n";
    let parallel = |invisible: usize| {
        let relations = "A ~~~ B\n".repeat(invisible);
        let follower = invisible + 1;
        format!(
            "{prefix}A --> B\n{relations}A follower@-->|Ready| B\n{suffix}\
             linkStyle 0 opacity:0\nlinkStyle {follower} stroke:#2563eb\n"
        )
    };
    let control = parallel(0);
    let constrained = parallel(6);
    let original = solve(&control, false, LayoutOptions::default());
    let contacts = |layout: &FlowchartLayout, index: usize| {
        let edge = &layout.edges[index];
        [
            (&edge.from, edge.points.first().unwrap()),
            (&edge.to, edge.points.last().unwrap()),
        ]
        .map(|(id, point)| {
            let node = layout.nodes.iter().find(|node| &node.id == id).unwrap();
            (point.x - node.x, point.y - node.y)
        })
    };
    for html_labels in [false, true] {
        let html_control = html_labels.then(|| solve(&control, true, LayoutOptions::default()));
        let expected = html_control.as_ref().unwrap_or(&original);
        let parsed = parse(&source(&constrained, html_labels));
        let artifact = family::prepare(&parsed, &LayoutOptions::default(), session()).unwrap();
        let layout: FlowchartLayout = serde_json::from_value(
            artifact.layout_geometry_json().unwrap()["layout"]["FlowchartV2"].clone(),
        )
        .unwrap();
        let ids: Vec<_> = layout.edges.iter().map(|edge| edge.id.as_str()).collect();
        assert_eq!(ids, ["L_A_B_0", "follower", "L_Outside_A_0"]);
        assert!(layout.edges[1].label.is_some());
        for index in 0..2 {
            for ((x, y), (expected_x, expected_y)) in contacts(&layout, index)
                .into_iter()
                .zip(contacts(expected, index))
            {
                assert!((x - expected_x).abs() < 1e-6 && (y - expected_y).abs() < 1e-6);
            }
        }
        assert_ne!(contacts(&layout, 0), contacts(&layout, 1));

        let svg = artifact
            .render_svg(&Default::default(), &Default::default())
            .unwrap();
        let document = roxmltree::Document::parse(svg.svg()).unwrap();
        let paths: Vec<_> = document
            .descendants()
            .filter(|node| node.has_tag_name("path") && node.attribute("data-edge") == Some("true"))
            .collect();
        assert_eq!(paths.len(), ids.len());
        let path = paths
            .iter()
            .find(|path| path.attribute("data-id") == Some("follower"))
            .unwrap();
        assert!(path.attribute("id").unwrap().ends_with("-edge-7"));
        assert!(path.attribute("style").unwrap().contains("stroke:#2563eb"));
        let marker = path
            .attribute("marker-end")
            .and_then(|marker| marker.strip_prefix("url(#"))
            .and_then(|marker| marker.strip_suffix(')'))
            .unwrap();
        assert!(document.descendants().any(|node| {
            node.has_tag_name("marker")
                && node.attribute("id") == Some(marker)
                && node.children().any(|path| {
                    path.attribute("fill")
                        .is_some_and(|color| color.eq_ignore_ascii_case("#2563eb"))
                })
        }));
        assert!(
            document
                .descendants()
                .any(|node| node.text() == Some("Ready"))
        );
    }
    let crossed = solve(
        &format!("{prefix}{bundle}{suffix}"),
        false,
        LayoutOptions::default(),
    );
    let turned = solve(
        &format!("flowchart LR\n{bundle}B --> C --> D --> E --> F"),
        false,
        LayoutOptions::default()
            .with_adaptation(LayoutAdaptation::FitWidth)
            .with_container_size(130.0, 800.0),
    );
    let width = |layout: &FlowchartLayout| {
        layout
            .nodes
            .iter()
            .find(|node| node.id == "A")
            .unwrap()
            .width
    };
    for (case, layout) in [("crossed", crossed), ("turned", turned)] {
        assert!(
            width(&layout) > width(&original) + 20.0,
            "{case}: {} vs {}",
            width(&layout),
            width(&original)
        );
        let mut contacts = layout
            .edges
            .iter()
            .filter(|edge| edge.from == "A" && edge.to == "B")
            .map(|edge| &edge.points[0])
            .collect::<Vec<_>>();
        assert_eq!(contacts.len(), 8);
        assert!(
            contacts.iter().all(|point| point.y == contacts[0].y),
            "{case}: {contacts:?}"
        );
        contacts.sort_by(|a, b| a.x.total_cmp(&b.x));
        assert!(
            contacts.windows(2).all(|pair| pair[1].x - pair[0].x >= 2.5),
            "{case}: {contacts:?}"
        );
    }
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn shoal_fork_join_follows_the_inherited_direction_in_natural_layout() {
    let source = "---\nconfig: {layout: shoal, htmlLabels: false}\n---\n\
                  flowchart TB\nsubgraph S [Scope]\n  direction LR\n  F@{shape: fork}\n  F --> A\n  F --> B\nend\nX --> F\n";
    let (layout, _) = render(source, "FlowchartV2");
    let scope = &layout.clusters[0];
    assert_eq!(scope.requested_dir.as_deref(), Some("LR"));
    assert_eq!(scope.effective_dir, "TB");
    let fork = layout.nodes.iter().find(|node| node.id == "F").unwrap();
    assert!(fork.width > fork.height, "{fork:?}");
    let contacts: Vec<_> = layout
        .edges
        .iter()
        .filter(|edge| edge.from == "F")
        .map(|edge| edge.points.first().unwrap())
        .collect();
    assert_eq!(contacts.len(), 2);
    assert!(contacts.iter().all(|contact| contact.y > fork.y));
    assert!((contacts[0].x - contacts[1].x).abs() >= 8.0 - 1e-6);
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn shoal_prepares_native_rectangle_radii_before_growing_parallel_faces() {
    use merman_render::model::FlowchartLayout;
    use merman_render::theme::NativeTheme;
    use merman_theme_contract::v2::ThemeCompiler;

    let theme = ThemeCompiler::new()
        .compile_json(
            br#"{"schema_version":2,"extends":"monograph","form":{"radius":24}}"#,
            None,
        )
        .unwrap();
    let config = "---\nconfig:\n  layout: shoal\n  look: classic\n  htmlLabels: false\n  themeVariables:\n    radius: 0\n  flowchart:\n    curve: linear\n---\n";
    let prepare = |source: &str| {
        let parsed = parse(source);
        let session = RenderEnvironment::deterministic()
            .begin_session_with_native_theme(NativeTheme::new(theme.clone()))
            .unwrap();
        let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
        let layout: FlowchartLayout = serde_json::from_value(
            artifact.layout_json().unwrap()["layout"]["FlowchartV2"].clone(),
        )
        .unwrap();
        let svg = artifact
            .render_svg(&Default::default(), &Default::default())
            .unwrap();
        (layout, svg.svg().to_owned())
    };
    let single = format!("{config}flowchart LR\nA(Plan) --- B(Ship)");
    let parallel = format!("{single}\n{}", "A --- B\n".repeat(5));
    let (single, _) = prepare(&single);
    let (layout, svg) = prepare(&parallel);
    let document = roxmltree::Document::parse(&svg).unwrap();
    assert_eq!(layout.edges.len(), 6);
    let demand = 5.0 * merman_layout_shoal::Spacing::default().min_port_pitch;
    for id in ["A", "B"] {
        let initial = single.nodes.iter().find(|node| node.id == id).unwrap();
        let grown = layout.nodes.iter().find(|node| node.id == id).unwrap();
        assert!(
            grown.height > initial.height,
            "{id}: {initial:?} -> {grown:?}"
        );
        let frame = document
            .descendants()
            .find(|node| {
                node.attribute("data-et") == Some("node") && node.attribute("data-id") == Some(id)
            })
            .and_then(|node| node.children().find(|child| child.has_tag_name("rect")))
            .unwrap();
        assert_eq!(frame.attribute("rx"), Some("24"));
        assert_eq!(frame.attribute("ry"), Some("24"));
        assert!(grown.height >= 2.0 * 24.0 + demand - 1e-6, "{grown:?}");
        let usable_half_span = grown.height / 2.0 - 24.0;
        let mut contacts = layout.edges.iter().map(|edge| {
            if id == "A" {
                edge.points.first().unwrap()
            } else {
                edge.points.last().unwrap()
            }
        });
        assert!(
            contacts.all(|port| (port.y - grown.y).abs() <= usable_half_span + 1e-6),
            "{id}: {grown:?}"
        );
    }
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn shoal_preview_reuses_semantic_node_order_after_an_edit() {
    use merman_render::ShoalLayoutFrame;
    use std::sync::Arc;

    let render = |diagram: &str, options: LayoutOptions| {
        let parsed = parse(&format!("---\nconfig:\n  layout: shoal\n---\n{diagram}"));
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let artifact = family::prepare(&parsed, &options, session).unwrap();
        let json = artifact.layout_json().unwrap().to_string();
        let svg = artifact
            .render_svg(&Default::default(), &Default::default())
            .unwrap();
        (svg, json)
    };
    let first = "flowchart TB\nA --> C\nA --> B";
    let (plain, plain_json) = render(first, LayoutOptions::default());
    let (captured, captured_json) = render(
        first,
        LayoutOptions::default().with_shoal_layout_frame(None),
    );
    assert!(plain.shoal_layout_frame().is_none());
    assert_eq!(plain.svg(), captured.svg());
    assert_eq!(plain_json, captured_json);
    let frame = captured.shoal_layout_frame().unwrap();
    let bytes = serde_json::to_vec(frame.as_ref()).unwrap();
    let frame: ShoalLayoutFrame = serde_json::from_slice(&bytes).unwrap();
    let nodes = |frame: &ShoalLayoutFrame| serde_json::to_value(frame).unwrap()["nodes"].clone();
    let edited = "flowchart TB\nA --> B[Relabeled]\nA --> C\nA --> D[New]";
    let (stateless, _) = render(
        edited,
        LayoutOptions::default().with_shoal_layout_frame(None),
    );
    let (stabilized, _) = render(
        edited,
        LayoutOptions::default().with_shoal_layout_frame(Some(Arc::new(frame.clone()))),
    );
    let before = nodes(&frame);
    let after = nodes(stabilized.shoal_layout_frame().unwrap().as_ref());
    let stateless = nodes(stateless.shoal_layout_frame().unwrap().as_ref());
    let cross_key = |frame: &serde_json::Value, id: &str| frame[id]["cross_key"].as_f64().unwrap();
    assert_eq!(before["A"]["rank"], 0);
    assert_eq!(before["B"]["rank"], 1);
    assert_eq!(after["D"]["rank"], 1);
    assert!(cross_key(&before, "C") < cross_key(&before, "B"));
    assert!(cross_key(&stateless, "B") < cross_key(&stateless, "C"));
    assert!(cross_key(&after, "C") < cross_key(&after, "B"));
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn shoal_preview_tracks_constraint_edits_in_flat_components() {
    use merman_render::ShoalLayoutFrame;
    use std::sync::Arc;

    let solve = |body: &str, previous: Option<Arc<ShoalLayoutFrame>>| {
        let parsed = parse(&format!(
            "---\nconfig: {{layout: shoal, htmlLabels: false}}\n---\nflowchart TB\n{body}"
        ));
        let options = LayoutOptions::default().with_shoal_layout_frame(previous);
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let artifact = family::prepare(&parsed, &options, session).unwrap();
        let layout = artifact.layout_geometry_json().unwrap()["layout"]["FlowchartV2"].clone();
        let frame = artifact
            .render_svg(&Default::default(), &Default::default())
            .unwrap()
            .shoal_layout_frame()
            .unwrap();
        (layout, frame)
    };
    let (_, mut previous) = solve("A ~~~ B\nB --> C\nX --> Y", None);
    for (relations, joined, count) in [
        ("A ~~~~ B", true, 2),
        ("A ~~~~ B\nA ~~~~ B", true, 2),
        ("A ~~~~ B", true, 2),
        ("A --> B", true, 3),
        ("A", false, 2),
        ("A ~~~ B", true, 2),
    ] {
        let saved = serde_json::to_value(previous.as_ref()).unwrap();
        let reloaded = Arc::new(serde_json::from_value(saved.clone()).unwrap());
        let body = format!("X --> Y\n{relations}\nB --> C");
        let (retained, next) = solve(&body, Some(previous));
        let (fresh, fresh_frame) = solve(&body, Some(reloaded));
        assert_eq!(retained, fresh, "{relations}");
        assert_eq!(next, fresh_frame, "{relations}");
        assert_eq!(retained["edges"].as_array().unwrap().len(), count);
        let current = serde_json::to_value(next.as_ref()).unwrap();
        let a = &current["nodes"]["A"]["position"];
        let b = &current["nodes"]["B"]["position"];
        assert!(a["component"].is_array() && b["component"].is_array());
        assert_eq!(a["component"] == b["component"], joined, "{relations}");
        assert_ne!(
            a["incident_signature"], saved["nodes"]["A"]["position"]["incident_signature"],
            "{relations}"
        );
        assert_eq!(
            current["nodes"]["X"]["position"],
            saved["nodes"]["X"]["position"]
        );
        previous = next;
    }
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn shoal_fit_width_keeps_rank_only_spans_when_the_graph_turns() {
    use merman_render::{LayoutAdaptation, model::FlowchartLayout};

    let parsed = parse(
        "---\nconfig: {layout: shoal, htmlLabels: false}\n---\n\
         flowchart LR\nA ~~~~ B\nB --> C --> D\n",
    );
    let options = LayoutOptions::default()
        .with_adaptation(LayoutAdaptation::FitWidth)
        .with_container_size(190.0, 800.0);
    let solve = |options: &LayoutOptions| {
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let artifact = family::prepare(&parsed, options, session).unwrap();
        assert!(!artifact.layout_adaptation().unwrap().overflowed());
        let layout = artifact.layout_geometry_json().unwrap()["layout"]["FlowchartV2"].clone();
        let svg = artifact
            .render_svg(&Default::default(), &Default::default())
            .unwrap();
        (layout, svg.shoal_layout_frame().unwrap())
    };
    let (initial, frame) = solve(&options.clone().with_shoal_layout_frame(None));
    let (replayed, _) = solve(&options.with_shoal_layout_frame(Some(frame)));
    assert_eq!(initial, replayed);
    let layout: FlowchartLayout = serde_json::from_value(replayed).unwrap();
    let node = |id| layout.nodes.iter().find(|node| node.id == id).unwrap();
    let [a, b, c, d] = ["A", "B", "C", "D"].map(node);
    assert!(a.y < b.y && b.y < c.y && c.y < d.y);
    assert!(b.y - a.y > d.y - c.y);
    let ids: Vec<_> = layout.edges.iter().map(|edge| edge.id.as_str()).collect();
    assert_eq!(ids, ["L_B_C_0", "L_C_D_0"]);
    assert!(layout.edges.iter().all(|edge| edge.points.len() >= 2));
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn shoal_preview_uses_local_ranks_and_discards_hints_after_a_parent_or_direction_change() {
    let render = |group, direction, declarations, options| {
        let source = format!(
            "---\nconfig:\n  layout: shoal\n---\nflowchart TB\nsubgraph {group}\n  direction {direction}\n{declarations}\nend"
        );
        let parsed = parse(&source);
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        family::prepare(&parsed, options, session)
            .unwrap()
            .render_svg(&Default::default(), &Default::default())
            .unwrap()
    };
    let capture = LayoutOptions::default().with_shoal_layout_frame(None);
    let previous = render("G", "LR", "  A --> C\n  A --> B", &capture)
        .shoal_layout_frame()
        .unwrap();
    let measured = serde_json::to_value(previous.as_ref()).unwrap();
    let parent = measured["nodes"]["B"]["parent"].as_u64().unwrap() as usize;
    assert_eq!(measured["groups"][parent], "G");
    assert_eq!(measured["nodes"]["B"]["rank"], 1);
    assert_eq!(measured["nodes"]["B"]["direction"], "right");
    let reuse = LayoutOptions::default().with_shoal_layout_frame(Some(previous));
    for (group, direction) in [("H", "LR"), ("G", "RL")] {
        let edited = "  A --> B[Relabeled]\n  A --> C\n  A --> D[New]";
        let stateless = render(group, direction, edited, &capture);
        let hinted = render(group, direction, edited, &reuse);
        assert_eq!(hinted.svg(), stateless.svg());
        assert_eq!(hinted.shoal_layout_frame(), stateless.shoal_layout_frame());
    }
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn shoal_paints_the_routes_and_anchors_of_each_visible_occurrence() {
    use base64::Engine as _;
    use merman_render::model::{FlowchartLayout, LayoutPoint};
    use merman_render::svg::{SvgDebugOptions, SvgRenderOptions};

    let parsed = parse(
        "---\nconfig:\n  layout: shoal\n  htmlLabels: false\n---\nflowchart LR\nX((Circle)) L_A_B_0@-->|first| Y{Diamond}\nA -->|second| B\nlinkStyle 0 stroke:#ef4444\nlinkStyle 1 stroke:#2563eb",
    );
    let prepare = || {
        family::prepare(
            &parsed,
            &LayoutOptions::default(),
            RenderEnvironment::deterministic().begin_session().unwrap(),
        )
        .unwrap()
    };
    let artifact = prepare();
    let raw: FlowchartLayout =
        serde_json::from_value(artifact.layout_json().unwrap()["layout"]["FlowchartV2"].clone())
            .unwrap();
    let geometry = prepare().edge_geometry_json().unwrap();
    let svg = artifact
        .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
        .unwrap();
    let document = roxmltree::Document::parse(svg.svg()).unwrap();
    let paths: Vec<_> = document
        .descendants()
        .filter(|node| node.has_tag_name("path") && node.attribute("data-edge") == Some("true"))
        .collect();
    assert_eq!((geometry.len(), raw.edges.len(), paths.len()), (2, 2, 2));
    assert_ne!(paths[0].attribute("id"), paths[1].attribute("id"));
    for (i, (text, stroke)) in [("first", "#ef4444"), ("second", "#2563eb")]
        .into_iter()
        .enumerate()
    {
        let edge = &raw.edges[i];
        let painted = &geometry[i];
        assert_eq!(edge.id, "L_A_B_0");
        assert_eq!(painted.id, edge.id);
        let path = paths
            .iter()
            .find(|path| path.attribute("style").unwrap_or_default().contains(stroke))
            .unwrap();
        assert_eq!(path.attribute("data-id"), Some(edge.id.as_str()));
        assert!(path.attribute("marker-end").is_some());
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(path.attribute("data-points").unwrap())
            .unwrap();
        let svg_points: Vec<LayoutPoint> = serde_json::from_slice(&bytes).unwrap();
        let points = painted.points.as_deref().unwrap();
        assert_eq!(svg_points.len(), points.len());
        for (point, svg_point) in points.iter().zip(svg_points) {
            assert!((point.x - svg_point.x).abs() < 1e-6 && (point.y - svg_point.y).abs() < 1e-6);
        }
        let src = raw.nodes.iter().find(|node| node.id == edge.from).unwrap();
        let dst = raw.nodes.iter().find(|node| node.id == edge.to).unwrap();
        assert!((edge.points[0].x - (src.x + src.width / 2.0)).abs() < 1e-6);
        assert!((edge.points.last().unwrap().x - (dst.x - dst.width / 2.0)).abs() < 1e-6);
        assert!(points.first().unwrap().x > src.x && points.last().unwrap().x < dst.x);
        let label = edge.label.as_ref().unwrap();
        let position = painted.label_position.as_ref().unwrap();
        assert!((position.x - label.x).abs() < 1e-6 && (position.y - label.y).abs() < 1e-6);
        let painted_label = document
            .descendants()
            .find(|node| node.is_text() && node.text() == Some(text))
            .unwrap();
        let group = painted_label
            .ancestors()
            .find(|node| node.attribute("class") == Some("edgeLabel"))
            .unwrap();
        let transform = group
            .attribute("transform")
            .unwrap()
            .strip_prefix("translate(")
            .unwrap()
            .strip_suffix(')')
            .unwrap();
        let (x, y) = transform.split_once(',').unwrap();
        assert!(
            (x.trim().parse::<f64>().unwrap() - label.x).abs() < 1e-4
                && (y.trim().parse::<f64>().unwrap() - label.y).abs() < 1e-4
        );
    }
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn shoal_keeps_the_shaft_aligned_through_the_arrowhead() {
    use kurbo::{BezPath, ParamCurve, ParamCurveArclen, Point};

    fn along(path: &BezPath, mut distance: f64) -> Point {
        for segment in path.segments() {
            let length = segment.arclen(1e-5);
            if distance <= length {
                return segment.eval(segment.inv_arclen(distance, 1e-5));
            }
            distance -= length;
        }
        panic!("expected a shaft at least one marker long");
    }

    for direction in ["TD", "BT", "LR", "RL"] {
        for curve in ["basis", "rounded", "linear", "stepAfter"] {
            let parsed = parse(&format!(
                "---\nconfig:\n  layout: shoal\n  look: neo\n  flowchart:\n    curve: {curve}\n---\nflowchart {direction}\nA([Start]) <-->|first| B[Review]\nA <--> C{{Decision}}\nB <--> Z([Publish])\nC <--> Z"
            ));
            let artifact = family::prepare(
                &parsed,
                &LayoutOptions::default(),
                RenderEnvironment::deterministic().begin_session().unwrap(),
            )
            .unwrap();
            let svg = artifact
                .render_svg(&Default::default(), &Default::default())
                .unwrap();
            let document = roxmltree::Document::parse(svg.svg()).unwrap();
            let paths: Vec<_> = document
                .descendants()
                .filter(|n| n.attribute("data-et") == Some("edge"))
                .collect();
            assert_eq!(paths.len(), 4);
            for edge in paths {
                let path = BezPath::from_svg(edge.attribute("d").unwrap()).unwrap();
                for (attr, path) in [
                    ("marker-end", path.reverse_subpaths()),
                    ("marker-start", path),
                ] {
                    let id = edge
                        .attribute(attr)
                        .unwrap()
                        .strip_prefix("url(#")
                        .unwrap()
                        .strip_suffix(')')
                        .unwrap();
                    let marker = document
                        .descendants()
                        .find(|n| n.attribute("id") == Some(id))
                        .unwrap();
                    let depth: f64 = marker.attribute("markerWidth").unwrap().parse().unwrap();
                    let tip = along(&path, 0.0);
                    let axis = (along(&path, 0.1) - tip).normalize();
                    let shaft = along(&path, depth) - tip;
                    assert!(
                        axis.dot(shaft) > 0.0 && axis.cross(shaft).abs() < 0.02,
                        "{direction} {curve} {attr} {}: shaft {shaft:?} diverges from marker axis {axis:?}",
                        edge.attribute("data-id").unwrap()
                    );
                }
            }
        }
    }
}

#[cfg(feature = "rough-svg")]
#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn hand_drawn_shoal_preserves_both_shafts_and_their_interior_strokes() {
    use base64::Engine as _;
    use kurbo::{BezPath, ParamCurve, Point};
    use merman_render::model::LayoutPoint;

    let parsed = parse(
        "---\nconfig:\n  layout: shoal\n  look: handDrawn\n  handDrawnSeed: 42\n  flowchart:\n    rankSpacing: 160\n---\nflowchart LR\nA <--> B",
    );
    let prepare = || {
        family::prepare(
            &parsed,
            &LayoutOptions::default(),
            RenderEnvironment::deterministic().begin_session().unwrap(),
        )
        .unwrap()
    };
    let query = prepare().edge_geometry_json().unwrap();
    let svg = prepare()
        .render_svg(&Default::default(), &Default::default())
        .unwrap();
    let doc = roxmltree::Document::parse(svg.svg()).unwrap();
    let edge = doc
        .descendants()
        .find(|node| node.attribute("data-et") == Some("edge"))
        .unwrap();
    assert_eq!(edge.attribute("data-look"), Some("handDrawn"));
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(edge.attribute("data-points").unwrap())
        .unwrap();
    let contacts: Vec<LayoutPoint> = serde_json::from_slice(&bytes).unwrap();
    let points = query[0].points.as_ref().unwrap();
    assert_eq!(contacts.len(), points.len());
    for (svg, query) in contacts.iter().zip(points) {
        assert!((svg.x - query.x).abs() < 1e-6 && (svg.y - query.y).abs() < 1e-6);
    }

    let ink = BezPath::from_svg(edge.attribute("d").unwrap()).unwrap();
    let strokes: Vec<_> = ink.segments().collect();
    assert_eq!(ink.subpaths().count(), strokes.len());
    assert!(strokes.len() >= 6 && strokes.len().is_multiple_of(2));
    let source = points.first().unwrap();
    let target = points.last().unwrap();
    let marker_width = |attribute| {
        let url = edge.attribute(attribute).unwrap();
        let id = url
            .strip_prefix("url(#")
            .unwrap()
            .strip_suffix(')')
            .unwrap();
        doc.descendants()
            .find(|node| node.attribute("id") == Some(id))
            .unwrap()
            .attribute("markerWidth")
            .unwrap()
            .parse::<f64>()
            .unwrap()
    };
    for pass in [0, 1] {
        let segments: Vec<_> = strokes.iter().skip(pass).step_by(2).collect();
        assert!(
            segments
                .windows(2)
                .all(|pair| pair[0].end() == pair[1].start())
        );
        let first = segments[0];
        let last = segments.last().unwrap();
        assert!(first.start().distance(Point::new(source.x + 4., source.y)) < 1e-6);
        assert!(last.end().distance(Point::new(target.x - 4., target.y)) < 1e-6);
        for (shaft, depth) in [
            (first, marker_width("marker-start")),
            (*last, marker_width("marker-end")),
        ] {
            assert!(shaft.end().x - shaft.start().x >= depth);
            for sample in [0., 0.25, 0.5, 0.75, 1.] {
                assert!((shaft.eval(sample).y - source.y).abs() < 1e-6);
            }
        }
        assert!(
            segments
                .iter()
                .any(|segment| (segment.eval(0.5).y - source.y).abs() > 1e-6)
        );
    }
    let (passes, _) = strokes.as_chunks::<2>();
    assert!(
        passes
            .iter()
            .any(|pair| (pair[0].eval(0.5).y - pair[1].eval(0.5).y).abs() > 1e-6)
    );
}

#[cfg(feature = "rough-svg")]
#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn hand_drawn_shoal_paints_every_audit_shape_and_cylinder_variant() {
    let (_, svg) = render(
        r#"---
config:
  layout: shoal
  look: handDrawn
  handDrawnSeed: 7
---
flowchart LR
  A([Stadium]) --> B{Diamond}
  B --> C[(Cylinder)]
  B --> D{{Hexagon}}
  C --> E[/Parallelogram/]
  D --> F[[Subroutine]]
  E --> G(((Double Circle)))
  F --> G
  G --> H@{ shape: h-cyl, label: "Horizontal cylinder" }
  G --> I@{ shape: lin-cyl, label: "Lined cylinder" }
  style I fill:#ABCDEF,stroke:#123456,stroke-width:2px,stroke-dasharray:5 3
"#,
        "FlowchartV2",
    );
    let document = roxmltree::Document::parse(&svg).unwrap();
    for id in ["A", "B", "C", "D", "E", "F", "G", "H", "I"] {
        let node = document
            .descendants()
            .find(|node| {
                node.attribute("data-et") == Some("node") && node.attribute("data-id") == Some(id)
            })
            .unwrap();
        assert!(
            node.attribute("class")
                .unwrap()
                .split_whitespace()
                .any(|class| class == "rough-node")
        );
        let paths: Vec<_> = node
            .descendants()
            .filter(|child| {
                child.has_tag_name("path") && !child.ancestors().any(|n| n.has_tag_name("defs"))
            })
            .collect();
        assert!(!paths.is_empty(), "missing shape geometry for {id}");
        for path in &paths {
            for property in ["fill", "stroke"] {
                assert!(
                    path.attribute(property)
                        .is_some_and(|value| !value.is_empty()),
                    "shape {id} lacks explicit {property} on a hand-drawn path"
                );
            }
        }
        if ["C", "H", "I"].contains(&id) {
            let backing = paths
                .iter()
                .find(|path| path.attribute("class") == Some("merman-rough-backing"))
                .expect("cylinder backing");
            let clip = node
                .descendants()
                .find(|child| child.has_tag_name("clipPath"))
                .expect("cylinder fill clip");
            let clip_url = format!("url(#{})", clip.attribute("id").unwrap());
            assert!(backing.attribute("clip-path").is_none());
            assert_eq!(
                clip.first_element_child().unwrap().attribute("d"),
                backing.attribute("d"),
                "cylinder {id} should clip its hatch to the backing silhouette"
            );
            assert!(paths.iter().any(|path| {
                path.attribute("clip-path") == Some(clip_url.as_str())
                    && path.attribute("fill") == Some("none")
            }));
        }
        if id == "I" {
            assert!(paths.iter().any(|path| path.attribute("class")
                == Some("merman-rough-backing")
                && path.attribute("fill") == Some("#ABCDEF")));
            assert!(paths.iter().any(|path| {
                path.attribute("stroke") == Some("#123456")
                    && path.attribute("stroke-width") == Some("2")
                    && path.attribute("stroke-dasharray") == Some("5 3")
            }));
        }
    }
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn shoal_paints_labeled_self_loops_and_the_semantic_return_edge() {
    use kurbo::{BezPath, ParamCurve, Rect, Shape};
    use merman_render::model::FlowchartLayout;

    let parsed = parse(concat!(
        "---\nconfig:\n  layout: shoal\n---\n",
        include_str!("fixtures/shoal-cycle-loops.mmd")
    ));
    let artifact = family::prepare(
        &parsed,
        &LayoutOptions::default(),
        RenderEnvironment::deterministic().begin_session().unwrap(),
    )
    .unwrap();
    let geometry: FlowchartLayout =
        serde_json::from_value(artifact.layout_json().unwrap()["layout"]["FlowchartV2"].clone())
            .unwrap();
    let svg = artifact
        .render_svg(&Default::default(), &Default::default())
        .unwrap();
    let doc = roxmltree::Document::parse(svg.svg()).unwrap();
    let mut loops = Vec::new();
    let mut saw_return = false;
    for edge in &geometry.edges {
        let path = doc
            .descendants()
            .find(|n| {
                n.attribute("data-et") == Some("edge")
                    && n.attribute("data-id") == Some(edge.id.as_str())
            })
            .unwrap();
        assert!(
            path.attribute("marker-start").is_none() && path.attribute("marker-end").is_some(),
            "{}",
            edge.id
        );
        assert!(edge.label.is_some());
        if edge.from == edge.to {
            let node = geometry.nodes.iter().find(|n| n.id == edge.from).unwrap();
            let body = Rect::from_center_size((node.x, node.y), (node.width, node.height));
            let d = path.attribute("d").unwrap();
            let bounds = BezPath::from_svg(d).unwrap().bounding_box();
            assert!(
                !body.contains_rect(bounds),
                "{}: self-loop stays inside its node",
                edge.id
            );
            loops.push(d);
        } else if edge.from == "check" && edge.to == "receive" {
            let curve = BezPath::from_svg(path.attribute("d").unwrap()).unwrap();
            let first = curve.segments().next().unwrap().start();
            let last = curve.segments().last().unwrap().end();
            let source = geometry.nodes.iter().find(|n| n.id == edge.from).unwrap();
            let target = geometry.nodes.iter().find(|n| n.id == edge.to).unwrap();
            let at_source = kurbo::Point::new(source.x, source.y);
            let at_target = kurbo::Point::new(target.x, target.y);
            assert!(
                first.distance(at_source) < first.distance(at_target)
                    && last.distance(at_target) < last.distance(at_source),
                "{}: painted shaft lost semantic direction",
                edge.id
            );
            saw_return = true;
        }
    }
    assert!(saw_return);
    assert_eq!(loops.len(), 2);
    assert_ne!(
        loops[0], loops[1],
        "repeated loops require distinct visible paths"
    );
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn graph_curve_and_edge_overrides_reach_the_solver_and_painter() {
    use kurbo::BezPath;
    use merman_render::model::FlowchartLayout;

    let source = "---\nconfig:\n  layout: shoal\n  flowchart:\n    curve: linear\n---\nflowchart TD\nA bend@-->|Rounded| B\nA line@-->|Linear| B\nlinkStyle default interpolate rounded\nline@{ curve: linear }";
    let parsed = parse(source);
    let artifact = family::prepare(
        &parsed,
        &LayoutOptions::default(),
        RenderEnvironment::deterministic().begin_session().unwrap(),
    )
    .unwrap();
    let layout: FlowchartLayout =
        serde_json::from_value(artifact.layout_json().unwrap()["layout"]["FlowchartV2"].clone())
            .unwrap();
    assert_eq!(layout.edges.len(), 2);
    for edge in &layout.edges {
        assert!(
            edge.points
                .windows(2)
                .all(|p| p[0].x == p[1].x || p[0].y == p[1].y),
            "{}: graph default requests orthogonal route points",
            edge.id
        );
    }
    let svg = artifact
        .render_svg(&Default::default(), &Default::default())
        .unwrap();
    let doc = roxmltree::Document::parse(svg.svg()).unwrap();
    let path = |id: &str| {
        let edge = doc
            .descendants()
            .find(|n| n.attribute("data-et") == Some("edge") && n.attribute("data-id") == Some(id))
            .unwrap();
        BezPath::from_svg(edge.attribute("d").unwrap()).unwrap()
    };
    assert!(
        path("bend")
            .segments()
            .any(|s| !matches!(s, kurbo::PathSeg::Line(_))),
        "rounded parallel lane must bend"
    );
    assert!(
        path("line")
            .segments()
            .all(|s| matches!(s, kurbo::PathSeg::Line(_))),
        "the individual edge requested a polyline"
    );
}

#[cfg(feature = "layout-shoal")]
fn render(source: &str, variant: &str) -> (merman_render::model::FlowchartLayout, String) {
    let parsed = parse(source);
    let artifact = family::prepare(
        &parsed,
        &LayoutOptions::default(),
        RenderEnvironment::deterministic().begin_session().unwrap(),
    )
    .unwrap();
    let layout =
        serde_json::from_value(artifact.layout_json().unwrap()["layout"][variant].clone()).unwrap();
    let svg = artifact
        .render_svg(&Default::default(), &Default::default())
        .unwrap();
    assert_eq!(
        svg.required_capabilities(),
        &[RenderCapability::LayoutShoal]
    );
    (layout, svg.svg().to_owned())
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn shoal_docks_both_labeled_decision_branches_on_their_side_vertices() {
    let (layout, svg) = render(
        "---\nconfig:\n  layout: shoal\n  look: neo\n  htmlLabels: false\n  flowchart:\n    curve: rounded\n---\nflowchart TB\nA[Start] --> B{Condition?}\nB yes@-->|Yes| C[Approve]\nB no@-->|No| D[Reject]",
        "FlowchartV2",
    );
    assert_docked_decision_branches(&layout, &svg);
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn shoal_docks_labeled_branches_on_the_native_wide_diamond() {
    use merman_render::model::FlowchartLayout;
    use merman_render::theme::NativeTheme;
    use merman_theme_contract::v2::ThemeCompiler;

    let parsed = parse(
        "---\nconfig:\n  layout: shoal\n  htmlLabels: false\n  flowchart:\n    curve: rounded\n---\nflowchart TB\nA[Start] --> B{Condition?}\nB yes@-->|Yes| C[Execute]\nB no@-->|No| D[End]",
    );
    let theme = ThemeCompiler::new()
        .compile_json(br#"{"schema_version":2,"extends":"paper"}"#, None)
        .unwrap();
    let session = RenderEnvironment::deterministic()
        .begin_session_with_native_theme(NativeTheme::new(theme))
        .unwrap();
    let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
    let snapshot = artifact.layout_json().unwrap();
    let layout: FlowchartLayout =
        serde_json::from_value(snapshot["layout"]["FlowchartV2"].clone()).unwrap();
    let diamond = layout.nodes.iter().find(|node| node.id == "B").unwrap();
    assert!((diamond.width / diamond.height - 1.6).abs() < 1e-6);
    let svg = artifact
        .render_svg(&Default::default(), &Default::default())
        .unwrap();
    assert_docked_decision_branches(&layout, svg.svg());
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
fn assert_docked_decision_branches(layout: &merman_render::model::FlowchartLayout, svg: &str) {
    use kurbo::{BezPath, PathSeg, Rect};

    let decision = layout.nodes.iter().find(|node| node.id == "B").unwrap();
    let document = roxmltree::Document::parse(svg).unwrap();
    let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
    for (id, side) in [("yes", -1.0), ("no", 1.0)] {
        let edge = layout.edges.iter().find(|edge| edge.id == id).unwrap();
        let [start, bend, end] = edge.points.as_slice() else {
            panic!("{id} does not have a single elbow: {:?}", edge.points);
        };
        assert!(near(start.x, decision.x + side * decision.width / 2.0));
        assert!(near(start.y, decision.y) && near(bend.y, start.y));
        assert!(side * (bend.x - start.x) > 0.0);
        assert!(near(bend.x, end.x) && end.y > bend.y);

        let element = document
            .descendants()
            .find(|node| {
                node.attribute("data-et") == Some("edge") && node.attribute("data-id") == Some(id)
            })
            .unwrap();
        assert!(element.attribute("marker-end").is_some());
        let path = BezPath::from_svg(element.attribute("d").unwrap()).unwrap();
        let label = edge.label.as_ref().unwrap();
        assert!(
            path.segments().any(|segment| {
                let PathSeg::Line(line) = segment else {
                    return false;
                };
                (near(line.p0.x, label.x)
                    && near(line.p1.x, label.x)
                    && (line.p0.y.min(line.p1.y)..=line.p0.y.max(line.p1.y)).contains(&label.y))
                    || (near(line.p0.y, label.y)
                        && near(line.p1.y, label.y)
                        && (line.p0.x.min(line.p1.x)..=line.p0.x.max(line.p1.x)).contains(&label.x))
            }),
            "{id} label must lie on its painted shaft"
        );
        let label = Rect::from_center_size((label.x, label.y), (label.width, label.height));
        assert!(layout.nodes.iter().all(|node| {
            if node.id == decision.id {
                let dx = node.x - node.x.clamp(label.x0, label.x1);
                let dy = node.y - node.y.clamp(label.y0, label.y1);
                return dx.abs() / (node.width * 0.5) + dy.abs() / (node.height * 0.5) >= 1.0;
            }
            let node = Rect::from_center_size((node.x, node.y), (node.width, node.height));
            label.intersect(node).area() == 0.0
        }));
    }
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn compound_flowcharts_keep_named_groups_members_and_original_edges() {
    use kurbo::Rect;
    for (source, counts) in [
        (
            include_str!(
                "../../../fixtures/flowchart/stress_flowchart_nested_subgraphs_titles_001.mmd"
            ),
            (7, 3, 7),
        ),
        (
            include_str!(
                "../../../fixtures/flowchart/stress_flowchart_subgraph_cross_edges_between_siblings_048.mmd"
            ),
            (4, 2, 4),
        ),
        (
            include_str!(
                "../../../fixtures/flowchart/stress_flowchart_subgraph_edges_to_subgraph_and_internal_edges_041.mmd"
            ),
            (5, 2, 4),
        ),
    ] {
        let (layout, svg) = render(
            &format!("---\nconfig:\n  layout: shoal\n---\n{source}"),
            "FlowchartV2",
        );
        let doc = roxmltree::Document::parse(&svg).unwrap();
        let count = |kind| {
            doc.descendants()
                .filter(|n| n.attribute("data-et") == Some(kind))
                .count()
        };
        assert_eq!((count("node"), count("cluster"), count("edge")), counts);
        let frame = |id: &str| {
            let group = layout.clusters.iter().find(|group| group.id == id).unwrap();
            Rect::from_center_size((group.x, group.y), (group.width, group.height))
        };
        for (id, group) in [
            ("s", "A1"),
            ("b1", "A1"),
            ("d1", "A2"),
            ("l1", "left"),
            ("r2", "right"),
            ("b", "sg_to"),
            ("c", "sg_inherit"),
        ] {
            if let Some(node) = layout.nodes.iter().find(|node| node.id == id) {
                assert!(
                    frame(group).contains_rect(Rect::from_center_size(
                        (node.x, node.y),
                        (node.width, node.height)
                    )),
                    "{group}/{id}"
                );
            }
        }
        if layout.clusters.iter().any(|g| g.id == "A") {
            assert!(frame("A").contains_rect(frame("A1")) && frame("A").contains_rect(frame("A2")));
        }
        if layout.clusters.iter().any(|g| g.id == "sg_to") {
            let edge = layout
                .edges
                .iter()
                .find(|e| e.from == "outside" && e.to == "sg_to")
                .unwrap();
            let port = edge.points.last().unwrap();
            let group = frame("sg_to");
            let error = [
                port.x - group.x0,
                port.x - group.x1,
                port.y - group.y0,
                port.y - group.y1,
            ]
            .into_iter()
            .map(f64::abs)
            .fold(f64::INFINITY, f64::min);
            assert!(error < 1e-6, "group contact at {port:?}, frame {group:?}");
        }
    }
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn positioned_titles_and_local_directions_reach_painted_group_frames() {
    for (vertical, horizontal) in [
        ("top", "left"),
        ("top", "center"),
        ("top", "right"),
        ("bottom", "left"),
        ("bottom", "center"),
        ("bottom", "right"),
    ] {
        let (layout, svg) = render(
            &format!(
                "---\nconfig:\n  layout: shoal\n  htmlLabels: true\n  flowchart:\n    subGraphTitlePosition: {vertical}-{horizontal}\n---\nflowchart TB\nsubgraph A[Title]\ndirection LR\nstart[First node] --> endNode[Last node]\nend\nsubgraph B[Second]\ndirection RL\nfirst --> second\nend\nB@{{ titlePosition: bottom-right }}\nA --> B"
            ),
            "FlowchartV2",
        );
        let doc = roxmltree::Document::parse(&svg).unwrap();
        for (id, y_side, x_side, direction) in [
            ("A", vertical, horizontal, "LR"),
            ("B", "bottom", "right", "RL"),
        ] {
            let group = layout.clusters.iter().find(|g| g.id == id).unwrap();
            assert_eq!(group.effective_dir, direction);
            let title = &group.title_label;
            let element = doc
                .descendants()
                .find(|n| {
                    n.attribute("data-et") == Some("cluster") && n.attribute("data-id") == Some(id)
                })
                .unwrap();
            let label = element
                .children()
                .find(|n| n.attribute("class") == Some("cluster-label"))
                .unwrap();
            let (left, top) = label
                .attribute("transform")
                .unwrap()
                .strip_prefix("translate(")
                .unwrap()
                .strip_suffix(')')
                .unwrap()
                .split_once(',')
                .unwrap();
            assert!(
                (left.trim().parse::<f64>().unwrap() + title.width / 2.0 - title.x).abs() < 1e-4
            );
            assert!(
                (top.trim().parse::<f64>().unwrap() + title.height / 2.0 - title.y).abs() < 1e-4
            );
            assert!(if y_side == "top" {
                title.y < group.y
            } else {
                title.y > group.y
            });
            match x_side {
                "left" => assert!(title.x < group.x),
                "right" => assert!(title.x > group.x),
                _ => assert!((title.x - group.x).abs() < 1e-4),
            }
        }
        let x = |id: &str| layout.nodes.iter().find(|n| n.id == id).unwrap().x;
        assert!(x("start") < x("endNode") && x("first") > x("second"));
    }
}

#[cfg(feature = "layout-shoal")]
#[path = "../src/family/flowchart_layout_tests/title_fixtures.rs"]
mod title_fixtures;

#[cfg(feature = "layout-shoal")]
fn assert_edges_clear_title(
    layout: &merman_render::model::FlowchartLayout,
    svg: &str,
    group: &str,
) {
    use kurbo::{BezPath, Line, ParamCurve, Rect, Vec2};
    use svgtypes::{TransformListParser, TransformListToken};

    let doc = roxmltree::Document::parse(svg).unwrap();
    let title = &layout
        .clusters
        .iter()
        .find(|cluster| cluster.id == group)
        .unwrap()
        .title_label;
    assert!(title.width > 0.0 && title.height > 0.0);
    assert!(
        !doc.descendants()
            .any(|node| node.attribute("data-merman-title-struck").is_some())
    );
    let label = doc
        .descendants()
        .find(|node| {
            node.attribute("data-et") == Some("cluster") && node.attribute("data-id") == Some(group)
        })
        .unwrap()
        .children()
        .find(|node| node.attribute("class") == Some("cluster-label"))
        .unwrap();
    let translation = |node: roxmltree::Node<'_, '_>| -> Vec2 {
        node.ancestors()
            .filter_map(|node| node.attribute("transform"))
            .flat_map(TransformListParser::from)
            .map(|transform| {
                let TransformListToken::Translate { tx, ty } = transform.unwrap() else {
                    panic!("expected translated route and title frame");
                };
                Vec2::new(tx, ty)
            })
            .sum()
    };
    let top_left = translation(label).to_point();
    let title_box = Rect::from_origin_size(top_left, (title.width, title.height)).inset(-0.01);
    let corners = [
        (title_box.x0, title_box.y0),
        (title_box.x1, title_box.y0),
        (title_box.x1, title_box.y1),
        (title_box.x0, title_box.y1),
    ];
    let edges = doc
        .descendants()
        .filter(|node| node.attribute("data-edge") == Some("true"))
        .collect::<Vec<_>>();
    assert!(!edges.is_empty());
    for edge in edges {
        let path = BezPath::from_svg(edge.attribute("d").unwrap()).unwrap();
        let edge_origin = translation(edge);
        for segment in path.segments() {
            assert!(
                !title_box.contains(segment.start() + edge_origin)
                    && !title_box.contains(segment.end() + edge_origin)
                    && (0..4).all(|i| {
                        let side = Line::new(corners[i], corners[(i + 1) % 4]);
                        segment
                            .intersect_line(Line::new(side.p0 - edge_origin, side.p1 - edge_origin))
                            .is_empty()
                    }),
                "edge {:?} intersects the title of {group}",
                edge.attribute("data-id"),
            );
        }
    }
}

#[cfg(feature = "layout-shoal")]
fn render_native_title_fixture(
    source: &str,
    variant: &str,
    theme: &[u8],
) -> (
    merman_render::model::FlowchartLayout,
    merman_render::family::RenderedFamilySvg,
) {
    use merman_render::theme::NativeTheme;
    use merman_theme_contract::v2::ThemeCompiler;

    let parsed = parse(source);
    let theme = ThemeCompiler::new().compile_json(theme, None).unwrap();
    let session = RenderEnvironment::deterministic()
        .begin_session_with_native_theme(NativeTheme::new(theme))
        .unwrap();
    let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
    let layout =
        serde_json::from_value(artifact.layout_json().unwrap()["layout"][variant].clone()).unwrap();
    let rendered = artifact
        .render_svg(&Default::default(), &Default::default())
        .unwrap();
    (layout, rendered)
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn flowchart_shoal_dark_title_stays_clear_and_preserves_authored_color_in_resvg_safe() {
    let (layout, rendered) = render_native_title_fixture(
        title_fixtures::DARK_CLUSTER,
        "FlowchartV2",
        title_fixtures::STUDIO,
    );
    assert_edges_clear_title(&layout, rendered.svg(), "prod");
    let finalized = rendered
        .finalize_resvg(&merman_render::svg::SvgPipeline::resvg_safe())
        .unwrap();
    let doc = roxmltree::Document::parse(finalized.svg().as_str()).unwrap();
    let text = doc
        .descendants()
        .find(|node| {
            node.has_tag_name("text")
                && node.descendants().any(|node| {
                    node.is_text() && node.text().is_some_and(|text| text.contains("Production"))
                })
        })
        .expect("native SVG title text");
    assert!(
        text.ancestors().any(|node| {
            node.attribute("fill")
                .is_some_and(|fill| fill.eq_ignore_ascii_case("#ffffff"))
                || node
                    .attribute("style")
                    .is_some_and(|style| style.contains("fill:#ffffff"))
        }),
        "dark cluster title must carry the authored color: {text:?}"
    );
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn flowchart_shoal_compatibility_title_clears_entering_edge() {
    let source = title_fixtures::nested_title("flowchart", "subgraph", false, false);
    let (layout, svg) = render(&source, "FlowchartV2");
    assert_edges_clear_title(&layout, &svg, "G");
}

#[cfg(all(feature = "diagram-agentflow", feature = "layout-shoal"))]
#[test]
fn agentflow_shoal_palette_title_clears_entering_edge() {
    let source = title_fixtures::nested_title("agentflow-beta", "flow", false, false);
    let (layout, svg) = render(&source, "AgentflowDiagram");
    assert_edges_clear_title(&layout, &svg, "G");
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn flowchart_shoal_nested_title_clears_entering_edge_in_both_label_modes() {
    for html in [false, true] {
        let source = title_fixtures::nested_title("flowchart", "subgraph", html, true);
        let (layout, svg) =
            render_native_title_fixture(&source, "FlowchartV2", title_fixtures::PAPER_FLAT);
        assert_edges_clear_title(&layout, svg.svg(), "G");
    }
}

#[cfg(feature = "rough-svg")]
#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn compound_step_routes_preserve_title_clearance_and_svg_references_across_themes() {
    use merman_render::svg::SvgPipeline;
    use merman_render::theme::{Appearance, Color, NativeTheme};
    use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};
    use std::collections::HashSet;

    let compiler = ThemeCompiler::new();
    let studio_dark = compiler
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Dark))
        .unwrap();
    let blueprint = compiler
        .compile_preset(BuiltinPreset::Blueprint, None)
        .unwrap();
    let references = regex::Regex::new(r#"(?i)url\(\s*['"]?#([^)\s'"]+)"#).unwrap();

    for (theme, native, transparent) in [
        ("studio-dark", Some(&studio_dark), false),
        ("blueprint", Some(&blueprint), false),
        ("forest", None, false),
        ("transparent", Some(&studio_dark), true),
    ] {
        for look in ["neo", "handDrawn"] {
            for direction in ["LR", "BT", "RL"] {
                for curve in ["stepBefore", "stepAfter"] {
                    let case = format!("{theme} {look} {direction} {curve}");
                    let compat_theme = if native.is_none() {
                        "  theme: forest\n"
                    } else {
                        ""
                    };
                    let source = format!(
                        "---\nconfig:\n  layout: shoal\n  look: {look}\n  htmlLabels: false\n{compat_theme}---\n\
                         flowchart {direction}\n\
                         subgraph G[Container with a long title]\nA[Inside] --> B[Next]\nend\n\
                         Outside route@-->|Caption| A\nroute@{{curve: {curve}}}\n"
                    );
                    let parsed = parse(&source);
                    let environment = RenderEnvironment::deterministic();
                    let mut session = match native {
                        Some(theme) => environment
                            .begin_session_with_native_theme(NativeTheme::new((*theme).clone())),
                        None => environment.begin_session(),
                    }
                    .unwrap();
                    if transparent {
                        session = session.with_canvas_background(Color::TRANSPARENT);
                    }
                    let prepared = family::prepare(&parsed, &LayoutOptions::default(), session)
                        .unwrap_or_else(|error| panic!("{case}: {error}"));
                    let layout = serde_json::from_value(
                        prepared.layout_json().unwrap()["layout"]["FlowchartV2"].clone(),
                    )
                    .unwrap();
                    let rendered = prepared
                        .render_svg(&Default::default(), &Default::default())
                        .unwrap_or_else(|error| panic!("{case}: {error}"));
                    let svg = rendered.svg().to_owned();
                    assert_edges_clear_title(&layout, &svg, "G");
                    let resvg = rendered.finalize_resvg(&SvgPipeline::resvg_safe()).unwrap();
                    for svg in [svg.as_str(), resvg.svg().as_str()] {
                        let doc = roxmltree::Document::parse(svg)
                            .unwrap_or_else(|error| panic!("{case}: {error}"));
                        let mut ids = HashSet::new();
                        for id in doc.descendants().filter_map(|node| node.attribute("id")) {
                            assert!(ids.insert(id), "{case}: duplicate id {id}");
                        }
                        for node in doc.descendants().filter(roxmltree::Node::is_element) {
                            let paints = node.attributes().filter(|attr| {
                                matches!(
                                    attr.name(),
                                    "style"
                                        | "fill"
                                        | "stroke"
                                        | "clip-path"
                                        | "mask"
                                        | "filter"
                                        | "marker-start"
                                        | "marker-mid"
                                        | "marker-end"
                                )
                            });
                            let css = node.has_tag_name("style").then(|| node.text()).flatten();
                            for paint in paints.map(|attr| attr.value()).chain(css) {
                                for capture in references.captures_iter(paint) {
                                    assert!(
                                        ids.contains(&capture[1]),
                                        "{case}: missing {}",
                                        &capture[1]
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(all(feature = "diagram-agentflow", feature = "layout-shoal"))]
#[test]
fn agentflow_shoal_nested_title_clears_entering_edge_in_both_label_modes() {
    for html in [false, true] {
        let source = title_fixtures::nested_title("agentflow-beta", "flow", html, true);
        let (layout, svg) =
            render_native_title_fixture(&source, "AgentflowDiagram", title_fixtures::PAPER_FLAT);
        assert_edges_clear_title(&layout, svg.svg(), "G");
    }
}

#[cfg(all(feature = "diagram-agentflow", feature = "layout-shoal"))]
const AGENTFLOW_ROUGH_STRESS: &str = include_str!(
    "../../../docs/performance/fixtures/shoal-native-visual/mmd/s39-agentflow-hand-drawn-transparent.mmd"
);

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn shoal_mixed_direction_ingress_and_return_keep_distinct_painted_shafts() {
    use kurbo::{BezPath, Line, PathEl};

    let svg = render_studio_shoal(include_str!(
        "../../../docs/performance/fixtures/shoal-native-visual/mmd/s01-flow-mixed-directions.mmd"
    ));
    let doc = roxmltree::Document::parse(&svg).unwrap();
    let shaft = |id| {
        let edge = doc
            .descendants()
            .find(|node| node.has_tag_name("path") && node.attribute("data-id") == Some(id))
            .unwrap();
        BezPath::from_svg(edge.attribute("d").unwrap()).unwrap()
    };
    let ingress = shaft("L_Ext_L1A_0");
    let returning = shaft("L_L2_Ext_0");
    let mut from = kurbo::Point::ORIGIN;
    kurbo::flatten(ingress.iter(), 0.05, |element| match element {
        PathEl::MoveTo(point) => from = point,
        PathEl::LineTo(to) => {
            let leg = Line::new(from, to);
            assert!(
                returning
                    .segments()
                    .all(|segment| segment.intersect_line(leg).is_empty()),
                "ingress and return intersect along {leg:?}"
            );
            from = to;
        }
        _ => unreachable!("an open flattened shaft contains only moves and lines"),
    });
}

#[cfg(feature = "rough-svg")]
#[cfg(all(feature = "diagram-agentflow", feature = "layout-shoal"))]
#[test]
fn agentflow_shoal_hand_drawn_stays_within_svg_budget() {
    let svg = render_studio_shoal(AGENTFLOW_ROUGH_STRESS);
    assert!(svg.len() < 90_000, "Agentflow SVG is {} bytes", svg.len());
}

#[cfg(all(feature = "diagram-agentflow", feature = "layout-shoal"))]
#[test]
fn agentflow_shoal_exterior_return_uses_one_sweep() {
    use kurbo::{BezPath, PathSeg};

    let svg = render_studio_shoal(&AGENTFLOW_ROUGH_STRESS.replace("  look: handDrawn\n", ""));
    let doc = roxmltree::Document::parse(&svg).unwrap();
    let edge = doc
        .descendants()
        .find(|node| node.attribute("data-id") == Some("L_done_client_0"))
        .unwrap();
    assert!(edge.attribute("marker-end").is_some());
    let d = edge.attribute("d").unwrap();
    let path = BezPath::from_svg(d).unwrap();
    let curves: Vec<_> = path
        .segments()
        .filter_map(|segment| match segment {
            PathSeg::Cubic(curve) => Some(curve),
            _ => None,
        })
        .collect();
    // With `client` anchored at the top above `root_flow`, `done -> client` exits
    // upward onto the exterior rail (two rounded right-angle corners) and merges
    // into `client` via one clean vertical exterior S-sweep.
    let sweeps: Vec<_> = curves
        .iter()
        .copied()
        .filter(|curve| {
            (curve.p0.x - curve.p1.x).abs() < 1e-6 && (curve.p2.x - curve.p3.x).abs() < 1e-6
        })
        .collect();
    let [sweep] = sweeps.as_slice() else {
        panic!("expected one exterior vertical sweep: {d}");
    };
    assert_eq!(curves.len(), 3, "expected 2 exit corners + 1 sweep: {d}");
    assert!(
        sweep.p0.y > sweep.p1.y && sweep.p1.y >= sweep.p2.y && sweep.p2.y > sweep.p3.y,
        "expected upward return sweep into top client: {sweep:?}"
    );
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn own_member_markers_point_into_the_group_from_both_semantic_ends() {
    use kurbo::{BezPath, ParamCurve, Rect};
    let (layout, svg) = render(
        "---\nconfig:\n  layout: shoal\n---\nflowchart TB\nsubgraph G[Group]\nA --> B\nend\nG forward@<-->|assign| A\nB returnEdge@--> G",
        "FlowchartV2",
    );
    let doc = roxmltree::Document::parse(&svg).unwrap();
    let group = &layout.clusters[0];
    let inside = Rect::from_center_size((group.x, group.y), (group.width, group.height));
    for (id, marker, reverse) in [
        ("forward", "marker-start", false),
        ("returnEdge", "marker-end", true),
    ] {
        let edge = doc
            .descendants()
            .find(|n| n.attribute("data-et") == Some("edge") && n.attribute("data-id") == Some(id))
            .unwrap();
        assert!(edge.attribute(marker).is_some());
        let path = BezPath::from_svg(edge.attribute("d").unwrap()).unwrap();
        let near_group = if reverse {
            path.reverse_subpaths()
        } else {
            path
        };
        let first = near_group.segments().next().unwrap();
        assert!(
            inside.contains(first.eval(0.9)),
            "{id} has an outward marker shaft"
        );
    }
    assert!(
        layout
            .edges
            .iter()
            .find(|e| e.id == "forward")
            .unwrap()
            .label
            .is_some()
    );
}

#[cfg(all(feature = "diagram-agentflow", feature = "layout-shoal"))]
#[test]
fn collapsed_agentflow_redirects_edges_and_keeps_semantic_markers() {
    let source = include_str!("../../../fixtures/agentflow/local_nested_collapse_routes.mmd")
        .replace("layout: dagre", "layout: shoal");
    let (layout, svg) = render(
        &format!("{source}\nmanual[Manual]@{{ shape: refdoc }}\ntask cite@-.- manual"),
        "AgentflowDiagram",
    );
    assert!(!layout.nodes.iter().any(|node| node.id == "task"));
    assert_eq!(layout.clusters.len(), 1);
    assert_eq!(layout.clusters[0].id, "outer");
    let doc = roxmltree::Document::parse(&svg).unwrap();
    let collapsed = doc
        .descendants()
        .find(|n| n.attribute("data-et") == Some("node") && n.attribute("data-id") == Some("inner"))
        .unwrap();
    assert!(collapsed.descendants().any(|n| {
        n.attribute("class")
            .is_some_and(|s| s.split_whitespace().any(|c| c == "flow-collapsed"))
    }));
    assert_eq!(layout.edges.len(), 4);
    for (id, from, to) in [
        ("enter", "start", "inner"),
        ("exit", "inner", "api"),
        ("loop", "inner", "inner"),
        ("cite", "inner", "manual"),
    ] {
        let edge = layout.edges.iter().find(|e| e.id == id).unwrap();
        assert_eq!((edge.from.as_str(), edge.to.as_str()), (from, to));
        let path = doc
            .descendants()
            .find(|n| n.attribute("data-et") == Some("edge") && n.attribute("data-id") == Some(id))
            .unwrap();
        assert_eq!(path.attribute("marker-end").is_some(), id != "cite");
        if id == "cite" {
            assert!(path.attribute("marker-start").is_none());
            assert!(
                path.attribute("class")
                    .unwrap()
                    .contains("edge-pattern-dotted")
            );
        }
    }
}

#[cfg(all(feature = "diagram-agentflow", feature = "layout-shoal"))]
#[test]
fn agentflow_shoal_consumes_its_family_spacing() {
    use merman_core::presentation::SourcePresentationConfig;
    use merman_render::model::FlowchartLayout;
    use serde_json::json;

    let gaps = |config: &str, root: [Option<u32>; 2]| {
        let keys = ["nodeSpacing", "rankSpacing"];
        let site = keys
            .into_iter()
            .zip(root)
            .filter_map(|(key, value)| value.map(|value| (key.to_owned(), json!(value))))
            .collect::<serde_json::Map<_, _>>();
        let parsed = MermaidEngine::new()
            .with_site_config(SourcePresentationConfig::from_value(site.into()))
            .parse_diagram_for_render_model_sync(
                &format!(
                    "---\nconfig:\n  layout: shoal\n{config}---\nagentflow-beta TB\nA --> B\nA --> C"
                ),
                ParseOptions::strict(),
            )
            .unwrap()
            .unwrap()
            .into_presentation();
        let effective = &parsed.metadata().effective_config;
        for (key, value) in keys.into_iter().zip(root) {
            assert_eq!(effective.explicit_config_owns_path(key), value.is_some());
            assert_eq!(
                effective.as_value().get(key),
                value.map(|value| json!(value)).as_ref()
            );
        }
        let artifact = family::prepare(
            &parsed,
            &LayoutOptions::default(),
            RenderEnvironment::deterministic().begin_session().unwrap(),
        )
        .unwrap();
        let layout: FlowchartLayout = serde_json::from_value(
            artifact.layout_geometry_json().unwrap()["layout"]["AgentflowDiagram"].clone(),
        )
        .unwrap();
        let node = |id: &str| layout.nodes.iter().find(|n| n.id == id).unwrap();
        let (source, left, right) = (node("A"), node("B"), node("C"));
        [
            (left.x - right.x).abs() - (left.width + right.width) / 2.0,
            (source.y - left.y).abs() - (source.height + left.height) / 2.0,
        ]
    };
    let scoped = "  agentflow: {nodeSpacing: 64, rankSpacing: 82}\n";
    for (config, root, expected) in [
        ("", [None, None], [44.0, 48.0]),
        (
            "  flowchart: {nodeSpacing: 91, rankSpacing: 101}\n",
            [None, None],
            [44.0, 48.0],
        ),
        (scoped, [None, None], [64.0, 82.0]),
        (
            "  nodeSpacing: 94\n  rankSpacing: 115\n  agentflow: {nodeSpacing: 64, rankSpacing: 82}\n",
            [None, None],
            [64.0, 82.0],
        ),
        (scoped, [Some(94), Some(115)], [94.0, 115.0]),
        (scoped, [Some(94), None], [94.0, 82.0]),
        (scoped, [None, Some(115)], [64.0, 115.0]),
    ] {
        let actual = gaps(config, root);
        for (actual, expected) in actual.into_iter().zip(expected) {
            assert!(
                (actual - expected).abs() < 1e-6,
                "{config}, {root:?}: {actual}"
            );
        }
    }
}

#[cfg(feature = "layout-shoal")]
fn render_studio_shoal(source: &str) -> String {
    use merman_render::theme::NativeTheme;
    use merman_theme_contract::v2::ThemeCompiler;
    let parsed = parse(source);
    let theme = ThemeCompiler::new()
        .compile_json(br#"{"schema_version":2,"extends":"studio"}"#, None)
        .unwrap();
    let session = RenderEnvironment::deterministic()
        .begin_session_with_native_theme(NativeTheme::new(theme))
        .unwrap();
    family::prepare(&parsed, &LayoutOptions::default(), session)
        .unwrap()
        .render_svg(&Default::default(), &Default::default())
        .unwrap()
        .svg()
        .to_owned()
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn studio_shoal_parallel_bundle_keeps_clear_shafts_with_compact_ports() {
    use kurbo::{Affine, BezPath, Line, PathEl, Point, Rect, Shape};

    let svg = render_studio_shoal(include_str!(
        "../../../fixtures/_verification/shoal-stress/mmd/G02_flow_5parallel_bidir_multiedge.mmd"
    ));
    let doc = roxmltree::Document::parse(&svg).unwrap();
    let number =
        |node: roxmltree::Node<'_, '_>, key| node.attribute(key).unwrap().parse::<f64>().unwrap();
    for id in ["A", "B"] {
        let shell = doc
            .descendants()
            .find(|node| {
                node.attribute("data-et") == Some("node") && node.attribute("data-id") == Some(id)
            })
            .unwrap()
            .children()
            .find(|node| node.has_tag_name("rect"))
            .unwrap();
        assert!(number(shell, "height") < 90.0, "{id}: {shell:?}");
    }
    let shafts: Vec<_> = doc
        .descendants()
        .filter(|node| node.has_tag_name("path") && node.attribute("data-edge") == Some("true"))
        .map(|node| {
            let path = BezPath::from_svg(node.attribute("d").unwrap()).unwrap();
            let mut from = Point::ORIGIN;
            let mut lines = Vec::new();
            kurbo::flatten(path.iter(), 0.05, |element| match element {
                PathEl::MoveTo(point) => from = point,
                PathEl::LineTo(to) => {
                    if from != to {
                        lines.push(Line::new(from, to));
                    }
                    from = to;
                }
                _ => unreachable!("an open flattened shaft contains only moves and lines"),
            });
            (node, path, lines)
        })
        .collect();
    assert_eq!(shafts.len(), 9);
    for (i, (node, path, lines)) in shafts.iter().enumerate() {
        let id = node.attribute("data-id").unwrap();
        for (peer, _, peer_lines) in &shafts[..i] {
            assert!(
                path.segments().all(|segment| peer_lines
                    .iter()
                    .all(|line| segment.intersect_line(*line).is_empty())),
                "{id} crosses {}",
                peer.attribute("data-id").unwrap()
            );
        }
        for (start, attr) in [(true, "marker-start"), (false, "marker-end")] {
            let Some(reference) = node.attribute(attr) else {
                continue;
            };
            let marker_id = reference
                .strip_prefix("url(#")
                .unwrap()
                .strip_suffix(')')
                .unwrap();
            let marker = doc
                .descendants()
                .find(|node| node.attribute("id") == Some(marker_id))
                .unwrap();
            let glyph = marker.first_element_child().unwrap();
            let bounds = if glyph.has_tag_name("circle") {
                assert_eq!(marker.attribute("markerWidth"), Some("10"));
                Rect::new(0.0, 0.0, 10.0, 10.0)
            } else {
                BezPath::from_svg(glyph.attribute("d").unwrap())
                    .unwrap()
                    .bounding_box()
            };
            assert_eq!(marker.attribute("viewBox"), Some("0 0 10 10"));
            let (at, tangent) = if start {
                let line = lines.first().unwrap();
                (line.p0, line.p1 - line.p0)
            } else {
                let line = lines.last().unwrap();
                (line.p1, line.p1 - line.p0)
            };
            let angle = if start && marker.attribute("orient") == Some("auto-start-reverse") {
                (-tangent).atan2()
            } else {
                tangent.atan2()
            };
            let scale = number(marker, "markerWidth").min(number(marker, "markerHeight")) / 10.0;
            let transform = Affine::translate(at.to_vec2())
                * Affine::rotate(angle)
                * Affine::scale(scale)
                * Affine::translate((-number(marker, "refX"), -number(marker, "refY")));
            let ink = transform.transform_rect_bbox(bounds);
            for (j, (peer, _, peer_lines)) in shafts.iter().enumerate().filter(|(j, _)| *j != i) {
                let stroke = if peer
                    .attribute("class")
                    .unwrap()
                    .contains("edge-thickness-thick")
                {
                    3.5
                } else {
                    1.5
                };
                let clearance = ink.inflate(stroke / 2.0, stroke / 2.0);
                assert!(
                    peer_lines.iter().all(|line| !clearance.contains(line.p0)
                        && !clearance.contains(line.p1)
                        && clearance
                            .path_segments(0.0)
                            .all(|side| side.intersect_line(*line).is_empty())),
                    "{id} {attr} overlaps shaft {j}"
                );
            }
        }
    }
}

#[cfg(all(
    feature = "diagram-flowchart",
    any(
        feature = "layout-shoal",
        feature = "layout-dagre",
        feature = "layout-elk"
    )
))]
#[test]
fn studio_flowchart_scales_filled_circle_markers_on_each_backend() {
    use merman_render::theme::NativeTheme;
    use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};

    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, None)
        .unwrap();
    for backend in [
        #[cfg(feature = "layout-shoal")]
        "shoal",
        #[cfg(feature = "layout-dagre")]
        "dagre",
        #[cfg(feature = "layout-elk")]
        "elk",
    ] {
        for (look, classic_size) in [("neo", "14"), ("classic", "11")] {
            let diagram = parse(&format!(
                "---\nconfig: {{layout: {backend}, look: {look}}}\n---\nflowchart LR\nA o--o B o--o C\nlinkStyle 0 stroke:#123456\n"
            ));
            for (native, size) in [(true, "10"), (false, classic_size)] {
                let environment = RenderEnvironment::deterministic();
                let session = if native {
                    environment.begin_session_with_native_theme(NativeTheme::new(studio.clone()))
                } else {
                    environment.begin_session()
                }
                .unwrap();
                let artifact =
                    family::prepare(&diagram, &LayoutOptions::default(), session).unwrap();
                let svg = artifact
                    .render_svg(&Default::default(), &Default::default())
                    .unwrap();
                let doc = roxmltree::Document::parse(svg.svg()).unwrap();
                let edges = doc
                    .descendants()
                    .filter(|node| {
                        node.has_tag_name("path") && node.attribute("data-edge") == Some("true")
                    })
                    .collect::<Vec<_>>();
                assert_eq!(edges.len(), 2);
                for edge in edges {
                    for attr in ["marker-start", "marker-end"] {
                        let reference = edge.attribute(attr).unwrap();
                        let id = reference
                            .strip_prefix("url(#")
                            .unwrap()
                            .strip_suffix(')')
                            .unwrap();
                        let marker = doc
                            .descendants()
                            .find(|node| node.attribute("id") == Some(id))
                            .unwrap();
                        assert_eq!(
                            marker.attribute("markerWidth"),
                            Some(size),
                            "{backend}/{look}: {id}"
                        );
                        assert_eq!(marker.attribute("markerHeight"), Some(size));
                        let glyph = marker.first_element_child().unwrap();
                        assert!(glyph.has_tag_name("circle"));
                        assert_eq!(glyph.attribute("r"), Some("5"));
                        assert_ne!(glyph.attribute("fill"), Some("none"));
                    }
                }
            }
        }
    }
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn flowchart_shoal_dark_container_adapts_edge_label_ink_and_multi_loops_stay_smooth() {
    let dark_svg = render_studio_shoal(
        "---\nconfig:\n  layout: shoal\n---\n\
flowchart TD\n\
  subgraph DarkBox[Dark Container]\n\
    A[Step 1] -->|transition| B[Step 2]\n\
  end\n\
  style DarkBox fill:#1e293b,stroke:#475569,color:#f8fafc\n",
    );
    assert!(
        dark_svg.contains(r#"<span class="edgeLabel" style="color:#FFFFFF !important;">"#),
        "edge label inside dark subgraph must switch to white ink: {dark_svg}"
    );

    let loop_svg = render_studio_shoal(
        "---\nconfig:\n  layout: shoal\n---\n\
flowchart TD\n\
  A[Start] --> B[Process]\n\
  B --> B\n\
  B -->|retry| B\n\
  B -->|backoff| B\n\
  B --> C[Done]\n",
    );
    let doc = roxmltree::Document::parse(&loop_svg).unwrap();
    let mut loop_paths = 0usize;
    for path in doc.descendants().filter(|n| {
        n.has_tag_name("path")
            && n.attribute("data-et") == Some("edge")
            && n.attribute("data-id")
                .is_some_and(|id| id.starts_with("L_B_B_"))
    }) {
        let d = path.attribute("d").unwrap();
        assert!(
            d.matches('C').count() >= 2,
            "self-loop {} must curve both corners without 1-ULP collapse or sharp return: {d}",
            path.attribute("data-id").unwrap()
        );
        loop_paths += 1;
    }
    assert_eq!(loop_paths, 3);
}

#[cfg(all(feature = "diagram-class", feature = "layout-shoal"))]
#[test]
fn class_shoal_namespace_edge_labels_use_container_surface_backplate() {
    let svg = render_studio_shoal(
        "---\nconfig:\n  layout: shoal\n---\n\
classDiagram\n\
  namespace Core {\n\
    class Repository\n\
    class AbstractRepo\n\
  }\n\
  Repository <|.. AbstractRepo : implements\n",
    );
    assert!(
        svg.contains("background-color:#EFF4FA !important;"),
        "Class edge label inside namespace Core must sample container fill (#EFF4FA) instead of canvas white"
    );
}

#[cfg(all(feature = "diagram-c4", feature = "layout-shoal"))]
#[test]
fn c4_shoal_wide_edge_labels_stay_with_their_painted_shafts() {
    use kurbo::{BezPath, ParamCurveNearest, Point};

    let svg = render_studio_shoal(
        "---\nconfig:\n  layout: shoal\n---\n\
C4Context\n\
  title System Context\n\
  Person(customer, \"Customer\", \"Bank customer\")\n\
  Enterprise_Boundary(b0, \"Bank\") {\n\
    System(banking, \"Internet Banking\", \"Core app\")\n\
    System(mail, \"E-mail\", \"Exchange\")\n\
  }\n\
  Rel(customer, banking, \"Views balances using\", \"HTTPS\")\n\
  Rel(banking, mail, \"Sends mail via\", \"SMTP\")\n\
  Rel(mail, customer, \"Sends alerts to\", \"SMTP\")\n",
    );
    let doc = roxmltree::Document::parse(&svg).unwrap();
    let shafts: Vec<_> = doc
        .descendants()
        .filter(|n| n.has_tag_name("path") && n.attribute("data-et") == Some("edge"))
        .map(|shaft| {
            (
                shaft.attribute("data-id").unwrap(),
                BezPath::from_svg(shaft.attribute("d").unwrap()).unwrap(),
            )
        })
        .collect();
    assert_eq!(shafts.len(), 3);
    for (id, shaft) in &shafts {
        let label = doc
            .descendants()
            .find(|n| n.has_tag_name("g") && n.attribute("data-id") == Some(id))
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
        let row_ys: Vec<f64> = label
            .children()
            .filter(|row| row.has_tag_name("text"))
            .map(|row| row.attribute("y").unwrap().parse().unwrap())
            .collect();
        assert_eq!(
            row_ys.len(),
            2,
            "{id} must fit without an endpoint reference"
        );
        let center = Point::new(
            x.trim().parse().unwrap(),
            y.trim().parse::<f64>().unwrap() + (row_ys[0] + row_ys[1]) / 2.0,
        );
        let distance = |path: &BezPath| {
            path.segments()
                .map(|segment| segment.nearest(center, 1e-3).distance_sq)
                .fold(f64::INFINITY, f64::min)
        };
        let own = distance(shaft);
        for (other_id, other) in shafts.iter().filter(|(other_id, _)| other_id != id) {
            let foreign = distance(other);
            assert!(
                own < foreign,
                "{id} label at {center:?} is {} px from its shaft and {} px from {other_id}",
                own.sqrt(),
                foreign.sqrt(),
            );
        }
    }
}

#[cfg(all(feature = "diagram-architecture", feature = "layout-shoal"))]
#[test]
fn architecture_shoal_parallel_entries_keep_straight_border_alignment() {
    let svg = render_studio_shoal(
        "---\nconfig:\n  layout: shoal\n---\n\
architecture-beta\n\
  group cloud(cloud)[Production Cloud Platform]\n\
  group edge(internet)[Edge & Ingress] in cloud\n\
  group core(server)[Core Services] in cloud\n\
  group data(database)[Data Tier] in cloud\n\
  service cdn(internet)[Global CDN Distribution] in edge\n\
  service waf(server)[Web Application Firewall] in edge\n\
  service gw(server)[API Gateway] in core\n\
  service auth(server)[Auth & Identity Service] in core\n\
  service billing(server)[Billing Microservice] in core\n\
  service db(database)[Primary PostgreSQL Cluster] in data\n\
  service cache(disk)[Redis Session Cache] in data\n\
  junction hub in core\n\
  cdn:R --> L:waf\n\
  waf:B --> T:gw\n\
  gw:R <--> L:hub\n\
  hub:T --> B:auth\n\
  hub:R --> L:billing\n\
  hub:B -- T:db\n\
  auth:R --> L:cache\n\
  billing:B --> T:db\n\
  db:L <--> R:cache\n",
    );
    let doc = roxmltree::Document::parse(&svg).unwrap();
    let hub_db = doc
        .descendants()
        .find(|n| {
            n.has_tag_name("path") && n.attribute("id").is_some_and(|id| id.contains("L_hub_db"))
        })
        .expect("hub -> db edge path");
    let d = hub_db.attribute("d").unwrap();
    assert!(
        !d.contains('A'),
        "hub:B -- T:db should drop straight across group borders without an S-jog: {d}"
    );
}

#[cfg(all(feature = "layout-dagre", feature = "rough-svg"))]
#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_flowchart_calibrated_widths_and_hand_drawn_cylinders_and_class_alignment() {
    let render_any = |source: &str| -> (merman_render::model::FlowchartLayout, String) {
        let parsed = parse(source);
        let artifact = family::prepare(
            &parsed,
            &LayoutOptions::default(),
            RenderEnvironment::deterministic().begin_session().unwrap(),
        )
        .unwrap();
        let layout = serde_json::from_value(
            artifact.layout_json().unwrap()["layout"]["FlowchartV2"].clone(),
        )
        .unwrap();
        let svg = artifact
            .render_svg(&Default::default(), &Default::default())
            .unwrap();
        (layout, svg.svg().to_owned())
    };

    // B1: Shoal Flowchart uses calibrated deterministic widths (wider on identifiers above
    // Flowchart's 152px minimum box width than Compatibility Dagre).
    let label_source = "flowchart LR\nA[customer_account_service] --> B[Observability]";
    let (shoal_layout, _) = render(
        &format!("---\nconfig:\n  layout: shoal\n---\n{label_source}"),
        "FlowchartV2",
    );
    let (dagre_layout, _) = render_any(&format!(
        "---\nconfig:\n  layout: dagre\n---\n{label_source}"
    ));
    let shoal_w = shoal_layout
        .nodes
        .iter()
        .find(|n| n.id == "A")
        .unwrap()
        .width;
    let dagre_w = dagre_layout
        .nodes
        .iter()
        .find(|n| n.id == "A")
        .unwrap()
        .width;
    assert!(
        shoal_w > dagre_w,
        "Shoal calibrated Flowchart width ({shoal_w}) must exceed Compatibility Dagre width ({dagre_w})"
    );

    // B2: Shoal handDrawn cylinder with classDef + htmlLabels:false preserves fill & stroke !important
    // and scopes SVG classDef path rules to `.node`/`.cluster` so `.rough-node` hatches stay clean.
    let (_, shoal_cyl_svg) = render(
        "---\nconfig:\n  layout: shoal\n  look: handDrawn\n  htmlLabels: false\n---\n\
flowchart TB\n\
  db[(Primary DB)]:::accent\n\
  classDef accent fill:#dbeafe,stroke:#1d4ed8,stroke-width:2px",
        "FlowchartV2",
    );
    assert!(
        shoal_cyl_svg.contains("fill:none !important;stroke:#1d4ed8 !important"),
        "handDrawn Shoal cylinder interior rim must guard against classDef fill override"
    );
    assert!(
        shoal_cyl_svg.contains(".node.accent path,")
            && shoal_cyl_svg.contains(".cluster.accent path{"),
        "handDrawn SVG classDef rules must scope shape selectors away from .rough-node"
    );

    // M2: Non-Shoal (Dagre) handDrawn cylinder emits explicit fill/stroke attributes on body path.
    let (_, dagre_cyl_svg) = render_any(
        "---\nconfig:\n  layout: dagre\n  look: handDrawn\n---\n\
flowchart TB\n\
  db[(Primary DB)]",
    );
    let doc = roxmltree::Document::parse(&dagre_cyl_svg).unwrap();
    let db_node = doc
        .descendants()
        .find(|n| n.attribute("data-id") == Some("db"))
        .expect("db node");
    let has_styled_body = db_node.descendants().any(|n| {
        n.has_tag_name("path") && n.attribute("fill").is_some() && n.attribute("stroke").is_some()
    });
    assert!(
        has_styled_body,
        "non-Shoal handDrawn cylinder must emit explicit fill and stroke attributes"
    );

    // M5: Shoal Class member rows include `text-align: left;` inside foreignObject.
    #[cfg(feature = "diagram-class")]
    {
        let class_svg = render_studio_shoal(
            "---\nconfig:\n  layout: shoal\n---\n\
classDiagram\n\
  class Ledger {\n\
    +id: String\n\
    +commit() bool\n\
  }",
        );
        assert!(
            class_svg.contains("text-align: left;"),
            "Shoal Class member foreignObject divs must include explicit left alignment"
        );
    }
}

#[cfg(feature = "rough-svg")]
#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn shoal_hand_drawn_loop_shafts_fit_the_zero_padding_viewport() {
    let parsed = parse(
        "---\nconfig: {layout: shoal, look: handDrawn, handDrawnSeed: 11, htmlLabels: false, flowchart: {diagramPadding: 0}}\n---\nflowchart LR\nA --- A\nA --- A\nlinkStyle default stroke-width:8px\n",
    );
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let output = family::prepare(&parsed, &LayoutOptions::default(), session)
        .unwrap()
        .render_svg(&Default::default(), &Default::default())
        .unwrap();
    let document = roxmltree::Document::parse(output.svg()).unwrap();
    let mut loops = 0;
    for edge in document.descendants().filter(|node| {
        node.has_tag_name("path") && node.attribute("data-merman-centerline").is_some()
    }) {
        assert!(
            edge.attribute("style")
                .unwrap()
                .contains("stroke-width:8px")
        );
        assert_path_inside_viewport(&document, edge, 4.0);
        loops += 1;
    }
    assert_eq!(loops, 2);
}

#[cfg(feature = "layout-shoal")]
fn assert_path_inside_viewport(
    document: &roxmltree::Document<'_>,
    path: roxmltree::Node<'_, '_>,
    half_stroke: f64,
) {
    let [x, y, width, height]: [f64; 4] = document
        .root_element()
        .attribute("viewBox")
        .unwrap()
        .split_ascii_whitespace()
        .map(|number| number.parse().unwrap())
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    let d = path.attribute("d").unwrap();
    let bounds = merman_render_core::svg_bounds::svg_path_bounds_from_d(d).unwrap();
    assert!(
        bounds.min_x - half_stroke >= x - 1e-8,
        "{d} exceeds the left root edge"
    );
    assert!(
        bounds.min_y - half_stroke >= y - 1e-8,
        "{d} exceeds the top root edge"
    );
    assert!(
        bounds.max_x + half_stroke <= x + width + 1e-8,
        "{d} exceeds the right root edge"
    );
    assert!(
        bounds.max_y + half_stroke <= y + height + 1e-8,
        "{d} exceeds the bottom root edge"
    );
}

#[cfg(feature = "rough-svg")]
#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_hand_drawn_container_shells_fit_the_zero_padding_viewport() {
    for (keyword, declaration, count) in [
        #[cfg(feature = "diagram-flowchart")]
        ("flowchart", "subgraph", 1),
        #[cfg(feature = "diagram-agentflow")]
        ("agentflow-beta", "flow", 1),
        #[cfg(feature = "diagram-swimlane")]
        ("swimlane-beta", "subgraph", 2),
    ] {
        let parsed = parse(&format!(
            "---\nconfig: {{layout: shoal, look: handDrawn, handDrawnSeed: 11, htmlLabels: false, flowchart: {{diagramPadding: 0}}, agentflow: {{diagramPadding: 0}}, swimlane: {{diagramPadding: 0}}}}\n---\n{keyword} TB\n{declaration} Shell[Shell]\nA\nend\nstyle Shell stroke-width:8px\n",
        ));
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let output = family::prepare(&parsed, &LayoutOptions::default(), session)
            .unwrap()
            .render_svg(&Default::default(), &Default::default())
            .unwrap();
        let document = roxmltree::Document::parse(output.svg()).unwrap();
        let cluster = document
            .descendants()
            .find(|node| {
                node.attribute("data-et") == Some("cluster")
                    && node.attribute("data-id") == Some("Shell")
            })
            .unwrap();
        let painted = cluster
            .descendants()
            .filter(|node| node.has_tag_name("path") && node.attribute("stroke-width").is_some());
        let mut actual = 0;
        for path in painted {
            let width: f64 = path.attribute("stroke-width").unwrap().parse().unwrap();
            assert_path_inside_viewport(&document, path, width / 2.0);
            actual += 1;
        }
        assert_eq!(actual, count, "{keyword}: drawn container outlines");
    }
}
