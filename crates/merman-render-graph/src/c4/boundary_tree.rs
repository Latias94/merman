use std::collections::HashMap;

use merman_model::{families::c4::C4DiagramModel, resources::ModelComplexity};
use merman_render_core::{Error, Result, resources::OperationWorkMeter};

#[derive(Debug)]
pub struct C4BoundaryTree {
    root: usize,
    parents: Vec<Option<usize>>,
    pub(super) boundaries: Vec<Vec<usize>>,
    pub(super) shapes: Vec<Vec<usize>>,
    shape_parents: Vec<usize>,
}

impl C4BoundaryTree {
    pub(super) fn new(model: &C4DiagramModel, work: &OperationWorkMeter) -> Result<Self> {
        let count = model.boundaries.len();
        work.charge(count.saturating_add(model.shapes.len()))?;
        let invalid = |message: String| Error::InvalidModel { message };
        let mut by_alias = HashMap::new();
        by_alias
            .try_reserve(count)
            .map_err(|_| Error::layout_allocation_failed("c4"))?;
        let mut root = None;
        for (index, boundary) in model.boundaries.iter().enumerate() {
            work.charge(boundary.alias.len())?;
            by_alias.entry(boundary.alias.as_str()).or_insert(index);
            if boundary.parent_boundary.is_empty() {
                if boundary.alias.is_empty() {
                    return Err(invalid("c4: self-parenting root boundary".into()));
                }
                if root.replace(index).is_some() {
                    return Err(invalid("c4: expected one implicit root boundary".into()));
                }
            }
        }
        let root = root.ok_or_else(|| {
            invalid("c4: missing implicit root boundary (or a cycle has no root)".into())
        })?;
        let resolve = |parent: &str, kind: &str, item: usize| {
            work.charge(parent.len())?;
            let record = if let Some(index) = parent.strip_prefix('\0') {
                index.parse::<usize>().ok().filter(|&index| index < count)
            } else {
                by_alias.get(parent).copied()
            };
            record.ok_or_else(|| {
                invalid(format!(
                    "c4: missing parent boundary for {kind} record {item}"
                ))
            })
        };
        let mut tree = Self {
            root,
            parents: try_vec_with_capacity(count)?,
            boundaries: try_vec_with_capacity(count)?,
            shapes: try_vec_with_capacity(count)?,
            shape_parents: try_vec_with_capacity(model.shapes.len())?,
        };
        tree.parents.resize(count, None);
        tree.boundaries.resize_with(count, Vec::new);
        tree.shapes.resize_with(count, Vec::new);
        for (index, boundary) in model.boundaries.iter().enumerate() {
            if index != root {
                let parent = resolve(&boundary.parent_boundary, "boundary", index)?;
                if parent == index {
                    return Err(invalid(format!(
                        "c4: self-parenting boundary record {index}"
                    )));
                }
                tree.parents[index] = Some(parent);
                let children = &mut tree.boundaries[parent];
                children
                    .try_reserve(1)
                    .map_err(|_| Error::layout_allocation_failed("c4"))?;
                children.push(index);
            }
        }
        for (index, shape) in model.shapes.iter().enumerate() {
            let parent = resolve(&shape.parent_boundary, "shape", index)?;
            tree.shape_parents.push(parent);
            let children = &mut tree.shapes[parent];
            children
                .try_reserve(1)
                .map_err(|_| Error::layout_allocation_failed("c4"))?;
            children.push(index);
        }

        // Each non-root record has exactly one parent. A disconnected record implies a cycle.
        let mut stack = try_vec_with_capacity(1)?;
        stack.push((root, 0));
        let mut reached = 0;
        let mut depth = 0;
        while let Some((index, level)) = stack.pop() {
            work.charge(0)?;
            reached += 1;
            depth = depth.max(level);
            let children = &tree.boundaries[index];
            stack
                .try_reserve(children.len())
                .map_err(|_| Error::layout_allocation_failed("c4"))?;
            stack.extend(children.iter().map(|&child| (child, level + 1)));
        }
        if reached != count {
            return Err(invalid("c4: cycle in boundary parents".into()));
        }
        work.policy()
            .check_model_complexity(ModelComplexity::new(0, 0, depth))?;
        Ok(tree)
    }

    pub const fn root(&self) -> usize {
        self.root
    }

    pub fn parent(&self, boundary: usize) -> Option<usize> {
        self.parents[boundary]
    }

    pub fn shape_parent(&self, shape: usize) -> usize {
        self.shape_parents[shape]
    }
}

pub(super) fn try_vec_with_capacity<T>(count: usize) -> Result<Vec<T>> {
    let mut items = Vec::new();
    items
        .try_reserve_exact(count)
        .map_err(|_| Error::layout_allocation_failed("c4"))?;
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_render_core::resources::{
        RenderResourcePolicy, ResourceLimitCause, ResourceLimitId, ResourceLimitPhase,
    };

    #[test]
    fn meters_alias_and_parent_bytes_before_resolution() {
        let root_alias = "røot";
        let boundary_alias = "area";
        let shape_parent = "\0area";
        let mut model: C4DiagramModel = serde_json::from_value(serde_json::json!({
            "boundaries": [
                {"alias": root_alias},
                {"alias": boundary_alias, "parentBoundary": root_alias}
            ],
            "shapes": [{"alias": "app", "parentBoundary": shape_parent}],
        }))
        .unwrap();
        let meter = |limit| {
            OperationWorkMeter::new(
                RenderResourcePolicy::unbounded_for_trusted_input()
                    .with_limit(ResourceLimitId::MaxLayoutWorkUnits, limit)
                    .unwrap(),
            )
        };
        let records = model.boundaries.len() + model.shapes.len();
        let before_shape = records + root_alias.len() * 2 + boundary_alias.len();
        for (previous, attempted) in [
            (records, records + root_alias.len()),
            (before_shape, before_shape + shape_parent.len()),
        ] {
            let work = meter(attempted - 1);
            assert!(matches!(
                C4BoundaryTree::new(&model, &work),
                Err(Error::ResourceLimitExceeded(error))
                    if error.limit == ResourceLimitId::MaxLayoutWorkUnits.as_str()
                        && error.phase == ResourceLimitPhase::LayoutModel
                        && error.cause == ResourceLimitCause::Ceiling
                        && error.actual == attempted
            ));
            assert_eq!(work.used(), previous);
        }

        model.shapes[0].parent_boundary = "\u{0}1".into();
        let exact = before_shape + model.shapes[0].parent_boundary.len();
        let work = meter(exact);
        assert_eq!(
            C4BoundaryTree::new(&model, &work).unwrap().shape_parent(0),
            1
        );
        assert_eq!(work.used(), exact);
    }
}
