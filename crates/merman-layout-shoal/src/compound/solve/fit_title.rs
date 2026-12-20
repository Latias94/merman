//! Unified group shell sizing, item/border port placement, and title-yield handling.

use super::*;
use crate::compound::GROUP_PORT_OUTSIDE_FACE;
use crate::work::push;
use crate::{GroupSpec, MarkerMetrics, Options, TitlePosition, WidthPolicy};

#[derive(Clone, Copy)]
pub(in crate::compound) struct Slot {
    pub(in crate::compound) wire: usize,
    pub(in crate::compound) end: usize,
    pub(in crate::compound) at: f64,
    pub(in crate::compound) fixed: bool,
}

type Faces = [Vec<Slot>; 4];

pub(super) struct Fit {
    pub(super) size: Size,
    pub(super) offset: Point,
    pub(super) seats: Vec<[Option<Rect>; 3]>,
    pub(super) corridor: [f64; 4],
    pub(super) adaptive_top_title: bool,
    pub(super) protected_title_margin: f64,
    marker_insets: [f64; 4],
    right_room: f64,
    flush_title: bool,
    title_drop: f64,
    vertical_slack: f64,
}

pub(super) struct TitlePlacement {
    pub(super) rect: Rect,
    pub(super) reserve_at: Option<TitlePosition>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum TitleYield {
    Clear,
    NeedsRoom { extra_width: f64, extra_header: f64 },
}

pub(super) fn title_side(pos: TitlePosition) -> Side {
    match pos {
        TitlePosition::BottomLeft | TitlePosition::BottomCenter | TitlePosition::BottomRight => {
            Side::Bottom
        }
        _ => Side::Top,
    }
}

pub(in crate::compound) fn blocks(r: Rect, from: Point, to: Point) -> bool {
    r.width > 0.0
        && r.height > 0.0
        && from.x.min(to.x) < r.x + r.width
        && from.x.max(to.x) > r.x
        && from.y.min(to.y) < r.y + r.height
        && from.y.max(to.y) > r.y
}

fn clear_across(mut at: f64, fixed: &[f64], pitch: f64, work: &mut Work<'_>) -> LayoutResult<f64> {
    work.visit(fixed.len().checked_ilog2().unwrap_or(0) as usize + 1)?;
    if pitch > 0.0 {
        let first = fixed.partition_point(|&o| o <= at - pitch);
        for &o in &fixed[first..] {
            work.visit(1)?;
            if at + pitch <= o {
                break;
            }
            at = finite(o + pitch)?;
        }
    } else if pitch < 0.0 {
        let last = fixed.partition_point(|&o| o < at - pitch);
        for &o in fixed[..last].iter().rev() {
            work.visit(1)?;
            if o <= at + pitch {
                break;
            }
            at = finite(o + pitch)?;
        }
    }
    Ok(at)
}

pub(in crate::compound) fn spread(
    slots: &mut [Slot],
    low: f64,
    high: f64,
    pitch: f64,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    spread_with_minimum(slots, (low, high), pitch, 0.0, work)?;
    Ok(())
}

pub(in crate::compound) fn spread_with_minimum(
    slots: &mut [Slot],
    (low, high): (f64, f64),
    pitch: f64,
    minimum: f64,
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    work.visit(slots.len())?;
    if slots.iter().all(|s| s.fixed) {
        return Ok(true);
    }
    work.charge(slots.len())?;
    let mut order = reserved(slots.len())?;
    order.extend(0..slots.len());
    work.sort(&mut order, |&a, &b| {
        slots[a].at.total_cmp(&slots[b].at).then(a.cmp(&b))
    })?;
    let mut fixed = reserved(slots.len())?;
    fixed.extend(
        order
            .iter()
            .filter(|&&i| slots[i].fixed)
            .map(|&i| slots[i].at),
    );
    order.retain(|&i| !slots[i].fixed);
    let mut ceiling = filled(order.len(), high)?;
    let span = (high - low).max(0.0);
    let pref = if slots.len() > 1 {
        pitch.min(span / (slots.len() - 1) as f64)
    } else {
        pitch
    };
    let cons = pref.min(span / (fixed.len() as f64 * 2.0 + order.len() as f64 + 1.0));
    for pitch in [pref.max(minimum), cons.max(minimum), minimum] {
        let mut upper = high;
        for b in ceiling.iter_mut().rev() {
            work.visit(1)?;
            *b = clear_across(upper, &fixed, -pitch, work)?;
            upper = *b - pitch;
        }
        if ceiling[0] < low {
            continue;
        }
        let (mut lower, mut start) = (low, 0);
        while start < order.len() {
            let want = slots[order[start]].at;
            let mut stop = start + 1;
            while stop < order.len() && slots[order[stop]].at == want {
                work.visit(1)?;
                stop += 1;
            }
            let mid = (stop - start - 1) as f64 / 2.0;
            for i in start..stop {
                work.visit(1)?;
                let wanted = want + ((i - start) as f64 - mid) * pitch;
                let cand = clear_across(wanted.max(lower).min(ceiling[i]), &fixed, pitch, work)?;
                let chosen = cand.min(ceiling[i]).clamp(low, high);
                slots[order[i]].at = chosen;
                lower = chosen + pitch;
            }
            start = stop;
        }
        return Ok(true);
    }
    Ok(false)
}

fn record_width([widest, next]: &mut [f64; 2], width: f64) {
    *next = next.max(width.min(*widest));
    *widest = widest.max(width);
}

fn border_pitch([first, second]: [f64; 2], minimum: f64) -> f64 {
    if first > 0.0 || second > 0.0 {
        minimum.max(first * 0.5 + second * 0.5 + crate::PORT_INK_GAP)
    } else {
        minimum
    }
}

pub(in crate::compound) fn closest_clear_port(
    preferred: f64,
    (low, high): (f64, f64),
    blocked: &[(f64, f64)],
    work: &mut Work<'_>,
) -> LayoutResult<Option<f64>> {
    work.charge(blocked.len())?;
    let mut order = reserved(blocked.len())?;
    order.extend(0..blocked.len());
    work.sort(&mut order, |&a, &b| blocked[a].0.total_cmp(&blocked[b].0))?;
    let mut best = None::<f64>;
    let mut consider = |lo: f64, hi: f64| {
        if lo <= hi {
            let cand = preferred.clamp(lo, hi);
            if best.is_none_or(|b| (preferred - cand).abs() < (preferred - b).abs()) {
                best = Some(cand);
            }
        }
    };
    let mut first = low;
    for i in order {
        work.visit(1)?;
        let (l, r) = blocked[i];
        if l > high {
            break;
        }
        consider(first, l);
        first = first.max(r);
    }
    consider(first, high);
    Ok(best)
}

fn anchor_offset(node: &NodeSpec, rect: Rect, side: Side) -> Option<f64> {
    (side.axis() == Axis::Horizontal)
        .then(|| node.anchor_y.map(|a| a - rect.height / 2.0))
        .flatten()
}

pub(in crate::compound) fn item_span(
    node: &NodeSpec,
    side: Side,
    graph: &Graph,
    options: &Options,
) -> f64 {
    let len = across(side, node.size);
    let measured = if flow_sides(graph.direction).0.axis() == side.axis() {
        node.port_span
    } else {
        node.perpendicular_port_span.or(node.port_span)
    };
    measured
        .unwrap_or(len - 2.0 * options.spacing.corner_clearance)
        .clamp(0.0, len)
}

// Each median stores the furthest end in its subtree. Queries prune both
// disjoint subtrees and the suffix whose starts lie beyond the open interval.
struct WallInterval {
    start: f64,
    end: f64,
    max_end: f64,
    index: usize,
}

impl WallInterval {
    fn prepare(entries: &mut [Self], work: &mut Work<'_>) -> LayoutResult<f64> {
        if entries.is_empty() {
            return Ok(f64::NEG_INFINITY);
        }
        work.visit(1)?;
        let (left, rest) = entries.split_at_mut(entries.len() / 2);
        let (mid, right) = rest.split_first_mut().unwrap();
        mid.max_end = mid
            .end
            .max(Self::prepare(left, work)?)
            .max(Self::prepare(right, work)?);
        Ok(mid.max_end)
    }

    fn collect(
        entries: &[Self],
        lo: f64,
        hi: f64,
        hits: &mut Vec<usize>,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        if entries.is_empty() {
            return Ok(());
        }
        work.visit(1)?;
        let (left, rest) = entries.split_at(entries.len() / 2);
        let (mid, right) = rest.split_first().unwrap();
        if entries[0].start >= hi || mid.max_end <= lo {
            return Ok(());
        }
        Self::collect(left, lo, hi, hits, work)?;
        if mid.start < hi {
            if mid.end > lo {
                hits.push(mid.index);
            }
            Self::collect(right, lo, hi, hits, work)?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct WallIndex {
    walls: Vec<Rect>,
    axes: [Option<Vec<WallInterval>>; 2],
    scans: [usize; 2],
    hits: Vec<usize>,
}

impl WallIndex {
    fn new(walls: Vec<Rect>) -> Self {
        Self {
            walls,
            ..Self::default()
        }
    }

    // Marker clearance consumes every overlap in original wall order.
    fn scan(
        &mut self,
        vertical: bool,
        a: f64,
        b: f64,
        work: &mut Work<'_>,
        mut visit: impl FnMut(Rect) -> LayoutResult<()>,
    ) -> LayoutResult<()> {
        let (lo, hi) = (a.min(b), a.max(b));
        let interval = |r: Rect| {
            if vertical {
                (r.y, r.y + r.height)
            } else {
                (r.x, r.x + r.width)
            }
        };
        // A level with just one or two external wires rarely recovers a sort.
        // Amortize each axis independently over the queries that actually use it.
        let axis_index = usize::from(vertical);
        self.scans[axis_index] += 1;
        if self.walls.len() < 32 || self.scans[axis_index] <= 4 {
            for &wall in &self.walls {
                work.visit(1)?;
                let (start, end) = interval(wall);
                if wall.width > 0.0 && wall.height > 0.0 && start < hi && end > lo {
                    visit(wall)?;
                }
            }
            return Ok(());
        }
        let axis = &mut self.axes[axis_index];
        if axis.is_none() {
            work.charge(self.walls.len())?;
            let mut entries = reserved(self.walls.len())?;
            for (index, &wall) in self.walls.iter().enumerate() {
                if index.is_multiple_of(512) {
                    work.check()?;
                }
                if wall.width > 0.0 && wall.height > 0.0 {
                    let (start, end) = interval(wall);
                    entries.push(WallInterval {
                        start,
                        end,
                        max_end: end,
                        index,
                    });
                }
            }
            work.charge_sort(entries.len())?;
            entries
                .sort_unstable_by(|x, y| x.start.total_cmp(&y.start).then(x.index.cmp(&y.index)));
            work.check()?;
            WallInterval::prepare(&mut entries, work)?;
            work.finish()?;
            *axis = Some(entries);
        }
        let entries = axis.as_deref().unwrap();
        work.check()?;
        crate::scratch::clear_reserve(&mut self.hits, entries.len())?;
        WallInterval::collect(entries, lo, hi, &mut self.hits, work)?;
        work.charge_sort(self.hits.len())?;
        self.hits.sort_unstable();
        work.check()?;
        for &index in &self.hits {
            work.visit(1)?;
            visit(self.walls[index])?;
        }
        Ok(())
    }
}

fn marker_clear_port(
    (port, marker, bounds): (Contact, MarkerMetrics, (f64, f64)),
    (neighbors, preserve, pitch): (&[Slot], bool, f64),
    (walls, base_clear): (&mut WallIndex, f64),
    blocked: &mut Vec<(f64, f64)>,
    work: &mut Work<'_>,
) -> LayoutResult<Option<f64>> {
    let pref = cross(port.side, port.at);
    let start = along(port.side, port.at);
    for clear in [base_clear, 0.0] {
        blocked.clear();
        let end = along(
            port.side,
            towards(port.at, port.side, finite(marker.length + clear)?),
        );
        let half = marker.width / 2.0 + clear;
        walls.scan(port.side.axis() == Axis::Vertical, start, end, work, |w| {
            let near = Point { x: w.x, y: w.y };
            let far = Point {
                x: w.x + w.width,
                y: w.y + w.height,
            };
            push(
                blocked,
                (cross(port.side, near) - half, cross(port.side, far) + half),
            )
        })?;
        let ok = |b: &[(f64, f64)], work: &mut Work<'_>| -> LayoutResult<bool> {
            work.visit(b.len())?;
            Ok(bounds.0 <= pref
                && pref <= bounds.1
                && b.iter().all(|&(l, h)| pref <= l || pref >= h))
        };
        if preserve && ok(blocked, work)? {
            return Ok(Some(pref));
        }
        for n in neighbors {
            work.visit(1)?;
            let sep = if preserve {
                (n.at - pref).abs().min(pitch)
            } else {
                pitch
            };
            if sep > 0.0 {
                push(blocked, (n.at - sep, n.at + sep))?;
            }
        }
        if !preserve && ok(blocked, work)? {
            return Ok(Some(pref));
        }
        if let Some(at) = closest_clear_port(pref, bounds, blocked, work)? {
            return Ok(Some(at));
        }
        if clear == 0.0 {
            break;
        }
    }
    Ok(None)
}

pub(in crate::compound) fn items(
    wires: &mut [Wire],
    graph: &Graph,
    rects: &[Rect],
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let nodes = &graph.nodes;
    work.charge(wires.len())?;
    let custom = wires.iter().any(|w| !w.flat() || w.uses_caption_band());
    let mut faces = if custom {
        work.charge(rects.len())?;
        filled::<Faces>(rects.len(), Default::default())?
    } else {
        Vec::new()
    };
    for (wi, wire) in wires.iter_mut().enumerate() {
        for end in 0..2 {
            work.visit(1)?;
            let End::Item { slot, hint, child } = wire.ends[end] else {
                continue;
            };
            let rect = rects[slot];
            let old = wire.route.as_ref().map(|r| {
                let (k, side) = if end == 0 {
                    (r.points.first(), r.ports.0)
                } else {
                    (r.points.last(), r.ports.1)
                };
                Contact {
                    at: point(*k.expect("flat contact")),
                    side,
                }
            });
            let mut fixed = true;
            let contact = if let Some(child) = child {
                Contact {
                    at: translated(
                        child.at,
                        Point {
                            x: rect.x,
                            y: rect.y,
                        },
                    ),
                    ..child
                }
            } else if let Some(old) = old
                && !wire.uses_caption_band()
            {
                old
            } else {
                let side = named(hint).unwrap_or_else(|| match wire.ends[1 - end] {
                    End::Lane { side, inward, .. } if inward => side,
                    End::Lane { side, .. } => routes::opposite(side),
                    End::Border { side, .. } => side,
                    End::Item { .. } => unreachable!("special leg has a boundary"),
                });
                let offset = match hint {
                    PortSideHint::FixedOffset { offset, .. } => {
                        let len = across(
                            side,
                            Size {
                                width: rect.width,
                                height: rect.height,
                            },
                        );
                        if !offset.is_finite() || offset.abs() > len / 2.0 {
                            return Err(LayoutError::InvalidInput("port offset outside face"));
                        }
                        Some(offset)
                    }
                    _ => anchor_offset(&nodes[slot], rect, side),
                };
                fixed = offset.is_some();
                let at = face(
                    rect,
                    side,
                    finite(cross(side, rect.center()) + offset.unwrap_or(0.0))?,
                );
                finite(at.x)?;
                finite(at.y)?;
                Contact { at, side }
            };
            wire.contacts[end] = Some(contact);
            if custom {
                push(
                    &mut faces[slot][contact.side as usize],
                    Slot {
                        wire: wi,
                        end,
                        at: cross(contact.side, contact.at),
                        fixed,
                    },
                )?;
            }
        }
    }
    let (mut walls, mut blocked, mut obstructed) = (None::<WallIndex>, Vec::new(), Vec::new());
    for (slot, faces) in faces.iter_mut().enumerate() {
        let rect = rects[slot];
        for (slots, side) in faces.iter_mut().zip(SIDES) {
            work.visit(slots.len() + 1)?;
            if slots.is_empty() {
                continue;
            }
            let half = item_span(&nodes[slot], side, graph, options) / 2.0;
            let c = cross(side, rect.center());
            let bounds = (c - half, c + half);
            let pitch = slots
                .iter()
                .map(|end| wires[end.wire].spec.port_widths()[end.end])
                .fold(options.spacing.port_pitch, f64::max);
            spread(slots, bounds.0, bounds.1, pitch, work)?;
            for i in 0..slots.len() {
                let e = slots[i];
                let w = &wires[e.wire];
                let marker = MarkerMetrics {
                    width: w.spec.port_widths()[e.end],
                    length: w.spec.marker_runways()[e.end],
                };
                let auto = matches!(
                    w.ends[e.end],
                    End::Item {
                        hint: PortSideHint::Auto,
                        child: None,
                        ..
                    }
                ) && (!w.flat() || w.uses_caption_band());
                if marker.length == 0.0 || (e.fixed && !auto) {
                    continue;
                }
                let ws = match &mut walls {
                    Some(index) => index,
                    slot_w @ None => {
                        slot_w.insert(WallIndex::new(routes::item_boxes(rects, wires, work)?))
                    }
                };
                let b = if e.fixed { (e.at, e.at) } else { bounds };
                if let Some(at) = marker_clear_port(
                    (
                        Contact {
                            at: face(rect, side, e.at),
                            side,
                        },
                        marker,
                        b,
                    ),
                    (slots, true, pitch),
                    (ws, options.spacing.edge),
                    &mut blocked,
                    work,
                )? {
                    slots[i].at = at;
                } else if auto {
                    push(&mut obstructed, (slot, side, e))?;
                }
            }
            for e in slots.iter().filter(|s| !s.fixed) {
                wires[e.wire].contacts[e.end] = Some(Contact {
                    at: face(rect, side, e.at),
                    side,
                });
            }
        }
    }
    if let Some(ws) = walls.as_mut() {
        for (slot, pref, e) in obstructed {
            work.visit(1)?;
            let wire = &mut wires[e.wire];
            let marker = MarkerMetrics {
                width: wire.spec.port_widths()[e.end],
                length: wire.spec.marker_runways()[e.end],
            };
            let (rect, node, faces) = (rects[slot], &nodes[slot], &mut faces[slot]);
            'select: for p in [options.spacing.port_pitch.max(marker.width), 0.0] {
                for turn in [1, 3, 2] {
                    work.visit(1)?;
                    let side = SIDES[(pref as usize + turn) % 4];
                    let c = cross(side, rect.center());
                    let (at, bounds) = if let Some(off) = anchor_offset(node, rect, side) {
                        let at = finite(c + off)?;
                        (at, (at, at))
                    } else {
                        let half = item_span(node, side, graph, options) / 2.0;
                        (c, (c - half, c + half))
                    };
                    if let Some(at) = marker_clear_port(
                        (
                            Contact {
                                at: face(rect, side, at),
                                side,
                            },
                            marker,
                            bounds,
                        ),
                        (&faces[side as usize], false, p),
                        (ws, options.spacing.edge),
                        &mut blocked,
                        work,
                    )? {
                        let old = &mut faces[pref as usize];
                        work.visit(old.len())?;
                        old.retain(|s| s.wire != e.wire || s.end != e.end);
                        push(&mut faces[side as usize], Slot { at, ..e })?;
                        wire.contacts[e.end] = Some(Contact {
                            at: face(rect, side, at),
                            side,
                        });
                        break 'select;
                    }
                }
                if p == 0.0 {
                    break;
                }
            }
        }
    }
    Ok(())
}

impl Fit {
    pub(super) fn new(
        group: Option<&GroupSpec>,
        content: Size,
        nodes: &[Rect],
        wires: &[Wire],
        protected_title_margin: f64,
        options: &Options,
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        let group = group.copied().unwrap_or_default();
        let pad = group.padding;
        let mut inset = [pad.top, pad.right, pad.bottom, pad.left];
        let title = group.title.unwrap_or_default();
        let t_side = title_side(group.title_position) as usize;
        let flush_title = options.group_policy.flush_top_left_titles
            && group.title_position == TitlePosition::TopLeft;
        let adaptive_top_title = group.title_position == TitlePosition::TopAuto
            && options.group_policy.adaptive_title_clearance;
        inset[t_side] = inset[t_side].max(title.height);
        let slack = inset[t_side] - title.height;
        let mut before_title = if flush_title { 0.0 } else { slack / 2.0 };
        let mut after_title = slack - before_title;
        let body = Rect {
            width: content.width,
            height: content.height,
            ..Default::default()
        };
        let sp = options.spacing;
        let label_gap = sp.end_label_across.max(sp.port_pitch / 2.0);
        let walls = if wires.iter().any(|w| !w.flat() || w.uses_caption_band()) {
            routes::item_boxes(nodes, wires, work)?
        } else {
            Vec::new()
        };
        let (mut corridor, mut rightmost, mut counts) = ([0.0_f64; 4], [0.0_f64; 4], [0usize; 4]);
        let (mut movable_at_title, mut title_trunk) = (0usize, 0.0);
        let title_margin = TITLE_CLEAR.max(protected_title_margin);
        let has_title = title.width > 0.0 && title.height > 0.0;
        let mut title_clear = title_margin;
        let fit_width = matches!(options.width_policy, WidthPolicy::FitWidth(_));
        let (mut marker_insets, mut fixed_offsets, mut fixed_reach) =
            ([0.0_f64; 4], [0.0_f64; 4], [0.0_f64; 4]);
        let mut port_widths = [[0.0_f64; 2]; 4];
        let mut movable_half_ink = [0.0_f64; 4];
        let mut movable = [0usize; 4];
        let mut fixed_range = [[f64::INFINITY, f64::NEG_INFINITY]; 4];
        for wire in wires {
            work.visit(1)?;
            let Some((end, _, side)) = wire.border() else {
                continue;
            };
            let idx = side as usize;
            counts[idx] += 1;
            let inner = wire.contacts[1 - end].expect("inner contact");
            let End::Border { flat, hint, .. } = wire.ends[end] else {
                unreachable!()
            };
            let manual_inner = flat.is_none() || wire.uses_caption_band();
            let pref = flat.map_or(inner.at, |n| nodes[n.0 as usize].center());
            rightmost[idx] = rightmost[idx]
                .max(cross(side, inner.at))
                .max(cross(side, pref));
            let markers = [wire.spec.start_marker, wire.spec.end_marker];
            let widths = wire.spec.port_widths();
            let runways = wire.spec.marker_runways();
            let leads = [0, 1].map(|end| runways[end].max(markers[end].length + sp.edge));
            record_width(&mut port_widths[idx], widths[end]);
            if let PortSideHint::FixedOffset { offset, .. } = hint {
                fixed_range[idx][0] = fixed_range[idx][0].min(offset);
                fixed_range[idx][1] = fixed_range[idx][1].max(offset);
            } else {
                movable[idx] += 1;
                movable_half_ink[idx] = movable_half_ink[idx].max(widths[end] * 0.5);
            }
            if fit_width {
                let offset = match hint {
                    PortSideHint::FixedOffset { offset, .. } => {
                        fixed_offsets[idx] = fixed_offsets[idx].max(offset.abs());
                        Some(offset.abs())
                    }
                    _ => None,
                };
                if markers[end].length > 0.0 && markers[end].width > 0.0 {
                    let half = markers[end].width / 2.0;
                    if let Some(off) = offset {
                        fixed_reach[idx] = fixed_reach[idx].max(off + half);
                    } else {
                        marker_insets[idx] = marker_insets[idx].max(half);
                    }
                }
            }
            if idx == t_side && has_title {
                let movable = !matches!(hint, PortSideHint::FixedOffset { .. });
                let protect = movable && protected_title_margin > 0.0;
                if movable && (!adaptive_top_title || protect) {
                    movable_at_title += 1;
                    title_trunk = cross(side, pref);
                    title_clear = title_clear.max(wire.title_clearance(end, title_margin));
                }
                let gap = sp.edge.max(title_margin);
                if !flush_title && (!adaptive_top_title || protect || markers[end].length > 0.0) {
                    before_title = before_title.max(runways[end].max(markers[end].length + gap));
                }
                let preserve_shaft = manual_inner && inner.side == side;
                if preserve_shaft {
                    after_title =
                        after_title.max(runways[1 - end].max(markers[1 - end].length + gap));
                } else if !adaptive_top_title || protect {
                    after_title = after_title.max(gap);
                }
            }
            inset[idx] = inset[idx].max(leads[end]);
            if !matches!(hint, PortSideHint::FixedOffset { .. }) {
                let at = cross(side, pref);
                let [near, far] = adj_sides(side);
                inset[near as usize] = inset[near as usize].max(sp.corner_clearance - at);
                inset[far as usize] =
                    inset[far as usize].max(sp.corner_clearance - (across(side, content) - at));
            }
            if manual_inner {
                if widths[1 - end] > 0.0 {
                    let r = widths[1 - end] / 2.0 + sp.edge;
                    let at = cross(inner.side, inner.at);
                    let [near, far] = adj_sides(inner.side);
                    inset[near as usize] = inset[near as usize].max(r - at);
                    inset[far as usize] =
                        inset[far as usize].max(r - (across(inner.side, content) - at));
                }
                let to_edge = match inner.side {
                    Side::Top => inner.at.y,
                    Side::Bottom => content.height - inner.at.y,
                    Side::Left => inner.at.x,
                    Side::Right => content.width - inner.at.x,
                };
                let needed = leads[1 - end] - to_edge;
                inset[inner.side as usize] = inset[inner.side as usize].max(needed);
                if inner.side as usize == t_side && has_title {
                    after_title = after_title.max(needed);
                }
                inset[idx] = inset[idx].max(leads[0] + leads[1]);
                let mut blocked = inner.side != side;
                if !blocked {
                    let projected = face(body, side, cross(side, inner.at));
                    for &wall in &walls {
                        work.visit(1)?;
                        if blocks(wall, inner.at, projected) {
                            blocked = true;
                            break;
                        }
                    }
                }
                if blocked {
                    let lane = sp.edge.max(sp.min_port_pitch / 2.0).max(if has_title {
                        title_margin
                    } else {
                        0.0
                    });
                    corridor[idx] = lane;
                    inset[idx] =
                        inset[idx].max((2.0 * lane + markers[end].length).max(lane + runways[end]));
                    for s in adj_sides(side) {
                        inset[s as usize] = inset[s as usize].max(2.0 * lane);
                    }
                }
            }
        }
        inset[t_side] = inset[t_side].max(finite(before_title + title.height + after_title)?);
        let (mut core, mut bands) = (content, [0.0; 4]);
        let mut seats = filled(wires.len(), [None; 3])?;
        for (wi, wire) in wires.iter().enumerate() {
            work.visit(1)?;
            let Some((_, _, side)) = wire.border() else {
                continue;
            };
            let fi = side as usize;
            for (lbl, size) in [
                wire.spec.label,
                wire.spec.start_label.filter(|_| wire.manual_end_label(0)),
                wire.spec.end_label.filter(|_| wire.manual_end_label(1)),
            ]
            .into_iter()
            .enumerate()
            {
                let Some(size) = size else { continue };
                let al = bands[fi] + sp.loop_gap + depth(side, size) / 2.0;
                bands[fi] = finite(al + depth(side, size) / 2.0)?;
                let far = finite(rightmost[fi] + label_gap + across(side, size))?;
                let cr = far - across(side, size) / 2.0;
                let local = if side.axis() == Axis::Vertical {
                    core.width = core.width.max(far);
                    Point { x: cr, y: al }
                } else {
                    core.height = core.height.max(far);
                    Point { x: al, y: cr }
                };
                seats[wi][lbl] = Some(centered(local, size));
            }
        }
        let room = |s: Side| {
            let i = s as usize;
            inset[i] + bands[i] + if bands[i] > 0.0 { sp.loop_gap } else { 0.0 }
        };
        let needed_w = finite(room(Side::Left) + core.width + room(Side::Right))?;
        let needed_h = finite(room(Side::Top) + core.height + room(Side::Bottom))?;
        let title_width = |in_pad: f64| {
            let left = if flush_title { 0.0 } else { pad.left };
            let padded = left + title.width + pad.right;
            if movable_at_title == 0 {
                return padded;
            }
            let pitch = border_pitch(port_widths[t_side], sp.min_port_pitch);
            let lane = |n: usize| title_clear + in_pad + (n - 1) as f64 * pitch;
            let with_ports = match group.title_position {
                TitlePosition::TopLeft | TitlePosition::BottomLeft => {
                    left + title.width + lane(movable_at_title)
                }
                TitlePosition::TopRight | TitlePosition::BottomRight => {
                    lane(movable_at_title) + title.width + pad.right
                }
                _ => title.width + 2.0 * lane(movable_at_title.div_ceil(2)),
            };
            padded.max(with_ports)
        };
        for side in SIDES {
            let i = side as usize;
            if counts[i] > 1 {
                marker_insets[i] = marker_insets[i].max(movable_half_ink[i]);
            }
        }
        let port_span = |s: Side, in_pad: f64| match counts[s as usize] {
            0 => 0.0,
            n => {
                2.0 * in_pad
                    + (n - 1) as f64 * border_pitch(port_widths[s as usize], sp.min_port_pitch)
            }
        };
        let corner = sp.corner_clearance;
        let multi_inset = |s: Side| {
            if counts[s as usize] > 1 {
                corner.max(marker_insets[s as usize])
            } else {
                corner
            }
        };
        let pinned_span = |side: Side, span: f64| {
            let i = side as usize;
            let [lo, hi] = fixed_range[i];
            if movable[i] == 0
                || port_widths[i][0] == 0.0
                || lo < -span * 0.5
                || hi > span * 0.5
                || lo > hi
            {
                return span;
            }
            // If the authored ports occupy the middle, reserve a run of seats on
            // the roomier side. Moving the frame cannot separate two authored pins.
            let pitch = border_pitch(port_widths[i], sp.min_port_pitch);
            span.max(2.0 * (hi.min(-lo) + movable[i] as f64 * pitch + multi_inset(side)))
        };
        let mut size = Size {
            width: finite(
                needed_w
                    .max(group.min_size.width)
                    .max(title_width(corner))
                    .max(port_span(Side::Top, multi_inset(Side::Top)))
                    .max(port_span(Side::Bottom, multi_inset(Side::Bottom))),
            )?,
            height: finite(
                needed_h
                    .max(group.min_size.height)
                    .max(port_span(Side::Left, multi_inset(Side::Left)))
                    .max(port_span(Side::Right, multi_inset(Side::Right))),
            )?,
        };
        if fit_width && (marker_insets != [0.0; 4] || fixed_reach != [0.0; 4]) {
            for s in SIDES {
                work.visit(1)?;
                if fixed_offsets[s as usize] > across(s, size) / 2.0 {
                    return Err(GROUP_PORT_OUTSIDE_FACE);
                }
            }
            let m_span = |s: Side| {
                port_span(s, corner.max(marker_insets[s as usize]))
                    .max(2.0 * fixed_reach[s as usize])
            };
            size.width = finite(
                size.width
                    .max(m_span(Side::Top))
                    .max(m_span(Side::Bottom))
                    .max(title_width(corner.max(marker_insets[t_side]))),
            )?;
            size.height = finite(size.height.max(m_span(Side::Left)).max(m_span(Side::Right)))?;
        }
        for side in [Side::Top, Side::Bottom] {
            size.width = finite(pinned_span(side, size.width))?;
        }
        for side in [Side::Left, Side::Right] {
            size.height = finite(pinned_span(side, size.height))?;
        }
        let mut offset = Point {
            x: finite(room(Side::Left) + (size.width - needed_w) / 2.0)?,
            y: finite(room(Side::Top) + (size.height - needed_h) / 2.0)?,
        };
        if counts[t_side] == 1 && movable_at_title == 1 && !flush_title {
            match group.title_position {
                TitlePosition::TopLeft | TitlePosition::BottomLeft => {
                    let clear_edge = (pad.left + title.width + title_clear).next_up();
                    let last = room(Side::Left) + (size.width - needed_w);
                    offset.x = finite(offset.x.max(clear_edge - title_trunk))?;
                    size.width = finite(size.width + (offset.x - last).max(0.0))?;
                }
                TitlePosition::TopRight | TitlePosition::BottomRight => {
                    let half = title.width / 2.0;
                    let ins = [pad.right, half, half, title_clear];
                    let clear_edge = ins.iter().fold(size.width, |e, i| e - i);
                    let ulp = size.width - size.width.next_down();
                    offset.x = finite(
                        offset
                            .x
                            .min(clear_edge - title_trunk - ulp)
                            .max(room(Side::Left)),
                    )?;
                    let trunk = title_trunk + offset.x;
                    if trunk >= clear_edge {
                        size.width = finite(
                            ins.iter()
                                .rev()
                                .fold(trunk.next_up(), |w, i| (w + i).next_up()),
                        )?;
                    }
                }
                _ => {}
            }
        }
        for (wire, boxes) in wires.iter().zip(&mut seats) {
            work.visit(1)?;
            let Some((_, _, side)) = wire.border() else {
                continue;
            };
            let (dx, dy) = match side {
                Side::Top => (offset.x, offset.y - bands[0] - sp.loop_gap),
                Side::Bottom => (offset.x, offset.y + core.height),
                Side::Left => (offset.x - bands[3] - sp.loop_gap, offset.y),
                Side::Right => (offset.x + core.width, offset.y),
            };
            for r in boxes.iter_mut().flatten() {
                r.x += dx;
                r.y += dy;
            }
        }
        Ok(Self {
            size,
            offset,
            seats,
            corridor,
            adaptive_top_title,
            protected_title_margin,
            marker_insets,
            right_room: room(Side::Right),
            flush_title,
            title_drop: before_title + title.height / 2.0,
            vertical_slack: (size.height - needed_h) / 2.0,
        })
    }

    pub(super) fn title_margin(&self) -> f64 {
        self.protected_title_margin.max(TITLE_CLEAR)
    }

    pub(super) fn border_inset(&self, side: Side, corner: f64) -> f64 {
        self.marker_insets[side as usize]
            .max(corner)
            .min(across(side, self.size) / 2.0)
    }

    fn widen(&mut self, extra: f64, work: &mut Work<'_>) -> LayoutResult<()> {
        if extra <= 0.0 {
            return Ok(());
        }
        self.size.width = finite(self.size.width + extra)?;
        let shift = extra * 0.5;
        self.offset.x = finite(self.offset.x + shift)?;
        for boxes in &mut self.seats {
            work.visit(1)?;
            for r in boxes.iter_mut().flatten() {
                r.x += shift;
            }
        }
        Ok(())
    }

    fn reserve_title_room(
        &mut self,
        side: Side,
        extra: f64,
        push_title: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        if extra <= 0.0 {
            return Ok(());
        }
        let borrowed = self.vertical_slack.min(extra);
        self.vertical_slack -= borrowed;
        self.size.height = finite(self.size.height + (extra - borrowed))?;
        if push_title {
            self.title_drop = finite(self.title_drop + extra)?;
        }
        let shift = if side == Side::Top { extra } else { -borrowed };
        self.offset.y = finite(self.offset.y + shift)?;
        for boxes in &mut self.seats {
            work.visit(1)?;
            for r in boxes.iter_mut().flatten() {
                r.y += shift;
            }
        }
        Ok(())
    }

    pub(super) fn title(
        &self,
        group: Option<&GroupSpec>,
        wires: &[Wire],
        ports: &[Point],
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<TitlePlacement>> {
        let Some((group, title)) = group.and_then(|g| Some((g, g.title?))) else {
            return Ok(None);
        };
        let side = title_side(group.title_position);
        let pad = group.padding;
        let left = pad.left + title.width / 2.0;
        let right = (self.size.width - pad.right - title.width / 2.0).max(left);
        let center = (self.size.width / 2.0).clamp(left, right);
        let y = if side == Side::Top {
            self.title_drop
        } else {
            self.size.height - self.title_drop
        };
        let mut reserve_at = None;
        let x = match group.title_position {
            TitlePosition::TopLeft if self.flush_title => title.width / 2.0,
            TitlePosition::TopLeft | TitlePosition::BottomLeft => left,
            TitlePosition::TopRight | TitlePosition::BottomRight => right,
            TitlePosition::TopAuto if self.adaptive_top_title && ports.is_empty() => left,
            TitlePosition::TopAuto
                if self.adaptive_top_title && title.width > 0.0 && title.height > 0.0 =>
            {
                let cands = [
                    (left, TitlePosition::TopLeft),
                    (right, TitlePosition::TopRight),
                    (center, TitlePosition::TopCenter),
                ];
                let mut scores = [(0usize, 0usize, 0usize, 0.0_f64); 3];
                for w in wires {
                    work.visit(1)?;
                    let Some((end, slot, ps)) = w.border() else {
                        continue;
                    };
                    let m = w.title_clearance(end, self.title_margin());
                    if ps.axis() == Axis::Horizontal {
                        let outer = ports[slot];
                        let runway = Point {
                            x: w.contacts[1 - end].expect("inner").at.x + self.offset.x,
                            ..outer
                        };
                        let padded = Size {
                            width: finite(title.width + 2.0 * m)?,
                            height: finite(title.height + 2.0 * m)?,
                        };
                        for ((cx, _), (_, lat, _, _)) in cands.into_iter().zip(&mut scores) {
                            *lat += usize::from(blocks(
                                centered(Point { x: cx, y }, padded),
                                outer,
                                runway,
                            ));
                        }
                    } else if ps == Side::Top {
                        let fixed = matches!(
                            w.ends[end],
                            End::Border {
                                hint: PortSideHint::FixedOffset { .. },
                                ..
                            }
                        );
                        let clear = title.width / 2.0 + m;
                        for ((cx, _), (fh, _, mh, sh)) in cands.into_iter().zip(&mut scores) {
                            let short = clear - (ports[slot].x - cx).abs();
                            if short > 0.0 {
                                *if fixed { fh } else { mh } += 1;
                                *sh = finite(*sh + short)?;
                            }
                        }
                    }
                }
                let ((x, pos), (_, _, m_hits, _)) = cands
                    .into_iter()
                    .zip(scores)
                    .min_by(|(_, a), (_, b)| {
                        a.0.cmp(&b.0)
                            .then(a.1.cmp(&b.1))
                            .then(a.2.cmp(&b.2))
                            .then_with(|| a.3.total_cmp(&b.3))
                    })
                    .unwrap();
                if m_hits > 0 {
                    let mut blocked = Vec::new();
                    let cand_r = centered(Point { x, y }, title);
                    for w in wires {
                        work.visit(1)?;
                        let Some((end, slot, ps)) = w.border() else {
                            continue;
                        };
                        let (outer, m) = (ports[slot], w.title_clearance(end, self.title_margin()));
                        let interval = match ps {
                            Side::Top => (outer.x, outer.x),
                            Side::Left | Side::Right
                                if outer.y > cand_r.y - m
                                    && outer.y < cand_r.y + cand_r.height + m =>
                            {
                                let ix = w.contacts[1 - end].expect("inner").at.x + self.offset.x;
                                (outer.x.min(ix), outer.x.max(ix))
                            }
                            _ => continue,
                        };
                        let reach = title.width / 2.0 + m;
                        push(
                            &mut blocked,
                            (
                                (interval.0 - reach).next_down(),
                                (interval.1 + reach).next_up(),
                            ),
                        )?;
                    }
                    if let Some(cx) = closest_clear_port(x, (left, right), &blocked, work)? {
                        return Ok(Some(TitlePlacement {
                            rect: centered(Point { x: cx, y }, title),
                            reserve_at: None,
                        }));
                    }
                    if self.protected_title_margin == 0.0 {
                        reserve_at = Some(pos);
                    }
                }
                x
            }
            _ => center,
        };
        Ok(Some(TitlePlacement {
            rect: centered(Point { x, y }, title),
            reserve_at,
        }))
    }
}

/// First-class boundary dummy ports stay at their flat `StartPort`/`EndPort` coordinates when
/// already inside `[inset, length - inset]` and separated by `min_port_pitch`.
pub(super) fn border(
    wires: &[Wire],
    nodes: &[Rect],
    fit: &Fit,
    count: usize,
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Point>> {
    work.charge(count)?;
    let mut result = filled(count, Point::default())?;
    let mut faces: Faces = Default::default();
    let mut widths = [[0.0_f64; 2]; 4];
    for wire in wires {
        work.visit(1)?;
        let Some((end, slot, side)) = wire.border() else {
            continue;
        };
        let End::Border { flat, hint, .. } = wire.ends[end] else {
            unreachable!()
        };
        record_width(&mut widths[side as usize], wire.spec.port_widths()[end]);
        let (at, fixed) = if let PortSideHint::FixedOffset { offset, .. } = hint {
            let half = across(side, fit.size) / 2.0;
            if offset.abs() > half {
                return Err(GROUP_PORT_OUTSIDE_FACE);
            }
            (half + offset, true)
        } else {
            let nat = flat.map_or_else(
                || wire.contacts[1 - end].expect("inner").at,
                |n| nodes[n.0 as usize].center(),
            );
            (cross(side, translated(nat, fit.offset)), false)
        };
        push(
            &mut faces[side as usize],
            Slot {
                wire: slot,
                end,
                at,
                fixed,
            },
        )?;
    }
    let rect = Rect {
        width: fit.size.width,
        height: fit.size.height,
        ..Rect::default()
    };
    for ((slots, side), width) in faces.iter_mut().zip(SIDES).zip(widths) {
        if slots.is_empty() {
            continue;
        }
        let inset = fit.border_inset(side, options.spacing.corner_clearance);
        let (lo, hi) = (inset, across(side, fit.size) - inset);
        let pitch = border_pitch(width, options.spacing.min_port_pitch);
        work.charge(slots.len())?;
        let mut order = reserved(slots.len())?;
        order.extend(0..slots.len());
        work.sort(&mut order, |&a, &b| {
            slots[a].at.total_cmp(&slots[b].at).then(a.cmp(&b))
        })?;
        let valid = slots.iter().all(|s| s.fixed || (lo <= s.at && s.at <= hi))
            && order.windows(2).all(|w| {
                let (a, b) = (slots[w[0]], slots[w[1]]);
                (a.fixed && b.fixed) || b.at - a.at >= pitch
            });
        if !valid {
            let minimum = if width[0] > 0.0 { pitch } else { 0.0 };
            if !spread_with_minimum(slots, (lo, hi), pitch, minimum, work)? {
                return Err(LayoutError::Unroutable(
                    "group face has no separated marker ports",
                ));
            }
        }
        for s in slots {
            result[s.wire] = face(rect, side, s.at);
        }
    }
    Ok(result)
}

pub(super) fn beside_title(
    wires: &[Wire],
    ports: &mut [Point],
    title: Rect,
    position: TitlePosition,
    fit: &Fit,
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<TitleYield> {
    if title.width == 0.0 || title.height == 0.0 {
        return Ok(TitleYield::Clear);
    }
    let side = title_side(position);
    let (mut slots, mut fixed, mut obstructed) = (Vec::new(), Vec::new(), false);
    let margin = fit.title_margin();
    let (mut clearance, mut max_marker, mut widths) = (margin, 0.0_f64, [0.0_f64; 2]);
    for w in wires {
        work.visit(1)?;
        let Some((end, slot, ps)) = w.border() else {
            continue;
        };
        if ps != side {
            continue;
        }
        let End::Border { hint, .. } = w.ends[end] else {
            unreachable!()
        };
        let pinned = matches!(hint, PortSideHint::FixedOffset { .. });
        let at = ports[slot].x;
        record_width(&mut widths, w.spec.port_widths()[end]);
        if !pinned {
            let half = w.title_clearance(end, margin);
            clearance = clearance.max(half);
            max_marker = max_marker.max(w.spec.marker_runways()[end]);
            obstructed |= at > title.x - half && at < title.x + title.width + half;
        }
        push(
            if pinned { &mut fixed } else { &mut slots },
            Slot {
                wire: slot,
                end,
                at,
                fixed: pinned,
            },
        )?;
    }
    if !obstructed {
        return Ok(TitleYield::Clear);
    }
    let pitch = border_pitch(widths, options.spacing.min_port_pitch);
    let width = fit.size.width;
    let inset = fit.border_inset(side, options.spacing.corner_clearance);
    let left = (title.x - clearance).min(width - inset);
    let right = (title.x + title.width + clearance).max(inset);
    for list in [&mut slots, &mut fixed] {
        work.charge_sort(list.len())?;
        list.sort_unstable_by(|a, b| a.at.total_cmp(&b.at).then(a.wire.cmp(&b.wire)));
        work.check()?;
    }
    let mut anchors = reserved(fixed.len())?;
    work.visit(fixed.len())?;
    anchors.extend(fixed.iter().map(|s| s.at));
    let cap = |lo: f64, hi: f64, work: &mut Work<'_>| -> LayoutResult<usize> {
        if hi < lo {
            return Ok(0);
        }
        if pitch == 0.0 {
            return Ok(slots.len());
        }
        if anchors.is_empty() {
            return Ok((((hi - lo) / pitch).floor() as usize)
                .saturating_add(1)
                .min(slots.len()));
        }
        let mut at = lo;
        for n in 0..slots.len() {
            at = clear_across(at, &anchors, pitch, work)?;
            if at > hi {
                return Ok(n);
            }
            at += pitch;
        }
        Ok(slots.len())
    };
    let (left_cap, right_cap) = (cap(inset, left, work)?, cap(right, width - inset, work)?);
    if left_cap + right_cap < slots.len() {
        let short = slots.len() - (left_cap + right_cap);
        let step = pitch.max(options.spacing.edge).max(1.0);
        let (lg, rg) = ((inset - left).max(0.0), (right - (width - inset)).max(0.0));
        let ap = fixed.len() as f64 * step;
        let extra_width = match position {
            TitlePosition::TopLeft | TitlePosition::BottomLeft => rg + short as f64 * step + ap,
            TitlePosition::TopRight | TitlePosition::BottomRight => lg + short as f64 * step + ap,
            _ => 2.0 * (lg.max(rg) + short.div_ceil(2) as f64 * step + ap),
        };
        return Ok(TitleYield::NeedsRoom {
            extra_width: finite(extra_width.max(step))?,
            extra_header: finite((max_marker + options.spacing.edge.max(margin)).max(12.0))?,
        });
    }
    let mid = title.center().x;
    let lo_i = slots.partition_point(|s| s.at < mid);
    let hi_i = slots.partition_point(|s| s.at <= mid);
    let split = (lo_i + (hi_i - lo_i).div_ceil(2)).clamp(
        slots.len().saturating_sub(right_cap),
        left_cap.min(slots.len()),
    );
    let (before, after) = slots.split_at(split);
    let count = slots
        .len()
        .checked_add(fixed.len())
        .ok_or(WorkError::ArithmeticOverflow)?;
    work.charge(count)?;
    let mut batch = reserved(count)?;
    for (movable, lo, hi) in [(before, inset, left), (after, right, width - inset)] {
        if lo > hi || movable.is_empty() {
            continue;
        }
        batch.clear();
        work.visit(movable.len() + fixed.len())?;
        batch.extend_from_slice(movable);
        batch.extend(
            fixed
                .iter()
                .copied()
                .filter(|s| lo - pitch < s.at && s.at < hi + pitch),
        );
        let minimum = if widths[0] > 0.0 { pitch } else { 0.0 };
        if !spread_with_minimum(&mut batch, (lo, hi), pitch, minimum, work)? {
            return Err(LayoutError::Unroutable(
                "group title leaves no separated marker ports",
            ));
        }
        for s in &batch[..movable.len()] {
            ports[s.wire].x = s.at;
        }
    }
    Ok(TitleYield::Clear)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn solve_shell(
    mut group: Option<&mut GroupSpec>,
    content: Size,
    nodes: &[Rect],
    wires: &[Wire],
    port_count: usize,
    protected: f64,
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<(Fit, Vec<Point>, Option<Rect>)> {
    let width_cap = match options.width_policy {
        WidthPolicy::Natural => f64::INFINITY,
        WidthPolicy::FitWidth(crate::FitWidthOptions { max_width, .. }) => max_width,
    };
    let place = |fit: &Fit, g: Option<&GroupSpec>, work: &mut Work<'_>| {
        let mut ports = border(wires, nodes, fit, port_count, options, work)?;
        let title = fit.title(g, wires, &ports, work)?;
        let yielded = if !ports.is_empty()
            && (!fit.adaptive_top_title || fit.protected_title_margin > 0.0)
            && let (Some(t), Some(g)) = (&title, g)
        {
            beside_title(
                wires,
                &mut ports,
                t.rect,
                g.title_position,
                fit,
                options,
                work,
            )?
        } else {
            TitleYield::Clear
        };
        Ok::<_, LayoutError>((ports, title, yielded))
    };
    let mut fit = Fit::new(
        group.as_deref(),
        content,
        nodes,
        wires,
        protected,
        options,
        work,
    )?;
    let (mut ports, mut placement, mut yielded) = place(&fit, group.as_deref(), work)?;
    if let Some(pos) = placement.as_ref().and_then(|t| t.reserve_at)
        && let Some(g) = group.as_deref_mut()
    {
        g.title_position = pos;
        fit = Fit::new(Some(g), content, nodes, wires, protected, options, work)?;
        (ports, placement, yielded) = place(&fit, Some(g), work)?;
    }
    if let TitleYield::NeedsRoom {
        extra_width,
        extra_header,
    } = yielded
        && let Some(g) = group.as_deref()
    {
        if fit.size.width + extra_width <= width_cap {
            fit.widen(extra_width, work)?;
            (ports, placement, yielded) = place(&fit, Some(g), work)?;
        }
        if matches!(yielded, TitleYield::NeedsRoom { .. }) {
            fit.reserve_title_room(title_side(g.title_position), extra_header, true, work)?;
            (ports, placement, _) = place(&fit, Some(g), work)?;
        }
    }
    let mut title = placement.map(|t| t.rect);
    if !ports.is_empty()
        && let (Some(rect), Some(g)) = (title, group.as_deref())
    {
        let side = title_side(g.title_position);
        let extra = routes::title_room(wires, &ports, side, &fit, rect, options, work)?;
        if extra > 0.0 {
            fit.reserve_title_room(side, extra, false, work)?;
            let (p, pl, _) = place(&fit, Some(g), work)?;
            ports = p;
            title = pl.map(|t| t.rect);
        }
    }
    if !ports.is_empty() && fit.seats.iter().any(|s| s.iter().any(Option::is_some)) {
        let label_gap = options
            .spacing
            .end_label_across
            .max(options.spacing.port_pitch / 2.0);
        let can_grow_right = (title.is_none()
            || fit.flush_title
            || group.as_deref().is_some_and(|g| {
                matches!(
                    g.title_position,
                    TitlePosition::TopLeft | TitlePosition::BottomLeft
                )
            }))
            && !wires.iter().any(|w| {
                w.border().is_some_and(|(end, _, s)| {
                    s.axis() == Axis::Vertical
                        && matches!(
                            w.ends[end],
                            End::Border {
                                hint: PortSideHint::FixedOffset { .. },
                                ..
                            }
                        )
                })
            });
        for side in [Side::Top, Side::Bottom] {
            let mut max_port = f64::NEG_INFINITY;
            let mut min_seat = f64::INFINITY;
            let mut max_seat_right = f64::NEG_INFINITY;
            for (wi, w) in wires.iter().enumerate() {
                work.visit(1)?;
                let Some((_, slot, ps)) = w.border() else {
                    continue;
                };
                if ps != side {
                    continue;
                }
                max_port = max_port.max(ports[slot].x);
                for r in fit.seats[wi].iter().flatten() {
                    min_seat = min_seat.min(r.x);
                    max_seat_right = max_seat_right.max(r.x + r.width);
                }
            }
            if !min_seat.is_finite() || !max_port.is_finite() {
                continue;
            }
            let shift = (max_port + label_gap) - min_seat;
            if shift <= 0.0 {
                continue;
            }
            let limit = fit.size.width - fit.right_room;
            let grow = (max_seat_right + shift - limit).max(0.0);
            let actual_shift = if grow == 0.0 {
                shift
            } else if can_grow_right && fit.size.width + grow <= width_cap {
                fit.size.width = finite(fit.size.width + grow)?;
                for (wi, w) in wires.iter().enumerate() {
                    work.visit(1)?;
                    if let Some((_, slot, Side::Right)) = w.border() {
                        ports[slot].x = fit.size.width;
                        for r in fit.seats[wi].iter_mut().flatten() {
                            r.x = finite(r.x + grow)?;
                        }
                    }
                }
                shift
            } else {
                (limit - max_seat_right).max(0.0)
            };
            if actual_shift > 0.0 {
                for (wi, w) in wires.iter().enumerate() {
                    work.visit(1)?;
                    if matches!(w.border(), Some((_, _, ps)) if ps == side) {
                        for r in fit.seats[wi].iter_mut().flatten() {
                            r.x = finite(r.x + actual_shift)?;
                        }
                    }
                }
            }
        }
    }
    Ok((fit, ports, title))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NoopWorkControl, WorkControl};

    #[test]
    fn wall_index_matches_strict_source_order() {
        for count in [13, 32, 1237] {
            let walls: Vec<_> = (0..count)
                .map(|i| Rect {
                    x: ((i * 43) % 101) as f64 - 50.0,
                    y: ((i * 17) % 97) as f64 - 48.0,
                    width: (i % 11) as f64,
                    height: (i % 7) as f64,
                })
                .collect();
            let mut index = WallIndex::new(walls.clone());
            for side in SIDES {
                for (a, b) in [
                    (-50.0, -50.0),
                    (-4.0, 7.0),
                    (20.0, -8.0),
                    (0.0, 0.0),
                    (-99.0, 99.0),
                    (70.0, 80.0),
                ] {
                    let expected: Vec<_> = walls
                        .iter()
                        .copied()
                        .filter(|wall| {
                            let near = Point {
                                x: wall.x,
                                y: wall.y,
                            };
                            let far = Point {
                                x: wall.x + wall.width,
                                y: wall.y + wall.height,
                            };
                            wall.width > 0.0
                                && wall.height > 0.0
                                && along(side, near) < f64::max(a, b)
                                && along(side, far) > f64::min(a, b)
                        })
                        .collect();
                    let mut actual = Vec::new();
                    index
                        .scan(
                            side.axis() == Axis::Vertical,
                            a,
                            b,
                            &mut Work::new(&mut NoopWorkControl),
                            |wall| {
                                actual.push(wall);
                                Ok(())
                            },
                        )
                        .unwrap();
                    assert_eq!(actual, expected);
                }
            }
        }
    }

    #[test]
    fn wall_index_admits_build_traversal_and_sorts_before_replaying_hits() {
        struct Budget {
            remaining: u64,
            cancelled: bool,
        }
        impl WorkControl for Budget {
            fn check(&mut self) -> Result<(), WorkError> {
                if self.cancelled {
                    Err(WorkError::Interrupted)
                } else {
                    Ok(())
                }
            }
            fn charge(&mut self, units: u64) -> Result<(), WorkError> {
                self.check()?;
                self.remaining = self
                    .remaining
                    .checked_sub(units)
                    .ok_or(WorkError::Interrupted)?;
                Ok(())
            }
        }

        let mut index = WallIndex::new(vec![
            Rect {
                width: 1.0,
                height: 1.0,
                ..Rect::default()
            };
            32
        ]);
        for _ in 0..4 {
            index
                .scan(
                    false,
                    0.0,
                    1.0,
                    &mut Work::new(&mut NoopWorkControl),
                    |_| Ok(()),
                )
                .unwrap();
        }
        let denied = Err(WorkError::Interrupted.into());
        let attempt = |index: &mut WallIndex, remaining, cancelled| {
            let mut control = Budget {
                remaining,
                cancelled,
            };
            index.scan(false, 0.0, 1.0, &mut Work::new(&mut control), |_| {
                panic!("denied query replayed a wall")
            })
        };
        // Each 32-item sort costs 32 * 6. Reject construction, sort and
        // preparation separately. Failed builds must never publish an axis.
        for limit in [31, 32 + 191, 32 + 192 + 31] {
            assert_eq!(attempt(&mut index, limit, false), denied);
            assert!(index.axes[0].is_none());
        }
        assert_eq!(attempt(&mut index, 256 + 32 + 191, false), denied);
        assert!(index.axes[0].is_some());
        assert_eq!(attempt(&mut index, 32 + 191, false), denied);
        assert_eq!(attempt(&mut index, u64::MAX, true), denied);

        let mut control = Budget {
            remaining: 32 + 192 + 32,
            cancelled: false,
        };
        let mut work = Work::new(&mut control);
        let mut visited = 0;
        index
            .scan(false, 0.0, 1.0, &mut work, |_| {
                visited += 1;
                Ok(())
            })
            .unwrap();
        work.finish().unwrap();
        assert_eq!(visited, 32);
        assert_eq!(control.remaining, 0);
    }

    #[test]
    fn compound_custom_faces_charge_every_item_before_allocating_the_slots() {
        struct AdmitOne(Vec<u64>);
        impl WorkControl for AdmitOne {
            fn check(&mut self) -> Result<(), WorkError> {
                Ok(())
            }

            fn charge(&mut self, units: u64) -> Result<(), WorkError> {
                self.0.push(units);
                if self.0.len() == 1 {
                    Ok(())
                } else {
                    Err(WorkError::Interrupted)
                }
            }
        }
        let rects = [Rect::default(); 257];
        let mut wires = [Wire {
            ends: [
                End::Border {
                    slot: 0,
                    side: Side::Top,
                    flat: None,
                    hint: PortSideHint::Auto,
                },
                End::Item {
                    slot: 0,
                    hint: PortSideHint::Auto,
                    child: None,
                },
            ],
            spec: EdgeSpec::new(GroupId(0).into(), NodeId(0).into()),
            route: None,
            contacts: [None; 2],
        }];
        let mut meter = AdmitOne(Vec::new());
        let result = items(
            &mut wires,
            &Graph::default(),
            &rects,
            &Options::default(),
            &mut Work::new(&mut meter),
        );
        assert_eq!(result, Err(WorkError::Interrupted.into()));
        assert_eq!(meter.0, [1, rects.len() as u64]);
        assert!(wires[0].contacts.iter().all(Option::is_none));
    }

    #[test]
    fn mismatched_group_port_faces_do_not_scan_member_walls() {
        let members: [Rect; 64] = std::array::from_fn(|index| Rect {
            x: 0.0,
            y: index as f64 * 20.0,
            width: 16.0,
            height: 16.0,
        });
        let wires: [Wire; 8] = std::array::from_fn(|slot| Wire {
            ends: [
                End::Item {
                    slot: 0,
                    hint: PortSideHint::Side(Side::Left),
                    child: None,
                },
                End::Border {
                    slot,
                    side: Side::Top,
                    flat: None,
                    hint: PortSideHint::Auto,
                },
            ],
            spec: EdgeSpec::new(NodeId(0).into(), GroupId(0).into()),
            route: None,
            contacts: [
                Some(Contact {
                    at: Point { x: 0.0, y: 8.0 },
                    side: Side::Left,
                }),
                None,
            ],
        });
        let options = Options::default();
        let content = Size {
            width: 16.0,
            height: 1280.0,
        };
        let fit_work = |members: &[Rect]| {
            let mut control = NoopWorkControl;
            let mut work = Work::new(&mut control);
            let fit = Fit::new(None, content, members, &wires, 0.0, &options, &mut work).unwrap();
            work.finish().unwrap();
            assert!(fit.corridor[Side::Top as usize] > 0.0);
            work.completed()
        };
        assert_eq!(
            fit_work(&members) - fit_work(&members[..1]),
            members.len() as u64 - 1
        );
    }
}
