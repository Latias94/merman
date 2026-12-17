#![cfg(all(feature = "diagram-flowchart", feature = "presentation"))]

use merman_core::presentation::SourcePresentationConfig;
use merman_core::{CompatibilityPolicy, Error, MermaidEngine, ParseOptions, SemanticParser};
use merman_model::presentation::RenderSemanticModel;
use merman_model::resources::{InputResourcePolicy, ResourceProfile};
use merman_model::semantic::SemanticDiagramModel;
use merman_model::{MermaidConfig, OperationControl};
use serde_json::json;

const FLOW: &str = "flowchart TD\nA --> B";

fn render(engine: &MermaidEngine, source: &str) -> merman_core::ParsedDiagramRender {
    engine
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap()
}

fn control(profile: ResourceProfile) -> OperationControl {
    OperationControl::new().with_input_resource_policy(InputResourcePolicy::for_profile(profile))
}

#[test]
fn frontmatter_after_directives_preserves_source_order_and_spans() {
    let source = concat!(
        "\u{feff}\r\n%% é before config\r\n",
        "%%{init: {theme: 'dark', curve: 'linear'}}%%\r\n",
        "---\r\nconfig:\r\n  theme: forest\r\n  lineHops: true\r\n---\r\n",
        "%%{init: {markdownAlwaysOn: true}}%%\r\n",
        "flowchart TD\r\nA --> B",
    );
    let engine = MermaidEngine::new();
    let parsed = engine.parse_metadata_sync(source).unwrap();
    assert_eq!(parsed.config.get_str("theme"), Some("dark"));
    assert_eq!(
        parsed.effective_config.get_str("flowchart.curve"),
        Some("linear")
    );
    assert_eq!(
        parsed.effective_config.get_bool("layered.lineHops"),
        Some(true)
    );
    assert_eq!(
        parsed.effective_config.get_bool("markdownAlwaysOn"),
        Some(true)
    );
    let semantic = SemanticParser::new().parse_diagram_sync(source).unwrap();
    assert_eq!(semantic.metadata.config, parsed.config);
    assert!(
        engine
            .with_compatibility_policy(CompatibilityPolicy::Mermaid12)
            .parse_metadata_sync(source)
            .is_err()
    );

    #[cfg(all(feature = "editor-facts", feature = "compat-json"))]
    {
        use merman_core::ParsedEditorFacts;
        use merman_model::SourceSpan;
        let snapshot = MermaidEngine::new()
            .parse_diagram_snapshot_sync(source)
            .unwrap()
            .unwrap();
        let evidence = snapshot.source_config();
        let slice = |span: SourceSpan| &source[span.start..span.end];
        assert!(slice(evidence.frontmatter().unwrap().full_span()).starts_with("---\r\nconfig:"));
        assert_eq!(
            evidence
                .directives()
                .iter()
                .map(|directive| slice(directive.full_span()))
                .collect::<Vec<_>>(),
            [
                "%%{init: {theme: 'dark', curve: 'linear'}}%%",
                "%%{init: {markdownAlwaysOn: true}}%%",
            ]
        );
        let ParsedEditorFacts::Available(facts) = snapshot.editor_facts() else {
            panic!("expected Flowchart editor facts");
        };
        assert!(facts.symbols.iter().any(|symbol| symbol.name == "A"
            && symbol.span.start == source.find("A -->").unwrap()
            && slice(symbol.span) == "A"));
    }
}

#[test]
fn empty_frontmatter_and_closing_fence_at_eof_are_recognized() {
    let engine = MermaidEngine::new();
    for newline in ["\n", "\r\n"] {
        let empty = format!("---{newline}---{newline}{FLOW}");
        assert_eq!(
            engine.parse_metadata_sync(&empty).unwrap().diagram_type,
            "flowchart-v2"
        );
        let eof = format!("---{newline}title: No body{newline}---");
        assert!(matches!(
            engine.parse_metadata_sync(&eof),
            Err(Error::DetectType(_))
        ));
        assert!(matches!(
            SemanticParser::new().parse_diagram_sync(&eof),
            Err(Error::DetectType(_))
        ));
    }
}

#[test]
fn all_c4_keywords_must_be_at_the_header() {
    let engine = MermaidEngine::new();
    let legacy = engine
        .clone()
        .with_compatibility_policy(CompatibilityPolicy::Mermaid12);
    for keyword in [
        "C4Context",
        "C4Container",
        "C4Component",
        "C4Dynamic",
        "C4Deployment",
    ] {
        assert_eq!(
            engine
                .parse_metadata_sync(&format!("  {keyword}\n"))
                .unwrap()
                .diagram_type,
            "c4"
        );
        let source = format!("flowchart TD\nA[{keyword}]");
        assert_eq!(
            engine.parse_metadata_sync(&source).unwrap().diagram_type,
            "flowchart-v2"
        );
        assert_eq!(
            SemanticParser::new()
                .parse_diagram_sync(&source)
                .unwrap()
                .metadata
                .diagram_type,
            "flowchart-v2"
        );
        if keyword != "C4Context" {
            assert_eq!(
                legacy.parse_metadata_sync(&source).unwrap().diagram_type,
                "c4"
            );
        }
    }
}

#[test]
fn theme_aliases_resolve_for_host_root_and_source_section() {
    for (alias, canonical) in [("classic", "default"), ("classic-dark", "dark")] {
        assert!(!merman_core::supported_themes().contains(&alias));
        let engine = MermaidEngine::new().with_site_config(SourcePresentationConfig::from_value(
            json!({"theme": alias}),
        ));
        let source = format!("---\nconfig:\n  flowchart:\n    theme: {alias}\n---\n{FLOW}");
        for parsed in [
            engine.parse_metadata_sync(FLOW).unwrap(),
            MermaidEngine::new().parse_metadata_sync(&source).unwrap(),
        ] {
            assert_eq!(parsed.effective_config.get_str("theme"), Some(canonical));
            assert!(parsed.effective_config.explicit_config_owns_path("theme"));
        }
        assert_eq!(
            SemanticParser::new()
                .parse_diagram_sync(&source)
                .unwrap()
                .metadata
                .semantic_config
                .get_str("theme"),
            Some(canonical)
        );
    }
}

#[test]
fn root_config_overlay_falls_back_without_claiming_scoped_keys() {
    let source = format!(
        "---\nconfig:\n  curve: linear\n  lineHops: false\n  markdownAlwaysOn: true\n  elk: {{lineHops: true}}\n  notAnOption: true\n---\n{FLOW}"
    );
    let engine = MermaidEngine::new();
    let meta = engine.parse_metadata_sync(&source).unwrap();
    let semantic = SemanticParser::new()
        .parse_diagram_sync(&source)
        .unwrap()
        .metadata
        .semantic_config;
    for config in [meta.effective_config.as_config(), &semantic] {
        assert_eq!(config.get_str("flowchart.curve"), Some("linear"));
        assert_eq!(config.get_bool("layered.lineHops"), Some(false));
        assert_eq!(config.get_bool("elk.lineHops"), Some(true));
        assert_eq!(config.get_bool("markdownAlwaysOn"), Some(true));
        assert!(config.get("notAnOption").is_none());
    }
    assert!(
        !meta
            .effective_config
            .explicit_config_owns_path("flowchart.curve")
    );
    assert!(
        meta.effective_config
            .explicit_config_owns_path("elk.lineHops")
    );
    let legacy = engine
        .with_compatibility_policy(CompatibilityPolicy::Mermaid12)
        .parse_metadata_sync(&source)
        .unwrap();
    assert_ne!(
        legacy.effective_config.get_str("flowchart.curve"),
        Some("linear")
    );
}

#[test]
fn frozen_and_reprojected_config_keep_the_engine_policy() {
    let engine = MermaidEngine::new().with_site_config(SourcePresentationConfig::from_value(
        json!({"flowchart": {"theme": "dark"}}),
    ));
    assert_eq!(
        engine.compatibility_policy(),
        CompatibilityPolicy::Mermaid13
    );
    assert_eq!(
        SemanticParser::new().compatibility_policy(),
        CompatibilityPolicy::Mermaid13
    );
    for policy in [
        CompatibilityPolicy::Mermaid13,
        CompatibilityPolicy::Mermaid12,
        CompatibilityPolicy::Mermaid13,
    ] {
        let engine = engine.clone().with_compatibility_policy(policy);
        for _ in 0..2 {
            let frozen = engine.parse_metadata_sync(FLOW).unwrap().effective_config;
            assert_eq!(frozen.compatibility_policy(), policy);
            let projected = merman_core::project_presentation_defaults(
                &frozen,
                "flowchart-v2",
                &[("layout", json!("grid"))],
                &OperationControl::new(),
            )
            .unwrap();
            assert_eq!(projected.compatibility_policy(), policy);
            assert_eq!(projected.get_str("layout"), Some("grid"));
        }
    }
}

#[test]
fn replacing_detector_registry_or_config_does_not_change_the_engine_policy() {
    let mut engine = MermaidEngine::new().with_compatibility_policy(CompatibilityPolicy::Mermaid12);
    *engine.registry_mut() = merman_core::DetectorRegistry::pinned_mermaid_baseline();
    assert_eq!(
        engine
            .parse_metadata_sync("flowchart TD\nA[C4Container]")
            .unwrap()
            .diagram_type,
        "c4"
    );
    assert!(engine.parse_metadata_sync("%%{\nflowchart TD\nA").is_err());

    *engine.registry_mut() = merman_core::DetectorRegistry::new();
    engine.registry_mut().add_fn("flowchart-v2", |_, config| {
        *config = SourcePresentationConfig::empty_object();
        true
    });
    assert_eq!(
        engine
            .parse_metadata_sync(FLOW)
            .unwrap()
            .effective_config
            .compatibility_policy(),
        CompatibilityPolicy::Mermaid12
    );
}

#[test]
fn adjacent_bare_subgraphs_get_stable_ids_and_empty_titles() {
    let source = "flowchart TD\nsubgraph\nA\nend\nsubgraph\nB\nend\nA --> B";
    let parsed = render(&MermaidEngine::new(), source);
    let RenderSemanticModel::Flowchart(model) = parsed.model() else {
        panic!("expected Flowchart");
    };
    assert!(
        model
            .subgraphs
            .iter()
            .map(|group| (group.id.as_str(), group.title.as_str()))
            .eq([("subGraph0", ""), ("subGraph1", "")])
    );
    assert!(
        SemanticParser::new()
            .with_compatibility_policy(CompatibilityPolicy::Mermaid12)
            .parse_diagram_sync(source)
            .is_err()
    );
}

#[test]
fn flowchart_styles_support_font_lists_blending_rgb_and_escape_parity() {
    let source = concat!(
        "flowchart TD\nA --> B\n",
        "style A font-family: Arial, Helvetica, sans-serif, fill:rgb(12, 34, 56)\n",
        "classDef accent font-family: Georgia, serif,mix-blend-mode: multiply\n",
        "style B stroke-dasharray: 5\\,2,stroke-width: 2\\\\,mix-blend-mode: normal\n",
    );
    let parsed = render(&MermaidEngine::new(), source);
    let RenderSemanticModel::Flowchart(model) = parsed.model() else {
        panic!("expected Flowchart");
    };
    assert_eq!(
        model.nodes[0].styles,
        [
            "font-family: Arial, Helvetica, sans-serif",
            "fill:rgb(12, 34, 56)"
        ]
    );
    assert_eq!(
        model.class_defs["accent"],
        ["font-family: Georgia, serif", "mix-blend-mode: multiply"]
    );
    assert_eq!(
        model.nodes[1].styles,
        [
            "stroke-dasharray: 5,2",
            r"stroke-width: 2\\",
            "mix-blend-mode: normal"
        ]
    );
    for declaration in [&model.nodes[1].styles[2], &model.class_defs["accent"][1]] {
        assert!(merman_markup::style::is_safe_paint_declaration(declaration));
    }
}

#[cfg(feature = "source-config")]
#[test]
fn flowchart_pin_is_preserved_and_warns_only_without_grid() {
    let source = "flowchart TD\nA@{ x: 40, y: 120 } --> B";
    let engine = MermaidEngine::new();
    for (parser, input, expected) in [
        (engine.clone(), source, Some((40.0, 120.0))),
        (
            engine
                .clone()
                .with_compatibility_policy(CompatibilityPolicy::Mermaid12),
            source,
            None,
        ),
        (
            engine.with_site_config(SourcePresentationConfig::from_value(
                json!({"layout": "grid"}),
            )),
            source,
            None,
        ),
    ] {
        let parsed = render(&parser, input);
        let RenderSemanticModel::Flowchart(model) = parsed.model() else {
            panic!("expected Flowchart");
        };
        assert_eq!(model.node_pin("A"), expected);
        assert_eq!(model.node_pin("B"), None);
        let warning = model
            .warning_facts
            .iter()
            .find(|warning| warning.rule_id == "merman.semantic.flowchart.pin_ignored");
        assert_eq!(warning.is_some(), expected.is_some());
        if let Some(warning) = warning {
            let span = warning.span.unwrap();
            assert!(input[span.start..span.end].contains("x: 40, y: 120"));
        }
    }
    let parsed = SemanticParser::new().parse_diagram_sync(source).unwrap();
    let SemanticDiagramModel::Flowchart(model) = parsed.model else {
        panic!("expected Flowchart");
    };
    assert_eq!(model.node_pin("A"), Some((40.0, 120.0)));
}

#[test]
fn edge_budget_reaches_both_parsers_for_each_resource_profile() {
    let mut headers = vec!["flowchart TD"];
    if cfg!(feature = "diagram-agentflow") {
        headers.push("agentflow-beta");
    }
    for header in headers {
        for (policy, profile, limit, host_limit) in [
            (
                CompatibilityPolicy::Mermaid12,
                ResourceProfile::Interactive,
                500,
                None,
            ),
            (
                CompatibilityPolicy::Mermaid13,
                ResourceProfile::Interactive,
                5000,
                None,
            ),
            (
                CompatibilityPolicy::Mermaid13,
                ResourceProfile::Constrained,
                500,
                None,
            ),
            (
                CompatibilityPolicy::Mermaid13,
                ResourceProfile::Constrained,
                500,
                Some(700),
            ),
            (
                CompatibilityPolicy::Mermaid13,
                ResourceProfile::Constrained,
                2,
                Some(2),
            ),
        ] {
            let mut parser = SemanticParser::new().with_compatibility_policy(policy);
            let mut engine = MermaidEngine::new().with_compatibility_policy(policy);
            if let Some(host_limit) = host_limit {
                let config = json!({"maxEdges": host_limit});
                parser = parser.with_site_config(MermaidConfig::from_value(config.clone()));
                engine = engine.with_site_config(SourcePresentationConfig::from_value(config));
            }
            for edges in [limit, limit + 1] {
                let source = format!("{header}\n{}", "A-->B\n".repeat(edges));
                let semantic = parser
                    .parse_diagram_controlled_sync(&source, &control(profile))
                    .unwrap();
                let rendered = engine
                    .parse_diagram_for_render_model_controlled_sync(
                        &source,
                        ParseOptions::strict(),
                        &control(profile),
                    )
                    .unwrap();
                if edges == limit {
                    assert_eq!(
                        semantic.unwrap().metadata.semantic_config.get("maxEdges"),
                        Some(&json!(limit))
                    );
                    assert_eq!(
                        rendered
                            .unwrap()
                            .unwrap()
                            .metadata()
                            .effective_config
                            .get("maxEdges"),
                        Some(&json!(limit))
                    );
                } else {
                    for error in [semantic.unwrap_err(), rendered.unwrap_err()] {
                        let message = error.to_string();
                        assert!(
                            message.contains("maxEdges")
                                || message.contains(&format!("limit is {limit}")),
                            "{header}: {message}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn yaml_anchor_admission_respects_version_security_and_resource_profile() {
    let frontmatter = "---\nbase: &base dark\nconfig:\n  theme: *base\n---\nflowchart TD\nA";
    let inline = "flowchart TD\nA@{ label: &base Hello, tooltip: *base }";
    let mut sources = vec![frontmatter, inline];
    if cfg!(feature = "diagram-agentflow") {
        sources.push("agentflow-beta\nA@{ label: &base Hello, tooltip: *base }");
    }
    for (policy, security, profile, allowed) in [
        (
            CompatibilityPolicy::Mermaid12,
            "strict",
            ResourceProfile::Interactive,
            true,
        ),
        (
            CompatibilityPolicy::Mermaid13,
            "strict",
            ResourceProfile::Interactive,
            false,
        ),
        (
            CompatibilityPolicy::Mermaid12,
            "stricter",
            ResourceProfile::Interactive,
            false,
        ),
        (
            CompatibilityPolicy::Mermaid12,
            "strict",
            ResourceProfile::Constrained,
            false,
        ),
    ] {
        let engine = MermaidEngine::new()
            .with_compatibility_policy(policy)
            .with_site_config(SourcePresentationConfig::from_value(
                json!({"securityLevel": security}),
            ));
        for &source in &sources {
            let parsed = engine
                .parse_diagram_for_render_model_controlled_sync(
                    source,
                    ParseOptions::strict(),
                    &control(profile),
                )
                .unwrap();
            if allowed {
                assert!(parsed.is_ok(), "{source}: {}", parsed.unwrap_err());
            } else {
                let message = parsed.unwrap_err().to_string();
                assert!(
                    message.contains("YAML anchor") || message.contains("YAML alias"),
                    "{source}: {message}"
                );
            }
        }
        assert!(engine.parse_diagram_for_render_model_sync("---\ntitle: '*literal & label'\n---\nflowchart TD\nA@{ label: '*literal & label' }", ParseOptions::strict()).is_ok());
    }
}

#[cfg(all(feature = "editor-facts", feature = "compat-json"))]
#[test]
fn malformed_directive_drops_only_that_directive_with_a_warning() {
    let bad = r#"%%{init: {"curve": }}%%"#;
    let source = format!(
        "%%{{init: {{theme: 'dark'}}}}%%\n{bad}\n%%{{init: {{curve: 'linear'}}}}%%\n{FLOW}"
    );
    let engine = MermaidEngine::new();
    let snapshot = engine
        .parse_diagram_snapshot_sync(&source)
        .unwrap()
        .unwrap();
    assert_eq!(
        snapshot.metadata().effective_config.get_str("theme"),
        Some("dark")
    );
    assert_eq!(
        snapshot
            .metadata()
            .effective_config
            .get_str("flowchart.curve"),
        Some("linear")
    );
    let [warning] = snapshot.source_config().warning_facts() else {
        panic!("expected one malformed directive warning");
    };
    assert_eq!(warning.rule_id, "merman.config.malformed_directive");
    let span = warning.span.unwrap();
    assert_eq!(&source[span.start..span.end], bad);
    assert_eq!(
        render(&engine, &source)
            .metadata()
            .effective_config
            .get_str("flowchart.curve"),
        Some("linear")
    );
}

#[cfg(all(feature = "editor-facts", feature = "compat-json"))]
#[test]
fn legacy_security_levels_warn_only_when_normalized() {
    for level in ["antiscript", "sandbox"] {
        let engine = MermaidEngine::new().with_site_config(SourcePresentationConfig::from_value(
            json!({"securityLevel": level}),
        ));
        let snapshot = engine.parse_diagram_snapshot_sync(FLOW).unwrap().unwrap();
        assert_eq!(
            snapshot
                .metadata()
                .effective_config
                .get_str("securityLevel"),
            Some("strict")
        );
        let [warning] = snapshot.source_config().warning_facts() else {
            panic!("expected one security warning");
        };
        assert_eq!(warning.rule_id, "merman.config.security_level_normalized");
        let legacy = engine
            .with_compatibility_policy(CompatibilityPolicy::Mermaid12)
            .parse_diagram_snapshot_sync(FLOW)
            .unwrap()
            .unwrap();
        assert_eq!(
            legacy.metadata().effective_config.get_str("securityLevel"),
            Some(level)
        );
        assert!(legacy.source_config().warning_facts().is_empty());
    }
}

#[test]
fn theme_auto_normalizes_to_default_under_mermaid_13() {
    let source = "---\nconfig:\n  theme: auto\n---\nflowchart TD\nA --> B\n";
    let v13 = MermaidEngine::new().parse_metadata_sync(source).unwrap();
    assert_eq!(v13.effective_config.get_str("theme"), Some("default"));
    let v13_site = MermaidEngine::new()
        .with_site_config(SourcePresentationConfig::from_value(
            json!({"theme": "auto"}),
        ))
        .parse_metadata_sync(FLOW)
        .unwrap();
    assert_eq!(v13_site.effective_config.get_str("theme"), Some("default"));
}
