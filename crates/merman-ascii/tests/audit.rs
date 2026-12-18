use merman_ascii::{
    AsciiOutput, AsciiProjection, AsciiRenderOptions, AsciiRenderer, AsciiResourcePolicy,
    AsciiViewportPolicy, OverflowPolicy,
};
use merman_core::SemanticParser;
use merman_model::{OperationControl, runtime::RuntimePolicy};

fn report(source: &str, width: usize, ascii: bool) -> AsciiOutput {
    let parsed = SemanticParser::new().parse_diagram_sync(source).unwrap();
    let options = if ascii {
        AsciiRenderOptions::ascii()
    } else {
        AsciiRenderOptions::unicode()
    };
    let viewport = if width == 0 {
        AsciiViewportPolicy::unrestricted()
    } else {
        AsciiViewportPolicy::with_max_width(width).overflow(OverflowPolicy::Fallback)
    };
    let output = AsciiRenderer::new(options)
        .unwrap()
        .render_parsed_report(
            &parsed,
            viewport,
            &OperationControl::new(),
            &RuntimePolicy::deterministic().begin_operation().unwrap(),
            AsciiResourcePolicy::default(),
        )
        .unwrap();
    assert!(!ascii || output.text.is_ascii(), "{}", output.text);
    assert!(!output.emitted_overflowed);
    for hidden in ["bytes=", "sourceConfig", "accDescr"] {
        assert!(!output.text.contains(hidden));
    }
    output
}
fn primary(source: &str) -> String {
    let output = report(source, 0, false);
    assert_eq!(output.projection, AsciiProjection::Diagrammatic);
    output.text
}
fn fallback(source: &str, width: usize) -> String {
    let output = report(source, width, true);
    assert!(output.fallback.attempted, "{}", output.text);
    output.text.split_whitespace().collect()
}

#[test]
fn narrow_json_preserves_integer() {
    assert!(fallback("json\n{\"number\":9007199254740993}", 12).contains("9007199254740993"));
}
#[test]
fn empty_xychart_describes_axes() {
    let output = report(
        "xychart-beta\nx-axis [Jan, Feb]\ny-axis \"Sales\" -1 --> 99",
        0,
        true,
    );
    assert_eq!(output.projection, AsciiProjection::StructuredText);
    for part in ["Jan", "Feb", "Sales", "-1..99", "No samples"] {
        assert!(output.text.contains(part));
    }
}
#[test]
fn asymmetric_zero_matches_line_sample() {
    let chart = primary("xychart-beta\ny-axis -1 --> 99\nline [0, 50]");
    let zero = chart
        .lines()
        .find(|row| row.trim_start().starts_with("0 "))
        .unwrap();
    assert!(zero.contains('•'), "{zero}");
}
#[test]
fn sankey_preserves_interleaved_targets() {
    let chart = primary("sankey-beta\nA,X,1\nB,Y,2\nC,X,3\nD,Y,4\nE,X,5\nF,Y,6");
    let compact = chart.split_whitespace().collect::<String>();
    for edge in [
        "A->X(1)", "B->Y(2)", "C->X(3)", "D->Y(4)", "E->X(5)", "F->Y(6)",
    ] {
        assert!(compact.contains(edge));
    }
}
#[test]
fn wardley_uses_declared_boundaries() {
    let map = primary("wardley-beta\nevolution Early @0.25 -> Late @1.0\ncomponent App [0.5, 0.6]");
    let stages = map.lines().find(|line| line.contains("Early")).unwrap();
    assert!(stages.contains("Late") && !map.contains("Product"));
    assert!(stages.find("Early").unwrap() < 12);
    let five = primary(
        "wardley-beta\nevolution One -> Two -> Three -> Four -> Five\ncomponent App [0.5, 0.6]",
    );
    assert!(five.contains("Five"));
}
#[test]
fn event_data_includes_unreferenced_entities() {
    let source = "eventmodeling\ntf 01 evt Added [[Payload]]\ndata Payload {\n sku: 17\n}\ndata Spare {\n count: 23\n}";
    for text in [primary(source), fallback(source, 14)] {
        for value in ["Payload", "sku", "17", "Spare", "count", "23"] {
            assert!(text.contains(value));
        }
    }
}
#[test]
fn event_forward_reference_points_back() {
    let diagram = primary("eventmodeling\ntf 02 cmd AddItem ->> 01\nrf 01 ui CartScreen");
    assert!(diagram.contains('◀') || diagram.contains('◄') || diagram.contains('←'));
}
#[test]
fn sequence_notes_and_controls_are_not_signals() {
    let text = fallback(
        "sequenceDiagram\nNote over A,B: Wait\nNote right of B: Ready\nactivate A\nalt Yes\nA->>B: Hi\nelse No\nB->>A: Bye\nend\ndeactivate A",
        14,
    );
    for part in [
        "Note(overA,B):Wait",
        "Note(rightofB):Ready",
        "activateA",
        "altYes",
        "elseNo",
        "end",
        "deactivateA",
    ] {
        assert!(text.contains(part), "{text}");
    }
    assert!(!text.contains("A->B:Wait"));
}
#[test]
fn graph_display_names_are_globally_unique() {
    for family in ["flowchart LR", "swimlane-beta LR"] {
        let text = fallback(&format!("{family}\nA[Same] --> B[Same]\nC[A] --> D[B]"), 12);
        assert!(
            text.contains("Same[A]-->Same[B]") && text.contains("A[C]-->B[D]"),
            "{text}"
        );
    }
}
#[test]
fn class_keeps_endpoint_order() {
    let text = fallback("classDiagram\nOrder \"1\" *..> \"0..*\" Item : holds", 7);
    assert!(
        text.contains("Order\"1\"[composition]..[arrow]\"0..*\"Item"),
        "{text}"
    );
}
#[test]
fn er_preserves_identification() {
    let text = fallback(
        "erDiagram\nCUSTOMER ||--o{ ORDER : buys\nORDER ||..o{ ITEM : has",
        9,
    );
    assert!(text.contains("CUSTOMER1--0..*ORDER") && text.contains("ORDER1..0..*ITEM"));
}
#[test]
fn zenuml_includes_empty_alternatives() {
    let text = fallback(
        "zenuml\nAlice\nBob\nif (first) {\n Alice->Bob: Ping\n} else if (second) {\n} else {\n}",
        12,
    );
    assert!(
        text.contains("if(first)") && text.contains("elseif(second)else"),
        "{text}"
    );
}
#[test]
fn usecase_includes_title_and_nested_tables() {
    let text = fallback(
        "---\ntitle: Checkout\n---\nusecase-beta\nInspect(\"Inspect payload\")\njson Payload@{\"items\":[{\"name\":\"Book\"}]}\nInspect --> Payload",
        14,
    );
    for part in ["Checkout", "Payload", "items", "name", "Book"] {
        assert!(text.contains(part));
    }
}
#[test]
fn venn_text_has_membership() {
    let source = "venn-beta\n  set A:20\n  set B:12\n  union A,B:3\n    text Both[\"Shared\"]";
    let chart = primary(source);
    let note = chart.lines().find(|line| line.contains("Shared")).unwrap();
    assert!(note.contains('─'));
    assert!(fallback(source, 14).contains("SharedA+B"));
}
#[test]
fn bare_cynefin_names_all_domains() {
    let text = fallback("cynefin-beta", 12);
    for name in ["Complex", "Complicated", "Confusion", "Chaotic", "Clear"] {
        assert!(text.contains(name));
    }
}
#[test]
fn gantt_guides_skip_wide_headings() {
    let heading = "计划阶段计划阶段计划阶段计划阶段计划阶段计划阶段计划阶段计划阶段";
    let chart = primary(&format!(
        "gantt\ndateFormat YYYY-MM-DD\nsection {heading}\nBuild :b, 2026-01-01, 10d\nCheck :vert, v, 2026-01-02, 1d"
    ));
    assert!(chart.contains(heading));
}
#[test]
fn gantt_keeps_empty_section_occurrences() {
    let source = "gantt\ndateFormat YYYY-MM-DD\nsection Before\nsection Work\nBuild :b, 2026-01-01, 10d\nsection Gap\nsection Work\nTest :t, 2026-01-12, 2d\nsection Afterward";
    for text in [primary(source), fallback(source, 15)] {
        let mut rest = text.as_str();
        for part in [
            "Before",
            "Work",
            "Build",
            "Gap",
            "Work",
            "Test",
            "Afterward",
        ] {
            rest = rest.split_once(part).unwrap().1;
        }
    }
}
#[test]
fn gantt_distinguishes_composite_status() {
    let chart = primary(
        "gantt\ndateFormat YYYY-MM-DD\nBuild :active, crit, b, 2026-01-01, 10d\nTest :done, crit, t, 2026-01-12, 2d",
    );
    assert!(chart.contains("[active, crit]") && chart.contains("[done, crit]"));
}
#[test]
fn radar_keeps_values_after_declared_axes() {
    let source = "radar-beta\naxis A,B,C\ncurve Result{1,2,3,47}";
    assert!(primary(source).contains("Axis 4"));
    let text = fallback(source, 12);
    assert!(text.contains("Axis4") && text.contains("47"));
}
#[test]
fn wardley_includes_both_kinds_of_forces() {
    let source = "wardley-beta\ncomponent App [0.5, 0.6]\naccelerator Speed [0.2, 0.3]\ndeaccelerator Delay [0.4, 0.7]";
    for text in [primary(source), fallback(source, 16)] {
        for part in [
            "Accelerator",
            "Speed",
            "Deaccelerator",
            "Delay",
            "20%",
            "70%",
        ] {
            assert!(text.contains(part));
        }
    }
}
#[test]
fn catalog_matches_clean_output() {
    for (family, phrase) in [
        ("gantt", "vertical guides"),
        ("packet", "absolute bit offsets"),
        ("xychart", "empty-chart summary"),
    ] {
        let capability = merman_ascii::ascii_capabilities()
            .iter()
            .find(|entry| entry.diagram_type == family)
            .unwrap();
        let semantics = capability.supported_semantics.join(" ");
        assert!(
            semantics.contains(phrase)
                && !semantics.contains("length-framed")
                && !semantics.contains("keyed task")
        );
    }
}
#[test]
fn kanban_has_card_padding() {
    let chart = primary("kanban\n  todo[Todo]\n    item[Fix bug]");
    assert!(chart.contains("│ Fix bug "));
}
#[test]
fn timeline_fits_then_stacks() {
    let source = "timeline\n2024 : Start\n2025 : Build\n2026 : Ship";
    for width in [0, 50, 18] {
        let output = report(source, width, false);
        assert_eq!(
            output
                .text
                .lines()
                .any(|line| line.contains("2024") && line.contains("2026")),
            width != 18
        );
        assert!(output.text.contains("Ship"));
    }
}
#[test]
fn packet_has_absolute_row_offsets() {
    let chart = primary("packet-beta\n0-31: \"First\"\n32-63: \"Second\"");
    let lines = chart.lines().collect::<Vec<_>>();
    assert!(lines[5].trim_start().starts_with('3') && lines[6].trim_start().starts_with('2'));
}
#[test]
fn railroad_ports_join_tracks() {
    let source = "railroad-ebnf-beta\nword ::= \"a\" , other ;";
    let chart = primary(source);
    assert!(chart.contains("─┤ a ├─") && chart.contains("─┤ other ├─"));
    report(source, 0, true);
}
