//! Shared hierarchy traversal, bounded allocation, and container placement for positioned families.

use super::{PositionedBounds, PositionedElement, PositionedGraph, PositionedSize};
use crate::error::{AsciiError, Result};
use crate::resource::{AsciiResourceLimitId, ResourceContext};

#[derive(Clone, Default)]
pub(crate) struct HierarchyPackItem {
    pub(crate) element: Option<PositionedElement>,
    pub(crate) minimum: PositionedSize,
    pub(crate) inset: PositionedSize,
    pub(crate) span: usize,
    pub(crate) size: PositionedSize,
    pub(crate) local: PositionedBounds,
    pub(crate) row: usize,
    pub(crate) origin: PositionedSize,
}

pub(crate) fn reserve_vec<T>(
    values: &mut Vec<T>,
    additional: usize,
    phase: &'static str,
) -> Result<()> {
    values
        .try_reserve(additional)
        .map_err(|_| AsciiError::allocation_failed(phase))
}

pub(crate) fn filled_vec<T: Clone>(count: usize, value: T, phase: &'static str) -> Result<Vec<T>> {
    let mut values = Vec::new();
    reserve_vec(&mut values, count, phase)?;
    values.resize(count, value);
    Ok(values)
}

pub(crate) fn filled_default_vec<T: Default>(
    count: usize,
    resources: &ResourceContext,
    phase: &'static str,
) -> Result<Vec<T>> {
    resources.charge_layout_work(count)?;
    let mut values = Vec::new();
    reserve_vec(&mut values, count, phase)?;
    values.resize_with(count, T::default);
    Ok(values)
}

/// Collect iterative DFS preorder from a synthetic root whose children list covers every real item.
/// Returns `Ok(None)` when a parent cycle leaves any item unreachable from `root`.
pub(crate) fn collect_virtual_root_preorder(
    children: &[Vec<usize>],
    root: usize,
    resources: &ResourceContext,
    phase: &'static str,
) -> Result<Option<Vec<usize>>> {
    let hierarchy_count = children.len();
    let mut preorder = Vec::new();
    let mut stack = Vec::new();
    reserve_vec(&mut preorder, hierarchy_count, phase)?;
    reserve_vec(&mut stack, hierarchy_count, phase)?;
    stack.push((root, 0usize));
    while let Some((index, depth)) = stack.pop() {
        resources.charge_layout_work(1)?;
        resources.check_nesting_depth(depth)?;
        preorder.push(index);
        let next_depth = resources.checked_grid_add(depth, 1)?;
        resources.charge_layout_work(children[index].len())?;
        stack.extend(
            children[index]
                .iter()
                .rev()
                .map(|&child| (child, next_depth)),
        );
    }
    Ok((preorder.len() == hierarchy_count).then_some(preorder))
}

/// Collect iterative DFS preorder from an explicit root index while rejecting cycles and checking
/// child nesting depth prior to enqueuing descendants.
pub(crate) fn collect_rooted_preorder<'a>(
    count: usize,
    root: usize,
    children_of: impl Fn(usize) -> &'a [usize],
    resources: &ResourceContext,
    phase: &'static str,
) -> Result<Option<(Vec<usize>, Vec<bool>)>> {
    let mut visited = filled_vec(count, false, phase)?;
    let mut preorder = Vec::new();
    let mut stack = Vec::new();
    reserve_vec(&mut preorder, count, phase)?;
    reserve_vec(&mut stack, count, phase)?;
    stack.push((root, 0usize));
    while let Some((index, depth)) = stack.pop() {
        resources.charge_layout_work(1)?;
        resources.check_nesting_depth(depth)?;
        if std::mem::replace(&mut visited[index], true) {
            return Ok(None);
        }
        preorder.push(index);
        let children = children_of(index);
        if !children.is_empty() {
            let next_depth = depth
                .checked_add(1)
                .ok_or_else(|| resources.overflow(AsciiResourceLimitId::MaxNestingDepth))?;
            resources.check_nesting_depth(next_depth)?;
            resources.charge_layout_work(children.len())?;
            stack.extend(children.iter().rev().map(|&child| (child, next_depth)));
        }
    }
    Ok(Some((preorder, visited)))
}

/// Finalize a container's outer bounds from its inner packed extent and validate against grid limits.
pub(crate) fn finish_container_size(
    item: &mut HierarchyPackItem,
    content_width: usize,
    content_height: usize,
    resources: &ResourceContext,
) -> Result<()> {
    item.size = PositionedSize {
        width: item.minimum.width.max(resources.checked_grid_add(
            content_width,
            resources.checked_grid_mul(item.inset.width, 2)?,
        )?),
        height: item.minimum.height.max(resources.checked_grid_add(
            content_height,
            if item.element.is_some() {
                resources.checked_grid_add(item.inset.height, 2)?
            } else {
                0
            },
        )?),
    };
    resources.grid_extent(item.size.width, item.size.height)?;
    Ok(())
}

/// Propagate top-down absolute origins and commit bounds into a `PositionedGraph`.
pub(crate) fn place_hierarchy<'a>(
    preorder: &[usize],
    children_of: impl Fn(usize) -> &'a [usize],
    items: &mut [HierarchyPackItem],
    graph: &mut PositionedGraph,
    resources: &ResourceContext,
) -> Result<()> {
    for &index in preorder {
        resources.charge_layout_work(1)?;
        let item = &items[index];
        let origin = item.origin;
        let inset = item.inset;
        if let Some(element) = item.element {
            graph.set_bounds(
                element,
                PositionedBounds {
                    x: origin.width,
                    y: origin.height,
                    width: item.local.width.max(item.size.width),
                    height: item.local.height.max(item.size.height),
                },
                resources,
            )?;
        }
        for &child in children_of(index) {
            resources.charge_layout_work(1)?;
            let item = &mut items[child];
            item.origin = PositionedSize {
                width: resources.checked_grid_add(
                    resources.checked_grid_add(origin.width, inset.width)?,
                    item.local.x,
                )?,
                height: resources.checked_grid_add(
                    resources.checked_grid_add(origin.height, inset.height)?,
                    item.local.y,
                )?,
            };
        }
    }
    Ok(())
}
