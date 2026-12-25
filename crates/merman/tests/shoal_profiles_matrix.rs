#![cfg(all(feature = "svg", feature = "layout-shoal"))]
#![forbid(unsafe_code)]

use std::sync::Arc;

use merman::svg::LayoutOptions;
#[cfg(all(feature = "parity-svg", feature = "rough-svg"))]
use merman::svg::SvgPipeline;
#[cfg(feature = "parity-svg")]
use merman::svg::{LayoutAdaptation, LayoutAdaptationObservation};
#[cfg(feature = "parity-svg")]
use merman::theme::{Appearance, ThemeCompiler, ThemeMode, ThemeSelection};
use merman::{OperationControl, Renderer, SvgOutput, SvgRequest};

#[cfg(feature = "parity-svg")]
const HOST_WIDTH: f64 = 480.0;

#[cfg(feature = "parity-svg")]
const FAMILIES: &[(&str, &str)] = &[
    #[cfg(feature = "diagram-flowchart")]
    (
        "flowchart",
        "flowchart LR\nsubgraph Bay[Work bay]\nA[Start] -->|check| B{Review}\nend\nB --> C((Ship))",
    ),
    #[cfg(feature = "diagram-agentflow")]
    (
        "agentflow",
        "agentflow-beta LR\nflow Agent[Worker]\nA[Ask]@{shape: input}\nB[Search]@{shape: tool}\nA -->|query| B\nend\nconnector C[Reply]\nB --> C",
    ),
    #[cfg(feature = "diagram-architecture")]
    (
        "architecture",
        "architecture-beta\ngroup cloud(cloud)[Cloud]\nservice web(server)[Web] in cloud\njunction hub in cloud\nservice db(database)[Database]\nweb:R --> L:hub\nhub:R --> L:db",
    ),
    #[cfg(feature = "diagram-block")]
    (
        "block",
        "block-beta\ncolumns 2\nA[\"Gateway\"] B[\"Cache\"]\nC[\"Database\"]:2\nA --> B\nA --> C",
    ),
    #[cfg(feature = "diagram-c4")]
    (
        "c4",
        r#"C4Context
Person(user, "Reader")
System_Boundary(service, "Publishing") {
  System(api, "Catalog")
  SystemDb(db, "Archive")
  Rel(api, db, "Reads")
}
Rel(user, api, "Browses")"#,
    ),
    #[cfg(feature = "diagram-class")]
    (
        "class",
        "classDiagram\nnamespace Catalog {\nclass Shelf {\n  +String name\n}\n}\nclass Book\nShelf \"1\" *-- \"many\" Book : contains",
    ),
    #[cfg(feature = "diagram-er")]
    (
        "er",
        "erDiagram\n  CUSTOMER ||--o{ ORDER : places\n  ORDER {\n    int id PK\n    date booked\n  }\n  ORDER }o..|| ADDRESS : ships_to",
    ),
    #[cfg(feature = "diagram-requirement")]
    (
        "requirement",
        "requirementDiagram\n  requirement Approval {\n    id: 1\n    text: Obtain approval\n    risk: high\n  }\n  element Service {\n    type: system\n  }\n  Service - satisfies -> Approval",
    ),
    #[cfg(feature = "diagram-state")]
    (
        "state",
        "stateDiagram-v2\n[*] --> Working\nstate Working {\n  [*] --> Queue\n  Queue --> Review : begin\n  Review --> Queue : retry\n}\nWorking --> [*]",
    ),
    #[cfg(feature = "diagram-swimlane")]
    (
        "swimlane",
        "swimlane-beta LR\nsubgraph Customer\n  Request[Request]\n  Receive[Receive]\nend\nsubgraph Support\n  Triage[Triage] --> Answer[Answer]\nend\nRequest -->|submit| Triage\nAnswer -->|deliver| Receive",
    ),
    #[cfg(feature = "diagram-usecase")]
    (
        "usecase",
        "usecase-beta\nactor User(Reader)\nsystemBoundary Catalog(Library)\n  Search[Search books]\n  Borrow[Borrow book]\nend\nUser --> Search\nBorrow ..>:include Search",
    ),
];

fn shoal(body: &str) -> String {
    format!("---\nconfig:\n  layout: shoal\n  look: classic\n  htmlLabels: false\n---\n{body}")
}

#[cfg(feature = "parity-svg")]
fn fit_width(width: f64) -> LayoutOptions {
    LayoutOptions::headless_svg_defaults()
        .with_container_size(width, 600.0)
        .with_adaptation(LayoutAdaptation::FitWidth)
        .with_fold_wide_ranks(true)
}

#[cfg(feature = "parity-svg")]
fn assert_fit_width(
    adaptation: Option<LayoutAdaptationObservation>,
    requested_width: f64,
    case: &str,
) {
    let adaptation = adaptation.unwrap_or_else(|| panic!("{case}: missing FitWidth observation"));
    assert_eq!(adaptation.mode(), LayoutAdaptation::FitWidth, "{case}");
    assert_eq!(adaptation.requested_width(), requested_width, "{case}");
    let width = adaptation.actual_width();
    assert!(width.is_finite() && width > 0.0, "{case}: {adaptation:?}");
    assert_eq!(adaptation.overflowed(), width > requested_width, "{case}");
}

fn render(renderer: &Renderer, source: &str, request: SvgRequest, case: &str) -> SvgOutput {
    renderer
        .render_svg_with(source, request, OperationControl::new())
        .unwrap_or_else(|err| panic!("{case}: {err:?}"))
}

fn svg_document<'svg>(svg: &'svg str, case: &str) -> roxmltree::Document<'svg> {
    assert!(svg.starts_with("<svg "), "{case}: missing SVG root");
    for nonfinite in ["NaN", "Infinity"] {
        assert!(!svg.contains(nonfinite), "{case}: found {nonfinite}");
    }
    let document = roxmltree::Document::parse(svg).unwrap_or_else(|err| panic!("{case}: {err}"));
    let root = document.root_element();
    assert!(
        root.has_tag_name(("http://www.w3.org/2000/svg", "svg")),
        "{case}"
    );
    assert!(root.first_element_child().is_some(), "{case}: empty SVG");
    view_box(root, case);
    document
}

fn view_box(root: roxmltree::Node<'_, '_>, case: &str) -> [f64; 4] {
    let [left, top, width, height]: [f64; 4] = root
        .attribute("viewBox")
        .unwrap_or_else(|| panic!("{case}: missing viewBox"))
        .split(|character: char| character == ',' || character.is_ascii_whitespace())
        .filter(|part| !part.is_empty())
        .map(|part| {
            part.parse::<f64>()
                .unwrap_or_else(|err| panic!("{case}: {err}"))
        })
        .collect::<Vec<_>>()
        .try_into()
        .unwrap_or_else(|values| panic!("{case}: malformed viewBox {values:?}"));
    assert!(
        [left, top, width, height].into_iter().all(f64::is_finite),
        "{case}: nonfinite viewBox"
    );
    assert!(width > 0.0 && height > 0.0, "{case}: empty viewBox");
    [left, top, width, height]
}

#[test]
#[cfg(feature = "parity-svg")]
#[cfg(feature = "rough-svg")]
fn sketch_fit_width_is_resvg_safe_in_both_appearances() {
    #[cfg(feature = "all-diagrams")]
    assert_eq!(FAMILIES.len(), 11);
    let renderer = Renderer::new();
    for appearance in [Appearance::Light, Appearance::Dark] {
        let theme = ThemeSelection::compiled(
            ThemeCompiler::new()
                .compile_json(
                    br#"{"schema_version":2,"extends":"studio","form":{"edge_style":"sketch"}}"#,
                    Some(appearance),
                )
                .unwrap(),
        );
        for &(family, body) in FAMILIES {
            let case = format!("{family} sketch {appearance:?}");
            let mut request = SvgRequest::default().with_native_theme(theme.clone());
            request.layout = if family == "block" {
                fit_width(HOST_WIDTH).with_adaptation_if_supported(LayoutAdaptation::FitWidth)
            } else {
                fit_width(HOST_WIDTH)
            };
            request.pipeline = Some(SvgPipeline::resvg_safe());
            let output = render(&renderer, &shoal(body), request, &case);
            assert_eq!(output.evidence().family_id().as_str(), family, "{case}");
            assert_eq!(
                output.theme_outcome().mode,
                ThemeMode::MermanNative,
                "{case}"
            );
            assert_eq!(
                output.theme_outcome().appearance,
                Some(appearance),
                "{case}"
            );
            let svg = output.svg();
            let document = svg_document(svg, &case);
            assert!(
                !document
                    .descendants()
                    .any(|node| node.has_tag_name("foreignObject")),
                "{case}"
            );
            let picture =
                usvg::Tree::from_str(svg, &usvg::Options::default(), &usvg::Resolvers::default())
                    .unwrap_or_else(|err| {
                        panic!("{case}: Typst-compatible SVG failed to import: {err}")
                    });
            assert!(
                !picture.root().children().is_empty(),
                "{case}: importer found no paint"
            );
            if family == "block" {
                assert!(output.layout_adaptation().is_none(), "{case}");
            } else {
                assert_fit_width(output.layout_adaptation(), HOST_WIDTH, &case);
            }
        }
    }
}

#[test]
#[cfg(feature = "parity-svg")]
fn shoal_frames_capture_and_replay_across_families() {
    let renderer = Renderer::new();
    for &(family, body) in FAMILIES {
        if !matches!(
            family,
            "flowchart" | "class" | "state" | "er" | "architecture" | "c4" | "swimlane"
        ) {
            continue;
        }
        let source = shoal(body);
        let capture = LayoutOptions::headless_svg_defaults().with_shoal_layout_frame(None);
        let captured = render(
            &renderer,
            &source,
            SvgRequest {
                layout: capture.clone(),
                ..SvgRequest::default()
            },
            family,
        );
        svg_document(captured.svg(), family);
        let frame = captured
            .shoal_layout_frame()
            .unwrap_or_else(|| panic!("{family}: missing captured frame"));
        let metadata = serde_json::to_value(frame).unwrap();
        assert_eq!(metadata["family"], family);
        assert!(
            metadata["nodes"]
                .as_object()
                .is_some_and(|nodes| !nodes.is_empty()),
            "{family}: empty frame"
        );
        let persisted = serde_json::from_value(metadata)
            .unwrap_or_else(|err| panic!("{family}: invalid frame: {err}"));
        let replay = capture
            .with_shoal_layout_frame(Some(Arc::new(persisted)))
            .with_shoal_frame_capture(false);
        let replayed = render(
            &renderer,
            &source,
            SvgRequest {
                layout: replay,
                ..SvgRequest::default()
            },
            family,
        );
        assert!(replayed.shoal_layout_frame().is_none(), "{family}");
        assert_eq!(replayed.evidence().family_id().as_str(), family);
        svg_document(replayed.svg(), family);
        assert_eq!(
            replayed.svg(),
            captured.svg(),
            "{family}: replay changed the SVG"
        );
    }
}

#[cfg(feature = "diagram-flowchart")]
#[test]
fn shoal_frame_replays_after_adding_a_node() {
    let renderer = Renderer::new();
    let source = shoal("flowchart LR\nA[Start] --> B[Review]");
    let layout = LayoutOptions::headless_svg_defaults().with_shoal_layout_frame(None);
    let request = SvgRequest {
        layout: layout.clone(),
        ..SvgRequest::default()
    };
    let captured = render(&renderer, &source, request, "original flowchart");
    let frame = captured.shoal_layout_frame().unwrap().clone();

    let edited = format!("{source}\nB --> C[Publish]");
    let request = SvgRequest {
        layout: layout.with_shoal_layout_frame(Some(Arc::new(frame))),
        ..SvgRequest::default()
    };
    let replayed = render(&renderer, &edited, request, "edited flowchart");
    let document = svg_document(replayed.svg(), "edited flowchart");
    assert!(
        document
            .descendants()
            .any(|node| node.text() == Some("Publish"))
    );
    let updated = serde_json::to_value(replayed.shoal_layout_frame().unwrap()).unwrap();
    assert!(updated["nodes"]["C"].is_object());
}

#[cfg(feature = "diagram-architecture")]
#[test]
fn empty_edge_geometry_admits_shoal_without_running_layout() {
    use merman::svg::{
        RenderCapability, RenderCapabilityPolicy, RenderResourcePolicy, ResourceLimitId,
    };
    use merman::{RenderError, RenderOutput, RenderRequest, SvgEnvironment};

    let source = shoal("architecture-beta\nservice api(server)[API]\nservice db(database)[DB]");
    let resources = RenderResourcePolicy::default()
        .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 1)
        .unwrap();
    let renderer = Renderer::new();
    let render = |policy| {
        renderer.render(RenderRequest::edge_geometry_json(
            &source,
            OperationControl::new(),
            SvgRequest {
                environment: SvgEnvironment::default()
                    .with_resource_policy(resources)
                    .with_capability_policy(policy),
                ..SvgRequest::default()
            },
        ))
    };

    let allowed = RenderCapabilityPolicy::unrestricted();
    let RenderOutput::EdgeGeometryJson(Some(geometry)) = render(allowed).unwrap() else {
        panic!("expected edge geometry output");
    };
    assert!(geometry.edges().is_empty());

    let error = render(allowed.with_denied(RenderCapability::LayoutShoal)).unwrap_err();
    assert!(matches!(
        error,
        RenderError::Svg(merman::svg::RenderError::MissingCapability {
            capability: RenderCapability::LayoutShoal,
            ..
        })
    ));
}

#[cfg(all(
    feature = "parity-svg",
    feature = "native-compact",
    feature = "diagram-flowchart"
))]
mod compact {
    use super::*;
    use merman::draw_list::{DrawItem, DrawPathCommand, DrawRole};
    use merman::svg::SvgOutputProfile;

    const SHAPES: &str = r#"
subgraph Bay[Work bay]
  A[Plan] -->|review| B(Check)
  A --> C{Choose}
  C --> D((Loop))
end
B --> E([Done])
C --> F{{Prepare}}
D --> G[(Store)]
F --> H[[Dispatch]]
E --> H
G --> H
"#;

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

    fn shafts(root: roxmltree::Node<'_, '_>, case: &str) -> Vec<Vec<(char, Vec<f64>)>> {
        root.descendants()
            .filter(|node| {
                node.has_tag_name("path")
                    && node.attribute("aria-hidden") != Some("true")
                    && (node.attribute("data-edge") == Some("true")
                        || node.parent().is_some_and(|parent| {
                            parent.attribute("data-scene-role") == Some("edge")
                        }))
            })
            .map(|node| {
                let path = node.attribute("d").unwrap();
                let segments = path_segments(path);
                assert_eq!(
                    segments.first().map(|(op, _)| *op),
                    Some('M'),
                    "{case}: {path}"
                );
                segments
            })
            .collect()
    }

    fn draw_command(command: DrawPathCommand) -> (char, Vec<f64>) {
        match command {
            DrawPathCommand::MoveTo { end } => ('M', end.to_vec()),
            DrawPathCommand::LineTo { end } => ('L', end.to_vec()),
            DrawPathCommand::QuadTo { control, end } => ('Q', [control, end].concat()),
            DrawPathCommand::CubicTo {
                control1,
                control2,
                end,
            } => ('C', [control1, control2, end].concat()),
            DrawPathCommand::ArcTo {
                radii,
                x_axis_rotation_deg,
                large_arc,
                clockwise,
                end,
            } => (
                'A',
                vec![
                    radii[0],
                    radii[1],
                    x_axis_rotation_deg,
                    f64::from(large_arc),
                    f64::from(clockwise),
                    end[0],
                    end[1],
                ],
            ),
            DrawPathCommand::Close => ('Z', Vec::new()),
        }
    }

    #[test]
    #[cfg(feature = "parity-svg")]
    fn flowchart_draw_list_v1_matches_compact_and_parity_geometry() {
        let renderer = Renderer::new();
        let theme = ThemeSelection::compiled(ThemeCompiler::new().compile_json(
            br##"{"schema_version":2,"extends":"studio","roles":{"canvas":"#151C28"},"form":{"elevation":"flat"}}"##,
            Some(Appearance::Dark),
        ).unwrap());
        let directions = [
            ("TB", "down"),
            ("LR", "right"),
            ("RL", "left"),
            ("BT", "up"),
        ];
        for (direction, authored_direction) in directions {
            for (curve, bend) in [("basis", 'C'), ("rounded", 'A'), ("linear", 'L')] {
                let source = format!(
                    "---\nconfig:\n  layout: shoal\n  look: classic\n  htmlLabels: false\n  flowchart:\n    htmlLabels: false\n    curve: {curve}\n---\nflowchart {direction}\n{SHAPES}"
                );
                // FitWidth can turn a horizontal graph at 480px. Also test its authored direction.
                for (width, check_direction) in [(HOST_WIDTH, false), (800.0, true)] {
                    let case = format!("flowchart {direction} {curve} width={width}");
                    let mut request = SvgRequest::default().with_native_theme(theme.clone());
                    request.layout = fit_width(width);
                    let mut parity_request = request
                        .clone()
                        .with_output_profile(SvgOutputProfile::MermaidV12Parity);
                    parity_request.layout = parity_request
                        .layout
                        .with_shoal_frame_capture(check_direction);
                    let parity = render(&renderer, &source, parity_request, &case);
                    if check_direction {
                        let frame = parity
                            .shoal_layout_frame()
                            .unwrap_or_else(|| panic!("{case}: missing frame"));
                        let placement = serde_json::to_value(frame).unwrap();
                        assert_eq!(
                            placement["nodes"]["H"]["direction"], authored_direction,
                            "{case}: effective direction"
                        );
                    }
                    let compact_request =
                        request.with_output_profile(SvgOutputProfile::NativeCompact);
                    let compact = render(&renderer, &source, compact_request.clone(), &case);
                    let draw = renderer
                        .render_draw_list_with(
                            &source,
                            compact_request.into(),
                            OperationControl::new(),
                        )
                        .unwrap_or_else(|err| panic!("{case}: {err:?}"));
                    assert_eq!(
                        compact.theme_outcome().appearance,
                        Some(Appearance::Dark),
                        "{case}"
                    );
                    assert_fit_width(compact.layout_adaptation(), width, &case);
                    assert_eq!(
                        compact.layout_adaptation(),
                        parity.layout_adaptation(),
                        "{case}"
                    );
                    let parity = svg_document(parity.svg(), &case);
                    let compact = svg_document(compact.svg(), &case);
                    let viewport = draw.viewport();
                    let view = viewport.view_box;
                    assert_eq!(draw.schema_version(), 1, "{case}");
                    assert_eq!(draw.family(), "flowchart", "{case}");
                    assert!(
                        viewport.canvas.is_some_and(|canvas| canvas.alpha == 1.0),
                        "{case}: expected solid canvas"
                    );
                    assert!(
                        [viewport.width, viewport.height]
                            .into_iter()
                            .all(|size| size.is_finite() && size > 0.0),
                        "{case}: invalid viewport"
                    );
                    let compact_box = view_box(compact.root_element(), &case);
                    assert_eq!(
                        compact_box,
                        [view.x, view.y, view.width, view.height],
                        "{case}"
                    );
                    assert_eq!(
                        compact_box,
                        view_box(parity.root_element(), &case),
                        "{case}"
                    );
                    for role in [DrawRole::Node, DrawRole::Cluster, DrawRole::EdgeLabel] {
                        assert!(
                            draw.groups()
                                .iter()
                                .any(|group| group.role == role && !group.items.is_empty()),
                            "{case}: missing {role:?}"
                        );
                    }
                    let paths: Vec<Vec<_>> = draw
                        .groups()
                        .iter()
                        .filter(|group| group.role == DrawRole::Edge)
                        .flat_map(|group| &group.items)
                        .map(|item| {
                            let path = match item {
                                DrawItem::Path(path) | DrawItem::WindowedPath { path, .. } => path,
                                other => panic!("{case}: unexpected edge item {other:?}"),
                            };
                            path.commands.iter().copied().map(draw_command).collect()
                        })
                        .collect();
                    assert_eq!(paths.len(), 9, "{case}");
                    for path in &paths {
                        assert!(path.len() >= 2, "{case}: empty shaft");
                        assert!(
                            path.iter()
                                .flat_map(|(_, args)| args)
                                .all(|value| value.is_finite()),
                            "{case}: nonfinite shaft"
                        );
                    }
                    assert!(
                        paths.iter().flatten().any(|(command, _)| *command == bend),
                        "{case}: missing {bend} path command"
                    );
                    if curve == "linear" {
                        assert!(
                            paths
                                .iter()
                                .flatten()
                                .all(|(command, _)| matches!(command, 'M' | 'L')),
                            "{case}: linear route has a curved segment"
                        );
                    }
                    let compact_paths = shafts(compact.root_element(), &case);
                    assert_eq!(
                        paths, compact_paths,
                        "{case}: compact and DrawList shafts differ"
                    );
                    assert_eq!(
                        compact_paths,
                        shafts(parity.root_element(), &case),
                        "{case}: parity and compact shafts differ"
                    );
                }
            }
        }
    }
}
