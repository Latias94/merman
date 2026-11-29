use super::{Axis, BTreeMap, Gap, Grid, OperationWorkMeter, Result, SizedBlock, search_work};

#[derive(Default)]
struct Offsets(Vec<(u64, f64)>);

impl Offsets {
    fn add(&mut self, at: u64, extra: f64) {
        let total = self.total() + extra;
        if let Some(last) = self.0.last_mut()
            && last.0 == at
        {
            last.1 = total;
        } else {
            self.0.push((at, total));
        }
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
                self.tracks.add(span[1], extra);
            }
        }
        Ok(())
    }
}

pub(super) fn reflow(
    root: usize,
    records: &mut [SizedBlock],
    grid: Grid,
    gaps: BTreeMap<Gap, f64>,
    work: &OperationWorkMeter,
) -> Result<()> {
    work.charge(records.len())?;
    let mut growth: Vec<[Growth; 2]> = (0..records.len()).map(|_| Default::default()).collect();
    for (gap, extra) in gaps {
        growth[gap.scope][gap.axis as usize]
            .gaps
            .add(gap.cut, extra);
    }

    // Propagate the minimum required size from nested scopes without stretching sibling tracks.
    for &parent in grid.order.iter().rev() {
        let children = &records[parent].children;
        if children.is_empty() {
            continue;
        }
        work.charge(children.len().saturating_mul(2))?;
        for axis in [Axis::Column, Axis::Row] {
            let requests = children
                .iter()
                .filter_map(|&child| {
                    let cell = grid.cells[child];
                    let needed = growth[child][axis as usize]
                        .total()
                        .max(cell.port_growth[axis as usize]);
                    let span = cell.span(axis);
                    (needed > 0.0 && span[0] < span[1]).then_some((span, needed))
                })
                .collect();
            growth[parent][axis as usize].fit(requests, work)?;
        }
    }

    let [width, height] = growth[root].each_ref().map(Growth::total);
    records[root].width += width;
    records[root].height += height;
    let mut origin_shift = vec![[0.0; 2]; records.len()];
    // Keep the root grid vertically centered and retain the original left origin.
    origin_shift[root][1] = -height / 2.0;
    for parent in grid.order {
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
        }
    }
    Ok(())
}
