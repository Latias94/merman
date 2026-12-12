use merman_analysis::{
    AnalysisOptions, AnalysisRuleConfig, AnalysisRuleProfile, Analyzer, DiagnosticSeverity,
    FenceTextIndexSource, SourceDescriptor, analyze_document, source_descriptor_for_markdown_path,
};
use serde_json::{Value, json};

const BASELINE_COMMIT: &str = "0be1a409286f044f40954aec686bd316ff78cb16";
// This fixture was emitted by the public diagnostics APIs at BASELINE_COMMIT before U1 replaced
// the retained evidence path. It intentionally excludes facts because their approved schema-2
// break is characterized separately below. Never regenerate this oracle from the current code.
const ORACLE: &str = include_str!("fixtures/pre_generation_analysis_oracle.json");

struct CaseSpec {
    name: &'static str,
    source: &'static str,
    document: bool,
}

const CASES: &[CaseSpec] = &[
    CaseSpec {
        name: "recommended_flowchart_fix",
        source: "flowchart\nA[Hello] --> B[World]\n",
        document: false,
    },
    CaseSpec {
        name: "recovered_flowchart_default",
        source: "flowchart TD\nA[unterminated\n",
        document: false,
    },
    CaseSpec {
        name: "recovered_flowchart_warning_override",
        source: "flowchart TD\nA[unterminated\n",
        document: false,
    },
    CaseSpec {
        name: "markdown_recovered_editor_facts",
        source: concat!(
            "before\n",
            "```mermaid\n",
            "cynefin-beta\n",
            "  complex\n",
            "  complicated\n",
            "  complicated --> complicated : \"Self-loop\"\n",
            "```\n",
            "after\n",
        ),
        document: true,
    },
];

fn analyzer_for(case_name: &str) -> Analyzer {
    match case_name {
        "recommended_flowchart_fix" => {
            let options = AnalysisOptions::default();
            #[cfg(feature = "fixes")]
            let options = options.with_fix_generation(merman_analysis::FixGeneration::Generate);
            Analyzer::with_options(options.with_rule_config(
                AnalysisRuleConfig::default().with_profile(AnalysisRuleProfile::Recommended),
            ))
        }
        "recovered_flowchart_warning_override" => Analyzer::with_options(
            AnalysisOptions::default().with_rule_config(
                AnalysisRuleConfig::default()
                    .with_rule_severity("merman.parse.diagram_parse", DiagnosticSeverity::Warning)
                    .expect("parse rule severity override"),
            ),
        ),
        "recovered_flowchart_default" | "markdown_recovered_editor_facts" => Analyzer::new(),
        unknown => panic!("unknown compatibility oracle case {unknown}"),
    }
}

fn diagram_case(name: &str, source: &str, analyzer: &Analyzer) -> Value {
    json!({
        "name": name,
        "source": source,
        "diagnostics": analyzer.analyze(source),
    })
}

fn document_case(
    name: &str,
    source: &str,
    analyzer: &Analyzer,
    descriptor: SourceDescriptor,
) -> Value {
    json!({
        "name": name,
        "source": source,
        "diagnostics": analyze_document(source, analyzer, descriptor),
    })
}

#[test]
fn generation_refactor_preserves_independent_public_diagnostics_json() {
    let oracle: Value = serde_json::from_str(ORACLE).expect("valid compatibility oracle JSON");
    assert_eq!(oracle["oracle_version"], 1);
    assert_eq!(oracle["baseline_commit"], BASELINE_COMMIT);

    let expected_cases = oracle["cases"]
        .as_array()
        .expect("compatibility oracle cases");
    assert_eq!(
        expected_cases.len(),
        CASES.len(),
        "the baseline fixture must contain every fixed compatibility case"
    );
    let actual_cases = CASES
        .iter()
        .map(|case| {
            let analyzer = analyzer_for(case.name);
            if case.document {
                document_case(
                    case.name,
                    case.source,
                    &analyzer,
                    source_descriptor_for_markdown_path(Some("compatibility-oracle.md")),
                )
            } else {
                diagram_case(case.name, case.source, &analyzer)
            }
        })
        .collect::<Vec<_>>();

    let mut actual_cases = actual_cases;
    // Diagnostic context enrichment intentionally adds actionable `help` hints to parse errors
    // (for example, missing closing brackets) while keeping the historical baseline JSON frozen.
    for case in &mut actual_cases {
        let name = case["name"].as_str().unwrap_or_default().to_owned();
        if matches!(
            name.as_str(),
            "recovered_flowchart_default" | "recovered_flowchart_warning_override"
        ) {
            let diag = &mut case["diagnostics"]["diagnostics"][0];
            assert_eq!(
                diag["help"].as_str(),
                Some("Add a matching `]` to close this `[`."),
                "expected bracket-closing help on {name}"
            );
            diag["help"] = Value::Null;
        }
    }

    let expected_cases = expected_cases.clone();
    #[cfg(not(feature = "fixes"))]
    let expected_cases = expected_cases
        .into_iter()
        .map(|mut case| {
            // The historical fixture preserves full-product fixes; this isolated product cannot
            // generate them. Keep every diagnostic field and the checked-in oracle unchanged.
            for diagnostic in case["diagnostics"]["diagnostics"].as_array_mut().unwrap() {
                diagnostic.as_object_mut().unwrap().remove("fixes");
            }
            case
        })
        .collect::<Vec<_>>();
    assert_eq!(actual_cases, expected_cases);
}

#[test]
fn facts_schema2_keeps_generic_parser_semantics_without_flowchart_graph() {
    let facts = Analyzer::new().analyze_facts("flowchart TD\nA-->B\n");
    assert_eq!(facts.version, 3);

    let diagram = &facts.diagrams[0];
    assert_eq!(
        diagram.syntax.fact_source,
        FenceTextIndexSource::ParserComplete
    );
    assert!(diagram.syntax.node_ids.iter().any(|id| id == "A"));
    assert!(diagram.syntax.node_ids.iter().any(|id| id == "B"));
    let value = serde_json::to_value(facts).expect("facts should serialize");
    assert!(value["diagrams"][0]["syntax"].get("flowchart").is_none());
}
