//! Canonical entity-relationship graph and vocabulary.

#[cfg(feature = "compat-json")]
pub mod compat;

use indexmap::IndexMap;

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct ErDiagramModel {
    #[serde(default, rename = "accTitle")]
    pub acc_title: Option<String>,
    #[serde(default, rename = "accDescr")]
    pub acc_descr: Option<String>,
    pub direction: String,
    #[serde(default)]
    pub classes: IndexMap<String, ErClassDef>,
    #[serde(default)]
    pub entities: IndexMap<String, ErEntity>,
    #[serde(default)]
    pub relationships: Vec<ErRelationship>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subgraphs: Vec<ErSubgraph>,
}

/// Source occurrences that disambiguate scopes when entity names also name subgraphs.
#[derive(Debug, Clone, Default)]
pub struct ErRenderTopology {
    /// Indexed by declaration order in `ErDiagramModel::entities`.
    pub declared_entities: Vec<bool>,
    /// Source membership of each subgraph occurrence, in `ErDiagramModel::subgraphs` order.
    pub group_members: Vec<Vec<ErGroupMember>>,
    /// Completed subgraphs named by each authored relationship at the time of its declaration.
    pub relationship_groups: Vec<[Option<usize>; 2]>,
}

impl ErRenderTopology {
    #[cfg(feature = "presentation-data")]
    pub(crate) fn retained_bytes(&self) -> usize {
        use std::mem::size_of;
        self.group_members.iter().fold(
            self.declared_entities
                .capacity()
                .saturating_add(
                    self.group_members
                        .capacity()
                        .saturating_mul(size_of::<Vec<ErGroupMember>>()),
                )
                .saturating_add(
                    self.relationship_groups
                        .capacity()
                        .saturating_mul(size_of::<[Option<usize>; 2]>()),
                ),
            |bytes, members| {
                bytes.saturating_add(
                    members
                        .capacity()
                        .saturating_mul(size_of::<ErGroupMember>()),
                )
            },
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErGroupMember {
    Entity(usize),
    Subgraph(usize),
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct ErAttribute {
    #[serde(rename = "type")]
    pub ty: String,
    pub name: String,
    #[serde(default)]
    pub keys: Vec<String>,
    #[serde(default)]
    pub comment: String,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct ErRelSpec {
    #[serde(rename = "cardA")]
    pub card_a: String,
    #[serde(rename = "cardB")]
    pub card_b: String,
    #[serde(rename = "relType")]
    pub rel_type: String,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct ErRelationship {
    #[serde(rename = "entityA")]
    pub entity_a: String,
    #[serde(default, rename = "roleA")]
    pub role_a: String,
    #[serde(rename = "entityB")]
    pub entity_b: String,
    #[serde(default, rename = "relSpec")]
    pub rel_spec: ErRelSpec,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct ErClassDef {
    pub id: String,
    #[serde(default)]
    pub styles: Vec<String>,
    #[serde(default, rename = "textStyles")]
    pub text_styles: Vec<String>,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct ErSubgraph {
    #[serde(default)]
    pub classes: Vec<String>,
    #[serde(default, rename = "cssStyles")]
    pub css_styles: Vec<String>,
    #[serde(default)]
    pub dir: Option<String>,
    pub id: String,
    #[serde(default, rename = "labelType")]
    pub label_type: String,
    #[serde(default)]
    pub nodes: Vec<String>,
    pub title: String,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct ErEntity {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub attributes: Vec<ErAttribute>,
    #[serde(default)]
    pub alias: String,
    #[serde(default)]
    pub shape: String,
    #[serde(default, rename = "cssClasses")]
    pub css_classes: String,
    #[serde(default, rename = "cssStyles")]
    pub css_styles: Vec<String>,
}

impl ErEntity {
    /// Returns the visible entity label source selected by Mermaid's ER renderer.
    #[cfg(feature = "presentation-data")]
    pub fn label_source_for_render(&self) -> &str {
        if self.alias.is_empty() {
            self.label.as_str()
        } else {
            self.alias.as_str()
        }
    }
}
