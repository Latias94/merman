//! Isolated Mermaid JS `assignWithDepth(2)` configuration merge semantics.
//!
//! Pinned Mermaid merges configuration objects with `assignWithDepth(dst, src, { depth: 2 })`,
//! which relies on JavaScript runtime quirks that differ from ordinary JSON object merging:
//!
//! 1. **Depth-2 recursion boundary (`MERMAID_ASSIGN_WITH_DEPTH_DEFAULT = 2`)**: plain objects
//!    merge recursively down to depth 2; at depth 0, Mermaid switches to `Object.assign`
//!    (`shallow_assign`), replacing child values directly without descending further and keeping
//!    `null` leaf values intact.
//! 2. **`typeof null === "object"`**:
//!    - A `null` source member is ignored at depths > 0, while `null` values inside arrays and at
//!      the depth-0 shallow-assign boundary are preserved.
//!    - A `null` destination value is treated as a JS object (`is_js_object`), so any non-null
//!      source object, array, or scalar replaces a `null` destination.
//!    - Dissimilar non-null types (an existing object/array vs. a scalar, or vice versa) are
//!      ignored rather than overwritten.
//! 3. **Array updates**:
//!    - Merging an array into an object flattens nested source arrays iteratively and applies each
//!      non-array element in order.
//!    - Merging an array into an array appends deduplicated JSON primitives (using JavaScript
//!      numeric equality via `f64`) while appending objects and arrays unconditionally.
//!
//! All loops, array deduplication comparisons, and subtree clones observe [`OperationControl`]
//! cancellation on a bounded checkpoint cadence without call-stack recursion.

use super::{MermaidConfig, replace_value_nonrecursive};
use crate::json::{
    clone_value_nonrecursive, clone_value_nonrecursive_with_control, drop_value_nonrecursive,
};
use crate::{OperationControl, OperationControlResult};
use serde_json::{Map, Value};
use std::ops::ControlFlow;

/// Default depth used by Mermaid's `assignWithDepth(dst, src, { depth: 2 })`.
pub(crate) const MERMAID_ASSIGN_WITH_DEPTH_DEFAULT: usize = 2;

/// Bounded operation-control checkpoint cadence for merge loops and comparisons.
const MERGE_CHECKPOINT_CADENCE: usize = 64;

/// Bounded cooperative cancellation tracker threaded through merge passes.
struct MergeControl<'a> {
    control: Option<&'a OperationControl>,
    steps: usize,
}

impl<'a> MergeControl<'a> {
    fn new(control: Option<&'a OperationControl>) -> OperationControlResult<Self> {
        if let Some(control) = control {
            control.checkpoint()?;
        }
        Ok(Self { control, steps: 0 })
    }

    #[inline]
    fn step(&mut self) -> OperationControlResult<()> {
        if let Some(control) = self.control
            && self.steps.is_multiple_of(MERGE_CHECKPOINT_CADENCE)
        {
            control.checkpoint()?;
        }
        self.steps = self.steps.saturating_add(1);
        Ok(())
    }

    #[inline]
    fn finish(&self) -> OperationControlResult<()> {
        if let Some(control) = self.control {
            control.checkpoint()?;
        }
        Ok(())
    }

    fn clone_value(&self, value: &Value) -> OperationControlResult<Value> {
        match self.control {
            Some(control) => clone_value_nonrecursive_with_control(value, control),
            None => Ok(clone_value_nonrecursive(value)),
        }
    }
}

/// Applies Mermaid's `assignWithDepth(2)` and `typeof null === "object"` merge rules
/// to `target` without cooperative cancellation.
pub fn mermaid_compat_merge(target: &mut MermaidConfig, other: &Value) {
    mermaid_compat_merge_with_observer_controlled(target, other, None, &mut |_| {})
        .expect("merge without operation control cannot cancel");
}

/// Applies Mermaid's `assignWithDepth(2)` and `typeof null === "object"` merge rules
/// to `target` while observing cooperative cancellation checkpoints.
pub fn mermaid_compat_merge_controlled(
    target: &mut MermaidConfig,
    other: &Value,
    control: &OperationControl,
) -> OperationControlResult<()> {
    mermaid_compat_merge_with_observer_controlled(target, other, Some(control), &mut |_| {})
}

/// Core Mermaid compatibility merge implementation shared by controlled and uncontrolled APIs.
pub(super) fn mermaid_compat_merge_with_observer_controlled<F>(
    target: &mut MermaidConfig,
    other: &Value,
    control: Option<&OperationControl>,
    record: &mut F,
) -> OperationControlResult<()>
where
    F: FnMut(&[&str]),
{
    mermaid_compat_merge_with_observer_controlled_inner(target, other, control, record)
}

#[inline(never)]
fn mermaid_compat_merge_with_observer_controlled_inner(
    target: &mut MermaidConfig,
    other: &Value,
    control: Option<&OperationControl>,
    record: &mut dyn FnMut(&[&str]),
) -> OperationControlResult<()> {
    let mut merge_control = MergeControl::new(control)?;
    if matches!(other, Value::Object(map) if map.is_empty()) {
        return Ok(());
    }
    if target.share_sections_on_write && target.is_object() {
        match other {
            Value::Object(updates) => {
                merge_sections(target, updates, &mut merge_control, record)?;
            }
            Value::Array(items) => {
                let _ = visit_array_updates(
                    items,
                    &mut merge_control,
                    &mut |update, merge_control| {
                        if let Value::Object(updates) = update {
                            merge_sections(target, updates, merge_control, record)?;
                        }
                        Ok(ControlFlow::Continue(()))
                    },
                )?;
            }
            _ => {}
        }
        return merge_control.finish();
    }
    let mut path = Vec::new();
    let mut reported_prefix = 0usize;
    let first_write = MergeTarget::Shared(target.as_value()).apply(
        other,
        MERMAID_ASSIGN_WITH_DEPTH_DEFAULT,
        &mut path,
        &mut merge_control,
        &mut |path| {
            record(path);
            reported_prefix += 1;
        },
    )?;
    if first_write.is_break() {
        let result = MergeTarget::Writable(target.value_mut()).apply(
            other,
            MERMAID_ASSIGN_WITH_DEPTH_DEFAULT,
            &mut path,
            &mut merge_control,
            &mut |path| {
                if reported_prefix == 0 {
                    record(path);
                } else {
                    reported_prefix -= 1;
                }
            },
        )?;
        debug_assert!(result.is_continue() && reported_prefix == 0);
    }
    merge_control.finish()
}

fn merge_sections(
    target: &mut MermaidConfig,
    updates: &Map<String, Value>,
    merge_control: &mut MergeControl<'_>,
    record: &mut dyn FnMut(&[&str]),
) -> OperationControlResult<()> {
    let mut path = Vec::new();
    for (key, update) in updates {
        merge_control.step()?;
        let destination = target.get(key);
        match merge_member_action(destination, update) {
            MergeMember::Ignore => {}
            MergeMember::Assign => {
                record(&[key]);
                if !destination.is_some_and(|value| unchanged_scalar(value, update)) {
                    let replacement = merge_control.clone_value(update)?;
                    if let Some(sections) = target.sections_mut() {
                        sections.insert(key, replacement);
                    } else {
                        target.edit_section_controlled(
                            key,
                            || Value::Null,
                            merge_control.control,
                            |slot| {
                                replace_value_nonrecursive(slot, replacement);
                                Ok(())
                            },
                        )?;
                    }
                }
            }
            MergeMember::Merge => {
                path.push(key.as_str());
                let mut reported = 0usize;
                let needs_write = match destination {
                    None => true,
                    Some(value) => MergeTarget::Shared(value)
                        .apply(
                            update,
                            MERMAID_ASSIGN_WITH_DEPTH_DEFAULT - 1,
                            &mut path,
                            merge_control,
                            &mut |path| {
                                record(path);
                                reported += 1;
                            },
                        )?
                        .is_break(),
                };
                if needs_write {
                    let control = merge_control.control;
                    target.edit_section_controlled(
                        key,
                        || empty_container_for(update),
                        control,
                        |section| {
                            let result = MergeTarget::Writable(section).apply(
                                update,
                                MERMAID_ASSIGN_WITH_DEPTH_DEFAULT - 1,
                                &mut path,
                                merge_control,
                                &mut |path| {
                                    if reported == 0 {
                                        record(path);
                                    } else {
                                        reported -= 1;
                                    }
                                },
                            )?;
                            debug_assert!(result.is_continue() && reported == 0);
                            Ok(())
                        },
                    )?;
                }
                path.pop();
            }
        }
    }
    Ok(())
}

/// The shared traversal stops at the first write. A writable traversal then replays its
/// unchanged prefix and continues in the detached tree. Both descend by borrowing each
/// child directly, keeping ancestor keys out of the inner object and array loops.
enum MergeTarget<'value> {
    Shared(&'value Value),
    Writable(&'value mut Value),
}

enum MergeMember {
    Ignore,
    Assign,
    Merge,
}

fn merge_member_action(destination: Option<&Value>, source: &Value) -> MergeMember {
    if source.is_null() {
        MergeMember::Ignore
    } else if is_non_null_js_object(source) {
        if destination.is_none_or(is_js_object) {
            MergeMember::Merge
        } else {
            MergeMember::Ignore
        }
    } else if destination.is_none_or(|value| !is_js_object(value)) {
        MergeMember::Assign
    } else {
        MergeMember::Ignore
    }
}

fn visit_array_updates<'source>(
    source_items: &'source [Value],
    merge_control: &mut MergeControl<'_>,
    visit: &mut dyn FnMut(
        &'source Value,
        &mut MergeControl<'_>,
    ) -> OperationControlResult<ControlFlow<()>>,
) -> OperationControlResult<ControlFlow<()>> {
    let mut pending = source_items.iter().rev().collect::<Vec<_>>();
    while let Some(source) = pending.pop() {
        merge_control.step()?;
        if let Value::Array(items) = source {
            pending.extend(items.iter().rev());
        } else if visit(source, merge_control)?.is_break() {
            return Ok(ControlFlow::Break(()));
        }
    }
    Ok(ControlFlow::Continue(()))
}

impl MergeTarget<'_> {
    fn value(&self) -> &Value {
        match self {
            Self::Shared(value) => value,
            Self::Writable(value) => value,
        }
    }

    fn child(&mut self, key: &str) -> MergeTarget<'_> {
        match self {
            Self::Shared(value) => MergeTarget::Shared(value.get(key).expect("merge child exists")),
            Self::Writable(value) => {
                MergeTarget::Writable(value.get_mut(key).expect("merge child exists"))
            }
        }
    }

    fn object_mut(&mut self) -> ControlFlow<(), &mut Map<String, Value>> {
        match self {
            Self::Shared(_) => ControlFlow::Break(()),
            Self::Writable(value) => {
                ControlFlow::Continue(value.as_object_mut().expect("merge parent is an object"))
            }
        }
    }

    #[inline(never)]
    fn apply<'source>(
        &mut self,
        source: &'source Value,
        depth: usize,
        path: &mut Vec<&'source str>,
        merge_control: &mut MergeControl<'_>,
        record: &mut dyn FnMut(&[&str]),
    ) -> OperationControlResult<ControlFlow<()>> {
        merge_control.step()?;
        if let Value::Array(source_items) = source {
            match self.value() {
                Value::Array(_) if !source_items.is_empty() => {
                    record(path);
                    return self.append_array_items(source_items, merge_control);
                }
                Value::Object(_) => {
                    return visit_array_updates(
                        source_items,
                        merge_control,
                        &mut |source, merge_control| {
                            self.apply(source, depth, path, merge_control, record)
                        },
                    );
                }
                _ => {}
            }
            return Ok(ControlFlow::Continue(()));
        }

        if self.value().is_null() {
            return self.replace(source, path, merge_control, record);
        }
        if source.is_null() {
            return Ok(ControlFlow::Continue(()));
        }
        if depth == 0 {
            return self.shallow_assign(source, path, merge_control, record);
        }

        let (Value::Object(_), Value::Object(source_map)) = (self.value(), source) else {
            return Ok(ControlFlow::Continue(()));
        };
        for (key, source_child) in source_map {
            merge_control.step()?;
            let destination_child = self.value().get(key);
            match merge_member_action(destination_child, source_child) {
                MergeMember::Ignore => {}
                MergeMember::Assign => {
                    if self
                        .assign_member(key, source_child, path, merge_control, record)?
                        .is_break()
                    {
                        return Ok(ControlFlow::Break(()));
                    }
                }
                MergeMember::Merge => {
                    if destination_child.is_none() {
                        let ControlFlow::Continue(object) = self.object_mut() else {
                            return Ok(ControlFlow::Break(()));
                        };
                        object.insert(key.clone(), empty_container_for(source_child));
                    }
                    path.push(key);
                    let result =
                        self.child(key)
                            .apply(source_child, depth - 1, path, merge_control, record);
                    path.pop();
                    if result?.is_break() {
                        return Ok(ControlFlow::Break(()));
                    }
                }
            }
        }
        Ok(ControlFlow::Continue(()))
    }

    fn append_array_items(
        &mut self,
        source: &[Value],
        merge_control: &mut MergeControl<'_>,
    ) -> OperationControlResult<ControlFlow<()>> {
        match self {
            Self::Shared(Value::Array(destination)) => {
                for item in source {
                    merge_control.step()?;
                    if !array_contains(destination, item, merge_control)? {
                        return Ok(ControlFlow::Break(()));
                    }
                }
            }
            Self::Writable(Value::Array(destination)) => {
                for item in source {
                    merge_control.step()?;
                    if !array_contains(destination, item, merge_control)? {
                        destination.push(merge_control.clone_value(item)?);
                    }
                }
            }
            _ => unreachable!("array merge destination"),
        }
        Ok(ControlFlow::Continue(()))
    }

    fn shallow_assign<'source>(
        &mut self,
        source: &'source Value,
        path: &mut Vec<&'source str>,
        merge_control: &mut MergeControl<'_>,
        record: &mut dyn FnMut(&[&str]),
    ) -> OperationControlResult<ControlFlow<()>> {
        match (self.value(), source) {
            (Value::Object(_), Value::Object(source_map)) => {
                for (key, source_child) in source_map {
                    merge_control.step()?;
                    if self
                        .assign_member(key, source_child, path, merge_control, record)?
                        .is_break()
                    {
                        return Ok(ControlFlow::Break(()));
                    }
                }
                Ok(ControlFlow::Continue(()))
            }
            // JavaScript arrays can own named properties, while JSON arrays cannot represent them.
            (Value::Array(_), Value::Object(_)) => Ok(ControlFlow::Continue(())),
            _ => self.replace(source, path, merge_control, record),
        }
    }

    fn replace(
        &mut self,
        source: &Value,
        path: &[&str],
        merge_control: &mut MergeControl<'_>,
        record: &mut dyn FnMut(&[&str]),
    ) -> OperationControlResult<ControlFlow<()>> {
        record(path);
        match self {
            Self::Shared(value) if unchanged_scalar(value, source) => {}
            Self::Shared(_) => return Ok(ControlFlow::Break(())),
            Self::Writable(value) if !unchanged_scalar(value, source) => {
                replace_value_nonrecursive(value, merge_control.clone_value(source)?);
            }
            Self::Writable(_) => {}
        }
        Ok(ControlFlow::Continue(()))
    }

    fn assign_member<'source>(
        &mut self,
        key: &'source str,
        source: &Value,
        path: &mut Vec<&'source str>,
        merge_control: &mut MergeControl<'_>,
        record: &mut dyn FnMut(&[&str]),
    ) -> OperationControlResult<ControlFlow<()>> {
        path.push(key);
        record(path);
        path.pop();
        if self
            .value()
            .get(key)
            .is_some_and(|current| unchanged_scalar(current, source))
        {
            return Ok(ControlFlow::Continue(()));
        }
        let cloned = match self {
            Self::Shared(_) => return Ok(ControlFlow::Break(())),
            Self::Writable(_) => merge_control.clone_value(source)?,
        };
        let ControlFlow::Continue(object) = self.object_mut() else {
            drop_value_nonrecursive(cloned);
            return Ok(ControlFlow::Break(()));
        };
        if let Some(previous) = object.insert(key.to_owned(), cloned) {
            drop_value_nonrecursive(previous);
        }
        Ok(ControlFlow::Continue(()))
    }
}

fn array_contains(
    destination: &[Value],
    item: &Value,
    merge_control: &mut MergeControl<'_>,
) -> OperationControlResult<bool> {
    if !is_json_primitive(item) {
        return Ok(false);
    }
    for present in destination {
        merge_control.step()?;
        if same_json_primitive(present, item) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn unchanged_scalar(destination: &Value, source: &Value) -> bool {
    match (destination, source) {
        (Value::Number(old), Value::Number(new)) => {
            old == new
                && (!old.is_f64()
                    || old.as_f64().map(f64::to_bits) == new.as_f64().map(f64::to_bits))
        }
        (Value::Null | Value::Bool(_) | Value::String(_), _) => destination == source,
        _ => false,
    }
}

fn empty_container_for(value: &Value) -> Value {
    if value.is_array() {
        Value::Array(Vec::new())
    } else {
        Value::Object(Map::new())
    }
}

/// JavaScript `typeof value === "object"`, which includes `null`, arrays, and plain objects.
fn is_js_object(value: &Value) -> bool {
    matches!(value, Value::Null | Value::Array(_) | Value::Object(_))
}

fn is_non_null_js_object(value: &Value) -> bool {
    matches!(value, Value::Array(_) | Value::Object(_))
}

fn is_json_primitive(value: &Value) -> bool {
    matches!(
        value,
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)
    )
}

fn same_json_primitive(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(left), Value::Bool(right)) => left == right,
        (Value::Number(left), Value::Number(right)) => left.as_f64() == right.as_f64(),
        (Value::String(left), Value::String(right)) => left == right,
        _ => false,
    }
}
