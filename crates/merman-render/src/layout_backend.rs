//! Family-aware loader selection, before session capability admission.

use crate::config::ConfigLookup;
use crate::{Error, Result};
use merman_model::family::DiagramFamilyId;
use merman_model::presentation::PresentationConfig;
pub(crate) use merman_render_core::layout_backend::{ElkRootAlgorithm, GraphLayoutBackend};
use serde_json::Value;

#[cfg(any(
    feature = "diagram-class",
    feature = "diagram-er",
    feature = "diagram-requirement",
    feature = "diagram-state",
    feature = "diagram-usecase"
))]
pub(crate) fn rootless_layout_providers(
    session: Option<&crate::environment::RenderSession>,
) -> merman_render_core::layout_backend::RootlessLayoutProviders<'_> {
    let dagre = crate::layout_dagre_available();
    merman_render_core::layout_backend::RootlessLayoutProviders {
        dagre,
        elk: crate::layout_elk_available(),
        allow_dagre_retry: session.map_or(dagre, |session| {
            session.supports_capability(crate::RenderCapability::LayoutDagre)
        }),
        operation_context: session.map(|session| session.operation_context()),
    }
}

#[cfg(all(test, feature = "layout-elk"))]
pub(crate) fn diagnostic_elk_algorithm(config: &(impl ConfigLookup + ?Sized)) -> ElkRootAlgorithm {
    ElkRootAlgorithm::from_name(requested_layout(config)).unwrap_or(ElkRootAlgorithm::Layered)
}

fn requested_layout(config: &(impl ConfigLookup + ?Sized)) -> &str {
    config.get("layout").and_then(Value::as_str).unwrap_or("")
}

pub(crate) trait LayoutConfig: ConfigLookup {
    fn owns_layout(&self, diagram_type: &str) -> bool;
}

impl LayoutConfig for PresentationConfig {
    fn owns_layout(&self, diagram_type: &str) -> bool {
        self.explicit_config_owns_path("layout")
            || merman_model::family::find_variant(diagram_type)
                .and_then(|(family, _)| family.config)
                .is_some_and(|section| {
                    self.explicit_config_owns_path(&format!("{}.layout", section.namespace))
                })
    }
}

impl LayoutConfig for Value {
    fn owns_layout(&self, _: &str) -> bool {
        self.get("layout").is_some()
    }
}

fn explicit_mermaid_layout(family: DiagramFamilyId, requested: &str) -> Option<&'static str> {
    let backend = match requested {
        "grid" => "grid",
        "layered" => "layered",
        _ => return None,
    };
    matches!(
        family,
        DiagramFamilyId::AGENTFLOW
            | DiagramFamilyId::CLASS
            | DiagramFamilyId::ER
            | DiagramFamilyId::FLOWCHART
            | DiagramFamilyId::MINDMAP
            | DiagramFamilyId::REQUIREMENT
            | DiagramFamilyId::STATE
            | DiagramFamilyId::SWIMLANE
            | DiagramFamilyId::USECASE
    )
    .then_some(backend)
}

/// A fixed backend is the family route when the benchmark site option has no effect.
/// Unavailable or rejected selectable backends must go through normal admission.
#[cfg(feature = "benchmark-stages")]
pub(crate) fn benchmark_fixed_layout(
    family: DiagramFamilyId,
    requested: &str,
) -> Option<GraphLayoutBackend> {
    use GraphLayoutBackend as Backend;

    if explicit_mermaid_layout(family, requested).is_some() {
        return None;
    }
    match family {
        DiagramFamilyId::AGENTFLOW
        | DiagramFamilyId::CLASS
        | DiagramFamilyId::ER
        | DiagramFamilyId::FLOWCHART
        | DiagramFamilyId::MINDMAP
        | DiagramFamilyId::REQUIREMENT
        | DiagramFamilyId::STATE
        | DiagramFamilyId::USECASE => None,
        DiagramFamilyId::ARCHITECTURE
        | DiagramFamilyId::BLOCK
        | DiagramFamilyId::C4
        | DiagramFamilyId::EVENT_MODELING
        | DiagramFamilyId::SWIMLANE
            if requested == "shoal" =>
        {
            None
        }
        DiagramFamilyId::ARCHITECTURE => Some(Backend::CoseBilkent),
        DiagramFamilyId::SWIMLANE => Some(Backend::Swimlane),
        _ => Some(Backend::Native),
    }
}

pub(crate) fn resolve(
    family: DiagramFamilyId,
    diagram_type: &str,
    config: &(impl LayoutConfig + ?Sized),
) -> Result<GraphLayoutBackend> {
    use GraphLayoutBackend as Backend;

    let strict = config.compatibility_policy().is_mermaid_13();
    let forced_elk = strict && diagram_type == "flowchart-elk";
    let requested = if forced_elk {
        "elk"
    } else {
        requested_layout(config)
    };
    if let Some(backend) = explicit_mermaid_layout(family, requested) {
        return match backend {
            "grid" if crate::layout_grid_available() => Ok(Backend::Grid),
            "layered" if crate::layout_layered_available() => Ok(Backend::Layered),
            _ => Err(Error::UnsupportedLayoutBackend {
                backend,
                diagram_type: diagram_type.to_owned(),
            }),
        };
    }
    if strict
        && (forced_elk || config.owns_layout(diagram_type))
        && let Some(backend) = resolve_explicit_v13(family, diagram_type, requested)?
    {
        return Ok(backend);
    }
    if requested == "shoal" {
        if supports_shoal(family, diagram_type) {
            return Ok(Backend::Shoal);
        }
        if family == DiagramFamilyId::FLOWCHART {
            return Err(Error::UnsupportedLayoutBackend {
                backend: "shoal",
                diagram_type: diagram_type.to_owned(),
            });
        }
    }

    let elk = if !strict && requested == "elk.layered" {
        None
    } else {
        ElkRootAlgorithm::from_name(requested)
    };
    Ok(match family {
        DiagramFamilyId::ARCHITECTURE => Backend::CoseBilkent,
        DiagramFamilyId::MINDMAP => match requested {
            "dagre" => Backend::Dagre,
            "swimlane" => Backend::Swimlane,
            "tidy-tree" | "tree" => Backend::TidyTree,
            _ => match elk {
                Some(algorithm) if crate::layout_elk_available() => Backend::Elk(algorithm),
                _ if crate::layout_cytoscape_available() => Backend::CoseBilkent,
                Some(algorithm) if !crate::layout_dagre_available() => Backend::Elk(algorithm),
                _ => Backend::Dagre,
            },
        },
        DiagramFamilyId::SWIMLANE => Backend::Swimlane,
        DiagramFamilyId::ER if requested == "swimlane" => Backend::Swimlane,
        DiagramFamilyId::AGENTFLOW
        | DiagramFamilyId::CLASS
        | DiagramFamilyId::ER
        | DiagramFamilyId::FLOWCHART
        | DiagramFamilyId::REQUIREMENT
        | DiagramFamilyId::STATE
        | DiagramFamilyId::USECASE => match elk {
            Some(algorithm)
                if crate::layout_elk_available() || !crate::layout_dagre_available() =>
            {
                Backend::Elk(algorithm)
            }
            _ if requested == "cose-bilkent"
                && (crate::layout_cytoscape_available() || !crate::layout_dagre_available()) =>
            {
                Backend::CoseBilkent
            }
            _ => Backend::Dagre,
        },
        _ => Backend::Native,
    })
}

fn resolve_explicit_v13(
    family: DiagramFamilyId,
    diagram_type: &str,
    requested: &str,
) -> Result<Option<GraphLayoutBackend>> {
    use GraphLayoutBackend as Backend;

    let graph = matches!(
        family,
        DiagramFamilyId::AGENTFLOW
            | DiagramFamilyId::CLASS
            | DiagramFamilyId::ER
            | DiagramFamilyId::FLOWCHART
            | DiagramFamilyId::MINDMAP
            | DiagramFamilyId::REQUIREMENT
            | DiagramFamilyId::STATE
            | DiagramFamilyId::USECASE
    );
    let unsupported = |backend| Error::UnsupportedLayoutBackend {
        backend,
        diagram_type: diagram_type.to_owned(),
    };
    Ok(Some(match requested {
        "dagre" if graph => Backend::Dagre,
        "dagre" => return Err(unsupported("dagre")),
        "cose-bilkent" if graph || family == DiagramFamilyId::ARCHITECTURE => Backend::CoseBilkent,
        "cose-bilkent" => return Err(unsupported("cose-bilkent")),
        "shoal" if supports_shoal(family, diagram_type) => Backend::Shoal,
        "shoal" => return Err(unsupported("shoal")),
        "tidy-tree" | "tree" if family == DiagramFamilyId::MINDMAP => Backend::TidyTree,
        "tidy-tree" | "tree" => return Err(unsupported("tidy-tree")),
        "grid" => return Err(unsupported("grid")),
        "layered" => return Err(unsupported("layered")),
        "tala" => return Err(unsupported("tala")),
        "flowchart-elk" if family == DiagramFamilyId::FLOWCHART => {
            Backend::Elk(ElkRootAlgorithm::Layered)
        }
        "flowchart-elk" => return Err(unsupported("elk")),
        name if name == "elk" || name.starts_with("elk.") => {
            let algorithm = ElkRootAlgorithm::from_name(name)
                .filter(|_| graph)
                .ok_or_else(|| unsupported("elk"))?;
            Backend::Elk(algorithm)
        }
        _ => return Ok(None),
    }))
}

pub(crate) fn supports_shoal(family: DiagramFamilyId, diagram_type: &str) -> bool {
    matches!(
        family,
        DiagramFamilyId::ARCHITECTURE
            | DiagramFamilyId::BLOCK
            | DiagramFamilyId::C4
            | DiagramFamilyId::AGENTFLOW
            | DiagramFamilyId::CLASS
            | DiagramFamilyId::ER
            | DiagramFamilyId::EVENT_MODELING
            | DiagramFamilyId::MINDMAP
            | DiagramFamilyId::REQUIREMENT
            | DiagramFamilyId::STATE
            | DiagramFamilyId::SWIMLANE
            | DiagramFamilyId::USECASE
    ) || (family == DiagramFamilyId::FLOWCHART
        && matches!(diagram_type, "flowchart" | "flowchart-v2"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RenderCapability;
    use GraphLayoutBackend as Backend;
    use merman_model::config::CompatibilityPolicy;
    use merman_model::presentation::FrozenPresentationConfigParts;
    use serde_json::json;

    fn legacy_layout(requested: &str) -> PresentationConfig {
        let parts = FrozenPresentationConfigParts::new(merman_model::MermaidConfig::from_value(
            json!({"layout": requested}),
        ))
        .with_compatibility_policy(CompatibilityPolicy::Mermaid12);
        PresentationConfig::try_from_frozen_parts_controlled(
            parts,
            &merman_model::resources::InputResourcePolicy::default(),
            &merman_model::OperationControl::new(),
        )
        .unwrap()
        .unwrap()
    }

    fn flowchart(requested: &str) -> Backend {
        resolve(
            DiagramFamilyId::FLOWCHART,
            "flowchart-v2",
            &legacy_layout(requested),
        )
        .unwrap()
    }

    #[test]
    fn preserves_the_selected_registered_elk_algorithm() {
        let expected_elk = |algorithm| {
            if crate::layout_elk_available() || !crate::layout_dagre_available() {
                Backend::Elk(algorithm)
            } else {
                Backend::Dagre
            }
        };
        for (name, algorithm) in [
            ("elk", ElkRootAlgorithm::Layered),
            ("elk.stress", ElkRootAlgorithm::Stress),
            ("elk.force", ElkRootAlgorithm::Force),
            ("elk.mrtree", ElkRootAlgorithm::MrTree),
            ("elk.sporeOverlap", ElkRootAlgorithm::SporeOverlap),
            ("elk.box", ElkRootAlgorithm::Box),
            ("elk.rectpacking", ElkRootAlgorithm::Rectpacking),
        ] {
            assert_eq!(flowchart(name), expected_elk(algorithm), "{name}");
        }
        // Under Mermaid12 (ADR-0107), `elk.layered` is ignored and falls back to Dagre.
        for name in [
            "dagre",
            "elk.layered",
            "elk.radial",
            "elk.sporeoverlap",
            "ELK",
            "unknown",
            "",
        ] {
            assert_eq!(flowchart(name), Backend::Dagre, "{name}");
        }
        // Under Mermaid13, `elk.layered` selects the registered ELK layered algorithm.
        let strict_parts = FrozenPresentationConfigParts::new(
            merman_model::MermaidConfig::from_value(json!({"layout": "elk.layered"})),
        )
        .with_compatibility_policy(CompatibilityPolicy::Mermaid13);
        let strict_cfg = PresentationConfig::try_from_frozen_parts_controlled(
            strict_parts,
            &merman_model::resources::InputResourcePolicy::default(),
            &merman_model::OperationControl::new(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            resolve(DiagramFamilyId::FLOWCHART, "flowchart-v2", &strict_cfg).unwrap(),
            expected_elk(ElkRootAlgorithm::Layered),
            "mermaid13 elk.layered"
        );
    }

    #[test]
    fn native_and_rootless_families_apply_their_own_registration() {
        let swimlane = json!({"layout": "swimlane"});
        for (family, diagram_type, expected) in [
            (DiagramFamilyId::ER, "er", Backend::Swimlane),
            (DiagramFamilyId::SWIMLANE, "flowchart-v2", Backend::Swimlane),
            (DiagramFamilyId::FLOWCHART, "flowchart-v2", Backend::Dagre),
            (DiagramFamilyId::BLOCK, "block", Backend::Native),
            (
                DiagramFamilyId::ARCHITECTURE,
                "architecture",
                Backend::CoseBilkent,
            ),
        ] {
            assert_eq!(resolve(family, diagram_type, &swimlane).unwrap(), expected);
        }
        let cose = flowchart("cose-bilkent");
        if crate::layout_cytoscape_available() {
            assert_eq!(cose, Backend::CoseBilkent);
            assert!(
                matches!(cose.validate_rootless_graph(), Err(Error::InvalidModel { message }) if message.contains("Root node is required"))
            );
        } else if crate::layout_dagre_available() {
            assert_eq!(cose, Backend::Dagre);
            cose.validate_rootless_graph().unwrap();
        } else {
            assert_eq!(
                cose.required_capability(),
                Some(RenderCapability::LayoutCytoscape)
            );
        }
    }

    #[test]
    fn mermaid_layouts_apply_only_to_families_with_registered_adapters() {
        for requested in ["grid", "layered"] {
            let config = legacy_layout(requested);
            for (family, diagram_type) in [
                (DiagramFamilyId::AGENTFLOW, "agentflow"),
                (DiagramFamilyId::CLASS, "classDiagram"),
                (DiagramFamilyId::ER, "er"),
                (DiagramFamilyId::FLOWCHART, "flowchart-v2"),
                (DiagramFamilyId::MINDMAP, "mindmap"),
                (DiagramFamilyId::REQUIREMENT, "requirement"),
                (DiagramFamilyId::STATE, "stateDiagram"),
                (DiagramFamilyId::SWIMLANE, "swimlane"),
                (DiagramFamilyId::USECASE, "usecase"),
            ] {
                let available = match requested {
                    "grid" if crate::layout_grid_available() => Some(Backend::Grid),
                    "layered" if crate::layout_layered_available() => Some(Backend::Layered),
                    _ => None,
                };
                if let Some(backend) = available {
                    assert_eq!(resolve(family, diagram_type, &config).unwrap(), backend);
                    continue;
                }
                assert!(matches!(
                    resolve(family, diagram_type, &config),
                    Err(Error::UnsupportedLayoutBackend { backend, diagram_type: actual })
                        if backend == requested && actual == diagram_type
                ));
                #[cfg(feature = "benchmark-stages")]
                assert_eq!(benchmark_fixed_layout(family, requested), None);
            }
            assert_eq!(
                resolve(DiagramFamilyId::ARCHITECTURE, "architecture", &config).unwrap(),
                Backend::CoseBilkent
            );
            assert_eq!(
                resolve(DiagramFamilyId::BLOCK, "block", &config).unwrap(),
                Backend::Native
            );
        }
    }

    #[test]
    fn mermaid13_keeps_explicit_backends_without_registration_fallback() {
        for (requested, expected) in [
            ("dagre", Backend::Dagre),
            ("elk", Backend::Elk(ElkRootAlgorithm::Layered)),
            ("elk.layered", Backend::Elk(ElkRootAlgorithm::Layered)),
            ("elk.force", Backend::Elk(ElkRootAlgorithm::Force)),
            ("cose-bilkent", Backend::CoseBilkent),
            ("shoal", Backend::Shoal),
        ] {
            let config = crate::test_support::presentation_config(json!({"layout": requested}));
            assert_eq!(
                resolve(DiagramFamilyId::FLOWCHART, "flowchart-v2", &config).unwrap(),
                expected
            );
        }
        let config = json!({});
        assert_eq!(
            resolve(DiagramFamilyId::FLOWCHART, "flowchart-elk", &config).unwrap(),
            Backend::Elk(ElkRootAlgorithm::Layered)
        );
        assert!(!supports_shoal(DiagramFamilyId::FLOWCHART, "flowchart-elk"));
    }

    #[test]
    fn mermaid13_rejects_unsupported_requests_but_accepts_the_mindmap_tree_alias() {
        for (family, diagram_type, requested, backend) in [
            (
                DiagramFamilyId::FLOWCHART,
                "flowchart-v2",
                "elk.radial",
                "elk",
            ),
            (DiagramFamilyId::FLOWCHART, "flowchart-v2", "tala", "tala"),
            (DiagramFamilyId::PIE, "pie", "shoal", "shoal"),
            (DiagramFamilyId::BLOCK, "block", "grid", "grid"),
            (
                DiagramFamilyId::ARCHITECTURE,
                "architecture",
                "layered",
                "layered",
            ),
        ] {
            assert!(matches!(
                resolve(family, diagram_type, &json!({"layout": requested})),
                Err(Error::UnsupportedLayoutBackend { backend: actual, .. }) if actual == backend
            ));
        }
        for (family, diagram_type) in [
            (DiagramFamilyId::MINDMAP, "mindmap"),
            (DiagramFamilyId::EVENT_MODELING, "eventmodeling"),
        ] {
            assert_eq!(
                resolve(family, diagram_type, &json!({"layout": "shoal"})).unwrap(),
                Backend::Shoal
            );
        }
        assert_eq!(
            resolve(
                DiagramFamilyId::MINDMAP,
                "mindmap",
                &json!({"layout": "tree"})
            )
            .unwrap(),
            Backend::TidyTree
        );
    }
}
