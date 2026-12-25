use super::draw_list::{DrawItem, DrawList, DrawPathCommand};
use super::*;
use crate::resources::{RenderResourcePolicy, ResourceLimitId};
use crate::svg_css::SvgDiagramIdProjection;
use merman_model::OperationControl;

fn binary_fixture() -> DrawList {
    use serde_json::json;
    let meter = OperationWorkMeter::new(RenderResourcePolicy::default());
    let mut data = with_compound_marker_scene(true, |scene, layers| {
        serde_json::to_value(DrawList::from_paint_scene("fixture", scene, layers, &meter).unwrap())
            .unwrap()
    });
    let node = with_sequence_paint(|scene| {
        serde_json::to_value(
            DrawList::from_paint_scene("sequence", scene, SceneEdgeLayers::default(), &meter)
                .unwrap(),
        )
        .unwrap()
    });
    let mut group = node["groups"][0].clone();
    let paint = group["items"][0]["paint"].clone();
    let bounds = group["items"][0]["bounds"].clone();
    let style = group["items"][1]["style"].clone();
    group["interaction"] =
        json!({"href":"https://example.org/", "target":null, "tooltip":"\u{feff}铅笔 🚀"});
    group["items"].as_array_mut().unwrap().extend([
        json!({"kind":"circle","center":[-3,4],"radius":1.5,"paint":paint}),
        json!({"kind":"ellipse","center":[1,0],"radii":[1,2],"paint":paint}),
        json!({"kind":"polygon","points":[[1,2],[3,4],[5,6]],"paint":paint}),
        json!({"kind":"textRuns","runs":[{"text":"\u{feff}铅笔 🚀","position":[-0.0,0],"dy":-1.5},
            {"text":"","position":[1,3],"dy":0}],"anchor":"end","baseline":"middle","style":style,
            "textLength":21.25,"reservedBounds":bounds}),
    ]);
    let mut path = node["groups"][1]["items"][0].clone();
    path["commands"].as_array_mut().unwrap().extend([
        json!({"op":"quadTo","control":[1,2],"end":[3,4]}),
        json!({"op":"cubicTo","control1":[1,2],"control2":[3,4],"end":[5,6]}),
        json!({"op":"arcTo","radii":[0,3],"xAxisRotationDeg":-17.5,"largeArc":true,"clockwise":false,"end":[1,2]}),
        json!({"op":"close"}),
    ]);
    path["clips"] = json!([{"kind":"rect","bounds":bounds,"radius":1},
        {"kind":"transformedRect","bounds":bounds,"transform":data["groups"][0]["effects"]["transform"]}]);
    data["groups"][0]["effects"]["clip"] = bounds;
    data["groups"][0]["items"]
        .as_array_mut()
        .unwrap()
        .push(path);
    data["groups"].as_array_mut().unwrap().push(group);
    data["edgeLayers"]["paths"]
        .as_array_mut()
        .unwrap()
        .push(json!([]));
    data["edgeLayers"]["clips"]
        .as_array_mut()
        .unwrap()
        .insert(0, json!(null));
    data["edgeLayers"]["paths"][0][0]["clip"] = json!(1);
    let mut fixed = data["markers"][0].clone();
    fixed["orient"] = json!({"angle":-45.25});
    data["markers"]
        .as_array_mut()
        .unwrap()
        .extend([fixed.clone(), fixed]);
    data["groups"][0]["items"][1]["endMarker"] = json!(3);
    data["metadata"] = json!({"title":"図 🪶","description":""});
    serde_json::from_value(data).unwrap()
}

fn binary_word(bytes: &[u8], at: usize) -> usize {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize
}

fn binary_marker_scene(slots: usize, command_count: usize) -> DrawList {
    with_compound_marker_scene(true, |source, _| {
        let mut commands = vec![ScenePathCommand::Close; command_count];
        commands[0] = ScenePathCommand::MoveTo([0.0, 0.0]);
        let parts = [SceneMarkerPart {
            commands: &commands,
            paint: source.markers[0].paint,
        }];
        let markers = vec![
            SceneMarker {
                extra_parts: &parts,
                ..source.markers[0]
            };
            slots
        ];
        let meter = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        DrawList::from_paint_scene(
            "markers",
            &scene(&markers, source.groups),
            SceneEdgeLayers::default(),
            &meter,
        )
        .unwrap()
    })
}

fn binary_window_scene(cutouts: &[kurbo::Rect], count: usize) -> DrawList {
    with_compound_marker_scene(true, |source, _| {
        let SceneItem::WindowedPath { path, window } = source.groups[0].items[0] else {
            panic!("expected windowed path")
        };
        let items = vec![
            SceneItem::WindowedPath {
                path,
                window: SceneClipWindow { cutouts, ..window },
            };
            count
        ];
        let groups = [SceneGroup {
            items: &items,
            ..source.groups[0]
        }];
        let meter = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        DrawList::from_paint_scene(
            "windows",
            &scene(source.markers, &groups),
            SceneEdgeLayers::default(),
            &meter,
        )
        .unwrap()
    })
}

fn binary_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut hex = String::new();
    for byte in bytes {
        write!(hex, "{byte:02x}").unwrap();
    }
    hex
}

#[test]
fn binary_materialization_preflights_shared_contours_and_cutouts() {
    let markers = binary_marker_scene(512, 512).to_binary().unwrap();
    let windows = binary_window_scene(&[kurbo::Rect::new(1., 1., 2., 2.); 704], 512)
        .to_binary()
        .unwrap();
    for (name, bytes) in [("markers", markers), ("windows", windows)] {
        assert!(bytes.len() < 80 * 1024);
        assert!(
            DrawList::from_binary(&bytes)
                .unwrap_err()
                .to_string()
                .contains("materialization budget")
        );
        let decoded = DrawList::from_binary_with_limit(&bytes, 80 * 1024 * 1024).unwrap();
        assert_eq!(decoded.to_binary().unwrap(), bytes);
        if std::env::var_os("MERMAN_DRAW_LIST_GOLDENS").is_some() {
            println!("AMPLIFIED {name} {}", binary_hex(&bytes));
        }
    }
}

#[test]
fn binary_work_includes_every_interned_marker_key() {
    let limited = || {
        OperationWorkMeter::new(
            RenderResourcePolicy::interactive()
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 512)
                .unwrap(),
        )
    };
    binary_marker_scene(1, 64)
        .to_binary_bounded(&limited())
        .unwrap();
    let repeated = binary_marker_scene(32, 64);
    assert!(
        matches!(repeated.to_binary_bounded(&limited()), Err(Error::ResourceLimitExceeded(error))
        if error.limit == ResourceLimitId::MaxLayoutWorkUnits.as_str())
    );
}

#[test]
fn binary_window_filters_cutouts_collapsed_by_coordinate_snapping() {
    let eps = crate::number_format::SVG_INTEGER_SNAP_EPS;
    let draw = binary_window_scene(
        &[
            kurbo::Rect::new(0., 0., eps * 0.5, 1.),
            kurbo::Rect::new(0., 0., 1., eps * 0.5),
            kurbo::Rect::new(0., 0., eps, 1.),
        ],
        1,
    );
    let DrawItem::WindowedPath { window, .. } = &draw.groups()[0].items[0] else {
        panic!("expected windowed path")
    };
    assert_eq!(window.cutouts.len(), 1);
    assert_eq!(window.cutouts[0].max, [eps, 1.]);
    let bytes = draw.to_binary().unwrap();
    assert_eq!(DrawList::from_binary(&bytes).unwrap(), draw);
    let json = serde_json::to_string(&draw).unwrap();
    assert_eq!(DrawList::from_json(&json).unwrap(), draw);
    if std::env::var_os("MERMAN_DRAW_LIST_GOLDENS").is_some() {
        println!("SNAPPED {} {json}", binary_hex(&bytes));
    }
}

#[test]
fn binary_all_primitives() {
    let draw = binary_fixture();
    let meter = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
    for drawing in [&draw, &draw.clone().into_expanded_markers(&meter).unwrap()] {
        let bytes = drawing.to_binary_bounded(&meter).unwrap();
        let json = drawing.to_json_bounded(&meter).unwrap();
        let decoded = draw_list::decode_draw_list_binary(&bytes).unwrap();
        assert_eq!(&decoded, drawing);
        assert_eq!(decoded.to_json_bounded(&meter).unwrap(), json);
        assert_eq!(decoded.to_binary().unwrap(), bytes);
        assert_eq!(drawing.to_binary().unwrap(), bytes);
        if std::env::var_os("MERMAN_DRAW_LIST_GOLDENS").is_some() {
            println!("MDLB {} {json}", binary_hex(&bytes));
        }
    }
    let bytes = draw.to_binary().unwrap();
    assert_eq!(binary_word(&bytes, 32 + 7 * 16 + 12), 3);
    assert_eq!(binary_word(&bytes, 32 + 4 * 16 + 12), 1);
}

#[test]
fn encode_paint_scene_binary_is_byte_identical_to_draw_list_roundtrip() {
    let meter = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
    for expand_markers in [false, true] {
        let options = draw_list::DrawListOptions { expand_markers };
        with_sequence_paint(|scene| {
            let reference = if expand_markers {
                DrawList::from_paint_scene_with_options(
                    "sequence",
                    scene,
                    SceneEdgeLayers::default(),
                    &draw_list::DrawListOptions {
                        expand_markers: false,
                    },
                    &meter,
                )
                .unwrap()
                .into_expanded_markers_for_binary(&meter)
                .unwrap()
                .to_binary_bounded(&meter)
                .unwrap()
            } else {
                DrawList::from_paint_scene_with_options(
                    "sequence",
                    scene,
                    SceneEdgeLayers::default(),
                    &options,
                    &meter,
                )
                .unwrap()
                .to_binary_bounded(&meter)
                .unwrap()
            };
            let direct = DrawList::encode_paint_scene_binary(
                "sequence",
                scene,
                SceneEdgeLayers::default(),
                &options,
                &meter,
            )
            .unwrap();
            assert_eq!(
                direct, reference,
                "sequence expand_markers={expand_markers}"
            );
        });
        for separate_markers in [false, true] {
            with_compound_marker_scene(separate_markers, |scene, layers| {
                let reference = if expand_markers {
                    DrawList::from_paint_scene_with_options(
                        "flowchart",
                        scene,
                        layers,
                        &draw_list::DrawListOptions {
                            expand_markers: false,
                        },
                        &meter,
                    )
                    .unwrap()
                    .into_expanded_markers_for_binary(&meter)
                    .unwrap()
                    .to_binary_bounded(&meter)
                    .unwrap()
                } else {
                    DrawList::from_paint_scene_with_options(
                        "flowchart",
                        scene,
                        layers,
                        &options,
                        &meter,
                    )
                    .unwrap()
                    .to_binary_bounded(&meter)
                    .unwrap()
                };
                let direct = DrawList::encode_paint_scene_binary(
                    "flowchart",
                    scene,
                    layers,
                    &options,
                    &meter,
                )
                .unwrap();
                assert_eq!(
                    direct, reference,
                    "compound separate_markers={separate_markers} expand_markers={expand_markers}"
                );
            });
        }
    }

    // Synthetic scene covering every SceneItem variant, dirty text normalization, and repeated styles.
    let fill = SceneColor {
        red: 12.0,
        green: 34.0,
        blue: 56.0,
        alpha: 0.75,
    };
    let stroke = SceneStroke {
        color: SceneColor {
            red: 200.0,
            green: 100.0,
            blue: 50.0,
            alpha: 1.0,
        },
        width: 1.5,
        dash: Some([4.0, 2.0]),
        line_cap: SceneLineCap::Round,
        line_join: SceneLineJoin::Bevel,
    };
    let paint = ScenePaint {
        fill: Some(fill),
        stroke: Some(stroke),
    };
    let families = [
        SceneFontFamily::Named("Trebuchet MS"),
        SceneFontFamily::Generic(GenericFontFamily::SansSerif),
    ];
    let text_style = SceneTextStyle {
        families: &families,
        size: 16.0,
        weight: Some(600),
        style: FontStyle::Italic,
        fill,
    };
    let bounds = SceneBox {
        x: 1.0,
        y: 2.0,
        width: 40.0,
        height: 20.0,
    };
    let clip_box = SceneBox {
        x: 0.0,
        y: 0.0,
        width: 100.0,
        height: 100.0,
    };
    let commands = [
        ScenePathCommand::MoveTo([0.0, 0.0]),
        ScenePathCommand::LineTo([10.5, 0.0]),
        ScenePathCommand::QuadTo {
            control: [15.0, 5.0],
            end: [20.0, 10.0],
        },
        ScenePathCommand::CubicTo {
            control1: [21.0, 11.0],
            control2: [22.0, 12.0],
            end: [23.0, 13.0],
        },
        ScenePathCommand::ArcTo {
            radii: [5.0, 3.0],
            x_axis_rotation_deg: -15.5,
            large_arc: true,
            clockwise: false,
            end: [30.0, 20.0],
        },
        ScenePathCommand::Close,
    ];
    let marker_cmds = [
        ScenePathCommand::MoveTo([0.0, 0.0]),
        ScenePathCommand::LineTo([10.0, 5.0]),
        ScenePathCommand::Close,
    ];
    let marker = SceneMarker {
        view_box: Some(bounds),
        reference: [5.0, 5.0],
        width: 10.0,
        height: 10.0,
        units: SceneMarkerUnits::UserSpaceOnUse,
        orient: SceneMarkerOrient::Angle(-45.25),
        round_stroke: true,
        commands: &marker_cmds,
        paint,
        extra_parts: &[],
        overflow_visible: Some(true),
    };
    let markers = [marker, marker];
    let poly_pts = [[0.0, 0.0], [10.0, 0.0], [5.0, 10.0]];
    let runs = [
        SceneTextRun {
            text: "Line 1\r\n\0\u{fffe}OK",
            position: [5.0, 10.0],
            dy: 0.0,
        },
        SceneTextRun {
            text: "Line 2",
            position: [5.0, 24.0],
            dy: 1.5,
        },
    ];
    let items = [
        SceneItem::Rect(SceneRect {
            bounds,
            radius: 4.0,
            paint,
        }),
        SceneItem::Circle(SceneCircle {
            center: [10.0, 10.0],
            radius: 5.0,
            paint,
        }),
        SceneItem::Ellipse(SceneEllipse {
            center: [20.0, 20.0],
            radii: [6.0, 4.0],
            paint,
        }),
        SceneItem::Polygon(ScenePolygon {
            points: &poly_pts,
            offset: [1.5, -2.5],
            paint,
        }),
        SceneItem::Path(ScenePath {
            commands: &commands,
            paint,
            start_marker: Some(SceneMarkerRef(0)),
            end_marker: Some(SceneMarkerRef(1)),
        }),
        SceneItem::Text(SceneText {
            text: "Node A",
            position: [12.0, 14.0],
            dy: 0.0,
            anchor: SceneTextAnchor::Middle,
            baseline: SceneTextBaseline::Central,
            style: text_style,
            reserved_bounds: Some(bounds),
        }),
        SceneItem::Text(SceneText {
            text: "Node B\r\n\u{ffff}!",
            position: [12.0, 34.0],
            dy: 0.5,
            anchor: SceneTextAnchor::Middle,
            baseline: SceneTextBaseline::Central,
            style: text_style,
            reserved_bounds: None,
        }),
        #[cfg(feature = "lean-text-layout")]
        SceneItem::TextWithFontStack {
            text: SceneText {
                text: "Custom stack",
                position: [12.0, 54.0],
                dy: 0.0,
                anchor: SceneTextAnchor::Start,
                baseline: SceneTextBaseline::Alphabetic,
                style: text_style,
                reserved_bounds: None,
            },
            font_family: "'Fira Code', monospace",
        },
        SceneItem::TextRuns(SceneTextRuns {
            runs: &runs,
            anchor: SceneTextAnchor::End,
            baseline: SceneTextBaseline::Middle,
            style: text_style,
            text_length: Some(42.5),
            reserved_bounds: Some(bounds),
        }),
    ];
    let viewport_items = [
        SceneItem::ViewportRect {
            rect: SceneRect {
                bounds,
                radius: 0.0,
                paint,
            },
            clip: clip_box,
        },
        SceneItem::ViewportPath {
            path: ScenePath {
                commands: &commands,
                paint,
                start_marker: None,
                end_marker: None,
            },
            clip: clip_box,
        },
    ];
    let interaction = SceneInteraction {
        owner_id: "node-1",
        href: Some("https://example.org"),
        target: Some("_blank"),
        tooltip: Some("Tooltip"),
    };
    let effects = SceneGroupEffects {
        transform: Some(SceneGroupTransform {
            columns: [[1.0, 0.0], [0.0, 1.0]],
            translation: [5.0, -5.0],
        }),
        opacity: Some(0.9),
        clip: None,
    };
    let groups = [
        SceneGroup {
            id: None,
            role: SceneRole::Node,
            effects: Some(&effects),
            interaction: Some(&interaction),
            items: &items,
        },
        SceneGroup {
            id: None,
            role: SceneRole::Node,
            effects: None,
            interaction: None,
            items: &viewport_items,
        },
        SceneGroup {
            id: None,
            role: SceneRole::Annotation,
            effects: None,
            interaction: None,
            items: &[],
        },
    ];
    let full_scene = PaintScene {
        viewport: SceneViewport {
            view_box: clip_box,
            width: 100.0,
            height: 100.0,
            canvas: Some(fill),
        },
        metadata: SceneMetadata {
            title: Some("Title\r\n\0Line"),
            description: Some("Desc"),
        },
        markers: &markers,
        groups: &groups,
    };
    let options = draw_list::DrawListOptions {
        expand_markers: false,
    };
    let reference = DrawList::from_paint_scene_with_options(
        "synthetic",
        &full_scene,
        SceneEdgeLayers::default(),
        &options,
        &meter,
    )
    .unwrap()
    .to_binary_bounded(&meter)
    .unwrap();
    let direct = DrawList::encode_paint_scene_binary(
        "synthetic",
        &full_scene,
        SceneEdgeLayers::default(),
        &options,
        &meter,
    )
    .unwrap();
    assert_eq!(direct, reference);
}

#[test]
fn binary_exact_ceiling_and_cancellation() {
    let draw = binary_fixture();
    let bytes = draw.to_binary().unwrap();
    let meter = |limit| {
        OperationWorkMeter::new(
            RenderResourcePolicy::interactive()
                .with_limit(ResourceLimitId::MaxLayoutJsonBytes, limit)
                .unwrap(),
        )
    };
    assert_eq!(draw.to_binary_bounded(&meter(bytes.len())).unwrap(), bytes);
    let limited = RenderResourcePolicy::interactive()
        .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 1)
        .unwrap();
    assert!(matches!(
        draw.to_binary_bounded(&OperationWorkMeter::new(limited)),
        Err(Error::ResourceLimitExceeded(error))
            if error.limit == ResourceLimitId::MaxLayoutWorkUnits.as_str()
    ));
    let result = draw.to_binary_bounded(&meter(bytes.len() - 1));
    assert!(matches!(result, Err(Error::ResourceLimitExceeded(error))
        if error.limit == ResourceLimitId::MaxLayoutJsonBytes.as_str() && error.actual == bytes.len()));
    let cancelled = meter(1);
    cancelled.control().cancel();
    assert!(matches!(
        draw.to_binary_bounded(&cancelled),
        Err(Error::Cancelled(_))
    ));
}

#[test]
fn binary_rejects_malformed_records_and_every_truncation() {
    let bytes = binary_fixture().to_binary().unwrap();
    for end in 0..bytes.len() {
        assert!(
            DrawList::from_binary(&bytes[..end]).is_err(),
            "truncated at {end}"
        );
    }
    let start = |section: usize| binary_word(&bytes, 36 + section * 16);
    let length = |section: usize| binary_word(&bytes, 40 + section * 16);
    let pool = |section: usize| start(section) + (binary_word(&bytes, 44 + section * 16) + 1) * 4;
    let reject = |offset: usize, replacement: &[u8]| {
        let mut corrupt = bytes.clone();
        corrupt[offset..offset + replacement.len()].copy_from_slice(replacement);
        assert_ne!(corrupt, bytes);
        assert!(
            DrawList::from_binary(&corrupt).is_err(),
            "corruption at {offset}"
        );
    };
    for at in [
        0,
        4,
        6,
        8,
        12,
        16,
        20,
        24,
        28,
        32,
        34,
        36,
        40,
        44,
        52,
        56,
        60,
        start(0),
        start(1),
        start(8) + 24,
        start(10) + 4,
        pool(9) + 12,
        pool(13) + 8,
    ] {
        reject(at, &u32::MAX.to_le_bytes());
    }
    reject(52, &(start(0) as u32).to_le_bytes());
    reject(52, &((start(1) + 1) as u32).to_le_bytes());
    reject(pool(1), &[0xff]);
    reject(start(0) + length(0), &[1]);
    reject(start(2), &f64::NAN.to_le_bytes());
    reject(start(11), &f64::INFINITY.to_le_bytes());
    reject(start(10), &[6]);
    reject(start(10), &[2]);
    reject(start(10) + 1, &[1]);
    reject(start(10) + 2, &[1]);
    reject(start(10) + 9, &[4]);
    reject(start(3) + 12, &[1]);
    reject(pool(13) + 8, &[0]);
    // A deterministic mutation at every byte must either fail or survive a second round trip.
    let mut mutated = bytes.clone();
    let mut accepted = String::new();
    for i in 0..bytes.len() {
        mutated[i] ^= 0x80;
        if let Ok(decoded) = DrawList::from_binary(&mutated) {
            assert_eq!(
                DrawList::from_binary(&decoded.to_binary().unwrap()).unwrap(),
                decoded
            );
            accepted.push('1');
        } else {
            accepted.push('0');
        }
        mutated[i] ^= 0x80;
    }
    if std::env::var_os("MERMAN_DRAW_LIST_GOLDENS").is_some() {
        println!("MUTATIONS {accepted}");
    }
}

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

pub(super) fn scope() -> SvgId<'static> {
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

pub(super) fn scene<'a>(
    markers: &'a [SceneMarker<'a>],
    groups: &'a [SceneGroup<'a>],
) -> PaintScene<'a> {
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

pub(super) fn with_sequence_paint<T>(run: impl FnOnce(&PaintScene<'_>) -> T) -> T {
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
        assert_eq!(shaft.attribute("d"), Some("M16 30H80"));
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
    assert_eq!(path.attribute("d"), Some("M0 0Q4 2 8 0A4 2-32.5 0 1 0 0Z"));

    let elements = parsed
        .descendants()
        .filter(roxmltree::Node::is_element)
        .count();
    assert_eq!(
        meter.used(),
        elements + 2 + 3 + commands.len() + 3 * items.len()
    );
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
            .filter(|node| node.has_tag_name("path") && node.attribute("d") == Some("M0 10H40"))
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
            // Reuses group 0's deduplicated <clipPath> (1 lookup work unit + 1 <g> element).
            2,
        ),
        (
            SceneGroupEffects {
                opacity: Some(1.1),
                ..effects
            },
            "invalid group opacity",
            2,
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
fn svg_writer_deduplicates_identical_group_clips() {
    let clip_a = SceneBox {
        x: 0.0,
        y: -0.0,
        width: 700.0,
        height: 500.0,
    };
    let clip_a_same = SceneBox {
        x: -0.0,
        y: 0.0,
        width: 700.0,
        height: 500.0,
    };
    let clip_b = SceneBox {
        x: 10.0,
        y: 10.0,
        width: 300.0,
        height: 200.0,
    };
    let effects_a = SceneGroupEffects {
        clip: Some(clip_a),
        ..Default::default()
    };
    let effects_a_same = SceneGroupEffects {
        clip: Some(clip_a_same),
        ..Default::default()
    };
    let effects_b = SceneGroupEffects {
        clip: Some(clip_b),
        ..Default::default()
    };
    let items = [SceneItem::Rect(SceneRect {
        bounds: SceneBox {
            x: 1.0,
            y: 2.0,
            width: 10.0,
            height: 20.0,
        },
        radius: 0.0,
        paint: ScenePaint {
            fill: Some(INK),
            stroke: None,
        },
    })];
    let groups = [
        SceneGroup {
            id: SvgId::new("a0"),
            role: SceneRole::Node,
            effects: Some(&effects_a),
            interaction: None,
            items: &items,
        },
        SceneGroup {
            id: SvgId::new("a1"),
            role: SceneRole::Node,
            effects: Some(&effects_a_same),
            interaction: None,
            items: &items,
        },
        SceneGroup {
            id: SvgId::new("b0"),
            role: SceneRole::Node,
            effects: Some(&effects_b),
            interaction: None,
            items: &items,
        },
    ];
    let meter = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
    let svg = write_svg(&scene(&[], &groups), scope(), &meter).unwrap();
    let doc = roxmltree::Document::parse(&svg).unwrap();
    let clip_paths: Vec<_> = doc
        .descendants()
        .filter(|node| node.has_tag_name("clipPath"))
        .collect();
    assert_eq!(
        clip_paths.len(),
        2,
        "identical clips must share one <clipPath>"
    );
    let g_clips: Vec<_> = doc
        .descendants()
        .filter(|node| node.has_tag_name("g"))
        .map(|node| node.attribute("clip-path"))
        .collect();
    assert_eq!(
        g_clips,
        vec![
            Some("url(#seq-main-scene-group-clip-0)"),
            Some("url(#seq-main-scene-group-clip-0)"),
            Some("url(#seq-main-scene-group-clip-2)"),
        ]
    );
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

fn compact_group<'a>(items: &'a [SceneItem<'a>]) -> SceneGroup<'a> {
    SceneGroup {
        id: None,
        role: SceneRole::Edge,
        effects: None,
        interaction: None,
        items,
    }
}

fn compact_test_svg(scene: &PaintScene<'_>) -> String {
    write_svg(
        scene,
        scope(),
        &OperationWorkMeter::new(RenderResourcePolicy::default()),
    )
    .unwrap()
}

#[test]
fn compact_scene_hoists_typography_but_keeps_baselines_on_text() {
    let families = [SceneFontFamily::Named("A & B")];
    let style = SceneTextStyle {
        families: &families,
        size: 16.0,
        weight: Some(600),
        style: FontStyle::Italic,
        fill: INK,
    };
    let runs = [
        SceneTextRun {
            text: "one",
            position: [10.0, 15.0],
            dy: 0.0,
        },
        SceneTextRun {
            text: "two",
            position: [10.0, 30.0],
            dy: 0.0,
        },
    ];
    let multiline = SceneTextRuns {
        runs: &runs,
        anchor: SceneTextAnchor::Middle,
        baseline: SceneTextBaseline::Central,
        style,
        text_length: None,
        reserved_bounds: None,
    };
    let items = [
        SceneItem::TextRuns(multiline),
        SceneItem::TextRuns(SceneTextRuns {
            baseline: SceneTextBaseline::Middle,
            ..multiline
        }),
        SceneItem::Text(SceneText {
            text: "three",
            position: [10.0, 45.0],
            dy: 0.0,
            anchor: SceneTextAnchor::End,
            baseline: SceneTextBaseline::Alphabetic,
            style: SceneTextStyle {
                families: &[SceneFontFamily::Generic(GenericFontFamily::Monospace)],
                size: 12.5,
                weight: Some(400),
                style: FontStyle::Normal,
                fill: CANVAS,
            },
            reserved_bounds: None,
        }),
    ];
    let svg = compact_test_svg(&scene(&[], &[compact_group(&items)]));
    let xml = roxmltree::Document::parse(&svg).unwrap();
    let group = xml.root_element().last_element_child().unwrap();
    let [central, middle, alphabetic] = group
        .children()
        .filter(roxmltree::Node::is_element)
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    for (attribute, shared, override_value) in [
        ("font-family", r#""A & B""#, "monospace"),
        ("font-size", "16px", "12.5px"),
        ("font-style", "italic", "normal"),
        ("font-weight", "600", "400"),
        ("text-anchor", "middle", "end"),
        ("fill", "#0E2037", "#FAFAFF"),
    ] {
        assert_eq!(group.attribute(attribute), Some(shared));
        assert_eq!(central.attribute(attribute), None);
        assert_eq!(middle.attribute(attribute), None);
        assert_eq!(alphabetic.attribute(attribute), Some(override_value));
    }
    for attribute in ["dominant-baseline", "alignment-baseline"] {
        assert_eq!(group.attribute(attribute), None);
        assert_eq!(central.attribute(attribute), Some("central"));
        assert_eq!(middle.attribute(attribute), Some("middle"));
        assert_eq!(alphabetic.attribute(attribute), Some("alphabetic"));
        assert!(
            central
                .children()
                .all(|span| span.has_tag_name("tspan") && span.attribute(attribute).is_none())
        );
    }
    assert_eq!(alphabetic.attribute("fill-opacity"), Some("0.5"));

    let SceneItem::Text(mut last) = items[2] else {
        unreachable!();
    };
    last.style.weight = None;
    let items = [items[0], items[1], SceneItem::Text(last)];
    let svg = compact_test_svg(&scene(&[], &[compact_group(&items)]));
    let xml = roxmltree::Document::parse(&svg).unwrap();
    let group = xml.root_element().last_element_child().unwrap();
    assert_eq!(group.attribute("font-weight"), None);
    assert_eq!(
        group
            .first_element_child()
            .unwrap()
            .attribute("font-weight"),
        Some("600")
    );
    assert_eq!(
        group.last_element_child().unwrap().attribute("font-weight"),
        None
    );
}

#[test]
fn compact_scene_hoists_markers_only_for_pure_identically_marked_paths() {
    with_sequence_paint(|original| {
        let SceneItem::Path(mut path) = original.groups[2].items[0] else {
            unreachable!();
        };
        path.paint.stroke = Some(SceneStroke::new(INK, 1.5));
        path.start_marker = path.end_marker;
        let marked = SceneItem::Path(path);
        let pure = [marked, marked, marked];
        let rect = original.groups[0].items[0];
        let unmarked = SceneItem::Path(ScenePath {
            start_marker: None,
            end_marker: None,
            ..path
        });
        let windowed = SceneItem::WindowedPath {
            path,
            window: SceneClipWindow {
                frame: kurbo::Rect::new(0.0, 0.0, 80.0, 60.0),
                cutouts: &[kurbo::Rect::new(25.0, 25.0, 37.0, 35.0)],
                circle_cutouts: &[],
                separate_markers: true,
            },
        };
        let with_rect = [marked, marked, rect];
        let with_unmarked = [marked, marked, unmarked];
        let with_window = [marked, marked, windowed];
        for (items, should_hoist) in [
            (&pure, true),
            (&with_rect, false),
            (&with_unmarked, false),
            (&with_window, false),
        ] {
            let group = compact_group(items);
            let svg = compact_test_svg(&scene(original.markers, &[group]));
            let xml = roxmltree::Document::parse(&svg).unwrap();
            let group = xml.root_element().last_element_child().unwrap();
            let first = group.first_element_child().unwrap();
            for attribute in ["marker-start", "marker-end"] {
                let marker = Some("url(#seq-main-scene-marker-0)");
                assert_eq!(
                    group.attribute(attribute),
                    if should_hoist { marker } else { None }
                );
                assert_eq!(
                    first.attribute(attribute),
                    if should_hoist { None } else { marker }
                );
            }
            if should_hoist {
                assert_eq!(group.attribute("fill"), Some("none"));
                assert_eq!(group.attribute("stroke"), Some("#0E2037"));
                assert_eq!(group.attribute("stroke-width"), Some("1.5"));
                assert!(group.children().all(|child| child.attributes().len() == 1
                    && child.attribute("d") == Some("M16 30H80")));
            }
        }

        let group = compact_group(&pure);
        let svg = write_svg_with_edge_layers(
            &scene(original.markers, &[group]),
            scope(),
            &OperationWorkMeter::new(RenderResourcePolicy::default()),
            SceneEdgeLayers {
                clips: &[Some(SceneSurfaceClip {
                    bounds: VIEW_BOX,
                    radius: 0.0,
                })],
                paths: &[
                    &[],
                    &[SceneEdgeLayer {
                        clip: 0,
                        color: CANVAS,
                        start_marker: None,
                        end_marker: None,
                    }],
                    &[],
                ],
            },
        )
        .unwrap();
        let xml = roxmltree::Document::parse(&svg).unwrap();
        let group = xml.root_element().last_element_child().unwrap();
        assert_eq!(group.attribute("marker-end"), None);
        let overlay = group
            .children()
            .find(|child| child.has_tag_name("g"))
            .unwrap();
        assert_eq!(
            overlay
                .first_element_child()
                .unwrap()
                .attribute("marker-end"),
            None
        );
        assert_eq!(
            overlay.first_element_child().unwrap().attribute("stroke"),
            Some("#FAFAFF")
        );
    });
}

#[test]
fn compact_scene_overrides_inherited_paint_and_preserves_marker_width() {
    with_sequence_paint(|original| {
        let SceneItem::Path(path) = original.groups[2].items[0] else {
            unreachable!();
        };
        let translucent = ScenePath {
            paint: ScenePaint {
                fill: Some(CANVAS),
                stroke: Some(SceneStroke::new(CANVAS, 2.0)),
            },
            ..path
        };
        let opaque = ScenePath {
            paint: ScenePaint {
                fill: Some(SceneColor {
                    alpha: 1.0,
                    ..CANVAS
                }),
                stroke: Some(SceneStroke::new(
                    SceneColor {
                        alpha: 1.0,
                        ..CANVAS
                    },
                    2.0,
                )),
            },
            ..path
        };
        let unpainted = ScenePath {
            paint: ScenePaint {
                fill: None,
                stroke: None,
            },
            ..path
        };
        let items = [translucent, opaque, unpainted, translucent, translucent].map(SceneItem::Path);
        let svg = compact_test_svg(&scene(original.markers, &[compact_group(&items)]));
        let xml = roxmltree::Document::parse(&svg).unwrap();
        let group = xml.root_element().last_element_child().unwrap();
        assert_eq!(group.attribute("fill"), Some("#FAFAFF"));
        assert_eq!(group.attribute("stroke"), Some("#FAFAFF"));
        assert_eq!(group.attribute("stroke-width"), Some("2"));
        assert_eq!(group.attribute("fill-opacity"), None);
        assert_eq!(group.attribute("stroke-opacity"), None);
        let children: Vec<_> = group.children().collect();
        for (attribute, opacity) in [("fill", "fill-opacity"), ("stroke", "stroke-opacity")] {
            assert_eq!(children[0].attribute(opacity), Some("0.5"));
            assert_eq!(children[1].attribute(opacity), None);
            assert_eq!(children[2].attribute(attribute), Some("none"));
        }
        assert_eq!(children[2].attribute("stroke-width"), Some("1"));
    });
}

#[test]
fn compact_scene_marker_and_clip_ids_are_document_scoped() {
    with_compound_marker_scene(true, |scene, layers| {
        let svg = |id| {
            write_svg_with_edge_layers(
                scene,
                SvgId::new(id).unwrap(),
                &OperationWorkMeter::new(RenderResourcePolicy::default()),
                layers,
            )
            .unwrap()
        };
        let document = format!("<page>{}{}</page>", svg("diagram-a"), svg("diagram-b"));
        let xml = roxmltree::Document::parse(&document).unwrap();
        let mut ids = std::collections::HashSet::new();
        for svg in xml.root_element().children() {
            let root = svg.attribute("id").unwrap();
            let prefix = format!("{root}-");
            let elements = svg.descendants().filter(roxmltree::Node::is_element);
            for id in elements.clone().filter_map(|node| node.attribute("id")) {
                assert!(ids.insert(id), "duplicate id {id}");
            }
            for (attribute, tag) in [
                ("marker-start", "marker"),
                ("marker-end", "marker"),
                ("clip-path", "clipPath"),
                ("mask", "mask"),
            ] {
                let mut found = false;
                for reference in elements
                    .clone()
                    .filter_map(|node| node.attribute(attribute))
                {
                    let id = reference
                        .strip_prefix("url(#")
                        .unwrap()
                        .strip_suffix(')')
                        .unwrap();
                    assert!(id.starts_with(&prefix));
                    assert!(
                        elements
                            .clone()
                            .any(|node| node.has_tag_name(tag) && node.attribute("id") == Some(id))
                    );
                    found = true;
                }
                assert!(found, "missing {attribute}");
            }
        }
    });
}

#[test]
fn compact_scene_path_shorthand_preserves_geometry_and_exact_decimals() {
    use ScenePathCommand::*;
    let commands = [
        MoveTo([2.0, -3.0]),
        LineTo([5.0, -3.0]),
        LineTo([5.0, -6.0]),
        QuadTo {
            control: [-7.0, 9.0],
            end: [8.0, -6.0],
        },
        LineTo([9.0, -6.0]),
        CubicTo {
            control1: [10.0, -1.0],
            control2: [-2.0, -3.0],
            end: [-4.0, 10.0],
        },
        LineTo([-4.0, 8.0]),
        ArcTo {
            radii: [12.0, 8.0],
            x_axis_rotation_deg: -30.0,
            large_arc: false,
            clockwise: true,
            end: [-8.0, -9.0],
        },
        LineTo([-9.0, -9.0]),
        Close,
        LineTo([0.0, -3.0]),
        MoveTo([1.25, -0.000_000_001]),
        LineTo([1.234_567_890_123_45, -0.000_000_001]),
    ];
    let path = SceneItem::Path(ScenePath {
        commands: &commands,
        paint: ScenePaint {
            fill: None,
            stroke: None,
        },
        start_marker: None,
        end_marker: None,
    });
    let svg = compact_test_svg(&scene(&[], &[compact_group(&[path])]));
    let xml = roxmltree::Document::parse(&svg).unwrap();
    let data = xml
        .descendants()
        .find_map(|node| node.attribute("d"))
        .unwrap();
    assert_eq!(
        data,
        "M2-3H5V-6Q-7 9 8-6H9C10-1-2-3-4 10V8A12 8-30 0 1-8-9H-9ZH0M1.25 0H1.23456789012345"
    );
    let original = "M2 -3 L5 -3 L5 -6 Q-7 9 8 -6 L9 -6 C10 -1 -2 -3 -4 10 L-4 8 A12 8 -30 0 1 -8 -9 L-9 -9 Z L0 -3 M1.25 0 L1.23456789012345 0";
    assert_eq!(
        kurbo::BezPath::from_svg(data).unwrap(),
        kurbo::BezPath::from_svg(original).unwrap()
    );
}

#[test]
fn compact_scene_shrinks_a_500_node_chain_without_changing_element_order() {
    with_sequence_paint(|original| {
        let [SceneItem::Rect(rect), SceneItem::Text(label)] = original.groups[0].items else {
            unreachable!();
        };
        let nodes: Vec<_> = (0..500)
            .flat_map(|index| {
                let x = f64::from(index) * 40.0;
                [
                    SceneItem::Rect(SceneRect {
                        bounds: SceneBox { x, ..rect.bounds },
                        ..*rect
                    }),
                    SceneItem::Text(SceneText {
                        text: "Node",
                        position: [x + 16.0, 8.0],
                        ..*label
                    }),
                ]
            })
            .collect();
        let commands: Vec<_> = (0..499)
            .map(|index| {
                let x = f64::from(index) * 40.0;
                [
                    ScenePathCommand::MoveTo([x + 32.0, 8.0]),
                    ScenePathCommand::LineTo([x + 40.0, 8.0]),
                ]
            })
            .collect();
        let edges: Vec<_> = commands
            .iter()
            .map(|commands| {
                SceneItem::Path(ScenePath {
                    commands,
                    paint: ScenePaint {
                        fill: None,
                        stroke: Some(SceneStroke::new(INK, 1.5)),
                    },
                    start_marker: None,
                    end_marker: Some(SceneMarkerRef(0)),
                })
            })
            .collect();
        let groups = [
            compact_group(&edges),
            SceneGroup {
                role: SceneRole::Node,
                ..compact_group(&nodes)
            },
        ];
        let mut scene = scene(original.markers, &groups);
        scene.viewport.view_box.width = 20_000.0;
        scene.viewport.width = scene.viewport.view_box.width;
        let svg = compact_test_svg(&scene);
        assert!(svg.len() < 125_000, "{} bytes", svg.len());
        let xml = roxmltree::Document::parse(&svg).unwrap();
        let nodes = xml.root_element().last_element_child().unwrap();
        let edges = nodes.prev_sibling_element().unwrap();
        assert_eq!(edges.children().count(), 499);
        assert!(
            edges
                .children()
                .all(|path| path.has_tag_name("path") && path.attributes().len() == 1)
        );
        assert_eq!(nodes.children().count(), 1000);
        assert!(
            nodes
                .children()
                .enumerate()
                .all(
                    |(index, node)| node.has_tag_name(if index.is_multiple_of(2) {
                        "rect"
                    } else {
                        "text"
                    })
                )
        );
    });
}
