use std::collections::HashMap;

use crate::{OperationCancelled, OperationControl, OperationControlResult};

#[cfg(feature = "presentation-data")]
use super::super::StateDiagramRenderModel;
use super::StateTerminalView;

type HiddenPrefixIndex = HashMap<(usize, Option<char>), usize>;

#[doc(hidden)]
#[cfg_attr(not(feature = "presentation-data"), allow(dead_code))]
pub struct StateEffectiveContainment {
    pub parents: Vec<Option<usize>>,
    pub dangling: Vec<Option<usize>>,
    pub aliases: Vec<usize>,
    pub wrappers: Vec<Option<usize>>,
    pub hidden: HiddenPrefixIndex,
    pub maximum_depth: usize,
    pub depth: Result<Vec<(usize, bool)>, usize>,
}

struct StateParentDepths {
    rows: Vec<(usize, bool)>,
    maximum: usize,
}

enum DepthFailure {
    Cancelled(OperationCancelled),
    Allocation,
    Duplicate,
}

impl StateTerminalView<'_> {
    pub(super) fn effective_parent_nesting_depth(
        self,
        control: Option<&OperationControl>,
    ) -> OperationControlResult<usize> {
        let checkpoint = || control.map_or(Ok(()), OperationControl::checkpoint);
        let mut has_containment = false;
        for (slot, node) in self.nodes().iter().enumerate() {
            if slot.is_multiple_of(128) {
                checkpoint()?;
            }
            if node.parent_id.is_some() || node.shape == "noteGroup" {
                has_containment = true;
                break;
            }
        }
        if !has_containment {
            return Ok(0);
        }
        match self.effective_containment(
            false,
            |_| checkpoint().map_err(DepthFailure::Cancelled),
            || DepthFailure::Allocation,
            |_| DepthFailure::Duplicate,
        ) {
            Ok(index) => Ok(index.maximum_depth),
            Err(DepthFailure::Cancelled(error)) => Err(error),
            Err(DepthFailure::Allocation) => Ok(usize::MAX),
            Err(DepthFailure::Duplicate) => Ok(0),
        }
    }

    fn hidden_prefix_index<E>(
        self,
        mut charge: impl FnMut(usize) -> Result<(), E>,
        allocation_failure: impl Fn() -> E,
    ) -> Result<HiddenPrefixIndex, E> {
        let mut index = HashMap::new();
        for (id, state) in self.states() {
            charge(1)?;
            let Some(note) = state.note.as_ref().filter(|note| note.position.is_none()) else {
                continue;
            };
            charge(note.text.len())?;
            if note.text.trim().is_empty() {
                continue;
            }
            charge(id.len())?;
            let mut slot = 0;
            for ch in id.chars() {
                let key = (slot, Some(ch));
                if let Some(&next) = index.get(&key) {
                    slot = next;
                } else {
                    index.try_reserve(1).map_err(|_| allocation_failure())?;
                    slot = index.len() + 1;
                    index.insert(key, slot);
                }
            }
            index.try_reserve(1).map_err(|_| allocation_failure())?;
            index.insert((slot, None), 0);
        }
        Ok(index)
    }

    fn is_hidden_state_id(index: &HiddenPrefixIndex, id: &str) -> bool {
        if index.is_empty() {
            return false;
        }
        let mut slot = 0;
        for (byte, ch) in id.char_indices() {
            let Some(&next) = index.get(&(slot, Some(ch))) else {
                return false;
            };
            slot = next;
            let rest = &id[byte + ch.len_utf8()..];
            if (rest.is_empty() || rest.starts_with("----")) && index.contains_key(&(slot, None)) {
                return true;
            }
        }
        index.contains_key(&(slot, None))
    }

    fn note_group_owner_id(id: &str) -> Option<&str> {
        let (owner, _) = id.rsplit_once("----parent")?;
        (!owner.is_empty()).then_some(owner)
    }

    fn effective_containment<E>(
        self,
        wrap_notes: bool,
        mut charge: impl FnMut(usize) -> Result<(), E>,
        allocation_failure: impl Fn() -> E,
        duplicate_node: impl Fn(&str) -> E,
    ) -> Result<StateEffectiveContainment, E> {
        charge(0)?;
        let hidden = self.hidden_prefix_index(&mut charge, &allocation_failure)?;
        let nodes = self.nodes();
        let count = nodes.len();
        let mut slots = HashMap::new();
        slots.try_reserve(count).map_err(|_| allocation_failure())?;
        let mut last_by_owner = HashMap::new();
        let mut hidden_nodes = buffer(count, &allocation_failure)?;
        for (slot, node) in nodes.iter().enumerate() {
            let id = node.id;
            charge(id.len().max(1))?;
            if slots.insert(id, slot).is_some() {
                return Err(duplicate_node(id));
            }
            let is_hidden = Self::is_hidden_state_id(&hidden, id);
            hidden_nodes.push(is_hidden);
            if !is_hidden
                && node.shape == "noteGroup"
                && let Some(owner) = Self::note_group_owner_id(id)
            {
                last_by_owner
                    .try_reserve(1)
                    .map_err(|_| allocation_failure())?;
                last_by_owner.insert(owner, slot);
            }
        }

        let mut aliases = buffer(count, &allocation_failure)?;
        let mut wrappers = buffer(count, &allocation_failure)?;
        let mut has_wrapper = false;
        for (slot, node) in nodes.iter().enumerate() {
            charge(node.id.len().max(1))?;
            let replacement = (node.shape == "noteGroup" && !hidden_nodes[slot])
                .then(|| Self::note_group_owner_id(node.id))
                .flatten()
                .and_then(|owner| last_by_owner.get(owner).copied());
            aliases.push(replacement.unwrap_or(slot));
            let wrapper = last_by_owner
                .get(node.id)
                .copied()
                .filter(|_| !hidden_nodes[slot]);
            has_wrapper |= wrapper.is_some();
            wrappers.push(wrapper);
        }

        charge(count)?;
        let mut parents = buffer(count, &allocation_failure)?;
        parents.resize(count, None);
        let mut dangling = buffer(count, &allocation_failure)?;
        dangling.resize(count, None);
        for (slot, node) in nodes.iter().enumerate() {
            charge(1)?;
            let Some(parent) = node.parent_id.filter(|_| !hidden_nodes[slot]) else {
                continue;
            };
            if parent.is_empty() && node.shape == "noteGroup" {
                continue;
            }
            charge(parent.len().max(1))?;
            if Self::is_hidden_state_id(&hidden, parent) {
                continue;
            }
            let canonical = aliases[slot];
            let parent_slot = slots.get(parent).map(|&parent| aliases[parent]);
            parents[canonical] = parent_slot;
            dangling[canonical] = parent_slot.is_none().then_some(slot);
        }

        let classic = parent_depths(
            &parents,
            |slot| dangling[slot].is_some(),
            &mut charge,
            &allocation_failure,
        )?;
        let mut maximum_depth = classic.as_ref().map_or(0, |depths| depths.maximum);
        let depth = if has_wrapper {
            charge(count)?;
            let mut wrapped = buffer(count, &allocation_failure)?;
            wrapped.extend_from_slice(&parents);
            for (owner, &wrapper) in wrappers.iter().enumerate() {
                charge(1)?;
                if let Some(wrapper) = wrapper {
                    wrapped[wrapper] = parents[owner]
                        .filter(|&parent| parent != wrapper)
                        .or(parents[wrapper]);
                }
            }
            for (owner, &wrapper) in wrappers.iter().enumerate() {
                charge(1)?;
                if let Some(wrapper) = wrapper {
                    wrapped[owner] = Some(wrapper);
                }
            }
            let wrapped_depth = parent_depths(
                &wrapped,
                |slot| dangling[slot].is_some(),
                &mut charge,
                &allocation_failure,
            )?;
            if let Ok(depths) = &wrapped_depth {
                maximum_depth = maximum_depth.max(depths.maximum);
            }
            if wrap_notes {
                parents = wrapped;
                wrapped_depth
            } else {
                classic
            }
        } else {
            classic
        };

        Ok(StateEffectiveContainment {
            parents,
            dangling,
            aliases,
            wrappers,
            hidden,
            maximum_depth,
            depth: depth.map(|depths| depths.rows),
        })
    }
}

#[cfg(feature = "presentation-data")]
impl StateDiagramRenderModel {
    #[doc(hidden)]
    pub fn hidden_prefix_index<E>(
        &self,
        charge: impl FnMut(usize) -> Result<(), E>,
        allocation_failure: impl Fn() -> E,
    ) -> Result<HiddenPrefixIndex, E> {
        StateTerminalView::from_render(self).hidden_prefix_index(charge, allocation_failure)
    }

    #[doc(hidden)]
    pub fn is_hidden_state_id(index: &HiddenPrefixIndex, id: &str) -> bool {
        StateTerminalView::is_hidden_state_id(index, id)
    }

    #[doc(hidden)]
    pub fn note_group_owner_id(id: &str) -> Option<&str> {
        StateTerminalView::note_group_owner_id(id)
    }

    /// Resolves the selected ordinal tree and the provider-independent model depth.
    #[doc(hidden)]
    pub fn effective_containment<E>(
        &self,
        wrap_notes: bool,
        mut charge: impl FnMut(usize) -> Result<(), E>,
        allocation_failure: impl Fn() -> E,
        duplicate_node: impl Fn(&str) -> E,
    ) -> Result<StateEffectiveContainment, E> {
        let view = StateTerminalView::from_render(self);
        let mut containment = view.effective_containment(
            wrap_notes,
            &mut charge,
            allocation_failure,
            duplicate_node,
        )?;
        containment.maximum_depth = containment
            .maximum_depth
            .max(view.structural_nesting_depth(None, charge)?);
        Ok(containment)
    }

    /// Validates an ordinal forest and returns its maximum known parent depth.
    #[doc(hidden)]
    pub fn effective_parent_depth<E>(
        parents: &[Option<usize>],
        mut on_step: impl FnMut() -> Result<(), E>,
        allocation_failure: impl Fn() -> E,
        invalid_parent: impl Fn(usize) -> E,
    ) -> Result<usize, E> {
        parent_depths(parents, |_| false, |_| on_step(), allocation_failure)?
            .map(|depths| depths.maximum)
            .map_err(invalid_parent)
    }
}

fn buffer<T, E>(count: usize, allocation_failure: &impl Fn() -> E) -> Result<Vec<T>, E> {
    let mut values = Vec::new();
    values
        .try_reserve_exact(count)
        .map_err(|_| allocation_failure())?;
    Ok(values)
}

fn parent_depths<E>(
    parents: &[Option<usize>],
    is_dangling: impl Fn(usize) -> bool,
    mut charge: impl FnMut(usize) -> Result<(), E>,
    allocation_failure: impl Fn() -> E,
) -> Result<Result<StateParentDepths, usize>, E> {
    const VISITING: usize = usize::MAX;
    charge(parents.len())?;
    let mut rows = buffer(parents.len(), &allocation_failure)?;
    rows.resize(parents.len(), (0, false));
    let mut path = Vec::new();
    let mut maximum = 0;
    for start in 0..parents.len() {
        charge(1)?;
        let mut slot = start;
        let (mut depth, dangling) = loop {
            match rows[slot] {
                (VISITING, _) => return Ok(Err(slot)),
                (0, _) => {
                    charge(1)?;
                    path.try_reserve(1).map_err(|_| allocation_failure())?;
                    path.push(slot);
                    rows[slot].0 = VISITING;
                    match parents[slot] {
                        Some(parent) if parent < parents.len() => slot = parent,
                        Some(_) => return Ok(Err(slot)),
                        None => break (0, is_dangling(slot)),
                    }
                }
                complete => break complete,
            }
        };
        while let Some(slot) = path.pop() {
            charge(1)?;
            depth += 1;
            rows[slot] = (depth, dangling);
        }
        maximum = maximum.max(depth);
    }
    Ok(Ok(StateParentDepths {
        rows,
        maximum: maximum.saturating_sub(1),
    }))
}
