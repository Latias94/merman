#[allow(unused_imports)]
use crate::support;

use merman_analysis::FenceTextIndexSource;
use merman_core::EditorSemanticKind;
use merman_editor_core::{
    DocumentKind, Position, Range, RenameError, document_symbols, folding_ranges, goto_definition,
    hover, prepare_rename, references, rename, search_document_symbols, selection_range,
    selection_ranges,
};
use support::SnapshotHarness;

#[test]
fn document_symbols_include_root_and_child_items() {
    let harness = SnapshotHarness::new();
    let snapshot = harness
        .analyze(
            "file:///tmp/example.mmd",
            1,
            "flowchart TD\nsubgraph group\nA-->B\nend\n".to_string(),
            DocumentKind::Diagram,
        )
        .expect("test source should be accepted");

    let symbols = document_symbols(&snapshot);

    assert_eq!(symbols.len(), 1);
    assert_eq!(symbols[0].name, "flowchart-v2 diagram");
    assert_eq!(symbols[0].kind, EditorSemanticKind::Module);
    assert_eq!(symbols[0].fact_source, FenceTextIndexSource::ParserComplete);
    assert!(
        symbols[0]
            .children
            .iter()
            .any(|symbol| symbol.name == "group")
    );
}

#[test]
#[cfg(feature = "diagram-journey")]
fn journey_multiline_sections_keep_outline_ranges_in_markdown() {
    let source = concat!(
        "# Checkout\r\n\r\n```mermaid\r\njourney\r\n",
        "title\r\n%% Removed before parsing\r\nRelease\r\n",
        "section\r\n\u{feff}Delivery\r\n",
        "\u{feff}Pay:4:Customer\r\n```\r\n",
    );
    let snapshot = SnapshotHarness::new()
        .analyze(
            "file:///tmp/journey-crossline.md",
            1,
            source,
            DocumentKind::Markdown,
        )
        .unwrap();
    assert_eq!(
        snapshot.fences()[0].text_index().source(),
        FenceTextIndexSource::ParserComplete
    );
    let symbols = document_symbols(&snapshot);
    let section = symbols[0]
        .children
        .iter()
        .find(|symbol| symbol.name == "Delivery")
        .unwrap();
    let start = snapshot
        .byte_offset_for_position(section.selection_range.start)
        .unwrap();
    let end = snapshot
        .byte_offset_for_position(section.selection_range.end)
        .unwrap();
    assert_eq!(&source[start..end], "Delivery");
    assert_eq!(start, source.find("Delivery").unwrap());
}

#[test]
#[cfg(feature = "diagram-timeline")]
fn timeline_multiline_tokens_keep_markdown_outline_selections() {
    let source = concat!(
        "# Release\r\n\r\n```mermaid\r\ntimeline\r\n",
        "title\r\n%% Removed before parsing\r\nRoadmap\r\n",
        "accTitle\r\n\u{feff}:\r\nAccessible\r\n",
        "section\r\n\u{feff}Delivery\r\n",
        "Period :\r\n\u{1f680} Ship\r\n```\r\n",
    );
    let snapshot = SnapshotHarness::new()
        .analyze(
            "file:///tmp/timeline-crossline.md",
            1,
            source,
            DocumentKind::Markdown,
        )
        .unwrap();
    assert_eq!(
        snapshot.fences()[0].text_index().source(),
        FenceTextIndexSource::ParserComplete
    );
    let symbols = document_symbols(&snapshot);
    let section = symbols[0]
        .children
        .iter()
        .find(|symbol| symbol.name == "Delivery")
        .unwrap();
    let start = snapshot
        .byte_offset_for_position(section.selection_range.start)
        .unwrap();
    let end = snapshot
        .byte_offset_for_position(section.selection_range.end)
        .unwrap();
    assert_eq!(&source[start..end], "Delivery");
}

#[test]
fn root_semantic_kind_is_independent_of_flowchart_variant_name() {
    let harness = SnapshotHarness::new();

    for (version, source, expected_name) in [
        (1, "flowchart TD\nA-->B\n", "flowchart-v2 diagram"),
        (2, "flowchart-elk TD\nA-->B\n", "flowchart-elk diagram"),
    ] {
        let snapshot = harness
            .analyze(
                format!("file:///tmp/flowchart-variant-{version}.mmd"),
                version,
                source.to_string(),
                DocumentKind::Diagram,
            )
            .expect("flowchart variant should be accepted");
        let symbols = document_symbols(&snapshot);

        assert_eq!(symbols.len(), 1);
        assert_eq!(symbols[0].name, expected_name);
        assert_eq!(symbols[0].kind, EditorSemanticKind::Module);
    }
}

#[test]
fn unavailable_body_does_not_manufacture_structure_or_navigation() {
    let harness = SnapshotHarness::new();
    let snapshot = harness
        .analyze(
            "file:///tmp/unknown.mmd",
            1,
            "unknownDiagram\nPretendNode --> OtherNode\n".to_string(),
            DocumentKind::Diagram,
        )
        .expect("test source should be accepted");
    let position = Position::new(1, 2);

    assert_eq!(
        snapshot.fences()[0].text_index().source(),
        FenceTextIndexSource::Unavailable
    );
    assert!(document_symbols(&snapshot).is_empty());
    assert!(search_document_symbols(&snapshot, "").is_empty());
    assert!(hover(&snapshot, position).is_none());
    assert!(goto_definition(&snapshot, position).is_none());
    assert!(references(&snapshot, position, true).is_none());
    assert!(prepare_rename(&snapshot, position).is_none());
}

#[test]
fn hover_reports_the_active_outline_entry() {
    let harness = SnapshotHarness::new();
    let snapshot = harness
        .analyze(
            "file:///tmp/example.mmd",
            1,
            "flowchart TD\nA-->B\n".to_string(),
            DocumentKind::Diagram,
        )
        .expect("test source should be accepted");

    let hover = hover(&snapshot, Position::new(1, 0)).unwrap();

    assert!(hover.contents.value.contains("A"));
    assert!(hover.contents.value.contains("Diagram:"));
    assert_eq!(hover.fact_source, FenceTextIndexSource::ParserComplete);
}

#[test]
fn diagram_root_selects_the_header_and_hover_ignores_non_symbols() {
    let snapshot = SnapshotHarness::new()
        .analyze(
            "file:///example.md",
            1,
            "# Note\n```mermaid\n---\ntitle: Demo\n---\n%% Comment\n  flowchart TD\n  A --> B\n\n```\n",
            DocumentKind::Markdown,
        )
        .unwrap();
    let symbols = document_symbols(&snapshot);
    let root = &symbols[0];
    let header = Range::new(Position::new(6, 2), Position::new(6, 14));
    assert_eq!(root.selection_range, header);
    assert_eq!(root.range.start, Position::new(1, 0));
    let header_hover = hover(&snapshot, Position::new(6, 3)).unwrap();
    assert_eq!(header_hover.range, Some(header));
    assert!(header_hover.contents.value.contains("flowchart"));
    assert!(!header_hover.contents.value.contains("\\`"));
    assert!(!header_hover.contents.value.contains("Diagram:"));
    for position in [
        Position::new(3, 0),
        Position::new(5, 0),
        Position::new(6, 0),
        Position::new(7, 3),
        Position::new(7, 5),
        Position::new(8, 0),
        Position::new(9, 0),
    ] {
        assert!(hover(&snapshot, position).is_none(), "{position:?}");
    }
}

#[test]
fn opening_fence_has_no_body_navigation_target() {
    let snapshot = SnapshotHarness::new()
        .analyze(
            "file:///tmp/example.md",
            1,
            "before\r\n```mermaid\r\nflowchart TD\r\nA-->B\r\n```\r\n",
            DocumentKind::Markdown,
        )
        .unwrap();
    let opener = Position::new(1, 4);
    assert!(snapshot.fence_at_position(opener).is_some());
    assert!(hover(&snapshot, opener).is_none());
    assert!(goto_definition(&snapshot, opener).is_none());
    assert!(references(&snapshot, opener, true).is_none());
    assert!(selection_range(&snapshot, opener).is_some());
}

#[test]
fn hover_reports_payload_semantic_items() {
    let harness = SnapshotHarness::new();
    let snapshot = harness
        .analyze(
            "file:///tmp/example.mmd",
            1,
            "sequenceDiagram\ntitle: Diagram Title\nAlice->>Bob: Hello\n".to_string(),
            DocumentKind::Diagram,
        )
        .expect("test source should be accepted");

    let hover = hover(&snapshot, Position::new(1, 8)).unwrap();

    assert!(hover.contents.value.contains("Diagram Title"));
    assert!(hover.contents.value.contains("sequence title"));
    assert_eq!(hover.fact_source, FenceTextIndexSource::ParserComplete);
}

#[test]
fn hover_escapes_markdown_control_text_from_parser_snapshot() {
    let harness = SnapshotHarness::new();
    let title = "[link](https://example.invalid) ![img](x) `detail`";
    let snapshot = harness
        .analyze(
            "file:///tmp/example.mmd",
            1,
            format!("sequenceDiagram\ntitle: {title}\nAlice->>Bob: Hello\n"),
            DocumentKind::Diagram,
        )
        .expect("test source should be accepted");

    let hover = hover(&snapshot, Position::new(1, "title: ".len() + 1)).unwrap();

    assert!(
        hover
            .contents
            .value
            .contains("\\[link\\]\\(https://example\\.invalid\\)")
    );
    assert!(hover.contents.value.contains("\\!\\[img\\]\\(x\\)"));
    assert!(hover.contents.value.contains("\\`detail\\`"));
    assert!(
        !hover
            .contents
            .value
            .contains("[link](https://example.invalid)")
    );
    assert!(!hover.contents.value.contains("![img](x)"));
}

#[test]
fn payload_semantic_items_are_not_navigation_targets() {
    let harness = SnapshotHarness::new();
    let snapshot = harness
        .analyze(
            "file:///tmp/example.mmd",
            1,
            "sequenceDiagram\ntitle: Diagram Title\nAlice->>Bob: Hello\n".to_string(),
            DocumentKind::Diagram,
        )
        .expect("test source should be accepted");

    let position = Position::new(1, 8);
    assert!(goto_definition(&snapshot, position).is_none());
    assert!(references(&snapshot, position, true).is_none());
    assert!(prepare_rename(&snapshot, position).is_none());
}

#[test]
fn quadrant_class_use_is_not_a_generic_navigation_target() {
    let harness = SnapshotHarness::new();
    let snapshot = harness
        .analyze(
            "file:///tmp/quadrant.mmd",
            1,
            concat!(
                "quadrantChart\n",
                "classDef priority color: #109060\n",
                "Project A:::priority: [0.2, 0.8]\n",
            )
            .to_string(),
            DocumentKind::Diagram,
        )
        .expect("quadrant chart should be accepted");

    let position = Position::new(2, "Project A:::".len());
    assert!(goto_definition(&snapshot, position).is_none());
    assert!(references(&snapshot, position, true).is_none());
    assert!(prepare_rename(&snapshot, position).is_none());
}

#[test]
fn navigation_ignores_payload_spans_and_tracks_entities() {
    let harness = SnapshotHarness::new();
    let snapshot = harness
        .analyze(
            "file:///tmp/example.mmd",
            1,
            "flowchart TD\nA-->B\nA-->C\n".to_string(),
            DocumentKind::Diagram,
        )
        .expect("test source should be accepted");

    let position = Position::new(1, 0);
    let definition = goto_definition(&snapshot, position).unwrap();
    assert_eq!(definition.fact_source, FenceTextIndexSource::ParserComplete);
    let refs = references(&snapshot, position, true).unwrap();
    assert_eq!(refs.len(), 2);
    assert!(
        refs.iter()
            .all(|location| location.fact_source == FenceTextIndexSource::ParserComplete)
    );
    let prepare = prepare_rename(&snapshot, position).unwrap();
    assert_eq!(prepare.placeholder, "A");
    assert_eq!(prepare.fact_source, FenceTextIndexSource::ParserComplete);

    let edit = rename(&snapshot, position, "X").unwrap().unwrap();
    assert_eq!(edit.fact_source, FenceTextIndexSource::ParserComplete);
    assert_eq!(edit.changes.get(snapshot.uri()).unwrap().len(), 2);
    assert!(matches!(
        rename(&snapshot, position, "not a flowchart id"),
        Err(merman_editor_core::RenameError::InvalidName)
    ));
}

#[cfg(feature = "diagram-flowchart")]
#[test]
fn flowchart_rename_preserves_class_and_click_target_lists() {
    use merman_core::SemanticParser;
    use merman_model::SemanticDiagramModel;

    let harness = SnapshotHarness::new();
    for binding in [
        "class A,B hot",
        "click A,B href \"https://example.com\"",
        "click B call handle()",
        "B:::hot",
        "A --> B[\"label ::: retained\"]:::hot",
        "B:::hot\nC -->",
    ] {
        let source = format!("flowchart TD\nA --> B\n{binding}\n");
        let snapshot = harness
            .analyze("file:///rename.mmd", 1, source, DocumentKind::Diagram)
            .unwrap();
        let locations = references(&snapshot, Position::new(1, 6), true).unwrap();
        assert_eq!(locations.len(), 2, "{binding}");
        for location in locations {
            for name in ["foo,bar", ".a,b"] {
                assert!(
                    matches!(
                        rename(&snapshot, location.range.start, name),
                        Err(RenameError::InvalidName)
                    ),
                    "{binding} from {:?} to {name}",
                    location.range.start
                );
            }
            assert!(
                rename(&snapshot, location.range.start, "renamed")
                    .unwrap()
                    .is_some()
            );
        }
    }

    let source =
        "flowchart TD\nA:::hot --> B[label ::: text]\nstyle B fill:red\nclick A call handle()\n";
    let snapshot = harness
        .analyze("file:///rename.mmd", 2, source, DocumentKind::Diagram)
        .unwrap();
    for name in ["foo,bar", ".a,b"] {
        let (edited, count) = apply_rename(&snapshot, Position::new(2, 6), name);
        assert_eq!(count, 2);
        let SemanticDiagramModel::Flowchart(model) = SemanticParser::new()
            .parse_diagram_sync(&edited)
            .unwrap()
            .model
        else {
            panic!("expected a Flowchart");
        };
        assert_eq!(model.nodes.len(), 2);
        assert_eq!(model.edges[0].to, name);
        let node = model.nodes.iter().find(|node| node.id == name).unwrap();
        assert_eq!(node.styles, ["fill:red"]);
        assert_eq!(node.label.as_deref(), Some("label ::: text"));
    }

    let snapshot = harness
        .analyze(
            "file:///rename.mmd",
            3,
            "flowchart TD\nfoo\nbar\nfoo,bar[compound]:::hot\nother\n",
            DocumentKind::Diagram,
        )
        .unwrap();
    for line in [1, 2, 3] {
        assert!(matches!(
            rename(&snapshot, Position::new(line, 0), "fresh"),
            Err(RenameError::InvalidName)
        ));
    }
    assert!(
        rename(&snapshot, Position::new(4, 0), "fresh")
            .unwrap()
            .is_some()
    );
}

#[cfg(feature = "diagram-flowchart")]
#[test]
fn flowchart_rename_checks_comment_markers_at_each_occurrence() {
    use merman_core::SemanticParser;
    use merman_model::SemanticDiagramModel;

    let harness = SnapshotHarness::new();
    for (source, name, accepted) in [
        ("A --> B\n  B --> C", "%%gone", false),
        ("A --> B\r\n\tB --> C", "%%", false),
        ("A --> B\n%%{init: {}}%% B --> C", "%%gone", false),
        ("A --> B; B --> C", "%%gone", true),
        ("A --> B\nB --> C", "%tag", true),
        ("A --> B\nB", "%%", true),
    ] {
        let snapshot = harness
            .analyze(
                "file:///rename.mmd",
                1,
                format!("flowchart TD\n{source}\n"),
                DocumentKind::Diagram,
            )
            .unwrap();
        if accepted {
            let (edited, count) = apply_rename(&snapshot, Position::new(1, 6), name);
            assert_eq!(count, 2, "{source} to {name}");
            let SemanticDiagramModel::Flowchart(model) = SemanticParser::new()
                .parse_diagram_sync(&edited)
                .unwrap()
                .model
            else {
                panic!("expected a Flowchart");
            };
            assert_eq!(model.edges[0].to, name);
            assert_eq!(model.edges.len(), source.matches("-->").count());
        } else {
            assert!(
                matches!(
                    rename(&snapshot, Position::new(1, 6), name),
                    Err(RenameError::InvalidName)
                ),
                "{source} to {name}"
            );
        }
    }
}

#[cfg(feature = "diagram-flowchart")]
#[test]
fn flowchart_punctuation_renames_preserve_statement_and_class_delimiters() {
    use merman_core::SemanticParser;
    use merman_model::SemanticDiagramModel;

    let harness = SnapshotHarness::new();
    for (body, position, name, expected) in [
        ("A---B", 4, "-node", "A--- -node"),
        ("A---B", 4, "#35", "A---#35 "),
        ("A[style:CSS]-->B", 15, "#35", "A[style:CSS]--> #35 "),
        (
            "A[classDef:CSS]-->B[blue]",
            18,
            "#35",
            "A[classDef:CSS]--> #35[blue]",
        ),
    ] {
        let snapshot = harness
            .analyze(
                "file:///rename.mmd",
                1,
                format!("flowchart TD\n{body}; C --> D\n"),
                DocumentKind::Diagram,
            )
            .unwrap();
        let (edited, count) = apply_rename(&snapshot, Position::new(1, position), name);
        assert_eq!(count, 1);
        assert_eq!(edited, format!("flowchart TD\n{expected}; C --> D\n"));
        let SemanticDiagramModel::Flowchart(model) = SemanticParser::new()
            .parse_diagram_sync(&edited)
            .unwrap()
            .model
        else {
            panic!("expected a Flowchart");
        };
        assert_eq!(model.edges.len(), 2);
        assert_eq!(model.edges[0].to, name);
        assert_eq!(model.edges[0].length, 1);
    }
    for (node, accepted) in [("B:::hot", false), ("B[label]:::hot", true)] {
        let snapshot = harness
            .analyze(
                "file:///rename.mmd",
                1,
                format!("flowchart TD\n{node}\n"),
                DocumentKind::Diagram,
            )
            .unwrap();
        let result = rename(&snapshot, Position::new(1, 0), "node:");
        if accepted {
            assert!(result.unwrap().is_some());
        } else {
            assert!(matches!(result, Err(RenameError::InvalidName)));
        }
    }
}

#[cfg(feature = "diagram-flowchart")]
#[test]
fn apostrophe_rename_preserves_class_assignment_and_next_edge() {
    use merman_core::SemanticParser;
    use merman_model::SemanticDiagramModel;

    let snapshot = SnapshotHarness::new()
        .analyze(
            "file:///rename.mmd",
            1,
            "flowchart LR\nA-->B\nclassDef hot fill:red\nclass A hot\nC-->D\n",
            DocumentKind::Diagram,
        )
        .unwrap();
    let name = "O'Brien";
    let (edited, count) = apply_rename(&snapshot, Position::new(1, 0), name);
    assert_eq!(count, 2);
    let SemanticDiagramModel::Flowchart(model) = SemanticParser::new()
        .parse_diagram_sync(&edited)
        .unwrap()
        .model
    else {
        panic!("expected a Flowchart");
    };
    assert_eq!(model.nodes.len(), 4);
    assert_eq!(model.nodes[0].id, name);
    assert_eq!(model.nodes[0].classes, ["hot"]);
    let [renamed, untouched] = model.edges.as_slice() else {
        panic!("both edges must survive the rename");
    };
    assert_eq!((renamed.from.as_str(), renamed.to.as_str()), (name, "B"));
    assert_eq!((untouched.from.as_str(), untouched.to.as_str()), ("C", "D"));
}

#[test]
fn rename_obeys_eventmodeling_family_grammar_policies() {
    let harness = SnapshotHarness::new();
    let entities = harness
        .analyze(
            "file:///tmp/entities.mmd",
            1,
            "eventmodeling\nentity Sales.Order\n".to_string(),
            DocumentKind::Diagram,
        )
        .expect("test source should be accepted");
    let entity_position = Position::new(1, "entity ".len());

    let entity_edit = rename(&entities, entity_position, "Sales.Invoice")
        .unwrap()
        .expect("qualified entity rename");
    assert_eq!(entity_edit.changes.get(entities.uri()).unwrap().len(), 1);
    assert!(matches!(
        rename(&entities, entity_position, "Sales-Order"),
        Err(merman_editor_core::RenameError::InvalidName)
    ));

    let frames = harness
        .analyze(
            "file:///tmp/frames.mmd",
            1,
            "eventmodeling\ntf 01 ui Shop.Cart\n".to_string(),
            DocumentKind::Diagram,
        )
        .expect("test source should be accepted");
    let frame_position = Position::new(1, "tf ".len());

    assert!(rename(&frames, frame_position, "007").unwrap().is_some());
    assert!(matches!(
        rename(&frames, frame_position, "1000"),
        Err(merman_editor_core::RenameError::InvalidName)
    ));

    let grouped = harness
        .analyze(
            "file:///tmp/grouped.mmd",
            1,
            concat!(
                "eventmodeling\n",
                "entity ProductChanged\n",
                "tf 002 evt Changed\n",
                "gwt 002\n",
                "  given\n",
                "    evt ProductChanged\n",
                "  then\n",
                "    evt ProductChanged\n",
            )
            .to_string(),
            DocumentKind::Diagram,
        )
        .expect("test source should be accepted");
    let grouped_position = Position::new(1, "entity ".len());

    assert!(matches!(
        rename(&grouped, grouped_position, "Sales.Order"),
        Err(merman_editor_core::RenameError::InvalidName)
    ));
    let grouped_edit = rename(&grouped, grouped_position, "ProductUpdated")
        .unwrap()
        .expect("group rename satisfying every occurrence grammar");
    assert_eq!(grouped_edit.changes.get(grouped.uri()).unwrap().len(), 3);
}

#[test]
fn flowchart_rename_accepts_parser_legal_dotted_id() {
    let harness = SnapshotHarness::new();
    let flowchart = harness
        .analyze(
            "file:///tmp/flowchart.mmd",
            1,
            "flowchart TD\nfoo.bar-->target\n".to_string(),
            DocumentKind::Diagram,
        )
        .expect("test source should be accepted");

    let edit = rename(&flowchart, Position::new(1, 0), "renamed.node")
        .expect("flowchart ids may contain dots")
        .expect("flowchart rename edit");
    let replacement = &edit.changes[flowchart.uri()][0].new_text;
    assert_eq!(replacement, "renamed.node");

    let renamed_text = flowchart.text().replacen("foo.bar", replacement, 1);
    let reparsed = harness
        .analyze(
            flowchart.uri().clone(),
            2,
            renamed_text,
            DocumentKind::Diagram,
        )
        .expect("test source should be accepted");
    assert_eq!(
        reparsed.fences()[0].text_index().source(),
        FenceTextIndexSource::ParserComplete
    );
}

#[cfg(feature = "diagram-flowchart")]
#[test]
fn flowchart_rename_preserves_adjacent_edge_operators() {
    use merman_core::SemanticParser;
    use merman_model::SemanticDiagramModel;
    use merman_model::families::flowchart::FlowEdgeStroke::{Dotted, Normal};

    let source = "flowchart TB\n1-->B\nB-->1.->C\n1 --> D\n";
    let snapshot = SnapshotHarness::new()
        .analyze(
            "file:///rename.mmd",
            1,
            source.to_owned(),
            DocumentKind::Diagram,
        )
        .unwrap();
    for (name, body) in [
        ("...", "... -->B\nB-->... .->C\n... --> D\n"),
        (".a", ".a-->B\nB-->.a .->C\n.a --> D\n"),
    ] {
        let (edited, count) = apply_rename(&snapshot, Position::new(1, 0), name);
        assert_eq!(count, 3);
        assert_eq!(edited, format!("flowchart TB\n{body}"));
        let parsed = SemanticParser::new().parse_diagram_sync(&edited).unwrap();
        let SemanticDiagramModel::Flowchart(model) = parsed.model else {
            panic!("expected a Flowchart");
        };
        let edges = model
            .edges
            .iter()
            .map(|edge| (edge.from.as_str(), edge.to.as_str(), edge.stroke_kind))
            .collect::<Vec<_>>();
        assert_eq!(
            edges,
            [
                (name, "B", Normal),
                ("B", name, Normal),
                (name, "C", Dotted),
                (name, "D", Normal)
            ]
        );
    }
}

#[cfg(feature = "diagram-flowchart")]
#[test]
fn flowchart_rename_keeps_target_initials_out_of_open_links() {
    use merman_core::SemanticParser;
    use merman_model::SemanticDiagramModel;
    use merman_model::families::flowchart::FlowEdgeMarker;

    let source = "flowchart TB\nA---B-->C\nA===B\nA-.-B\nA-->B\nA---|label|B\nA~~~B\n";
    let snapshot = SnapshotHarness::new()
        .analyze(
            "file:///open-links.mmd",
            1,
            source.to_owned(),
            DocumentKind::Diagram,
        )
        .unwrap();
    for name in ["ops", "xray", "o"] {
        let (edited, count) = apply_rename(&snapshot, Position::new(1, 4), name);
        assert_eq!(count, 6);
        let after_first = if name == "o" { " " } else { "" };
        assert_eq!(
            edited,
            format!(
                "flowchart TB\nA--- {name}{after_first}-->C\nA=== {name}\nA-.- {name}\nA-->{name}\nA---|label|{name}\nA~~~{name}\n"
            )
        );

        let parsed = SemanticParser::new().parse_diagram_sync(&edited).unwrap();
        let SemanticDiagramModel::Flowchart(model) = parsed.model else {
            panic!("expected a Flowchart");
        };
        let targets = model
            .edges
            .iter()
            .filter(|edge| edge.to == name)
            .collect::<Vec<_>>();
        assert_eq!(targets.len(), 6);
        assert_eq!(
            targets
                .iter()
                .filter(|edge| edge.end_marker == FlowEdgeMarker::None)
                .count(),
            5
        );
        assert!(
            model
                .edges
                .iter()
                .any(|edge| edge.from == name && edge.to == "C")
        );
    }
}

#[test]
#[cfg(feature = "diagram-flowchart")]
fn flowchart_rename_to_direction_preserves_class_bindings() {
    let harness = SnapshotHarness::new();
    for (class_name, indent) in [("LR", ""), ("LR", "  "), ("hot", "  ")] {
        let source = format!("flowchart TD\nsubgraph S\n  A\n{indent}class A {class_name}\nend\n");
        let snapshot = harness
            .analyze("file:///rename.mmd", 1, source, DocumentKind::Diagram)
            .unwrap();
        let position = Position::new(2, 2);
        if class_name == "LR" {
            assert!(matches!(
                rename(&snapshot, position, "direction"),
                Err(RenameError::InvalidName)
            ));
        } else {
            let (edited, count) = apply_rename(&snapshot, position, "direction");
            assert_eq!(count, 2);
            let merman_model::SemanticDiagramModel::Flowchart(model) =
                merman_core::SemanticParser::new()
                    .parse_diagram_sync(&edited)
                    .unwrap()
                    .model
            else {
                panic!("expected a Flowchart");
            };
            assert_eq!(model.nodes[0].id, "direction");
            assert_eq!(model.nodes[0].classes, ["hot"]);
            assert_eq!(model.subgraphs[0].dir, None);
        }
    }
}

#[test]
fn flowchart_rename_rejects_keyword_prefixed_dotted_ids() {
    let harness = SnapshotHarness::new();
    let flowchart = harness
        .analyze(
            "file:///tmp/flowchart-keyword.mmd",
            1,
            "flowchart TD\nsource-->target\n".to_string(),
            DocumentKind::Diagram,
        )
        .expect("test source should be accepted");

    for candidate in ["end.foo", "graph.foo", "subgraph.foo"] {
        assert_eq!(
            rename(&flowchart, Position::new(1, 0), candidate),
            Err(RenameError::InvalidName),
            "{candidate} must follow the parser's keyword precedence"
        );
    }
}

#[test]
fn abnf_rename_rejects_parser_illegal_underscore() {
    let harness = SnapshotHarness::new();
    let abnf = harness
        .analyze(
            "file:///tmp/grammar.mmd",
            1,
            "railroad-abnf-beta\nrule = \"a\";\n".to_string(),
            DocumentKind::Diagram,
        )
        .expect("test source should be accepted");
    assert_eq!(
        rename(&abnf, Position::new(1, 0), "rule_name"),
        Err(RenameError::InvalidName),
        "ABNF rule names must not accept underscores"
    );
}

#[test]
fn git_graph_rename_accepts_reference_punctuation() {
    let harness = SnapshotHarness::new();
    let git_graph = harness
        .analyze(
            "file:///tmp/git-graph.mmd",
            1,
            concat!(
                "gitGraph\n",
                "commit\n",
                "branch feature/base\n",
                "checkout feature/base\n",
            )
            .to_string(),
            DocumentKind::Diagram,
        )
        .expect("test source should be accepted");

    let edit = rename(&git_graph, Position::new(2, 8), "release/v1.2")
        .expect("gitGraph references may contain slashes and dots")
        .expect("gitGraph rename edit");
    let changes = &edit.changes[git_graph.uri()];
    assert_eq!(changes.len(), 2);
    assert!(
        changes
            .iter()
            .all(|change| change.new_text == "release/v1.2")
    );
}

#[test]
fn architecture_rename_rejects_reserved_identifier() {
    let harness = SnapshotHarness::new();
    let architecture = harness
        .analyze(
            "file:///tmp/architecture.mmd",
            1,
            "architecture-beta\n  service server\n".to_string(),
            DocumentKind::Diagram,
        )
        .expect("test source should be accepted");

    assert_eq!(
        rename(&architecture, Position::new(1, 10), "align"),
        Err(RenameError::InvalidName),
        "architecture reserved words must not be accepted as replacement ids"
    );
}

#[test]
fn architecture_recovery_preserves_junction_navigation_kind() {
    let harness = SnapshotHarness::new();
    let snapshot = harness
        .analyze(
            "file:///tmp/architecture-recovery.mmd",
            1,
            concat!(
                "architecture-beta\n",
                "junction hub\n",
                "service api\n",
                "api:R -- L:hub\n",
                "missing:R -- L:api\n",
            )
            .to_string(),
            DocumentKind::Diagram,
        )
        .expect("recovered architecture source should be accepted");

    let position = Position::new(3, "api:R -- L:".len());
    let definition = goto_definition(&snapshot, position).expect("hub definition");
    assert_eq!(definition.range.start, Position::new(1, "junction ".len()));

    let refs = references(&snapshot, position, true).expect("hub references");
    assert_eq!(refs.len(), 2);

    let edit = rename(&snapshot, position, "gateway")
        .expect("valid architecture identifier")
        .expect("hub rename edit");
    assert_eq!(edit.changes.get(snapshot.uri()).unwrap().len(), 2);
}

#[test]
fn shape_data_nodes_are_navigation_targets_but_edge_shape_data_is_not() {
    let harness = SnapshotHarness::new();
    let snapshot = harness
        .analyze(
            "file:///tmp/example.mmd",
            1,
            "flowchart TD\nD@{ shape: rounded }\nD --> E\nA e1@--> B\ne1@{ curve: basis }\n"
                .to_string(),
            DocumentKind::Diagram,
        )
        .expect("test source should be accepted");

    let symbols = document_symbols(&snapshot);
    assert!(symbols[0].children.iter().any(|symbol| symbol.name == "D"));

    let refs = references(&snapshot, Position::new(1, 0), true).unwrap();
    assert_eq!(refs.len(), 2);
    let prepare = prepare_rename(&snapshot, Position::new(1, 0)).unwrap();
    assert_eq!(prepare.placeholder, "D");

    assert!(prepare_rename(&snapshot, Position::new(4, 0)).is_none());
    assert!(references(&snapshot, Position::new(4, 0), true).is_none());
}

#[test]
fn mindmap_node_ids_are_renameable_and_payloads_are_not_navigation_targets() {
    let harness = SnapshotHarness::new();
    let snapshot = harness
        .analyze(
            "file:///tmp/example.mmd",
            1,
            "mindmap\nroot(Root Node)\n child1(Child 1)\n".to_string(),
            DocumentKind::Diagram,
        )
        .expect("test source should be accepted");

    let id_position = Position::new(1, 0);
    let prepare = prepare_rename(&snapshot, id_position).unwrap();
    assert_eq!(prepare.placeholder, "root");
    assert_eq!(prepare.fact_source, FenceTextIndexSource::ParserComplete);

    let refs = references(&snapshot, id_position, true).unwrap();
    assert_eq!(refs.len(), 1);

    let edit = rename(&snapshot, id_position, "root_alpha")
        .unwrap()
        .expect("expected rename edit");
    assert_eq!(
        edit.changes.get(snapshot.uri()).unwrap().len(),
        1,
        "rename should only update the mindmap node id"
    );

    let payload_position = Position::new(1, 5);
    assert!(goto_definition(&snapshot, payload_position).is_none());
    assert!(references(&snapshot, payload_position, true).is_none());
    assert!(prepare_rename(&snapshot, payload_position).is_none());
}

#[test]
fn class_interaction_list_navigation_and_rename_preserve_each_generic_target() {
    let harness = SnapshotHarness::new();
    for line_ending in ["\n", "\r\n"] {
        for name in ["A", "名𠀀"] {
            for (command, payload) in [
                ("click", " href \"https://example.com/\""),
                ("click", " call open(value)"),
                ("link", " \"https://example.com/\""),
                ("callback", " \"open\""),
            ] {
                let interaction = format!("{command} `{name}~V~,B~W~,{name}~X~`{payload}");
                let source =
                    format!("classDiagram\nclass `{name}`~T~\nclass B~U~\n{interaction}\n")
                        .replace('\n', line_ending);
                let snapshot = harness
                    .analyze(
                        "file:///tmp/class-interaction-list.mmd",
                        1,
                        source.clone(),
                        DocumentKind::Diagram,
                    )
                    .expect("Class interaction list must be accepted");
                let name_len = name.encode_utf16().count();
                let declaration = Range::new(Position::new(1, 7), Position::new(1, 7 + name_len));
                let first_start = interaction.find('`').unwrap() + 1;
                let second_start = first_start + name_len + "~V~,B~W~,".len();
                let first = Range::new(
                    Position::new(3, first_start),
                    Position::new(3, first_start + name_len),
                );
                let second = Range::new(
                    Position::new(3, second_start),
                    Position::new(3, second_start + name_len),
                );
                for range in [declaration, first, second] {
                    assert_eq!(
                        goto_definition(&snapshot, range.start).unwrap().range,
                        declaration
                    );
                    assert_eq!(
                        references(&snapshot, range.start, true)
                            .unwrap()
                            .iter()
                            .map(|location| location.range)
                            .collect::<Vec<_>>(),
                        [declaration, first, second]
                    );
                    let prepared = prepare_rename(&snapshot, range.start).unwrap();
                    assert_eq!(prepared.placeholder, name);
                    assert_eq!(prepared.range, range);
                    let edit = rename(&snapshot, range.start, "Renamed").unwrap().unwrap();
                    let changes = &edit.changes[snapshot.uri()];
                    assert_eq!(changes.len(), 3);
                    let mut changed = source.clone();
                    for change in changes.iter().rev() {
                        let start = snapshot
                            .byte_offset_for_position(change.range.start)
                            .unwrap();
                        let end = snapshot.byte_offset_for_position(change.range.end).unwrap();
                        changed.replace_range(start..end, &change.new_text);
                    }
                    assert_eq!(changed, source.replace(name, "Renamed"));
                }
            }
        }
    }
}

#[test]
fn class_interaction_suffix_target_rename_preserves_external_generic_syntax() {
    let harness = SnapshotHarness::new();
    for separator in ["", " \t"] {
        let interaction = format!("click `A`{separator}~T,B~ href \"https://example.com/\"");
        let source = format!("classDiagram\nclass A\nclass B\n{interaction}\n");
        let snapshot = harness
            .analyze(
                "file:///tmp/class-external-generic-list.mmd",
                1,
                source.clone(),
                DocumentKind::Diagram,
            )
            .unwrap();
        let declaration = Range::new(Position::new(2, 6), Position::new(2, 7));
        let start = interaction.find("B~").unwrap();
        let reference = Range::new(Position::new(3, start), Position::new(3, start + 1));
        assert_eq!(
            goto_definition(&snapshot, reference.start).unwrap().range,
            declaration
        );
        assert_eq!(
            references(&snapshot, declaration.start, true)
                .unwrap()
                .iter()
                .map(|location| location.range)
                .collect::<Vec<_>>(),
            [declaration, reference]
        );
        let edits = rename(&snapshot, reference.start, "C").unwrap().unwrap();
        let mut changed = source.clone();
        for edit in edits.changes[snapshot.uri()].iter().rev() {
            let start = snapshot.byte_offset_for_position(edit.range.start).unwrap();
            let end = snapshot.byte_offset_for_position(edit.range.end).unwrap();
            changed.replace_range(start..end, &edit.new_text);
        }
        assert_eq!(changed, source.replace('B', "C"));
    }
}

#[test]
fn class_generic_navigation_and_rename_preserve_quotes_and_type_suffixes() {
    let harness = SnapshotHarness::new();
    for (declaration, reference, spelling) in [
        ("`Car`~T~", "Car", "Car"),
        ("Car~T~", "`Car`", "Car"),
        ("`Car` \t~T~", "Car~U~", "Car"),
        ("`123`~类型~", "123", "123"),
        ("123~类型~", "`123`", "123"),
        ("`名𠀀`~类型~", "`名𠀀`", "名𠀀"),
        ("`classId-Car`~T~", "classId-Car", "classId-Car"),
    ] {
        let source = format!("classDiagram\nclass {declaration}\n{reference} --> Wheel\n");
        let snapshot = harness
            .analyze(
                "file:///tmp/class-generics.mmd",
                1,
                source.clone(),
                DocumentKind::Diagram,
            )
            .expect("generic Class document should be accepted");
        assert_eq!(
            snapshot.fences()[0].text_index().source(),
            FenceTextIndexSource::ParserComplete
        );
        let declaration_start = 6 + usize::from(declaration.starts_with('`'));
        let reference_start = usize::from(reference.starts_with('`'));
        let name_len = spelling.encode_utf16().count();
        let declaration_range = Range::new(
            Position::new(1, declaration_start),
            Position::new(1, declaration_start + name_len),
        );
        let reference_range = Range::new(
            Position::new(2, reference_start),
            Position::new(2, reference_start + name_len),
        );
        let definition = goto_definition(&snapshot, reference_range.start)
            .expect("plain and generic occurrences must resolve to the declaration");
        assert_eq!(definition.range, declaration_range, "{declaration}");

        for range in [declaration_range, reference_range] {
            let locations = references(&snapshot, range.start, true).unwrap();
            assert_eq!(
                locations
                    .iter()
                    .map(|location| location.range)
                    .collect::<Vec<_>>(),
                [declaration_range, reference_range],
                "{declaration}: {reference}"
            );
            let prepared = prepare_rename(&snapshot, range.start).unwrap();
            assert_eq!(prepared.placeholder, spelling);
            assert_eq!(prepared.range, range);
            let edit = rename(&snapshot, range.start, "Truck").unwrap().unwrap();
            let changes = &edit.changes[snapshot.uri()];
            assert_eq!(changes.len(), 2);
            let mut changed = source.clone();
            for change in changes.iter().rev() {
                let start = snapshot
                    .byte_offset_for_position(change.range.start)
                    .unwrap();
                let end = snapshot.byte_offset_for_position(change.range.end).unwrap();
                changed.replace_range(start..end, &change.new_text);
            }
            assert_eq!(
                changed,
                format!(
                    "classDiagram\nclass {}\n{} --> Wheel\n",
                    declaration.replacen(spelling, "Truck", 1),
                    reference.replacen(spelling, "Truck", 1),
                ),
                "rename must preserve authored quotes, whitespace and generic types"
            );
        }
    }
}

#[cfg(feature = "diagram-class")]
#[test]
fn class_unicode_rename_preserves_names_generics_and_adjacent_relations_after_reparse() {
    use merman_core::SemanticParser;
    use merman_model::SemanticDiagramModel;

    let harness = SnapshotHarness::new();
    let parser = SemanticParser::new();
    for (new_name, unquoted_replacement, adjacent_reference) in [
        ("\u{0558}", "`\u{0558}`", "`\u{0558}`o--B"),
        ("\u{10400}", "`\u{10400}`", "`\u{10400}`o--B"),
        ("中文", "中文", "中文 o--B"),
        ("namespace", "`namespace`", "`namespace`o--B"),
        ("o", "`o`", "`o`o--B"),
    ] {
        for (old_name, declaration, reference, expected_declaration, expected_reference) in [
            (
                "Old",
                "Old",
                "Old --> B",
                unquoted_replacement.to_string(),
                format!("{unquoted_replacement} --> B"),
            ),
            (
                "Old",
                "`Old` \t~T~",
                "Old~T~o--B",
                format!("`{new_name}` \t~T~"),
                format!("{unquoted_replacement}~T~o--B"),
            ),
            (
                "名𠀀",
                "`名𠀀`~T~",
                "`名𠀀`~T~o--B",
                format!("`{new_name}`~T~"),
                format!("`{new_name}`~T~o--B"),
            ),
            (
                "类",
                "类",
                "类o--B",
                unquoted_replacement.to_string(),
                adjacent_reference.to_string(),
            ),
        ] {
            let source = format!(
                "classDiagram\nclass {declaration}\nclass B\n{reference}\n\
                 click `{old_name}~V~,B~W~,{old_name}~X~` href \"https://example.com/\"\n"
            );
            let snapshot = harness
                .analyze(
                    "file:///tmp/class-unicode-rename.mmd",
                    1,
                    source.clone(),
                    DocumentKind::Diagram,
                )
                .unwrap();
            assert_eq!(
                snapshot.fences()[0].text_index().source(),
                FenceTextIndexSource::ParserComplete,
                "{source}"
            );
            let SemanticDiagramModel::Class(original) =
                parser.parse_diagram_sync(&source).unwrap().model
            else {
                panic!("expected a Class semantic model");
            };
            let declaration_start = 6 + declaration[..declaration.find(old_name).unwrap()]
                .encode_utf16()
                .count();
            let edits = rename(&snapshot, Position::new(1, declaration_start), new_name)
                .expect("Class names can be represented with backticks")
                .unwrap();
            assert_eq!(edits.changes[snapshot.uri()].len(), 4, "{source}");
            let mut changed = source.clone();
            for edit in edits.changes[snapshot.uri()].iter().rev() {
                let start = snapshot.byte_offset_for_position(edit.range.start).unwrap();
                let end = snapshot.byte_offset_for_position(edit.range.end).unwrap();
                changed.replace_range(start..end, &edit.new_text);
            }
            assert_eq!(
                changed,
                format!(
                    "classDiagram\nclass {expected_declaration}\nclass B\n{expected_reference}\n\
                     click `{new_name}~V~,B~W~,{new_name}~X~` href \"https://example.com/\"\n"
                ),
                "authored quotes and interaction-list quotes must not be duplicated"
            );
            let reparsed = harness
                .analyze(
                    snapshot.uri().clone(),
                    2,
                    changed.clone(),
                    DocumentKind::Diagram,
                )
                .unwrap();
            assert_eq!(
                reparsed.fences()[0].text_index().source(),
                FenceTextIndexSource::ParserComplete,
                "{changed}"
            );
            let SemanticDiagramModel::Class(renamed) =
                parser.parse_diagram_sync(&changed).unwrap().model
            else {
                panic!("expected a renamed Class semantic model");
            };
            assert_eq!(renamed.classes.len(), 2, "{changed}");
            assert!(!renamed.classes.contains_key(old_name), "{changed}");
            assert_eq!(
                renamed.classes[new_name].type_param, original.classes[old_name].type_param,
                "{changed}"
            );
            assert_eq!(renamed.classes["B"], original.classes["B"], "{changed}");
            let mut expected_relation = original.relations[0].clone();
            expected_relation.id1 = new_name.to_string();
            assert_eq!(renamed.relations, [expected_relation], "{changed}");
            let renamed_start = 6 + expected_declaration
                [..expected_declaration.find(new_name).unwrap()]
                .encode_utf16()
                .count();
            let position = Position::new(1, renamed_start);
            assert_eq!(
                prepare_rename(&reparsed, position).unwrap().placeholder,
                new_name,
                "{changed}"
            );
            assert_eq!(
                references(&reparsed, position, true).unwrap().len(),
                4,
                "{changed}"
            );
        }
    }
}

#[cfg(feature = "diagram-class")]
#[test]
fn class_namespace_unicode_rename_preserves_members_and_authored_quotes_after_reparse() {
    use merman_core::SemanticParser;
    use merman_model::SemanticDiagramModel;

    let harness = SnapshotHarness::new();
    let parser = SemanticParser::new();
    for (new_name, unquoted_replacement) in [
        ("\u{0558}", "`\u{0558}`"),
        ("\u{10400}", "`\u{10400}`"),
        ("中文", "中文"),
        ("namespace", "`namespace`"),
        ("o", "`o`"),
    ] {
        for (old_name, declaration, expected_declaration) in [
            ("Old", "Old", unquoted_replacement.to_string()),
            ("名𠀀", "`名𠀀`", format!("`{new_name}`")),
            ("A~T~", "A~T~", unquoted_replacement.to_string()),
            ("A~T~", "`A~T~`", format!("`{new_name}`")),
        ] {
            let source = format!(
                "classDiagram\nnamespace {declaration} {{\nclass Old\n}}\n\
                 namespace `{old_name}` {{\nclass B\n}}\nOld --> B\n"
            );
            let snapshot = harness
                .analyze(
                    "file:///tmp/class-namespace-unicode-rename.mmd",
                    1,
                    source.clone(),
                    DocumentKind::Diagram,
                )
                .unwrap();
            assert_eq!(
                snapshot.fences()[0].text_index().source(),
                FenceTextIndexSource::ParserComplete,
                "{source}"
            );
            let SemanticDiagramModel::Class(original) =
                parser.parse_diagram_sync(&source).unwrap().model
            else {
                panic!("expected a Class semantic model");
            };
            let declaration_start = 10 + usize::from(declaration.starts_with('`'));
            let position = Position::new(1, declaration_start);
            assert_eq!(
                prepare_rename(&snapshot, position).unwrap().placeholder,
                old_name
            );
            let edits = rename(&snapshot, position, new_name)
                .expect("Class namespace names can be represented with backticks")
                .unwrap();
            assert_eq!(edits.changes[snapshot.uri()].len(), 2, "{source}");
            let mut changed = source.clone();
            for edit in edits.changes[snapshot.uri()].iter().rev() {
                let start = snapshot.byte_offset_for_position(edit.range.start).unwrap();
                let end = snapshot.byte_offset_for_position(edit.range.end).unwrap();
                changed.replace_range(start..end, &edit.new_text);
            }
            assert_eq!(
                changed,
                format!(
                    "classDiagram\nnamespace {expected_declaration} {{\nclass Old\n}}\n\
                     namespace `{new_name}` {{\nclass B\n}}\nOld --> B\n"
                )
            );
            let reparsed = harness
                .analyze(
                    snapshot.uri().clone(),
                    2,
                    changed.clone(),
                    DocumentKind::Diagram,
                )
                .unwrap();
            assert_eq!(
                reparsed.fences()[0].text_index().source(),
                FenceTextIndexSource::ParserComplete,
                "{changed}"
            );
            let SemanticDiagramModel::Class(renamed) =
                parser.parse_diagram_sync(&changed).unwrap().model
            else {
                panic!("expected a renamed Class namespace model");
            };
            assert_eq!(renamed.namespaces.len(), 1, "{changed}");
            assert!(renamed.namespaces.contains_key(new_name), "{changed}");
            assert!(!renamed.namespaces.contains_key(old_name), "{changed}");
            assert_eq!(renamed.classes.len(), 2, "{changed}");
            for id in ["Old", "B"] {
                assert_eq!(
                    renamed.classes[id].parent.as_deref(),
                    Some(new_name),
                    "{changed}"
                );
                assert_eq!(
                    renamed.classes[id].type_param, original.classes[id].type_param,
                    "{changed}"
                );
            }
            assert_eq!(renamed.relations, original.relations, "{changed}");
        }
    }
}

#[cfg(feature = "diagram-class")]
#[test]
fn class_rename_preserves_relation_kind_when_candidate_suffix_joins_adjacent_operator() {
    use merman_core::SemanticParser;
    use merman_model::SemanticDiagramModel;

    let harness = SnapshotHarness::new();
    let parser = SemanticParser::new();
    for (new_name, solid_separator, dotted_separator) in [
        ("A-o", " ", " "),
        ("类o", " ", " "),
        ("A-", " ", ""),
        ("Ao", "", ""),
        ("A_o", "", ""),
        ("中文", "", ""),
    ] {
        for (operator, separator) in [("-->", solid_separator), ("..>", dotted_separator)] {
            let source = format!("classDiagram\nclass A\nA{operator}B\n");
            let snapshot = harness
                .analyze(
                    "file:///tmp/class-rename-operator-boundary.mmd",
                    1,
                    source.clone(),
                    DocumentKind::Diagram,
                )
                .unwrap();
            let SemanticDiagramModel::Class(original) =
                parser.parse_diagram_sync(&source).unwrap().model
            else {
                panic!("expected an original Class semantic model");
            };
            let (changed, edit_count) = apply_rename(&snapshot, Position::new(1, 6), new_name);
            assert_eq!(edit_count, 2, "{source}");
            assert_eq!(
                changed,
                format!("classDiagram\nclass {new_name}\n{new_name}{separator}{operator}B\n"),
                "only a changed token boundary needs a separator"
            );
            let SemanticDiagramModel::Class(renamed) =
                parser.parse_diagram_sync(&changed).unwrap().model
            else {
                panic!("expected a renamed Class semantic model");
            };
            assert_eq!(renamed.classes.len(), 2, "{changed}");
            assert!(renamed.classes.contains_key(new_name), "{changed}");
            assert!(!renamed.classes.contains_key("A"), "{changed}");
            assert_eq!(renamed.classes["B"], original.classes["B"], "{changed}");
            let mut expected_relation = original.relations[0].clone();
            expected_relation.id1 = new_name.to_string();
            assert_eq!(renamed.relations, [expected_relation], "{changed}");
            let reparsed = harness
                .analyze(
                    snapshot.uri().clone(),
                    2,
                    changed.clone(),
                    DocumentKind::Diagram,
                )
                .unwrap();
            assert_eq!(
                reparsed.fences()[0].text_index().source(),
                FenceTextIndexSource::ParserComplete,
                "{changed}"
            );
            let position = Position::new(2, 0);
            assert_eq!(
                prepare_rename(&reparsed, position).unwrap().placeholder,
                new_name
            );
            assert_eq!(references(&reparsed, position, true).unwrap().len(), 2);
            assert_eq!(
                goto_definition(&reparsed, position).unwrap().range.start,
                Position::new(1, 6)
            );
        }
    }
}

#[cfg(feature = "diagram-class")]
#[test]
fn class_rename_preserves_quoted_names_across_frontmatter_and_markdown_source_maps() {
    use merman_core::SemanticParser;
    use merman_model::SemanticDiagramModel;

    let harness = SnapshotHarness::new();
    for line_ending in ["\n", "\r\n"] {
        for markdown in [false, true] {
            let diagram = concat!(
                "---\ntitle: |\n  accDescr {\n---\n",
                "%%{init: {'theme': 'default'}}%%\n%% 前言😀\n",
                "classDiagram\nclass `Old` \t~T~\nclass B\n",
                "`Old`~U~ --> B\ncssClass \"Old\" hot\n",
            );
            let (source, kind) = if markdown {
                (
                    format!("前言😀\n\n```mermaid\n{diagram}```\n"),
                    DocumentKind::Markdown,
                )
            } else {
                (diagram.to_string(), DocumentKind::Diagram)
            };
            let source = source.replace('\n', line_ending);
            let snapshot = harness
                .analyze("file:///tmp/class-preamble.md", 1, source.clone(), kind)
                .unwrap();
            assert_eq!(
                snapshot.fences()[0].text_index().source(),
                FenceTextIndexSource::ParserComplete,
                "{source}"
            );
            let offset = source.find("`Old`").unwrap() + 1;
            let position = snapshot.source_map().utf16_position(offset).unwrap();
            let (changed, _) = apply_rename(
                &snapshot,
                Position::new(position.line, position.character),
                "namespace",
            );
            assert_eq!(changed, source.replace("Old", "namespace"));
            let reparsed = harness
                .analyze(snapshot.uri().clone(), 2, changed.clone(), kind)
                .unwrap();
            assert_eq!(
                reparsed.fences()[0].text_index().source(),
                FenceTextIndexSource::ParserComplete,
                "{changed}"
            );
            let SemanticDiagramModel::Class(model) = SemanticParser::new()
                .parse_diagram_sync(reparsed.fences()[0].text())
                .unwrap()
                .model
            else {
                panic!("expected a Class semantic model");
            };
            assert_eq!(model.classes.len(), 2);
            assert_eq!(model.classes["namespace"].type_param, "T");
            assert!(model.classes["namespace"].css_classes.contains("hot"));
            assert_eq!(model.relations[0].id1, "namespace");
            assert_eq!(model.relations[0].id2, "B");
        }
    }
}

#[cfg(feature = "diagram-class")]
#[test]
fn class_rename_preserves_css_style_link_and_callback_bindings_in_string_targets() {
    let source = concat!(
        "%%{init: {'securityLevel': 'loose'}}%%\nclassDiagram\n",
        "class A~T~[\"Shown\"]\nclass B[\"Peer\"]\n",
        "classDef hot fill:#f00\ncssClass \"A,B,A~V~\" hot\n",
        "style A fill:#abc,stroke:#def\n",
        "click A href \"https://example.com/click\"\n",
        "click A call open(value)\n",
        "link A \"https://example.com/link\" \"link tip\" _self\n",
        "callback A \"open\" \"callback tip\"\n",
    );
    for new_name in ["namespace", "\u{0558}"] {
        let snapshot = SnapshotHarness::new()
            .analyze(
                "file:///tmp/class-bindings.mmd",
                1,
                source,
                DocumentKind::Diagram,
            )
            .unwrap();
        assert_eq!(
            snapshot.fences()[0].text_index().source(),
            FenceTextIndexSource::ParserComplete
        );
        let (changed, _) = apply_rename(&snapshot, Position::new(2, 6), new_name);
        assert!(changed.contains(&format!("cssClass \"{new_name},B,{new_name}~V~\" hot")));
        assert!(changed.contains(&format!("style `{new_name}` fill:#abc,stroke:#def")));
        assert_class_rename_preserves_bindings(source, &changed, "A", new_name);
    }
}

#[cfg(feature = "diagram-class")]
#[test]
fn class_rename_preserves_interaction_targets_in_external_generic_containers() {
    for (command, payload) in [
        ("click", " href \"https://example.com/\" \"tip\" _self"),
        ("click", " call open(value) \"tip\""),
        ("link", " \"https://example.com/\" \"tip\" _self"),
        ("callback", " \"open\" \"tip\""),
    ] {
        for (base, separator) in [("`A`", ""), ("`A`", " \t"), ("A", ""), ("A", " \t")] {
            for targets in ["T,B", "T,B,B"] {
                let source = format!(
                    "classDiagram\nclass A[\"First\"]\nclass B[\"Second\"]\n\
                     {command} {base}{separator}~{targets}~{payload}\n"
                );
                let snapshot = SnapshotHarness::new()
                    .analyze(
                        "file:///tmp/class-generic-container.mmd",
                        1,
                        source.clone(),
                        DocumentKind::Diagram,
                    )
                    .unwrap();
                assert_eq!(
                    snapshot.fences()[0].text_index().source(),
                    FenceTextIndexSource::ParserComplete,
                    "{source}"
                );
                let (changed, _) = apply_rename(&snapshot, Position::new(2, 6), "namespace");
                assert_eq!(
                    changed,
                    format!(
                        "classDiagram\nclass A[\"First\"]\nclass `namespace`[\"Second\"]\n\
                         {command} {base}{separator}~{}~{payload}\n",
                        targets.replace('B', "namespace"),
                    )
                );
                assert_class_rename_preserves_bindings(&source, &changed, "B", "namespace");
            }
        }
    }
}

#[cfg(feature = "diagram-class")]
#[test]
fn class_rename_quotes_whole_recovered_target_lists_and_coalesces_repeated_references() {
    for (targets, quoted_targets, renamed_targets, occurrences) in [
        ("A,B", "`A,B`", "`namespace,B`", 1),
        ("A,A,B", "`A,A,B`", "`namespace,namespace,B`", 2),
        ("A,B~T~", "`A,B`~T~", "`namespace,B`~T~", 1),
        (
            "A~T~,B,A~U~",
            "`A~T~,B,A~U~`",
            "`namespace~T~,B,namespace~U~`",
            2,
        ),
    ] {
        for (command, payload) in [
            ("click", " href \"https://example.com/\""),
            ("click", " call open(value)"),
            ("link", " \"https://example.com/\""),
            ("callback", " \"open\""),
        ] {
            let header = "classDiagram\nclass A[\"Shown\"]\nclass B[\"Peer\"]\n";
            let source = format!("{header}{command} {targets}{payload}\n");
            let snapshot = SnapshotHarness::new()
                .analyze(
                    "file:///tmp/class-recovered-list.mmd",
                    1,
                    source.clone(),
                    DocumentKind::Diagram,
                )
                .unwrap();
            assert_eq!(
                snapshot.fences()[0].text_index().source(),
                FenceTextIndexSource::ParserRecovered,
                "bare lists must remain recovery syntax: {source}"
            );
            let position = Position::new(1, 6);
            assert_eq!(
                references(&snapshot, position, true).unwrap().len(),
                1 + occurrences,
                "all occurrences in a recovered list must remain references: {source}"
            );
            let (changed, edit_count) = apply_rename(&snapshot, position, "namespace");
            assert_eq!(edit_count, 2, "one edit per declaration/list: {source}");
            assert_eq!(
                changed,
                format!(
                    "classDiagram\nclass `namespace`[\"Shown\"]\nclass B[\"Peer\"]\n\
                     {command} {renamed_targets}{payload}\n"
                )
            );
            // Compare against the same authored targets in their legal quoted container.
            let original = format!("{header}{command} {quoted_targets}{payload}\n");
            assert_class_rename_preserves_bindings(&original, &changed, "A", "namespace");
        }
    }
}

#[cfg(feature = "diagram-class")]
#[test]
fn class_rename_keeps_partial_interaction_actions_outside_recovered_target_lists() {
    for prefix in ["h", "hr", "hre", "c", "ca", "cal"] {
        let source =
            format!("classDiagram\nclass A[\"First\"]\nclass B[\"Second\"]\nclick A,B {prefix}\n");
        let snapshot = SnapshotHarness::new()
            .analyze(
                "file:///tmp/class-partial-list-action.mmd",
                1,
                source,
                DocumentKind::Diagram,
            )
            .unwrap();
        assert_eq!(
            snapshot.fences()[0].text_index().source(),
            FenceTextIndexSource::ParserRecovered
        );
        let (changed, count) = apply_rename(&snapshot, Position::new(2, 6), "namespace");
        assert_eq!(count, 2);
        assert_eq!(
            changed,
            format!(
                "classDiagram\nclass A[\"First\"]\nclass `namespace`[\"Second\"]\nclick `A,namespace` {prefix}\n"
            )
        );
        let reparsed = SnapshotHarness::new()
            .analyze(
                snapshot.uri().clone(),
                2,
                changed.clone(),
                DocumentKind::Diagram,
            )
            .unwrap();
        assert_eq!(
            references(&reparsed, Position::new(2, 7), true)
                .unwrap()
                .len(),
            2,
            "partial action must remain outside the target name: {changed}"
        );
        for action in ["href \"https://example.com/\"", "call open(value)"] {
            let completed = changed.replace(&format!(" {prefix}\n"), &format!(" {action}\n"));
            let original = format!(
                "classDiagram\nclass A[\"First\"]\nclass B[\"Second\"]\nclick `A,B` {action}\n"
            );
            assert_class_rename_preserves_bindings(&original, &completed, "B", "namespace");
        }
    }
}

#[cfg(any(feature = "diagram-class", feature = "diagram-flowchart"))]
fn apply_rename(
    snapshot: &merman_editor_core::DocumentSnapshot,
    position: Position,
    new_name: &str,
) -> (String, usize) {
    let edits = rename(snapshot, position, new_name).unwrap().unwrap();
    let changes = &edits.changes[snapshot.uri()];
    let offsets = changes
        .iter()
        .map(|edit| {
            (
                snapshot.byte_offset_for_position(edit.range.start).unwrap(),
                snapshot.byte_offset_for_position(edit.range.end).unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert!(
        offsets.windows(2).all(|pair| pair[0].1 <= pair[1].0),
        "family edits must be sorted and must not overlap: {changes:?}"
    );
    let mut changed = snapshot.text().to_string();
    for (edit, &(start, end)) in changes.iter().zip(&offsets).rev() {
        changed.replace_range(start..end, &edit.new_text);
    }
    (changed, changes.len())
}

#[cfg(feature = "diagram-class")]
fn assert_class_rename_preserves_bindings(
    before: &str,
    after: &str,
    old_name: &str,
    new_name: &str,
) {
    use merman_core::SemanticParser;
    use merman_model::SemanticDiagramModel;

    let parser = SemanticParser::new();
    let SemanticDiagramModel::Class(original) = parser.parse_diagram_sync(before).unwrap().model
    else {
        panic!("expected an original Class semantic model");
    };
    let SemanticDiagramModel::Class(renamed) = parser.parse_diagram_sync(after).unwrap().model
    else {
        panic!("expected a renamed Class semantic model");
    };
    assert_eq!(original.classes.len(), renamed.classes.len(), "{after}");
    assert!(!renamed.classes.contains_key(old_name), "{after}");
    assert!(
        original.classes[old_name].link.is_some() || original.classes[old_name].have_callback,
        "test input must actually bind the renamed target: {before}"
    );
    for (id, node) in &original.classes {
        if id == old_name {
            let mut expected = node.clone();
            expected.id = new_name.to_string();
            assert_eq!(renamed.classes[new_name], expected, "{after}");
        } else {
            assert_eq!(renamed.classes[id], *node, "{after}");
        }
    }
}

#[cfg(feature = "diagram-class")]
#[test]
fn class_and_namespace_rename_rejects_name_and_generic_delimiters() {
    let snapshot = SnapshotHarness::new()
        .analyze(
            "file:///tmp/class-invalid-rename.mmd",
            1,
            "classDiagram\nnamespace Old {\nclass A\n}\n",
            DocumentKind::Diagram,
        )
        .unwrap();
    for position in [Position::new(1, 10), Position::new(2, 6)] {
        for new_name in ["", "`Name`", "Name~T~", "Name,Other", "Name\nOther"] {
            assert_eq!(
                rename(&snapshot, position, new_name),
                Err(RenameError::InvalidName),
                "{new_name:?}"
            );
        }
    }
}

#[cfg(feature = "diagram-class")]
#[test]
fn class_aggregation_navigation_and_rename_preserve_adjacent_operator_semantics() {
    use merman_core::SemanticParser;
    use merman_model::SemanticDiagramModel;

    let harness = SnapshotHarness::new();
    let parser = SemanticParser::new();
    for (reference, spelling, type_suffix, line_type) in [
        ("A-o--B", "A-", "", 0),
        ("A.o..B", "A.", "", 1),
        ("A~T~o--B", "A", "~T~", 0),
        ("`A-`o--B", "A-", "", 0),
        ("A- o--B", "A-", "", 0),
        ("类o--B", "类", "", 0),
    ] {
        let source = format!("classDiagram\nclass `{spelling}`{type_suffix}\n{reference}\n");
        let snapshot = harness
            .analyze(
                "file:///tmp/class-aggregation.mmd",
                1,
                source.clone(),
                DocumentKind::Diagram,
            )
            .expect("Class aggregation document should be accepted");
        assert_eq!(
            snapshot.fences()[0].text_index().source(),
            FenceTextIndexSource::ParserComplete,
            "{reference}"
        );
        let SemanticDiagramModel::Class(original) = parser
            .parse_diagram_sync(&source)
            .expect("Class aggregation should parse")
            .model
        else {
            panic!("expected a Class semantic model");
        };
        assert_eq!(original.classes.len(), 2, "{reference}");
        assert!(original.classes.contains_key(spelling), "{reference}");
        assert_eq!(original.relations.len(), 1, "{reference}");
        let mut expected_relation = original.relations[0].clone();
        assert_eq!(expected_relation.id1, spelling, "{reference}");
        assert_eq!(expected_relation.id2, "B", "{reference}");
        assert_eq!(
            expected_relation.relation.type1, 0,
            "aggregation: {reference}"
        );
        assert_eq!(expected_relation.relation.type2, -1, "{reference}");
        assert_eq!(
            expected_relation.relation.line_type, line_type,
            "{reference}"
        );
        expected_relation.id1 = "X".to_string();

        let name_len = spelling.encode_utf16().count();
        let reference_start = usize::from(reference.starts_with('`'));
        let declaration_range = Range::new(Position::new(1, 7), Position::new(1, 7 + name_len));
        let reference_range = Range::new(
            Position::new(2, reference_start),
            Position::new(2, reference_start + name_len),
        );
        let definition = goto_definition(&snapshot, reference_range.start)
            .expect("adjacent aggregation source must resolve to its declaration");
        assert_eq!(definition.range, declaration_range, "{reference}");

        for range in [declaration_range, reference_range] {
            let locations = references(&snapshot, range.start, true).unwrap();
            assert_eq!(
                locations
                    .iter()
                    .map(|location| location.range)
                    .collect::<Vec<_>>(),
                [declaration_range, reference_range],
                "{reference}"
            );
            let prepared = prepare_rename(&snapshot, range.start).unwrap();
            assert_eq!(prepared.placeholder, spelling, "{reference}");
            assert_eq!(prepared.range, range, "{reference}");
            let edit = rename(&snapshot, range.start, "X").unwrap().unwrap();
            let changes = &edit.changes[snapshot.uri()];
            assert_eq!(changes.len(), 2, "{reference}");
            let mut changed = source.clone();
            for change in changes.iter().rev() {
                let start = snapshot
                    .byte_offset_for_position(change.range.start)
                    .unwrap();
                let end = snapshot.byte_offset_for_position(change.range.end).unwrap();
                changed.replace_range(start..end, &change.new_text);
            }

            let reparsed = harness
                .analyze(
                    snapshot.uri().clone(),
                    2,
                    changed.clone(),
                    DocumentKind::Diagram,
                )
                .expect("renamed Class document should be accepted");
            assert_eq!(
                reparsed.fences()[0].text_index().source(),
                FenceTextIndexSource::ParserComplete,
                "{changed}"
            );
            let SemanticDiagramModel::Class(renamed) = parser
                .parse_diagram_sync(&changed)
                .expect("renamed Class aggregation should parse")
                .model
            else {
                panic!("expected a renamed Class semantic model");
            };
            assert_eq!(renamed.classes.len(), 2, "{changed}");
            assert!(!renamed.classes.contains_key(spelling), "{changed}");
            assert_eq!(
                renamed.classes["X"].type_param,
                original.classes[spelling].type_param
            );
            assert_eq!(renamed.classes["B"], original.classes["B"], "{changed}");
            assert_eq!(renamed.relations, [expected_relation.clone()], "{changed}");
            let renamed_reference = Position::new(2, reference_start);
            let definition = goto_definition(&reparsed, renamed_reference).unwrap();
            assert_eq!(
                definition.range,
                Range::new(Position::new(1, 7), Position::new(1, 8))
            );
            assert_eq!(
                references(&reparsed, renamed_reference, true)
                    .unwrap()
                    .len(),
                2
            );
            assert_eq!(
                prepare_rename(&reparsed, renamed_reference)
                    .unwrap()
                    .placeholder,
                "X"
            );
        }
    }
}

#[test]
fn typed_reference_groups_keep_same_name_different_kinds_separate() {
    let harness = SnapshotHarness::new();
    let snapshot = harness
        .analyze(
            "file:///tmp/example.mmd",
            1,
            concat!(
                "classDiagram\n",
                "namespace Shared {\n",
                "  class Member\n",
                "}\n",
                "Shared --> Other\n",
            )
            .to_string(),
            DocumentKind::Diagram,
        )
        .expect("test source should be accepted");

    let namespace_refs = references(&snapshot, Position::new(1, "namespace ".len()), true).unwrap();
    let class_refs = references(&snapshot, Position::new(4, 0), true).unwrap();

    assert_eq!(namespace_refs.len(), 1);
    assert_eq!(class_refs.len(), 1);

    let namespace_rename = rename(
        &snapshot,
        Position::new(1, "namespace ".len()),
        "NamespaceShared",
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        namespace_rename.changes.get(snapshot.uri()).unwrap().len(),
        1,
        "rename should only touch the namespace group"
    );
}

#[test]
fn document_symbol_search_filters_and_includes_outline_items() {
    let harness = SnapshotHarness::new();
    let snapshot = harness
        .analyze(
            "file:///tmp/example.mmd",
            1,
            "flowchart TD\nsubgraph group\nA-->B\nend\n".to_string(),
            DocumentKind::Diagram,
        )
        .expect("test source should be accepted");

    let all_symbols = search_document_symbols(&snapshot, "");
    assert!(all_symbols.iter().any(|symbol| symbol.name == "group"));
    assert!(all_symbols.iter().any(|symbol| symbol.name == "A"));

    let group_symbols = search_document_symbols(&snapshot, "group");
    assert_eq!(group_symbols.len(), 1);
    assert_eq!(group_symbols[0].name, "group");
    assert_eq!(
        group_symbols[0].fact_source,
        FenceTextIndexSource::ParserComplete
    );

    let uppercase_symbols = search_document_symbols(&snapshot, "A");
    assert!(
        uppercase_symbols.iter().any(|symbol| symbol.name == "A"),
        "document symbol query should be case-insensitive for Mermaid identifiers"
    );
}

#[test]
fn selection_range_returns_parser_backed_symbol_chain() {
    let harness = SnapshotHarness::new();
    let snapshot = harness
        .analyze(
            "file:///tmp/example.mmd",
            1,
            "flowchart TD\nsubgraph group\nA-->B\nend\n".to_string(),
            DocumentKind::Diagram,
        )
        .expect("test source should be accepted");

    let selection = selection_range(&snapshot, Position::new(2, 0)).unwrap();
    let ranges = selection_chain_ranges(&selection);

    assert_eq!(selection.fact_source, FenceTextIndexSource::ParserComplete);
    assert_eq!(
        ranges[0],
        Range::new(Position::new(2, 0), Position::new(2, 1))
    );
    assert!(ranges.len() >= 2);
    assert_eq!(ranges.last().unwrap().start, Position::new(0, 0));
}

#[test]
fn selection_range_ignores_markdown_prose() {
    let harness = SnapshotHarness::new();
    let snapshot = harness
        .analyze(
            "file:///tmp/example.md",
            1,
            "before\n```mermaid\nflowchart TD\nA-->B\n```\nafter\n".to_string(),
            DocumentKind::Markdown,
        )
        .expect("test source should be accepted");

    assert!(selection_range(&snapshot, Position::new(0, 1)).is_none());
    assert!(selection_range(&snapshot, Position::new(3, 0)).is_some());
    assert!(selection_range(&snapshot, Position::new(5, 0)).is_none());
}

#[test]
fn selection_ranges_keep_request_order_across_fences() {
    let snapshot = SnapshotHarness::new().analyze(
        "file:///tmp/multicursor.md",
        1,
        "before\n```mermaid\nflowchart TD\nA[one]\n```\n```mermaid\nflowchart TD\nB[two]\n```\nafter\n",
        DocumentKind::Markdown,
    ).unwrap();
    let positions = [
        Position::new(7, 0),
        Position::new(0, 1),
        Position::new(3, 2),
        Position::new(1, 0),
        Position::new(7, 0),
        Position::new(3, 0),
        Position::new(99, 0),
    ];
    let expected = positions.map(|position| selection_range(&snapshot, position));
    assert!(expected[0].is_some());
    assert!(expected[1].is_none());
    assert!(expected[2].is_some());
    assert_eq!(selection_ranges(&snapshot, &positions), expected);
}

#[test]
fn selection_ranges_cover_thousands_of_declarations() {
    use std::fmt::Write as _;

    let count = 5_000;
    let mut source = String::from("flowchart TD\n");
    for index in 0..count {
        writeln!(source, "node{index}[label]").unwrap();
    }
    let snapshot = SnapshotHarness::new()
        .analyze(
            "file:///tmp/multicursor.mmd",
            1,
            source,
            DocumentKind::Diagram,
        )
        .unwrap();
    let positions = (0..count)
        .rev()
        .map(|index| Position::new(index + 1, 1))
        .collect::<Vec<_>>();
    let selections = selection_ranges(&snapshot, &positions);
    assert_eq!(selections.len(), positions.len());
    for (position, selection) in positions.into_iter().zip(selections) {
        let line = position.line;
        let name_len = format!("node{}", line - 1).len();
        assert_eq!(
            selection.unwrap().range,
            Range::new(Position::new(line, 0), Position::new(line, name_len))
        );
    }
}

#[test]
fn folding_ranges_include_markdown_fences() {
    let harness = SnapshotHarness::new();
    let markdown = harness
        .analyze(
            "file:///tmp/example.md",
            1,
            "before\n```mermaid\nflowchart TD\nA-->B\n```\nafter\n".to_string(),
            DocumentKind::Markdown,
        )
        .expect("test source should be accepted");
    let markdown_ranges = folding_ranges(&markdown);

    assert!(markdown_ranges.iter().any(|range| {
        range.range.start.line == 1
            && range.range.end.line == 4
            && range.fact_source == FenceTextIndexSource::ParserComplete
    }));
}

#[test]
fn folding_ranges_include_closed_frontmatter_without_the_diagram_body() {
    for ending in ["\n", "\r\n", "\r"] {
        let source = [
            "\u{feff}  --- \t",
            "  title: 图😀",
            "  ---  ",
            "",
            "flowchart TD",
            "A-->B",
        ]
        .join(ending);
        let snapshot = SnapshotHarness::new()
            .analyze(
                "file:///tmp/frontmatter.mmd",
                1,
                source,
                DocumentKind::Diagram,
            )
            .expect("test source should be accepted");
        let ranges = folding_ranges(&snapshot);

        assert_eq!(ranges.len(), 1, "{ending:?}");
        assert_eq!(
            ranges[0].range,
            Range::new(Position::new(0, 1), Position::new(2, 5))
        );
        assert_eq!(ranges[0].fact_source, FenceTextIndexSource::ParserComplete);
    }
}

#[test]
fn folding_ranges_keep_frontmatter_inside_its_markdown_fence() {
    let source = concat!(
        "---\r\ntitle: Prose😀\r\n---\r\n\r\n  ```mermaid\r\n",
        "\u{feff}  ---\r\n  title: Diagram\r\n  ---\r\nflowchart TD\r\nA-->B\r\n  ```\r\n",
    );
    let snapshot = SnapshotHarness::new()
        .analyze(
            "file:///tmp/frontmatter.md",
            1,
            source,
            DocumentKind::Markdown,
        )
        .expect("test source should be accepted");
    let ranges = folding_ranges(&snapshot);

    assert_eq!(ranges.len(), 2);
    assert_eq!(
        ranges[0].range,
        Range::new(Position::new(4, 0), Position::new(10, 5))
    );
    assert_eq!(
        ranges[1].range,
        Range::new(Position::new(5, 1), Position::new(7, 5))
    );
}

#[test]
fn folding_ranges_do_not_fold_unclosed_or_mismatched_frontmatter() {
    for source in [
        "---\nconfig:\n  theme: dark\n",
        "  ---\ntitle: Draft\n---\n",
    ] {
        let snapshot = SnapshotHarness::new()
            .analyze("file:///tmp/unclosed.mmd", 1, source, DocumentKind::Diagram)
            .expect("test source should be accepted");

        assert!(folding_ranges(&snapshot).is_empty(), "{source:?}");
    }
}

#[test]
fn folding_ranges_locate_closed_frontmatter_without_a_diagram_body() {
    let snapshot = SnapshotHarness::new()
        .analyze(
            "file:///tmp/frontmatter-only.mmd",
            1,
            "\u{feff}---\r\ntitle: Draft\r\n---\r\n",
            DocumentKind::Diagram,
        )
        .expect("frontmatter-only source should remain analyzable");
    let ranges = folding_ranges(&snapshot);
    assert_eq!(ranges.len(), 1);
    assert_eq!(
        ranges[0].range,
        Range::new(Position::new(0, 1), Position::new(2, 3))
    );
}

fn selection_chain_ranges(selection: &merman_editor_core::EditorSelectionRange) -> Vec<Range> {
    let mut ranges = Vec::new();
    let mut current = Some(selection);
    while let Some(selection) = current {
        ranges.push(selection.range);
        current = selection.parent.as_deref();
    }
    ranges
}

#[test]
fn new_families_support_navigation_and_rename_across_preamble() {
    let harness = SnapshotHarness::new();
    for (family, body) in [
        ("agentflow", "agentflow-beta\nA[Worker]\nA-->B\n"),
        ("usecase", "usecase-beta\nactor A\nA --> B\n"),
    ] {
        let source = format!("---\ntitle: 中文😀\n---\n{body}");
        let snapshot = harness
            .analyze(
                format!("file:///tmp/{family}.mmd"),
                1,
                source,
                DocumentKind::Diagram,
            )
            .expect("family source should be accepted");
        let position = Position::new(5, 0);
        let definition = goto_definition(&snapshot, position).expect("entity definition");
        assert_eq!(definition.fact_source, FenceTextIndexSource::ParserComplete);
        assert_eq!(definition.range.start.line, 4, "{family}");
        let refs = references(&snapshot, position, true).expect("entity references");
        assert_eq!(refs.len(), 2, "{family}");
        let prepare = prepare_rename(&snapshot, position).expect("rename target");
        assert_eq!(prepare.placeholder, "A");
        let edit = rename(&snapshot, position, "Customer").unwrap().unwrap();
        let changes = edit.changes.get(snapshot.uri()).unwrap();
        assert_eq!(changes.len(), 2, "{family}");
        assert!(changes.iter().all(|change| change.new_text == "Customer"));
        assert!(matches!(
            rename(&snapshot, position, "invalid id"),
            Err(RenameError::InvalidName)
        ));
    }
}

#[test]
fn usecase_recovery_refuses_rename_for_non_mergeable_declarations() {
    let harness = SnapshotHarness::new();
    for (declarations, position) in [
        ("actor A\nA(Usecase)\nA --> B\n", Position::new(1, 6)),
        (
            "json Data@{\"x\":1}\njson Data@{\"y\":2}\nstyle Data fill:red\n",
            Position::new(1, 5),
        ),
        (
            "A link@--> B\nB link@--> C\nstyle link stroke:red\n",
            Position::new(1, 2),
        ),
    ] {
        for suffix in ["", "D -->"] {
            let snapshot = harness
                .analyze(
                    "file:///tmp/usecase.mmd",
                    1,
                    format!("usecase-beta\n{declarations}{suffix}"),
                    DocumentKind::Diagram,
                )
                .expect("recovered snapshot");
            assert!(
                prepare_rename(&snapshot, position).is_none(),
                "{declarations}{suffix}"
            );
            assert!(
                matches!(
                    rename(&snapshot, position, "Renamed"),
                    Err(RenameError::InvalidName)
                ),
                "{declarations}{suffix}"
            );
        }
    }
    for declarations in [
        "actor A\nactor A\nA --> B\n",
        "A(Usecase)\nA(Usecase)\nA --> B\n",
    ] {
        let snapshot = harness
            .analyze(
                "file:///tmp/usecase.mmd",
                1,
                format!("usecase-beta\n{declarations}C -->"),
                DocumentKind::Diagram,
            )
            .expect("recovered snapshot");
        let position = Position::new(3, 0);
        assert!(
            prepare_rename(&snapshot, position).is_some(),
            "{declarations}"
        );
        let edit = rename(&snapshot, position, "Renamed")
            .unwrap()
            .expect("mergeable declarations");
        assert_eq!(edit.changes[snapshot.uri()].len(), 3, "{declarations}");
    }
}

#[test]
fn new_family_rename_rejects_reserved_names_and_preserves_valid_documents() {
    let harness = SnapshotHarness::new();
    for (family, body, invalid, valid) in [
        (
            "agentflow",
            "A\nA --> B\n",
            &["flow", "global", "connector", "flow-guide", "global注文"][..],
            &["flow_user", "flowUser", "Connector", "friend-end"][..],
        ),
        (
            "usecase",
            "A(Work)\nA --> B\n",
            &[
                "package",
                "PACKAGE",
                "rectangle",
                "allowmixing",
                "newpage",
                "skinparam",
                "actor",
            ][..],
            &["package_user", "packageUser", "1User", "Work"][..],
        ),
    ] {
        let source = format!("{family}-beta\n{body}");
        let snapshot = harness
            .analyze(
                "file:///tmp/rename.mmd",
                1,
                source.clone(),
                DocumentKind::Diagram,
            )
            .expect("valid family document");
        let position = Position::new(1, 0);
        for name in invalid {
            assert!(
                matches!(
                    rename(&snapshot, position, name),
                    Err(RenameError::InvalidName)
                ),
                "{family} accepted reserved rename {name}"
            );
        }
        for name in valid {
            let edit = rename(&snapshot, position, name)
                .expect("valid family identifier")
                .expect("rename edit");
            let mut changed = source.clone();
            let edits = &edit.changes[snapshot.uri()];
            assert_eq!(edits.len(), 2, "{family}: {name}");
            for edit in edits.iter().rev() {
                let start = snapshot.byte_offset_for_position(edit.range.start).unwrap();
                let end = snapshot.byte_offset_for_position(edit.range.end).unwrap();
                changed.replace_range(start..end, &edit.new_text);
            }
            let renamed = harness
                .analyze("file:///tmp/renamed.mmd", 2, changed, DocumentKind::Diagram)
                .expect("renamed document snapshot");
            assert_eq!(
                renamed.fences()[0].text_index().source(),
                FenceTextIndexSource::ParserComplete,
                "{family}: {name} must remain parseable"
            );
            let references = references(&renamed, position, true).expect("renamed references");
            assert_eq!(references.len(), 2, "{family}: {name}");
        }
    }
}

#[test]
fn wave2_family_renames_reject_invalid_targets_and_roundtrip_valid_names() {
    let harness = SnapshotHarness::new();
    for (label, source, position, invalid, valid, expected_edits) in [
        (
            "radar",
            "radar-beta\naxis A\ncurve C{A:1}\n",
            Position::new(1, 5),
            &["1A", "titleX", "true", "circle", "axis"][..],
            &["Axis1", "_1A"][..],
            2usize,
        ),
        (
            "wardley",
            "wardley-beta\ncomponent A [0.1,0.2]\ncomponent B [0.3,0.4]\nA->B\n",
            Position::new(1, 10),
            &["12", "component", "title"][..],
            &["API12", "_12"][..],
            2usize,
        ),
        (
            "block",
            "block-beta\n  A\n",
            Position::new(1, 2),
            &["end", "end-x", "block", "space"][..],
            &["end_id", "node1"][..],
            1usize,
        ),
        (
            "requirement",
            "requirementDiagram\nrequirement r {\n  id: 1\n}\nclass r hot\n",
            Position::new(1, 12),
            &["r-x", "req-1"][..],
            &["r_2", "req2"][..],
            2usize,
        ),
    ] {
        let snapshot = harness
            .analyze(
                "file:///tmp/w2-rename.mmd",
                1,
                source.to_string(),
                DocumentKind::Diagram,
            )
            .expect("valid family document");
        for name in invalid {
            assert!(
                matches!(
                    rename(&snapshot, position, name),
                    Err(RenameError::InvalidName)
                ),
                "{label} accepted invalid rename {name}"
            );
        }
        for name in valid {
            let edit = rename(&snapshot, position, name)
                .expect("valid rename should succeed")
                .expect("rename edit");
            let mut changed = source.to_string();
            let edits = &edit.changes[snapshot.uri()];
            assert_eq!(edits.len(), expected_edits, "{label}: {name}");
            for edit in edits.iter().rev() {
                let start = snapshot.byte_offset_for_position(edit.range.start).unwrap();
                let end = snapshot.byte_offset_for_position(edit.range.end).unwrap();
                changed.replace_range(start..end, &edit.new_text);
            }
            let renamed = harness
                .analyze(
                    "file:///tmp/w2-renamed.mmd",
                    2,
                    changed.clone(),
                    DocumentKind::Diagram,
                )
                .expect("renamed document snapshot");
            assert_eq!(
                renamed.fences()[0].text_index().source(),
                FenceTextIndexSource::ParserComplete,
                "{label}: {name} produced unparseable source:\n{changed}"
            );
            let refs = references(&renamed, position, true).expect("renamed references");
            assert_eq!(refs.len(), expected_edits, "{label}: {name}");
        }
    }
}
