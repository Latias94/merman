use super::hierarchy::LaneMembership;
#[cfg(feature = "lanes")]
use super::lanes;
use super::solve::{along, cross, face, label_rects, point, routes::opposite, towards};
use crate::flat::node_envelope;
use crate::geom::{Bounds, Bvh, BvhEntry, group_lead_side};
use crate::work::{LayoutResult, Work, push, reserved};
use crate::{
    Direction, EdgeGeometry, Endpoint, Graph, KnotKind, LayoutOutput, Options, Rect, RoutingStyle,
    Side, WorkError,
};
use std::ops::ControlFlow::{Break, Continue};

/// The unguarded smooth painter keeps sweeps and rounded bends inside the box of
/// the solved knots and terminal leads. It checks for alternate crossbars and
/// changed contour contacts before using a certificate.
pub(super) struct Corridor {
    hull: Bounds,
    radius: f64,
}

#[derive(Clone, Copy)]
enum Owner {
    Node(usize),
    Marker(usize),
    Wall,
}

type Wall = (Bounds, Owner);

enum Walls {
    Small(Vec<Wall>),
    Indexed(Bvh<Wall>),
}

struct AssembledWalls {
    groups: Vec<(Bounds, Option<Bounds>)>,
    walls: Walls,
}

fn assembled_walls(
    graph: &Graph,
    drawing: &LayoutOutput,
    work: &mut Work<'_>,
) -> LayoutResult<AssembledWalls> {
    let capacity = drawing
        .groups
        .len()
        .checked_add(drawing.nodes.len())
        .ok_or(WorkError::ArithmeticOverflow)?;
    work.charge(capacity)?;
    let mut walls = reserved(capacity)?;
    let mut groups = reserved(drawing.groups.len())?;
    for (id, (&rect, node)) in drawing.nodes.iter().zip(&graph.nodes).enumerate() {
        // Assembled rectangles and contour offsets are already in drawing axes.
        let (bounds, _) = node_envelope(rect, node.contour, Direction::Down);
        if bounds.has_area() {
            walls.push((bounds, Owner::Node(id)));
        }
    }
    for (group, spec) in drawing.groups.iter().zip(&graph.groups) {
        let frame = Bounds::of(group.rect);
        let title = group
            .title_center
            .zip(spec.title)
            .map(|(center, size)| Bounds::centered(center, size))
            .filter(|b| b.has_area());
        if frame.has_area() {
            groups.push((frame, title));
        } else if let Some(title) = title {
            walls.push((title, Owner::Wall));
        }
    }
    let mut truncated = drawing.truncated_routes.iter().peekable();
    for (id, (route, spec)) in drawing.edges.iter().zip(&graph.edges).enumerate() {
        work.visit(1)?;
        for rect in label_rects(route, spec).into_iter().flatten() {
            push(&mut walls, (Bounds::of(rect), Owner::Wall))?;
        }
        let endpoints = if truncated
            .peek()
            .is_some_and(|route| route.edge.0 as usize == id)
        {
            let route = truncated.next().unwrap();
            [route.source, route.target]
        } else {
            [spec.source, spec.target]
        };
        let last = route.points.len() - 1;
        for (end, (index, neighbor, side, marker)) in [
            (0, 1, route.ports.0, spec.start_marker),
            (last, last - 1, route.ports.1, spec.end_marker),
        ]
        .into_iter()
        .enumerate()
        {
            let at = point(route.points[index]);
            let (rect, lead) = match endpoints[end] {
                Endpoint::Node(node) => (drawing.nodes[node.0 as usize], side),
                Endpoint::Group(group) => (
                    drawing.groups[group.0 as usize].rect,
                    group_lead_side(side, at, point(route.points[neighbor])),
                ),
            };
            let inside = face(rect, opposite(side), cross(side, at));
            if let Some(ink) = Bounds::marker_footprint(at, lead, marker) {
                let ink = ink.union(Bounds::marker(inside, lead, marker));
                push(&mut walls, (ink, Owner::Marker(id)))?;
            }
        }
    }
    // A short scan avoids building an index for small drawings.
    let walls = if walls.len() <= 64 {
        Walls::Small(walls)
    } else {
        Walls::Indexed(Bvh::build_with_work(walls, |wall| wall.0, work)?)
    };
    Ok(AssembledWalls { groups, walls })
}

/// Recheck the translated routes. A lane's proof uses the settled alignment and
/// compaction, together with the cross-level obstacles that can overhang its shell.
pub(super) fn certify_assembled(
    graph: &Graph,
    drawing: &mut LayoutOutput,
    options: &Options,
    #[cfg_attr(not(feature = "lanes"), allow(unused_variables))] membership: Option<
        &LaneMembership,
    >,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    if options.routing != RoutingStyle::Curved {
        return Ok(());
    }
    let mut walls = None;
    for (id, spec) in graph.edges.iter().enumerate() {
        work.visit(1)?;
        let (Endpoint::Node(source), Endpoint::Node(target)) = (spec.source, spec.target) else {
            continue;
        };
        let radius = std::mem::take(&mut drawing.edges[id].corridor_clearance);
        let shell = if radius <= 0.0 {
            #[cfg(not(feature = "lanes"))]
            continue;
            #[cfg(feature = "lanes")]
            {
                let Some(shell) = membership
                    .and_then(|lanes| lanes::interior_curve_shell(graph, lanes, [source, target]))
                else {
                    continue;
                };
                Some(drawing.groups[shell.0 as usize].rect)
            }
        } else {
            None
        };
        let radius = shell.map_or(radius, |_| options.spacing.edge.max(1.0));
        let Some(mut proof) =
            Corridor::new(&drawing.edges[id], spec.marker_runways(), radius, work)?
        else {
            continue;
        };
        if let Some(shell) = shell {
            proof.contain(shell);
        }
        if proof.radius() <= 0.0 {
            continue;
        }
        let walls = match &mut walls {
            Some(walls) => walls,
            empty => empty.insert(assembled_walls(graph, drawing, work)?),
        };
        for &(frame, title) in &walls.groups {
            work.visit(1)?;
            let inside = proof.inside_room(frame);
            if inside >= 0.0 {
                proof.radius = proof.radius.min(inside);
            } else {
                proof.limit(frame);
            }
            if let Some(title) = title {
                proof.limit(title);
            }
            if proof.radius() == 0.0 {
                break;
            }
        }
        if proof.radius() == 0.0 {
            continue;
        }
        let check = |proof: &mut Corridor, &(bounds, owner): &Wall| match owner {
            Owner::Node(node) if node == source.0 as usize || node == target.0 as usize => {}
            Owner::Marker(edge) if edge == id => {}
            _ => proof.limit(bounds),
        };
        match &walls.walls {
            Walls::Small(walls) => {
                for wall in walls {
                    work.visit(1)?;
                    check(&mut proof, wall);
                    if proof.radius() == 0.0 {
                        break;
                    }
                }
            }
            Walls::Indexed(tree) => proof.search(tree, check, work)?,
        }
        drawing.edges[id].corridor_clearance = proof.radius();
    }
    Ok(())
}

impl Corridor {
    pub(super) fn new(
        route: &EdgeGeometry,
        runways: [f64; 2],
        radius: f64,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Self>> {
        let [first, interior @ .., last] = route.points.as_slice() else {
            return Ok(None);
        };
        let ends = [(first, route.ports.0), (last, route.ports.1)];
        let mut hull = Bounds::between(point(*first), point(*last));
        for ((knot, side), runway) in ends.into_iter().zip(runways) {
            if knot.kind == KnotKind::ContourDeparture {
                return Ok(None);
            }
            hull.include(towards(point(*knot), side, runway));
        }
        let clears_terminals = |hull: Bounds| {
            ends.into_iter().all(|(knot, side)| {
                let at = along(side, point(*knot));
                match side {
                    Side::Top => hull.y[1] <= at,
                    Side::Right => hull.x[0] >= at,
                    Side::Bottom => hull.y[0] >= at,
                    Side::Left => hull.x[1] <= at,
                }
            })
        };
        // The contacts or their leads can already disqualify a return route.
        if !clears_terminals(hull) {
            return Ok(None);
        }
        for &knot in interior {
            work.visit(1)?;
            if knot.kind == KnotKind::ContourDeparture {
                return Ok(None);
            }
            hull.include(point(knot));
        }
        if !clears_terminals(hull) || !hull.finite() {
            return Ok(None);
        }
        // SVG coordinates can snap to an integer within 1e-6. Leave room for that
        // snap, the painter's alignment tolerance, and floating-point arithmetic.
        let scale = hull
            .x
            .into_iter()
            .chain(hull.y)
            .map(f64::abs)
            .fold(1.0, f64::max);
        let slack = 1.01e-6 + 64.0 * f64::EPSILON * scale;
        for [lo, hi] in [&mut hull.x, &mut hull.y] {
            *lo -= slack;
            *hi += slack;
        }
        Ok(hull.finite().then_some(Self { hull, radius }))
    }

    pub(super) fn contain(&mut self, frame: Rect) {
        self.radius = self.radius.min(self.inside_room(Bounds::of(frame)));
    }

    fn inside_room(&self, frame: Bounds) -> f64 {
        (self.hull.x[0] - frame.x[0])
            .min(frame.x[1] - self.hull.x[1])
            .min(self.hull.y[0] - frame.y[0])
            .min(frame.y[1] - self.hull.y[1])
    }

    fn separation(&self, wall: Bounds) -> f64 {
        let gap = |[a, b]: [f64; 2], [lo, hi]: [f64; 2]| (a - hi).max(lo - b);
        gap(self.hull.x, wall.x)
            .max(gap(self.hull.y, wall.y))
            .max(0.0)
    }

    pub(super) fn limit(&mut self, wall: Bounds) {
        self.radius = self.radius.min(self.separation(wall));
    }

    pub(super) fn search<T>(
        &mut self,
        index: &Bvh<T>,
        check: impl Fn(&mut Self, &T),
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        if self.radius > 0.0 {
            let _ = index.visit(|entry| -> LayoutResult<_> {
                work.visit(1)?;
                Ok(match entry {
                    BvhEntry::Node(bounds) => Continue(self.separation(bounds) < self.radius),
                    BvhEntry::Item(item) => {
                        check(self, item);
                        if self.radius == 0.0 {
                            Break(())
                        } else {
                            Continue(true)
                        }
                    }
                })
            })?;
        }
        Ok(())
    }

    pub(super) fn radius(&self) -> f64 {
        self.radius.max(0.0)
    }
}
