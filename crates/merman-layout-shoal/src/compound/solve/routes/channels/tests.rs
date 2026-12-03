use super::*;
use crate::{NoopWorkControl, WorkControl};

struct Budget(u64);

impl WorkControl for Budget {
    fn check(&mut self) -> Result<(), WorkError> {
        Ok(())
    }

    fn charge(&mut self, units: u64) -> Result<(), WorkError> {
        self.0 = self.0.checked_sub(units).ok_or(WorkError::Interrupted)?;
        Ok(())
    }
}

fn add_leg(
    (wires, legs): (&mut Vec<Wire>, &mut Vec<EdgeGeometry>),
    face: Side,
    from: f64,
    to: f64,
    depth: f64,
) {
    let at = |across, along| {
        with_along(
            face,
            Point {
                x: across,
                y: across,
            },
            along,
        )
    };
    let outer = Contact {
        at: at(from, 0.0),
        side: face,
    };
    let inner = Contact {
        at: at(to, depth),
        side: face,
    };
    let mut spec = EdgeSpec::new(GroupId(0).into(), NodeId(0).into());
    spec.label = Some(Size {
        width: 10.0,
        height: 10.0,
    });
    wires.push(Wire {
        ends: [
            End::Border {
                slot: wires.len(),
                side: face,
                flat: None,
                hint: PortSideHint::Auto,
            },
            End::Item {
                slot: 0,
                hint: PortSideHint::Auto,
                child: Some(inner),
            },
        ],
        spec,
        route: None,
        contacts: [Some(outer), Some(inner)],
    });
    let axis = face.axis();
    let across = if axis == Axis::Vertical {
        Axis::Horizontal
    } else {
        Axis::Vertical
    };
    let bend = depth * 0.5;
    legs.push(EdgeGeometry {
        points: [outer.at, at(from, bend), at(to, bend), inner.at]
            .into_iter()
            .zip([axis, axis, across, axis])
            .map(|(p, axis)| RoutePoint::new(p.x, p.y, axis))
            .collect(),
        ports: (face, face),
        label_center: None,
        start_label_center: None,
        end_label_center: None,
        corridor_clearance: 0.0,
        shared_bus: false,
        reversed_for_ranking: false,
    });
}

#[test]
fn disjoint_bundles_with_long_aligned_shafts_nest_within_the_work_budget() {
    const BUNDLES: usize = 512;
    for face in [Side::Top, Side::Left] {
        let mut wires = Vec::new();
        let mut legs = Vec::new();
        for bundle in 0..BUNDLES {
            // Keep wires far apart in input order even when they are spatial neighbors.
            let rank = bundle.reverse_bits() >> (usize::BITS - BUNDLES.ilog2());
            let x = rank as f64 * 64.0;
            for from in [x, x + 4.0] {
                add_leg((&mut wires, &mut legs), face, from, from + 16.0, 1.0e6);
            }
        }
        let mut budget = Budget(BUNDLES as u64 * 1_200);
        let mut work = Work::new(&mut budget);
        let mut walls = RouteWalls::new(&[], &wires, None, &mut work).unwrap();
        coordinate(
            &wires,
            &mut legs,
            &mut walls,
            0.0,
            &Options::default(),
            &[],
            &mut work,
        )
        .unwrap();
        work.finish().unwrap();
        for pair in legs.as_chunks::<2>().0 {
            assert_eq!([pair[0].points.len(), pair[1].points.len()], [6; 2]);
            assert!(along(face, point(pair[0].points[2])) > along(face, point(pair[1].points[2])));
        }
    }
}

#[test]
fn dense_staggered_bundle_nests_with_near_linear_work() {
    const LIMIT: usize = 125_000;
    let mut spent = [0; 2];
    for (units, count) in spent.iter_mut().zip([64, 128]) {
        let mut wires = Vec::new();
        let mut legs = Vec::new();
        for i in 0..count {
            let offset = f64::from(i);
            let from = offset * 4.0;
            // Every old first corner overlaps every new turn's box, despite the stagger.
            add_leg(
                (&mut wires, &mut legs),
                Side::Top,
                from,
                from + 1_024.0,
                10_000.0 + offset * 2.0,
            );
        }
        let mut budget = Budget(LIMIT as u64);
        let mut work = Work::new(&mut budget);
        let mut walls = RouteWalls::new(&[], &wires, None, &mut work).unwrap();
        coordinate(
            &wires,
            &mut legs,
            &mut walls,
            0.0,
            &Options::default(),
            &[],
            &mut work,
        )
        .unwrap();
        work.finish().unwrap();
        *units = work.completed();
        assert!(legs.iter().all(|leg| leg.points.len() == 6));
        assert!(
            legs.windows(2)
                .all(|pair| pair[0].points[2].y > pair[1].points[2].y)
        );
    }
    let [small, large] = spent;
    assert!(
        large * 2 <= small * 5,
        "64 edges: {small}, 128 edges: {large}"
    );
}

#[test]
fn a_tied_inner_port_only_blocks_its_overlapping_partition() {
    let mut wires = Vec::new();
    let mut legs = Vec::new();
    for (from, to) in [(10.0, 30.0), (20.0, 40.0), (100.0, 120.0), (110.0, 120.0)] {
        add_leg((&mut wires, &mut legs), Side::Top, from, to, 100.0);
    }
    let original = legs.clone();
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut walls = RouteWalls::new(&[], &wires, None, &mut work).unwrap();
    coordinate(
        &wires,
        &mut legs,
        &mut walls,
        0.0,
        &Options::default(),
        &[],
        &mut work,
    )
    .unwrap();
    assert_eq!([legs[0].points.len(), legs[1].points.len()], [6; 2]);
    assert!(legs[0].points[2].y > legs[1].points[2].y);
    assert_eq!(legs[2..], original[2..]);
}

#[test]
fn masked_jog_restores_or_replaces_its_shaft_and_corner_bounds() {
    let mut wires = Vec::new();
    let mut legs = Vec::new();
    add_leg((&mut wires, &mut legs), Side::Top, 0.0, 16.0, 200.0);
    let old_path = guarded_jog(
        wires[0].contacts[0].unwrap().at,
        wires[0].contacts[1].unwrap().at,
        Side::Top,
        [90.0, 110.0],
    );
    legs[0].points = jog_knots(old_path, Axis::Vertical, false).collect();
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let transition = Transition::of(0, &wires[0], &legs[0], false, &mut work)
        .unwrap()
        .unwrap();
    let old = Bounds::between(Point { x: 8.0, y: 100.0 }, Point { x: 8.0, y: 100.0 });
    let new = Bounds::between(Point { x: 8.0, y: 28.0 }, Point { x: 8.0, y: 28.0 });
    let foreign = Bounds::between(Point { x: 72.0, y: 100.0 }, Point { x: 72.0, y: 100.0 });
    let hit = |index: &LegIndex, bounds, work: &mut Work<'_>| {
        index.any_overlap(bounds, bounds, work).unwrap()
    };
    let path = guarded_jog(transition.outer, transition.inner, Side::Top, [20.0, 40.0]);
    let knots: Vec<_> = jog_knots(path, Axis::Vertical, false).collect();
    // Other legs force the new corner's occupancy to propagate through internal nodes.
    for i in 1..32 {
        let from = i as f64 * 64.0;
        add_leg((&mut wires, &mut legs), Side::Top, from, from + 16.0, 200.0);
    }
    let mut index = LegIndex::new(&legs, &[transition], &mut work).unwrap();
    assert!(hit(&index, old, &mut work));
    assert!(!hit(&index, new, &mut work));
    {
        let update = index.mask_bundle([0], &mut work).unwrap();
        assert!(!hit(update.index(), old, &mut work));
        assert!(hit(update.index(), foreign, &mut work));
    }
    assert!(hit(&index, old, &mut work));

    let mut budget = Budget(0);
    let mut denied = Work::new(&mut budget);
    let mut update = index.mask_bundle([0], &mut denied).unwrap();
    update.replace(0, &knots, &mut denied).unwrap();
    assert_eq!(
        update.commit(&mut denied),
        Err(WorkError::Interrupted.into())
    );
    assert!(hit(&index, old, &mut work));
    assert!(!hit(&index, new, &mut work));

    let mut update = index.mask_bundle([0], &mut work).unwrap();
    update.replace(0, &knots, &mut work).unwrap();
    update.commit(&mut work).unwrap();
    assert!(!hit(&index, old, &mut work));
    assert!(hit(&index, new, &mut work));
    assert!(hit(&index, foreign, &mut work));
}
