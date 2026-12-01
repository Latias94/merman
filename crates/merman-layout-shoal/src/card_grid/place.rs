use super::CardGridOptions;
use crate::grid::{
    Hierarchy, Metrics, Projection, Scope, checked_rect, group_padding, group_title_center,
    item_rect_mut, rect,
};
use crate::work::{LayoutResult, Work, filled, push, reserved};
use crate::{
    Graph, GroupGeometry, LayoutError, LayoutOutput, Options, PackingPolicy, Rect, Size,
    WidthPolicy, WorkError,
};

const PRECISION: LayoutError =
    LayoutError::InvalidInput("card-grid coordinates exceed finite precision");

type Gutters = [Vec<f64>; 2];

#[derive(Clone, Copy)]
pub(super) struct CaptionDemand {
    slots: [usize; 2],
    size: Size,
}

#[derive(Clone, Copy, Default)]
struct CaptionRoom {
    span: f64,
    shelf: f64,
    count: usize,
}

impl CaptionRoom {
    fn include(&mut self, span: f64, shelf: f64) {
        self.span = self.span.max(span);
        self.shelf = self.shelf.max(shelf);
        self.count = self.count.saturating_add(1);
    }

    fn gap(self, normal: f64, runway: f64) -> f64 {
        if self.count == 0 {
            normal
        } else {
            // Bound demand for neighboring caption shelves independently of multiplicity.
            normal.max(self.span + runway + self.count.saturating_sub(1).min(3) as f64 * self.shelf)
        }
    }
}

pub(super) fn group_items(hierarchy: &mut Hierarchy, work: &mut Work<'_>) -> LayoutResult<()> {
    let mut ordered = Vec::new();
    for scope in &mut hierarchy.scopes {
        let items = &mut scope.items;
        work.visit(items.len())?;
        let is_card = |item| item < hierarchy.node_count;
        let cards = items.iter().filter(|&&i| is_card(i)).count();
        if cards == 0 || cards == items.len() {
            continue;
        }
        work.charge(items.len())?;
        crate::scratch::clear_reserve(&mut ordered, items.len())?;
        for cards_first in [true, false] {
            work.visit(items.len())?;
            ordered.extend(items.iter().copied().filter(|&i| is_card(i) == cards_first));
        }
        std::mem::swap(items, &mut ordered);
    }
    Ok(())
}

pub(super) fn caption_demands(
    graph: &Graph,
    hierarchy: &Hierarchy,
    projections: &[Projection],
    metrics: Metrics,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Vec<CaptionDemand>>> {
    work.charge(hierarchy.scopes.len())?;
    let mut grouped = reserved(hierarchy.scopes.len())?;
    grouped.resize_with(hierarchy.scopes.len(), Vec::new);
    work.visit(hierarchy.scopes.len())?;
    if hierarchy
        .scopes
        .iter()
        .all(|s| s.caption == Size::default())
    {
        return Ok(grouped);
    }
    work.charge(hierarchy.parent.len())?;
    let mut slots = filled(hierarchy.parent.len(), 0)?;
    for scope in &hierarchy.scopes {
        work.visit(scope.items.len())?;
        for (slot, &item) in scope.items.iter().enumerate() {
            slots[item] = slot;
        }
    }
    let clearance = 2.0 * metrics.label_clearance();
    for (edge, proj) in graph.edges.iter().zip(projections) {
        work.visit(1)?;
        let [Some(a), Some(b)] = proj.items else {
            continue;
        };
        if a == b {
            continue;
        }
        let mut size = Size::default();
        for label in [edge.label, edge.start_label, edge.end_label]
            .into_iter()
            .flatten()
        {
            size.width = size.width.max(label.width + clearance);
            size.height = size.height.max(label.height + clearance);
        }
        if size != Size::default() {
            push(
                &mut grouped[proj.scope],
                CaptionDemand {
                    slots: [slots[a], slots[b]],
                    size,
                },
            )?;
        }
    }
    Ok(grouped)
}

fn caption_gaps(
    items: usize,
    columns: usize,
    demands: &[CaptionDemand],
    gap: Size,
    runway: f64,
    work: &mut Work<'_>,
) -> LayoutResult<Gutters> {
    let (nx, ny) = (columns - 1, items.div_ceil(columns) - 1);
    let len = nx.checked_add(ny).ok_or(WorkError::ArithmeticOverflow)?;
    work.charge(len.checked_mul(2).ok_or(WorkError::ArithmeticOverflow)?)?;
    let mut room = [
        filled(nx, CaptionRoom::default())?,
        filled(ny, CaptionRoom::default())?,
    ];
    work.visit(demands.len())?;
    for &CaptionDemand {
        slots: [a, b],
        size,
    } in demands
    {
        for (axis, a, b, span) in [
            (0, a % columns, b % columns, size.width),
            (1, a / columns, b / columns, size.height),
        ] {
            if a != b {
                room[axis][a.min(b) + (a.abs_diff(b) - 1) / 2].include(span, size.height);
            }
        }
    }
    let mut gaps = [reserved(nx)?, reserved(ny)?];
    work.visit(len)?;
    for (axis, normal) in [gap.width, gap.height].into_iter().enumerate() {
        gaps[axis].extend(room[axis].iter().map(|r| r.gap(normal, runway)));
    }
    Ok(gaps)
}

fn aspect_target(options: &Options) -> f64 {
    match options.packing {
        PackingPolicy::AspectTargeted { target_ratio }
        | PackingPolicy::BalancedAspect { target_ratio } => target_ratio,
        _ => 1.6,
    }
}

struct Placer<'a> {
    graph: &'a Graph,
    drawing: &'a mut LayoutOutput,
    margin: f64,
    gap: Size,
    options: &'a Options,
}

impl Placer<'_> {
    fn anchor(&self, item: usize, height: f64) -> f64 {
        self.graph
            .nodes
            .get(item)
            .and_then(|n| n.anchor_y)
            .unwrap_or(height / 2.0)
    }

    fn widths(
        &self,
        items: &[usize],
        count: usize,
        gaps: &[f64],
        work: &mut Work<'_>,
    ) -> LayoutResult<(Vec<f64>, f64)> {
        work.charge(count)?;
        let mut widths = filled(count, 0.0_f64)?;
        for (slot, &item) in items.iter().enumerate() {
            work.visit(1)?;
            let col = &mut widths[slot % count];
            *col = col.max(rect(self.drawing, item).width);
        }
        work.visit(
            count
                .checked_add(gaps.len())
                .ok_or(WorkError::ArithmeticOverflow)?,
        )?;
        let total = widths.iter().chain(gaps).sum::<f64>();
        Ok((widths, total))
    }

    fn cells(
        &mut self,
        items: &[usize],
        demands: &[CaptionDemand],
        available: f64,
        hints: CardGridOptions,
        work: &mut Work<'_>,
    ) -> LayoutResult<(Size, Gutters)> {
        if items.is_empty() {
            return Ok((Size::default(), Gutters::default()));
        }
        let count = items.len();
        let (mut average, mut present) = (Size::default(), [false; 2]);
        for &item in items {
            work.visit(1)?;
            let card = rect(self.drawing, item);
            average.width += card.width / count as f64;
            average.height += card.height / count as f64;
            present[usize::from(item >= self.graph.nodes.len())] = true;
        }
        let target = aspect_target(self.options);
        let limit = [hints.card_columns, hints.boundary_columns]
            .into_iter()
            .zip(present)
            .filter_map(|(limit, present)| limit.filter(|_| present))
            .fold(count, usize::min)
            .max(1);
        let natural = if hints
            .preferred
            .into_iter()
            .zip(present)
            .any(|(p, q)| p && q)
        {
            limit
        } else {
            let cols = ((average.height + self.gap.height) / (average.width + self.gap.width)
                * target
                * count as f64)
                .sqrt()
                .round() as usize;
            cols.clamp(1, limit)
        };
        let eval = |this: &Self,
                    c: usize,
                    work: &mut Work<'_>|
         -> LayoutResult<(Gutters, Vec<f64>, f64)> {
            let g = caption_gaps(count, c, demands, this.gap, this.margin, work)?;
            let (cols, w) = this.widths(items, c, &g[0], work)?;
            Ok((g, cols, w))
        };
        let (mut gaps, mut columns, mut total_width) = eval(self, natural, work)?;
        if total_width > available && natural > 1 {
            if natural <= 17 {
                for c in (1..natural).rev() {
                    (gaps, columns, total_width) = eval(self, c, work)?;
                    if total_width <= available {
                        break;
                    }
                }
            } else {
                let (mut lo, mut hi, mut best) = (1, natural - 1, None);
                while lo <= hi {
                    let mid = lo + (hi - lo) / 2;
                    let res = eval(self, mid, work)?;
                    if res.2 <= available {
                        best = Some(res);
                        lo = mid + 1;
                    } else {
                        hi = mid - 1;
                    }
                }
                (gaps, columns, total_width) = match best {
                    Some(res) => res,
                    None => eval(self, 1, work)?,
                };
            }
        }
        let cols = columns.len();
        let rows = count.div_ceil(cols);
        let gx = cols.checked_add(1).ok_or(WorkError::ArithmeticOverflow)?;
        let gy = rows.checked_add(1).ok_or(WorkError::ArithmeticOverflow)?;
        work.charge(gx.checked_add(gy).ok_or(WorkError::ArithmeticOverflow)?)?;
        let mut gutters = [reserved(gx)?, reserved(gy)?];
        gutters[0].push(0.0);
        gutters[1].push(0.0);
        let mut x = 0.0;
        for (&col, &gap) in columns.iter().zip(&gaps[0]) {
            work.visit(1)?;
            gutters[0].push(x + col + gap / 2.0);
            x += col + gap;
        }
        let mut y = 0.0;
        for (row, chunk) in items.chunks(cols).enumerate() {
            let (mut above, mut below) = (0.0_f64, 0.0_f64);
            for &item in chunk {
                work.visit(1)?;
                let h = rect(self.drawing, item).height;
                let a = self.anchor(item, h);
                above = above.max(a);
                below = below.max(h - a);
            }
            if row > 0 {
                let g = gaps[1][row - 1];
                gutters[1].push(y + g / 2.0);
                y += g;
            }
            let mut x = 0.0;
            for (index, (&item, &col)) in chunk.iter().zip(&columns).enumerate() {
                work.visit(1)?;
                let h = rect(self.drawing, item).height;
                let a = self.anchor(item, h);
                let slot = item_rect_mut(self.drawing, item);
                slot.x = x + (col - slot.width) / 2.0;
                slot.y = y + (above - a);
                x += col + gaps[0].get(index).copied().unwrap_or_default();
                if let Some(rank) = self.drawing.node_ranks.get_mut(item) {
                    *rank = row as u32;
                }
            }
            y += above + below;
        }
        for tracks in &mut gutters {
            tracks.push(0.0);
        }
        Ok((
            Size {
                width: total_width,
                height: y,
            },
            gutters,
        ))
    }

    fn scope_cells(
        &mut self,
        scope: &Scope,
        demands: &[CaptionDemand],
        available: f64,
        hints: CardGridOptions,
        work: &mut Work<'_>,
    ) -> LayoutResult<(Size, Gutters)> {
        let items = scope.items.as_slice();
        let nodes = self.graph.nodes.len();
        if items.first().is_none_or(|&i| i >= nodes) || items[items.len() - 1] < nodes {
            return self.cells(items, demands, available, hints, work);
        }
        work.visit(items.len().ilog2() as usize + 1)?;
        let split = items.partition_point(|&i| i < nodes);
        let (cards, boundaries) = items.split_at(split);
        let can_compact = hints.compact_mixed_scopes
            && hints.preferred == [false; 2]
            && available.is_infinite()
            && cards.len() > 1
            && boundaries.len() == 1;
        let mut local = [Vec::new(), Vec::new()];
        let mut seam = CaptionRoom::default();
        let mut column_room = if can_compact && !demands.is_empty() {
            work.charge(cards.len())?;
            filled(cards.len(), CaptionRoom::default())?
        } else {
            Vec::new()
        };
        for &d in demands {
            work.visit(1)?;
            let [a, b] = d.slots;
            match (a < split, b < split) {
                (true, true) => push(&mut local[0], d)?,
                (false, false) => push(
                    &mut local[1],
                    CaptionDemand {
                        slots: [a - split, b - split],
                        ..d
                    },
                )?,
                _ => {
                    seam.include(d.size.height, d.size.height);
                    if let Some(r) = column_room.get_mut(a.min(b)) {
                        r.include(d.size.width, d.size.height);
                    }
                }
            }
        }
        let (cards_size, [mut x, mut y]) = self.cells(cards, &local[0], available, hints, work)?;
        let (boundary_size, [bx, by]) =
            self.cells(boundaries, &local[1], available, hints, work)?;
        let separation = seam.gap(self.gap.height, self.margin);
        let offset = cards_size.height + separation;
        let stacked = Size {
            width: cards_size.width.max(boundary_size.width),
            height: offset + boundary_size.height,
        };
        if can_compact && local[0].is_empty() {
            let mut col_size = Size {
                height: cards.len().saturating_sub(1) as f64 * self.gap.height,
                ..Size::default()
            };
            for &item in cards {
                work.visit(1)?;
                let c = rect(self.drawing, item);
                col_size.width = col_size.width.max(c.width);
                col_size.height += c.height;
            }
            let mut side_gap = self.gap.width;
            for room in column_room {
                work.visit(1)?;
                side_gap = side_gap.max(room.gap(self.gap.width, self.margin));
            }
            let (width, height) = (
                col_size.width + side_gap + boundary_size.width,
                boundary_size.height,
            );
            let target = aspect_target(self.options);
            if col_size.height <= height
                && width * height < stacked.width * stacked.height
                && width / target < stacked.height.max(stacked.width / target)
            {
                let (column, [mut columns, mut rows]) = self.cells(
                    cards,
                    &[],
                    available,
                    CardGridOptions::with_column_limits(Some(1), None),
                    work,
                )?;
                let top = (height - column.height).max(0.0) / 2.0;
                for &item in cards {
                    work.visit(1)?;
                    item_rect_mut(self.drawing, item).y += top;
                }
                item_rect_mut(self.drawing, boundaries[0]).x += column.width + side_gap;
                columns[1] = column.width + side_gap / 2.0;
                push(&mut columns, 0.0)?;
                let inner_rows = rows.len() - 1;
                for track in &mut rows[1..inner_rows] {
                    work.visit(1)?;
                    *track += top;
                }
                return Ok((
                    Size {
                        width,
                        height: height.max(column.height),
                    },
                    [columns, rows],
                ));
            }
        }
        for &item in boundaries {
            work.visit(1)?;
            item_rect_mut(self.drawing, item).y += offset;
        }
        x.pop();
        work.charge(bx.len())?;
        x.try_reserve(bx.len())
            .map_err(|_| LayoutError::AllocationLimit)?;
        x.extend_from_slice(&bx[1..bx.len() - 1]);
        work.charge_sort(x.len() - 1)?;
        x[1..].sort_unstable_by(f64::total_cmp);
        work.check()?;
        work.visit(x.len())?;
        x.dedup();
        push(&mut x, 0.0)?;
        y.pop();
        work.charge(by.len())?;
        y.try_reserve(by.len())
            .map_err(|_| LayoutError::AllocationLimit)?;
        y.push(cards_size.height + separation / 2.0);
        y.extend(by[1..by.len() - 1].iter().map(|t| t + offset));
        y.push(0.0);
        Ok((stacked, [x, y]))
    }
}

pub(super) fn place(
    graph: &Graph,
    hierarchy: &Hierarchy,
    caption_demands: &[Vec<CaptionDemand>],
    metrics: Metrics,
    options: &Options,
    hints: CardGridOptions,
    work: &mut Work<'_>,
) -> LayoutResult<(LayoutOutput, Vec<Gutters>)> {
    let mut drawing = LayoutOutput {
        direction: graph.direction,
        ..Default::default()
    };
    if graph.nodes.is_empty() && graph.groups.is_empty() {
        return Ok((drawing, Vec::new()));
    }
    let scope_count = hierarchy.scopes.len();
    work.charge(
        graph
            .nodes
            .len()
            .checked_add(scope_count)
            .ok_or(WorkError::ArithmeticOverflow)?,
    )?;
    drawing.nodes = reserved(graph.nodes.len())?;
    for n in &graph.nodes {
        work.visit(1)?;
        drawing.nodes.push(Rect {
            width: n.size.width,
            height: n.size.height,
            ..Default::default()
        });
    }
    drawing.groups = reserved(graph.groups.len())?;
    for g in &graph.groups {
        work.visit(1)?;
        drawing.groups.push(GroupGeometry {
            parent: g.parent,
            rect: Rect::default(),
            title_center: None,
            title_struck: false,
            effective_direction: g.direction.unwrap_or(graph.direction),
        });
    }
    if options.capture_node_ranks {
        work.charge(graph.nodes.len())?;
        drawing.node_ranks = filled(graph.nodes.len(), 0)?;
    }
    let margin = metrics.margin();
    let min_gap = margin + options.spacing.edge;
    let gap = Size {
        width: options.spacing.node.max(min_gap),
        height: options.spacing.rank.max(min_gap),
    };
    if !gap.width.is_finite() || !gap.height.is_finite() {
        return Err(PRECISION);
    }
    let max_width = match options.width_policy {
        WidthPolicy::FitWidth { max_width, .. } => max_width,
        WidthPolicy::Natural => match options.packing {
            PackingPolicy::FitWidth { max_width } => max_width,
            _ => f64::INFINITY,
        },
    };
    let root = hierarchy.root();
    work.charge(scope_count)?;
    let mut available = filled(scope_count, max_width)?;
    let mut gutters = reserved(scope_count)?;
    gutters.resize_with(scope_count, Gutters::default);
    for &id in &hierarchy.order {
        work.visit(1)?;
        let outer = if id == root {
            max_width
        } else {
            available[hierarchy.parent[hierarchy.node_count + id]]
        };
        let pad = group_padding(graph.groups.get(id), margin);
        available[id] = (outer - pad.left - pad.right).max(0.0);
    }
    {
        let mut placer = Placer {
            graph,
            drawing: &mut drawing,
            margin,
            gap,
            options,
        };
        for &id in hierarchy.order.iter().rev() {
            work.visit(1)?;
            let scope = &hierarchy.scopes[id];
            let pad = group_padding(graph.groups.get(id), margin);
            let (content, tracks) =
                placer.scope_cells(scope, &caption_demands[id], available[id], hints, work)?;
            gutters[id] = tracks;
            let width = content.width.max(scope.caption.width) + pad.left + pad.right;
            let height = content.height + pad.top + pad.bottom;
            if let Some(spec) = graph.groups.get(id) {
                let mut r = Rect {
                    width: width.max(spec.min_size.width),
                    height: height.max(spec.min_size.height),
                    ..Default::default()
                };
                if let Some(title) = spec.title {
                    r.width = r.width.max(title.width + 4.0 * margin);
                }
                placer.drawing.groups[id].rect = checked_rect(r)?;
            } else {
                checked_rect(Rect {
                    width,
                    height,
                    ..Default::default()
                })?;
                placer.drawing.bounds = Size { width, height };
            }
        }
    }
    for &id in &hierarchy.order {
        work.visit(1)?;
        let pad = group_padding(graph.groups.get(id), margin);
        let scope = if let Some(group) = drawing.groups.get_mut(id) {
            group.title_center = group_title_center(&graph.groups[id], group.rect, margin, false);
            group.rect
        } else {
            Rect {
                width: drawing.bounds.width,
                height: drawing.bounds.height,
                ..Default::default()
            }
        };
        let (x, y) = (scope.x + pad.left, scope.y + pad.top);
        let [columns, rows] = &mut gutters[id];
        for (tracks, origin, start, length) in [
            (columns, x, scope.x, scope.width),
            (rows, y, scope.y, scope.height),
        ] {
            if let [first, interior @ .., last] = tracks.as_mut_slice() {
                *first = start + margin / 2.0;
                *last = start + length - margin / 2.0;
                for track in interior {
                    work.visit(1)?;
                    *track += origin;
                }
            }
        }
        for &item in &hierarchy.scopes[id].items {
            work.visit(1)?;
            let rect = item_rect_mut(&mut drawing, item);
            rect.x += x;
            rect.y += y;
            checked_rect(*rect)?;
        }
    }
    Ok((drawing, gutters))
}
