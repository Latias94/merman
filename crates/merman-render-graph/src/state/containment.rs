use std::collections::HashMap;

use merman_model::{OperationPhase, families::state::StateDiagramRenderModel};
use merman_render_core::{Error, Result, resources::OperationWorkMeter};

use super::{HiddenPrefixMatcher, note_group_owner_id, state_node_is_effective_group};

#[derive(Debug)]
pub struct StateContainment {
    parents: Vec<Option<usize>>,
    dangling: Vec<bool>,
    aliases: Vec<usize>,
    wrappers: Vec<Option<usize>>,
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
        let charge = || work.charge_work(1, phase).map_err(Error::from);
        work.checkpoint(phase)?;
        let hidden = HiddenPrefixMatcher::for_model(model, work, phase)?;
        let count = model.nodes.len();
        let mut slots = HashMap::new();
        slots.try_reserve(count).map_err(|_| allocation_failed())?;
        let mut last_by_owner = HashMap::new();
        for (slot, node) in model.nodes.iter().enumerate() {
            let id = node.id.as_str();
            work.charge_work(id.len().max(1), phase)?;
            if slots.insert(id, slot).is_some() {
                return Err(Error::InvalidModel {
                    message: format!("duplicate State node {id}"),
                });
            }
            if !hidden.is_hidden(id)
                && node.shape == "noteGroup"
                && let Some(owner) = note_group_owner_id(id)
            {
                last_by_owner
                    .try_reserve(1)
                    .map_err(|_| allocation_failed())?;
                last_by_owner.insert(owner, slot);
            }
        }

        let mut aliases = buffer(count)?;
        let mut wrappers = buffer(count)?;
        for (slot, node) in model.nodes.iter().enumerate() {
            work.charge_work(node.id.len().max(1), phase)?;
            let replacement = (node.shape == "noteGroup" && !hidden.is_hidden(&node.id))
                .then(|| note_group_owner_id(&node.id))
                .flatten()
                .and_then(|owner| last_by_owner.get(owner).copied());
            aliases.push(replacement.unwrap_or(slot));
            wrappers.push(
                last_by_owner
                    .get(node.id.as_str())
                    .copied()
                    .filter(|_| !hidden.is_hidden(&node.id)),
            );
        }

        let mut parents = buffer(count)?;
        let mut dangling = buffer(count)?;
        for (slot, node) in model.nodes.iter().enumerate() {
            work.charge_work(node.id.len().max(1), phase)?;
            if let Some(parent) = &node.parent_id {
                work.charge_work(parent.len().max(1), phase)?;
            }
            let parent_id = node.parent_id.as_deref().filter(|parent| {
                aliases[slot] == slot && !hidden.is_hidden(parent) && !hidden.is_hidden(&node.id)
            });
            let parent_slot = parent_id
                .and_then(|id| slots.get(id))
                .map(|&slot| aliases[slot]);
            if wrap_notes && let (Some(id), None) = (parent_id, parent_slot) {
                return Err(invalid_group_parent(&node.id, id));
            }
            dangling.push(parent_id.is_some() && parent_slot.is_none());
            parents.push(parent_slot);
        }

        if wrap_notes && !last_by_owner.is_empty() {
            let mut moves = buffer(last_by_owner.len())?;
            for (owner, &wrapper) in wrappers.iter().enumerate() {
                charge()?;
                if let Some(wrapper) = wrapper {
                    let container = if parents[owner] == Some(wrapper) {
                        parents[wrapper]
                    } else {
                        parents[owner]
                    };
                    moves.push((owner, wrapper, container));
                }
            }
            for &(_, wrapper, container) in &moves {
                charge()?;
                parents[wrapper] = container;
            }
            for (owner, wrapper, _) in moves {
                charge()?;
                parents[owner] = Some(wrapper);
            }
        }

        let depth = StateDiagramRenderModel::effective_parent_depth(
            &parents,
            charge,
            allocation_failed,
            |slot| Error::InvalidModel {
                message: format!("state parent cycle involving {}", model.nodes[slot].id),
            },
        )?;
        work.policy()
            .check_model_complexity(merman_model::resources::ModelComplexity::new(0, 0, depth))?;
        if wrap_notes {
            for (child, parent) in parents.iter().enumerate() {
                charge()?;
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
        Ok(Self {
            parents,
            dangling,
            aliases,
            wrappers,
            hidden,
        })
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
                self.dangling[slot]
                    .then(|| model.nodes[slot].parent_id.as_deref())
                    .flatten()
            })
    }
}

fn invalid_group_parent(child: &str, parent: &str) -> Error {
    Error::InvalidModel {
        message: format!("State parent `{parent}` for `{child}` is not a group"),
    }
}
