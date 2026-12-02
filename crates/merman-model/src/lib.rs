#![forbid(unsafe_code)]
//! Canonical Mermaid data and shared controlled execution contracts.
//!
//! This package does not ingest Mermaid source or select an output backend. System adapters are
//! opt-in; default operation runtime values are deterministic.

pub mod baseline;
#[cfg(feature = "benchmark-stages")]
#[doc(hidden)]
pub mod benchmark_stages;
pub mod config;
#[doc(hidden)]
pub mod css_color;
pub mod families;
pub mod family;
#[doc(hidden)]
pub mod grid;
pub mod json;
pub mod number;
pub mod operation;
#[cfg(feature = "presentation-data")]
pub mod presentation;
pub mod resources;
pub mod runtime;
pub mod semantic;
pub mod source;
pub mod text;
pub mod time;
pub mod warnings;

pub use config::MermaidConfig;
pub use json::ManagedJson;
pub use operation::{
    CancelReason, OperationCancelled, OperationControl, OperationControlResult,
    OperationLedgerError, OperationPhase, OperationResourceDomain, OperationResourceLimitExceeded,
    OperationResourceOverride, OperationResourceProvenance,
};
pub use source::SourceSpan;

pub use semantic::{ParsedSemanticDiagram, SemanticDiagramModel, SemanticMetadata};

/// Compatibility ceiling for nested Mermaid diagram structures.
pub const MAX_DIAGRAM_NESTING_DEPTH: usize = 256;

/// Encodes bytes as lowercase hexadecimal, preserving leading zeroes.
#[doc(hidden)]
pub fn hex_lower(bytes: &[u8]) -> String {
    let mut output = String::new();
    push_hex_lower(&mut output, bytes);
    output
}

/// Appends a lowercase hexadecimal representation, preserving leading zeroes.
#[doc(hidden)]
pub fn push_hex_lower(output: &mut String, bytes: &[u8]) {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    output.reserve(bytes.len() * 2);
    for &byte in bytes {
        output.push(char::from(DIGITS[usize::from(byte >> 4)]));
        output.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
}

/// Returns `true` when `parent_id` is `child_id` itself or one of its descendants, so assigning
/// `parent_id` as the parent of `child_id` would close a containment cycle.
#[doc(hidden)]
pub fn would_create_containment_cycle<'a>(
    child_id: &str,
    parent_id: &'a str,
    get_parent_id: impl FnMut(&str) -> Option<&'a str>,
) -> bool {
    let mut visited = std::collections::HashSet::new();
    match try_would_create_containment_cycle(
        child_id,
        parent_id,
        &mut visited,
        get_parent_id,
        || Ok::<(), std::convert::Infallible>(()),
    ) {
        Ok(cycle) => cycle,
        Err(never) => match never {},
    }
}

/// Fallible, allocation-reusing containment-cycle check that invokes `on_step` on every ancestor
/// hop so callers can enforce layout work budgets and cancellation on deep chains.
#[doc(hidden)]
pub fn try_would_create_containment_cycle<'a, E>(
    child_id: &str,
    parent_id: &'a str,
    visited: &mut std::collections::HashSet<&'a str>,
    mut get_parent_id: impl FnMut(&str) -> Option<&'a str>,
    mut on_step: impl FnMut() -> Result<(), E>,
) -> Result<bool, E> {
    visited.clear();
    let mut current_id = Some(parent_id);
    while let Some(id) = current_id {
        on_step()?;
        if !visited.insert(id) {
            break;
        }
        if id == child_id {
            return Ok(true);
        }
        current_id = get_parent_id(id);
    }
    Ok(false)
}

/// Acyclic containment forest matching Mermaid 12.4.1 `wouldCreateContainmentCycle` semantics.
///
/// Tracks per-node child counts so ordinary nested hierarchies (built either outer-to-inner or
/// inner-to-outer) admit each membership in strict `O(1)` time without ancestor walks, while
/// reparenting/cycle checks over nodes that already own children meter every ancestor hop.
#[doc(hidden)]
#[derive(Debug, Default)]
pub struct ContainmentForest<'a> {
    parents: std::collections::HashMap<&'a str, &'a str>,
    child_counts: std::collections::HashMap<&'a str, usize>,
}

impl<'a> ContainmentForest<'a> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Attempts to assign `parent_id` as the parent of `child_id`, dropping the assignment if it
    /// would close a containment cycle. Returns `Ok(true)` when accepted and `Ok(false)` when
    /// dropped as a cycle.
    pub fn try_set_parent<E>(
        &mut self,
        child_id: &'a str,
        parent_id: &'a str,
        mut on_step: impl FnMut() -> Result<(), E>,
    ) -> Result<bool, E> {
        on_step()?;
        if child_id == parent_id {
            return Ok(false);
        }
        if self.parents.get(child_id).copied() == Some(parent_id) {
            return Ok(true);
        }
        // Only a node that currently has at least one child can be a strict ancestor of
        // `parent_id`. Since `self.parents` is kept acyclic by construction, walking ancestors
        // terminates without needing a visited set.
        if self.child_counts.get(child_id).copied().unwrap_or(0) > 0 {
            let mut current = self.parents.get(parent_id).copied();
            while let Some(id) = current {
                on_step()?;
                if id == child_id {
                    return Ok(false);
                }
                current = self.parents.get(id).copied();
            }
        }
        if let Some(old_parent) = self.parents.insert(child_id, parent_id)
            && let Some(count) = self.child_counts.get_mut(old_parent)
        {
            *count = count.saturating_sub(1);
        }
        *self.child_counts.entry(parent_id).or_insert(0) += 1;
        Ok(true)
    }

    pub fn set_parent(&mut self, child_id: &'a str, parent_id: &'a str) -> bool {
        match self.try_set_parent(child_id, parent_id, || {
            Ok::<(), std::convert::Infallible>(())
        }) {
            Ok(accepted) => accepted,
            Err(never) => match never {},
        }
    }

    pub fn parent_of(&self, id: &str) -> Option<&'a str> {
        self.parents.get(id).copied()
    }

    pub fn contains_child(&self, id: &str) -> bool {
        self.parents.contains_key(id)
    }

    pub fn has_children(&self, id: &str) -> bool {
        self.child_counts.get(id).copied().unwrap_or(0) > 0
    }

    pub fn len(&self) -> usize {
        self.parents.len()
    }

    pub fn is_empty(&self) -> bool {
        self.parents.is_empty()
    }

    pub fn parents(&self) -> &std::collections::HashMap<&'a str, &'a str> {
        &self.parents
    }

    pub fn into_parents(self) -> std::collections::HashMap<&'a str, &'a str> {
        self.parents
    }
}
