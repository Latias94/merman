//! Integer grid geometry. Work scales with records and child links, never with span values.

use super::validate::{self, Columns, Hierarchy};
use crate::error::Result;
use crate::graph::positioned::PositionedGraph;
pub(super) use crate::graph::positioned::hierarchy::HierarchyPackItem as Item;
use crate::graph::positioned::hierarchy::{finish_container_size, place_hierarchy};
use crate::operation::AsciiExecution;
use crate::resource::ResourceContext;
use merman_model::OperationPhase;
use merman_model::families::block::BlockDiagramModel;

pub(super) const COLUMN_GAP: usize = 5;
pub(super) const ROW_GAP: usize = 2;

#[derive(Default)]
struct Row {
    y: usize,
    height: usize,
}

pub(super) fn prepare_items(count: usize) -> Result<Vec<Item>> {
    validate::filled_vec(count, Item::default())
}

pub(super) fn pack(
    model: &BlockDiagramModel,
    hierarchy: &Hierarchy,
    items: &mut [Item],
    resources: &ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    let row_gap = if model.edges.iter().all(|edge| {
        edge.label.is_empty()
            && edge
                .arrow_type_start
                .as_deref()
                .is_none_or(|marker| matches!(marker, "arrow_open" | "none" | ""))
    }) {
        1
    } else {
        ROW_GAP
    };
    for &index in hierarchy.preorder.iter().rev() {
        resources.charge_layout_work(1)?;
        execution.checkpoint(OperationPhase::Layout)?;
        let node = &model.blocks_flat[index];
        if node.block_type != "composite" {
            items[index].size = items[index].minimum;
            continue;
        }
        let columns = validate::columns(node, resources)?;
        let mut unit_width = 1usize;
        // Spans affect width arithmetically. Never allocate a column-sized occupancy matrix.
        // Track cursor position so spans clamped at row end size `unit_width` for their effective
        // consumed column count rather than overflowing past the fixed grid width.
        let mut measure_position = 0usize;
        for &child in &node.children {
            resources.charge_layout_work(1)?;
            let item = &items[child];
            let effective_span = match columns {
                Columns::Auto => item.span,
                Columns::Fixed(columns) => {
                    let column = measure_position % columns;
                    item.span.min(columns - column)
                }
            };
            let gaps = resources.checked_grid_mul(effective_span - 1, COLUMN_GAP)?;
            let content = item.size.width.saturating_sub(gaps);
            unit_width = unit_width.max(content.div_ceil(effective_span));
            measure_position = resources.checked_grid_add(measure_position, effective_span)?;
        }
        let pitch = resources.checked_grid_add(unit_width, COLUMN_GAP)?;
        let mut rows: Vec<Row> = Vec::new();
        // At most one new row per child. Count was admitted before this allocation.
        resources.charge_layout_work(node.children.len())?;
        validate::reserve(&mut rows, node.children.len())?;
        let mut position = 0usize;
        let mut content_width = 0usize;
        for &child in &node.children {
            resources.charge_layout_work(1)?;
            let (column, row, consumed) = match columns {
                Columns::Auto => (position, 0, items[child].span),
                Columns::Fixed(columns) => {
                    let column = position % columns;
                    (
                        column,
                        position / columns,
                        items[child].span.min(columns - column),
                    )
                }
            };
            if row == rows.len() {
                rows.push(Row::default());
            }
            let item = &mut items[child];
            item.row = row;
            item.local.x = resources.checked_grid_mul(column, pitch)?;
            item.local.width = resources
                .checked_grid_mul(consumed, pitch)?
                .saturating_sub(COLUMN_GAP);
            content_width =
                content_width.max(resources.checked_grid_add(item.local.x, item.local.width)?);
            rows[row].height = rows[row].height.max(item.size.height).max(3);
            position = resources.checked_grid_add(position, consumed)?;
        }
        let mut content_height = 0usize;
        for (row_index, row) in rows.iter_mut().enumerate() {
            resources.charge_layout_work(1)?;
            if row_index > 0 {
                content_height = resources.checked_grid_add(content_height, row_gap)?;
            }
            row.y = content_height;
            content_height = resources.checked_grid_add(content_height, row.height)?;
        }
        for &child in &node.children {
            resources.charge_layout_work(1)?;
            let item = &mut items[child];
            let row = &rows[item.row];
            item.local.y = row.y;
            item.local.height = row.height;
        }
        finish_container_size(&mut items[index], content_width, content_height, resources)?;
    }
    Ok(())
}

pub(super) fn place(
    model: &BlockDiagramModel,
    hierarchy: &Hierarchy,
    items: &mut [Item],
    graph: &mut PositionedGraph,
    resources: &ResourceContext,
) -> Result<()> {
    place_hierarchy(
        &hierarchy.preorder,
        |index| &model.blocks_flat[index].children,
        items,
        graph,
        resources,
    )
}
