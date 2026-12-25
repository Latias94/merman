#![cfg(feature = "native-compact")]

#[cfg(feature = "diagram-radar")]
#[test]
fn binary_expanded_radar_observes_exact_wire_limit() {
    use merman::draw_list::DrawItem;
    use merman::svg::{RenderResourcePolicy, ResourceLimitId};
    use merman::{DrawList, OperationControl, PrepareSourceRequest, RenderError, Renderer};

    let renderer = Renderer::new();
    let source = "radar-beta\nticks 32\n";
    let prepared = renderer
        .prepare_source(PrepareSourceRequest::new(source, OperationControl::new()))
        .unwrap()
        .unwrap();
    let request = renderer
        .default_draw_list_request()
        .with_expand_markers(true);
    let bytes = renderer
        .render_draw_list_binary_with(source, request.clone(), OperationControl::new())
        .unwrap();
    let draw = DrawList::from_binary(&bytes).unwrap();
    let circles = draw
        .groups()
        .iter()
        .flat_map(|g| &g.items)
        .filter(|item| matches!(item, DrawItem::Circle { .. }))
        .count();
    assert!(
        circles >= 32 && bytes.len() < circles * 76,
        "{circles} circles, {} bytes",
        bytes.len()
    );
    for limit in [bytes.len(), bytes.len() - 1] {
        let mut capped = request.clone();
        capped.environment = capped.environment.with_resource_policy(
            RenderResourcePolicy::default()
                .with_limit(ResourceLimitId::MaxLayoutJsonBytes, limit)
                .unwrap(),
        );
        for result in [
            renderer.render_draw_list_binary_with(source, capped.clone(), OperationControl::new()),
            renderer.render_prepared_draw_list_binary(&prepared, capped, OperationControl::new()),
        ] {
            if limit == bytes.len() {
                assert_eq!(result.unwrap(), bytes);
            } else {
                assert!(
                    matches!(result, Err(RenderError::ResourceLimitExceeded(details))
                    if details.id == "max_layout_json_bytes")
                );
            }
        }
    }
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn render_target_draw_list_binary_dispatches_direct_and_prepared_requests() {
    use merman::{
        DrawList, DrawListRequest, OperationControl, PrepareSourceRequest, RenderOutput,
        RenderRequest, RenderTarget, Renderer,
    };

    let renderer = Renderer::new();
    let source = "---\nconfig:\n  layout: shoal\n  look: classic\n  htmlLabels: false\n  flowchart:\n    htmlLabels: false\n    curve: linear\n---\nflowchart LR\nA[Start] --> B[Done]\n";
    let expected = renderer.render_draw_list_binary(source).unwrap();
    assert!(expected.starts_with(b"MDLB"));

    let RenderOutput::DrawListBinary(Some(direct)) = renderer
        .render(RenderRequest::draw_list_binary(
            source,
            OperationControl::new(),
            DrawListRequest::default(),
        ))
        .unwrap()
    else {
        panic!("expected RenderOutput::DrawListBinary(Some(_))");
    };
    assert_eq!(direct, expected);

    let prepared = renderer
        .prepare_source(PrepareSourceRequest::new(source, OperationControl::new()))
        .unwrap()
        .unwrap();
    let RenderOutput::DrawListBinary(Some(from_prepared)) = renderer
        .render_prepared(
            &prepared,
            RenderTarget::DrawListBinary(DrawListRequest::default()),
            OperationControl::new(),
        )
        .unwrap()
    else {
        panic!("expected RenderOutput::DrawListBinary(Some(_)) from render_prepared");
    };
    assert_eq!(from_prepared, expected);
    assert_eq!(
        DrawList::from_binary(&from_prepared).unwrap().family(),
        "flowchart"
    );
}

#[cfg(all(feature = "all-diagrams", feature = "layout-shoal"))]
#[test]
fn binary_family_roundtrips() {
    use merman::{DrawList, OperationControl, PrepareSourceRequest, Renderer};
    use std::fmt::Write as _;

    let renderer = Renderer::new();
    let graph = "---\nconfig:\n  layout: shoal\n  look: classic\n  htmlLabels: false\n  flowchart:\n    htmlLabels: false\n    curve: linear\n---\n";
    let sequence = format!(
        "{SEQUENCE_CONFIG}sequenceDiagram\n{}",
        "A->>B: 交付 🚀\n".repeat(100)
    );
    for (prefix, body) in [
        (
            graph,
            "flowchart LR\nsubgraph S[Bay]\nA[In] -->|Review| B[Out]\nend\nX[Start] --> A",
        ),
        ("", SEQUENCE_MARKERS),
        ("", sequence.as_str()),
        (graph, "classDiagram\nAlpha --> Beta : uses"),
        (graph, "stateDiagram-v2\nAlpha --> Beta : next"),
        (graph, "erDiagram\nAlpha ||--o{ Beta : owns"),
        ("", "pie title Delivery\n\"Ready\" : 3\n\"Pending\" : 2"),
        (
            "",
            "C4Context\n Person(a, \"User\")\n System(b, \"App\")\n Rel(a, b, \"Uses\")",
        ),
        (
            "",
            "xychart\nx-axis [Q1, Q2, Q3]\ny-axis -10 --> 10\nbar [-10, 5, 10]\nline [3, 7, 10]",
        ),
        (
            "",
            "kanban\n  ready[Ready]\n    task[Ship]\n  review[Review]\n    check[Check layout]",
        ),
        (
            "",
            "packet-beta\ntitle Header\n0-3: \"Flags\"\n4-31: \"Payload\"",
        ),
        (
            "",
            "quadrantChart\nSearch: [0.22, 0.74]\nExports: [0.77, 0.09]",
        ),
    ] {
        let source = format!("{prefix}{body}\n");
        let prepared = renderer
            .prepare_source(PrepareSourceRequest::new(&source, OperationControl::new()))
            .unwrap()
            .unwrap();
        for expand in [false, true] {
            let request = renderer
                .default_draw_list_request()
                .with_expand_markers(expand);
            let json = renderer
                .render_draw_list_json_with(&source, request.clone(), OperationControl::new())
                .unwrap_or_else(|err| panic!("{body}: {err:?}"));
            let bytes = renderer
                .render_draw_list_binary_with(&source, request.clone(), OperationControl::new())
                .unwrap();
            let decoded = DrawList::from_binary(&bytes).unwrap();
            assert_eq!(serde_json::to_string(&decoded).unwrap(), json);
            assert_eq!(decoded.to_binary().unwrap(), bytes);
            assert_eq!(
                renderer
                    .render_prepared_draw_list_binary(&prepared, request, OperationControl::new())
                    .unwrap(),
                bytes
            );
            if !expand {
                assert_eq!(renderer.render_draw_list_binary(&source).unwrap(), bytes);
            }
            // The standalone Node test consumes fresh Rust output via stdout.
            if std::env::var_os("MERMAN_DRAW_LIST_GOLDENS").is_some() {
                let mut hex = String::new();
                for byte in bytes {
                    write!(hex, "{byte:02x}").unwrap();
                }
                println!("MDLB {hex} {json}");
            }
        }
    }
}

#[cfg(all(feature = "draw-list", feature = "diagram-sequence"))]
#[test]
fn published_draw_list_feature_still_exports_parity_svg() {
    use merman::{OperationControl, Renderer, SvgRequest};

    let source = "sequenceDiagram\nAlice->>Bob: Ready";
    let renderer = Renderer::new();
    let svg = renderer.render_svg(source).unwrap();
    assert!(svg.svg().contains("Ready"));
    assert_eq!(
        renderer
            .render_svg_with(source, SvgRequest::default(), OperationControl::new())
            .unwrap()
            .svg(),
        svg.svg(),
    );
}

#[cfg(feature = "diagram-sequence")]
const SEQUENCE_CONFIG: &str = "---\nconfig:\n  look: classic\n  theme: default\n---\n";

#[cfg(all(feature = "diagram-flowchart", feature = "layout-dagre"))]
const FLOWCHART_MARKERS: &str = "---\nconfig:\n  layout: dagre\n  look: classic\n  htmlLabels: false\n  flowchart:\n    htmlLabels: false\n    curve: linear\n---\nflowchart LR\nA --> B";

#[cfg(feature = "diagram-sequence")]
const SEQUENCE_MARKERS: &str =
    "---\nconfig:\n  look: classic\n  theme: default\n---\nsequenceDiagram\nA->>B: Ready";

#[test]
#[cfg(any(
    feature = "diagram-sequence",
    all(feature = "diagram-flowchart", feature = "layout-dagre")
))]
fn marker_expansion_preserves_default_v1_bytes_and_matches_prepared_source() {
    use merman::draw_list::DrawItem;
    use merman::svg::{RenderResourcePolicy, ResourceLimitId};
    use merman::{
        DrawList, DrawListRequest, OperationControl, PrepareSourceRequest, RenderOutput,
        RenderRequest, RenderTarget, Renderer,
    };

    let renderer = Renderer::new();
    for (source, legacy) in [
        #[cfg(all(feature = "diagram-flowchart", feature = "layout-dagre"))]
        (FLOWCHART_MARKERS, (2428, 0x0e063131d738e131_u64)),
        #[cfg(feature = "diagram-sequence")]
        (SEQUENCE_MARKERS, (5021, 0xad78c052ba9da349_u64)),
    ] {
        let prepared = renderer
            .prepare_source(PrepareSourceRequest::new(source, OperationControl::new()))
            .unwrap()
            .unwrap();
        for expand in [false, true] {
            let defaults = renderer.default_draw_list_request();
            let request = DrawListRequest {
                environment: defaults.environment,
                layout: defaults.layout,
            }
            .with_expand_markers(!expand)
            .with_expand_markers(expand);
            assert_eq!(request.expand_markers(), expand);
            let draw = renderer
                .render_draw_list_with(source, request.clone(), OperationControl::new())
                .unwrap();
            let json = renderer
                .render_draw_list_json_with(source, request.clone(), OperationControl::new())
                .unwrap();
            let RenderOutput::DrawListJson(Some(typed)) = renderer
                .render(RenderRequest::draw_list_json(
                    source,
                    OperationControl::new(),
                    request.clone(),
                ))
                .unwrap()
            else {
                panic!("expected DrawList JSON")
            };
            assert_eq!(typed, json);
            assert_eq!(
                renderer
                    .render_prepared_draw_list_json(
                        &prepared,
                        request.clone(),
                        OperationControl::new()
                    )
                    .unwrap(),
                json
            );
            assert_eq!(DrawList::from_json(&json).unwrap(), draw);
            let binary = draw.to_binary().unwrap();
            let mut binary_request = request.clone();
            binary_request.environment = binary_request.environment.with_resource_policy(
                RenderResourcePolicy::default()
                    .with_limit(ResourceLimitId::MaxLayoutJsonBytes, binary.len() - 1)
                    .unwrap(),
            );
            assert!(matches!(
                renderer.render_prepared_draw_list_binary(
                    &prepared, binary_request, OperationControl::new()
                ),
                Err(merman::RenderError::ResourceLimitExceeded(details))
                    if details.id == "max_layout_json_bytes"
            ));
            assert_eq!(draw.markers().is_empty(), expand);
            let items = draw.groups().iter().flat_map(|group| &group.items);
            assert_eq!(
                items
                    .filter_map(|item| match item {
                        DrawItem::Path(path) | DrawItem::WindowedPath { path, .. } => Some(path),
                        _ => None,
                    })
                    .any(|path| path.start_marker.is_some() || path.end_marker.is_some()),
                !expand
            );
            if !expand {
                let fingerprint = json.bytes().fold(0xcbf29ce484222325_u64, |hash, byte| {
                    (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
                });
                assert_eq!((json.len(), fingerprint), legacy);
                assert_eq!(renderer.render_draw_list_json(source).unwrap(), json);
            }

            let mut capped = request;
            capped.environment = capped.environment.with_resource_policy(
                RenderResourcePolicy::default()
                    .with_limit(ResourceLimitId::MaxLayoutJsonBytes, json.len() - 1)
                    .unwrap(),
            );
            assert!(
                matches!(renderer.render_prepared(&prepared, RenderTarget::DrawListJson(capped), OperationControl::new()),
                Err(merman::RenderError::ResourceLimitExceeded(details)) if details.id == "max_layout_json_bytes")
            );
        }
    }
}

#[cfg(any(
    feature = "diagram-sequence",
    all(
        feature = "diagram-flowchart",
        any(
            feature = "layout-dagre",
            feature = "layout-shoal",
            feature = "layout-elk"
        )
    )
))]
mod scene {
    use merman::draw_list::*;
    use merman::svg::SvgOutputProfile;
    use merman::theme::{BuiltinPreset, Color, ThemeSelection};
    use merman::{DrawListRequest, OperationControl, Renderer, SvgRequest};
    use roxmltree::Node;

    fn themed() -> SvgRequest {
        SvgRequest::default()
            .with_native_theme(ThemeSelection::preset(BuiltinPreset::Monograph, None))
            .with_background(Color::rgb(241, 244, 248))
            .with_output_profile(SvgOutputProfile::NativeCompact)
    }

    #[cfg(all(
        feature = "diagram-flowchart",
        any(feature = "layout-dagre", feature = "layout-shoal")
    ))]
    fn flowchart(backend: &str, body: &str) -> String {
        format!(
            "---\nconfig:\n  layout: {backend}\n  look: classic\n  htmlLabels: false\n  flowchart:\n    htmlLabels: false\n    curve: linear\n---\n{body}"
        )
    }

    #[cfg(all(feature = "diagram-flowchart", feature = "layout-dagre"))]
    fn flowchart_renderer(security_level: &str) -> Renderer {
        Renderer::new().with_presentation_engine(merman::MermaidEngine::new().with_site_config(
            merman::SourcePresentationConfig::from_value(serde_json::json!({
                "securityLevel": security_level,
            })),
        ))
    }

    #[cfg(all(
        feature = "diagram-flowchart",
        any(feature = "layout-dagre", feature = "layout-shoal")
    ))]
    #[test]
    fn flowchart_replays_shapes_clusters_edge_captions_and_markers() {
        let body = "flowchart LR\nsubgraph Bay[Work bay]\nA{Check} -->|approved| B((Ship))\nend\nB --> C[(Archive)]";
        let backends = [
            #[cfg(feature = "layout-dagre")]
            "dagre",
            #[cfg(feature = "layout-shoal")]
            "shoal",
        ];
        for backend in backends {
            let draw = compare_compact(&flowchart(backend, body), "flowchart");
            assert!(
                draw.groups()
                    .iter()
                    .any(|group| group.role == DrawRole::Cluster)
            );
            assert!(
                draw.groups()
                    .iter()
                    .any(|group| group.role == DrawRole::EdgeLabel)
            );
            let items = || draw.groups().iter().flat_map(|group| &group.items);
            assert!(
                items()
                    .any(|item| matches!(item, DrawItem::Circle { .. } | DrawItem::Ellipse { .. }))
            );
            assert!(items().any(|item| matches!(item, DrawItem::Polygon { .. })));
            assert!(items().any(
                |item| matches!(item, DrawItem::TextRuns(text) if text.reserved_bounds.is_some())
            ));
        }
    }

    #[cfg(all(feature = "diagram-flowchart", feature = "layout-dagre"))]
    #[test]
    fn flowchart_document_labels_keep_literal_ampersands_in_svg_and_draw_list() {
        let source = flowchart(
            "dagre",
            r#"flowchart LR
A@{ shape: doc, label: "R&D; owner" }
B@{ shape: doc, label: "A & B" }
A --> B"#,
        );
        let svg = Renderer::new()
            .render_svg_with(&source, themed(), OperationControl::new())
            .unwrap();
        assert!(svg.svg().contains(">R&amp;D; owner</text>"));
        assert!(svg.svg().contains(">A &amp; B</text>"));
        let draw = compare_compact(&source, "flowchart");
        for label in ["R&D; owner", "A & B"] {
            assert!(
                draw.groups()
                    .iter()
                    .flat_map(|group| &group.items)
                    .any(|item| matches!(item, DrawItem::Text(text) if text.text == label))
            );
        }
    }

    #[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
    #[test]
    fn shoal_replays_caption_windows_and_surface_overlays() {
        use merman::theme::ThemeCompiler;

        let source = flowchart("shoal", "flowchart LR\nA[Plan] -->|Review| B[Check]");
        let request = themed().with_background(Color::rgba(241, 238, 226, 128));
        let draw = compare_compact_with(&source, "flowchart", request);
        assert!(draw.groups().iter().flat_map(|group| &group.items).any(|item| {
            matches!(item, DrawItem::WindowedPath { window, .. } if !window.cutouts.is_empty())
        }));

        let source = flowchart(
            "shoal",
            "flowchart LR\nsubgraph S[Dark bay]\nA[In] --> B[Out]\nend\nX[Start] --> A\nY[Left] --> Z[Right]",
        );
        let theme = ThemeCompiler::new().compile_json(
            br##"{"schema_version":2,"extends":"studio","roles":{"canvas":"#FFFFFF","surface.container":"#111827","stroke.connector":"#18202B"},"form":{"elevation":"flat","marker_style":"filled"}}"##,
            None,
        ).unwrap();
        let request = SvgRequest::default()
            .with_output_profile(SvgOutputProfile::NativeCompact)
            .with_native_theme(ThemeSelection::compiled(theme));
        let draw = compare_compact_with(&source, "flowchart", request);
        assert!(
            draw.edge_layers()
                .paths
                .iter()
                .flatten()
                .any(|layer| layer.end_marker.is_some())
        );
    }

    #[cfg(all(feature = "diagram-flowchart", feature = "layout-elk"))]
    #[test]
    fn elk_replays_rounded_edges_and_expanded_markers() {
        let source = "---\nconfig:\n  layout: elk\n  look: classic\n  htmlLabels: false\n  elk:\n    lineHops: false\n  flowchart:\n    htmlLabels: false\n    curve: rounded\n---\nflowchart LR\nA[Input] -->|Route| B[Output]";
        let draw = compare_compact(source, "flowchart");
        assert!(!draw.markers().is_empty());

        let renderer = Renderer::new();
        let request = DrawListRequest::from(themed()).with_expand_markers(true);
        let expanded = renderer
            .render_draw_list_with(source, request, OperationControl::new())
            .unwrap();
        assert!(expanded.markers().is_empty());
        assert!(
            expanded
                .groups()
                .iter()
                .flat_map(|group| &group.items)
                .any(|item| match item {
                    DrawItem::Text(text) => text.text == "Route",
                    DrawItem::TextRuns(runs) => runs.runs.iter().any(|run| run.text == "Route"),
                    _ => false,
                })
        );
    }

    #[cfg(all(feature = "diagram-flowchart", feature = "layout-dagre"))]
    #[test]
    fn flowchart_admits_double_quoted_string_node_labels() {
        let source = flowchart(
            "dagre",
            "flowchart LR\nA[\"Quoted Start\"] --> B{\"Converged?\"}\nB -->|Yes| C[(\"Store Result\")]",
        );
        let draw = compare_compact(&source, "flowchart");
        for expected in ["Quoted Start", "Converged?", "Store Result"] {
            assert!(
                draw.groups()
                    .iter()
                    .flat_map(|group| &group.items)
                    .any(|item| matches!(item, DrawItem::Text(text) if text.text == expected)),
                "missing quoted node label `{expected}` in DrawList",
            );
        }
    }

    #[cfg(all(feature = "diagram-flowchart", feature = "layout-dagre"))]
    #[test]
    fn flowchart_click_metadata_belongs_to_the_corresponding_paint() {
        let body = "flowchart LR\nA[Open] --> B[Stay]\nclick A href \"https://example.com/?a=1&b=2\" \"Open a page\" _blank";
        let source = flowchart("dagre", body);
        let renderer = flowchart_renderer("loose");
        let draw = renderer.render_draw_list(&source).unwrap();
        let mut links = draw
            .groups()
            .iter()
            .filter_map(|group| group.interaction.as_ref().map(|link| (group, link)));
        let (group, link) = links.next().unwrap();
        assert!(links.next().is_none());
        assert_eq!(group.id.as_deref(), Some("A"));
        assert_eq!(group.role, DrawRole::Node);
        assert!(group.items.iter().any(|item| matches!(item, DrawItem::Text(text) if text.text == "Open" && text.reserved_bounds.is_some())));
        assert!(
            !group
                .items
                .iter()
                .any(|item| matches!(item, DrawItem::Text(text) if text.text == "Stay"))
        );
        assert_eq!(link.href.as_deref(), Some("https://example.com/?a=1&b=2"));
        assert_eq!(link.target.as_deref(), Some("_blank"));
        assert_eq!(link.tooltip.as_deref(), Some("Open a page"));
        assert!(matches!(
            renderer.render_svg_with(&source, themed(), OperationControl::new()),
            Err(merman::RenderError::Svg(
                merman_render::Error::UnsupportedSvgOutputProfile { .. }
            ))
        ));
    }

    #[cfg(all(feature = "diagram-flowchart", feature = "layout-dagre"))]
    #[test]
    fn flowchart_draw_list_and_svg_admit_the_same_navigation() {
        let source = flowchart(
            "dagre",
            "flowchart LR\nA[Notes] --> B[Web]\nclick A href \"notes:foo\" \"Open notes\" _blank\nclick B href \"https://example.com/?a=1&b=2\" \"Open web\" _blank",
        );
        for (security, expected_custom, expected_target) in [
            ("strict", None, None),
            ("loose", Some("notes:foo"), Some("_blank")),
        ] {
            let renderer = flowchart_renderer(security);
            let draw = renderer.render_draw_list(&source).unwrap();
            let svg = renderer.render_svg(&source).unwrap();
            let document = roxmltree::Document::parse(svg.svg()).unwrap();
            for (id, expected_href) in [
                ("A", expected_custom),
                ("B", Some("https://example.com/?a=1&b=2")),
            ] {
                let group = draw
                    .groups()
                    .iter()
                    .find(|group| group.id.as_deref() == Some(id))
                    .unwrap();
                let interaction = group.interaction.as_ref().unwrap();
                let anchor = document
                    .descendants()
                    .find(|node| {
                        node.has_tag_name("a")
                            && node
                                .descendants()
                                .any(|child| child.attribute("data-id") == Some(id))
                    })
                    .unwrap();
                let svg_href = anchor.attribute(("http://www.w3.org/1999/xlink", "href"));
                assert_eq!(svg_href, expected_href, "{security}: {id}");
                assert_eq!(interaction.href.as_deref(), svg_href, "{security}: {id}");
                let svg_target = anchor.attribute("target");
                assert_eq!(svg_target, expected_target, "{security}: {id}");
                assert_eq!(
                    interaction.target.as_deref(),
                    svg_target,
                    "{security}: {id}"
                );
            }
        }
    }

    #[cfg(all(feature = "diagram-flowchart", feature = "layout-dagre"))]
    #[test]
    fn prepared_family_draw_list_rejects_required_portability() {
        use merman::svg::ThemePortabilityRequirement;
        use merman_render::environment::RenderEnvironment;
        use merman_render::svg::SvgRenderOptions;

        let source = flowchart("dagre", "flowchart LR\nA --> B");
        let diagram = merman::MermaidEngine::new()
            .parse_diagram_for_render_model_sync(&source, merman::ParseOptions::strict())
            .unwrap()
            .unwrap();
        let session = RenderEnvironment::deterministic()
            .with_theme_portability_requirement(ThemePortabilityRequirement::RequirePortable)
            .begin_session()
            .unwrap();
        let artifact = merman_render::family::prepare(
            diagram.presentation(),
            &merman_render::LayoutOptions::default(),
            session,
        )
        .unwrap();
        assert!(matches!(
            artifact.render_draw_list(&SvgRenderOptions::default()),
            Err(merman_render::Error::PortabilityUnavailableForTarget {
                target: "draw-list"
            })
        ));
    }

    #[cfg(all(feature = "diagram-flowchart", feature = "layout-dagre"))]
    #[test]
    fn flowchart_cluster_tooltip_is_attached_to_the_cluster_shell() {
        let source = flowchart(
            "dagre",
            "flowchart LR\nsubgraph Bay[Work bay]\nA[Open] --> B[Stay]\nend\nclick Bay href \"https://example.com\" \"About this bay\"",
        );
        let draw = Renderer::new().render_draw_list(&source).unwrap();
        let group = draw
            .groups()
            .iter()
            .find(|group| group.id.as_deref() == Some("Bay"))
            .unwrap();
        assert_eq!(group.role, DrawRole::Cluster);
        assert_eq!(
            group.interaction.as_ref().unwrap().tooltip.as_deref(),
            Some("About this bay")
        );
        assert!(matches!(group.items.first(), Some(DrawItem::Rect { .. })));
    }

    #[cfg(feature = "diagram-sequence")]
    #[test]
    fn sequence_replays_actors_activations_messages_notes_and_blocks() {
        let source = "sequenceDiagram\naccTitle: Service exchange\naccDescr: A request and response\nparticipant Client\nparticipant Server\nactivate Server\nopt Cached\nClient->>Server: Request<br>again\nNote over Server: Available\nServer-->>Client: Response\nend\ndeactivate Server";
        let source = format!("{}{source}", super::SEQUENCE_CONFIG);
        let draw = compare_compact(&source, "sequence");
        assert_eq!(draw.metadata().title.as_deref(), Some("Service exchange"));
        assert_eq!(
            draw.metadata().description.as_deref(),
            Some("A request and response")
        );
        for role in [
            DrawRole::Node,
            DrawRole::Edge,
            DrawRole::Activation,
            DrawRole::Note,
            DrawRole::Cluster,
        ] {
            assert!(
                draw.groups().iter().any(|group| group.role == role),
                "missing {role:?}"
            );
        }
        assert!(draw.groups().iter().flat_map(|group| &group.items).any(|item| {
            matches!(item, DrawItem::Text(text) if text.text == "Request" && text.reserved_bounds.is_some())
        }));
    }

    fn compare_compact(source: &str, family: &str) -> DrawList {
        compare_compact_with(source, family, themed())
    }

    fn compare_compact_with(source: &str, family: &str, svg_request: SvgRequest) -> DrawList {
        let renderer = Renderer::new();
        let request: DrawListRequest = svg_request.clone().into();
        let draw = renderer
            .render_draw_list_with(source, request.clone(), OperationControl::new())
            .unwrap();
        let json = renderer
            .render_draw_list_json_with(source, request, OperationControl::new())
            .unwrap();
        assert_eq!(json, serde_json::to_string(&draw).unwrap());
        let json: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(draw.schema_version(), DRAW_LIST_SCHEMA_VERSION);
        assert_eq!(json["schemaVersion"], 1);
        assert_eq!(json["family"], family);
        assert_eq!(draw.family(), family);
        assert!(!draw.markers().is_empty());

        let svg = renderer
            .render_svg_with(source, svg_request, OperationControl::new())
            .unwrap();
        let document = roxmltree::Document::parse(svg.svg()).unwrap();
        let root = document.root_element();
        let size = draw.viewport();
        let view = size.view_box;
        assert_eq!(
            numbers(root.attribute("viewBox").unwrap()),
            [view.x, view.y, view.width, view.height]
        );
        assert_attr(root, "width", size.width);
        assert_attr(root, "height", size.height);
        let canvas = root
            .children()
            .find(|node| node.attribute("data-scene-role") == Some("canvas"))
            .unwrap();
        assert_box(canvas, view);
        assert_color(canvas, "fill", size.canvas.unwrap());
        let svg_markers: Vec<_> = root
            .descendants()
            .filter(|node| node.has_tag_name("marker"))
            .collect();
        assert_eq!(draw.markers().len(), svg_markers.len());
        for (marker, svg) in draw.markers().iter().zip(svg_markers) {
            assert_attr(svg, "markerWidth", marker.width);
            assert_attr(svg, "markerHeight", marker.height);
            assert_attr(svg, "refX", marker.reference[0]);
            assert_attr(svg, "refY", marker.reference[1]);
            let path = svg.first_element_child().unwrap();
            assert_commands(path, &marker.commands);
            assert_paint(path, marker.paint);
        }
        let svg_groups: Vec<_> = root
            .children()
            .filter(|node| node.has_tag_name("g"))
            .collect();
        assert_eq!(draw.groups().len(), svg_groups.len());
        let mut edge_rows = draw.edge_layers().paths.iter();
        for (group, svg) in draw.groups().iter().zip(svg_groups) {
            let role = serde_json::to_value(group.role).unwrap();
            assert_eq!(svg.attribute("data-scene-role"), role.as_str());
            let mut elements = svg.children().filter(|node| node.is_element());
            for item in &group.items {
                let node = elements.next().expect("draw item must have SVG paint");
                let (path, separate_markers) = match item {
                    DrawItem::WindowedPath { path, window } => {
                        assert!(node.has_tag_name("defs"));
                        assert!(!window.cutouts.is_empty());
                        let shaft = elements.next().unwrap();
                        assert!(shaft.attribute("clip-path").is_some());
                        assert_path(shaft, path, draw.markers().len(), window.separate_markers);
                        if window.separate_markers {
                            assert_carrier(elements.next().unwrap(), path);
                        }
                        (Some(path), window.separate_markers)
                    }
                    DrawItem::Path(path) => {
                        assert_path(node, path, draw.markers().len(), false);
                        (Some(path), false)
                    }
                    _ => {
                        assert_item(node, item);
                        (None, false)
                    }
                };
                if group.role == DrawRole::Edge && !draw.edge_layers().paths.is_empty() {
                    for layer in edge_rows.next().unwrap() {
                        let svg_layer = elements.next().unwrap();
                        let clip = svg_layer.attribute("clip-path").unwrap();
                        assert!(clip.ends_with(&format!("-scene-surface-{})", layer.clip)));
                        assert!(draw.edge_layers().clips[layer.clip].is_some());
                        let path = path.unwrap();
                        let overlay = DrawPath {
                            paint: DrawPaint {
                                stroke: path.paint.stroke.map(|stroke| DrawStroke {
                                    color: layer.color,
                                    ..stroke
                                }),
                                ..path.paint
                            },
                            start_marker: layer.start_marker,
                            end_marker: layer.end_marker,
                            commands: path.commands.clone(),
                            clips: path.clips.clone(),
                        };
                        let mut children = svg_layer.children().filter(|node| node.is_element());
                        assert_path(
                            children.next().unwrap(),
                            &overlay,
                            draw.markers().len(),
                            separate_markers,
                        );
                        if separate_markers {
                            assert_carrier(children.next().unwrap(), &overlay);
                        }
                        assert!(children.next().is_none());
                    }
                }
            }
            assert!(elements.next().is_none());
        }
        assert!(edge_rows.next().is_none());
        draw
    }

    fn inherited_attr<'tree>(node: Node<'tree, '_>, name: &str) -> Option<&'tree str> {
        node.attribute(name).or_else(|| {
            node.ancestors()
                .skip(1)
                .filter(|ancestor| ancestor.has_tag_name("g"))
                .find_map(|group| group.attribute(name))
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

    fn numbers(text: &str) -> Vec<f64> {
        text.split(|ch: char| ch.is_ascii_whitespace() || ch == ',')
            .filter(|part| !part.is_empty())
            .map(|part| part.parse().unwrap())
            .collect()
    }

    fn assert_attr(node: Node<'_, '_>, name: &str, value: f64) {
        let raw = match name {
            "font-size" | "stroke-width" => inherited_attr(node, name),
            _ => node.attribute(name),
        }
        .unwrap_or_else(|| panic!("missing {name} on {}", node.tag_name().name()));
        assert_eq!(
            raw.trim_end_matches("px").parse::<f64>().unwrap(),
            value,
            "{name}"
        );
    }

    fn assert_box(node: Node<'_, '_>, bounds: DrawBox) {
        for (name, value) in [
            ("x", bounds.x),
            ("y", bounds.y),
            ("width", bounds.width),
            ("height", bounds.height),
        ] {
            assert_attr(node, name, value);
        }
    }

    fn assert_color(node: Node<'_, '_>, name: &str, color: DrawColor) {
        let emitted = inherited_attr(node, name).unwrap();
        let rgb = if let Some(hex) = emitted.strip_prefix('#') {
            [0, 2, 4]
                .map(|offset| f64::from(u8::from_str_radix(&hex[offset..offset + 2], 16).unwrap()))
                .to_vec()
        } else {
            numbers(
                emitted
                    .strip_prefix("rgb(")
                    .unwrap()
                    .strip_suffix(')')
                    .unwrap(),
            )
        };
        assert_eq!(rgb, [color.red, color.green, color.blue]);
        let opacity = format!("{name}-opacity");
        let alpha = node
            .attribute(opacity.as_str())
            .map_or(1.0, |value| value.parse().unwrap());
        assert_eq!(alpha, color.alpha);
    }

    fn assert_paint(node: Node<'_, '_>, paint: DrawPaint) {
        if let Some(fill) = paint.fill {
            assert_color(node, "fill", fill);
        } else {
            assert_eq!(inherited_attr(node, "fill"), Some("none"));
        }
        if let Some(stroke) = paint.stroke {
            assert_color(node, "stroke", stroke.color);
            assert_attr(node, "stroke-width", stroke.width);
            assert_eq!(
                node.attribute("stroke-dasharray").map(numbers),
                stroke.dash.map(|dash| dash.to_vec())
            );
        } else {
            assert!(inherited_attr(node, "stroke").is_none());
        }
    }

    fn assert_item(node: Node<'_, '_>, item: &DrawItem) {
        let (tag, paint) = match item {
            DrawItem::Rect {
                bounds,
                radius,
                paint,
            } => {
                assert_box(node, *bounds);
                assert_eq!(
                    node.attribute("rx")
                        .map_or(0.0, |value| value.parse().unwrap()),
                    *radius
                );
                ("rect", *paint)
            }
            DrawItem::Circle {
                center,
                radius,
                paint,
            } => {
                assert_attr(node, "cx", center[0]);
                assert_attr(node, "cy", center[1]);
                assert_attr(node, "r", *radius);
                ("circle", *paint)
            }
            DrawItem::Ellipse {
                center,
                radii,
                paint,
            } => {
                assert_attr(node, "cx", center[0]);
                assert_attr(node, "cy", center[1]);
                assert_attr(node, "rx", radii[0]);
                assert_attr(node, "ry", radii[1]);
                ("ellipse", *paint)
            }
            DrawItem::Polygon { points, paint } => {
                assert_eq!(
                    numbers(node.attribute("points").unwrap()),
                    points.iter().flatten().copied().collect::<Vec<_>>()
                );
                ("polygon", *paint)
            }
            DrawItem::Text(text) => {
                assert!(node.has_tag_name("text"));
                assert_text_style(node, text.anchor, text.baseline, &text.style);
                assert_run(node, &text.text, text.position, text.dy);
                return;
            }
            DrawItem::TextRuns(text) => {
                assert!(node.has_tag_name("text"));
                assert_text_style(node, text.anchor, text.baseline, &text.style);
                assert_eq!(
                    node.attribute("textLength")
                        .map(|value| value.parse().unwrap()),
                    text.text_length
                );
                let spans: Vec<_> = node.children().filter(|child| child.is_element()).collect();
                assert_eq!(spans.len(), text.runs.len());
                for (span, run) in spans.into_iter().zip(&text.runs) {
                    assert!(span.has_tag_name("tspan"));
                    assert_run(span, &run.text, run.position, run.dy);
                }
                return;
            }
            DrawItem::Path(_) | DrawItem::WindowedPath { .. } => unreachable!(),
        };
        assert!(node.has_tag_name(tag));
        assert_paint(node, paint);
    }

    fn assert_text_style(
        node: Node<'_, '_>,
        anchor: DrawTextAnchor,
        baseline: DrawTextBaseline,
        style: &DrawTextStyle,
    ) {
        for (attribute, expected) in [
            ("text-anchor", serde_json::to_value(anchor).unwrap()),
            ("dominant-baseline", serde_json::to_value(baseline).unwrap()),
            ("font-style", serde_json::to_value(style.style).unwrap()),
        ] {
            let actual = match attribute {
                "dominant-baseline" => node.attribute(attribute),
                _ => inherited_attr(node, attribute),
            };
            assert_eq!(actual, expected.as_str());
        }
        assert_attr(node, "font-size", style.size);
        assert_eq!(
            inherited_attr(node, "font-weight").map(|value| value.parse().unwrap()),
            style.weight
        );
        assert!(!style.families.is_empty());
        let font = inherited_attr(node, "font-family").unwrap();
        for family in &style.families {
            let entry = serde_json::to_value(family).unwrap();
            assert!(font.contains(entry["name"].as_str().unwrap()));
        }
        assert_color(node, "fill", style.fill);
    }

    fn assert_run(node: Node<'_, '_>, text: &str, position: [f64; 2], dy: f64) {
        assert_attr(node, "x", position[0]);
        assert_attr(node, "y", position[1]);
        assert_attr(node, "dy", dy);
        assert_eq!(node.text().unwrap_or_default(), text);
    }

    fn assert_commands(node: Node<'_, '_>, commands: &[DrawPathCommand]) {
        let path = node.attribute("d").unwrap();
        let expected: Vec<_> = commands
            .iter()
            .map(|command| {
                let mut operands = Vec::new();
                let op = match *command {
                    DrawPathCommand::MoveTo { end } => {
                        operands.extend(end);
                        'M'
                    }
                    DrawPathCommand::LineTo { end } => {
                        operands.extend(end);
                        'L'
                    }
                    DrawPathCommand::QuadTo { control, end } => {
                        operands.extend(control);
                        operands.extend(end);
                        'Q'
                    }
                    DrawPathCommand::CubicTo {
                        control1,
                        control2,
                        end,
                    } => {
                        operands.extend(control1);
                        operands.extend(control2);
                        operands.extend(end);
                        'C'
                    }
                    DrawPathCommand::ArcTo {
                        radii,
                        x_axis_rotation_deg,
                        large_arc,
                        clockwise,
                        end,
                    } => {
                        operands.extend(radii);
                        operands.extend([
                            x_axis_rotation_deg,
                            f64::from(u8::from(large_arc)),
                            f64::from(u8::from(clockwise)),
                        ]);
                        operands.extend(end);
                        'A'
                    }
                    DrawPathCommand::Close => 'Z',
                };
                (op, operands)
            })
            .collect();
        assert_eq!(path_segments(path), expected, "{path}");
    }

    fn assert_path(
        node: Node<'_, '_>,
        path: &DrawPath,
        marker_count: usize,
        separate_markers: bool,
    ) {
        assert!(node.has_tag_name("path"));
        assert_commands(node, &path.commands);
        assert_paint(node, path.paint);
        for marker in [path.start_marker, path.end_marker].into_iter().flatten() {
            assert!(marker < marker_count);
        }
        assert_markers(
            node,
            if separate_markers {
                None
            } else {
                path.start_marker
            },
            if separate_markers {
                None
            } else {
                path.end_marker
            },
        );
    }

    fn assert_carrier(node: Node<'_, '_>, path: &DrawPath) {
        assert_commands(node, &path.commands);
        assert_eq!(inherited_attr(node, "stroke"), Some("none"));
        assert_markers(node, path.start_marker, path.end_marker);
    }

    fn assert_markers(node: Node<'_, '_>, start: Option<usize>, end: Option<usize>) {
        for (attr, marker) in [("marker-start", start), ("marker-end", end)] {
            match marker {
                Some(index) => assert!(
                    inherited_attr(node, attr)
                        .unwrap()
                        .ends_with(&format!("-scene-marker-{index})"))
                ),
                None => assert!(inherited_attr(node, attr).is_none()),
            }
        }
    }
}

#[cfg(feature = "diagram-sequence")]
#[test]
fn bounded_facade_json_rejects_before_writing_and_finishes_after_commit() {
    use std::io::{self, Write};

    use merman::svg::{RenderResourcePolicy, ResourceLimitId};
    use merman::{DrawListRequest, OperationControl, RenderError, Renderer};

    struct CancellingWriter<'a> {
        control: &'a OperationControl,
        bytes: Vec<u8>,
    }

    impl Write for CancellingWriter<'_> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let count = bytes.len().min(17);
            self.bytes.extend_from_slice(&bytes[..count]);
            self.control.cancel();
            Ok(count)
        }

        fn flush(&mut self) -> io::Result<()> {
            panic!("the facade must leave flushing to the caller")
        }
    }

    let renderer = Renderer::new();
    let source = &format!("{SEQUENCE_CONFIG}sequenceDiagram\nAlice->>Bob: Ready");
    let expected = renderer.render_draw_list_json(source).unwrap();
    let request = |limit| {
        let mut request = DrawListRequest::default();
        let policy = RenderResourcePolicy::default()
            .with_limit(ResourceLimitId::MaxLayoutJsonBytes, limit)
            .unwrap();
        request.environment = request.environment.with_resource_policy(policy);
        request
    };
    let mut bytes = Vec::new();
    let error = renderer
        .write_draw_list_json(
            source,
            request(expected.len() - 1),
            OperationControl::new(),
            &mut bytes,
        )
        .unwrap_err();
    assert!(
        matches!(error, RenderError::ResourceLimitExceeded(details) if details.id == "max_layout_json_bytes")
    );
    assert!(bytes.is_empty());
    renderer
        .render_draw_list_with(source, request(1), OperationControl::new())
        .unwrap();
    assert!(matches!(
        renderer.write_draw_list_json(
            source, request(1).with_expand_markers(true), OperationControl::new(), &mut bytes,
        ),
        Err(RenderError::ResourceLimitExceeded(details)) if details.id == "max_layout_json_bytes"
    ));
    assert!(bytes.is_empty());

    let control = OperationControl::new();
    let mut writer = CancellingWriter {
        control: &control,
        bytes,
    };
    renderer
        .write_draw_list_json(
            source,
            request(expected.len()),
            control.clone(),
            &mut writer,
        )
        .unwrap();
    assert!(control.is_cancelled());
    assert_eq!(writer.bytes, expected.as_bytes());

    let mut bytes = Vec::new();
    assert!(matches!(
        renderer.write_draw_list_json(source, request(expected.len()), control, &mut bytes),
        Err(RenderError::Cancelled(_))
    ));
    assert!(bytes.is_empty());
}

#[cfg(any(
    feature = "diagram-sankey",
    all(feature = "diagram-flowchart", feature = "layout-dagre")
))]
#[test]
fn rejects_unadmitted_families_and_flowchart_constructs() {
    let renderer = merman::Renderer::new();
    let sources = [
        #[cfg(feature = "diagram-sankey")]
        "---\nconfig:\n  sankey:\n    linkColor: gradient\n---\nsankey-beta\nA,B,10",
        #[cfg(all(feature = "diagram-flowchart", feature = "layout-dagre"))]
        "---\nconfig:\n  layout: dagre\n  htmlLabels: true\n  flowchart:\n    curve: linear\n---\nflowchart LR\nA --> B",
        #[cfg(all(feature = "diagram-flowchart", feature = "layout-dagre"))]
        "---\nconfig:\n  layout: dagre\n  look: handDrawn\n  htmlLabels: false\n  flowchart:\n    curve: linear\n---\nflowchart LR\nA --> B",
    ];
    for source in sources {
        if !cfg!(feature = "rough-svg") && source.contains("look: handDrawn") {
            crate::native_compact_contracts::assert_missing_rough(
                renderer.render_draw_list(source).unwrap_err(),
            );
            continue;
        }
        assert!(matches!(
            renderer.render_draw_list(source),
            Err(merman::RenderError::Svg(
                merman_render::Error::UnsupportedSvgOutputProfile { .. }
            ))
        ));
    }
}

#[cfg(all(feature = "all-diagrams", feature = "layout-shoal"))]
#[test]
fn direct_binary_draw_list_matches_intermediate_and_honors_limits_and_cancellation() {
    use merman::svg::{RenderResourcePolicy, ResourceLimitId};
    use merman::{
        DrawList, OperationControl, OperationPhase, PrepareSourceRequest, RenderError, Renderer,
    };
    use merman_render::draw_list::DrawListOptions;
    use merman_render::environment::RenderEnvironment;
    use merman_render::resources::OperationWorkMeter;
    use merman_render::svg::SvgRenderOptions;

    let renderer = Renderer::new();
    let graph = "---\nconfig:\n  layout: shoal\n  look: classic\n  htmlLabels: false\n  flowchart:\n    htmlLabels: false\n    curve: linear\n---\n";
    let families: &[(&str, &str)] = &[
        (
            "flowchart",
            "flowchart LR\nsubgraph Bay[Bay]\nA[Start] -->|ok| B{Done}\nend",
        ),
        ("sequence", "sequenceDiagram\nAlice->>Bob: Ready"),
        ("class", "classDiagram\nAlpha --> Beta : uses"),
        ("state", "stateDiagram-v2\nIdle --> Running : start"),
        ("er", "erDiagram\nCUSTOMER ||--o{ ORDER : places"),
        ("pie", "pie title Release\n\"Done\" : 7\n\"Left\" : 3"),
        (
            "gantt",
            "gantt\n  title Plan\n  dateFormat YYYY-MM-DD\n  section Build\n  Ship :a1, 2026-01-01, 2d",
        ),
        (
            "mindmap",
            "mindmap\n  root((Merman))\n    Direct\n    Binary",
        ),
    ];

    let unbounded_meter =
        OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());

    for &(family_name, body) in families {
        let source = match family_name {
            "flowchart" | "class" | "state" | "er" => format!("{graph}{body}\n"),
            "sequence" => format!("{SEQUENCE_CONFIG}{body}\n"),
            _ => format!("{body}\n"),
        };
        let prepared = renderer
            .prepare_source(PrepareSourceRequest::new(&source, OperationControl::new()))
            .unwrap()
            .unwrap();
        let parsed = merman::MermaidEngine::new()
            .parse_diagram_for_render_model_sync(&source, merman::ParseOptions::strict())
            .unwrap()
            .unwrap();

        for expand in [false, true] {
            let request = renderer
                .default_draw_list_request()
                .with_expand_markers(expand);
            let direct_bytes = renderer
                .render_draw_list_binary_with(&source, request.clone(), OperationControl::new())
                .unwrap_or_else(|err| panic!("{family_name} (expand={expand}): {err:?}"));
            let prepared_bytes = renderer
                .render_prepared_draw_list_binary(
                    &prepared,
                    request.clone(),
                    OperationControl::new(),
                )
                .unwrap();
            let json = renderer
                .render_draw_list_json_with(&source, request.clone(), OperationControl::new())
                .unwrap();
            let from_json_bytes = DrawList::from_json(&json)
                .unwrap()
                .to_binary_bounded(&unbounded_meter)
                .unwrap();

            assert_eq!(
                direct_bytes, prepared_bytes,
                "{family_name} (expand={expand}) prepared parity"
            );
            assert_eq!(
                direct_bytes, from_json_bytes,
                "{family_name} (expand={expand}) JSON-roundtrip parity"
            );
            assert_eq!(
                DrawList::from_binary(&direct_bytes).unwrap(),
                DrawList::from_json(&json).unwrap(),
                "{family_name} (expand={expand}) decoded equality"
            );

            // Verify PreparedFamily::render_draw_list_binary_with_options matches
            // PreparedFamily::render_draw_list_with_options -> to_binary_bounded byte-for-byte.
            let session = RenderEnvironment::deterministic().begin_session().unwrap();
            let meter = session.work_meter().clone();
            let family_artifact = merman_render::family::prepare(
                parsed.presentation(),
                &merman_render::LayoutOptions::default(),
                session,
            )
            .unwrap();
            let direct_family_bytes = family_artifact
                .render_draw_list_binary_with_options(
                    &SvgRenderOptions::default(),
                    &DrawListOptions {
                        expand_markers: expand,
                    },
                )
                .unwrap();
            let via_draw_list = family_artifact
                .render_draw_list_with_options(
                    &SvgRenderOptions::default(),
                    &DrawListOptions {
                        expand_markers: false,
                    },
                )
                .unwrap();
            let via_draw_list_bytes = if expand {
                via_draw_list
                    .into_expanded_markers_for_binary(&meter)
                    .unwrap()
                    .to_binary_bounded(&meter)
                    .unwrap()
            } else {
                via_draw_list.to_binary_bounded(&meter).unwrap()
            };
            assert_eq!(
                direct_family_bytes, via_draw_list_bytes,
                "{family_name} (expand={expand}) PreparedFamily direct vs intermediate parity"
            );
            assert_eq!(
                direct_family_bytes, direct_bytes,
                "{family_name} (expand={expand}) PreparedFamily vs Renderer parity"
            );
        }
    }

    // Verify exact byte-budget enforcement and Emit-phase cancellation on both direct and expanded paths.
    let source = format!("{graph}flowchart LR\nA[Start] -->|ok| B[End]\n");
    let prepared = renderer
        .prepare_source(PrepareSourceRequest::new(&source, OperationControl::new()))
        .unwrap()
        .unwrap();
    let parsed = merman::MermaidEngine::new()
        .parse_diagram_for_render_model_sync(&source, merman::ParseOptions::strict())
        .unwrap()
        .unwrap();

    for expand in [false, true] {
        let base_request = renderer
            .default_draw_list_request()
            .with_expand_markers(expand);
        let bytes = renderer
            .render_draw_list_binary_with(&source, base_request.clone(), OperationControl::new())
            .unwrap();

        for limit in [bytes.len(), bytes.len() - 1] {
            let mut capped = base_request.clone();
            capped.environment = capped.environment.with_resource_policy(
                RenderResourcePolicy::default()
                    .with_limit(ResourceLimitId::MaxLayoutJsonBytes, limit)
                    .unwrap(),
            );
            for result in [
                renderer.render_draw_list_binary_with(
                    &source,
                    capped.clone(),
                    OperationControl::new(),
                ),
                renderer.render_prepared_draw_list_binary(
                    &prepared,
                    capped,
                    OperationControl::new(),
                ),
            ] {
                if limit == bytes.len() {
                    assert_eq!(result.unwrap(), bytes);
                } else {
                    assert!(matches!(
                        result,
                        Err(RenderError::ResourceLimitExceeded(details))
                            if details.id == "max_layout_json_bytes"
                    ));
                }
            }
        }

        // Pre-cancelled Renderer request must fail cleanly without emitting.
        let cancelled = OperationControl::new();
        cancelled.cancel();
        assert!(matches!(
            renderer.render_prepared_draw_list_binary(&prepared, base_request.clone(), cancelled),
            Err(RenderError::Cancelled(_))
        ));

        // Cancelling after prepare() must fail at OperationPhase::Emit inside PreparedFamily.
        let control = OperationControl::new();
        let session = RenderEnvironment::deterministic()
            .begin_session_with_control(control.clone())
            .unwrap();
        let family_artifact = merman_render::family::prepare(
            parsed.presentation(),
            &merman_render::LayoutOptions::default(),
            session,
        )
        .unwrap();
        control.cancel();
        let err = family_artifact
            .render_draw_list_binary_with_options(
                &SvgRenderOptions::default(),
                &DrawListOptions {
                    expand_markers: expand,
                },
            )
            .unwrap_err();
        assert!(
            matches!(
                err,
                merman_render::Error::Cancelled(c) if c.phase == OperationPhase::Emit
            ),
            "expected Emit cancellation (expand={expand}), got {err:?}"
        );
    }
}
