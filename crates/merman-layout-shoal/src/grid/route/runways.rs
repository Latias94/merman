//! Keep foreign shafts outside marker approaches without expanding the visibility graph.

use super::*;
use crate::MIN_MARKER_LEAD;
use crate::geom::{Bvh, BvhEntry};
use std::ops::ControlFlow::{Break, Continue};

struct Runway {
    edge: usize,
    bounds: Bounds,
    loop_contact: Option<LoopContact>,
}

pub(super) struct Runways {
    index: Bvh<Runway>,
    native: bool,
}

#[derive(Clone, Copy)]
pub(super) struct LoopGuard {
    pub(super) contact: LoopContact,
    pub(super) markers: [Option<Bounds>; 2],
}

pub(super) enum Blockage {
    Clear,
    FixedLead,
    Middle(Bounds),
}

impl Runways {
    pub(super) fn new(
        parts: &[Part],
        sites: &[Site],
        native: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        let mut runways = Vec::new();
        if parts.len() > 1 {
            for part in parts {
                work.visit(1)?;
                if [part.from, part.to]
                    .into_iter()
                    .any(|end| sites[end.site].contact == Contact::JunctionCenter)
                {
                    continue;
                }
                let loop_contact = same_loop_contact(part, sites);
                for end in [part.from, part.to] {
                    let s = sites[end.site];
                    if (s.marker.length > 0.0 || s.runway > 0.0) && s.marker.width > 0.0 {
                        let side = if end.inner { opposite(s.side) } else { s.side };
                        let marker = MarkerMetrics {
                            length: if native && s.runway > 0.0 {
                                s.runway
                            } else {
                                s.runway.max(s.marker.length + MIN_MARKER_LEAD)
                            },
                            width: if native {
                                s.port_width.max(s.marker.width)
                            } else {
                                s.marker.width
                            },
                        };
                        push(
                            &mut runways,
                            Runway {
                                edge: part.edge,
                                bounds: Bounds::marker(s.at, side, marker),
                                loop_contact,
                            },
                        )?;
                    }
                }
            }
        }
        Ok(Self {
            index: Bvh::build_with_work(runways, |r| r.bounds, work)?,
            native,
        })
    }

    pub(super) fn blockage(
        &self,
        edge: usize,
        contacts: [Point; 2],
        path: &[RoutePoint],
        work: &mut Work<'_>,
    ) -> LayoutResult<Blockage> {
        self.check(edge, contacts, path, None, work)
    }

    pub(super) fn clears_loop(
        &self,
        edge: usize,
        guard: LoopGuard,
        path: &[RoutePoint],
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        Ok(!matches!(
            self.check(edge, [guard.contact.at; 2], path, Some(guard), work)?,
            Blockage::Middle(_)
        ))
    }

    fn check(
        &self,
        edge: usize,
        contacts: [Point; 2],
        path: &[RoutePoint],
        loop_guard: Option<LoopGuard>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Blockage> {
        if self.index.items().is_empty() || path.is_empty() {
            return Ok(Blockage::Clear);
        }
        work.visit(path.len())?;
        let (start, end) = (position(path[0]), position(path[path.len() - 1]));
        let leads = [[contacts[0], start], [end, contacts[1]]];
        let lead_bounds = leads.map(|[from, to]| Bounds::between(from, to));
        let envelope = path[1..]
            .iter()
            .fold(Bounds::between(start, start), |mut e, &p| {
                e.include(position(p));
                e
            });
        let envelope = loop_guard
            .into_iter()
            .flat_map(|guard| guard.markers.into_iter().flatten())
            .fold(envelope, Bounds::union);
        let lead_hit = |b: Bounds| lead_bounds.iter().any(|&lead| b.overlaps(lead));
        let mut blockage = Blockage::Clear;
        let _ = self.index.visit(|entry| -> LayoutResult<_> {
            work.visit(1)?;
            let runway = match entry {
                BvhEntry::Node(b) => return Ok(Continue(b.overlaps(envelope) || lead_hit(b))),
                BvhEntry::Item(r) if r.edge == edge => return Ok(Continue(true)),
                BvhEntry::Item(r) => r,
            };
            let bounds = runway.bounds;
            let hits = if self.native {
                leads.map(|[from, to]| bounds.intersects_segment(from, to, false))
            } else {
                lead_bounds.map(|lead| bounds.overlaps(lead))
            };
            let touches_lead = hits.into_iter().any(|hit| hit);
            if let Some(guard) = loop_guard
                && runway.loop_contact != Some(guard.contact)
                && (touches_lead
                    || guard
                        .markers
                        .into_iter()
                        .flatten()
                        .any(|marker| bounds.overlaps_strictly(marker)))
            {
                blockage = Blockage::Middle(bounds);
                return Ok(Break(()));
            }
            let inside = |p| bounds.intersects_segment(p, p, false);
            if touches_lead {
                blockage = Blockage::FixedLead;
                if !self.native && (inside(start) || inside(end)) {
                    return Ok(Continue(true));
                }
            }
            if bounds.overlaps(envelope) {
                let first = if hits[0] && inside(start) {
                    escape(path.iter(), inside, work)?.unwrap_or(0)
                } else {
                    0
                };
                let last = if hits[1] && inside(end) {
                    path.len() - escape(path.iter().rev(), inside, work)?.unwrap_or(0)
                } else {
                    path.len()
                };
                let middle = &path[first.min(last)..last];
                work.visit(middle.len().saturating_sub(1))?;
                if middle
                    .windows(2)
                    .any(|l| bounds.intersects_segment(position(l[0]), position(l[1]), false))
                {
                    blockage = Blockage::Middle(bounds);
                    return Ok(Break(()));
                }
            }
            Ok(Continue(true))
        })?;
        Ok(blockage)
    }

    pub(super) fn slide(
        &self,
        edge: usize,
        (contacts, path): ([Point; 2], &[RoutePoint]),
        runway: Bounds,
        separation: f64,
        work: &mut Work<'_>,
        mut accept: impl FnMut(&[RoutePoint], &mut Work<'_>) -> LayoutResult<bool>,
    ) -> LayoutResult<Option<Vec<RoutePoint>>> {
        work.charge(path.len())?;
        let mut pts = reserved::<RoutePoint>(path.len())?;
        for &p in path {
            if let [.., a, b] = pts.as_mut_slice()
                && let (Some(ab), Some(bp)) =
                    (OrthoSegment::between(*a, *b), OrthoSegment::between(*b, p))
                && ab.axis == bp.axis
                && ab.min.max(bp.min) == ab.max.min(bp.max)
            {
                *b = p;
            } else {
                add_point(&mut pts, p);
            }
        }
        if pts.len() > 6 {
            return Ok(None);
        }
        work.visit(pts.len().saturating_sub(1))?;
        let Some(leg) = pts
            .windows(2)
            .position(|l| runway.intersects_segment(position(l[0]), position(l[1]), false))
        else {
            return Ok(None);
        };
        if leg == 0 || leg + 2 >= pts.len() {
            return Ok(None);
        }
        let Some(seg) = OrthoSegment::between(pts[leg], pts[leg + 1]) else {
            return Ok(None);
        };
        let vertical = seg.axis == Axis::Vertical;
        let [lo, hi] = if vertical { runway.x } else { runway.y };
        let [mut near, mut far] = [lo - separation, hi + separation];
        if (seg.fixed - near).abs() > (seg.fixed - far).abs() {
            std::mem::swap(&mut near, &mut far);
        }
        for track in [near, far] {
            for p in &mut pts[leg..=leg + 1] {
                if vertical {
                    p.x = track;
                } else {
                    p.y = track;
                }
            }
            if accept(&pts, work)?
                && !matches!(
                    self.blockage(edge, contacts, &pts, work)?,
                    Blockage::Middle(_)
                )
            {
                return Ok(Some(pts));
            }
        }
        Ok(None)
    }
}

fn escape<'a>(
    points: impl Iterator<Item = &'a RoutePoint>,
    inside: impl Fn(Point) -> bool,
    work: &mut Work<'_>,
) -> LayoutResult<Option<usize>> {
    for (index, &point) in points.enumerate() {
        work.visit(1)?;
        if !inside(position(point)) {
            return Ok(Some(index));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NoopWorkControl;

    fn scene(bounds: &[Bounds], work: &mut Work<'_>) -> Runways {
        let runways = bounds
            .iter()
            .copied()
            .enumerate()
            .map(|(edge, bounds)| Runway {
                edge,
                bounds,
                loop_contact: None,
            })
            .collect();
        Runways {
            index: Bvh::build_with_work(runways, |r| r.bounds, work).unwrap(),
            native: true,
        }
    }

    #[test]
    fn escaping_a_fixed_runway_does_not_permit_reentry() {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let runway = Bounds {
            x: [8.0, 12.0],
            y: [-2.0, 40.0],
        };
        let contacts = [point([0.0, 0.0]), point([0.0, 10.0])];
        let middle = [[10.0, 0.0], [20.0, 0.0], [20.0, 10.0], [5.0, 10.0]]
            .map(|at| knot(point(at), Axis::Horizontal));
        let runways = scene(&[runway], &mut work);
        for (contacts, path) in [
            (contacts, middle),
            ([contacts[1], contacts[0]], {
                let mut reversed = middle;
                reversed.reverse();
                reversed
            }),
        ] {
            assert!(matches!(
                runways.blockage(1, contacts, &path, &mut work).unwrap(),
                Blockage::Middle(blocked) if blocked == runway
            ));
        }
        let mut split_exit = [
            knot(point([10.0, 0.0]), Axis::Horizontal),
            knot(point([11.0, 0.0]), Axis::Horizontal),
            middle[1],
            middle[2],
        ];
        for contacts in [
            [contacts[0], point([25.0, 10.0])],
            [point([25.0, 10.0]), contacts[0]],
        ] {
            assert!(matches!(
                runways
                    .blockage(1, contacts, &split_exit, &mut work)
                    .unwrap(),
                Blockage::FixedLead
            ));
            split_exit.reverse();
        }
    }

    #[test]
    fn runway_checks_distinguish_fixed_leads_from_middle_legs() {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let contacts = [point([0.0, 0.0]), point([84.0, 0.0])];
        let middle = [24.0, 60.0].map(|x| knot(point([x, 0.0]), Axis::Horizontal));
        let lead = Bounds {
            x: [0.0, 16.0],
            y: [-2.0, 6.0],
        };
        let shaft = Bounds {
            x: [35.0, 45.0],
            y: [-3.0, 3.0],
        };
        let check = |bounds: &[Bounds], middle: &[RoutePoint], work: &mut Work<'_>| {
            scene(bounds, work)
                .blockage(2, contacts, middle, work)
                .unwrap()
        };
        assert!(matches!(
            check(&[lead], &middle, &mut work),
            Blockage::FixedLead
        ));
        assert!(matches!(
            check(&[lead], &middle[..1], &mut work),
            Blockage::FixedLead
        ));
        let trapped = Bounds {
            x: [0.0, 30.0],
            ..lead
        };
        assert!(matches!(
            check(&[trapped], &middle, &mut work),
            Blockage::FixedLead
        ));
        assert!(
            matches!(check(&[trapped, shaft], &middle, &mut work), Blockage::Middle(b) if b == shaft)
        );
    }

    #[test]
    fn diagonal_runway_collision_requires_actual_segment_contact() {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let contacts = [point([63.0, 42.0]), point([141.0, 162.0])];
        let middle = contacts.map(|p| knot(p, Axis::Horizontal));
        let missed = Bounds {
            x: [126.0, 142.0],
            y: [38.0, 46.0],
        };
        let crossed = Bounds {
            x: [100.0, 104.0],
            y: [100.0, 104.0],
        };
        assert!(matches!(
            scene(&[missed], &mut work)
                .blockage(2, contacts, &middle, &mut work)
                .unwrap(),
            Blockage::Clear
        ));
        assert!(
            matches!(scene(&[crossed], &mut work).blockage(2, contacts, &middle, &mut work).unwrap(), Blockage::Middle(b) if b == crossed)
        );
        let corner = Bounds {
            x: [102.0, 106.0],
            y: [100.0, 104.0],
        };
        assert!(
            matches!(scene(&[corner], &mut work).blockage(2, contacts, &middle, &mut work).unwrap(), Blockage::Middle(b) if b == corner)
        );
    }

    #[test]
    fn sliding_a_three_leg_run_coalesces_split_collinear_knots() {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let contacts = [point([0.0, 0.0]), point([60.0, 100.0])];
        let runway = Bounds {
            x: [25.0, 35.0],
            y: [45.0, 55.0],
        };
        let path = [
            knot(point([10.0, 0.0]), Axis::Horizontal),
            knot(point([30.0, 0.0]), Axis::Horizontal),
            knot(point([30.0, 40.0]), Axis::Vertical),
            knot(point([30.0, 100.0]), Axis::Vertical),
            knot(point([50.0, 100.0]), Axis::Horizontal),
        ];
        let slid = scene(&[runway], &mut work)
            .slide(2, (contacts, &path), runway, 6.0, &mut work, |_, _| {
                Ok(true)
            })
            .unwrap()
            .unwrap();
        assert_eq!(slid.len(), 4);
        assert_eq!(slid[1].x, 19.0);
        assert_eq!(slid[2].x, 19.0);
    }

    #[test]
    fn runway_slide_skips_unmovable_outer_legs() {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let contacts = [point([0.0, 0.0]), point([80.0, 40.0])];
        let runway = Bounds {
            x: [15.0, 25.0],
            y: [-5.0, 5.0],
        };
        let path = [
            knot(point([10.0, 0.0]), Axis::Horizontal),
            knot(point([40.0, 0.0]), Axis::Horizontal),
            knot(point([40.0, 40.0]), Axis::Vertical),
            knot(point([70.0, 40.0]), Axis::Horizontal),
        ];
        assert!(
            scene(&[runway], &mut work)
                .slide(2, (contacts, &path), runway, 6.0, &mut work, |_, _| Ok(
                    true
                ))
                .unwrap()
                .is_none()
        );
    }
}
