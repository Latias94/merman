//! Source-order row packing. Only declared elements, not numeric column counts, allocate storage.

use super::validate::{Hierarchy, filled};
use crate::Result;
use crate::graph::positioned::PositionedGraph;
pub(super) use crate::graph::positioned::hierarchy::HierarchyPackItem as Item;
use crate::graph::positioned::hierarchy::{finish_container_size, place_hierarchy};
use crate::resource::ResourceContext;

pub(super) const COLUMN_GAP: usize = 7;
pub(super) const ROW_GAP: usize = 5;

pub(super) fn items(count: usize) -> Result<Vec<Item>> {
    filled(count, Item::default())
}

pub(super) fn pack(
    hierarchy: &Hierarchy,
    shape_count: usize,
    column_gap: usize,
    items: &mut [Item],
    resources: &ResourceContext,
) -> Result<()> {
    for &index in hierarchy.preorder.iter().rev() {
        resources.charge_layout_work(1)?;
        let children = &hierarchy.children[index];
        let split = children.partition_point(|&child| child < shape_count);
        let mut width = 0usize;
        let mut height = 0usize;
        for (batch, columns) in [
            (&children[..split], hierarchy.shape_columns),
            (&children[split..], hierarchy.boundary_columns),
        ] {
            for row in batch.chunks(columns) {
                resources.checkpoint()?;
                if height > 0 {
                    height = resources.checked_grid_add(height, ROW_GAP)?;
                }
                let mut x = 0usize;
                let mut row_height = 0usize;
                for (offset, &child) in row.iter().enumerate() {
                    resources.charge_layout_work(1)?;
                    if offset > 0 {
                        x = resources.checked_grid_add(x, column_gap)?;
                    }
                    let item = &mut items[child];
                    item.local.x = x;
                    item.local.y = height;
                    x = resources.checked_grid_add(x, item.size.width)?;
                    row_height = row_height.max(item.size.height);
                }
                width = width.max(x);
                height = resources.checked_grid_add(height, row_height)?;
            }
        }
        finish_container_size(&mut items[index], width, height, resources)?;
    }
    Ok(())
}

pub(super) fn place(
    hierarchy: &Hierarchy,
    items: &mut [Item],
    graph: &mut PositionedGraph,
    resources: &ResourceContext,
) -> Result<()> {
    place_hierarchy(
        &hierarchy.preorder,
        |index| &hierarchy.children[index],
        items,
        graph,
        resources,
    )
}
