use super::*;
use crate::model::Point;
use crate::work::{LayoutError, NoopWorkControl, WorkControl, WorkError};

fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn point(x: f64, y: f64) -> RoutePoint {
    RoutePoint::new(x, y, Axis::Horizontal)
}

fn request(start: (f64, f64), end: (f64, f64)) -> OrthoRequest {
    OrthoRequest {
        start: point(start.0, start.1),
        end: point(end.0, end.1),
        start_side: None,
        end_side: None,
        bounds: None,
    }
}

fn draw(router: &mut OrthoRouter, request: OrthoRequest) -> Option<Vec<RoutePoint>> {
    router
        .route(request, &mut Work::new(&mut NoopWorkControl))
        .unwrap()
}

fn assert_clear(path: &[RoutePoint], request: OrthoRequest, walls: &[Rect], margin: f64) {
    assert_eq!(path.first(), Some(&request.start));
    assert_eq!(path.last(), Some(&request.end));
    for segment in path.windows(2) {
        let [a, b] = [segment[0], segment[1]];
        assert_ne!(Point { x: a.x, y: a.y }, Point { x: b.x, y: b.y });
        assert!(a.x == b.x || a.y == b.y, "nonorthogonal leg {segment:?}");
        if let Some(r) = request.bounds {
            for p in [a, b] {
                assert!((r.x..=r.x + r.width).contains(&p.x));
                assert!((r.y..=r.y + r.height).contains(&p.y));
            }
        }
        for r in walls {
            let (x0, x1) = (r.x - margin, r.x + r.width + margin);
            let (y0, y1) = (r.y - margin, r.y + r.height + margin);
            let hit = if a.x == b.x {
                x0 < a.x && a.x < x1 && a.y.min(b.y).max(y0) < a.y.max(b.y).min(y1)
            } else {
                y0 < a.y && a.y < y1 && a.x.min(b.x).max(x0) < a.x.max(b.x).min(x1)
            };
            assert!(!hit, "{segment:?} enters {r:?} with margin {margin}");
        }
    }
}

fn maze() -> ([Rect; 3], OrthoRequest) {
    let walls = [
        rect(25.0, -10.0, 8.0, 49.0),
        rect(55.0, 22.0, 8.0, 48.0),
        rect(75.0, -10.0, 8.0, 48.0),
    ];
    let request = OrthoRequest {
        start_side: Some(Side::Right),
        end_side: Some(Side::Left),
        bounds: Some(rect(0.0, 0.0, 100.0, 60.0)),
        ..request((5.0, 25.0), (95.0, 25.0))
    };
    (walls, request)
}

#[test]
fn direct_and_single_turn_keep_both_fixed_knots() {
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut router = OrthoRouter::new(&[], 4.0, 3, &mut work).unwrap();
    let start = RoutePoint::gap_boundary(2.0, 3.0, Axis::Horizontal);
    let end = RoutePoint::gap_boundary(12.0, 13.0, Axis::Vertical);
    let req = OrthoRequest {
        start,
        end,
        start_side: Some(Side::Right),
        end_side: Some(Side::Top),
        bounds: None,
    };
    assert_eq!(
        draw(&mut router, req).unwrap(),
        vec![start, point(12.0, 3.0), end]
    );
    let end = RoutePoint::gap_boundary(12.0, 3.0, Axis::Horizontal);
    assert_eq!(
        draw(&mut router, OrthoRequest { end, ..req }).unwrap(),
        vec![start, end]
    );
}

#[test]
fn takes_multiple_turns_between_alternating_walls_deterministically() {
    let (mut walls, request) = maze();
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut router =
        OrthoRouter::new(&walls, 4.0, DEFAULT_MAX_ORTHO_GRID_NODES, &mut work).unwrap();
    let first = draw(&mut router, request).unwrap();
    assert!(first.len() >= 8, "{first:?}");
    assert_clear(&first, request, &walls, 2.0);
    assert_eq!(draw(&mut router, request), Some(first.clone()));
    walls.reverse();
    let mut router =
        OrthoRouter::new(&walls, 4.0, DEFAULT_MAX_ORTHO_GRID_NODES, &mut work).unwrap();
    assert_eq!(draw(&mut router, request), Some(first));
}

#[test]
fn vertex_cap_declines_search_and_leaves_the_router_available() {
    let wall = [rect(10.0, -4.0, 4.0, 8.0)];
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let blocked = request((0.0, 0.0), (30.0, 0.0));
    let mut capped = OrthoRouter::new(&wall, 4.0, 4, &mut work).unwrap();
    assert_eq!(draw(&mut capped, blocked), None);
    assert_eq!(capped.visibility[0].grid.nodes.len(), 4);
    let direct = request((0.0, 14.0), (30.0, 14.0));
    assert_eq!(
        draw(&mut capped, direct),
        Some(vec![direct.start, direct.end])
    );
    let mut available =
        OrthoRouter::new(&wall, 4.0, DEFAULT_MAX_ORTHO_GRID_NODES, &mut work).unwrap();
    assert_clear(&draw(&mut available, blocked).unwrap(), blocked, &wall, 2.0);
    let mut disabled = OrthoRouter::new(&wall, 4.0, 0, &mut work).unwrap();
    assert_eq!(draw(&mut disabled, direct), None);
}

#[test]
fn vertex_cap_preserves_a_quick_route_with_trail_cost() {
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let cap = 2;
    let mut router = OrthoRouter::new(&[], 4.0, cap, &mut work).unwrap();
    let req = OrthoRequest {
        start_side: Some(Side::Right),
        end_side: Some(Side::Left),
        bounds: Some(rect(-5.0, -5.0, 30.0, 10.0)),
        ..request((0.0, 0.0), (20.0, 0.0))
    };
    let direct = vec![req.start, req.end];
    assert_eq!(draw(&mut router, req).as_ref(), Some(&direct));
    assert!(router.visibility[0].grid.nodes.is_empty());

    router.record_route(&direct, &mut work).unwrap();
    let path = draw(&mut router, req);
    // The left frame edge intersects the top, center, and bottom runs.
    assert_eq!(router.visibility[0].grid.nodes.len(), cap);
    assert_eq!(path, Some(direct));
}

#[test]
fn out_of_bounds_obstacles_do_not_add_vertices_to_a_guarded_span() {
    let (walls, req) = maze();
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut local = OrthoRouter::new(&walls, 4.0, DEFAULT_MAX_ORTHO_GRID_NODES, &mut work).unwrap();
    let path = draw(&mut local, req).unwrap();
    let cap = local.visibility[0].grid.nodes.len();
    let mut scene = walls.to_vec();
    scene.extend((0..128).map(|i| {
        let p = f64::from(i) * 9.0 + 300.0;
        rect(p, p, 4.0, 5.0)
    }));
    let mut router = OrthoRouter::new(&scene, 4.0, cap, &mut work).unwrap();
    assert_eq!(draw(&mut router, req), Some(path));
    assert_eq!(router.visibility[0].grid.nodes.len(), cap);
}

#[test]
fn implicit_search_window_saturates_without_losing_a_local_straight() {
    let half = f64::MAX / 2.0;
    let walls = [
        rect(-f64::MAX, 10.0, half, 5.0),
        rect(half, 10.0, half, 5.0),
    ];
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut router =
        OrthoRouter::new(&walls, 0.0, DEFAULT_MAX_ORTHO_GRID_NODES, &mut work).unwrap();
    let req = request((0.0, 0.0), (1.0, 0.0));
    for pad in [1.0, half] {
        let window = router
            .obstacles
            .window(at(req.start), at(req.end), pad)
            .unwrap();
        assert_eq!(window.x, [-f64::MAX, f64::MAX]);
    }
    assert_eq!(draw(&mut router, req), Some(vec![req.start, req.end]));
}

#[test]
fn scoped_events_keep_touching_rays_and_disjoint_runs_in_sweep_order() {
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let obstacles = Obstacles::new(&[], &[], 0.0, &mut work).unwrap();
    let h = |fixed, min, max| OrthoSegment {
        axis: Axis::Horizontal,
        fixed,
        min,
        max,
    };
    let v = |fixed, min, max| OrthoSegment {
        axis: Axis::Vertical,
        fixed,
        min,
        max,
    };
    let corridors = [
        h(4.0, 0.0, 2.0),
        h(4.0, 4.0, 6.0),
        h(4.0, 8.0, 10.0),
        h(1.0, 0.0, 10.0),
        h(7.0, 3.0, 7.0),
        h(8.0, 3.0, 9.0),
        v(3.0, 0.0, 1.0),
        v(3.0, 4.0, 7.0),
        v(3.0, 8.0, 10.0),
        v(9.0, 8.0, 10.0),
    ];
    let anchors = [Point { x: 3.0, y: 4.0 }, Point { x: 9.0, y: 7.0 }];
    let rays = [
        h(4.0, 2.0, 8.0),
        v(3.0, 1.0, 4.0),
        h(7.0, 9.0, 9.0),
        v(9.0, 5.0, 7.0),
    ];
    let bounds = Bounds::new(rect(0.0, 0.0, 12.0, 12.0)).unwrap();
    let mut grid = Grid::default();
    for (cap, reverse, expected) in [
        (12, false, GridBuild::ExceedsCap),
        (13, false, GridBuild::Ready([6, 9])),
        (13, true, GridBuild::Ready([9, 6])),
    ] {
        let mut rays = rays;
        let mut query = GridQuery {
            bounds,
            guarded: true,
            anchors,
            rays: &mut rays,
            cap,
        };
        if reverse {
            query.anchors.reverse();
            query.rays.reverse();
        }
        assert_eq!(
            grid.build(&corridors, &obstacles, query, &mut work)
                .unwrap(),
            expected,
        );
        assert_eq!(grid.nodes.len(), cap);
        // The source ray connects three static horizontal pieces. The zero-length
        // target ray still intersects its vertical ray at the shared sweep position.
        assert_eq!(
            grid.nodes[6].neighbor_slots(),
            [Some(2), None, Some(5), Some(7)]
        );
        assert_eq!(grid.nodes[9].neighbor_slots(), [None; 4]);
        // Disjoint runs on either axis do not acquire a link across their gap.
        assert_eq!(grid.nodes[7].neighbor_slots()[1..=3], [None, Some(6), None]);
        assert_eq!(grid.nodes[8].neighbor_slots(), [None, Some(10), None, None]);
    }
}

#[test]
fn parallel_spans_can_take_a_separate_track_without_static_walls() {
    let spans = [0.0, 1.0].map(|y| OrthogonalSpan {
        start: (RoutePoint::new(0.0, y, Axis::Horizontal), Side::Right),
        end: (RoutePoint::new(80.0, y, Axis::Horizontal), Side::Left),
    });
    let routes = route_spans(
        &SpanRouteRequest {
            bounds: Some(rect(-20.0, -20.0, 120.0, 40.0)),
            parallel_spacing: 8.0,
            ..SpanRouteRequest::new(&[], &spans, 4.0)
        },
        &mut NoopWorkControl,
    )
    .unwrap();
    assert_eq!(
        routes[0].as_deref().unwrap(),
        [spans[0].start.0, spans[0].end.0]
    );
    let second = routes[1].as_deref().unwrap();
    assert_eq!(second.first(), Some(&spans[1].start.0));
    assert_eq!(second.last(), Some(&spans[1].end.0));
    assert!(
        second
            .windows(2)
            .all(|pair| { pair[0].y != pair[1].y || pair[0].y.abs() >= 8.0 }),
        "{second:?}"
    );
    let resume = |tracks| {
        let mut control = CheckLimit::default();
        let resumed = route_spans(
            &SpanRouteRequest {
                bounds: Some(rect(-20.0, -20.0, 120.0, 40.0)),
                parallel_spacing: 8.0,
                trails: tracks,
                ..SpanRouteRequest::new(&[], &spans[1..], 4.0)
            },
            &mut control,
        )
        .unwrap();
        assert_eq!(resumed, routes[1..]);
        control.units
    };
    let track = routes[0].as_deref().unwrap();
    let regular: &[&[RoutePoint]] = &[track];
    let with_degenerate: &[&[RoutePoint]] = &[&[], &track[..1], track];
    assert_eq!(resume(with_degenerate), resume(regular) + 2);
}

#[test]
fn initial_parallel_tracks_have_order_independent_geometry_and_bounded_work() {
    let span = OrthogonalSpan {
        start: (point(0.0, 0.0), Side::Right),
        end: (point(80.0, 0.0), Side::Left),
    };
    for count in [256_usize, 2048] {
        let tracks: Vec<_> = (0..count)
            .map(|index| {
                let y = 2.0 * index as f64;
                [point(-10.0, y), point(90.0, y)]
            })
            .collect();
        let route = |tracks: Vec<&[RoutePoint]>| {
            let mut control = CheckLimit {
                budget: Some(count as u64 * (3 * (u64::from(count.ilog2()) + 1) + 8) + 16_384),
                ..Default::default()
            };
            let result = route_spans(
                &SpanRouteRequest {
                    bounds: Some(rect(-20.0, -20.0, 120.0, 40.0)),
                    parallel_spacing: 8.0,
                    trails: &tracks,
                    ..SpanRouteRequest::new(&[], &[span], 4.0)
                },
                &mut control,
            )
            .unwrap();
            assert!(result[0].as_ref().is_some_and(|path| path.len() > 2));
            (result, control.units)
        };
        let ascending = route(tracks.iter().map(|track| track.as_slice()).collect());
        let descending = route(tracks.iter().rev().map(|track| track.as_slice()).collect());
        let shuffled = route(
            (0..count)
                .map(|slot| tracks[(slot * 73 + 19) % count].as_slice())
                .collect(),
        );
        assert_eq!(ascending, descending);
        assert_eq!(ascending, shuffled);
    }
}

#[test]
fn bounds_and_lead_directions_are_hard_constraints() {
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let walls = [rect(15.0, -100.0, 3.0, 200.0)];
    let mut router =
        OrthoRouter::new(&walls, 4.0, DEFAULT_MAX_ORTHO_GRID_NODES, &mut work).unwrap();
    let req = request((0.0, 0.0), (30.0, 0.0));
    let blocked = OrthoRequest {
        bounds: Some(rect(0.0, -10.0, 30.0, 20.0)),
        ..req
    };
    assert_eq!(draw(&mut router, blocked), None);
    assert_eq!(draw(&mut router, request((14.0, 0.0), (30.0, 0.0))), None);

    let mut router = OrthoRouter::new(&[], 4.0, DEFAULT_MAX_ORTHO_GRID_NODES, &mut work).unwrap();
    let facing_away = OrthoRequest {
        start_side: Some(Side::Left),
        end_side: Some(Side::Right),
        ..req
    };
    let path = draw(&mut router, facing_away).unwrap();
    assert!(path.len() >= 4);
    assert!(path[1].x <= path[0].x);
    assert!(path[path.len() - 2].x >= path[path.len() - 1].x);
    assert_clear(&path, facing_away, &[], 2.0);
}

#[test]
fn recorded_crossings_and_overlap_change_the_preferred_path() {
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut router = OrthoRouter::new(&[], 4.0, DEFAULT_MAX_ORTHO_GRID_NODES, &mut work).unwrap();
    let req = request((0.0, 0.0), (20.0, 20.0));
    assert_eq!(draw(&mut router, req).unwrap()[1].x, 0.0);
    router
        .record_route(&[point(-5.0, 10.0), point(5.0, 10.0)], &mut work)
        .unwrap();
    let path = draw(&mut router, req).unwrap();
    assert_eq!((path[1].x, path[1].y), (20.0, 0.0));

    let req = request((0.0, 0.0), (200.0, 0.0));
    router
        .record_route(&[req.start, point(100.0, 0.0), req.end], &mut work)
        .unwrap();
    let path = draw(&mut router, req).unwrap();
    assert!(path.len() >= 4);
    assert!(path[1].y != 0.0);
    assert_clear(&path, req, &[], 0.0);
}

#[test]
fn a_crossing_at_a_grid_vertex_is_charged_in_both_directions() {
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let walls = [rect(48.0, 6.0, 4.0, 2.0)];
    let mut router =
        OrthoRouter::new(&walls, 4.0, DEFAULT_MAX_ORTHO_GRID_NODES, &mut work).unwrap();
    for far in [1.0, 1.5] {
        router
            .record_route(
                &[point(46.0, -1.0), point(46.0, 0.0), point(46.0, far)],
                &mut work,
            )
            .unwrap();
    }
    for (a, b) in [(0.0, 100.0), (100.0, 0.0)] {
        let req = OrthoRequest {
            bounds: Some(rect(0.0, -3.0, 100.0, 15.0)),
            ..request((a, 0.0), (b, 0.0))
        };
        let path = draw(&mut router, req).unwrap();
        assert_clear(&path, req, &walls, 2.0);
        assert_eq!(path.len(), 4, "{path:?}");
        assert!(path[1].y <= -1.0 || path[1].y >= 1.5, "{path:?}");
    }
}

#[test]
fn search_cannot_avoid_crossing_cost_with_an_immediate_backtrack() {
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let obstacles = Obstacles::new(&[], &[], 0.0, &mut work).unwrap();
    let bounds = Bounds::new(rect(-1.0, -100.0, 102.0, 200.0)).unwrap();
    let req = request((0.0, 0.0), (100.0, 0.0));
    let anchors = [at(req.start), at(req.end)];
    let seeds = anchors.map(|anchor| [(Axis::Horizontal, anchor), (Axis::Vertical, anchor)]);
    let [a, b, c, d, ..] = obstacles
        .rays(seeds.as_flattened(), bounds, &mut work)
        .unwrap();
    let [start_rays, end_rays] = [[a.unwrap(), b.unwrap()], [c.unwrap(), d.unwrap()]];
    let mut rays = [start_rays[0], start_rays[1], end_rays[0], end_rays[1]];
    let spur = [
        OrthoSegment::between(point(50.0, 1.0), point(51.0, 1.0)).unwrap(),
        OrthoSegment::between(point(50.0, 0.0), point(50.0, 1.0)).unwrap(),
    ];
    let mut grid = Grid::default();
    let GridBuild::Ready(terminals) = grid
        .build(
            &spur,
            &obstacles,
            GridQuery {
                bounds,
                guarded: true,
                anchors,
                rays: &mut rays,
                cap: DEFAULT_MAX_ORTHO_GRID_NODES,
            },
            &mut work,
        )
        .unwrap()
    else {
        panic!("expected both terminals on the visibility grid");
    };
    let mut trails = Trails::default();
    for _ in 0..2 {
        trails
            .record(&[point(50.0, -1.0), point(50.0, 2.0)], &mut work)
            .unwrap();
    }
    let goal = search::Goal::new(anchors[1], end_rays, req.end_side);
    let (path, cost) = Search::default()
        .route(
            (&grid, terminals, None),
            req,
            &goal,
            &trails,
            (f64::INFINITY, usize::MAX, false),
            &mut work,
        )
        .unwrap()
        .unwrap();
    assert_eq!(path, [req.start, req.end]);
    assert_eq!(cost, 260.0);
}

#[test]
fn channel_projects_obstacles_along_the_whole_run() {
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let walls = [rect(20.0, 0.0, 5.0, 5.0), rect(70.0, 20.0, 5.0, 10.0)];
    let router = OrthoRouter::new(&walls, 4.0, DEFAULT_MAX_ORTHO_GRID_NODES, &mut work).unwrap();
    let run = OrthoSegment {
        axis: Axis::Horizontal,
        fixed: 12.0,
        min: 0.0,
        max: 100.0,
    };
    assert_eq!(
        router.channel(run, None, &mut work).unwrap(),
        Some([7.0, 18.0])
    );
    assert_eq!(
        router
            .channel(run, Some(rect(0.0, 8.0, 100.0, 8.0)), &mut work)
            .unwrap(),
        Some([8.0, 16.0])
    );
    assert_eq!(
        router
            .channel(OrthoSegment { fixed: 5.0, ..run }, None, &mut work)
            .unwrap(),
        None
    );
}

#[derive(Default)]
struct CheckLimit {
    checks: usize,
    limit: Option<usize>,
    units: u64,
    budget: Option<u64>,
}

impl WorkControl for CheckLimit {
    fn check(&mut self) -> Result<(), WorkError> {
        if self.limit == Some(self.checks) {
            return Err(WorkError::Interrupted);
        }
        self.checks += 1;
        Ok(())
    }

    fn charge(&mut self, units: u64) -> Result<(), WorkError> {
        if self
            .budget
            .is_some_and(|budget| units > budget - self.units)
        {
            return Err(WorkError::Interrupted);
        }
        self.units += units;
        Ok(())
    }
}

#[test]
fn cancellation_propagates_at_multiple_phases_and_a_query_can_retry() {
    let (walls, request) = maze();
    let build = || {
        OrthoRouter::new(
            &walls,
            4.0,
            DEFAULT_MAX_ORTHO_GRID_NODES,
            &mut Work::new(&mut NoopWorkControl),
        )
        .unwrap()
    };
    let mut control = CheckLimit::default();
    let path = build()
        .route(request, &mut Work::new(&mut control))
        .unwrap()
        .unwrap();
    assert!(control.checks >= 6);
    for limit in [
        0,
        control.checks / 3,
        control.checks * 2 / 3,
        control.checks - 1,
    ] {
        let mut router = build();
        let mut control = CheckLimit {
            limit: Some(limit),
            ..CheckLimit::default()
        };
        assert_eq!(
            router.route(request, &mut Work::new(&mut control)),
            Err(LayoutError::Work(WorkError::Interrupted)),
            "cancellation at check {limit}"
        );
        assert_eq!(draw(&mut router, request), Some(path.clone()));
    }
}

#[test]
fn cancelling_route_registration_leaves_no_partial_trail() {
    let build = || {
        OrthoRouter::new(
            &[],
            4.0,
            DEFAULT_MAX_ORTHO_GRID_NODES,
            &mut Work::new(&mut NoopWorkControl),
        )
        .unwrap()
    };
    let req = request((0.0, 0.0), (200.0, 0.0));
    let trail = [req.start, req.end, point(200.0, 15.0)];
    let mut observed = CheckLimit::default();
    build()
        .record_route(&trail, &mut Work::new(&mut observed))
        .unwrap();
    let mut limited = CheckLimit {
        limit: Some(observed.checks - 1),
        ..CheckLimit::default()
    };
    let mut router = build();
    assert_eq!(
        router.record_route(&trail, &mut Work::new(&mut limited)),
        Err(LayoutError::Work(WorkError::Interrupted))
    );
    assert_eq!(draw(&mut router, req), Some(vec![req.start, req.end]));
    router
        .record_route(&trail, &mut Work::new(&mut NoopWorkControl))
        .unwrap();
    assert_eq!(draw(&mut router, req).unwrap().len(), 4);
}

#[test]
fn measured_batch_keeps_holes_and_accounts_for_earlier_spans() {
    let bounds = rect(-10.0, -40.0, 220.0, 80.0);
    let walls = [rect(70.0, 16.0, 12.0, 8.0)];
    let start = RoutePoint::gap_boundary(0.0, 0.0, Axis::Horizontal);
    let end = RoutePoint::gap_boundary(200.0, 0.0, Axis::Horizontal);
    let clear = OrthogonalSpan {
        start: (start, Side::Right),
        end: (end, Side::Left),
    };
    let blocked = OrthogonalSpan {
        start: (point(75.0, 20.0), Side::Right),
        ..clear
    };
    let route = |control: &mut CheckLimit| {
        route_spans(
            &SpanRouteRequest {
                bounds: Some(bounds),
                ..SpanRouteRequest::new(&walls, &[clear, blocked, clear], 4.0)
            },
            control,
        )
    };
    let mut observed = CheckLimit::default();
    let paths = route(&mut observed).unwrap();
    assert_eq!(paths.len(), 3);
    assert_eq!(paths[0], Some(vec![start, end]));
    assert_eq!(paths[1], None);
    let detour = paths[2].as_ref().expect("a less costly parallel span");
    assert!(detour.len() > 2);
    assert_clear(
        detour,
        OrthoRequest {
            start,
            end,
            start_side: Some(Side::Right),
            end_side: Some(Side::Left),
            bounds: Some(bounds),
        },
        &walls,
        2.0,
    );
    let mut limited = CheckLimit {
        limit: Some(observed.checks - 1),
        ..CheckLimit::default()
    };
    assert_eq!(
        route(&mut limited),
        Err(LayoutError::Work(WorkError::Interrupted))
    );
}

#[test]
fn shared_wall_grid_routes_a_batch_with_bounded_work() {
    let walls: Vec<_> = (0..6)
        .flat_map(|row| {
            (0..5).map(move |col| rect(f64::from(col) * 34.0, f64::from(row) * 36.0, 20.0, 20.0))
        })
        .collect();
    let requests: Vec<_> = (0..12)
        .map(|index| {
            let row = f64::from(index / 3) * 36.0;
            let col = index % 3;
            OrthoRequest {
                start: point(f64::from(col) * 34.0 + 10.0, row + 22.0),
                end: point(f64::from((col + 2) % 5) * 34.0 + 10.0, row + 70.0),
                start_side: Some(Side::Bottom),
                end_side: Some(Side::Top),
                bounds: Some(rect(-18.0, -18.0, 192.0, 240.0)),
            }
        })
        .collect();
    let spans: Vec<_> = requests
        .iter()
        .map(|req| OrthogonalSpan {
            start: (req.start, Side::Bottom),
            end: (req.end, Side::Top),
        })
        .collect();
    let mut meter = CheckLimit::default();
    let paths = route_spans(
        &SpanRouteRequest {
            bounds: requests[0].bounds,
            parallel_spacing: 10.0,
            ..SpanRouteRequest::new(&walls, &spans, 4.0)
        },
        &mut meter,
    )
    .unwrap();
    for (path, req) in paths.iter().zip(requests) {
        assert_clear(path.as_ref().expect("a separate route"), req, &walls, 2.0);
    }
    assert!(meter.units <= 65_000, "{} work units", meter.units);
}

#[test]
fn fixed_polyline_spans_take_a_clear_diagonal_and_keep_blocked_detours() {
    let start = RoutePoint::gap_boundary(0.0, 0.0, Axis::Horizontal);
    let end = RoutePoint::gap_boundary(40.0, 40.0, Axis::Horizontal);
    let bounds = rect(-10.0, -10.0, 60.0, 60.0);
    let span = OrthogonalSpan {
        start: (start, Side::Right),
        end: (end, Side::Left),
    };
    let route = |wall| {
        route_spans(
            &SpanRouteRequest {
                bounds: Some(bounds),
                routing: RoutingStyle::Polyline,
                ..SpanRouteRequest::new(&[wall], &[span], 4.0)
            },
            &mut NoopWorkControl,
        )
        .unwrap()
        .pop()
        .flatten()
        .unwrap()
    };
    assert_eq!(route(rect(5.0, 30.0, 5.0, 5.0)), [start, end]);
    let blocker = rect(16.0, 19.0, 1.0, 4.0);
    let detour = route(blocker);
    assert!(detour.len() > 2);
    assert_clear(
        &detour,
        OrthoRequest {
            start,
            end,
            start_side: Some(Side::Right),
            end_side: Some(Side::Left),
            bounds: Some(bounds),
        },
        &[blocker],
        2.0,
    );
}

#[test]
fn finite_obstacles_with_collapsed_extents_or_overflowing_halos_report_precision() {
    let x = 2.0_f64.powi(54);
    let spans = [OrthogonalSpan {
        start: (point(x - 4.0, 0.0), Side::Right),
        end: (point(x + 4.0, 8.0), Side::Left),
    }];
    let route = |wall, gap| {
        route_spans(
            &SpanRouteRequest {
                routing: RoutingStyle::Polyline,
                ..SpanRouteRequest::new(&[wall], &spans, gap)
            },
            &mut NoopWorkControl,
        )
    };
    for wall in [rect(x, 0.0, 1.0, 8.0), rect(0.0, x, 8.0, 1.0)] {
        assert_eq!(
            route(wall, 0.0),
            Err(LayoutError::Precision("unrepresentable rectangle extent"))
        );
    }
    assert_eq!(
        route(rect(f64::MAX * 0.75, 0.0, f64::MAX * 0.25, 8.0), 2.0e300),
        Err(LayoutError::Precision("orthogonal obstacle halo overflow"))
    );
    assert!(matches!(
        route(rect(x, 0.0, -1.0, 8.0), 0.0),
        Err(LayoutError::InvalidInput(_))
    ));
}

#[test]
fn polyline_shortcuts_distinguish_collapsed_crossings_from_exact_tangency() {
    for reach in [20.0, 2.0_f64.powi(54), 1.0e200] {
        let start = (point(-reach, -reach), Side::Right);
        let end = (point(reach, reach), Side::Left);
        for span in [
            OrthogonalSpan { start, end },
            OrthogonalSpan {
                start: end,
                end: start,
            },
        ] {
            let route = |wall| {
                route_spans(
                    &SpanRouteRequest {
                        routing: RoutingStyle::Polyline,
                        ..SpanRouteRequest::new(&[wall], &[span], 0.0)
                    },
                    &mut NoopWorkControl,
                )
                .unwrap()
                .pop()
                .flatten()
                .unwrap()
            };
            let blocker = rect(0.0, 0.0, 1.0, 1.0);
            let detour = route(blocker);
            assert!(detour.len() >= 3, "{detour:?}");
            assert_clear(
                &detour,
                OrthoRequest {
                    start: span.start.0,
                    end: span.end.0,
                    start_side: Some(span.start.1),
                    end_side: Some(span.end.1),
                    bounds: None,
                },
                &[blocker],
                0.0,
            );
            let tangent = rect(1.0, 2.0, 1.0, 1.0);
            assert_eq!(route(tangent), [span.start.0, span.end.0]);
            assert!(Bounds::of(tangent).intersects_segment(
                at(span.start.0),
                at(span.end.0),
                false
            ));
        }
    }
}

#[test]
fn clearance_only_obstacle_clips_rays_without_seeding_its_faces() {
    let guides = [rect(-1.0, 0.0, 2.0, 10.0)];
    let blockers = [rect(5.0, 9.0, 1.0, 2.0)];
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let obstacles = Obstacles::new(&guides, &blockers, 0.0, &mut work).unwrap();
    let corridors = obstacles.corridors(CorridorSeeds::All, &mut work).unwrap();
    assert!(
        corridors
            .iter()
            .any(|r| { r.axis == Axis::Horizontal && r.fixed == 10.0 && r.max == 5.0 })
    );
    assert!(
        !corridors
            .iter()
            .any(|r| { r.axis == Axis::Horizontal && (r.fixed == 9.0 || r.fixed == 11.0) })
    );
    assert!(
        !obstacles
            .diagonal_is_clear(
                Point { x: 4.0, y: 9.0 },
                Point { x: 7.0, y: 11.0 },
                &mut work
            )
            .unwrap()
    );
}

#[test]
fn grid_channels_fall_back_to_a_face_when_the_gap_has_no_centerline_seed() {
    let walls = [
        rect(78.0, 28.0, 8.0, 24.0),
        rect(50.0, 72.0, 7.0, 30.0),
        rect(67.0, 0.0, 8.0, 27.0),
    ];
    let bounds = Some(rect(0.0, 0.0, 100.0, 100.0));
    let start = point(3.0, 41.0);
    let end = point(97.0, 75.0);
    let span = OrthogonalSpan {
        start: (start, Side::Right),
        end: (end, Side::Left),
    };
    let paths = route_spans(
        &SpanRouteRequest {
            bounds,
            mode: SpanRouteMode::Grid,
            ..SpanRouteRequest::new(&walls, &[span], 4.0)
        },
        &mut NoopWorkControl,
    )
    .unwrap();
    let path = paths[0].as_deref().expect("the right-hand gap is open");
    assert_clear(
        path,
        OrthoRequest {
            start,
            end,
            start_side: Some(span.start.1),
            end_side: Some(span.end.1),
            bounds,
        },
        &walls,
        2.0,
    );
    assert!(path.len() >= 4);
}

#[test]
fn a_blocker_only_maze_can_add_its_corners_when_no_guided_route_exists() {
    let walls = [rect(4.0, 0.0, 2.0, 7.0), rect(12.0, 3.0, 2.0, 7.0)];
    let mut control = NoopWorkControl;
    let mut router =
        OrthoRouter::with_blockers(&[], &walls, 1.0, 4_096, &mut Work::new(&mut control)).unwrap();
    let request = OrthoRequest {
        bounds: Some(rect(0.0, 0.0, 20.0, 10.0)),
        ..request((1.0, 5.0), (19.0, 5.0))
    };
    let path = draw(&mut router, request).unwrap();
    assert_clear(&path, request, &walls, 0.5);
    assert!(router.visibility[1].corridors.is_some());
}

#[test]
fn a_blocker_only_detour_off_the_frame_needs_no_quick_shortcut() {
    let walls = [rect(8.0, 2.0, 2.0, 5.0)];
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut router = OrthoRouter::with_blockers(&[], &walls, 1.0, 4_096, &mut work).unwrap();
    let request = OrthoRequest {
        bounds: Some(rect(0.0, 0.0, 20.0, 10.0)),
        ..request((1.0, 5.0), (19.0, 5.0))
    };
    let path = router.route(request, &mut work).unwrap().unwrap();
    assert_clear(&path, request, &walls, 0.5);
    assert!(router.visibility[1].corridors.is_some());
    assert_eq!(path.len(), 4);
    assert!(path[1].y > 0.0 && path[1].y < 10.0, "{path:?}");
}

#[test]
fn grid_spans_try_guide_faces_when_the_centerline_overlaps_a_track() {
    let guides = [rect(40.0, 6.0, 20.0, 6.0)];
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut router = OrthoRouter::with_blockers(&guides, &[], 2.0, 4_096, &mut work).unwrap();
    let request = OrthoRequest {
        bounds: Some(rect(-10.0, -500.0, 120.0, 1000.0)),
        ..request((0.0, 0.0), (100.0, 0.0))
    };
    router
        .record_route(&[request.start, request.end], &mut work)
        .unwrap();

    let path = router
        .route_with_preference(request, true, &mut work)
        .unwrap()
        .unwrap();
    assert_clear(&path, request, &guides, 1.0);
    assert!(router.visibility[0].corridors.is_some());
    assert!(!router.trails.overlaps_route(&path, &mut work).unwrap());
    assert_eq!(path.len(), 4);
    assert_eq!(path[1].y, 5.0);
}

#[test]
fn grid_refinement_ignores_blocker_faces_outside_the_cost_bound() {
    let guides = [rect(40.0, 6.0, 20.0, 6.0)];
    let blockers = [rect(40.0, 200.0, 20.0, 6.0)];
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut router = OrthoRouter::with_blockers(&guides, &blockers, 2.0, 4_096, &mut work).unwrap();
    let request = OrthoRequest {
        bounds: Some(rect(-10.0, -500.0, 120.0, 1000.0)),
        ..request((0.0, 0.0), (100.0, 0.0))
    };
    router
        .record_route(&[request.start, request.end], &mut work)
        .unwrap();
    let path = router
        .route_with_preference(request, true, &mut work)
        .unwrap()
        .unwrap();
    assert_clear(&path, request, &[guides[0], blockers[0]], 1.0);
    assert!(!router.trails.overlaps_route(&path, &mut work).unwrap());
    assert!(router.visibility[1].corridors.is_none());
}

#[test]
fn capped_blocker_refinement_retries_guide_faces() {
    let guides = [rect(40.0, 6.0, 20.0, 6.0)];
    let blockers = [rect(20.0, -10.0, 5.0, 6.0), rect(70.0, 10.0, 5.0, 6.0)];
    let request = OrthoRequest {
        bounds: Some(rect(-10.0, -500.0, 120.0, 1000.0)),
        ..request((0.0, 0.0), (100.0, 0.0))
    };
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut route = |cap| {
        let mut router =
            OrthoRouter::with_blockers(&guides, &blockers, 2.0, cap, &mut work).unwrap();
        router
            .record_route(&[request.start, request.end], &mut work)
            .unwrap();
        let path = router
            .route_with_preference(request, true, &mut work)
            .unwrap()
            .unwrap();
        (router, path)
    };
    let (full, _) = route(4_096);
    let cap = full.visibility[1].grid.nodes.len() - 1;
    let (bounded, path) = route(cap);
    assert!(bounded.visibility[0].grid.nodes.len() < cap);
    assert!(!bounded.visibility[0].grid.nodes.is_empty());
    assert_eq!(bounded.visibility[1].grid.nodes.len(), cap);
    assert_clear(&path, request, &[guides[0], blockers[0], blockers[1]], 1.0);
}

#[test]
fn blocker_faces_can_improve_a_clear_shortcut_over_another_track() {
    let blockers = [rect(40.0, 4.0, 20.0, 6.0)];
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut router = OrthoRouter::with_blockers(&[], &blockers, 2.0, 4_096, &mut work).unwrap();
    let request = OrthoRequest {
        start_side: Some(Side::Right),
        end_side: Some(Side::Left),
        bounds: Some(rect(-10.0, -10.0, 120.0, 40.0)),
        ..request((0.0, 0.0), (100.0, 0.0))
    };
    router
        .record_route(&[request.start, request.end], &mut work)
        .unwrap();

    let path = draw(&mut router, request).unwrap();
    assert_clear(&path, request, &blockers, 1.0);
    assert_eq!(
        path.len(),
        4,
        "the direct shortcut overlaps the recorded track"
    );
    assert_eq!(path[1].y, 3.0);
    assert_eq!(path[2].y, 3.0);
}

#[test]
fn an_uncontested_guide_detour_does_not_build_the_blocker_grid() {
    let guides = [rect(40.0, -4.0, 20.0, 8.0)];
    let blockers = [rect(35.0, 10.0, 30.0, 8.0)];
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut router = OrthoRouter::with_blockers(&guides, &blockers, 2.0, 4_096, &mut work).unwrap();
    let request = OrthoRequest {
        start_side: Some(Side::Right),
        end_side: Some(Side::Left),
        bounds: Some(rect(-10.0, -20.0, 120.0, 40.0)),
        ..request((0.0, 0.0), (100.0, 0.0))
    };
    let path = draw(&mut router, request).unwrap();
    assert_clear(&path, request, &[guides[0], blockers[0]], 1.0);
    assert!(path.len() > 2);
    assert!(router.visibility[1].corridors.is_none());
}

#[test]
fn a_capped_guide_grid_does_not_build_the_larger_blocker_grid() {
    let guides = [rect(10.0, -4.0, 4.0, 8.0)];
    let blockers = [rect(40.0, 10.0, 10.0, 10.0)];
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut router = OrthoRouter::with_blockers(&guides, &blockers, 4.0, 4, &mut work).unwrap();
    assert_eq!(draw(&mut router, request((0.0, 0.0), (30.0, 0.0))), None);
    assert_eq!(router.visibility[0].grid.nodes.len(), 4);
    assert!(router.visibility[1].corridors.is_none());
}

#[test]
fn soft_clearance_reuses_outer_frame_grid_scope_across_local_span_windows() {
    let padded_guides = [
        rect(40.0, 20.0, 40.0, 40.0),
        rect(140.0, 20.0, 40.0, 40.0),
        rect(40.0, 120.0, 40.0, 40.0),
        rect(140.0, 120.0, 40.0, 40.0),
    ];
    let tight_guides = [
        rect(44.0, 24.0, 32.0, 32.0),
        rect(144.0, 24.0, 32.0, 32.0),
        rect(44.0, 124.0, 32.0, 32.0),
        rect(144.0, 124.0, 32.0, 32.0),
    ];
    let frame = Some(rect(0.0, 0.0, 220.0, 200.0));
    let spans = [
        OrthogonalSpan {
            start: (point(20.0, 40.0), Side::Right),
            end: (point(100.0, 40.0), Side::Left),
        },
        OrthogonalSpan {
            start: (point(120.0, 40.0), Side::Right),
            end: (point(200.0, 40.0), Side::Left),
        },
        OrthogonalSpan {
            start: (point(20.0, 140.0), Side::Right),
            end: (point(100.0, 140.0), Side::Left),
        },
        OrthogonalSpan {
            start: (point(120.0, 140.0), Side::Right),
            end: (point(200.0, 140.0), Side::Left),
        },
    ];
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut router = OrthoRouter::with_blockers(
        &padded_guides,
        &[],
        4.0,
        DEFAULT_MAX_ORTHO_GRID_NODES,
        &mut work,
    )
    .unwrap();
    let mut soft = SoftClearance {
        walls: (&tight_guides, &[]),
        tight: None,
        edge_sep: 4.0,
        routing: RoutingStyle::Orthogonal,
    };
    for &span in &spans {
        let path = soft.route(&mut router, span, frame, &mut work).unwrap();
        assert!(path.is_some());
        if let Some(points) = &path {
            router.record_route(points, &mut work).unwrap();
        }
    }
    assert!(
        router.channels.grid.scope_builds() <= 1,
        "SoftClearance must reuse the outer frame scope across all local span windows, got {} builds",
        router.channels.grid.scope_builds()
    );
    assert!(
        router.visibility[0].grid.scope_builds() <= 1,
        "SoftClearance guide-face visibility grid must reuse outer frame scope, got {} builds",
        router.visibility[0].grid.scope_builds()
    );
}
