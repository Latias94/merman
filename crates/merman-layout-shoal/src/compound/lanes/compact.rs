//! Shorten unused flow depth by moving whole rank bands together.

use super::*;
use crate::geom::Bounds;
use crate::{MarkerMetrics, Spacing};

const CLOSE: f64 = 3.0;

pub(super) struct Gap {
    opening: [f64; 2],
    middle: [f64; 2],
}

struct Close {
    from: f64,
    to: f64,
    previous: f64,
    removed: f64,
}

fn span(axes: Axes, b: Bounds) -> [f64; 2] {
    if axes.start.axis() == Axis::Vertical {
        b.y
    } else {
        b.x
    }
}

fn hold(
    gaps: &[Gap],
    delta: &mut [i64],
    extent: [f64; 2],
    interval: impl Fn(&Gap) -> [f64; 2],
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    work.visit(2 * (gaps.len().max(1).ilog2() as usize + 1))?;
    let first = gaps.partition_point(|g| interval(g)[1] <= extent[0]);
    let last = gaps.partition_point(|g| interval(g)[0] < extent[1]);
    if first < last {
        delta[first] += 1;
        delta[last] -= 1;
    }
    Ok(())
}

pub(super) fn max_shrink(gaps: &[Gap], work: &mut Work<'_>) -> LayoutResult<f64> {
    let mut total = 0.0_f64;
    for g in gaps {
        work.visit(1)?;
        let w = finite(g.middle[1] - g.middle[0])?;
        total = finite(total + (w - w / CLOSE))?;
    }
    Ok(total)
}

pub(super) fn openings(
    drawing: &LayoutOutput,
    ranks: &Expanded,
    axes: Axes,
    rank_spacing: f64,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Gap>> {
    let count = drawing.node_ranks.len();
    work.charge(count)?;
    let mut order = reserved(count)?;
    order.extend(0..count);
    let rev = matches!(axes.start, Side::Bottom | Side::Right);
    work.sort(&mut order, |&a, &b| {
        let o = drawing.node_ranks[a].cmp(&drawing.node_ranks[b]);
        if rev { o.reverse() } else { o }
    })?;
    let (mut gaps, mut prev) = (Vec::new(), None::<(u32, f64)>);
    for row in order.chunk_by(|&a, &b| drawing.node_ranks[a] == drawing.node_ranks[b]) {
        work.visit(row.len())?;
        let rank = drawing.node_ranks[row[0]];
        let band = row
            .iter()
            .fold([f64::INFINITY, f64::NEG_INFINITY], |[lo, hi], &n| {
                let [a, b] = span(axes, Bounds::of(drawing.nodes[n]));
                [lo.min(a), hi.max(b)]
            });
        if let Some((pr, start)) = prev
            && let slots = ranks.empty_rank_slots(pr, rank, work)?
            && slots != 0
        {
            let empty = (band[0] - start - rank_spacing).min(slots as f64 * rank_spacing);
            if empty > 0.0 {
                let (half, mid) = (empty * 0.5, start.midpoint(band[0]));
                push(
                    &mut gaps,
                    Gap {
                        opening: [start, band[0]],
                        middle: [mid - half, mid + half],
                    },
                )?;
            }
        }
        prev = Some((rank, band[1]));
    }
    Ok(gaps)
}

fn occupied(
    wires: &[Wire],
    axes: Axes,
    gaps: &[Gap],
    spacing: &Spacing,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<i64>> {
    work.charge(gaps.len() + 1)?;
    let mut delta = filled(gaps.len() + 1, 0_i64)?;
    work.visit(wires.len())?;
    let half_gap = if wires.iter().any(|wire| wire.spec.shaft_width > 0.0) {
        spacing.edge * 0.5
    } else {
        0.0
    };
    for w in wires {
        let r = w.route.as_ref().expect("resolved lane route");
        work.visit(r.points.len() + 1)?;
        let mut mark = |ext, whole| {
            hold(
                gaps,
                &mut delta,
                ext,
                |g| if whole { g.opening } else { g.middle },
                work,
            )
        };
        for pair in r.points.windows(2) {
            let [a, b] = [point(pair[0]), point(pair[1])];
            if cross(axes.start, a) != cross(axes.start, b) {
                let [lo, hi] = span(axes, Bounds::between(a, b));
                let guard = w.spec.shaft_width * 0.5 + half_gap;
                mark([lo - guard, hi + guard], true)?;
            }
        }
        for rect in w.label_rects().into_iter().flatten() {
            mark(span(axes, Bounds::of(rect)), true)?;
        }
        let markers = [w.spec.start_marker, w.spec.end_marker];
        let widths = w.spec.port_widths();
        for (end, rw) in w.spec.marker_runways().into_iter().enumerate() {
            let c = travel(w, end);
            // Closing an empty rank must preserve the same lateral shell-port
            // separation used when these contacts were seated.
            let width =
                if matches!(w.ends[end], End::Lane { .. }) && c.side.axis() != axes.start.axis() {
                    BoundaryRoutes::port_pitch(widths[end], spacing)
                } else {
                    markers[end].width
                };
            let lead = MarkerMetrics {
                length: route::runway(rw, spacing)?,
                width,
            };
            mark(span(axes, Bounds::marker(c.at, c.side, lead)), false)?;
        }
    }
    Ok(delta)
}

pub(super) fn close(
    drawing: &mut LayoutOutput,
    wires: &mut [Wire],
    lanes: &mut route::Lanes<'_>,
    ranks: &Expanded,
    ctx: &Pass<'_>,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let (axes, spacing) = (lanes.axes, &ctx.options.spacing);
    if drawing.nodes.len() < 2 || spacing.rank == 0.0 {
        return Ok(());
    }
    let gaps = openings(drawing, ranks, axes, spacing.rank, work)?;
    close_with_openings(drawing, wires, lanes, gaps, ctx, work)
}

pub(super) fn close_with_openings(
    drawing: &mut LayoutOutput,
    wires: &mut [Wire],
    lanes: &mut route::Lanes<'_>,
    gaps: Vec<Gap>,
    ctx: &Pass<'_>,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let (axes, spacing) = (lanes.axes, &ctx.options.spacing);
    if drawing.nodes.len() < 2 || spacing.rank == 0.0 || gaps.is_empty() {
        return Ok(());
    }
    let axis = axes.start.axis();
    let vert = axis == Axis::Vertical;
    let len = if vert {
        lanes.rects[0].0.height
    } else {
        lanes.rects[0].0.width
    };
    work.charge(ctx.graph.lane_order.len())?;
    let min_depth = ctx
        .graph
        .lane_order
        .iter()
        .map(|id| depth(axes.start, ctx.graph.groups[id.0 as usize].min_size))
        .fold(1.0_f64, f64::max);
    let limit = len - min_depth;
    if limit <= 0.0 {
        return Ok(());
    }
    let mut pins = None::<[f64; 2]>;
    for w in wires.iter() {
        work.visit(1)?;
        for (end, ep) in w.ends.iter().enumerate() {
            if matches!(ep, End::Lane { hint: PortSideHint::FixedOffset { .. }, side, .. } if side.axis() != axis)
            {
                let at = axes.along(travel(w, end).at);
                let [lo, hi] = pins.unwrap_or([at; 2]);
                pins = Some([lo.min(at), hi.max(at)]);
            }
        }
    }
    let delta = occupied(wires, axes, &gaps, spacing, work)?;
    let side_of = |g: &Gap| match pins {
        Some([first, _]) if g.middle[1] <= first => Some(0),
        Some([_, last]) if g.middle[0] >= last => Some(1),
        Some(_) => None,
        None => Some(0),
    };
    let shrink = |g: &Gap| -> LayoutResult<f64> {
        let w = finite(g.middle[1] - g.middle[0])?;
        Ok(w - w / CLOSE)
    };
    let caps = if pins.is_some() {
        let (mut room, mut busy) = ([0.0_f64; 2], 0);
        for (g, &ch) in gaps.iter().zip(&delta) {
            work.visit(1)?;
            busy += ch;
            if busy == 0
                && let Some(s) = side_of(g)
            {
                room[s] = finite(room[s] + shrink(g)?)?;
            }
        }
        [room[0].min(room[1]).min(limit * 0.5); 2]
    } else {
        [limit, 0.0]
    };
    if caps[0] <= 0.0 {
        return Ok(());
    }
    let (mut changes, mut busy, mut used, mut removed) = (Vec::new(), 0, [0.0; 2], 0.0);
    for (g, ch) in gaps.into_iter().zip(delta) {
        work.visit(1)?;
        busy += ch;
        if busy == 0
            && let Some(s) = side_of(&g)
        {
            let previous = removed;
            used[s] = finite(used[s] + shrink(&g)?.min(caps[s] - used[s]))?;
            removed = finite(used[0] + used[1])?;
            if removed == previous {
                continue;
            }
            push(
                &mut changes,
                Close {
                    from: g.middle[0],
                    to: g.middle[1],
                    previous,
                    removed,
                },
            )?;
            if used[0] >= caps[0] && used[1] >= caps[1] {
                break;
            }
        }
    }
    if changes.is_empty() {
        return Ok(());
    }
    let shift = |at: &mut f64, work: &mut Work<'_>| -> LayoutResult<()> {
        work.visit(changes.len().ilog2() as usize + 1)?;
        let next = changes.partition_point(|c| c.to <= *at);
        let off = match changes.get(next) {
            Some(c) if c.from < *at => {
                c.previous + ((*at - c.from) / (c.to - c.from)) * (c.removed - c.previous)
            }
            Some(c) => c.previous,
            None => removed,
        };
        *at = finite(*at - off)?;
        Ok(())
    };
    for rect in &mut drawing.nodes {
        shift(if vert { &mut rect.y } else { &mut rect.x }, work)?;
    }
    for (rect, title) in &mut lanes.rects {
        let (start, ext) = if vert {
            (&mut rect.y, &mut rect.height)
        } else {
            (&mut rect.x, &mut rect.width)
        };
        let mut end = finite(*start + *ext)?;
        shift(start, work)?;
        shift(&mut end, work)?;
        *ext = finite(end - *start)?.max(min_depth);
        if let Some(c) = title {
            shift(if vert { &mut c.y } else { &mut c.x }, work)?;
        }
    }
    for w in wires {
        work.visit(1)?;
        let r = w.route.as_mut().expect("resolved lane route");
        for k in &mut r.points {
            shift(if vert { &mut k.y } else { &mut k.x }, work)?;
        }
        for c in [
            &mut r.label_center,
            &mut r.start_label_center,
            &mut r.end_label_center,
        ]
        .into_iter()
        .flatten()
        {
            shift(if vert { &mut c.y } else { &mut c.x }, work)?;
        }
        for c in w.contacts.iter_mut().flatten() {
            shift(if vert { &mut c.at.y } else { &mut c.at.x }, work)?;
        }
    }
    let ext = if vert {
        &mut drawing.bounds.height
    } else {
        &mut drawing.bounds.width
    };
    *ext = finite(*ext - removed)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hold_handles_empty_gaps_without_panicking() {
        let mut control = crate::NoopWorkControl;
        let mut work = Work::new(&mut control);
        let mut delta = [0_i64; 1];
        hold(&[], &mut delta, [0.0, 10.0], |g| g.opening, &mut work).unwrap();
        assert_eq!(delta, [0]);
    }

    #[test]
    fn compaction_keeps_the_clearance_band_between_thick_transverse_shafts() {
        let axes = Axes::new(Direction::Down);
        let gaps = [Gap {
            opening: [35.0, 75.0],
            middle: [40.0, 70.0],
        }];
        let dock = |x, y, side| Contact {
            at: Point { x, y },
            side,
        };
        let mut wires = [20.0, 90.0].map(|y| {
            let [source, target] = [dock(0.0, y, Side::Right), dock(100.0, y, Side::Left)];
            let mut spec = crate::EdgeSpec::new(crate::NodeId(0).into(), crate::NodeId(1).into());
            spec.shaft_width = 50.0;
            Wire {
                spec,
                ends: [0, 1].map(|slot| End::Item {
                    slot,
                    hint: PortSideHint::Auto,
                    child: None,
                }),
                route: Some(crate::EdgeGeometry {
                    points: vec![
                        crate::RoutePoint::new(0.0, y, Axis::Horizontal),
                        crate::RoutePoint::new(100.0, y, Axis::Horizontal),
                    ],
                    ports: (source.side, target.side),
                    label_center: None,
                    start_label_center: None,
                    end_label_center: None,
                    corridor_clearance: 0.0,
                    shared_bus: false,
                    reversed_for_ranking: false,
                }),
                contacts: [Some(source), Some(target)],
            }
        });
        let mut control = crate::NoopWorkControl;
        let mut work = Work::new(&mut control);
        let spacing = Spacing::default();
        assert_eq!(
            occupied(&wires, axes, &gaps, &spacing, &mut work).unwrap(),
            [2, -2]
        );
        for wire in &mut wires {
            wire.spec.shaft_width = 0.0;
        }
        assert_eq!(
            occupied(&wires, axes, &gaps, &spacing, &mut work).unwrap(),
            [0, 0]
        );
    }
}
