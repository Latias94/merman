use std::collections::HashMap;

use merman_model::families::er::{ErDiagramModel, ErRelationship};
use merman_render_core::{Error, Result};

/// Maps a hidden ER entity's generated ID to the subgraph drawn in its place.
#[doc(hidden)]
pub struct ErEndpointAliases<'a>(HashMap<&'a str, &'a str>);

impl<'a> ErEndpointAliases<'a> {
    pub fn new(
        model: &'a ErDiagramModel,
        mut charge: impl FnMut(usize) -> Result<()>,
    ) -> Result<Self> {
        let mut aliases = HashMap::new();
        for group in &model.subgraphs {
            charge(group.id.len().max(1))?;
            if let Some(entity) = model.entities.get(&group.id) {
                charge(entity.id.len().max(1))?;
                aliases
                    .try_reserve(1)
                    .map_err(|_| Error::LayoutAllocationFailed { backend: "er" })?;
                aliases.insert(entity.id.as_str(), group.id.as_str());
            }
        }
        if !aliases.is_empty() {
            // An explicitly addressed subgraph retains its literal ID.
            for group in &model.subgraphs {
                charge(group.id.len().max(1))?;
                aliases.remove(group.id.as_str());
            }
        }
        Ok(Self(aliases))
    }

    pub fn ends(&self, relation: &'a ErRelationship) -> [&'a str; 2] {
        [relation.entity_a.as_str(), relation.entity_b.as_str()]
            .map(|id| self.0.get(id).copied().unwrap_or(id))
    }
}
