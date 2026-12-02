use super::*;
use crate::EdgeGeometry;

fn face_contacts(
    (rect, side): (Rect, Side),
    (desired, low, high): (f64, f64, f64),
    blocked: &mut [(f64, f64)],
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Contact>> {
    work.charge_sort(blocked.len())?;
    blocked.sort_unstable_by(|left, right| {
        left.0
            .total_cmp(&right.0)
            .then_with(|| left.1.total_cmp(&right.1))
    });
    let mut contacts = Vec::new();
    let mut add = |low: f64, high: f64, work: &mut Work<'_>| -> LayoutResult<()> {
        if low <= high {
            let nearest = desired.clamp(low, high);
            let midpoint = low.midpoint(high);
            let points = [nearest, midpoint, low, high];
            for (index, &at) in points.iter().enumerate() {
                work.visit(1)?;
                if !points[..index].contains(&at) {
                    push(
                        &mut contacts,
                        Contact {
                            at: face(rect, side, at),
                            side,
                        },
                    )?;
                }
            }
        }
        Ok(())
    };
    let mut start = low;
    for &(lo, hi) in blocked.iter() {
        work.visit(1)?;
        if hi <= start {
            continue;
        }
        if lo > high {
            break;
        }
        add(start, lo, work)?;
        start = hi;
        if start > high {
            break;
        }
    }
    add(start, high, work)?;
    work.charge_sort(contacts.len())?;
    contacts.sort_unstable_by(|left, right| {
        let [left, right] = [left, right].map(|contact| cross(side, contact.at));
        (left - desired)
            .abs()
            .total_cmp(&(right - desired).abs())
            .then_with(|| left.total_cmp(&right))
    });
    Ok(contacts)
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
        face_index: usize,
        foreign: route::ForeignLanes<'_>,
        router: &BoundaryRoutes,
        work: &mut Work<'_>,
    ) -> LayoutResult<Vec<Contact>> {
        work.visit(1)?;
        let term = wire.ends[end];
        let original = wire.contacts[end].expect("resolved bypass contact");
        let hint = term.port();
        if matches!(term, End::Item { child: Some(_), .. })
            || matches!(hint, PortSideHint::FixedOffset { .. })
        {
            let mut contacts = reserved(usize::from(face_index == 0))?;
            if face_index == 0 {
                contacts.push(original);
            }
            return Ok(contacts);
        }
        if face_index != 0 && hint != PortSideHint::Auto {
            return Ok(Vec::new());
        }

        let [low, high] = adj_sides(original.side);
        let side = [original.side, low, high, routes::opposite(original.side)][face_index];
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
                    wire.spec.port_widths()[end],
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
        let (low, high) = anchor.map_or((center - span * 0.5, center + span * 0.5), |at| (at, at));
        let desired = if side == original.side {
            cross(side, original.at)
        } else {
            center
        }
        .clamp(low, high);
        let contact = (face(rect, side, desired), normal(term, side));
        router.blocked_bypass_contacts(
            id,
            contact,
            (&wire.spec, end),
            self.options,
            &mut self.blocked,
            work,
        )?;
        BoundaryRoutes::block_foreign_contacts(
            contact,
            (&wire.spec, end),
            foreign.iter().map(|lane| self.shells[lane].0),
            self.options,
            &mut self.blocked,
            work,
        )?;
        face_contacts((rect, side), (desired, low, high), &mut self.blocked, work)
    }

    pub(super) fn draw(
        &mut self,
        id: u32,
        wire: &mut Wire,
        foreign: route::ForeignLanes<'_>,
        router: &mut BoundaryRoutes,
        work: &mut Work<'_>,
    ) -> LayoutResult<EdgeGeometry> {
        let mut sources = [const { None }; 4];
        let mut targets = [const { None }; 4];
        // Try the original faces first, then try one changed end before changing both.
        let pairs = std::iter::once((0, 0))
            .chain((1..4).flat_map(|i| [(0, i), (i, 0)]))
            .chain((1..4).flat_map(|i| (1..4).map(move |j| (i, j))));
        for (start, end) in pairs {
            let sources = match &mut sources[start] {
                Some(sources) => sources,
                empty => {
                    empty.insert(self.contacts((id, wire, 0), start, foreign, router, work)?)
                }
            };
            if sources.is_empty() {
                continue;
            }
            let targets = match &mut targets[end] {
                Some(targets) => targets,
                empty => empty.insert(self.contacts((id, wire, 1), end, foreign, router, work)?),
            };
            for &source in sources.iter() {
                for &target in targets.iter() {
                    let pair = [source, target];
                    work.charge(1)?;
                    let contacts =
                        [0, 1].map(|end| (pair[end].at, normal(wire.ends[end], pair[end].side)));
                    match router.draw(
                        id,
                        &wire.spec,
                        contacts,
                        foreign.iter().map(|lane| self.shells[lane].0),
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
            }
        }
        Err(NO_LANE_EXIT)
    }
}
