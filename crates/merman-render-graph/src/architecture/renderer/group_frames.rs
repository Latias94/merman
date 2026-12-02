use kurbo::{Rect, Vec2};
use merman_render_core::{Bounds, Error, Result};
use rustc_hash::FxHashMap;
use std::collections::TryReserveError;

use super::metrics::architecture_svg_group_bbox_padding_px;

#[derive(Default)]
struct Scope {
    parent: usize,
    children: Vec<usize>,
    members: Vec<Rect>,
    frame: Option<Rect>,
    anchored: bool,
}

#[derive(Debug, Default)]
pub(super) struct ArchitectureGroupFrames {
    pub(super) bounds: FxHashMap<String, Bounds>,
    #[cfg_attr(not(feature = "layout-cytoscape"), allow(dead_code))]
    pub(super) has_empty: bool,
}

fn include(rect: &mut Option<Rect>, other: Rect) {
    *rect = Some(rect.map_or(other, |rect| rect.union(other)));
}

fn new_overlap(before: Rect, after: Rect, obstacle: Rect) -> bool {
    let overlap = after.intersect(obstacle);
    overlap.width() > 0.0 && overlap.height() > 0.0 && before.union(overlap) != before
}

fn expansion_overlaps(
    scopes: &[Scope],
    root: usize,
    mut index: usize,
    mut added: Rect,
    gap: f64,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<bool> {
    while index != root {
        charge(1)?;
        let before = scopes[index].frame.unwrap();
        let after = before.union(added.inflate(gap, gap));
        if after == before {
            break;
        }
        let parent = scopes[index].parent;
        for &obstacle in &scopes[parent].members {
            charge(1)?;
            if new_overlap(before, after, obstacle) {
                return Ok(true);
            }
        }
        for &sibling in &scopes[parent].children {
            charge(1)?;
            if sibling != index
                && scopes[sibling].anchored
                && new_overlap(before, after, scopes[sibling].frame.unwrap())
            {
                return Ok(true);
            }
        }
        added = after;
        index = parent;
    }
    Ok(false)
}

fn grow_frames(
    scopes: &mut [Scope],
    root: usize,
    mut index: usize,
    mut added: Rect,
    gap: f64,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    loop {
        charge(1)?;
        let pad = if index == root { 0.0 } else { gap };
        let before = scopes[index].frame.unwrap();
        let after = before.union(added.inflate(pad, pad));
        if after == before {
            break;
        }
        scopes[index].frame = Some(after);
        if index == root {
            break;
        }
        added = after;
        index = scopes[index].parent;
    }
    Ok(())
}

pub(super) fn architecture_group_frames<'a>(
    groups: impl ExactSizeIterator<Item = (&'a str, Option<&'a str>)> + Clone,
    members: impl Iterator<Item = (Option<&'a str>, Bounds)>,
    icon_size: f64,
    padding: f64,
    mut charge: impl FnMut(usize) -> Result<()>,
) -> Result<ArchitectureGroupFrames> {
    let root = groups.len();
    if root == 0 {
        return Ok(ArchitectureGroupFrames::default());
    }
    charge(root)?;
    let mut indices = FxHashMap::default();
    indices.try_reserve(root).map_err(allocation_failed)?;
    for (index, (id, _)) in groups.clone().enumerate() {
        charge(id.len())?;
        if indices.insert(id, index).is_some() {
            return Err(Error::InvalidModel {
                message: "duplicate Architecture group ID".into(),
            });
        }
    }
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
    for (index, (_, parent)) in groups.clone().enumerate() {
        charge(1 + parent.map_or(0, str::len))?;
        let parent = parent_index(parent);
        scopes[index].parent = parent;
        let children = &mut scopes[parent].children;
        children.try_reserve(1).map_err(allocation_failed)?;
        children.push(index);
    }
    for (parent, bounds) in members {
        charge(1 + parent.map_or(0, str::len))?;
        let members = &mut scopes[parent_index(parent)].members;
        members.try_reserve(1).map_err(allocation_failed)?;
        members.push(Rect::new(
            bounds.min_x,
            bounds.min_y,
            bounds.max_x,
            bounds.max_y,
        ));
    }

    let mut order = Vec::new();
    order
        .try_reserve_exact(scope_count)
        .map_err(allocation_failed)?;
    order.push(root);
    let mut cursor = 0;
    while let Some(&index) = order.get(cursor) {
        charge(1 + scopes[index].children.len())?;
        order.extend_from_slice(&scopes[index].children);
        cursor += 1;
    }
    if order.len() != scopes.len() {
        return Err(Error::InvalidModel {
            message: "architecture groups contain a parent cycle".to_owned(),
        });
    }

    let gap = architecture_svg_group_bbox_padding_px(padding);
    let mut has_empty = false;
    for &index in order.iter().rev() {
        charge(1 + scopes[index].children.len() + scopes[index].members.len())?;
        let pad = if index == root { 0.0 } else { gap };
        let mut content = scopes[index]
            .members
            .iter()
            .copied()
            .reduce(|bounds, next| bounds.union(next));
        for &child in &scopes[index].children {
            if scopes[child].anchored {
                include(&mut content, scopes[child].frame.unwrap());
            }
        }
        let anchored = content.is_some();
        if !anchored {
            has_empty |= index != root;
            charge(scopes[index].children.len())?;
            let mut next_x = pad;
            for child_index in 0..scopes[index].children.len() {
                let child = scopes[index].children[child_index];
                let frame = scopes[child].frame.unwrap().with_origin((next_x, pad));
                scopes[child].frame = Some(frame);
                next_x = frame.x1 + gap;
                include(&mut content, frame);
            }
        }
        scopes[index].anchored = anchored;
        scopes[index].frame = Some(
            content.map_or(Rect::new(0.0, 0.0, icon_size, icon_size), |frame| {
                frame.inflate(pad, pad)
            }),
        );
    }

    if has_empty {
        for &index in order.iter().rev() {
            charge(1)?;
            if !scopes[index].anchored {
                continue;
            }
            let pad = if index == root { 0.0 } else { gap };
            for child_index in 0..scopes[index].children.len() {
                charge(1)?;
                let child = scopes[index].children[child_index];
                if scopes[child].anchored {
                    continue;
                }
                let body = scopes[index].frame.unwrap();
                let empty = scopes[child].frame.unwrap();
                let origins = [
                    (body.x1 + gap - pad, body.y0 + pad),
                    (body.x0 + pad, body.y1 + gap - pad),
                    (body.x0 + pad - gap - empty.width(), body.y0 + pad),
                    (body.x0 + pad, body.y0 + pad - gap - empty.height()),
                ];
                let mut placed = None;
                for origin in origins {
                    let candidate = empty.with_origin(origin);
                    if !expansion_overlaps(&scopes, root, index, candidate, gap, &mut charge)? {
                        placed = Some(candidate);
                        break;
                    }
                }
                let placed = placed.ok_or(Error::UnsupportedLayoutConstruct {
                    backend: "cytoscape",
                    construct: "Architecture empty-group frame expansion blocked on all four sides",
                })?;
                scopes[child].frame = Some(placed);
                grow_frames(&mut scopes, root, index, placed, gap, &mut charge)?;
            }
        }
    }
    for index in order.into_iter().skip(1) {
        charge(1)?;
        let parent = scopes[index].parent;
        if parent != root && !scopes[parent].anchored {
            let origin = scopes[parent].frame.unwrap().origin();
            let frame = scopes[index].frame.unwrap();
            scopes[index].frame = Some(frame + Vec2::new(origin.x, origin.y));
        }
    }
    charge(root)?;
    let mut bounds = FxHashMap::default();
    bounds.try_reserve(root).map_err(allocation_failed)?;
    for (index, (id, _)) in groups.enumerate() {
        charge(id.len())?;
        let frame = scopes[index].frame.unwrap();
        let mut key = String::new();
        key.try_reserve_exact(id.len()).map_err(allocation_failed)?;
        key.push_str(id);
        bounds.insert(
            key,
            Bounds {
                min_x: frame.x0,
                min_y: frame.y0,
                max_x: frame.x1,
                max_y: frame.y1,
            },
        );
    }
    Ok(ArchitectureGroupFrames { bounds, has_empty })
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
    fn architecture_empty_subgroups_do_not_expand_into_populated_sibling_frames() {
        let groups = [
            ("left", None),
            ("empty1", Some("left")),
            ("empty2", Some("left")),
            ("right", None),
        ];
        let members = [("left", 0.0), ("right", 100.0)].map(|(parent, x)| {
            (
                Some(parent),
                Bounds {
                    min_x: x,
                    min_y: 0.0,
                    max_x: x + 80.0,
                    max_y: 80.0,
                },
            )
        });
        let frames =
            architecture_group_frames(groups.into_iter(), members.into_iter(), 80.0, 0.0, |_| {
                Ok(())
            })
            .unwrap();
        let rect = |id: &str| {
            let bounds = &frames.bounds[id];
            kurbo::Rect::new(bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y)
        };
        let (left, right) = (rect("left"), rect("right"));
        assert!(
            left.intersect(right).is_zero_area(),
            "{left:?} overlaps {right:?}"
        );
        let (first, second) = (rect("empty1"), rect("empty2"));
        assert_eq!(left.union(first).union(second), left);
        assert!(first.intersect(second).is_zero_area());
    }

    #[test]
    fn architecture_empty_group_rejects_when_every_cardinal_expansion_is_blocked() {
        let groups = [("middle", None), ("empty", Some("middle"))];
        let members = [
            (Some("middle"), 0.0, 0.0),
            (None, 100.0, 0.0),
            (None, 0.0, 100.0),
            (None, -100.0, 0.0),
            (None, 0.0, -100.0),
        ]
        .map(|(parent, x, y)| {
            (
                parent,
                Bounds {
                    min_x: x,
                    min_y: y,
                    max_x: x + 80.0,
                    max_y: y + 80.0,
                },
            )
        });
        let error =
            architecture_group_frames(groups.into_iter(), members.into_iter(), 80.0, 0.0, |_| {
                Ok(())
            })
            .unwrap_err();
        assert!(matches!(
            error,
            Error::UnsupportedLayoutConstruct {
                backend: "cytoscape",
                ..
            }
        ));
    }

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
                    architecture_group_frames(groups, std::iter::empty(), 80.0, 40.0, |_| Ok(()))
                        .unwrap();
                let first = &frames.bounds["g0"];
                let last = &frames.bounds[ids[DEPTH - 1].as_str()];
                assert_eq!(last.max_x - last.min_x, 80.0);
                assert!(first.min_x < last.min_x && last.max_x < first.max_x);
                assert!(first.min_y < last.min_y && last.max_y < first.max_y);
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
