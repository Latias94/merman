#![cfg(feature = "parity-svg")]
#![cfg(feature = "native-fonts")]

use merman::svg::export::{NativeFontContext, NativeFontOptions};
use merman::svg::{
    SvgPipeline, TextMeasurementOperation, TextMeasurementPhase, TextMeasurementSource,
};
use merman::{
    OperationControl, RenderOutput, RenderRequest, Renderer, SvgEnvironment, SvgOutput, SvgRequest,
};

fn font_context() -> NativeFontContext {
    let fonts =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../merman-export/tests/fonts");
    NativeFontOptions::default()
        .with_font_file(fonts.join("Cousine-Regular.ttf"))
        .with_font_file(fonts.join("Cousine-Bold.ttf"))
        .with_font_file(fonts.join("Cousine-Italic.ttf"))
        .load(&OperationControl::new())
        .expect("the checked-in explicit font set loads")
}

#[cfg(feature = "diagram-er")]
mod er_native_regressions {
    use super::*;
    use merman::svg::export::NativeFontLimits;
    use std::fmt::Write as _;

    fn tables(count: usize) -> String {
        let mut source = String::from("erDiagram\n");
        for i in 0..count {
            writeln!(
                source,
                "  T{i} {{\n    text name_{i}\n    integer size_{i}\n  }}"
            )
            .unwrap();
        }
        source
    }

    fn request(context: NativeFontContext) -> SvgRequest {
        SvgRequest {
            environment: SvgEnvironment::deterministic()
                .with_native_font_context(context)
                .unwrap(),
            ..Default::default()
        }
        .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity)
    }

    fn single_font_context() -> NativeFontContext {
        NativeFontOptions::default()
            .with_font_file(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../merman-export/tests/fonts/Cousine-Regular.ttf"),
            )
            .load(&OperationControl::new())
            .unwrap()
    }

    #[cfg(feature = "layout-grid")]
    #[test]
    fn er_native_grid_label_admission_respects_the_host_layout_policy() {
        use merman::RenderError;
        use merman::svg::{RenderCapability, RenderCapabilityPolicy};

        let source = "\
---
config:
  layout: grid
  htmlLabels: true
---
erDiagram
A ||--|| B : \"<span style='letter-spacing:20px'>AAAA</span>\"
";
        let renderer = Renderer::new();
        let request = request(single_font_context());
        let denied = SvgRequest {
            environment: request.environment.clone().with_capability_policy(
                RenderCapabilityPolicy::unrestricted().with_denied(RenderCapability::LayoutGrid),
            ),
            ..request.clone()
        }
        .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity);
        let plan = renderer
            .render(RenderRequest::svg_plan(
                source,
                OperationControl::new(),
                denied.clone(),
            ))
            .unwrap();
        let RenderOutput::SvgPlan(Some(plan)) = plan else {
            panic!("expected a capability plan");
        };
        assert_eq!(plan.missing_capabilities(), [RenderCapability::LayoutGrid]);
        assert!(matches!(
            renderer.render(RenderRequest::svg(source, OperationControl::new(), denied)),
            Err(RenderError::Svg(
                merman::svg::RenderError::MissingCapability {
                    capability: RenderCapability::LayoutGrid,
                    ..
                }
            ))
        ));
        let error = renderer
            .render(RenderRequest::svg(source, OperationControl::new(), request))
            .unwrap_err();
        assert!(matches!(error, RenderError::NativeFont(_)));
        assert!(error.to_string().contains("letter-spacing"));
    }

    #[test]
    fn er_native_rejects_retained_relationship_geometry_before_measurement() {
        let request = request(single_font_context());
        for (style, property) in [
            ("letter-spacing:20px", "letter-spacing"),
            ("letter-spacing:/* value */20px", "letter-spacing"),
            (
                r"/* leading */LETTER\2d SPACING/* property */:/* value */20px !important;",
                "letter-spacing",
            ),
            ("all:initial", "all"),
            ("all:inherit", "all"),
            ("all:unset", "all"),
            ("font-size:64px;all:inherit", "all"),
            ("font-size:64px;all:unset", "all"),
        ] {
            let source = format!(
                "---\nconfig: {{\"layout\":\"swimlane\",\"htmlLabels\":true}}\n---\nerDiagram\nA ||--|| B : \"<span style='{style}'>AAAA</span>\"\n"
            );
            let error = Renderer::new()
                .render(RenderRequest::svg(
                    &source,
                    OperationControl::new(),
                    request.clone(),
                ))
                .expect_err("retained relationship geometry is not natively measured");
            assert!(
                error
                    .to_string()
                    .contains(&format!("inline HTML text geometry style `{property}`")),
                "{style}: {error}"
            );
            render(&source, None);
        }
    }

    #[test]
    fn er_native_admits_svg_relationships_and_removed_inline_styles() {
        let context = single_font_context();
        let renderer = Renderer::new();
        let with_policy = Renderer::new().with_presentation_engine(
            merman::MermaidEngine::new().with_site_config(
                merman::SourcePresentationConfig::from_value(
                    serde_json::json!({"dompurifyConfig": {"FORBID_ATTR": ["style"]}}),
                ),
            ),
        );
        for (renderer, html_labels) in [(&renderer, false), (&with_policy, true)] {
            for style in [
                "letter-spacing:20px",
                "all:initial",
                "font-size:64px;all:inherit",
                "font-size:64px;all:unset",
            ] {
                let source = format!(
                    "---\nconfig: {{\"layout\":\"swimlane\",\"htmlLabels\":{html_labels}}}\n---\nerDiagram\nA ||--|| B : \"<span style='{style}'>AAAA</span>\"\n"
                );
                let output = render_with_pipeline(renderer, &source, Some(context.clone()), None);
                assert_native_without_fallback(&output, "er");
            }
        }
    }

    #[test]
    fn er_native_default_budget_renders_500_tables() {
        let output = render(&tables(500), Some(single_font_context()));
        assert!(output.svg().contains("entity-T499-499"));
        assert_native_without_fallback(&output, "er");
    }

    #[test]
    fn er_native_independent_renders_do_not_accumulate_measurements() {
        let context = NativeFontOptions::default()
            .with_font_file(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../merman-export/tests/fonts/Cousine-Regular.ttf"),
            )
            .with_limits(NativeFontLimits {
                max_cache_entries: 0,
                max_measurements: 256,
                ..Default::default()
            })
            .load(&OperationControl::new())
            .unwrap();
        let request = request(context.clone());
        let renderer = Renderer::new();
        for _ in 0..10 {
            let output = renderer.render(RenderRequest::svg(
                &tables(3),
                OperationControl::new(),
                request.clone(),
            ));
            assert!(output.is_ok(), "independent render failed: {output:?}");
        }
        assert!(context.check().is_ok());
    }

    #[test]
    fn er_native_failed_render_does_not_poison_font_assets() {
        let context = NativeFontOptions::default()
            .with_font_file(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../merman-export/tests/fonts/Cousine-Regular.ttf"),
            )
            .with_limits(NativeFontLimits {
                max_measurements: 64,
                ..Default::default()
            })
            .load(&OperationControl::new())
            .unwrap();
        let request = request(context.clone());
        let renderer = Renderer::new();
        let error = renderer
            .render(RenderRequest::svg(
                &tables(340),
                OperationControl::new(),
                request.clone(),
            ))
            .unwrap_err();
        let merman::RenderError::ResourceLimitExceeded(limit) = error else {
            panic!("expected a structured native font limit, got {error}");
        };
        let message = limit.to_string();
        assert!(
            message.contains("NativeFontLimits::max_measurements"),
            "{message}"
        );
        assert!(
            message.contains("NativeFontOptions::with_limits"),
            "{message}"
        );
        assert!(
            message.contains("resource profiles do not change"),
            "{message}"
        );
        assert_eq!(limit.id, "native_font_measurements");
        assert_eq!(limit.actual, 65);
        assert_eq!(limit.maximum, 64);
        assert_eq!(limit.cause, merman::ResourceLimitCause::Ceiling);
        assert!(
            context.check().is_ok(),
            "render failure mutated shared font assets"
        );
        renderer
            .render(RenderRequest::svg(
                "erDiagram\nSMALL\n",
                OperationControl::new(),
                request,
            ))
            .expect("a fresh operation can render with the same font assets");
    }
}

fn render(source: &str, context: Option<NativeFontContext>) -> SvgOutput {
    render_with_pipeline(&Renderer::new(), source, context, None)
}

fn render_with_pipeline(
    renderer: &Renderer,
    source: &str,
    context: Option<NativeFontContext>,
    pipeline: Option<SvgPipeline>,
) -> SvgOutput {
    let environment = match context {
        Some(context) => SvgEnvironment::deterministic()
            .with_native_font_context(context)
            .expect("native font environment"),
        None => SvgEnvironment::deterministic(),
    };
    match renderer
        .render(RenderRequest::svg(
            source,
            OperationControl::new(),
            SvgRequest {
                environment,
                pipeline,
                ..Default::default()
            }
            .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity),
        ))
        .unwrap_or_else(|error| panic!("render failed for {source:?}: {error}"))
    {
        RenderOutput::Svg(Some(output)) => output,
        other => panic!("expected a rendered diagram, got {other:?}"),
    }
}

fn assert_native_without_fallback(output: &SvgOutput, family: &str) {
    let entries = output.evidence().measurement().entries();
    assert!(!entries.is_empty(), "{family} must measure non-title text");
    assert!(
        entries
            .iter()
            .any(|entry| entry.provenance().operation != TextMeasurementOperation::TitleBBoxX),
        "{family} must use native measurement outside diagram titles: {entries:?}"
    );
    for entry in entries {
        assert_eq!(
            entry.provenance().source,
            TextMeasurementSource::Host,
            "{family}: {entry:?}"
        );
        assert_eq!(
            entry.provenance().fallback_reason,
            None,
            "{family}: {entry:?}"
        );
    }
}

fn layout(source: &str, context: Option<NativeFontContext>) -> serde_json::Value {
    let environment = match context {
        Some(context) => SvgEnvironment::deterministic()
            .with_native_font_context(context)
            .expect("native font environment"),
        None => SvgEnvironment::deterministic(),
    };
    match Renderer::new()
        .render(RenderRequest::layout_json(
            source,
            OperationControl::new(),
            SvgRequest {
                environment,
                ..Default::default()
            }
            .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity),
        ))
        .expect("layout inspection succeeds")
    {
        RenderOutput::LayoutJson(Some(output)) => output.layout()["layout"].clone(),
        other => panic!("expected layout JSON, got {other:?}"),
    }
}

#[test]
fn explicit_font_metrics_change_text_driven_geometry_beyond_titles() {
    let cases: &[(&str, &str)] = &[
        #[cfg(feature = "diagram-flowchart")]
        (
            "flowchart",
            "flowchart LR\nA[WWWWWWWWWWWWWWWWWWWWWWWW] -->|WWWWWWWWWWWW| B[Destination]\n",
        ),
        #[cfg(feature = "diagram-class")]
        (
            "class",
            "classDiagram\nclass WWWWWWWWWWWWWWWWWWWWWWWW {\n+String WWWWWWWWWWWWWWWW\n}\n",
        ),
        #[cfg(feature = "diagram-er")]
        (
            "er",
            "erDiagram\nWWWWWWWWWWWWWWWWWWWWWWWW ||--o{ ORDER : WWWWWWWWWWWWWWWW\n",
        ),
        #[cfg(feature = "diagram-sequence")]
        (
            "sequence",
            "sequenceDiagram\nparticipant WWWWWWWWWWWWWWWWWWWWWWWW\nparticipant Compiler\nWWWWWWWWWWWWWWWWWWWWWWWW->>Compiler: WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW\n",
        ),
    ];
    let context = font_context();
    for (family, source) in cases {
        assert_ne!(
            layout(source, None),
            layout(source, Some(context.clone())),
            "{family} geometry must depend on the explicit font, not estimated glyph widths"
        );
    }
}

#[cfg(feature = "diagram-timeline")]
#[test]
fn timeline_wrap_probes_use_native_computed_length() {
    let output = render(
        "timeline\nsection Preparation\n2024 : A long event label containing several words that must be measured before wrapping\n",
        Some(font_context()),
    );
    assert_native_without_fallback(&output, "timeline");
    assert!(
        output
            .evidence()
            .measurement()
            .entries()
            .iter()
            .any(|entry| {
                let provenance = entry.provenance();
                provenance.operation == TextMeasurementOperation::ComputedLength
                    && provenance.phase == TextMeasurementPhase::ComputedLength
            }),
        "timeline must use the routed computed-length phase"
    );
}

#[cfg(all(feature = "diagram-architecture", feature = "layout-cytoscape"))]
#[test]
fn architecture_uses_native_canvas_advances() {
    let output = render(
        "---\nconfig:\n  layout: cose-bilkent\n---\narchitecture-beta\nservice worker [Worker service with a long label]\n",
        Some(font_context()),
    );
    assert_native_without_fallback(&output, "architecture");
    assert!(
        output
            .evidence()
            .measurement()
            .entries()
            .iter()
            .any(|entry| {
                let provenance = entry.provenance();
                provenance.operation == TextMeasurementOperation::CanvasMeasureTextWidth
                    && provenance.phase == TextMeasurementPhase::Layout
            }),
        "architecture must use native Canvas-compatible advances"
    );
}

#[cfg(feature = "diagram-info")]
#[test]
fn info_native_viewport_measurement_preserves_default_geometry() {
    let output = render("info", Some(font_context()));
    assert_native_without_fallback(&output, "info");
    let entries = output.evidence().measurement().entries();
    assert_eq!(
        entries.len(),
        2,
        "Info measures only the version text bounds"
    );
    for operation in [
        TextMeasurementOperation::BBoxX,
        TextMeasurementOperation::RawBBoxHeight,
    ] {
        let entry = entries
            .iter()
            .find(|entry| entry.provenance().operation == operation)
            .expect("Info viewport records each version text bound");
        assert_eq!(entry.provenance().phase, TextMeasurementPhase::SvgBBox);
        assert_eq!(entry.count(), 1);
    }
    let document = roxmltree::Document::parse(output.svg()).expect("valid info SVG");
    assert_eq!(document.root_element().attribute("viewBox"), None);
    let native_layout = layout("info", Some(font_context()));
    assert_eq!(native_layout, layout("info", None));
    assert_eq!(
        native_layout["InfoDiagram"]["bounds"],
        serde_json::json!({
            "min_x": 0.0,
            "min_y": 0.0,
            "max_x": 400.0,
            "max_y": 100.0,
        })
    );
}

#[test]
fn legend_consumers_use_native_client_rect_widths() {
    let cases: &[(&str, &str)] = &[
        #[cfg(feature = "diagram-pie")]
        (
            "pie",
            "pie\n\"Completed tasks\": 40\n\"Pending tasks\": 60\n",
        ),
        #[cfg(feature = "diagram-journey")]
        (
            "journey",
            "journey\nsection Preparation\nCompile source: 5: Developer with a long name\n",
        ),
    ];
    let context = font_context();
    for (family, source) in cases {
        let output = render(source, Some(context.clone()));
        assert_native_without_fallback(&output, family);
        assert!(
            output
                .evidence()
                .measurement()
                .entries()
                .iter()
                .any(|entry| {
                    entry.provenance().operation
                        == TextMeasurementOperation::BoundingClientRectWidth
                }),
            "{family} legend must use native client-rect widths"
        );
    }
}

#[cfg(feature = "diagram-treemap")]
#[test]
fn treemap_emission_uses_native_computed_length_for_fit_decisions() {
    let output = render(
        "treemap\n\"Root\"\n \"Completed tasks with a long descriptive label\": 40\n \"Pending tasks\": 60\n",
        Some(font_context()),
    );
    assert_native_without_fallback(&output, "treemap");
    assert!(
        output
            .evidence()
            .measurement()
            .entries()
            .iter()
            .any(|entry| {
                let provenance = entry.provenance();
                provenance.operation == TextMeasurementOperation::ComputedLength
                    && provenance.phase == TextMeasurementPhase::ComputedLength
            }),
        "treemap text-fit decisions must use native advances during emission"
    );
}

#[test]
#[cfg(feature = "diagram-treemap")]
fn treemap_native_admission_ignores_unused_classes_but_rejects_selected_styles() {
    let context = font_context();
    for (style, property) in [
        ("letter-spacing:4px", "letter-spacing"),
        (
            "font-size:2rem",
            "font-size (rem requires a document-root font size)",
        ),
    ] {
        let prefix = "---\nconfig:\n  themeVariables:\n    fontFamily: Cousine\n---\n";
        let source = format!("{prefix}treemap\nclassDef unused {style};\n\"Leaf\": 42\n");
        let control = render(
            &format!("{prefix}treemap\n\"Leaf\": 42\n"),
            Some(context.clone()),
        );
        let output = render(&source, Some(context.clone()));
        assert_native_without_fallback(&output, "treemap");
        assert_eq!(output.svg(), control.svg(), "unused {style}");

        let selected = source.replace("\"Leaf\": 42", "\"Leaf\": 42:::unused");
        let error = Renderer::new()
            .render(RenderRequest::svg(
                &selected,
                OperationControl::new(),
                SvgRequest {
                    environment: SvgEnvironment::deterministic()
                        .with_native_font_context(context.clone())
                        .unwrap(),
                    ..Default::default()
                }
                .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity),
            ))
            .expect_err("selected unsupported Treemap text styles must still be rejected");
        assert!(
            error
                .to_string()
                .contains(&format!("text geometry style `{property}`")),
            "{style}: {error}",
        );
    }
}

#[test]
fn every_compiled_text_driven_family_uses_native_measurement_without_titles() {
    let cases: &[(&str, &str)] = &[
        #[cfg(feature = "diagram-agentflow")]
        (
            "agentflow",
            "agentflow-beta TB\nflow support[\"Support\"]\n input[\"Question\"]@{ shape: input }\n task[\"Resolve\"]@{ shape: task }\n input --> task\nend\n",
        ),
        #[cfg(all(feature = "diagram-architecture", feature = "layout-cytoscape"))]
        (
            "architecture",
            "architecture-beta\nservice worker [Worker]\n",
        ),
        #[cfg(feature = "diagram-block")]
        (
            "block",
            "block-beta\ncolumns 2\nA[\"First block\"] B[\"Second block\"]\n",
        ),
        #[cfg(feature = "diagram-c4")]
        (
            "c4",
            "C4Context\nPerson(customer, \"Customer\", \"A customer\")\nSystem(bank, \"Banking System\", \"Does banking\")\nRel(customer, bank, \"Uses\")\n",
        ),
        #[cfg(feature = "diagram-class")]
        (
            "class",
            "classDiagram\nclass Animal {\n+String name\n+eat()\n}\nclass Dog\nAnimal <|-- Dog\n",
        ),
        #[cfg(feature = "diagram-cynefin")]
        (
            "cynefin",
            "cynefin-beta\nclear\n \"Runbook\"\ncomplex\n \"Retrospective\"\nclear --> complex : \"Probe\"\n",
        ),
        #[cfg(feature = "diagram-er")]
        (
            "er",
            "erDiagram\nCUSTOMER ||--o{ ORDER : places\nCUSTOMER {\nstring name\n}\n",
        ),
        #[cfg(feature = "diagram-event-modeling")]
        (
            "eventmodeling",
            "eventmodeling\ntf 01 ui Shop.Cart\ntf 02 cmd Ordering.AddItem ->> 01 { sku: \"SKU-1\" }\n",
        ),
        #[cfg(feature = "diagram-flowchart")]
        (
            "flowchart",
            "flowchart LR\nA[Start process] -->|Continue work| B[Finish process]\n",
        ),
        #[cfg(feature = "diagram-gantt")]
        (
            "gantt",
            "gantt\ndateFormat YYYY-MM-DD\nsection Preparation\nCompile source :a1, 2024-01-01, 1d\n",
        ),
        #[cfg(feature = "diagram-git-graph")]
        (
            "gitgraph",
            "gitGraph:\ncommit id: \"Initial change\"\nbranch feature\ncheckout feature\ncommit id: \"Feature change\"\n",
        ),
        #[cfg(feature = "diagram-ishikawa")]
        (
            "ishikawa",
            "ishikawa-beta\nBlurry Photo\n Process\n  Out of focus\n User\n  Wrong position\n",
        ),
        #[cfg(feature = "diagram-journey")]
        (
            "journey",
            "journey\nsection Preparation\nCompile source: 5: Developer\n",
        ),
        #[cfg(feature = "diagram-kanban")]
        ("kanban", "kanban\n todo[Todo]\n  task[Compile source]\n"),
        #[cfg(all(feature = "diagram-mindmap", feature = "layout-cytoscape"))]
        ("mindmap", "mindmap\n Root\n  First child\n  Second child\n"),
        #[cfg(feature = "diagram-pie")]
        (
            "pie",
            "pie\n\"Completed tasks\": 40\n\"Pending tasks\": 60\n",
        ),
        #[cfg(feature = "diagram-railroad")]
        (
            "railroad",
            "railroad-beta\nrule = sequence(terminal(\"hello\"), nonterminal(\"other\")) ;\nother = terminal(\"world\") ;\n",
        ),
        #[cfg(feature = "diagram-requirement")]
        (
            "requirement",
            "requirementDiagram\nrequirement req1 {\nid: 1\ntext: User login\nrisk: high\nverifymethod: analysis\n}\n",
        ),
        #[cfg(feature = "diagram-sankey")]
        ("sankey", "sankey-beta\nSource,Destination,10\n"),
        #[cfg(feature = "diagram-sequence")]
        (
            "sequence",
            "sequenceDiagram\nparticipant Developer\nparticipant Compiler\nDeveloper->>Compiler: Compile source\nCompiler-->>Developer: Build finished\n",
        ),
        #[cfg(feature = "diagram-state")]
        (
            "state",
            "stateDiagram-v2\n[*] --> Idle\nIdle --> Active: start process\nActive --> Idle: stop process\n",
        ),
        #[cfg(feature = "diagram-swimlane")]
        (
            "swimlane",
            "swimlane-beta LR\nA[Start process] --> B[Finish process]\n",
        ),
        #[cfg(feature = "diagram-timeline")]
        (
            "timeline",
            "timeline\nsection Preparation\n2024 : First release\n2025 : Second release\n",
        ),
        #[cfg(feature = "diagram-tree-view")]
        (
            "treeview",
            "treeView-beta\nsrc/\n index.js\n App.tsx\npackage.json\n",
        ),
        #[cfg(feature = "diagram-treemap")]
        (
            "treemap",
            "treemap\n\"Root\"\n \"Completed tasks\": 40\n \"Pending tasks\": 60\n",
        ),
        #[cfg(feature = "diagram-usecase")]
        (
            "usecase",
            "usecase-beta\nactor Customer(\"Customer\")\nsystemBoundary \"Order system\"\n Checkout(\"Place order\")\nend\nCustomer --> Checkout\n",
        ),
        #[cfg(feature = "diagram-wardley")]
        (
            "wardley",
            "wardley-beta\nsize [1100, 800]\nanchor Business [0.95, 0.63]\ncomponent Cup of Tea [0.79, 0.61]\nBusiness -> Cup of Tea\nannotations [1, 0]\nannotation 1,[0.57, 0.16] \"Alternative approaches in research\"\n",
        ),
        #[cfg(feature = "diagram-xychart")]
        (
            "xychart",
            "xychart-beta\nx-axis [Jan, Feb, Mar]\ny-axis \"Revenue\" 0 --> 100\nbar [20, 40, 80]\n",
        ),
        #[cfg(feature = "diagram-zenuml")]
        ("zenuml", "zenuml\nAlice->Bob: Hello\nBob-->Alice: Reply\n"),
    ];
    let context = font_context();
    for (family, source) in cases {
        let output = render(source, Some(context.clone()));
        assert_native_without_fallback(&output, family);
    }
}

#[test]
fn fixed_geometry_families_do_not_invent_body_measurement() {
    let cases: &[(&str, &str)] = &[
        #[cfg(feature = "diagram-packet")]
        ("packet", "packet-beta\n0-7: \"DATA\"\n8-15: \"TYPE\"\n"),
        #[cfg(feature = "diagram-quadrant-chart")]
        (
            "quadrantchart",
            "quadrantChart\nx-axis Low --> High\ny-axis Low --> High\nquadrant-1 Advance\nquadrant-2 Evaluate\nquadrant-3 Reconsider\nquadrant-4 Improve\nTask A: [0.3, 0.6]\n",
        ),
        #[cfg(feature = "diagram-radar")]
        (
            "radar",
            "radar-beta\naxis Quality,Delivery,Support\ncurve score{1,2,3}\n",
        ),
        #[cfg(feature = "diagram-venn")]
        (
            "venn",
            "venn-beta\nset A[\"Core\"]:20\nset B[\"Editor\"]:14\nunion A,B[\"Shared\"]:4\n",
        ),
    ];
    let context = font_context();
    for (family, source) in cases {
        let output = render(source, Some(context.clone()));
        assert!(
            output.evidence().measurement().entries().is_empty(),
            "{family} uses source-defined fixed geometry"
        );
    }
}

#[cfg(feature = "diagram-mindmap")]
#[test]
fn mindmap_icon_label_viewports_contain_the_selected_font_glyphs() {
    let context = font_context();
    let source = "---\nconfig:\n  fontFamily: Cousine\n---\nmindmap\nroot\n  child[Square]\n    plain\n    with icon\n    ::icon(mdi mdi-fire)\n";
    let mut request = SvgRequest {
        environment: SvgEnvironment::deterministic()
            .with_native_font_context(context.clone())
            .unwrap(),
        pipeline: Some(merman::svg::SvgPipeline::resvg_safe()),
        ..Default::default()
    }
    .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity);
    request.options.diagram_id = Some("mindmap-font-bounds".to_owned());
    let RenderOutput::Svg(Some(output)) = Renderer::new()
        .render(RenderRequest::svg(source, OperationControl::new(), request))
        .expect("Mindmap renders with explicit fonts")
    else {
        panic!("expected Mindmap SVG");
    };
    assert_native_without_fallback(&output, "mindmap");
    let document = roxmltree::Document::parse(output.svg()).unwrap();
    for label in ["root", "Square", "plain", "with icon"] {
        let text = document
            .descendants()
            .find(|node| node.has_tag_name("text") && node.text() == Some(label))
            .unwrap_or_else(|| panic!("missing complete label {label:?}"));
        let viewport = text
            .ancestors()
            .find(|node| node.has_tag_name("svg"))
            .expect("fallback retains its source label viewport");
        let width: f64 = viewport.attribute("width").unwrap().parse().unwrap();
        let height: f64 = viewport.attribute("height").unwrap().parse().unwrap();
        assert!(
            viewport
                .attribute("style")
                .unwrap()
                .contains("overflow:hidden")
        );
        // Shape the emitted text independently, before its viewport can conceal clipped glyphs.
        let mut probe = output.svg()[text.range()].to_owned();
        probe.insert_str("<text".len(), " id=\"mindmap-font-probe\"");
        let probe = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="512" height="512">{probe}</svg>"#
        );
        let mut options = usvg::Options::default();
        let font_resolver = context.apply_to_usvg_options(&mut options);
        let resolvers = usvg::Resolvers {
            font: font_resolver.as_ref(),
            ..Default::default()
        };
        let tree = usvg::Tree::from_str(&probe, &options, &resolvers).unwrap();
        let bounds = tree
            .node_by_id("mindmap-font-probe")
            .expect("selected font must actually paint the label")
            .abs_bounding_box()
            .expect("the painted label must have canvas bounds");
        assert!(
            bounds.x() >= -0.01
                && bounds.y() >= -0.01
                && f64::from(bounds.right()) <= width + 0.01
                && f64::from(bounds.bottom()) <= height + 0.01,
            "{label:?}: drawn glyphs {bounds:?} must fit label viewport {width}x{height}"
        );
    }
}

#[cfg(feature = "parity-svg")]
#[test]
fn rich_text_fallback_shapes_selected_faces_without_svg_only_style_interference() {
    let context = font_context();
    let source = r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="60"><style>tspan { font-size:64px; opacity:0; stroke:red; }</style><foreignObject width="400" height="60"><div xmlns="http://www.w3.org/1999/xhtml" style="font-family:Cousine;font-size:16px">Alpha <b>Beta</b> <i>Gamma</i></div></foreignObject></svg>"#;
    let fallback = merman::svg::foreign_object_label_fallback_svg_text(
        source,
        &merman::svg::DeterministicTextMeasurer::default(),
    );
    let mut options = usvg::Options::default();
    let font_resolver = context.apply_to_usvg_options(&mut options);
    let resolvers = usvg::Resolvers {
        font: font_resolver.as_ref(),
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(&fallback, &options, &resolvers).expect("fallback SVG parses");
    fn font_post_script_name(tree: &usvg::Tree, key: usvg::FontKey) -> String {
        let data = tree.font(key).expect("used font data");
        let mut db = usvg::fontdb::Database::new();
        db.load_font_source(usvg::fontdb::Source::Binary(data.data.clone()));
        db.faces()
            .find(|face| face.index == data.index)
            .expect("used font face")
            .post_script_name
            .clone()
    }
    fn inspect(
        group: &usvg::Group,
        faces: &mut std::collections::BTreeSet<String>,
        tree: &usvg::Tree,
    ) {
        for node in group.children() {
            match node {
                usvg::Node::Group(group) => inspect(group, faces, tree),
                usvg::Node::Text(text) => {
                    assert!(
                        !text.flattened().children().is_empty(),
                        "text must remain visible"
                    );
                    for chunk in text.chunks() {
                        for span in chunk.spans() {
                            assert_eq!(span.font_size().get(), 16.0);
                        }
                    }
                    for span in text.layouted() {
                        for glyph in &span.positioned_glyphs {
                            faces.insert(font_post_script_name(tree, glyph.font));
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let mut faces = std::collections::BTreeSet::new();
    inspect(tree.root(), &mut faces, &tree);
    assert_eq!(
        faces,
        ["Cousine-Regular", "Cousine-Bold", "Cousine-Italic"]
            .map(str::to_owned)
            .into_iter()
            .collect(),
        "the actual backend must shape each retained HTML emphasis face"
    );
}

#[test]
#[cfg(any(
    feature = "diagram-class",
    feature = "diagram-state",
    feature = "diagram-er"
))]
fn standalone_svg_label_ink_fits_the_visible_viewport_with_matching_faces() {
    fn shaped_text<'a>(group: &'a usvg::Group, label: &str) -> Option<&'a usvg::Text> {
        group.children().iter().find_map(|node| match node {
            usvg::Node::Group(group) => shaped_text(group, label),
            usvg::Node::Text(text) if text.chunks().iter().any(|chunk| chunk.text() == label) => {
                Some(text.as_ref())
            }
            _ => None,
        })
    }

    let context = font_context();
    // The standalone consumer also has its own sans-serif substitute. A web CSS alias
    // missing from its font database could select that face even with Cousine loaded.
    let paint = usvg::Options::default();
    let mut fontdb = usvg::fontdb::Database::new();
    let fonts =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../merman-export/tests/fonts");
    for file in [
        "MermanSymbolicTest.ttf",
        "Cousine-Regular.ttf",
        "Cousine-Bold.ttf",
    ] {
        fontdb.load_font_file(fonts.join(file)).unwrap();
    }
    fontdb.set_sans_serif_family("Merman Symbolic Test");
    let paint_font_resolver = usvg::FontdbResolver::new(move || fontdb);
    let paint_resolvers = usvg::Resolvers {
        font: &paint_font_resolver,
        ..Default::default()
    };
    let cases: &[(&str, &[&str])] = &[
        #[cfg(feature = "diagram-class")]
        (
            "classDiagram\nclass Animal {\n+String nom\n+manger()\n}\nAnimal <|-- Vache",
            &["Animal", "Vache", "+String nom", "+manger()"],
        ),
        #[cfg(feature = "diagram-state")]
        (
            "stateDiagram-v2\nSolid --> Gas: sublimation",
            &["Solid", "Gas", "sublimation"],
        ),
        #[cfg(feature = "diagram-er")]
        (
            "erDiagram\nCUSTOMER ||--o{ ORDER : places\nCUSTOMER {\nstring name\n}",
            &["CUSTOMER", "ORDER", "name", "places"],
        ),
    ];
    for &(diagram, labels) in cases {
        let source = format!(
            "---\nconfig:\n  htmlLabels: true\n  fontFamily: 'Cousine, sans-serif'\n  themeVariables:\n    fontFamily: 'Cousine, sans-serif'\n---\n{diagram}\n"
        );
        let parity = render(&source, Some(context.clone()));
        let source_xml = roxmltree::Document::parse(parity.svg()).unwrap();
        let output = render_with_pipeline(
            &Renderer::new(),
            &source,
            Some(context.clone()),
            Some(SvgPipeline::resvg_safe()),
        );
        assert_native_without_fallback(&output, diagram);
        let measured_faces = output
            .evidence()
            .native_font_diagnostics()
            .unwrap()
            .selected_faces();
        let xml = roxmltree::Document::parse(output.svg()).unwrap();
        let tree = usvg::Tree::from_str(output.svg(), &paint, &paint_resolvers).unwrap();
        for &label in labels {
            let expected_face = match label {
                "Animal" | "Vache" => "Cousine-Bold",
                _ => "Cousine-Regular",
            };
            assert!(
                measured_faces.contains(&format!("{expected_face}#0")),
                "{label}: layout selected {measured_faces:?}"
            );
            let text = shaped_text(tree.root(), label)
                .unwrap_or_else(|| panic!("consumer did not shape {label:?}"));
            let faces: std::collections::BTreeSet<_> = text
                .layouted()
                .iter()
                .flat_map(|span| &span.positioned_glyphs)
                .map(|glyph| {
                    let data = tree.font(glyph.font).expect("used font data");
                    let mut db = usvg::fontdb::Database::new();
                    db.load_font_source(usvg::fontdb::Source::Binary(data.data.clone()));
                    db.faces()
                        .find(|face| face.index == data.index)
                        .expect("used font face")
                        .post_script_name
                        .clone()
                })
                .collect();
            assert_eq!(
                faces,
                [expected_face.to_owned()].into_iter().collect(),
                "{label}"
            );

            let viewport = xml
                .descendants()
                .find(|node| node.has_tag_name("text") && node.text() == Some(label))
                .and_then(|node| node.ancestors().find(|node| node.has_tag_name("svg")))
                .unwrap_or_else(|| panic!("missing label viewport for {label:?}"));
            assert!(
                viewport
                    .attribute("style")
                    .unwrap()
                    .contains("overflow:visible"),
                "{label}"
            );
            let original = source_xml
                .descendants()
                .find(|node| {
                    node.has_tag_name("foreignObject")
                        && node
                            .descendants()
                            .any(|child| child.is_text() && child.text() == Some(label))
                })
                .unwrap_or_else(|| panic!("missing source foreignObject for {label:?}"));
            let dimensions = |node: roxmltree::Node<'_, '_>| {
                ["width", "height"]
                    .map(|attr| node.attribute(attr).unwrap().parse::<f32>().unwrap())
            };
            let [width, height] = dimensions(viewport);
            assert_eq!(
                [width, height],
                dimensions(original),
                "{label}: source viewport dimensions"
            );
            // Flattened outlines are in the label's local viewBox.
            let ink = text.flattened().bounding_box().unwrap();
            assert!(
                ink.width() > 0.0 && ink.height() > 0.0,
                "{label}: empty ink"
            );
            assert!(
                ink.left() >= -0.01
                    && ink.top() >= -0.01
                    && ink.right() <= width + 0.01
                    && ink.bottom() <= height + 0.01,
                "{label:?} shaped with {expected_face}: ink {ink:?} exceeds the {width} x {height} label viewport"
            );
        }
    }
}
