use super::scene::active_caption_wall;
use super::*;
use crate::block::{BlockAllocatedBounds, prepare_block_layout, prepare_shoal_block_layout};
use crate::resources::{RenderResourcePolicy, ResourceLimitId};
use kurbo::{BezPath, Line, ParamCurve, ParamCurveArclen, PathSeg, Shape};
use merman_core::{MermaidEngine, ParseOptions};
use merman_model::{OperationControl, OperationPhase, presentation::RenderSemanticModel};
#[cfg(feature = "parity-svg")]
use merman_render_core::number_format::canonical_number;
use merman_render_core::route_paint::CurveTerminals;
use merman_render_core::text::DeterministicTextMeasurer;
use merman_theme_contract::v2::{Appearance, BuiltinPreset, FamilyTheme, ThemeCompiler};

#[test]
fn a_marker_that_subsumes_a_guide_keeps_its_visibility_role() {
    let meter = Arc::new(OperationWorkMeter::new(
        RenderResourcePolicy::unbounded_for_trusted_input(),
    ));
    let mut work = OperationLayoutWorkControl::new(meter);
    let guide = Wall {
        rect: Rect::new(2.0, 3.0, 4.0, 5.0),
        owner: ObstacleOwner::EdgeLabel(2),
    };
    let marker = Wall::marker(
        Rect::new(0.0, 0.0, 8.0, 8.0),
        1,
        0,
        RoutePoint::new(0.0, 0.0, Axis::Horizontal),
    );
    let [guides, blockers] = span_obstacles(&[guide], &[marker], 1.0, &mut work).unwrap();
    assert_eq!(guides.as_slice(), &[marker.obstacle(0.0)]);
    assert!(blockers.is_empty());
}

#[test]
fn a_marker_that_subsumes_a_zero_thickness_guide_shaft_keeps_its_visibility_role() {
    let meter = Arc::new(OperationWorkMeter::new(
        RenderResourcePolicy::unbounded_for_trusted_input(),
    ));
    let mut work = OperationLayoutWorkControl::new(meter);
    let marker = Wall::marker(
        Rect::new(0.0, 0.0, 8.0, 8.0),
        1,
        0,
        RoutePoint::new(0.0, 0.0, Axis::Horizontal),
    );
    for shaft_rect in [
        // Strictly interior horizontal and vertical zero-thickness guide shafts.
        Rect::new(1.0, 4.0, 7.0, 4.0),
        Rect::new(4.0, 1.0, 4.0, 7.0),
        // Zero-thickness guide shafts lying directly on the marker boundary.
        Rect::new(0.0, 0.0, 8.0, 0.0),
        Rect::new(8.0, 0.0, 8.0, 8.0),
    ] {
        let shaft = Wall {
            rect: shaft_rect,
            owner: ObstacleOwner::EdgeLabel(2),
        };
        let [guides, blockers] = span_obstacles(&[shaft], &[marker], 1.0, &mut work).unwrap();
        assert_eq!(
            guides.as_slice(),
            &[marker.obstacle(0.0)],
            "marker enclosing zero-thickness guide shaft {shaft_rect:?} must stay a guide"
        );
        assert!(blockers.is_empty(), "shaft={shaft_rect:?}");
    }
}

#[test]
fn wall_search_checks_halos_and_appended_fallbacks() {
    let meter = Arc::new(OperationWorkMeter::new(
        RenderResourcePolicy::unbounded_for_trusted_input(),
    ));
    let mut work = OperationLayoutWorkControl::new(meter);
    let mut walls = (0..20)
        .map(|ordinal| {
            let x = 10.0 + f64::from(ordinal) * 20.0;
            Wall {
                rect: Rect::new(x, 0.0, x + 5.0, 5.0),
                owner: ObstacleOwner::EdgeLabel(ordinal as usize),
            }
        })
        .collect::<Vec<_>>();
    let index = WallSearch::build(&walls, &mut work).unwrap();
    let region = Rect::new(1.0, 1.0, 8.0, 4.0);
    let clear = |walls: &[Wall], margin: f64, work: &mut OperationLayoutWorkControl| {
        WallSearch::with_index(walls, &index)
            .clear(
                region,
                margin,
                |wall| intersects(region, wall.rect.inflate(margin, margin)),
                work,
            )
            .unwrap()
    };
    assert!(clear(&walls, 1.0, &mut work));
    assert!(!clear(&walls, 3.0, &mut work));

    walls.push(Wall {
        rect: Rect::new(3.0, 2.0, 4.0, 3.0),
        owner: ObstacleOwner::EdgeLabel(21),
    });
    assert!(!clear(&walls, 1.0, &mut work));
}

#[test]
fn block_grid_detours_keep_long_parallel_shafts_apart() {
    let source = include_str!(
        "../../../../../fixtures/_verification/shoal-stress/mmd/P10_block_6x6_24e.mmd"
    );
    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Light))
        .unwrap();
    let (model, mut layout, typography, _) =
        placed_with_spacing(source, Some(studio.family("block")), true);
    let meter = Arc::new(OperationWorkMeter::new(
        RenderResourcePolicy::unbounded_for_trusted_input(),
    ));
    let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
    assert_eq!(routes.len(), 26);
    assert!(routes.iter().all(Option::is_some));
    let tracks = |id: &str| {
        let index = model.edges.iter().position(|edge| edge.id == id).unwrap();
        BezPath::from_svg(&routes[index].as_ref().unwrap().path)
            .unwrap()
            .segments()
            .filter_map(|segment| {
                let PathSeg::Line(line) = segment else {
                    return None;
                };
                (line.p0.y == line.p1.y).then_some((
                    line.p0.y,
                    line.p0.x.min(line.p1.x),
                    line.p0.x.max(line.p1.x),
                ))
            })
            .collect::<Vec<_>>()
    };
    for [a, b] in [
        ["1-B1_1-B3_3", "1-B1_5-B3_2"],
        ["1-B2_3-B4_4", "1-B2_5-B4_2"],
    ] {
        let first = tracks(a);
        let second = tracks(b);
        let gaps: Vec<_> = first
            .iter()
            .flat_map(|&(y, lo, hi)| {
                second
                    .iter()
                    .filter_map(move |&(other_y, other_lo, other_hi)| {
                        (hi.min(other_hi) - lo.max(other_lo) >= 12.0).then_some((y - other_y).abs())
                    })
            })
            .collect();
        assert!(!gaps.is_empty(), "{a} and {b} should have opposing tracks");
        assert!(gaps.iter().all(|&gap| gap >= 6.0), "{a}, {b}: {gaps:?}");
    }
}

fn separation_route(
    edge: u32,
    coordinates: &[(f64, f64)],
    sides: [Side; 2],
) -> Option<SolvedRequest> {
    separation_route_with_stroke(edge, coordinates, sides, 1.0)
}

fn separation_route_with_stroke(
    edge: u32,
    coordinates: &[(f64, f64)],
    sides: [Side; 2],
    stroke_width: f64,
) -> Option<SolvedRequest> {
    let points: Vec<_> = coordinates
        .iter()
        .map(|&(x, y)| RoutePoint::new(x, y, Axis::Horizontal))
        .collect();
    let terminal = |point: RoutePoint, side| Terminal {
        contact: point,
        side,
        anchor: point,
        reference: knot_point(point),
        marker: None,
        inward: false,
    };
    Some(SolvedRequest {
        request: Request {
            placement: EdgePlacement {
                occurrence: edge as usize,
                index: edge as usize,
                bodies: [2 * edge, 2 * edge + 1],
                enclosing_slot: None,
                shared_enclosure: None,
                exterior_composites: [None; 2],
                marker_theme: BlockEdgeMarkerTheme::CLASSIC,
                stroke_width,
            },
            ends: [
                terminal(points[0], sides[0]),
                terminal(points[points.len() - 1], sides[1]),
            ],
            label: None,
        },
        points,
        reserved_shaft: edge != 0,
    })
}

#[test]
fn short_straight_shaft_has_the_same_bounds_and_points_as_its_svg() {
    let (_, _, _, meter) = placed("block\nA\n");
    let route = separation_route(
        0,
        &[(5.0 + 1e-7, 3.0 - 1e-7), (20.0 - 1e-7, 3.0 - 1e-7)],
        [Side::Right, Side::Left],
    )
    .unwrap();
    let mut segments = Vec::new();
    let painted = route
        .paint(
            RouteStyle::Linear,
            None,
            &mut route_paint::RoutePaintScratch::default(),
            Some(&mut segments),
            &mut OperationLayoutWorkControl::new(meter),
        )
        .unwrap()
        .unwrap();
    assert_eq!(painted.path, "M5,3L20,3");
    assert_eq!(
        segments,
        [PathSeg::Line(Line::new((5.0, 3.0), (20.0, 3.0)))]
    );
    assert_eq!((painted.bounds.min_x, painted.bounds.max_x), (5.0, 20.0));
    assert_eq!((painted.bounds.min_y, painted.bounds.max_y), (3.0, 3.0));
}

#[test]
fn spreading_a_rounded_shaft_keeps_short_coincident_tracks_clear() {
    let route = |edge, coordinates: &[(f64, f64)]| {
        separation_route(edge, coordinates, [Side::Right, Side::Left])
    };
    let margin = 3.0;
    let closest_shift = -minimum_pitch(margin);
    for (radius, short) in [
        (10.0, [(30.0, closest_shift), (50.0, closest_shift)]),
        (
            10.0,
            [
                (30.0, closest_shift.next_up()),
                (50.0, closest_shift.next_up()),
            ],
        ),
        (
            10.0,
            [(30.0, closest_shift + 0.01), (61.0, closest_shift + 0.01)],
        ),
        (1.0, [(100.0, -4.0), (100.0, -1.0)]),
    ] {
        let mut solved = [
            route(
                0,
                &[
                    (-20.0, -30.0),
                    (0.0, -30.0),
                    (0.0, 0.0),
                    (100.0, 0.0),
                    (100.0, 30.0),
                    (120.0, 30.0),
                ],
            ),
            route(1, &[(20.0, 1.0), (80.0, 1.0)]),
            route(2, &short),
        ];
        let (_, _, _, meter) = placed("block\nA\n");
        let mut work = OperationLayoutWorkControl::new(meter);
        separation::separate(
            &mut solved,
            &[],
            (&[], &[]),
            (
                RouteStyle::Rounded(radius),
                RouteClearance::new(margin, false),
                0.0,
            ),
            &mut work,
        )
        .unwrap();
        let shaft_y = solved[0].as_ref().unwrap().points[2].y;
        assert_ne!(shaft_y, 0.0, "the long track should move");
        assert_ne!(
            shaft_y, closest_shift,
            "the {radius}px turn meets the short track"
        );
    }
}

#[test]
fn recentering_a_short_route_can_cross_the_same_shaft_past_its_runway_anchor() {
    let mut solved = [
        separation_route(
            0,
            &[
                (-20.0, -40.0),
                (0.0, -40.0),
                (0.0, 0.0),
                (100.0, 0.0),
                (100.0, 30.0),
            ],
            [Side::Right, Side::Top],
        ),
        separation_route(
            1,
            &[(50.0, -30.0), (50.0, -2.0), (50.0, 30.0)],
            [Side::Bottom, Side::Top],
        ),
    ];
    let wall = Wall {
        rect: Rect::new(70.0, 3.5, 90.0, 20.0),
        owner: ObstacleOwner::Node(4),
    };
    let (_, _, _, meter) = placed("block\nA\n");
    let mut work = OperationLayoutWorkControl::new(meter);
    separation::separate(
        &mut solved,
        &[wall],
        (&[], &[]),
        (
            RouteStyle::Rounded(10.0),
            RouteClearance::new(2.0, false),
            0.0,
        ),
        &mut work,
    )
    .unwrap();
    let points = &solved[0].as_ref().unwrap().points;
    assert!(points[2].y < -2.0);
    assert_eq!(points[2].y, points[3].y);
    assert_eq!(knot_point(points[0]), Point::new(-20.0, -40.0));
    assert_eq!(knot_point(points[4]), Point::new(100.0, 30.0));
}

fn placed(
    source: &str,
) -> (
    BlockDiagramRenderModel,
    BlockDiagramLayout,
    BlockTypographyThemePlan,
    Arc<OperationWorkMeter>,
) {
    placed_with_theme(source, None)
}

fn placed_with_theme(
    source: &str,
    theme: Option<&FamilyTheme>,
) -> (
    BlockDiagramRenderModel,
    BlockDiagramLayout,
    BlockTypographyThemePlan,
    Arc<OperationWorkMeter>,
) {
    placed_with_spacing(source, theme, false)
}

fn placed_with_spacing(
    source: &str,
    theme: Option<&FamilyTheme>,
    elastic: bool,
) -> (
    BlockDiagramRenderModel,
    BlockDiagramLayout,
    BlockTypographyThemePlan,
    Arc<OperationWorkMeter>,
) {
    let presentation = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let RenderSemanticModel::Block(model) = presentation.model() else {
        panic!("expected a Block diagram");
    };
    let meter = Arc::new(OperationWorkMeter::new(RenderResourcePolicy::constrained()));
    let config = &presentation.metadata().effective_config;
    let native = theme.map(|theme| (theme, None));
    let measurer = DeterministicTextMeasurer::default();
    let (layout, _, typography) = if elastic {
        prepare_shoal_block_layout(
            model,
            config,
            native,
            &measurer,
            &meter,
            Spacing::default().edge,
        )
    } else {
        prepare_block_layout(model, config, native, &measurer, &meter)
    }
    .unwrap();
    (model.clone(), layout, typography, meter)
}

#[test]
fn child_and_composite_share_a_short_interior_runway() {
    for (connection, outer_slot) in [("A --> zone", 1), ("zone --> A", 0)] {
        let source = format!(
            "---\nconfig: {{layout: shoal}}\n---\n\
             block\ncolumns 1\nblock:zone\ncolumns 2\nA B\nend\n{connection}\n"
        );
        let (model, mut layout, typography, meter) = placed_with_spacing(&source, None, true);
        let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
        let route = routes[0].as_ref().expect("a direct interior route");
        assert_enclosing_terminals(
            &model,
            &layout,
            route,
            outer_slot,
            typography.edge_marker_theme(),
        );
        let points = &layout.edges[0].points;
        let direct = to_point(points.first().unwrap()) - to_point(points.last().unwrap());
        assert!(
            (direct.hypot() - 8.0).abs() < 1e-6,
            "{connection}: {points:?}"
        );
        assert_eq!(points.len(), 2);
    }
}

#[test]
fn composite_and_adjacent_sibling_share_a_short_exterior_runway() {
    let source = r#"---
config:
  layout: shoal
---
block-beta
  columns 3
  flow<["Deploy Pipeline"]>(right):3
  block:svc["Backend Services"]:2
    A["API"] B["Worker"]
  end
  C[("Primary DB")]
  A --> svc
"#;
    for (edge, reverse) in [("svc --> C", false), ("C --> svc", true)] {
        let (model, mut layout, typography, meter) =
            placed_with_spacing(&format!("{source}{edge}\n"), None, true);
        let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
        assert!(routes[1].is_some(), "{edge} did not get a Shoal route");
        let [left, right] = ["svc", "C"].map(|id| {
            layout
                .shape_geometries
                .iter()
                .find(|shape| shape.id == id)
                .unwrap()
        });
        let points = &layout.edges[1].points;
        let [left_end, right_end] = if reverse {
            [points.last().unwrap(), &points[0]]
        } else {
            [&points[0], points.last().unwrap()]
        };
        let y = left_end.y;
        let expected_left = left.face_contact(Side::Right, y).unwrap();
        let expected_right = right.face_contact(Side::Left, y).unwrap();
        assert!(
            (to_point(left_end) - to_point(&expected_left)).hypot() < 1e-6,
            "{edge}: {points:?}"
        );
        assert!(
            (to_point(right_end) - to_point(&expected_right)).hypot() < 1e-6,
            "{edge}: {points:?}"
        );
        assert!(
            points
                .iter()
                .all(|p| p.y == y && (left_end.x..=right_end.x).contains(&p.x))
        );
    }
}

const COMPOSITE_GAP: &str = r#"block-beta
block:svc["Backend Services"]
  columns 2
  A["API"] B["Worker"]
end
C["Primary DB"]
"#;

#[test]
fn composite_gap_at_the_eight_pixel_roundoff_limit_stays_straight() {
    let source = format!(
        "---\nconfig: {{layout: shoal, htmlLabels: false}}\n---\n{}\nsvc --> C\n",
        COMPOSITE_GAP.replacen("block-beta", "block-beta\ncolumns 2", 1)
    );
    let (model, mut layout, typography, meter) = placed_with_spacing(&source, None, true);
    let [svc, peer] = ["svc", "C"]
        .map(|id| shape_box(layout.shape_geometries.iter().find(|s| s.id == id).unwrap()));
    let gap = peer.x0 - svc.x1;
    assert!(gap < 8.0 && 8.0 - gap < 1e-10, "{gap}");
    let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
    assert!(routes[0].is_some());
    let [start, end] = layout.edges[0].points.as_slice() else {
        panic!(
            "expected a straight exterior run: {:?}",
            layout.edges[0].points
        );
    };
    assert_eq!((start.x, end.x), (svc.x1, peer.x0));
    assert_eq!(start.y, end.y);
}

#[test]
fn an_edge_in_a_zero_padding_grid_gets_a_visible_straight_seam() {
    for (edge, axis) in [("E --> F", Axis::Horizontal), ("E --> H", Axis::Vertical)] {
        let source = format!(
            "---\nconfig: {{layout: shoal, block: {{padding: 0}}}}\n---\n\
             block\ncolumns 3\nA B C\nD E F\nG H I\n{edge}\n"
        );
        let (model, mut layout, typography, meter) = placed_with_spacing(&source, None, true);
        let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
        let route = routes[0].as_ref().unwrap_or_else(|| panic!("{edge}"));
        let [start, end] = layout.edges[0].points.as_slice() else {
            panic!("expected a direct seam for {edge}: {}", route.path);
        };
        match axis {
            Axis::Horizontal => assert_eq!(start.y, end.y),
            Axis::Vertical => assert_eq!(start.x, end.x),
        }
        let length = (to_point(end) - to_point(start)).hypot();
        assert!(
            length >= 8.0 + 2.0 * SHOAL_CAPTION_OUTSET - 1e-8,
            "{length}"
        );
    }
}

#[test]
fn adjacent_composite_gaps_fit_shoal_markers_and_captions_on_both_axes() {
    for (columns, forward) in [(1, Side::Bottom), (2, Side::Right)] {
        for (edge, reverse, captioned) in [
            ("svc --> C", false, false),
            ("C --> svc", true, false),
            ("svc <--> C", false, false),
            ("svc --o C", false, false),
            ("C --x svc", true, false),
            ("C -- \"sync\" --> svc", true, true),
            ("svc -- \"ack\" <--> C", false, true),
        ] {
            let body =
                COMPOSITE_GAP.replacen("block-beta", &format!("block-beta\ncolumns {columns}"), 1);
            let source =
                format!("---\nconfig: {{layout: shoal, htmlLabels: false}}\n---\n{body}{edge}\n");
            let (model, mut layout, typography, meter) = placed_with_spacing(&source, None, true);
            let routes = prepare(&model, &mut layout, &typography, &meter)
                .unwrap_or_else(|error| panic!("{columns}: {edge}: {error}"));
            let route = routes[0]
                .as_ref()
                .unwrap_or_else(|| panic!("{columns}: {edge}"));
            let link = &layout.edges[0];
            let [front, back] = if reverse {
                [opposite(forward), forward]
            } else {
                [forward, opposite(forward)]
            };
            let arms = [&link.points[0], link.points.last().unwrap()];
            let direction = normal(forward);
            let along = |p: &LayoutPoint| to_point(p).to_vec2().dot(direction);
            let range = [
                along(arms[0]).min(along(arms[1])),
                along(arms[0]).max(along(arms[1])),
            ];
            let inside_gap = |rect: Rect| {
                let projected = [rect.origin(), Point::new(rect.x1, rect.y1)]
                    .map(|point| point.to_vec2().dot(direction));
                range[0] <= projected[0] + 1e-8 && projected[1] <= range[1] + 1e-8
            };
            let path = BezPath::from_svg(&route.path).unwrap();
            assert!(
                inside_gap(path.bounding_box()),
                "{columns}: {edge}: {}",
                route.path
            );
            assert_simple_orthogonal(edge, &link.points);
            for (slot, (id, side)) in [(&link.from, front), (&link.to, back)]
                .into_iter()
                .enumerate()
            {
                let shape = layout
                    .shape_geometries
                    .iter()
                    .find(|shape| &shape.id == id)
                    .unwrap();
                let contact = to_point(arms[slot]);
                let on_face = shape
                    .face_contact(side, across_coordinate(contact, side))
                    .unwrap();
                assert!(
                    (contact - to_point(&on_face)).hypot() < 1e-8,
                    "{columns}: {edge} misses {id}"
                );
                if let Some(marker) = BlockEdgeMarkerGeometry::for_edge(
                    &model.edges[0],
                    slot == 0,
                    typography.edge_marker_theme(),
                ) {
                    let ink =
                        marker_bounds(marker, to_point(&route.marker_refs[slot]), normal(side));
                    assert!(
                        inside_gap(ink),
                        "{columns}: {edge} marker leaves the gap: {ink:?}"
                    );
                    if let Some(label) = &link.label {
                        assert!(
                            !intersects(ink, label_box(label)),
                            "{columns}: {edge} marker overlaps caption"
                        );
                    }
                }
            }
            assert_eq!(link.label.is_some(), captioned);
            if let Some(label) = &link.label {
                assert!(
                    inside_gap(label_box(label)),
                    "{columns}: {edge} caption leaves the gap"
                );
            }
        }
    }
}

#[test]
fn a_fixed_gap_too_short_for_a_marker_routes_around_the_composite() {
    let source = format!(
        "---\nconfig: {{layout: shoal, htmlLabels: false}}\n---\n{}\nsvc --o C\n",
        COMPOSITE_GAP.replacen("block-beta", "block-beta\ncolumns 1", 1)
    );
    let (model, mut layout, typography, meter) = placed(&source);
    let [svc, peer] = ["svc", "C"]
        .map(|id| shape_box(layout.shape_geometries.iter().find(|s| s.id == id).unwrap()));
    let marker =
        BlockEdgeMarkerGeometry::for_edge(&model.edges[0], false, typography.edge_marker_theme())
            .unwrap();
    assert!(peer.y0 - svc.y1 < marker.routing.depth);
    let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
    let route = routes[0].as_ref().expect("an exterior detour");
    let points = &layout.edges[0].points;
    assert!(points.len() > 2);
    assert_simple_orthogonal("svc --o C", points);
    let path = BezPath::from_svg(&route.path).unwrap();
    let interior = svc.inflate(-1e-8, -1e-8);
    for segment in path.segments() {
        assert!(!interior.contains(segment.start()) && !interior.contains(segment.end()));
        assert!(
            interior.path_segments(0.0).all(|side| {
                segment
                    .intersect_line(Line::new(side.start(), side.end()))
                    .is_empty()
            }),
            "{}",
            route.path
        );
    }
    let last = points.len() - 1;
    let outward = to_point(&points[last - 1]) - to_point(&points[last]);
    let ink = marker_bounds(
        marker,
        to_point(&route.marker_refs[1]),
        outward / outward.hypot(),
    );
    assert!(!intersects(ink, interior), "{ink:?} enters {interior:?}");
}

#[test]
fn descendant_routes_inside_its_ancestor_and_around_siblings_and_title() {
    let source = concat!(
        "---\nconfig: {layout: shoal, block: {padding: 26}}\n---\n",
        "block\ncolumns 1\nblock:zone[\"Release controls\"]\ncolumns 3\n",
        "P Q R\nL block:inner\nA((\"Deploy\"))\nend\nM\nS T U\nend\n",
        "A -- \"Approval\" --> zone\n",
    );
    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Light))
        .unwrap();
    let (model, mut layout, typography, meter) =
        placed_with_spacing(source, Some(studio.family("block")), true);
    let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
    let route = routes[0].as_ref().expect("an interior detour");
    let path =
        assert_enclosing_terminals(&model, &layout, route, 1, typography.edge_marker_theme());
    assert!(layout.edges[0].points.len() > 2);
    assert_simple_orthogonal("A --> zone", &layout.edges[0].points);
    let title = layout.nodes.iter().find(|node| node.id == "zone").unwrap();
    let group = layout
        .shape_geometries
        .iter()
        .find(|shape| shape.id == "zone")
        .unwrap();
    let title_height = title.label_height.unwrap();
    let title_box = Rect::from_center_size(
        (title.x, shape_box(group).y0 + 26.0 + title_height / 2.0),
        (title.label_width.unwrap(), title_height),
    );
    let caption = label_box(layout.edges[0].label.as_ref().unwrap());
    assert_eq!(caption.intersect(shape_box(group)), caption);
    assert!(
        path.segments()
            .any(|segment| caption.contains(segment.start()))
    );
    let siblings = layout.shape_geometries.iter().filter_map(|shape| {
        (!["A", "inner", "zone"].contains(&shape.id.as_str())).then_some(shape_box(shape))
    });
    for obstacle in siblings.chain([title_box]) {
        assert!(!intersects(caption, obstacle));
        for segment in path.segments() {
            assert!(!obstacle.contains(segment.start()));
            assert!(obstacle.path_segments(0.0).all(|side| {
                segment
                    .intersect_line(Line::new(side.start(), side.end()))
                    .is_empty()
            }));
        }
    }
}

#[test]
fn single_child_edge_has_an_apron_inside_a_low_padding_block_frame() {
    for padding in [0, 4] {
        let source = format!(
            "---\nconfig: {{htmlLabels: false, block: {{padding: {padding}}}}}\n---\n\
             block\nblock:G\ncolumns 2\nA B\nend\nB --> G\n"
        );
        let (model, mut layout, typography, meter) = placed_with_spacing(&source, None, true);
        let routes = prepare(&model, &mut layout, &typography, &meter)
            .unwrap_or_else(|error| panic!("padding {padding}: {error}"));
        let route = routes[0].as_ref().expect("the single edge needs a shaft");
        let path =
            assert_enclosing_terminals(&model, &layout, route, 1, typography.edge_marker_theme());
        assert!(path.perimeter(1e-6) > 8.0);
        let sibling = layout
            .shape_geometries
            .iter()
            .find(|shape| shape.id == "A")
            .unwrap();
        assert_shaft_clears_body(&route.path, shape_box(sibling), 0.0);
    }
}

#[test]
fn block_routing_uses_the_same_recovered_root_as_layout() {
    let source = "block\nblock:G\nA[\"Child\"]\nend\nA --> G\n";
    let (mut model, layout, typography, meter) = placed_with_spacing(source, None, true);
    let mut reference = layout.clone();
    let routes = prepare(&model, &mut reference, &typography, &meter).unwrap();
    let shaft = &routes[0].as_ref().expect("contained edge").path;
    let wrong_record = model
        .blocks_flat
        .iter()
        .position(|block| block.id == "G")
        .unwrap();
    for root in [usize::MAX, wrong_record] {
        model.root = Some(root);
        let mut layout = layout.clone();
        let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
        assert_eq!(&routes[0].as_ref().expect("contained edge").path, shaft);
    }
}

fn assert_enclosing_terminals(
    model: &BlockDiagramRenderModel,
    layout: &BlockDiagramLayout,
    route: &BlockOrthogonalRoute,
    outer_slot: usize,
    marker_theme: BlockEdgeMarkerTheme,
) -> BezPath {
    let link = &layout.edges[0];
    let shapes = [&link.from, &link.to].map(|id| {
        layout
            .shape_geometries
            .iter()
            .find(|shape| &shape.id == id)
            .unwrap()
    });
    let hull = shape_box(shapes[outer_slot]).inflate(1e-6, 1e-6);
    assert!(
        link.points
            .iter()
            .all(|point| hull.contains(to_point(point)))
    );
    let path = BezPath::from_svg(&route.path).unwrap();
    assert_eq!(path.bounding_box().intersect(hull), path.bounding_box());
    let first = path.segments().next().unwrap();
    let last = path.segments().last().unwrap();
    let tips = [first.start(), last.end()];
    let directions = [first.end() - tips[0], last.start() - tips[1]];
    let contacts = [link.points.first().unwrap(), link.points.last().unwrap()].map(to_point);
    for slot in 0..2 {
        let normal_from_outline = directions[slot].normalize();
        let normal_to_face = if slot == outer_slot {
            -normal_from_outline
        } else {
            normal_from_outline
        };
        let side = SIDES
            .into_iter()
            .find(|&side| (normal(side) - normal_to_face).hypot() < 1e-6)
            .expect("an orthogonal terminal tangent");
        let contact = contacts[slot];
        let contour = shapes[slot]
            .face_contact(side, across_coordinate(contact, side))
            .unwrap();
        assert!((contact - to_point(&contour)).hypot() < 1e-6);
        let trim = BlockEdgeMarkerGeometry::for_edge(&model.edges[0], slot == 0, marker_theme)
            .map_or(0.0, |marker| marker.routing.trim);
        let reference = contact + normal_from_outline * trim;
        assert!((tips[slot] - reference).hypot() < 1e-6);
        assert!((to_point(&route.marker_refs[slot]) - reference).hypot() < 1e-6);
    }
    path
}

#[test]
fn cramped_grid_edges_keep_original_points_and_displace_colliding_captions() {
    let grid = "block-beta\n  columns 4\n  B1 B2 B3 B4\n  B5 A B6 B7\n  B8 B9 B10 B11\n";
    let adjacent =
        format!("---\nconfig: {{layout: shoal}}\n---\n{grid}  A -- \"long cross label\" --> B6\n");
    let (model, mut layout, typography, meter) = placed(&adjacent);
    let original_label = layout.edges[0].label.clone().unwrap();
    let original_points = serde_json::to_value(&layout.edges[0].points).unwrap();
    let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
    assert!(matches!(routes.as_slice(), [None]));
    assert_eq!(
        serde_json::to_value(&layout.edges[0].points).unwrap(),
        original_points,
    );
    let displaced = layout.edges[0].label.as_ref().unwrap();
    assert_ne!(displaced.y, original_label.y);
    assert_eq!(
        (displaced.width, displaced.height),
        (original_label.width, original_label.height),
    );
    assert!(
        layout
            .shape_geometries
            .iter()
            .all(|shape| { !intersects(label_box(displaced), shape_box(shape)) })
    );

    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Dark))
        .unwrap();
    for (config, edge, theme) in [
        ("", "A -- \"long cross label\" --> B7", None),
        (
            "  block: {padding: 4}\n",
            "A --> B7",
            Some(studio.family("block")),
        ),
        (
            "  block: {padding: 0}\n",
            "A --> B7",
            Some(studio.family("block")),
        ),
    ] {
        let source = format!("---\nconfig:\n  layout: shoal\n{config}---\n{grid}  {edge}\n");
        // The skipped card blocks the grid path. The normal Shoal placement
        // reserves a row gutter wide enough for an obstacle-clear detour.
        let (model, mut layout, typography, meter) = placed_with_spacing(&source, theme, true);
        let original = layout.edges[0].label.clone();
        let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
        let route = routes[0].as_ref().expect("blocked edge needs a detour");
        let clearance = 4.0 + edge_stroke_width(&model.edges[0], &typography) / 2.0;
        for shape in layout
            .shape_geometries
            .iter()
            .filter(|shape| shape.id != "A" && shape.id != "B7")
        {
            assert_shaft_clears_body(&route.path, shape_box(shape), clearance);
        }
        if let Some(original_label) = original {
            let displaced = layout.edges[0]
                .label
                .as_ref()
                .expect("detour keeps its caption");
            assert_eq!(
                (displaced.width, displaced.height),
                (original_label.width, original_label.height),
            );
            assert!(
                layout
                    .shape_geometries
                    .iter()
                    .all(|shape| { !intersects(label_box(displaced), shape_box(shape)) })
            );
        }
    }
}

fn assert_shaft_clears_body(path: &str, body: Rect, clearance: f64) {
    let halo = body.inflate(clearance, clearance);
    let shaft = BezPath::from_svg(path).unwrap();
    let mut segments = shaft.segments().peekable();
    assert!(segments.peek().is_some(), "empty shaft");
    for segment in segments {
        assert!(
            !intersects(segment.bounding_box(), halo),
            "shaft {path} enters required clearance {halo:?}",
        );
    }
}

#[test]
fn blocked_crowded_self_loop_does_not_publish_the_grid_path() {
    let source = "block-beta\n  columns 3\n  B1 B2 B3\n  B4 A B6\n  B7 B8 B9\n  A --> A\n";
    let (model, mut layout, typography, meter) = placed(source);
    let neighbor = layout.nodes.iter().find(|node| node.id == "B6").unwrap();
    let midpoint = LayoutPoint {
        x: neighbor.x,
        y: neighbor.y,
    };
    layout.edges[0].points[1] = midpoint;
    let original = serde_json::to_value(&layout.edges).unwrap();
    assert!(matches!(
        prepare(&model, &mut layout, &typography, &meter),
        Err(crate::Error::InvalidModel { .. })
    ));
    assert_eq!(serde_json::to_value(&layout.edges).unwrap(), original);
}

#[test]
fn route_occupancy_does_not_claim_the_first_port_when_the_second_is_unavailable() {
    let (_, _, _, meter) = placed("block\nA B\nA --> B\n");
    OperationLayoutWorkControl::scope(meter, |work| {
        let mut occupancy = RouteOccupancy::new(3, work)?;
        let placement = |occurrence, bodies| EdgePlacement {
            occurrence,
            index: occurrence,
            bodies,
            enclosing_slot: None,
            shared_enclosure: None,
            exterior_composites: [None; 2],
            marker_theme: BlockEdgeMarkerTheme::CLASSIC,
            stroke_width: 1.0,
        };
        let marker = |body: u32| {
            let left = f64::from(body) * 20.0;
            Wall::marker(
                Rect::new(left, 0.0, left + 10.0, 10.0),
                0,
                body,
                RoutePoint::new(left, 0.0, Axis::Horizontal),
            )
        };
        let grid = |markers| {
            Candidate::Grid(
                fallback::GridEdge {
                    markers,
                    ..Default::default()
                },
                None,
            )
        };
        assert!(occupancy.admit(
            placement(0, [0, 1]),
            grid([None, Some(marker(1))]),
            None,
            1,
            work
        )?);
        let mut cross_node_marker = marker(0);
        cross_node_marker.rect = marker(1).rect.inflate(0.5, 0.5);
        assert!(!occupancy.admit(
            placement(1, [1, 0]),
            grid([Some(marker(0)), Some(cross_node_marker)]),
            None,
            2,
            work,
        )?);
        assert!(occupancy.admit(
            placement(2, [0, 1]),
            grid([Some(marker(0)), None]),
            None,
            1,
            work
        )?);
        let (_, updates) = occupancy.finish();
        assert_eq!(updates.len(), 2);
        Ok(())
    })
    .unwrap();
}

#[test]
fn empty_circle_block_self_loop_leaves_a_visible_shaft_for_either_marker_count() {
    for edge in ["A --> A", "A <--> A"] {
        let source = format!(
            "---\nconfig: {{htmlLabels: false, block: {{padding: 0}}}}\n---\n\
             block\nA((\" \"))\n{edge}\n"
        );
        let (model, mut layout, typography, meter) = placed_with_spacing(&source, None, true);
        let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
        let route = routes[0]
            .as_ref()
            .expect("the empty circle loop needs a shaft");
        let path = BezPath::from_svg(&route.path).unwrap();
        assert!(path.perimeter(1e-6) >= 8.0 + route.markers.0.depth + route.markers.1.depth);
        let circle = shape_box(&layout.shape_geometries[0]);
        let contacts = [
            layout.edges[0].points.first(),
            layout.edges[0].points.last(),
        ]
        .map(|point| to_point(point.unwrap()));
        assert_ne!(contacts[0], contacts[1]);
        for contact in contacts {
            assert!(((contact - circle.center()).hypot() - circle.width() / 2.0).abs() < 1e-6);
        }
    }
}

#[test]
fn small_node_keeps_all_self_loops_visible_under_constrained_budget() {
    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Dark))
        .unwrap();
    for theme in [None, Some(studio.family("block"))] {
        let mut source = String::from(
            "---\nconfig:\n  layout: shoal\n  block: {padding: 0}\n---\nblock-beta\n  columns 1\n  A[\"i\"]\n",
        );
        for index in 0..24 {
            source.push_str(if theme.is_some() && index == 7 {
                "  A -- \"wider self loop\" --> A\n"
            } else {
                "  A -- \"self\" --> A\n"
            });
        }
        let (model, original, typography, meter) = placed_with_spacing(&source, theme, true);
        let mut layout = original.clone();
        let work_before_routes = meter.used();
        let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
        assert_eq!(routes.len(), 24);

        let shape = layout
            .shape_geometries
            .iter()
            .find(|shape| shape.id == "A")
            .unwrap();
        let body = shape_box(shape);
        let mut port_pairs = Vec::new();
        let mut paths = Vec::new();
        let mut markers: Vec<Rect> = Vec::new();
        let mut captions = Vec::new();
        for (index, route) in routes.into_iter().enumerate() {
            let edge = &layout.edges[index];
            assert_eq!(edge.id, model.edges[index].id);
            let route = route.unwrap_or_else(|| panic!("{} needs an exterior loop", edge.id));
            let path = BezPath::from_svg(&route.path).unwrap();
            let length: f64 = path.segments().map(|seg| seg.arclen(1e-6)).sum();
            assert!(length - route.markers.0.depth - route.markers.1.depth >= 16.0);
            assert!(path.segments().all(|segment| {
                !intersects(segment.bounding_box(), body.inflate(-1e-6, -1e-6))
            }));
            let first = path.segments().next().unwrap();
            let last = path.segments().last().unwrap();
            let contacts =
                [edge.points.first().unwrap(), edge.points.last().unwrap()].map(to_point);
            assert!(
                !port_pairs.contains(&contacts),
                "{} reuses a port pair",
                edge.id
            );
            port_pairs.push(contacts);
            for (slot, contact) in contacts.into_iter().enumerate() {
                let (reference, direction) = if slot == 0 {
                    (first.start(), first.end() - first.start())
                } else {
                    (last.end(), last.start() - last.end())
                };
                let outward = direction.normalize();
                let side = SIDES
                    .into_iter()
                    .find(|&side| (normal(side) - outward).hypot() < 1e-6)
                    .expect("an orthogonal loop tangent");
                let contour = shape
                    .face_contact(side, across_coordinate(contact, side))
                    .unwrap();
                assert!((contact - to_point(&contour)).hypot() < 1e-6);
                assert!((reference - to_point(&route.marker_refs[slot])).hypot() < 1e-6);
                if let Some(marker) = BlockEdgeMarkerGeometry::for_edge(
                    &model.edges[index],
                    slot == 0,
                    typography.edge_marker_theme(),
                ) {
                    assert!((reference - outward * marker.routing.trim - contact).hypot() < 1e-6);
                    let ink = marker_bounds(marker, reference, outward);
                    assert!(
                        markers
                            .iter()
                            .all(|other| !intersects(ink, other.inflate(0.5, 0.5))),
                        "{} overlaps an earlier marker at {reference:?}",
                        edge.id
                    );
                    markers.push(ink);
                }
            }

            let label = edge.label.as_ref().unwrap();
            let grid_label = original.edges[index].label.as_ref().unwrap();
            assert_eq!(
                (label.width, label.height),
                (grid_label.width, grid_label.height)
            );
            let caption = label_box(label);
            assert!(!intersects(caption, body));
            assert!(captions.iter().all(|&other| !intersects(caption, other)));
            captions.push(caption);
            paths.push(path);
        }
        for caption in captions {
            assert!(markers.iter().all(|&marker| !intersects(caption, marker)));
            assert!(paths.iter().all(|path| path.segments().all(|segment| {
                !intersects(caption, segment.bounding_box().inflate(1.0, 1.0))
            })));
        }

        let route_work = meter.used() - work_before_routes;
        let limited = RenderResourcePolicy::constrained()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, route_work - 1)
            .unwrap();
        let mut rejected = original.clone();
        let budget = Arc::new(OperationWorkMeter::new(limited));
        let error = prepare(&model, &mut rejected, &typography, &budget).unwrap_err();
        assert!(
            matches!(error, crate::Error::ResourceLimitExceeded(error) if error.limit == "max_layout_work_units")
        );
        assert_eq!(
            serde_json::to_value(rejected.edges).unwrap(),
            serde_json::to_value(original.edges).unwrap()
        );
    }
}

#[test]
fn bidirectional_captioned_loop_has_a_clear_corner_in_a_zero_padding_grid() {
    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Light))
        .unwrap();
    for label in ["i", "G11"] {
        let source = format!(
            r#"---
config: {{layout: shoal, block: {{padding: 0}}}}
---
block
  columns 3
  P["{label}"] Q["{label}"] R["{label}"]
  S["{label}"] A["i"] T["{label}"]
  U["{label}"] V["{label}"] W["{label}"]
  A -- "cap" <--> A
"#,
        );
        assert_clear_bidirectional_loop(&source, &studio);
    }
}

#[test]
fn tight_nonrectangular_loops_reserve_their_exterior_lane() {
    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Light))
        .unwrap();
    for shape in [
        r#"A(("ring"))"#,
        r#"A[("ring")]"#,
        r#"A(["ring"])"#,
        r#"A(("i"))"#,
    ] {
        let source = format!(
            "---\nconfig: {{layout: shoal, block: {{padding: 0}}}}\n---\n\
             block\ncolumns 3\nP Q R\nS {shape} T\nU V W\nA -- \"cap\" <--> A\n"
        );
        assert_clear_bidirectional_loop(&source, &studio);
    }
}

#[test]
fn nested_corner_loop_borrows_the_ancestor_corridors() {
    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Light))
        .unwrap();
    let source = "---\nconfig: {layout: shoal, block: {padding: 0}}\n---\n\
                  block\ncolumns 3\nP Q R\nS block:Outer\ncolumns 1\nblock:Inner\n\
                  columns 1\nA[\"i\"]\nend\nend\nT\nU V W\nA -- \"cap\" <--> A\n";
    let (model, mut layout, typography, meter) =
        placed_with_spacing(source, Some(studio.family("block")), true);
    let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
    let route = routes[0].as_ref().expect("an exterior loop around A");
    let path = BezPath::from_svg(&route.path).unwrap();
    let caption = label_box(layout.edges[0].label.as_ref().unwrap());
    assert!(!intersects(path.bounding_box(), caption));
    for shape in &layout.shape_geometries {
        if shape.id == "A"
            || matches!(
                shape.boundary,
                BlockShapeBoundary::Rectangle {
                    kind: BlockRectangleKind::Composite,
                    ..
                }
            )
        {
            continue;
        }
        let bounds = shape_box(shape);
        assert!(!intersects(caption, bounds), "caption covers {}", shape.id);
        assert!(
            path.segments()
                .all(|segment| !intersects(segment.bounding_box(), bounds)),
            "shaft enters {}",
            shape.id
        );
    }
}

#[test]
fn exterior_loops_follow_native_axis_and_straight_paint() {
    let source = "---\nconfig: {layout: shoal, block: {padding: 0}}\n---\n\
                  block\nA[\"i\"]\nA -- \"cap\" <--> A\n";
    for style in ["orthogonal", "straight"] {
        let theme = ThemeCompiler::new()
            .compile_json(
                format!(
                    r#"{{"schema_version":2,"extends":"studio","form":{{"edge_style":"{style}"}}}}"#
                )
                .as_bytes(),
                None,
            )
            .unwrap();
        let (model, mut layout, typography, meter) =
            placed_with_spacing(source, Some(theme.family("block")), true);
        let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
        let route = routes[0].as_ref().expect("an exterior loop around A");
        let path = BezPath::from_svg(&route.path).unwrap();
        assert!(path.segments().count() >= 4);
        assert!(path.segments().all(|segment| {
            matches!(segment, PathSeg::Line(line) if line.p0.x == line.p1.x || line.p0.y == line.p1.y)
        }), "{style}: {}", route.path);
    }
}

#[test]
fn explicit_orthogonal_style_also_keeps_roomy_self_loops_polyline() {
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Prism, Some(Appearance::Light))
        .unwrap();
    let source = "block\nA[\"A roomy self-loop node\"]\nA <--> A\n";
    let (model, mut layout, typography, meter) =
        placed_with_spacing(source, Some(theme.family("block")), true);
    let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
    let route = routes[0].as_ref().expect("the wide loop must be drawn");
    let path = BezPath::from_svg(&route.path).unwrap();
    assert!(path.segments().count() >= 4);
    assert!(path.segments().all(|segment| {
        matches!(segment, PathSeg::Line(line) if line.p0.x == line.p1.x || line.p0.y == line.p1.y)
    }), "{}", route.path);
}

#[test]
fn prism_block_self_loop_stays_inside_its_direct_composite() {
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Prism, Some(Appearance::Light))
        .unwrap();
    for (child, edge) in [
        ("A[\"roomy node\"]\n", "A -- \"return\" --> A"),
        ("block:A\nB[\"roomy node\"]\nend\n", "A --> A"),
    ] {
        let source = format!(
            "---\nconfig: {{block: {{padding: 12}}}}\n---\nblock\nblock:G\n{child}end\n{edge}\n"
        );
        let (model, mut layout, typography, meter) =
            placed_with_spacing(&source, Some(theme.family("block")), true);
        let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
        let route = routes[0].as_ref().expect("nested orthogonal self-loop");
        let path = BezPath::from_svg(&route.path).unwrap();
        let frame = layout
            .shape_geometries
            .iter()
            .find(|shape| shape.id == "G")
            .unwrap();
        let frame = shape_box(frame).inflate(1e-6, 1e-6);
        let ink = Rect::new(
            route.bounds.min_x,
            route.bounds.min_y,
            route.bounds.max_x,
            route.bounds.max_y,
        );
        assert!(
            containment::encloses(frame, ink),
            "{edge}: {ink:?} escapes {frame:?}"
        );
        assert!(path.segments().count() >= 4);
        if let Some(caption) = &layout.edges[0].label {
            assert!(containment::encloses(frame, label_box(caption)));
        }
    }
}

fn assert_clear_bidirectional_loop(
    source: &str,
    studio: &merman_theme_contract::v2::ResolvedTheme,
) {
    for theme in [None, Some(studio.family("block"))] {
        let (model, mut layout, typography, meter) = placed_with_spacing(source, theme, true);
        let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
        let route = routes[0]
            .as_ref()
            .unwrap_or_else(|| panic!("the loop needs a visible shaft in {source}"));
        let path = BezPath::from_svg(&route.path).unwrap();
        let length: f64 = path.segments().map(|seg| seg.arclen(1e-6)).sum();
        assert!(length - route.markers.0.depth - route.markers.1.depth >= 16.0);

        let edge = &layout.edges[0];
        let caption = label_box(edge.label.as_ref().unwrap());
        let terminals = [
            path.segments().next().unwrap(),
            path.segments().last().unwrap(),
        ];
        let marker_ink: [Rect; 2] = std::array::from_fn(|slot| {
            let start = slot == 0;
            let (reference, toward_shaft) = if start {
                (terminals[slot].start(), terminals[slot].end())
            } else {
                (terminals[slot].end(), terminals[slot].start())
            };
            let outward = (toward_shaft - reference).normalize();
            let marker = BlockEdgeMarkerGeometry::for_edge(
                &model.edges[0],
                start,
                typography.edge_marker_theme(),
            )
            .unwrap();
            let contact = if start {
                &edge.points[0]
            } else {
                edge.points.last().unwrap()
            };
            assert!((reference - outward * marker.routing.trim - to_point(contact)).hypot() < 1e-6);
            marker_bounds(marker, reference, outward)
        });
        assert!(!intersects(marker_ink[0], marker_ink[1]));
        assert!(!intersects(caption, path.bounding_box()));
        for shape in &layout.shape_geometries {
            let body = shape_box(shape);
            assert!(!intersects(caption, body), "caption covers {}", shape.id);
            if shape.id != "A" {
                assert!(marker_ink.iter().all(|&marker| !intersects(marker, body)));
                assert!(
                    path.segments()
                        .all(|segment| !intersects(segment.bounding_box(), body))
                );
            }
        }
    }
}

#[test]
fn a_caption_prefers_an_adjacent_seat_that_leaves_a_foreign_shaft_clear() {
    let (_, _, _, meter) = placed("block\nA\n");
    let mut work = OperationLayoutWorkControl::new(meter);
    let shaft = [
        RoutePoint::new(0.0, 0.0, Axis::Horizontal),
        RoutePoint::new(80.0, 0.0, Axis::Horizontal),
    ];
    let foreign = Wall {
        rect: Rect::new(0.0, 5.0, 80.0, 5.0),
        owner: ObstacleOwner::EdgeLabel(1),
    };
    let label = LayoutLabel {
        x: 40.0,
        y: 0.0,
        width: 24.0,
        height: 16.0,
    };
    let foreign_shafts = [foreign];
    let index = WallSearch::build(&foreign_shafts, &mut work).unwrap();
    let seat = captions::seat_on_route(
        &shaft,
        &label,
        0,
        (
            WallSearch::scan(&[]),
            WallSearch::with_index(&foreign_shafts, &index),
            WallSearch::scan(&[]),
        ),
        (2.0, None, 0.0),
        &mut work,
    )
    .unwrap()
    .unwrap();
    assert!(!intersects(
        label_box(&seat).inflate(2.0, 2.0),
        foreign.rect
    ));
    assert_eq!(seat.x, label.x);
    assert!(seat.y < label.y);
}

#[test]
fn a_caption_prefers_a_straight_crossing_when_every_seat_covers_a_shaft() {
    let (_, _, _, meter) = placed("block\nA\n");
    let mut work = OperationLayoutWorkControl::new(meter);
    let points = [(0.0, 0.0), (80.0, 0.0)].map(|(x, y)| RoutePoint::new(x, y, Axis::Horizontal));
    let owner = ObstacleOwner::EdgeLabel(1);
    let shafts = [Wall {
        rect: Rect::new(0.0, 5.0, 80.0, 5.0),
        owner,
    }];
    let bends = [Wall {
        rect: Rect::new(40.0, 5.0, 40.0, 5.0),
        owner,
    }];
    let label = LayoutLabel {
        x: 40.0,
        y: 0.0,
        width: 24.0,
        height: 16.0,
    };
    let seat = captions::seat_on_route(
        &points,
        &label,
        0,
        (
            WallSearch::scan(&[]),
            WallSearch::scan(&shafts),
            WallSearch::scan(&bends),
        ),
        (2.0, Some(Rect::new(0.0, -10.0, 80.0, 10.0)), 0.0),
        &mut work,
    )
    .unwrap()
    .unwrap();
    let area = label_box(&seat).inflate(2.0, 2.0);
    assert!(intersects(area, shafts[0].rect));
    assert!(!intersects(area, bends[0].rect));
}

#[test]
fn rounded_corner_avoids_a_caption_that_keeps_its_grid_seat() {
    let label = LayoutLabel {
        x: 47.0,
        y: 3.0,
        width: 2.0,
        height: 2.0,
    };
    let clearance = |painting| {
        let walls = active_caption_wall(1, None, Some(&label), true, true, painting)
            .map(|wall| (wall.rect, wall.owner))
            .into_iter()
            .collect();
        Clearance::new(walls).unwrap()
    };
    let route = |clearance: &Clearance| {
        let path = route_paint::RoutePaintRequest {
            points: &[
                RoutePoint::new(0.0, 0.0, Axis::Horizontal),
                RoutePoint::new(50.0, 0.0, Axis::Vertical),
                RoutePoint::new(50.0, 50.0, Axis::Vertical),
            ],
            sides: (Side::Right, Side::Top),
            style: RouteStyle::Rounded(10.0),
            markers: (Marker::default(), Marker::default()),
            curve_terminals: CurveTerminals::Fixed,
            stitches: &[],
            clearance: Some(clearance.for_edge(
                0,
                (Endpoint::Node(0), Endpoint::Node(1)),
                Vec2::ZERO,
                0.5,
            )),
        }
        .paint_svg(
            &mut route_paint::RoutePaintScratch::default(),
            route_paint::RoutePaintMode::Strict,
            route_paint::RoutePaintWork::unmetered(),
        )
        .unwrap();
        BezPath::from_svg(&path.d).unwrap()
    };
    let caption = label_box(&label);
    let touches = |path: BezPath| {
        path.segments()
            .any(|segment| (0..=32).any(|i| caption.contains(segment.eval(f64::from(i) / 32.0))))
    };
    assert!(touches(route(&clearance(false))));
    assert!(!touches(route(&clearance(true))));
}

#[test]
fn rounded_block_corner_keeps_four_pixels_between_ink_and_foreign_node() {
    let (_, _, _, meter) = placed("block\nA\n");
    let mut route = separation_route(
        0,
        &[(0.0, 0.0), (50.0, 0.0), (50.0, 50.0)],
        [Side::Right, Side::Top],
    )
    .unwrap();
    let [a, b] = &mut route.request.ends;
    a.anchor.x += 8.0;
    b.anchor.y -= 8.0;
    let clearance = RouteClearance::new(2.0, false);
    let mut work = OperationLayoutWorkControl::new(meter);
    for pad in [4.5, 6.0] {
        let node = Rect::new(15.0, pad, 50.0 - pad, 25.0);
        let walls = Clearance::new(vec![(node, ObstacleOwner::Node(2))]).unwrap();
        let painted = route
            .paint(
                RouteStyle::Rounded(10.0),
                Some(
                    clearance
                        .paint_guard(&walls, route.request.placement)
                        .unwrap(),
                ),
                &mut route_paint::RoutePaintScratch::default(),
                None,
                &mut work,
            )
            .unwrap()
            .unwrap();
        let path = BezPath::from_svg(&painted.path).unwrap();
        assert_eq!(painted.path.contains('A'), pad > 4.5, "{}", painted.path);
        for point in path
            .segments()
            .flat_map(|segment| (0..=64).map(move |t| segment.eval(f64::from(t) / 64.0)))
        {
            let dx = (node.x0 - point.x).max(point.x - node.x1).max(0.0);
            let dy = (node.y0 - point.y).max(point.y - node.y1).max(0.0);
            assert!(dx.hypot(dy) - 0.5 >= 4.0, "{point:?} on {}", painted.path);
        }
    }
}

#[test]
fn terminal_may_leave_only_its_own_text_behind_the_contact_plane() {
    let end = Terminal {
        inward: false,
        contact: RoutePoint::new(3.0, 0.0, Axis::Horizontal),
        side: Side::Right,
        anchor: RoutePoint::new(15.0, 0.0, Axis::Horizontal),
        reference: Point::new(7.0, 0.0),
        marker: BlockEdgeMarkerGeometry::from_kind(BaseEdgeMarkerKind::PointStart),
    };
    let (_, _, _, meter) = placed("block\nA\n");
    let mut work = OperationLayoutWorkControl::new(meter);
    for (owner, right, clear) in [(0, 3.0, true), (0, 3.01, false), (1, 3.0, false)] {
        let walls = [Wall {
            rect: Rect::new(-3.0, -12.0, right, 12.0),
            owner: ObstacleOwner::GroupTitle(owner),
        }];
        assert_eq!(
            end.clear(
                WallSearch::scan(&walls),
                [0, 1],
                RouteClearance::new(2.0, false),
                0.0,
                &mut work
            )
            .unwrap(),
            clear
        );
    }
}

#[test]
fn facing_lanes_keep_parallel_and_reverse_edges_on_nonrectangular_contours() {
    let source = r#"---
config:
  layout: shoal
  look: handDrawn
  htmlLabels: false
---
block-beta
  columns 4
  A(("Start Circle")) space B{"Decision<br/>Diamond"} C(["Stadium"])
  space:4
  D{{"Hexagon"}} E[/"Trapezoid"\] F[("Primary<br/>Cylinder")] G((("Double<br/>Circle")))
  A -- "fwd" --> B
  B -- "rev" --> A
  B -- "p1" --> C
  B -- "p2" --> C
  A -- "fan1" --> F
  D -- "fan2" --> F
  E -- "fan3" --> F
  F -- "sync" --> G
  C -- "loop" --> G
"#;
    assert_facing_routes(
        source,
        &["1-A-B", "1-B-A", "1-B-C", "2-B-C", "1-E-F", "1-F-G"],
    );
}

#[test]
fn facing_lanes_clear_sibling_captions_in_a_composite_grid() {
    let source = r#"---
config:
  layout: shoal
  look: handDrawn
  htmlLabels: false
---
block-beta
  columns 5
  block:G1:3
    columns 3
    A(("Entry<br/>Node")) B{"Split<br/>Gate"} C(["Worker<br/>Pool"])
  end
  space D[("Primary<br/>Vault")]
  space:5
  E{{"Policy<br/>Hex"}} F[/"Transform<br/>Trap"\] G((("Audit<br/>Ring"))) space H["Archive<br/>Sink"]
  A -- "req" --> B
  B -- "ack" --> A
  B -- "fast" --> C
  B -- "slow" --> C
  B -- "bulk" --> C
  C -- "write" --> D
  E -- "rule" --> B
  F -- "feed" --> G
  G -- "flush" --> H
  D -- "mirror" --> H
  A -- "audit" --> G
"#;
    assert_facing_routes(
        source,
        &["1-A-B", "1-B-A", "1-B-C", "2-B-C", "3-B-C", "1-F-G"],
    );
}

fn assert_facing_routes(source: &str, facing: &[&str]) {
    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Dark))
        .unwrap();
    let (model, mut layout, typography, meter) =
        placed_with_spacing(source, Some(studio.family("block")), true);
    let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
    assert_eq!(routes.len(), model.edges.len());
    let mut parallel = HashMap::<(&str, &str), Vec<[f64; 2]>>::default();
    for ((edge, link), route) in model.edges.iter().zip(&layout.edges).zip(routes) {
        let id = edge.id.as_str();
        let route = route.unwrap_or_else(|| panic!("{id} needs a routed shaft"));
        let path = BezPath::from_svg(&route.path).unwrap();
        assert!(path.bounding_box().is_finite(), "{id}");
        assert_simple_orthogonal(id, &link.points);
        for other in &layout.edges {
            let caption = label_box(other.label.as_ref().unwrap()).inflate(-0.01, -0.01);
            let enters = path.segments().any(|segment| {
                caption.contains(segment.start())
                    || caption.path_segments(0.0).any(|side| {
                        !segment
                            .intersect_line(Line::new(side.start(), side.end()))
                            .is_empty()
                    })
            });
            assert_eq!(enters, other.id == id, "{id} uses caption {}", other.id);
        }
        if !facing.contains(&id) {
            continue;
        }
        let [from, to] = [&link.from, &link.to].map(|id| {
            layout
                .shape_geometries
                .iter()
                .find(|shape| &shape.id == id)
                .unwrap()
        });
        let last = link.points.len() - 1;
        let forwards = from.allocated.x < to.allocated.x;
        let direction = if forwards { 1.0 } else { -1.0 };
        assert!(
            link.points
                .windows(2)
                .all(|pair| (pair[1].x - pair[0].x) * direction >= 0.0),
            "{id} doubles back"
        );
        let mut ports = [0.0; 2];
        for (slot, (shape, terminal, neighbor)) in
            [(from, 0, 1), (to, last, last - 1)].into_iter().enumerate()
        {
            let [contact, next] = [terminal, neighbor].map(|i| to_point(&link.points[i]));
            let sign = if slot == 0 { direction } else { -direction };
            assert!(
                contact.y == next.y && (next.x - contact.x) * sign > 0.0,
                "{id} has an unfaced terminal"
            );
            let side = if sign > 0.0 { Side::Right } else { Side::Left };
            let contour = shape.face_contact(side, contact.y).unwrap();
            assert!(
                (contact - to_point(&contour)).hypot() < 1e-6,
                "{id} misses {}",
                shape.id
            );
            if let Some(marker) =
                BlockEdgeMarkerGeometry::for_edge(edge, slot == 0, typography.edge_marker_theme())
            {
                let reference = contact + normal(side) * marker.routing.trim;
                let tip = if slot == 0 {
                    path.segments().next().unwrap().start()
                } else {
                    path.segments().last().unwrap().end()
                };
                assert!(
                    (tip - reference).hypot() < 1e-5,
                    "{id} moved the marker reference"
                );
                assert!(
                    !intersects(
                        marker_bounds(marker, reference, normal(side)),
                        label_box(link.label.as_ref().unwrap())
                    ),
                    "{id} marker overlaps its caption"
                );
            }
            ports[slot] = contact.y;
        }
        let keys = if forwards {
            (from.id.as_str(), to.id.as_str())
        } else {
            ports.reverse();
            (to.id.as_str(), from.id.as_str())
        };
        parallel.entry(keys).or_default().push(ports);
    }
    for ports in parallel.values_mut() {
        ports.sort_unstable_by(|a, b| a[0].total_cmp(&b[0]));
        for pair in ports.windows(2) {
            for slot in 0..2 {
                assert!(
                    pair[1][slot] - pair[0][slot] >= 8.0,
                    "ports cross or overlap: {pair:?}"
                );
            }
        }
    }
}

fn assert_simple_orthogonal(id: &str, points: &[LayoutPoint]) {
    let legs: Vec<_> = points
        .windows(2)
        .map(|pair| Line::new(to_point(&pair[0]), to_point(&pair[1])))
        .collect();
    for (index, &line) in legs.iter().enumerate() {
        let delta = line.p1 - line.p0;
        assert!(
            (delta.x == 0.0) != (delta.y == 0.0),
            "{id} has a non-orthogonal or empty leg"
        );
        for (other_index, &other) in legs[..index].iter().enumerate() {
            let a = line.bounding_box();
            let b = other.bounding_box();
            if let Some(crossing) = PathSeg::Line(line).intersect_line(other).first() {
                assert!(
                    other_index + 1 == index && crossing.segment_t.abs() < 1e-6,
                    "{id} crosses itself"
                );
            } else if delta.x == 0.0 && other.p0.x == other.p1.x && a.x0 == b.x0 {
                assert!(
                    a.y0.max(b.y0) >= a.y1.min(b.y1),
                    "{id} retraces a vertical rail"
                );
            } else if delta.y == 0.0 && other.p0.y == other.p1.y && a.y0 == b.y0 {
                assert!(
                    a.x0.max(b.x0) >= a.x1.min(b.x1),
                    "{id} retraces a horizontal rail"
                );
            }
        }
    }
}

#[test]
fn route_work_failures_leave_points_and_captions_unpublished() {
    let source =
        "block\n  columns 3\n  A((\"Source\")) space B{\"Target\"}\n  A -- \"route\" --> B\n";
    let (model, layout, typography, _) = placed(source);
    let policy = RenderResourcePolicy::constrained();
    let full = Arc::new(OperationWorkMeter::new(policy));
    let mut routed = layout.clone();
    assert!(prepare(&model, &mut routed, &typography, &full).unwrap()[0].is_some());
    let original = serde_json::to_value(&layout.edges).unwrap();

    let limited = policy
        .with_limit(ResourceLimitId::MaxLayoutWorkUnits, full.used() - 1)
        .unwrap();
    let budget = Arc::new(OperationWorkMeter::new(limited));
    let mut rejected = layout.clone();
    let error = prepare(&model, &mut rejected, &typography, &budget).unwrap_err();
    assert!(
        matches!(error, crate::Error::ResourceLimitExceeded(error) if error.limit == "max_layout_work_units")
    );
    assert_eq!(serde_json::to_value(&rejected.edges).unwrap(), original);

    let control = OperationControl::new();
    let cancelled = Arc::new(OperationWorkMeter::new_with_control(
        policy,
        control.clone(),
    ));
    control.cancel();
    let error = prepare(&model, &mut rejected, &typography, &cancelled).unwrap_err();
    assert!(
        matches!(error, crate::Error::Cancelled(error) if error.phase == OperationPhase::Layout)
    );
    assert_eq!(serde_json::to_value(&rejected.edges).unwrap(), original);
}

#[test]
fn repaired_edge_clears_existing_marker_runways() {
    let source = r#"---
config: {layout: shoal, htmlLabels: false}
---
block-beta
  columns 3
  A["wide block"] B C["wide block"]
  D(("Long")) E(("Long")) F["wide block"]
  G H(("Long")) I(("Long"))
  F --> E
  C -- "test" --> D
  F --> E
  I --> B
"#;
    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Dark))
        .unwrap();
    let (model, mut layout, typography, meter) =
        placed_with_theme(source, Some(studio.family("block")));
    let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
    assert!(routes.iter().all(Option::is_some));
    let repaired = &layout.edges[3];
    assert_simple_orthogonal(&repaired.id, &repaired.points);
    for index in [0, 2] {
        let points = &layout.edges[index].points;
        let tail = to_point(points.last().unwrap());
        let outward = (to_point(&points[points.len() - 2]) - tail).normalize();
        let marker = BlockEdgeMarkerGeometry::for_edge(
            &model.edges[index],
            false,
            typography.edge_marker_theme(),
        )
        .unwrap();
        let reference = to_point(&routes[index].as_ref().unwrap().marker_refs[1]);
        let ink = marker_bounds(marker, reference, outward);
        assert!(
            repaired.points.windows(2).all(|leg| {
                !intersects(Rect::from_points(to_point(&leg[0]), to_point(&leg[1])), ink)
            }),
            "{} intersects the marker on {}",
            repaired.id,
            layout.edges[index].id
        );
    }
}

#[test]
fn tighter_batch_retry_keeps_first_pass_marker_walls() {
    let terminal =
        |(x, y), (ax, ay), side: Side, marker: Option<BlockEdgeMarkerGeometry>| Terminal {
            contact: RoutePoint::new(x, y, side.axis()),
            side,
            anchor: RoutePoint::new(ax, ay, side.axis()),
            reference: Point::new(x, y)
                + normal(side) * marker.map_or(0.0, |mark| mark.routing.trim),
            marker,
            inward: false,
        };
    let point_end = BlockEdgeMarkerGeometry::from_kind(BaseEdgeMarkerKind::PointEnd);
    let marked = terminal((8.0, 0.0), (-2.0, 0.0), Side::Left, point_end);
    let ink = marked.marker_bounds().unwrap();
    let request = |occurrence, bodies, ends| Request {
        placement: EdgePlacement {
            occurrence,
            index: occurrence,
            bodies,
            enclosing_slot: None,
            shared_enclosure: None,
            exterior_composites: [None; 2],
            marker_theme: BlockEdgeMarkerTheme::CLASSIC,
            stroke_width: 1.0,
        },
        ends,
        label: None,
    };
    let requests = vec![
        request(
            0,
            [0, 1],
            [
                terminal((-40.0, 0.0), (-32.0, 0.0), Side::Right, None),
                marked,
            ],
        ),
        request(
            1,
            [2, 3],
            [
                terminal((3.0, -24.0), (3.0, -16.0), Side::Bottom, None),
                terminal((5.0, 24.0), (5.0, 16.0), Side::Top, None),
            ],
        ),
    ];
    // The extra node halo covers request 1's first anchor only in the first pass.
    let walls = [Wall {
        rect: Rect::new(-5.0, -25.0, 15.0, -21.0),
        owner: ObstacleOwner::Node(2),
    }];
    let mut solved = [None, None];
    let meter = Arc::new(OperationWorkMeter::new(RenderResourcePolicy::constrained()));
    let mut work = OperationLayoutWorkControl::new(meter);
    solve_requests(
        requests,
        &walls,
        (RouteClearance::new(2.0, false), RouteStyle::Linear),
        NodeClearance::Padded,
        (&[], &[]),
        &mut solved,
        &mut work,
    )
    .unwrap();
    assert!(solved[0].is_some());
    let retry = solved[1]
        .as_ref()
        .expect("the second pass has room to detour");
    assert!(
        retry.points.windows(2).all(|leg| {
            !intersects(
                Rect::from_points(knot_point(leg[0]), knot_point(leg[1])),
                ink,
            )
        }),
        "retry crosses the first marker: {:?}",
        retry.points
    );
}

#[test]
fn soft_clearance_compares_a_padded_perimeter_route_with_an_interior_gutter() {
    let walls = [
        Wall {
            rect: Rect::new(-210.0, 0.0, -4.0, 30.0),
            owner: ObstacleOwner::Node(0),
        },
        Wall {
            rect: Rect::new(4.0, 0.0, 210.0, 30.0),
            owner: ObstacleOwner::Node(1),
        },
    ];
    for mode in [NodeClearance::Padded, NodeClearance::Soft] {
        let terminal = |y, anchor_y, side: Side| Terminal {
            contact: RoutePoint::new(0.0, y, side.axis()),
            side,
            anchor: RoutePoint::new(0.0, anchor_y, side.axis()),
            reference: Point::new(0.0, y),
            marker: None,
            inward: false,
        };
        let request = Request {
            placement: EdgePlacement {
                occurrence: 0,
                index: 0,
                bodies: [2, 3],
                enclosing_slot: None,
                shared_enclosure: None,
                exterior_composites: [None; 2],
                marker_theme: BlockEdgeMarkerTheme::CLASSIC,
                stroke_width: 3.5,
            },
            ends: [
                terminal(-20.0, -12.0, Side::Bottom),
                terminal(50.0, 42.0, Side::Top),
            ],
            label: None,
        };
        let mut solved = [None];
        let meter = Arc::new(OperationWorkMeter::new(RenderResourcePolicy::constrained()));
        OperationLayoutWorkControl::scope(meter, |work| {
            solve_requests(
                vec![request],
                &walls,
                (RouteClearance::new(2.0, false), RouteStyle::Linear),
                mode,
                (&[], &[]),
                &mut solved,
                work,
            )
        })
        .unwrap();
        let points = &solved[0].as_ref().expect("both modes can route").points;
        let length = points
            .windows(2)
            .map(|leg| (knot_point(leg[1]) - knot_point(leg[0])).hypot())
            .sum::<f64>();
        if matches!(mode, NodeClearance::Soft) {
            assert_eq!(length, 70.0);
            assert!(points.iter().all(|p| p.x == 0.0));
        } else {
            assert!(length > 470.0, "padded route length {length}");
        }
    }
}

#[test]
fn all_routing_passes_reject_a_six_pixel_foreign_node_gap() {
    let walls = [
        Wall {
            rect: Rect::new(-40.0, 0.0, -3.0, 30.0),
            owner: ObstacleOwner::Node(0),
        },
        Wall {
            rect: Rect::new(3.0, 0.0, 40.0, 30.0),
            owner: ObstacleOwner::Node(1),
        },
    ];
    let (_, _, _, meter) = placed("block\nA\n");
    let mut work = OperationLayoutWorkControl::new(meter);
    for (rough, minimum) in [(false, 4.0), (true, 5.0)] {
        for mode in [
            NodeClearance::Hard,
            NodeClearance::Padded,
            NodeClearance::Soft,
        ] {
            let route =
                separation_route(1, &[(0.0, -20.0), (0.0, 50.0)], [Side::Bottom, Side::Top])
                    .unwrap();
            let mut solved = [None, None];
            solve_requests(
                vec![route.request],
                &walls,
                (RouteClearance::new(2.0, rough), RouteStyle::Rounded(10.0)),
                mode,
                (&[], &[]),
                &mut solved,
                &mut work,
            )
            .unwrap();
            let detour = solved[1]
                .as_ref()
                .expect("space outside the grid permits a detour");
            for leg in detour.points.windows(2) {
                let bounds = Rect::from_points(knot_point(leg[0]), knot_point(leg[1]));
                assert!(
                    walls
                        .iter()
                        .all(|wall| !intersects(bounds, wall.rect.inflate(minimum, minimum))),
                    "{bounds:?}"
                );
            }
        }
    }
}

#[test]
fn caption_reroute_keeps_its_draft_when_it_would_crowd_an_l_shaped_route() {
    let (model, layout, typography, meter) = placed("block\nA\n");
    let mut work = OperationLayoutWorkControl::new(meter);
    let selector = RequestSelector {
        model: &model,
        layout: &layout,
        bounds: &[],
        frames: &[],
        group_title_wall: &[],
        clearance: RouteClearance::new(2.0, false),
        policy: typography.layout_policy(),
    };
    let mut solved = [
        separation_route(
            0,
            &[(0.0, -15.0), (0.0, 0.0), (30.0, 0.0)],
            [Side::Bottom, Side::Left],
        ),
        separation_route(
            1,
            &[(10.0, 20.0), (40.0, 20.0), (40.0, 12.0)],
            [Side::Right, Side::Bottom],
        ),
    ];
    let candidate = |y| {
        let mut request = separation_route(
            1,
            &[(10.0, y), (40.0, y - 10.0)],
            [Side::Right, Side::Bottom],
        )
        .unwrap()
        .request;
        let label = LayoutLabel {
            x: 20.0,
            y,
            width: 8.0,
            height: 4.0,
        };
        let endpoints = request.ends.each_ref().map(|end| knot_point(end.contact));
        request.label =
            Some(LabelPass::candidates(&label, endpoints, selector.clearance.margin)[0]);
        request
    };
    let try_candidate = |y, solved: &mut _, work: &mut _| {
        captions::try_reroute(
            &selector,
            candidate(y),
            &[],
            (RouteStyle::Rounded(10.0), NodeClearance::Hard),
            solved,
            work,
        )
        .unwrap()
    };
    assert!(!try_candidate(1.0, &mut solved, &mut work));
    assert_eq!(solved[1].as_ref().unwrap().points[0].y, 20.0);
    assert!(try_candidate(8.0, &mut solved, &mut work));
    assert_eq!(solved[1].as_ref().unwrap().points[0].y, 8.0);
}

#[test]
fn caption_reroute_keeps_its_draft_when_a_new_marker_covers_a_foreign_shaft() {
    let (model, layout, typography, meter) = placed("block\nA\n");
    let mut work = OperationLayoutWorkControl::new(meter);
    let selector = RequestSelector {
        model: &model,
        layout: &layout,
        bounds: &[],
        frames: &[],
        group_title_wall: &[],
        clearance: RouteClearance::new(2.0, false),
        policy: typography.layout_policy(),
    };
    let mut solved = [
        separation_route(0, &[(12.0, 0.0), (28.0, 0.0)], [Side::Right, Side::Left]),
        separation_route(1, &[(20.0, 30.0), (60.0, 30.0)], [Side::Right, Side::Left]),
    ];
    for marked in [true, false] {
        let mut request =
            separation_route(1, &[(20.0, -4.0), (60.0, 24.0)], [Side::Bottom, Side::Left])
                .unwrap()
                .request;
        let [a, b] = &mut request.ends;
        a.anchor.y = 16.0;
        b.anchor.x = 52.0;
        if marked {
            let marker =
                BlockEdgeMarkerGeometry::from_kind(BaseEdgeMarkerKind::PointStart).unwrap();
            a.reference.y += marker.routing.trim;
            a.marker = Some(marker);
            assert!(intersects(
                a.marker_bounds().unwrap(),
                solved[0].as_ref().unwrap().shafts().next().unwrap().rect,
            ));
        }
        let label = LayoutLabel {
            x: 40.0,
            y: 24.0,
            width: 8.0,
            height: 4.0,
        };
        let ends = request.ends.each_ref().map(|end| knot_point(end.contact));
        request.label = Some(LabelPass::candidates(&label, ends, selector.clearance.margin)[0]);
        let accepted = captions::try_reroute(
            &selector,
            request,
            &[],
            (RouteStyle::Rounded(10.0), NodeClearance::Hard),
            &mut solved,
            &mut work,
        )
        .unwrap();
        assert_eq!(accepted, !marked);
        assert_eq!(
            solved[1].as_ref().unwrap().points[0].y,
            if marked { 30.0 } else { -4.0 }
        );
    }
}

#[test]
fn parallel_conflicts_exempt_only_the_runway_shared_at_an_exact_contact() {
    let (_, _, _, meter) = placed("block\nA\n");
    let mut work = OperationLayoutWorkControl::new(meter);
    let mut solved = [
        separation_route(
            0,
            &[(0.0, 0.0), (8.0, 0.0), (8.0, -10.0)],
            [Side::Right, Side::Bottom],
        ),
        separation_route(
            1,
            &[(0.0, 0.0), (8.0, 0.0), (24.0, 0.0), (24.0, 12.0)],
            [Side::Right, Side::Top],
        ),
    ];
    let [a, b] = &mut solved;
    let (a, b) = (a.as_mut().unwrap(), b.as_mut().unwrap());
    b.request.placement.bodies[0] = a.request.placement.bodies[0];
    for route in [a, b] {
        route.request.ends[0].anchor = route.points[1];
    }
    assert!(
        separation::parallel_overlaps(&solved, (2.0, 6.0), &mut work)
            .unwrap()
            .is_empty()
    );
    let first = solved[0].as_mut().unwrap();
    first
        .points
        .insert(2, RoutePoint::new(18.0, 0.0, Axis::Horizontal));
    first.points[3].x = 18.0;
    assert_eq!(
        separation::parallel_overlaps(&solved, (2.0, 6.0), &mut work)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn draft_moves_to_an_offset_facing_port_when_the_center_lead_is_occupied() {
    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Light))
        .unwrap();
    let source = "---\nconfig: {block: {padding: 64}}\n---\nblock\ncolumns 2\n\
                  A[\"Start\"] B[\"A<br/>tall<br/>target\"]\nA --> B\n";
    let (model, layout, typography, meter) =
        placed_with_spacing(source, Some(studio.family("block")), true);
    let bounds: Vec<_> = layout.shape_geometries.iter().map(shape_box).collect();
    let body = |id: &str| {
        layout
            .shape_geometries
            .iter()
            .position(|shape| shape.id == id)
            .unwrap() as u32
    };
    let bodies = [body("A"), body("B")];
    let target = bounds[bodies[1] as usize];
    let center = target.center().y;
    let shaft = Wall {
        rect: Rect::new(target.x0 - 20.0, center, target.x0, center),
        owner: ObstacleOwner::EdgeLabel(1),
    };
    let selector = RequestSelector {
        model: &model,
        layout: &layout,
        bounds: &bounds,
        frames: &[],
        group_title_wall: &[],
        clearance: RouteClearance::new(2.0, false),
        policy: typography.layout_policy(),
    };
    let placement = EdgePlacement {
        occurrence: 0,
        index: 0,
        bodies,
        enclosing_slot: None,
        shared_enclosure: None,
        exterior_composites: [None; 2],
        marker_theme: typography.edge_marker_theme(),
        stroke_width: 2.0,
    };
    let draft = |wall| {
        OperationLayoutWorkControl::scope(Arc::clone(&meter), |work| {
            selector.choose(
                placement,
                None,
                WallSearch::scan(&[wall]),
                PortSearch::Draft(&Reservations::default()),
                FaceConstraints::default(),
                work,
            )
        })
        .unwrap()
        .expect("an unobstructed terminal pair")
    };
    let offset = draft(shaft);
    let end = &offset.ends[1];
    assert_eq!(end.side, Side::Left);
    assert!((end.contact.y - center).abs() >= parallel_spacing(2.0));

    let side_wall = Wall {
        rect: Rect::new(target.x0 - 20.0, target.y0, target.x0, target.y1),
        ..shaft
    };
    let blocked = draft(side_wall);
    assert!(matches!(blocked.ends[1].side, Side::Top | Side::Bottom));
}

#[test]
fn nested_pod_uses_external_left_or_top_face() {
    let source = include_str!(
        "../../../../../fixtures/_verification/shoal-stress/mmd/G11_block_3deep_nested_all_arrows.mmd"
    );
    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Light))
        .unwrap();
    let (model, mut layout, typography, meter) =
        placed_with_spacing(source, Some(studio.family("block")), true);
    let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
    let occurrence = model
        .edges
        .iter()
        .position(|edge| edge.id == "1-L3-E")
        .unwrap();
    assert!(routes[occurrence].is_some());
    let route = layout
        .edges
        .iter()
        .find(|edge| edge.id == "1-L3-E")
        .unwrap();
    let target = layout
        .shape_geometries
        .iter()
        .find(|shape| shape.id == "E")
        .unwrap();
    let target = shape_box(target);
    let end = route.points.last().unwrap();
    assert!((end.x - target.x0).abs() < 1e-6 || (end.y - target.y0).abs() < 1e-6);
    assert!(route.points.iter().all(|p| p.x < target.x1));
}

#[test]
fn duplicate_face_contacts_do_not_hide_zero() {
    let retries = retry_contacts([-10.0, 30.0], 6.0, 10.0);
    let contacts: Vec<_> = face_contacts(10.0, None, retries, None, None).collect();
    assert_eq!(contacts, [10.0, 0.0, 20.0, -4.0, 24.0]);
}

fn facing_ports(connections: &str) {
    let source = format!(
        "block\n  columns 1\n  A[\"First wide block\"]\n  space\n  B[\"Second wide block\"]\n{connections}"
    );
    let (model, mut layout, typography, meter) = placed(&source);
    let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
    assert_eq!(routes.len(), model.edges.len());
    let [upper, lower] = layout.shape_geometries.as_slice() else {
        panic!("expected two placed shapes");
    };
    let mut rails = [Vec::new(), Vec::new()];
    for (edge, route) in layout.edges.iter().zip(routes) {
        assert!(route.is_some(), "{} fell back to its grid path", edge.id);
        let first = edge.points.first().unwrap();
        let last = edge.points.last().unwrap();
        let (a, b) = if edge.from == upper.id {
            (first, last)
        } else {
            (last, first)
        };
        assert_eq!(a.y, shape_box(upper).y1, "{} left the facing side", edge.id);
        assert_eq!(b.y, shape_box(lower).y0, "{} left the facing side", edge.id);
        rails[0].push(a.x);
        rails[1].push(b.x);
    }
    for rails in rails {
        assert!(
            rails.windows(2).all(|pair| pair[1] - pair[0] >= 8.0),
            "expected distinct ports in the same order at both blocks: {rails:?}"
        );
    }
}

#[test]
fn reciprocal_routes_keep_distinct_facing_ports() {
    facing_ports("  A --> B\n  B --> A\n");
}

#[test]
fn t05_reciprocal_sibling_rails_do_not_cross_in_any_torture_theme() {
    let source = concat!(
        "---\nconfig: {layout: shoal, look: handDrawn}\n---\n",
        "block-beta\ncolumns 3\n",
        "A[\"Gateway\"] B[\"Router\"] C[\"Store\"]\n",
        "D[\"Worker 1\"] E[\"Worker 2\"] F[\"Audit\"]\n",
        "A -- \"route\" --> C\nA -- \"fanout\" --> F\nC -- \"retry\" --> A\n",
        "D -- \"sync\" --> F\nB -- \"check\" --> E\n",
    );
    for preset in [
        None,
        Some((BuiltinPreset::Studio, Appearance::Light)),
        Some((BuiltinPreset::Tokyo, Appearance::Dark)),
    ] {
        let theme = preset.map(|(preset, appearance)| {
            ThemeCompiler::new()
                .compile_preset(preset, Some(appearance))
                .unwrap()
        });
        let (model, mut layout, typography, meter) = placed_with_spacing(
            source,
            theme.as_ref().map(|theme| theme.family("block")),
            true,
        );
        let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
        let [forward, reverse] = [0, 2].map(|slot| routes[slot].as_ref().unwrap());
        let [forward, reverse] = [forward, reverse].map(|route| {
            let path = BezPath::from_svg(&route.path).unwrap();
            let mut lines = Vec::new();
            kurbo::flatten(path, 0.05, |element| match element {
                kurbo::PathEl::MoveTo(point) => lines.push(Line::new(point, point)),
                kurbo::PathEl::LineTo(point) => {
                    let tip = lines.last().unwrap().p1;
                    lines.push(Line::new(tip, point));
                }
                _ => unreachable!(),
            });
            lines
        });
        assert!(
            forward.iter().all(|&line| {
                reverse.iter().all(|&other| {
                    PathSeg::Line(line).intersect_line(other).iter().all(|hit| {
                        !(1e-6..1.0 - 1e-6).contains(&hit.segment_t)
                            || !(1e-6..1.0 - 1e-6).contains(&hit.line_t)
                    })
                })
            }),
            "{preset:?}: {:?} crosses {:?}",
            layout.edges[0].points,
            layout.edges[2].points,
        );
    }
}

#[test]
fn facing_circle_rows_fit_the_constrained_work_budget() {
    use std::fmt::Write as _;

    let mut source =
        String::from("---\nconfig: {layout: shoal, htmlLabels: false}\n---\nblock\ncolumns 3\n");
    for row in 0..180 {
        writeln!(source, "A{row}((\"Left\")) space B{row}((\"Right\"))").unwrap();
    }
    for row in 0..180 {
        writeln!(source, "A{row} --> B{row}").unwrap();
    }
    let (model, mut layout, typography, meter) = placed_with_spacing(&source, None, true);
    let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
    assert_eq!(routes.len(), 180);
    assert!(routes.iter().all(Option::is_some));
    assert!(
        meter.used() <= 125_000,
        "charged {} work units",
        meter.used()
    );
}

#[test]
fn tiny_zero_padding_terminal_capacity_keeps_repeat_routes_and_loop_markers() {
    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Light))
        .unwrap();
    let header = "---\nconfig: {layout: shoal, htmlLabels: false, block: {padding: 0}}\n---\n";
    let source = format!(
        "{header}block\ncolumns 3\nA((\" \")) X B\n{}",
        "A --> B\n".repeat(5)
    );
    let (model, mut layout, typography, meter) =
        placed_with_spacing(&source, Some(studio.family("block")), true);
    let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
    assert_eq!(routes.len(), 5);
    let body = shape_box(&layout.shape_geometries[1]);
    for route in routes.iter().map(|route| route.as_ref().unwrap()) {
        assert_shaft_clears_body(&route.path, body, 0.0);
        assert!(route.markers.1.width > 0.0);
    }

    let source = format!("{header}block\nA((\" \"))\nA <--> A\n");
    let (model, mut layout, typography, meter) =
        placed_with_spacing(&source, Some(studio.family("block")), true);
    let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
    let route = routes[0].as_ref().expect("a routed tiny self-loop");
    assert!(route.markers.0.width > 0.0 && route.markers.1.width > 0.0);
    assert_ne!(
        to_point(&route.marker_refs[0]),
        to_point(&route.marker_refs[1])
    );
}

#[test]
fn blocked_grid_fallback_never_escapes_the_child_ancestor_route_scope() {
    let source = concat!(
        "---\nconfig: {layout: shoal, htmlLabels: false, block: {padding: 0}}\n---\n",
        "block\nblock:G\ncolumns 3\nX A((\" \")) Y\nend\n",
        "A --- G\nA --- G\n",
    );
    let (model, mut layout, typography, meter) = placed_with_spacing(source, None, true);
    let routes = prepare(&model, &mut layout, &typography, &meter).unwrap_or_else(|error| {
        let boxes: Vec<_> = layout.shape_geometries.iter().map(shape_box).collect();
        panic!("{error} in {boxes:?}");
    });
    let frame = shape_box(&layout.shape_geometries[0]).inflate(1e-6, 1e-6);
    assert_eq!(routes.len(), 2);
    for (edge, route) in layout.edges.iter().zip(routes) {
        let route = route.expect("the outer-face grid fallback is invalid for this edge");
        assert!(
            edge.points
                .iter()
                .all(|point| frame.contains(to_point(point)))
        );
        assert_ne!(
            to_point(&route.marker_refs[0]),
            to_point(&route.marker_refs[1])
        );
    }
}

#[test]
fn bypass_clears_the_authored_stroke_of_the_middle_block() {
    let source = concat!(
        "---\nconfig: {layout: shoal, htmlLabels: false, block: {padding: 12}}\n---\n",
        "block\ncolumns 3\nA B C\nA ==> C\nstyle B stroke-width:12px\n",
    );
    let (model, mut layout, typography, meter) = placed_with_spacing(source, None, true);
    let middle = shape_box(&layout.shape_geometries[1]);
    let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
    let route = routes[0].as_ref().expect("a routed bypass");
    assert_shaft_clears_body(&route.path, middle, 9.99);
}

#[test]
fn duplicate_typed_node_and_edge_ids_do_not_disable_routing() {
    use merman_model::presentation::PresentationConfig;

    let (mut model, _, _, meter) = placed("block\ncolumns 4\nA B C D\nC --> D\nD --> C\n");
    model.blocks_flat[2].id = model.blocks_flat[1].id.clone();
    model.edges[1].id = model.edges[0].id.clone();
    let (mut layout, _, typography) = prepare_shoal_block_layout(
        &model,
        &PresentationConfig::default(),
        None,
        &DeterministicTextMeasurer::default(),
        &meter,
        Spacing::default().edge,
    )
    .unwrap();
    let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
    assert_eq!(layout.node_records, [1, 2, 3, 4]);
    assert_eq!(layout.edge_occurrences, [0, 1]);
    assert_ne!(layout.nodes[0].x, layout.nodes[1].x);
    assert!(routes.iter().all(Option::is_some));
}

#[test]
fn parallel_routes_keep_distinct_facing_ports() {
    facing_ports("  A --> B\n  A --> B\n  A --> B\n");
}

#[test]
fn top_face_fan_in_orders_equal_projections_outward() {
    let source = "block\n  columns 1\n  Far\n  space\n  Near\n  space\n  Hub[\"Wide target\"]\n  Far --> Hub\n  Near --> Hub\n";
    let (model, mut layout, typography, meter) = placed(source);
    let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
    assert!(routes.iter().all(Option::is_some));
    let top = shape_box(&layout.shape_geometries[2]).y0;
    let far = layout.edges[0].points.last().unwrap();
    let near = layout.edges[1].points.last().unwrap();
    assert_eq!([near.y, far.y], [top; 2]);
    assert!(far.x - near.x >= 8.0, "near {near:?}, far {far:?}");
}

#[test]
fn bottom_face_fanout_uses_the_outward_angle_for_peers_in_one_column() {
    let source = "block\n  columns 2\n  A[\"A wide source\"] space\n  space:2\n  space B\n  space:2\n  space C\n  A --> B\n  A --> C\n";
    let (model, mut layout, typography, meter) = placed(source);
    let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
    assert!(routes.iter().all(Option::is_some));
    let bottom = shape_box(&layout.shape_geometries[0]).y1;
    let near = &layout.edges[0].points[0];
    let far = &layout.edges[1].points[0];
    assert_eq!([near.y, far.y], [bottom; 2]);
    assert!(near.x - far.x >= 8.0, "near {near:?}, far {far:?}");
}

#[test]
fn crowded_parallel_routes_keep_spacing_on_retried_faces() {
    let source = format!(
        "block\n  columns 3\n  A space B\n{}",
        "  A --> B\n".repeat(5)
    );
    let (model, mut layout, typography, meter) = placed(&source);
    let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
    assert_eq!(routes.len(), 5);
    assert!(routes.iter().all(Option::is_some));
    let mut retried_face = false;
    for from in [true, false] {
        let bounds = shape_box(&layout.shape_geometries[usize::from(!from)]);
        let ports: Vec<_> = layout
            .edges
            .iter()
            .map(|edge| {
                to_point(if from {
                    &edge.points[0]
                } else {
                    edge.points.last().unwrap()
                })
            })
            .collect();
        let facing = if from { bounds.x1 } else { bounds.x0 };
        retried_face |= ports.iter().any(|port| port.x != facing);
        for (i, port) in ports.iter().enumerate() {
            assert!(
                ports[..i]
                    .iter()
                    .all(|other| (*port - *other).hypot() >= 8.0),
                "ports {ports:?}"
            );
        }
    }
    assert!(retried_face);
}

#[test]
fn blocked_label_moves_off_its_node_and_keeps_marker_clearance() {
    let source = "block\n  columns 5\n  space:2 C space:2\n  space:5\n  A space X space B\n  C --\"Blocked\"--x X\n  A --> B\n";
    let (model, mut layout, typography, meter) = placed(source);
    let body = layout
        .shape_geometries
        .iter()
        .find(|node| node.id == "X")
        .unwrap();
    let bounds = shape_box(body);
    let label = layout.edges[0].label.as_mut().unwrap();
    label.x = bounds.center().x;
    label.y = bounds.center().y;
    let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
    assert!(routes.iter().all(Option::is_some));
    let caption = label_box(layout.edges[0].label.as_ref().unwrap());
    assert!(!intersects(caption, bounds));
    let terminal = routes[0].as_ref().unwrap();
    let points = &layout.edges[0].points;
    let outward =
        (to_point(&points[points.len() - 2]) - to_point(points.last().unwrap())).normalize();
    let footprint = marker_bounds(
        BlockEdgeMarkerGeometry::for_edge(&model.edges[0], false, typography.edge_marker_theme())
            .unwrap(),
        to_point(&terminal.marker_refs[1]),
        outward,
    );
    assert!(!intersects(caption, footprint));
    assert!(layout.edges[1].points.windows(2).all(|leg| {
        !intersects(
            Rect::from_points(to_point(&leg[0]), to_point(&leg[1])),
            footprint,
        )
    }));
}

#[test]
fn restoring_failed_routes_evicts_conflicts_without_stale_markers() {
    let (_, layout, _, meter) = placed("block\n  A B\n  A --> B\n");
    let make_route = |occurrence, offset| {
        let ends = [0, 1].map(|index| {
            let mut shape = layout.shape_geometries[index].clone();
            shape.allocated.y += offset;
            Terminal::new(&shape, shape_box(&shape), Side::Top, None, 2.0, None, false).unwrap()
        });
        let anchors = ends.each_ref().map(|end| end.anchor);
        Request {
            placement: EdgePlacement {
                index: 0,
                occurrence,
                bodies: [0, 1],
                enclosing_slot: None,
                shared_enclosure: None,
                exterior_composites: [None; 2],
                marker_theme: BlockEdgeMarkerTheme::CLASSIC,
                stroke_width: 1.0,
            },
            ends,
            label: None,
        }
        .solve(
            [&anchors, &[]],
            &OperationLayoutWorkControl::new(Arc::clone(&meter)),
        )
        .unwrap()
    };
    let blocker = |route: &SolvedRequest, occurrence| {
        let point = knot_point(route.points[1]);
        Wall::marker(
            Rect::from_center_size(point, (4.0, 4.0)),
            occurrence,
            0,
            route.points[1],
        )
    };
    let mut work = OperationLayoutWorkControl::new(Arc::clone(&meter));
    for blocked in [false, true] {
        let middle = make_route(1, 50.0);
        let next = make_route(2, 100.0);
        let last = make_route(3, 150.0);
        let mut grid = [
            [Some(blocker(&middle, 0)), None],
            [Some(blocker(&next, 1)), None],
            [None; 2],
            [Some(blocker(&last, 3)), None],
        ]
        .map(|markers| fallback::GridEdge {
            markers,
            ..Default::default()
        });
        grid[1].blocked = blocked;
        let mut solved = vec![None, Some(middle), Some(next), Some(last)];
        fallback::restore(&mut solved, &grid, 2.0, &mut work).unwrap();
        assert_eq!(solved[1].is_some(), blocked);
        assert_eq!(solved[2].is_some(), blocked);
        assert!(solved[3].is_some());
    }
}

#[test]
fn block_grid_fallback_rejects_a_six_pixel_node_gap() {
    let (model, layout, typography, meter) =
        placed("---\nconfig: {block: {padding: 48}}\n---\nblock\ncolumns 1\nA\nB\nA --> B\n");
    let [a, .., b] = layout.edges[0].points.as_slice() else {
        panic!("grid edge missing")
    };
    assert_eq!(a.x, b.x);
    let (x, y) = (a.x, a.y.midpoint(b.y));
    let placement = EdgePlacement {
        occurrence: 0,
        index: 0,
        bodies: [0, 1],
        enclosing_slot: None,
        shared_enclosure: None,
        exterior_composites: [None; 2],
        marker_theme: typography.edge_marker_theme(),
        stroke_width: 1.0,
    };
    let mut work = OperationLayoutWorkControl::new(meter);
    for (half_gap, blocked) in [(3.0, true), (4.25, true), (8.0, false)] {
        let walls = [
            Rect::new(x - 40.0, y - 4.0, x - half_gap, y + 4.0),
            Rect::new(x + half_gap, y - 4.0, x + 40.0, y + 4.0),
        ]
        .map(|rect| Wall {
            rect,
            owner: ObstacleOwner::Node(2),
        });
        let index = WallSearch::build(&walls, &mut work).unwrap();
        let mut fallback = fallback::LazyGridEdges::new(
            &model,
            &layout,
            &[placement],
            &[false],
            &index,
            &[None],
            (None, RouteClearance::new(2.0, false)),
            &mut work,
        )
        .unwrap();
        assert_eq!(
            fallback.is_blocked(0, &mut work).unwrap(),
            blocked,
            "{half_gap}"
        );
    }
}

#[test]
fn off_center_circle_anchors_clear_the_inflated_bounding_box() {
    let shape = BlockShapeGeometry {
        id: "circle".into(),
        allocated: BlockAllocatedBounds {
            x: 40.0,
            y: 60.0,
            width: 80.0,
            height: 80.0,
        },
        boundary: BlockShapeBoundary::Circle {
            radius: 25.0,
            width_attribute: 50.0,
            height_attribute: 50.0,
        },
    };
    let margin = 2.0;
    let marker = BlockEdgeMarkerGeometry::from_kind(BaseEdgeMarkerKind::PointEnd).unwrap();
    let body = shape_box(&shape);
    let bounds = body.inflate(margin + route_paint::LEAD, margin + route_paint::LEAD);
    for (side, across) in [
        (Side::Top, 64.0),
        (Side::Right, 84.0),
        (Side::Bottom, 64.0),
        (Side::Left, 84.0),
    ] {
        let end = Terminal::new(&shape, body, side, None, margin, Some(across), false).unwrap();
        let anchor = knot_point(end.anchor);
        let expected = match side {
            Side::Top => Point::new(across, bounds.y0.next_down()),
            Side::Right => Point::new(bounds.x1.next_up(), across),
            Side::Bottom => Point::new(across, bounds.y1.next_up()),
            Side::Left => Point::new(bounds.x0.next_down(), across),
        };
        assert_eq!(
            anchor, expected,
            "{side:?} shares the centered anchor plane"
        );
        assert!(
            Terminal::new(
                &shape,
                body,
                side,
                Some(marker),
                margin,
                Some(across),
                false
            )
            .is_none()
        );
    }
}

#[test]
fn descendant_edges_stay_inside_their_shared_composite_when_an_interior_route_exists() {
    let source = "\
block-beta
  columns 1
  block:Core[\"Processing Core\"]
    columns 3
    A[\"Ingest\"] Mid[\"Router\"] B[\"Sink\"]
    C[\"Queue\"] D[\"Worker\"] E[\"Store\"]
  end
  A --> B
  A --> E
  C --> B
";
    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Light))
        .unwrap();
    let (model, mut layout, typography, _) =
        placed_with_spacing(source, Some(studio.family("block")), true);
    let meter = Arc::new(OperationWorkMeter::new(
        RenderResourcePolicy::unbounded_for_trusted_input(),
    ));
    let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
    assert!(routes.iter().all(Option::is_some));
    let core_shape = layout
        .shape_geometries
        .iter()
        .find(|shape| shape.id == "Core")
        .unwrap();
    let core_bounds = shape_box(core_shape);
    for edge in &layout.edges {
        for point in &edge.points {
            assert!(
                core_bounds.x0 <= point.x + 1e-6
                    && point.x <= core_bounds.x1 + 1e-6
                    && core_bounds.y0 <= point.y + 1e-6
                    && point.y <= core_bounds.y1 + 1e-6,
                "edge {} point ({}, {}) escaped enclosing composite Core {:?}",
                edge.id,
                point.x,
                point.y,
                core_bounds
            );
        }
    }
}

#[test]
fn narrow_channel_separates_collapsed_zero_gap_parallel_tracks() {
    let margin = 2.0;
    // Two 5-point routes with a short 24px bar collapsed at y = 0.0 inside a 15px channel.
    // The preferred 8px shift hits a wall, while a 2px shift leaves the hard clearance.
    let mut tight = [
        separation_route(
            0,
            &[
                (-10.0, -3.5),
                (0.0, -3.5),
                (0.0, 0.0),
                (24.0, 0.0),
                (24.0, 3.5),
            ],
            [Side::Right, Side::Top],
        ),
        separation_route(1, &[(0.0, 0.0), (24.0, 0.0)], [Side::Right, Side::Left]),
    ];
    let walls = [
        Wall {
            rect: Rect::new(-5.0, -11.0, 30.0, -7.5),
            owner: ObstacleOwner::Node(10),
        },
        Wall {
            rect: Rect::new(-5.0, 7.5, 30.0, 11.0),
            owner: ObstacleOwner::Node(11),
        },
    ];
    let (_, _, _, meter) = placed("block\nA\n");
    let mut work = OperationLayoutWorkControl::new(Arc::clone(&meter));
    separation::separate(
        &mut tight,
        &walls,
        (&[], &[]),
        (
            RouteStyle::Rounded(10.0),
            RouteClearance::new(margin, false),
            0.0,
        ),
        &mut work,
    )
    .unwrap();
    let moved_y = tight[0].as_ref().unwrap().points[2].y;
    assert!(
        moved_y.abs() >= margin,
        "collapsed narrow-channel track should separate by at least margin ({margin}): y={moved_y}"
    );

    // Coincident gap=0.0 tracks that share an endpoint also separate cleanly.
    let mut shared_end = [
        separation_route(
            0,
            &[
                (-20.0, -25.0),
                (0.0, -25.0),
                (0.0, 0.0),
                (40.0, 0.0),
                (40.0, 25.0),
                (60.0, 25.0),
            ],
            [Side::Right, Side::Left],
        ),
        separation_route(1, &[(5.0, 0.0), (35.0, 0.0)], [Side::Right, Side::Left]),
    ];
    shared_end[1].as_mut().unwrap().request.placement.bodies[0] = 0;
    let mut work = OperationLayoutWorkControl::new(meter);
    separation::separate(
        &mut shared_end,
        &[],
        (&[], &[]),
        (
            RouteStyle::Rounded(10.0),
            RouteClearance::new(margin, false),
            0.0,
        ),
        &mut work,
    )
    .unwrap();
    assert!(
        shared_end[0].as_ref().unwrap().points[2].y.abs() >= minimum_pitch(margin),
        "coincident track sharing an endpoint should move off y=0"
    );
}

#[test]
fn p10_block_orthogonal_work_stays_within_budget() {
    let source = include_str!(
        "../../../../../fixtures/_verification/shoal-stress/mmd/P10_block_6x6_24e.mmd"
    );
    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Light))
        .unwrap();
    let (model, mut layout, typography, meter) =
        placed_with_spacing(source, Some(studio.family("block")), true);
    let placement_work = meter.used();
    let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
    assert_eq!(routes.len(), 26);
    assert!(routes.iter().all(Option::is_some));
    assert!(
        meter.used() - placement_work <= 120_000,
        "P10 orthogonal work budget regressed: placement={placement_work}, total={}",
        meter.used()
    );
    let bounds = stress_ink_bounds(&layout, &routes);
    let bends = layout
        .edges
        .iter()
        .map(|edge| route_bends(&edge.points))
        .sum::<usize>();
    let shafts: Vec<_> = routes
        .iter()
        .flatten()
        .map(|route| BezPath::from_svg(&route.path).unwrap())
        .collect();
    let length: f64 = shafts
        .iter()
        .flat_map(BezPath::segments)
        .map(|seg| seg.arclen(0.01))
        .sum();
    assert!(bounds.height() < 650.0, "P10 height {}", bounds.height());
    assert!(bends < 105, "P10 logical turns {bends}");
    assert!(length < 9_000.0, "P10 shaft length {length}");
    let crossings = proper_crossings(&layout);
    assert!(crossings < 60, "P10 interior crossings {crossings}");
}

#[test]
fn s91_rough_nested_routes_use_separate_interior_tracks() {
    let source = include_str!(
        "../../../../../fixtures/_verification/shoal-stress/mmd/S91_block_composite_nested_3deep_labeled.mmd"
    );
    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Light))
        .unwrap();
    let (model, mut layout, typography, meter) =
        placed_with_spacing(source, Some(studio.family("block")), true);
    let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
    assert!(routes.iter().all(Option::is_some));
    let [first, second] = ["1-A-E", "1-B-C"].map(|id| {
        &layout
            .edges
            .iter()
            .find(|edge| edge.id == id)
            .unwrap()
            .points
    });
    for a in first.windows(2) {
        for b in second.windows(2) {
            let a = Rect::from_points(to_point(&a[0]), to_point(&a[1]));
            let b = Rect::from_points(to_point(&b[0]), to_point(&b[1]));
            let horizontal_overlap = a.x1.min(b.x1) - a.x0.max(b.x0);
            let vertical_overlap = a.y1.min(b.y1) - a.y0.max(b.y0);
            let distance = if a.width() == 0.0 && b.width() == 0.0 && vertical_overlap >= 12.0 {
                (a.x0 - b.x0).abs()
            } else if a.height() == 0.0 && b.height() == 0.0 && horizontal_overlap >= 12.0 {
                (a.y0 - b.y0).abs()
            } else {
                continue;
            };
            assert!(distance >= 6.0, "{a:?} and {b:?} crowd one track");
        }
    }
}

#[test]
fn s108_keeps_multiline_captions_in_a_compact_zero_padding_grid() {
    let source = include_str!(
        "../../../../../fixtures/_verification/shoal-stress/mmd/S108_block_pad0_4col_parallel_2line.mmd"
    );
    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Light))
        .unwrap();
    let (model, mut layout, typography, meter) =
        placed_with_spacing(source, Some(studio.family("block")), true);
    assert_eq!(typography.padding(), 0.0);
    let original_sizes: Vec<_> = layout
        .edges
        .iter()
        .map(|edge| {
            let label = edge.label.as_ref().unwrap();
            (label.width, label.height)
        })
        .collect();
    let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
    assert_eq!(routes.len(), 8);
    for (edge, expected) in layout.edges.iter().zip(original_sizes) {
        let label = edge.label.as_ref().unwrap();
        assert_eq!((label.width, label.height), expected);
    }
    let ink = stress_ink_bounds(&layout, &routes);
    let [row_one, row_two] = ["ABCD", "EFGH"].map(|ids| {
        layout
            .shape_geometries
            .iter()
            .filter(|shape| ids.contains(shape.id.as_str()))
            .map(shape_box)
            .reduce(|a, b| a.union(b))
            .unwrap()
    });
    let gap = row_two.y0 - row_one.y1;
    assert!((70.0..=105.0).contains(&gap), "S108 row gap {gap}");
    assert!(
        ink.height() <= 245.0,
        "S108 height before canvas padding {}",
        ink.height()
    );
    assert!(proper_crossings(&layout) <= 2);
}

fn stress_ink_bounds(layout: &BlockDiagramLayout, routes: &[Option<BlockOrthogonalRoute>]) -> Rect {
    let bodies: Vec<_> = layout
        .shape_geometries
        .iter()
        .filter(|shape| !is_composite(shape))
        .map(|shape| (shape.id.as_str(), shape_box(shape)))
        .collect();
    let mut extent = bodies
        .iter()
        .map(|&(_, bounds)| bounds)
        .reduce(|a, b| a.union(b))
        .unwrap();
    let mut captions = Vec::new();
    for (edge, route) in layout.edges.iter().zip(routes) {
        let path = BezPath::from_svg(&route.as_ref().expect("every shaft is routed").path).unwrap();
        extent = extent.union(path.bounding_box());
        for &(id, bounds) in &bodies {
            if edge.from == id || edge.to == id {
                continue;
            }
            let inside = bounds.inflate(-0.1, -0.1);
            assert!(
                !path.segments().any(|seg| inside.contains(seg.start())
                    || inside.path_segments(0.0).any(|side| {
                        !seg.intersect_line(Line::new(side.start(), side.end()))
                            .is_empty()
                    })),
                "{} enters block {id}",
                edge.id
            );
        }
        if let Some(label) = &edge.label {
            let caption = label_box(label);
            assert!(
                bodies
                    .iter()
                    .all(|&(_, bounds)| !intersects(bounds, caption)),
                "{} caption overlaps a block",
                edge.id
            );
            assert!(
                captions.iter().all(|&other| !intersects(other, caption)),
                "{} caption overlaps another caption",
                edge.id
            );
            captions.push(caption);
            extent = extent.union(caption);
        }
    }
    extent
}

fn route_bends(points: &[LayoutPoint]) -> usize {
    points
        .windows(3)
        .filter(|pair| {
            let [a, b, c] = [0, 1, 2].map(|i| to_point(&pair[i]));
            ((b - a).cross(c - b)).abs() > 1e-4
        })
        .count()
}

fn proper_crossings(layout: &BlockDiagramLayout) -> usize {
    let runs: Vec<Vec<_>> = layout
        .edges
        .iter()
        .map(|edge| {
            let mut points: Vec<Point> = Vec::new();
            for p in &edge.points {
                let p = to_point(p);
                if points.last().is_some_and(|last| (*last - p).hypot() < 1e-6) {
                    continue;
                }
                if let [.., a, b] = points.as_slice()
                    && (*b - *a).cross(p - *b).abs() < 1e-6
                    && (*b - *a).dot(p - *b) > 0.0
                {
                    points.pop();
                }
                points.push(p);
            }
            points
                .windows(2)
                .map(|leg| Line::new(leg[0], leg[1]))
                .collect()
        })
        .collect();
    let mut crossings = 0;
    for (i, first) in runs.iter().enumerate() {
        for second in &runs[..i] {
            for &a in first {
                for &b in second {
                    crossings +=
                        usize::from(PathSeg::Line(a).intersect_line(b).iter().any(|hit| {
                            (1e-6..1.0 - 1e-6).contains(&hit.segment_t)
                                && (1e-6..1.0 - 1e-6).contains(&hit.line_t)
                        }));
                }
            }
        }
    }
    crossings
}

#[test]
#[cfg(feature = "parity-svg")]
fn congested_three_column_parallel_edges_keep_all_captions_clear_of_middle_node() {
    use crate::{environment::RenderEnvironment, svg::SvgRenderOptions};

    for edge_labels in [
        &["a", "b", "c", "d", "e"][..],
        &["a", "b", "c", "d", "e", "f"][..],
    ] {
        let mut source = String::from(
            "\
---
config:
  layout: shoal
  block:
    padding: 0
---
block-beta
  columns 3
  A X B
",
        );
        for label in edge_labels {
            source.push_str(&format!("  A -- \"{label}\" --> B\n"));
        }
        // A fixed grid can have the same collapsed seams, provided the authored
        // face spans already have room for the incoming markers.
        let fixed = source.replace(
            "  A X B\n",
            "  A[\"Starting block\"] X B[\"Finishing block\"]\n",
        );
        for (source, elastic) in [(source.as_str(), true), (fixed.as_str(), false)] {
            let (model, mut layout, typography, meter) = placed_with_spacing(source, None, elastic);
            let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
            assert_eq!(routes.len(), edge_labels.len());
            assert_eq!(layout.edges.len(), edge_labels.len());
            let node_boxes: Vec<(&str, Rect)> = layout
                .shape_geometries
                .iter()
                .map(|shape| (shape.id.as_str(), shape_box(shape)))
                .collect();
            let middle = node_boxes.iter().find(|&&(id, _)| id == "X").unwrap().1;
            let mut caption_boxes = Vec::new();
            let mut painted_routes = HashSet::default();
            for (index, edge) in layout.edges.iter().enumerate() {
                let route = routes[index].as_ref().expect("each edge needs a detour");
                assert!(
                    painted_routes.insert(route.path.as_str()),
                    "duplicate shaft"
                );
                let clearance = 4.0;
                assert_shaft_clears_body(&route.path, middle, clearance);
                let label = edge.label.as_ref().expect("every edge keeps its label");
                let caption = label_box(label);
                for &(node_id, body) in &node_boxes {
                    assert!(
                        !intersects(caption, body),
                        "edges={} elastic={elastic} edge {index} ({}, routed={}) caption {caption:?} overlaps node {node_id} {body:?}",
                        edge_labels.len(),
                        edge.id,
                        routes[index].is_some(),
                    );
                }
                for (prev_idx, &prev) in caption_boxes.iter().enumerate() {
                    assert!(
                        !intersects(caption, prev),
                        "edges={} elastic={elastic} edge {index} caption {caption:?} overlaps edge {prev_idx} caption {prev:?}",
                        edge_labels.len()
                    );
                }
                caption_boxes.push(caption);
            }

            // Verify end-to-end SVG emission preserves every semantic edge and paints every
            // caption at its obstacle-free coordinates.
            if elastic && edge_labels.len() == 5 {
                let presentation = MermaidEngine::new()
                    .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
                    .unwrap()
                    .unwrap()
                    .into_presentation();
                let session = RenderEnvironment::deterministic().begin_session().unwrap();
                let artifact = crate::family::prepare(
                    &presentation,
                    &crate::LayoutOptions::default(),
                    session,
                )
                .unwrap();
                let rendered = artifact
                    .render_svg(
                        &SvgRenderOptions {
                            diagram_id: Some("congested-axb".into()),
                            ..Default::default()
                        },
                        &Default::default(),
                    )
                    .unwrap();
                let svg = rendered.svg();
                assert_eq!(svg.matches(r#"<g class="edgeLabel""#).count(), 5);
                let document = roxmltree::Document::parse(svg).unwrap();
                let shafts: Vec<_> = document
                    .descendants()
                    .filter(|node| {
                        node.has_tag_name("path") && node.attribute("data-edge") == Some("true")
                    })
                    .collect();
                assert_eq!(shafts.len(), 5);
                for shaft in shafts {
                    assert_shaft_clears_body(shaft.attribute("d").unwrap(), middle, 4.0);
                }
                for label in layout.edges.iter().map(|edge| edge.label.as_ref().unwrap()) {
                    let translate = format!(
                        r#"<g class="edgeLabel" transform="translate({}, {})">"#,
                        canonical_number(label.x),
                        canonical_number(label.y)
                    );
                    assert!(
                        svg.contains(&translate),
                        "missing displaced caption transform {translate} in rendered SVG"
                    );
                    assert!(!intersects(label_box(label), middle));
                }
            }
        }
    }
}

#[test]
fn parallel_thick_strokes_keep_positive_ink_clearance() {
    let margin = 2.0;
    let (_, _, _, meter) = placed("block\nA\n");

    // Case 1: 3px + 3px strokes initially 2px apart (1px ink overlap) must separate to >= 4px.
    for (initial_y, other_y) in [(0.0, 2.0), (0.0, 0.0)] {
        let mut solved = [
            separation_route_with_stroke(
                0,
                &[
                    (-10.0, -7.0),
                    (0.0, -7.0),
                    (0.0, initial_y),
                    (24.0, initial_y),
                    (24.0, 7.0),
                ],
                [Side::Right, Side::Top],
                3.0,
            ),
            separation_route_with_stroke(
                1,
                &[(0.0, other_y), (24.0, other_y)],
                [Side::Right, Side::Left],
                3.0,
            ),
        ];
        let walls = [
            Wall {
                rect: Rect::new(5.0, -14.0, 19.0, -8.5),
                owner: ObstacleOwner::Node(10),
            },
            Wall {
                rect: Rect::new(5.0, 8.5, 19.0, 14.0),
                owner: ObstacleOwner::Node(11),
            },
        ];
        let mut work = OperationLayoutWorkControl::new(Arc::clone(&meter));
        separation::separate(
            &mut solved,
            &walls,
            (&[], &[]),
            (
                RouteStyle::Rounded(10.0),
                RouteClearance::new(margin, false),
                0.0,
            ),
            &mut work,
        )
        .unwrap();
        let moved_y = solved[0].as_ref().unwrap().points[2].y;
        let centerline_dist = (moved_y - other_y).abs();
        let min_required = 1.5 + 1.5 + separation::MIN_INK_GAP;
        assert!(
            centerline_dist >= min_required,
            "3px+3px (initial={initial_y}, other={other_y}) centerline_dist={centerline_dist} < {min_required} (moved_y={moved_y})"
        );
        assert!(
            centerline_dist - 3.0 > 0.0,
            "3px+3px strokes must have positive ink gap"
        );
    }

    // Case 2: 3px + 1px strokes initially 2px apart (0px ink gap) or coincident must separate to >= 3px.
    for (initial_y, other_y) in [(0.0, 2.0), (0.0, 0.0)] {
        let mut solved = [
            separation_route_with_stroke(
                0,
                &[
                    (-10.0, -7.0),
                    (0.0, -7.0),
                    (0.0, initial_y),
                    (24.0, initial_y),
                    (24.0, 7.0),
                ],
                [Side::Right, Side::Top],
                3.0,
            ),
            separation_route_with_stroke(
                1,
                &[(0.0, other_y), (24.0, other_y)],
                [Side::Right, Side::Left],
                1.0,
            ),
        ];
        let walls = [
            Wall {
                rect: Rect::new(5.0, -14.0, 19.0, -8.5),
                owner: ObstacleOwner::Node(10),
            },
            Wall {
                rect: Rect::new(5.0, 8.5, 19.0, 14.0),
                owner: ObstacleOwner::Node(11),
            },
        ];
        let mut work = OperationLayoutWorkControl::new(Arc::clone(&meter));
        separation::separate(
            &mut solved,
            &walls,
            (&[], &[]),
            (
                RouteStyle::Rounded(10.0),
                RouteClearance::new(margin, false),
                0.0,
            ),
            &mut work,
        )
        .unwrap();
        let moved_y = solved[0].as_ref().unwrap().points[2].y;
        let centerline_dist = (moved_y - other_y).abs();
        let min_required = 1.5 + 0.5 + separation::MIN_INK_GAP;
        assert!(
            centerline_dist >= min_required,
            "3px+1px (initial={initial_y}, other={other_y}) centerline_dist={centerline_dist} < {min_required} (moved_y={moved_y})"
        );
        assert!(
            centerline_dist - 2.0 > 0.0,
            "3px+1px strokes must have positive ink gap"
        );
    }

    // Case 3: A 2px shift for 3px+3px strokes must not be accepted when walls block the >= 4px track.
    let mut cramped_thick = [
        separation_route_with_stroke(
            0,
            &[
                (-10.0, -3.5),
                (0.0, -3.5),
                (0.0, 0.0),
                (24.0, 0.0),
                (24.0, 3.5),
            ],
            [Side::Right, Side::Top],
            3.0,
        ),
        separation_route_with_stroke(
            1,
            &[(0.0, 0.0), (24.0, 0.0)],
            [Side::Right, Side::Left],
            3.0,
        ),
    ];
    let cramped_walls = [
        Wall {
            rect: Rect::new(5.0, -11.0, 19.0, -5.5),
            owner: ObstacleOwner::Node(10),
        },
        Wall {
            rect: Rect::new(5.0, 5.5, 19.0, 11.0),
            owner: ObstacleOwner::Node(11),
        },
    ];
    let mut work = OperationLayoutWorkControl::new(meter);
    separation::separate(
        &mut cramped_thick,
        &cramped_walls,
        (&[], &[]),
        (
            RouteStyle::Rounded(10.0),
            RouteClearance::new(margin, false),
            0.0,
        ),
        &mut work,
    )
    .unwrap();
    let shifted_y = cramped_thick[0].as_ref().unwrap().points[2].y;
    assert!(
        shifted_y == 0.0 || shifted_y.abs() >= 4.0,
        "must not accept an ink-overlapping 2px shift for 3px+3px strokes: y={shifted_y}"
    );

    // Verify per-edge stroke width resolution matches rendered classic and native stroke widths.
    let classic_source = "block-beta\n  columns 2\n  A B\n  A --> B\n  A ==> B\n";
    let (classic_model, _, classic_typography, _) = placed(classic_source);
    assert_eq!(
        edge_stroke_width(&classic_model.edges[0], &classic_typography),
        1.0
    );
    assert_eq!(
        edge_stroke_width(&classic_model.edges[1], &classic_typography),
        3.5
    );
    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Light))
        .unwrap();
    let (studio_model, _, studio_typography, _) =
        placed_with_theme(classic_source, Some(studio.family("block")));
    let base_width = studio_typography.native().unwrap().form.connector_width;
    assert_eq!(
        edge_stroke_width(&studio_model.edges[0], &studio_typography),
        canonicalize_number(base_width)
    );
    assert_eq!(
        edge_stroke_width(&studio_model.edges[1], &studio_typography),
        canonicalize_number(base_width * 2.0)
    );
}

#[test]
fn composite_ancestry_shared_enclosure_is_metered_and_fast_for_top_level_blocks() {
    use merman_model::families::block::{BlockDiagramModel, BlockNode};

    // Build a 20-level composite chain with two sibling branches at level 10 plus two top-level nodes.
    let depth = 20usize;
    let mut blocks_flat = Vec::new();
    blocks_flat.push(BlockNode {
        id: "root".into(),
        block_type: "composite".into(),
        children: vec![1, 2, 3],
        ..Default::default()
    });
    // index 1: TopA, index 2: TopB (outside any composite)
    blocks_flat.push(BlockNode {
        id: "TopA".into(),
        block_type: "square".into(),
        ..Default::default()
    });
    blocks_flat.push(BlockNode {
        id: "TopB".into(),
        block_type: "square".into(),
        ..Default::default()
    });
    // index 3..3+depth: C0 -> C1 -> ... -> C19
    let chain_start = blocks_flat.len();
    for level in 0..depth {
        let mut children = Vec::new();
        if level + 1 < depth {
            children.push(chain_start + level + 1);
        }
        blocks_flat.push(BlockNode {
            id: format!("C{level}"),
            block_type: "composite".into(),
            children,
            ..Default::default()
        });
    }
    // Attach DeepL under C19, and a side branch S0..S4 -> DeepR under C10.
    let deep_l = blocks_flat.len();
    blocks_flat.push(BlockNode {
        id: "DeepL".into(),
        block_type: "square".into(),
        ..Default::default()
    });
    blocks_flat[chain_start + depth - 1].children.push(deep_l);

    let side_start = blocks_flat.len();
    for step in 0..5 {
        let mut children = Vec::new();
        if step + 1 < 5 {
            children.push(side_start + step + 1);
        }
        blocks_flat.push(BlockNode {
            id: format!("S{step}"),
            block_type: "composite".into(),
            children,
            ..Default::default()
        });
    }
    let deep_r = blocks_flat.len();
    blocks_flat.push(BlockNode {
        id: "DeepR".into(),
        block_type: "square".into(),
        ..Default::default()
    });
    blocks_flat[side_start + 4].children.push(deep_r);
    blocks_flat[chain_start + 10].children.push(side_start);

    let model = BlockDiagramRenderModel::from_parts(
        BlockDiagramModel {
            blocks_flat,
            edges: Vec::new(),
            warning_facts: Vec::new(),
            class_defs: Default::default(),
            root: Some(0),
        },
        Default::default(),
        Default::default(),
    );
    let mut bodies = HashMap::default();
    let mut composite_flags = Vec::new();
    for block in model.blocks_flat.iter().skip(1) {
        let body = u32::try_from(composite_flags.len()).unwrap();
        bodies.insert(block.id.as_str(), body);
        composite_flags.push(block.block_type == "composite");
    }
    let is_composite_body = |body: u32| composite_flags[body as usize];

    let unbounded = Arc::new(OperationWorkMeter::new(
        RenderResourcePolicy::unbounded_for_trusted_input(),
    ));
    let mut work = OperationLayoutWorkControl::new(Arc::clone(&unbounded));
    let record_bodies: Vec<_> = model
        .blocks_flat
        .iter()
        .map(|block| bodies.get(block.id.as_str()).copied())
        .collect();
    let ancestry =
        containment::ancestry(&model, &record_bodies, composite_flags.len(), &mut work).unwrap();
    work.flush_adapter().unwrap();

    let top_a = bodies["TopA"];
    let top_b = bodies["TopB"];
    let c0 = bodies["C0"];
    let c9 = bodies["C9"];
    let c10 = bodies["C10"];
    let deep_l_body = bodies["DeepL"];
    let deep_r_body = bodies["DeepR"];

    // Verify exact LCA and enclosing_slot semantics.
    assert_eq!(ancestry.enclosing_slot([c10, deep_l_body]), Some(0));
    assert_eq!(ancestry.enclosing_slot([deep_r_body, c10]), Some(1));
    assert_eq!(ancestry.enclosing_slot([deep_l_body, deep_r_body]), None);
    assert_eq!(
        ancestry
            .shared_enclosure([deep_l_body, deep_r_body], is_composite_body, &mut work)
            .unwrap(),
        Some(c10)
    );
    // Strict enclosure of ancestor + descendant returns the ancestor's parent composite.
    assert_eq!(
        ancestry
            .shared_enclosure([c10, deep_l_body], is_composite_body, &mut work)
            .unwrap(),
        Some(c9)
    );
    // Top-level composite + its descendant has no strictly enclosing composite.
    assert_eq!(
        ancestry
            .shared_enclosure([c0, deep_l_body], is_composite_body, &mut work)
            .unwrap(),
        None
    );

    // O(1) fast path: top-level blocks outside any composite do zero parent-walk work.
    work.flush_adapter().unwrap();
    let before_top_level = unbounded.used();
    for pair in [[top_a, top_b], [top_a, deep_l_body], [deep_r_body, top_b]] {
        assert_eq!(
            ancestry
                .shared_enclosure(pair, is_composite_body, &mut work)
                .unwrap(),
            None
        );
    }
    work.flush_adapter().unwrap();
    assert_eq!(
        unbounded.used(),
        before_top_level,
        "top-level endpoints must exit shared_enclosure in O(1) with zero parent-walk work"
    );

    // Tight WorkControl ceiling interrupts deep composite LCA queries cleanly.
    let tight_policy = RenderResourcePolicy::constrained()
        .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 4)
        .unwrap();
    let tight_meter = Arc::new(OperationWorkMeter::new(tight_policy));
    let mut tight_work = OperationLayoutWorkControl::new(tight_meter);
    let error = ancestry
        .shared_enclosure(
            [deep_l_body, deep_r_body],
            is_composite_body,
            &mut tight_work,
        )
        .unwrap_err();
    assert!(
        matches!(
            error,
            crate::Error::ResourceLimitExceeded(ref limit)
                if limit.limit == "max_layout_work_units"
        ),
        "expected layout work budget interruption on deep LCA walk, got {error:?}"
    );
}

#[test]
#[cfg(feature = "parity-svg")]
fn classic_parallel_thick_edges_across_middle_block_have_positive_ink_clearance() {
    use crate::{environment::RenderEnvironment, svg::SvgRenderOptions};

    let source = "\
---
config:
  layout: shoal
  block:
    padding: 16
---
block-beta
  columns 3
  A X B
  A ==> B
  A ==> B
  A ==> B
  A ==> B
";
    let presentation = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let artifact =
        crate::family::prepare(&presentation, &crate::LayoutOptions::default(), session).unwrap();
    let rendered = artifact
        .render_svg(
            &SvgRenderOptions {
                diagram_id: Some("thick-axb".into()),
                ..Default::default()
            },
            &Default::default(),
        )
        .unwrap();
    let svg = rendered.svg();
    let doc = roxmltree::Document::parse(svg).unwrap();
    let edge_paths: Vec<(String, String)> = doc
        .descendants()
        .filter(|node| node.has_tag_name("path") && node.attribute("data-edge") == Some("true"))
        .map(|node| {
            (
                node.attribute("id").unwrap_or("").to_string(),
                node.attribute("d").unwrap_or("").to_string(),
            )
        })
        .collect();
    assert_eq!(edge_paths.len(), 4, "expected 4 thick edges in emitted SVG");

    #[derive(Debug, Clone, Copy)]
    struct AxisSeg {
        axis: Axis,
        fixed: f64,
        lo: f64,
        hi: f64,
    }

    let mut per_edge: Vec<Vec<AxisSeg>> = Vec::with_capacity(edge_paths.len());
    for (id, d) in &edge_paths {
        let bez = BezPath::from_svg(d)
            .unwrap_or_else(|err| panic!("failed to parse SVG path for {id}: {d}: {err}"));
        let segs = bez
            .segments()
            .filter_map(|seg| match seg {
                PathSeg::Line(line) => {
                    let dx = (line.p0.x - line.p1.x).abs();
                    let dy = (line.p0.y - line.p1.y).abs();
                    if dx <= 1e-6 && dy > 1e-6 {
                        Some(AxisSeg {
                            axis: Axis::Vertical,
                            fixed: line.p0.x.midpoint(line.p1.x),
                            lo: line.p0.y.min(line.p1.y),
                            hi: line.p0.y.max(line.p1.y),
                        })
                    } else if dy <= 1e-6 && dx > 1e-6 {
                        Some(AxisSeg {
                            axis: Axis::Horizontal,
                            fixed: line.p0.y.midpoint(line.p1.y),
                            lo: line.p0.x.min(line.p1.x),
                            hi: line.p0.x.max(line.p1.x),
                        })
                    } else {
                        None
                    }
                }
                _ => None,
            })
            .collect();
        per_edge.push(segs);
    }

    let min_clearance = separation::pair_min_clearance(3.5, 3.5, 2.0);
    assert_eq!(min_clearance, 4.5);

    let mut violations = Vec::new();
    for i in 0..per_edge.len() {
        for j in (i + 1)..per_edge.len() {
            for &a in &per_edge[i] {
                for &b in &per_edge[j] {
                    if a.axis != b.axis {
                        continue;
                    }
                    let overlap = a.hi.min(b.hi) - a.lo.max(b.lo);
                    let gap = (a.fixed - b.fixed).abs();
                    if overlap >= 4.0 && gap < min_clearance - 1e-6 {
                        violations.push(format!(
                            "edges ({}, {}) {:?}: a=({:.3}, {:.3}..{:.3}) vs b=({:.3}, {:.3}..{:.3}) overlap={:.3} gap={:.3} < {:.3}",
                            edge_paths[i].0,
                            edge_paths[j].0,
                            a.axis,
                            a.fixed,
                            a.lo,
                            a.hi,
                            b.fixed,
                            b.lo,
                            b.hi,
                            overlap,
                            gap,
                            min_clearance
                        ));
                    }
                }
            }
        }
    }
    assert!(
        violations.is_empty(),
        "parallel thick-stroke clearance violations:\n{}\npaths:\n{:#?}",
        violations.join("\n"),
        edge_paths
    );

    // Also verify 6 parallel thick edges (overflowing both A.Right and B.Left corridors) and a
    // 2-row grid where a block below X forces both thick bypasses above X through post-separation
    // alternate-face rescue.
    for (name, diagram, expected_edges) in [
        (
            "thick-axb-6",
            "\
---
config:
  layout: shoal
  block:
    padding: 16
---
block-beta
  columns 3
  A X B
  A ==> B
  A ==> B
  A ==> B
  A ==> B
  A ==> B
  A ==> B
",
            6usize,
        ),
        (
            "thick-axb-boxed-bottom",
            "\
---
config:
  layout: shoal
  block:
    padding: 16
---
block-beta
  columns 3
  A X B
  C D E
  A ==> B
  A ==> B
",
            2usize,
        ),
    ] {
        let presentation = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(diagram, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let artifact =
            crate::family::prepare(&presentation, &crate::LayoutOptions::default(), session)
                .unwrap();
        let rendered = artifact
            .render_svg(
                &SvgRenderOptions {
                    diagram_id: Some(name.into()),
                    ..Default::default()
                },
                &Default::default(),
            )
            .unwrap();
        let doc = roxmltree::Document::parse(rendered.svg()).unwrap();
        let paths: Vec<(String, String)> = doc
            .descendants()
            .filter(|node| node.has_tag_name("path") && node.attribute("data-edge") == Some("true"))
            .map(|node| {
                (
                    node.attribute("id").unwrap_or("").to_string(),
                    node.attribute("d").unwrap_or("").to_string(),
                )
            })
            .collect();
        assert_eq!(
            paths.len(),
            expected_edges,
            "{name}: expected {expected_edges} edges"
        );
        let segs_per_edge: Vec<Vec<AxisSeg>> = paths
            .iter()
            .map(|(id, d)| {
                BezPath::from_svg(d)
                    .unwrap_or_else(|err| panic!("{name}: failed to parse {id}: {d}: {err}"))
                    .segments()
                    .filter_map(|seg| match seg {
                        PathSeg::Line(line) => {
                            let dx = (line.p0.x - line.p1.x).abs();
                            let dy = (line.p0.y - line.p1.y).abs();
                            if dx <= 1e-6 && dy > 1e-6 {
                                Some(AxisSeg {
                                    axis: Axis::Vertical,
                                    fixed: line.p0.x.midpoint(line.p1.x),
                                    lo: line.p0.y.min(line.p1.y),
                                    hi: line.p0.y.max(line.p1.y),
                                })
                            } else if dy <= 1e-6 && dx > 1e-6 {
                                Some(AxisSeg {
                                    axis: Axis::Horizontal,
                                    fixed: line.p0.y.midpoint(line.p1.y),
                                    lo: line.p0.x.min(line.p1.x),
                                    hi: line.p0.x.max(line.p1.x),
                                })
                            } else {
                                None
                            }
                        }
                        _ => None,
                    })
                    .collect()
            })
            .collect();
        for i in 0..segs_per_edge.len() {
            for j in (i + 1)..segs_per_edge.len() {
                for &a in &segs_per_edge[i] {
                    for &b in &segs_per_edge[j] {
                        if a.axis != b.axis {
                            continue;
                        }
                        let overlap = a.hi.min(b.hi) - a.lo.max(b.lo);
                        let gap = (a.fixed - b.fixed).abs();
                        assert!(
                            overlap < 4.0 || gap >= min_clearance - 1e-6,
                            "{name}: edges ({}, {}) {:?} overlap={overlap:.3} gap={gap:.3} < {min_clearance:.3}\npaths:\n{paths:#?}",
                            paths[i].0,
                            paths[j].0,
                            a.axis
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn separation_shifts_thick_stroke_away_from_margin_wall_and_into_tight_clear_slot() {
    let margin = 2.0;
    let (_, _, _, meter) = placed("block\nA\n");

    // 1) A 3.5px stroke (wall_pad = 2.25 > margin = 2.0) starting 2.0px from a wall must still be
    //    able to shift AWAY from that wall to separate from a coincident thick peer.
    let mut away_from_wall = [
        separation_route_with_stroke(
            0,
            &[
                (-10.0, -7.0),
                (0.0, -7.0),
                (0.0, 0.0),
                (24.0, 0.0),
                (24.0, 7.0),
            ],
            [Side::Right, Side::Top],
            3.5,
        ),
        separation_route_with_stroke(
            1,
            &[(0.0, 0.0), (24.0, 0.0)],
            [Side::Right, Side::Left],
            3.5,
        ),
    ];
    let wall_at_margin = [Wall {
        rect: Rect::new(5.0, 2.0, 19.0, 6.0),
        owner: ObstacleOwner::Node(10),
    }];
    let mut work = OperationLayoutWorkControl::new(Arc::clone(&meter));
    separation::separate(
        &mut away_from_wall,
        &wall_at_margin,
        (&[], &[]),
        (
            RouteStyle::Rounded(10.0),
            RouteClearance::new(margin, false),
            0.0,
        ),
        &mut work,
    )
    .unwrap();
    let moved_y = away_from_wall[0].as_ref().unwrap().points[2].y;
    assert!(
        moved_y <= -4.5,
        "thick stroke starting margin=2.0 from wall should shift away to y <= -4.5, got {moved_y}"
    );

    // 2) Tight-corridor rescue must allow shifting a 3.5px stroke into a [4.5 .. 8.0) clear slot
    //    between two parallel thick peers instead of rejecting against the 8.0px full-gap guard.
    let mut sandwiched = [
        separation_route_with_stroke(
            0,
            &[
                (-10.0, -10.0),
                (0.0, -10.0),
                (0.0, 2.0),
                (24.0, 2.0),
                (24.0, 12.0),
            ],
            [Side::Right, Side::Top],
            3.5,
        ),
        separation_route_with_stroke(
            1,
            &[(0.0, 0.0), (24.0, 0.0)],
            [Side::Right, Side::Left],
            3.5,
        ),
        separation_route_with_stroke(
            2,
            &[(0.0, 9.5), (24.0, 9.5)],
            [Side::Right, Side::Left],
            3.5,
        ),
    ];
    let outer_walls = [
        Wall {
            rect: Rect::new(5.0, -16.0, 19.0, -10.5),
            owner: ObstacleOwner::Node(10),
        },
        Wall {
            rect: Rect::new(5.0, 12.5, 19.0, 18.0),
            owner: ObstacleOwner::Node(11),
        },
    ];
    let mut work = OperationLayoutWorkControl::new(meter);
    separation::separate(
        &mut sandwiched,
        &outer_walls,
        (&[], &[]),
        (
            RouteStyle::Rounded(10.0),
            RouteClearance::new(margin, false),
            0.0,
        ),
        &mut work,
    )
    .unwrap();
    let y0 = sandwiched[0].as_ref().unwrap().points[2].y;
    assert!(
        (y0 - 0.0).abs() >= 4.5 && (y0 - 9.5).abs() >= 4.5,
        "sandwiched thick stroke should settle in [4.5..5.0] or outside [-4.5..14.0] with >=4.5px clearance to both peers, got y={y0}"
    );
}
