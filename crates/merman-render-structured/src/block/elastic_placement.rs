use super::{
    Axis, Error, Gap, Grid, GridMap, OperationWorkMeter, Result, SizedBlock, search_work,
    spanned_width, try_push, try_vec,
};
use crate::block::geometry::composite_title_inset;

fn projection_error() -> Error {
    Error::InvalidModel {
        message: "Block grid spans exceed drawing-coordinate precision for Shoal".into(),
    }
}

fn check_projection(block: &SizedBlock) -> Result<()> {
    for (center, size) in [(block.x, block.width), (block.y, block.height)] {
        let low = center - size / 2.0;
        let high = center + size / 2.0;
        if !low.is_finite() || !high.is_finite() || (size > 0.0 && !(low < center && center < high))
        {
            return Err(projection_error());
        }
    }
    Ok(())
}

pub(super) fn place(
    root: usize,
    records: &mut [SizedBlock],
    grid: &mut Grid,
    padding: f64,
    work: &OperationWorkMeter,
) -> Result<()> {
    work.charge(records.len())?;
    let mut natural_heights = try_vec(records.len())?;
    natural_heights.extend(records.iter().map(|block| block.height));
    let title_inset = composite_title_inset(padding);
    // The same cell spans determine intrinsic grid width, allocation, and routing gaps.
    for &parent in grid.order.iter().rev() {
        let block = &records[parent];
        work.charge(1 + block.children.len())?;
        let scope = &mut grid.scopes[parent];
        let titled = parent != root
            && block.block_type == "composite"
            && block.label_width > 0.0
            && block.label_height > 0.0;
        scope.top_inset = if titled {
            block.label_height + 2.0 * title_inset
        } else {
            padding
        };
        let title_width = if titled {
            block.label_width + 2.0 * title_inset
        } else {
            0.0
        };
        if block.children.is_empty() {
            if titled {
                natural_heights[parent] = scope.top_inset;
                records[parent].width = block.width.max(title_width);
            }
            continue;
        }
        let mut spacer_height: f64 = 0.0;
        let mut column_width: f64 = 0.0;
        for &child in &block.children {
            let child_block = &records[child];
            let cell = grid.cells[child];
            let kind = child_block.block_type.as_str();
            if kind != "space" {
                let height = natural_heights[child];
                let row = &mut scope.rows[cell.row];
                row.height = row.height.max(height);
                if kind != "composite" {
                    spacer_height = spacer_height.max(height);
                }
                let span = cell.columns[1] - cell.columns[0];
                if span > 0.0 {
                    column_width = column_width.max(child_block.width / span);
                }
            }
        }
        let mut height = scope.top_inset;
        for row in &mut scope.rows {
            if row.bodies.is_empty() {
                row.height = spacer_height;
            }
            height += row.height + padding;
        }
        natural_heights[parent] = height;
        scope.column_width = column_width;
        records[parent].width = (scope.column_end * (column_width + padding) + padding)
            .max(title_width)
            .max(block.width);
    }

    records[root].height = natural_heights[root];
    for &parent in &grid.order {
        let block = &records[parent];
        if block.children.is_empty() {
            continue;
        }
        work.charge(block.children.len())?;
        let scope = &mut grid.scopes[parent];
        let left = if parent == root {
            -padding
        } else {
            block.x - block.width / 2.0
        };
        let top = block.y - block.height / 2.0 + scope.top_inset;
        let measured_width = scope.column_end * (scope.column_width + padding) + padding;
        let unit = if scope.column_end > 0.0 && block.width > measured_width {
            ((block.width - padding) / scope.column_end - padding).max(scope.column_width)
        } else {
            scope.column_width
        };
        scope.column_origin = left + padding / 2.0;
        scope.column_step = unit + padding;
        if !scope.column_origin.is_finite() || !scope.column_step.is_finite() || !top.is_finite() {
            return Err(projection_error());
        }
        let mut offset = 0.0;
        for row in &mut scope.rows {
            row.top = top + offset;
            offset += row.height + padding;
        }
        scope.measure_row_room(padding)?;
        let mut active_row = usize::MAX;
        let mut cursor = left;
        for child_index in 0..records[parent].children.len() {
            let index = records[parent].children[child_index];
            let cell = grid.cells[index];
            let row = &scope.rows[cell.row];
            let child = &mut records[index];
            if cell.row != active_row {
                active_row = cell.row;
                cursor = left;
            }
            let [first, end] = cell.columns;
            if scope.column_step > 0.0 {
                let [lo, hi] =
                    [first, end].map(|column| scope.column_origin + column * scope.column_step);
                if !lo.is_finite() || !hi.is_finite() || lo >= hi {
                    return Err(projection_error());
                }
            }
            child.width_in_columns = end - first;
            child.width = spanned_width(child.width_in_columns, unit, padding);
            child.height = row.height;
            child.x = cursor + padding + child.width / 2.0;
            cursor = child.x + child.width / 2.0;
            child.y = row.top + row.height / 2.0;
            check_projection(child)?;
        }
    }
    Ok(())
}

#[derive(Default)]
struct Offsets(Vec<(u64, f64)>);

impl Offsets {
    fn add(&mut self, at: u64, extra: f64) -> Result<()> {
        let total = self.total() + extra;
        if let Some(last) = self.0.last_mut()
            && last.0 == at
        {
            last.1 = total;
        } else {
            try_push(&mut self.0, (at, total))?;
        }
        Ok(())
    }

    fn before(&self, at: u64) -> f64 {
        self.prefix(self.0.partition_point(|&(cut, _)| cut < at))
    }

    fn through(&self, at: u64) -> f64 {
        self.prefix(self.0.partition_point(|&(cut, _)| cut <= at))
    }

    fn prefix(&self, end: usize) -> f64 {
        end.checked_sub(1).map_or(0.0, |index| self.0[index].1)
    }

    fn total(&self) -> f64 {
        self.prefix(self.0.len())
    }
}

#[derive(Default)]
struct Growth {
    gaps: Offsets,
    tracks: Offsets,
}

impl Growth {
    fn offsets(&self, [start, end]: [u64; 2]) -> [f64; 2] {
        let leading = self.gaps.through(start) + self.tracks.through(start);
        // A gap belongs to the boundary before a track. Track growth belongs to the track ending there.
        let trailing = self.gaps.before(end) + self.tracks.through(end);
        [leading, trailing.max(leading)]
    }

    fn total(&self) -> f64 {
        self.gaps.total() + self.tracks.total()
    }

    fn fit(&mut self, mut children: Vec<([u64; 2], f64)>, work: &OperationWorkMeter) -> Result<()> {
        work.charge(children.len().saturating_mul(search_work(children.len())))?;
        children.sort_unstable_by_key(|&(span, _)| span[1]);
        for (span, needed) in children {
            work.charge(search_work(self.gaps.0.len()) + search_work(self.tracks.0.len()))?;
            let [leading, trailing] = self.offsets(span);
            // Fit a grown composite using only tracks it spans. Earlier growth in that span
            // can already cover the child, including a larger gap spanned in another row.
            let extra = needed - (trailing - leading);
            if extra > 0.0 {
                self.tracks.add(span[1], extra)?;
            }
        }
        Ok(())
    }
}

pub(super) fn reflow(
    root: usize,
    records: &mut [SizedBlock],
    grid: &Grid,
    gaps: GridMap<Gap, f64>,
    work: &OperationWorkMeter,
) -> Result<()> {
    work.charge(records.len())?;
    let mut growth: Vec<[Growth; 2]> = try_vec(records.len())?;
    growth.resize_with(records.len(), Default::default);
    work.charge(gaps.len().saturating_mul(search_work(gaps.len())))?;
    for (gap, extra) in gaps.sorted_unstable_by(|a, _, b, _| a.cmp(b)) {
        growth[gap.scope][gap.axis as usize]
            .gaps
            .add(gap.cut, extra)?;
    }

    // Propagate the minimum required size from nested scopes without stretching sibling tracks.
    for &parent in grid.order.iter().rev() {
        let children = &records[parent].children;
        if children.is_empty() {
            continue;
        }
        work.charge(children.len().saturating_mul(2))?;
        for axis in [Axis::Column, Axis::Row] {
            let mut requests = try_vec(children.len())?;
            requests.extend(children.iter().filter_map(|&child| {
                let cell = grid.cells[child];
                let needed = growth[child][axis as usize]
                    .total()
                    .max(cell.port_growth[axis as usize]);
                let span = cell.span(axis);
                (needed > 0.0 && span[0] < span[1]).then_some((span, needed))
            }));
            growth[parent][axis as usize].fit(requests, work)?;
        }
    }

    let [width, height] = growth[root].each_ref().map(Growth::total);
    records[root].width += width;
    records[root].height += height;
    check_projection(&records[root])?;
    let mut origin_shift = try_vec(records.len())?;
    origin_shift.resize(records.len(), [0.0; 2]);
    // Keep the root grid vertically centered and retain the original left origin.
    origin_shift[root][1] = -height / 2.0;
    for &parent in &grid.order {
        let [columns, rows] = &growth[parent];
        let [dx, dy] = origin_shift[parent];
        // The validated tree owns each child once. Use the original coordinates so growth in
        // one row or scope cannot change the offset already computed for another.
        for child_index in 0..records[parent].children.len() {
            work.charge(
                search_work(columns.gaps.0.len())
                    + search_work(columns.tracks.0.len())
                    + search_work(rows.gaps.0.len())
                    + search_work(rows.tracks.0.len()),
            )?;
            let index = records[parent].children[child_index];
            let cell = grid.cells[index];
            let [left, right] = columns.offsets(cell.span(Axis::Column));
            let [top, bottom] = rows.offsets(cell.span(Axis::Row));
            origin_shift[index] = [dx + left, dy + top];
            let extra_width = right - left;
            let extra_height = bottom - top;
            let block = &mut records[index];
            block.x += dx + left + extra_width / 2.0;
            block.y += dy + top + extra_height / 2.0;
            block.width += extra_width;
            block.height += extra_height;
            check_projection(block)?;
        }
    }
    Ok(())
}
