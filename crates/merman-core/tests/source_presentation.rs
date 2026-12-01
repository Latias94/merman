#![cfg(feature = "presentation")]

use merman_core::MermaidEngine;
use merman_core::presentation::SourcePresentationConfig;
use serde_json::{Value, json};

fn sources(config: &Value) -> [String; 2] {
    [
        format!("%%{{init: {config}}}%%\nsequenceDiagram\nAlice->>Bob: hi\n"),
        format!("---\nconfig: {config}\n---\nsequenceDiagram\nAlice->>Bob: hi\n"),
    ]
}

#[test]
#[cfg(feature = "diagram-git-graph")]
fn source_branch_names_follow_mermaid_string_filtering_while_host_values_remain_trusted() {
    use merman_core::{ParseOptions, SemanticParser};
    use merman_model::semantic::SemanticDiagramModel;

    let host_name = "host<br>branch";
    let engine =
        MermaidEngine::new().with_site_config(SourcePresentationConfig::from_value(json!({
            "gitGraph": {"mainBranchName": host_name}
        })));
    for name in ["left<br>right", "a>b", "url(data:image/png;base64,AAAA)"] {
        let config = json!({"gitGraph": {"mainBranchName": name}});
        for source in [
            format!("%%{{init: {config}}}%%\ngitGraph\ncommit id:\"root\"\n"),
            format!("---\nconfig: {config}\n---\ngitGraph\ncommit id:\"root\"\n"),
        ] {
            let parsed = engine
                .parse_diagram_sync(&source, ParseOptions::strict())
                .unwrap()
                .unwrap();
            assert_eq!(parsed.model["branches"][0]["name"], host_name);
            assert_eq!(
                parsed.meta.config.get_str("gitGraph.mainBranchName"),
                Some(name)
            );
            assert_eq!(
                parsed
                    .meta
                    .effective_config
                    .get_str("gitGraph.mainBranchName"),
                Some(host_name),
            );
            let semantic = SemanticParser::new().parse_diagram_sync(&source).unwrap();
            let SemanticDiagramModel::GitGraph(model) = semantic.model else {
                panic!("expected GitGraph semantics");
            };
            assert_eq!(model.branches[0].name, "main");
        }
    }
}

#[test]
fn source_presentation_values_are_allowed_by_default_in_both_syntaxes() {
    let config = json!({
        "theme": "base",
        "fontFamily": "Courier New, monospace",
        "themeVariables": {
            "primaryColor": "#181818",
            "fontFamily": "Inter, sans-serif",
            "fontSize": "18px",
            "radar": { "axisColor": "#123456" }
        },
        "sequence": { "actorFontFamily": "Noto Sans", "actorFontWeight": "600" }
    });
    for source in sources(&config) {
        let metadata = MermaidEngine::new().parse_metadata_sync(&source).unwrap();
        let effective = metadata.effective_config;
        for (key, expected) in [
            ("fontFamily", "Courier New, monospace"),
            ("themeVariables.fontFamily", "Inter, sans-serif"),
            ("themeVariables.fontSize", "18px"),
            ("themeVariables.actorBkg", "#181818"),
            ("themeVariables.radar.axisColor", "#123456"),
            ("sequence.actorFontWeight", "600"),
        ] {
            assert_eq!(effective.get_str(key), Some(expected), "{key}: {source}");
        }
        assert_eq!(
            effective.get_str("sequence.actorFontFamily"),
            Some("Noto Sans")
        );
    }
}

#[test]
fn source_family_array_updates_keep_literal_dictionary_keys_and_host_fallbacks() {
    let engine =
        MermaidEngine::new().with_site_config(SourcePresentationConfig::from_value(json!({
            "sankey": {"linkColor": "target", "nodeColors": {
                "Intake.Node": "#112233", "Review": "#223344"
            }},
            "treeView": {"filenameIcons": {"README.md": "fa:book"}},
            "radar": {"axisColor": "#334455"}
        })));
    let config = json!({
        "sankey": [[{"linkColor": "rgb(1 2", "nodeColors": {
            "Intake.Node": false, "Review": null, "Output.Node": "#abc"
        }}]],
        "treeView": [[{
            "filenameIcons": {"README.md": 4, "WidgetFontFamily": "fa:bell"},
            "extensionIcons": {".txt": "none"}
        }]],
        "radar": [[{"axisColor": "rgb(1 2"}]]
    });

    for source in sources(&config) {
        let metadata = engine.parse_metadata_sync(&source).unwrap();
        let authored = metadata.config.as_value();
        assert_eq!(authored["sankey"][0][0]["linkColor"], "rgb(1 2");
        assert_eq!(
            authored["sankey"][0][0]["nodeColors"],
            json!({"Output.Node": "#abc"})
        );

        let effective = metadata.effective_config.as_value();
        assert_eq!(effective["sankey"]["linkColor"], "target");
        assert_eq!(
            effective["sankey"]["nodeColors"],
            json!({"Intake.Node": "#112233", "Review": "#223344", "Output.Node": "#abc"})
        );
        assert_eq!(effective["radar"]["axisColor"], "#334455");
        assert_eq!(
            effective["treeView"]["filenameIcons"],
            json!({"README.md": "fa:book", "WidgetFontFamily": "fa:bell"})
        );
        assert_eq!(effective["treeView"]["extensionIcons"][".txt"], "none");
    }
}

#[test]
fn ignored_sankey_and_treeview_values_leave_host_values_in_both_syntaxes() {
    let engine =
        MermaidEngine::new().with_site_config(SourcePresentationConfig::from_value(json!({
            "sankey": {"linkColor": "var(--host-link)", "nodeColors": {"Intake": "#112233"}},
            "treeView": {"extensionIcons": {".txt": "fa:book"}}
        })));
    let config = json!({
        "sankey": {"linkColor": 3, "nodeColors": ["blue", false]},
        "treeView": {"extensionIcons": ["none", 4]}
    });
    for source in sources(&config) {
        let metadata = engine.parse_metadata_sync(&source).unwrap();
        let authored = metadata.config.as_value();
        assert_eq!(authored["sankey"]["linkColor"], 3);
        assert_eq!(authored["sankey"]["nodeColors"], json!(["blue", null]));
        assert_eq!(
            authored["treeView"]["extensionIcons"],
            json!(["none", null])
        );

        let effective = metadata.effective_config.as_value();
        assert_eq!(effective["sankey"]["linkColor"], "var(--host-link)");
        assert_eq!(
            effective["sankey"]["nodeColors"],
            json!({"Intake": "#112233"})
        );
        assert_eq!(
            effective["treeView"]["extensionIcons"],
            json!({".txt": "fa:book"})
        );
    }
}

#[test]
fn unsafe_source_values_preserve_trusted_site_values_in_both_syntaxes() {
    let engine =
        MermaidEngine::new().with_site_config(SourcePresentationConfig::from_value(json!({
            "fontFamily": "Host Font",
            "themeVariables": { "actorBkg": "#112233", "radar": { "axisColor": "#445566" } },
            "sequence": { "actorFontWeight": "500" }
        })));
    for attack in [
        "red;stroke:blue",
        "x;a{b} :not(&){background:green !important} c{d}",
        "</style><script>alert(1)</script>",
        "url(https://example.com/x)",
        r"u\72l('https://example.com/x')",
        "image-set('https://example.com/x' 1x)",
        "var(--host-resource)",
        "red#59;stroke:blue",
        "'font#34;'",
        "'font&#x22;'",
        "'fontﬂ°quot¶ß'",
        "calc((1px)",
        "'unterminated",
    ] {
        let config = json!({
            "fontFamily": attack,
            "themeVariables": { "actorBkg": attack, "radar": { "axisColor": attack } },
            "sequence": { "actorFontWeight": attack, "actorFontFamily": [attack] }
        });
        for source in sources(&config) {
            let effective = engine
                .parse_metadata_sync(&source)
                .unwrap()
                .effective_config;
            for (key, expected) in [
                ("fontFamily", "Host Font"),
                ("themeVariables.fontFamily", "Host Font"),
                ("themeVariables.actorBkg", "#112233"),
                ("themeVariables.radar.axisColor", "#445566"),
                ("sequence.actorFontWeight", "500"),
            ] {
                assert_eq!(effective.get_str(key), Some(expected), "{key}: {source}");
            }
            assert!(effective.as_value()["sequence"]["actorFontFamily"][0].is_null());
        }
    }
}

#[test]
fn source_cannot_unlock_host_policy_or_supply_stylesheets() {
    let config = json!({
        "secure": [], "securityLevel": "loose", "maxEdges": 999999,
        "themeCSS": "body { color: red; }",
        "fontFamily": "Source Font",
        "themeVariables": { "lineColor": "#abcdef" }
    });
    for source in sources(&config) {
        let effective = MermaidEngine::new()
            .parse_metadata_sync(&source)
            .unwrap()
            .effective_config;
        assert_eq!(effective.get_str("securityLevel"), Some("strict"));
        assert_ne!(effective.as_value()["maxEdges"], 999999);
        assert!(effective.get_str("themeCSS").is_none());

        let engine =
            MermaidEngine::new().with_site_config(SourcePresentationConfig::from_value(json!({
                "secure": ["secure", "securityLevel", "themeVariables", "fontFamily", "themeCSS"],
                "fontFamily": "Host Font", "themeVariables": { "lineColor": "#123456" },
                "themeCSS": ".node { opacity: 0.8; }"
            })));
        let locked = engine
            .parse_metadata_sync(&source)
            .unwrap()
            .effective_config;
        assert_eq!(locked.get_str("themeVariables.lineColor"), Some("#123456"));
        assert_eq!(
            locked.get_str("themeVariables.fontFamily"),
            Some("Host Font")
        );
        assert_eq!(locked.get_str("fontFamily"), Some("Host Font"));
        assert_eq!(locked.get_str("themeCSS"), Some(".node { opacity: 0.8; }"));
    }
}
