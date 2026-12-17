use crate::{AsciiCapability, AsciiPrimaryProjection};
use merman_ascii_core::capability;
use std::sync::OnceLock;

/// Reports local terminal adapters for the selected canonical model families.
///
/// Shared model types do not merge language availability: Flowchart and Swimlane
/// have separate rows even though they use the same terminal projection.
pub fn ascii_capabilities() -> &'static [AsciiCapability] {
    static CAPABILITIES: OnceLock<Vec<AsciiCapability>> = OnceLock::new();
    CAPABILITIES.get_or_init(|| capability::collect_capabilities(local_handler_available))
}

pub(crate) fn capability_for_diagram_type(diagram_type: &str) -> Option<AsciiCapability> {
    capability::capability_for_diagram_type(ascii_capabilities(), diagram_type)
}

#[allow(
    clippy::match_like_matches_macro,
    reason = "Each arm has a distinct feature condition that only coincides in all-family builds."
)]
pub(crate) fn local_handler_available(diagram_type: &str) -> bool {
    let family = match diagram_type {
        "gitgraph" => "gitGraph",
        other => merman_model::family::diagram_type_family_kind(other).unwrap_or(other),
    };
    match family {
        "agentflow" => cfg!(feature = "diagram-agentflow"),
        "architecture" => cfg!(feature = "diagram-architecture"),
        "block" => cfg!(feature = "diagram-block"),
        "c4" => cfg!(feature = "diagram-c4"),
        "class" => cfg!(feature = "diagram-class"),
        "cynefin" => cfg!(feature = "diagram-cynefin"),
        "er" => cfg!(feature = "diagram-er"),
        "eventmodeling" => cfg!(feature = "diagram-event-modeling"),
        "flowchart" => cfg!(feature = "diagram-flowchart"),
        "gantt" => cfg!(feature = "diagram-gantt"),
        "gitGraph" => cfg!(feature = "diagram-git-graph"),
        "info" => cfg!(feature = "diagram-info"),
        "ishikawa" => cfg!(feature = "diagram-ishikawa"),
        "journey" => cfg!(feature = "diagram-journey"),
        "json" => cfg!(feature = "diagram-json"),
        "kanban" => cfg!(feature = "diagram-kanban"),
        "mindmap" => cfg!(feature = "diagram-mindmap"),
        "packet" => cfg!(feature = "diagram-packet"),
        "pie" => cfg!(feature = "diagram-pie"),
        "quadrantChart" => cfg!(feature = "diagram-quadrant-chart"),
        "radar" => cfg!(feature = "diagram-radar"),
        "railroad" => cfg!(feature = "diagram-railroad"),
        "requirement" => cfg!(feature = "diagram-requirement"),
        "sankey" => cfg!(feature = "diagram-sankey"),
        "sequence" => cfg!(feature = "diagram-sequence"),
        "state" => cfg!(feature = "diagram-state"),
        "swimlane" => cfg!(feature = "diagram-swimlane"),
        "timeline" => cfg!(feature = "diagram-timeline"),
        "treeView" => cfg!(feature = "diagram-tree-view"),
        "treemap" => cfg!(feature = "diagram-treemap"),
        "usecase" => cfg!(feature = "diagram-usecase"),
        "venn" => cfg!(feature = "diagram-venn"),
        "wardley" => cfg!(feature = "diagram-wardley"),
        "xychart" => cfg!(feature = "diagram-xychart"),
        "zenuml" => cfg!(feature = "diagram-zenuml"),
        _ => false,
    }
}

/// Returns the diagram type names compiled with ASCII rendering support in this build.
pub fn ascii_supported_diagram_types() -> &'static [&'static str] {
    static SUPPORTED: OnceLock<Vec<&'static str>> = OnceLock::new();
    SUPPORTED
        .get_or_init(|| {
            ascii_capabilities()
                .iter()
                .filter(|capability| capability.is_supported())
                .map(|capability| capability.diagram_type)
                .collect()
        })
        .as_slice()
}

/// Returns the supported diagram type names whose primary projection is 2D diagrammatic output.
pub fn ascii_diagrammatic_diagram_types() -> &'static [&'static str] {
    static DIAGRAMMATIC: OnceLock<Vec<&'static str>> = OnceLock::new();
    DIAGRAMMATIC
        .get_or_init(|| {
            ascii_capabilities()
                .iter()
                .filter(|capability| {
                    matches!(
                        capability.primary_projection,
                        AsciiPrimaryProjection::Diagrammatic
                    )
                })
                .map(|capability| capability.diagram_type)
                .collect()
        })
        .as_slice()
}

#[cfg(all(test, feature = "diagram-zenuml"))]
mod zenuml_tests {
    use super::*;
    use crate::{AsciiEvidenceKind, AsciiSemanticCoverage, AsciiSupportLevel};
    use merman_ascii_core::capability::{
        CANONICAL_LAYOUT_PROFILES, OUTPUT_ENCODINGS, PLAIN_FALLBACK_ENCODINGS,
        STRICT_GRAPH_PRESENTATIONS, TERMINAL_WIDTH_PROFILES,
    };

    #[test]
    fn zenuml_capability_admits_its_family_without_sequence() {
        let zenuml = capability_for_diagram_type("zenuml").expect("ZenUML capability");
        assert_eq!(
            zenuml.semantic_coverage,
            Some(AsciiSemanticCoverage::Partial)
        );
        assert_eq!(
            zenuml.primary_projection,
            AsciiPrimaryProjection::Diagrammatic
        );
        assert_eq!(zenuml.support_level, AsciiSupportLevel::Partial);
        assert!(zenuml.structured_text_fallback);
        assert_eq!(zenuml.layout_profiles, CANONICAL_LAYOUT_PROFILES);
        assert_eq!(zenuml.graph_presentations, STRICT_GRAPH_PRESENTATIONS);
        assert_eq!(zenuml.width_profiles, TERMINAL_WIDTH_PROFILES);
        assert_eq!(zenuml.encodings, OUTPUT_ENCODINGS);
        assert_eq!(zenuml.fallback_encodings, PLAIN_FALLBACK_ENCODINGS);
        assert!(ascii_supported_diagram_types().contains(&"zenuml"));
        assert!(ascii_diagrammatic_diagram_types().contains(&"zenuml"));
        if !cfg!(feature = "diagram-sequence") {
            assert!(!ascii_supported_diagram_types().contains(&"sequence"));
        }
        assert!(zenuml.evidence.iter().all(|evidence| matches!(
            evidence.kind,
            AsciiEvidenceKind::LocalSemanticProbe
                | AsciiEvidenceKind::SupportMatrix
                | AsciiEvidenceKind::GapRegistry
        )));
    }
}

#[cfg(all(test, feature = "all-diagrams"))]
mod tests {
    use super::*;
    use crate::{
        AsciiEvidenceKind, AsciiGraphPresentation, AsciiLayoutProfile, AsciiOutputEncoding,
        AsciiSemanticCoverage, AsciiSupportLevel, TerminalWidthProfile,
    };
    use merman_ascii_core::capability::{
        CORE_GRAPH_PRESENTATIONS, FLOWCHART_SEQUENCE_LAYOUT_PROFILES, OUTPUT_ENCODINGS,
        STRICT_GRAPH_PRESENTATIONS, TERMINAL_WIDTH_PROFILES,
    };
    use std::{collections::BTreeSet, fs, path::Path};

    const ALLOWED_EVIDENCE_ANCHORS: &[(&str, &str, &str)] = &[
        (
            "docs/rendering/ascii/ASCII_GAP_REGISTRY.md",
            "a-classer-010",
            r#"id="a-classer-010""#,
        ),
        (
            "docs/rendering/ascii/ASCII_GAP_REGISTRY.md",
            "a-state-010",
            r#"id="a-state-010""#,
        ),
        (
            "docs/rendering/ascii/ASCII_GAP_REGISTRY.md",
            "a-xy-010",
            r#"id="a-xy-010""#,
        ),
        (
            "docs/rendering/ascii/ASCII_REFERENCE_COMPARISON.md",
            "family-comparison",
            "## Family Comparison",
        ),
        (
            "docs/rendering/ascii/ASCII_REFERENCE_COMPARISON.md",
            "intentional-differences",
            "## Intentional Differences",
        ),
        (
            "docs/rendering/ASCII_SUPPORT_MATRIX.md",
            "capability-dimensions",
            "## Capability Dimensions",
        ),
        (
            "docs/rendering/ASCII_SUPPORT_MATRIX.md",
            "packet-bit-grid",
            "### Packet bit grid",
        ),
        (
            "docs/rendering/ASCII_SUPPORT_MATRIX.md",
            "structured-text-outputs",
            "## Structured-Text Outputs",
        ),
        (
            "docs/rendering/ASCII_SUPPORT_MATRIX.md",
            "unsupported-families",
            "## Unsupported Families",
        ),
    ];

    #[test]
    fn capabilities_cover_each_concrete_built_in_typed_family_once() {
        let capabilities = ascii_capabilities();
        let model_families = merman_model::family::model_family_capabilities();
        let capability_types = capabilities
            .iter()
            .map(|capability| capability.diagram_type)
            .collect::<BTreeSet<_>>();
        let model_types = model_families
            .iter()
            .filter(|family| family.has_model && family.logical_family_kind != "error")
            .map(|family| {
                merman_model::family::diagram_type_metadata_id(family.logical_family_kind).unwrap()
            })
            .collect::<BTreeSet<_>>();

        assert_eq!(capabilities.len(), 35);
        assert_eq!(capability_types.len(), capabilities.len());
        assert_eq!(capability_types, model_types);
        assert!(!capability_types.contains("error"));
        assert!(!capability_types.contains("custom-json"));
    }

    #[test]
    fn output_available_and_diagrammatic_lists_are_distinct_projections() {
        assert_eq!(
            ascii_supported_diagram_types(),
            &[
                "agentflow",
                "architecture",
                "block",
                "c4",
                "class",
                "cynefin",
                "er",
                "eventmodeling",
                "flowchart",
                "gantt",
                "gitgraph",
                "info",
                "ishikawa",
                "journey",
                "json",
                "kanban",
                "mindmap",
                "packet",
                "pie",
                "quadrantchart",
                "radar",
                "railroad",
                "requirement",
                "sankey",
                "sequence",
                "state",
                "swimlane",
                "timeline",
                "treeView",
                "treemap",
                "usecase",
                "venn",
                "wardley",
                "xychart",
                "zenuml",
            ]
        );
        assert_eq!(
            ascii_diagrammatic_diagram_types(),
            &[
                "agentflow",
                "architecture",
                "block",
                "c4",
                "class",
                "er",
                "flowchart",
                "gantt",
                "gitgraph",
                "packet",
                "pie",
                "requirement",
                "sequence",
                "state",
                "swimlane",
                "usecase",
                "xychart",
                "zenuml",
            ]
        );
    }

    #[test]
    fn capability_axes_admit_only_proven_layout_and_fallback_combinations() {
        for diagram_type in ["flowchart", "sequence"] {
            let capability = find(diagram_type);
            assert_eq!(
                capability.layout_profiles,
                &[
                    AsciiLayoutProfile::Canonical,
                    AsciiLayoutProfile::Compact,
                    AsciiLayoutProfile::Auto
                ]
            );
            assert_eq!(capability.width_profiles, TERMINAL_WIDTH_PROFILES);
            assert_eq!(capability.encodings, OUTPUT_ENCODINGS);
            assert_eq!(capability.fallback_encodings, &[AsciiOutputEncoding::Plain]);
            assert!(capability.supports_output(
                AsciiLayoutProfile::Compact,
                TerminalWidthProfile::Cjk,
                AsciiOutputEncoding::Ansi16,
            ));
            assert!(!capability.supports_fallback_encoding(AsciiOutputEncoding::Ansi16));
        }

        for diagram_type in [
            "state",
            "packet",
            "pie",
            "architecture",
            "block",
            "c4",
            "usecase",
            "requirement",
            "zenuml",
        ] {
            let capability = find(diagram_type);
            assert_eq!(capability.layout_profiles, &[AsciiLayoutProfile::Canonical]);
            assert!(!capability.supports_layout_profile(AsciiLayoutProfile::Compact));
            assert!(!capability.supports_layout_profile(AsciiLayoutProfile::Auto));
            assert_eq!(capability.width_profiles, TERMINAL_WIDTH_PROFILES);
            assert_eq!(capability.encodings, OUTPUT_ENCODINGS);
            assert_eq!(capability.fallback_encodings, &[AsciiOutputEncoding::Plain]);
        }

        let wardley = find("wardley");
        assert_eq!(wardley.layout_profiles, &[AsciiLayoutProfile::Canonical]);
        assert_eq!(wardley.width_profiles, TERMINAL_WIDTH_PROFILES);
        assert_eq!(wardley.encodings, OUTPUT_ENCODINGS);
        assert_eq!(wardley.fallback_encodings, &[AsciiOutputEncoding::Plain]);
        assert_eq!(wardley.graph_presentations, STRICT_GRAPH_PRESENTATIONS);
    }

    #[test]
    fn adaptive_graph_admission_is_limited_to_admitted_families() {
        for capability in ascii_capabilities() {
            if !capability.is_supported() {
                assert!(capability.graph_presentations.is_empty());
            } else if matches!(
                capability.diagram_type,
                "agentflow" | "flowchart" | "requirement" | "swimlane" | "state"
            ) {
                assert_eq!(capability.graph_presentations, CORE_GRAPH_PRESENTATIONS);
                assert!(capability.supports_graph_presentation(AsciiGraphPresentation::Adaptive));
            } else {
                assert_eq!(capability.graph_presentations, STRICT_GRAPH_PRESENTATIONS);
                assert!(!capability.supports_graph_presentation(AsciiGraphPresentation::Adaptive));
            }
        }
    }

    #[test]
    fn semantic_coverage_projection_and_fallback_are_independent() {
        let class = find("class");
        assert_eq!(
            class.semantic_coverage,
            Some(AsciiSemanticCoverage::Partial)
        );
        assert_eq!(
            class.primary_projection,
            AsciiPrimaryProjection::Diagrammatic
        );
        assert_eq!(class.support_level, AsciiSupportLevel::Partial);
        assert!(class.structured_text_fallback);

        let er = find("er");
        assert_eq!(er.semantic_coverage, Some(AsciiSemanticCoverage::Partial));
        assert_eq!(er.primary_projection, AsciiPrimaryProjection::Diagrammatic);
        assert_eq!(er.support_level, AsciiSupportLevel::Partial);
        assert!(er.structured_text_fallback);

        assert_eq!(find("flowchart").support_level, AsciiSupportLevel::Partial);
        assert_eq!(find("sequence").support_level, AsciiSupportLevel::Partial);
        assert_eq!(find("packet").support_level, AsciiSupportLevel::Partial);
        assert_eq!(
            find("packet").primary_projection,
            AsciiPrimaryProjection::Diagrammatic
        );
        let pie = find("pie");
        assert_eq!(pie.semantic_coverage, Some(AsciiSemanticCoverage::Partial));
        assert_eq!(pie.primary_projection, AsciiPrimaryProjection::Diagrammatic);
        assert_eq!(pie.support_level, AsciiSupportLevel::Partial);
        assert!(pie.structured_text_fallback);
        assert_eq!(pie.graph_presentations, STRICT_GRAPH_PRESENTATIONS);
        assert_eq!(find("treeView").support_level, AsciiSupportLevel::Summary);
        assert_eq!(find("gantt").support_level, AsciiSupportLevel::Partial);
        assert_eq!(
            find("gantt").primary_projection,
            AsciiPrimaryProjection::Diagrammatic
        );
        assert_eq!(find("xychart").support_level, AsciiSupportLevel::Partial);
        assert_eq!(find("gitgraph").support_level, AsciiSupportLevel::Partial);
        assert_eq!(
            find("gitgraph").primary_projection,
            AsciiPrimaryProjection::Diagrammatic
        );

        for diagram_type in [
            "cynefin",
            "eventmodeling",
            "info",
            "ishikawa",
            "journey",
            "json",
            "kanban",
            "mindmap",
            "quadrantchart",
            "radar",
            "railroad",
            "sankey",
            "timeline",
            "treeView",
            "treemap",
            "venn",
            "wardley",
        ] {
            let capability = find(diagram_type);
            assert_eq!(
                capability.primary_projection,
                AsciiPrimaryProjection::StructuredText
            );
            assert_eq!(
                capability.semantic_coverage,
                Some(AsciiSemanticCoverage::Partial)
            );
        }

        let zenuml = find("zenuml");
        assert_eq!(
            zenuml.semantic_coverage,
            Some(AsciiSemanticCoverage::Partial)
        );
        assert_eq!(
            zenuml.primary_projection,
            AsciiPrimaryProjection::Diagrammatic
        );
        assert_eq!(zenuml.support_level, AsciiSupportLevel::Partial);
        assert!(zenuml.structured_text_fallback);

        for capability in ascii_capabilities() {
            assert_eq!(capability.support_level, capability.derived_support_level());
            assert_eq!(
                capability.semantic_coverage.is_some(),
                !matches!(capability.primary_projection, AsciiPrimaryProjection::None),
                "{} has an invalid availability/coverage combination",
                capability.diagram_type
            );
        }
    }

    #[test]
    fn class_capability_discloses_scoped_namespace_facade_routing() {
        let class = find("class");

        assert!(class.supported_semantics.contains(
            &"readable sibling namespace, namespace-to-root, and nested namespace facade routing"
        ));
        assert!(
            class
                .supported_semantics
                .contains(&"length-framed namespace facade member identity")
        );
        assert!(
            class
                .limits
                .contains(&"dense or colliding cross-namespace relationships render as lossless relation summaries")
        );
    }

    #[test]
    fn class_and_er_capabilities_disclose_bounded_directed_channel_planning() {
        for (diagram_type, parser_test) in [
            (
                "class",
                "class_directed_cycles_share_topology_across_directions_and_declaration_order",
            ),
            (
                "er",
                "er_directed_cycles_share_topology_across_directions_and_declaration_order",
            ),
        ] {
            let capability = find(diagram_type);

            assert!(capability.supported_semantics.contains(
                &"directed component ranks and private channels for bounded cycles and DAG diamonds"
            ));
            assert!(capability.limits.contains(
                &"bounded private-channel search does not guarantee a route for every topology"
            ));
            assert!(
                capability
                    .evidence
                    .iter()
                    .any(|evidence| evidence.note.contains(parser_test)),
                "{diagram_type} should cite its parser-backed cycle and direction tests",
            );
            assert!(capability.evidence.iter().any(|evidence| {
                evidence.source.ends_with("graph/routing/tests/")
                    && evidence.note.contains("disjoint routes")
                    && evidence.note.contains("exact/N-1")
            }));
        }
    }

    #[test]
    fn beautiful_mermaid_prior_art_is_explicitly_classified() {
        for diagram_type in ["flowchart", "sequence", "class", "er", "state", "xychart"] {
            let capability = find(diagram_type);
            assert!(
                capability.evidence.iter().any(|evidence| matches!(
                    evidence.kind,
                    AsciiEvidenceKind::BeautifulMermaidPriorArt
                )),
                "{diagram_type} should keep beautiful-mermaid evidence classified"
            );
        }

        let flowchart = find("flowchart");
        assert!(flowchart.evidence.iter().any(|evidence| {
            matches!(evidence.kind, AsciiEvidenceKind::LocalAdvantage)
                && evidence.note.contains("true RL/BT")
        }));
        assert!(
            flowchart
                .supported_semantics
                .contains(&"terminal-cell wrapped node labels")
        );
        assert!(flowchart.evidence.iter().any(|evidence| {
            matches!(evidence.kind, AsciiEvidenceKind::LocalSemanticProbe)
                && evidence.source.ends_with("issue_53_long_node_labels.mmd")
        }));
    }

    #[test]
    fn every_capability_has_limits_and_evidence() {
        for capability in ascii_capabilities() {
            if capability.is_supported() {
                assert!(
                    !capability.supported_semantics.is_empty(),
                    "{} should document supported semantics",
                    capability.diagram_type
                );
            }
            assert!(
                !capability.limits.is_empty(),
                "{} should document important limits",
                capability.diagram_type
            );
            assert!(
                !capability.evidence.is_empty(),
                "{} should document evidence",
                capability.diagram_type
            );
        }
    }

    #[test]
    fn capability_evidence_uses_durable_repository_sources() {
        let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");

        for capability in ascii_capabilities() {
            for evidence in capability.evidence {
                assert!(
                    !evidence.source.starts_with("repo-ref/"),
                    "{} exposes ignored evidence source {}",
                    capability.diagram_type,
                    evidence.source
                );

                let (path, anchor) = evidence
                    .source
                    .split_once('#')
                    .map_or((evidence.source, None), |(path, anchor)| {
                        (path, Some(anchor))
                    });
                let target = workspace_root.join(path);
                assert!(
                    target.exists(),
                    "{} evidence source does not exist: {}",
                    capability.diagram_type,
                    evidence.source
                );

                let Some(anchor) = anchor else {
                    continue;
                };
                let marker = ALLOWED_EVIDENCE_ANCHORS
                    .iter()
                    .find_map(|(allowed_path, allowed_anchor, marker)| {
                        (*allowed_path == path && *allowed_anchor == anchor).then_some(*marker)
                    })
                    .unwrap_or_else(|| {
                        panic!(
                            "{} uses an unreviewed evidence anchor: {}",
                            capability.diagram_type, evidence.source
                        )
                    });
                let document = fs::read_to_string(&target).unwrap_or_else(|error| {
                    panic!(
                        "failed to read evidence source {}: {error}",
                        target.display()
                    )
                });
                assert!(
                    document.contains(marker),
                    "{} evidence anchor is missing from {}",
                    capability.diagram_type,
                    evidence.source
                );
            }
        }
    }

    #[test]
    fn gantt_capability_claims_only_disclosed_constraint_semantics() {
        let gantt = find("gantt");

        assert!(gantt.supported_semantics.iter().any(|semantic| {
            semantic.contains("typed start and end constraints")
                && semantic.contains("dependency ids")
        }));
        assert!(
            !gantt
                .limits
                .iter()
                .any(|limit| limit.contains("dependency source expressions"))
        );
    }

    #[test]
    fn sectioned_structured_text_capabilities_disclose_injective_field_framing() {
        for diagram_type in ["journey", "timeline"] {
            assert!(
                find(diagram_type)
                    .supported_semantics
                    .contains(&"length-framed authored report fields"),
                "{diagram_type} should disclose its injective StructuredText field ownership",
            );
        }
        assert!(
            find("gantt")
                .supported_semantics
                .contains(&"quoted authored report fields")
        );
    }

    #[test]
    fn hierarchy_structured_text_capabilities_disclose_injective_field_framing() {
        for diagram_type in ["kanban", "mindmap", "treeView"] {
            assert!(
                find(diagram_type)
                    .supported_semantics
                    .contains(&"length-framed authored report fields"),
                "{diagram_type} should disclose its injective StructuredText field ownership",
            );
        }

        assert!(
            find("mindmap")
                .supported_semantics
                .contains(&"ASCII and Unicode tree connectors")
        );
        assert!(
            find("kanban")
                .supported_semantics
                .contains(&"group parent ownership disclosure")
        );
    }

    #[test]
    fn gitgraph_capability_discloses_direct_model_commit_type_validation() {
        assert!(
            find("gitgraph")
                .limits
                .contains(&"unknown direct-model commit types are rejected")
        );
    }

    #[test]
    fn sequence_capability_claims_participant_bounded_control_frames() {
        let sequence = find("sequence");

        assert!(
            sequence
                .supported_semantics
                .contains(&"participant-bounded nested control frames")
        );
    }

    #[test]
    fn er_capability_discloses_presentation_metadata_omission() {
        let er = find("er");

        assert!(er.limits.iter().any(|limit| {
            limit.contains("accessibility")
                && limit.contains("Mermaid diagram source comments")
                && limit.contains("styling")
                && limit.contains("intentionally omitted")
        }));
        assert!(
            !er.limits
                .iter()
                .any(|limit| limit.contains("attribute comments"))
        );
        assert!(
            er.supported_semantics
                .iter()
                .any(|semantic| semantic.contains("attribute comments"))
        );
    }

    #[test]
    fn xychart_capability_discloses_injective_fields_and_direct_model_boundaries() {
        let xychart = find("xychart");

        assert!(xychart.structured_text_fallback);
        assert!(
            xychart
                .supported_semantics
                .contains(&"length-framed exact data labels and semantic disclosure")
        );
        assert!(
            xychart
                .supported_semantics
                .contains(&"length-framed empty-chart metadata disclosure")
        );
        assert!(
            xychart
                .limits
                .contains(&"unknown direct-model orientations and band y-axes are rejected")
        );
        assert!(xychart.limits.iter().any(|limit| {
            limit.contains("accessibility title and description metadata")
                && limit.contains("intentionally omitted")
        }));
    }

    #[test]
    fn railroad_dialects_resolve_to_railroad_and_swimlane_has_dedicated_evidence() {
        for dialect in ["railroad", "railroadEbnf", "railroadAbnf", "railroadPeg"] {
            let cap = capability_for_diagram_type(dialect)
                .unwrap_or_else(|| panic!("expected capability record for {dialect}"));
            assert_eq!(cap.diagram_type, "railroad");
            assert!(cap.is_supported());
            assert_eq!(
                cap.primary_projection,
                AsciiPrimaryProjection::StructuredText
            );
        }

        let swimlane = find("swimlane");
        assert_eq!(swimlane.display_name, "Swimlane");
        assert_eq!(swimlane.layout_profiles, FLOWCHART_SEQUENCE_LAYOUT_PROFILES);
        assert_eq!(swimlane.graph_presentations, CORE_GRAPH_PRESENTATIONS);
        assert!(
            swimlane
                .supported_semantics
                .iter()
                .any(|item| item.contains("swimlane")),
            "swimlane should carry dedicated swimlane semantics"
        );
        assert!(
            swimlane
                .evidence
                .iter()
                .all(|ev| !matches!(ev.kind, AsciiEvidenceKind::MermaidAsciiOracle)),
            "swimlane should not clone Flowchart oracle evidence"
        );
    }

    fn find(diagram_type: &str) -> AsciiCapability {
        ascii_capabilities()
            .iter()
            .copied()
            .find(|capability| capability.diagram_type == diagram_type)
            .unwrap_or_else(|| panic!("missing ASCII capability for {diagram_type}"))
    }
}
