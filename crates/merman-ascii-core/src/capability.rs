use crate::options::{AsciiGraphPresentation, AsciiLayoutProfile, TerminalWidthProfile};
use crate::output::AsciiOutputEncoding;

pub const CANONICAL_LAYOUT_PROFILES: &[AsciiLayoutProfile] = &[AsciiLayoutProfile::Canonical];
pub const STRICT_GRAPH_PRESENTATIONS: &[AsciiGraphPresentation] = &[AsciiGraphPresentation::Strict];
pub const CORE_GRAPH_PRESENTATIONS: &[AsciiGraphPresentation] = &[
    AsciiGraphPresentation::Strict,
    AsciiGraphPresentation::Adaptive,
];
pub const FLOWCHART_SEQUENCE_LAYOUT_PROFILES: &[AsciiLayoutProfile] = &[
    AsciiLayoutProfile::Canonical,
    AsciiLayoutProfile::Compact,
    AsciiLayoutProfile::Auto,
];
pub const TERMINAL_WIDTH_PROFILES: &[TerminalWidthProfile] =
    &[TerminalWidthProfile::Unicode, TerminalWidthProfile::Cjk];
pub const OUTPUT_ENCODINGS: &[AsciiOutputEncoding] = &[
    AsciiOutputEncoding::Plain,
    AsciiOutputEncoding::Ansi16,
    AsciiOutputEncoding::Ansi256,
    AsciiOutputEncoding::TrueColor,
    AsciiOutputEncoding::Html,
];
pub const PLAIN_FALLBACK_ENCODINGS: &[AsciiOutputEncoding] = &[AsciiOutputEncoding::Plain];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum AsciiSupportLevel {
    Full,
    Partial,
    Summary,
    Unsupported,
}

impl AsciiSupportLevel {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Partial => "partial",
            Self::Summary => "summary",
            Self::Unsupported => "unsupported",
        }
    }

    pub const fn is_supported(self) -> bool {
        !matches!(self, Self::Unsupported)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum AsciiSemanticCoverage {
    Full,
    Partial,
}

impl AsciiSemanticCoverage {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Partial => "partial",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum AsciiPrimaryProjection {
    Diagrammatic,
    StructuredText,
    None,
}

impl AsciiPrimaryProjection {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Diagrammatic => "diagrammatic",
            Self::StructuredText => "structured_text",
            Self::None => "none",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum AsciiEvidenceKind {
    MermaidAsciiOracle,
    BeautifulMermaidPriorArt,
    LocalSemanticProbe,
    LocalAdvantage,
    SupportMatrix,
    GapRegistry,
}

impl AsciiEvidenceKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MermaidAsciiOracle => "mermaid_ascii_oracle",
            Self::BeautifulMermaidPriorArt => "beautiful_mermaid_prior_art",
            Self::LocalSemanticProbe => "local_semantic_probe",
            Self::LocalAdvantage => "local_advantage",
            Self::SupportMatrix => "support_matrix",
            Self::GapRegistry => "gap_registry",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AsciiCapabilityEvidence {
    pub kind: AsciiEvidenceKind,
    pub source: &'static str,
    pub note: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct AsciiCapability {
    pub diagram_type: &'static str,
    pub display_name: &'static str,
    pub semantic_coverage: Option<AsciiSemanticCoverage>,
    pub primary_projection: AsciiPrimaryProjection,
    pub structured_text_fallback: bool,
    /// Layout profiles admitted for this diagram family.
    pub layout_profiles: &'static [AsciiLayoutProfile],
    /// Graph presentation policies admitted for this diagram family.
    pub graph_presentations: &'static [AsciiGraphPresentation],
    /// Terminal display-width conventions admitted for this diagram family.
    pub width_profiles: &'static [TerminalWidthProfile],
    /// Encoded output representations admitted for primary output.
    pub encodings: &'static [AsciiOutputEncoding],
    /// Encoded representations that can carry a complete overflow fallback.
    pub fallback_encodings: &'static [AsciiOutputEncoding],
    /// Compatibility view derived from semantic coverage and the primary projection.
    pub support_level: AsciiSupportLevel,
    pub supported_semantics: &'static [&'static str],
    pub limits: &'static [&'static str],
    pub evidence: &'static [AsciiCapabilityEvidence],
}

impl AsciiCapability {
    fn from_definition(definition: AsciiCapabilityDefinition) -> Self {
        let support_level =
            derive_support_level(definition.semantic_coverage, definition.primary_projection);
        let supported = definition.semantic_coverage.is_some();
        let layout_profiles = if !supported {
            &[]
        } else {
            match definition.diagram_type {
                "flowchart" | "sequence" | "swimlane" => FLOWCHART_SEQUENCE_LAYOUT_PROFILES,
                _ => CANONICAL_LAYOUT_PROFILES,
            }
        };
        let width_profiles = if supported {
            TERMINAL_WIDTH_PROFILES
        } else {
            &[]
        };
        let graph_presentations = match definition.diagram_type {
            _ if !supported => &[],
            "agentflow" | "flowchart" | "requirement" | "swimlane" | "state" if supported => {
                CORE_GRAPH_PRESENTATIONS
            }
            _ => STRICT_GRAPH_PRESENTATIONS,
        };
        let encodings = if supported { OUTPUT_ENCODINGS } else { &[] };
        let fallback_encodings = if supported && definition.structured_text_fallback {
            PLAIN_FALLBACK_ENCODINGS
        } else {
            &[]
        };
        Self {
            diagram_type: definition.diagram_type,
            display_name: definition.display_name,
            semantic_coverage: definition.semantic_coverage,
            primary_projection: definition.primary_projection,
            structured_text_fallback: definition.structured_text_fallback,
            layout_profiles,
            graph_presentations,
            width_profiles,
            encodings,
            fallback_encodings,
            support_level,
            supported_semantics: definition.supported_semantics,
            limits: definition.limits,
            evidence: definition.evidence,
        }
    }

    fn unsupported(diagram_type: &'static str) -> Self {
        Self::from_definition(AsciiCapabilityDefinition {
            diagram_type,
            display_name: diagram_type,
            semantic_coverage: None,
            primary_projection: AsciiPrimaryProjection::None,
            structured_text_fallback: false,
            supported_semantics: &[],
            limits: &["no terminal projection is available"],
            evidence: &[AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::SupportMatrix,
                source: "docs/rendering/ASCII_SUPPORT_MATRIX.md#unsupported-families",
                note: "the total capability matrix records this typed family as unsupported",
            }],
        })
    }

    pub const fn derived_support_level(self) -> AsciiSupportLevel {
        derive_support_level(self.semantic_coverage, self.primary_projection)
    }

    pub const fn is_supported(self) -> bool {
        self.semantic_coverage.is_some()
    }

    #[must_use]
    pub fn supports_layout_profile(self, profile: AsciiLayoutProfile) -> bool {
        self.layout_profiles.contains(&profile)
    }

    #[must_use]
    pub fn supports_graph_presentation(self, presentation: AsciiGraphPresentation) -> bool {
        self.graph_presentations.contains(&presentation)
    }

    #[must_use]
    pub fn supports_width_profile(self, profile: TerminalWidthProfile) -> bool {
        self.width_profiles.contains(&profile)
    }

    #[must_use]
    pub fn supports_encoding(self, encoding: AsciiOutputEncoding) -> bool {
        self.encodings.contains(&encoding)
    }

    #[must_use]
    pub fn supports_fallback_encoding(self, encoding: AsciiOutputEncoding) -> bool {
        self.fallback_encodings.contains(&encoding)
    }

    /// Returns whether the independent primary-output axes form an admitted request.
    #[must_use]
    pub fn supports_output(
        self,
        layout_profile: AsciiLayoutProfile,
        width_profile: TerminalWidthProfile,
        encoding: AsciiOutputEncoding,
    ) -> bool {
        self.supports_layout_profile(layout_profile)
            && self.supports_width_profile(width_profile)
            && self.supports_encoding(encoding)
    }
}

const fn derive_support_level(
    semantic_coverage: Option<AsciiSemanticCoverage>,
    primary_projection: AsciiPrimaryProjection,
) -> AsciiSupportLevel {
    match (semantic_coverage, primary_projection) {
        (Some(_), AsciiPrimaryProjection::StructuredText) => AsciiSupportLevel::Summary,
        (Some(AsciiSemanticCoverage::Full), AsciiPrimaryProjection::Diagrammatic) => {
            AsciiSupportLevel::Full
        }
        (Some(AsciiSemanticCoverage::Partial), AsciiPrimaryProjection::Diagrammatic) => {
            AsciiSupportLevel::Partial
        }
        _ => AsciiSupportLevel::Unsupported,
    }
}

#[derive(Debug, Clone, Copy)]
struct AsciiCapabilityDefinition {
    diagram_type: &'static str,
    display_name: &'static str,
    semantic_coverage: Option<AsciiSemanticCoverage>,
    primary_projection: AsciiPrimaryProjection,
    structured_text_fallback: bool,
    supported_semantics: &'static [&'static str],
    limits: &'static [&'static str],
    evidence: &'static [AsciiCapabilityEvidence],
}

const ASCII_CAPABILITY_DEFINITIONS: &[AsciiCapabilityDefinition] = &[
    AsciiCapabilityDefinition {
        diagram_type: "agentflow",
        display_name: "Agentflow",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &[
            "distinct task, tool, input, reference-document, action, decision, and connector roles",
            "sequence arrows, headless dotted references, and failure cross markers",
            "expanded flow containers, nesting, local directions, and global node ownership",
            "group membership, node roles, labels, and connector names in text views",
            "node properties and labelled relationships in reading order",
        ],
        limits: &[
            "semantic metadata, collapsed views, unsupported shapes, and ambiguous containment use StructuredText primaries",
            "collapsed groups use a text view of their members and relationships",
            "terminal shapes approximate browser geometry and do not execute tools or resolve connectorRef metadata",
            "Adaptive may use a Plain text view when spatial routing fails",
        ],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii/tests/agentflow_model.rs",
                note: "parser-backed roles, operators, scopes, metadata, viewport, resource and cancellation coverage",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::SupportMatrix,
                source: "docs/rendering/ascii/AGENTFLOW_SUPPORT.md",
                note: "spatial admission and readable group and node summaries",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "architecture",
        display_name: "Architecture",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &[
            "canonical services, junctions, nested groups, and typed relationships",
            "independent declared source and target sides and arrow ownership",
            "group endpoints anchored to their owning service rather than arbitrary group members",
            "ordered row and column alignment constraints with explicit conflict classification",
            "group membership, icon names, and labelled connections in text views",
        ],
        limits: &[
            "terminal frames approximate service shapes and omit graphical icons",
            "conflicting detached geometry can produce a structured text view",
            "Canonical layout and Strict graph presentation only; no universal spatial extent guarantee",
            "Plain fallback lists groups, nodes, and connections under the same resource limits",
        ],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii/tests/architecture_model.rs",
                note: "declared sides, group anchors, alignment, and operation boundaries",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::SupportMatrix,
                source: "docs/rendering/ascii/ARCHITECTURE_SUPPORT.md",
                note: "spatial admission and Architecture text views",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "block",
        display_name: "Block",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &[
            "family-owned terminal columns and authored column spans",
            "ordered rows and explicit spacer cells",
            "nested composite block frames",
            "independent source and target markers, strokes, and edge labels",
            "block identifiers, labels, and connections in width fallback",
        ],
        limits: &[
            "terminal geometry approximates browser shapes",
            "non-spatial numeric columns and spans require explicit diagnostics",
            "bounded routing may reject dense or colliding fixed-grid relationships",
            "the text view omits spacer cells, styling, and accessibility metadata",
        ],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii/tests/block_model.rs",
                note: "parser-backed terminal column, span, nesting, edge, and resource contracts",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::SupportMatrix,
                source: "docs/rendering/ascii/BLOCK_SUPPORT.md",
                note: "family-owned fixed-grid support and diagnostic boundaries",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "c4",
        display_name: "C4",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &[
            "Context, Container, Component, Dynamic, and Deployment views",
            "declaration-order rows with family-owned shape and boundary column counts",
            "distinct shape aliases, role-labelled rectangles, and nested boundary frames",
            "shape-first alias resolution and explicit boundary relationship endpoints",
            "independent source and target arrowheads and final-order Dynamic numbering",
            "shape technologies and descriptions in text views",
            "labelled relationships between aliases",
        ],
        limits: &[
            "terminal rectangles approximate C4 shapes and omit browser styling",
            "synthetic global boundaries are omitted",
            "ambiguous, unresolved, cyclic, or non-spatial detached models can use structured text",
            "direction-suffixed relation names do not force cardinal ports in the pinned C4 renderer",
            "strict routing may reject dense fixed-row scenes",
        ],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii/tests/c4_model.rs",
                note: "view identity, row layout, nesting, markers, resources, and cancellation",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::SupportMatrix,
                source: "docs/rendering/ascii/C4_SUPPORT.md",
                note: "C4 spatial admission and text views",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "class",
        display_name: "Class",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &[
            "class boxes",
            "members and methods",
            "annotations and notes",
            "common relationship markers",
            "independent source and target relationship markers",
            "endpoint labels",
            "top-down, bottom-up, left-right, and right-left directions",
            "namespace containers",
            "namespace-qualified endpoint aliases",
            "namespace-internal class and note relationship routing",
            "readable sibling namespace, namespace-to-root, and nested namespace facade routing",
            "member labels on routes that cross namespace boundaries",
            "self-relation loops",
            "bounded iterative relation-layer sweeps",
            "directed component ranks and private channels for bounded cycles and DAG diamonds",
            "routed relation lanes",
            "independent relation components",
            "lossless crossing, port-fit, route, and overlay collision summaries",
        ],
        limits: &[
            "dense or colliding cross-namespace relationships render as lossless relation summaries",
            "parallel relationship lanes whose ports do not fit render as lossless relation summaries",
            "dense or collision-prone relation scenes can summarize",
            "bounded private-channel search does not guarantee a route for every topology",
        ],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::BeautifulMermaidPriorArt,
                source: "docs/rendering/ascii/ASCII_REFERENCE_COMPARISON.md#family-comparison",
                note: "class compartments, annotations, and relationship coverage are capability prior art",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii/tests/testdata/local-semantic/class/",
                note: "local fixtures assert typed class semantics instead of copied reference spacing",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii/tests/class_model.rs",
                note: "class_directed_cycles_share_topology_across_directions_and_declaration_order and class_diamond_uses_directed_ranks_in_every_direction cover directed rings and DAG ranks",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii-graph/src/graph/routing/tests/",
                note: "shared scene tests cover disjoint routes, exact/N-1 work admission, and cancellation",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::GapRegistry,
                source: "docs/rendering/ascii/ASCII_GAP_REGISTRY.md#a-classer-010",
                note: "routed and summary layouts in the graph gap registry",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "er",
        display_name: "ER",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &[
            "entity boxes",
            "attributes, key tokens, and attribute comments",
            "relationship labels",
            "cardinality markers",
            "parent diamond cardinality markers",
            "nested ER group frames and typed group endpoints",
            "actual member identity disclosure for group facade routes",
            "identifying relationships",
            "top-down, bottom-up, left-right, and right-left directions",
            "self-relationship loops",
            "bounded iterative relation-layer sweeps",
            "directed component ranks and private channels for bounded cycles and DAG diamonds",
            "routed relation lanes",
            "independent relation components",
            "lossless crossing, port-fit, route, and overlay collision summaries",
        ],
        limits: &[
            "parallel relationship lanes whose ports do not fit render as lossless relation summaries",
            "complex cyclic or collision-prone topology can summarize",
            "bounded private-channel search does not guarantee a route for every topology",
            "unknown cardinality markers are unsupported",
            "unknown relationship identity kinds are unsupported",
            "ancestor/member relationships use typed summaries alongside group geometry",
            "duplicate groups, ambiguous ownership, and shadowed forward-reference endpoints are unsupported",
            "accessibility, Mermaid diagram source comments, and styling metadata are intentionally omitted from terminal output",
        ],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::BeautifulMermaidPriorArt,
                source: "docs/rendering/ascii/ASCII_REFERENCE_COMPARISON.md#family-comparison",
                note: "ER attributes, relationships, and cardinalities are capability prior art",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii/tests/testdata/local-semantic/er/",
                note: "local fixtures assert entity, attribute, cardinality, and summary semantics",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii/tests/er_model.rs",
                note: "er_directed_cycles_share_topology_across_directions_and_declaration_order and er_diamond_uses_directed_ranks_and_private_relationship_labels cover directed rings and DAG ranks",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii-graph/src/graph/routing/tests/",
                note: "shared scene tests cover disjoint routes, exact/N-1 work admission, and cancellation",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::GapRegistry,
                source: "docs/rendering/ascii/ASCII_GAP_REGISTRY.md#a-classer-010",
                note: "routed and summary layouts in the graph gap registry",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "flowchart",
        display_name: "Flowchart / graph",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &[
            "root directions",
            "boxed nodes and common shapes",
            "explicit type compartments for admitted uncommon shapes",
            "icon and image metadata as complete terminal text",
            "terminal-cell wrapped node labels",
            "edge labels",
            "open dotted and thick edges",
            "subgraphs and nested groups",
            "boundary-aware routes",
            "terminal color roles",
        ],
        limits: &[
            "icon glyphs and image pixels are not rendered; asset metadata is disclosed as text",
            "fixed control shapes reject asset metadata rather than hiding it",
            "callbacks and links are not terminal output",
            "some uncommon route shapes are approximate",
        ],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::MermaidAsciiOracle,
                source: "crates/merman-ascii/tests/testdata/mermaid-ascii/",
                note: "copied graph fixtures preserve an exact subset plus named renderable semantic differences",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::BeautifulMermaidPriorArt,
                source: "docs/rendering/ascii/ASCII_REFERENCE_COMPARISON.md#family-comparison",
                note: "graph ASCII shape and disconnected-layout tests are capability prior art",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalAdvantage,
                source: "docs/rendering/ascii/ASCII_REFERENCE_COMPARISON.md#intentional-differences",
                note: "true RL/BT handling is a local semantic target, not a beautiful-mermaid capability",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii/tests/testdata/local-semantic/flowchart/issue_53_long_node_labels.mmd",
                note: "Issue #53 verifies terminal-cell wrapping before node sizing while preserving labels and topology",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "gantt",
        display_name: "Gantt",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &[
            "titles",
            "sections",
            "tasks",
            "task identifiers in schedule text",
            "typed start and end constraints with dependency ids in schedule text",
            "resolved and adjusted end times",
            "dates",
            "task status flags",
            "time-of-day precision",
            "deterministic date formatting",
            "task names and ordered section headings",
            "shared elapsed-time axis over resolved task intervals",
            "scheduled-midpoint milestones and visible-end task bars",
            "independent done, active and critical status badges",
            "vertical guides, composite status labels, and an in-range today marker using the operation clock",
        ],
        limits: &[
            "task bars and vertical guides are rounded to terminal cells; collapsed intervals use a marker",
            "terminal timelines use a shared elapsed-time scale and omit calendar tick styling",
            "links and click callbacks are inert",
            "duplicate or empty task ids are rejected",
        ],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii/tests/gantt_timeline.rs",
                note: "aligned time axis, milestones, sections, viewport and resource contracts",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::SupportMatrix,
                source: "docs/rendering/ascii/GANTT_SUPPORT.md",
                note: "timeline admission and readable schedules",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "gitgraph",
        display_name: "GitGraph",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &[
            "commits",
            "branches",
            "merges",
            "tags",
            "cherry-picks",
            "parent topology",
            "explicit merge id and type overrides",
            "ordering",
            "fixed branch tracks in LR, TB, and BT directions",
            "crossings distinct from ancestry junctions",
            "branch names, commit identifiers, messages, tags, and parents in the text view",
        ],
        limits: &[
            "parallel commits and ambiguous or non-tip routes use a text summary",
            "text summaries identify cherry-pick sources separately from parents",
            "branch heads and creation points absent from the model are not inferred",
            "unknown direct-model commit types are rejected",
        ],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii/tests/git_graph_tracks.rs",
                note: "parser-backed direction, topology, identity, width, and encoding probes",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::SupportMatrix,
                source: "docs/rendering/ascii/GITGRAPH_SUPPORT.md",
                note: "branch tracks, ancestry, and text summaries",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "journey",
        display_name: "Journey",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &["sectioned task ratings, actors and section averages"],
        limits: &["ratings use discrete terminal cells"],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii-structured/src/journey.rs",
                note: "the family adapter renders sectioned task ratings, actors and section averages",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::SupportMatrix,
                source: "docs/rendering/ASCII_SUPPORT_MATRIX.md#diagrammatic-families",
                note: "the support matrix describes terminal layout and reading fallback",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "json",
        display_name: "JSON / YAML",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &[
            "ordered JSON and YAML trees with explicit folds, expansion, and collapseDepth",
        ],
        limits: &["browser styles and color swatches are omitted"],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii-structured/src/json.rs",
                note: "the family adapter renders foldable JSON and YAML trees with ordered keys and values",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::SupportMatrix,
                source: "docs/rendering/ASCII_SUPPORT_MATRIX.md#diagrammatic-families",
                note: "the support matrix describes terminal layout and reading fallback",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "kanban",
        display_name: "Kanban",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &["board columns with grouped cards and assignments"],
        limits: &["nested groups share the available column width"],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii-structured/src/kanban.rs",
                note: "the family adapter renders board columns with grouped cards and assignments",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::SupportMatrix,
                source: "docs/rendering/ASCII_SUPPORT_MATRIX.md#diagrammatic-families",
                note: "the support matrix describes terminal layout and reading fallback",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "mindmap",
        display_name: "Mindmap",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &["branching node labels with ASCII and Unicode tree connectors"],
        limits: &["node shapes use terminal glyphs"],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii-structured/src/mindmap.rs",
                note: "the family adapter renders branching node labels with ASCII and Unicode tree connectors",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::SupportMatrix,
                source: "docs/rendering/ASCII_SUPPORT_MATRIX.md#diagrammatic-families",
                note: "the support matrix describes terminal layout and reading fallback",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "packet",
        display_name: "Packet",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &[
            "fixed two-terminal-cell bit grid",
            "exact bit positions, gaps, and cross-row field splitting",
            "ascending and descending bit order",
            "optional bit-number display",
            "source packet.bitsPerRow, packet.bitOrder, and packet.showBits configuration",
            "absolute bit offsets and field labels with a compact legend for narrow cells",
        ],
        limits: &[
            "the terminal grid supports 1 to 64 bits per row and uses compact row ranges for large offsets",
            "borrowed render_model defaults to 32 bits per row, ascending order, and visible bit numbers",
            "unsupported row widths, invalid coordinates or bit counts, overlaps, and out-of-order fields use structured text",
            "narrow fields use '*' with a label and bit range in the legend",
            "stored DB bits can differ from inclusive range width after upstream row splitting and are preserved without correction",
            "visual styling beyond terminal borders is not represented",
        ],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii/tests/packet_grid.rs",
                note: "bit positions, configuration, viewport, encoding, and resource checks",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii/tests/new_family_models.rs",
                note: "typed-model compatibility tests retain packet ranges, DB bit counts, and injective labels",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::SupportMatrix,
                source: "docs/rendering/ASCII_SUPPORT_MATRIX.md#packet-bit-grid",
                note: "supported grid geometry and text summaries for unsupported ranges",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "pie",
        display_name: "Pie",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &[
            "category labels and percentage bars on a shared scale of 10 to 50 terminal cells",
            "exact numeric values beside bars when showData is enabled",
            "title and categories in model order",
            "Plain fallback lists category labels and values",
        ],
        limits: &[
            "percent bars approximate Pie proportions rather than browser slice geometry",
            "diagrammatic admission requires nonempty finite nonnegative values with a positive total",
            "empty, all-zero, non-finite, or negative data use a text summary with a reason",
            "positive values quantized below one bar cell are explicitly marked; no category is filtered",
            "percentages are rounded to tenths and bars to terminal cells or fractional glyphs",
            "only Canonical layout and Strict graph presentation are admitted",
        ],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii/tests/pie_model.rs",
                note: "percent bars, numeric labels, direct-model admission, viewports, encodings, and resource coverage",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::SupportMatrix,
                source: "docs/rendering/ascii/PIE_SUPPORT.md",
                note: "percent bars and readable category lists",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "requirement",
        display_name: "Requirement",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &[
            "one shared endpoint graph with R requirement and N element reading keys",
            "all six requirement types with identifiers, text, risk, and verification method",
            "element types and document references",
            "full contains, copies, derives, satisfies, verifies, refines, and traces labels",
            "solid contains relationships with a source circle and no target arrow",
            "dotted non-contains relationships with a target arrow",
            "top-down, bottom-up, left-right, and right-left directions",
            "typed relationships between named endpoints",
        ],
        limits: &[
            "ambiguous or duplicate names, unresolved endpoints, and unknown relation kinds or directions use StructuredText primaries",
            "terminal geometry approximates browser nodes and does not paint CSS or resolve document references",
            "Adaptive can select a Plain text view for dense scenes",
            "text views omit styles and accessibility metadata",
        ],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii/tests/requirement_model.rs",
                note: "shared endpoints, typed relations, text views, viewports, and resource coverage",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::SupportMatrix,
                source: "docs/rendering/ascii/REQUIREMENT_SUPPORT.md",
                note: "spatial admission and readable requirements",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "sequence",
        display_name: "Sequence",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &[
            "participants",
            "Mermaid-valid spaced and Unicode participant identifiers",
            "headless, filled, cross, point, bidirectional, and half-arrow messages",
            "central endpoint decorations",
            "notes",
            "lifecycles",
            "actor boxes",
            "participant-bounded nested control frames",
            "diagram-wide empty boxes",
            "sequence box inner padding",
            "all-participant boxes around dynamic lifecycle content",
            "optional mirrored actors",
            "terminal color roles",
        ],
        limits: &["actor presentation metadata and links are accepted but intentionally omitted"],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::MermaidAsciiOracle,
                source: "crates/merman-ascii/tests/testdata/mermaid-ascii/sequence/",
                note: "copied sequence fixtures keep the admitted byte-level oracle stable",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::BeautifulMermaidPriorArt,
                source: "docs/rendering/ascii/ASCII_REFERENCE_COMPARISON.md#family-comparison",
                note: "sequence parser and block-layout cases are capability prior art",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii/tests/testdata/local-semantic/sequence/",
                note: "local fixtures assert message, frame, and note semantics",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "state",
        display_name: "State",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &[
            "states",
            "start and end nodes",
            "transitions",
            "notes",
            "choice fork and join-like nodes",
            "composite groups",
            "terminal color roles",
        ],
        limits: &[
            "some presentation metadata is omitted",
            "future state shape variants need explicit support rules",
        ],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::BeautifulMermaidPriorArt,
                source: "docs/rendering/ascii/ASCII_REFERENCE_COMPARISON.md#family-comparison",
                note: "state-oriented ASCII shape ideas are prior art, not a byte oracle",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii/tests/testdata/local-semantic/state/",
                note: "local fixtures assert composite and wide-label state behavior",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::GapRegistry,
                source: "docs/rendering/ascii/ASCII_GAP_REGISTRY.md#a-state-010",
                note: "remaining state presentation metadata is explicitly tracked",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "swimlane",
        display_name: "Swimlane",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &[
            "swimlane lane subgraphs and nested groups",
            "root directions",
            "boxed nodes and common shapes",
            "terminal-cell wrapped node labels",
            "cross-lane and intra-lane edge routing with edge labels",
            "open dotted and thick edges",
            "terminal color roles",
        ],
        limits: &[
            "swimlane diagrams render through the Flowchart terminal graph projection rather than fixed-band lane headers",
            "icon glyphs and image pixels are not rendered; asset metadata is disclosed as text",
            "callbacks and links are not terminal output",
        ],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::SupportMatrix,
                source: "docs/rendering/ASCII_SUPPORT_MATRIX.md#capability-dimensions",
                note: "Swimlane shares the Flowchart terminal projection with Canonical/Compact/Auto and Strict/Adaptive admission",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii/tests/flowchart_model.rs",
                note: "local Flowchart projection tests exercise subgraphs, directions, wrapping, and terminal color roles shared by Swimlane",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "timeline",
        display_name: "Timeline",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &[
            "section tracks with ordered milestones and events in LR or TD direction",
        ],
        limits: &["LR tracks stack vertically when their labels exceed the viewport"],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii-structured/src/timeline.rs",
                note: "the family adapter renders section tracks with ordered milestones and events",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::SupportMatrix,
                source: "docs/rendering/ASCII_SUPPORT_MATRIX.md#diagrammatic-families",
                note: "the support matrix describes terminal layout and reading fallback",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "treeView",
        display_name: "TreeView",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &["directory and file trees with branch connectors"],
        limits: &["icons and styles depend on terminal glyphs"],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii-structured/src/tree_view.rs",
                note: "the family adapter renders directory and file trees with branch connectors",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::SupportMatrix,
                source: "docs/rendering/ASCII_SUPPORT_MATRIX.md#diagrammatic-families",
                note: "the support matrix describes terminal layout and reading fallback",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "usecase",
        display_name: "Usecase",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &[
            "distinct actor, use-case, boundary, package, and note roles",
            "association, include, extend, and generalization relationship identity",
            "independent endpoint markers and dotted relationships",
            "top-down, bottom-up, left-right, and right-left directions",
            "boundary membership and note attachment",
            "ordered JSON tables with typed paths, literal values, and non-finite number metadata",
            "boundary members, node labels, relationships, notes, and JSON paths in width fallback",
        ],
        limits: &[
            "terminal role presentation approximates browser actor and ellipse geometry",
            "JSON tables retain indexed array paths and quoted strings rather than browser cell geometry",
            "bounded routing may reject dense or colliding compound relationships",
            "text views omit styling, animation, and accessibility metadata",
        ],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii/tests/usecase_model.rs",
                note: "parser-backed family roles, relationship identity, scopes, viewports, and resources",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::SupportMatrix,
                source: "docs/rendering/ascii/USECASE_SUPPORT.md",
                note: "family-owned role projection and bounded route admission",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "xychart",
        display_name: "XYChart",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &[
            "model-owned x/y sample coordinates and point labels",
            "parser-produced x coordinates derived from typed axes, categories, and sample order",
            "band and linear axes with compact scale-aware ticks",
            "grouped bar, topology-resolved line, and mixed plots",
            "horizontal and vertical orientation",
            "titles and axes",
            "legends",
            "values beside bars or in series rows when show_data_label is enabled or point_labels are supplied",
            "joint line topology with distinct series markers and shared sample cells",
            "structured empty-chart summary with declared axes and series names",
            "configurable plot dimensions",
        ],
        limits: &[
            "empty charts use a structured text summary",
            "coordinates and values are quantized to terminal cells",
            "overlapping line samples use X and series markers repeat after six series",
            "line paths can obscure bars in shared cells",
            "unknown direct-model orientations and band y-axes are rejected",
            "accessibility title and description metadata are intentionally omitted from terminal output",
        ],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::BeautifulMermaidPriorArt,
                source: "docs/rendering/ascii/ASCII_REFERENCE_COMPARISON.md#family-comparison",
                note: "XYChart ASCII and legend behavior are capability prior art",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii/tests/xychart_model.rs",
                note: "sample positions, grouped lanes, missing samples, line paths, empty charts, collisions, labels, and resource limits",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::GapRegistry,
                source: "docs/rendering/ascii/ASCII_GAP_REGISTRY.md#a-xy-010",
                note: "shared line topology retains sample ownership; terminal quantization, dense bars, and marker reuse remain explicit compact-layout limits",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "zenuml",
        display_name: "ZenUML",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &[
            "participant lifelines in declaration order",
            "synchronous, asynchronous, return, self, creation, and nested call paths",
            "nested control frames with sections, participant group heading bands, references, and dividers",
            "messages and nested statements in reading order for narrow viewports",
        ],
        limits: &[
            "invalid references, groups, identities, or lifecycles can produce a structured text view",
            "terminal lifelines and control frames omit browser styling",
            "Canonical layout and Strict graph presentation only; no universal dense-scene or spatial extent guarantee",
            "resource/allocation failures, cancellation, and deadlines remain errors under unchanged budgets; width fallback is Plain-only",
        ],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii/tests/zenuml_model.rs",
                note: "messages, control flow, identity, viewport, resource, and cancellation contracts",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman/tests/ascii_api.rs",
                note: "ZenUML scenes and Plain text fallback across canonical and presentation adapters",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::SupportMatrix,
                source: "docs/rendering/ascii/ZENUML_SUPPORT.md",
                note: "borrowed ZenUML models and spatial admission",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "cynefin",
        display_name: "Cynefin",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &["five domain boxes with items and transitions"],
        limits: &["transitions appear below the domain grid"],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii-structured/src/cynefin.rs",
                note: "the family adapter renders five domain boxes with items and transitions",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::SupportMatrix,
                source: "docs/rendering/ASCII_SUPPORT_MATRIX.md#diagrammatic-families",
                note: "the support matrix describes terminal layout and reading fallback",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "eventmodeling",
        display_name: "Event Modeling",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &["frame cards, dependency arrows, return paths, and data entities"],
        limits: &["wide sequences can exceed the viewport"],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii-structured/src/event_modeling.rs",
                note: "the family adapter renders frame cards and dependencies across entity lanes",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::SupportMatrix,
                source: "docs/rendering/ASCII_SUPPORT_MATRIX.md#diagrammatic-families",
                note: "the support matrix describes terminal layout and reading fallback",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "info",
        display_name: "Info",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::StructuredText,
        structured_text_fallback: true,
        supported_semantics: &["Mermaid version with an optional showInfo prefix"],
        limits: &["does not emit styled browser banner SVG geometry"],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii-structured/src/info.rs",
                note: "unit tests cover showInfo disclosure and resource budgets",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::SupportMatrix,
                source: "docs/rendering/ASCII_SUPPORT_MATRIX.md#structured-text-outputs",
                note: "support matrix classifies Info as structured-text output",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "ishikawa",
        display_name: "Ishikawa",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &["cause branches along a fishbone spine"],
        limits: &["branch spacing follows terminal cell widths"],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii-structured/src/ishikawa.rs",
                note: "the family adapter renders cause branches along a fishbone spine",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::SupportMatrix,
                source: "docs/rendering/ASCII_SUPPORT_MATRIX.md#diagrammatic-families",
                note: "the support matrix describes terminal layout and reading fallback",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "quadrantchart",
        display_name: "Quadrant",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &["quadrant grid with axes and plotted points"],
        limits: &["nearby coordinates can share a cell"],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii-structured/src/quadrant_chart.rs",
                note: "the family adapter renders quadrant grid with axes and plotted points",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::SupportMatrix,
                source: "docs/rendering/ASCII_SUPPORT_MATRIX.md#diagrammatic-families",
                note: "the support matrix describes terminal layout and reading fallback",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "radar",
        display_name: "Radar",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &["axis and series comparison bars"],
        limits: &["bars use a common scale in terminal cells"],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii-structured/src/radar.rs",
                note: "the family adapter renders axis and series comparison bars",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::SupportMatrix,
                source: "docs/rendering/ASCII_SUPPORT_MATRIX.md#diagrammatic-families",
                note: "the support matrix describes terminal layout and reading fallback",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "railroad",
        display_name: "Railroad",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &["grammar tracks with choices and repetition bounds"],
        limits: &["nested alternatives can produce wide tracks"],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii-structured/src/railroad.rs",
                note: "the family adapter renders grammar tracks with choices and repetition bounds",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::SupportMatrix,
                source: "docs/rendering/ASCII_SUPPORT_MATRIX.md#diagrammatic-families",
                note: "the support matrix describes terminal layout and reading fallback",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "sankey",
        display_name: "Sankey",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &[
            "directed flows with labels, values, and a list for interleaved targets",
        ],
        limits: &["shared routes can overlap at terminal resolution"],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii-structured/src/sankey.rs",
                note: "the family adapter renders directed flows with labels and values",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::SupportMatrix,
                source: "docs/rendering/ASCII_SUPPORT_MATRIX.md#diagrammatic-families",
                note: "the support matrix describes terminal layout and reading fallback",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "treemap",
        display_name: "Treemap",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &["nested rectangles with labels and values"],
        limits: &["small regions have limited space for labels"],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii-structured/src/treemap.rs",
                note: "the family adapter renders nested rectangles with labels and values",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::SupportMatrix,
                source: "docs/rendering/ASCII_SUPPORT_MATRIX.md#diagrammatic-families",
                note: "the support matrix describes terminal layout and reading fallback",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "venn",
        display_name: "Venn",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &["set membership and intersection size bars"],
        limits: &["bar lengths approximate relative sizes"],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii-structured/src/venn.rs",
                note: "the family adapter renders set membership and intersection size bars",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::SupportMatrix,
                source: "docs/rendering/ASCII_SUPPORT_MATRIX.md#diagrammatic-families",
                note: "the support matrix describes terminal layout and reading fallback",
            },
        ],
    },
    AsciiCapabilityDefinition {
        diagram_type: "wardley",
        display_name: "Wardley",
        semantic_coverage: Some(AsciiSemanticCoverage::Partial),
        primary_projection: AsciiPrimaryProjection::Diagrammatic,
        structured_text_fallback: true,
        supported_semantics: &["value chain and evolution map with positioned components"],
        limits: &["coordinates are rounded to terminal cells"],
        evidence: &[
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::LocalSemanticProbe,
                source: "crates/merman-ascii-structured/src/wardley.rs",
                note: "the family adapter renders value chain and evolution map with positioned components",
            },
            AsciiCapabilityEvidence {
                kind: AsciiEvidenceKind::SupportMatrix,
                source: "docs/rendering/ASCII_SUPPORT_MATRIX.md#diagrammatic-families",
                note: "the support matrix describes terminal layout and reading fallback",
            },
        ],
    },
];

/// Builds a terminal capability table using the adapters available to the caller.
pub fn collect_capabilities(
    local_handler_available: impl Fn(&str) -> bool,
) -> Vec<AsciiCapability> {
    let mut capabilities = Vec::new();
    for family in merman_model::family::model_family_capabilities() {
        let diagram_type = capability_diagram_type(
            merman_model::family::diagram_type_metadata_id(family.logical_family_kind)
                .unwrap_or(family.logical_family_kind),
        );
        if !family.has_model
            || diagram_type == "error"
            || capabilities
                .iter()
                .any(|entry: &AsciiCapability| entry.diagram_type == diagram_type)
        {
            continue;
        }
        let capability = ASCII_CAPABILITY_DEFINITIONS
            .iter()
            .find(|definition| definition.diagram_type == diagram_type)
            .or_else(|| {
                let render_id = family
                    .render_model_kind
                    .and_then(merman_model::family::diagram_type_metadata_id)
                    .map(capability_diagram_type)?;
                ASCII_CAPABILITY_DEFINITIONS
                    .iter()
                    .find(|definition| definition.diagram_type == render_id)
            })
            .filter(|_| local_handler_available(family.logical_family_kind))
            .copied()
            .map(|definition| {
                let mut capability = AsciiCapability::from_definition(definition);
                capability.diagram_type = diagram_type;
                capability
            })
            .unwrap_or_else(|| AsciiCapability::unsupported(diagram_type));
        capabilities.push(capability);
    }
    capabilities.sort_by_key(|capability| capability.diagram_type);
    capabilities
}

pub fn capability_for_diagram_type(
    capabilities: &[AsciiCapability],
    diagram_type: &str,
) -> Option<AsciiCapability> {
    let metadata_id =
        merman_model::family::diagram_type_metadata_id(diagram_type).unwrap_or(diagram_type);
    let metadata_id = match metadata_id {
        "gitGraph" => "gitgraph",
        "railroadEbnf" | "railroadAbnf" | "railroadPeg" => "railroad",
        other => other,
    };
    capabilities
        .iter()
        .find(|capability| capability.diagram_type == metadata_id)
        .copied()
}

fn capability_diagram_type(logical_family: &'static str) -> &'static str {
    match logical_family {
        "gitGraph" | "GitGraph" | "gitgraph" => "gitgraph",
        other => other,
    }
}
