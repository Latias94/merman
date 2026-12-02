use merman_render_core::{Bounds, Error, Result};
use rustc_hash::FxHashMap;
use std::collections::TryReserveError;

use super::metrics::{architecture_svg_group_bbox_padding_px, extend_bounds};

#[derive(Default)]
struct Scope {
    parent: usize,
    children: Vec<usize>,
    bounds: Option<Bounds>,
    anchored: bool,
}

pub(super) fn architecture_group_frames<'a>(
    groups: impl ExactSizeIterator<Item = (&'a str, Option<&'a str>)> + Clone,
    members: impl Iterator<Item = (Option<&'a str>, Bounds)>,
    icon_size: f64,
    padding: f64,
) -> Result<FxHashMap<&'a str, Bounds>> {
    let root = groups.len();
    if root == 0 {
        return Ok(FxHashMap::default());
    }
    let mut indices = FxHashMap::default();
    indices.try_reserve(root).map_err(allocation_failed)?;
    indices.extend(
        groups
            .clone()
            .enumerate()
            .map(|(index, (id, _))| (id, index)),
    );
    let scope_count = root.saturating_add(1);
    let mut scopes = Vec::new();
    scopes
        .try_reserve_exact(scope_count)
        .map_err(allocation_failed)?;
    scopes.resize_with(scope_count, Scope::default);
    let parent_index = |parent: Option<&str>| {
        parent
            .and_then(|id| indices.get(id).copied())
            .unwrap_or(root)
    };
    for (index, (_, parent)) in groups.enumerate() {
        let parent = parent_index(parent);
        scopes[index].parent = parent;
        let children = &mut scopes[parent].children;
        children.try_reserve(1).map_err(allocation_failed)?;
        children.push(index);
    }
    for (parent, bounds) in members {
        extend_bounds(&mut scopes[parent_index(parent)].bounds, bounds);
    }

    let mut order = Vec::new();
    order
        .try_reserve_exact(scope_count)
        .map_err(allocation_failed)?;
    order.push(root);
    let mut cursor = 0;
    while let Some(&index) = order.get(cursor) {
        order.extend_from_slice(&scopes[index].children);
        cursor += 1;
    }
    if order.len() != scopes.len() {
        return Err(Error::InvalidModel {
            message: "architecture groups contain a parent cycle".to_owned(),
        });
    }

    let gap = architecture_svg_group_bbox_padding_px(padding);
    for &index in order.iter().rev() {
        let pad = if index == root { 0.0 } else { gap };
        let mut content = scopes[index].bounds.take();
        for &child in &scopes[index].children {
            if scopes[child].anchored {
                extend_bounds(&mut content, scopes[child].bounds.clone().unwrap());
            }
        }
        let anchored = content.is_some();
        let mut next_x = content.as_ref().map_or(pad, |bounds| bounds.max_x + gap);
        let row_y = content.as_ref().map_or(pad, |bounds| bounds.min_y);
        for child_index in 0..scopes[index].children.len() {
            let child = scopes[index].children[child_index];
            if !scopes[child].anchored {
                let bounds = scopes[child].bounds.as_mut().unwrap();
                bounds.min_x = next_x;
                bounds.max_x += next_x;
                bounds.min_y = row_y;
                bounds.max_y += row_y;
                next_x = bounds.max_x + gap;
                extend_bounds(&mut content, bounds.clone());
            }
        }
        scopes[index].anchored = anchored;
        scopes[index].bounds = Some(content.map_or(
            Bounds {
                min_x: 0.0,
                min_y: 0.0,
                max_x: icon_size,
                max_y: icon_size,
            },
            |bounds| Bounds {
                min_x: bounds.min_x - pad,
                min_y: bounds.min_y - pad,
                max_x: bounds.max_x + pad,
                max_y: bounds.max_y + pad,
            },
        ));
    }

    for index in order.into_iter().skip(1) {
        let parent = scopes[index].parent;
        if parent != root && !scopes[parent].anchored {
            let origin = scopes[parent].bounds.as_ref().unwrap();
            let (x, y) = (origin.min_x, origin.min_y);
            let bounds = scopes[index].bounds.as_mut().unwrap();
            bounds.min_x += x;
            bounds.max_x += x;
            bounds.min_y += y;
            bounds.max_y += y;
        }
    }
    let mut frames = FxHashMap::default();
    frames.try_reserve(root).map_err(allocation_failed)?;
    frames.extend(
        indices
            .into_iter()
            .map(|(id, index)| (id, scopes[index].bounds.take().unwrap())),
    );
    Ok(frames)
}

pub(super) fn allocation_failed(_: TryReserveError) -> Error {
    Error::LayoutAllocationFailed {
        backend: "architecture",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn architecture_group_frames_handle_a_deep_empty_chain_with_a_small_stack() {
        const DEPTH: usize = 2048;
        std::thread::Builder::new()
            .name("architecture-group-frames-deep-chain".to_string())
            .stack_size(64 * 1024)
            .spawn(|| {
                let ids = (0..DEPTH)
                    .map(|index| format!("g{index}"))
                    .collect::<Vec<_>>();
                let groups = ids.iter().enumerate().map(|(index, id)| {
                    (
                        id.as_str(),
                        index.checked_sub(1).map(|parent| ids[parent].as_str()),
                    )
                });
                let frames =
                    architecture_group_frames(groups, std::iter::empty(), 80.0, 40.0).unwrap();
                let first = &frames["g0"];
                let last = &frames[ids[DEPTH - 1].as_str()];
                assert_eq!(last.max_x - last.min_x, 80.0);
                assert!(first.min_x < last.min_x && last.max_x < first.max_x);
                assert!(first.min_y < last.min_y && last.max_y < first.max_y);
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
