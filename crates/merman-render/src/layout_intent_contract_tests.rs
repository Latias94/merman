//! Mermaid 13 distinguishes registration, session admission, and model validity.

use crate::environment::RenderEnvironment;
use crate::layout_backend::{self, GraphLayoutBackend};
use crate::{Error, LayoutOptions, RenderCapability, RenderCapabilityPolicy, family};
use merman_core::{
    CompatibilityPolicy, MermaidEngine, ParseOptions, presentation::SourcePresentationConfig,
};
use merman_model::family::{DiagramFamilyId as Id, diagram_family_identities};
use serde_json::json;

const FLOW: &str = "flowchart LR\nA --> B";

fn engine(site: serde_json::Value) -> MermaidEngine {
    MermaidEngine::new()
        .with_compatibility_policy(CompatibilityPolicy::Mermaid13)
        .with_site_config(SourcePresentationConfig::from_value(site))
}

#[test]
fn explicit_backend_matrix_checks_planning_and_preparation() {
    use RenderCapability::{LayoutCytoscape, LayoutDagre, LayoutElk, LayoutShoal};
    for (backend, capability) in [
        ("shoal", LayoutShoal),
        ("dagre", LayoutDagre),
        ("elk", LayoutElk),
        ("cose-bilkent", LayoutCytoscape),
    ] {
        let engine = engine(json!({"layout": backend}));
        for (family, source) in [
            (Id::FLOWCHART, FLOW),
            (Id::CLASS, "classDiagram\nA --> B"),
            (Id::MINDMAP, "mindmap\n  root((Plan))\n    Task"),
            (
                Id::EVENT_MODELING,
                "eventmodeling\ntf 01 ui A\ntf 02 cmd B ->> 01",
            ),
            (Id::C4, "C4Context\nPerson(reader, \"Reader\")"),
            (Id::KANBAN, "kanban\n  Todo[Tasks]\n    item[Write]"),
            (Id::PIE, "pie\n\"Open\" : 1"),
            (Id::SEQUENCE, "sequenceDiagram\nAlice->>Bob: Hello"),
            (Id::JSON, "json\n{\"items\": 1}"),
        ] {
            let parsed = engine
                .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
                .unwrap()
                .unwrap()
                .into_presentation();
            let supported = match family {
                Id::FLOWCHART | Id::CLASS | Id::MINDMAP => true,
                Id::EVENT_MODELING | Id::C4 => backend == "shoal",
                _ => false,
            };
            let compiled = match capability {
                LayoutShoal => crate::layout_shoal_available(),
                LayoutDagre => crate::layout_dagre_available(),
                LayoutElk => crate::layout_elk_available(),
                LayoutCytoscape => crate::layout_cytoscape_available(),
                _ => unreachable!(),
            };
            for denied in [false, true] {
                let mut policy = RenderCapabilityPolicy::unrestricted();
                if denied {
                    policy = policy.with_denied(capability);
                }
                let session = RenderEnvironment::deterministic()
                    .with_capability_policy(policy)
                    .begin_session()
                    .unwrap();
                let plan = family::plan_render(&parsed, &session);
                let result = family::prepare(&parsed, &LayoutOptions::default(), session);
                let context = format!("{family} / {backend} / denied={denied}");
                if !supported {
                    for error in [plan.err(), result.err()] {
                        assert!(
                            matches!(&error, Some(Error::UnsupportedLayoutBackend {backend: actual, diagram_type})
                            if *actual == backend && *diagram_type == parsed.metadata().diagram_type),
                            "{context}: {error:?}"
                        );
                    }
                    continue;
                }
                let plan = plan.unwrap();
                assert_eq!(plan.family_id(), family);
                assert_eq!(plan.required_capabilities(), [capability], "{context}");
                assert_eq!(plan.is_ready(), compiled && !denied, "{context}");
                if !compiled || denied {
                    assert_eq!(plan.missing_capabilities(), [capability]);
                    assert!(
                        matches!(result, Err(Error::MissingCapability { capability: actual, .. })
                        if actual == capability),
                        "{context}"
                    );
                } else if backend == "cose-bilkent" && family != Id::MINDMAP {
                    assert!(
                        matches!(result, Err(Error::InvalidModel { message }) if message.contains("Root node is required")),
                        "{context}"
                    );
                } else {
                    result.unwrap_or_else(|error| panic!("{context}: {error}"));
                }
            }
        }
    }
}

#[test]
fn implicit_and_explicit_shoal_across_the_family_catalog() {
    let implicit = crate::test_support::presentation_config(json!({}));
    let explicit = crate::test_support::presentation_config(json!({"layout": "shoal"}));
    for (family, variant) in
        diagram_family_identities().filter(|(family, _)| family.selector.is_some())
    {
        let name = variant.id;
        let supported = matches!(
            family.id,
            Id::AGENTFLOW
                | Id::ARCHITECTURE
                | Id::BLOCK
                | Id::C4
                | Id::CLASS
                | Id::ER
                | Id::EVENT_MODELING
                | Id::MINDMAP
                | Id::REQUIREMENT
                | Id::STATE
                | Id::SWIMLANE
                | Id::USECASE
        ) || matches!(name, "flowchart" | "flowchart-v2");
        assert_eq!(
            family::supports_shoal_layout(family.id, name),
            supported,
            "{name}"
        );
        let default = layout_backend::resolve(family.id, name, &implicit).unwrap();
        let strict = layout_backend::resolve(family.id, name, &explicit);
        if name == "flowchart-elk" {
            assert!(matches!(default, GraphLayoutBackend::Elk(_)));
            assert_eq!(strict.unwrap(), default);
        } else if supported {
            assert_eq!(strict.unwrap(), GraphLayoutBackend::Shoal, "{name}");
        } else {
            assert_ne!(default, GraphLayoutBackend::Shoal, "{name}");
            assert!(
                matches!(strict, Err(Error::UnsupportedLayoutBackend {backend: "shoal", diagram_type}) if diagram_type == name),
                "{name}"
            );
        }
    }
}

#[test]
fn layout_precedence_includes_source_scope_and_forced_elk() {
    use RenderCapability::{LayoutDagre, LayoutElk, LayoutShoal};
    let site = json!({"layout":"shoal", "flowchart":{"layout":"dagre"}});
    for (body, expected) in [
        ("classDiagram\nA --> B", LayoutShoal),
        (FLOW, LayoutDagre),
        (
            "---\nconfig:\n  layout: elk\n---\nflowchart LR\nA --> B",
            LayoutElk,
        ),
        (
            "---\nconfig:\n  layout: elk\n  flowchart:\n    layout: shoal\n---\nflowchart LR\nA --> B",
            LayoutShoal,
        ),
        (
            "%%{init: {\"layout\":\"shoal\"}}%%\nflowchart LR\nA --> B",
            LayoutShoal,
        ),
        (
            "---\nconfig:\n  flowchart:\n    layout: shoal\n---\nflowchart-elk LR\nA --> B",
            LayoutElk,
        ),
    ] {
        let parsed = engine(site.clone())
            .parse_diagram_for_render_model_sync(body, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let plan = family::plan_render(&parsed, &session).unwrap();
        assert_eq!(plan.required_capabilities(), [expected], "{body}");
    }
}

#[test]
fn explicit_tidy_tree_is_mindmap_only_under_mermaid13() {
    for requested in ["tidy-tree", "tree"] {
        let eng = engine(json!({"layout": requested}));
        let mindmap = eng
            .parse_diagram_for_render_model_sync(
                "mindmap\n  root((Plan))\n    Task",
                ParseOptions::strict(),
            )
            .unwrap()
            .unwrap()
            .into_presentation();
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let plan = family::plan_render(&mindmap, &session).unwrap();
        assert!(plan.required_capabilities().is_empty(), "{requested}");
        assert!(family::prepare(&mindmap, &LayoutOptions::default(), session).is_ok());

        for (name, source) in [("pie", "pie\n\"A\" : 1"), ("flowchart", FLOW)] {
            let parsed = eng
                .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
                .unwrap()
                .unwrap()
                .into_presentation();
            let session = RenderEnvironment::deterministic().begin_session().unwrap();
            let plan_err = family::plan_render(&parsed, &session).unwrap_err();
            let prep_err = family::prepare(&parsed, &LayoutOptions::default(), session)
                .err()
                .expect("prepare must reject unsupported tidy-tree");
            for err in [plan_err, prep_err] {
                assert!(
                    matches!(
                        err,
                        Error::UnsupportedLayoutBackend {
                            backend: "tidy-tree",
                            ..
                        }
                    ),
                    "{requested} on {name}: {err:?}"
                );
            }
        }
    }
}
