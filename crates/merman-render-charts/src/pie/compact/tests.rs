use merman_model::{
    MermaidConfig, OperationControl,
    families::pie::PieSection,
    family::DiagramFamilyId,
    resources::{InputResourcePolicy, ResourceProfile},
};
use merman_render_core::{
    Error,
    paint_scene::draw_list::{
        DrawItem, DrawList, DrawPath, DrawPathCommand, DrawTextAnchor, DrawTextBaseline,
    },
    resources::{RenderResourcePolicy, ResourceLimitId},
    svg_css::SvgId,
    svg_output::SvgOutputProfile,
    text::DeterministicTextMeasurer,
};
use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};
use serde_json::json;
use std::f64::consts::TAU;

use super::*;
use crate::pie::{PieSvgContext, prepare_pie_diagram, render_pie_svg};

fn presentation(value: serde_json::Value) -> PresentationConfig {
    PresentationConfig::from_config_controlled(
        MermaidConfig::from_value(value),
        &InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput),
        &OperationControl::new(),
    )
    .unwrap()
    .unwrap()
}

fn pie(values: &[f64]) -> PieDiagramModel {
    PieDiagramModel {
        sections: values
            .iter()
            .enumerate()
            .map(|(index, &value)| PieSection {
                label: format!("Part {}", index + 1),
                value,
            })
            .collect(),
        ..Default::default()
    }
}

fn draw_list(
    layout: &PieDiagramLayout,
    model: &PieDiagramModel,
    appearance: &PieAppearance,
    config: &PresentationConfig,
) -> Result<DrawList> {
    let meter = OperationWorkMeter::new(RenderResourcePolicy::interactive());
    with_pie_compact_scene(
        layout,
        model,
        appearance,
        config,
        &DeterministicTextMeasurer::default(),
        &RootViewportContext::new(DiagramFamilyId::PIE, "pie-test").with_canvas_padding(6.0),
        None,
        &meter,
        |scene| DrawList::from_paint_scene("pie", scene, Default::default(), &meter),
    )
}

fn first_slice(draw: &DrawList) -> &DrawPath {
    draw.groups()
        .iter()
        .flat_map(|group| &group.items)
        .find_map(|item| {
            if let DrawItem::Path(path) = item {
                Some(path)
            } else {
                None
            }
        })
        .expect("one slice path")
}

fn arc(radius: f64, large_arc: bool, clockwise: bool, end: [f64; 2]) -> DrawPathCommand {
    DrawPathCommand::ArcTo {
        radii: [radius; 2],
        x_axis_rotation_deg: 0.0,
        large_arc,
        clockwise,
        end,
    }
}

#[test]
fn full_circle_uses_two_outer_arcs_and_reverse_wound_inner_arcs() {
    use DrawPathCommand::{Close, MoveTo};

    let model = pie(&[1.0]);
    for hole in [0.0, 0.4] {
        let config = presentation(json!({"pie": {"donutHole": hole}}));
        let (layout, appearance) = prepare_pie_diagram(
            &model,
            None,
            &config,
            None,
            &DeterministicTextMeasurer::default(),
        )
        .unwrap();
        let draw = draw_list(&layout, &model, &appearance, &config).unwrap();
        assert_eq!(draw.schema_version(), 1);
        let mut expected = vec![
            MoveTo { end: [0.0, -185.0] },
            arc(185.0, true, true, [0.0, 185.0]),
            arc(185.0, true, true, [0.0, -185.0]),
        ];
        if hole > 0.0 {
            expected.extend([
                MoveTo { end: [0.0, -74.0] },
                arc(74.0, true, false, [0.0, 74.0]),
                arc(74.0, true, false, [0.0, -74.0]),
            ]);
        }
        expected.push(Close);
        assert_eq!(first_slice(&draw).commands, expected);
        let [DrawItem::Text(text)] = draw.groups()[2].items.as_slice() else {
            panic!("expected the percentage label after the slice");
        };
        assert_eq!(text.text, "100%");
        assert_eq!(text.position, [0.0, 138.75]);
        assert_eq!(text.anchor, DrawTextAnchor::Middle);
        assert_eq!(text.baseline, DrawTextBaseline::Alphabetic);
    }
}

#[test]
fn near_full_donut_splits_only_the_ring_with_coincident_rounded_endpoints() {
    use DrawPathCommand::{Close, LineTo, MoveTo};

    let model = pie(&[1999.0, 1.0]);
    // The 1% filter leaves one slice. Set its angles directly to exercise the near-full arc.
    for (hole, inner) in [
        (
            0.4,
            vec![
                LineTo {
                    end: [-0.232, -74.0],
                },
                arc(74.0, true, false, [0.0, -74.0]),
            ],
        ),
        (
            0.0004,
            vec![
                LineTo { end: [0.0, -0.074] },
                arc(0.074, false, false, [0.0, 0.074]),
                arc(0.074, false, false, [0.0, -0.074]),
            ],
        ),
    ] {
        let config = presentation(json!({"pie": {"donutHole": hole}}));
        let (mut layout, appearance) = prepare_pie_diagram(
            &model,
            None,
            &config,
            None,
            &DeterministicTextMeasurer::default(),
        )
        .unwrap();
        layout.slices[0].is_full_circle = false;
        layout.slices[0].end_angle = TAU * 0.9995;
        let draw = draw_list(&layout, &model, &appearance, &config).unwrap();
        let mut expected = vec![
            MoveTo { end: [0.0, -185.0] },
            arc(185.0, true, true, [-0.581, -184.999]),
        ];
        expected.extend(inner);
        expected.push(Close);
        assert_eq!(first_slice(&draw).commands, expected);
    }
}

#[test]
fn classic_pie_keeps_the_border_slice_labels_title_and_left_or_right_legend_in_order() {
    let mut model = pie(&[3.0, 1.5]);
    model.show_data = true;
    model.title = Some("Allocation".to_owned());
    model.acc_title = Some("Quarterly allocation".to_owned());
    model.acc_descr = Some("Two categories".to_owned());
    for position in ["left", "right"] {
        let config = presentation(json!({
            "pie": {"legendPosition": position, "useMaxWidth": false},
            "themeVariables": {
                "fontFamily": "serif", "fontSize": "20px", "pieTitleTextSize": "1.5em",
                "pieSectionTextSize": "15px", "pieSectionTextColor": "#222222",
                "pieStrokeColor": "#123456", "pieStrokeWidth": "3px",
                "pieOuterStrokeColor": "#654321", "pieOuterStrokeWidth": "4px", "pieOpacity": "65%",
                "pie1": "rgba(150, 100, 50, .5)"
            }
        }));
        let (layout, appearance) = prepare_pie_diagram(
            &model,
            None,
            &config,
            None,
            &DeterministicTextMeasurer::default(),
        )
        .unwrap();
        let draw = draw_list(&layout, &model, &appearance, &config).unwrap();
        assert_eq!(draw.metadata().title.as_deref(), model.acc_title.as_deref());
        assert_eq!(
            draw.metadata().description.as_deref(),
            model.acc_descr.as_deref()
        );
        let [
            border,
            slice1,
            slice2,
            percent1,
            percent2,
            title,
            legend1,
            legend2,
        ] = draw.groups()
        else {
            panic!("unexpected Pie groups: {:?}", draw.groups());
        };
        let [DrawItem::Circle { radius, paint, .. }] = border.items.as_slice() else {
            panic!("border must paint first");
        };
        assert_eq!(*radius, 187.0);
        assert!(paint.fill.is_none());
        assert_eq!(paint.stroke.unwrap().width, 4.0);
        assert_eq!(paint.stroke.unwrap().color.red, 101.0);
        for slice in [slice1, slice2] {
            let [DrawItem::Path(path)] = slice.items.as_slice() else {
                panic!("expected a slice path");
            };
            assert_eq!(slice.effects.unwrap().opacity, Some(0.65));
            assert_eq!(path.paint.stroke.unwrap().width, 3.0);
            assert_eq!(path.paint.stroke.unwrap().color.alpha, 1.0);
        }
        assert_eq!(first_slice(&draw).paint.fill.unwrap().alpha, 0.5);
        for (group, expected) in [(percent1, "67%"), (percent2, "33%")] {
            let [DrawItem::Text(text)] = group.items.as_slice() else {
                panic!("expected a percentage");
            };
            assert_eq!(text.text, expected);
            assert_eq!(text.style.size, 15.0);
            assert_eq!(text.style.fill.red, 34.0);
        }
        let [DrawItem::Text(text)] = title.items.as_slice() else {
            panic!("expected a title");
        };
        assert_eq!(text.text, "Allocation");
        assert_eq!(text.position, [0.0, -200.0]);
        assert_eq!(text.style.size, 30.0);
        assert_eq!(text.anchor, DrawTextAnchor::Middle);
        assert_eq!(
            title.effects.unwrap().transform.unwrap().translation,
            [225.0, 225.0]
        );
        let legend_x = if position == "left" { 18.0 } else { 441.0 };
        let plot_x = slice1.effects.unwrap().transform.unwrap().translation[0];
        assert_eq!(border.effects, percent1.effects);
        assert_eq!(plot_x > 225.0, position == "left");
        for (group, expected, y) in [
            (legend1, "Part 1 [3]", 203.0),
            (legend2, "Part 2 [1.5]", 225.0),
        ] {
            let [DrawItem::Rect { bounds, paint, .. }, DrawItem::Text(text)] =
                group.items.as_slice()
            else {
                panic!("expected a swatch and legend label");
            };
            assert_eq!((bounds.width, bounds.height), (18.0, 18.0));
            assert_eq!(paint.stroke.unwrap().width, 1.0);
            assert_eq!(paint.stroke.unwrap().color, paint.fill.unwrap());
            assert_eq!(text.text, expected);
            assert_eq!(text.position, [22.0, 14.0]);
            assert_eq!(text.anchor, DrawTextAnchor::Start);
            assert_eq!(
                group.effects.unwrap().transform.unwrap().translation,
                [legend_x, y]
            );
        }

        let diagram_id = SvgId::new("pie-test").unwrap();
        let meter = OperationWorkMeter::new(RenderResourcePolicy::interactive());
        let svg = render_pie_svg(
            &layout,
            &model,
            &appearance,
            &config,
            &PieSvgContext {
                stylesheet_id: diagram_id,
                diagram_id,
                viewport: RootViewportContext::new(DiagramFamilyId::PIE, diagram_id)
                    .with_canvas_padding(6.0),
                work_meter: &meter,
                canvas_background: None,
                appearance_and_backdrop: None,
            },
        )
        .unwrap();
        let document = roxmltree::Document::parse(&svg).unwrap();
        let bounds = draw.viewport().view_box;
        assert_eq!(
            document.root_element().attribute("viewBox").unwrap(),
            format!(
                "{} {} {} {}",
                bounds.x, bounds.y, bounds.width, bounds.height
            )
        );
    }
}

#[test]
fn native_pie_uses_the_resolved_gap_solid_palette_and_typography() {
    let mut model = pie(&[3.0, 2.0]);
    model.title = Some("Native chart".into());
    let config = presentation(json!({"pie": {"donutHole": 0.4}}));
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, None)
        .unwrap();
    let (layout, appearance) = prepare_pie_diagram(
        &model,
        None,
        &config,
        Some(theme.family("pie")),
        &DeterministicTextMeasurer::default(),
    )
    .unwrap();
    let draw = draw_list(&layout, &model, &appearance, &config).unwrap();
    let [slice, _, percent, _, title, legend, _] = draw.groups() else {
        panic!("unexpected native Pie groups");
    };
    let [DrawItem::Path(path)] = slice.items.as_slice() else {
        panic!("native Pie starts with its slices");
    };
    assert_eq!(
        path.commands[0],
        DrawPathCommand::MoveTo {
            end: [0.75, -184.998]
        }
    );
    assert!(path.paint.stroke.is_none());
    assert!(slice.effects.unwrap().opacity.is_none());
    assert_eq!(path.paint.fill.unwrap().alpha, 0.92);
    let [DrawItem::Text(percent)] = percent.items.as_slice() else {
        panic!("expected percentage");
    };
    let [DrawItem::Text(title)] = title.items.as_slice() else {
        panic!("expected title");
    };
    let [DrawItem::Rect { paint, .. }, DrawItem::Text(legend)] = legend.items.as_slice() else {
        panic!("expected legend");
    };
    assert_eq!(paint.fill, path.paint.fill);
    assert!(paint.stroke.is_none());
    assert_eq!(percent.style.size, 14.0);
    assert_eq!(percent.style.fill.red, 15.0);
    assert_eq!(legend.style.weight, Some(500));
    assert_eq!(title.style.weight, Some(600));
    assert_eq!(title.style.size, 21.0);
}

#[test]
fn native_pie_percentage_ink_uses_the_parity_export_backdrop() {
    use merman_theme_contract::v2::Appearance;

    let theme = ThemeCompiler::new()
        .compile_json(
            br##"{
                "schema_version": 2,
                "appearances": {"light": {
                    "seed": {"canvas": "#FFFFFF", "ink": "#151515", "accent": "#224466"},
                    "data": {"fill": ["#999999", "#EEEEEE80", "#AAAAAA", "#BBBBBB"], "fill_ink": "auto"}
                }},
                "form": {"chart": {"pie_opacity": 0.65}}
            }"##,
            None,
        )
        .unwrap();
    let model = pie(&[2.0, 1.0]);
    let config = PresentationConfig::empty_object();
    let measurer = DeterministicTextMeasurer::default();
    let (layout, appearance) =
        prepare_pie_diagram(&model, None, &config, Some(theme.family("pie")), &measurer).unwrap();
    let meter = OperationWorkMeter::new(RenderResourcePolicy::interactive());
    let id = SvgId::new("pie-test").unwrap();
    let viewport = RootViewportContext::new(DiagramFamilyId::PIE, id);
    let context = PieNativeSvgContext {
        title_vertical_extents: svg_title_bbox_vertical_extents_px,
        canvas_background: Some(Color::TRANSPARENT),
        appearance_and_backdrop: Some((Appearance::Light, Some(Color::rgb(0, 0, 0)))),
    };
    let inks = with_pie_compact_scene_with_native_context(
        &layout,
        &model,
        &appearance,
        &config,
        &measurer,
        &viewport,
        None,
        Some(&context),
        &meter,
        |scene| {
            Ok(scene
                .groups
                .iter()
                .flat_map(|group| group.items)
                .filter_map(|item| match item {
                    SceneItem::Text(text) if text.text.ends_with('%') => Some(text.style.fill),
                    _ => None,
                })
                .collect::<Vec<_>>())
        },
    )
    .unwrap();
    let svg = render_pie_svg(
        &layout,
        &model,
        &appearance,
        &config,
        &PieSvgContext {
            stylesheet_id: id,
            diagram_id: id,
            viewport,
            work_meter: &meter,
            canvas_background: context.canvas_background,
            appearance_and_backdrop: context.appearance_and_backdrop,
        },
    )
    .unwrap();
    let doc = roxmltree::Document::parse(&svg).unwrap();
    let expected = doc
        .descendants()
        .filter(|node| node.attribute("class") == Some("slice"))
        .map(|node| node.attribute("fill").unwrap())
        .collect::<Vec<_>>();
    assert_eq!(expected, ["#F8FAFC", "#F8FAFC"]);
    assert_eq!(inks, [rgba(Color::rgb(248, 250, 252)); 2]);
}

#[test]
fn resolved_native_patterns_include_swatches_for_filtered_slices() {
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Prism, None)
        .unwrap();
    let config = presentation(json!({}));
    for values in [&[100.0][..], &[100.0, 0.01], &[100.0, 1.5]] {
        let model = pie(values);
        let (layout, appearance) = prepare_pie_diagram(
            &model,
            None,
            &config,
            Some(theme.family("pie")),
            &DeterministicTextMeasurer::default(),
        )
        .unwrap();
        let result = draw_list(&layout, &model, &appearance, &config);
        if values.len() == 1 {
            assert!(result.is_ok(), "ordinal zero uses a solid fill");
        } else {
            assert_unsupported(result);
        }
    }
}

#[test]
fn pie_rejects_unresolved_paint_opacity_and_highlights() {
    let model = pie(&[3.0, 2.0]);
    for value in [
        json!({"pie": {"highlightSlice": "hover"}}),
        json!({"pie": {"highlightSlice": "Part 1"}}),
        json!({"themeVariables": {"pieOpacity": "var(--opacity)"}}),
        json!({"themeVariables": {"pieOpacity": 1.5}}),
        json!({"themeVariables": {"pieStrokeWidth": "2em"}}),
        json!({"themeVariables": {"pieOuterStrokeColor": "currentColor"}}),
        json!({"themeVariables": {"pie1": "url(#pattern) red"}}),
    ] {
        let config = presentation(value);
        let (layout, appearance) = prepare_pie_diagram(
            &model,
            None,
            &config,
            None,
            &DeterministicTextMeasurer::default(),
        )
        .unwrap();
        assert_unsupported(draw_list(&layout, &model, &appearance, &config));
    }
}

#[test]
fn pie_rejects_nonfinite_slice_geometry_before_visiting_the_scene() {
    let model = pie(&[1.0]);
    let config = presentation(json!({}));
    let (mut layout, appearance) = prepare_pie_diagram(
        &model,
        None,
        &config,
        None,
        &DeterministicTextMeasurer::default(),
    )
    .unwrap();
    layout.slices[0].text_x = f64::NAN;
    assert_unsupported(draw_list(&layout, &model, &appearance, &config));
}

#[test]
fn pie_charges_work_before_projecting_slices() {
    let model = pie(&[3.0, 2.0]);
    let config = presentation(json!({}));
    let measurer = DeterministicTextMeasurer::default();
    let (layout, appearance) = prepare_pie_diagram(&model, None, &config, None, &measurer).unwrap();
    let meter = OperationWorkMeter::new(
        RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 3)
            .unwrap(),
    );
    let result = with_pie_compact_scene::<()>(
        &layout,
        &model,
        &appearance,
        &config,
        &measurer,
        &RootViewportContext::new(DiagramFamilyId::PIE, "pie-test"),
        None,
        &meter,
        |_| panic!("the work limit must reject before visiting the scene"),
    );
    assert!(matches!(result, Err(Error::ResourceLimitExceeded(details)) if details.actual == 4));
}

#[test]
fn invalid_css_pie_opacity_tokens_fall_back() {
    let model = pie(&[1.0]);
    for invalid in ["0.", "1.", "50 %", "NaN", "inf", "1e"] {
        let config = presentation(json!({
            "themeVariables": { "pieOpacity": invalid }
        }));
        let (layout, appearance) = prepare_pie_diagram(
            &model,
            None,
            &config,
            None,
            &DeterministicTextMeasurer::default(),
        )
        .unwrap();
        assert_unsupported(draw_list(&layout, &model, &appearance, &config));
    }
    for (valid, expected) in [(".5", Some(0.5)), ("65%", Some(0.65)), ("1", None)] {
        assert_eq!(pie_opacity(valid).unwrap(), expected, "{valid}");
    }
}

fn assert_unsupported<T: std::fmt::Debug>(result: Result<T>) {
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
