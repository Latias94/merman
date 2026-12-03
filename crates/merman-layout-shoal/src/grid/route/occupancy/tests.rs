use super::*;
use crate::{NoopWorkControl, WorkControl};

fn at(x: f64, y: f64) -> RoutePoint {
    RoutePoint::new(x, y, Axis::Horizontal)
}

fn runway_index(bounds: &[Bounds], work: &mut Work<'_>) -> Bvh<Runway> {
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
    Bvh::build_with_work(runways, |runway| runway.bounds, work).unwrap()
}

fn runway_scene(bounds: &[Bounds], work: &mut Work<'_>) -> ScopeOccupancy {
    let mut scope = ScopeOccupancy::new(0.0, true);
    let mut transaction = scope.transaction();
    transaction.ports = Some(PortReservations {
        leads: None,
        runways: Some(runway_index(bounds, work)),
        native: true,
    });
    transaction.commit(work).unwrap();
    scope
}

fn middle(path: &[RoutePoint]) -> RunwayCheck<'_> {
    RunwayCheck {
        contacts: [position(path[0]), position(*path.last().unwrap())],
        path,
        shared_loop: None,
    }
}

fn runway_clearance(
    scope: &ScopeOccupancy,
    contacts: [Point; 2],
    path: &[RoutePoint],
    work: &mut Work<'_>,
) -> Clearance {
    scope
        .probe(
            Some(2),
            TrackCheck::None,
            Some(RunwayCheck {
                contacts,
                ..middle(path)
            }),
            work,
        )
        .unwrap()
}

#[test]
fn escaping_a_fixed_runway_does_not_permit_reentry() {
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let runway = Bounds {
        x: [8.0, 12.0],
        y: [-2.0, 40.0],
    };
    let scope = runway_scene(&[runway], &mut work);
    let [source, target] = [point([0.0, 0.0]), point([0.0, 10.0])];
    let mut path = [at(10.0, 0.0), at(20.0, 0.0), at(20.0, 10.0), at(5.0, 10.0)];
    for contacts in [[source, target], [target, source]] {
        assert_eq!(
            runway_clearance(&scope, contacts, &path, &mut work),
            Clearance::Runway(runway)
        );
        path.reverse();
    }
    let mut split_exit = [path[0], at(11.0, 0.0), path[1], path[2]];
    let outside = point([25.0, 10.0]);
    for contacts in [[source, outside], [outside, source]] {
        assert_eq!(
            runway_clearance(&scope, contacts, &split_exit, &mut work),
            Clearance::FixedLead(0)
        );
        split_exit.reverse();
    }
}

#[test]
fn runway_checks_distinguish_fixed_leads_from_middle_legs() {
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let contacts = [point([0.0, 0.0]), point([84.0, 0.0])];
    let path = [at(24.0, 0.0), at(60.0, 0.0)];
    let lead = Bounds {
        x: [0.0, 16.0],
        y: [-2.0, 6.0],
    };
    let shaft = Bounds {
        x: [35.0, 45.0],
        y: [-3.0, 3.0],
    };
    let trapped = Bounds {
        x: [0.0, 30.0],
        ..lead
    };
    for (bounds, path, expected) in [
        (&[lead][..], &path[..], Clearance::FixedLead(0)),
        (&[lead][..], &path[..1], Clearance::FixedLead(0)),
        (&[trapped][..], &path[..], Clearance::FixedLead(0)),
        (&[trapped, shaft][..], &path[..], Clearance::Runway(shaft)),
    ] {
        let scope = runway_scene(bounds, &mut work);
        assert_eq!(
            runway_clearance(&scope, contacts, path, &mut work),
            expected
        );
    }
}

#[test]
fn diagonal_runway_collision_requires_actual_segment_contact() {
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let path = [at(63.0, 42.0), at(141.0, 162.0)];
    let contacts = path.map(position);
    let missed = Bounds {
        x: [126.0, 142.0],
        y: [38.0, 46.0],
    };
    let crossed = Bounds {
        x: [100.0, 104.0],
        y: [100.0, 104.0],
    };
    let corner = Bounds {
        x: [102.0, 106.0],
        y: [100.0, 104.0],
    };
    for (bounds, expected) in [
        (missed, Clearance::Clear(0)),
        (crossed, Clearance::Runway(crossed)),
        (corner, Clearance::Runway(corner)),
    ] {
        let scope = runway_scene(&[bounds], &mut work);
        assert_eq!(
            runway_clearance(&scope, contacts, &path, &mut work),
            expected
        );
    }
}

fn square_loop(depth: f64, y: f64) -> [RoutePoint; 7] {
    [
        at(0.0, y),
        at(depth, y),
        at(depth, y + 14.0),
        at(depth + 14.0, y + 14.0),
        at(depth + 14.0, y),
        at(depth, y),
        at(0.0, y),
    ]
}

#[test]
fn only_loops_with_the_same_fixed_contact_may_share_their_terminal_lead() {
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut scope = ScopeOccupancy::new(8.0, false);
    let contact = LoopContact {
        owner: 0,
        side: Side::Right,
        at: point([0.0, 0.0]),
    };
    let inner = square_loop(14.0, 0.0);
    let outer = square_loop(42.0, 0.0);
    let mut transaction = scope.transaction();
    transaction.stage_route(
        RouteClaim::Stitched(&inner),
        TrackClaim::SharedLoop(contact),
    );
    transaction.commit(&mut work).unwrap();
    assert!(
        scope
            .probe(None, TrackCheck::Loop(&outer, contact), None, &mut work)
            .unwrap()
            .is_clear()
    );
    assert!(
        !scope
            .probe(None, TrackCheck::Loop(&inner, contact), None, &mut work)
            .unwrap()
            .is_clear()
    );
    for other in [
        LoopContact {
            owner: 1,
            ..contact
        },
        LoopContact {
            side: Side::Top,
            ..contact
        },
        LoopContact {
            at: point([2.0, 0.0]),
            ..contact
        },
    ] {
        assert!(
            !scope
                .probe(None, TrackCheck::Loop(&outer, other), None, &mut work)
                .unwrap()
                .is_clear()
        );
    }
    let ordinary = [at(2.0, 0.0), at(10.0, 0.0)];
    for check in [
        TrackCheck::Full(&ordinary),
        TrackCheck::SharedLeads(&ordinary),
    ] {
        assert!(
            !scope
                .probe(None, check, None, &mut work)
                .unwrap()
                .is_clear()
        );
    }
}

#[test]
fn stitched_parallel_run_is_checked_as_one_interval() {
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut scope = ScopeOccupancy::new(8.0, false);
    let points = [at(0.0, 0.0), at(20.0, 0.0)];
    let mut transaction = scope.transaction();
    transaction.stage_route(RouteClaim::Stitched(&points), TrackClaim::Full);
    transaction.commit(&mut work).unwrap();
    let stitched = [at(0.0, 6.0), at(10.0, 6.0), at(20.0, 6.0)];
    assert!(
        scope
            .probe(None, TrackCheck::segments(&stitched), None, &mut work)
            .unwrap()
            .is_clear()
    );
    assert!(
        !scope
            .probe(None, TrackCheck::Full(&stitched), None, &mut work)
            .unwrap()
            .is_clear()
    );
}

fn stage_loop<'a>(
    scope: &'a mut ScopeOccupancy,
    y: f64,
    work: &mut Work<'_>,
) -> OccupancyTransaction<'a> {
    let lead = ReservedLead {
        edge: 0,
        bounds: Bounds {
            x: [64.0, 84.0],
            y: [y; 2],
        },
    };
    let runway = Bounds {
        x: lead.bounds.x,
        y: [y - 2.0, y + 2.0],
    };
    let mut transaction = scope.transaction();
    transaction.ports = Some(PortReservations {
        leads: Some(Bvh::build_with_work(vec![lead], |lead| lead.bounds, work).unwrap()),
        runways: Some(runway_index(&[runway], work)),
        native: true,
    });
    transaction.stage_route(
        RouteClaim::Local(square_loop(20.0, y).to_vec()),
        TrackClaim::SharedLoop(LoopContact {
            owner: 0,
            side: Side::Right,
            at: point([0.0, y]),
        }),
    );
    transaction
}

fn assert_loop_reservations(scope: &ScopeOccupancy, y: f64, blocked: bool, work: &mut Work<'_>) {
    let body = [at(21.0, y + 14.0), at(33.0, y + 14.0)];
    let shared = [at(2.0, y), at(14.0, y)];
    let fixed = [at(64.0, y + 6.0), at(84.0, y + 6.0)];
    let marker = [at(72.0, y - 3.0), at(72.0, y + 3.0)];
    for (check, runway) in [
        (TrackCheck::Full(&body), None),
        (TrackCheck::SharedLeads(&shared), None),
        (TrackCheck::Full(&fixed), None),
        (TrackCheck::None, Some(middle(&marker))),
    ] {
        assert_eq!(
            scope
                .probe(Some(1), check, runway, work)
                .unwrap()
                .is_clear(),
            !blocked
        );
    }
}

struct CancelAtFinish;

impl WorkControl for CancelAtFinish {
    fn check(&mut self) -> Result<(), WorkError> {
        Err(WorkError::Interrupted)
    }
    fn charge(&mut self, _: usize) -> Result<(), WorkError> {
        Ok(())
    }
    fn charge_with_checkpoint(&mut self, units: usize) -> Result<(), WorkError> {
        self.charge(units)
    }
}

#[test]
fn aborted_routes_leave_tracks_ports_and_both_searches_reusable() {
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut router = || OrthoRouter::new(&[], 0.0, 32, &mut work).unwrap();
    let main = router();
    let rounded = router();
    let mut scope = ScopeOccupancy::new(8.0, true)
        .with_search(main, Some(rounded), 2, &mut work)
        .unwrap();
    stage_loop(&mut scope, 80.0, &mut work)
        .commit(&mut work)
        .unwrap();
    let request = |y| OrthoRequest {
        start: at(0.0, y),
        end: at(20.0, y),
        start_side: Some(Side::Right),
        end_side: Some(Side::Left),
        bounds: Some(Rect {
            x: 0.0,
            y,
            width: 20.0,
            height: 0.0,
        }),
    };
    for cancel_commit in [false, true] {
        let transaction = stage_loop(&mut scope, 0.0, &mut work);
        if cancel_commit {
            let mut cancellation = CancelAtFinish;
            let mut interrupted = Work::new(&mut cancellation);
            assert_eq!(
                transaction.commit(&mut interrupted),
                Err(WorkError::Interrupted.into())
            );
            assert!(interrupted.completed() >= 7);
        } else {
            drop(transaction);
        }
        assert_eq!(scope.len(), 1);
        assert_loop_reservations(&scope, 80.0, true, &mut work);
        assert_loop_reservations(&scope, 0.0, false, &mut work);
        for rounded in [false, true] {
            assert!(
                scope
                    .search(rounded, request(80.0), SearchMode::RequireClear, &mut work)
                    .unwrap()
                    .is_none()
            );
            assert!(
                scope
                    .search(rounded, request(0.0), SearchMode::RequireClear, &mut work)
                    .unwrap()
                    .is_some()
            );
        }
    }
    stage_loop(&mut scope, 0.0, &mut work)
        .commit(&mut work)
        .unwrap();
    assert_eq!(scope.len(), 2);
    assert_loop_reservations(&scope, 0.0, true, &mut work);
    for rounded in [false, true] {
        assert!(
            scope
                .search(rounded, request(0.0), SearchMode::RequireClear, &mut work)
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn one_probe_checks_parallel_tracks_fixed_leads_and_marker_runways() {
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut tracks = ScopeOccupancy::new(8.0, true);
    let points = [at(0.0, 0.0), at(20.0, 0.0)];
    let mut transaction = tracks.transaction();
    transaction.stage_route(RouteClaim::Stitched(&points), TrackClaim::Full);
    transaction.commit(&mut work).unwrap();

    let mut leads = ScopeOccupancy::new(8.0, true);
    let mut transaction = leads.transaction();
    transaction.ports = Some(PortReservations {
        leads: Some(
            Bvh::build_with_work(
                vec![ReservedLead {
                    edge: 0,
                    bounds: Bounds {
                        x: [0.0, 20.0],
                        y: [0.0; 2],
                    },
                }],
                |lead| lead.bounds,
                &mut work,
            )
            .unwrap(),
        ),
        ..PortReservations::default()
    });
    transaction.commit(&mut work).unwrap();
    let runways = runway_scene(
        &[Bounds {
            x: [0.0, 20.0],
            y: [-8.0, 8.0],
        }],
        &mut work,
    );

    for (edge, path, clear) in [
        (1, [at(4.0, 6.0), at(16.0, 6.0)], [false, false, false]),
        (1, [at(4.0, 8.0), at(16.0, 8.0)], [true, true, false]),
        (1, [at(4.0, 9.0), at(16.0, 9.0)], [true, true, true]),
        (1, [at(20.0, 0.0), at(40.0, 0.0)], [true, true, true]),
        (0, [at(4.0, 6.0), at(16.0, 6.0)], [false, true, true]),
    ] {
        for (scope, clear) in [&tracks, &leads, &runways].into_iter().zip(clear) {
            assert_eq!(
                scope
                    .probe(
                        Some(edge),
                        TrackCheck::Full(&path),
                        Some(middle(&path)),
                        &mut work
                    )
                    .unwrap()
                    .is_clear(),
                clear,
                "{path:?} for edge {edge}"
            );
        }
    }
}
