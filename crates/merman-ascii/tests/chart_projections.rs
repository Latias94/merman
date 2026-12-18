use super::pie_model::{parse, report, report_with};
use merman_ascii::{
    AsciiColorMode, AsciiError, AsciiOutputOutcome, AsciiProjection, AsciiRenderOptions,
    AsciiResourceLimitId, AsciiResourcePolicy, AsciiViewportPolicy, OverflowPolicy,
};
use merman_model::{OperationControl, SemanticDiagramModel};

const CHARTS: [&str; 9] = [
    "pie showData\ntitle Traffic\n\"Web\": 60\n\"App\": 40\n",
    "gantt\ntitle Release\ndateFormat YYYY-MM-DD\nsection Delivery\nPlan: done,a,2026-01-01,2d\nBuild: active,b,after a,3d\nTest: crit,c,after b,1d\nShip: milestone,d,after c,0d\n",
    "xychart\ntitle Sales\nx-axis [Jan, Feb, Mar, Apr]\ny-axis -4 --> 6\nbar [2, -1, 3, 5]\nline [1, 3, 4, 2]\n",
    "quadrantChart\ntitle Priorities\nx-axis Low Effort --> High Effort\ny-axis Low Impact --> High Impact\nquadrant-1 Plan\nquadrant-2 Do\nquadrant-3 Later\nquadrant-4 Drop\nAlpha: [0.25, 0.8]\nBeta: [0.65, 0.25]\n",
    "radar-beta\ntitle Skills\naxis Speed, Cost, Quality\ncurve TeamA{8,5,7}\ncurve TeamB{6,5,9}\n",
    "sankey-beta\nInput,Build,70\nInput,Cache,30\nBuild,Output,70\nCache,Output,30\n",
    "venn-beta\ntitle \"Teams\"\nset A[\"Alpha\"]:20\nset B[\"Beta\"]:12\nset C[\"Gamma\"]:8\nunion A,B[\"Shared\"]:5\n",
    "wardley-beta\ntitle Platform\nanchor User [0.95, 0.42]\ncomponent App [0.70, 0.32]\ncomponent API [0.45, 0.55] (inertia)\ncomponent Data [0.15, 0.70]\nUser -> App\nApp -> API\nAPI -> Data\nevolve API 0.85\nnote \"Pilot\" [0.25, 0.15]\n",
    "treemap-beta\n\"Workspace\"\n    \"Code\": 60\n    \"Docs\": 25\n    \"Tests\": 15\n",
];

#[test]
fn unicode_chart_samples() {
    for source in CHARTS {
        let result = report(source, AsciiRenderOptions::unicode(), 60);
        println!("--- {} ---\n{}", result.family, result.text);
        assert_eq!(result.projection, AsciiProjection::Diagrammatic);
        assert_eq!(result.outcome, AsciiOutputOutcome::Primary);
    }
}
#[test]
fn projections_and_reading_documents() {
    for source in CHARTS {
        let parsed = parse(source);
        let plain = report(source, AsciiRenderOptions::ascii(), 80);
        assert!(plain.text.is_ascii());
        for mode in [
            AsciiColorMode::Ansi16,
            AsciiColorMode::Ansi256,
            AsciiColorMode::TrueColor,
            AsciiColorMode::Html,
        ] {
            let styled = report_with(
                &parsed,
                AsciiRenderOptions::ascii().with_color_mode(mode),
                AsciiViewportPolicy::with_max_width(80),
                &OperationControl::new(),
                AsciiResourcePolicy::default(),
            )
            .unwrap();
            assert_eq!(styled.emitted_extent, plain.emitted_extent, "{source}");
            assert!(
                styled.text.contains(if mode == AsciiColorMode::Html {
                    "<span"
                } else {
                    "\x1b["
                }),
                "{source}"
            );
        }
        let narrow = report(source, AsciiRenderOptions::unicode(), 10);
        assert_eq!(narrow.outcome, AsciiOutputOutcome::Fallback, "{source}");
        assert!(narrow.emitted_extent.width <= 10);
        for output in [&plain, &narrow] {
            for dump in [
                "bytes=",
                "details:",
                "showData:",
                "Pie data",
                "Gantt records",
                "xDomain:",
                "values: [",
            ] {
                assert!(!output.text.contains(dump), "{}", output.text);
            }
        }
    }
}
#[test]
fn ascii_and_cjk_labels_reflow_at_cell_boundaries() {
    for source in CHARTS {
        let source = source
            .replace("Web", "网络")
            .replace("Plan", "计划")
            .replace("Jan", "一月")
            .replace("Alpha", "甲组")
            .replace("Speed", r#"Speed["速度"]"#)
            .replace("Platform", "平台")
            .replace("Code", "代码");
        let mut parsed = parse(&source);
        if let SemanticDiagramModel::Sankey(model) = &mut parsed.model {
            model.graph.nodes[0].id = "输入".into();
            for link in &mut model.graph.links {
                if link.source == "Input" {
                    link.source = "输入".into();
                }
            }
        }
        for width in [10, 80] {
            let render = |options| {
                report_with(
                    &parsed,
                    options,
                    AsciiViewportPolicy::with_max_width(width).overflow(OverflowPolicy::Fallback),
                    &OperationControl::new(),
                    AsciiResourcePolicy::default(),
                )
                .unwrap()
            };
            let ascii = render(AsciiRenderOptions::ascii());
            assert!(ascii.text.is_ascii(), "{}", ascii.text);
            let cjk = render(
                AsciiRenderOptions::unicode()
                    .with_terminal_width_profile(merman_ascii::TerminalWidthProfile::Cjk),
            );
            assert!(cjk.emitted_extent.width <= width, "{}", cjk.text);
        }
    }
}
#[test]
fn point_collisions_keep_both_locations() {
    let source = CHARTS[3].replace("0.65, 0.25", "0.25, 0.8");
    let result = report(&source, AsciiRenderOptions::unicode(), 60);
    for expected in ["1  Beta (0.25, 0.8)", "2  Alpha (0.25, 0.8)"] {
        assert!(result.text.contains(expected), "{}", result.text);
    }
}
#[test]
fn cyclic_flow_is_stable_and_keeps_the_return_value() {
    let source = "sankey-beta\nA,B,70\nB,A,30\n";
    let result = report(source, AsciiRenderOptions::unicode(), 80);
    assert_eq!(
        result.text,
        report(source, AsciiRenderOptions::unicode(), 80).text
    );
    assert!(result.text.contains("30"));
    assert!(result.text.contains("70"));
}
#[test]
fn tiny_tiles_have_an_indexed_value() {
    let source = CHARTS[8].replace("Tests\": 15", "Tests\": 0.01");
    let result = report(&source, AsciiRenderOptions::unicode(), 60);
    assert!(result.text.contains("1  Tests  0.01"), "{}", result.text);
}
#[test]
fn chart_resource_limits_are_terminal() {
    for source in CHARTS {
        let parsed = parse(source);
        for limit in [
            AsciiResourceLimitId::MaxLayoutWorkUnits,
            AsciiResourceLimitId::MaxOutputBytes,
            AsciiResourceLimitId::MaxGridCells,
        ] {
            let policy = AsciiResourcePolicy::default().with_limit(limit, 1).unwrap();
            let result = report_with(
                &parsed,
                AsciiRenderOptions::unicode(),
                AsciiViewportPolicy::unrestricted(),
                &OperationControl::new(),
                policy,
            );
            assert!(
                matches!(result, Err(AsciiError::ResourceLimitExceeded(_))),
                "{source} {limit:?} {result:?}"
            );
        }
    }
}
#[test]
fn mixed_sign_bars_keep_the_zero_axis_and_both_signs() {
    let result = report(CHARTS[2], AsciiRenderOptions::unicode(), 60);
    let (positive, negative) = result.text.split_once("0 ┤──").unwrap();
    assert!(positive.contains('█'));
    assert!(negative.lines().nth(1).unwrap().contains('█'));
}
#[test]
fn radar_ties_and_custom_negative_scale() {
    let mut parsed = parse(CHARTS[4]);
    let SemanticDiagramModel::Radar(model) = &mut parsed.model else {
        panic!("expected Radar model");
    };
    model.options.min = -5.0;
    model.options.max = Some(10.0);
    model.curves[0].entries = vec![-4.0, 0.0, 6.0];
    model.curves[1].entries = vec![6.0, 0.0, -4.0];
    let result = report_with(
        &parsed,
        AsciiRenderOptions::ascii(),
        AsciiViewportPolicy::with_max_width(80),
        &OperationControl::new(),
        AsciiResourcePolicy::default(),
    )
    .unwrap();
    assert_eq!(result.text.matches("-4").count(), 2, "{}", result.text);
    let zero = result
        .text
        .lines()
        .find(|row| row.starts_with("Cost"))
        .unwrap();
    assert_eq!(zero.matches('0').count(), 2);
    assert!(!zero.contains('#'));
}
