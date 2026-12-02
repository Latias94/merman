use super::*;
use crate::EdgeGeometry;

fn clear_port(
    desired: f64,
    bounds: (f64, f64),
    blocked: &[(f64, f64)],
    work: &mut Work<'_>,
) -> LayoutResult<Option<f64>> {
    work.visit(blocked.len())?;
    if blocked.iter().any(|&(lo, hi)| lo < desired && desired < hi) {
        fit_title::closest_clear_port(desired, bounds, blocked, work)
    } else {
        Ok(Some(desired))
    }
}

/// Root legs that touch a compound proxy keep the child's border stitch and use the
/// same corridor router as lane shell endpoints. Free contacts can try other faces.
pub(super) struct Bypass<'a> {
    graph: &'a Graph,
    nodes: &'a [Rect],
    shells: &'a [(Rect, Option<Point>)],
    options: &'a Options,
    blocked: Vec<(f64, f64)>,
}

impl<'a> Bypass<'a> {
    pub(super) fn new(
        graph: &'a Graph,
        nodes: &'a [Rect],
        shells: &'a [(Rect, Option<Point>)],
        options: &'a Options,
    ) -> Self {
        Self {
            graph,
            nodes,
            shells,
            options,
            blocked: Vec::new(),
        }
    }

    fn contacts(
        &mut self,
        (id, wire, end): (u32, &Wire, usize),
        foreign: &[usize],
        router: &BoundaryRoutes,
        work: &mut Work<'_>,
    ) -> LayoutResult<[Option<Contact>; 4]> {
        let mut contacts = [None; 4];
        let term = wire.ends[end];
        let original = wire.contacts[end].expect("resolved bypass contact");
        let hint = term.port();
        if matches!(term, End::Item { child: Some(_), .. })
            || matches!(hint, PortSideHint::FixedOffset { .. })
        {
            contacts[0] = Some(original);
            return Ok(contacts);
        }

        let marker = [wire.spec.start_marker, wire.spec.end_marker][end];
        let [low, high] = adj_sides(original.side);
        let alternatives = [original.side, low, high, routes::opposite(original.side)];
        let sides = if hint == PortSideHint::Auto {
            &alternatives[..]
        } else {
            &alternatives[..1]
        };
        for (dst, &side) in contacts.iter_mut().zip(sides) {
            work.visit(1)?;
            let (rect, span, anchor) = match term {
                End::Item { slot, .. } => {
                    let node = &self.graph.nodes[slot];
                    let rect = self.nodes[slot];
                    let anchor = (side.axis() == Axis::Horizontal)
                        .then_some(node.anchor_y)
                        .flatten()
                        .map(|y| finite(rect.y + y))
                        .transpose()?;
                    (
                        rect,
                        fit_title::item_span(node, side, self.graph, self.options),
                        anchor,
                    )
                }
                End::Lane { .. } => {
                    let (rect, span) = movable_span(
                        term,
                        side,
                        marker,
                        self.nodes,
                        self.shells,
                        self.graph,
                        self.options,
                    )
                    .expect("free lane contact has a movable span");
                    (rect, span, None)
                }
                End::Border { .. } => unreachable!("the lane bank is the root scope"),
            };
            let center = cross(side, rect.center());
            let (low, high) =
                anchor.map_or((center - span * 0.5, center + span * 0.5), |at| (at, at));
            let desired = if side == original.side {
                cross(side, original.at)
            } else {
                center
            }
            .clamp(low, high);
            let stem = normal(term, side);
            let at = face(rect, side, desired);
            router.blocked_bypass_contacts(
                id,
                (at, stem),
                marker,
                (wire.spec.shaft_width, self.options.spacing.edge),
                &mut self.blocked,
                work,
            )?;
            BoundaryRoutes::block_foreign_contacts(
                (at, stem),
                marker,
                wire.spec.shaft_width,
                foreign.iter().map(|&lane| self.shells[lane].0),
                self.options,
                &mut self.blocked,
                work,
            )?;
            *dst = clear_port(desired, (low, high), &self.blocked, work)?.map(|at| Contact {
                at: face(rect, side, at),
                side,
            });
        }
        Ok(contacts)
    }

    pub(super) fn draw(
        &mut self,
        id: u32,
        wire: &mut Wire,
        foreign: &[usize],
        router: &mut BoundaryRoutes,
        work: &mut Work<'_>,
    ) -> LayoutResult<EdgeGeometry> {
        let sources = self.contacts((id, wire, 0), foreign, router, work)?;
        let targets = self.contacts((id, wire, 1), foreign, router, work)?;
        // Try the original faces first, then try one changed end before changing both.
        let pairs = std::iter::once((0, 0))
            .chain((1..4).flat_map(|i| [(0, i), (i, 0)]))
            .chain((1..4).flat_map(|i| (1..4).map(move |j| (i, j))));
        for (start, end) in pairs {
            let [Some(source), Some(target)] = [sources[start], targets[end]] else {
                continue;
            };
            let pair = [source, target];
            work.charge(1)?;
            let contacts = [0, 1].map(|end| (pair[end].at, normal(wire.ends[end], pair[end].side)));
            match router.draw(
                id,
                &wire.spec,
                contacts,
                foreign.iter().map(|&lane| self.shells[lane].0),
                self.options,
                work,
            ) {
                Ok(edge) => {
                    wire.contacts = pair.map(Some);
                    return Ok(edge);
                }
                Err(LayoutError::Unroutable(_)) => {}
                Err(error) => return Err(error),
            }
        }
        Err(NO_LANE_EXIT)
    }
}
