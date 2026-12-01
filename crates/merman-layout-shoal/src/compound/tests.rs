use super::*;
use crate::{EdgeSpec, GroupId, GroupSpec, NodeId, NodeSpec, Size, WorkControl};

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

struct CappedMeter(usize);

impl WorkControl for CappedMeter {
    fn check(&mut self) -> Result<(), WorkError> {
        Ok(())
    }

    fn charge(&mut self, units: usize) -> Result<(), WorkError> {
        self.0 = self.0.checked_sub(units).ok_or(WorkError::Interrupted)?;
        Ok(())
    }
}

#[test]
fn dense_stitched_tiers_keep_their_captions_inside_the_constrained_work_budget() {
    use crate::{Direction, Insets, MarkerMetrics, TitlePosition};

    let mut graph = Graph {
        direction: Direction::Right,
        ..Graph::default()
    };
    for tier in 0..5 {
        let mut group = GroupSpec::new(tier);
        group.padding = Insets {
            top: 24.,
            right: 8.,
            bottom: 8.,
            left: 8.,
        };
        group.title = Some(Size {
            width: 94.,
            height: 17.,
        });
        group.title_position = TitlePosition::TopAuto;
        graph.groups.push(group);
        for ordinal in 0..12 {
            let mut node = NodeSpec::new(
                Size {
                    width: 152.,
                    height: 41.,
                },
                tier * 12 + ordinal,
            );
            node.parent = Some(GroupId(tier));
            graph.nodes.push(node);
        }
    }
    let mut add = |from, to, width| {
        let mut edge = EdgeSpec::new(NodeId(from).into(), NodeId(to).into());
        edge.label = Some(Size { width, height: 17. });
        edge.end_marker = MarkerMetrics {
            length: 8.,
            width: 8.,
        };
        graph.edges.push(edge);
    };
    for tier in 0..4 {
        for ordinal in 0..12 {
            add(tier * 12 + ordinal, (tier + 1) * 12 + ordinal, 32.);
        }
    }
    for tier in 0..4 {
        for ordinal in (0..12).step_by(2) {
            add(tier * 12 + ordinal, (tier + 1) * 12 + ordinal + 1, 32.);
        }
    }
    for ordinal in [0, 3, 6, 9] {
        add(48 + ordinal, ordinal, 50.);
    }
    let mut options = Options::default();
    options.spacing.node = 50.;
    options.spacing.rank = 50.;
    let mut meter = Meter::default();
    let layout =
        crate::layout_geometry_with_control(&graph, &options, &mut Default::default(), &mut meter)
            .unwrap();
    assert!(meter.0 <= 125_000, "{} work units", meter.0);
    assert_eq!(layout.edges.len(), 76);
    assert!(layout.edges.iter().all(|edge| edge.label_center.is_some()));
    let [first, inner @ .., last] = layout.groups.as_slice() else {
        panic!("five tier boxes")
    };
    assert!((first.rect.y - inner[0].rect.y).abs() < options.spacing.rank);
    let top = inner
        .iter()
        .map(|group| group.rect.y)
        .fold(f64::INFINITY, f64::min);
    let bottom = inner
        .iter()
        .map(|group| group.rect.y + group.rect.height)
        .fold(f64::NEG_INFINITY, f64::max);
    for edge in &layout.edges[72..] {
        let caption = edge.label_center.unwrap();
        assert!(caption.x > first.rect.x && caption.x < last.rect.x);
        assert!(
            caption.y < top || caption.y > bottom,
            "return caption at {caption:?}"
        );
    }
}

fn stitched_member_paths() -> (Graph, Options) {
    use crate::{Insets, MarkerMetrics, TitlePosition};

    let mut graph = Graph::default();
    for tier in 0..6 {
        let mut group = GroupSpec::new(tier);
        group.padding = Insets {
            top: 26.0,
            right: 8.0,
            bottom: 8.0,
            left: 8.0,
        };
        group.title = Some(Size {
            width: 48.0,
            height: 21.0,
        });
        group.title_position = TitlePosition::TopAuto;
        graph.groups.push(group);
        for slot in 0..6 {
            let id = tier * 6 + slot;
            let mut node = NodeSpec::new(
                Size {
                    width: 152.0,
                    height: 45.0,
                },
                id,
            );
            node.parent = Some(GroupId(tier));
            graph.nodes.push(node);
        }
    }
    let mut add = |from, to, label: Option<f64>| {
        let mut edge = EdgeSpec::new(NodeId(from).into(), NodeId(to).into());
        edge.label = label.map(|width| Size {
            width,
            height: 21.0,
        });
        edge.end_marker = MarkerMetrics {
            length: 8.0,
            width: 8.0,
        };
        graph.edges.push(edge);
    };
    for tier in 0..6 {
        for slot in 0..5 {
            add(tier * 6 + slot, tier * 6 + slot + 1, None);
        }
    }
    for slot in 0..6 {
        for tier in (slot % 2..5).step_by(2) {
            let next = if tier % 2 != 0 && slot < 5 {
                slot + 1
            } else {
                slot
            };
            add(tier * 6 + slot, (tier + 1) * 6 + next, Some(31.22));
        }
    }
    for (from, to) in [
        (32, 0),
        (27, 7),
        (22, 14),
        (17, 9),
        (8, 0),
        (33, 1),
        (28, 14),
        (23, 9),
    ] {
        add(from, to, Some(21.0));
    }
    let mut options = Options::default();
    options.spacing.node = 50.0;
    options.spacing.rank = 50.0;
    (graph, options)
}

#[test]
fn stitched_member_paths_settle_deterministically_within_work_budget() {
    let (graph, options) = stitched_member_paths();
    let mut control = crate::NoopWorkControl;
    let trusted =
        crate::layout_with_control(&graph, &options, &mut Default::default(), &mut control)
            .unwrap();
    let trusted_repeat =
        crate::layout_with_control(&graph, &options, &mut Default::default(), &mut control)
            .unwrap();
    assert_eq!(trusted, trusted_repeat);
    // Optional keyed->independent fallback improves crossings over the initial keyed placement.
    assert!(
        trusted.stats.routed_crossings <= 20,
        "expected <= 20 routed crossings after fallback, got {}",
        trusted.stats.routed_crossings
    );
    let constrained = crate::layout_geometry_with_control(
        &graph,
        &options,
        &mut Default::default(),
        &mut CappedMeter(125_000),
    )
    .unwrap();
    let constrained_repeat = crate::layout_geometry_with_control(
        &graph,
        &options,
        &mut Default::default(),
        &mut CappedMeter(125_000),
    )
    .unwrap();
    assert_eq!(constrained, constrained_repeat);
    assert_eq!(constrained.edges.len(), graph.edges.len());
}

#[test]
fn serial_member_paths_keep_a_crossing_free_layout() {
    use crate::{Insets, MarkerMetrics, TitlePosition};

    let mut graph = Graph::default();
    for tier in 0..2 {
        let mut group = GroupSpec::new(tier);
        group.padding = Insets {
            top: 26.0,
            left: 8.0,
            right: 8.0,
            bottom: 8.0,
        };
        group.title = Some(Size {
            width: 48.0,
            height: 21.0,
        });
        group.title_position = TitlePosition::TopAuto;
        graph.groups.push(group);
    }
    for id in 0..6 {
        let mut node = NodeSpec::new(
            Size {
                width: 152.0,
                height: 45.0,
            },
            id,
        );
        node.parent = Some(GroupId(id / 3));
        graph.nodes.push(node);
    }
    for (from, to) in [(0, 1), (1, 2), (3, 4), (4, 5), (2, 3), (2, 5), (5, 0)] {
        let mut edge = EdgeSpec::new(NodeId(from).into(), NodeId(to).into());
        edge.end_marker = MarkerMetrics {
            length: 8.0,
            width: 8.0,
        };
        edge.label = (from / 3 != to / 3).then_some(Size {
            width: 21.0,
            height: 21.0,
        });
        graph.edges.push(edge);
    }
    let mut options = Options::default();
    options.spacing.node = 50.0;
    options.spacing.rank = 50.0;

    let drawing = crate::layout(&graph, &options).unwrap();
    assert_eq!(drawing.stats.routed_crossings, 0);
}

#[test]
fn a_leaf_width_witness_replays_the_full_frame_and_root() {
    let (graph, mut options) = stitched_member_paths();
    for max_width in [520.0, 900.0] {
        options.width_policy = WidthPolicy::FitWidth {
            max_width,
            allow_turn: false,
            turn_breakpoint: 0.0,
            fold_wide_ranks: false,
        };
        options.packing = crate::PackingPolicy::FitWidth { max_width };
        let mut scratch = Expanded::default();
        let mut control = crate::NoopWorkControl;
        let mut work = Work::new(&mut control);
        let topology = Topology::new(&graph, &options, &mut work).unwrap();
        let expected =
            Prepared::draw(&graph, &options, &topology, &mut scratch, &mut work).unwrap();
        let actual = Prepared::draw_wide(
            &graph,
            &options,
            &topology,
            &mut scratch,
            Some(max_width),
            &mut work,
        )
        .unwrap();
        let actual = match actual {
            Ok(actual) => {
                assert_eq!(max_width, 900.0);
                actual
            }
            Err(proof) => {
                assert_eq!(max_width, 520.0);
                assert!(proof.bound > max_width && proof.bound <= expected.width());
                proof
                    .resume(&graph, &options, &topology, &mut scratch, &mut work)
                    .unwrap()
            }
        };
        assert_eq!(actual.drawing, expected.drawing);
        let cold = expected
            .finish(&graph, &options, &topology, &mut scratch, &mut work)
            .unwrap();
        let resumed = actual
            .finish(&graph, &options, &topology, &mut scratch, &mut work)
            .unwrap();
        assert_eq!(resumed.output, cold.output);
    }
}

#[test]
fn recomputing_an_edited_level_matches_a_fresh_solve_and_reuses_unchanged_levels() {
    let mut graph = Graph::default();
    graph.groups.extend([GroupSpec::new(0), GroupSpec::new(1)]);
    for index in 0..6 {
        let mut node = NodeSpec::new(
            Size {
                width: 48.,
                height: 26.,
            },
            index,
        );
        node.parent = Some(GroupId(index / 3));
        graph.nodes.push(node);
    }
    for (from, to) in [(0, 1), (0, 2), (3, 4), (3, 5)] {
        graph
            .edges
            .push(EdgeSpec::new(NodeId(from).into(), NodeId(to).into()));
    }
    let mut meter = Meter::default();
    let mut work = Work::new(&mut meter);
    let options = Options::default();
    let hierarchy = hierarchy::build(&graph, &options, &mut work).unwrap();
    let memo = RefCell::new(LevelMemo::new(hierarchy.levels.len()).unwrap());
    let keys = vec![None; graph.nodes.len() + graph.groups.len()];
    let first = Pass {
        graph: &graph,
        hierarchy: &hierarchy,
        options: &options,
        sides: &[],
        items: &keys,
        ports: &[],
        ordered_by_editor: false,
        lane_order_cache: None,
        leaf_orders: None,
        memo: Some(&memo),
    };
    let mut updated = keys.clone();
    updated[1] = Some(80.);
    updated[2] = Some(-80.);
    let edited = Pass {
        items: &updated,
        ..first
    };
    let mut frames = Frames::new(hierarchy.levels.len()).unwrap();
    let mut scratch = Expanded::default();
    let scoring = (u64::MAX, f64::INFINITY);
    let original = frames
        .draw(&first, &mut scratch, Some(scoring), &mut work)
        .unwrap()
        .unwrap();

    let measure = |frames: &mut Frames, pass: &Pass<'_>| {
        let mut meter = Meter::default();
        let mut work = Work::new(&mut meter);
        let mut expanded = Expanded::default();
        let result = frames
            .draw(pass, &mut expanded, Some(scoring), &mut work)
            .unwrap();
        work.finish().unwrap();
        (result, meter.0)
    };
    let (candidate, changed_work) = measure(&mut frames, &edited);
    assert_ne!(
        candidate.as_ref().unwrap().output.nodes,
        original.output.nodes
    );
    let (repeated, unchanged_work) = measure(&mut frames, &edited);
    let cold_pass = Pass {
        memo: None,
        ..edited
    };
    let (reference, cold_work) = measure(
        &mut Frames::new(hierarchy.levels.len()).unwrap(),
        &cold_pass,
    );
    assert_eq!(candidate, reference);
    assert!(
        repeated.is_none(),
        "an unchanged pass has no drawing to compare"
    );
    assert!(unchanged_work < changed_work && changed_work < cold_work);
}

#[test]
fn geometry_omits_crossing_work_when_compound_ports_cannot_be_reordered() {
    let mut graph = Graph::default();
    graph.groups.push(GroupSpec::new(0));
    for index in 0..16 {
        let mut node = NodeSpec::new(
            Size {
                width: 48.,
                height: 26.,
            },
            index,
        );
        node.parent = (index < 8).then_some(GroupId(0));
        graph.nodes.push(node);
    }
    for index in 0..8 {
        for target in [8 + index, 15 - index] {
            graph
                .edges
                .push(EdgeSpec::new(NodeId(index).into(), NodeId(target).into()));
        }
    }
    let mut options = Options::default();
    options.caps.max_ordered_compound_ports = 0;
    let mut full_work = Meter::default();
    let full =
        crate::layout_with_control(&graph, &options, &mut Default::default(), &mut full_work)
            .unwrap();
    let mut geometry_work = Meter::default();
    let geometry = crate::layout_geometry_with_control(
        &graph,
        &options,
        &mut Default::default(),
        &mut geometry_work,
    )
    .unwrap();
    assert!(!full.border_stitches.is_empty());
    assert_eq!(geometry, crate::LayoutGeometry::from(full));
    assert!(geometry_work.0 < full_work.0);
}

#[test]
fn a_nested_crossing_exposed_by_the_first_port_retry_is_rechecked() {
    let mut graph = Graph {
        groups: (0..3).map(GroupSpec::new).collect(),
        ..Graph::default()
    };
    graph.groups[0].parent = Some(GroupId(1));
    for (id, (parent, width, height)) in [
        (Some(0), 127., 45.),
        (Some(0), 109., 45.),
        (Some(0), 107., 56.),
        (Some(1), 75., 37.),
        (Some(1), 45., 60.),
        (Some(2), 139., 61.),
        (Some(2), 46., 66.),
        (None, 93., 61.),
        (None, 102., 27.),
    ]
    .into_iter()
    .enumerate()
    {
        let mut node = NodeSpec::new(Size { width, height }, id as u32);
        node.parent = parent.map(GroupId);
        graph.nodes.push(node);
    }
    graph.edges = [
        (5, 8),
        (5, 6),
        (7, 1),
        (8, 4),
        (7, 0),
        (1, 4),
        (1, 7),
        (3, 7),
        (3, 4),
        (0, 7),
        (6, 3),
        (8, 7),
        (0, 3),
        (6, 8),
        (4, 6),
    ]
    .into_iter()
    .map(|(from, to)| EdgeSpec::new(NodeId(from).into(), NodeId(to).into()))
    .collect();
    for width_policy in [
        WidthPolicy::Natural,
        WidthPolicy::FitWidth {
            max_width: 1200.0,
            allow_turn: true,
            turn_breakpoint: 640.0,
            fold_wide_ranks: false,
        },
    ] {
        let options = Options {
            width_policy,
            ..Options::default()
        };
        for options in [
            options,
            Options {
                routing: crate::RoutingStyle::Orthogonal,
                global_orthogonal: true,
                ..options
            },
        ] {
            let mut control = crate::NoopWorkControl;
            let drawing = crate::layout(&graph, &options).unwrap();
            if !options.global_orthogonal {
                assert_eq!(drawing.stats.routed_crossings, 1);
            }
            assert_eq!(
                drawing.stats.routed_crossings,
                crossings(
                    &graph,
                    &drawing,
                    options.routing,
                    &mut Work::new(&mut control)
                )
                .unwrap()
            );
            let geometry = crate::layout_geometry_with_control(
                &graph,
                &options,
                &mut Default::default(),
                &mut control,
            )
            .unwrap();
            assert_eq!(geometry, crate::LayoutGeometry::from(drawing));
        }
    }
}

#[test]
fn opposing_routes_follow_the_inner_order_at_a_shared_seam() {
    use crate::{Direction, Insets, MarkerMetrics, TitlePosition};

    let mut graph = Graph::default();
    for (id, (parent, direction, width)) in [
        (Some(1), None, 219.4),
        (Some(2), Some(Direction::Left), 204.7),
        (Some(3), Some(Direction::Up), 220.1),
        (None, Some(Direction::Right), 258.0),
    ]
    .into_iter()
    .enumerate()
    {
        graph.groups.push(GroupSpec {
            parent: parent.map(GroupId),
            direction,
            padding: Insets {
                top: 33.,
                right: 8.,
                bottom: 8.,
                left: 8.,
            },
            title: Some(Size { width, height: 17. }),
            title_position: TitlePosition::TopAuto,
            ..GroupSpec::new(id as u32)
        });
    }
    for (id, parent) in [
        None,
        Some(3),
        Some(2),
        Some(1),
        Some(0),
        Some(0),
        Some(1),
        Some(2),
        Some(3),
    ]
    .into_iter()
    .enumerate()
    {
        let height = if matches!(id, 0 | 7) { 56.4 } else { 41. };
        let mut node = NodeSpec::new(
            Size {
                width: 152.,
                height,
            },
            id as u32,
        );
        node.parent = parent.map(GroupId);
        node.port_span = Some(136.);
        node.perpendicular_port_span = Some(height - 16.);
        graph.nodes.push(node);
    }
    let marked = |mut edge: EdgeSpec, label_width: Option<f64>| {
        edge.label = label_width.map(|width| Size { width, height: 21. });
        edge.end_marker = MarkerMetrics {
            length: 16.62,
            width: 14.,
        };
        edge.set_marker_runways([0., 16.62]);
        edge
    };
    for (from, to, label_width) in [
        (0, 1, None),
        (1, 2, None),
        (2, 3, None),
        (3, 4, Some(38.2)),
        (4, 5, None),
        (5, 6, Some(36.6)),
        (6, 7, None),
        (7, 8, None),
        (8, 0, None),
    ] {
        graph.edges.push(marked(
            EdgeSpec::new(NodeId(from).into(), NodeId(to).into()),
            label_width,
        ));
    }
    graph.edges.extend([
        marked(EdgeSpec::new(GroupId(0).into(), NodeId(7).into()), None),
        marked(
            EdgeSpec::new(GroupId(2).into(), NodeId(0).into()),
            Some(102.8),
        ),
        marked(
            EdgeSpec::new(NodeId(5).into(), NodeId(1).into()),
            Some(123.7),
        ),
    ]);

    let options = Options::default();
    let drawing = crate::layout(&graph, &options).unwrap();
    assert_eq!(drawing.stats.routed_crossings, 0);
    assert!(drawing.groups.iter().all(|group| !group.title_struck));
    let seam_x = |edge| {
        let seam = drawing
            .border_stitches
            .iter()
            .find(|stitch| {
                stitch.group == GroupId(3) && stitch.side == Side::Top && stitch.edge.0 == edge
            })
            .unwrap();
        drawing.edges[edge as usize].points[seam.point].x
    };
    assert!(seam_x(0) - seam_x(10) >= options.spacing.min_port_pitch);
    assert!(seam_x(8) - seam_x(0) >= options.spacing.min_port_pitch);
}
