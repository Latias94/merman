#![cfg(all(
    feature = "diagram-flowchart",
    any(
        feature = "layout-dagre",
        feature = "layout-elk",
        feature = "layout-shoal"
    ),
    feature = "native-compact",
    feature = "svg"
))]

#[cfg(feature = "layout-elk")]
use merman::model::OperationLedgerError;
use merman::svg::{RenderResourcePolicy, ResourceLimitId, SvgOutputProfile};
#[cfg(any(feature = "layout-dagre", feature = "layout-shoal"))]
use merman::theme::{BuiltinPreset, Color, ThemeCompiler, ThemeSelection};
use merman::{OperationControl, RenderError, RenderOutput, RenderRequest, Renderer, SvgRequest};
#[cfg(feature = "layout-elk")]
use merman::{OperationPhase, OperationResourceDomain};

#[path = "native_compact/flowchart_clusters.rs"]
mod clusters;
#[cfg(any(feature = "layout-dagre", feature = "layout-shoal"))]
#[path = "native_compact/paint.rs"]
mod paint;

#[cfg(feature = "layout-dagre")]
const FLOWCHART_CONFIG: &str = r#"---
config:
  layout: dagre
  look: classic
  htmlLabels: false
  flowchart:
    htmlLabels: false
    curve: linear
    diagramPadding: 0
---
"#;

#[cfg(feature = "layout-elk")]
const ELK_CONFIG: &str = r#"---
config:
  layout: elk
  look: classic
  htmlLabels: false
  flowchart:
    htmlLabels: false
  elk:
    lineHops: false
---
"#;

#[cfg(feature = "layout-shoal")]
const SHOAL_CONFIG: &str = r#"---
config:
  layout: shoal
  look: classic
  htmlLabels: false
  flowchart:
    htmlLabels: false
    curve: linear
---
"#;

#[cfg(feature = "layout-dagre")]
fn render(body: &str, request: SvgRequest) -> Result<String, RenderError> {
    render_with_config(FLOWCHART_CONFIG, body, request)
}

fn render_with_config(
    config: &str,
    body: &str,
    mut request: SvgRequest,
) -> Result<String, RenderError> {
    let source = format!("{config}{body}");
    request.options.diagram_id = Some("compact-flow".into());
    let output = Renderer::new().render(RenderRequest::svg(
        &source,
        OperationControl::new(),
        request,
    ))?;
    let RenderOutput::Svg(Some(svg)) = output else {
        panic!("expected standalone SVG");
    };
    Ok(svg.svg().to_owned())
}

fn compact_request() -> SvgRequest {
    SvgRequest::default().with_output_profile(SvgOutputProfile::NativeCompact)
}

fn inherited_attr<'tree>(node: roxmltree::Node<'tree, '_>, name: &str) -> Option<&'tree str> {
    node.attribute(name).or_else(|| {
        node.ancestors()
            .skip(1)
            .filter(|ancestor| ancestor.has_tag_name("g"))
            .find_map(|group| group.attribute(name))
    })
}

fn shaft_nodes<'a, 'input>(
    root: roxmltree::Node<'a, 'input>,
) -> impl Iterator<Item = roxmltree::Node<'a, 'input>> {
    root.descendants().filter(|node| {
        node.has_tag_name("path")
            && node.attribute("aria-hidden") != Some("true")
            && (node.attribute("data-edge") == Some("true")
                || node.parent().is_some_and(|group| {
                    group.has_tag_name("g") && group.attribute("data-scene-role") == Some("edge")
                }))
    })
}

// Parse the absolute commands emitted by the SVG profiles, retaining the exact arc operands.
fn path_segments(mut data: &str) -> Vec<(char, Vec<f64>)> {
    let separator = |ch: char| ch == ',' || ch.is_ascii_whitespace();
    let digits = |ch: char| ch.is_ascii_digit();
    let mut segments = Vec::new();
    let (mut pen, mut start) = ([0.0; 2], [0.0; 2]);
    let mut command = ' ';
    data = data.trim_start_matches(separator);
    while let Some(first) = data.chars().next() {
        if first.is_ascii_alphabetic() {
            command = first;
            data = &data[1..];
        }
        assert!(!segments.is_empty() || command == 'M', "expected MoveTo");
        let count = match command {
            'M' | 'L' => 2,
            'H' | 'V' => 1,
            'Q' => 4,
            'C' => 6,
            'A' => 7,
            'Z' => 0,
            _ => panic!("unexpected SVG command {command:?} near {data:?}"),
        };
        let mut args = Vec::with_capacity(count);
        for index in 0..count {
            data = data.trim_start_matches(separator);
            let rest = if command == 'A' && matches!(index, 3 | 4) {
                data.strip_prefix(['0', '1']).expect("expected arc flag")
            } else {
                let unsigned = data.strip_prefix(['+', '-']).unwrap_or(data);
                let mut rest = unsigned.trim_start_matches(digits);
                if let Some(fraction) = rest.strip_prefix('.') {
                    rest = fraction.trim_start_matches(digits);
                }
                if let Some(exponent) = rest.strip_prefix(['e', 'E']) {
                    rest = exponent
                        .strip_prefix(['+', '-'])
                        .unwrap_or(exponent)
                        .trim_start_matches(digits);
                }
                rest
            };
            let (number, tail) = data.split_at(data.len() - rest.len());
            args.push(
                number
                    .parse()
                    .unwrap_or_else(|_| panic!("invalid SVG operand near {data:?}")),
            );
            data = tail;
        }
        match command {
            'H' => args.push(pen[1]),
            'V' => args.insert(0, pen[0]),
            _ => {}
        }
        pen = if command == 'Z' {
            start
        } else {
            args[args.len() - 2..].try_into().unwrap()
        };
        if command == 'M' {
            start = pen;
        }
        let normalized = if matches!(command, 'H' | 'V') {
            'L'
        } else {
            command
        };
        segments.push((normalized, args));
        command = match command {
            'M' => 'L',
            'Z' => ' ',
            other => other,
        };
        data = data.trim_start_matches(separator);
    }
    segments
}

fn assert_path(node: roxmltree::Node<'_, '_>, expected: &str) {
    assert_eq!(
        path_segments(node.attribute("d").unwrap()),
        path_segments(expected)
    );
}

fn shafts(root: roxmltree::Node<'_, '_>) -> Vec<Vec<f64>> {
    shaft_nodes(root)
        .map(|node| {
            let path = node.attribute("d").expect("expected a shaft path");
            let segments = path_segments(path);
            assert!(segments.iter().any(|(op, _)| *op == 'L'), "{path}");
            segments
                .into_iter()
                .enumerate()
                .flat_map(|(index, (op, point))| {
                    assert_eq!(op, if index == 0 { 'M' } else { 'L' }, "{path}");
                    point
                })
                .collect()
        })
        .collect()
}

fn referenced_marker<'a, 'input>(
    root: roxmltree::Node<'a, 'input>,
    shaft: roxmltree::Node<'a, 'input>,
    attribute: &str,
) -> Option<roxmltree::Node<'a, 'input>> {
    inherited_attr(shaft, attribute).map(|reference| {
        let id = reference
            .strip_prefix("url(#")
            .and_then(|fragment| fragment.strip_suffix(')'))
            .expect("expected a scoped marker reference");
        root.descendants()
            .find(|node| node.has_tag_name("marker") && node.attribute("id") == Some(id))
            .expect("expected a marker definition")
    })
}

#[test]
#[cfg(feature = "parity-svg")]
fn compact_flowchart_edge_strokes_and_double_points_keep_prepared_shafts() {
    let body = "flowchart LR\nA[Plan] --> B[Ship]\nB -.-> C[Check]\nC <==> D[Pack]\nD --- E[Done]";
    for (backend, config) in [
        #[cfg(feature = "layout-dagre")]
        ("Dagre", FLOWCHART_CONFIG),
        #[cfg(feature = "layout-elk")]
        ("ELK", ELK_CONFIG),
        #[cfg(feature = "layout-shoal")]
        ("Shoal", SHOAL_CONFIG),
    ] {
        let parity = render_with_config(
            config,
            body,
            SvgRequest::default()
                .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity),
        )
        .unwrap();
        let compact = render_with_config(config, body, compact_request()).unwrap();
        let parity = roxmltree::Document::parse(&parity).unwrap();
        let compact = roxmltree::Document::parse(&compact).unwrap();
        let parity = parity.root_element();
        let compact = compact.root_element();
        assert_eq!(shafts(compact), shafts(parity), "{backend}");
        assert!(
            !compact
                .descendants()
                .any(|node| { node.has_tag_name("style") || node.has_tag_name("foreignObject") })
        );

        let css = parity
            .descendants()
            .find(|node| node.has_tag_name("style"))
            .and_then(|style| style.text())
            .unwrap();
        let normal_width = css
            .split_once(".edge-thickness-normal{stroke-width:")
            .and_then(|(_, value)| value.split_once("px;}"))
            .unwrap()
            .0;
        assert!(css.contains(".edge-thickness-thick{stroke-width:3.5px;}"));
        assert!(css.contains(".edge-pattern-dotted{stroke-dasharray:2;}"));

        let parity_edges: Vec<_> = shaft_nodes(parity).collect();
        let compact_edges: Vec<_> = shaft_nodes(compact).collect();
        assert_eq!(
            (compact_edges.len(), parity_edges.len()),
            (4, 4),
            "{backend}"
        );
        let mut used_markers = std::collections::BTreeSet::new();
        for (index, (&actual, &expected)) in compact_edges.iter().zip(&parity_edges).enumerate() {
            let width = if index == 2 { "3.5" } else { normal_width };
            assert_eq!(
                inherited_attr(actual, "stroke-width"),
                Some(width),
                "{backend}"
            );
            assert_eq!(
                actual.attribute("stroke-dasharray"),
                (index == 1).then_some("2 2"),
                "{backend}"
            );
            for (attribute, present) in [("marker-start", index == 2), ("marker-end", index != 3)] {
                let actual = referenced_marker(compact, actual, attribute);
                let expected = referenced_marker(parity, expected, attribute);
                assert_eq!((actual.is_some(), expected.is_some()), (present, present));
                if let Some((actual, expected)) = actual.zip(expected) {
                    for name in [
                        "viewBox",
                        "refX",
                        "refY",
                        "markerUnits",
                        "markerWidth",
                        "markerHeight",
                        "orient",
                    ] {
                        assert_eq!(
                            actual.attribute(name),
                            expected.attribute(name),
                            "{backend} {name}"
                        );
                    }
                    let glyph = actual.first_element_child().unwrap();
                    let commands = if attribute == "marker-start" {
                        "M0 5 L10 10 L10 0 Z"
                    } else {
                        "M0 0 L10 5 L0 10 Z"
                    };
                    used_markers.insert(actual.attribute("id").unwrap());
                    assert_path(glyph, commands);
                }
            }
        }
        let definitions: Vec<_> = compact
            .descendants()
            .filter(|node| node.has_tag_name("marker"))
            .map(|node| node.attribute("id").unwrap())
            .collect();
        assert_eq!(used_markers.len(), if backend == "Shoal" { 3 } else { 2 });
        assert_eq!(definitions.len(), used_markers.len());
        assert!(definitions.into_iter().all(|id| used_markers.contains(id)));
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn compact_flowchart_edge_strokes_mirror_the_native_open_start_marker() {
    let body = "flowchart LR\nA[Plan] <-.-> B[Ship]";
    let theme = ThemeSelection::preset(BuiltinPreset::Blueprint, None);
    let request = compact_request()
        .with_native_theme(theme)
        .with_background(Color::rgba(18, 52, 86, 0));
    let svg = render(body, request).unwrap();
    let document = roxmltree::Document::parse(&svg).unwrap();
    let root = document.root_element();
    let shaft = shaft_nodes(root).next().unwrap();
    assert_eq!(shaft.attribute("stroke-dasharray"), Some("2 2"));
    for (attribute, reference_x, commands) in [
        ("marker-start", "4.5", "M9 1 L0 5 L9 9"),
        ("marker-end", "5", "M1 1 L10 5 L1 9"),
    ] {
        let marker = referenced_marker(root, shaft, attribute).unwrap();
        assert_eq!(marker.attribute("refX"), Some(reference_x));
        assert_eq!(marker.attribute("refY"), Some("5"));
        assert_eq!(marker.attribute("orient"), Some("auto"));
        let glyph = marker.first_element_child().unwrap();
        assert_path(glyph, commands);
        assert_eq!(
            inherited_attr(glyph, "stroke"),
            inherited_attr(shaft, "stroke")
        );
        assert_eq!(inherited_attr(glyph, "stroke-width"), Some("1"));
        assert_eq!(inherited_attr(glyph, "fill"), Some("none"));
        assert_eq!(glyph.attribute("stroke-linecap"), Some("round"));
        assert_eq!(glyph.attribute("stroke-linejoin"), Some("round"));
        assert_eq!(glyph.attribute("stroke-dasharray"), None);
    }
    assert!(
        !root
            .descendants()
            .any(|node| { node.has_tag_name("style") || node.has_tag_name("foreignObject") })
    );
}

#[cfg(feature = "layout-shoal")]
#[test]
#[cfg(feature = "parity-svg")]
fn shoal_open_point_markers_share_shaft_width_and_contact_in_both_profiles() {
    let theme = ThemeCompiler::new()
        .compile_json(
            br#"{"schema_version":2,"extends":"blueprint","form":{"connector_width":3}}"#,
            None,
        )
        .map(ThemeSelection::compiled)
        .unwrap();
    let mut full_shafts = Vec::new();
    for (index, profile) in [
        SvgOutputProfile::MermaidV12Parity,
        SvgOutputProfile::NativeCompact,
    ]
    .into_iter()
    .enumerate()
    {
        let svg = render_with_config(
            SHOAL_CONFIG,
            "flowchart LR\nA <-.-> B\nC <==> D",
            SvgRequest::default()
                .with_output_profile(profile)
                .with_native_theme(theme.clone())
                .with_background(Color::TRANSPARENT),
        )
        .unwrap();
        let doc = roxmltree::Document::parse(&svg).unwrap();
        let root = doc.root_element();
        let strokes = shafts(root);
        if index == 0 {
            full_shafts = strokes;
        } else {
            assert_eq!(strokes, full_shafts);
        }
        let mut used = std::collections::BTreeSet::new();
        let edges: Vec<_> = shaft_nodes(root).collect();
        assert_eq!(edges.len(), 2);
        for (edge, width) in edges.into_iter().zip([3.0, 3.5]) {
            for side in ["marker-start", "marker-end"] {
                let marker = referenced_marker(root, edge, side).unwrap();
                assert_eq!(marker.attribute("overflow"), Some("visible"));
                assert_eq!(marker.attribute("refX"), Some("10"));
                assert_eq!(marker.attribute("orient"), Some("auto-start-reverse"));
                assert!(marker.parent().unwrap().has_tag_name("defs"));
                used.insert(marker.attribute("id").unwrap());
                let glyph = marker.first_element_child().unwrap();
                let scale = marker
                    .attribute("markerWidth")
                    .unwrap()
                    .parse::<f64>()
                    .unwrap()
                    / 10.0;
                let stroke = inherited_attr(glyph, "stroke-width").unwrap_or_else(|| {
                    glyph
                        .attribute("style")
                        .unwrap()
                        .split(';')
                        .find_map(|style| style.strip_prefix("stroke-width:"))
                        .unwrap()
                });
                assert!((stroke.parse::<f64>().unwrap() * scale - width).abs() < 1e-8);
            }
        }
        let defined: std::collections::BTreeSet<_> = root
            .descendants()
            .filter(|node| node.has_tag_name("marker"))
            .map(|node| node.attribute("id").unwrap())
            .collect();
        assert_eq!(defined, used);
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn compact_flowchart_edge_strokes_keep_both_arrowheads_in_a_tight_viewport() {
    let config = FLOWCHART_CONFIG.replace(
        "  flowchart:",
        "  themeVariables:\n    fontSize: 1px\n  flowchart:\n    padding: \"0\"",
    );
    let svg = render_with_config(
        &config,
        "flowchart LR\nA <-.-> B\nA <-.-> C",
        compact_request(),
    )
    .unwrap();
    let document = roxmltree::Document::parse(&svg).unwrap();
    let root = document.root_element();
    let [_, top, _, height] = paint::view_box(root);
    let paths = shafts(root);
    assert_eq!(paths.len(), 2);
    for points in &paths {
        let end_y = points[points.len() - 1];
        let previous_y = points[points.len() - 3];
        assert_eq!(end_y, previous_y);
        assert!(
            top <= end_y - 4.0,
            "{top} must contain the upper marker ink"
        );
        assert!(
            top + height >= end_y + 4.0,
            "{top} + {height} must contain the lower marker ink"
        );
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn compact_flowchart_edge_strokes_keep_markerless_miter_ink_in_the_viewport() {
    let config = FLOWCHART_CONFIG.replace(
        "  flowchart:",
        "  themeVariables:\n    fontSize: 1px\n  flowchart:\n    padding: \"0\"",
    );
    for (operator, dash) in [("---", None), ("-.-", Some("2 2"))] {
        let body = format!("flowchart LR\nA {operator} B\nA {operator} B\nA {operator} B");
        let parity = render_with_config(&config, &body, SvgRequest::default()).unwrap();
        let compact = render_with_config(&config, &body, compact_request()).unwrap();
        let parity = roxmltree::Document::parse(&parity).unwrap();
        let compact = roxmltree::Document::parse(&compact).unwrap();
        let root = compact.root_element();
        let paths = shafts(root);
        assert_eq!(paths.len(), 3);
        assert_eq!(paths, shafts(parity.root_element()));
        let (shaft, points) = shaft_nodes(root)
            .zip(paths)
            .min_by(|(_, left), (_, right)| left[3].total_cmp(&right[3]))
            .unwrap();
        assert_eq!(shaft.attribute("stroke-dasharray"), dash);
        for attribute in ["marker-start", "marker-end"] {
            assert_eq!(inherited_attr(shaft, attribute), None);
        }
        for attribute in ["stroke-linejoin", "stroke-linecap"] {
            assert_eq!(shaft.attribute(attribute), None);
        }
        let [start_x, start_y, bend_x, bend_y, end_x, end_y] = points[..] else {
            panic!("expected a two-segment shaft, got {points:?}");
        };
        let run = bend_x - start_x;
        let rise = start_y - bend_y;
        assert!(run > 0.0 && rise > 0.0);
        assert_eq!(start_y, end_y);
        assert!((end_x - bend_x - run).abs() < 1e-6);
        let first_length = run.hypot(rise);
        if dash.is_some() {
            let phase = first_length.rem_euclid(4.0);
            assert!(phase > 0.0 && phase < 2.0);
        }
        let miter_ratio = first_length / run;
        assert!(miter_ratio > 1.0 && miter_ratio < 4.0);
        let stroke_width: f64 = inherited_attr(shaft, "stroke-width")
            .unwrap()
            .parse()
            .unwrap();
        let ink_top = bend_y - stroke_width / 2.0 * miter_ratio;
        let [_, top, _, _] = paint::view_box(root);
        assert!(top <= ink_top + 1e-6, "{operator}: {top} clips {ink_top}");
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn compact_flowchart_edge_strokes_keep_the_exact_marker_element_boundary() {
    for (operator, marker_elements) in [("---", 0), ("-->", 3), ("<-->", 5)] {
        let body = format!("flowchart LR\nA[Plan] {operator} B[Ship]");
        let expected = render(&body, compact_request()).unwrap();
        let document = roxmltree::Document::parse(&expected).unwrap();
        let elements = document
            .descendants()
            .filter(roxmltree::Node::is_element)
            .count();
        assert_eq!(elements, 8 + marker_elements, "{operator}");
        let render_capped = |maximum| {
            let mut request = compact_request();
            request.environment = request.environment.with_resource_policy(
                RenderResourcePolicy::unbounded_for_trusted_input()
                    .with_limit(ResourceLimitId::MaxSvgElements, maximum)
                    .unwrap(),
            );
            render(&body, request)
        };
        assert_eq!(render_capped(elements).unwrap(), expected);
        let RenderError::ResourceLimitExceeded(error) = render_capped(elements - 1).unwrap_err()
        else {
            panic!("expected the SVG element limit");
        };
        assert_eq!(error.id, "max_svg_elements");
        assert_eq!(
            (error.actual, error.maximum),
            (elements as u64, (elements - 1) as u64)
        );
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn compact_flowchart_edge_strokes_reject_unsupported_endpoints() {
    for body in [
        "flowchart LR\nA[Plan] o--o B[Ship]",
        "flowchart LR\nA[Plan] x--> B[Ship]",
        "flowchart LR\nA[Plan] ~~~ B[Ship]",
    ] {
        assert_compact_unsupported(
            render(body, compact_request()),
            "flowchart-edge-shape-or-style",
        );
    }
}

#[test]
fn compact_flowchart_projects_hard_breaks_accessibility_and_basic_styles() {
    let source = r#"flowchart LR
accTitle: Release & review
accDescr {Build and ship}
A["雪<BR /><br>café</Br>終"]:::hot -->|next| B[Ship]
B -->|last| C[Done]
classDef hot fill:#112233,stroke:navy,color:#443322,stroke-width:2px
class B hot
style A fill:rgb(18, 52, 86),stroke-width:4px,stroke-dasharray:6 2,rx:8px,ry:4
linkStyle default stroke:navy,color:#224466
linkStyle 0 stroke:#2468ac,stroke-width:5px,stroke-dasharray:7\,3,color:#aa1177
"#;
    for config in [
        #[cfg(feature = "layout-dagre")]
        FLOWCHART_CONFIG,
        #[cfg(feature = "layout-elk")]
        ELK_CONFIG,
        #[cfg(feature = "layout-shoal")]
        SHOAL_CONFIG,
    ] {
        let svg = render_with_config(config, source, compact_request()).unwrap();
        let dom = roxmltree::Document::parse(&svg).unwrap();
        let root = dom.root_element();
        for (tag, aria, text) in [
            ("title", "aria-labelledby", "Release & review"),
            ("desc", "aria-describedby", "Build and ship"),
        ] {
            let element = root.children().find(|node| node.has_tag_name(tag)).unwrap();
            assert_eq!(element.text(), Some(text));
            assert_eq!(element.attribute("id"), root.attribute(aria));
        }
        let text = |label| {
            root.descendants()
                .find(|node| {
                    (node.has_tag_name("text") || node.has_tag_name("tspan"))
                        && node.text() == Some(label)
                })
                .unwrap_or_else(|| panic!("missing {label:?} in {svg}"))
        };
        let y = |label| text(label).attribute("y").unwrap().parse::<f64>().unwrap();
        assert!(((y("café") - y("雪")) - 2.0 * (y("終") - y("café"))).abs() < 1e-5);
        assert_eq!(inherited_attr(text("雪"), "fill"), Some("#443322"));
        assert_eq!(inherited_attr(text("Ship"), "fill"), Some("#443322"));
        assert_eq!(
            inherited_attr(text("next").parent_element().unwrap(), "fill"),
            Some("#AA1177")
        );
        assert_eq!(
            inherited_attr(text("last").parent_element().unwrap(), "fill"),
            Some("#224466")
        );

        let shape = root
            .descendants()
            .find(|node| {
                node.has_tag_name("path") && inherited_attr(*node, "fill") == Some("#123456")
            })
            .unwrap_or_else(|| panic!("missing styled node path: {svg}"));
        for (name, value) in [
            ("stroke", "#000080"),
            ("stroke-width", "4"),
            ("stroke-dasharray", "6 2"),
        ] {
            assert_eq!(inherited_attr(shape, name), Some(value), "{name}: {svg}");
        }
        assert!(
            path_segments(shape.attribute("d").unwrap())
                .iter()
                .any(|(command, values)| *command == 'A' && values.starts_with(&[8.0, 4.0]))
        );
        let [first, second] = shaft_nodes(root).collect::<Vec<_>>().try_into().unwrap();
        assert_eq!(inherited_attr(first, "stroke"), Some("#2468AC"));
        assert_eq!(inherited_attr(first, "stroke-width"), Some("5"));
        assert_eq!(first.attribute("stroke-dasharray"), Some("7 3"));
        assert_eq!(inherited_attr(second, "stroke"), Some("#000080"));
        let marker = referenced_marker(root, first, "marker-end").unwrap();
        assert_eq!(
            marker.first_element_child().unwrap().attribute("fill"),
            Some("#2468AC")
        );
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn compact_flowchart_rejects_rich_breaks_and_unprojected_declarations() {
    for body in [
        r#"A["<b>Rich</b>"] --> B"#,
        r#"A["One<span>Rich</span>"] --> B"#,
        r#"A["One<br class='x'>Two"] --> B"#,
        r#"A["One<br unknown='x'>Two"] --> B"#,
        "A --> B\nstyle A fill:red,filter:none",
        "A --> B\nclassDef hot background:red\nclass A hot",
        "A --> B\nlinkStyle default background:red",
        "A --> B\nlinkStyle 0 stroke:red,stroke-dasharray:1 2 3",
        "A((Start)) --> B\nstyle A rx:5px",
    ] {
        for config in [
            FLOWCHART_CONFIG,
            #[cfg(feature = "layout-elk")]
            ELK_CONFIG,
            #[cfg(feature = "layout-shoal")]
            SHOAL_CONFIG,
        ] {
            let result =
                render_with_config(config, &format!("flowchart LR\n{body}"), compact_request());
            assert!(
                matches!(
                    result,
                    Err(RenderError::Svg(
                        merman_render::Error::UnsupportedSvgOutputProfile { .. }
                    ))
                ),
                "{config}\n{body}: {result:?}"
            );
        }
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
#[cfg(feature = "parity-svg")]
fn renderer_builder_applies_compact_defaults_only_to_inherited_svg_requests() {
    let source = format!("{FLOWCHART_CONFIG}flowchart LR\nA[Plan] --> B[Ship]");
    let renderer = Renderer::builder()
        .with_output_profile(SvgOutputProfile::NativeCompact)
        .build()
        .unwrap();
    let request = renderer.default_svg_request();
    assert_eq!(request.output_profile, SvgOutputProfile::NativeCompact);

    let compact = renderer.render_svg(&source).unwrap();
    let inherited = renderer
        .render_svg_with(&source, request, OperationControl::new())
        .unwrap();
    assert_eq!(compact.svg(), inherited.svg());
    assert!(!compact.svg().contains("<style"));

    let parity = renderer
        .render_svg_with(
            &source,
            SvgRequest::default()
                .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity),
            OperationControl::new(),
        )
        .unwrap();
    assert!(parity.svg().contains("<style"));
}

#[cfg(feature = "layout-dagre")]
#[test]
#[cfg(feature = "parity-svg")]
fn compact_flowchart_keeps_the_prepared_dagre_shafts() {
    let source = "flowchart TB\nA[Left lane] --> Z[Join here]\nB[Middle] --> Z\nC[Right] --> Z";
    let parity = render(
        source,
        SvgRequest::default().with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity),
    )
    .unwrap();
    let compact = render(source, compact_request()).unwrap();
    let parity = roxmltree::Document::parse(&parity).unwrap();
    let compact = roxmltree::Document::parse(&compact).unwrap();
    let root = compact.root_element();
    assert_eq!(root.attribute("id"), Some("compact-flow"));
    assert!(!root.descendants().any(|node| {
        node.has_tag_name("foreignObject")
            || node.has_tag_name("style")
            || node.attribute("data-points").is_some()
    }));
    for label in ["Left lane", "Middle", "Right", "Join here"] {
        assert!(
            root.descendants()
                .any(|node| node.has_tag_name("text") && node.text() == Some(label))
        );
    }

    let parity_shafts = shafts(parity.root_element());
    let compact_shafts = shafts(root);
    assert_eq!(parity_shafts.len(), 3, "expected all three parity shafts");
    assert_eq!(compact_shafts.len(), parity_shafts.len());
    assert!(parity_shafts.iter().any(|shaft| shaft.len() > 4));
    for shaft in parity_shafts {
        assert!(compact_shafts.contains(&shaft), "missing shaft {shaft:?}");
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
#[cfg(feature = "parity-svg")]
fn compact_flowchart_projects_common_node_contours_and_keeps_their_labels() {
    let body = "\
flowchart LR
A[Plan] --> B(Check)
B --> C([Done])
C --> D{Choose}
D --> E((Loop))
E --> F[(Store)]
F --> G{{Prepare}}";
    let config = FLOWCHART_CONFIG.replace(
        "  flowchart:",
        "  themeVariables:\n    radius: 9\n  flowchart:",
    );
    let parity = render_with_config(
        &config,
        body,
        SvgRequest::default().with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity),
    )
    .unwrap();
    let compact = render_with_config(&config, body, compact_request()).unwrap();
    let parity = roxmltree::Document::parse(&parity).unwrap();
    let document = roxmltree::Document::parse(&compact).unwrap();
    let root = document.root_element();
    let nodes = root
        .children()
        .find(|node| node.attribute("data-scene-role") == Some("node"))
        .unwrap();
    let children: Vec<_> = nodes
        .children()
        .filter(roxmltree::Node::is_element)
        .collect();
    assert_eq!(children.len(), 15);
    let figures: std::collections::HashMap<_, _> = children
        .split_inclusive(|node| node.has_tag_name("text"))
        .map(|parts| (parts.last().unwrap().text().unwrap(), parts))
        .collect();
    let parity_node = |label| {
        parity
            .descendants()
            .find(|node| node.is_text() && node.text() == Some(label))
            .and_then(|node| {
                node.ancestors().find(|ancestor| {
                    ancestor.attribute("class").is_some_and(|classes| {
                        classes.split_ascii_whitespace().any(|name| name == "node")
                    })
                })
            })
            .unwrap()
    };
    let position = |node: roxmltree::Node<'_, '_>| -> [f64; 2] {
        node.attribute("transform")
            .unwrap()
            .trim_start_matches("translate(")
            .trim_end_matches(')')
            .split([',', ' '])
            .filter(|part| !part.is_empty())
            .map(|part| part.parse().unwrap())
            .collect::<Vec<_>>()
            .try_into()
            .unwrap()
    };
    let points = |polygon: roxmltree::Node<'_, '_>| {
        polygon
            .attribute("points")
            .unwrap()
            .split_ascii_whitespace()
            .map(|pair| {
                let (px, py) = pair.split_once(',').unwrap();
                [px.parse::<f64>().unwrap(), py.parse::<f64>().unwrap()]
            })
            .collect::<Vec<_>>()
    };

    for (label, expected) in [
        ("Plan", "rect"),
        ("Check", "rect"),
        ("Done", "rect"),
        ("Choose", "polygon"),
        ("Loop", "circle"),
        ("Store", "path"),
        ("Prepare", "polygon"),
    ] {
        let [shape, .., text] = figures[label] else {
            panic!("{label} must have a shape and caption");
        };
        assert!(shape.has_tag_name(expected), "{label}");
        assert!(text.has_tag_name("text"), "{label}");
    }
    assert_eq!(figures["Check"][0].attribute("rx"), Some("9"));
    let stadium = figures["Done"][0];
    let height = stadium.attribute("height").unwrap().parse::<f64>().unwrap();
    let radius = stadium.attribute("rx").unwrap().parse::<f64>().unwrap();
    assert!((2.0 * radius - height).abs() < 1e-6);
    let circle = parity_node("Loop").first_element_child().unwrap();
    assert_eq!(figures["Loop"][0].attribute("r"), circle.attribute("r"));
    for label in ["Choose", "Prepare"] {
        let node = parity_node(label);
        let source = node.first_element_child().unwrap();
        let [node_x, node_y] = position(node);
        let [offset_x, offset_y] = position(source);
        let expected = points(source);
        let actual = points(figures[label][0]);
        assert_eq!(actual.len(), expected.len());
        for ([actual_x, actual_y], [source_x, source_y]) in actual.into_iter().zip(expected) {
            assert!((actual_x - (node_x + offset_x + source_x)).abs() < 1e-5);
            assert!((actual_y - (node_y + offset_y + source_y)).abs() < 1e-5);
        }
    }
    let store = parity_node("Store");
    let [cylinder, rim, caption] = figures["Store"] else {
        panic!("the cylinder must paint its silhouette, rim, and caption in order");
    };
    let cylinder_path = path_segments(cylinder.attribute("d").unwrap());
    let rim_path = path_segments(rim.attribute("d").unwrap());
    assert_eq!(cylinder_path.iter().filter(|(op, _)| *op == 'A').count(), 2);
    assert_eq!(cylinder_path.last().map(|(op, _)| *op), Some('Z'));
    assert_eq!(rim_path.iter().filter(|(op, _)| *op == 'A').count(), 1);
    assert_eq!(inherited_attr(*rim, "fill"), Some("none"));
    assert!(inherited_attr(*cylinder, "marker-end").is_none());
    let label = store
        .children()
        .find(|node| node.attribute("class") == Some("label"))
        .unwrap();
    let label_y = caption.attribute("y").unwrap().parse::<f64>().unwrap();
    assert!((label_y - (position(store)[1] + position(label)[1])).abs() < 1e-5);
    let expected = shafts(parity.root_element());
    let actual = shafts(root);
    assert_eq!(actual.len(), expected.len());
    assert!(actual.iter().all(|shaft| expected.contains(shaft)));
    assert!(!compact.contains("<style"));
    assert!(!compact.contains("<foreignObject"));
}

#[cfg(feature = "layout-dagre")]
#[test]
fn compact_flowchart_zero_padding_keeps_the_circle_and_diamond_strokes() {
    let assert_contains = |view: [f64; 4], bounds: [f64; 4]| {
        let [left, top, width, height] = view;
        let [min_x, min_y, max_x, max_y] = bounds;
        assert!(
            left <= min_x + 1e-6
                && top <= min_y + 1e-6
                && left + width >= max_x - 1e-6
                && top + height >= max_y - 1e-6,
            "{view:?} must contain {bounds:?}"
        );
    };
    let render_shape = |body, tag, check: &dyn Fn(roxmltree::Node<'_, '_>, [f64; 4])| {
        let svg = render(body, compact_request()).unwrap();
        let document = roxmltree::Document::parse(&svg).unwrap();
        let root = document.root_element();
        let shape = root
            .descendants()
            .find(|node| node.has_tag_name(tag))
            .unwrap();
        check(shape, paint::view_box(root));
    };
    let number = |node: roxmltree::Node<'_, '_>, name| -> f64 {
        match name {
            "stroke-width" => inherited_attr(node, name),
            _ => node.attribute(name),
        }
        .unwrap()
        .parse()
        .unwrap()
    };
    render_shape("flowchart LR\nA((X))", "circle", &|circle, view| {
        let center_x = number(circle, "cx");
        let center_y = number(circle, "cy");
        let extent = number(circle, "r") + number(circle, "stroke-width") / 2.0;
        assert_contains(
            view,
            [
                center_x - extent,
                center_y - extent,
                center_x + extent,
                center_y + extent,
            ],
        );
    });
    render_shape("flowchart LR\nA{X}", "polygon", &|diamond, view| {
        let points: Vec<[f64; 2]> = diamond
            .attribute("points")
            .unwrap()
            .split_ascii_whitespace()
            .map(|pair| {
                let (x_text, y_text) = pair.split_once(',').unwrap();
                [x_text.parse().unwrap(), y_text.parse().unwrap()]
            })
            .collect();
        let (min_x, max_x) = (points[3][0], points[1][0]);
        let (min_y, max_y) = (points[2][1], points[0][1]);
        let width = max_x - min_x;
        let height = max_y - min_y;
        let radius = number(diamond, "stroke-width") / 2.0;
        let length = width.hypot(height);
        let (outset_x, outset_y) = (radius * length / height, radius * length / width);
        assert!(outset_x > radius && outset_x < 4.0 * radius);
        assert!(outset_y > radius && outset_y < 4.0 * radius);
        assert_contains(
            view,
            [
                min_x - outset_x,
                min_y - outset_y,
                max_x + outset_x,
                max_y + outset_y,
            ],
        );
    });
}

#[cfg(feature = "layout-dagre")]
#[test]
fn compact_flowchart_hard_shadows_follow_circle_diamond_and_cylinder_contours() {
    let body = "flowchart LR\nA((Loop)) --> B{Choose} --> C[(Store)]";
    let request = compact_request()
        .with_native_theme(ThemeSelection::preset(BuiltinPreset::Cyberpunk, None))
        .with_background(Color::TRANSPARENT);
    let svg = render(body, request.clone()).unwrap();
    let document = roxmltree::Document::parse(&svg).unwrap();
    let root = document.root_element();
    let layer = |role| {
        root.children()
            .find(|child| child.attribute("data-scene-role") == Some(role))
            .unwrap()
    };
    let depth = layer("depth");
    assert_eq!(depth.attribute("aria-hidden"), Some("true"));
    let shadows: Vec<_> = depth
        .children()
        .filter(roxmltree::Node::is_element)
        .collect();
    assert_eq!(
        shadows
            .iter()
            .map(|node| node.tag_name().name())
            .collect::<Vec<_>>(),
        ["circle", "circle", "polygon", "polygon", "path", "path"]
    );
    assert!(
        shadows
            .iter()
            .all(|shadow| inherited_attr(*shadow, "stroke").is_none())
    );
    let circle = layer("node").first_element_child().unwrap();
    assert_eq!(circle.attribute("r"), shadows[0].attribute("r"));
    assert_ne!(circle.attribute("cx"), shadows[0].attribute("cx"));
    for shadow in &shadows[4..] {
        let path = path_segments(shadow.attribute("d").unwrap());
        assert_eq!(path.last().map(|(op, _)| *op), Some('Z'));
    }

    let elements = document
        .descendants()
        .filter(roxmltree::Node::is_element)
        .count();
    let capped = |limit| {
        let mut request = request.clone();
        request.environment = request.environment.with_resource_policy(
            RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxSvgElements, limit)
                .unwrap(),
        );
        render(body, request)
    };
    assert_eq!(capped(elements).unwrap(), svg);
    assert!(matches!(
        capped(elements - 1),
        Err(RenderError::ResourceLimitExceeded(limit)) if limit.id == "max_svg_elements"
    ));
}

#[cfg(feature = "layout-dagre")]
#[test]
#[cfg(feature = "parity-svg")]
fn compact_flowchart_reuses_wrapped_literal_rows_and_charges_their_elements() {
    let config = FLOWCHART_CONFIG.replace(
        "    curve: linear",
        "    curve: linear\n    wrappingWidth: 72",
    );
    let source = "flowchart LR\nA[One two three four five six]";
    let parity = render_with_config(
        &config,
        source,
        SvgRequest::default().with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity),
    )
    .unwrap();
    let compact = render_with_config(&config, source, compact_request()).unwrap();
    let parity = roxmltree::Document::parse(&parity).unwrap();
    let compact_dom = roxmltree::Document::parse(&compact).unwrap();
    let (parity_rows, parity_baselines): (Vec<_>, Vec<_>) = parity
        .descendants()
        .filter(|node| {
            node.has_tag_name("tspan")
                && node.attribute("class").is_some_and(|class| {
                    class
                        .split_ascii_whitespace()
                        .any(|name| name == "text-outer-tspan")
                })
        })
        .map(|node| {
            let text = node
                .descendants()
                .filter(roxmltree::Node::is_text)
                .filter_map(|word| word.text())
                .collect::<String>();
            let em = |attribute| {
                node.attribute(attribute)
                    .unwrap()
                    .strip_suffix("em")
                    .unwrap()
                    .parse::<f64>()
                    .unwrap()
            };
            (text, em("y") + em("dy"))
        })
        .unzip();
    assert!(parity_rows.len() > 1);
    let mut rows = Vec::new();
    let mut positions = Vec::new();
    for label in compact_dom
        .descendants()
        .filter(|node| node.has_tag_name("text"))
    {
        rows.push(label.text().expect("literal row"));
        let y = label.attribute("y").unwrap().parse::<f64>().unwrap();
        let font_size = label.attribute("dy").unwrap().parse::<f64>().unwrap();
        positions.push((y + font_size) / font_size);
    }
    assert_eq!(rows, parity_rows);
    for (actual, expected) in positions.windows(2).zip(parity_baselines.windows(2)) {
        assert!(((actual[1] - actual[0]) - (expected[1] - expected[0])).abs() < 1e-6);
    }
    let elements = compact_dom
        .descendants()
        .filter(roxmltree::Node::is_element)
        .count();
    let render_capped = |maximum| {
        let mut request = compact_request();
        request.environment = request.environment.with_resource_policy(
            RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxSvgElements, maximum)
                .unwrap(),
        );
        render_with_config(&config, source, request)
    };
    assert_eq!(render_capped(elements).unwrap(), compact);
    let RenderError::ResourceLimitExceeded(limit) = render_capped(elements - 1).unwrap_err() else {
        panic!("expected the SVG element limit");
    };
    assert_eq!(
        (limit.id, limit.actual, limit.maximum),
        ("max_svg_elements", elements as u64, (elements - 1) as u64)
    );
}

#[cfg(feature = "layout-dagre")]
#[test]
#[cfg(feature = "parity-svg")]
fn compact_flowchart_keeps_the_native_label_weight() {
    let source = "flowchart LR\nA[Plan]";
    let theme = ThemeSelection::preset(BuiltinPreset::Monograph, None);
    let parity = render(
        source,
        SvgRequest::default()
            .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity)
            .with_native_theme(theme.clone()),
    )
    .unwrap();
    let compact = render(source, compact_request().with_native_theme(theme)).unwrap();
    let parity = roxmltree::Document::parse(&parity).unwrap();
    let compact = roxmltree::Document::parse(&compact).unwrap();

    assert!(parity.descendants().any(|node| {
        node.has_tag_name("style")
            && node
                .text()
                .is_some_and(|css| css.contains("#compact-flow{font-weight:600;}"))
    }));
    let label = compact
        .descendants()
        .find(|node| node.has_tag_name("text") && node.text() == Some("Plan"))
        .expect("expected the compact label");
    assert_eq!(inherited_attr(label, "font-weight"), Some("600"));
}

fn assert_compact_unsupported(result: Result<String, RenderError>, expected: &str) {
    let error = result.unwrap_err();
    let RenderError::Svg(merman_render::Error::UnsupportedSvgOutputProfile { profile, reason }) =
        error
    else {
        panic!("expected an unsupported output profile, got {error:?}");
    };
    assert_eq!(profile, SvgOutputProfile::NativeCompact);
    assert_eq!(reason, expected);
}

#[test]
#[cfg(feature = "parity-svg")]
fn compact_flowchart_paints_collapsed_subgraphs_for_each_layout() {
    let body =
        "flowchart LR\nsubgraph Hidden[Hidden]\nA[Plan]\nend\nHidden@{view: collapsed}\nB[Ship]";
    let configs = [
        #[cfg(feature = "layout-dagre")]
        FLOWCHART_CONFIG,
        #[cfg(feature = "layout-elk")]
        ELK_CONFIG,
        #[cfg(feature = "layout-shoal")]
        SHOAL_CONFIG,
    ];
    for config in configs {
        let parity = render_with_config(
            config,
            body,
            SvgRequest::default()
                .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity),
        )
        .unwrap();
        let parity = roxmltree::Document::parse(&parity).unwrap();
        assert!(
            parity.descendants().any(|node| {
                node.attribute("data-et") == Some("node")
                    && node.attribute("data-id") == Some("Hidden")
            }),
            "missing collapsed node for {config}"
        );
        let compact = render_with_config(config, body, compact_request()).unwrap();
        let compact = roxmltree::Document::parse(&compact).unwrap();
        let texts = compact
            .descendants()
            .filter(|node| node.has_tag_name("text"))
            .filter_map(|node| node.text())
            .collect::<Vec<_>>();
        assert_eq!(
            texts.iter().filter(|&&text| text == "Hidden").count(),
            1,
            "{config}"
        );
        assert!(
            !texts.contains(&"Plan") && texts.contains(&"Ship"),
            "{config}"
        );
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn compact_flowchart_dagre_refuses_empty_subgraphs() {
    let body = "flowchart LR\nsubgraph Empty[Empty]\nend\nB[Ship]";
    #[cfg(feature = "parity-svg")]
    {
        let parity = render(body, SvgRequest::default()).unwrap();
        let parity = roxmltree::Document::parse(&parity).unwrap();
        assert!(parity.descendants().any(|node| {
            node.attribute("data-et") == Some("node") && node.attribute("data-id") == Some("Empty")
        }));
    }
    assert_compact_unsupported(render(body, compact_request()), "flowchart-empty-cluster");
}

#[cfg(feature = "layout-dagre")]
#[test]
fn compact_flowchart_refuses_native_canvas_gradients() {
    let document = serde_json::json!({
        "schema_version": 2,
        "extends": "monograph",
        "roles": { "canvas": {
            "kind": "linear_gradient",
            "stops": [
                { "offset": 0.0, "color": "#E7EFF7" },
                { "offset": 1.0, "color": "#C3D5E7" },
            ],
        } },
    });
    let theme = ThemeSelection::compiled(
        ThemeCompiler::new()
            .compile_json(&serde_json::to_vec(&document).unwrap(), None)
            .unwrap(),
    );
    let source = "flowchart LR\nA[Plan] --> B[Ship]";
    #[cfg(feature = "parity-svg")]
    {
        let parity = render(
            source,
            SvgRequest::default().with_native_theme(theme.clone()),
        )
        .unwrap();
        assert!(parity.contains("-merman-canvas-base"));
    }
    assert_compact_unsupported(
        render(source, compact_request().with_native_theme(theme)),
        "flowchart-canvas-paint",
    );
}

#[cfg(feature = "layout-dagre")]
#[test]
fn compact_flowchart_admits_original_presets_on_a_transparent_canvas() {
    let source = "flowchart LR\nA[Plan] --> B[Ship]";
    for (preset, arrow_path) in [
        (BuiltinPreset::Blueprint, "M1 1 L10 5 L1 9"),
        (BuiltinPreset::Cyberpunk, "M0 1 L10 5 L0 9 L2.5 5 Z"),
    ] {
        let request = compact_request().with_native_theme(ThemeSelection::preset(preset, None));
        for request in [
            request.clone(),
            request.clone().with_background(Color::rgb(18, 52, 86)),
            request.clone().with_background(Color::rgba(18, 52, 86, 1)),
        ] {
            assert_compact_unsupported(render(source, request), "flowchart-canvas-texture");
        }

        let transparent = Color::rgba(18, 52, 86, 0);
        let theme_doc = serde_json::json!({
            "schema_version": 2,
            "extends": preset.as_str(),
            "roles": { "canvas": transparent },
        });
        let canvas_theme = ThemeCompiler::new()
            .compile_json(&serde_json::to_vec(&theme_doc).unwrap(), None)
            .unwrap();
        let flat_view_box = (preset == BuiltinPreset::Cyberpunk).then(|| {
            let mut flat_doc = theme_doc;
            flat_doc["form"] = serde_json::json!({"elevation": "flat"});
            let flat_theme = ThemeCompiler::new()
                .compile_json(&serde_json::to_vec(&flat_doc).unwrap(), None)
                .unwrap();
            let svg = render(
                source,
                compact_request().with_native_theme(ThemeSelection::compiled(flat_theme)),
            )
            .unwrap();
            let document = roxmltree::Document::parse(&svg).unwrap();
            let root = document.root_element();
            assert!(
                !root
                    .children()
                    .any(|node| node.attribute("data-scene-role") == Some("depth"))
            );
            paint::view_box(root)
        });
        for request in [
            request.with_background(transparent),
            compact_request().with_native_theme(ThemeSelection::compiled(canvas_theme)),
        ] {
            let svg = render(source, request).unwrap();
            let document = roxmltree::Document::parse(&svg).unwrap();
            let root = document.root_element();
            paint::assert_transparent_scene(root);
            assert!(
                root.descendants()
                    .any(|node| node.has_tag_name("text") && node.text() == Some("Ship"))
            );
            let glyph = paint::endpoint_glyph(root);
            assert_path(glyph, arrow_path);
            let stroke = inherited_attr(glyph, "stroke").expect("expected painted arrow outline");
            assert_ne!(stroke, "none");
            if preset == BuiltinPreset::Blueprint {
                assert_eq!(inherited_attr(glyph, "fill"), Some("none"));
                assert_eq!(glyph.attribute("stroke-linecap"), Some("round"));
                assert_eq!(glyph.attribute("stroke-linejoin"), Some("round"));
                assert!(
                    !root
                        .children()
                        .any(|node| node.attribute("data-scene-role") == Some("depth"))
                );
            } else {
                assert_eq!(inherited_attr(glyph, "fill"), Some(stroke));
                paint::assert_cyberpunk_shadows(root, 2);
                let [left, top, width, height] = paint::view_box(root);
                let [flat_left, flat_top, flat_width, flat_height] = flat_view_box.unwrap();
                assert!(left < flat_left && left + width > flat_left + flat_width);
                assert!(top + height > flat_top + flat_height);
            }
        }
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn compact_flowchart_transparent_canvas_rejects_blurred_elevation() {
    let source = "flowchart LR\nA[Plan] --> B[Ship]";
    let blurred_theme = ThemeCompiler::new()
        .compile_json(
            br#"{"schema_version":2,"extends":"cyberpunk","form":{"elevation":"soft"}}"#,
            None,
        )
        .unwrap();
    let request = compact_request()
        .with_native_theme(ThemeSelection::compiled(blurred_theme))
        .with_background(Color::TRANSPARENT);
    assert_compact_unsupported(render(source, request), "flowchart-native-material");
}

#[test]
#[cfg(feature = "parity-svg")]
fn compact_flowchart_places_caption_rows_at_the_parity_anchor() {
    let source = "flowchart LR\nA[Plan] -->|Review before<br/>ticket &amp; ship| B[Done]";
    let translate = |node: roxmltree::Node<'_, '_>| -> [f64; 2] {
        node.attribute("transform")
            .unwrap()
            .strip_prefix("translate(")
            .unwrap()
            .strip_suffix(')')
            .unwrap()
            .split([',', ' '])
            .filter(|part| !part.is_empty())
            .map(|part| part.parse().unwrap())
            .collect::<Vec<_>>()
            .try_into()
            .unwrap()
    };
    for config in [
        #[cfg(feature = "layout-dagre")]
        FLOWCHART_CONFIG,
        #[cfg(feature = "layout-elk")]
        ELK_CONFIG,
        #[cfg(feature = "layout-shoal")]
        SHOAL_CONFIG,
    ] {
        let parity = render_with_config(
            config,
            source,
            SvgRequest::default()
                .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity),
        )
        .unwrap();
        let compact = render_with_config(config, source, compact_request()).unwrap();
        let parity = roxmltree::Document::parse(&parity).unwrap();
        let compact = roxmltree::Document::parse(&compact).unwrap();
        let original = parity
            .descendants()
            .find(|node| {
                node.attribute("class") == Some("edgeLabel")
                    && node.attribute("transform").is_some()
            })
            .unwrap();
        let original_label = original.first_element_child().unwrap();
        let [edge_x, edge_y] = translate(original);
        let [label_x, label_y] = translate(original_label);
        let original_rows: Vec<_> = original_label
            .descendants()
            .filter(|node| node.attribute("class") == Some("row text-outer-tspan"))
            .collect();
        let root = compact.root_element();
        let group = root
            .children()
            .find(|node| node.attribute("data-scene-role") == Some("edge-label"))
            .unwrap();
        assert_eq!(
            group
                .prev_sibling_element()
                .unwrap()
                .attribute("data-scene-role"),
            Some("edge")
        );
        assert_eq!(
            group
                .next_sibling_element()
                .unwrap()
                .attribute("data-scene-role"),
            Some("node")
        );
        let plate = group.first_element_child().unwrap();
        assert!(plate.has_tag_name("rect"));
        assert_eq!(plate.attribute("fill-opacity"), None);
        let label = group.last_element_child().unwrap();
        assert!(label.has_tag_name("text"));
        let size = inherited_attr(label, "font-size")
            .unwrap()
            .strip_suffix("px")
            .unwrap()
            .parse::<f64>()
            .unwrap();
        let rows: Vec<_> = label
            .children()
            .filter(roxmltree::Node::is_element)
            .collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows.len(), original_rows.len());
        let em = |row: roxmltree::Node<'_, '_>, attribute| {
            row.attribute(attribute)
                .unwrap()
                .strip_suffix("em")
                .unwrap()
                .parse::<f64>()
                .unwrap()
        };
        for ((row, original), expected) in rows
            .into_iter()
            .zip(original_rows)
            .zip(["Review before", "ticket & ship"])
        {
            assert!(row.has_tag_name("tspan"));
            assert_eq!(row.text(), Some(expected));
            assert_eq!(
                row.text().unwrap(),
                original
                    .children()
                    .filter_map(|word| word.text())
                    .collect::<String>(),
            );
            let coordinate = |attribute| row.attribute(attribute).unwrap().parse::<f64>().unwrap();
            assert!((coordinate("x") - (edge_x + label_x)).abs() < 1e-6);
            let original_baseline =
                edge_y + label_y + (em(original, "y") + em(original, "dy")) * size;
            assert!((coordinate("y") + coordinate("dy") - original_baseline).abs() < 1e-6);
        }
        assert_eq!(shafts(root), shafts(parity.root_element()));
        assert!(
            !root
                .descendants()
                .any(|node| node.has_tag_name("style") || node.has_tag_name("foreignObject"))
        );
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn compact_flowchart_refuses_a_markdown_edge_label_without_falling_back() {
    let source = concat!("flowchart LR\nA[Plan] -->", r#"|"`**Review**`"| B[Ship]"#);
    #[cfg(feature = "parity-svg")]
    {
        let parity = render(source, SvgRequest::default()).unwrap();
        assert!(parity.contains("Review"));
    }
    assert_compact_unsupported(
        render(source, compact_request()),
        "flowchart-edge-label-text",
    );
}

#[cfg(feature = "layout-dagre")]
#[test]
fn compact_flowchart_refuses_interactive_nodes() {
    let source = "flowchart LR\nA[Plan] --> B[Ship]\nclick A href \"https://example.org/\"";
    let error = render(source, compact_request()).unwrap_err();
    assert!(matches!(
        error,
        RenderError::Svg(merman_render::Error::UnsupportedSvgOutputProfile {
            profile: SvgOutputProfile::NativeCompact,
            ..
        })
    ));
}

#[cfg(feature = "layout-dagre")]
#[test]
fn compact_flowchart_checks_the_exact_svg_byte_boundary() {
    let source = "flowchart LR\nA[Plan] --> B[Ship] --- C[Done]";
    let expected = render(source, compact_request()).unwrap();
    let render_capped = |maximum| {
        let mut request = compact_request();
        request.environment = request.environment.with_resource_policy(
            RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxSvgBytes, maximum)
                .unwrap(),
        );
        render(source, request)
    };
    assert_eq!(render_capped(expected.len()).unwrap(), expected);
    let RenderError::ResourceLimitExceeded(limit) = render_capped(expected.len() - 1).unwrap_err()
    else {
        panic!("expected the SVG byte limit");
    };
    assert_eq!(limit.id, "max_svg_bytes");
}

#[cfg(feature = "layout-elk")]
#[test]
#[cfg(feature = "parity-svg")]
fn compact_flowchart_elk_keeps_straight_shafts_and_marker_contacts() {
    for direction in ["LR", "TB", "RL", "BT"] {
        let body = format!("flowchart {direction}\nA[Plan] --> B[Ship] --- C[Done]");
        let parity = render_with_config(
            ELK_CONFIG,
            &body,
            SvgRequest::default()
                .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity),
        )
        .unwrap();
        let compact = render_with_config(ELK_CONFIG, &body, compact_request()).unwrap();
        let parity = roxmltree::Document::parse(&parity).unwrap();
        let compact = roxmltree::Document::parse(&compact).unwrap();
        let parity = parity.root_element();
        let compact = compact.root_element();
        let parity_shafts = shafts(parity);
        assert_eq!(parity_shafts.len(), 2, "{direction}");
        assert!(parity_shafts.iter().all(|shaft| shaft.len() == 4));
        assert_eq!(shafts(compact), parity_shafts, "{direction}");
        assert_eq!(compact.attribute("viewBox"), parity.attribute("viewBox"));
        assert!(!compact.descendants().any(|node| {
            node.has_tag_name("foreignObject") || node.attribute("data-points").is_some()
        }));

        let mut parity_edges = shaft_nodes(parity);
        let mut compact_edges = shaft_nodes(compact);
        let parity_marker =
            referenced_marker(parity, parity_edges.next().unwrap(), "marker-end").unwrap();
        let compact_marker =
            referenced_marker(compact, compact_edges.next().unwrap(), "marker-end").unwrap();
        for attr in [
            "viewBox",
            "refX",
            "refY",
            "markerUnits",
            "markerWidth",
            "markerHeight",
            "orient",
        ] {
            assert_eq!(
                compact_marker.attribute(attr),
                parity_marker.attribute(attr)
            );
        }
        for open in [parity_edges.next().unwrap(), compact_edges.next().unwrap()] {
            assert!(inherited_attr(open, "marker-start").is_none());
            assert!(inherited_attr(open, "marker-end").is_none());
        }
    }
}

#[cfg(feature = "layout-elk")]
#[test]
fn compact_flowchart_elk_explicit_rounded_keeps_the_default_shaft() {
    let body = "flowchart LR\nA[Plan] --> B[Ship]";
    let default = render_with_config(ELK_CONFIG, body, compact_request()).unwrap();
    let rounded = format!("{body}\nlinkStyle 0 interpolate rounded");
    let explicit = render_with_config(ELK_CONFIG, &rounded, compact_request()).unwrap();
    assert_eq!(explicit, default);
}

#[cfg(feature = "layout-elk")]
#[test]
fn compact_flowchart_elk_refuses_rounded_bends_and_line_hops() {
    let line_hops = ELK_CONFIG.replace("lineHops: false", "lineHops: true");
    let bent = "flowchart TB\nA[Plan] --> Z[Ship]\nB[Check] --> Z\nC[Read] --> Z\nlinkStyle 0 interpolate rounded";
    #[cfg(feature = "parity-svg")]
    {
        let parity = render_with_config(ELK_CONFIG, bent, SvgRequest::default()).unwrap();
        let parity = roxmltree::Document::parse(&parity).unwrap();
        assert!(shaft_nodes(parity.root_element()).any(|shaft| {
            shaft
                .attribute("d")
                .is_some_and(|path| path_segments(path).iter().any(|(op, _)| *op == 'Q'))
        }));
    }
    for (config, body, expected) in [
        (ELK_CONFIG, bent, "flowchart-elk-straight-painted-route"),
        (
            &line_hops,
            "flowchart LR\nA[Plan] --> B[Ship]",
            "flowchart-elk-line-hops",
        ),
    ] {
        let error = render_with_config(config, body, compact_request()).unwrap_err();
        assert!(
            matches!(error, RenderError::Svg(merman_render::Error::UnsupportedSvgOutputProfile {
            profile: SvgOutputProfile::NativeCompact,
            reason,
        }) if reason == expected),
            "{error:?}"
        );
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn compact_flowchart_shoal_uses_prepared_radii_for_parallel_ports() {
    let config = SHOAL_CONFIG.replace(
        "  flowchart:",
        "  themeVariables:\n    radius: 0\n  flowchart:",
    );
    let theme = ThemeCompiler::new()
        .compile_json(
            br#"{"schema_version":2,"extends":"monograph","form":{"radius":24}}"#,
            None,
        )
        .map(ThemeSelection::compiled)
        .unwrap();
    let compact = compact_request()
        .with_native_theme(theme.clone())
        .with_background(Color::TRANSPARENT);
    let single = "flowchart LR\nA(Plan) --- B(Ship)";
    render_with_config(&config, single, compact.clone()).unwrap();

    let parallel = format!("{single}\nA --- B\nA --- B\nA --- B\nA --- B\nA --- B");
    let compact = render_with_config(&config, &parallel, compact).unwrap();
    let compact = roxmltree::Document::parse(&compact).unwrap();
    let compact_shafts = shafts(compact.root_element());
    assert_eq!(compact_shafts.len(), 6);
    #[cfg(feature = "parity-svg")]
    {
        let parity = render_with_config(
            &config,
            &parallel,
            SvgRequest::default()
                .with_native_theme(theme)
                .with_background(Color::TRANSPARENT),
        )
        .unwrap();
        let parity = roxmltree::Document::parse(&parity).unwrap();
        assert_eq!(compact_shafts, shafts(parity.root_element()));
    }
    #[cfg(not(feature = "parity-svg"))]
    let _ = theme;
}

#[cfg(feature = "layout-shoal")]
#[test]
#[cfg(feature = "parity-svg")]
fn compact_flowchart_shoal_cuts_out_a_transparent_caption_with_exact_limits() {
    let source = "flowchart LR\nA[Plan] -->|Review| B[Check]\nB --> C[Ship]";
    let theme = ThemeCompiler::new()
        .compile_json(
            br#"{"schema_version":2,"extends":"monograph","form":{"edge_label_bg":"transparent"}}"#,
            None,
        )
        .unwrap();
    let request = compact_request()
        .with_native_theme(ThemeSelection::compiled(theme))
        .with_background(Color::TRANSPARENT);
    let parity = render_with_config(
        SHOAL_CONFIG,
        source,
        request
            .clone()
            .with_output_profile(SvgOutputProfile::MermaidV12Parity),
    )
    .unwrap();
    assert!(parity.contains("#compact-flow{font-weight:600;}"));
    let svg = render_with_config(SHOAL_CONFIG, source, request.clone()).unwrap();
    let document = roxmltree::Document::parse(&svg).unwrap();
    let root = document.root_element();
    let paths: Vec<_> = shaft_nodes(root).collect();
    assert_eq!(paths.len(), 2);
    let clip = root
        .descendants()
        .find(|node| node.has_tag_name("clipPath"))
        .unwrap();
    let id = clip.attribute("id").unwrap();
    assert!(id.starts_with("compact-flow-scene-window-"));
    assert_eq!(
        paths[0].attribute("clip-path"),
        Some(format!("url(#{id})").as_str())
    );
    assert!(paths[1].attribute("clip-path").is_none());
    assert_eq!(
        clip.first_element_child().unwrap().attribute("clip-rule"),
        Some("evenodd")
    );
    let label = root
        .children()
        .find(|node| node.attribute("data-scene-role") == Some("edge-label"))
        .unwrap();
    assert!(!label.children().any(|node| node.has_tag_name("rect")));
    assert_eq!(
        inherited_attr(label.first_element_child().unwrap(), "font-weight"),
        Some("600")
    );
    assert!(
        label
            .descendants()
            .any(|node| node.has_tag_name("tspan") && node.text() == Some("Review"))
    );
    for (limit, actual, name) in [
        (
            ResourceLimitId::MaxSvgElements,
            root.descendants()
                .filter(roxmltree::Node::is_element)
                .count(),
            "max_svg_elements",
        ),
        (ResourceLimitId::MaxSvgBytes, svg.len(), "max_svg_bytes"),
    ] {
        let render_capped = |maximum| {
            let mut request = request.clone();
            request.environment = request.environment.with_resource_policy(
                RenderResourcePolicy::unbounded_for_trusted_input()
                    .with_limit(limit, maximum)
                    .unwrap(),
            );
            render_with_config(SHOAL_CONFIG, source, request)
        };
        assert_eq!(render_capped(actual).unwrap(), svg);
        assert!(matches!(
            render_capped(actual - 1),
            Err(RenderError::ResourceLimitExceeded(error)) if error.id == name
        ));
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn compact_flowchart_shoal_uses_the_automatic_caption_plate_on_transparent_dark_canvas() {
    use merman::theme::Appearance;

    let source = "flowchart LR\nA[Plan] -->|Review| B[Check]";
    let request = compact_request()
        .with_native_theme(ThemeSelection::preset(
            BuiltinPreset::Monograph,
            Some(Appearance::Dark),
        ))
        .with_background(Color::TRANSPARENT);
    let svg = render_with_config(SHOAL_CONFIG, source, request).unwrap();
    let doc = roxmltree::Document::parse(&svg).unwrap();
    let root = doc.root_element();
    let label = root
        .children()
        .find(|node| node.attribute("data-scene-role") == Some("edge-label"))
        .unwrap();
    let plate = label
        .children()
        .find(|node| node.has_tag_name("rect"))
        .unwrap();
    let text = label
        .children()
        .find(|node| node.has_tag_name("text"))
        .unwrap();
    let fill = Color::parse(inherited_attr(plate, "fill").unwrap()).unwrap();
    let ink = Color::parse(inherited_attr(text, "fill").unwrap()).unwrap();
    let opacity: f64 = plate.attribute("fill-opacity").unwrap().parse().unwrap();
    let radius: f64 = plate.attribute("rx").unwrap().parse().unwrap();
    assert_eq!(opacity, 0.88);
    assert!(radius > 0.0 && radius <= 10.0);
    for host in [Color::rgb(0, 0, 0), Color::rgb(255, 255, 255)] {
        assert!(ink.contrast(fill.composite(host, opacity)) >= 3.0);
    }
    let shaft = shaft_nodes(root).next().unwrap();
    let clip = shaft.attribute("clip-path").unwrap();
    let id = clip
        .strip_prefix("url(#")
        .unwrap()
        .strip_suffix(')')
        .unwrap();
    assert!(
        root.descendants()
            .any(|node| node.has_tag_name("clipPath") && node.attribute("id") == Some(id))
    );
}

#[cfg(feature = "layout-shoal")]
#[test]
#[cfg(feature = "parity-svg")]
fn shoal_auto_caption_reserves_a_shaft_window_on_a_translucent_canvas() {
    let source = "flowchart LR\nA[Plan] -->|Review| B[Check]";
    for profile in [
        SvgOutputProfile::MermaidV12Parity,
        SvgOutputProfile::NativeCompact,
    ] {
        for alpha in [128, 255] {
            let background = Color::rgba(241, 238, 226, alpha);
            let request = SvgRequest::default()
                .with_output_profile(profile)
                .with_native_theme(ThemeSelection::preset(BuiltinPreset::Monograph, None))
                .with_background(background);
            let svg = render_with_config(SHOAL_CONFIG, source, request).unwrap();
            let doc = roxmltree::Document::parse(&svg).unwrap();
            let root = doc.root_element();
            let shaft = shaft_nodes(root).next().unwrap();
            let expected_window = alpha < u8::MAX;
            let clip = shaft
                .attribute("clip-path")
                .and_then(|reference| reference.strip_prefix("url(#"))
                .and_then(|reference| reference.strip_suffix(')'));
            assert_eq!(clip.is_some(), expected_window, "{profile:?} {alpha}");
            if let Some(id) = clip {
                assert!(root.descendants().any(|node| {
                    node.has_tag_name("clipPath")
                        && node.attribute("id") == Some(id)
                        && node.first_element_child().unwrap().attribute("clip-rule")
                            == Some("evenodd")
                }));
            }
            assert!(
                root.descendants().any(|node| {
                    node.has_tag_name("rect")
                        && inherited_attr(node, "fill") == Some("#F1EEE2")
                        && node.attribute("fill-opacity") == expected_window.then_some("0.88")
                        && node.attribute("rx").is_some()
                }),
                "{profile:?} {alpha}"
            );
        }
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn compact_shoal_uses_surface_ink_for_shafts_and_markers() {
    let source = "flowchart LR\nsubgraph S[Dark bay]\nA[In] --> B[Out]\nend\nX[Start] --> A\nY[Left] --> Z[Right]";
    let theme = ThemeCompiler::new()
        .compile_json(
            br##"{"schema_version":2,"extends":"studio","roles":{"canvas":"#FFFFFF","surface.container":"#111827","stroke.connector":"#18202B"},"form":{"elevation":"flat","marker_style":"filled"}}"##,
            None,
        )
        .unwrap();
    let svg = render_with_config(
        SHOAL_CONFIG,
        source,
        compact_request().with_native_theme(ThemeSelection::compiled(theme)),
    )
    .unwrap();
    let doc = roxmltree::Document::parse(&svg).unwrap();
    let root = doc.root_element();
    let paths: Vec<_> = shaft_nodes(root).collect();
    assert_eq!(paths.len(), 3);
    assert_eq!(
        paths
            .iter()
            .filter(|&&path| inherited_attr(path, "stroke") == Some("#FFFFFF"))
            .count(),
        1
    );
    for &path in &paths {
        let ink = inherited_attr(path, "stroke").unwrap();
        let glyph = referenced_marker(root, path, "marker-end")
            .unwrap()
            .first_element_child()
            .unwrap();
        assert_eq!(inherited_attr(glyph, "fill"), Some(ink));
        assert!(inherited_attr(glyph, "stroke").is_none_or(|stroke| stroke == "none"));
    }
    let crossing = paths
        .iter()
        .find_map(|path| {
            let group = path.next_sibling_element()?;
            let reference = group.attribute("clip-path")?;
            let id = reference
                .strip_prefix("url(#compact-flow-scene-surface-")?
                .strip_suffix(')')?;
            Some((*path, group, format!("compact-flow-scene-surface-{id}")))
        })
        .expect("expected a clipped copy of the crossing shaft");
    let (base, group, clip) = crossing;
    let layer = group.first_element_child().unwrap();
    assert_eq!(inherited_attr(base, "stroke"), Some("#18202B"));
    assert_path(layer, base.attribute("d").unwrap());
    assert_eq!(inherited_attr(layer, "stroke"), Some("#FFFFFF"));
    assert!(
        root.descendants().any(
            |node| node.has_tag_name("clipPath") && node.attribute("id") == Some(clip.as_str())
        )
    );
    let glyph = referenced_marker(root, layer, "marker-end")
        .unwrap()
        .first_element_child()
        .unwrap();
    assert_eq!(inherited_attr(glyph, "fill"), Some("#FFFFFF"));
    assert_eq!(
        root.descendants()
            .filter(|node| node.has_tag_name("marker"))
            .count(),
        2
    );
}

#[cfg(feature = "layout-elk")]
#[test]
fn compact_flowchart_elk_route_work_ceiling_records_emit() {
    let source = format!("{ELK_CONFIG}flowchart LR\nA[Plan] --- B[Ship]");
    let renderer = Renderer::new();
    let render = |policy, control| {
        let mut request = compact_request();
        request.environment = request.environment.with_resource_policy(policy);
        renderer.render(RenderRequest::svg(&source, control, request))
    };
    let resources = RenderResourcePolicy::unbounded_for_trusted_input();
    let RenderOutput::Svg(Some(baseline)) = render(resources, OperationControl::new()).unwrap()
    else {
        panic!("expected standalone SVG");
    };
    let document = roxmltree::Document::parse(baseline.svg()).unwrap();
    let root = document.root_element();
    let line = shafts(root);
    assert_eq!(line.len(), 1);
    assert_eq!(line[0].len(), 4);
    let commands = line[0].len() / 2;
    let elements = document
        .descendants()
        .filter(roxmltree::Node::is_element)
        .count();
    let text_work: usize = root
        .descendants()
        .filter(|node| node.has_tag_name("text"))
        .map(|node| node.text().unwrap().len().div_ceil(64))
        .sum();
    let group_attribute_work: usize = root
        .children()
        .filter(|node| node.has_tag_name("g"))
        .map(|group| group.children().filter(roxmltree::Node::is_element).count())
        .filter(|&items| items >= 2)
        .map(|items| 3 * items)
        .sum();
    // After ELK's route batch, Compact collects the shaft commands, scans groups for
    // shared attributes, and serializes elements, path commands and labels.
    let scene_work = elements + commands + text_work + group_attribute_work;
    let work_after_route = baseline.evidence().layout_work_units() - commands - scene_work;
    let maximum = work_after_route - 1;
    let capped = resources
        .with_limit(ResourceLimitId::MaxLayoutWorkUnits, maximum)
        .unwrap();
    let control = OperationControl::new();
    let RenderError::ResourceLimitExceeded(error) = render(capped, control.clone()).unwrap_err()
    else {
        panic!("expected an ELK route work limit");
    };
    assert_eq!(error.id, "max_layout_work_units");
    assert_eq!(error.phase, "layout_model");
    assert_eq!(
        (error.actual, error.maximum),
        (work_after_route as u64, maximum as u64)
    );
    let Err(OperationLedgerError::ResourceLimitExceeded(terminal)) =
        control.terminal_checkpoint_at(OperationPhase::Layout)
    else {
        panic!("expected the sticky route work terminal");
    };
    assert_eq!(terminal.phase, OperationPhase::Emit);
    assert_eq!(terminal.provenance.domain, OperationResourceDomain::Render);
}

#[cfg(feature = "layout-elk")]
#[test]
fn compact_flowchart_elk_checks_exact_output_limits() {
    let body = "flowchart LR\nA[Plan] --> B[Ship] --- C[Done]";
    let expected = render_with_config(ELK_CONFIG, body, compact_request()).unwrap();
    let element_count = roxmltree::Document::parse(&expected)
        .unwrap()
        .descendants()
        .filter(roxmltree::Node::is_element)
        .count();
    for (limit, maximum, id) in [
        (
            ResourceLimitId::MaxSvgBytes,
            expected.len(),
            "max_svg_bytes",
        ),
        (
            ResourceLimitId::MaxSvgElements,
            element_count,
            "max_svg_elements",
        ),
    ] {
        let render_capped = |maximum| {
            let mut request = compact_request();
            request.environment = request.environment.with_resource_policy(
                RenderResourcePolicy::unbounded_for_trusted_input()
                    .with_limit(limit, maximum)
                    .unwrap(),
            );
            render_with_config(ELK_CONFIG, body, request)
        };
        assert_eq!(render_capped(maximum).unwrap(), expected);
        let RenderError::ResourceLimitExceeded(error) = render_capped(maximum - 1).unwrap_err()
        else {
            panic!("expected {id}");
        };
        assert_eq!(error.id, id);
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
#[cfg(feature = "parity-svg")]
fn compact_flowchart_shoal_keeps_scoped_markers_and_viewport_in_all_directions() {
    for direction in ["LR", "TB", "RL", "BT"] {
        let body = format!("flowchart {direction}\nA[Plan] --> B[Ship] --- C[Done]");
        let parity = render_with_config(
            SHOAL_CONFIG,
            &body,
            SvgRequest::default()
                .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity),
        )
        .unwrap();
        let compact = render_with_config(SHOAL_CONFIG, &body, compact_request()).unwrap();
        let parity = roxmltree::Document::parse(&parity).unwrap();
        let compact = roxmltree::Document::parse(&compact).unwrap();
        let root = compact.root_element();
        assert_eq!(
            root.attribute("viewBox"),
            parity.root_element().attribute("viewBox")
        );
        let shafts: Vec<_> = shaft_nodes(root).collect();
        assert_eq!(shafts.len(), 2, "{direction}");
        for &shaft in &shafts {
            assert!(
                inherited_attr(shaft, "marker-start").is_none(),
                "{direction}"
            );
        }
        let marker = root
            .descendants()
            .find(|node| node.has_tag_name("marker"))
            .unwrap();
        let marker_id = marker.attribute("id").unwrap();
        assert!(marker_id.starts_with("compact-flow-"));
        let marker_ref = format!("url(#{marker_id})");
        assert_eq!(
            inherited_attr(shafts[0], "marker-end"),
            Some(marker_ref.as_str())
        );
        assert!(
            inherited_attr(shafts[1], "marker-end").is_none(),
            "{direction}"
        );
        assert!(!root.descendants().any(|node| {
            node.has_tag_name("foreignObject")
                || node.has_tag_name("style")
                || node.attribute("data-points").is_some()
        }));
        for label in ["Plan", "Ship", "Done"] {
            assert!(
                root.descendants()
                    .any(|node| { node.has_tag_name("text") && node.text() == Some(label) })
            );
        }
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn compact_flowchart_shoal_keeps_parallel_occurrences_and_bent_shafts() {
    let body = "flowchart LR\nA[Plan] --> B[Ship]\nA --- B\nB --> C[Done]\nC --- A";
    let compact = render_with_config(SHOAL_CONFIG, body, compact_request()).unwrap();
    let compact = roxmltree::Document::parse(&compact).unwrap();
    let shafts: Vec<_> = shaft_nodes(compact.root_element()).collect();
    assert_eq!(shafts.len(), 4);
    assert_eq!(
        shafts
            .iter()
            .map(|&shaft| inherited_attr(shaft, "marker-end").is_some())
            .collect::<Vec<_>>(),
        [true, false, true, false]
    );
    let segments = |i: usize| path_segments(shafts[i].attribute("d").unwrap());
    assert_ne!(segments(0), segments(1));
    assert!(segments(3).iter().filter(|(op, _)| *op == 'L').count() > 1);
}

#[cfg(feature = "layout-shoal")]
#[test]
fn compact_flowchart_shoal_combines_wrapped_rows_and_hard_shadows() {
    let config = SHOAL_CONFIG.replace(
        "    curve: linear",
        "    curve: linear\n    wrappingWidth: 72",
    );
    let body = "flowchart LR\nA[One two three four five six] --> B[Ship] --- C[Done]";
    let themed = |request: SvgRequest| {
        request
            .with_native_theme(ThemeSelection::preset(BuiltinPreset::Cyberpunk, None))
            .with_background(Color::TRANSPARENT)
    };
    let compact = render_with_config(&config, body, themed(compact_request())).unwrap();
    let compact_dom = roxmltree::Document::parse(&compact).unwrap();
    let root = compact_dom.root_element();
    paint::assert_transparent_scene(root);
    paint::assert_cyberpunk_shadows(root, 3);
    assert_path(paint::endpoint_glyph(root), "M0 1 L10 5 L0 9 L2.5 5 Z");
    let compact_shafts = shafts(root);
    assert_eq!(compact_shafts.len(), 2);
    #[cfg(feature = "parity-svg")]
    {
        let parity = render_with_config(&config, body, themed(SvgRequest::default())).unwrap();
        let parity = roxmltree::Document::parse(&parity).unwrap();
        assert_eq!(compact_shafts, shafts(parity.root_element()));
    }

    let rows: Vec<_> = root
        .descendants()
        .filter(|node| node.has_tag_name("text"))
        .filter_map(|node| node.text())
        .filter(|text| !matches!(*text, "Ship" | "Done"))
        .collect();
    assert!(rows.len() > 1);
    assert_eq!(rows.join(" "), "One two three four five six");

    let elements = root
        .descendants()
        .filter(roxmltree::Node::is_element)
        .count();
    let render_capped = |maximum| {
        let mut request = themed(compact_request());
        request.environment = request.environment.with_resource_policy(
            RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxSvgElements, maximum)
                .unwrap(),
        );
        render_with_config(&config, body, request)
    };
    assert_eq!(render_capped(elements).unwrap(), compact);
    let RenderError::ResourceLimitExceeded(limit) = render_capped(elements - 1).unwrap_err() else {
        panic!("expected the SVG element limit");
    };
    assert_eq!(
        (limit.id, limit.actual, limit.maximum),
        ("max_svg_elements", elements as u64, (elements - 1) as u64)
    );
}

#[cfg(feature = "layout-shoal")]
#[test]
#[cfg(feature = "parity-svg")]
#[cfg(feature = "rough-svg")]
fn compact_flowchart_shoal_refuses_sketch_shafts_with_no_authored_curve() {
    let theme = ThemeSelection::compiled(
        ThemeCompiler::new()
            .compile_json(
                br#"{"schema_version":2,"extends":"blueprint","form":{"edge_style":"sketch"}}"#,
                None,
            )
            .unwrap(),
    );
    let themed = |request: SvgRequest| {
        request
            .with_native_theme(theme.clone())
            .with_background(Color::TRANSPARENT)
    };
    let inherited_curve = SHOAL_CONFIG.replace("    curve: linear\n", "");
    let body = "flowchart LR\nA[Plan] --> B[Ship]";
    let parity = render_with_config(&inherited_curve, body, themed(SvgRequest::default())).unwrap();
    let parity = roxmltree::Document::parse(&parity).unwrap();
    assert!(shaft_nodes(parity.root_element()).any(|shaft| {
        shaft.attribute("data-points").is_some()
            && shaft
                .attribute("d")
                .is_some_and(|path| path_segments(path).iter().any(|(op, _)| *op == 'C'))
    }));
    assert_compact_unsupported(
        render_with_config(&inherited_curve, body, themed(compact_request())),
        "flowchart-shoal-sketch-painted-route",
    );

    let authored_edge = format!("{body}\nlinkStyle 0 interpolate linear");
    for (config, body) in [
        (SHOAL_CONFIG, body),
        (inherited_curve.as_str(), authored_edge.as_str()),
    ] {
        let compact = render_with_config(config, body, themed(compact_request())).unwrap();
        let compact = roxmltree::Document::parse(&compact).unwrap();
        assert_eq!(shafts(compact.root_element()).len(), 1);
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
#[cfg(feature = "parity-svg")]
fn compact_flowchart_shoal_reuses_cubic_and_rounded_shafts() {
    let body = "flowchart LR\nA[Plan] --> B[Ship]\nA --- B\nB --> C[Done]\nC --- A";
    let geometry = |root: roxmltree::Node<'_, '_>| {
        shaft_nodes(root)
            .map(|node| {
                let segments = path_segments(node.attribute("d").unwrap());
                (segments, inherited_attr(node, "marker-end").is_some())
            })
            .collect::<Vec<_>>()
    };
    for (curve, command) in [("basis", 'C'), ("rounded", 'A')] {
        let config = SHOAL_CONFIG.replace("curve: linear", &format!("curve: {curve}"));
        let parity = render_with_config(
            &config,
            body,
            SvgRequest::default()
                .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity),
        )
        .unwrap();
        let compact = render_with_config(&config, body, compact_request()).unwrap();
        let parity = roxmltree::Document::parse(&parity).unwrap();
        let compact = roxmltree::Document::parse(&compact).unwrap();
        let expected = geometry(parity.root_element());
        let actual = geometry(compact.root_element());
        assert!(
            expected
                .iter()
                .any(|(segments, _)| segments.iter().any(|(op, _)| *op == command)),
            "{curve} did not exercise {command} in parity: {expected:?}"
        );
        assert_eq!(actual, expected, "{curve}");
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn compact_flowchart_shoal_keeps_output_limits_and_rejects_unsupported_curves() {
    let body = "flowchart LR\nA[Plan] --> B[Ship] --- C[Done]";
    let expected = render_with_config(SHOAL_CONFIG, body, compact_request()).unwrap();
    let elements = roxmltree::Document::parse(&expected)
        .unwrap()
        .descendants()
        .filter(roxmltree::Node::is_element)
        .count();
    for (limit, maximum, id) in [
        (
            ResourceLimitId::MaxSvgBytes,
            expected.len(),
            "max_svg_bytes",
        ),
        (
            ResourceLimitId::MaxSvgElements,
            elements,
            "max_svg_elements",
        ),
    ] {
        let render_capped = |maximum| {
            let mut request = compact_request();
            request.environment = request.environment.with_resource_policy(
                RenderResourcePolicy::unbounded_for_trusted_input()
                    .with_limit(limit, maximum)
                    .unwrap(),
            );
            render_with_config(SHOAL_CONFIG, body, request)
        };
        assert_eq!(render_capped(maximum).unwrap(), expected);
        let RenderError::ResourceLimitExceeded(error) = render_capped(maximum - 1).unwrap_err()
        else {
            panic!("expected {id}");
        };
        assert_eq!(error.id, id);
    }

    for curve in ["step", "stepBefore", "stepAfter"] {
        let stepped = SHOAL_CONFIG.replace("curve: linear", &format!("curve: {curve}"));
        let svg = render_with_config(&stepped, body, compact_request())
            .unwrap_or_else(|error| panic!("Shoal Compact must admit curve={curve}: {error}"));
        assert!(svg.contains("<path "), "expected path for {curve}");
    }

    let unknown = SHOAL_CONFIG.replace("curve: linear", "curve: notARealCurve");
    assert_compact_unsupported(
        render_with_config(&unknown, body, compact_request()),
        "flowchart-requires-classic-shoal-svg-labels-and-supported-curve",
    );
}

#[cfg(feature = "layout-shoal")]
#[test]
fn compact_flowchart_edge_label_plate_preserves_theme_alpha_without_halving() {
    let body = "flowchart LR\nA[Plan] -->|ship| B[Done]";
    let default_config = r#"---
config:
  theme: default
  layout: shoal
  look: classic
  htmlLabels: false
  flowchart:
    htmlLabels: false
    curve: linear
---
"#;
    let default_svg = render_with_config(default_config, body, compact_request()).unwrap();
    let default_doc = roxmltree::Document::parse(&default_svg).unwrap();
    let default_plate = default_doc
        .root_element()
        .children()
        .find(|node| node.attribute("data-scene-role") == Some("edge-label"))
        .and_then(|group| group.first_element_child())
        .expect("default theme compact edge label plate");
    assert!(default_plate.has_tag_name("rect"));
    assert_eq!(default_plate.attribute("fill-opacity"), Some("0.8"));
    assert!(
        !default_doc
            .descendants()
            .any(|node| node.has_tag_name("clipPath")),
        "default compatibility theme stays DirectPaint-eligible without synthetic clipPaths"
    );

    let dark_config = default_config.replace("theme: default", "theme: dark");
    let dark_svg = render_with_config(&dark_config, body, compact_request()).unwrap();
    let dark_doc = roxmltree::Document::parse(&dark_svg).unwrap();
    let dark_plate = dark_doc
        .root_element()
        .children()
        .find(|node| node.attribute("data-scene-role") == Some("edge-label"))
        .and_then(|group| group.first_element_child())
        .expect("dark theme compact edge label plate");
    assert!(dark_plate.has_tag_name("rect"));
    assert_eq!(dark_plate.attribute("fill-opacity"), None);
}

#[cfg(feature = "layout-shoal")]
#[test]
fn issue_604_all_twelve_mermaid_curves_are_distinct_under_default_shoal_and_compact() {
    use std::collections::BTreeMap;

    const MERMAID_CURVES: &[&str] = &[
        "basis",
        "linear",
        "step",
        "stepBefore",
        "stepAfter",
        "cardinal",
        "monotoneX",
        "monotoneY",
        "bumpX",
        "bumpY",
        "catmullRom",
        "natural",
    ];
    let renderer = Renderer::new();
    let extract_edge_paths = |svg: &str| -> Vec<String> {
        let doc = roxmltree::Document::parse(svg).expect("valid SVG");
        doc.descendants()
            .filter(|node| {
                node.has_tag_name("path")
                    && node
                        .parent_element()
                        .is_some_and(|parent| parent.attribute("data-scene-role") == Some("edge"))
            })
            .filter_map(|node| node.attribute("d").map(str::to_owned))
            .collect()
    };

    const DIAMOND: &str =
        "flowchart TD\nA[Start] --> B[Left]\nA --> C[Right]\nB --> D[Done]\nC --> D";

    // 1. `flowchart.curve` and 2. Mermaid 13 top-level `curve` under default Auto Shoal.
    for channel in ["flowchart.curve", "top-level curve"] {
        let mut seen = BTreeMap::<Vec<String>, &str>::new();
        for &curve in MERMAID_CURVES {
            let source = if channel == "flowchart.curve" {
                format!("---\nconfig:\n  flowchart:\n    curve: {curve}\n---\n{DIAMOND}")
            } else {
                format!("---\nconfig:\n  curve: {curve}\n---\n{DIAMOND}")
            };
            let output = renderer
                .render_svg(&source)
                .unwrap_or_else(|error| panic!("{channel}={curve}: {error}"));
            assert_eq!(
                output.output_profile(),
                SvgOutputProfile::NativeCompact,
                "{channel}={curve} should stay on NativeCompact in Auto mode"
            );
            let paths = extract_edge_paths(output.svg());
            assert_eq!(paths.len(), 4, "{channel}={curve} edge count");
            if let Some(prev) = seen.insert(paths.clone(), curve) {
                panic!(
                    "{channel}: `{curve}` collapsed to identical edge paths as `{prev}`: {paths:?}"
                );
            }
        }
        assert_eq!(seen.len(), MERMAID_CURVES.len(), "{channel}");
    }

    // 3. `linkStyle default interpolate <curve>` and per-edge `linkStyle 0 interpolate <curve>`.
    for (channel, build) in [
        (
            "linkStyle default interpolate",
            (|curve: &str| format!("{DIAMOND}\nlinkStyle default interpolate {curve}"))
                as fn(&str) -> String,
        ),
        (
            "linkStyle 0 interpolate",
            (|curve: &str| format!("{DIAMOND}\nlinkStyle 0 interpolate {curve}"))
                as fn(&str) -> String,
        ),
    ] {
        let mut seen = BTreeMap::<Vec<String>, &str>::new();
        for &curve in MERMAID_CURVES {
            let source = build(curve);
            let output = renderer
                .render_svg(&source)
                .unwrap_or_else(|error| panic!("{channel}={curve}: {error}"));
            assert_eq!(
                output.output_profile(),
                SvgOutputProfile::NativeCompact,
                "{channel}={curve} should stay on NativeCompact"
            );
            let paths = extract_edge_paths(output.svg());
            assert_eq!(paths.len(), 4, "{channel}={curve} must emit 4 edge paths");
            if let Some(prev) = seen.insert(paths.clone(), curve) {
                panic!(
                    "{channel}: `{curve}` collapsed to identical edge paths as `{prev}`: {paths:?}"
                );
            }
        }
        assert_eq!(seen.len(), MERMAID_CURVES.len(), "{channel}");
    }

    // 4. Per-edge `e1@{ curve: <curve> }` (user-defined edge ID routes through Parity SVG).
    #[cfg(feature = "parity-svg")]
    {
        let mut seen = BTreeMap::<String, &str>::new();
        for &curve in MERMAID_CURVES {
            let source = format!(
                "flowchart TD\nA[Start] e1@--> B[Left]\nA --> C[Right]\nB --> D[Done]\nC --> D\ne1@{{ curve: {curve} }}"
            );
            let output = renderer
                .render_svg(&source)
                .unwrap_or_else(|error| panic!("edge attribute curve={curve}: {error}"));
            let doc = roxmltree::Document::parse(output.svg()).expect("valid SVG");
            let edge_d = doc
                .descendants()
                .find(|node| node.has_tag_name("path") && node.attribute("data-id") == Some("e1"))
                .and_then(|node| node.attribute("d"))
                .unwrap_or_else(|| panic!("missing e1 path for {curve}"))
                .to_owned();
            if let Some(prev) = seen.insert(edge_d.clone(), curve) {
                panic!(
                    "edge attribute curve: `{curve}` collapsed to identical e1 path as `{prev}`: {edge_d}"
                );
            }
        }
        assert_eq!(seen.len(), MERMAID_CURVES.len());
    }

    // Explicit NativeCompact and Auto for `step`, `stepBefore`, `stepAfter`.
    let compact_renderer = Renderer::fast();
    let mut step_paths = BTreeMap::new();
    for curve in ["step", "stepBefore", "stepAfter"] {
        let source = format!("---\nconfig:\n  flowchart:\n    curve: {curve}\n---\n{DIAMOND}");
        let auto_out = renderer.render_svg(&source).unwrap();
        let compact_out = compact_renderer.render_svg(&source).unwrap();
        assert_eq!(auto_out.output_profile(), SvgOutputProfile::NativeCompact);
        assert_eq!(
            compact_out.output_profile(),
            SvgOutputProfile::NativeCompact
        );
        assert_eq!(auto_out.svg(), compact_out.svg(), "{curve} Auto == Compact");
        let paths = extract_edge_paths(compact_out.svg());
        assert!(
            paths.iter().all(|d| !d.contains('C')),
            "{curve} must emit crisp orthogonal segments without cubics: {paths:?}"
        );
        if let Some(prev) = step_paths.insert(paths, curve) {
            panic!("step curve `{curve}` collapsed to `{prev}`");
        }
    }
    assert_eq!(step_paths.len(), 3);
}

#[cfg(all(feature = "layout-shoal", feature = "diagram-usecase"))]
#[test]
fn issue_604_usecase_native_theme_respects_mermaid_13_top_level_curve() {
    let themed_renderer = Renderer::builder()
        .with_theme_preset(BuiltinPreset::Monograph, None)
        .build()
        .unwrap();
    let base = "usecase-beta\nactor User\nA[Browse Catalog]\nB[Checkout]\nUser --> A\nUser --> B";
    let with_linear = format!("---\nconfig:\n  curve: linear\n---\n{base}");
    let with_basis = format!("---\nconfig:\n  curve: basis\n---\n{base}");
    let default_svg = themed_renderer.render_svg(base).unwrap();
    let linear_svg = themed_renderer.render_svg(&with_linear).unwrap();
    let basis_svg = themed_renderer.render_svg(&with_basis).unwrap();
    assert_ne!(
        linear_svg.svg(),
        basis_svg.svg(),
        "Mermaid 13 top-level `curve` must change Usecase edge routing under a native theme"
    );
    assert_ne!(
        default_svg.svg(),
        basis_svg.svg(),
        "top-level `curve: basis` must not be clobbered by Monograph Usecase orthogonal edge style"
    );
}
