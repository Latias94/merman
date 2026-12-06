use merman_model::{OperationControl, family::DiagramFamilyId, presentation::PresentationConfig};
use merman_render_core::{
    Error,
    number_format::canonical_number,
    paint_scene::draw_list::{
        DrawBox, DrawFontFamily, DrawFontStyle, DrawItem, DrawList, DrawTextAnchor,
        DrawTextBaseline,
    },
    resources::{RenderResourcePolicy, ResourceLimitId},
    svg_css::SvgId,
    svg_output::SvgOutputProfile,
    text::{DeterministicTextMeasurer, TextMetrics},
};
use merman_theme_contract::v2::{BuiltinPreset, Color, FamilyTheme, ThemeCompiler};
use serde_json::json;
use std::sync::Arc;

use super::*;
use crate::treemap::{
    TreemapLeafLayout, TreemapSectionLayout, render_treemap_diagram_svg,
    test_support::{FALLBACK_C_SCALE, presentation_config},
};

fn leaf(name: &str, x: f64, y: f64, width: f64, height: f64) -> TreemapLeafLayout {
    TreemapLeafLayout {
        name: name.into(),
        value: 1234.0,
        parent_name: Some("Region".into()),
        x0: x,
        y0: y,
        x1: x + width,
        y1: y + height,
        class_selector: None,
        css_compiled_styles: None,
    }
}

fn layout() -> TreemapDiagramLayout {
    let root = TreemapSectionLayout {
        name: "Root".into(),
        depth: 0,
        value: 1234.0,
        x0: 0.0,
        y0: 0.0,
        x1: 320.0,
        y1: 220.0,
        class_selector: None,
        css_compiled_styles: None,
    };
    let region = TreemapSectionLayout {
        name: "Region".into(),
        depth: 1,
        x0: 10.0,
        y0: 35.0,
        x1: 310.0,
        y1: 210.0,
        ..root.clone()
    };
    TreemapDiagramLayout {
        title_height: 30.0,
        width: 320.0,
        height: 220.0,
        use_max_width: true,
        diagram_padding: 8.0,
        show_values: true,
        value_format: "$0,0".into(),
        acc_title: Some("Portfolio map".into()),
        acc_descr: Some("One region & one fund".into()),
        title: Some("Portfolio".into()),
        sections: vec![root, region],
        leaves: vec![leaf("Fund", 20.0, 70.0, 280.0, 130.0)],
    }
}

fn meter() -> OperationWorkMeter {
    OperationWorkMeter::new(RenderResourcePolicy::interactive())
}

fn prepare(
    layout: &TreemapDiagramLayout,
    config: &PresentationConfig,
    native: Option<&FamilyTheme>,
    background: Option<Color>,
) -> TreemapStyle {
    TreemapStyle::resolve(
        config,
        layout,
        native,
        background,
        &FALLBACK_C_SCALE,
        &Arc::new(meter()),
    )
    .unwrap()
}

fn root() -> RootViewportContext<'static> {
    RootViewportContext::new(DiagramFamilyId::TREEMAP, "treemap-test").with_canvas_padding(5.0)
}

fn draw_list(
    layout: &TreemapDiagramLayout,
    style: &TreemapStyle,
    canvas: Option<SceneColor>,
) -> Result<DrawList> {
    let meter = meter();
    with_treemap_compact_scene(
        layout,
        style,
        &BaselineMeasurer,
        &BaselineMeasurer,
        &root(),
        canvas,
        &meter,
        |scene| DrawList::from_paint_scene("treemap", scene, Default::default(), &meter),
    )
}

struct BaselineMeasurer;

impl TextMeasurer for BaselineMeasurer {
    fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
        DeterministicTextMeasurer::default().measure(text, style)
    }

    fn measure_svg_raw_text_bbox_y_offset_px(&self, _: &str, _: &TextStyle) -> Option<f64> {
        Some(-12.0)
    }

    fn measure_svg_raw_text_hanging_bbox_y_offset_px(&self, _: &str, _: &TextStyle) -> Option<f64> {
        Some(-3.0)
    }
}

#[test]
fn treemap_matches_parity_viewport_paint_order_and_clip_coordinates() {
    let layout = layout();
    let config = presentation_config(json!({
        "themeVariables": { "fontSize": "24px", "cScale0": "rgba(32, 64, 96, .8)" },
        "treemap": { "titleFontSize": "32px", "titleColor": "#123456" }
    }));
    let style = prepare(&layout, &config, None, None);
    let draw = draw_list(&layout, &style, None).unwrap();
    let [
        title,
        section,
        section_label,
        section_value,
        leaf,
        leaf_labels,
    ] = draw.groups()
    else {
        panic!("expected the title, section primitives, and leaf primitives");
    };
    for (group, id) in draw.groups().iter().zip([
        "title",
        "section-1",
        "section-label-1",
        "section-value-1",
        "leaf-0",
        "leaf-labels-0",
    ]) {
        assert_eq!(group.id.as_deref(), Some(id));
    }
    let [DrawItem::Text(title)] = title.items.as_slice() else {
        panic!("expected the title")
    };
    assert_eq!(title.text, "Portfolio");
    assert_eq!(title.position, [160.0, 15.0]);
    assert_eq!(title.style.size, 32.0);
    assert_eq!(title.style.fill.red, 18.0);

    let [
        DrawItem::Rect {
            bounds,
            paint,
            radius,
        },
    ] = section.items.as_slice()
    else {
        panic!("expected the section rectangle")
    };
    assert_eq!(
        *bounds,
        DrawBox {
            x: 0.0,
            y: 0.0,
            width: 300.0,
            height: 175.0
        }
    );
    assert_eq!(*radius, 0.0);
    assert_eq!(paint.fill.unwrap().alpha, 0.48);
    assert_eq!(paint.stroke.unwrap().width, 2.0);
    assert_eq!(paint.stroke.unwrap().color.alpha, 0.4);
    let [DrawItem::Text(label)] = section_label.items.as_slice() else {
        panic!("expected the section label")
    };
    assert_eq!(label.text, "Region");
    assert_eq!(label.position, [6.0, 12.5]);
    assert_eq!(label.style.weight, Some(700));
    assert_eq!(section_label.effects.unwrap().clip.unwrap().x, 0.0);
    assert_eq!(section_label.effects.unwrap().clip.unwrap().width, 288.0);
    let [DrawItem::Text(value)] = section_value.items.as_slice() else {
        panic!("expected the section value")
    };
    assert_eq!(value.text, "$1,234");
    assert_eq!(value.position, [290.0, 12.5]);
    assert_eq!(value.anchor, DrawTextAnchor::End);
    assert_eq!(value.style.style, DrawFontStyle::Italic);
    assert!(section_value.effects.unwrap().clip.is_none());

    let [DrawItem::Rect { paint, .. }] = leaf.items.as_slice() else {
        panic!("expected the leaf rectangle")
    };
    assert_eq!(paint.fill.unwrap().alpha, 0.24);
    assert_eq!(paint.stroke.unwrap().color.alpha, 0.8);
    assert_eq!(paint.stroke.unwrap().width, 3.0);
    let [DrawItem::Text(label), DrawItem::Text(value)] = leaf_labels.items.as_slice() else {
        panic!("expected clipped leaf text")
    };
    assert_eq!(label.text, "Fund");
    assert_eq!(label.position, [140.0, 65.0]);
    assert_eq!(label.baseline, DrawTextBaseline::Middle);
    assert_eq!(value.text, "$1,234");
    assert_eq!(value.position, [140.0, 95.0]);
    assert_eq!(value.baseline, DrawTextBaseline::Alphabetic);
    let effects = leaf_labels.effects.unwrap();
    assert_eq!(effects.transform.unwrap().translation, [20.0, 100.0]);
    assert_eq!(
        effects.clip.unwrap(),
        DrawBox {
            x: 0.0,
            y: 0.0,
            width: 276.0,
            height: 126.0
        }
    );
    assert!(leaf.effects.unwrap().clip.is_none());
    assert_eq!(
        draw.metadata().title.as_deref(),
        layout.acc_title.as_deref()
    );
    assert_eq!(
        draw.metadata().description.as_deref(),
        layout.acc_descr.as_deref()
    );
    DrawList::from_json(&serde_json::to_string(&draw).unwrap()).unwrap();

    let svg = render_treemap_diagram_svg(
        &layout,
        &style,
        SvgId::new("treemap-test").unwrap(),
        &root(),
        &meter(),
        &BaselineMeasurer,
        &BaselineMeasurer,
    )
    .unwrap();
    let document = roxmltree::Document::parse(svg.as_str()).unwrap();
    let view = draw.viewport().view_box;
    let attr = [view.x, view.y, view.width, view.height]
        .map(|coord| canonical_number(coord).to_string())
        .join(" ");
    assert_eq!(
        document.root_element().attribute("viewBox"),
        Some(attr.as_str())
    );
    let text = document
        .descendants()
        .filter(|node| {
            node.has_tag_name("text")
                && !node
                    .attribute("style")
                    .is_some_and(|style| style.contains("display: none"))
        })
        .filter_map(|node| node.text())
        .collect::<Vec<_>>();
    assert_eq!(text, ["Portfolio", "Region", "$1,234", "Fund", "$1,234"]);
}

#[test]
fn native_treemap_uses_prepared_palette_ink_typography_and_leaf_radius() {
    let layout = layout();
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Paper, None)
        .unwrap();
    let native = theme.family("treemap");
    let canvas = SceneColor {
        red: 17.0,
        green: 34.0,
        blue: 51.0,
        alpha: 1.0,
    };
    let style = prepare(
        &layout,
        &PresentationConfig::empty_object(),
        Some(native),
        Some(Color::rgb(17, 34, 51)),
    );
    let draw = draw_list(&layout, &style, Some(canvas)).unwrap();
    assert_eq!(draw.viewport().canvas.unwrap().blue, 51.0);
    let [title, section, label, value, leaf, labels] = draw.groups() else {
        panic!("expected native section and leaf primitives")
    };
    let [DrawItem::Text(title)] = title.items.as_slice() else {
        panic!("expected native title")
    };
    assert_eq!(title.style.size, native.typography.base_size_px * 1.35);
    assert_eq!(
        title.style.fill.red,
        f64::from(native.roles.text_title.channels()[0])
    );
    let [DrawItem::Rect { paint, .. }] = section.items.as_slice() else {
        panic!("expected native section rect")
    };
    assert_eq!(
        paint.fill.unwrap().red,
        f64::from(native.roles.surface_container.channels()[0])
    );
    assert_eq!(paint.fill.unwrap().alpha, 0.6);
    assert_eq!(label.effects.unwrap().clip.unwrap().x, 6.0);
    let [DrawItem::Text(value)] = value.items.as_slice() else {
        panic!("expected native section value")
    };
    assert!((value.style.size - native.typography.base_size_px * 0.8).abs() < 1e-12);

    let [DrawItem::Rect { radius, paint, .. }] = leaf.items.as_slice() else {
        panic!("expected native leaf rect")
    };
    assert_eq!(*radius, native.form.radius);
    assert_eq!(
        paint.fill.unwrap().red,
        f64::from(native.data.fill(0).channels()[0])
    );
    assert_eq!(paint.fill.unwrap().alpha, 1.0);
    assert_eq!(paint.stroke.unwrap().color.red, canvas.red);
    let [DrawItem::Text(label), ..] = labels.items.as_slice() else {
        panic!("expected native leaf label")
    };
    assert_eq!(
        label.style.fill.red,
        f64::from(native.data.fill_ink(0).channels()[0])
    );
    assert_eq!(
        label.style.families[0],
        DrawFontFamily::Named(native.typography.stack(native.typography.body_family)[0].clone())
    );
}

#[test]
fn treemap_rejects_root_relative_title_font_size_and_hidden_invalid_value_format() {
    let layout = layout();
    let rem_config = presentation_config(json!({
        "themeVariables": { "fontSize": "24px" },
        "treemap": { "titleFontSize": "2rem" }
    }));
    let style = prepare(&layout, &rem_config, None, None);
    assert!(draw_list(&layout, &style, None).is_err());

    // Even when a leaf is too small for its label (or text clip is empty), invalid
    // `valueFormat` must still fail just like Parity when `showValues` is true.
    let mut tiny_layout = layout;
    tiny_layout.sections.clear();
    tiny_layout.leaves = vec![leaf("Tiny", 0.0, 40.0, 4.0, 80.0)];
    tiny_layout.value_format = ".2s".into();
    let style = prepare(
        &tiny_layout,
        &PresentationConfig::empty_object(),
        None,
        None,
    );
    assert!(draw_list(&tiny_layout, &style, None).is_err());
}

#[test]
fn treemap_keeps_visible_leaf_rects_when_text_clip_is_degenerate() {
    let mut layout = layout();
    layout.leaves.extend([
        leaf("Exact width", 0.0, 40.0, 4.0, 80.0),
        leaf("Exact height", 0.0, 40.0, 50.0, 4.0),
        leaf("Empty", 0.0, 40.0, 0.0, 80.0),
        leaf("Rounded width", 0.0, 40.0, 4.000_000_1, 80.0),
        leaf("Collapsed after translation", 1e9, 40.0, 8.0, 80.0),
    ]);
    let style = prepare(&layout, &PresentationConfig::empty_object(), None, None);
    let draw = draw_list(&layout, &style, None).unwrap();
    let ids: Vec<_> = draw
        .groups()
        .iter()
        .filter_map(|group| group.id.as_deref())
        .collect();
    // Leaf 1 (4x80), Leaf 2 (50x4), and Leaf 4 (4.0000001x80) have visible rectangles
    // even though their inset text clips are empty/degenerate; Leaf 3 (0x80) is zero-area
    // and Leaf 5 (1e9) lies outside the viewport. None of leaves 1..=5 should emit text groups.
    assert!(ids.contains(&"leaf-0"));
    assert!(ids.contains(&"leaf-labels-0"));
    assert!(ids.contains(&"leaf-1"));
    assert!(ids.contains(&"leaf-2"));
    assert!(!ids.contains(&"leaf-3"));
    assert!(ids.contains(&"leaf-4"));
    assert!(!ids.contains(&"leaf-5"));
    for idx in 1..=5 {
        let label_id = format!("leaf-labels-{idx}");
        assert!(!ids.contains(&label_id.as_str()), "unexpected {label_id}");
    }
    for clip in draw
        .groups()
        .iter()
        .filter_map(|group| group.effects.and_then(|effects| effects.clip))
    {
        assert!(clip.width > 0.0 && clip.height > 0.0);
    }
}

#[test]
fn treemap_resolves_fill_and_stroke_opacity_independently() {
    let mut layout = layout();
    let css = "fill:rgba(32,64,96,.8);stroke:rgba(96,64,32,.4);stroke-width:2px;fill-opacity:2.5e1%;stroke-opacity:+.5;";
    layout.sections[1].css_compiled_styles = Some(vec![css.into()]);
    layout.leaves[0].css_compiled_styles = Some(vec![css.into()]);
    let style = prepare(&layout, &PresentationConfig::empty_object(), None, None);
    let draw = draw_list(&layout, &style, None).unwrap();
    for group in [&draw.groups()[1], &draw.groups()[4]] {
        let [DrawItem::Rect { paint, .. }] = group.items.as_slice() else {
            panic!("expected a styled rect")
        };
        assert_eq!(paint.fill.unwrap().alpha, 0.2);
        assert_eq!(paint.fill.unwrap().red, 32.0);
        assert_eq!(paint.stroke.unwrap().color.alpha, 0.2);
        assert_eq!(paint.stroke.unwrap().color.red, 96.0);
        assert_eq!(paint.stroke.unwrap().width, 2.0);
        assert_eq!(group.effects.unwrap().opacity, None);
    }
}

#[test]
fn treemap_rejects_invalid_css_and_normalization_before_visiting() {
    let config = PresentationConfig::empty_object();
    for css in [
        "fill-opacity:0.",
        "stroke-opacity:20.%",
        "fill-opacity:30 %",
        "fill-opacity:.1px",
        "fill-opacity:NaN",
        "stroke-opacity:-.1",
        "stroke-opacity:101%",
        "opacity:.5",
        "stroke-dasharray:1,2",
        "fill:var(--ink)",
        "font-size:var(--size)",
    ] {
        let mut layout = layout();
        layout.leaves[0].css_compiled_styles = Some(vec![css.into()]);
        let style = prepare(&layout, &config, None, None);
        assert_unsupported(&layout, &style);
    }
    for value in [
        json!({"look":"handDrawn"}),
        json!({"treemap":{"titleFontSize":"var(--size)"}}),
        json!({"themeVariables":{"fontFamily":"var(--family)"}}),
    ] {
        let layout = layout();
        let style = prepare(&layout, &presentation_config(value), None, None);
        assert_unsupported(&layout, &style);
    }
    let mut layout = layout();
    layout.leaves[0].class_selector = Some("custom".into());
    assert_unsupported(&layout, &prepare(&layout, &config, None, None));

    layout.leaves[0].class_selector = None;
    for name in ["Fund  Name", " Fund", "Fund\nName"] {
        layout.leaves[0].name = name.into();
        assert_unsupported(&layout, &prepare(&layout, &config, None, None));
    }
}

#[test]
fn treemap_rejects_native_patterns_and_elevation_before_visiting() {
    let mut layout = layout();
    let mut second = leaf("Other fund", 20.0, 200.0, 280.0, 130.0);
    second.parent_name = Some("Other region".into());
    layout.leaves.push(second);
    for preset in [BuiltinPreset::HighContrast, BuiltinPreset::Studio] {
        let theme = ThemeCompiler::new().compile_preset(preset, None).unwrap();
        let style = prepare(
            &layout,
            &PresentationConfig::empty_object(),
            Some(theme.family("treemap")),
            None,
        );
        assert_unsupported(&layout, &style);
    }
}

fn assert_unsupported(layout: &TreemapDiagramLayout, style: &TreemapStyle) {
    let result = with_treemap_compact_scene::<()>(
        layout,
        style,
        &BaselineMeasurer,
        &BaselineMeasurer,
        &root(),
        None,
        &meter(),
        |_| panic!("unsupported Treemap reached its visitor"),
    );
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

#[test]
fn treemap_checks_emit_budget_and_cancellation_before_visiting() {
    let layout = layout();
    let style = prepare(&layout, &PresentationConfig::empty_object(), None, None);
    let control = OperationControl::new();
    control.cancel();
    let policy = RenderResourcePolicy::unbounded_for_trusted_input();
    let limited = OperationWorkMeter::new(
        policy
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 2)
            .unwrap(),
    );
    let cancelled = OperationWorkMeter::new_with_control(policy, control);
    let project = |meter| {
        with_treemap_compact_scene::<()>(
            &layout,
            &style,
            &BaselineMeasurer,
            &BaselineMeasurer,
            &root(),
            None,
            meter,
            |_| panic!("must stop before visiting the scene"),
        )
    };
    assert!(
        matches!(project(&limited), Err(Error::ResourceLimitExceeded(details)) if details.actual == 3)
    );
    assert!(
        matches!(project(&cancelled), Err(Error::Cancelled(details)) if details.phase == OperationPhase::Emit)
    );
}
