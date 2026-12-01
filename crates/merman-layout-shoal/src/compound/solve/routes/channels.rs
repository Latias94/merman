//! Nest offset legs that cross the same parent and child faces.

use super::*;

struct Transition {
    wire: usize,
    border: usize,
    member: usize,
    side: Side,
    outer: Point,
    inner: Point,
    from: f64,
    to: f64,
    bend: [f64; 2],
    inter_border: bool,
    title_jog: bool,
}

impl Transition {
    fn of(
        wire_id: usize,
        wire: &Wire,
        leg: &EdgeGeometry,
        title_jog: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Self>> {
        let Some((border, _, side)) = wire.border() else {
            return Ok(None);
        };
        let member = 1 - border;
        let End::Item { slot, child, .. } = wire.ends[member] else {
            return Ok(None);
        };
        let endpoint = [wire.spec.source, wire.spec.target][member];
        let inter_border = child.is_some() || matches!(endpoint, Endpoint::Group(_));
        if !inter_border && !title_jog {
            return Ok(None);
        }
        let outer = travel(wire, border);
        let inner = travel(wire, member);
        let from = cross(side, outer.at);
        let to = cross(side, inner.at);
        if inner.side != side || (from - to).abs() <= 1e-6 {
            return Ok(None);
        }
        let inward = inward_sign(outer.side);
        let shift = (to - from).signum();
        let mut bend = [f64::INFINITY, f64::NEG_INFINITY];
        for step in leg.points.windows(2) {
            work.visit(1)?;
            let [mut a, mut b] = [point(step[0]), point(step[1])];
            if border == 1 {
                std::mem::swap(&mut a, &mut b);
            }
            let da = (along(side, a) - along(side, outer.at)) * inward;
            let db = (along(side, b) - along(side, outer.at)) * inward;
            let dc = (cross(side, b) - cross(side, a)) * shift;
            if db < da - 1e-6 || dc < -1e-6 {
                return Ok(None);
            }
            if dc > 1e-6 {
                bend[0] = bend[0].min(da);
                bend[1] = bend[1].max(db);
            }
        }
        if !bend[0].is_finite() {
            return Ok(None);
        }
        Ok(Some(Self {
            wire: wire_id,
            border,
            member: slot,
            side,
            outer: outer.at,
            inner: inner.at,
            from,
            to,
            bend,
            inter_border,
            title_jog,
        }))
    }

    fn span(&self) -> [f64; 2] {
        [self.from.min(self.to), self.from.max(self.to)]
    }
}

pub(super) fn coordinate(
    wires: &[Wire],
    legs: &mut [EdgeGeometry],
    walls: &mut RouteWalls,
    title_margin: f64,
    options: &Options,
    title_jogs: &[usize],
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    if options.routing != RoutingStyle::Curved || wires.len() < 2 {
        return Ok(());
    }
    if title_jogs.len() < 2 {
        work.visit(wires.len())?;
        if !wires.iter().any(Wire::uses_caption_band) {
            return Ok(());
        }
    }
    let mut transitions = Vec::new();
    let mut title_jogs = title_jogs.iter().copied().peekable();
    for (i, (wire, leg)) in wires.iter().zip(&*legs).enumerate() {
        work.visit(1)?;
        let title_jog = title_jogs.next_if_eq(&i).is_some();
        if let Some(t) = Transition::of(i, wire, leg, title_jog, work)? {
            push(&mut transitions, t)?;
        }
    }
    work.charge(transitions.len())?;
    let mut order = reserved(transitions.len())?;
    order.extend(0..transitions.len());
    work.sort(&mut order, |&a, &b| {
        let (a, b) = (&transitions[a], &transitions[b]);
        (a.member, a.side as usize)
            .cmp(&(b.member, b.side as usize))
            .then(a.from.total_cmp(&b.from))
            .then(a.wire.cmp(&b.wire))
    })?;
    work.visit(order.len())?;
    for face in order.chunk_by(|&a, &b| {
        let (a, b) = (&transitions[a], &transitions[b]);
        a.member == b.member && a.side == b.side
    }) {
        work.visit(face.len())?;
        if face.windows(2).any(|p| {
            let (a, b) = (&transitions[p[0]], &transitions[p[1]]);
            a.to >= b.to || a.from >= b.from
        }) {
            continue;
        }
        work.visit(face.len())?;
        for bundle in face.chunk_by(|&a, &b| transitions[a].span()[1] > transitions[b].span()[0]) {
            work.visit(bundle.len())?;
            if bundle.len() < 2 {
                continue;
            }
            let needs_coordination = if transitions[bundle[0]].inter_border {
                bundle
                    .iter()
                    .any(|&i| wires[transitions[i].wire].uses_caption_band())
            } else {
                bundle.iter().all(|&i| transitions[i].title_jog)
            };
            if !needs_coordination {
                continue;
            }
            // The leading leg always bends away from its peers. Once it is on the inner rail,
            // the next leg can sweep without entering either of the leading leg's rails.
            let moves_left = transitions[bundle[0]].from > transitions[bundle[0]].to;
            let at =
                |i: usize| &transitions[bundle[if moves_left { i } else { bundle.len() - 1 - i }]];
            let pitch = options.spacing.edge.min(options.spacing.min_port_pitch);
            work.visit(bundle.len())?;
            if (1..bundle.len()).all(|i| at(i - 1).bend[1] + pitch < at(i).bend[0]) {
                continue;
            }
            work.charge(bundle.len())?;
            let mut group = reserved(bundle.len())?;
            group.extend((0..bundle.len()).map(at));
            nest(&group, wires, legs, walls, title_margin, options, work)?;
        }
    }
    Ok(())
}

fn nest(
    group: &[&Transition],
    wires: &[Wire],
    legs: &mut [EdgeGeometry],
    walls: &mut RouteWalls,
    title_margin: f64,
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let side = group[0].side;
    let inward = inward_sign(opposite(side));
    let origin = along(side, group[0].outer);
    let depth_at = |p| (along(side, p) - origin) * inward;
    let mut start = options.spacing.edge * 0.5;
    let title = walls
        .title
        .filter(|t| t.width > 0.0 && t.height > 0.0)
        .map(|t| pad_rect(t, title_margin))
        .transpose()?;
    let mut limits = reserved(group.len())?;
    for t in group {
        work.visit(1)?;
        let runways = wires[t.wire].spec.sweep_runways();
        start = start.max(runways[t.border]);
        if let Some(title) = title {
            let [low, high] = t.span();
            let bounds = Bounds::of(title);
            let (along, across) = if side.axis() == Axis::Vertical {
                (bounds.y, bounds.x)
            } else {
                (bounds.x, bounds.y)
            };
            if low < across[1] && high > across[0] {
                start = start.max((along[usize::from(inward > 0.0)] - origin) * inward);
            }
        }
        let tail = runways[1 - t.border].max(options.spacing.edge * 0.5);
        limits.push(finite(depth_at(t.inner) - tail)?);
    }
    work.visit(limits.len())?;
    let room = limits
        .into_iter()
        .enumerate()
        .map(|(i, limit)| (limit - start) / (i + 1) as f64)
        .fold(f64::INFINITY, f64::min);
    if room <= 1e-6 {
        return Ok(());
    }
    let turn_arm = crate::MIN_CROSSBAR_ARM;
    let gap = options
        .spacing
        .min_port_pitch
        .min((room - turn_arm).max(0.0));
    let run = title_jog_depth(options).min(room - gap);
    let mut paths = reserved(group.len())?;
    let mut members = reserved(group.len())?;
    for (i, t) in group.iter().enumerate() {
        work.visit(1)?;
        let depth = start + (run + gap) * i as f64;
        let path = guarded_jog(
            t.outer,
            t.inner,
            side,
            [
                finite(origin + inward * depth)?,
                finite(origin + inward * (depth + run))?,
            ],
        );
        let (mut blockers, protected_title) = walls.for_leg(
            t.wire,
            [
                travel(&wires[t.wire], t.border),
                travel(&wires[t.wire], 1 - t.border),
            ],
            walls.title,
            title_margin,
            work,
        )?;
        blockers.titles[1] = protected_title;
        if !jog_clear(blockers, &path, work)? {
            return Ok(());
        }
        paths.push(path);
        members.push(t.wire);
    }
    work.sort(&mut members, usize::cmp)?;
    if !foreign_legs_clear(legs, &members, &paths, work)? {
        return Ok(());
    }
    for (t, path) in group.iter().zip(paths) {
        work.charge(path.len())?;
        let mut knots = reserved(path.len())?;
        knots.extend(jog_knots(path, side.axis(), t.border == 1));
        legs[t.wire].points = knots;
    }
    Ok(())
}

fn foreign_legs_clear(
    legs: &[EdgeGeometry],
    members: &[usize],
    paths: &[[Point; 6]],
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    let mut bounds = reserved(paths.len())?;
    let mut envelope = Bounds::between(paths[0][0], paths[0][5]);
    for p in paths {
        work.visit(1)?;
        envelope = envelope.union(Bounds::between(p[0], p[5]));
        bounds.push([
            Bounds::between(p[0], p[1]),
            Bounds::between(p[1], p[4]),
            Bounds::between(p[4], p[5]),
        ]);
    }
    for (i, leg) in legs.iter().enumerate() {
        work.visit(members.len().ilog2() as usize + 1)?;
        if members.binary_search(&i).is_ok() {
            continue;
        }
        for (j, seg) in leg.points.windows(2).enumerate() {
            work.visit(1)?;
            let (a, b) = (point(seg[0]), point(seg[1]));
            let mut hull = Bounds::between(a, b);
            if let Some(&next) = leg.points.get(j + 2) {
                let c = point(next);
                if (a.x == b.x && b.y == c.y) || (a.y == b.y && b.x == c.x) {
                    hull.include(c);
                }
            }
            if hull.overlaps(envelope) {
                work.visit(bounds.len())?;
                if bounds.iter().flatten().any(|b| hull.overlaps(*b)) {
                    return Ok(false);
                }
            }
        }
    }
    Ok(true)
}
