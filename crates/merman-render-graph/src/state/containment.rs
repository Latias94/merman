use indexmap::IndexSet;
use merman_model::{OperationPhase, families::state::StateDiagramRenderModel};
use merman_render_core::{Error, Result, resources::OperationWorkMeter};

use super::{HiddenPrefixMatcher, state_node_is_effective_group};

#[derive(Debug)]
pub struct StateContainment {
    node_ids: IndexSet<String>,
    parents: Vec<Option<usize>>,
    dangling: Vec<Option<usize>>,
    aliases: Vec<usize>,
    wrappers: Vec<Option<usize>>,
    depths: Vec<(usize, bool)>,
    hidden: HiddenPrefixMatcher,
}

pub(super) fn allocation_failed() -> Error {
    Error::LayoutAllocationFailed { backend: "state" }
}

pub(super) fn buffer<T>(capacity: usize) -> Result<Vec<T>> {
    let mut values = Vec::new();
    values
        .try_reserve_exact(capacity)
        .map_err(|_| allocation_failed())?;
    Ok(values)
}

impl StateContainment {
    pub(super) fn build(
        model: &StateDiagramRenderModel,
        wrap_notes: bool,
        work: &OperationWorkMeter,
        phase: OperationPhase,
    ) -> Result<Self> {
        let plan = model.effective_containment(
            wrap_notes,
            |units| work.charge_work(units, phase).map_err(Error::from),
            allocation_failed,
            |id| Error::InvalidModel {
                message: format!("duplicate State node {id}"),
            },
        )?;
        if wrap_notes {
            for source in &plan.dangling {
                work.charge_work(1, phase)?;
                if let Some(source) = source {
                    let node = &model.nodes[*source];
                    let parent = node.parent_id.as_deref().expect("dangling State parent");
                    return Err(invalid_group_parent(&node.id, parent));
                }
            }
        }
        let depths = plan.depth.map_err(|slot| Error::InvalidModel {
            message: format!("state parent cycle involving {}", model.nodes[slot].id),
        })?;
        work.policy()
            .check_model_complexity(merman_model::resources::ModelComplexity::new(
                0,
                0,
                plan.maximum_depth,
            ))?;
        if wrap_notes {
            for (child, parent) in plan.parents.iter().enumerate() {
                work.charge_work(1, phase)?;
                if let Some(parent) = parent
                    && !state_node_is_effective_group(&model.nodes[*parent])
                {
                    return Err(invalid_group_parent(
                        &model.nodes[child].id,
                        &model.nodes[*parent].id,
                    ));
                }
            }
        }
        let mut node_ids = IndexSet::new();
        node_ids
            .try_reserve(model.nodes.len())
            .map_err(|_| allocation_failed())?;
        for node in &model.nodes {
            work.charge_work(node.id.len().max(1), phase)?;
            let mut id = String::new();
            id.try_reserve_exact(node.id.len())
                .map_err(|_| allocation_failed())?;
            id.push_str(&node.id);
            node_ids.insert(id);
        }
        Ok(Self {
            node_ids,
            parents: plan.parents,
            dangling: plan.dangling,
            aliases: plan.aliases,
            wrappers: plan.wrappers,
            depths,
            hidden: HiddenPrefixMatcher::new(plan.hidden),
        })
    }

    pub(super) fn validate_svg_model(
        &self,
        model: &StateDiagramRenderModel,
        work: &OperationWorkMeter,
    ) -> Result<()> {
        let mismatch = || Error::InvalidModel {
            message: "State containment does not match the SVG model node ID sequence".to_owned(),
        };
        work.checkpoint(OperationPhase::Emit)?;
        if self.node_ids.len() != model.nodes.len() {
            return Err(mismatch());
        }
        for (expected, node) in self.node_ids.iter().zip(&model.nodes) {
            work.charge_emit_work(expected.len().min(node.id.len()).max(1))?;
            if *expected != node.id {
                return Err(mismatch());
            }
        }
        Ok(())
    }

    pub(super) fn paint_depth(&self, id: &str) -> Option<usize> {
        let slot = self.canonical_slot(self.node_ids.get_index_of(id)?);
        let (depth, dangling) = self.depths[slot];
        Some(depth - 1 + usize::from(dangling))
    }

    pub fn canonical_slot(&self, slot: usize) -> usize {
        self.aliases[slot]
    }

    pub fn parent_slot(&self, slot: usize) -> Option<usize> {
        self.parents[self.canonical_slot(slot)]
    }

    pub fn owner_wrapper_slot(&self, slot: usize) -> Option<usize> {
        self.wrappers[slot]
    }

    pub fn hidden(&self) -> &HiddenPrefixMatcher {
        &self.hidden
    }

    pub(super) fn parent<'a>(
        &self,
        model: &'a StateDiagramRenderModel,
        slot: usize,
    ) -> Option<&'a str> {
        let slot = self.canonical_slot(slot);
        self.parents[slot]
            .map(|parent| model.nodes[parent].id.as_str())
            .or_else(|| {
                self.dangling[slot].and_then(|source| model.nodes[source].parent_id.as_deref())
            })
    }
}

fn invalid_group_parent(child: &str, parent: &str) -> Error {
    Error::InvalidModel {
        message: format!("State parent `{parent}` for `{child}` is not a group"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_render_core::resources::RenderResourcePolicy;
    use serde_json::json;

    #[test]
    fn merged_note_wrappers_keep_the_last_nonempty_parent() {
        for final_parent in [None, Some("")] {
            let model = StateDiagramRenderModel {
                nodes: serde_json::from_value(json!([
                    {"id":"A", "shape":"rect"},
                    {"id":"First", "shape":"roundedWithTitle", "isGroup":true},
                    {"id":"Last", "shape":"roundedWithTitle", "isGroup":true},
                    {"id":"A----parent", "shape":"noteGroup", "isGroup":true, "parentId":"First"},
                    {"id":"A----parent-1", "shape":"noteGroup", "isGroup":true, "parentId":"Last"},
                    {"id":"A----parent-2", "shape":"noteGroup", "isGroup":true, "parentId":final_parent},
                    {"id":"A----note-0", "shape":"note", "parentId":"A----parent"}
                ]))
                .unwrap(),
                ..Default::default()
            };
            for wrap_notes in [false, true] {
                let work = OperationWorkMeter::new(RenderResourcePolicy::constrained());
                let forest =
                    StateContainment::build(&model, wrap_notes, &work, OperationPhase::Layout)
                        .unwrap();
                for slot in 3..=5 {
                    assert_eq!(forest.canonical_slot(slot), 5);
                    assert_eq!(forest.parent(&model, slot), Some("Last"));
                }
                assert_eq!(forest.parent(&model, 6), Some("A----parent-2"));
                assert_eq!(forest.paint_depth("A----note-0"), Some(2));
                assert_eq!(
                    forest.parent(&model, 0),
                    wrap_notes.then_some("A----parent-2")
                );
            }
        }
    }
}
