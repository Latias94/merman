use crate::MermaidConfig;
#[cfg(feature = "lean-presentation")]
use crate::config::presentation::SourcePresentationConfig;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

#[cfg(feature = "editor-facts")]
pub(crate) mod editor_rename_policy;

static UPSTREAM_DEFAULT_CONFIG: OnceLock<MermaidConfig> = OnceLock::new();
static DEFAULT_SITE_CONFIG: OnceLock<MermaidConfig> = OnceLock::new();
#[cfg(feature = "lean-presentation")]
static DEFAULT_PRESENTATION_CONFIG: OnceLock<SourcePresentationConfig> = OnceLock::new();
static DEFAULT_CONFIG_SCHEMA: OnceLock<ConfigSchemaNode> = OnceLock::new();

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct DefaultConfigShape {
    baseline_version: String,
    config_paths: BTreeSet<String>,
    dictionary_paths: BTreeSet<String>,
}

/// Path-aware Mermaid default-configuration schema tree projected from the pinned baseline.
#[derive(Debug)]
pub(crate) enum ConfigSchemaNode {
    /// Terminal configuration field (scalar, array, function, or undefined leaf).
    Leaf,
    /// Literal key-value dictionary container (`sankey.nodeColors`, `treeView.*Icons`,
    /// `grid.placements`, `themeVariables`). `known_children` captures upstream keys
    /// inside `themeVariables` for directive admission.
    Dictionary {
        known_children: BTreeMap<String, ConfigSchemaNode>,
    },
    /// Structured configuration object with explicit allowed child keys.
    Object(BTreeMap<String, ConfigSchemaNode>),
}

impl ConfigSchemaNode {
    pub(crate) fn child(&self, key: &str) -> Option<&Self> {
        match self {
            Self::Object(children)
            | Self::Dictionary {
                known_children: children,
            } => children.get(key),
            Self::Leaf => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn is_dictionary(&self) -> bool {
        matches!(self, Self::Dictionary { .. })
    }

    #[cfg(test)]
    pub(crate) fn resolve_path(&self, path: &[&str]) -> Option<&Self> {
        path.iter()
            .try_fold(self, |node, segment| node.child(segment))
    }
}

fn insert_schema_path(root: &mut BTreeMap<String, ConfigSchemaNode>, path: &str, dictionary: bool) {
    let mut segments = path.split('.').peekable();
    let mut current = root;
    while let Some(segment) = segments.next() {
        if segments.peek().is_none() {
            let entry = current
                .entry(segment.to_owned())
                .or_insert(ConfigSchemaNode::Leaf);
            if dictionary {
                let known_children = match std::mem::replace(entry, ConfigSchemaNode::Leaf) {
                    ConfigSchemaNode::Object(children)
                    | ConfigSchemaNode::Dictionary {
                        known_children: children,
                    } => children,
                    ConfigSchemaNode::Leaf => BTreeMap::new(),
                };
                *entry = ConfigSchemaNode::Dictionary { known_children };
            }
            return;
        }
        let entry = current
            .entry(segment.to_owned())
            .or_insert_with(|| ConfigSchemaNode::Object(BTreeMap::new()));
        if matches!(entry, ConfigSchemaNode::Leaf) {
            *entry = ConfigSchemaNode::Object(BTreeMap::new());
        }
        current = match entry {
            ConfigSchemaNode::Object(children)
            | ConfigSchemaNode::Dictionary {
                known_children: children,
            } => children,
            ConfigSchemaNode::Leaf => unreachable!("intermediate config schema node is a map"),
        };
    }
}

/// Returns the path-aware schema root used to sanitize Mermaid directives and frontmatter.
pub(crate) fn default_config_schema() -> &'static ConfigSchemaNode {
    DEFAULT_CONFIG_SCHEMA.get_or_init(|| {
        let shape: DefaultConfigShape =
            serde_json::from_str(include_str!("default_config_shape.json"))
                .expect("generated default config shape JSON is valid");
        assert_eq!(
            shape.baseline_version,
            crate::baseline::PINNED_MERMAID_BASELINE_VERSION,
            "generated default config shape targets the pinned Mermaid baseline"
        );
        let mut root = BTreeMap::new();
        for path in &shape.config_paths {
            insert_schema_path(&mut root, path, false);
        }
        for path in &shape.dictionary_paths {
            insert_schema_path(&mut root, path, true);
        }
        ConfigSchemaNode::Object(root)
    })
}

pub(crate) fn upstream_default_config() -> MermaidConfig {
    UPSTREAM_DEFAULT_CONFIG
        .get_or_init(|| {
            let json_text = include_str!("default_config.json");
            let value: serde_json::Value =
                serde_json::from_str(json_text).expect("generated default config JSON is valid");
            MermaidConfig::from_value(value)
        })
        .clone()
}

pub fn default_site_config() -> MermaidConfig {
    DEFAULT_SITE_CONFIG
        .get_or_init(|| {
            let mut config = upstream_default_config();
            crate::config::apply_hardened_site_policy(&mut config);
            config
        })
        .clone()
}

/// Returns hardened full configuration with its initialization mutation history.
#[cfg(feature = "lean-presentation")]
pub fn default_presentation_config() -> SourcePresentationConfig {
    DEFAULT_PRESENTATION_CONFIG
        .get_or_init(|| {
            let mut config = SourcePresentationConfig::from_config(upstream_default_config());
            crate::config::presentation::apply_hardened_site_policy(&mut config);
            config
        })
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_schema_tracks_exact_paths_and_dictionary_containers() {
        let schema = default_config_schema();
        assert!(schema.resolve_path(&["flowchart"]).is_some());
        assert!(schema.resolve_path(&["flowchart", "htmlLabels"]).is_some());
        assert!(schema.resolve_path(&["htmlLabels"]).is_some());
        assert!(
            schema
                .resolve_path(&["flowchart", "subGraphTitleMargin", "top"])
                .is_some()
        );
        assert!(schema.resolve_path(&["sequence", "messageFont"]).is_some());
        assert!(schema.resolve_path(&["mindmap", "layout"]).is_some());
        assert!(
            schema
                .resolve_path(&["themeVariables", "primaryColor"])
                .is_some()
        );
        assert!(
            schema
                .resolve_path(&["themeVariables", "radar", "axisColor"])
                .is_some()
        );
        assert!(schema.resolve_path(&["wardley-beta"]).is_none());
        assert!(
            schema
                .resolve_path(&["sankey", "nodeColors"])
                .is_some_and(ConfigSchemaNode::is_dictionary)
        );
        assert!(
            schema
                .resolve_path(&["treeView", "filenameIcons"])
                .is_some_and(ConfigSchemaNode::is_dictionary)
        );
        assert!(
            schema
                .resolve_path(&["treeView", "extensionIcons"])
                .is_some_and(ConfigSchemaNode::is_dictionary)
        );
        assert!(
            schema
                .resolve_path(&["grid", "placements"])
                .is_some_and(ConfigSchemaNode::is_dictionary)
        );
        assert!(
            schema
                .resolve_path(&["themeVariables"])
                .is_some_and(ConfigSchemaNode::is_dictionary)
        );

        assert!(schema.resolve_path(&["notAConfigKey"]).is_none());
        assert!(
            schema
                .resolve_path(&["flowchart", "securityLevel"])
                .is_none()
        );
        assert!(schema.resolve_path(&["flowchart", "nodeColors"]).is_none());
        assert!(
            schema
                .resolve_path(&["flowchart", "dompurifyConfig"])
                .is_none()
        );
        assert!(
            schema
                .resolve_path(&["themeVariables", "maxEdges"])
                .is_none()
        );
    }
}
