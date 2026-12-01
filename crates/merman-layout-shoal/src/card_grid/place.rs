use super::{CardGridOptions, TITLE_INSET};
use crate::grid::{
    Hierarchy, Metrics, Projection, Scope, checked_rect, is_top_title, item_rect_mut, rect,
};
use crate::work::{LayoutResult, Work, filled, push, reserved};
use crate::{
    Graph, GroupGeometry, GroupSpec, Insets, LayoutError, LayoutOutput, Options, PackingPolicy,
    Point, Rect, Size, TitlePosition, WidthPolicy, WorkError,
};

const PRECISION: LayoutError =
    LayoutError::InvalidInput("card-grid coordinates exceed finite precision");
const TITLE_CONTENT_GAP: f64 = 10.0;

type Gutters = [Vec<f64>; 2];

#[derive(Clone, Copy)]
struct BoundaryInsets {
    lane: f64,
    wall: f64,
    title_gap: f64,
}

impl BoundaryInsets {
    fn new(metrics: Metrics, options: &Options) -> Self {
        let lane = metrics.margin() / 2.0;
        let separation = options.spacing.edge.max(1.0);
        Self {
            lane,
            // Opposed border and card leads both need clearance inside the perimeter.
            wall: lane + separation,
            // The router inflates heading obstacles. Leave a strip between that clearance
            // and a marked terminal lead for the last turn into a card.
            title_gap: TITLE_CONTENT_GAP.max(separation + 1.0),
        }
    }

    fn padding(self, group: Option<&GroupSpec>) -> Insets {
        let mut padding = group.map_or(Insets::default(), |g| g.padding);
        padding.left = padding.left.max(self.wall);
        padding.right = padding.right.max(self.wall);
        padding.top = padding.top.max(self.wall);
        padding.bottom = padding.bottom.max(self.wall);
        if let Some(group) = group
            && let Some(title) = group.title
        {
            let band = TITLE_INSET + title.height + self.title_gap + self.lane;
            let inset = if is_top_title(group.title_position) {
                &mut padding.top
            } else {
                &mut padding.bottom
            };
            *inset = inset.max(band);
        }
        padding
    }

    fn row_tracks(self, group: Option<&GroupSpec>) -> [f64; 2] {
        let mut insets = [self.wall / 2.0; 2];
        if let Some(group) = group
            && let Some(title) = group.title
        {
            // The bypass runs on the content side of the title.
            insets[usize::from(!is_top_title(group.title_position))] =
                TITLE_INSET + title.height + self.title_gap + self.lane / 2.0;
        }
        insets
    }
}

fn boundary_title_center(group: &GroupSpec, rect: Rect) -> Option<Point> {
    let title = group.title?;
    let x = match group.title_position {
        TitlePosition::TopLeft | TitlePosition::BottomLeft => {
            rect.x + TITLE_INSET + title.width / 2.0
        }
        TitlePosition::TopRight | TitlePosition::BottomRight => {
            rect.x + rect.width - TITLE_INSET - title.width / 2.0
        }
        _ => rect.center().x,
    };
    let inset = TITLE_INSET + title.height / 2.0;
    let y = if is_top_title(group.title_position) {
        rect.y + inset
    } else {
        rect.y + rect.height - inset
    };
    Some(Point { x, y })
}

#[derive(Clone, Copy)]
pub(super) struct CaptionDemand {
    slots: [usize; 2],
    size: Size,
    runway: f64,
    boundary_lane_room: f64,
}

#[derive(Clone, Copy, Default)]
struct CaptionRoom {
    span: f64,
    shelf: f64,
    count: usize,
}

impl CaptionRoom {
    fn include(&mut self, demand: CaptionDemand) {
        self.span = self.span.max(demand.size.height + demand.runway);
        self.shelf = self.shelf.max(demand.size.height);
        self.count = self.count.saturating_add(1);
    }

    fn row_gap(self) -> f64 {
        self.span + self.count.saturating_sub(1).min(3) as f64 * self.shelf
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
    options: &Options,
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
    let nodes = hierarchy.node_count;
    let mut boundary_contacts = Vec::new();
    if graph.groups.len() > 1 {
        for proj in projections {
            work.visit(1)?;
            if matches!(proj.items, [Some(a), Some(b)] if a != b && a >= nodes && b >= nodes) {
                for end in proj.ends.into_iter().filter(|&end| end < nodes) {
                    if boundary_contacts.is_empty() {
                        work.charge(nodes)?;
                        boundary_contacts = filled(nodes, false)?;
                    }
                    boundary_contacts[end] = true;
                }
            }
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
            let start = edge.start_marker.length;
            let end = edge.end_marker.length;
            let shares_boundary_lane = a < nodes
                && b < nodes
                && [a, b]
                    .into_iter()
                    .any(|item| boundary_contacts.get(item) == Some(&true));
            push(
                &mut grouped[proj.scope],
                CaptionDemand {
                    slots: [slots[a], slots[b]],
                    size,
                    runway: start + end + 2.0 * options.spacing.edge.max(1.0),
                    // Both halves must fit the caption beside the longer terminal lead.
                    boundary_lane_room: if shares_boundary_lane {
                        size.width + (start - end).abs()
                    } else {
                        0.0
                    },
                },
            )?;
        }
    }
    Ok(grouped)
}

fn reserve_caption_rows(
    gaps: &mut [f64],
    demands: &mut [CaptionDemand],
    key: impl Fn(CaptionDemand) -> [usize; 3],
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    if demands.len() > 1 {
        work.charge_sort(demands.len())?;
        demands.sort_unstable_by_key(|&d| key(d));
        work.check()?;
    }
    for bucket in demands.chunk_by(|a, b| key(*a) == key(*b)) {
        work.visit(bucket.len())?;
        let mut room = CaptionRoom::default();
        for &demand in bucket {
            room.include(demand);
        }
        let gap = &mut gaps[key(bucket[0])[0]];
        *gap = gap.max(room.row_gap());
    }
    Ok(())
}

fn between(a: usize, b: usize) -> usize {
    a.min(b) + (a.abs_diff(b) - 1) / 2
}

fn caption_gaps(
    items: usize,
    columns: usize,
    demands: &[CaptionDemand],
    gap: Size,
    work: &mut Work<'_>,
) -> LayoutResult<Gutters> {
    let (nx, ny) = (columns - 1, items.div_ceil(columns) - 1);
    let len = nx.checked_add(ny).ok_or(WorkError::ArithmeticOverflow)?;
    work.charge(len)?;
    let mut x = filled(nx, gap.width)?;
    let mut y = filled(ny, gap.height)?;
    let mut vertical = Vec::new();
    for &d in demands {
        work.visit(1)?;
        let [a, b] = d.slots;
        let (ca, cb) = (a % columns, b % columns);
        let different_rows = a / columns != b / columns;
        if ca != cb {
            // A transit can split the gutter at its center. Leave a caption-width seat
            // beside the turn for the local relationship.
            let extra = if different_rows {
                0.0
            } else {
                d.boundary_lane_room
            };
            let gap = &mut x[between(ca, cb)];
            *gap = gap.max(d.size.width + d.runway + extra);
        }
        if different_rows {
            push(&mut vertical, d)?;
        }
    }
    reserve_caption_rows(
        &mut y,
        &mut vertical,
        |d| {
            let [a, b] = d.slots;
            let (ca, cb) = (a % columns, b % columns);
            [between(a / columns, b / columns), ca.min(cb), ca.max(cb)]
        },
        work,
    )?;
    Ok([x, y])
}

fn aspect_target(options: &Options) -> f64 {
    match options.packing {
        PackingPolicy::AspectTargeted { target_ratio }
        | PackingPolicy::BalancedAspect { target_ratio } => target_ratio,
        _ => 1.6,
    }
}

fn is_leaf(scope: &Scope, node_count: usize) -> bool {
    scope.items.last().is_none_or(|&item| item < node_count)
}

#[derive(Clone, Copy)]
struct CardTargets {
    sum: [f64; 2],
    entry_sum: f64,
    min: [f64; 2],
    max: [f64; 2],
    count: usize,
}

impl Default for CardTargets {
    fn default() -> Self {
        Self {
            sum: [0.0; 2],
            entry_sum: 0.0,
            min: [f64::INFINITY; 2],
            max: [f64::NEG_INFINITY; 2],
            count: 0,
        }
    }
}

impl CardTargets {
    fn include(&mut self, center: [f64; 2], entry_x: f64) {
        for (axis, at) in center.into_iter().enumerate() {
            self.sum[axis] += at;
            self.min[axis] = self.min[axis].min(at);
            self.max[axis] = self.max[axis].max(at);
        }
        self.entry_sum += entry_x;
        self.count += 1;
    }

    fn center(self) -> Option<[f64; 2]> {
        (self.count > 0).then(|| self.sum.map(|sum| sum / self.count as f64))
    }
}

struct Placer<'a> {
    graph: &'a Graph,
    hierarchy: &'a Hierarchy,
    projections: &'a [Projection],
    drawing: &'a mut LayoutOutput,
    insets: BoundaryInsets,
    gap: Size,
    options: &'a Options,
    scope_proj_start: Vec<usize>,
    scope_proj_entries: Vec<usize>,
    card_slot: Vec<Option<usize>>,
}

impl Placer<'_> {
    fn ensure_projection_index(&mut self, work: &mut Work<'_>) -> LayoutResult<()> {
        if !self.scope_proj_start.is_empty() {
            return Ok(());
        }
        let scope_count = self.hierarchy.scopes.len();
        let nodes = self.graph.nodes.len();
        let start_len = scope_count
            .checked_add(1)
            .ok_or(WorkError::ArithmeticOverflow)?;
        work.charge(
            start_len
                .checked_add(nodes)
                .ok_or(WorkError::ArithmeticOverflow)?,
        )?;
        let mut start = filled(start_len, 0usize)?;
        for proj in self.projections {
            work.visit(1)?;
            if matches!(proj.items, [Some(_), Some(_)]) {
                let bucket = &mut start[proj.scope + 1];
                *bucket = bucket.checked_add(1).ok_or(WorkError::ArithmeticOverflow)?;
            }
        }
        for i in 1..start_len {
            work.visit(1)?;
            start[i] = start[i]
                .checked_add(start[i - 1])
                .ok_or(WorkError::ArithmeticOverflow)?;
        }
        let total = start[scope_count];
        work.charge(total)?;
        let mut entries = filled(total, 0usize)?;
        for (idx, proj) in self.projections.iter().enumerate() {
            work.visit(1)?;
            if matches!(proj.items, [Some(_), Some(_)]) {
                let cursor = &mut start[proj.scope];
                entries[*cursor] = idx;
                *cursor += 1;
            }
        }
        start.copy_within(..scope_count, 1);
        start[0] = 0;
        self.scope_proj_start = start;
        self.scope_proj_entries = entries;
        self.card_slot = filled(nodes, None)?;
        Ok(())
    }

    fn card_targets(
        &mut self,
        scope_id: usize,
        cards: &[usize],
        boundary: usize,
        align_row: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Vec<CardTargets>>> {
        self.ensure_projection_index(work)?;
        let nodes = self.hierarchy.node_count;
        let range = self.scope_proj_start[scope_id]..self.scope_proj_start[scope_id + 1];
        let mut connected = false;
        for &index in &self.scope_proj_entries[range.clone()] {
            work.visit(1)?;
            if let [Some(a), Some(b)] = self.projections[index].items {
                if a < nodes && b < nodes {
                    return Ok(None);
                }
                connected |= a != b;
            }
        }
        if !connected {
            return Ok(None);
        }
        work.charge(cards.len())?;
        let mut targets = filled(cards.len(), CardTargets::default())?;
        for (slot, &card) in cards.iter().enumerate() {
            work.visit(1)?;
            self.card_slot[card] = Some(slot);
        }
        for &index in &self.scope_proj_entries[range] {
            work.visit(1)?;
            let proj = self.projections[index];
            let (card, end) = match proj.items {
                [Some(a), Some(b)] if a == boundary => (b, proj.ends[0]),
                [Some(a), Some(b)] if b == boundary => (a, proj.ends[1]),
                _ => continue,
            };
            if let Some(slot) = self.card_slot.get(card).copied().flatten() {
                let (center, entry_x) =
                    self.target_entry(end, boundary - nodes, align_row, work)?;
                targets[slot].include(center, entry_x);
            }
        }
        for &card in cards {
            work.visit(1)?;
            self.card_slot[card] = None;
        }
        Ok(Some(targets))
    }
    fn target_entry(
        &self,
        mut item: usize,
        boundary_scope: usize,
        align_row: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<([f64; 2], f64)> {
        let r = rect(self.drawing, item);
        let mut center = [r.center().x, r.y + self.anchor(item, r.height)];
        let mut entry_x = center[0];
        while item != self.hierarchy.node_count + boundary_scope {
            work.visit(1)?;
            let parent = self.hierarchy.parent[item];
            if align_row && item >= self.hierarchy.node_count {
                entry_x = self.clear_entry_x(parent, rect(self.drawing, item), entry_x, work)?;
            }
            let pad = self.insets.padding(self.graph.groups.get(parent));
            center[0] += pad.left;
            center[1] += pad.top;
            entry_x += pad.left;
            if parent == boundary_scope {
                break;
            }
            item = self.hierarchy.node_count + parent;
            let pr = rect(self.drawing, item);
            center[0] += pr.x;
            center[1] += pr.y;
            entry_x += pr.x;
        }
        Ok((center, entry_x))
    }

    fn clear_entry_x(
        &self,
        scope: usize,
        boundary: Rect,
        x: f64,
        work: &mut Work<'_>,
    ) -> LayoutResult<f64> {
        let mut blocked = None::<[f64; 2]>;
        let mut before = boundary.x;
        let mut after = boundary.x + boundary.width;
        for &item in &self.hierarchy.scopes[scope].items {
            work.visit(1)?;
            if item >= self.hierarchy.node_count {
                break;
            }
            let card = rect(self.drawing, item);
            if card.y + card.height > boundary.y {
                continue;
            }
            let right = card.x + card.width;
            if x < card.x {
                after = after.min(card.x);
            } else if x > right {
                before = before.max(right);
            } else {
                let [a, b] = blocked.unwrap_or([card.x, right]);
                blocked = Some([a.min(card.x), b.max(right)]);
            }
        }
        if let Some([a, b]) = blocked {
            // Use a clear approach to a lower boundary in which the final turn can stay
            // on the same side as its incoming port. Prefer the lane after the column.
            let clearance = self.insets.lane;
            if after - b >= 2.0 * clearance {
                return Ok(b.midpoint(after));
            }
            if a - before >= 2.0 * clearance {
                return Ok(before.midpoint(a));
            }
        }
        Ok(x)
    }

    fn align_stacked_row(
        &mut self,
        cards: &[usize],
        boundary: usize,
        targets: &[CardTargets],
        width: f64,
        columns: &mut [f64],
        work: &mut Work<'_>,
    ) -> LayoutResult<f64> {
        let scope = &self.hierarchy.scopes[boundary - self.hierarchy.node_count];
        let boundary_rect = rect(self.drawing, boundary);
        let mut fans = [None; 2];
        if scope.items.len() > 3 && is_leaf(scope, self.hierarchy.node_count) {
            let pad = self
                .insets
                .padding(self.graph.groups.get(boundary - self.hierarchy.node_count));
            let (mut left, mut right) = (f64::INFINITY, f64::NEG_INFINITY);
            for &item in &scope.items {
                work.visit(1)?;
                let x = rect(self.drawing, item).center().x + pad.left;
                left = left.min(x);
                right = right.max(x);
            }
            for (slot, target) in targets.iter().enumerate() {
                work.visit(1)?;
                if target.min[0] == target.max[0] && target.min[1] < target.max[1] {
                    if (target.min[0] - left).abs() < 1e-6 {
                        fans[0] = Some(slot);
                    } else if (target.max[0] - right).abs() < 1e-6 {
                        fans[1] = Some(slot);
                    }
                }
            }
        }
        let extra = fans.map(|slot| {
            slot.map_or(0.0, |slot| {
                rect(self.drawing, cards[slot]).width + self.gap.width
            })
        });
        let width = width.max(boundary_rect.width + extra[0] + extra[1]);
        let order = fans[0]
            .into_iter()
            .chain((0..cards.len()).filter(|slot| !fans.contains(&Some(*slot))))
            .chain(fans[1]);
        work.visit(cards.len())?;
        let mut remaining = cards
            .iter()
            .map(|&item| rect(self.drawing, item).width + self.gap.width)
            .sum::<f64>()
            - self.gap.width;
        let mut left: f64 = 0.0;
        for (column, slot) in order.enumerate() {
            work.visit(1)?;
            let card = item_rect_mut(self.drawing, cards[slot]);
            // Give a side-facing fan a clear path past the corresponding boundary wall.
            let desired = if Some(slot) == fans[0] {
                0.0
            } else if Some(slot) == fans[1] {
                width - card.width
            } else {
                let target = targets[slot];
                if target.count > 0 {
                    target.entry_sum / target.count as f64 + extra[0] - card.width / 2.0
                } else {
                    card.x
                }
            };
            card.x = desired.clamp(left, (width - remaining).max(left));
            remaining -= card.width + self.gap.width;
            if column != 0 {
                columns[column] = (left - self.gap.width).midpoint(card.x);
            }
            left = card.x + card.width + self.gap.width;
        }
        item_rect_mut(self.drawing, boundary).x += extra[0];
        Ok(width)
    }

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
        let (mut min_w, mut max_w) = (f64::INFINITY, 0.0_f64);
        for &item in items {
            work.visit(1)?;
            let card = rect(self.drawing, item);
            average.width += card.width / count as f64;
            average.height += card.height / count as f64;
            min_w = min_w.min(card.width);
            max_w = max_w.max(card.width);
            present[usize::from(item >= self.graph.nodes.len())] = true;
        }
        let target = aspect_target(self.options);
        let limit = [hints.card_columns, hints.boundary_columns]
            .into_iter()
            .zip(present)
            .filter_map(|(limit, present)| limit.filter(|_| present))
            .fold(count, usize::min)
            .max(1);
        let natural = if (count <= 3 && count <= limit)
            || hints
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
            let g = caption_gaps(count, c, demands, this.gap, work)?;
            let (cols, w) = this.widths(items, c, &g[0], work)?;
            Ok((g, cols, w))
        };
        let (mut gaps, mut columns, mut total_width) = eval(self, natural, work)?;
        if total_width > available && natural > 1 {
            // total_width(c) is non-monotonic in c when wide cards collide in the same column
            // at some c values, so search downward from the highest feasible column count.
            // Any c columns need at least max_w + (c - 1) * (min_w + gap.width).
            let step = min_w + self.gap.width;
            let hi = if available < max_w {
                1
            } else if step > 0.0 {
                let bound = ((available - max_w) / step).floor().min(natural as f64) as usize;
                bound.saturating_add(2).min(natural - 1).max(1)
            } else {
                natural - 1
            };
            for c in (1..=hi).rev() {
                (gaps, columns, total_width) = eval(self, c, work)?;
                if total_width <= available {
                    break;
                }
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
        scope_id: usize,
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
        let automatic_mixed = hints.compact_mixed_scopes
            && hints.preferred == [false; 2]
            && available.is_infinite()
            && cards.len() > 1
            && boundaries.len() == 1;
        let can_compact =
            automatic_mixed && is_leaf(&self.hierarchy.scopes[boundaries[0] - nodes], nodes);
        let mut local = [Vec::new(), Vec::new()];
        let mut seam = Vec::new();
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
                _ => push(&mut seam, d)?,
            }
        }
        let (cards_size, [mut x, mut y]) = self.cells(cards, &local[0], available, hints, work)?;
        let (boundary_size, [bx, by]) =
            self.cells(boundaries, &local[1], available, hints, work)?;
        let columns = x.len() - 1;
        let mut separation = self.gap.height;
        reserve_caption_rows(
            std::slice::from_mut(&mut separation),
            &mut seam,
            |d| {
                let [a, b] = d.slots;
                let col = a.min(b) % columns;
                [0, col, col]
            },
            work,
        )?;
        let offset = cards_size.height + separation;
        let mut stacked = Size {
            width: cards_size.width.max(boundary_size.width),
            height: offset + boundary_size.height,
        };
        let align_row = automatic_mixed && columns == cards.len() && local[0].is_empty();
        let targets = if (can_compact || align_row) && local[0].is_empty() {
            self.card_targets(scope_id, cards, boundaries[0], align_row, work)?
        } else {
            None
        };
        if can_compact && let Some(targets) = &targets {
            let boundary_item = boundaries[0];
            let column_room = if seam.is_empty() {
                Vec::new()
            } else {
                work.charge(cards.len())?;
                let mut room = filled(cards.len(), self.gap.width)?;
                for d in seam {
                    work.visit(1)?;
                    let [a, b] = d.slots;
                    let gap = &mut room[a.min(b)];
                    *gap = gap.max(d.size.width + d.runway);
                }
                room
            };
            let half_w = boundary_size.width * 0.5;
            let mut total_card_height = 0.0;
            let mut left_slots = Vec::new();
            let mut right_slots = Vec::new();
            for (slot, (&card, target)) in cards.iter().zip(targets).enumerate() {
                work.visit(1)?;
                total_card_height += rect(self.drawing, card).height;
                if target.center().is_some_and(|[x, _]| x > half_w + 1.0) {
                    push(&mut right_slots, slot)?;
                } else {
                    push(&mut left_slots, slot)?;
                }
            }
            let measure_side =
                |slots: &[usize], work: &mut Work<'_>| -> LayoutResult<(Size, f64)> {
                    let mut size = Size {
                        height: slots.len().saturating_sub(1) as f64 * self.gap.height,
                        ..Size::default()
                    };
                    let mut side_gap = self.gap.width;
                    for &slot in slots {
                        work.visit(1)?;
                        let c = rect(self.drawing, cards[slot]);
                        size.width = size.width.max(c.width);
                        size.height += c.height;
                        if let Some(&gap) = column_room.get(slot) {
                            side_gap = side_gap.max(gap);
                        }
                    }
                    Ok((size, side_gap))
                };
            let (left_size, left_gap) = measure_side(&left_slots, work)?;
            let (right_size, right_gap) = measure_side(&right_slots, work)?;
            let height = boundary_size.height;
            let width = if left_slots.is_empty() {
                0.0
            } else {
                left_size.width + left_gap
            } + boundary_size.width
                + if right_slots.is_empty() {
                    0.0
                } else {
                    right_gap + right_size.width
                };
            let target = aspect_target(self.options);
            let fits_compact = width <= height * (target * 1.35)
                && width / stacked.width <= 0.95 * (stacked.height / height)
                && height >= 1.8 * (total_card_height / cards.len() as f64);
            if left_size.height <= height && right_size.height <= height && fits_compact {
                let boundary_x = if left_slots.is_empty() {
                    0.0
                } else {
                    left_size.width + left_gap
                };
                let mut stacked_length = 0.0;
                let mut flank_length = 0.0;
                let mut tops = [0.0; 2];
                for ((slots, size, center_x), top) in [
                    (&left_slots, left_size, left_size.width / 2.0),
                    (
                        &right_slots,
                        right_size,
                        boundary_x + boundary_size.width + right_gap + right_size.width / 2.0,
                    ),
                ]
                .into_iter()
                .zip(&mut tops)
                {
                    let slack = (height - size.height).max(0.0);
                    let (mut delta_sum, mut matched, mut y) = (0.0, 0, 0.0);
                    for &slot in slots {
                        work.visit(1)?;
                        let item = cards[slot];
                        let r = rect(self.drawing, item);
                        if let Some([_, target_y]) = targets[slot].center() {
                            delta_sum += target_y - (y + self.anchor(item, r.height));
                            matched += 1;
                        }
                        y += r.height + self.gap.height;
                    }
                    let inset = (slack / 2.0).min(self.insets.lane);
                    *top = if matched > 0 && delta_sum.is_finite() {
                        (delta_sum / matched as f64).clamp(inset, slack - inset)
                    } else {
                        slack / 2.0
                    };
                    let mut y = *top;
                    for &slot in slots {
                        work.visit(1)?;
                        let item = cards[slot];
                        let r = rect(self.drawing, item);
                        let anchor = self.anchor(item, r.height);
                        if let Some([tx, ty]) = targets[slot].center() {
                            let count = targets[slot].count as f64;
                            stacked_length += count
                                * ((r.center().x - tx).abs() + (r.y + anchor - ty - offset).abs());
                            flank_length += count
                                * ((center_x - tx - boundary_x).abs() + (y + anchor - ty).abs());
                        }
                        y += r.height + self.gap.height;
                    }
                }
                if flank_length <= stacked_length * 1.1 {
                    let place_side = |this: &mut Self,
                                      slots: &[usize],
                                      x_origin: f64,
                                      top: f64,
                                      work: &mut Work<'_>|
                     -> LayoutResult<(Size, Vec<f64>)> {
                        work.charge(slots.len())?;
                        let mut side_items = reserved(slots.len())?;
                        for &slot in slots {
                            work.visit(1)?;
                            side_items.push(cards[slot]);
                        }
                        let (column, [_, mut rows]) = this.cells(
                            &side_items,
                            &[],
                            available,
                            CardGridOptions::with_column_limits(Some(1), None),
                            work,
                        )?;
                        for &item in &side_items {
                            work.visit(1)?;
                            let slot_rect = item_rect_mut(this.drawing, item);
                            slot_rect.x += x_origin;
                            slot_rect.y += top;
                        }
                        let inner_rows = rows.len().saturating_sub(1);
                        for track in &mut rows[1..inner_rows] {
                            work.visit(1)?;
                            *track += top;
                        }
                        Ok((column, rows))
                    };

                    work.charge(4)?;
                    let mut columns = reserved(4)?;
                    columns.push(0.0);
                    let mut rows = Vec::new();
                    push(&mut rows, 0.0)?;
                    let mut cursor_x = 0.0;
                    let mut final_height = height;
                    if !left_slots.is_empty() {
                        let (col, left_rows) = place_side(self, &left_slots, 0.0, tops[0], work)?;
                        final_height = final_height.max(col.height);
                        columns.push(col.width + left_gap / 2.0);
                        cursor_x = col.width + left_gap;
                        for &t in &left_rows[1..left_rows.len().saturating_sub(1)] {
                            push(&mut rows, t)?;
                        }
                    }
                    item_rect_mut(self.drawing, boundary_item).x += cursor_x;
                    cursor_x += boundary_size.width;
                    if !right_slots.is_empty() {
                        columns.push(cursor_x + right_gap / 2.0);
                        let (col, right_rows) =
                            place_side(self, &right_slots, cursor_x + right_gap, tops[1], work)?;
                        final_height = final_height.max(col.height);
                        for &t in &right_rows[1..right_rows.len().saturating_sub(1)] {
                            push(&mut rows, t)?;
                        }
                    }
                    columns.push(0.0);
                    if rows.len() > 2 {
                        work.charge_sort(rows.len() - 1)?;
                        rows[1..].sort_unstable_by(f64::total_cmp);
                        work.visit(rows.len())?;
                        rows.dedup();
                    }
                    push(&mut rows, 0.0)?;
                    return Ok((
                        Size {
                            width,
                            height: final_height,
                        },
                        [columns, rows],
                    ));
                }
            }
        }
        if align_row && let Some(targets) = &targets {
            stacked.width =
                self.align_stacked_row(cards, boundaries[0], targets, stacked.width, &mut x, work)?;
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

#[allow(clippy::too_many_arguments)]
pub(super) fn place(
    graph: &Graph,
    hierarchy: &Hierarchy,
    projections: &[Projection],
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
    let insets = BoundaryInsets::new(metrics, options);
    let min_gap = metrics.margin();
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
        let pad = insets.padding(graph.groups.get(id));
        available[id] = (outer - pad.left - pad.right).max(0.0);
    }
    {
        let mut placer = Placer {
            graph,
            hierarchy,
            projections,
            drawing: &mut drawing,
            insets,
            gap,
            options,
            scope_proj_start: Vec::new(),
            scope_proj_entries: Vec::new(),
            card_slot: Vec::new(),
        };
        for &id in hierarchy.order.iter().rev() {
            work.visit(1)?;
            let scope = &hierarchy.scopes[id];
            let pad = insets.padding(graph.groups.get(id));
            let (content, tracks) =
                placer.scope_cells(id, scope, &caption_demands[id], available[id], hints, work)?;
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
                    r.width = r.width.max(title.width + pad.left + pad.right);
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
        let spec = graph.groups.get(id);
        let pad = insets.padding(spec);
        let scope = if let Some(group) = drawing.groups.get_mut(id) {
            group.title_center = boundary_title_center(&graph.groups[id], group.rect);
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
        for (tracks, origin, start, length, [before, after]) in [
            (columns, x, scope.x, scope.width, [insets.wall / 2.0; 2]),
            (rows, y, scope.y, scope.height, insets.row_tracks(spec)),
        ] {
            if let [first, interior @ .., last] = tracks.as_mut_slice() {
                *first = start + before;
                *last = start + length - after;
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
