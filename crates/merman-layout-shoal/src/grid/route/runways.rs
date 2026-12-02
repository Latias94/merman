//! Keep foreign shafts outside marker approaches without expanding the visibility graph.

use super::*;
use crate::MIN_MARKER_LEAD;
use crate::geom::{Bvh, BvhEntry};
use std::ops::ControlFlow::{Break, Continue};

struct Runway {
    edge: usize,
    bounds: Bounds,
}

pub(super) struct Runways(Bvh<Runway>);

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
                            ..s.marker
                        };
                        push(
                            &mut runways,
                            Runway {
                                edge: part.edge,
                                bounds: Bounds::marker(s.at, side, marker),
                            },
                        )?;
                    }
                }
            }
        }
        Ok(Self(Bvh::build_with_work(runways, |r| r.bounds, work)?))
    }

    pub(super) fn blockage(
        &self,
        edge: usize,
        contacts: [Point; 2],
        path: &[RoutePoint],
        work: &mut Work<'_>,
    ) -> LayoutResult<Blockage> {
        if self.0.items().is_empty() || path.is_empty() {
            return Ok(Blockage::Clear);
        }
        work.visit(path.len())?;
        let (start, end) = (position(path[0]), position(path[path.len() - 1]));
        let leads = [
            Bounds::between(contacts[0], start),
            Bounds::between(end, contacts[1]),
        ];
        let envelope = path[1..]
            .iter()
            .fold(Bounds::between(start, start), |mut e, &p| {
                e.include(position(p));
                e
            });
        let lead_hit = |b: Bounds| leads.iter().any(|&lead| b.overlaps(lead));
        let mut blockage = Blockage::Clear;
        let _ = self.0.visit(|entry| -> LayoutResult<_> {
            work.visit(1)?;
            let bounds = match entry {
                BvhEntry::Node(b) => return Ok(Continue(b.overlaps(envelope) || lead_hit(b))),
                BvhEntry::Item(r) if r.edge == edge => return Ok(Continue(true)),
                BvhEntry::Item(r) => r.bounds,
            };
            if lead_hit(bounds) {
                blockage = Blockage::FixedLead;
                if bounds.intersects_segment(start, start, false)
                    || bounds.intersects_segment(end, end, false)
                {
                    return Ok(Continue(true));
                }
            }
            if bounds.overlaps(envelope) {
                work.visit(path.len() - 1)?;
                if path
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NoopWorkControl;

    fn scene(bounds: &[Bounds], work: &mut Work<'_>) -> Runways {
        let runways = bounds
            .iter()
            .copied()
            .enumerate()
            .map(|(edge, bounds)| Runway { edge, bounds })
            .collect();
        Runways(Bvh::build_with_work(runways, |r| r.bounds, work).unwrap())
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
