use merman_model::{
    OperationControl,
    families::radar::{RadarAxis, RadarCurve, RadarOptions},
    family::DiagramFamilyId,
    presentation::PresentationConfig,
};
use merman_render_core::{
    Error,
    paint_scene::draw_list::{
        DrawFontFamily, DrawItem, DrawList, DrawPathCommand, DrawTextAnchor, DrawTextBaseline,
    },
    resources::{RenderResourcePolicy, ResourceLimitId},
    svg_css::SvgId,
    svg_output::SvgOutputProfile,
    text::{DeterministicTextMeasurer, TextMetrics, TextStyle},
};
use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};
use serde_json::json;

use super::*;
use crate::radar::{
    RadarSvgContext, prepare_radar_diagram, render_radar_svg,
    test_support::{FALLBACK_C_SCALE, presentation_config},
};

fn radar(graticule: &str, axes: usize, entries: &[&[f64]]) -> RadarDiagramModel {
    RadarDiagramModel {
        axes: ["Top", "Right", "Bottom", "Left"]
            .into_iter()
            .take(axes)
            .map(|label| RadarAxis {
                name: label.into(),
                label: label.into(),
            })
            .collect(),
        curves: entries
            .iter()
            .enumerate()
            .map(|(index, entries)| RadarCurve {
                name: format!("curve{index}"),
                label: format!("Series {}", index + 1),
                entries: entries.to_vec(),
            })
            .collect(),
        options: RadarOptions {
            show_legend: true,
            ticks: 2.0,
            min: 0.0,
            max: Some(4.0),
            graticule: graticule.into(),
        },
        ..Default::default()
    }
}

fn prepare(
    model: &RadarDiagramModel,
    config: &PresentationConfig,
) -> (RadarDiagramLayout, RadarStyle) {
    prepare_radar_diagram(
        model,
        config,
        None,
        &FALLBACK_C_SCALE,
        &OperationWorkMeter::new(RenderResourcePolicy::interactive()),
    )
    .unwrap()
}

fn draw_list(
    layout: &RadarDiagramLayout,
    model: &RadarDiagramModel,
    style: &RadarStyle,
    title: Option<&str>,
    measurer: &dyn TextMeasurer,
) -> Result<DrawList> {
    let meter = OperationWorkMeter::new(RenderResourcePolicy::interactive());
    with_radar_compact_scene(
        layout,
        model,
        style,
        title,
        measurer,
        &RootViewportContext::new(DiagramFamilyId::RADAR, "radar-test").with_canvas_padding(8.0),
        None,
        &meter,
        |scene| DrawList::from_paint_scene("radar", scene, Default::default(), &meter),
    )
}

#[test]
fn polygon_grid_and_linear_curve_keep_their_paint_order_and_fill_opacity() {
    let mut model = radar("polygon", 4, &[&[4.0, 3.0, 2.0, 1.0]]);
    model.acc_title = Some("Radar summary".into());
    model.acc_descr = Some("Four measures".into());
    model.title = Some("  Assessment  ".into());
    let config = presentation_config(json!({
        "radar": {
            "width": 400, "height": 320, "graticuleColor": "rgba(48, 64, 80, .8)",
            "graticuleOpacity": 0.25, "curveOpacity": 0.4, "curveStrokeWidth": 3,
            "legendFontSize": 14, "axisLabelFontSize": 13, "axisColor": "#445566",
            "useMaxWidth": false
        },
        "themeVariables": {"cScale0": "#123456", "textColor": "#333333", "titleColor": "#112233"}
    }));
    let (layout, style) = prepare(&model, &config);
    let draw = draw_list(
        &layout,
        &model,
        &style,
        Some("Frontmatter"),
        &DeterministicTextMeasurer::default(),
    )
    .unwrap();
    assert_eq!(draw.schema_version(), 1);
    assert_eq!(draw.metadata().title.as_deref(), model.acc_title.as_deref());
    assert_eq!(
        draw.metadata().description.as_deref(),
        model.acc_descr.as_deref()
    );
    let [grid, top, right, bottom, left, curve, legend, title] = draw.groups() else {
        panic!("unexpected Radar groups");
    };
    for (item, r) in grid.items.iter().zip([80.0, 160.0]) {
        let DrawItem::Polygon { points, paint } = item else {
            panic!("expected a polygon graticule");
        };
        assert_eq!(points, &[[0.0, -r], [r, 0.0], [0.0, r], [-r, 0.0]]);
        assert_eq!(paint.fill.unwrap().alpha, 0.2);
        assert_eq!(paint.stroke.unwrap().color.alpha, 0.8);
    }
    for (group, expected, anchor, baseline) in [
        (
            top,
            "Top",
            DrawTextAnchor::Middle,
            DrawTextBaseline::Alphabetic,
        ),
        (
            right,
            "Right",
            DrawTextAnchor::Start,
            DrawTextBaseline::Central,
        ),
        (
            bottom,
            "Bottom",
            DrawTextAnchor::Middle,
            DrawTextBaseline::Alphabetic,
        ),
        (left, "Left", DrawTextAnchor::End, DrawTextBaseline::Central),
    ] {
        let [DrawItem::Path(path), DrawItem::Text(text)] = group.items.as_slice() else {
            panic!("expected a line and its label");
        };
        assert_eq!(path.commands.len(), 2);
        assert_eq!(path.paint.stroke.unwrap().width, 2.0);
        assert_eq!(text.text, expected);
        assert_eq!(text.anchor, anchor);
        assert_eq!(text.baseline, baseline);
        assert_eq!(text.style.size, 13.0);
        assert_eq!(text.style.fill.red, 68.0);
        if expected == "Right" {
            assert_eq!(text.position, [172.0, 0.0]);
        }
    }
    let [DrawItem::Polygon { points, paint }] = curve.items.as_slice() else {
        panic!("expected a linear closed curve");
    };
    assert_eq!(
        points,
        &[[0.0, -160.0], [120.0, 0.0], [0.0, 80.0], [-40.0, 0.0]]
    );
    assert_eq!(paint.fill.unwrap().alpha, 0.4);
    assert_eq!(paint.stroke.unwrap().color.alpha, 1.0);
    assert_eq!(paint.stroke.unwrap().width, 3.0);
    let [DrawItem::Rect { paint, .. }, DrawItem::Text(text)] = legend.items.as_slice() else {
        panic!("expected the legend swatch and text");
    };
    assert_eq!(paint.fill.unwrap().alpha, 0.4);
    assert_eq!(paint.stroke.unwrap().width, 1.0);
    assert_eq!(paint.stroke.unwrap().color.alpha, 1.0);
    assert_eq!(text.style.size, 14.0);
    let [DrawItem::Text(text)] = title.items.as_slice() else {
        panic!("expected title");
    };
    assert_eq!(text.text, "Assessment");
    assert_eq!(text.style.fill.red, 17.0);

    let diagram_id = SvgId::new("radar-test").unwrap();
    let meter = OperationWorkMeter::new(RenderResourcePolicy::interactive());
    let svg = render_radar_svg(
        &layout,
        &model,
        &style,
        config.as_value(),
        Some("Frontmatter"),
        &RadarSvgContext {
            diagram_id,
            viewport: RootViewportContext::new(DiagramFamilyId::RADAR, diagram_id)
                .with_canvas_padding(8.0),
            work_meter: &meter,
        },
    )
    .unwrap();
    let document = roxmltree::Document::parse(&svg).unwrap();
    let view = draw.viewport().view_box;
    assert_eq!(
        document.root_element().attribute("viewBox").unwrap(),
        format!("{} {} {} {}", view.x, view.y, view.width, view.height)
    );
}

#[test]
fn circular_grid_and_tension_curve_project_closed_cubics() {
    use DrawPathCommand::{Close, CubicTo, MoveTo};

    let model = radar("circle", 4, &[&[4.0, 3.0, 2.0, 1.0]]);
    for tension in [0.0, 0.25] {
        let config = presentation_config(json!({"radar": {"curveTension": tension}}));
        let (layout, style) = prepare(&model, &config);
        let draw = draw_list(
            &layout,
            &model,
            &style,
            None,
            &DeterministicTextMeasurer::default(),
        )
        .unwrap();
        for (item, radius) in draw.groups()[0].items.iter().zip([150.0, 300.0]) {
            let DrawItem::Circle {
                radius: actual,
                center,
                paint,
            } = item
            else {
                panic!("expected a circular graticule");
            };
            assert_eq!(*actual, radius);
            assert_eq!(*center, [0.0, 0.0]);
            assert_eq!(paint.fill.unwrap().alpha, 0.3);
            assert_eq!(paint.stroke.unwrap().color.alpha, 1.0);
        }
        let [DrawItem::Path(path)] = draw.groups()[5].items.as_slice() else {
            panic!("expected a rounded curve");
        };
        assert_eq!(path.commands.len(), 6);
        assert_eq!(path.commands[0], MoveTo { end: [0.0, -300.0] });
        assert_eq!(path.commands[5], Close);
        let x = 300.0 * tension;
        let y = 450.0 * tension;
        let expected = [
            ([x, -300.0], [225.0, -y], [225.0, 0.0]),
            ([225.0, y], [x, 150.0], [0.0, 150.0]),
            ([-x, 150.0], [-75.0, y], [-75.0, 0.0]),
            ([-75.0, -y], [-x, -300.0], [0.0, -300.0]),
        ];
        for (command, (a, b, destination)) in path.commands[1..5].iter().zip(expected) {
            let CubicTo {
                control1,
                control2,
                end,
            } = *command
            else {
                panic!("expected a cubic segment");
            };
            for (actual, expected) in control1
                .into_iter()
                .chain(control2)
                .zip(a.into_iter().chain(b))
            {
                assert!((actual - expected).abs() < 1e-10, "{actual} vs. {expected}");
            }
            assert_eq!(end, destination);
        }
    }
}

#[test]
fn radar_keeps_each_legend_entry_when_curves_are_skipped() {
    let model = radar(
        "polygon",
        3,
        &[&[4.0, 2.0], &[1.0, 2.0, 3.0], &[1.0, 2.0, 3.0, 4.0]],
    );
    let config = presentation_config(
        json!({"themeVariables": {"cScale0": "#112233", "cScale1": "#445566", "cScale2": "#778899"}}),
    );
    let (layout, style) = prepare(&model, &config);
    let draw = draw_list(
        &layout,
        &model,
        &style,
        None,
        &DeterministicTextMeasurer::default(),
    )
    .unwrap();
    let [_, _, _, _, curve, legend0, legend1, legend2] = draw.groups() else {
        panic!("expected one curve and three legend entries");
    };
    assert_eq!(curve.id.as_deref(), Some("curve-1"));
    for (group, expected, red) in [
        (legend0, "Series 1", 17.0),
        (legend1, "Series 2", 68.0),
        (legend2, "Series 3", 119.0),
    ] {
        let [DrawItem::Rect { paint, .. }, DrawItem::Text(text)] = group.items.as_slice() else {
            panic!("expected a legend entry");
        };
        assert_eq!(text.text, expected);
        assert_eq!(paint.fill.unwrap().red, red);
        assert_eq!(paint.stroke.unwrap().color.red, red);
    }
}

#[test]
fn radar_handles_zero_one_and_two_axes_with_valid_v1_items() {
    let config = PresentationConfig::empty_object();
    for shape in ["polygon", "circle"] {
        for axes in 0..=2 {
            let entries = [4.0, 3.0];
            let model = radar(shape, axes, &[&entries[..axes]]);
            let (layout, style) = prepare(&model, &config);
            let draw = draw_list(
                &layout,
                &model,
                &style,
                None,
                &DeterministicTextMeasurer::default(),
            )
            .unwrap();
            DrawList::from_json(&serde_json::to_string(&draw).unwrap()).unwrap();
            assert_eq!(
                draw.groups().last().unwrap().id.as_deref(),
                Some("legend-0")
            );
            assert!(
                !draw
                    .groups()
                    .iter()
                    .flat_map(|group| &group.items)
                    .any(|item| matches!(item, DrawItem::Polygon { .. }))
            );
            let curve = draw
                .groups()
                .iter()
                .find(|group| group.id.as_deref() == Some("curve-0"));
            if axes < 2 {
                assert!(curve.is_none());
            } else {
                assert!(matches!(
                    curve.unwrap().items.as_slice(),
                    [DrawItem::Path(_)]
                ));
                if shape == "polygon" {
                    assert!(
                        matches!(draw.groups()[0].items.as_slice(), [DrawItem::Path(a), DrawItem::Path(b)] if a.commands.len() == 2 && b.commands.len() == 2)
                    );
                }
            }
        }
    }
}

#[test]
fn native_radar_applies_typography_grid_visibility_and_title_fallback() {
    let mut model = radar("circle", 4, &[&[4.0, 3.0, 2.0, 1.0]]);
    model.title = Some("  ".into());
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::PaperCut, None)
        .unwrap();
    let config = PresentationConfig::empty_object();
    let meter = OperationWorkMeter::new(RenderResourcePolicy::interactive());
    let (layout, style) = prepare_radar_diagram(
        &model,
        &config,
        Some(theme.family("radar")),
        &FALLBACK_C_SCALE,
        &meter,
    )
    .unwrap();
    let draw = draw_list(
        &layout,
        &model,
        &style,
        Some("  Export title "),
        &BaselineMeasurer,
    )
    .unwrap();
    assert!(
        draw.groups()
            .iter()
            .all(|group| group.id.as_deref() != Some("graticules"))
    );
    let [DrawItem::Text(title)] = draw.groups().last().unwrap().items.as_slice() else {
        panic!("expected the fallback title");
    };
    assert_eq!(title.text, "Export title");
    assert_eq!(title.anchor, DrawTextAnchor::Middle);
    assert_eq!(title.style.size, 14.5);
    assert_eq!(title.style.weight, Some(600));
    assert_eq!(
        title.style.families[0],
        DrawFontFamily::Named("Plus Jakarta Sans".into())
    );
    assert_eq!(title.position, [0.0, layout.title_y + 6.0]);
    let [_, DrawItem::Text(axis)] = draw.groups()[2].items.as_slice() else {
        panic!("expected the bottom axis");
    };
    assert_eq!(axis.style.weight, Some(600));
    assert_eq!(axis.style.size, 14.5);
    assert_eq!(axis.position, [0.0, 325.0]);
}

struct BaselineMeasurer;

impl TextMeasurer for BaselineMeasurer {
    fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
        DeterministicTextMeasurer::default().measure(text, style)
    }

    fn measure_svg_raw_text_bbox_y_offset_px(&self, _: &str, _: &TextStyle) -> Option<f64> {
        Some(-9.0)
    }

    fn measure_svg_raw_text_hanging_bbox_y_offset_px(&self, _: &str, _: &TextStyle) -> Option<f64> {
        Some(-3.0)
    }
}

#[test]
fn radar_rejects_nonfinite_geometry_and_unresolved_paint_before_visiting() {
    let model = radar("circle", 4, &[&[4.0, 3.0, 2.0, 1.0]]);
    let measurer = DeterministicTextMeasurer::default();
    let (layout, style) = prepare(&model, &PresentationConfig::empty_object());
    for invalid in [f64::NAN, f64::INFINITY] {
        let mut broken = layout.clone();
        broken.curves[0].points[1].x = invalid;
        assert_unsupported(draw_list(&broken, &model, &style, None, &measurer));
        let mut broken = layout.clone();
        broken.graticules[0].r = Some(invalid);
        assert_unsupported(draw_list(&broken, &model, &style, None, &measurer));
        let mut broken = layout.clone();
        broken.axes[1].label_y = invalid;
        assert_unsupported(draw_list(&broken, &model, &style, None, &measurer));
    }
    for value in [
        json!({"radar": {"curveOpacity": 1.25}}),
        json!({"radar": {"graticuleOpacity": -0.25}}),
        json!({"radar": {"graticuleColor": "var(--grid)"}}),
        json!({"themeVariables": {"cScale0": "currentColor"}}),
    ] {
        let (layout, style) = prepare(&model, &presentation_config(value));
        assert_unsupported(draw_list(&layout, &model, &style, None, &measurer));
    }
}

#[test]
fn radar_observes_emit_work_limits_and_cancellation_before_visiting() {
    let model = radar("polygon", 3, &[&[3.0, 2.0, 1.0]]);
    let (layout, style) = prepare(&model, &PresentationConfig::empty_object());
    let policy = RenderResourcePolicy::unbounded_for_trusted_input();
    let control = OperationControl::new();
    control.cancel();
    let limit = OperationWorkMeter::new(
        policy
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 6)
            .unwrap(),
    );
    let canceled = OperationWorkMeter::new_with_control(policy, control);
    for meter in [&limit, &canceled] {
        let error = with_radar_compact_scene::<()>(
            &layout,
            &model,
            &style,
            None,
            &DeterministicTextMeasurer::default(),
            &RootViewportContext::new(DiagramFamilyId::RADAR, "radar-test"),
            None,
            meter,
            |_| panic!("must stop before visiting the scene"),
        )
        .unwrap_err();
        if std::ptr::eq(meter, &limit) {
            assert!(matches!(error, Error::ResourceLimitExceeded(details) if details.actual == 7));
        } else {
            assert!(
                matches!(error, Error::Cancelled(details) if details.phase == OperationPhase::Emit)
            );
        }
    }
}

#[test]
fn radar_rem_title_resolves_against_document_root_not_chart_root() {
    let mut model = radar("polygon", 4, &[&[2.0, 2.0, 2.0, 2.0]]);
    model.title = Some("Root Rem Title".into());
    let config = presentation_config(json!({
        "themeVariables": { "fontSize": "2rem" }
    }));
    let (layout, style) = prepare(&model, &config);
    let draw = draw_list(
        &layout,
        &model,
        &style,
        None,
        &DeterministicTextMeasurer::default(),
    )
    .unwrap();
    let title = draw
        .groups()
        .iter()
        .flat_map(|group| &group.items)
        .find_map(|item| match item {
            DrawItem::Text(text) if text.text == "Root Rem Title" => Some(text),
            _ => None,
        })
        .expect("title text");
    assert_eq!(title.style.size, 32.0);
}

#[test]
fn radar_overflowing_graticule_falls_back() {
    let mut model = radar("circle", 4, &[&[2.0, 2.0, 2.0, 2.0]]);
    model.options.ticks = 2.5;
    let config = presentation_config(json!({}));
    let (layout, style) = prepare(&model, &config);
    let meter = OperationWorkMeter::new(RenderResourcePolicy::interactive());
    let result = with_radar_compact_scene::<()>(
        &layout,
        &model,
        &style,
        None,
        &DeterministicTextMeasurer::default(),
        &RootViewportContext::new(DiagramFamilyId::RADAR, "radar-overflow"),
        None,
        &meter,
        |_| panic!("overflowing graticule should fall back"),
    );
    assert!(matches!(
        result,
        Err(Error::UnsupportedSvgOutputProfile {
            reason: "Radar overflow bounds",
            ..
        })
    ));
}

fn assert_unsupported(result: Result<DrawList>) {
    assert!(
        matches!(
            result,
            Err(Error::UnsupportedSvgOutputProfile {
                profile: SvgOutputProfile::NativeCompact,
                ..
            })
        ),
        "{result:?}"
    );
}
