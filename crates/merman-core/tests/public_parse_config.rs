#![cfg(feature = "diagram-flowchart")]
#![cfg(feature = "compat-json")]

use merman_core::presentation::SourcePresentationConfig;
use merman_core::{MermaidEngine, ParseOptions, SemanticParser};
use merman_model::MermaidConfig;
use serde_json::json;

#[test]
fn public_parse_config_contains_only_admitted_source_overrides() {
    let engine =
        MermaidEngine::new().with_site_config(SourcePresentationConfig::from_value(json!({
            "securityLevel": "strict", "secure": ["securityLevel", "maxTextSize"]
        })));
    for source in [
        "%%{init: {\"securityLevel\":\"loose\",\"maxTextSize\":1,\"flowchart\":{\"htmlLabels\":false}}}%%\nflowchart TD\n A-->B",
        "---\nconfig:\n  securityLevel: loose\n  maxTextSize: 1\n  flowchart:\n    htmlLabels: false\n---\nflowchart TD\n A-->B",
    ] {
        let parsed = engine
            .parse_diagram_sync(source, ParseOptions::strict())
            .unwrap()
            .unwrap();
        assert_eq!(
            parsed.meta.config.as_value(),
            &json!({"flowchart":{"htmlLabels":false}})
        );
        assert_eq!(
            parsed.meta.effective_config.get_str("securityLevel"),
            Some("strict")
        );
        let typed = engine
            .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
            .unwrap()
            .unwrap();
        assert_eq!(
            typed.metadata().config.as_value(),
            parsed.meta.config.as_value()
        );
        assert_eq!(
            typed.metadata().effective_config.get_str("securityLevel"),
            Some("strict")
        );
    }
}

#[test]
fn site_secure_layers_keep_default_and_existing_locks() {
    let first = json!({"theme": "dark", "maxEdges": 3, "secure": ["theme"]});
    let second = json!({"look": "classic", "secure": ["look", "theme"]});
    for replacement in [json!("invalid"), json!([])] {
        let latest = json!({"secure": replacement});
        let engine = MermaidEngine::new()
            .with_site_config(SourcePresentationConfig::from_value(first.clone()))
            .with_site_config(SourcePresentationConfig::from_value(second.clone()))
            .with_site_config(SourcePresentationConfig::from_value(latest.clone()));
        let semantic = SemanticParser::new()
            .with_site_config(MermaidConfig::from_value(first.clone()))
            .with_site_config(MermaidConfig::from_value(second.clone()))
            .with_site_config(MermaidConfig::from_value(latest));
        let source = "---\nconfig:\n  theme: forest\n  look: neo\n  maxEdges: 1\n  securityLevel: loose\n---\nflowchart TD\nA-->B\nB-->C";
        let presentation = engine.parse_metadata_sync(source).unwrap();
        let semantic = semantic.parse_diagram_sync(source).unwrap().metadata;
        let expected_locks = json!([
            "secure",
            "securityLevel",
            "startOnLoad",
            "maxTextSize",
            "suppressErrorRendering",
            "maxEdges",
            "themeCSS",
            "dompurifyConfig",
            "theme",
            "look"
        ]);
        for config in [&presentation.config, &semantic.config] {
            assert!(config.is_empty_object(), "{config:?}");
        }
        for config in [
            presentation.effective_config.as_value(),
            semantic.semantic_config.as_value(),
        ] {
            assert_eq!(config.get("secure"), Some(&expected_locks));
            assert_eq!(config["securityLevel"], "strict");
            assert_eq!(config.get("maxEdges"), Some(&json!(3)));
            assert_eq!(config["theme"], "dark");
            assert_eq!(config["look"], "classic");
        }
    }
}

#[test]
fn malformed_site_secure_does_not_remove_authored_metadata_protection() {
    let source = "---\nconfig:\n  securityLevel: loose\n  maxTextSize: 512\n  flowchart: {htmlLabels: false}\n---\nflowchart TD\nA-->B";
    let site = json!({"secure": {"invalid": true}});
    let presentation = MermaidEngine::new()
        .with_exact_site_config(Some(SourcePresentationConfig::from_value(site.clone())))
        .parse_metadata_sync(source)
        .unwrap();
    let semantic = SemanticParser::new()
        .with_site_config(MermaidConfig::from_value(site))
        .parse_diagram_sync(source)
        .unwrap();
    let expected = json!({"flowchart": {"htmlLabels": false}});
    assert_eq!(presentation.config.as_value(), &expected);
    assert_eq!(semantic.metadata.config.as_value(), &expected);
}

#[test]
fn exact_site_config_replaces_host_layers_for_both_parser_entrypoints() {
    let source = "---\nconfig:\n  theme: forest\n  look: neo\n---\nflowchart TD\nA-->B";
    let previous = json!({"secure": ["theme"], "maxEdges": 2, "theme": "dark"});
    let replacement = json!({"secure": ["look"], "look": "classic"});
    let presentation = MermaidEngine::new()
        .with_site_config(SourcePresentationConfig::from_value(previous.clone()))
        .with_exact_site_config(Some(SourcePresentationConfig::from_value(
            replacement.clone(),
        )))
        .parse_metadata_sync(source)
        .unwrap();
    let semantic = SemanticParser::new()
        .with_site_config(MermaidConfig::from_value(previous))
        .with_exact_site_config(Some(MermaidConfig::from_value(replacement)))
        .parse_diagram_sync(source)
        .unwrap()
        .metadata;
    assert_eq!(presentation.config, semantic.config);
    assert_eq!(semantic.config.as_value(), &json!({"theme": "forest"}));
    for key in ["secure", "theme", "maxEdges", "look"] {
        assert_eq!(
            presentation.effective_config.get(key),
            semantic.semantic_config.get(key)
        );
    }
    assert_eq!(semantic.semantic_config.get_str("look"), Some("classic"));
    assert_eq!(semantic.semantic_config.get("maxEdges"), Some(&json!(500)));
}

#[test]
fn semantic_config_retains_an_explicit_empty_font_override() {
    let first = json!({"fontFamily": "Inter"});
    let later = json!({"themeVariables": {"fontFamily": ""}});
    let parsed = SemanticParser::new()
        .with_site_config(MermaidConfig::from_value(first))
        .with_site_config(MermaidConfig::from_value(later))
        .parse_diagram_sync("flowchart TD\nA-->B")
        .unwrap();
    let config = &parsed.metadata.semantic_config;
    assert_eq!(config.get_str("fontFamily"), Some("Inter"));
    assert_eq!(config.get_str("themeVariables.fontFamily"), Some(""));
}

#[test]
fn frontmatter_titles_share_one_public_projection() {
    let site = json!({"securityLevel": "loose", "htmlLabels": true});
    let semantic = SemanticParser::new().with_site_config(MermaidConfig::from_value(site.clone()));
    for (title, expected) in [("'<!-- hidden -->'", None), ("__0__", Some("__0__"))] {
        let source = format!("---\ntitle: {title}\n---\nflowchart TD\nA-->B");
        let parsed_semantic = semantic.parse_diagram_sync(&source).unwrap();
        assert_eq!(
            parsed_semantic.metadata.title.as_deref(),
            expected,
            "{title}"
        );
        let parsed = MermaidEngine::new()
            .with_site_config(SourcePresentationConfig::from_value(site.clone()))
            .parse_metadata_sync(&source)
            .unwrap();
        assert_eq!(parsed.title.as_deref(), expected, "{title}");
    }
}

#[test]
fn frontmatter_admits_ordinary_config_and_reserves_sanitizer_policy() {
    let site_config = json!({"secure": ["theme"]});
    let engine =
        MermaidEngine::new().with_site_config(SourcePresentationConfig::from_value(site_config));
    let source = concat!(
        "---\n",
        "config:\n",
        "  dompurifyConfig: {}\n",
        "  extraOption: ignored\n",
        "  flowchart:\n",
        "    htmlLabels: false\n",
        "    dompurifyConfig: {}\n",
        "    examples: [{caption: Dropped}]\n",
        "    subGraphTitleMargin:\n",
        "      top: 4\n",
        "      securityLevel: loose\n",
        "  themeVariables:\n",
        "    maxEdges: 1000\n",
        "    examples:\n",
        "      - __proto__: {}\n",
        "        constructor: {}\n",
        "        dompurifyConfig: {}\n",
        "        caption: '#112233'\n",
        "---\n",
        "flowchart TD\n",
        "A-->B",
    );
    let parsed = engine
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap();
    let metadata = parsed.metadata();
    assert_eq!(
        metadata.config.as_value(),
        &json!({
            "flowchart": {
                "htmlLabels": false,
                "subGraphTitleMargin": {"top": 4}
            },
            "themeVariables": {
                "examples": [{"caption": "#112233"}]
            }
        })
    );
    assert!(metadata.effective_config.get("dompurifyConfig").is_none());
    assert!(
        metadata
            .effective_config
            .get_str("flowchart.dompurifyConfig")
            .is_none()
    );
    assert!(
        metadata
            .effective_config
            .get_str("flowchart.examples")
            .is_none()
    );
    assert!(
        metadata
            .effective_config
            .get_str("themeVariables.maxEdges")
            .is_none()
    );
    assert_eq!(
        metadata.effective_config.as_value()["themeVariables"]["examples"],
        json!([{"caption": "#112233"}])
    );
}

#[test]
fn frontmatter_preserves_registered_extension_config_before_detection() {
    let mut engine = MermaidEngine::new();
    engine
        .registry_mut()
        .add_config_fn("sample-diagram", |text, config| {
            text.starts_with("sample diagram")
                && config
                    .get(&["sample-diagram", "enabled"])
                    .and_then(serde_json::Value::as_bool)
                    == Some(true)
        });
    engine
        .diagram_registry_mut()
        .insert("sample-diagram", |_, _, _| Ok(Ok(json!({}))));
    let source = "---\nconfig:\n  sample-diagram: {enabled: true}\n  unregistered: {enabled: true}\n---\nsample diagram";
    let parsed = engine
        .parse_diagram_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap();
    assert_eq!(parsed.meta.diagram_type, "sample-diagram");
    assert_eq!(
        parsed.meta.config.as_value(),
        &json!({"sample-diagram": {"enabled": true}})
    );
}

#[test]
fn grid_placement_keys_retain_their_literal_node_identity() {
    let source = "---\nconfig:\n  layout: grid\n  grid:\n    placements:\n      dompurifyConfig: {row: 1, column: 2}\n---\nflowchart TD\ndompurifyConfig-->B";
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap();
    let metadata = parsed.metadata();
    for config in [
        metadata.config.as_value(),
        metadata.effective_config.as_value(),
    ] {
        assert_eq!(
            config["grid"]["placements"]["dompurifyConfig"],
            json!({"column": 2, "row": 1})
        );
    }
}

#[test]
fn init_namespaces_match_selected_mermaid_single_and_multiple_directives() {
    let engine = MermaidEngine::new();
    for (directives, expected) in [
        (
            vec![json!({"config": {"curve": "step"}})],
            json!({"flowchart": {"curve": "step"}}),
        ),
        (
            vec![json!({
                "config": {"curve": "step"},
                "flowchart": {"htmlLabels": false}
            })],
            json!({"flowchart": {"curve": "step"}}),
        ),
        (
            vec![
                json!({"config": {"curve": "step"}}),
                json!({"config": {"htmlLabels": false}}),
            ],
            json!({}),
        ),
        (
            vec![
                json!({"config": {"curve": "step"}}),
                json!({"flowchart": {"htmlLabels": false}}),
            ],
            json!({"flowchart": {"htmlLabels": false}}),
        ),
        (
            vec![
                json!({"flowchart": {"htmlLabels": false}}),
                json!({"config": {"curve": "step"}}),
            ],
            json!({"flowchart": {"htmlLabels": false}}),
        ),
        (
            vec![
                json!({"flowchart": {"curve": "step"}}),
                json!({"flowchart": {"htmlLabels": false}}),
            ],
            json!({"flowchart": {"curve": "step", "htmlLabels": false}}),
        ),
    ] {
        let source = directives
            .iter()
            .enumerate()
            .map(|(index, directive)| {
                let keyword = if index == 0 { "init" } else { "initialize" };
                format!("%%{{{keyword}: {directive}}}%%\n")
            })
            .collect::<String>()
            + "flowchart TD\nA-->B";
        for known_type in [false, true] {
            let (json, typed) = if known_type {
                (
                    engine.parse_diagram_with_type_sync(
                        "flowchart-v2",
                        &source,
                        ParseOptions::strict(),
                    ),
                    engine.parse_diagram_for_render_model_with_type_sync(
                        "flowchart-v2",
                        &source,
                        ParseOptions::strict(),
                    ),
                )
            } else {
                (
                    engine.parse_diagram_sync(&source, ParseOptions::strict()),
                    engine.parse_diagram_for_render_model_sync(&source, ParseOptions::strict()),
                )
            };
            assert_eq!(json.unwrap().unwrap().meta.config.as_value(), &expected);
            assert_eq!(
                typed.unwrap().unwrap().metadata().config.as_value(),
                &expected
            );
        }
    }
}

#[cfg(feature = "all-diagrams")]
#[test]
fn legacy_init_uses_upstream_detector_keys_before_source_admission() {
    let engine = MermaidEngine::new();
    for (diagram_type, source, namespace, admits_legacy) in [
        ("flowchart-v2", "flowchart TD\nA-->B", "flowchart", true),
        (
            "flowchart-elk",
            "flowchart-elk TD\nA-->B",
            "flowchart",
            false,
        ),
        ("sequence", "sequenceDiagram\nA->>B: hi", "sequence", true),
        ("classDiagram", "classDiagram\nclass A", "class", false),
        ("class", "classDiagram\nclass A", "class", false),
        ("stateDiagram", "stateDiagram-v2\n[*]-->A", "state", false),
        ("state", "stateDiagram-v2\n[*]-->A", "state", false),
        ("er", "erDiagram\nA ||--o{ B : link", "er", true),
        ("erDiagram", "erDiagram\nA ||--o{ B : link", "er", true),
        (
            "xychart",
            "xychart\nx-axis [a,b]\ny-axis 0 --> 10\nbar [2,3]",
            "xyChart",
            false,
        ),
        ("info", "info", "info", false),
    ] {
        for legacy in [false, true] {
            let args = if legacy {
                json!({"config": {"useMaxWidth": false}})
            } else {
                json!({(namespace): {"useMaxWidth": false}})
            };
            let source = format!("%%{{init: {args}}}%%\n{source}");
            let expected = if (legacy && admits_legacy) || (!legacy && namespace != "info") {
                json!({(namespace): {"useMaxWidth": false}})
            } else {
                json!({})
            };
            for metadata in [
                engine.parse_metadata_sync(&source).unwrap(),
                engine
                    .parse_metadata_with_type_sync(diagram_type, &source)
                    .unwrap(),
                engine
                    .parse_diagram_sync(&source, ParseOptions::strict())
                    .unwrap()
                    .unwrap()
                    .meta,
                engine
                    .parse_diagram_for_render_model_with_type_controlled_sync(
                        diagram_type,
                        &source,
                        ParseOptions::strict(),
                        &merman_model::operation::OperationControl::new(),
                    )
                    .unwrap()
                    .unwrap()
                    .unwrap()
                    .metadata()
                    .clone(),
            ] {
                assert_eq!(
                    metadata.config.as_value(),
                    &expected,
                    "{diagram_type}, legacy={legacy}: {source}"
                );
            }
        }
    }
}

#[cfg(feature = "diagram-mindmap")]
#[test]
fn mindmap_compatibility_projection_retains_the_final_layout_selection() {
    for (site, prefix, expected) in [
        (json!({}), "", json!("cose-bilkent")),
        (json!({"layout": "dagre"}), "", json!("dagre")),
        (json!({"mindmap": {"layout": "elk"}}), "", json!("elk")),
        (
            json!({}),
            "---\nconfig:\n  mindmap:\n    layout: tidy-tree\n---\n",
            json!("tidy-tree"),
        ),
        (
            json!({}),
            "%%{init: {\"mindmap\": {\"layout\": \"tidy-tree\"}}}%%\n",
            json!("tidy-tree"),
        ),
        (
            json!({"layout": "elk"}),
            "---\nconfig:\n  mindmap:\n    layout: tidy-tree\n---\n",
            json!("tidy-tree"),
        ),
        (
            json!({"layout": "elk"}),
            "---\nconfig:\n  layout: dagre\n---\n",
            json!("dagre"),
        ),
        (
            json!({"layout": "elk"}),
            "---\nconfig:\n  layout: null\n---\n",
            json!("elk"),
        ),
    ] {
        let engine = MermaidEngine::new()
            .with_site_config(SourcePresentationConfig::from_value(site.clone()));
        let semantic = SemanticParser::new().with_site_config(MermaidConfig::from_value(site));
        let source = format!("{prefix}mindmap\nroot\n  child");
        let parsed = engine
            .parse_diagram_sync(&source, ParseOptions::strict())
            .unwrap()
            .unwrap();
        let semantic_parsed = semantic.parse_diagram_sync(&source).unwrap();
        assert_eq!(parsed.meta.effective_config.as_value()["layout"], expected);
        assert_eq!(parsed.model["config"]["layout"], expected);
        assert_eq!(
            semantic_parsed.metadata.semantic_config.as_value()["layout"],
            expected
        );
    }
}
