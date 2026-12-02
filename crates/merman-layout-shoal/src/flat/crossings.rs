//! Count distinct pairs of crossing routing centerlines before interpolation by a painter.

use crate::geom::{count_crossing_pairs, push_crossing_segment};
use crate::work::{LayoutResult, Work, reserved};
use crate::{EdgeGeometry, Point, WorkError};

pub(super) fn pairs(edges: &[(u32, EdgeGeometry)], work: &mut Work<'_>) -> LayoutResult<u64> {
    pairs_up_to(edges, u64::MAX, work)
}

pub(super) fn pairs_up_to(
    edges: &[(u32, EdgeGeometry)],
    limit: u64,
    work: &mut Work<'_>,
) -> LayoutResult<u64> {
    edge_pairs(edges.iter().map(|(_, e)| e), limit, work)
}

pub(super) fn pairs_output(
    edges: &[EdgeGeometry],
    limit: u64,
    work: &mut Work<'_>,
) -> LayoutResult<u64> {
    edge_pairs(edges.iter(), limit, work)
}

fn edge_pairs<'a>(
    edges: impl ExactSizeIterator<Item = &'a EdgeGeometry> + Clone,
    limit: u64,
    work: &mut Work<'_>,
) -> LayoutResult<u64> {
    if edges.len() < 2 || limit == 0 {
        return Ok(0);
    }
    let edge_count = edges.len();
    u32::try_from(edge_count).map_err(|_| WorkError::ArithmeticOverflow)?;
    work.charge(edge_count)?;
    let count = edges
        .clone()
        .try_fold(0usize, |n, e| {
            n.checked_add(e.points.len().saturating_sub(1))
        })
        .ok_or(WorkError::ArithmeticOverflow)?;
    work.charge(count)?;
    let mut segments = reserved(count)?;
    let point = |k: crate::RoutePoint| Point { x: k.x, y: k.y };
    for (id, edge) in edges.enumerate() {
        for pair in edge.points.windows(2) {
            push_crossing_segment(&mut segments, id as u32, point(pair[0]), point(pair[1]))?;
        }
    }
    count_crossing_pairs(&segments, edge_count, limit, false, |_, _, _| true, work)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::CrossingLeg;
    use crate::{Axis, NoopWorkControl, RoutePoint, Side, WorkControl};

    fn route(points: &[(f64, f64)]) -> EdgeGeometry {
        EdgeGeometry {
            points: points
                .iter()
                .map(|&(x, y)| RoutePoint::new(x, y, Axis::Vertical))
                .collect(),
            ports: (Side::Bottom, Side::Top),
            label_center: None,
            start_label_center: None,
            end_label_center: None,
            shared_bus: false,
            corridor_clearance: 0.0,
            reversed_for_ranking: false,
        }
    }

    #[derive(Default)]
    struct Meter(usize);

    impl WorkControl for Meter {
        fn check(&mut self) -> Result<(), WorkError> {
            Ok(())
        }
        fn charge(&mut self, units: usize) -> Result<(), WorkError> {
            self.0 += units;
            Ok(())
        }
    }

    #[test]
    fn counts_each_crossing_pair_once_and_ignores_common_endpoints() {
        let g = [
            (0, route(&[(0.0, 3.0), (8.0, 3.0)])),
            (1, route(&[(2.0, 5.0), (3.0, 0.0), (5.0, 5.0)])),
            (2, route(&[(0.0, 3.0), (-1.0, 6.0)])),
        ];
        assert_eq!(pairs(&g, &mut Work::new(&mut NoopWorkControl)).unwrap(), 1);
    }

    #[test]
    fn collinear_subdivision_at_a_crossing_preserves_the_count() {
        let diagonal = route(&[(-4.0, -4.0), (4.0, 4.0)]);
        let other = route(&[(-4.0, 4.0), (4.0, -4.0)]);
        let count = |edges: &[EdgeGeometry]| {
            pairs_output(edges, u64::MAX, &mut Work::new(&mut NoopWorkControl)).unwrap()
        };
        assert_eq!(count(&[diagonal, other]), 1);
        assert_eq!(
            count(&[
                route(&[(-4.0, -4.0), (0.0, 0.0), (4.0, 4.0)]),
                route(&[(-4.0, 4.0), (0.0, 0.0), (4.0, -4.0)]),
            ]),
            1
        );
    }

    #[test]
    fn shared_segments_credit_each_crossing_edge_pair_once() {
        let edges = [
            (0, route(&[(0., 0.), (0., 10.), (0., 0.), (0., 10.)])),
            (1, route(&[(0., 0.), (0., 10.)])),
            (2, route(&[(0., 5.), (0., 10.)])),
            (3, route(&[(-4., 2.), (4., 2.), (4., 7.), (-4., 7.)])),
            (4, route(&[(4., 7.), (-4., 7.)])),
            (5, route(&[(0., 10.), (2., 12.)])),
        ];
        assert_eq!(
            pairs(&edges, &mut Work::new(&mut NoopWorkControl)).unwrap(),
            6
        );
    }

    #[test]
    fn shared_trunk_avoids_pairwise_work_and_still_crosses_a_foreign_edge() {
        let count = 512;
        let mut edges: Vec<_> = (0..count)
            .map(|edge| {
                let ends = if edge % 2 == 0 {
                    [(0., 0.), (0., 10.)]
                } else {
                    [(0., 10.), (0., 0.)]
                };
                (edge, route(&ends))
            })
            .collect();
        edges.push((count, route(&[(-10., 5.), (10., 5.)])));
        let mut meter = Meter::default();
        let mut work = Work::new(&mut meter);
        assert_eq!(pairs(&edges, &mut work), Ok(u64::from(count)));
        work.finish().unwrap();
        assert!(meter.0 <= 32_000, "{}", meter.0);
    }

    #[test]
    fn radial_groups_match_pairwise_crossings_with_foreign_edges() {
        let mut edges: Vec<_> = (0..500)
            .map(|id| {
                let leaf = (2.0 * f64::from(id), 4.0);
                let center = (500.0, 20.0);
                let points = if id % 2 == 0 {
                    [leaf, center]
                } else {
                    [center, leaf]
                };
                (id, route(&points))
            })
            .collect();
        edges.extend([
            (500, route(&[(0., 12.), (500., 12.)])),
            (501, route(&[(750., 2.), (700., 34.)])),
            (502, route(&[(500., 20.), (250., 12.)])),
        ]);
        let segment = |edge: &EdgeGeometry| CrossingLeg {
            start: Point {
                x: edge.points[0].x,
                y: edge.points[0].y,
            },
            end: Point {
                x: edge.points[1].x,
                y: edge.points[1].y,
            },
            next: None,
        };
        let mut expected = 0;
        for (i, (_, edge)) in edges.iter().enumerate() {
            for (_, peer) in &edges[i + 1..] {
                expected += u64::from(segment(edge).crossing(segment(peer)).is_some());
            }
        }
        assert!(expected > 0);
        let mut meter = Meter::default();
        let mut work = Work::new(&mut meter);
        assert_eq!(pairs(&edges, &mut work).unwrap(), expected);
        work.finish().unwrap();
        assert!(meter.0 < 60_000, "{}", meter.0);
    }

    #[test]
    fn indexed_grid_keeps_only_crossings_in_the_same_band() {
        let count = 192u32;
        for transpose in [false, true] {
            let oriented = |points: &[(f64, f64)]| {
                let points: Vec<_> = points
                    .iter()
                    .map(|&(x, y)| if transpose { (y, x) } else { (x, y) })
                    .collect();
                route(&points)
            };
            let width = f64::from(count) * 4.;
            let mut edges = Vec::new();
            for band in 0..count {
                let i = f64::from(band);
                let y = i * 4. - 1.;
                let x = width / 2. + i;
                let middle = if band == 0 { -0.0 } else { y + 1. };
                edges.push((band * 2, oriented(&[(i * 2., middle), (width, middle)])));
                edges.push((band * 2 + 1, oriented(&[(x, y), (x, y + 2.)])));
            }
            let far = width.powi(3);
            edges.push((count * 2, oriented(&[(far, 0.), (far, 2.)])));
            let mut control = NoopWorkControl;
            let mut work = Work::new(&mut control);
            assert_eq!(pairs(&edges, &mut work).unwrap(), u64::from(count));
            work.finish().unwrap();
        }
    }

    #[test]
    fn indexed_fans_keep_distinct_owners_at_equal_numeric_starts() {
        let count = 128u32;
        let mut edges = Vec::new();
        for band in 0..count {
            let id = band * 5;
            let y = f64::from(band) * 4.;
            let a = (-0.0, y);
            let b = (256., y + 2.);
            edges.extend([
                (id, route(&[a, b, a, b])),
                (id + 1, route(&[a, b])),
                (id + 2, route(&[(0.0, y), b])),
                (id + 3, route(&[(0.0, y + 2.), (256., y)])),
                (id + 4, route(&[(0.0, y), (-0.0, y), (256., y)])),
            ]);
        }
        edges.push((count * 5, route(&[(1e9, 0.), (1e9, 2.)])));

        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        assert_eq!(pairs(&edges, &mut work).unwrap(), u64::from(count) * 3);
        work.finish().unwrap();
    }

    #[test]
    fn dense_crossing_pairs_deduplicate_and_stop_at_the_comparison_limit() {
        let n = 192u32;
        let edges: Vec<_> = (0..n)
            .flat_map(|i| {
                let i = f64::from(i);
                [
                    route(&[(0., i + 1.), (400., i + 1.), (0., i + 1.)]),
                    route(&[(i + 1., 0.), (i + 1., 400.)]),
                ]
            })
            .enumerate()
            .map(|(i, e)| (i as u32, e))
            .collect();
        let measure = |limit| {
            let mut meter = Meter::default();
            let mut work = Work::new(&mut meter);
            let count = pairs_up_to(&edges, limit, &mut work).unwrap();
            work.finish().unwrap();
            (count, meter.0)
        };
        let (all, full_work) = measure(u64::MAX);
        let (limited, limited_work) = measure(3);
        assert_eq!(all, u64::from(n) * u64::from(n));
        assert_eq!(limited, 3);
        assert!(
            limited_work * 2 < full_work,
            "{limited_work} vs {full_work}"
        );
    }
}
