#![cfg(all(
    feature = "lean-presentation",
    any(feature = "lean-flowchart", feature = "lean-sequence")
))]

use merman_core::{MermaidEngine, ParseOptions, presentation::SourcePresentationConfig};
#[cfg(not(feature = "rich-html"))]
use merman_model::presentation::RenderSemanticModel;
use serde_json::json;
#[cfg(not(all(
    feature = "rich-html",
    feature = "links",
    feature = "css-styles",
    feature = "source-config"
)))]
use {
    merman_core::{Error, SemanticParser, SourceCapability},
    merman_model::OperationControl,
};

#[cfg(feature = "lean-flowchart")]
const FLOWCHART: &str = "flowchart LR\nA --> B";
#[cfg(feature = "lean-sequence")]
const SEQUENCE: &str = "sequenceDiagram\nAlice->>Bob: Hi";

fn compact_defaults() -> SourcePresentationConfig {
    SourcePresentationConfig::from_value(json!({
        "theme": "default",
        "look": "classic",
        "layout": "shoal",
        "htmlLabels": false,
        "flowchart": { "htmlLabels": false, "curve": "linear" },
    }))
}

#[cfg(feature = "lean-sequence")]
#[test]
fn sequence_compact_defaults_drive_theme_resolution() {
    let original = MermaidEngine::new()
        .try_with_fixed_local_offset_minutes(60)
        .unwrap();
    let engine = original
        .clone()
        .with_site_config_defaults(compact_defaults());
    let parsed = engine
        .parse_diagram_for_render_model_sync(SEQUENCE, ParseOptions::strict())
        .unwrap()
        .unwrap();
    let config = &parsed.metadata().effective_config;
    for path in ["look", "sequence.look"] {
        assert_eq!(config.get_str(path), Some("classic"));
        assert!(!config.explicit_config_owns_path(path));
    }
    for path in ["theme", "sequence.theme"] {
        assert_eq!(config.get_str(path), Some("default"));
    }
    let original = original.parse_metadata_sync(SEQUENCE).unwrap();
    assert_eq!(
        original.effective_config.get_str("theme"),
        Some("redux-color")
    );
    assert_ne!(
        config.get("themeVariables"),
        original.effective_config.get("themeVariables")
    );
    assert_eq!(engine.fixed_local_offset_minutes(), Some(60));
}

#[cfg(feature = "lean-flowchart")]
#[test]
fn target_defaults_yield_to_explicit_site_values() {
    let engine = MermaidEngine::new()
        .with_site_config(SourcePresentationConfig::from_value(json!({
            "look": "handDrawn",
            "theme": "dark",
            "flowchart": { "htmlLabels": true, "curve": "basis", "layout": "dagre" },
        })))
        .with_site_config_defaults(SourcePresentationConfig::from_value(json!({
            "look": "classic",
            "theme": "default",
            "htmlLabels": false,
            "flowchart": { "look": "neo", "theme": "forest", "htmlLabels": false, "curve": "linear" },
        })));
    let metadata = engine.parse_metadata_sync(FLOWCHART).unwrap();
    let config = &metadata.effective_config;
    assert_eq!(config.get_str("look"), Some("handDrawn"));
    assert_eq!(config.get_str("flowchart.look"), Some("handDrawn"));
    assert_eq!(config.get_str("theme"), Some("dark"));
    assert_eq!(config.get_str("flowchart.theme"), Some("dark"));
    assert_eq!(config.get_str("layout"), Some("dagre"));
    assert_eq!(config.get_str("flowchart.curve"), Some("basis"));
    assert_eq!(config.get_bool("flowchart.htmlLabels"), Some(true));
    assert_eq!(config.get_bool("htmlLabels"), Some(true));

    let metadata = engine
        .with_site_config(SourcePresentationConfig::from_value(
            json!({"htmlLabels": false}),
        ))
        .parse_metadata_sync(FLOWCHART)
        .unwrap();
    assert_eq!(
        metadata.effective_config.get_bool("htmlLabels"),
        Some(false)
    );
}

#[cfg(all(
    feature = "lean-flowchart",
    feature = "source-config",
    feature = "rich-html"
))]
#[test]
fn target_defaults_keep_source_precedence_and_site_locks() {
    let engine = MermaidEngine::new()
        .with_site_config(SourcePresentationConfig::from_value(json!({
            "theme": "dark", "layout": "dagre", "secure": ["layout"],
        })))
        .with_site_config_defaults(compact_defaults())
        .with_site_config_defaults(SourcePresentationConfig::from_value(json!({
            "secure": ["theme"],
        })));
    let metadata = engine
        .parse_metadata_sync(concat!(
            "---\nconfig:\n  theme: base\n  layout: elk\n  flowchart:\n",
            "    theme: neutral\n    htmlLabels: true\n---\nflowchart LR\nA --> B",
        ))
        .unwrap();
    let config = &metadata.effective_config;
    assert_eq!(config.get_str("theme"), Some("neutral"));
    assert_eq!(config.get_str("flowchart.theme"), Some("neutral"));
    assert_eq!(config.get_str("layout"), Some("dagre"));
    assert_eq!(config.get_bool("htmlLabels"), Some(true));
    assert!(metadata.config.get("layout").is_none());
}

#[cfg(all(feature = "lean-flowchart", not(feature = "rich-html")))]
#[test]
fn flowchart_escapes_literal_text_and_retains_authored_breaks() {
    let parsed = MermaidEngine::new()
        .with_site_config_defaults(compact_defaults())
        .parse_diagram_for_render_model_sync(
            "flowchart LR\nA[\"A & B < 2 > 1<BR/>Next &lt;br&gt;\"] --> B",
            ParseOptions::strict(),
        )
        .unwrap()
        .unwrap();
    let RenderSemanticModel::Flowchart(model) = parsed.model() else {
        panic!("expected a Flowchart model");
    };
    let node = &model.nodes[0];
    assert_eq!(
        model.node_label_source(node),
        Some("A &amp; B &lt; 2 &gt; 1<br/>Next &lt;br&gt;")
    );
    assert_eq!(
        parsed
            .metadata()
            .effective_config
            .get_str("flowchart.curve"),
        Some("linear")
    );
}

#[cfg(all(feature = "lean-flowchart", not(feature = "rich-html")))]
#[test]
fn flowchart_retains_style_statements_without_full_css() {
    let parsed = MermaidEngine::new()
        .with_site_config_defaults(compact_defaults())
        .parse_diagram_for_render_model_sync(
            "flowchart LR\nA:::hot --> B\nclass B hot\nclassDef hot fill:navy\nstyle A color:white\nlinkStyle 0 stroke:red",
            ParseOptions::strict(),
        )
        .unwrap()
        .unwrap();
    let RenderSemanticModel::Flowchart(model) = parsed.model() else {
        panic!("expected a Flowchart model");
    };
    assert_eq!(model.class_defs["hot"], ["fill:navy"]);
    assert_eq!(model.nodes[0].classes, ["hot"]);
    assert_eq!(model.nodes[0].styles, ["color:white"]);
    assert_eq!(model.nodes[1].classes, ["hot"]);
    assert_eq!(model.edges[0].style, ["stroke:red", "fill:none"]);
}

#[cfg(all(feature = "lean-sequence", not(feature = "rich-html")))]
#[test]
fn sequence_keeps_literal_text_for_the_typed_writer() {
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(
            "sequenceDiagram\nAlice->>Bob: A & B < 2 > 1",
            ParseOptions::strict(),
        )
        .unwrap()
        .unwrap();
    let RenderSemanticModel::Sequence(model) = parsed.model() else {
        panic!("expected a Sequence model");
    };
    assert_eq!(model.messages[0].message_text(), "A & B < 2 > 1");
}

#[cfg(not(all(
    feature = "rich-html",
    feature = "links",
    feature = "css-styles",
    feature = "source-config"
)))]
fn assert_missing_source_capability(source: &str, expected: SourceCapability) {
    let engine = MermaidEngine::new();
    let parser = SemanticParser::new();
    let context = parser.begin_operation().unwrap();
    let assert_error = |error| {
        assert!(
            matches!(error, Error::UnsupportedCapability { capability } if capability == expected),
            "{source:?}: {error:?}",
        );
    };
    for options in [ParseOptions::strict(), ParseOptions::lenient()] {
        assert_error(
            engine
                .parse_diagram_for_render_model_sync(source, options)
                .err()
                .unwrap_or_else(|| panic!("presentation accepted {source:?}")),
        );
        assert_error(
            parser
                .parse_diagram_with_options_controlled_in_context_sync(
                    source,
                    options,
                    &OperationControl::new(),
                    &context,
                )
                .unwrap()
                .err()
                .unwrap_or_else(|| panic!("semantic parser accepted {source:?}")),
        );
    }
}

#[cfg(all(
    feature = "lean-flowchart",
    not(all(
        feature = "rich-html",
        feature = "links",
        feature = "css-styles",
        feature = "source-config"
    ))
))]
#[test]
fn flowchart_reports_missing_input_capabilities() {
    #[cfg(not(feature = "rich-html"))]
    for source in [
        "flowchart LR\nA[\"<b>HTML</b>\"] --> B",
        "flowchart LR\nA[\"`**Markdown**`\"] --> B",
    ] {
        assert_missing_source_capability(source, SourceCapability::RichHtml);
    }
    #[cfg(not(feature = "links"))]
    assert_missing_source_capability(
        "flowchart LR\nA --> B\nclick A href \"https://example.test\"",
        SourceCapability::Links,
    );
    #[cfg(not(feature = "source-config"))]
    for source in [
        "---\ntitle: Flowchart\n---\nflowchart LR\nA --> B",
        "%%{init: {theme: 'dark'}}%%\nflowchart LR\nA --> B",
        "flowchart LR\nA@{shape: rect} --> B",
    ] {
        assert_missing_source_capability(source, SourceCapability::SourceConfig);
    }
}

#[cfg(all(
    feature = "lean-sequence",
    not(all(
        feature = "rich-html",
        feature = "links",
        feature = "css-styles",
        feature = "source-config"
    ))
))]
#[test]
fn sequence_reports_missing_input_capabilities() {
    #[cfg(not(feature = "rich-html"))]
    assert_missing_source_capability(
        "sequenceDiagram\nAlice->>Bob: <b>HTML</b>",
        SourceCapability::RichHtml,
    );
    #[cfg(not(feature = "links"))]
    assert_missing_source_capability(
        "sequenceDiagram\nparticipant Alice\nlink Alice: Help @ https://example.test/help",
        SourceCapability::Links,
    );
    #[cfg(not(feature = "css-styles"))]
    for source in [
        "sequenceDiagram\nbox rgb(34, 56, 0) Group\nparticipant Alice\nend",
        "sequenceDiagram\nrect rgba(33, 66, 99, 0.35)\nAlice->>Bob: Hi\nend",
    ] {
        assert_missing_source_capability(source, SourceCapability::CssStyles);
    }
    #[cfg(not(feature = "source-config"))]
    for source in [
        "%%{init: {theme: 'dark'}}%%\nsequenceDiagram\nAlice->>Bob: Hi",
        "sequenceDiagram\nparticipant Alice@{type: database}",
    ] {
        assert_missing_source_capability(source, SourceCapability::SourceConfig);
    }
}

#[cfg(all(
    feature = "lean-flowchart",
    feature = "source-config",
    not(all(feature = "rich-html", feature = "css-styles"))
))]
#[test]
fn source_config_admission_respects_the_other_input_features() {
    let diagram = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(
            "---\nconfig:\n  theme: dark\n---\nflowchart LR\nA --> B",
            ParseOptions::strict(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        diagram.metadata().effective_config.get_str("theme"),
        Some("dark")
    );

    #[cfg(not(feature = "rich-html"))]
    for source in [
        "---\ntitle: '<b>Rich</b>'\n---\nflowchart LR\nA --> B",
        "---\nconfig:\n  flowchart:\n    htmlLabels: true\n---\nflowchart LR\nA --> B",
        "flowchart LR\nA@{shape: rect, label: Hello, labelType: unknown} --> B",
    ] {
        assert_missing_source_capability(source, SourceCapability::RichHtml);
    }
    #[cfg(not(feature = "links"))]
    assert_missing_source_capability(
        "flowchart LR\nA@{img: 'https://example.test/image.png'} --> B",
        SourceCapability::Links,
    );
    #[cfg(not(feature = "css-styles"))]
    for source in [
        "---\nconfig:\n  themeVariables:\n    fontSize: 18px\n---\nflowchart LR\nA --> B",
        "%%{init: {themeCSS: 'path { fill: red }'}}%%\nflowchart LR\nA --> B",
    ] {
        assert_missing_source_capability(source, SourceCapability::CssStyles);
    }
}

#[cfg(not(feature = "css-styles"))]
#[test]
fn lean_site_config_reports_css_values_without_the_css_parser() {
    use merman_core::{UntrustedSiteConfigError, validate_untrusted_site_config};

    validate_untrusted_site_config(compact_defaults().as_value()).unwrap();
    let error = validate_untrusted_site_config(&json!({"themeVariables": {"fontSize": "18px"}}))
        .unwrap_err();
    assert!(matches!(error,
        UntrustedSiteConfigError::UnsupportedCapability {
            capability: SourceCapability::CssStyles, path,
        } if path == "site_config.themeVariables.fontSize"
    ));
}
