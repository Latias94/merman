use super::git_graph_tracks::{parse, render};
use merman_ascii::{AsciiColorMode, AsciiProjection, AsciiRenderOptions, OverflowPolicy};
#[test]
fn all_projections_are_clean_and_have_stable_extents() {
    let samples = [
        (
            "Kanban",
            "kanban\n  todo[Todo]\n    c1[Ship]@{ assigned: alice, priority: high, ticket: K-1 }\n  done[Done]\n    c2[Review]",
        ),
        (
            "Timeline",
            "timeline\n  title Releases\n  2025 : Preview\n  2026 : Stable",
        ),
        (
            "Journey",
            "journey\n  title Rollout\n  section Plan\n  Ship: 5: Team",
        ),
        (
            "Mindmap",
            "mindmap\n  root((Core))\n    Layout\n      Shoal",
        ),
        (
            "TreeView",
            "treeView-beta\n  workspace/\n    src/\n      main.rs",
        ),
        ("JSON", "json-beta\n{\"a\": 1, \"b\": [true, 2]}"),
        (
            "Packet",
            "packet-beta\n0-7: \"Src Port\"\n8-15: \"Dst Port\"",
        ),
        (
            "GitGraph",
            "gitGraph\n  commit id: \"A\"\n  branch feature\n  commit id: \"F\" tag: \"v1.0\"",
        ),
        (
            "Ishikawa",
            "ishikawa-beta\n  Problem\n    People\n      Training",
        ),
        (
            "Railroad",
            "railroad-beta\nword = sequence(terminal(\"a\"), terminal(\"b\")) ;",
        ),
        (
            "Cynefin",
            "cynefin-beta\nclear\n  \"Runbook\"\ncomplex\n  \"Retrospective\"\nclear --> complex : \"Probe\"",
        ),
        (
            "EventModeling",
            "eventmodeling\ntf 01 ui CartScreen\ntf 02 cmd AddItem\ntf 03 evt ItemAdded",
        ),
        ("Info", "info"),
    ];
    for (name, source) in samples {
        let parsed = parse(source);
        let plain = render(
            &parsed,
            AsciiRenderOptions::unicode(),
            120,
            OverflowPolicy::Error,
        )
        .unwrap();
        assert_eq!(
            plain.projection,
            if name == "Info" {
                AsciiProjection::StructuredText
            } else {
                AsciiProjection::Diagrammatic
            },
            "{name}"
        );
        for debug in [
            "bytes=",
            "sourceConfig",
            "GitGraph records",
            "Packet records",
            "Details:",
        ] {
            assert!(!plain.text.contains(debug), "{name} {}", plain.text);
        }
        let ascii = render(
            &parsed,
            AsciiRenderOptions::ascii(),
            120,
            OverflowPolicy::Error,
        )
        .unwrap();
        assert!(ascii.text.is_ascii(), "{name} {}", ascii.text);
        for mode in [
            AsciiColorMode::Ansi16,
            AsciiColorMode::Ansi256,
            AsciiColorMode::TrueColor,
            AsciiColorMode::Html,
        ] {
            let colored = render(
                &parsed,
                AsciiRenderOptions::unicode().with_color_mode(mode),
                120,
                OverflowPolicy::Error,
            )
            .unwrap();
            assert_eq!(plain.emitted_extent, colored.emitted_extent, "{name}");
        }
    }
}

#[test]
fn narrow_columns_stack_and_preserve_cjk_labels() {
    let parsed = parse(
        "kanban\n  todo[Todo]\n    c1[审查中文标题]@{ assigned: alice, ticket: K-1 }\n  done[Done]\n    c2[Ship]",
    );
    let board = render(
        &parsed,
        AsciiRenderOptions::unicode(),
        24,
        OverflowPolicy::Error,
    )
    .unwrap();
    assert_eq!(board.projection, AsciiProjection::Diagrammatic);
    assert!(board.emitted_extent.width <= 24);
    assert!(board.text.find("@alice").unwrap() < board.text.find("Done (1)").unwrap());
    assert!(board.text.contains("审查中文标题") && board.text.contains("#K-1"));
    let timeline = parse("timeline\n section Releases\n 2025 : Preview\n 2026 : Stable");
    let vertical = render(
        &timeline,
        AsciiRenderOptions::unicode(),
        16,
        OverflowPolicy::Error,
    )
    .unwrap();
    assert_eq!(vertical.text.matches('●').count(), 2);
    for label in ["Releases", "Preview", "Stable"] {
        assert!(vertical.text.contains(label));
    }
}

#[test]
fn linked_json_tables_and_narrow_outline_keep_exact_values() {
    let parsed = parse("json-beta\n{\"number\":9007199254740993,\"list\":[true,2]}");
    for width in [32, 100] {
        let output = render(
            &parsed,
            AsciiRenderOptions::unicode(),
            width,
            OverflowPolicy::Fallback,
        )
        .unwrap();
        assert!(output.text.contains("9007199254740993"), "{}", output.text);
        assert!(output.text.contains("true"));
        assert!(
            output
                .text
                .contains(if width == 100 { "→" } else { "$ {2 keys}" }),
            "{}",
            output.text
        );
    }
}

#[test]
fn railroad_has_forks_loops_and_a_readable_fallback() {
    let parsed = parse(
        r#"railroad-beta
word = sequence(optional(choice(terminal("a"), terminal("b"))), zeroOrMore(nonterminal("tail"))) ;"#,
    );
    let graph = render(
        &parsed,
        AsciiRenderOptions::unicode(),
        120,
        OverflowPolicy::Error,
    )
    .unwrap();
    for part in ["word = ●", "│ a │", "│ b │", "│ tail │", "←", "┬", "┴"] {
        assert!(graph.text.contains(part), "{}", graph.text);
    }
    let reading = render(
        &parsed,
        AsciiRenderOptions::unicode(),
        18,
        OverflowPolicy::Fallback,
    )
    .unwrap();
    assert_eq!(reading.projection, AsciiProjection::StructuredText);
    assert!(reading.emitted_extent.width <= 18);
    for part in ["word", "Optional", "One of", "Repeat", "tail"] {
        assert!(reading.text.contains(part), "{}", reading.text);
    }
}

#[test]
fn explicit_event_sources_and_labels_survive_narrow_fallback() {
    let parsed = parse("eventmodeling\ntf 01 ui CartScreen\nrf 02 evt Done ->> 01");
    let graph = render(
        &parsed,
        AsciiRenderOptions::unicode(),
        110,
        OverflowPolicy::Error,
    )
    .unwrap();
    assert!(
        graph.text.contains('┄') && graph.text.contains("02 evt Done"),
        "{}",
        graph.text
    );
    let reading = render(
        &parsed,
        AsciiRenderOptions::unicode(),
        24,
        OverflowPolicy::Fallback,
    )
    .unwrap();
    assert_eq!(reading.projection, AsciiProjection::StructuredText);
    for field in ["01 ui CartScreen", "02 evt Done", "From 01"] {
        assert!(reading.text.contains(field), "{}", reading.text);
    }
}
