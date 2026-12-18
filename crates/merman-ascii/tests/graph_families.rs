//! Consolidated integration test harness for graph-based ASCII diagram families.

#[allow(dead_code)]
mod support;

#[cfg(feature = "diagram-flowchart")]
#[path = "adaptive_graph.rs"]
mod adaptive_graph;

#[cfg(feature = "diagram-agentflow")]
#[path = "agentflow_model.rs"]
mod agentflow_model;

#[cfg(feature = "diagram-architecture")]
#[path = "architecture_model.rs"]
mod architecture_model;

#[cfg(feature = "diagram-block")]
#[path = "block_model.rs"]
mod block_model;

#[cfg(feature = "diagram-c4")]
#[path = "c4_model.rs"]
mod c4_model;

#[cfg(feature = "diagram-flowchart")]
#[path = "compound_endpoint_readability.rs"]
mod compound_endpoint_readability;

#[cfg(feature = "diagram-flowchart")]
#[path = "compound_geometry.rs"]
mod compound_geometry;

#[cfg(feature = "diagram-flowchart")]
#[path = "compound_readability.rs"]
mod compound_readability;

#[cfg(feature = "diagram-flowchart")]
#[path = "flowchart_model.rs"]
mod flowchart_model;

#[cfg(feature = "diagram-flowchart")]
#[path = "flowchart_subgraph_endpoints.rs"]
mod flowchart_subgraph_endpoints;

#[cfg(any(
    feature = "diagram-flowchart",
    feature = "diagram-state",
    feature = "diagram-swimlane"
))]
#[path = "graph_fallback.rs"]
mod graph_fallback;

#[cfg(any(feature = "diagram-state", feature = "diagram-swimlane"))]
#[path = "graph_family_viewports.rs"]
mod graph_family_viewports;

#[cfg(feature = "diagram-flowchart")]
#[path = "graph_fixture.rs"]
mod graph_fixture;

#[cfg(any(
    feature = "diagram-flowchart",
    feature = "diagram-state",
    feature = "diagram-swimlane"
))]
#[path = "graph_layout_quality.rs"]
mod graph_layout_quality;

#[cfg(any(feature = "diagram-flowchart", feature = "diagram-state"))]
#[path = "group_titles.rs"]
mod group_titles;

#[cfg(feature = "diagram-flowchart")]
#[path = "presentation_floor.rs"]
mod presentation_floor;

#[cfg(any(feature = "diagram-architecture", feature = "diagram-agentflow"))]
#[path = "reading_records.rs"]
mod reading_records;

#[cfg(feature = "diagram-requirement")]
#[path = "requirement_model.rs"]
mod requirement_model;

#[cfg(feature = "diagram-flowchart")]
#[path = "scene_planning_corpus.rs"]
mod scene_planning_corpus;

#[cfg(feature = "diagram-flowchart")]
#[path = "shape_terminals.rs"]
mod shape_terminals;

#[cfg(feature = "diagram-state")]
#[path = "state_model.rs"]
mod state_model;

#[cfg(feature = "diagram-usecase")]
#[path = "usecase_model.rs"]
mod usecase_model;

#[path = "../../merman-ascii-test-contracts/src/terminal.rs"]
mod terminal;

#[cfg(all(
    feature = "diagram-er",
    feature = "diagram-class",
    feature = "diagram-sequence",
    feature = "diagram-zenuml"
))]
#[test]
fn terminal_samples() {
    use merman_ascii::*;
    use merman_model::{OperationControl, runtime::RuntimePolicy};
    for (name, source) in [
        (
            "c4",
            "C4Context\nPerson(p, \"Customer\")\nSystem(s, \"Bank\")\nRel(p, s, \"Uses\", \"HTTPS\")\n",
        ),
        (
            "architecture",
            "architecture-beta\ngroup cloud(cloud)[Platform]\nservice api(server)[API] in cloud\nservice db(database)[Store] in cloud\napi:R --> L:db\n",
        ),
        (
            "requirement",
            "requirementDiagram\nrequirement reliable {\nid: \"R-1\"\ntext: Handle requests\nrisk: high\nverifymethod: test\n}\nelement suite {\ntype: test suite\n}\nsuite - verifies -> reliable\n",
        ),
        (
            "agentflow",
            "agentflow-beta LR\nstart((Start)) --> agent[Planner] --> tool[/Search/] --> done((End))\n",
        ),
        ("zenuml", "zenuml\nAlice->Bob: Hello\nBob-->Alice: Reply\n"),
        (
            "usecase",
            "usecase-beta\ndirection LR\nactor User\nsystemBoundary S(Portal)\nA(Sign in)\nB(Check)\nend\nUser --> A\nA ..>:include B\n",
        ),
        (
            "block",
            "block-beta\ncolumns 2\nA[\"Read\"] B[\"Write\"]\nC[\"Save\"] D[\"Send\"]\nA --> B\nA --> C\nB --> D\nC --> D\n",
        ),
        (
            "swimlane",
            "swimlane-beta LR\nsubgraph C[Customer]\nA[Order]\nend\nsubgraph S[Store]\nB[Ship]\nend\nA --> B\n",
        ),
        (
            "er",
            "erDiagram\nCUSTOMER ||--o{ ORDER : places\nCUSTOMER {\nint id PK\nstring name\n}\nORDER {\nint id PK\nint customer_id FK\n}\n",
        ),
        (
            "class",
            "classDiagram\nAnimal <|-- Dog\nclass Animal~T~ {\n+String name\n+eat()\n}\n",
        ),
        (
            "sequence",
            "sequenceDiagram\nAlice->>Bob: Hello\nBob-->>Alice: Reply\n",
        ),
        ("flowchart", "flowchart TB\nA[One] --> B[Two]\n"),
        ("state", "stateDiagram-v2\nIdle --> Active: run\n"),
    ] {
        let parsed = merman_core::SemanticParser::new()
            .parse_diagram_sync(source)
            .unwrap();
        for profile in [TerminalWidthProfile::Unicode, TerminalWidthProfile::Cjk] {
            for options in [AsciiRenderOptions::unicode(), AsciiRenderOptions::ascii()] {
                let render = |mode, viewport| {
                    let operation = RuntimePolicy::deterministic().begin_operation().unwrap();
                    AsciiRenderer::new(
                        options
                            .with_terminal_width_profile(profile)
                            .with_color_mode(mode),
                    )
                    .unwrap()
                    .render_parsed_report(
                        &parsed,
                        viewport,
                        &OperationControl::new(),
                        &operation,
                        AsciiResourcePolicy::default(),
                    )
                    .unwrap_or_else(|error| panic!("{name}: {error:?}"))
                };
                let unrestricted = AsciiViewportPolicy::unrestricted();
                let output = render(AsciiColorMode::Plain, unrestricted);
                if profile == TerminalWidthProfile::Unicode
                    && options.charset == AsciiCharset::Unicode
                {
                    println!("@@{name}\n{}", output.text);
                }
                assert_eq!(output.projection, AsciiProjection::Diagrammatic, "{name}");
                match name {
                    "block" => assert!(output.emitted_extent.height <= 7, "{}", output.text),
                    "flowchart" => assert!(output.emitted_extent.height <= 8),
                    "sequence" => assert_eq!(output.emitted_extent.height, 10),
                    "swimlane" => {
                        let border = output.text.lines().next().unwrap();
                        assert!(border.contains(" Customer ") && border.contains(" Store "));
                    }
                    "usecase" => {
                        assert!(output.text.contains("<<include>>") && output.text.contains("/|\\"))
                    }
                    _ => {}
                }
                terminal::assert_repeatable(|| render(AsciiColorMode::Plain, unrestricted).text);
                for mode in [
                    AsciiColorMode::Ansi16,
                    AsciiColorMode::Ansi256,
                    AsciiColorMode::TrueColor,
                    AsciiColorMode::Html,
                ] {
                    let encoded = render(mode, unrestricted);
                    assert_eq!(
                        encoded.emitted_extent, output.emitted_extent,
                        "{name} {mode:?}"
                    );
                    terminal::assert_no_dump_noise(&encoded.text, source);
                }
                let narrow = render(
                    AsciiColorMode::Plain,
                    AsciiViewportPolicy::with_max_width(8).overflow(OverflowPolicy::Fallback),
                );
                assert!(narrow.emitted_extent.width <= 8);
                for text in [&output.text, &narrow.text] {
                    terminal::assert_plain(text);
                    terminal::assert_no_dump_noise(text, source);
                    if options.charset == AsciiCharset::Ascii {
                        terminal::assert_ascii(text);
                    }
                }
            }
        }
    }
}
