use super::*;
use crate::ComponentPacking;
use crate::{EdgeSpec, GroupId, GroupSpec, NodeId, NodeSpec, Size, WorkControl};

#[derive(Default)]
struct Meter(u64);

impl WorkControl for Meter {
    fn check(&mut self) -> Result<(), WorkError> {
        Ok(())
    }

    fn charge(&mut self, units: u64) -> Result<(), WorkError> {
        self.0 += units;
        Ok(())
    }
}

struct CappedMeter(u64);

impl WorkControl for CappedMeter {
    fn check(&mut self) -> Result<(), WorkError> {
        Ok(())
    }

    fn charge(&mut self, units: u64) -> Result<(), WorkError> {
        self.0 = self.0.checked_sub(units).ok_or(WorkError::Interrupted)?;
        Ok(())
    }

    fn try_charge_optional(&mut self, units: u64, headroom: u64) -> Result<bool, WorkError> {
        if units > self.0.saturating_sub(headroom) || headroom > self.0 {
            return Ok(false);
        }
        self.charge(units)?;
        Ok(true)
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
    let mut meter = CappedMeter(125_000);
    let layout =
        crate::layout_geometry_with_control(&graph, &options, &mut Default::default(), &mut meter)
            .unwrap();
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

    let mut fitted = options;
    fitted.width_policy = WidthPolicy::FitWidth(crate::FitWidthOptions {
        max_width: 520.0,
        allow_turn: false,
        turn_breakpoint: 0.0,
        fold_wide_ranks: true,
        ..crate::FitWidthOptions::new(520.0)
    });
    let fit_out = crate::layout_with_control(
        &graph,
        &fitted,
        &mut Default::default(),
        &mut CappedMeter(115_000),
    )
    .unwrap();
    let fit_geom = crate::layout_geometry_with_control(
        &graph,
        &fitted,
        &mut Default::default(),
        &mut CappedMeter(115_000),
    )
    .unwrap();
    assert_eq!(fit_geom, crate::LayoutGeometry::from(fit_out.clone()));
    assert!(
        fit_out.bounds.width <= 715.0 && fit_out.bounds.width < trusted.bounds.width,
        "P09b FitWidth 520 width regressed: fit={:.2} natural={:.2}",
        fit_out.bounds.width,
        trusted.bounds.width
    );
    assert!(
        fit_out.stats.routed_crossings <= 25,
        "P09b FitWidth 520 crossings regressed: {}",
        fit_out.stats.routed_crossings
    );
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
        options.width_policy = WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width,
            allow_turn: false,
            turn_breakpoint: 0.0,
            fold_wide_ranks: false,
            ..crate::FitWidthOptions::new(max_width)
        });
        options.packing_override = Some(ComponentPacking::FitWidth { max_width });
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
                let CandidateWidth::Actual(expected_width) = expected.width() else {
                    panic!("expected completed compound candidate");
                };
                assert!(proof.bound > max_width && proof.bound <= expected_width);
                proof
                    .resume(&graph, &options, &topology, &mut scratch, &mut work)
                    .unwrap()
            }
        };
        assert_eq!(actual.state.completed(), expected.state.completed());
        let mut cold = expected
            .finish(&graph, &options, &topology, &mut scratch, &mut work)
            .unwrap();
        let mut resumed = actual
            .finish(&graph, &options, &topology, &mut scratch, &mut work)
            .unwrap();
        cold.measure_crossings(&graph, options.routing, &mut work)
            .unwrap();
        resumed
            .measure_crossings(&graph, options.routing, &mut work)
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
        candidate.as_ref().unwrap().completed().output.nodes,
        original.completed().output.nodes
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
    assert_eq!(
        candidate.as_ref().map(PreparedState::completed),
        reference.as_ref().map(PreparedState::completed)
    );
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
        WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width: 1200.0,
            allow_turn: true,
            turn_breakpoint: 640.0,
            fold_wide_ranks: false,
            ..crate::FitWidthOptions::new(1200.0)
        }),
    ] {
        let options = Options {
            width_policy,
            ..Options::default()
        };
        for options in [
            options,
            Options {
                routing: crate::RoutingStyle::Orthogonal,
                ..options
            },
        ] {
            let mut control = crate::NoopWorkControl;
            let drawing = crate::layout(&graph, &options).unwrap();
            if options.routing != crate::RoutingStyle::Orthogonal {
                assert_eq!(drawing.stats.routed_crossings, 1);
            }
            assert_eq!(
                drawing.stats.routed_crossings,
                count_crossings(
                    &graph,
                    &drawing,
                    options.routing,
                    u64::MAX,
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
        drawing.edges[edge as usize].points[seam.point as usize].x
    };
    assert!(seam_x(0) - seam_x(10) >= options.spacing.min_port_pitch);
    assert!(seam_x(8) - seam_x(0) >= options.spacing.min_port_pitch);
}

#[test]
fn level_memo_hit_and_lane_root_do_not_leak_editor_choice() {
    use crate::{Direction, OrderHint};

    // 1. LevelMemo hit must not mutate `work.editor_choice` directly.
    let mut graph = Graph::default();
    graph.groups.push(GroupSpec::new(0));
    for i in 0..3_u32 {
        let mut n = NodeSpec::new(
            Size {
                width: 48.0,
                height: 26.0,
            },
            i,
        );
        n.parent = Some(GroupId(0));
        graph.nodes.push(n);
    }
    for (i, cross_key) in [(1, 100.0), (2, -100.0)] {
        graph.nodes[i].order_hint = Some(OrderHint { rank: 1, cross_key });
        graph.nodes[i].order_hint_direction = Some(Direction::Down);
    }
    graph.edges = vec![
        EdgeSpec::new(NodeId(0).into(), NodeId(1).into()),
        EdgeSpec::new(NodeId(0).into(), NodeId(2).into()),
    ];
    let options = Options::default();
    let mut control = crate::NoopWorkControl;
    let mut work = Work::new(&mut control);
    let hierarchy = hierarchy::build(&graph, &options, &mut work).unwrap();
    let memo = RefCell::new(LevelMemo::new(hierarchy.levels.len()).unwrap());
    let keys = vec![None; graph.nodes.len() + graph.groups.len()];
    let pass = Pass {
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
    let levels = vec![None; hierarchy.levels.len()];
    let mut expanded = Expanded::default();
    let mut memo = memo.borrow_mut();
    let first = solve::level(0, &pass, &levels, &mut memo, &mut expanded, &mut work).unwrap();
    assert!(memo.arena.get(first).editor_choice);
    assert!(
        !work.editor_choice,
        "cache miss must not leak editor_choice"
    );
    let hit = solve::level(0, &pass, &levels, &mut memo, &mut expanded, &mut work).unwrap();
    assert_eq!(first, hit);
    assert!(memo.arena.get(hit).editor_choice);
    assert!(!work.editor_choice, "cache hit must not leak editor_choice");

    // 2. Swimlane root must capture `editor_choice` onto `frame.editor_choice` without leaking.
    let lane_graph = Graph {
        groups: vec![GroupSpec::new(0)],
        lane_order: vec![GroupId(0)],
        nodes: graph.nodes.clone(),
        edges: graph.edges.clone(),
        ..Graph::default()
    };
    let lane_h = hierarchy::build(&lane_graph, &options, &mut work).unwrap();
    let lane_keys = vec![None; lane_graph.nodes.len() + lane_graph.groups.len()];
    let lane_pass = Pass {
        graph: &lane_graph,
        hierarchy: &lane_h,
        options: &options,
        sides: &[],
        items: &lane_keys,
        ports: &[],
        ordered_by_editor: false,
        lane_order_cache: None,
        leaf_orders: None,
        memo: None,
    };
    let lane_arena = FrameArena::default();
    let lane_frames = vec![None; lane_h.levels.len()];
    let lanes::LaneRoot::Completed(root) = solve::lane_root(
        &lane_pass,
        lane_arena.view(&lane_frames),
        &mut expanded,
        &mut work,
    )
    .unwrap() else {
        panic!("natural swimlane root must complete immediately");
    };
    assert!(root.editor_choice);
    assert!(
        !work.editor_choice,
        "lane root solve must capture editor_choice on Frame instead of leaking into Work"
    );
}

#[test]
fn level_memo_distinguishes_port_sep_bus_routing_reuse_and_caps() {
    let mut graph = Graph::default();
    graph.groups.push(GroupSpec::new(0));
    for i in 0..3_u32 {
        let mut n = NodeSpec::new(
            Size {
                width: 48.0,
                height: 26.0,
            },
            i,
        );
        n.parent = Some(GroupId(0));
        graph.nodes.push(n);
    }
    graph.edges = vec![
        EdgeSpec::new(NodeId(0).into(), NodeId(1).into()),
        EdgeSpec::new(NodeId(0).into(), NodeId(2).into()),
    ];
    let base = Options::default();
    let mut control = crate::NoopWorkControl;
    let mut work = Work::new(&mut control);
    let hierarchy = hierarchy::build(&graph, &base, &mut work).unwrap();
    let keys = vec![None; graph.nodes.len() + graph.groups.len()];
    let levels = vec![None; hierarchy.levels.len()];
    let mut expanded = Expanded::default();

    let mut variants = Vec::new();
    let mut add = |mutate: fn(&mut Options)| {
        let mut o = base;
        mutate(&mut o);
        variants.push(o);
    };
    add(|o| o.spacing.port_sep += 10.0);
    add(|o| o.bus_routing = !o.bus_routing);
    add(|o| o.reuse_unchanged_components = !o.reuse_unchanged_components);
    add(|o| o.caps.max_sweeps += 1);
    add(|o| o.caps.max_transpose_nodes += 1);
    add(|o| o.caps.max_weighed_gap_pieces += 1);
    add(|o| o.caps.max_ortho_grid_nodes += 1);

    for variant in variants {
        let memo = RefCell::new(LevelMemo::new(hierarchy.levels.len()).unwrap());
        let base_pass = Pass {
            graph: &graph,
            hierarchy: &hierarchy,
            options: &base,
            sides: &[],
            items: &keys,
            ports: &[],
            ordered_by_editor: false,
            lane_order_cache: None,
            leaf_orders: None,
            memo: Some(&memo),
        };
        let mut memo = memo.borrow_mut();
        let first =
            solve::level(0, &base_pass, &levels, &mut memo, &mut expanded, &mut work).unwrap();
        let var_pass = Pass {
            options: &variant,
            ..base_pass
        };
        let second =
            solve::level(0, &var_pass, &levels, &mut memo, &mut expanded, &mut work).unwrap();
        assert!(
            first != second,
            "LevelMemo falsely returned cached frame when options changed: {variant:?}"
        );
    }
}

#[test]
fn memoized_siblings_respect_the_remaining_dummy_budget() {
    let mut graph = Graph::default();
    for group in 0..2 {
        graph.groups.push(GroupSpec::new(group));
        let first = 3 * group;
        for i in 0..3 {
            let mut node = NodeSpec::new(
                Size {
                    width: 48.0,
                    height: 26.0,
                },
                first + i,
            );
            node.parent = Some(GroupId(group));
            graph.nodes.push(node);
        }
        for (from, to) in [(0, 1), (1, 2), (0, 2)] {
            graph.edges.push(EdgeSpec::new(
                NodeId(first + from).into(),
                NodeId(first + to).into(),
            ));
        }
    }
    let mut control = crate::NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut options = Options {
        compact_ranks: false,
        ..Default::default()
    };
    options.caps.max_dummies = 3;
    let hierarchy = hierarchy::build(&graph, &options, &mut work).unwrap();
    let memo = RefCell::new(LevelMemo::new(hierarchy.levels.len()).unwrap());
    let pass = Pass {
        graph: &graph,
        hierarchy: &hierarchy,
        options: &options,
        sides: &[],
        items: &[None; 8],
        ports: &[],
        ordered_by_editor: false,
        lane_order_cache: None,
        leaf_orders: None,
        memo: Some(&memo),
    };
    let mut expanded = Expanded::default();
    let mut frames = Frames::new(hierarchy.levels.len()).unwrap();
    let [.., second, first] = hierarchy.order.as_slice() else {
        panic!("expected two sibling levels");
    };
    let mut draw = |frames: &mut Frames, cap| {
        let mut options = options;
        options.caps.max_dummies = cap;
        frames
            .draw(
                &Pass {
                    options: &options,
                    ..pass
                },
                &mut expanded,
                None,
                &mut work,
            )
            .unwrap();
        [*first, *second].map(|id| frames.levels[id].unwrap())
    };
    let warm = draw(&mut frames, 3);
    let tight = draw(&mut frames, 1);
    {
        let memo = memo.borrow();
        assert_eq!(memo.arena.get(tight[0]).stats.dummy_nodes, 1);
        assert_eq!(memo.arena.get(tight[1]).stats.dummy_nodes, 0);
        assert_eq!(memo.arena.get(tight[1]).stats.direct_fallback_edges, 1);
    }
    let both_fit = draw(&mut frames, 2);
    assert_eq!(memo.borrow().arena.get(both_fit[1]).stats.dummy_nodes, 1);
    assert_ne!(
        warm[1], tight[1],
        "tight cap must not reuse the uncapped sibling frame"
    );
    assert_eq!(
        warm[1], both_fit[1],
        "uncapped sibling frame is reused whenever the remaining dummy budget still covers it"
    );
}

#[test]
fn downstream_unchanged_subgraph_hits_level_memo_when_upstream_dummy_count_changes() {
    let mut graph = Graph::default();
    for group in 0..2 {
        graph.groups.push(GroupSpec::new(group));
        let first = 4 * group;
        for i in 0..4 {
            let mut node = NodeSpec::new(
                Size {
                    width: 48.0,
                    height: 26.0,
                },
                first + i,
            );
            node.parent = Some(GroupId(group));
            graph.nodes.push(node);
        }
        // Group 0 gets a spanning edge whose dummy count changes when its entry/exit port
        // hints change; Group 1 stays completely unchanged across passes.
        for (from, to) in [(0, 1), (1, 2), (2, 3), (0, 3)] {
            graph.edges.push(EdgeSpec::new(
                NodeId(first + from).into(),
                NodeId(first + to).into(),
            ));
        }
    }
    // Cross-group border on group 0 only so changing its port hint alters group 0's solve.
    let mut outside = NodeSpec::new(
        Size {
            width: 48.0,
            height: 26.0,
        },
        8,
    );
    outside.parent = None;
    graph.nodes.push(outside);
    graph
        .edges
        .push(EdgeSpec::new(NodeId(8).into(), NodeId(0).into()));
    graph
        .edges
        .push(EdgeSpec::new(NodeId(8).into(), NodeId(2).into()));

    let mut control = crate::NoopWorkControl;
    let mut work = Work::new(&mut control);
    let options = Options {
        compact_ranks: false,
        ..Default::default()
    };
    let topology = Topology::new(&graph, &options, &mut work).unwrap();
    let mut expanded = Expanded::default();
    let mut frames = Frames::new(topology.hierarchy.levels.len()).unwrap();
    let item_count = graph.nodes.len() + graph.groups.len();
    let no_items = vec![None; item_count];
    let ports_a = vec![None; topology.hierarchy.borders.len()];
    let mut ports_b = vec![None; topology.hierarchy.borders.len()];
    for (idx, hint) in ports_b.iter_mut().enumerate() {
        *hint = Some(-(idx as f64) * 100.0);
    }

    let base_pass = Pass {
        graph: &graph,
        hierarchy: &topology.hierarchy,
        options: &options,
        sides: &topology.sides,
        items: &no_items,
        ports: &ports_a,
        ordered_by_editor: false,
        #[cfg(feature = "lanes")]
        lane_order_cache: None,
        leaf_orders: None,
        memo: Some(&topology.memo),
    };
    frames
        .draw(&base_pass, &mut expanded, None, &mut work)
        .unwrap();
    let group1_first = frames.levels[1].unwrap();
    // Simulate a refinement pass where upstream budget shifted by 1 dummy (e.g. an upstream
    // subgraph changed its dummy count), while group 1's own inputs remained identical.
    let mut shifted_options = options;
    shifted_options.caps.max_dummies -= 1;
    let shifted_pass = Pass {
        options: &shifted_options,
        ports: &ports_b,
        ..base_pass
    };
    let mut cand = frames.clone_from(&mut work).unwrap();
    cand.draw(&shifted_pass, &mut expanded, None, &mut work)
        .unwrap();
    let group1_second = cand.levels[1].unwrap();
    assert_eq!(
        group1_first, group1_second,
        "unchanged downstream subgraph must hit LevelMemo even when remaining max_dummies shifts"
    );
}

#[test]
fn compound_ordering_and_port_refinement_avoid_500_edge_cliff_when_borders_are_sparse() {
    let mut graph = Graph::default();
    for group in 0..2 {
        graph.groups.push(GroupSpec::new(group));
    }
    // Two subgraphs with 520 internal edges total (> default max_ordered_compound_edges = 500)
    // and 4 intentionally crossed inter-group edges.
    for group in 0..2_u32 {
        let base = group * 265;
        for i in 0..265 {
            let mut node = NodeSpec::new(
                Size {
                    width: 40.0,
                    height: 24.0,
                },
                base + i,
            );
            node.parent = Some(GroupId(group));
            graph.nodes.push(node);
        }
        for i in 0..260 {
            graph.edges.push(EdgeSpec::new(
                NodeId(base + i).into(),
                NodeId(base + i + 1).into(),
            ));
        }
    }
    // 4 reversed cross-group edges between group 0 and group 1 (8 borders total).
    for k in 0..4_u32 {
        graph.edges.push(EdgeSpec::new(
            NodeId(k).into(),
            NodeId(265 + (3 - k)).into(),
        ));
    }
    assert!(graph.edges.len() > Options::default().caps.max_ordered_compound_edges);

    let mut control = crate::NoopWorkControl;
    let mut work = Work::new(&mut control);
    let options = Options::default();
    let topology = Topology::new(&graph, &options, &mut work).unwrap();
    let mut expanded = Expanded::default();

    let ordered = topology
        .order(&graph, &options, &mut expanded, &mut work)
        .unwrap();
    assert!(
        ordered.hints.is_some(),
        "sparse cross-group ordering must stay active past 500 total edges"
    );

    let prepared = Prepared::draw(&graph, &options, &topology, &mut expanded, &mut work).unwrap();
    assert!(
        prepared.order.refine_ports,
        "port refinement must stay active past 500 total edges when cross-group borders are sparse"
    );
}

#[test]
fn compound_clearance_covers_an_interior_sweep_but_excludes_a_stitched_edge() {
    let mut graph = Graph::default();
    let mut group = GroupSpec::new(0);
    group.padding = crate::Insets {
        top: 24.0,
        right: 24.0,
        bottom: 24.0,
        left: 24.0,
    };
    graph.groups.push(group);
    for id in 0..4 {
        let mut node = NodeSpec::new(
            Size {
                width: 48.0,
                height: 32.0,
            },
            id,
        );
        node.parent = (id != 2).then_some(GroupId(0));
        graph.nodes.push(node);
    }
    let mut interior = EdgeSpec::new(NodeId(0).into(), NodeId(1).into());
    interior.source_port = PortSideHint::FixedOffset {
        side: Side::Bottom,
        offset: -6.0,
    };
    interior.target_port = PortSideHint::FixedOffset {
        side: Side::Top,
        offset: 6.0,
    };
    interior.start_marker = crate::MarkerMetrics {
        length: 8.0,
        width: 6.0,
    };
    graph.edges.push(interior);
    graph
        .edges
        .push(EdgeSpec::new(NodeId(1).into(), NodeId(2).into()));
    graph
        .edges
        .push(EdgeSpec::new(NodeId(0).into(), NodeId(3).into()));

    let drawing = crate::layout(&graph, &Options::default()).unwrap();
    let route = &drawing.edges[0];
    assert!(
        route.points.windows(2).any(|pair| pair[0].x != pair[1].x),
        "{route:?}"
    );
    assert!(route.corridor_clearance > 2.0, "{route:?}");
    assert!(drawing.border_stitches.iter().any(|s| s.edge.0 == 1));
    assert_eq!(drawing.edges[1].corridor_clearance, 0.0);
}

#[test]
fn assembled_clearance_accounts_for_foreign_labels_titles_and_markers() {
    use crate::{Axis, EdgeGeometry, GroupGeometry, MarkerMetrics, Point, Rect, RoutePoint};

    let node = |x, y| Rect {
        x,
        y,
        width: 20.0,
        height: 16.0,
    };
    let route = |points: &[(f64, f64)], ports| EdgeGeometry {
        points: points
            .iter()
            .map(|&(x, y)| RoutePoint::new(x, y, Axis::Vertical))
            .collect(),
        ports,
        label_center: None,
        start_label_center: None,
        end_label_center: None,
        shared_bus: false,
        corridor_clearance: 0.0,
        reversed_for_ranking: false,
    };
    let mut graph = Graph {
        groups: vec![GroupSpec::new(0)],
        nodes: (0..3)
            .map(|id| {
                let mut spec = NodeSpec::new(
                    Size {
                        width: 20.0,
                        height: 16.0,
                    },
                    id,
                );
                spec.parent = Some(GroupId(0));
                spec
            })
            .collect(),
        edges: vec![
            EdgeSpec::new(NodeId(0).into(), NodeId(1).into()),
            EdgeSpec::new(NodeId(2).into(), NodeId(2).into()),
        ],
        ..Default::default()
    };
    graph.edges[0].start_marker = MarkerMetrics {
        length: 6.0,
        width: 6.0,
    };
    let mut interior = route(&[(40.0, 40.0), (55.0, 96.0)], (Side::Bottom, Side::Top));
    interior.corridor_clearance = 14.0;
    let drawing = LayoutOutput {
        geometry: crate::LayoutGeometry {
            nodes: vec![node(30.0, 24.0), node(45.0, 96.0), node(91.0, 40.0)],
            groups: vec![GroupGeometry {
                effective_padding: Default::default(),
                parent: None,
                rect: Rect {
                    width: 150.0,
                    height: 140.0,
                    ..Default::default()
                },
                title_center: None,
                title_struck: false,
                effective_direction: graph.direction,
            }],
            edges: vec![
                interior,
                route(
                    &[(101.0, 56.0), (101.0, 70.0), (111.0, 48.0)],
                    (Side::Bottom, Side::Right),
                ),
            ],
            ..Default::default()
        },
        ..Default::default()
    };
    let solve = |graph: &Graph, mut drawing: LayoutOutput| {
        clearance::certify_assembled(
            graph,
            &mut drawing,
            &Options::default(),
            None,
            &mut Work::new(&mut crate::NoopWorkControl),
        )
        .unwrap();
        drawing.edges[0].corridor_clearance
    };
    assert_eq!(
        solve(&graph, drawing.clone()),
        14.0,
        "own marker must be excluded"
    );

    let near = Point { x: 65.0, y: 66.0 };
    let size = Size {
        width: 8.0,
        height: 10.0,
    };
    let mut labeled = drawing.clone();
    graph.edges[1].label = Some(size);
    labeled.edges[1].label_center = Some(near);
    let label_radius = solve(&graph, labeled);
    assert!((5.99..6.0).contains(&label_radius), "{label_radius}");
    graph.edges[1].label = None;

    let mut titled = drawing.clone();
    graph.groups[0].title = Some(size);
    titled.groups[0].title_center = Some(near);
    let title_radius = solve(&graph, titled);
    assert_eq!(title_radius, label_radius);
    graph.groups[0].title = None;

    graph.edges[1].start_marker = MarkerMetrics {
        length: 8.0,
        width: 80.0,
    };
    let marker_radius = solve(&graph, drawing);
    assert_eq!(marker_radius, label_radius);
}

#[test]
fn assembled_clearance_includes_foreign_offset_diamonds_in_drawing_axes() {
    use crate::{Axis, Direction, EdgeGeometry, Rect, RoutePoint, ShapeContourHint};

    let size = Size {
        width: 20.0,
        height: 20.0,
    };
    let mut graph = Graph {
        direction: Direction::Right,
        nodes: (0..3).map(|id| NodeSpec::new(size, id)).collect(),
        edges: vec![EdgeSpec::new(NodeId(0).into(), NodeId(1).into())],
        ..Default::default()
    };
    let node = |x, y| Rect {
        x,
        y,
        width: size.width,
        height: size.height,
    };
    let drawing = LayoutOutput {
        geometry: crate::LayoutGeometry {
            nodes: vec![node(0.0, 0.0), node(80.0, 0.0), node(40.0, 16.0)],
            edges: vec![EdgeGeometry {
                points: vec![
                    RoutePoint::new(20.0, 10.0, Axis::Horizontal),
                    RoutePoint::new(80.0, 10.0, Axis::Horizontal),
                ],
                ports: (Side::Right, Side::Left),
                label_center: None,
                start_label_center: None,
                end_label_center: None,
                shared_bus: false,
                corridor_clearance: 12.0,
                reversed_for_ranking: false,
            }],
            direction: graph.direction,
            ..Default::default()
        },
        ..Default::default()
    };
    let certify = |graph: &Graph| {
        let mut drawing = drawing.clone();
        clearance::certify_assembled(
            graph,
            &mut drawing,
            &Options::default(),
            None,
            &mut Work::new(&mut crate::NoopWorkControl),
        )
        .unwrap();
        drawing.edges[0].corridor_clearance
    };

    assert!((5.99..6.0).contains(&certify(&graph)));
    graph.nodes[2].contour = ShapeContourHint::OffsetDiamond { x: 0.0, y: -8.0 };
    assert_eq!(certify(&graph), 0.0);
}

#[test]
fn assembled_clearance_preserves_nested_frame_and_title_distances() {
    use crate::{Axis, EdgeGeometry, GroupGeometry, Point, Rect, RoutePoint};

    let size = Size {
        width: 20.0,
        height: 20.0,
    };
    let mut graph = Graph {
        groups: vec![GroupSpec::new(0), GroupSpec::new(1)],
        nodes: (0..65).map(|id| NodeSpec::new(size, id)).collect(),
        edges: vec![EdgeSpec::new(NodeId(0).into(), NodeId(1).into())],
        ..Default::default()
    };
    graph.groups[1].parent = Some(GroupId(0));
    let frame = |x, y, width, height, parent| GroupGeometry {
        effective_padding: Default::default(),
        parent,
        rect: Rect {
            x,
            y,
            width,
            height,
        },
        title_center: None,
        title_struck: false,
        effective_direction: graph.direction,
    };
    let drawing = LayoutOutput {
        geometry: crate::LayoutGeometry {
            nodes: vec![
                Rect {
                    x: 200.0,
                    width: size.width,
                    height: size.height,
                    ..Default::default()
                };
                65
            ],
            groups: vec![
                frame(0.0, 0.0, 150.0, 140.0, None),
                frame(32.0, 30.0, 60.0, 90.0, Some(GroupId(0))),
            ],
            edges: vec![EdgeGeometry {
                points: vec![
                    RoutePoint::new(40.0, 40.0, Axis::Vertical),
                    RoutePoint::new(40.0, 96.0, Axis::Vertical),
                ],
                ports: (Side::Bottom, Side::Top),
                label_center: None,
                start_label_center: None,
                end_label_center: None,
                shared_bus: false,
                corridor_clearance: 18.0,
                reversed_for_ranking: false,
            }],
            ..Default::default()
        },
        ..Default::default()
    };
    let certify = |graph: &Graph, mut drawing: LayoutOutput| {
        clearance::certify_assembled(
            graph,
            &mut drawing,
            &Options::default(),
            None,
            &mut Work::new(&mut crate::NoopWorkControl),
        )
        .unwrap();
        drawing.edges[0].corridor_clearance
    };
    let slack = 1.01e-6 + 64.0 * f64::EPSILON * 96.0;
    assert_eq!(certify(&graph, drawing.clone()), (40.0 - slack) - 32.0);

    let mut titled = drawing.clone();
    graph.groups[1].title = Some(Size {
        width: 8.0,
        height: 10.0,
    });
    titled.groups[1].title_center = Some(Point { x: 50.0, y: 66.0 });
    assert_eq!(certify(&graph, titled), 46.0 - (40.0 + slack));

    let mut crossing = drawing;
    crossing.groups[1].rect.height = 50.0;
    assert_eq!(certify(&graph, crossing), 0.0);
}

#[test]
fn compound_border_seats_wide_markers_with_an_ink_gap() {
    let mut graph = Graph {
        groups: vec![GroupSpec::new(0)],
        ..Default::default()
    };
    let mut node = NodeSpec::new(
        Size {
            width: 24.0,
            height: 36.0,
        },
        0,
    );
    node.parent = Some(GroupId(0));
    graph.nodes.push(node);
    let widths = [54.0, 50.0];
    for (width, side) in widths.into_iter().zip([Side::Left, Side::Right]) {
        let mut edge = EdgeSpec::new(GroupId(0).into(), NodeId(0).into());
        edge.source_port = PortSideHint::Side(Side::Top);
        edge.target_port = PortSideHint::Side(side);
        edge.start_marker = crate::MarkerMetrics {
            length: 10.0,
            width,
        };
        graph.edges.push(edge);
    }
    let drawing = crate::layout(&graph, &Options::default()).unwrap();
    let [a, b] = [0, 1].map(|i| drawing.edges[i].points[0]);
    assert_eq!(a.y, drawing.groups[0].rect.y);
    assert_eq!(b.y, a.y);
    let required = (widths[0] + widths[1]) * 0.5 + crate::PORT_INK_GAP;
    assert!((a.x - b.x).abs() >= required, "{a:?} and {b:?}");
}

#[test]
fn topology_order_uses_real_node_spacing_when_positions_are_assigned() {
    let mut graph = Graph::default();
    graph.groups.push(GroupSpec::new(0));
    for i in 0..4_u32 {
        let mut n = NodeSpec::new(
            Size {
                width: 60.0,
                height: 30.0,
            },
            i,
        );
        n.parent = (i >= 2).then_some(GroupId(0));
        graph.nodes.push(n);
    }
    graph.edges = vec![
        EdgeSpec::new(NodeId(0).into(), NodeId(2).into()),
        EdgeSpec::new(NodeId(1).into(), NodeId(3).into()),
    ];
    let mut narrow = Options::default();
    narrow.spacing.node = 10.0;
    let mut wide = Options::default();
    wide.spacing.node = 140.0;

    let mut control = crate::NoopWorkControl;
    let mut work = Work::new(&mut control);
    let topology = Topology::new(&graph, &narrow, &mut work).unwrap();
    assert!(topology.root_returns.is_none());
    let mut expanded = Expanded::default();
    let ord_narrow = topology
        .order(&graph, &narrow, &mut expanded, &mut work)
        .unwrap();
    let ord_wide = topology
        .order(&graph, &wide, &mut expanded, &mut work)
        .unwrap();
    let h_narrow = ord_narrow.hints.unwrap();
    let h_wide = ord_wide.hints.unwrap();
    let span_narrow = (h_narrow.items[1].unwrap() - h_narrow.items[0].unwrap()).abs();
    let span_wide = (h_wide.items[1].unwrap() - h_wide.items[0].unwrap()).abs();
    assert!(
        span_wide > span_narrow + 50.0,
        "expected BK flat order span to reflect real spacing.node: narrow={span_narrow}, wide={span_wide}"
    );
}

#[test]
fn port_turn_hints_skips_own_group_border_and_splits_opposite_end_faces() {
    use crate::{
        BorderStitch, Direction, EdgeGeometry, EdgeId, Endpoint, GroupGeometry, LayoutStats, Rect,
        RoutePoint, Side,
    };

    let mut graph = Graph::default();
    let mut g0 = GroupSpec::new(0);
    g0.direction = Some(Direction::Down);
    let mut g1 = GroupSpec::new(1);
    g1.direction = Some(Direction::Up);
    graph.groups = vec![g0, g1];
    for (id, parent) in [(0, 0), (1, 0), (2, 0), (3, 1), (4, 1), (5, 1)] {
        let mut n = NodeSpec::new(
            Size {
                width: 40.0,
                height: 20.0,
            },
            id,
        );
        n.parent = Some(GroupId(parent));
        graph.nodes.push(n);
    }
    graph.edges = vec![
        EdgeSpec::new(NodeId(0).into(), NodeId(3).into()), // edge 0: g0 Bottom -> g1 Top
        EdgeSpec::new(NodeId(1).into(), NodeId(4).into()), // edge 1: g0 Bottom -> g1 Top
        EdgeSpec::new(NodeId(2).into(), Endpoint::Group(GroupId(0))), // edge 2: own-member border on g0 Bottom
        EdgeSpec::new(NodeId(5).into(), NodeId(3).into()), // internal edge in g1 so Direction::Up applies
    ];

    let mut options = Options::default();
    options.group_policy.inherit_crossed_direction = false;
    let mut control = crate::NoopWorkControl;
    let mut work = Work::new(&mut control);
    let topology = Topology::new(&graph, &options, &mut work).unwrap();
    assert_eq!(topology.hierarchy.levels[0].direction, Direction::Down);
    assert_eq!(topology.hierarchy.levels[1].direction, Direction::Up);
    // Ensure edge 2 owns a border on Group 0's Bottom face and edges 0..2 own borders on g0 Bottom and g1 Top.
    let mut sides = topology.sides.clone();
    for (b_idx, rec) in topology.hierarchy.borders.iter().enumerate() {
        sides[b_idx] = if rec.level == 0 {
            Side::Bottom
        } else {
            Side::Top
        };
    }

    // Synthetic crossed output:
    // edge 0 leaves g0 Bottom at x=20 and enters g1 Top at x=80
    // edge 1 leaves g0 Bottom at x=80 and enters g1 Top at x=20
    // edge 2 has NO BorderStitch because it ends on Group 0 itself.
    let output = LayoutOutput {
        geometry: crate::LayoutGeometry {
            bounds: Size {
                width: 120.0,
                height: 220.0,
            },
            nodes: vec![Rect::default(); 6],
            node_ranks: vec![0; 6],
            groups: vec![
                GroupGeometry {
                    effective_padding: Default::default(),
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 120.0,
                        height: 100.0,
                    },
                    parent: None,
                    title_center: None,
                    title_struck: false,
                    effective_direction: Direction::Down,
                },
                GroupGeometry {
                    effective_padding: Default::default(),
                    rect: Rect {
                        x: 0.0,
                        y: 150.0,
                        width: 120.0,
                        height: 70.0,
                    },
                    parent: None,
                    title_center: None,
                    title_struck: false,
                    effective_direction: Direction::Up,
                },
            ],
            edges: vec![
                EdgeGeometry {
                    points: vec![
                        RoutePoint::new(20.0, 50.0, Axis::Vertical),
                        RoutePoint::new(20.0, 100.0, Axis::Vertical),
                        RoutePoint::new(80.0, 150.0, Axis::Vertical),
                        RoutePoint::new(80.0, 180.0, Axis::Vertical),
                    ],
                    ports: (Side::Bottom, Side::Top),
                    label_center: None,
                    start_label_center: None,
                    end_label_center: None,
                    corridor_clearance: 0.0,
                    shared_bus: false,
                    reversed_for_ranking: false,
                },
                EdgeGeometry {
                    points: vec![
                        RoutePoint::new(80.0, 50.0, Axis::Vertical),
                        RoutePoint::new(80.0, 100.0, Axis::Vertical),
                        RoutePoint::new(20.0, 150.0, Axis::Vertical),
                        RoutePoint::new(20.0, 180.0, Axis::Vertical),
                    ],
                    ports: (Side::Bottom, Side::Top),
                    label_center: None,
                    start_label_center: None,
                    end_label_center: None,
                    corridor_clearance: 0.0,
                    shared_bus: false,
                    reversed_for_ranking: false,
                },
                EdgeGeometry {
                    points: vec![
                        RoutePoint::new(50.0, 50.0, Axis::Vertical),
                        RoutePoint::new(50.0, 100.0, Axis::Vertical),
                    ],
                    ports: (Side::Bottom, Side::Bottom),
                    label_center: None,
                    start_label_center: None,
                    end_label_center: None,
                    corridor_clearance: 0.0,
                    shared_bus: false,
                    reversed_for_ranking: false,
                },
            ],
            border_stitches: vec![
                BorderStitch {
                    edge: EdgeId(0),
                    point: 1,
                    group: GroupId(0),
                    side: Side::Bottom,
                },
                BorderStitch {
                    edge: EdgeId(0),
                    point: 2,
                    group: GroupId(1),
                    side: Side::Top,
                },
                BorderStitch {
                    edge: EdgeId(1),
                    point: 1,
                    group: GroupId(0),
                    side: Side::Bottom,
                },
                BorderStitch {
                    edge: EdgeId(1),
                    point: 2,
                    group: GroupId(1),
                    side: Side::Top,
                },
            ],
            direction: Direction::Down,
            truncated_routes: Vec::new(),
        },
        stats: LayoutStats::default(),
    };

    let no_keys = vec![None; graph.nodes.len() + graph.groups.len()];
    let no_ports = vec![None; topology.hierarchy.borders.len()];
    let pass = Pass {
        graph: &graph,
        hierarchy: &topology.hierarchy,
        options: &options,
        sides: &sides,
        items: &no_keys,
        ports: &no_ports,
        ordered_by_editor: false,
        lane_order_cache: None,
        leaf_orders: None,
        memo: None,
    };

    let (all_hints, split) = port_turn_hints(&pass, &output, false, FaceFilter::All, &mut work)
        .unwrap()
        .expect("both facing end faces should produce turn hints despite own-member border");
    assert_eq!(
        split,
        Some([FaceFilter::Low, FaceFilter::High]),
        "opposite-direction facing `end` faces must fall back to Low/High half-split"
    );
    // All 4 stitched borders (edges 0 and 1 on groups 0 and 1) must receive hints, while own-member edge 2 stays None.
    for (b_idx, rec) in topology.hierarchy.borders.iter().enumerate() {
        if rec.edge == 2 {
            assert!(all_hints[b_idx].is_none());
        } else {
            assert!(
                all_hints[b_idx].is_some(),
                "stitched border {b_idx} (level={}, edge={}) should have a hint",
                rec.level,
                rec.edge
            );
        }
    }
    let (low_hints, _) = port_turn_hints(&pass, &output, false, FaceFilter::Low, &mut work)
        .unwrap()
        .expect("Low filter should target Group 1 Top face");
    let (high_hints, _) = port_turn_hints(&pass, &output, false, FaceFilter::High, &mut work)
        .unwrap()
        .expect("High filter should target Group 0 Bottom face");
    for (b_idx, rec) in topology.hierarchy.borders.iter().enumerate() {
        if rec.edge != 2 {
            assert_eq!(low_hints[b_idx].is_some(), rec.level == 1);
            assert_eq!(high_hints[b_idx].is_some(), rec.level == 0);
        }
    }
}

#[test]
fn weighted_single_node_group_dotted_cycle_keeps_consistent_sides_and_zero_overlap() {
    use crate::{CyclePolicy, Direction, EdgeSpec, RoutingStyle};

    // Astra's 4 single-node-group dotted-cycle:
    //   G0={a}, G1={b}, G2={x}, G3={y}
    //   a -.-> b (weight 0.5), x --> b (1.0), b --> y (1.0), b --> a (1.0)
    // `compound/sides.rs` must project the exact edge weight so border port sides agree
    // with formal `flat` ranking and never produce antiparallel overlapping shafts.
    let mut graph = Graph {
        direction: Direction::Down,
        groups: (0..4)
            .map(|seq| {
                let mut g = GroupSpec::new(seq);
                g.padding = crate::Insets {
                    top: 16.0,
                    right: 16.0,
                    bottom: 16.0,
                    left: 16.0,
                };
                g
            })
            .collect(),
        nodes: (0..4)
            .map(|seq| {
                let mut n = NodeSpec::new(
                    Size {
                        width: 80.0,
                        height: 40.0,
                    },
                    seq,
                );
                n.parent = Some(GroupId(seq));
                n
            })
            .collect(),
        edges: vec![
            {
                let mut e = EdgeSpec::new(NodeId(0).into(), NodeId(1).into());
                e.weight = 0.5;
                e
            },
            EdgeSpec::new(NodeId(2).into(), NodeId(1).into()),
            EdgeSpec::new(NodeId(1).into(), NodeId(3).into()),
            EdgeSpec::new(NodeId(1).into(), NodeId(0).into()),
        ],
        ..Graph::default()
    };
    let endpoints = [(0usize, 1usize), (2, 1), (1, 3), (1, 0)];
    let collinear_overlap = |a: &crate::EdgeGeometry, b: &crate::EdgeGeometry| -> bool {
        for sa in a.points.windows(2) {
            for sb in b.points.windows(2) {
                let (ax0, ay0, ax1, ay1) = (sa[0].x, sa[0].y, sa[1].x, sa[1].y);
                let (bx0, by0, bx1, by1) = (sb[0].x, sb[0].y, sb[1].x, sb[1].y);
                if (ax0 - ax1).abs() < 1e-6 && (bx0 - bx1).abs() < 1e-6 && (ax0 - bx0).abs() < 1e-6
                {
                    let lo = ay0.min(ay1).max(by0.min(by1));
                    let hi = ay0.max(ay1).min(by0.max(by1));
                    if hi - lo > 1e-6 {
                        return true;
                    }
                }
                if (ay0 - ay1).abs() < 1e-6 && (by0 - by1).abs() < 1e-6 && (ay0 - by0).abs() < 1e-6
                {
                    let lo = ax0.min(ax1).max(bx0.min(bx1));
                    let hi = ax0.max(ax1).min(bx0.max(bx1));
                    if hi - lo > 1e-6 {
                        return true;
                    }
                }
            }
        }
        false
    };
    for cycle_policy in [CyclePolicy::HybridAdaptive, CyclePolicy::SccGreedyFas] {
        for routing in [RoutingStyle::Curved, RoutingStyle::Orthogonal] {
            graph.direction = Direction::Down;
            let options = Options {
                cycle_policy,
                routing,
                ..Options::default()
            };
            let mut control = crate::NoopWorkControl;
            let mut work = Work::new(&mut control);
            let hierarchy = hierarchy::build(&graph, &options, &mut work).unwrap();
            let (assigned_sides, _) =
                sides::assign(&graph, &hierarchy, &options, &mut work).unwrap();
            let drawing = crate::layout(&graph, &options).unwrap();
            // Verify the weaker dotted edge `a -.-> b` (0.5) is reversed against `b --> a` (1.0)
            // under HybridAdaptive (the default policy), and under every policy every border
            // stitch matches actual group order.
            if cycle_policy == CyclePolicy::HybridAdaptive {
                assert!(
                    drawing.groups[1].rect.center().y < drawing.groups[0].rect.center().y,
                    "HybridAdaptive must place b above a when b->a (1.0) outweighs a-.->b (0.5)"
                );
            }
            for (ei, &(src, dst)) in endpoints.iter().enumerate() {
                let src_y = drawing.groups[src].rect.center().y;
                let dst_y = drawing.groups[dst].rect.center().y;
                let forward = src_y < dst_y;
                let (exp_out, exp_in) = if forward {
                    (Side::Bottom, Side::Top)
                } else {
                    (Side::Top, Side::Bottom)
                };
                let src_stitch = drawing
                    .border_stitches
                    .iter()
                    .find(|s| s.edge.0 as usize == ei && s.group == GroupId(src as u32))
                    .expect("source group border stitch");
                let dst_stitch = drawing
                    .border_stitches
                    .iter()
                    .find(|s| s.edge.0 as usize == ei && s.group == GroupId(dst as u32))
                    .expect("target group border stitch");
                assert_eq!(
                    src_stitch.side, exp_out,
                    "{cycle_policy:?} {routing:?} edge {ei} source stitch disagrees with group rank order"
                );
                assert_eq!(
                    dst_stitch.side, exp_in,
                    "{cycle_policy:?} {routing:?} edge {ei} target stitch disagrees with group rank order"
                );
                // Confirm `sides::assign` itself projected the exact same border side.
                for (b_idx, b) in hierarchy.borders.iter().enumerate() {
                    if b.edge == ei && b.level == src {
                        assert_eq!(assigned_sides[b_idx], exp_out);
                    }
                    if b.edge == ei && b.level == dst {
                        assert_eq!(assigned_sides[b_idx], exp_in);
                    }
                }
            }
            assert!(
                !collinear_overlap(&drawing.edges[0], &drawing.edges[3]),
                "{cycle_policy:?} {routing:?}: antiparallel edges a-.->b and b-->a must not overlap:\n  e0={:?}\n  e3={:?}",
                drawing.edges[0].points,
                drawing.edges[3].points
            );
        }
    }
}

#[test]
fn compound_refinement_uniformly_preserves_previously_clear_titles() {
    use crate::{Direction, GroupGeometry, LayoutStats, Rect};

    let make = |crossings: u64, struck: [bool; 2], width: f64| Drawing {
        output: LayoutOutput {
            geometry: crate::LayoutGeometry {
                groups: struck
                    .map(|title_struck| GroupGeometry {
                        effective_padding: Default::default(),
                        effective_direction: Direction::Down,
                        parent: None,
                        rect: Rect::default(),
                        title_center: None,
                        title_struck,
                    })
                    .into(),
                bounds: Size {
                    width: 300.0,
                    height: 200.0,
                },
                ..Default::default()
            },
            stats: LayoutStats {
                routed_crossings: crossings,
                ..LayoutStats::default()
            },
        },
        width,
        editor_choice: false,
        exact_crossings: true,
    };
    let mut control = crate::NoopWorkControl;
    let mut work = Work::new(&mut control);

    // Clear title becoming struck must be rejected even when routed_crossings strictly improves.
    let current = make(4, [false, false], 300.0);
    let strikes_title = make(0, [false, true], 300.0);
    assert!(
        !accepts_refinement(&current, &strikes_title, 400.0, &mut work).unwrap(),
        "refinement must reject any candidate that strikes a previously clear title"
    );

    // Clear titles staying clear with fewer crossings and within width_limit is accepted.
    let keeps_clear = make(1, [false, false], 300.0);
    assert!(accepts_refinement(&current, &keeps_clear, 400.0, &mut work).unwrap());

    // Previously struck title staying struck is still allowed when crossings improve.
    let already_struck = make(4, [false, true], 300.0);
    let still_struck = make(1, [false, true], 300.0);
    assert!(accepts_refinement(&already_struck, &still_struck, 400.0, &mut work).unwrap());

    // Width limit and strict crossing decrease still apply.
    let too_wide = make(0, [false, false], 450.0);
    assert!(!accepts_refinement(&current, &too_wide, 400.0, &mut work).unwrap());
    let equal_crossings = make(4, [false, false], 300.0);
    assert!(!accepts_refinement(&current, &equal_crossings, 400.0, &mut work).unwrap());
}

#[test]
fn group_endpoint_edges_participate_in_flat_order_and_mixed_dir_keeps_same_scope_order() {
    use crate::Direction;

    // C3: two sibling groups linked only via `Endpoint::Group` edges get flat-order keys.
    let mut g = Graph {
        groups: vec![GroupSpec::new(0), GroupSpec::new(1)],
        ..Default::default()
    };
    for seq in 0..4 {
        let mut n = NodeSpec::new(
            Size {
                width: 40.0,
                height: 24.0,
            },
            seq,
        );
        n.parent = Some(GroupId(seq / 2));
        g.nodes.push(n);
    }
    g.edges = vec![
        EdgeSpec::new(NodeId(0).into(), NodeId(1).into()),
        EdgeSpec::new(NodeId(2).into(), NodeId(3).into()),
        EdgeSpec::new(GroupId(0).into(), GroupId(1).into()),
    ];
    let mut control = crate::NoopWorkControl;
    let mut work = Work::new(&mut control);
    let options = Options::default();
    let hierarchy = hierarchy::build(&g, &options, &mut work).unwrap();
    let (sides, returns) = sides::assign(&g, &hierarchy, &options, &mut work).unwrap();
    let hints = compute_flat_order(
        &g,
        &hierarchy,
        (&sides, returns.as_deref()),
        &options,
        &mut Expanded::default(),
        &mut work,
    )
    .unwrap()
    .expect("Endpoint::Group edges should produce flat-order hints");
    assert!(hints.items[g.nodes.len()].is_some());
    assert!(hints.items[g.nodes.len() + 1].is_some());

    // C7: a mixed-direction subgraph no longer shuts off flat ordering for same-direction scopes.
    let mut lr = GroupSpec::new(0);
    lr.direction = Some(Direction::Right);
    let mut mixed = Graph {
        direction: Direction::Down,
        groups: vec![lr, GroupSpec::new(1), GroupSpec::new(2)],
        ..Default::default()
    };
    for (seq, parent) in [
        (0, Some(0)),
        (1, Some(0)),
        (2, Some(1)),
        (3, Some(1)),
        (4, Some(2)),
        (5, Some(2)),
    ] {
        let mut n = NodeSpec::new(
            Size {
                width: 40.0,
                height: 24.0,
            },
            seq,
        );
        n.parent = parent.map(GroupId);
        mixed.nodes.push(n);
    }
    mixed.edges = vec![
        EdgeSpec::new(NodeId(0).into(), NodeId(1).into()),
        EdgeSpec::new(NodeId(2).into(), NodeId(5).into()),
        EdgeSpec::new(NodeId(3).into(), NodeId(4).into()),
        EdgeSpec::new(NodeId(2).into(), NodeId(0).into()),
    ];
    let mut mixed_opts = Options::default();
    mixed_opts.group_policy.inherit_crossed_direction = false;
    let hierarchy = hierarchy::build(&mixed, &mixed_opts, &mut work).unwrap();
    let (sides, returns) = sides::assign(&mixed, &hierarchy, &mixed_opts, &mut work).unwrap();
    let hints = compute_flat_order(
        &mixed,
        &hierarchy,
        (&sides, returns.as_deref()),
        &mixed_opts,
        &mut Expanded::default(),
        &mut work,
    )
    .unwrap()
    .expect("same-direction scopes should still get flat-order hints alongside a mixed-dir group");
    // Same-direction group 1 and group 2 members get cross keys; mixed-dir group 0 nodes do not.
    assert!(hints.items[0].is_none());
    assert!(hints.items[2].is_some());
    assert!(hints.items[5].is_some());
}

#[test]
fn compound_snap_preserves_smooth_sweep_knots_on_crossed_subgraph_gap() {
    use crate::KnotKind;

    let mut g = Graph {
        groups: vec![GroupSpec::new(0)],
        ..Default::default()
    };
    for seq in 0..4 {
        let mut n = NodeSpec::new(
            Size {
                width: 180.0,
                height: 49.0,
            },
            seq,
        );
        n.parent = Some(GroupId(0));
        g.nodes.push(n);
    }
    // 2x2 complete bipartite K_{2,2} inside a subgraph: crossed edges stay SmoothSweep.
    g.edges = vec![
        EdgeSpec::new(NodeId(0).into(), NodeId(2).into()),
        EdgeSpec::new(NodeId(0).into(), NodeId(3).into()),
        EdgeSpec::new(NodeId(1).into(), NodeId(2).into()),
        EdgeSpec::new(NodeId(1).into(), NodeId(3).into()),
    ];
    let out = crate::layout(&g, &Options::default()).unwrap();
    let smooth_crossed = out
        .edges
        .iter()
        .filter(|e| {
            let p = &e.points;
            p.len() == 2
                && (p[0].x - p[1].x).abs() > 1.0
                && p[0].kind == KnotKind::SmoothSweep
                && p[1].kind == KnotKind::SmoothSweep
        })
        .count();
    assert_eq!(
        smooth_crossed, 2,
        "compound snap must preserve SmoothSweep knots on crossed subgraph gaps: {:?}",
        out.edges
    );
}

#[test]
fn compound_snap_clears_contour_departure_on_ellipse_endpoints() {
    use crate::{Direction, KnotKind, ShapeContourHint};

    let mut group = GroupSpec::new(0);
    group.direction = Some(Direction::Right);
    let mut g = Graph {
        direction: Direction::Down,
        groups: vec![group],
        ..Default::default()
    };
    let mut start = NodeSpec::new(
        Size {
            width: 14.0,
            height: 14.0,
        },
        0,
    );
    start.parent = Some(GroupId(0));
    start.contour = ShapeContourHint::Ellipse;
    let mut a = NodeSpec::new(
        Size {
            width: 80.0,
            height: 40.0,
        },
        1,
    );
    a.parent = Some(GroupId(0));
    let mut b = NodeSpec::new(
        Size {
            width: 80.0,
            height: 40.0,
        },
        2,
    );
    b.parent = Some(GroupId(0));
    g.nodes = vec![start, a, b];
    g.edges = vec![
        EdgeSpec::new(NodeId(0).into(), NodeId(1).into()),
        EdgeSpec::new(NodeId(0).into(), NodeId(2).into()),
    ];
    let out = crate::layout(&g, &Options::default()).unwrap();
    for edge in &out.edges {
        assert_ne!(
            edge.points[0].kind,
            KnotKind::ContourDeparture,
            "compound snap must keep normal departure on snapped ellipse endpoints: {:?}",
            edge.points
        );
    }
}
