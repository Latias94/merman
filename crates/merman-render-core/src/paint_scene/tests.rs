use super::draw_list::{DrawItem, DrawList, DrawPathCommand};
use super::*;
use crate::resources::{RenderResourcePolicy, ResourceLimitId, ResourceLimitPhase};
use crate::svg_css::SvgDiagramIdProjection;
use merman_model::OperationControl;

const INK: SceneColor = SceneColor {
    red: 14.0,
    green: 32.0,
    blue: 55.0,
    alpha: 1.0,
};
const CANVAS: SceneColor = SceneColor {
    red: 250.0,
    green: 250.0,
    blue: 255.0,
    alpha: 0.5,
};
const VIEW_BOX: SceneBox = SceneBox {
    x: -5.0,
    y: -10.0,
    width: 100.0,
    height: 70.0,
};
const LABEL: &str = "铅笔 <tag> &amp; ]]> \u{0}";

fn scope() -> SvgId<'static> {
    SvgId::new("seq-main").unwrap()
}

fn with_compound_marker_scene<T>(
    separate_markers: bool,
    run: impl FnOnce(&PaintScene<'_>, SceneEdgeLayers<'_>) -> T,
) -> T {
    use ScenePathCommand::*;
    let arc = [
        MoveTo([3.0, 5.0]),
        ArcTo {
            radii: [1.0, 2.0],
            x_axis_rotation_deg: -30.0,
            large_arc: false,
            clockwise: true,
            end: [4.0, 5.0],
        },
    ];
    let cap = [MoveTo([3.0, 5.0]), LineTo([4.0, 5.0])];
    let stroke = SceneStroke {
        dash: Some([1.0, 2.0]),
        line_cap: SceneLineCap::Square,
        line_join: SceneLineJoin::Bevel,
        ..SceneStroke::new(INK, 0.5)
    };
    let paint = ScenePaint {
        fill: None,
        stroke: Some(stroke),
    };
    let extra_parts = [SceneMarkerPart {
        commands: &cap,
        paint,
    }];
    let primary = SceneMarker {
        view_box: Some(SceneBox {
            x: 1.0,
            y: 2.0,
            width: 4.0,
            height: 8.0,
        }),
        reference: [3.0, 5.0],
        width: 20.0,
        height: 16.0,
        units: SceneMarkerUnits::StrokeWidth,
        orient: SceneMarkerOrient::AutoStartReverse,
        round_stroke: true,
        commands: &arc,
        paint,
        extra_parts: &extra_parts,
        overflow_visible: Some(false),
    };
    let markers = [
        primary,
        SceneMarker {
            units: SceneMarkerUnits::UserSpaceOnUse,
            orient: SceneMarkerOrient::Auto,
            round_stroke: false,
            overflow_visible: Some(true),
            extra_parts: &[],
            ..primary
        },
    ];
    let items = [SceneItem::WindowedPath {
        path: ScenePath {
            commands: &[MoveTo([10.0, 10.0]), LineTo([10.0, 50.0])],
            paint: ScenePaint {
                stroke: Some(SceneStroke::new(INK, 3.0)),
                ..paint
            },
            start_marker: Some(SceneMarkerRef(0)),
            end_marker: Some(SceneMarkerRef(0)),
        },
        window: SceneClipWindow {
            frame: kurbo::Rect::new(0.0, 0.0, 60.0, 60.0),
            cutouts: &[kurbo::Rect::new(5.0, 20.0, 15.0, 28.0)],
            circle_cutouts: &[
                SceneClipCircle {
                    center: [11.0, 29.0],
                    radius: 4.0,
                },
                SceneClipCircle {
                    center: [10.0, 33.0],
                    radius: 3.0,
                },
            ],
            separate_markers,
        },
    }];
    let effects = SceneGroupEffects {
        opacity: Some(0.75),
        transform: Some(SceneGroupTransform {
            columns: [[1.0, 0.0], [0.0, 1.0]],
            translation: [12.0, 0.0],
        }),
        clip: None,
    };
    let groups = [SceneGroup {
        id: None,
        role: SceneRole::Edge,
        effects: Some(&effects),
        items: &items,
        interaction: None,
    }];
    let clips = [Some(SceneSurfaceClip {
        bounds: SceneBox {
            x: 3.0,
            y: 4.0,
            width: 25.0,
            height: 58.0,
        },
        radius: 5.0,
    })];
    let row = [SceneEdgeLayer {
        clip: 0,
        color: CANVAS,
        start_marker: Some(SceneMarkerRef(1)),
        end_marker: None,
    }];
    run(
        &scene(&markers, &groups),
        SceneEdgeLayers {
            clips: &clips,
            paths: &[&row],
        },
    )
}

#[test]
fn compound_marker_expansion_preserves_windows_clips_paint_order_and_group_effects() {
    use super::draw_list::{DrawListOptions, DrawLocalClip};

    for separate_markers in [false, true] {
        with_compound_marker_scene(separate_markers, |scene, layers| {
            let meter = OperationWorkMeter::new(RenderResourcePolicy::default());
            let original = DrawList::from_paint_scene("test", scene, layers, &meter).unwrap();
            let expanded = DrawList::from_paint_scene_with_options(
                "test",
                scene,
                layers,
                &DrawListOptions {
                    expand_markers: true,
                },
                &meter,
            )
            .unwrap();
            assert!(expanded.markers().is_empty());
            assert_eq!(expanded.edge_layers(), &Default::default());
            assert_eq!(expanded.groups()[0].effects, original.groups()[0].effects);
            let items = &expanded.groups()[0].items;
            assert_eq!(items.len(), 7);
            let paths: Vec<_> = items
                .iter()
                .enumerate()
                .map(|(index, item)| {
                    let is_shaft = matches!(index, 0 | 5);
                    let path = match item {
                        DrawItem::WindowedPath { path, window }
                            if is_shaft || !separate_markers =>
                        {
                            assert_eq!(window.cutouts.len(), 1);
                            assert_eq!(window.circle_cutouts.len(), 2);
                            path
                        }
                        DrawItem::Path(path) if !is_shaft && separate_markers => path,
                        _ => panic!("unexpected item {item:?}"),
                    };
                    assert_eq!((path.start_marker, path.end_marker), (None, None));
                    path
                })
                .collect();
            assert_eq!(paths[0].paint.stroke.unwrap().color.red, INK.red);
            assert_eq!(paths[5].paint.stroke.unwrap().color.red, CANVAS.red);
            assert_eq!(paths[5].clips, paths[6].clips);
            assert!(matches!(
                paths[6].clips.as_slice(),
                [DrawLocalClip::Rect { radius: 5.0, .. }]
            ));

            let approx = |actual: [f64; 2], expected: [f64; 2]| {
                assert!(
                    actual
                        .into_iter()
                        .zip(expected)
                        .all(|(lhs, rhs)| (lhs - rhs).abs() < 1e-10),
                    "{actual:?} != {expected:?}"
                );
            };
            for (index, expected_end, angle, clip_origin) in [
                (1, [10.0, 4.0], 240.0, [-8.0, 40.0]),
                (3, [10.0, 56.0], 60.0, [28.0, 20.0]),
            ] {
                let path = paths[index];
                let DrawPathCommand::ArcTo {
                    radii,
                    x_axis_rotation_deg,
                    clockwise,
                    end,
                    ..
                } = path.commands[1]
                else {
                    panic!("missing transformed arc")
                };
                assert_eq!(radii, [6.0, 12.0]);
                assert_eq!(x_axis_rotation_deg, angle);
                assert!(clockwise);
                approx(end, expected_end);
                let DrawPathCommand::LineTo { end } = paths[index + 1].commands[1] else {
                    panic!("missing extra part")
                };
                approx(end, expected_end);
                let [DrawLocalClip::TransformedRect { bounds, transform }] = path.clips.as_slice()
                else {
                    panic!("missing viewport clip")
                };
                assert_eq!([bounds.width, bounds.height], [20.0, 16.0]);
                approx(transform.translation, clip_origin);
                approx(
                    transform.columns[0],
                    [0.0, if index == 1 { -3.0 } else { 3.0 }],
                );
                let stroke = path.paint.stroke.unwrap();
                assert_eq!(
                    (stroke.width, stroke.dash, stroke.line_cap, stroke.line_join),
                    (
                        3.0,
                        Some([6.0, 12.0]),
                        SceneLineCap::Round,
                        SceneLineJoin::Round
                    )
                );
            }
            let stroke = paths[6].paint.stroke.unwrap();
            assert_eq!(
                (stroke.width, stroke.line_cap, stroke.line_join),
                (1.0, SceneLineCap::Square, SceneLineJoin::Bevel)
            );
            let DrawPathCommand::ArcTo { end, .. } = paths[6].commands[1] else {
                panic!("missing overlay marker")
            };
            approx(end, [10.0, 12.0]);
            let json = expanded.to_json_bounded(&meter).unwrap();
            assert_eq!(DrawList::from_json(&json).unwrap(), expanded);
        });
    }
}

#[test]
fn compound_marker_svg_separates_overflow_and_masks_circular_cutouts() {
    with_compound_marker_scene(false, |scene, layers| {
        let meter = OperationWorkMeter::new(RenderResourcePolicy::default());
        let svg = write_svg_with_edge_layers(scene, scope(), &meter, layers).unwrap();
        let document = roxmltree::Document::parse(&svg).unwrap();
        let markers: Vec<_> = document
            .descendants()
            .filter(|node| node.has_tag_name("marker"))
            .collect();
        assert_eq!(markers[0].attribute("overflow"), None);
        assert_eq!(markers[0].children().count(), 2);
        for child in markers[0].children() {
            assert_eq!(child.attribute("stroke-linecap"), Some("round"));
            assert_eq!(child.attribute("stroke-linejoin"), Some("round"));
        }
        assert_eq!(markers[1].attribute("overflow"), Some("visible"));
        let path = markers[1].first_element_child().unwrap();
        assert_eq!(path.attribute("stroke-linecap"), Some("square"));
        assert_eq!(path.attribute("stroke-linejoin"), Some("bevel"));
        let mask = document
            .descendants()
            .find(|node| node.has_tag_name("mask"))
            .unwrap();
        assert_eq!(
            mask.children()
                .filter(
                    |node| node.has_tag_name("circle") && node.attribute("fill") == Some("black")
                )
                .count(),
            2
        );
        assert_eq!(
            document
                .descendants()
                .filter(|node| node.has_tag_name("path")
                    && node.attribute("mask").is_some()
                    && node.attribute("clip-path").is_some())
                .count(),
            2
        );
    });
}

#[test]
fn expansion_enforces_its_work_budget_and_cancellation() {
    with_compound_marker_scene(false, |scene, layers| {
        let policy = RenderResourcePolicy::default();
        let initial =
            DrawList::from_paint_scene("test", scene, layers, &OperationWorkMeter::new(policy))
                .unwrap();
        let meter = OperationWorkMeter::new(policy);
        initial.clone().into_expanded_markers(&meter).unwrap();
        let capped = OperationWorkMeter::new(
            policy
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, meter.used() - 1)
                .unwrap(),
        );
        assert!(
            matches!(initial.clone().into_expanded_markers(&capped), Err(Error::ResourceLimitExceeded(error)) if error.limit == "max_layout_work_units")
        );
        let control = OperationControl::new();
        let cancelled = OperationWorkMeter::new_with_control(policy, control.clone());
        control.cancel();
        assert!(
            matches!(initial.into_expanded_markers(&cancelled), Err(Error::Cancelled(error)) if error.phase == OperationPhase::Emit)
        );
    });
}

#[test]
fn expansion_preflights_compound_markers_and_many_overlays_before_copying() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    with_compound_marker_scene(false, |scene, layers| {
        let mut commands = vec![ScenePathCommand::LineTo([4.0, 5.0]); 2048];
        commands[0] = ScenePathCommand::MoveTo([3.0, 5.0]);
        let parts = [SceneMarkerPart {
            commands: &commands,
            paint: scene.markers[0].paint,
        }; 8];
        let markers = [
            SceneMarker {
                extra_parts: &parts,
                ..scene.markers[0]
            },
            scene.markers[1],
        ];
        let row = vec![
            SceneEdgeLayer {
                end_marker: Some(SceneMarkerRef(0)),
                ..layers.paths[0][0]
            };
            2000
        ];
        let scene = PaintScene {
            markers: &markers,
            ..*scene
        };
        let meter = OperationWorkMeter::new(RenderResourcePolicy::default());
        let initial = DrawList::from_paint_scene(
            "test",
            &scene,
            SceneEdgeLayers {
                paths: &[&row],
                ..layers
            },
            &meter,
        )
        .unwrap();
        let limit = RenderResourcePolicy::default()
            .with_limit(ResourceLimitId::MaxLayoutJsonBytes, 4096)
            .unwrap();
        let meter = OperationWorkMeter::new(limit);
        let mut bytes = Vec::new();
        let result = initial
            .clone()
            .into_expanded_markers(&meter)
            .and_then(|draw| draw.write_draw_list_json(&mut bytes, &meter));
        assert!(
            matches!(result, Err(Error::ResourceLimitExceeded(error)) if error.limit == "max_layout_json_bytes")
        );
        assert!(meter.used() < commands.len());
        assert!(bytes.is_empty());

        let tick = AtomicU64::new(0);
        let start = Instant::now();
        let control = OperationControl::with_test_clock(Arc::new(move || {
            start + Duration::from_millis(tick.fetch_add(1, Ordering::Relaxed))
        }))
        .with_deadline(Duration::from_millis(20));
        let meter = OperationWorkMeter::new_with_control(RenderResourcePolicy::default(), control);
        let result = initial
            .into_expanded_markers(&meter)
            .and_then(|draw| draw.write_draw_list_json(&mut bytes, &meter));
        assert!(
            matches!(result, Err(Error::Cancelled(error)) if error.phase == OperationPhase::Emit)
        );
        assert!(meter.used() > 0);
        assert!(bytes.is_empty());
    });
}

#[test]
fn fixed_marker_angles_round_trip_and_ignore_the_path_tangent() {
    use super::draw_list::DrawMarkerOrient;

    for (orient, json) in [
        (DrawMarkerOrient::Auto, r#""auto""#),
        (
            DrawMarkerOrient::AutoStartReverse,
            r#""auto-start-reverse""#,
        ),
        (DrawMarkerOrient::Angle(30.0), r#"{"angle":30.0}"#),
    ] {
        assert_eq!(serde_json::to_string(&orient).unwrap(), json);
        assert_eq!(
            serde_json::from_str::<DrawMarkerOrient>(json).unwrap(),
            orient
        );
    }
    for json in [r#"{"angle":1e309}"#, r#"{"angle":null}"#] {
        assert!(serde_json::from_str::<DrawMarkerOrient>(json).is_err());
    }
    with_compound_marker_scene(false, |scene, layers| {
        let angle = SceneMarkerOrient::Angle(30.0);
        let markers = [
            SceneMarker {
                orient: angle,
                ..scene.markers[0]
            },
            scene.markers[1],
        ];
        let scene = PaintScene {
            markers: &markers,
            ..*scene
        };
        let meter = OperationWorkMeter::new(RenderResourcePolicy::default());
        let svg = write_svg_with_edge_layers(&scene, scope(), &meter, layers).unwrap();
        assert!(svg.contains(r#" orient="30""#));
        let draw = DrawList::from_paint_scene("test", &scene, layers, &meter)
            .unwrap()
            .into_expanded_markers(&meter)
            .unwrap();
        for (index, y) in [(2, 10.0), (4, 50.0)] {
            let DrawItem::WindowedPath { path, .. } = &draw.groups()[0].items[index] else {
                panic!("marker wing path is missing");
            };
            let DrawPathCommand::LineTo { end } = path.commands[1] else {
                panic!("marker wing endpoint is missing");
            };
            assert!((end[0] - (10.0 + 3.0 * 3.0_f64.sqrt())).abs() < 1e-9);
            assert!((end[1] - (y + 3.0)).abs() < 1e-9);
        }
    });
}

#[test]
fn owned_draw_list_retains_only_visible_text_and_validated_geometry() {
    let draw = with_sequence_paint(|scene| {
        DrawList::from_paint_scene(
            "sequence",
            scene,
            SceneEdgeLayers::default(),
            &OperationWorkMeter::new(RenderResourcePolicy::default()),
        )
        .unwrap()
    });
    assert_eq!(draw.groups().len(), 2);
    let text = draw.groups()[0]
        .items
        .iter()
        .find_map(|item| match item {
            DrawItem::Text(text) => Some(text),
            _ => None,
        })
        .unwrap();
    assert_eq!(text.text, LABEL.trim_end_matches('\0'));
    assert_eq!(draw.metadata().title.as_deref(), Some("A & B"));
    let meter = OperationWorkMeter::new(RenderResourcePolicy::default());
    let json = draw.to_json_bounded(&meter).unwrap();
    assert_eq!(json, serde_json::to_string(&draw).unwrap());
    assert_eq!(DrawList::from_json(&json).unwrap(), draw);
}

#[test]
fn owned_draw_list_rejects_other_schema_versions() {
    let draw = with_sequence_paint(|scene| {
        DrawList::from_paint_scene(
            "sequence",
            scene,
            SceneEdgeLayers::default(),
            &OperationWorkMeter::new(RenderResourcePolicy::default()),
        )
        .unwrap()
    });
    let mut json = serde_json::to_value(draw).unwrap();
    for version in [0, super::draw_list::DRAW_LIST_SCHEMA_VERSION + 1] {
        json["schemaVersion"] = version.into();
        let error = DrawList::from_json(&json.to_string()).unwrap_err();
        assert!(matches!(error, Error::Json(_)));
        assert!(
            error
                .to_string()
                .contains(&format!("unsupported DrawList schemaVersion {version}"))
        );
        assert!(serde_json::from_value::<DrawList>(json.clone()).is_err());
    }
    json.as_object_mut().unwrap().remove("schemaVersion");
    assert!(DrawList::from_json(&json.to_string()).is_err());
}

#[test]
fn owned_draw_list_rejects_invalid_wire_geometry_and_resource_indices() {
    let draw = with_sequence_paint(|scene| {
        DrawList::from_paint_scene(
            "sequence",
            scene,
            SceneEdgeLayers::default(),
            &OperationWorkMeter::new(RenderResourcePolicy::default()),
        )
        .unwrap()
    });
    let valid = serde_json::to_value(draw).unwrap();
    for (pointer, value, message) in [
        ("/viewport/width", serde_json::json!(-1), "dimension"),
        (
            "/viewport/viewBox/height",
            serde_json::json!(-1),
            "dimension",
        ),
        (
            "/groups/1/items/0/startMarker",
            serde_json::json!(1),
            "absent marker",
        ),
        (
            "/groups/1/items/0/endMarker",
            serde_json::json!(1),
            "absent marker",
        ),
        (
            "/edgeLayers/paths",
            serde_json::json!([[{ "clip": 0, "color": { "red": 0, "green": 0, "blue": 0, "alpha": 1 } }]]),
            "absent surface clip",
        ),
    ] {
        let mut value_tree = valid.clone();
        *value_tree.pointer_mut(pointer).unwrap() = value;
        let json = value_tree.to_string();
        assert!(
            DrawList::from_json(&json)
                .unwrap_err()
                .to_string()
                .contains(message)
        );
        assert!(
            serde_json::from_str::<DrawList>(&json)
                .unwrap_err()
                .to_string()
                .contains(message)
        );
    }

    let mut value_tree = valid;
    value_tree["viewport"]["viewBox"]["x"] = serde_json::json!(1e308);
    value_tree["viewport"]["viewBox"]["width"] = serde_json::json!(1e308);
    let json = value_tree.to_string();
    assert!(
        DrawList::from_json(&json)
            .unwrap_err()
            .to_string()
            .contains("non-finite coordinate")
    );
    assert!(
        serde_json::from_str::<DrawList>(&json)
            .unwrap_err()
            .to_string()
            .contains("non-finite coordinate")
    );
}

#[test]
fn owned_draw_list_validates_rotated_arcs_and_marker_indices() {
    let project = |rotation, marker| {
        with_sequence_paint(|reference| {
            let commands = [
                ScenePathCommand::MoveTo([-0.0, 12.00000001]),
                ScenePathCommand::ArcTo {
                    radii: [10.00000001, 4.0],
                    x_axis_rotation_deg: rotation,
                    large_arc: true,
                    clockwise: false,
                    end: [24.0, 32.0],
                },
            ];
            let items = [SceneItem::Path(ScenePath {
                commands: &commands,
                paint: ScenePaint::default(),
                start_marker: None,
                end_marker: Some(SceneMarkerRef(marker)),
            })];
            let groups = [SceneGroup {
                items: &items,
                ..reference.groups[2]
            }];
            DrawList::from_paint_scene(
                "flowchart",
                &scene(reference.markers, &groups),
                SceneEdgeLayers::default(),
                &OperationWorkMeter::new(RenderResourcePolicy::default()),
            )
        })
    };
    let draw = project(45.00000001, 0).unwrap();
    let [DrawItem::Path(path)] = &draw.groups()[0].items[..] else {
        panic!("expected one path")
    };
    assert_eq!(
        path.commands,
        [
            DrawPathCommand::MoveTo { end: [0.0, 12.0] },
            DrawPathCommand::ArcTo {
                radii: [10.0, 4.0],
                x_axis_rotation_deg: 45.0,
                large_arc: true,
                clockwise: false,
                end: [24.0, 32.0]
            },
        ]
    );
    assert!(
        !matches!(path.commands[0], DrawPathCommand::MoveTo { end } if end[0].is_sign_negative())
    );
    assert_eq!(path.end_marker, Some(0));
    assert!(matches!(
        project(f64::NAN, 0),
        Err(Error::InvalidModel { .. })
    ));
    assert!(matches!(project(45.0, 1), Err(Error::InvalidModel { .. })));
}

#[test]
fn owned_draw_list_observes_emit_work_and_prepublication_cancellation() {
    with_sequence_paint(|scene| {
        let policy = RenderResourcePolicy::default()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 1)
            .unwrap();
        let control = OperationControl::new();
        let meter = OperationWorkMeter::new_with_control(policy, control.clone());
        assert!(matches!(
            DrawList::from_paint_scene("sequence", scene, SceneEdgeLayers::default(), &meter),
            Err(Error::ResourceLimitExceeded(_))
        ));
        assert!(
            matches!(control.terminal_checkpoint_at(OperationPhase::Parse), Err(merman_model::OperationLedgerError::ResourceLimitExceeded(details)) if details.phase == OperationPhase::Emit)
        );

        let control = OperationControl::new();
        let meter =
            OperationWorkMeter::new_with_control(RenderResourcePolicy::default(), control.clone());
        let draw =
            DrawList::from_paint_scene("sequence", scene, SceneEdgeLayers::default(), &meter)
                .unwrap();
        control.cancel();
        let mut bytes = Vec::new();
        assert!(
            matches!(draw.write_draw_list_json(&mut bytes, &meter), Err(Error::Cancelled(error)) if error.phase == OperationPhase::Emit)
        );
        assert!(bytes.is_empty());
    });
}

fn scene<'a>(markers: &'a [SceneMarker<'a>], groups: &'a [SceneGroup<'a>]) -> PaintScene<'a> {
    PaintScene {
        viewport: SceneViewport {
            view_box: VIEW_BOX,
            width: 150.0,
            height: 105.0,
            canvas: Some(CANVAS),
        },
        metadata: SceneMetadata {
            title: Some("A & B"),
            description: Some("Use < or >"),
        },
        groups,
        markers,
    }
}

fn with_sequence_paint<T>(run: impl FnOnce(&PaintScene<'_>) -> T) -> T {
    let arrow = [
        ScenePathCommand::MoveTo([0.0, 0.0]),
        ScenePathCommand::LineTo([10.0, 5.0]),
        ScenePathCommand::LineTo([0.0, 10.0]),
        ScenePathCommand::Close,
    ];
    let markers = [SceneMarker {
        view_box: None,
        reference: [7.9, 5.0],
        width: 12.0,
        height: 12.0,
        units: SceneMarkerUnits::UserSpaceOnUse,
        orient: SceneMarkerOrient::AutoStartReverse,
        round_stroke: false,
        extra_parts: &[],
        overflow_visible: None,
        commands: &arrow,
        paint: ScenePaint {
            fill: Some(INK),
            stroke: None,
        },
    }];
    let families = [
        SceneFontFamily::Named("Name \"A\" & B"),
        SceneFontFamily::Generic(GenericFontFamily::SansSerif),
    ];
    let node = [
        SceneItem::Rect(SceneRect {
            bounds: SceneBox {
                x: 0.0,
                y: 0.0,
                width: 32.0,
                height: 16.0,
            },
            radius: 2.0,
            paint: ScenePaint {
                fill: Some(CANVAS),
                stroke: None,
            },
        }),
        SceneItem::Text(SceneText {
            text: LABEL,
            position: [16.0, 8.0],
            dy: 0.0,
            anchor: SceneTextAnchor::Middle,
            baseline: SceneTextBaseline::Central,
            reserved_bounds: None,
            style: SceneTextStyle {
                families: &families,
                size: 14.0,
                weight: Some(600),
                style: FontStyle::Normal,
                fill: INK,
            },
        }),
    ];
    let points = [
        ScenePathCommand::MoveTo([16.0, 30.0]),
        ScenePathCommand::LineTo([80.0, 30.0]),
    ];
    let edge = [SceneItem::Path(ScenePath {
        commands: &points,
        paint: ScenePaint {
            fill: None,
            stroke: Some(SceneStroke {
                dash: Some([3.0, 3.0]),
                ..SceneStroke::new(INK, 1.5)
            }),
        },
        start_marker: None,
        end_marker: Some(SceneMarkerRef(0)),
    })];
    let groups = [
        SceneGroup {
            id: SvgId::new("A"),
            role: SceneRole::Node,
            effects: None,
            interaction: None,
            items: &node,
        },
        SceneGroup {
            id: None,
            role: SceneRole::EdgeLabel,
            effects: None,
            interaction: None,
            items: &[],
        },
        SceneGroup {
            id: SvgId::new("A"),
            role: SceneRole::Edge,
            effects: None,
            interaction: None,
            items: &edge,
        },
    ];
    run(&scene(&markers, &groups))
}

#[test]
fn compact_scene_serializes_only_typed_paint_and_escaped_text() {
    with_sequence_paint(|scene| {
        let meter = OperationWorkMeter::new(RenderResourcePolicy::default());
        let svg = write_svg(scene, scope(), &meter).unwrap();
        let parsed = roxmltree::Document::parse(&svg).unwrap();
        let root = parsed.root_element();
        assert_eq!(root.attribute("viewBox"), Some("-5 -10 100 70"));
        assert_eq!(root.attribute("width"), Some("150"));
        assert_eq!(
            root.attribute("style"),
            Some("letter-spacing:normal;word-spacing:normal;text-transform:none;direction:ltr;")
        );
        assert_eq!(
            root.attribute("aria-labelledby"),
            Some("seq-main-scene-title")
        );
        assert_eq!(
            root.attribute("aria-describedby"),
            Some("seq-main-scene-description")
        );
        let children = root
            .children()
            .filter(roxmltree::Node::is_element)
            .collect::<Vec<_>>();
        assert_eq!(
            children
                .iter()
                .map(|node| node.tag_name().name())
                .collect::<Vec<_>>(),
            ["title", "desc", "rect", "defs", "g", "g"]
        );
        assert_eq!(children[0].text(), Some("A & B"));
        assert_eq!(children[1].text(), Some("Use < or >"));
        assert_eq!(children[2].attribute("fill-opacity"), Some("0.5"));
        assert_eq!(children[2].attribute("data-scene-role"), Some("canvas"));
        assert_ne!(children[4].attribute("id"), children[5].attribute("id"));
        let label = children[4]
            .children()
            .find(|node| node.has_tag_name("text"))
            .unwrap();
        assert_eq!(label.text(), Some("铅笔 <tag> &amp; ]]> "));
        assert_eq!(
            label.attribute("font-family"),
            Some(r#""Name \"A\" & B", sans-serif"#)
        );
        let marker = children[3].first_element_child().unwrap();
        let shaft = children[5].first_element_child().unwrap();
        assert_eq!(marker.attribute("id"), Some("seq-main-scene-marker-0"));
        assert_eq!(marker.attribute("orient"), Some("auto-start-reverse"));
        assert_eq!(shaft.attribute("d"), Some("M16 30 L80 30"));
        assert_eq!(shaft.attribute("stroke-dasharray"), Some("3 3"));
        assert_eq!(
            shaft.attribute("marker-end"),
            Some("url(#seq-main-scene-marker-0)")
        );
        assert!(!svg.contains("<foreignObject"));
        assert!(!svg.contains("data-points"));
        assert!(
            root.descendants()
                .skip(1)
                .all(|node| node.attribute("style").is_none())
        );
    });
}

#[test]
fn compact_scene_emits_typed_contours_under_the_element_and_work_limits() {
    let paint = ScenePaint {
        fill: Some(INK),
        stroke: None,
    };
    let commands = [
        ScenePathCommand::MoveTo([0.0, 0.0]),
        ScenePathCommand::QuadTo {
            control: [4.0, 2.0],
            end: [8.0, 0.0],
        },
        ScenePathCommand::ArcTo {
            x_axis_rotation_deg: -32.5,
            radii: [4.0, 2.0],
            large_arc: false,
            clockwise: true,
            end: [0.0, 0.0],
        },
        ScenePathCommand::Close,
    ];
    let items = [
        SceneItem::Circle(SceneCircle {
            center: [4.0, 2.0],
            radius: 2.0,
            paint,
        }),
        SceneItem::Ellipse(SceneEllipse {
            center: [4.0, 2.0],
            radii: [4.0, 2.0],
            paint,
        }),
        SceneItem::Polygon(ScenePolygon {
            points: &[[0.0, 0.0], [8.0, 0.0], [4.0, 4.0]],
            offset: [1.0, -1.0],
            paint,
        }),
        SceneItem::Path(ScenePath {
            commands: &commands,
            paint,
            start_marker: None,
            end_marker: None,
        }),
    ];
    let groups = [SceneGroup {
        id: None,
        role: SceneRole::Node,
        effects: None,
        interaction: None,
        items: &items,
    }];
    let scene = scene(&[], &groups);
    let policy = RenderResourcePolicy::unbounded_for_trusted_input();
    let meter = OperationWorkMeter::new(policy);
    let svg = write_svg(&scene, scope(), &meter).unwrap();
    let parsed = roxmltree::Document::parse(&svg).unwrap();
    let group = parsed.root_element().last_element_child().unwrap();
    let [circle, ellipse, polygon, path] = group
        .children()
        .filter(roxmltree::Node::is_element)
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    assert!(circle.has_tag_name("circle"));
    assert_eq!(circle.attribute("r"), Some("2"));
    assert!(ellipse.has_tag_name("ellipse"));
    assert_eq!(ellipse.attribute("rx"), Some("4"));
    assert_eq!(ellipse.attribute("ry"), Some("2"));
    assert_eq!(polygon.attribute("points"), Some("1,-1 9,-1 5,3"));
    assert_eq!(
        path.attribute("d"),
        Some("M0 0 Q4 2 8 0 A4 2 -32.5 0 1 0 0 Z")
    );

    let elements = parsed
        .descendants()
        .filter(roxmltree::Node::is_element)
        .count();
    assert_eq!(meter.used(), elements + 2 + 3 + commands.len());
    for (id, actual, limit_name) in [
        (
            ResourceLimitId::MaxSvgElements,
            elements,
            "max_svg_elements",
        ),
        (
            ResourceLimitId::MaxLayoutWorkUnits,
            meter.used(),
            "max_layout_work_units",
        ),
    ] {
        let capped = |max| OperationWorkMeter::new(policy.with_limit(id, max).unwrap());
        assert_eq!(write_svg(&scene, scope(), &capped(actual)).unwrap(), svg);
        assert!(matches!(
            write_svg(&scene, scope(), &capped(actual - 1)),
            Err(Error::ResourceLimitExceeded(error)) if error.limit == limit_name
        ));
    }
}

#[test]
fn compact_scene_admits_exact_bytes_and_keeps_the_first_terminal() {
    with_sequence_paint(|scene| {
        let policy = RenderResourcePolicy::unbounded_for_trusted_input();
        let golden_meter = OperationWorkMeter::new(policy);
        let golden = write_svg(scene, scope(), &golden_meter).unwrap();
        let exact_meter = OperationWorkMeter::new(
            policy
                .with_limit(ResourceLimitId::MaxSvgBytes, golden.len())
                .unwrap(),
        );
        assert_eq!(write_svg(scene, scope(), &exact_meter).unwrap(), golden);
        assert_eq!(exact_meter.projected_svg_bytes(), 0);

        let control = OperationControl::new();
        let short_meter = OperationWorkMeter::new_with_control(
            policy
                .with_limit(ResourceLimitId::MaxSvgBytes, golden.len() - 1)
                .unwrap(),
            control.clone(),
        );
        let mut writer = SceneSvgWriter {
            out: BoundedSvgOutput::new(&short_meter),
            meter: &short_meter,
            scope: scope(),
            marker_count: scene.markers.len(),
            elements: 0,
            cached_font_families: None,
        };
        writer.out.observe_operation().unwrap();
        let Err(Error::ResourceLimitExceeded(first)) =
            writer.root(scene, SceneEdgeLayers::default())
        else {
            panic!("expected the SVG byte ceiling");
        };
        assert_eq!(first.phase, ResourceLimitPhase::SvgOutput);
        assert_eq!(first.limit, "max_svg_bytes");
        assert_eq!((first.actual, first.max), (golden.len(), golden.len() - 1));
        control.cancel();
        assert!(matches!(
            writer.out.finish(),
            Err(Error::ResourceLimitExceeded(error)) if error == first
        ));
    });
}

#[test]
fn compact_scene_honors_cumulative_id_projection() {
    let scene = scene(&[], &[]);
    let policy = RenderResourcePolicy::default();
    let reference = write_svg(&scene, scope(), &OperationWorkMeter::new(policy)).unwrap();
    let limit = reference.len();
    let meter = OperationWorkMeter::new(
        policy
            .with_limit(ResourceLimitId::MaxSvgBytes, limit)
            .unwrap(),
    );
    let projection = SvgDiagramIdProjection::new(&meter);
    let id = scope().with_projection(&projection);
    for _ in 0..limit / id.semantic_str().len() {
        assert_eq!(id.to_string(), id.semantic_str());
    }

    assert!(matches!(
        write_svg(&scene, id, &meter),
        Err(Error::ResourceLimitExceeded(_))
    ));
    assert!(
        matches!(projection.finish(), Err(Error::ResourceLimitExceeded(error)) if error.limit == "max_svg_bytes")
    );
}

#[cfg(any(feature = "route-paint", feature = "svg-edge-parity"))]
#[test]
fn surface_overlays_reuse_the_shaft_window_and_preserve_both_marker_passes() {
    with_sequence_paint(|reference| {
        let commands = [
            ScenePathCommand::MoveTo([0.0, 10.0]),
            ScenePathCommand::LineTo([40.0, 10.0]),
        ];
        let path = ScenePath {
            commands: &commands,
            paint: ScenePaint {
                fill: None,
                stroke: Some(SceneStroke::new(INK, 4.0)),
            },
            start_marker: None,
            end_marker: Some(SceneMarkerRef(0)),
        };
        let items = [SceneItem::WindowedPath {
            path,
            window: SceneClipWindow {
                frame: kurbo::Rect::new(-5.0, -10.0, 95.0, 60.0),
                cutouts: &[kurbo::Rect::new(10.0, 5.0, 30.0, 25.0)],
                circle_cutouts: &[],
                separate_markers: true,
            },
        }];
        let groups = [SceneGroup {
            id: None,
            role: SceneRole::Edge,
            effects: None,
            interaction: None,
            items: &items,
        }];
        let clips = [Some(SceneSurfaceClip {
            bounds: VIEW_BOX,
            radius: 4.0,
        })];
        let overlays = [SceneEdgeLayer {
            clip: 0,
            color: CANVAS,
            start_marker: None,
            end_marker: path.end_marker,
        }];
        let layers = SceneEdgeLayers {
            clips: &clips,
            paths: &[&overlays],
        };
        let scene = scene(reference.markers, &groups);
        let draw = DrawList::from_paint_scene(
            "flowchart",
            &scene,
            layers,
            &OperationWorkMeter::new(RenderResourcePolicy::default()),
        )
        .unwrap();
        let [DrawItem::WindowedPath { path, window }] = &draw.groups()[0].items[..] else {
            panic!("expected one clipped shaft")
        };
        assert_eq!(path.end_marker, Some(0));
        assert!(window.separate_markers);
        assert_eq!(window.frame.min, [-5.0, -10.0]);
        assert_eq!(window.cutouts[0].max, [30.0, 25.0]);
        assert_eq!(draw.edge_layers().clips[0].unwrap().radius, 4.0);
        assert_eq!(draw.edge_layers().paths[0][0].end_marker, Some(0));
        let render = |policy| {
            write_svg_with_edge_layers(&scene, scope(), &OperationWorkMeter::new(policy), layers)
        };
        let policy = RenderResourcePolicy::unbounded_for_trusted_input();
        let svg = render(policy).unwrap();
        let doc = roxmltree::Document::parse(&svg).unwrap();
        let elements = doc
            .descendants()
            .filter(roxmltree::Node::is_element)
            .count();
        let paths: Vec<_> = doc
            .descendants()
            .filter(|node| node.has_tag_name("path") && node.attribute("d") == Some("M0 10 L40 10"))
            .collect();
        assert_eq!(paths.len(), 4);
        for pair in paths.as_chunks::<2>().0 {
            assert_eq!(
                pair[0].attribute("clip-path"),
                Some("url(#seq-main-scene-window-0-0)")
            );
            assert_eq!(pair[0].attribute("marker-end"), None);
            assert_eq!(pair[1].attribute("clip-path"), None);
            assert_eq!(
                pair[1].attribute("marker-end"),
                Some("url(#seq-main-scene-marker-0)")
            );
        }
        assert_eq!(
            paths[2].parent_element().unwrap().attribute("clip-path"),
            Some("url(#seq-main-scene-surface-0)")
        );
        for (id, limit) in [
            (ResourceLimitId::MaxSvgBytes, svg.len()),
            (ResourceLimitId::MaxSvgElements, elements),
        ] {
            assert_eq!(render(policy.with_limit(id, limit).unwrap()).unwrap(), svg);
            assert!(matches!(
                render(policy.with_limit(id, limit - 1).unwrap()),
                Err(Error::ResourceLimitExceeded(_))
            ));
        }
    });
}

#[cfg(any(feature = "route-paint", feature = "svg-edge-parity"))]
#[test]
fn compact_scene_escapes_text_runs_and_subtracts_overlapping_windows_once() {
    let commands = [
        ScenePathCommand::MoveTo([0.0, 10.0]),
        ScenePathCommand::LineTo([40.0, 10.0]),
    ];
    let window = SceneClipWindow {
        frame: kurbo::Rect::new(-5.0, -10.0, 95.0, 60.0),
        cutouts: &[
            kurbo::Rect::new(10.0, 5.0, 30.0, 25.0),
            kurbo::Rect::new(20.0, 5.0, 35.0, 25.0),
        ],
        separate_markers: true,
        circle_cutouts: &[],
    };
    let runs = [
        SceneTextRun {
            text: "<check>",
            position: [20.0, 10.0],
            dy: 0.0,
        },
        SceneTextRun {
            text: "Ship & verify",
            position: [20.0, 24.0],
            dy: 0.0,
        },
    ];
    let items = [
        SceneItem::WindowedPath {
            path: ScenePath {
                commands: &commands,
                paint: ScenePaint {
                    fill: None,
                    stroke: Some(SceneStroke::new(INK, 4.0)),
                },
                start_marker: None,
                end_marker: Some(SceneMarkerRef(0)),
            },
            window,
        },
        SceneItem::TextRuns(SceneTextRuns {
            runs: &runs,
            anchor: SceneTextAnchor::Middle,
            baseline: SceneTextBaseline::Alphabetic,
            text_length: Some(82.5),
            reserved_bounds: None,
            style: SceneTextStyle {
                families: &[SceneFontFamily::Generic(GenericFontFamily::SansSerif)],
                size: 14.0,
                weight: None,
                style: FontStyle::Normal,
                fill: INK,
            },
        }),
    ];
    let groups = [SceneGroup {
        id: None,
        role: SceneRole::EdgeLabel,
        effects: None,
        interaction: None,
        items: &items,
    }];
    let meter = OperationWorkMeter::new(RenderResourcePolicy::default());
    let svg = with_sequence_paint(|reference| {
        let markers = [SceneMarker {
            units: SceneMarkerUnits::StrokeWidth,
            ..reference.markers[0]
        }];
        write_svg(&scene(&markers, &groups), scope(), &meter).unwrap()
    });
    let parsed = roxmltree::Document::parse(&svg).unwrap();
    let marker = parsed
        .descendants()
        .find(|node| node.has_tag_name("marker"))
        .unwrap();
    assert_eq!(marker.attribute("markerUnits"), Some("strokeWidth"));
    let group = parsed.root_element().last_element_child().unwrap();
    let clip = group
        .first_element_child()
        .unwrap()
        .first_element_child()
        .unwrap();
    assert_eq!(clip.attribute("id"), Some("seq-main-scene-window-0-0"));
    assert_eq!(
        clip.first_element_child().unwrap().attribute("d"),
        Some("M-5 -10H95V60H-5ZM10 5V25H35V5Z"),
    );
    let shaft = clip
        .parent_element()
        .unwrap()
        .next_sibling_element()
        .unwrap();
    assert_eq!(
        shaft.attribute("clip-path"),
        Some("url(#seq-main-scene-window-0-0)")
    );
    assert!(shaft.attribute("marker-end").is_none());
    let marker_carrier = shaft.next_sibling_element().unwrap();
    assert_eq!(marker_carrier.attribute("d"), shaft.attribute("d"));
    assert_eq!(marker_carrier.attribute("stroke"), Some("none"));
    assert_eq!(shaft.attribute("stroke-width"), Some("4"));
    assert_eq!(
        marker_carrier.attribute("stroke-width"),
        shaft.attribute("stroke-width")
    );
    assert_eq!(marker_carrier.attribute("aria-hidden"), Some("true"));
    assert_eq!(
        marker_carrier.attribute("marker-end"),
        Some("url(#seq-main-scene-marker-0)")
    );
    assert!(marker_carrier.attribute("clip-path").is_none());
    let text = group.last_element_child().unwrap();
    assert_eq!(text.attribute("textLength"), Some("82.5"));
    assert_eq!(text.attribute("lengthAdjust"), Some("spacingAndGlyphs"));
    assert_eq!(
        text.children()
            .filter_map(|row| row.text())
            .collect::<Vec<_>>(),
        ["<check>", "Ship & verify"]
    );
    assert!(!parsed.descendants().any(|node| node.has_tag_name("check")));
}

#[test]
fn compact_scene_projects_group_effects_with_local_clip_and_exact_admission() {
    let clip = SceneBox {
        x: 2.0,
        y: 3.0,
        width: 0.000_000_5,
        height: 24.0,
    };
    let transform = SceneGroupTransform {
        columns: [[0.000_000_5, 0.25], [-0.5, 2.0]],
        translation: [7.0, -3.0],
    };
    let effects = SceneGroupEffects {
        transform: Some(transform),
        opacity: Some(0.000_000_5),
        clip: Some(clip),
    };
    let negative_zero_effects = SceneGroupEffects {
        transform: Some(SceneGroupTransform {
            columns: [[1.0, -0.0], [-0.0, 1.0]],
            translation: [-0.0, -0.000_000_5],
        }),
        opacity: Some(-0.0),
        clip: Some(SceneBox {
            x: -0.0,
            y: -0.0,
            width: -0.0,
            height: -0.0,
        }),
    };
    let items = [SceneItem::Rect(SceneRect {
        bounds: VIEW_BOX,
        radius: 0.0,
        paint: ScenePaint {
            fill: Some(INK),
            stroke: None,
        },
    })];
    let group = |effects| SceneGroup {
        id: SvgId::new("cluster"),
        role: SceneRole::Cluster,
        effects,
        interaction: None,
        items: &items,
    };
    let groups = [
        group(Some(&effects)),
        group(None),
        group(Some(&negative_zero_effects)),
        SceneGroup {
            items: &[],
            ..group(Some(&effects))
        },
    ];
    let scene_value = scene(&[], &groups);
    let budget = RenderResourcePolicy::unbounded_for_trusted_input();
    let meter = OperationWorkMeter::new(budget);
    let draw = DrawList::from_paint_scene(
        "flowchart",
        &scene_value,
        SceneEdgeLayers::default(),
        &OperationWorkMeter::new(budget),
    )
    .unwrap();
    assert_eq!(draw.groups().len(), 3);
    assert_eq!(draw.groups()[0].id.as_deref(), Some("cluster"));
    let group = draw.groups()[0].effects.unwrap();
    assert_eq!(group.transform.unwrap().columns, transform.columns);
    assert_eq!(group.opacity, effects.opacity);
    assert_eq!(group.clip.unwrap().width, clip.width);
    let svg = write_svg(&scene_value, scope(), &meter).unwrap();
    let without_empty = OperationWorkMeter::new(budget);
    assert_eq!(
        write_svg(&scene(&[], &groups[..3]), scope(), &without_empty).unwrap(),
        svg
    );
    assert_eq!(meter.used(), without_empty.used() + 1);

    let document = roxmltree::Document::parse(&svg).unwrap();
    let [clipped, sibling, zero_group] = document
        .root_element()
        .children()
        .filter(|node| node.has_tag_name("g"))
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    assert_eq!(
        clipped.attribute("transform"),
        Some("matrix(0.0000005 0.25 -0.5 2 7 -3)")
    );
    assert_eq!(clipped.attribute("opacity"), Some("0.0000005"));
    assert_eq!(
        clipped.attribute("clip-path"),
        Some("url(#seq-main-scene-group-clip-0)")
    );
    let defs = clipped.prev_sibling_element().unwrap();
    assert!(defs.has_tag_name("defs"));
    let clip = defs.first_element_child().unwrap();
    assert_eq!(clip.attribute("id"), Some("seq-main-scene-group-clip-0"));
    assert_eq!(clip.attribute("clipPathUnits"), Some("userSpaceOnUse"));
    let rect = clip.first_element_child().unwrap();
    for (name, value) in [
        ("x", "2"),
        ("y", "3"),
        ("width", "0.0000005"),
        ("height", "24"),
    ] {
        assert_eq!(rect.attribute(name), Some(value));
    }
    for name in ["transform", "opacity", "clip-path"] {
        assert_eq!(sibling.attribute(name), None);
    }
    assert_eq!(
        zero_group.attribute("transform"),
        Some("matrix(1 0 0 1 0 -0.0000005)")
    );
    assert_eq!(zero_group.attribute("opacity"), Some("0"));
    let zero_rect = document
        .descendants()
        .find(|node| node.attribute("id") == Some("seq-main-scene-group-clip-2"))
        .unwrap()
        .first_element_child()
        .unwrap();
    for name in ["x", "y", "width", "height"] {
        assert_eq!(zero_rect.attribute(name), Some("0"));
    }
    for (id, exact, name) in [
        (
            ResourceLimitId::MaxSvgElements,
            document
                .descendants()
                .filter(roxmltree::Node::is_element)
                .count(),
            "max_svg_elements",
        ),
        (ResourceLimitId::MaxSvgBytes, svg.len(), "max_svg_bytes"),
        (
            ResourceLimitId::MaxLayoutWorkUnits,
            meter.used(),
            "max_layout_work_units",
        ),
    ] {
        let capped = |max| OperationWorkMeter::new(budget.with_limit(id, max).unwrap());
        assert_eq!(
            write_svg(&scene_value, scope(), &capped(exact)).unwrap(),
            svg
        );
        assert!(matches!(
            write_svg(&scene_value, scope(), &capped(exact - 1)),
            Err(Error::ResourceLimitExceeded(error)) if error.limit == name
        ));
    }

    for (invalid_effects, reason, nonempty_work) in [
        (
            SceneGroupEffects {
                transform: Some(SceneGroupTransform {
                    translation: [0.0, f64::INFINITY],
                    ..transform
                }),
                ..effects
            },
            "non-finite group transform",
            4,
        ),
        (
            SceneGroupEffects {
                opacity: Some(1.1),
                ..effects
            },
            "invalid group opacity",
            4,
        ),
        (
            SceneGroupEffects {
                clip: Some(SceneBox {
                    height: -1.0,
                    ..VIEW_BOX
                }),
                ..effects
            },
            "negative or non-finite length",
            0,
        ),
    ] {
        for (items, group_work) in [(&items[..], nonempty_work), (&[][..], 1)] {
            let groups = [
                groups[0],
                groups[1],
                groups[2],
                SceneGroup {
                    effects: Some(&invalid_effects),
                    items,
                    ..groups[3]
                },
            ];
            let invalid_meter = OperationWorkMeter::new(budget);
            assert!(matches!(
                write_svg(&scene(&[], &groups), scope(), &invalid_meter),
                Err(Error::InvalidModel { message })
                    if message.strip_prefix("compact paint scene: ") == Some(reason)
            ));
            assert_eq!(invalid_meter.used(), without_empty.used() + group_work);
        }
    }
}

#[test]
fn compact_scene_work_and_elements_use_the_existing_meter() {
    with_sequence_paint(|scene| {
        let policy = RenderResourcePolicy::unbounded_for_trusted_input();
        let reference_meter = OperationWorkMeter::new(policy);
        write_svg(scene, scope(), &reference_meter).unwrap();
        let emit_cost = reference_meter.used();
        let meter = OperationWorkMeter::new(
            policy
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, emit_cost)
                .unwrap(),
        );
        meter.charge(1).unwrap();
        assert!(matches!(
            write_svg(scene, scope(), &meter),
            Err(Error::ResourceLimitExceeded(error)) if error.limit == "max_layout_work_units"
        ));

        let meter = OperationWorkMeter::new(
            policy
                .with_limit(ResourceLimitId::MaxSvgElements, 11)
                .unwrap(),
        );
        assert!(matches!(
            write_svg(scene, scope(), &meter),
            Err(Error::ResourceLimitExceeded(error))
                if error.limit == "max_svg_elements" && error.actual == 12
        ));
    });
}

#[test]
fn compact_scene_observes_cancellation_before_validation_and_inside_a_path() {
    let control = OperationControl::new();
    control.cancel();
    let policy = RenderResourcePolicy::unbounded_for_trusted_input();
    let meter = OperationWorkMeter::new_with_control(policy, control);
    let mut invalid_view = scene(&[], &[]);
    invalid_view.viewport.view_box.width = f64::NAN;
    assert!(matches!(
        write_svg(&invalid_view, scope(), &meter),
        Err(Error::Cancelled(error)) if error.phase == OperationPhase::Emit
    ));
    assert_eq!(meter.used(), 0);

    let control = OperationControl::new();
    let meter = OperationWorkMeter::new_with_control(policy, control.clone());
    let mut writer = SceneSvgWriter {
        out: BoundedSvgOutput::new(&meter),
        meter: &meter,
        scope: scope(),
        marker_count: 0,
        elements: 0,
        cached_font_families: None,
    };
    writer.emit(format_args!("<svg>")).unwrap();
    let mut commands = [ScenePathCommand::LineTo([1.0, 1.0]); 130];
    commands[0] = ScenePathCommand::MoveTo([0.0, 0.0]);
    control.cancel_after_checkpoints(2);
    assert!(matches!(
        writer.path_open(&commands),
        Err(Error::Cancelled(error)) if error.phase == OperationPhase::Emit
    ));
    assert_eq!(writer.out.as_str().matches('L').count(), 63);
}
