//! Structured Cargo feature-matrix verification.

use super::artifact_profiles::{ArtifactCheckProfile, CargoPackage};
use crate::XtaskError;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::process::Command;

#[allow(dead_code)]
mod capability_contract {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../merman-bindings-core/src/generated/capability_surface.rs"
    ));
}

const TRANSPORT_TARGETS: &[(&str, &str)] = &[
    ("merman-android-jni", "native"),
    ("merman-ffi", "native"),
    ("merman-typst-plugin", "typst"),
    ("merman-uniffi", "native"),
    ("merman-wasi", "native"),
    ("merman-wasm", "web"),
];
const HOST_TRANSPORT_PACKAGES: &[&str] = &["merman-ffi", "merman-uniffi"];
const EMPTY_DEFAULT_PACKAGES: &[&str] = &[
    "dugong-graphlib",
    "merman-analysis",
    "merman-android-jni",
    "merman-ascii",
    "merman-ascii-core",
    "merman-ascii-graph",
    "merman-ascii-sequence",
    "merman-ascii-structured",
    "merman-bindings-core",
    "merman-editor-core",
    "merman-export",
    "merman-ffi",
    "merman-fs-tx",
    "merman-icon-fetch",
    "merman-lsp",
    "merman-model",
    "merman-markup",
    "merman-typst-plugin",
    "merman-uniffi",
    "merman-wasi",
    "merman-wasm",
];
const ASCII_DIAGRAMS_PACKAGES: &[&str] = &[
    "merman",
    "merman-ascii",
    "merman-bindings-core",
    "merman-core",
    "merman-wasm",
];
const DIAGRAM_SINGLETON_OWNERS: &[&str] = &[
    "merman",
    "merman-render",
    "merman-ascii",
    "merman-analysis",
    "merman-editor-core",
    "merman-wasm",
];
const PRIVATE_DIAGRAM_AGGREGATES: &[(&str, &[&str])] = &[
    ("merman-android-jni", &["merman-bindings-core"]),
    (
        "merman-node-candidate",
        &["merman-bindings-core", "merman-core"],
    ),
];
const FACADE_CARGO_AGGREGATES: &[(&str, &[&str])] = &[
    (
        "core-diagrams",
        &[
            "diagram-architecture",
            "diagram-block",
            "diagram-c4",
            "diagram-class",
            "diagram-er",
            "diagram-flowchart",
            "diagram-gantt",
            "diagram-mindmap",
            "diagram-pie",
            "diagram-sequence",
            "diagram-state",
            "diagram-xychart",
        ],
    ),
    (
        "layout-mermaid-legacy",
        &["layout-cytoscape", "layout-dagre", "layout-elk"],
    ),
];
const NON_DIAGRAM_FEATURE_PACKAGES: &[&str] = &[
    "fonttide",
    "merman-export",
    "merman-markup",
    "roughr-merman",
];
const PUBLIC_FEATURE_ALLOWLIST_EXTRAS: &[(&str, &[&str])] = &[
    (
        "fonttide",
        &["cluster-fallback", "fs", "platform-query", "system-scan"],
    ),
    (
        "merman",
        &[
            "ascii-diagrams",
            "benchmark-stages",
            "bundled-fonts",
            "dhat-heap",
            "layout-shoal-flat",
            "lean-flowchart",
            "lean-sequence",
            "lean-draw-list",
            "lean-compact-svg",
            "lean-presentation",
            "native-compact",
            "svg-inline-contract",
            "outlined-svg",
            "system-fonts",
            "platform-font-query",
            "directive-config",
            "presentation",
            "compat-json",
            "editor-facts",
            "math-mhchem",
        ],
    ),
    ("merman-analysis", &["compat-json", "fixes"]),
    (
        "merman-android-jni",
        &["native-compact", "native-runtime", "system-fonts"],
    ),
    ("merman-ascii", &["ascii-diagrams"]),
    (
        "merman-bindings-core",
        &[
            "ascii-diagrams",
            "compat-json",
            "export-resource-metadata",
            "layout-shoal-flat",
            "lean-flowchart",
            "lean-sequence",
            "lean-compact-svg",
            "native-compact",
            "native-runtime",
            "operation-deadlines",
            "svg-slim",
            "system-fonts",
        ],
    ),
    (
        "merman-cli",
        &[
            "bundled-fonts",
            "outlined-svg",
            "system-fonts",
            "platform-system-font-query",
            "platform-system-font-default",
        ],
    ),
    (
        "merman-core",
        &[
            "ascii-diagrams",
            "benchmark-stages",
            "compat-json",
            "css-styles",
            "editor-facts",
            "lean-flowchart",
            "lean-presentation",
            "lean-sequence",
            "links",
            "operation-deadlines",
            "presentation",
            "rich-html",
            "source-config",
            "terminal-text",
            "test-support",
        ],
    ),
    ("merman-editor-core", &[]),
    (
        "merman-export",
        &[
            "bundled-fonts",
            "platform-font-query",
            "outlined-svg",
            "resource-metadata",
            "system-fonts",
        ],
    ),
    (
        "merman-ffi",
        &[
            "bundled-fonts",
            "native-compact",
            "native-runtime",
            "system-fonts",
        ],
    ),
    ("merman-lsp", &["stdio"]),
    (
        "merman-node-candidate",
        &["native-compact", "transport-napi", "transport-wasm"],
    ),
    (
        "merman-model",
        &[
            "benchmark-stages",
            "compat-json",
            "presentation-data",
            "html-entities",
            "terminal-text",
            "test-support",
            "operation-deadlines",
        ],
    ),
    ("merman-markup", &["html", "url", "color", "plain-text"]),
    (
        "merman-render",
        &[
            "benchmark-stages",
            "draw-list-decode",
            "markdown-labels",
            "math-mhchem",
            "native-compact",
            "presets",
            "layout-shoal-flat",
            "lean-flowchart",
            "lean-sequence",
            "lean-draw-list",
            "lean-compact-svg",
            "svg-inline-contract",
            "svg-runtime",
        ],
    ),
    ("merman-rustdoc", &["native-compact"]),
    ("merman-typst-plugin", &["native-compact"]),
    (
        "merman-uniffi",
        &[
            "binding-generation",
            "native-compact",
            "native-runtime",
            "system-fonts",
        ],
    ),
    ("merman-wasi", &["bundled-fonts", "native-compact"]),
    (
        "merman-wasm",
        &[
            "ascii-diagrams",
            "compat-json",
            "layout-shoal-flat",
            "lean-flowchart",
            "lean-sequence",
            "lean-compact-svg",
            "native-compact",
            "svg-slim",
        ],
    ),
    ("roughr-merman", &["host-random"]),
];
const SVG_ENGINE_FEATURES: &[&str] = &[
    "layout-cytoscape",
    "layout-dagre",
    "layout-elk",
    "layout-grid",
    "layout-layered",
    "layout-shoal",
    "math",
];
const RETIRED_BINDING_RUNTIME_FEATURES: &[&str] =
    &["system-clock", "system-random", "system-timezone"];
const BINDINGS_CORE_NATIVE_RUNTIME_EDGES: &[&str] = &[
    "merman/system-clock",
    "merman/system-random",
    "merman/system-timezone",
    "merman-analysis?/system-clock",
    "merman-analysis?/system-random",
    "merman-analysis?/system-timezone",
];
const NATIVE_RUNTIME_FORWARDERS: &[(&str, &str)] = &[
    ("merman-android-jni", "merman-bindings-core"),
    ("merman-ffi", "merman-bindings-core"),
    ("merman-uniffi", "merman-bindings-core"),
];
const LOCAL_FONT_FEATURE_CONTRACTS: &[(&str, &str, &str)] = &[
    ("merman-android-jni", "system-fonts", "svg"),
    ("merman-export", "bundled-fonts", "native-fonts"),
    ("merman-export", "platform-font-query", "native-fonts"),
    ("merman-export", "platform-font-query", "system-fonts"),
    ("merman-bindings-core", "native-fonts", "svg"),
    ("merman-bindings-core", "system-fonts", "native-fonts"),
    (
        "merman-cli",
        "platform-system-font-default",
        "platform-system-font-query",
    ),
    ("merman-ffi", "native-fonts", "svg"),
    ("merman-ffi", "bundled-fonts", "native-fonts"),
    ("merman-ffi", "system-fonts", "native-fonts"),
    ("merman-wasi", "native-fonts", "svg"),
    ("merman-wasi", "bundled-fonts", "native-fonts"),
    ("merman-uniffi", "system-fonts", "svg"),
];
const FONTTIDE_FEATURE_MEMBERS: &[(&str, &[&str])] = &[
    ("fs", &[]),
    ("system-scan", &["fs"]),
    (
        "cluster-fallback",
        &[
            "dep:harfrust",
            "dep:unicode-bidi-mirroring",
            "dep:unicode-general-category",
            "dep:unicode-normalization",
        ],
    ),
    (
        "platform-query",
        &[
            "fs",
            "cluster-fallback",
            "dep:libloading",
            "dep:objc2-core-foundation",
            "dep:objc2-core-text",
            "dep:windows",
            "dep:windows-core",
        ],
    ),
];
const PRODUCT_FEATURE_CONTRACTS: usize = 3;
const CLI_RELEASE_ONLY_FEATURES: &[&str] = &["math", "network-icons"];
const RICH_INPUT_FEATURES: &[&str] = &["rich-html", "links", "css-styles", "source-config"];

const SCENE_FEATURE_REQUIREMENTS: &[(&str, &str, &[&str])] = &[
    (
        "merman",
        "svg",
        &[
            "presentation",
            "merman-render/svg-runtime",
            "merman-render/presets",
        ],
    ),
    ("merman", "parity-svg", &["svg", "merman-render/parity-svg"]),
    ("merman", "rough-svg", &["svg", "merman-render/rough-svg"]),
    ("merman", "draw-list", &["native-compact", "svg"]),
    (
        "merman",
        "layout-shoal",
        &["layout-shoal-flat", "merman-render/layout-shoal"],
    ),
    ("merman-core", "presentation", RICH_INPUT_FEATURES),
    ("merman-core-flow", "diagram-flowchart", RICH_INPUT_FEATURES),
    (
        "merman-core-sequence",
        "diagram-sequence",
        RICH_INPUT_FEATURES,
    ),
    ("merman-core", "rich-html", &["merman-markup/html"]),
    ("merman-core", "links", &["merman-markup/url"]),
    ("merman-core", "css-styles", &["dep:cssparser"]),
    (
        "merman-core",
        "source-config",
        &[
            "merman-core-preprocess/directive-config",
            "merman-core-preprocess/yaml",
        ],
    ),
    (
        "merman-render",
        "lean-draw-list",
        &["merman-render-core/lean-paint-scene"],
    ),
    (
        "merman-render",
        "lean-compact-svg",
        &["merman-render-core/scene-svg-writer"],
    ),
    (
        "merman-render",
        "layout-shoal-flat",
        &[
            "merman-render-core/lean-shoal-bridge",
            "merman-layout-shoal/flat",
        ],
    ),
    (
        "merman-render",
        "layout-shoal",
        &["layout-shoal-flat", "merman-layout-shoal/default"],
    ),
    (
        "merman-render",
        "native-compact",
        &[
            "svg-runtime",
            "merman-render-core/paint-scene",
            "merman-render-charts?/native-compact",
            "merman-render-structured?/native-compact",
        ],
    ),
    (
        "merman-render-core",
        "paint-scene",
        &[
            "lean-paint-scene",
            "css-style",
            "scene-svg-writer",
            "svg-output",
        ],
    ),
    (
        "merman-render-core",
        "text-layout",
        &["lean-text-layout", "css-style"],
    ),
    (
        "merman-render-core",
        "shoal-bridge",
        &["lean-shoal-bridge", "svg-output"],
    ),
    (
        "merman-render-core",
        "scene-svg-writer",
        &["lean-paint-scene", "svg-sink"],
    ),
    (
        "merman-typst-plugin",
        "svg",
        &["merman-bindings-core/svg-slim"],
    ),
    (
        "merman-layout-shoal",
        "default",
        &[
            "flat",
            "compound",
            "lanes",
            "grid",
            "card-grid",
            "adaptive",
            "orthogonal-refinement",
        ],
    ),
];

fn transport_packages() -> impl Iterator<Item = &'static str> {
    TRANSPORT_TARGETS.iter().map(|(package, _)| *package)
}

fn wasm_transport_packages() -> impl Iterator<Item = &'static str> {
    TRANSPORT_TARGETS
        .iter()
        .filter_map(|(package, target)| matches!(*target, "typst" | "web").then_some(*package))
}

#[derive(Debug, Clone, Copy)]
struct FeatureForwardingContract {
    package: &'static str,
    dependency: &'static str,
    features: &'static [&'static str],
}

const FEATURE_FORWARDING_CONTRACTS: &[FeatureForwardingContract] = &[
    FeatureForwardingContract {
        package: "merman",
        dependency: "merman-render",
        features: &[
            "layout-dagre",
            "layout-grid",
            "layout-layered",
            "layout-shoal-flat",
            "lean-flowchart",
            "lean-sequence",
            "lean-draw-list",
            "lean-compact-svg",
            "native-compact",
        ],
    },
    FeatureForwardingContract {
        package: "merman",
        dependency: "merman-core",
        features: &[
            "lean-flowchart",
            "lean-sequence",
            "lean-presentation",
            "presentation",
        ],
    },
    FeatureForwardingContract {
        package: "merman-core",
        dependency: "merman-core-flow",
        features: &["lean-flowchart"],
    },
    FeatureForwardingContract {
        package: "merman-core",
        dependency: "merman-core-sequence",
        features: &["lean-sequence"],
    },
    FeatureForwardingContract {
        package: "merman-render",
        dependency: "merman-render-flow",
        features: &["lean-flowchart"],
    },
    FeatureForwardingContract {
        package: "merman-render",
        dependency: "merman-render-sequence",
        features: &["lean-sequence"],
    },
    FeatureForwardingContract {
        package: "merman",
        dependency: "merman-analysis",
        features: &["fixes"],
    },
    FeatureForwardingContract {
        package: "merman",
        dependency: "merman-export",
        features: &["bundled-fonts", "outlined-svg"],
    },
    FeatureForwardingContract {
        package: "merman-ffi",
        dependency: "merman-bindings-core",
        features: &["outlined-svg"],
    },
    FeatureForwardingContract {
        package: "merman-uniffi",
        dependency: "merman-bindings-core",
        features: &["outlined-svg"],
    },
    FeatureForwardingContract {
        package: "merman-node-candidate",
        dependency: "merman-bindings-core",
        features: &["outlined-svg"],
    },
    FeatureForwardingContract {
        package: "merman-cli",
        dependency: "merman-analysis",
        features: &["fixes"],
    },
    FeatureForwardingContract {
        package: "merman-bindings-core",
        dependency: "merman-analysis",
        features: &["fixes"],
    },
    FeatureForwardingContract {
        package: "merman-editor-core",
        dependency: "merman-analysis",
        features: &["fixes"],
    },
    FeatureForwardingContract {
        package: "merman-lsp",
        dependency: "merman-editor-core",
        features: &["fixes"],
    },
    FeatureForwardingContract {
        package: "merman-android-jni",
        dependency: "merman-bindings-core",
        features: &[
            "analysis",
            "ascii",
            "fixes",
            "jpeg",
            "layout-cytoscape",
            "layout-dagre",
            "layout-elk",
            "layout-grid",
            "layout-layered",
            "math",
            "pdf",
            "png",
            "svg",
            "system-fonts",
        ],
    },
    FeatureForwardingContract {
        package: "merman-bindings-core",
        dependency: "merman",
        features: &[
            "ascii",
            "jpeg",
            "layout-cytoscape",
            "layout-dagre",
            "layout-elk",
            "layout-grid",
            "layout-layered",
            "layout-shoal",
            "layout-shoal-flat",
            "lean-flowchart",
            "lean-sequence",
            "lean-compact-svg",
            "math",
            "native-fonts",
            "outlined-svg",
            "pdf",
            "png",
            "svg",
            "system-fonts",
        ],
    },
    FeatureForwardingContract {
        package: "merman-cli",
        dependency: "merman",
        features: &[
            "ascii",
            "bundled-fonts",
            "jpeg",
            "layout-cytoscape",
            "layout-dagre",
            "layout-elk",
            "layout-grid",
            "layout-layered",
            "layout-shoal",
            "math",
            "native-fonts",
            "outlined-svg",
            "pdf",
            "png",
            "svg",
            "system-clock",
            "system-fonts",
            "system-random",
            "system-timezone",
            "system-timing",
        ],
    },
    FeatureForwardingContract {
        package: "merman-ffi",
        dependency: "merman-bindings-core",
        features: &[
            "analysis",
            "ascii",
            "fixes",
            "jpeg",
            "layout-cytoscape",
            "layout-dagre",
            "layout-elk",
            "layout-grid",
            "layout-layered",
            "math",
            "native-fonts",
            "pdf",
            "png",
            "svg",
            "system-fonts",
        ],
    },
    FeatureForwardingContract {
        package: "merman-ffi",
        dependency: "merman-export",
        features: &["bundled-fonts"],
    },
    FeatureForwardingContract {
        package: "merman-uniffi",
        dependency: "merman-bindings-core",
        features: &[
            "analysis",
            "ascii",
            "fixes",
            "jpeg",
            "layout-cytoscape",
            "layout-dagre",
            "layout-elk",
            "layout-grid",
            "layout-layered",
            "math",
            "pdf",
            "png",
            "svg",
            "system-fonts",
        ],
    },
    FeatureForwardingContract {
        package: "merman-wasi",
        dependency: "merman-bindings-core",
        features: &[
            "analysis",
            "ascii",
            "layout-cytoscape",
            "layout-dagre",
            "layout-elk",
            "layout-grid",
            "layout-layered",
            "math",
            "native-fonts",
            "png",
            "svg",
        ],
    },
    FeatureForwardingContract {
        package: "merman-wasi",
        dependency: "merman-export",
        features: &["bundled-fonts", "native-fonts"],
    },
    FeatureForwardingContract {
        package: "merman-wasm",
        dependency: "merman-bindings-core",
        features: &[
            "analysis",
            "ascii",
            "fixes",
            "layout-cytoscape",
            "layout-dagre",
            "layout-elk",
            "layout-grid",
            "layout-layered",
            "layout-shoal-flat",
            "lean-flowchart",
            "lean-sequence",
            "lean-compact-svg",
            "math",
            "svg",
        ],
    },
    FeatureForwardingContract {
        package: "merman-typst-plugin",
        dependency: "merman-bindings-core",
        features: &[
            "analysis",
            "layout-cytoscape",
            "layout-dagre",
            "layout-elk",
            "native-compact",
        ],
    },
    FeatureForwardingContract {
        package: "merman-rustdoc",
        dependency: "merman",
        features: &[
            "layout-cytoscape",
            "layout-dagre",
            "layout-elk",
            "math",
            "svg",
        ],
    },
];

#[derive(Debug, Clone, Copy)]
struct DependencyFeatureContract {
    package: &'static str,
    dependency: &'static str,
    expected_features: &'static [&'static str],
    expected_uses_default_features: Option<bool>,
}

#[derive(Debug, Clone, Copy)]
struct PublishedDefaultContract {
    package: &'static str,
    expected_defaults: &'static [&'static str],
}

const PUBLISHED_DEFAULT_CONTRACTS: &[PublishedDefaultContract] = &[
    PublishedDefaultContract {
        package: "fonttide",
        expected_defaults: &["system-scan"],
    },
    PublishedDefaultContract {
        package: "roughr-merman",
        expected_defaults: &[],
    },
    PublishedDefaultContract {
        package: "merman-render",
        expected_defaults: &["svg-runtime"],
    },
    PublishedDefaultContract {
        package: "merman-core",
        expected_defaults: RICH_INPUT_FEATURES,
    },
];

const DEPENDENCY_FEATURE_CONTRACTS: &[DependencyFeatureContract] = &[
    DependencyFeatureContract {
        package: "merman",
        dependency: "merman-render",
        expected_features: &[],
        expected_uses_default_features: Some(false),
    },
    DependencyFeatureContract {
        package: "merman-render",
        dependency: "merman-render-core",
        expected_features: &["config", "lean-text-layout", "resources"],
        expected_uses_default_features: Some(false),
    },
    DependencyFeatureContract {
        package: "merman-export",
        dependency: "merman-render",
        expected_features: &["svg-runtime"],
        expected_uses_default_features: Some(false),
    },
    DependencyFeatureContract {
        package: "merman-export",
        dependency: "fonttide",
        expected_features: &[],
        expected_uses_default_features: Some(false),
    },
    DependencyFeatureContract {
        package: "merman-bindings-core",
        dependency: "merman",
        expected_features: &[],
        expected_uses_default_features: Some(false),
    },
    DependencyFeatureContract {
        package: "merman-ffi",
        dependency: "merman-bindings-core",
        expected_features: &[],
        expected_uses_default_features: Some(false),
    },
    DependencyFeatureContract {
        package: "merman-ffi",
        dependency: "merman",
        expected_features: &[],
        expected_uses_default_features: Some(false),
    },
    DependencyFeatureContract {
        package: "merman-ffi",
        dependency: "merman-export",
        expected_features: &[],
        expected_uses_default_features: Some(false),
    },
    DependencyFeatureContract {
        package: "merman-wasi",
        dependency: "merman-bindings-core",
        expected_features: &[],
        expected_uses_default_features: Some(false),
    },
    DependencyFeatureContract {
        package: "merman-wasi",
        dependency: "merman",
        expected_features: &[],
        expected_uses_default_features: Some(false),
    },
    DependencyFeatureContract {
        package: "merman-wasi",
        dependency: "merman-export",
        expected_features: &[],
        expected_uses_default_features: Some(false),
    },
    DependencyFeatureContract {
        package: "dugong",
        dependency: "dugong-graphlib",
        expected_features: &[],
        expected_uses_default_features: None,
    },
    DependencyFeatureContract {
        package: "dugong-graphlib",
        dependency: "serde_json",
        expected_features: &[],
        expected_uses_default_features: None,
    },
    DependencyFeatureContract {
        package: "manatee",
        dependency: "indexmap",
        expected_features: &[],
        expected_uses_default_features: None,
    },
    DependencyFeatureContract {
        package: "merman-core",
        dependency: "serde_json",
        expected_features: &["float_roundtrip"],
        expected_uses_default_features: None,
    },
    DependencyFeatureContract {
        package: "merman-model",
        dependency: "indexmap",
        expected_features: &["serde"],
        expected_uses_default_features: None,
    },
    DependencyFeatureContract {
        package: "merman-model",
        dependency: "serde_json",
        expected_features: &["float_roundtrip"],
        expected_uses_default_features: None,
    },
    DependencyFeatureContract {
        package: "merman-markup",
        dependency: "merman-model",
        expected_features: &[],
        expected_uses_default_features: Some(false),
    },
    DependencyFeatureContract {
        package: "merman-ascii",
        dependency: "merman-model",
        expected_features: &["html-entities", "terminal-text"],
        expected_uses_default_features: Some(false),
    },
    DependencyFeatureContract {
        package: "merman-render",
        dependency: "indexmap",
        expected_features: &["serde"],
        expected_uses_default_features: None,
    },
    DependencyFeatureContract {
        package: "merman-render",
        dependency: "serde_json",
        expected_features: &[],
        expected_uses_default_features: None,
    },
    DependencyFeatureContract {
        package: "merman-render",
        dependency: "roughr-merman",
        expected_features: &[],
        expected_uses_default_features: Some(false),
    },
    DependencyFeatureContract {
        package: "merman-render",
        dependency: "merman-theme-contract",
        expected_features: &[],
        expected_uses_default_features: None,
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MatrixShard {
    index: usize,
    total: usize,
}

impl MatrixShard {
    const fn includes(self, position: usize) -> bool {
        position % self.total == self.index - 1
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
struct FeatureMatrixOptions {
    strict: bool,
    shard: Option<MatrixShard>,
}

#[derive(Debug, Deserialize)]
struct CargoDistRecipe {
    features: Vec<String>,
}

#[derive(Debug)]
struct FeatureGraph {
    packages: BTreeMap<String, CargoPackage>,
}

#[derive(Debug, Clone)]
struct BuildCase {
    package: String,
    features: Vec<String>,
    default_features: bool,
    target: Option<String>,
    reason: &'static str,
}

pub(crate) fn verify_feature_matrix(args: Vec<String>) -> Result<(), XtaskError> {
    let options = parse_options(args)?;
    let root = super::workspace_root();

    if let Some(message) = super::capability_surface::verify_capability_surface_artifacts()? {
        return Err(matrix_error(message));
    }
    let (artifact_profiles, packages) =
        super::artifact_profiles::load_feature_matrix_inputs().map_err(matrix_error)?;
    println!(
        "validated {} exact artifact build profile(s)",
        artifact_profiles.profile_count()
    );

    let graph = FeatureGraph::from_packages(packages).map_err(matrix_error)?;
    let report = graph.validate()?;
    println!(
        "feature-matrix structure packages={} capability_leaves={} empty_defaults={} published_defaults={} feature_allowlists={} forwarding_edges={} dependency_feature_boundaries={} transport_engines={} product_contracts={}",
        report.capability_bearing_packages,
        report.capability_leaves,
        report.empty_defaults,
        report.published_defaults,
        report.feature_allowlists,
        report.forwarding_edges,
        report.dependency_feature_boundaries,
        report.transport_engines,
        report.product_contracts
    );

    let artifact_cases = if options.strict {
        artifact_profiles.into_check_profiles()
    } else {
        Vec::new()
    };
    verify_svg_dependency_budgets(&root)?;
    let cases = graph.build_cases(options.strict)?;
    println!(
        "feature-matrix {} build case(s), {} artifact recipe check(s)",
        cases.len(),
        artifact_cases.len()
    );
    run_isolated_diagram_consumers(&root, options.strict, options.shard)?;
    if let Some(shard) = options.shard {
        let selected_cases = cases
            .iter()
            .enumerate()
            .filter(|(index, _)| shard.includes(*index))
            .count();
        println!(
            "feature-matrix shard {}/{} selected {}/{} build case(s)",
            shard.index,
            shard.total,
            selected_cases,
            cases.len()
        );
    }
    for (index, case) in cases.iter().enumerate() {
        if options.shard.is_some_and(|shard| !shard.includes(index)) {
            continue;
        }
        println!(
            "feature-matrix build {}/{} package={} default_features={} features={} target={} reason={}",
            index + 1,
            cases.len(),
            case.package,
            case.default_features,
            display_features(&case.features),
            case.target.as_deref().unwrap_or("host"),
            case.reason
        );
        run_build_case(&root, case)?;
    }
    for (index, profile) in artifact_cases.iter().enumerate() {
        if options.shard.is_some_and(|shard| !shard.includes(index)) {
            continue;
        }
        println!(
            "feature-matrix artifact package={} profile={} target={} features={} diagram_families={}",
            profile.package,
            profile.id,
            profile.target_triple.as_deref().unwrap_or("host"),
            display_features(&profile.features),
            profile.diagram_families.join(",")
        );
        run_artifact_case(&root, profile)?;
    }

    Ok(())
}

fn parse_shard(spec: &str) -> Result<MatrixShard, XtaskError> {
    let Some((index_raw, total_raw)) = spec.split_once('/') else {
        return Err(XtaskError::Usage);
    };
    let index = index_raw.parse::<usize>().map_err(|_| XtaskError::Usage)?;
    let total = total_raw.parse::<usize>().map_err(|_| XtaskError::Usage)?;
    if total == 0 || index == 0 || index > total {
        return Err(XtaskError::Usage);
    }
    Ok(MatrixShard { index, total })
}

fn parse_options(args: Vec<String>) -> Result<FeatureMatrixOptions, XtaskError> {
    let mut options = FeatureMatrixOptions::default();
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--strict" => options.strict = true,
            "--shard" => {
                let spec = iter.next().ok_or(XtaskError::Usage)?;
                options.shard = Some(parse_shard(&spec)?);
            }
            "--help" | "-h" => {
                println!("usage: xtask verify-feature-matrix [--strict] [--shard <N>/<M>]");
                println!();
                println!(
                    "Always validates Cargo feature implications and a curated set of product and transport builds."
                );
                println!(
                    "  --strict          build every diagram singleton at library/WASM ownership boundaries,"
                );
                println!(
                    "                    representative subsets elsewhere, and every artifact recipe on a matrix target"
                );
                println!("                    full release target sets remain with owner CI");
                println!("  --shard <N>/<M>   run deterministic 1-based shard N of M build cases");
                return Err(XtaskError::Usage);
            }
            other => {
                if let Some(spec) = other.strip_prefix("--shard=") {
                    options.shard = Some(parse_shard(spec)?);
                } else {
                    return Err(XtaskError::Usage);
                }
            }
        }
    }
    Ok(options)
}

fn matrix_error(message: impl Into<String>) -> XtaskError {
    XtaskError::FeatureMatrix(message.into())
}

impl FeatureGraph {
    #[cfg(test)]
    fn load() -> Result<Self, XtaskError> {
        let root = super::workspace_root();
        let packages = super::artifact_profiles::load_workspace_packages(&root, "cargo", true)
            .map_err(matrix_error)?;
        Self::from_packages(packages).map_err(matrix_error)
    }

    fn from_packages(workspace_packages: Vec<CargoPackage>) -> Result<Self, String> {
        let mut packages = BTreeMap::new();
        for package in workspace_packages {
            let name = package.name.clone();
            if packages.insert(name.clone(), package).is_some() {
                return Err(format!(
                    "Cargo metadata contains duplicate workspace package `{name}`"
                ));
            }
        }
        if packages.is_empty() {
            return Err("Cargo metadata contains no workspace packages".to_string());
        }
        Ok(Self { packages })
    }

    fn validate(&self) -> Result<ValidationReport, XtaskError> {
        let mut report = ValidationReport::default();
        for package in self.packages.values() {
            let capability_features = self.capability_features(package);
            if !capability_features.is_empty() {
                report.capability_bearing_packages += 1;
            }
            report.capability_leaves += capability_features.len();
            self.validate_capability_implications(package)?;
        }
        report.empty_defaults = self.validate_empty_default_contracts(EMPTY_DEFAULT_PACKAGES)?;
        report.published_defaults =
            self.validate_published_default_contracts(PUBLISHED_DEFAULT_CONTRACTS)?;
        report.feature_allowlists = self.validate_public_feature_allowlists()?;
        self.validate_diagram_selectors()?;
        self.validate_facade_cargo_aggregates()?;
        report.forwarding_edges = self.validate_feature_forwarding(FEATURE_FORWARDING_CONTRACTS)?
            + self.validate_scene_feature_requirements()?
            + self.validate_native_runtime_feature_contract()?
            + self.validate_font_feature_contracts()?
            + self.validate_fonttide_features()?;
        report.dependency_feature_boundaries =
            self.validate_dependency_feature_contracts(DEPENDENCY_FEATURE_CONTRACTS)?;
        let transport_package_names = transport_packages().collect::<Vec<_>>();
        report.transport_engines = self.validate_transport_contracts(&transport_package_names)?;
        report.product_contracts = self.validate_product_feature_contracts()?;
        Ok(report)
    }

    fn validate_empty_default_contracts(&self, packages: &[&str]) -> Result<usize, XtaskError> {
        for package_name in packages {
            let package = self.package(package_name)?;
            let defaults = package.features.get("default").ok_or_else(|| {
                matrix_error(format!(
                    "{}: low-level package must declare an explicit empty `default` feature",
                    package.manifest_path.display()
                ))
            })?;
            if !defaults.is_empty() {
                return Err(matrix_error(format!(
                    "{}: low-level package default must be empty; exact product and artifact profiles select capabilities",
                    package.manifest_path.display()
                )));
            }
        }
        Ok(packages.len())
    }

    fn validate_public_feature_allowlists(&self) -> Result<usize, XtaskError> {
        let mut checked = 0;
        for (package_name, extras) in PUBLIC_FEATURE_ALLOWLIST_EXTRAS {
            self.validate_public_feature_allowlist(package_name, extras)?;
            checked += 1;
        }
        Ok(checked)
    }

    fn validate_published_default_contracts(
        &self,
        contracts: &[PublishedDefaultContract],
    ) -> Result<usize, XtaskError> {
        for contract in contracts {
            let package = self.package(contract.package)?;
            let actual_defaults = direct_feature_members(package, "default")?;
            let expected_defaults = contract
                .expected_defaults
                .iter()
                .map(|feature| (*feature).to_string())
                .collect::<BTreeSet<_>>();
            if actual_defaults != expected_defaults {
                return Err(matrix_error(format!(
                    "{}: published defaults expected {}, found {}",
                    package.manifest_path.display(),
                    display_feature_set(&expected_defaults),
                    display_feature_set(&actual_defaults)
                )));
            }
        }
        Ok(contracts.len())
    }

    fn validate_public_feature_allowlist(
        &self,
        package_name: &str,
        extras: &[&str],
    ) -> Result<(), XtaskError> {
        let package = self.package(package_name)?;
        let mut allowed = self
            .capability_features(package)
            .into_iter()
            .collect::<BTreeSet<_>>();
        if !NON_DIAGRAM_FEATURE_PACKAGES.contains(&package_name) {
            allowed.insert("all-diagrams".to_string());
            if !PRIVATE_DIAGRAM_AGGREGATES
                .iter()
                .any(|(name, _)| *name == package_name)
            {
                allowed.extend(
                    merman::model::family::diagram_family_selectors()
                        .iter()
                        .map(|selector| selector.feature.to_string()),
                );
            }
        }
        allowed.insert("default".to_string());
        allowed.extend(extras.iter().map(|feature| (*feature).to_string()));
        if package_name == "merman" {
            allowed.extend(
                FACADE_CARGO_AGGREGATES
                    .iter()
                    .map(|(feature, _)| (*feature).to_string()),
            );
        }
        let unexpected = package
            .features
            .keys()
            .filter(|feature| !allowed.contains(*feature))
            .cloned()
            .collect::<Vec<_>>();
        if !unexpected.is_empty() {
            return Err(matrix_error(format!(
                "{}: unexpected public Cargo features outside the canonical allowlist: {}",
                package.manifest_path.display(),
                unexpected.join(", ")
            )));
        }
        Ok(())
    }

    fn validate_facade_cargo_aggregates(&self) -> Result<(), XtaskError> {
        let facade = self.package("merman")?;
        for &(feature, members) in FACADE_CARGO_AGGREGATES {
            if capability_contract::CAPABILITY_IDS.contains(&feature) {
                return Err(matrix_error(format!(
                    "{}: `{feature}` is a Cargo aggregate, not a runtime capability",
                    facade.manifest_path.display()
                )));
            }
            let actual = direct_feature_members(facade, feature)?;
            let expected = members.iter().map(|member| (*member).to_string()).collect();
            if actual != expected {
                return Err(matrix_error(format!(
                    "{}: `{feature}` must contain only {expected:?}; found {actual:?}",
                    facade.manifest_path.display()
                )));
            }
        }
        for package_name in ASCII_DIAGRAMS_PACKAGES {
            let package = self.package(package_name)?;
            let members = package.features.get("ascii-diagrams").map(Vec::as_slice);
            if !matches!(members, Some([member]) if member == "all-diagrams") {
                return Err(matrix_error(format!(
                    "{}: `ascii-diagrams` must alias `all-diagrams` directly",
                    package.manifest_path.display()
                )));
            }
        }
        Ok(())
    }

    fn validate_diagram_selectors(&self) -> Result<(), XtaskError> {
        let selectors = merman::model::family::diagram_family_selectors();
        let expected = selectors
            .iter()
            .map(|selector| selector.feature.to_string())
            .collect::<BTreeSet<_>>();
        for (name, _) in PUBLIC_FEATURE_ALLOWLIST_EXTRAS {
            if NON_DIAGRAM_FEATURE_PACKAGES.contains(name) {
                continue;
            }
            let package = self.package(name)?;
            if let Some((_, dependencies)) = PRIVATE_DIAGRAM_AGGREGATES
                .iter()
                .find(|(candidate, _)| candidate == name)
            {
                self.validate_private_diagram_aggregate(package, dependencies, &expected)?;
                continue;
            }
            if direct_feature_members(package, "all-diagrams")? != expected {
                return Err(matrix_error(format!(
                    "{name}: all-diagrams must contain exactly the canonical selectors"
                )));
            }
            for selector in selectors {
                let members = direct_feature_members(package, selector.feature)?;
                if *name == "merman-render" && !members.contains("svg-runtime") {
                    return Err(matrix_error(format!(
                        "{name}: {} must retain svg-runtime",
                        selector.feature
                    )));
                }
                if members
                    .iter()
                    .any(|member| expected.contains(member) || member == "all-diagrams")
                {
                    return Err(matrix_error(format!(
                        "{name}: {} must not activate another logical family",
                        selector.feature
                    )));
                }
                let mut expected_edges = BTreeSet::new();
                for dependency in package
                    .dependencies
                    .iter()
                    .filter(|dependency| dependency.kind.is_none())
                {
                    let Some(dependency_package) = self.packages.get(&dependency.name) else {
                        continue;
                    };
                    let all_families = dependency_package.features.contains_key("all-diagrams");
                    if !all_families && !dependency_package.features.contains_key(selector.feature)
                    {
                        continue;
                    }
                    if dependency.uses_default_features
                        || dependency
                            .features
                            .iter()
                            .any(|feature| feature == "all-diagrams" || expected.contains(feature))
                    {
                        return Err(matrix_error(format!(
                            "{name}: dependency `{}` must not activate default or fixed diagram selectors",
                            dependency.name
                        )));
                    }
                    // Optional products select their capabilities independently. A family
                    // crate must be enabled by the selector that dispatches to it.
                    let weak = if dependency.optional && all_families {
                        "?"
                    } else {
                        ""
                    };
                    let edge = format!("{}{weak}/{}", dependency.name, selector.feature);
                    if !members.contains(&edge) {
                        return Err(matrix_error(format!(
                            "{name}: {} must forward `{edge}`",
                            selector.feature
                        )));
                    }
                    expected_edges.insert(edge);
                }
                for member in &members {
                    // Source-backed fixtures may select the matching parser through a dev-only
                    // dependency. Production edges remain mandatory above; this permits no
                    // cross-family or all-diagrams forwarding from a singleton selector.
                    let dev_fixture_edge = package.dependencies.iter().any(|dependency| {
                        dependency.kind.as_deref() == Some("dev")
                            && member == &format!("{}/{}", dependency.name, selector.feature)
                    });
                    if dependency_feature(member).is_some_and(|(_, feature)| {
                        feature == "all-diagrams" || expected.contains(feature)
                    }) && !expected_edges.contains(member)
                        && !dev_fixture_edge
                    {
                        return Err(matrix_error(format!(
                            "{name}: {} has unexpected diagram selector edge `{member}`; expected {}",
                            selector.feature,
                            display_feature_set(&expected_edges)
                        )));
                    }
                }
            }
        }
        Ok(())
    }

    fn validate_private_diagram_aggregate(
        &self,
        package: &CargoPackage,
        dependencies: &[&str],
        selectors: &BTreeSet<String>,
    ) -> Result<(), XtaskError> {
        let name = &package.name;
        if package.publish.as_deref() != Some(&[]) {
            return Err(matrix_error(format!(
                "{name}: aggregate-only diagram selection requires publish = false"
            )));
        }
        if package
            .features
            .keys()
            .any(|feature| selectors.contains(feature))
        {
            return Err(matrix_error(format!(
                "{name}: private artifact owners must select families through `all-diagrams`"
            )));
        }
        let expected = dependencies
            .iter()
            .map(|dependency| format!("{dependency}/all-diagrams"))
            .collect::<BTreeSet<_>>();
        if direct_feature_members(package, "all-diagrams")? != expected {
            return Err(matrix_error(format!(
                "{name}: all-diagrams must forward exactly {expected:?}"
            )));
        }
        let mut forwarded = BTreeSet::new();
        for dependency in package
            .dependencies
            .iter()
            .filter(|dependency| dependency.kind.is_none())
        {
            let Some(owner) = self.packages.get(&dependency.name) else {
                continue;
            };
            if !owner.features.contains_key("all-diagrams") {
                continue;
            }
            if dependency.optional
                || dependency.uses_default_features
                || dependency
                    .features
                    .iter()
                    .any(|feature| feature == "all-diagrams" || selectors.contains(feature))
            {
                return Err(matrix_error(format!(
                    "{name}: dependency `{}` must retain explicit aggregate diagram selection",
                    dependency.name
                )));
            }
            forwarded.insert(dependency.name.as_str());
        }
        if forwarded != dependencies.iter().copied().collect() {
            return Err(matrix_error(format!(
                "{name}: aggregate diagram forwarding dependencies must equal {dependencies:?}; found {forwarded:?}"
            )));
        }
        Ok(())
    }

    fn validate_feature_forwarding(
        &self,
        contracts: &[FeatureForwardingContract],
    ) -> Result<usize, XtaskError> {
        let mut checked = 0;
        for contract in contracts {
            let package = self.package(contract.package)?;
            for feature in contract.features {
                let edges = self.transitive_feature_edges(contract.package, feature)?;
                let forwards = edges.iter().any(|edge| {
                    dependency_feature(edge).is_some_and(|(dependency, forwarded)| {
                        dependency == contract.dependency && forwarded == *feature
                    })
                });
                if !forwards {
                    return Err(matrix_error(format!(
                        "{}: feature `{feature}` must forward `{feature}` to dependency `{}`",
                        package.manifest_path.display(),
                        contract.dependency
                    )));
                }
                checked += 1;
            }
        }
        Ok(checked)
    }

    fn validate_scene_feature_requirements(&self) -> Result<usize, XtaskError> {
        let core_selectors = merman::model::family::diagram_family_selectors()
            .iter()
            .map(|selector| ("merman-core", selector.feature, RICH_INPUT_FEATURES));
        let mut checked = 0;
        for (package, feature, required) in SCENE_FEATURE_REQUIREMENTS
            .iter()
            .copied()
            .chain(core_selectors)
        {
            let edges = self.transitive_feature_edges(package, feature)?;
            for edge in required {
                if !edges.contains(edge) {
                    return Err(matrix_error(format!(
                        "{package}: feature `{feature}` must include `{edge}`"
                    )));
                }
                checked += 1;
            }
        }
        Ok(checked)
    }

    fn validate_font_feature_contracts(&self) -> Result<usize, XtaskError> {
        for (package_name, feature, prerequisite) in LOCAL_FONT_FEATURE_CONTRACTS {
            let closure = self.local_closure(package_name, [*feature])?;
            if !closure.contains(*prerequisite) {
                let package = self.package(package_name)?;
                return Err(matrix_error(format!(
                    "{}: feature `{feature}` must imply this crate's `{prerequisite}` feature",
                    package.manifest_path.display()
                )));
            }
        }
        Ok(LOCAL_FONT_FEATURE_CONTRACTS.len())
    }

    fn validate_fonttide_features(&self) -> Result<usize, XtaskError> {
        let fonttide = self.package("fonttide")?;
        for &(feature, members) in FONTTIDE_FEATURE_MEMBERS {
            let actual = direct_feature_members(fonttide, feature)?;
            let expected = members.iter().map(|member| (*member).to_owned()).collect();
            if actual != expected {
                return Err(matrix_error(format!(
                    "fonttide feature `{feature}` must contain exactly {expected:?}; found {actual:?}"
                )));
            }
        }

        let export = self.package("merman-export")?;
        if !export
            .dependencies
            .iter()
            .any(|dependency| dependency.kind.is_none() && dependency.name == "fonttide")
            || export.dependencies.iter().any(|dependency| {
                dependency.kind.is_none() && dependency.name == "fonttide" && !dependency.optional
            })
        {
            return Err(matrix_error(
                "merman-export must depend on fonttide optionally",
            ));
        }
        let mut checked = FONTTIDE_FEATURE_MEMBERS.len();
        for (feature, members) in &export.features {
            let expected: &[&str] = match feature.as_str() {
                "native-fonts" => &["dep:fonttide", "fonttide/fs"],
                "system-fonts" => &["fonttide?/system-scan"],
                "platform-font-query" => &["fonttide/platform-query"],
                _ => &[],
            };
            let actual = members
                .iter()
                .map(String::as_str)
                .filter(|member| {
                    matches!(*member, "fonttide" | "dep:fonttide")
                        || dependency_feature(member).is_some_and(|(name, _)| name == "fonttide")
                })
                .collect::<BTreeSet<_>>();
            if actual != expected.iter().copied().collect() {
                return Err(matrix_error(format!(
                    "merman-export feature `{feature}` must forward exactly {expected:?} to fonttide; found {actual:?}"
                )));
            }
            checked += expected.len();
        }
        if self
            .local_closure("merman-export", ["system-fonts"])?
            .contains("native-fonts")
        {
            return Err(matrix_error(
                "merman-export system-fonts must work without native-fonts",
            ));
        }
        Ok(checked)
    }

    fn validate_native_runtime_feature_contract(&self) -> Result<usize, XtaskError> {
        let bindings_core = self.package("merman-bindings-core")?;
        for feature in RETIRED_BINDING_RUNTIME_FEATURES {
            if bindings_core.features.contains_key(*feature) {
                return Err(matrix_error(format!(
                    "{}: binding owners must expose atomic `native-runtime`, not retired `{feature}`",
                    bindings_core.manifest_path.display()
                )));
            }
        }
        let core_edges = direct_feature_members(bindings_core, "native-runtime")?;
        let expected_core_edges = BINDINGS_CORE_NATIVE_RUNTIME_EDGES
            .iter()
            .map(|edge| (*edge).to_string())
            .collect::<BTreeSet<_>>();
        if core_edges != expected_core_edges {
            return Err(matrix_error(format!(
                "{}: `native-runtime` must enable exactly {expected_core_edges:?}; found {core_edges:?}",
                bindings_core.manifest_path.display()
            )));
        }

        for (package_name, dependency) in NATIVE_RUNTIME_FORWARDERS {
            let package = self.package(package_name)?;
            for feature in RETIRED_BINDING_RUNTIME_FEATURES {
                if package.features.contains_key(*feature) {
                    return Err(matrix_error(format!(
                        "{}: binding owners must expose atomic `native-runtime`, not retired `{feature}`",
                        package.manifest_path.display()
                    )));
                }
            }
            let actual = direct_feature_members(package, "native-runtime")?;
            let expected = BTreeSet::from([format!("{dependency}/native-runtime")]);
            if actual != expected {
                return Err(matrix_error(format!(
                    "{}: `native-runtime` must forward exactly {expected:?}; found {actual:?}",
                    package.manifest_path.display()
                )));
            }
        }

        Ok(BINDINGS_CORE_NATIVE_RUNTIME_EDGES.len() + NATIVE_RUNTIME_FORWARDERS.len())
    }

    fn validate_dependency_feature_contracts(
        &self,
        contracts: &[DependencyFeatureContract],
    ) -> Result<usize, XtaskError> {
        for contract in contracts {
            let package = self.package(contract.package)?;
            let matching = package
                .dependencies
                .iter()
                .filter(|dependency| {
                    dependency.name == contract.dependency && dependency.kind.is_none()
                })
                .collect::<Vec<_>>();
            if matching.is_empty() {
                return Err(matrix_error(format!(
                    "{}: required direct dependency `{}` is missing",
                    package.manifest_path.display(),
                    contract.dependency
                )));
            }
            let actual = matching
                .iter()
                .flat_map(|dependency| dependency.features.iter().cloned())
                .collect::<BTreeSet<_>>();
            let expected = contract
                .expected_features
                .iter()
                .map(|feature| (*feature).to_string())
                .collect::<BTreeSet<_>>();
            if actual != expected {
                return Err(matrix_error(format!(
                    "{}: direct dependency `{}` feature boundary expected {}, found {}",
                    package.manifest_path.display(),
                    contract.dependency,
                    display_feature_set(&expected),
                    display_feature_set(&actual)
                )));
            }
            if let Some(expected_uses_default_features) = contract.expected_uses_default_features {
                let actual = matching
                    .iter()
                    .map(|dependency| dependency.uses_default_features)
                    .collect::<BTreeSet<_>>();
                let expected = BTreeSet::from([expected_uses_default_features]);
                if actual != expected {
                    return Err(matrix_error(format!(
                        "{}: direct dependency `{}` default-feature boundary expected {expected:?}, found {actual:?}",
                        package.manifest_path.display(),
                        contract.dependency
                    )));
                }
            }
        }
        Ok(contracts.len())
    }

    fn validate_product_feature_contracts(&self) -> Result<usize, XtaskError> {
        let facade = self.package("merman")?;
        let facade_defaults = direct_feature_members(facade, "default")?;
        let expected_defaults = BTreeSet::from([
            "all-diagrams".to_string(),
            "svg".to_string(),
            "layout-shoal".to_string(),
            "native-compact".to_string(),
        ]);
        if facade_defaults != expected_defaults {
            return Err(matrix_error(format!(
                "{}: merman default must equal {expected_defaults:?}, found {facade_defaults:?}",
                facade.manifest_path.display()
            )));
        }

        let rustdoc = self.package("merman-rustdoc")?;
        let rustdoc_defaults = direct_feature_members(rustdoc, "default")?;
        let expected_rustdoc_defaults = expected_defaults;
        if rustdoc_defaults != expected_rustdoc_defaults {
            return Err(matrix_error(format!(
                "{}: merman-rustdoc default must equal {expected_rustdoc_defaults:?}, found {rustdoc_defaults:?}",
                rustdoc.manifest_path.display()
            )));
        }

        let cli = self.package("merman-cli")?;
        if !direct_feature_members(cli, "rustdoc")?.contains("parity-svg") {
            return Err(matrix_error(format!(
                "{}: CLI rustdoc must enable parity-svg",
                cli.manifest_path.display()
            )));
        }
        let dist_metadata = cli.metadata.get("dist").ok_or_else(|| {
            matrix_error(format!(
                "{}: missing published cargo-dist recipe in package metadata",
                cli.manifest_path.display()
            ))
        })?;
        let dist_recipe = CargoDistRecipe::deserialize(dist_metadata).map_err(|error| {
            matrix_error(format!(
                "{}: invalid published cargo-dist recipe: {error}",
                cli.manifest_path.display()
            ))
        })?;
        let published_features = dist_recipe.features.into_iter().collect::<BTreeSet<_>>();
        let cli_defaults = direct_feature_members(cli, "default")?;
        for feature in ["layout-dagre", "layout-elk", "fixes"]
            .into_iter()
            .chain(CLI_RELEASE_ONLY_FEATURES.iter().copied())
        {
            if !published_features.contains(feature) {
                return Err(matrix_error(format!(
                    "{}: published cargo-dist recipe must retain explicit `{feature}`; found {published_features:?}",
                    cli.manifest_path.display()
                )));
            }
        }
        if ["native-fonts", "system-fonts"]
            .iter()
            .any(|feature| !published_features.contains(*feature))
        {
            return Err(matrix_error(format!(
                "{}: published cargo-dist recipe must retain `native-fonts` and `system-fonts` for actual-font measurement; found {published_features:?}",
                cli.manifest_path.display()
            )));
        }
        let mut expected_cli_defaults = published_features;
        expected_cli_defaults
            .retain(|feature| !CLI_RELEASE_ONLY_FEATURES.contains(&feature.as_str()));
        if cli_defaults != expected_cli_defaults {
            return Err(matrix_error(format!(
                "{}: CLI defaults must equal the published cargo-dist recipe excluding {CLI_RELEASE_ONLY_FEATURES:?}; expected {expected_cli_defaults:?}, found {cli_defaults:?}",
                cli.manifest_path.display()
            )));
        }

        Ok(PRODUCT_FEATURE_CONTRACTS)
    }

    fn package(&self, name: &str) -> Result<&CargoPackage, XtaskError> {
        self.packages
            .get(name)
            .ok_or_else(|| matrix_error(format!("required workspace package `{name}` is missing")))
    }

    fn capability_features(&self, package: &CargoPackage) -> Vec<String> {
        capability_contract::CAPABILITY_IDS
            .iter()
            .filter(|feature| package.features.contains_key(**feature))
            .map(|feature| (*feature).to_string())
            .collect()
    }

    fn validate_capability_implications(&self, package: &CargoPackage) -> Result<(), XtaskError> {
        for capability in capability_contract::CAPABILITIES {
            if !package.features.contains_key(capability.id) {
                continue;
            }
            let closure = self.local_closure(&package.name, [capability.id])?;
            for implication in capability.implications {
                let implication_id = implication.id();
                let satisfied = closure.contains(implication_id)
                    || (implication_id == "svg"
                        && package.name == "merman-bindings-core"
                        && closure.contains("svg-slim"));
                if package.features.contains_key(implication_id) && !satisfied {
                    return Err(matrix_error(format!(
                        "{}: feature `{}` must imply this crate's `{}` feature",
                        package.manifest_path.display(),
                        capability.id,
                        implication_id
                    )));
                }
            }
        }
        Ok(())
    }

    fn validate_transport_contracts(&self, packages: &[&str]) -> Result<usize, XtaskError> {
        let mut checked = 0;
        for package_name in packages {
            let package = self.package(package_name)?;
            let target = transport_target(package_name)?;
            let defaults = package.features.get("default").ok_or_else(|| {
                matrix_error(format!(
                    "{}: transport package must declare an explicit empty `default` feature",
                    package.manifest_path.display()
                ))
            })?;
            if !defaults.is_empty() {
                return Err(matrix_error(format!(
                    "{}: transport package defaults must be empty; exact artifact profiles select release features",
                    package.manifest_path.display()
                )));
            }
            if !package.features.contains_key("svg") {
                return Err(matrix_error(format!(
                    "{}: transport package must expose its local `svg` capability leaf",
                    package.manifest_path.display()
                )));
            }
            let target_key = capability_contract::TargetKey::from_id(target)
                .expect("transport target IDs must be owned by the capability descriptor");
            for capability in capability_contract::CAPABILITIES {
                if package.features.contains_key(capability.id)
                    && !capability.targets.contains(&target_key)
                {
                    return Err(matrix_error(format!(
                        "{}: transport target `{target}` cannot expose capability `{}`",
                        package.manifest_path.display(),
                        capability.id
                    )));
                }
            }
            for feature in SVG_ENGINE_FEATURES {
                if !package.features.contains_key(*feature) {
                    continue;
                }
                checked += 1;
                let closure = self.local_closure(package_name, [*feature])?;
                if !closure.contains("svg") {
                    return Err(matrix_error(format!(
                        "{}: transport feature `{feature}` must imply this crate's `svg` feature",
                        package.manifest_path.display()
                    )));
                }
            }
        }
        Ok(checked)
    }

    fn local_closure<'a>(
        &'a self,
        package_name: &str,
        roots: impl IntoIterator<Item = &'a str>,
    ) -> Result<BTreeSet<&'a str>, XtaskError> {
        self.package(package_name)?
            .local_feature_closure(roots)
            .map_err(matrix_error)
    }

    fn transitive_feature_edges<'a>(
        &'a self,
        package_name: &str,
        root: &'a str,
    ) -> Result<BTreeSet<&'a str>, XtaskError> {
        let package = self.package(package_name)?;
        if !package.features.contains_key(root) {
            return Err(matrix_error(format!(
                "{}: forwarding contract references unknown feature `{root}`",
                package.manifest_path.display()
            )));
        }
        Ok(self
            .local_closure(package_name, [root])?
            .into_iter()
            .flat_map(|feature| package.features[feature].iter().map(String::as_str))
            .collect())
    }

    fn build_cases(&self, strict: bool) -> Result<Vec<BuildCase>, XtaskError> {
        let mut cases = BTreeSet::new();
        for (package, features, reason) in [
            ("merman-core", Vec::new(), "core-base"),
            ("merman-markup", Vec::new(), "markup-base"),
            ("merman-markup", vec!["html".to_string()], "markup-leaf"),
            ("merman-markup", vec!["url".to_string()], "markup-leaf"),
            ("merman-markup", vec!["color".to_string()], "markup-leaf"),
            (
                "merman-markup",
                vec!["html".to_string(), "url".to_string(), "color".to_string()],
                "markup-full",
            ),
            ("merman", Vec::new(), "facade-base"),
            ("merman", vec!["svg".to_string()], "facade-svg"),
            (
                "merman",
                vec!["outlined-svg".to_string()],
                "facade-outlined-svg",
            ),
            (
                "merman-bindings-core",
                vec!["outlined-svg".to_string()],
                "bindings-outlined-svg",
            ),
            (
                "merman-export",
                vec!["outlined-svg".to_string()],
                "outlined-svg-minimal",
            ),
            (
                "merman-export",
                vec!["outlined-svg".to_string(), "system-fonts".to_string()],
                "outlined-svg-system-fonts",
            ),
            (
                "merman-render",
                vec![
                    "diagram-class".to_string(),
                    "diagram-er".to_string(),
                    "diagram-state".to_string(),
                    "merman-render-graph/layout-grid".to_string(),
                    "merman-render-graph/layout-layered".to_string(),
                ],
                "graph-layout-provider-unification",
            ),
            (
                "merman-render",
                vec![
                    "diagram-architecture".to_string(),
                    "diagram-c4".to_string(),
                    "diagram-class".to_string(),
                    "diagram-er".to_string(),
                    "diagram-requirement".to_string(),
                    "diagram-state".to_string(),
                    "diagram-usecase".to_string(),
                    "layout-cytoscape".to_string(),
                    "merman-render-graph/layout-shoal".to_string(),
                ],
                "graph-shoal-provider-unification",
            ),
            (
                "merman-render-core",
                vec!["layout-swimlane".to_string()],
                "swimlane-measured-layout",
            ),
            (
                "merman-render-flow",
                vec!["layout-swimlane".to_string()],
                "swimlane-flow-adapter",
            ),
            ("merman-lsp", Vec::new(), "lsp-library"),
            ("merman-lsp", vec!["stdio".to_string()], "lsp-stdio"),
        ] {
            self.package(package)?;
            cases.insert(BuildCase::new(package, features, None, reason));
        }
        self.package("fonttide")?;
        for features in [
            &[][..],
            &["fs"][..],
            &["system-scan"][..],
            &["cluster-fallback"][..],
            &["platform-query"][..],
            &["system-scan", "platform-query"][..],
        ] {
            cases.insert(BuildCase::new(
                "fonttide",
                features
                    .iter()
                    .map(|feature| (*feature).to_owned())
                    .collect(),
                None,
                "fonttide-feature-isolation",
            ));
        }
        cases.insert(BuildCase::with_defaults("merman", None, "facade-default"));
        for features in [
            "all-diagrams,svg,layout-shoal,parity-svg",
            "all-diagrams,svg,layout-shoal,native-compact,parity-svg,rough-svg",
            "diagram-flowchart,svg,layout-shoal",
        ] {
            cases.insert(BuildCase::new(
                "merman",
                features.split(',').map(str::to_owned).collect(),
                None,
                "svg-producer-isolation",
            ));
        }
        for family in ["lean-flowchart", "lean-sequence"] {
            for output in ["lean-draw-list", "lean-compact-svg"] {
                let mut features = vec![family.to_string(), output.to_string()];
                if family == "lean-flowchart" {
                    cases.insert(BuildCase::new(
                        "merman",
                        vec![
                            family.to_string(),
                            output.to_string(),
                            "layout-shoal".to_string(),
                        ],
                        None,
                        "lean-scene-output",
                    ));
                    features.push("layout-shoal-flat".to_string());
                }
                cases.insert(BuildCase::new(
                    "merman",
                    features,
                    None,
                    "lean-scene-output",
                ));
            }
        }
        self.package("merman-rustdoc")?;
        cases.insert(BuildCase::with_defaults(
            "merman-rustdoc",
            None,
            "rustdoc-default",
        ));
        for &(feature, _) in FACADE_CARGO_AGGREGATES {
            cases.insert(BuildCase::new(
                "merman",
                vec![feature.to_string()],
                None,
                "facade-cargo-aggregate",
            ));
        }
        for layout in ["layout-dagre", "layout-shoal"] {
            cases.insert(BuildCase::new(
                "merman",
                ["core-diagrams", "svg", layout]
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                None,
                "facade-core-svg",
            ));
        }
        let transport_package_names = if strict {
            transport_packages().collect::<Vec<_>>()
        } else {
            HOST_TRANSPORT_PACKAGES.to_vec()
        };
        for package_name in transport_package_names {
            let package = self.package(package_name)?;
            let target = if strict {
                self.build_target_for(package_name)
            } else {
                None
            };
            cases.insert(BuildCase::new(
                package_name,
                Vec::new(),
                target.clone(),
                "transport-base",
            ));
            if package.features.contains_key("svg") {
                cases.insert(BuildCase::new(
                    package_name,
                    vec!["svg".to_string()],
                    target.clone(),
                    "transport-svg",
                ));
            }
        }

        for package in self
            .packages
            .values()
            .filter(|package| package.features.contains_key("all-diagrams"))
        {
            if strict || self.build_target_for(&package.name).is_none() {
                cases.insert(BuildCase::new(
                    &package.name,
                    Vec::new(),
                    self.build_target_for(&package.name),
                    "diagram-none",
                ));
                cases.insert(BuildCase::new(
                    &package.name,
                    vec!["all-diagrams".to_string()],
                    self.build_target_for(&package.name),
                    "diagram-all",
                ));
            }
            if strict && DIAGRAM_SINGLETON_OWNERS.contains(&package.name.as_str()) {
                for selector in merman::model::family::diagram_family_selectors()
                    .iter()
                    .filter(|selector| package.features.contains_key(selector.feature))
                {
                    cases.insert(BuildCase::new(
                        &package.name,
                        vec![selector.feature.to_string()],
                        self.build_target_for(&package.name),
                        "diagram-singleton",
                    ));
                }
            } else if (strict || self.build_target_for(&package.name).is_none())
                && ["diagram-flowchart", "diagram-gantt"]
                    .iter()
                    .all(|feature| package.features.contains_key(*feature))
            {
                cases.insert(BuildCase::new(
                    &package.name,
                    vec!["diagram-flowchart".to_string(), "diagram-gantt".to_string()],
                    self.build_target_for(&package.name),
                    "diagram-subset",
                ));
            }
        }
        Ok(cases.into_iter().collect())
    }

    fn build_target_for(&self, package_name: &str) -> Option<String> {
        match package_name {
            "merman-android-jni" => Some("aarch64-linux-android".to_string()),
            "merman-wasi" => Some("wasm32-wasip1".to_string()),
            package if wasm_transport_packages().any(|candidate| candidate == package) => {
                Some("wasm32-unknown-unknown".to_string())
            }
            _ => None,
        }
    }
}

fn transport_target(package: &str) -> Result<&'static str, XtaskError> {
    TRANSPORT_TARGETS
        .iter()
        .find_map(|(candidate, target)| (*candidate == package).then_some(*target))
        .ok_or_else(|| matrix_error(format!("unknown transport package `{package}`")))
}

impl BuildCase {
    fn new(
        package: &str,
        mut features: Vec<String>,
        target: Option<String>,
        reason: &'static str,
    ) -> Self {
        features.sort();
        features.dedup();
        Self {
            package: package.to_string(),
            features,
            default_features: false,
            target,
            reason,
        }
    }

    fn with_defaults(package: &str, target: Option<String>, reason: &'static str) -> Self {
        Self {
            package: package.to_string(),
            features: Vec::new(),
            default_features: true,
            target,
            reason,
        }
    }

    fn comparison_key(&self) -> (&str, bool, &[String], Option<&str>) {
        (
            &self.package,
            self.default_features,
            &self.features,
            self.target.as_deref(),
        )
    }
}

impl PartialEq for BuildCase {
    fn eq(&self, other: &Self) -> bool {
        self.comparison_key() == other.comparison_key()
    }
}

impl Eq for BuildCase {}

impl PartialOrd for BuildCase {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for BuildCase {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.comparison_key().cmp(&other.comparison_key())
    }
}

#[derive(Debug, Default)]
struct ValidationReport {
    capability_bearing_packages: usize,
    capability_leaves: usize,
    empty_defaults: usize,
    published_defaults: usize,
    feature_allowlists: usize,
    forwarding_edges: usize,
    dependency_feature_boundaries: usize,
    transport_engines: usize,
    product_contracts: usize,
}

fn dependency_feature(edge: &str) -> Option<(&str, &str)> {
    let (dependency, feature) = edge.split_once('/')?;
    Some((dependency.trim_end_matches('?'), feature))
}

fn direct_feature_members(
    package: &CargoPackage,
    feature: &str,
) -> Result<BTreeSet<String>, XtaskError> {
    package
        .features
        .get(feature)
        .map(|members| members.iter().cloned().collect())
        .ok_or_else(|| {
            matrix_error(format!(
                "{}: required feature `{feature}` is missing",
                package.manifest_path.display()
            ))
        })
}

fn display_features(features: &[String]) -> String {
    if features.is_empty() {
        "<none>".to_string()
    } else {
        features.join(",")
    }
}

fn display_feature_set(features: &BTreeSet<String>) -> String {
    format!(
        "{{{}}}",
        features.iter().cloned().collect::<Vec<_>>().join(", ")
    )
}

fn isolated_consumer_manifest(
    source: &str,
    fixture_dir: &std::path::Path,
) -> Result<String, XtaskError> {
    let parsed = toml::de::DeTable::parse(source)
        .map_err(|error| matrix_error(format!("invalid isolated consumer manifest: {error}")))?;
    let mut rewrites = Vec::new();
    for section in ["dependencies", "dev-dependencies"] {
        let Some(dependencies) = parsed
            .get_ref()
            .get(section)
            .and_then(|value| value.get_ref().as_table())
        else {
            continue;
        };
        for (name, dependency) in dependencies {
            let Some(path) = dependency.get_ref().get("path") else {
                continue;
            };
            let relative = path.get_ref().as_str().ok_or_else(|| {
                matrix_error(format!(
                    "isolated consumer {section}.{name}.path must be a string"
                ))
            })?;
            if std::path::Path::new(relative).is_absolute() {
                continue;
            }
            let absolute = std::path::absolute(fixture_dir.join(relative)).map_err(|error| {
                matrix_error(format!(
                    "cannot resolve isolated consumer {section}.{name}.path: {error}"
                ))
            })?;
            let absolute = absolute.to_str().ok_or_else(|| {
                matrix_error(format!(
                    "isolated consumer {section}.{name}.path is not UTF-8"
                ))
            })?;
            // TOML basic strings accept JSON string escapes. Escape DEL as well.
            let encoded = serde_json::to_string(absolute)
                .map_err(|error| {
                    matrix_error(format!("cannot encode isolated consumer path: {error}"))
                })?
                .replace('\x7f', "\\u007f");
            rewrites.push((path.span(), encoded));
        }
    }
    // Apply source spans from the end so each earlier offset stays valid.
    rewrites.sort_unstable_by_key(|(span, _)| std::cmp::Reverse(span.start));
    let mut staged = source.to_owned();
    for (span, path) in rewrites {
        staged.replace_range(span, &path);
    }
    Ok(staged)
}

fn run_isolated_diagram_consumers(
    root: &std::path::Path,
    strict: bool,
    shard: Option<MatrixShard>,
) -> Result<(), XtaskError> {
    let target_root = super::target_root();
    let all = merman::model::family::diagram_family_selectors()
        .iter()
        .map(|selector| selector.logical_family_kind)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>()
        .join(",");
    let source_fixture = root.join("crates/xtask/tests/fixtures/diagram-features");
    let fixture = tempfile::Builder::new()
        .prefix("diagram-features-")
        .tempdir()
        .map_err(|error| {
            matrix_error(format!("cannot create isolated diagram consumer: {error}"))
        })?;
    let manifest = fixture.path().join("Cargo.toml");
    let source_manifest = crate::util::read_text(&source_fixture.join("Cargo.toml"))?;
    let staged_manifest = isolated_consumer_manifest(&source_manifest, &source_fixture)?;
    std::fs::write(&manifest, staged_manifest)
        .and_then(|_| std::fs::create_dir_all(fixture.path().join("src")))
        .and_then(|_| {
            std::fs::copy(
                source_fixture.join("src/main.rs"),
                fixture.path().join("src/main.rs"),
            )
        })
        .map_err(|error| {
            matrix_error(format!("cannot stage isolated diagram consumer: {error}"))
        })?;
    // Seed Cargo's version preferences. The isolated package needs its own lock entry.
    std::fs::copy(root.join("Cargo.lock"), fixture.path().join("Cargo.lock")).map_err(|error| {
        matrix_error(format!(
            "cannot seed isolated consumer dependency lock: {error}"
        ))
    })?;
    let embedding = "flowchart,sequence,class,state,er,gantt,pie,gitGraph,mindmap,timeline,quadrantChart,xychart,journey";
    let embedding_models = format!("{embedding},swimlane");
    let diagram_cases = [
        ("none", "", "", "", "", ""),
        (
            "model-flowchart",
            "data-flowchart",
            "",
            "flowchart,swimlane",
            "",
            "",
        ),
        ("model-gantt", "data-gantt", "", "gantt", "", ""),
        (
            "model-subset",
            "data-flowchart,data-gantt",
            "",
            "flowchart,gantt,swimlane",
            "",
            "",
        ),
        ("model-all", "data-all", "", all.as_str(), "", ""),
        ("facade-empty", "facade,merman/svg", "", "", "", ""),
        (
            "facade-layout-only",
            "facade,merman/layout-cytoscape",
            "",
            "",
            "",
            "",
        ),
        (
            "facade-layout-elk-only",
            "facade,merman/layout-elk",
            "",
            "",
            "",
            "",
        ),
        (
            "facade-flowchart",
            "facade,merman/parity-svg,merman/diagram-flowchart,merman/layout-dagre",
            "flowchart",
            "flowchart,swimlane",
            "",
            "",
        ),
        (
            "facade-embedding-subset",
            concat!(
                "facade,merman/parity-svg,merman/layout-cytoscape,merman/layout-dagre,merman/diagram-flowchart,",
                "merman/diagram-sequence,merman/diagram-class,merman/diagram-state,",
                "merman/diagram-er,merman/diagram-gantt,merman/diagram-pie,",
                "merman/diagram-git-graph,merman/diagram-mindmap,merman/diagram-timeline,",
                "merman/diagram-quadrant-chart,merman/diagram-xychart,merman/diagram-journey"
            ),
            embedding,
            embedding_models.as_str(),
            "",
            "",
        ),
        (
            "facade-embedding-all",
            "facade,merman/parity-svg,merman/all-diagrams,merman/layout-cytoscape,merman/layout-dagre",
            all.as_str(),
            all.as_str(),
            "",
            "",
        ),
        (
            "gantt",
            "source,merman-core/diagram-gantt",
            "gantt",
            "gantt",
            "",
            "",
        ),
        (
            "agentflow",
            "source,renderer,merman-core/diagram-agentflow,merman-render/diagram-agentflow,merman-render/layout-dagre",
            "agentflow",
            "agentflow,flowchart,swimlane",
            "agentflow",
            "",
        ),
        (
            "usecase",
            "source,renderer,merman-core/diagram-usecase,merman-render/diagram-usecase,merman-render/layout-dagre",
            "usecase",
            "usecase",
            "usecase",
            "",
        ),
        (
            "flowchart",
            "source,renderer,merman-core/diagram-flowchart,merman-render/diagram-flowchart,merman-render/layout-dagre",
            "flowchart",
            "flowchart,swimlane",
            "flowchart",
            "",
        ),
        (
            "swimlane",
            "source,renderer,merman-core/diagram-swimlane,merman-render/diagram-swimlane,merman-render/layout-dagre",
            "swimlane",
            "flowchart,swimlane",
            "swimlane",
            "",
        ),
        (
            "flowchart-gantt",
            "source,renderer,merman-core/diagram-flowchart,merman-core/diagram-gantt,merman-render/diagram-flowchart,merman-render/diagram-gantt,merman-render/layout-dagre",
            "flowchart,gantt",
            "flowchart,gantt,swimlane",
            "flowchart,gantt",
            "",
        ),
        (
            "renderer-data",
            "renderer,data-flowchart,merman-render/diagram-flowchart,merman-render/layout-dagre",
            "",
            "flowchart,swimlane",
            "flowchart",
            "",
        ),
        (
            "renderer-frozen-output-facts",
            "source-output-facts",
            "info,pie,journey,timeline,packet,radar",
            "info,pie,journey,timeline,packet,radar",
            "info,pie,journey,timeline,packet,radar",
            "",
        ),
        (
            "renderer-asymmetric",
            "source,renderer,merman-core/all-diagrams,merman-render/diagram-flowchart,merman-render/layout-dagre",
            all.as_str(),
            all.as_str(),
            "flowchart",
            "",
        ),
        (
            "editor-asymmetric",
            "editor,merman-core/diagram-flowchart",
            "flowchart",
            "flowchart,swimlane",
            "",
            "",
        ),
        (
            "ascii-data",
            "ascii,data-flowchart,merman-ascii/diagram-flowchart",
            "",
            "flowchart,swimlane",
            "",
            "flowchart",
        ),
        (
            "ascii-gantt-data",
            "ascii,data-gantt,merman-ascii/diagram-gantt",
            "",
            "gantt",
            "",
            "gantt",
        ),
        (
            "ascii-independent-selection",
            "source,ascii,data-flowchart,data-gantt,merman-core/diagram-flowchart,merman-ascii/diagram-gantt",
            "flowchart",
            "flowchart,gantt,swimlane",
            "",
            "gantt",
        ),
        (
            "ascii-asymmetric",
            "source,ascii,merman-core/all-diagrams,merman-ascii/diagram-flowchart",
            all.as_str(),
            all.as_str(),
            "",
            "flowchart",
        ),
    ];
    let mut position = 0usize;
    for (name, features, families, models, render, ascii) in diagram_cases {
        let selected = shard.is_none_or(|shard| shard.includes(position));
        position += 1;
        if !selected {
            continue;
        }
        println!("feature-matrix isolated consumer={name}");
        let mut command = Command::new("cargo");
        command
            .args(["run", "--quiet", "--manifest-path"])
            .arg(&manifest)
            .arg("--no-default-features")
            .env("CARGO_TARGET_DIR", &target_root)
            .env("MERMAN_EXPECTED_FAMILIES", families)
            .env("MERMAN_EXPECTED_MODEL_FAMILIES", models)
            .env("MERMAN_EXPECTED_RENDER_FAMILIES", render)
            .env("MERMAN_EXPECTED_ASCII_FAMILIES", ascii)
            .current_dir(root);
        apply_isolated_consumer_jobs(&mut command);
        if !features.is_empty() {
            command.args(["--features", features]);
        }
        let status = command.status().map_err(|error| {
            matrix_error(format!("cannot run isolated consumer {name}: {error}"))
        })?;
        if !status.success() {
            return Err(matrix_error(format!(
                "isolated diagram consumer {name} failed with {status}"
            )));
        }
    }
    // Test targets activate the broad dev dependency; normal runs above must stay narrow.
    let run_union_test = shard.is_none_or(|shard| shard.includes(position));
    position += 1;
    if run_union_test {
        let mut union_test = Command::new("cargo");
        union_test
            .args(["test", "--quiet", "--manifest-path"])
            .arg(&manifest)
            .args([
                "--no-default-features",
                "--features",
                "source,ascii,data-flowchart,data-gantt,merman-core/diagram-flowchart,merman-ascii/diagram-gantt",
            ])
            .env("CARGO_TARGET_DIR", &target_root)
            .env("MERMAN_EXPECTED_FAMILIES", "flowchart")
            .env("MERMAN_EXPECTED_ASCII_FAMILIES", "gantt")
            .current_dir(root);
        apply_isolated_consumer_jobs(&mut union_test);
        let status = union_test.status().map_err(|error| {
            matrix_error(format!(
                "cannot run model dev-feature union consumer: {error}"
            ))
        })?;
        if !status.success() {
            return Err(matrix_error(format!(
                "model dev-feature union consumer failed with {status}"
            )));
        }
    }
    let run_omitted_check = shard.is_none_or(|shard| shard.includes(position));
    position += 1;
    if run_omitted_check {
        let mut omitted_cmd = Command::new("cargo");
        omitted_cmd
            .args(["check", "--quiet", "--manifest-path"])
            .arg(&manifest)
            .args([
                "--no-default-features",
                "--features",
                "omitted-sequence,data-flowchart,data-gantt",
            ])
            .env("CARGO_TARGET_DIR", &target_root)
            .current_dir(root);
        apply_isolated_consumer_jobs(&mut omitted_cmd);
        let omitted = omitted_cmd.output().map_err(|error| {
            matrix_error(format!("cannot check omitted Sequence payload: {error}"))
        })?;
        let diagnostics = String::from_utf8_lossy(&omitted.stderr);
        if omitted.status.success()
            || !diagnostics.contains("E0432")
            || !diagnostics.contains("sequence")
        {
            return Err(matrix_error(format!(
                "omitted Sequence payload must fail with an unresolved import: {diagnostics}"
            )));
        }
    }
    run_isolated_layout_consumers(root, &source_fixture, &manifest, strict, shard, position)
}

const ANALYSIS_CONSUMER: &str =
    include_str!("../../tests/fixtures/diagram-features/layout/analysis.rs");

const ASCII_CONSUMER: &str = include_str!("../../tests/fixtures/diagram-features/layout/ascii.rs");

const SVG_LAYOUT_CONSUMER: &str =
    include_str!("../../tests/fixtures/diagram-features/layout/svg.rs");

const LAYOUT_CONSUMER_MANIFEST: &str = r#"[package]
name = "diagram-feature-consumer"
version = "0.0.0"
edition = "2024"
publish = false

[workspace]

[dependencies]
merman = { path = "../../../../merman", default-features = false }
"#;

fn run_isolated_layout_consumers(
    root: &std::path::Path,
    source_fixture: &std::path::Path,
    manifest: &std::path::Path,
    strict: bool,
    shard: Option<MatrixShard>,
    start_position: usize,
) -> Result<(), XtaskError> {
    // The first tree resolves the reduced manifest before the existing locked run.
    let staged_manifest = isolated_consumer_manifest(LAYOUT_CONSUMER_MANIFEST, source_fixture)?;
    std::fs::write(manifest, staged_manifest)
        .map_err(|error| matrix_error(format!("cannot stage layout consumer manifest: {error}")))?;

    let mut probes = vec![
        (
            "analysis,diagram-flowchart".to_owned(),
            ANALYSIS_CONSUMER,
            vec![],
            None,
        ),
        (
            "ascii,diagram-flowchart".to_owned(),
            ASCII_CONSUMER,
            vec![],
            Some("dagre"),
        ),
        (
            "svg,parity-svg,diagram-sequence,diagram-pie".to_owned(),
            SVG_LAYOUT_CONSUMER,
            vec!["native"],
            None,
        ),
        (
            "svg,parity-svg,diagram-swimlane".to_owned(),
            SVG_LAYOUT_CONSUMER,
            vec!["swimlane"],
            None,
        ),
        (
            "svg,parity-svg,diagram-flowchart".to_owned(),
            SVG_LAYOUT_CONSUMER,
            vec!["missing"],
            None,
        ),
    ];
    for layout in ["dagre", "elk", "shoal"] {
        probes.push((
            format!("svg,parity-svg,diagram-flowchart,layout-{layout}"),
            SVG_LAYOUT_CONSUMER,
            vec![layout],
            Some(layout),
        ));
    }
    if strict {
        for family in ["class", "er", "state", "requirement"] {
            for layout in ["elk", "shoal"] {
                probes.push((
                    format!("svg,parity-svg,diagram-{family},layout-{layout}"),
                    SVG_LAYOUT_CONSUMER,
                    vec![layout, family],
                    Some(layout),
                ));
            }
        }
    }

    let source = manifest.with_file_name("src").join("main.rs");
    let target_root = super::target_root();
    for (offset, (recipe, program, args, engine)) in probes.into_iter().enumerate() {
        let position = start_position + offset;
        if shard.is_some_and(|shard| !shard.includes(position)) {
            continue;
        }
        println!("feature-matrix isolated layout consumer features={recipe}");
        std::fs::write(&source, program)
            .map_err(|error| matrix_error(format!("cannot stage layout consumer: {error}")))?;
        let features = format!("merman/{}", recipe.replace(',', ",merman/"));
        let cargo = |subcommand| {
            let mut command = Command::new("cargo");
            command
                .args([subcommand, "--quiet", "--manifest-path"])
                .arg(manifest)
                .args(["--no-default-features", "--features", &features])
                .env("CARGO_TARGET_DIR", &target_root)
                .current_dir(root);
            command
        };
        let tree = cargo("tree")
            .env("CARGO_TERM_COLOR", "never")
            .args([
                "--color", "never", "--edges", "normal", "--prefix", "none", "--format", "{p}",
            ])
            .output()
            .map_err(|error| matrix_error(format!("cannot inspect {recipe}: {error}")))?;
        if !tree.status.success() {
            return Err(matrix_error(format!(
                "isolated normal dependencies for {recipe} failed: {}",
                String::from_utf8_lossy(&tree.stderr)
            )));
        }
        let tree = String::from_utf8_lossy(&tree.stdout);
        let packages = tree
            .lines()
            .filter_map(|line| line.split_whitespace().next())
            .collect::<BTreeSet<_>>();
        for (package, required) in [
            ("merman", true),
            (
                "merman-render",
                recipe.split(',').any(|feature| feature == "svg"),
            ),
            ("dugong", engine == Some("dagre")),
            ("dugong-graphlib", engine == Some("dagre")),
            ("merman-layout-elk", engine == Some("elk")),
            ("merman-elk-layered", engine == Some("elk")),
            ("merman-layout-shoal", engine == Some("shoal")),
            ("manatee", false),
        ] {
            if packages.contains(package) != required {
                let expectation = if required { "include" } else { "exclude" };
                return Err(matrix_error(format!(
                    "isolated normal dependencies for {recipe} must {expectation} {package}\n{tree}"
                )));
            }
        }
        let mut run_cmd = cargo("run");
        run_cmd.arg("--locked");
        apply_isolated_consumer_jobs(&mut run_cmd);
        let status = run_cmd
            .arg("--")
            .args(args)
            .status()
            .map_err(|error| matrix_error(format!("cannot run {recipe}: {error}")))?;
        if !status.success() {
            return Err(matrix_error(format!(
                "isolated layout consumer {recipe} failed with {status}"
            )));
        }
        println!(
            "feature-matrix isolated layout consumer passed normal_packages={}",
            packages.len()
        );
    }
    Ok(())
}

fn apply_isolated_consumer_jobs(command: &mut Command) {
    if let Ok(raw) = std::env::var("MERMAN_FEATURE_MATRIX_JOBS") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            command.args(["--jobs", trimmed]);
        }
    }
}

fn verify_svg_dependency_budgets(root: &std::path::Path) -> Result<(), XtaskError> {
    for (package, features, limit) in [
        ("merman", "", 125),
        ("merman-rustdoc", "", 132),
        ("merman", "lean-flowchart,layout-shoal,lean-compact-svg", 41),
    ] {
        let mut command = Command::new("cargo");
        command
            .current_dir(root)
            .env("CARGO_TERM_COLOR", "never")
            .args([
                "tree", "--color", "never", "--locked", "-p", package, "--edges", "normal",
                "--prefix", "none",
            ]);
        if !features.is_empty() {
            command.args(["--no-default-features", "--features", features]);
        }
        let output = command
            .output()
            .map_err(|error| matrix_error(error.to_string()))?;
        if !output.status.success() {
            return Err(matrix_error(
                String::from_utf8_lossy(&output.stderr).into_owned(),
            ));
        }
        let tree = String::from_utf8_lossy(&output.stdout);
        let packages: BTreeSet<_> = tree
            .lines()
            .map(|line| line.trim_end_matches(" (*)"))
            .collect();
        let count = packages.len();
        println!(
            "feature-matrix {package} features={features} normal_packages={count} limit={limit}"
        );
        if count > limit
            || packages.iter().any(|line| {
                line.starts_with("roughr-merman ") || line.starts_with("merman-elk-layered ")
            })
        {
            return Err(matrix_error(format!(
                "{package} features={features} requires at most {limit} packages and excludes roughr-merman and merman-elk-layered: {packages:?}"
            )));
        }
    }
    Ok(())
}

fn run_build_case(root: &std::path::Path, case: &BuildCase) -> Result<(), XtaskError> {
    let mut command = Command::new("cargo");
    command.args(["check", "--locked", "-p", &case.package]);
    if !case.default_features {
        command.arg("--no-default-features");
    }
    if !case.features.is_empty() {
        let features = case.features.join(",");
        command.args(["--features", features.as_str()]);
    }
    if let Some(target) = &case.target {
        command.args(["--target", target]);
    }
    let status = command.current_dir(root).status().map_err(|error| {
        matrix_error(format!(
            "cannot build package `{}` with features `{}`: {error}",
            case.package,
            display_features(&case.features)
        ))
    })?;
    if status.success() {
        Ok(())
    } else {
        Err(matrix_error(format!(
            "package `{}` with features `{}` for target `{}` failed with {status}",
            case.package,
            display_features(&case.features),
            case.target.as_deref().unwrap_or("host")
        )))
    }
}

fn run_artifact_case(
    root: &std::path::Path,
    profile: &ArtifactCheckProfile,
) -> Result<(), XtaskError> {
    let mut command = Command::new("cargo");
    command.args(["check", "--locked"]).current_dir(root);
    profile
        .configure_cargo_command(&mut command)
        .map_err(matrix_error)?;
    let status = command.status().map_err(|error| {
        matrix_error(format!(
            "cannot check artifact feature recipe `{}`: {error}",
            profile.id
        ))
    })?;
    if status.success() {
        Ok(())
    } else {
        Err(matrix_error(format!(
            "artifact feature recipe `{}` failed with {status}",
            profile.id
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::artifact_profiles::CargoDependency;
    use std::path::PathBuf;
    use std::sync::OnceLock;

    #[test]
    fn isolated_consumer_manifests_rebase_their_own_dependencies() {
        let fixture_dir =
            super::super::workspace_root().join("crates/xtask/tests/fixtures/diagram-features");
        for source in [
            include_str!("../../tests/fixtures/diagram-features/Cargo.toml"),
            LAYOUT_CONSUMER_MANIFEST,
        ] {
            let original: toml::Table = toml::from_str(source).unwrap();
            let staged = isolated_consumer_manifest(source, &fixture_dir).unwrap();
            let mut projected: toml::Table = toml::from_str(&staged).unwrap();
            for section in ["dependencies", "dev-dependencies"] {
                let Some(dependencies) = original.get(section).and_then(toml::Value::as_table)
                else {
                    continue;
                };
                for (name, dependency) in dependencies {
                    let Some(relative) = dependency.get("path").and_then(toml::Value::as_str)
                    else {
                        continue;
                    };
                    let path = projected
                        .get_mut(section)
                        .unwrap()
                        .get_mut(name.as_str())
                        .unwrap()
                        .get_mut("path")
                        .unwrap();
                    let absolute = std::path::Path::new(path.as_str().unwrap());
                    assert!(absolute.is_absolute(), "{section}.{name}: {absolute:?}");
                    assert_eq!(
                        absolute.canonicalize().unwrap(),
                        fixture_dir.join(relative).canonicalize().unwrap(),
                    );
                    *path = toml::Value::String(relative.to_owned());
                }
            }
            assert_eq!(original, projected);
        }
    }

    #[test]
    fn isolated_consumer_manifest_quotes_paths_and_preserves_other_values() {
        let fixture_dir = std::env::temp_dir().join("fixture with spaces and 'quotes'");
        let source = r#"
[dependencies]
registry = "1"
local = { path = '../local crate', optional = true }

[dev-dependencies.test-support]
path = "../test\u007fsupport" # preserve this comment
default-features = false

[package.metadata]
path = '../local crate'
"#;
        let staged = isolated_consumer_manifest(source, &fixture_dir).unwrap();
        let parsed: toml::Table = toml::from_str(&staged).unwrap();
        for (field, relative) in [
            (&parsed["dependencies"]["local"]["path"], "../local crate"),
            (
                &parsed["dev-dependencies"]["test-support"]["path"],
                "../test\x7fsupport",
            ),
        ] {
            assert_eq!(
                std::path::Path::new(field.as_str().unwrap()),
                std::path::absolute(fixture_dir.join(relative)).unwrap(),
            );
        }
        assert_eq!(parsed["dependencies"]["registry"].as_str(), Some("1"));
        assert_eq!(
            parsed["package"]["metadata"]["path"].as_str(),
            Some("../local crate")
        );
        assert!(staged.contains("# preserve this comment"));
    }

    const CLI_RELEASE_FEATURES: &[&str] = &[
        "all-diagrams",
        "analysis",
        "ascii",
        "fixes",
        "icons",
        "jpeg",
        "layout-cytoscape",
        "layout-dagre",
        "layout-elk",
        "markdown",
        "math",
        "native-fonts",
        "network-icons",
        "outlined-svg",
        "parallel-markdown",
        "pdf",
        "platform-system-font-default",
        "png",
        "rustdoc",
        "shell-completions",
        "svg",
        "system-clock",
        "system-fonts",
        "system-random",
        "system-timezone",
        "system-timing",
    ];

    fn package(name: &str, features: &[(&str, &[&str])]) -> CargoPackage {
        package_with_metadata(name, features, serde_json::json!({}))
    }

    fn package_with_metadata(
        name: &str,
        features: &[(&str, &[&str])],
        metadata: serde_json::Value,
    ) -> CargoPackage {
        CargoPackage {
            id: format!("{name} 0.0.0 (path+file:///workspace/{name})"),
            name: name.to_string(),
            manifest_path: PathBuf::from(format!("/workspace/{name}/Cargo.toml")),
            publish: None,
            features: features
                .iter()
                .map(|(feature, edges)| {
                    (
                        (*feature).to_string(),
                        edges.iter().map(|edge| (*edge).to_string()).collect(),
                    )
                })
                .collect(),
            metadata,
            dependencies: Vec::new(),
            targets: Vec::new(),
        }
    }

    fn package_with_dependency_features(
        name: &str,
        dependencies: &[(&str, &[&str])],
    ) -> CargoPackage {
        let mut package = package(name, &[]);
        package.dependencies = dependencies
            .iter()
            .map(|(dependency, features)| CargoDependency {
                name: (*dependency).to_string(),
                kind: None,
                uses_default_features: false,
                optional: false,
                features: features
                    .iter()
                    .map(|feature| (*feature).to_string())
                    .collect(),
            })
            .collect();
        package
    }

    fn graph(packages: Vec<CargoPackage>) -> FeatureGraph {
        FeatureGraph {
            packages: packages
                .into_iter()
                .map(|package| (package.name.clone(), package))
                .collect(),
        }
    }

    fn workspace_feature_graph() -> FeatureGraph {
        static WORKSPACE: OnceLock<FeatureGraph> = OnceLock::new();
        FeatureGraph {
            packages: WORKSPACE
                .get_or_init(|| FeatureGraph::load().unwrap())
                .packages
                .clone(),
        }
    }

    #[test]
    fn workspace_manifests_satisfy_static_feature_owner_contracts() {
        let graph = workspace_feature_graph();
        graph.validate_public_feature_allowlists().unwrap();
        graph.validate_facade_cargo_aggregates().unwrap();
        graph
            .validate_empty_default_contracts(EMPTY_DEFAULT_PACKAGES)
            .unwrap();
        graph
            .validate_feature_forwarding(FEATURE_FORWARDING_CONTRACTS)
            .unwrap();
        graph.validate_font_feature_contracts().unwrap();
        graph
            .validate_transport_contracts(&transport_packages().collect::<Vec<_>>())
            .unwrap();
    }

    #[test]
    fn resolved_workspace_satisfies_feature_contracts() {
        FeatureGraph::load().unwrap().validate().unwrap();
    }

    #[test]
    fn facade_cargo_aggregates_reject_missing_and_extra_members() {
        for (feature, extra) in [
            ("core-diagrams", "svg"),
            ("layout-mermaid-legacy", "layout-shoal"),
        ] {
            for omit_member in [false, true] {
                let mut graph = graph(vec![package("merman", FACADE_CARGO_AGGREGATES)]);
                let members = graph
                    .packages
                    .get_mut("merman")
                    .unwrap()
                    .features
                    .get_mut(feature)
                    .unwrap();
                if omit_member {
                    members.pop();
                } else {
                    members.push(extra.to_string());
                }
                let error = graph.validate_facade_cargo_aggregates().unwrap_err();
                assert!(
                    error
                        .to_string()
                        .contains(&format!("`{feature}` must contain only")),
                    "{error}"
                );
            }
        }
    }

    #[test]
    fn facade_cargo_aggregates_do_not_widen_transport_allowlists() {
        for package_name in transport_packages() {
            let graph = graph(vec![package(package_name, FACADE_CARGO_AGGREGATES)]);
            let extras = PUBLIC_FEATURE_ALLOWLIST_EXTRAS
                .iter()
                .find_map(|(candidate, extras)| (*candidate == package_name).then_some(*extras))
                .unwrap();
            let error = graph
                .validate_public_feature_allowlist(package_name, extras)
                .unwrap_err();
            for &(feature, _) in FACADE_CARGO_AGGREGATES {
                assert!(error.to_string().contains(feature), "{error}");
            }
        }
    }

    #[test]
    fn font_owners_require_local_prerequisites_despite_dependency_forwarding() {
        for (name, feature, prerequisite) in [
            ("merman-android-jni", "system-fonts", "svg"),
            ("merman-export", "bundled-fonts", "native-fonts"),
            ("merman-export", "platform-font-query", "native-fonts"),
            ("merman-export", "platform-font-query", "system-fonts"),
            ("merman-bindings-core", "native-fonts", "svg"),
            ("merman-bindings-core", "system-fonts", "native-fonts"),
            (
                "merman-cli",
                "platform-system-font-default",
                "platform-system-font-query",
            ),
            ("merman-ffi", "native-fonts", "svg"),
            ("merman-ffi", "bundled-fonts", "native-fonts"),
            ("merman-ffi", "system-fonts", "native-fonts"),
            ("merman-wasi", "native-fonts", "svg"),
            ("merman-wasi", "bundled-fonts", "native-fonts"),
            ("merman-uniffi", "system-fonts", "svg"),
        ] {
            let mut graph = workspace_feature_graph();
            graph
                .packages
                .get_mut(name)
                .unwrap()
                .features
                .get_mut(feature)
                .unwrap()
                .retain(|edge| edge != prerequisite);

            let error = graph.validate_font_feature_contracts().unwrap_err();
            let message = error.to_string();
            assert!(message.contains(name), "{error}");
            assert!(message.contains(&format!("feature `{feature}`")), "{error}");
            assert!(
                message.contains(&format!("this crate's `{prerequisite}`")),
                "{error}"
            );
        }
    }

    #[test]
    fn fonttide_contracts_keep_scanning_and_platform_queries_opt_in_for_export() {
        let graph = workspace_feature_graph();
        graph.validate_fonttide_features().unwrap();
        for (package, feature, removed, added) in [
            ("fonttide", "system-scan", "fs", "platform-query"),
            (
                "fonttide",
                "platform-query",
                "cluster-fallback",
                "system-scan",
            ),
            (
                "merman-export",
                "native-fonts",
                "fonttide/fs",
                "fonttide/system-scan",
            ),
            (
                "merman-export",
                "system-fonts",
                "fonttide?/system-scan",
                "fonttide/system-scan",
            ),
            (
                "merman-export",
                "platform-font-query",
                "fonttide/platform-query",
                "fonttide/fs",
            ),
            ("merman-export", "png", "", "dep:fonttide"),
            ("merman-export", "system-fonts", "", "native-fonts"),
        ] {
            let mut graph = workspace_feature_graph();
            let members = graph
                .packages
                .get_mut(package)
                .unwrap()
                .features
                .get_mut(feature)
                .unwrap();
            members.retain(|member| member != removed);
            members.push(added.to_owned());
            let error = graph.validate_fonttide_features().unwrap_err().to_string();
            assert!(
                error.contains(package) && error.contains(feature),
                "{error}"
            );
        }

        let mut graph = graph;
        graph
            .packages
            .get_mut("merman-export")
            .unwrap()
            .dependencies
            .iter_mut()
            .find(|dependency| dependency.name == "fonttide")
            .unwrap()
            .optional = false;
        assert!(
            graph
                .validate_fonttide_features()
                .unwrap_err()
                .to_string()
                .contains("optionally")
        );
    }

    #[test]
    fn font_forwarders_reject_wrong_dependency_edges() {
        for contract in FEATURE_FORWARDING_CONTRACTS {
            for feature in contract.features.iter().filter(|feature| {
                matches!(**feature, "native-fonts" | "bundled-fonts" | "system-fonts")
            }) {
                let mut graph = workspace_feature_graph();
                graph
                    .packages
                    .get_mut(contract.package)
                    .unwrap()
                    .features
                    .insert((*feature).to_string(), vec![format!("ambient/{feature}")]);

                let error = graph.validate_feature_forwarding(&[*contract]).unwrap_err();
                assert!(
                    error
                        .to_string()
                        .contains(&format!("must forward `{feature}`")),
                    "{error}"
                );
            }
        }
    }

    #[test]
    fn native_font_owners_reject_eager_dependency_features_and_defaults() {
        for (name, dependency) in [
            ("merman-bindings-core", "merman"),
            ("merman-ffi", "merman-bindings-core"),
            ("merman-ffi", "merman"),
            ("merman-ffi", "merman-export"),
            ("merman-export", "fonttide"),
            ("merman-wasi", "merman-bindings-core"),
            ("merman-wasi", "merman"),
            ("merman-wasi", "merman-export"),
        ] {
            let contract = *DEPENDENCY_FEATURE_CONTRACTS
                .iter()
                .find(|contract| contract.package == name && contract.dependency == dependency)
                .unwrap();
            let owner =
                package_with_dependency_features(name, &[(dependency, contract.expected_features)]);
            graph(vec![owner.clone()])
                .validate_dependency_feature_contracts(&[contract])
                .unwrap();

            let mut widened = owner.clone();
            widened.dependencies[0]
                .features
                .push("native-fonts".to_string());
            let error = graph(vec![widened])
                .validate_dependency_feature_contracts(&[contract])
                .unwrap_err();
            assert!(
                error.to_string().contains("feature boundary expected"),
                "{error}"
            );

            let mut owner = owner;
            owner.dependencies[0].uses_default_features = true;
            let error = graph(vec![owner])
                .validate_dependency_feature_contracts(&[contract])
                .unwrap_err();
            assert!(
                error.to_string().contains("default-feature boundary"),
                "{error}"
            );
        }
    }

    fn product_contract_graph() -> FeatureGraph {
        let cli_defaults = CLI_RELEASE_FEATURES
            .iter()
            .copied()
            .filter(|feature| !CLI_RELEASE_ONLY_FEATURES.contains(feature))
            .collect::<Vec<_>>();
        graph(vec![
            package(
                "merman",
                &[(
                    "default",
                    &["all-diagrams", "svg", "layout-shoal", "native-compact"],
                )],
            ),
            package(
                "merman-rustdoc",
                &[(
                    "default",
                    &["all-diagrams", "svg", "layout-shoal", "native-compact"],
                )],
            ),
            package_with_metadata(
                "merman-cli",
                &[("default", &cli_defaults), ("rustdoc", &["parity-svg"])],
                serde_json::json!({
                    "dist": {
                        "default-features": false,
                        "features": CLI_RELEASE_FEATURES
                    }
                }),
            ),
        ])
    }

    fn diagram_selector_contract_graph() -> FeatureGraph {
        let selectors = merman::model::family::diagram_family_selectors();
        let mut packages = vec![package(
            "merman-markup",
            &[
                ("default", &[]),
                ("html", &[]),
                ("url", &[]),
                ("color", &[]),
            ],
        )];
        for (name, _) in PUBLIC_FEATURE_ALLOWLIST_EXTRAS {
            if NON_DIAGRAM_FEATURE_PACKAGES.contains(name) {
                continue;
            }
            let mut package = package(name, &[]);
            if let Some((_, dependencies)) = PRIVATE_DIAGRAM_AGGREGATES
                .iter()
                .find(|(candidate, _)| candidate == name)
            {
                package.publish = Some(Vec::new());
                package.features.insert(
                    "all-diagrams".to_string(),
                    dependencies
                        .iter()
                        .map(|dependency| format!("{dependency}/all-diagrams"))
                        .collect(),
                );
                package
                    .dependencies
                    .extend(dependencies.iter().map(|dependency| CargoDependency {
                        name: (*dependency).to_string(),
                        kind: None,
                        uses_default_features: false,
                        optional: false,
                        features: Vec::new(),
                    }));
                packages.push(package);
                continue;
            }
            package.features.insert(
                "all-diagrams".to_string(),
                selectors
                    .iter()
                    .map(|selector| selector.feature.to_string())
                    .collect(),
            );
            for selector in selectors {
                let members = if *name == "merman-render" {
                    vec!["svg-runtime".to_string()]
                } else {
                    Vec::new()
                };
                package
                    .features
                    .insert(selector.feature.to_string(), members);
            }
            packages.push(package);
        }
        graph(packages)
    }

    #[test]
    fn diagram_selector_contract_rejects_shared_language_and_optional_dependency_leaks() {
        let selectors = merman::model::family::diagram_family_selectors();
        let mut graph = diagram_selector_contract_graph();
        graph.validate_diagram_selectors().unwrap();
        graph
            .packages
            .get_mut("merman-core")
            .unwrap()
            .features
            .get_mut("diagram-flowchart")
            .unwrap()
            .push("diagram-swimlane".to_string());
        assert!(
            graph
                .validate_diagram_selectors()
                .unwrap_err()
                .to_string()
                .contains("another logical family")
        );
        graph
            .packages
            .get_mut("merman-core")
            .unwrap()
            .features
            .get_mut("diagram-flowchart")
            .unwrap()
            .clear();
        let facade = graph.packages.get_mut("merman").unwrap();
        facade.dependencies.push(CargoDependency {
            name: "merman-render".to_string(),
            kind: None,
            uses_default_features: false,
            optional: true,
            features: Vec::new(),
        });
        for selector in selectors {
            facade
                .features
                .get_mut(selector.feature)
                .unwrap()
                .push(format!("merman-render?/{}", selector.feature));
        }
        graph.validate_diagram_selectors().unwrap();
        for optional in [true, false] {
            let facade = graph.packages.get_mut("merman").unwrap();
            facade.dependencies[0].optional = optional;
            let weak = if optional { "?" } else { "" };
            for selector in selectors {
                facade.features.insert(
                    selector.feature.to_string(),
                    vec![format!("merman-render{weak}/{}", selector.feature)],
                );
            }
            facade
                .features
                .get_mut("diagram-flowchart")
                .unwrap()
                .extend(["shape-data".to_string(), format!("merman-render{weak}/svg")]);
            graph.validate_diagram_selectors().unwrap();
            let wrong_strength = if optional {
                "merman-render/diagram-flowchart"
            } else {
                "merman-render?/diagram-flowchart"
            };
            for unexpected in [
                "merman-render/diagram-sequence",
                "merman-render?/diagram-sequence",
                "merman-render/all-diagrams",
                "merman-render?/all-diagrams",
                "merman-bindings-core/diagram-sequence",
                wrong_strength,
            ] {
                graph
                    .packages
                    .get_mut("merman")
                    .unwrap()
                    .features
                    .get_mut("diagram-flowchart")
                    .unwrap()
                    .push(unexpected.to_string());
                let error = graph.validate_diagram_selectors().unwrap_err();
                assert!(
                    error
                        .to_string()
                        .contains("unexpected diagram selector edge")
                        && error.to_string().contains(unexpected),
                    "{error}"
                );
                graph
                    .packages
                    .get_mut("merman")
                    .unwrap()
                    .features
                    .get_mut("diagram-flowchart")
                    .unwrap()
                    .pop();
            }
        }
        graph.packages.get_mut("merman").unwrap().features.insert(
            "diagram-flowchart".to_string(),
            vec!["merman-render?/diagram-flowchart".to_string()],
        );
        assert!(
            graph
                .validate_diagram_selectors()
                .unwrap_err()
                .to_string()
                .contains("merman-render/diagram-flowchart")
        );
    }

    #[test]
    fn private_aggregate_requires_publish_false_and_explicit_family_forwarding() {
        for &(name, _) in PRIVATE_DIAGRAM_AGGREGATES {
            for (change, message) in [
                ("publish", "requires publish = false"),
                ("selector", "select families through `all-diagrams`"),
                ("edge", "all-diagrams must forward exactly"),
                (
                    "default",
                    "must retain explicit aggregate diagram selection",
                ),
            ] {
                let mut graph = diagram_selector_contract_graph();
                let package = graph.packages.get_mut(name).unwrap();
                match change {
                    "publish" => package.publish = None,
                    "selector" => {
                        package
                            .features
                            .insert("diagram-flowchart".to_string(), Vec::new());
                    }
                    "edge" => {
                        package.features.get_mut("all-diagrams").unwrap().pop();
                    }
                    "default" => package.dependencies[0].uses_default_features = true,
                    _ => unreachable!(),
                }
                let error = graph.validate_diagram_selectors().unwrap_err();
                assert!(error.to_string().contains(message), "{error}");
            }
        }
    }

    #[test]
    fn full_shoal_does_not_enable_svg_pipelines() {
        let graph = workspace_feature_graph();
        for (package, excluded) in [("merman", "svg"), ("merman-render", "svg-runtime")] {
            let edges = graph
                .transitive_feature_edges(package, "layout-shoal")
                .unwrap();
            assert!(!edges.contains(excluded), "{package} enabled {excluded}");
            assert!(!edges.contains("merman-render-core/shoal-bridge"));
        }
    }

    #[test]
    fn scene_feature_requirements_reject_legacy_input_and_weak_forwarding_regressions() {
        for (package, feature, missing) in [
            ("merman-core", "diagram-flowchart", "rich-html"),
            ("merman-core", "diagram-gantt", "source-config"),
            (
                "merman-render",
                "native-compact",
                "merman-render-charts?/native-compact",
            ),
            ("merman-render-core", "paint-scene", "svg-output"),
            ("merman-layout-shoal", "default", "orthogonal-refinement"),
        ] {
            let mut graph = workspace_feature_graph();
            graph
                .packages
                .get_mut(package)
                .unwrap()
                .features
                .get_mut(feature)
                .unwrap()
                .retain(|edge| edge != missing);
            let error = graph.validate_scene_feature_requirements().unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains(&format!("must include `{missing}`")),
                "{error}"
            );
        }
    }

    #[test]
    fn diagram_selectors_allow_only_matching_dev_fixture_forwarding() {
        let mut graph = diagram_selector_contract_graph();
        let ascii = graph.packages.get_mut("merman-ascii").unwrap();
        ascii.dependencies.push(CargoDependency {
            name: "merman-core".to_string(),
            kind: Some("dev".to_string()),
            uses_default_features: false,
            optional: false,
            features: vec!["presentation".to_string()],
        });
        ascii.features.insert(
            "diagram-flowchart".to_string(),
            vec!["merman-core/diagram-flowchart".to_string()],
        );
        graph.validate_diagram_selectors().unwrap();

        for unexpected in ["merman-core/diagram-sequence", "merman-core/all-diagrams"] {
            let members = graph
                .packages
                .get_mut("merman-ascii")
                .unwrap()
                .features
                .get_mut("diagram-flowchart")
                .unwrap();
            members.push(unexpected.to_string());
            assert!(
                graph
                    .validate_diagram_selectors()
                    .unwrap_err()
                    .to_string()
                    .contains("unexpected diagram selector edge")
            );
            graph
                .packages
                .get_mut("merman-ascii")
                .unwrap()
                .features
                .get_mut("diagram-flowchart")
                .unwrap()
                .pop();
        }

        graph.packages.get_mut("merman-ascii").unwrap().dependencies[0].kind = None;
        assert!(
            graph
                .validate_diagram_selectors()
                .unwrap_err()
                .to_string()
                .contains("must forward")
        );
    }

    #[test]
    fn product_feature_contracts_accept_exact_defaults_and_release_recipe() {
        let graph = product_contract_graph();
        assert_eq!(
            graph.validate_product_feature_contracts().unwrap(),
            PRODUCT_FEATURE_CONTRACTS
        );
    }

    #[test]
    fn ascii_diagrams_requires_a_direct_alias_on_every_owner() {
        for name in ASCII_DIAGRAMS_PACKAGES {
            let mut graph = workspace_feature_graph();
            let package = graph.packages.get_mut(*name).unwrap();
            package.features.insert(
                "ascii-diagrams".to_owned(),
                package.features["all-diagrams"].clone(),
            );
            let error = graph.validate_facade_cargo_aggregates().unwrap_err();
            assert!(error.to_string().contains("ascii-diagrams"), "{error}");
        }
    }

    #[test]
    fn facade_default_must_select_shoal() {
        let mut graph = product_contract_graph();
        graph
            .packages
            .get_mut("merman")
            .unwrap()
            .features
            .get_mut("default")
            .unwrap()
            .retain(|feature| feature != "layout-shoal");

        let error = graph.validate_product_feature_contracts().unwrap_err();
        assert!(
            error.to_string().contains("merman default must equal"),
            "{error}"
        );
    }

    #[test]
    fn facade_default_does_not_implicitly_enable_math() {
        let mut graph = product_contract_graph();
        graph
            .packages
            .get_mut("merman")
            .unwrap()
            .features
            .get_mut("default")
            .unwrap()
            .push("math".to_string());

        let error = graph.validate_product_feature_contracts().unwrap_err();
        assert!(
            error.to_string().contains("merman default must equal"),
            "{error}"
        );
    }

    #[test]
    fn rustdoc_default_requires_all_diagrams_svg_and_shoal_only() {
        for defaults in [
            vec!["all-diagrams", "svg"],
            vec!["all-diagrams", "svg", "layout-shoal", "layout-elk"],
            vec!["all-diagrams", "svg", "layout-shoal", "math"],
        ] {
            let defaults = defaults.into_iter().map(str::to_owned).collect();
            let mut graph = product_contract_graph();
            graph
                .packages
                .get_mut("merman-rustdoc")
                .unwrap()
                .features
                .insert("default".to_string(), defaults);

            let error = graph.validate_product_feature_contracts().unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("merman-rustdoc default must equal"),
                "{error}"
            );
        }
    }

    #[test]
    fn cli_release_must_retain_release_only_features() {
        for removed in CLI_RELEASE_ONLY_FEATURES {
            let mut graph = product_contract_graph();
            let release_features = CLI_RELEASE_FEATURES
                .iter()
                .filter(|feature| *feature != removed)
                .copied()
                .collect::<Vec<_>>();
            graph.packages.get_mut("merman-cli").unwrap().metadata["dist"]["features"] =
                serde_json::json!(release_features);

            let error = graph.validate_product_feature_contracts().unwrap_err();
            assert!(
                error.to_string().contains(&format!(
                    "published cargo-dist recipe must retain explicit `{removed}`"
                )),
                "{error}"
            );
        }
    }

    #[test]
    fn cli_release_must_retain_explicit_layouts() {
        for removed in ["layout-dagre", "layout-elk"] {
            let mut graph = product_contract_graph();
            let release_features = CLI_RELEASE_FEATURES
                .iter()
                .copied()
                .filter(|feature| *feature != removed)
                .collect::<Vec<_>>();
            graph.packages.get_mut("merman-cli").unwrap().metadata["dist"]["features"] =
                serde_json::json!(release_features);

            let error = graph.validate_product_feature_contracts().unwrap_err();
            assert!(
                error.to_string().contains(&format!(
                    "published cargo-dist recipe must retain explicit `{removed}`"
                )),
                "{error}"
            );
        }
    }

    #[test]
    fn cli_defaults_must_match_the_release_recipe_excluding_release_only_features() {
        for extra in
            core::iter::once(None).chain(CLI_RELEASE_ONLY_FEATURES.iter().copied().map(Some))
        {
            let mut graph = product_contract_graph();
            let defaults = graph
                .packages
                .get_mut("merman-cli")
                .unwrap()
                .features
                .get_mut("default")
                .unwrap();
            if let Some(feature) = extra {
                defaults.push(feature.to_owned());
            } else {
                defaults.retain(|feature| feature != "analysis");
            }

            let error = graph.validate_product_feature_contracts().unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("CLI defaults must equal the published cargo-dist recipe excluding"),
                "{error}"
            );
        }
    }

    #[test]
    fn cli_release_and_defaults_cannot_jointly_disable_actual_font_measurement() {
        for removed in ["native-fonts", "system-fonts"] {
            let mut graph = product_contract_graph();
            let cli = graph.packages.get_mut("merman-cli").unwrap();
            cli.features
                .get_mut("default")
                .unwrap()
                .retain(|feature| feature != removed);
            let release_features = CLI_RELEASE_FEATURES
                .iter()
                .filter(|feature| **feature != removed)
                .copied()
                .collect::<Vec<_>>();
            cli.metadata["dist"]["features"] = serde_json::json!(release_features);

            let error = graph.validate_product_feature_contracts().unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("must retain `native-fonts` and `system-fonts`"),
                "{error}"
            );
        }
    }

    #[test]
    fn cli_release_and_defaults_cannot_jointly_disable_fixes() {
        let mut graph = product_contract_graph();
        let cli = graph.packages.get_mut("merman-cli").unwrap();
        cli.features
            .get_mut("default")
            .unwrap()
            .retain(|feature| feature != "fixes");
        cli.metadata["dist"]["features"] = serde_json::json!(
            CLI_RELEASE_FEATURES
                .iter()
                .filter(|feature| **feature != "fixes")
                .collect::<Vec<_>>()
        );
        let error = graph.validate_product_feature_contracts().unwrap_err();
        assert!(
            error.to_string().contains("must retain explicit `fixes`"),
            "{error}"
        );
    }

    #[test]
    fn options_accept_only_the_explicit_strict_mode() {
        assert_eq!(
            parse_options(Vec::new()).unwrap(),
            FeatureMatrixOptions::default()
        );
        assert_eq!(
            parse_options(vec!["--strict".to_string()]).unwrap(),
            FeatureMatrixOptions {
                strict: true,
                shard: None,
            }
        );
        assert!(parse_options(vec!["--unknown".to_string()]).is_err());
    }

    #[test]
    fn derived_matrix_groups_preserve_expected_members() {
        let transports = transport_packages().collect::<Vec<_>>();
        let wasm_transports = wasm_transport_packages().collect::<Vec<_>>();

        assert_eq!(
            transports,
            vec![
                "merman-android-jni",
                "merman-ffi",
                "merman-typst-plugin",
                "merman-uniffi",
                "merman-wasi",
                "merman-wasm",
            ]
        );
        assert_eq!(wasm_transports, vec!["merman-typst-plugin", "merman-wasm"]);
        assert!(
            HOST_TRANSPORT_PACKAGES.iter().all(|package| {
                transports.contains(package) && !wasm_transports.contains(package)
            })
        );
    }

    #[test]
    fn transport_engine_must_imply_the_local_svg_leaf() {
        for (feature, edges) in [
            ("layout-dagre", &["binding/layout-dagre"][..]),
            ("layout-elk", &["binding/layout-elk"][..]),
            ("layout-grid", &["binding/layout-grid"][..]),
            ("layout-layered", &["binding/layout-layered"][..]),
        ] {
            let graph = graph(vec![package(
                "merman-wasm",
                &[
                    ("default", &[]),
                    ("svg", &["binding/svg"]),
                    (feature, edges),
                ],
            )]);
            let error = graph
                .validate_transport_contracts(&["merman-wasm"])
                .unwrap_err();
            assert!(
                error.to_string().contains("must imply this crate's `svg`"),
                "{error}"
            );
        }
    }

    #[test]
    fn low_level_packages_must_keep_explicit_empty_defaults() {
        let graph = graph(vec![package(
            "merman-bindings-core",
            &[("default", &["svg"]), ("svg", &["merman/svg"])],
        )]);

        let error = graph
            .validate_empty_default_contracts(&["merman-bindings-core"])
            .unwrap_err();
        assert!(
            error.to_string().contains("default must be empty"),
            "{error}"
        );
    }

    #[test]
    fn roughr_published_defaults_exclude_host_random() {
        let mut roughr = package(
            "roughr-merman",
            &[("default", &[]), ("host-random", &["dep:rand"])],
        );
        let contract = PublishedDefaultContract {
            package: "roughr-merman",
            expected_defaults: &[],
        };
        assert_eq!(
            graph(vec![roughr.clone()])
                .validate_published_default_contracts(&[contract])
                .unwrap(),
            1
        );

        roughr
            .features
            .insert("default".to_string(), vec!["host-random".to_string()]);
        let error = graph(vec![roughr])
            .validate_published_default_contracts(&[contract])
            .unwrap_err();
        assert!(
            error.to_string().contains("published defaults expected"),
            "{error}"
        );
    }

    #[test]
    fn dependency_feature_boundary_rejects_default_feature_leakage() {
        let mut renderer =
            package_with_dependency_features("merman-render", &[("roughr-merman", &[])]);
        let contract = DependencyFeatureContract {
            package: "merman-render",
            dependency: "roughr-merman",
            expected_features: &[],
            expected_uses_default_features: Some(false),
        };
        assert_eq!(
            graph(vec![renderer.clone()])
                .validate_dependency_feature_contracts(&[contract])
                .unwrap(),
            1
        );

        renderer.dependencies[0].uses_default_features = true;
        let error = graph(vec![renderer])
            .validate_dependency_feature_contracts(&[contract])
            .unwrap_err();
        assert!(
            error.to_string().contains("default-feature boundary"),
            "{error}"
        );
    }

    #[test]
    fn dependency_feature_boundary_rejects_workspace_feature_leakage() {
        let graph = graph(vec![package_with_dependency_features(
            "manatee",
            &[("indexmap", &["serde"])],
        )]);
        let contract = DependencyFeatureContract {
            package: "manatee",
            dependency: "indexmap",
            expected_features: &[],
            expected_uses_default_features: None,
        };

        let error = graph
            .validate_dependency_feature_contracts(&[contract])
            .unwrap_err();
        assert!(error.to_string().contains("indexmap"), "{error}");
        assert!(error.to_string().contains("expected {}"), "{error}");
        assert!(error.to_string().contains("found {serde}"), "{error}");
    }

    #[test]
    fn public_feature_allowlist_rejects_acceptance_feature_on_every_production_crate() {
        for name in [
            "merman",
            "merman-model",
            "merman-markup",
            "merman-export",
            "merman-render",
        ] {
            let graph = graph(vec![package(
                name,
                &[("default", &[]), ("internal-theme-acceptance", &[])],
            )]);
            let extras = PUBLIC_FEATURE_ALLOWLIST_EXTRAS
                .iter()
                .find_map(|(candidate, extras)| (*candidate == name).then_some(*extras))
                .unwrap();
            let error = graph
                .validate_public_feature_allowlist(name, extras)
                .unwrap_err();
            assert!(
                error.to_string().contains("internal-theme-acceptance"),
                "{error}"
            );
        }
    }

    #[test]
    fn public_feature_allowlist_rejects_retired_font_features() {
        for (name, extras) in PUBLIC_FEATURE_ALLOWLIST_EXTRAS {
            let graph = graph(vec![package(
                name,
                &[("default", &[]), ("embedded-fonts", &[])],
            )]);
            let error = graph
                .validate_public_feature_allowlist(name, extras)
                .unwrap_err();
            assert!(error.to_string().contains("embedded-fonts"), "{error}");
        }
    }

    #[test]
    fn public_feature_allowlist_does_not_share_font_extras_across_owners() {
        for (name, feature) in [
            ("merman-wasi", "system-fonts"),
            ("merman-wasi", "native-runtime"),
            ("merman-wasm", "bundled-fonts"),
            ("merman", "platform-system-font-default"),
            ("merman-typst-plugin", "bundled-fonts"),
            ("merman-bindings-core", "bundled-fonts"),
        ] {
            let graph = graph(vec![package(name, &[("default", &[]), (feature, &[])])]);
            let extras = PUBLIC_FEATURE_ALLOWLIST_EXTRAS
                .iter()
                .find_map(|(candidate, extras)| (*candidate == name).then_some(*extras))
                .unwrap();
            let error = graph
                .validate_public_feature_allowlist(name, extras)
                .unwrap_err();
            assert!(error.to_string().contains(feature), "{error}");
        }
    }

    #[test]
    fn public_feature_allowlist_still_rejects_unknown_features() {
        let graph = graph(vec![package(
            "merman-render",
            &[
                ("default", &[]),
                ("internal-theme-acceptance", &[]),
                ("internal-theme-acceptance-typo", &[]),
            ],
        )]);
        let extras = PUBLIC_FEATURE_ALLOWLIST_EXTRAS
            .iter()
            .find_map(|(package, extras)| (*package == "merman-render").then_some(*extras))
            .unwrap();

        let error = graph
            .validate_public_feature_allowlist("merman-render", extras)
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("unexpected public Cargo features"),
            "{error}"
        );
        assert!(
            error.to_string().contains("internal-theme-acceptance-typo"),
            "{error}"
        );
    }

    #[test]
    fn public_feature_allowlist_rejects_retired_presets() {
        let graph = graph(vec![package(
            "merman-wasm",
            &[("default", &[]), ("svg", &[]), ("full", &["svg"])],
        )]);

        let error = graph
            .validate_public_feature_allowlist("merman-wasm", &[])
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("unexpected public Cargo features"),
            "{error}"
        );
        assert!(error.to_string().contains("full"), "{error}");
    }

    #[test]
    fn forwarding_contract_requires_the_dependency_capability_edge() {
        let graph = graph(vec![package(
            "merman-wasm",
            &[("default", &[]), ("svg", &["dep:js-sys"])],
        )]);
        let contract = FeatureForwardingContract {
            package: "merman-wasm",
            dependency: "merman-bindings-core",
            features: &["svg"],
        };

        let error = graph.validate_feature_forwarding(&[contract]).unwrap_err();
        assert!(error.to_string().contains("must forward `svg`"), "{error}");
    }

    #[test]
    fn forwarding_contract_follows_local_groups_and_cycles() {
        let mut owner = package(
            "merman-wasm",
            &[
                ("svg", &["renderer"]),
                ("renderer", &["svg", "merman-bindings-core?/svg"]),
            ],
        );
        let contract = FeatureForwardingContract {
            package: "merman-wasm",
            dependency: "merman-bindings-core",
            features: &["svg"],
        };
        graph(vec![owner.clone()])
            .validate_feature_forwarding(&[contract])
            .unwrap();

        owner.features.get_mut("renderer").unwrap().pop();
        let error = graph(vec![owner])
            .validate_feature_forwarding(&[contract])
            .unwrap_err();
        assert!(error.to_string().contains("must forward `svg`"), "{error}");
    }

    #[test]
    fn default_build_cases_remain_distinct_from_empty_feature_builds() {
        let no_defaults = BuildCase::new("merman", Vec::new(), None, "facade-base");
        let defaults = BuildCase::with_defaults("merman", None, "facade-default");
        let cases = BTreeSet::from([no_defaults, defaults]);

        assert_eq!(cases.len(), 2);
        assert!(cases.iter().any(|case| case.default_features));
        assert!(cases.iter().any(|case| !case.default_features));
    }

    #[test]
    fn strict_singletons_are_owned_by_library_and_wasm_boundaries() {
        let mut graph = workspace_feature_graph();
        let partial = package(
            "private-partial-package",
            &[
                ("all-diagrams", &["merman/all-diagrams"]),
                ("diagram-flowchart", &["merman/diagram-flowchart"]),
                ("diagram-gantt", &["merman/diagram-gantt"]),
            ],
        );
        graph.packages.insert(partial.name.clone(), partial);
        graph.validate_diagram_selectors().unwrap();
        let cases = graph.build_cases(true).unwrap();
        let singleton_features = |package_name: &str| {
            cases
                .iter()
                .filter(|case| case.package == package_name && case.reason == "diagram-singleton")
                .map(|case| {
                    assert!(!case.default_features);
                    assert_eq!(case.features.len(), 1);
                    case.features[0].clone()
                })
                .collect::<BTreeSet<_>>()
        };
        assert_eq!(
            singleton_features("private-partial-package"),
            BTreeSet::new()
        );
        let expected = merman::model::family::diagram_family_selectors()
            .iter()
            .map(|selector| selector.feature.to_string())
            .collect::<BTreeSet<_>>();
        for package in graph.packages.values() {
            if DIAGRAM_SINGLETON_OWNERS.contains(&package.name.as_str()) {
                assert_eq!(
                    singleton_features(&package.name),
                    expected,
                    "{}",
                    package.name
                );
            } else {
                assert!(
                    singleton_features(&package.name).is_empty(),
                    "{}",
                    package.name
                );
            }
            if !package.features.contains_key("all-diagrams") {
                continue;
            }
            let exists = |features: &[&str]| {
                cases.iter().any(|case| {
                    case.package == package.name
                        && case.features == features
                        && !case.default_features
                })
            };
            assert!(exists(&[]) && exists(&["all-diagrams"]), "{}", package.name);
            if !DIAGRAM_SINGLETON_OWNERS.contains(&package.name.as_str())
                && package.features.contains_key("diagram-flowchart")
                && package.features.contains_key("diagram-gantt")
            {
                assert!(
                    exists(&["diagram-flowchart", "diagram-gantt"]),
                    "{}",
                    package.name
                );
            }
        }

        graph
            .packages
            .get_mut("merman-render")
            .unwrap()
            .features
            .remove("diagram-block");
        let error = graph.validate_diagram_selectors().unwrap_err();
        assert!(
            error
                .to_string()
                .contains("required feature `diagram-block` is missing"),
            "{error}"
        );
    }

    #[test]
    fn markup_matrix_covers_empty_leaves_and_full_without_diagram_selectors() {
        let graph = workspace_feature_graph();
        graph.validate_diagram_selectors().unwrap();
        let cases = graph.build_cases(false).unwrap();
        let markup = cases
            .iter()
            .filter(|case| case.package == "merman-markup")
            .map(|case| {
                assert!(!case.default_features);
                case.features
                    .iter()
                    .map(String::as_str)
                    .collect::<BTreeSet<_>>()
            })
            .collect::<BTreeSet<_>>();
        assert_eq!(
            markup,
            BTreeSet::from([
                BTreeSet::new(),
                BTreeSet::from(["html"]),
                BTreeSet::from(["url"]),
                BTreeSet::from(["color"]),
                BTreeSet::from(["html", "url", "color"]),
            ])
        );
        let mut model = cases.iter().filter(|case| case.package == "merman-model");
        assert!(model.clone().any(|case| case.features.is_empty()));
        assert!(model.clone().any(|case| case.features == ["all-diagrams"]));
        assert!(model.any(|case| case.features == ["diagram-flowchart", "diagram-gantt"]));
    }

    #[test]
    fn transport_cases_use_their_real_compile_targets_in_strict_mode() {
        let graph = graph(Vec::new());
        assert_eq!(
            graph.build_target_for("merman-android-jni").as_deref(),
            Some("aarch64-linux-android")
        );
        assert_eq!(
            graph.build_target_for("merman-wasm").as_deref(),
            Some("wasm32-unknown-unknown")
        );
        assert_eq!(
            graph.build_target_for("merman-typst-plugin").as_deref(),
            Some("wasm32-unknown-unknown")
        );
        assert_eq!(graph.build_target_for("merman-ffi"), None);
        assert_eq!(transport_target("merman-wasi").unwrap(), "native");
        assert_eq!(
            graph.build_target_for("merman-wasi").as_deref(),
            Some("wasm32-wasip1")
        );
    }

    #[test]
    fn wasi_build_cases_use_wasip1_without_expanding_the_representative_matrix() {
        let graph = workspace_feature_graph();
        let representative = graph.build_cases(false).unwrap();
        assert!(
            !representative
                .iter()
                .any(|case| case.package == "merman-wasi")
        );

        let strict = graph.build_cases(true).unwrap();
        let wasi = strict
            .iter()
            .filter(|case| case.package == "merman-wasi")
            .collect::<Vec<_>>();
        assert!(!wasi.is_empty());
        assert!(wasi.iter().all(|case| {
            case.target.as_deref() == Some("wasm32-wasip1") && !case.default_features
        }));
        for features in [
            vec![],
            vec!["svg"],
            vec!["all-diagrams"],
            vec!["diagram-flowchart", "diagram-gantt"],
        ] {
            assert!(
                wasi.iter().any(|case| case.features == features),
                "{features:?}"
            );
        }
        for selector in merman::model::family::diagram_family_selectors() {
            assert!(!wasi.iter().any(|case| case.features == [selector.feature]));
        }

        let (catalog, _) = super::super::artifact_profiles::load_feature_matrix_inputs().unwrap();
        let artifact_cases = catalog.into_check_profiles();
        let wasi_artifacts = artifact_cases
            .iter()
            .filter(|case| case.package == "merman-wasi")
            .collect::<Vec<_>>();
        assert!(!wasi_artifacts.is_empty());
        for case in wasi_artifacts {
            assert_eq!(case.target_triple.as_deref(), Some("wasm32-wasip1"));
            for feature in ["native-fonts", "png"] {
                assert!(
                    case.features.iter().any(|selected| selected == feature),
                    "{} must select {feature}",
                    case.id
                );
            }
        }
    }

    #[test]
    fn shard_option_parses_and_partitions_deterministically() {
        let parsed = parse_options(vec![
            "--strict".to_string(),
            "--shard".to_string(),
            "2/3".to_string(),
        ])
        .unwrap();
        assert_eq!(
            parsed,
            FeatureMatrixOptions {
                strict: true,
                shard: Some(MatrixShard { index: 2, total: 3 }),
            }
        );

        let inline = parse_options(vec!["--shard=1/3".to_string()]).unwrap();
        assert_eq!(
            inline,
            FeatureMatrixOptions {
                strict: false,
                shard: Some(MatrixShard { index: 1, total: 3 }),
            }
        );

        for invalid in ["0/3", "4/3", "1/0", "abc", "1/2/3"] {
            assert!(
                parse_options(vec![format!("--shard={invalid}")]).is_err(),
                "{invalid}"
            );
        }

        let shards = [
            MatrixShard { index: 1, total: 3 },
            MatrixShard { index: 2, total: 3 },
            MatrixShard { index: 3, total: 3 },
        ];
        for position in 0..70 {
            let owners = shards
                .iter()
                .filter(|shard| shard.includes(position))
                .count();
            assert_eq!(owners, 1, "position {position} must belong to one shard");
        }
        // Every shard receives a balanced slice of isolated consumers instead of dumping all on shard 1.
        let four_shards = [
            MatrixShard { index: 1, total: 4 },
            MatrixShard { index: 2, total: 4 },
            MatrixShard { index: 3, total: 4 },
            MatrixShard { index: 4, total: 4 },
        ];
        let counts: Vec<usize> = four_shards
            .iter()
            .map(|shard| (0..35).filter(|&pos| shard.includes(pos)).count())
            .collect();
        assert_eq!(counts, vec![9, 9, 9, 8]);
    }

    #[test]
    fn outlined_svg_minimal_matrix_and_forwarding_are_enforced() {
        let graph = workspace_feature_graph();
        let cases = graph.build_cases(false).unwrap();
        for (pkg, expected_features) in [
            ("merman-export", vec!["outlined-svg"]),
            ("merman-export", vec!["outlined-svg", "system-fonts"]),
            ("merman", vec!["outlined-svg"]),
            ("merman-bindings-core", vec!["outlined-svg"]),
        ] {
            assert!(
                cases.iter().any(|case| case.package == pkg
                    && !case.default_features
                    && case.features == expected_features),
                "missing minimal outlined-svg build case for {pkg} with {expected_features:?}"
            );
        }
        assert!(FEATURE_FORWARDING_CONTRACTS.iter().any(|contract| {
            contract.package == "merman-cli"
                && contract.dependency == "merman"
                && contract.features.contains(&"outlined-svg")
        }));
        assert!(FEATURE_FORWARDING_CONTRACTS.iter().any(|contract| {
            contract.package == "merman"
                && contract.dependency == "merman-export"
                && contract.features.contains(&"outlined-svg")
        }));
    }
}
