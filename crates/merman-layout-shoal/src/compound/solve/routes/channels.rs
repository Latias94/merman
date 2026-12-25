//! Nest offset legs that cross the same parent and child faces.

mod index;
#[cfg(test)]
mod tests;

use super::*;
use index::LegIndex;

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

    fn face(&self) -> (usize, usize) {
        (self.member, self.side as usize)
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
    let orthogonal = options.routing == RoutingStyle::Orthogonal;
    if !matches!(
        options.routing,
        RoutingStyle::Curved | RoutingStyle::Orthogonal
    ) || wires.len() < 2
    {
        return Ok(());
    }
    if !orthogonal && title_jogs.len() < 2 {
        let mut has_caption = false;
        for wire in wires {
            work.visit(1)?;
            if wire.uses_caption_band() {
                has_caption = true;
                break;
            }
        }
        if !has_caption {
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
        a.face()
            .cmp(&b.face())
            .then_with(|| a.span()[0].total_cmp(&b.span()[0]))
            .then(a.wire.cmp(&b.wire))
    })?;
    let mut routes = ParentLegs {
        legs,
        transitions: &transitions,
        index: None,
    };
    let mut start = 0;
    while start < order.len() {
        work.visit(1)?;
        let first = &transitions[order[start]];
        let mut high = first.span()[1];
        let mut end = start + 1;
        while let Some(&i) = order.get(end) {
            work.visit(1)?;
            let t = &transitions[i];
            let [low, next_high] = t.span();
            if first.face() != t.face() || high <= low {
                break;
            }
            high = high.max(next_high);
            end += 1;
        }
        let bundle = &order[start..end];
        start = end;
        if bundle.len() < 2 || !can_coordinate(bundle, &transitions, wires, orthogonal, work)? {
            continue;
        }

        // The leading leg always bends away from its peers. Once it is on the inner rail,
        // the next leg can sweep without entering either of the leading leg's rails.
        let moves_left = first.from > first.to;
        let at = |i: usize| &transitions[bundle[if moves_left { i } else { bundle.len() - 1 - i }]];
        let pitch = options.spacing.edge.min(options.spacing.min_port_pitch);
        let mut separated = true;
        for i in 1..bundle.len() {
            work.visit(1)?;
            if at(i - 1).bend[1] + pitch >= at(i).bend[0] {
                separated = false;
                break;
            }
        }
        if separated {
            continue;
        }
        work.charge(bundle.len())?;
        let mut group = reserved(bundle.len())?;
        group.extend((0..bundle.len()).map(at));
        nest(
            &group,
            wires,
            &mut routes,
            walls,
            title_margin,
            options,
            work,
        )?;
    }
    Ok(())
}

fn can_coordinate(
    bundle: &[usize],
    transitions: &[Transition],
    wires: &[Wire],
    orthogonal: bool,
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    let mut prev = &transitions[bundle[0]];
    let inter_border = prev.inter_border;
    let mut needs_coordination = if inter_border {
        orthogonal || wires[prev.wire].uses_caption_band()
    } else {
        prev.title_jog
    };
    for &i in &bundle[1..] {
        work.visit(1)?;
        let t = &transitions[i];
        // When both sets of ports increase, the lower endpoints of their spans do too.
        if prev.from >= t.from || prev.to >= t.to {
            return Ok(false);
        }
        if inter_border {
            needs_coordination |= orthogonal || wires[t.wire].uses_caption_band();
        } else {
            needs_coordination &= t.title_jog;
        }
        prev = t;
    }
    Ok(needs_coordination)
}

struct ParentLegs<'a> {
    legs: &'a mut [EdgeGeometry],
    transitions: &'a [Transition],
    index: Option<LegIndex>,
}

fn nest(
    group: &[&Transition],
    wires: &[Wire],
    routes: &mut ParentLegs<'_>,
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
    let mut room = f64::INFINITY;
    for (i, limit) in limits.into_iter().enumerate() {
        work.visit(1)?;
        room = room.min((limit - start) / (i + 1) as f64);
    }
    if room <= 1e-6 {
        return Ok(());
    }
    let orthogonal = options.routing == RoutingStyle::Orthogonal;
    let (gap, run) = if orthogonal {
        let gap = options
            .spacing
            .edge
            .min(options.spacing.min_port_pitch)
            .min(room);
        if gap <= 1e-6 {
            return Ok(());
        }
        (gap, 0.0)
    } else {
        let turn_arm = crate::MIN_CROSSBAR_ARM;
        let gap = options
            .spacing
            .min_port_pitch
            .min((room - turn_arm).max(0.0));
        let run = title_jog_depth(options).min(room - gap);
        (gap, run)
    };
    let mut paths = reserved(group.len())?;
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
    }
    let index = match &mut routes.index {
        Some(index) => index,
        slot @ None => slot.insert(LegIndex::new(routes.legs, routes.transitions, work)?),
    };
    let mut update = index.mask_bundle(group.iter().map(|t| t.wire), work)?;
    if !foreign_legs_clear(update.index(), &paths, work)? {
        return Ok(());
    }
    let mut replacements = reserved(group.len())?;
    for (t, path) in group.iter().zip(paths) {
        work.charge(path.len())?;
        let mut knots = reserved(path.len())?;
        if orthogonal {
            knots.extend(orthogonal_jog_knots(path, side.axis(), t.border == 1));
        } else {
            knots.extend(jog_knots(path, side.axis(), t.border == 1));
        }
        update.replace(t.wire, &knots, work)?;
        replacements.push(knots);
    }
    update.commit(work)?;
    for (t, knots) in group.iter().zip(replacements) {
        routes.legs[t.wire].points = knots;
    }
    Ok(())
}

fn foreign_legs_clear(
    index: &LegIndex,
    paths: &[[Point; 6]],
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    let mut envelope = Bounds::between(paths[0][0], paths[0][5]);
    for p in &paths[1..] {
        work.visit(1)?;
        envelope = envelope.union(Bounds::between(p[0], p[5]));
    }
    for p in paths {
        for area in [
            Bounds::between(p[0], p[1]),
            Bounds::between(p[1], p[4]),
            Bounds::between(p[4], p[5]),
        ] {
            if index.any_overlap(area, envelope, work)? {
                return Ok(false);
            }
        }
    }
    Ok(true)
}
