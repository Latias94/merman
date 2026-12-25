use merman_model::{OperationControl, families::journey::JourneyTask, family::DiagramFamilyId};
use merman_render_core::{
    paint_scene::draw_list::{DrawItem, DrawList, DrawLocalClip, DrawPathCommand},
    resources::{RenderResourcePolicy, ResourceLimitId},
    svg_css::SvgId,
    text::DeterministicTextMeasurer,
};
use merman_theme_contract::v2::{BuiltinPreset, FamilyTheme, ThemeCompiler};
use roxmltree::{Document, Node};
use serde_json::{Value, json};
use svgtypes::{PathParser, PathSegment, Transform};

use super::*;
use crate::{
    compact::CancellingMeasurer,
    journey::{prepare_journey_diagram, presentation_config, render_journey_svg},
};

const ID: &str = "checkout";
const SVG_NS: &str = "http://www.w3.org/2000/svg";
const FRONTMATTER_TITLE: &str = " Checkout from frontmatter ";

fn model() -> JourneyDiagramModel {
    JourneyDiagramModel {
        title: Some("Checkout #35;1".into()),
        acc_title: Some("Checkout #1 \u{0}ready".into()),
        acc_descr: Some("Confirm #amp; pay\u{fffe}".into()),
        sections: vec!["Plan  #amp;  browse".into(), "Delivery".into()],
        tasks: [
            ("", "Open the store", 4.25, vec!["10"]),
            ("Plan  #amp;  browse", "Find   #35;2", 3.0, vec!["2", "10"]),
            ("Plan  #amp;  browse", "Compare", 1.5, vec!["2"]),
            (
                "Delivery",
                "Confirm the order",
                5.0,
                vec!["Long actor name"],
            ),
        ]
        .into_iter()
        .map(|(section, task, score, people)| JourneyTask {
            score,
            score_is_nan: false,
            people: people.into_iter().map(str::to_owned).collect(),
            section: section.into(),
            section_index: None,
            task_type: section.into(),
            task: task.into(),
        })
        .collect(),
        ..Default::default()
    }
}

fn meter() -> OperationWorkMeter {
    OperationWorkMeter::new(RenderResourcePolicy::default())
}

fn viewport() -> RootViewportContext<'static> {
    RootViewportContext::new(DiagramFamilyId::JOURNEY, SvgId::new(ID).unwrap())
        .with_canvas_padding(3.5)
}

struct Journey {
    model: JourneyDiagramModel,
    config: PresentationConfig,
    layout: JourneyDiagramLayout,
    style: JourneyStyle,
    measurer: DeterministicTextMeasurer,
}

impl Journey {
    fn new(model: JourneyDiagramModel, config: Value, theme: Option<&FamilyTheme>) -> Self {
        let config = presentation_config(config);
        let measurer = DeterministicTextMeasurer::default();
        let (layout, style) =
            prepare_journey_diagram(&model, Some(FRONTMATTER_TITLE), &config, theme, &measurer)
                .unwrap();
        Self {
            model,
            config,
            layout,
            style,
            measurer,
        }
    }

    fn parity(&self) -> String {
        render_journey_svg(
            &self.layout,
            &self.model,
            &self.style,
            Some(FRONTMATTER_TITLE),
            SvgId::new(ID).unwrap(),
            &viewport(),
            &meter(),
        )
        .unwrap()
        .to_string()
    }

    fn visit<T>(
        &self,
        meter: &OperationWorkMeter,
        visit: impl FnOnce(&PaintScene<'_>) -> Result<T>,
    ) -> Result<T> {
        crate::with_journey_compact_scene(
            &self.layout,
            &self.model,
            &self.style,
            &self.config,
            Some(FRONTMATTER_TITLE),
            &self.measurer,
            &viewport(),
            None,
            true,
            meter,
            visit,
        )
    }
}

fn number(element: Node<'_, '_>, name: &str) -> f64 {
    element.attribute(name).unwrap().parse().unwrap()
}

fn declaration<'a>(declarations: &'a str, name: &str) -> Option<&'a str> {
    declarations.split(';').rev().find_map(|declaration| {
        let (property, value) = declaration.split_once(':')?;
        (property.trim() == name).then(|| value.trim())
    })
}

fn property<'a>(element: Node<'a, '_>, name: &str) -> Option<&'a str> {
    if let Some(value) = element
        .attribute("style")
        .and_then(|inline| declaration(inline, name))
    {
        return Some(value);
    }
    let root = element.document().root_element();
    let css = root
        .children()
        .find(|node| node.has_tag_name("style"))
        .unwrap()
        .text()
        .unwrap();
    let id = root.attribute("id").unwrap();
    let classes = element.attribute("class").unwrap_or_default();
    css.split('}')
        .filter_map(|rule| {
            let (selectors, body) = rule.split_once('{')?;
            let value = declaration(body, name)?;
            let specificity = selectors
                .split(',')
                .filter_map(|selector| {
                    let target = selector.trim().strip_prefix('#')?.strip_prefix(id)?;
                    match target {
                        "" if element == root => Some(0),
                        " line" if element.has_tag_name("line") => Some(1),
                        target
                            if target.strip_prefix(" .").is_some_and(|class| {
                                classes.split_ascii_whitespace().any(|token| token == class)
                            }) =>
                        {
                            Some(2)
                        }
                        _ => None,
                    }
                })
                .max()?;
            Some((specificity, value))
        })
        .max_by_key(|&(specificity, _)| specificity)
        .map(|(_, value)| value)
        .or_else(|| {
            element
                .attribute(name)
                .filter(|value| !value.trim().is_empty())
        })
}

fn inherited<'a>(element: Node<'a, '_>, name: &str) -> Option<&'a str> {
    element
        .ancestors()
        .find_map(|parent| property(parent, name))
}

fn color<'a>(element: Node<'a, '_>, name: &str, default: &'a str) -> &'a str {
    match inherited(element, name) {
        Some("currentColor") => inherited(element, "color").unwrap_or("black"),
        Some(value) => value,
        None => default,
    }
}

fn assert_paint(paint: ScenePaint, element: Node<'_, '_>) -> Result<()> {
    assert_eq!(paint.fill, fill(color(element, "fill", "black"))?);
    if let Some(stroke) = paint.stroke {
        assert_eq!(stroke.color, ink(color(element, "stroke", "none"))?);
        let width = inherited(element, "stroke-width").unwrap_or("1");
        assert_eq!(
            stroke.width,
            width.trim_end_matches("px").parse::<f64>().unwrap()
        );
    } else {
        assert_eq!(color(element, "stroke", "none"), "none");
    }
    Ok(())
}

fn assert_path(commands: &[ScenePathCommand], element: Node<'_, '_>) {
    let segments: Vec<_> = PathParser::from(element.attribute("d").unwrap())
        .map(std::result::Result::unwrap)
        .collect();
    assert_eq!(commands.len(), segments.len());
    let mut current = [0.0, 0.0];
    for (command, segment) in commands.iter().zip(segments) {
        match (command, segment) {
            (ScenePathCommand::MoveTo(end), PathSegment::MoveTo { abs: true, x, y })
            | (ScenePathCommand::LineTo(end), PathSegment::LineTo { abs: true, x, y }) => {
                assert_eq!(*end, [x, y]);
                current = *end;
            }
            (ScenePathCommand::LineTo(end), PathSegment::VerticalLineTo { abs: true, y }) => {
                assert_eq!(*end, [current[0], y]);
                current = *end;
            }
            (
                ScenePathCommand::ArcTo {
                    radii,
                    x_axis_rotation_deg,
                    large_arc,
                    clockwise,
                    end,
                },
                PathSegment::EllipticalArc {
                    abs: true,
                    rx,
                    ry,
                    x_axis_rotation,
                    large_arc: large,
                    sweep,
                    x,
                    y,
                },
            ) => {
                assert_eq!(*radii, [rx, ry]);
                assert_eq!(*x_axis_rotation_deg, x_axis_rotation);
                assert_eq!((*large_arc, *clockwise), (large, sweep));
                assert_eq!(*end, [x, y]);
                current = *end;
            }
            (ScenePathCommand::Close, PathSegment::ClosePath { .. }) => {}
            _ => panic!("SVG path diverged at {command:?}: {segment:?}"),
        }
    }
}

fn assert_text(text: &SceneText<'_>, element: Node<'_, '_>) -> Result<()> {
    let span = element.first_element_child().unwrap_or(element);
    let expected: Vec<_> = span.text().unwrap().split_ascii_whitespace().collect();
    assert_eq!(text.text, expected.join(" "));
    assert_eq!(text.position, [number(span, "x"), number(element, "y")]);
    assert_eq!(
        text.dy,
        span.attribute("dy")
            .map_or(0.0, |value| value.parse().unwrap())
    );
    let anchor = if property(element, "text-anchor") == Some("middle") {
        SceneTextAnchor::Middle
    } else {
        SceneTextAnchor::Start
    };
    assert_eq!(text.anchor, anchor);
    if element.attribute("dominant-baseline") == Some("central") {
        assert!(matches!(text.baseline, SceneTextBaseline::Central));
    } else {
        assert!(matches!(text.baseline, SceneTextBaseline::Alphabetic));
    }
    assert_eq!(text.style.fill, ink(color(element, "fill", "black"))?);
    let root_size = number_px(property(element.document().root_element(), "font-size").unwrap());
    let size = property(element, "font-size").map_or(root_size, |value| {
        if let Some(ex) = value.strip_suffix("ex") {
            number_px(ex) * root_size / 2.0
        } else if let Some(em) = value.strip_suffix("em") {
            number_px(em) * root_size
        } else if let Some(percent) = value.strip_suffix('%') {
            number_px(percent) * root_size / 100.0
        } else {
            number_px(value)
        }
    });
    assert_eq!(text.style.size, size);
    let weight = inherited(element, "font-weight").map(|weight| {
        if weight == "bold" {
            700
        } else {
            weight.parse().unwrap()
        }
    });
    assert_eq!(text.style.weight, weight);
    let font = parse_css_font_stack(inherited(element, "font-family").unwrap()).unwrap();
    let families: Vec<_> = font
        .resolved_families()
        .map(|(name, generic)| {
            generic.map_or(SceneFontFamily::Named(name), SceneFontFamily::Generic)
        })
        .collect();
    assert_eq!(text.style.families, families);
    Ok(())
}

fn assert_item(group: &SceneGroup<'_>, item: &SceneItem<'_>, element: Node<'_, '_>) -> Result<()> {
    match (element.tag_name().name(), item) {
        ("rect", SceneItem::Rect(rect)) => {
            let [x, y, width, height, radius] =
                ["x", "y", "width", "height", "rx"].map(|key| number(element, key));
            assert_eq!(
                [
                    rect.bounds.x,
                    rect.bounds.y,
                    rect.bounds.width,
                    rect.bounds.height
                ],
                [x, y, width, height]
            );
            assert_eq!(rect.radius, radius.min(width / 2.0).min(height / 2.0));
            assert_paint(rect.paint, element)?;
        }
        ("circle", SceneItem::Circle(circle)) => {
            assert_eq!(
                circle.center,
                [number(element, "cx"), number(element, "cy")]
            );
            assert_eq!(circle.radius, number(element, "r"));
            assert_paint(circle.paint, element)?;
        }
        ("line", SceneItem::Path(path)) => {
            let [
                ScenePathCommand::MoveTo(start),
                ScenePathCommand::LineTo(end),
            ] = path.commands
            else {
                panic!("expected a line")
            };
            assert_eq!(*start, [number(element, "x1"), number(element, "y1")]);
            assert_eq!(*end, [number(element, "x2"), number(element, "y2")]);
            let stroke = path.paint.stroke.unwrap();
            let dash = element.attribute("stroke-dasharray").map(|value| {
                let (dash, gap) = value.split_once(' ').unwrap();
                [dash.parse().unwrap(), gap.parse().unwrap()]
            });
            assert_eq!(stroke.dash, dash);
            assert_eq!(
                path.end_marker,
                element.attribute("marker-end").map(|_| SceneMarkerRef(0))
            );
            assert_eq!(stroke.color, ink(color(element, "stroke", "none"))?);
            assert_eq!(
                stroke.width,
                number_px(property(element, "stroke-width").unwrap())
            );
        }
        ("path", SceneItem::Path(path)) => {
            let transform: Transform = element.attribute("transform").unwrap().parse().unwrap();
            assert_eq!(
                group.effects.unwrap().transform.unwrap().translation,
                [transform.e, transform.f]
            );
            assert_path(path.commands, element);
            assert_paint(path.paint, element)?;
        }
        ("text", SceneItem::Text(text)) => assert_text(text, element)?,
        _ => panic!("paint order diverged at {element:?}: {item:?}"),
    }
    Ok(())
}

fn assert_activity_marker(
    scene: &PaintScene<'_>,
    root: Node<'_, '_>,
    meter: &OperationWorkMeter,
) -> Result<()> {
    let definition = root
        .descendants()
        .find(|node| node.has_tag_name("marker"))
        .unwrap();
    let marker_path = definition.first_element_child().unwrap();
    let [marker] = scene.markers else {
        panic!("expected one activity marker")
    };
    assert_eq!(
        marker.reference,
        [number(definition, "refX"), number(definition, "refY")]
    );
    assert_eq!(
        [marker.width, marker.height],
        [
            number(definition, "markerWidth"),
            number(definition, "markerHeight")
        ]
    );
    assert_eq!(definition.attribute("orient"), Some("auto"));
    assert!(matches!(marker.units, SceneMarkerUnits::StrokeWidth));
    assert!(matches!(marker.orient, SceneMarkerOrient::Auto));
    assert_path(marker.commands, marker_path);
    assert_paint(marker.paint, marker_path)?;

    let draw = DrawList::from_paint_scene("journey", scene, SceneEdgeLayers::default(), meter)?;
    assert_eq!(draw.markers().len(), 1);
    let expanded = draw.into_expanded_markers(meter)?;
    let axis = expanded.groups().last().unwrap();
    let [DrawItem::Path(shaft), DrawItem::Path(arrow)] = axis.items.as_slice() else {
        panic!("expected the axis and its arrow")
    };
    assert!(shaft.end_marker.is_none());
    let [_, DrawPathCommand::LineTo { end }] = shaft.commands.as_slice() else {
        panic!("expected a shaft")
    };
    let [
        DrawPathCommand::MoveTo { end: base_top },
        DrawPathCommand::LineTo { end: base_bottom },
        DrawPathCommand::LineTo { end: tip },
        DrawPathCommand::Close,
    ] = arrow.commands.as_slice()
    else {
        panic!("expected a triangular arrow")
    };
    assert_eq!(*base_top, [end[0] - 20.0, end[1] - 8.0]);
    assert_eq!(*base_bottom, [end[0] - 20.0, end[1] + 8.0]);
    assert_eq!(*tip, [end[0] + 4.0, end[1]]);
    assert!(
        matches!(arrow.clips.as_slice(), [DrawLocalClip::TransformedRect { bounds, .. }] if bounds.width == 6.0 && bounds.height == 4.0)
    );
    Ok(())
}

fn assert_svg_projection(journey: &Journey, uses_fo: bool) {
    let parity = journey.parity();
    let doc = Document::parse(&parity).unwrap();
    let root = doc.root_element();
    let switches: Vec<_> = doc
        .descendants()
        .filter(|node| node.has_tag_name("switch"))
        .collect();
    assert_eq!(!switches.is_empty(), uses_fo);
    for switch in switches {
        let html = switch.first_element_child().unwrap();
        assert!(html.has_tag_name("foreignObject"));
        let html_lines: Vec<_> = html
            .descendants()
            .filter(Node::is_text)
            .map(|node| node.text().unwrap())
            .collect();
        let svg_lines: Vec<_> = switch
            .descendants()
            .filter(|node| node.has_tag_name("tspan"))
            .filter_map(|node| node.text())
            .collect();
        // ResvgSafe unwraps this switch and preserves the same plain text rows once.
        assert_eq!(html_lines, svg_lines);
    }

    let meter = meter();
    journey
        .visit(&meter, |scene| {
            let compact = write_svg(scene, SvgId::new(ID).unwrap(), &meter)?;
            let compact = Document::parse(&compact).unwrap();
            let parity_vb: Vec<f64> = root
                .attribute("viewBox")
                .unwrap()
                .split_whitespace()
                .map(|part| part.parse::<f64>().unwrap())
                .collect();
            let compact_vb: Vec<f64> = compact
                .root_element()
                .attribute("viewBox")
                .unwrap()
                .split_whitespace()
                .map(|part| part.parse::<f64>().unwrap())
                .collect();
            let expected_height = root.attribute("height").unwrap().parse::<f64>().unwrap();
            assert_eq!(compact_vb[0], parity_vb[0]);
            assert_eq!(compact_vb[1], parity_vb[1]);
            assert_eq!(compact_vb[2], parity_vb[2]);
            assert_eq!(compact_vb[3], expected_height);
            assert_eq!(
                compact
                    .root_element()
                    .attribute("height")
                    .unwrap()
                    .parse::<f64>()
                    .unwrap(),
                expected_height
            );
            assert!(
                !compact
                    .descendants()
                    .any(|node| node.has_tag_name("foreignObject"))
            );
            assert_eq!(scene.metadata.title, Some("Checkout #1 ready"));
            assert_eq!(scene.metadata.description, Some("Confirm & pay"));
            for (tag, expected) in [
                ("title", scene.metadata.title),
                ("desc", scene.metadata.description),
            ] {
                for root in [root, compact.root_element()] {
                    let actual = root
                        .children()
                        .find(|node| node.has_tag_name(tag))
                        .unwrap()
                        .text();
                    assert_eq!(actual, expected);
                }
            }

            let parity_items = root.descendants().filter(|node| {
                node.tag_name().namespace() == Some(SVG_NS)
                    && matches!(
                        node.tag_name().name(),
                        "rect" | "circle" | "line" | "path" | "text"
                    )
                    && !node.ancestors().any(|parent| parent.has_tag_name("defs"))
                    && (!node.has_tag_name("text")
                        || node
                            .first_element_child()
                            .unwrap_or(*node)
                            .text()
                            .is_some_and(|text| !text.trim_matches(' ').is_empty()))
            });
            let mut items = scene
                .groups
                .iter()
                .flat_map(|group| group.items.iter().map(move |item| (group, item)));
            for element in parity_items {
                let (group, item) = items
                    .next()
                    .expect("one paint item per visible SVG element");
                assert_item(group, item, element)?;
            }
            assert!(items.next().is_none());
            assert_activity_marker(scene, root, &meter)
        })
        .unwrap();
}

fn number_px(value: &str) -> f64 {
    value.trim_end_matches("px").parse().unwrap()
}

#[test]
fn classic_modes_follow_parity_geometry_colors_and_paint_order() {
    for mode in [None, Some("old"), Some("tspan")] {
        let mut input = model();
        let mut config = json!({
            "themeCSS": "{ /* ERROR: Unbalanced CSS */ }",
            "themeVariables": {
                "textColor": "#244868", "faceColor": "#eadb8d",
                "actor0": "#77aabb", "actor1": "#990022",
                "fillType0": "#bbaacc", "fillType1": "#175873",
                "fontFamily": "Legend Face, serif", "fontSize": "21px"
            },
            "journey": {
                "actorColours": ["#002200"], "sectionFills": ["#113311", "#339911"],
                "sectionColours": ["#ffffff", "#eeeeee"], "taskFontSize": 18,
                "taskFontFamily": "Caption Face, sans-serif", "maxLabelWidth": 90
            }
        });
        if let Some(mode) = mode {
            config["journey"]["textPlacement"] = json!(mode);
        }
        if mode == Some("tspan") {
            input.tasks[2].task = "Compare<BR />prices".into();
            input.title = None;
        }
        assert_svg_projection(&Journey::new(input, config, None), mode.is_none());
    }
}

#[test]
fn invisible_connectors_keep_the_authored_marker_scale() {
    let journey = Journey::new(
        model(),
        json!({"themeVariables": {"textColor": "none"}}),
        None,
    );
    assert_svg_projection(&journey, true);
}

#[test]
fn explicit_title_sizes_and_blank_caption_rows_follow_svg_placement() {
    for size in ["1.5em", "150%", "3.5ex"] {
        let mut input = model();
        input.tasks[2].task = "  Compare #35;3<br><br/>  #amp; buy  ".into();
        input.tasks[2].people.push("Buyer #35;2".into());
        let journey = Journey::new(
            input,
            json!({
                "themeVariables": {"fontSize": "20px"},
                "journey": {
                    "textPlacement": "tspan", "taskFontSize": 18,
                    "titleFontSize": size, "titleFontFamily": "Title Face, serif",
                    "titleColor": "#123456", "useMaxWidth": false
                }
            }),
            None,
        );
        assert_svg_projection(&journey, false);
    }
}

#[test]
fn theme_v2_replays_wrapping_insets_palette_faces_and_arrow() {
    for preset in [BuiltinPreset::Studio, BuiltinPreset::Blueprint] {
        let theme = ThemeCompiler::new().compile_preset(preset, None).unwrap();
        for mode in [None, Some("fo"), Some("old")] {
            let mut input = model();
            input.tasks[3].task =
                "Verify the full shipping address and confirm the delivery date".into();
            let mut config = json!({"journey": {"width": 140, "height": 45}});
            if let Some(mode) = mode {
                config["journey"]["textPlacement"] = json!(mode);
                config["journey"]["sectionColours"] = json!(["#cedcfa", "#431562"]);
            }
            if mode == Some("fo") {
                config["journey"]["sectionFills"] = json!(["#455677", "#334455"]);
                config["journey"]["actorColours"] = json!(["#778899", "#123456"]);
            }
            let journey = Journey::new(input, config, Some(theme.family("journey")));
            if mode != Some("old") {
                assert!(journey.style.native_text().unwrap().tasks[3].top_inset > 0.0);
            }
            assert_svg_projection(&journey, mode == Some("fo"));
        }
    }
}

#[test]
fn native_scores_and_section_reentry_follow_prepared_geometry() {
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, None)
        .unwrap();
    let mut input = model();
    input.tasks[1].score_is_nan = true;
    input.tasks[2].score = f64::INFINITY;
    input.tasks[3].section.clear();
    input.tasks[3].task = "Finish".into();
    let journey = Journey::new(
        input,
        json!({"journey": {"sectionColours": ["#abcdef", "#123456"]}}),
        Some(theme.family("journey")),
    );
    assert!(matches!(
        journey.layout.tasks[1].mouth,
        JourneyMouthKind::Ambivalent
    ));
    assert_svg_projection(&journey, false);
    let parity = journey.parity();
    let doc = Document::parse(&parity).unwrap();
    journey
        .visit(&meter(), |scene| {
            let task = scene
                .groups
                .iter()
                .flat_map(|group| group.items)
                .find_map(|item| match item {
                    SceneItem::Text(text) if text.text == "Finish" => Some(text),
                    _ => None,
                })
                .unwrap();
            let parity = doc
                .descendants()
                .find(|node| node.has_tag_name("tspan") && node.text() == Some(task.text))
                .unwrap();
            assert_eq!(task.style.fill, ink(color(parity, "fill", "black"))?);
            assert_eq!(task.style.fill, ink("#123456")?);
            Ok(())
        })
        .unwrap();
}

#[test]
fn classic_palette_slots_outside_the_stylesheet_use_layout_paint() {
    let mut input = model();
    input.tasks = (0..10)
        .map(|index| JourneyTask {
            section: format!("Section {index}"),
            task: format!("Task {index}"),
            task_type: format!("Section {index}"),
            score: f64::from(index % 5),
            score_is_nan: false,
            section_index: None,
            people: vec![format!("Actor {index}")],
        })
        .collect();
    let journey = Journey::new(
        input,
        json!({"journey": {
            "textPlacement": "tspan", "sectionFills": vec!["#118844"; 10], "sectionColours": []
        }}),
        None,
    );
    assert_svg_projection(&journey, false);
}

fn assert_rejected(journey: &Journey, reason: &str) {
    let result = journey.visit::<()>(&meter(), |_| panic!("partial or unsupported scene"));
    assert!(
        matches!(result, Err(Error::UnsupportedSvgOutputProfile { reason: actual, .. }) if actual == reason),
        "{result:?}"
    );
}

#[test]
fn rejects_non_finite_face_axis_and_card_geometry() {
    for score in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut input = model();
        input.tasks[1].score = score;
        input.tasks[1].score_is_nan = score.is_nan();
        let journey = Journey::new(input, json!({}), None);
        assert!(
            journey.layout.tasks[1]
                .face_cy
                .is_none_or(|y| !y.is_finite())
        );
        assert_rejected(&journey, "journey face geometry");
    }
    let mut journey = Journey::new(model(), json!({}), None);
    journey.layout.tasks[1].face_cy = Some(f64::NAN);
    assert_rejected(&journey, "journey face geometry");
    journey.layout.tasks[1].face_cy = Some(360.0);
    journey.layout.activity_line.y2 = f64::INFINITY;
    assert_rejected(&journey, "journey scene geometry");
    journey.layout.tasks[1].width = f64::NAN;
    assert_rejected(&journey, "non-finite or negative family geometry");
}

#[test]
fn rejects_unsupported_looks_css_html_and_host_dependent_typography() {
    for (config, reason) in [
        (json!({"look": "neo"}), "diagram look"),
        (json!({"look": "handDrawn"}), "diagram look"),
        (
            json!({"themeCSS": "text { fill: red; }"}),
            "custom theme CSS",
        ),
        (
            json!({"themeVariables": {"fillType0": "var(--section-fill)"}}),
            "unresolved family paint",
        ),
        (
            json!({"journey": {"taskFontFamily": "var(--caption-font)"}}),
            "unresolved family font stack",
        ),
        (
            json!({"themeVariables": {"fontFamily": "var(--legend-font)"}}),
            "unresolved family font stack",
        ),
        (
            json!({"journey": {"titleFontFamily": "var(--title-font)"}}),
            "unresolved family font stack",
        ),
        (
            json!({"themeVariables": {"fontSize": "1.25rem"}}),
            "journey root font size",
        ),
        (json!({"fontSize": "125%"}), "journey root font size"),
        (
            json!({"journey": {"titleFontSize": "2rem"}}),
            "journey title font size",
        ),
        (
            json!({"journey": {"titleFontSize": "0rem"}}),
            "journey title font size",
        ),
        (
            json!({"journey": {"titleFontSize": "large"}}),
            "journey title font size",
        ),
        (
            json!({"journey": {"taskFontSize": "2rem"}}),
            "journey task font size",
        ),
    ] {
        assert_rejected(&Journey::new(model(), config, None), reason);
    }
    for (mode, input) in [
        ("old", "<strong>Pay</strong>"),
        ("tspan", "#lt;b#gt;Pay#lt;/b#gt;"),
        ("fo", "<foreignObject>Pay</foreignObject>"),
        ("fo", "Pay<br>now"),
    ] {
        let mut diagram = model();
        diagram.tasks[2].task = input.into();
        assert_rejected(
            &Journey::new(diagram, json!({"journey": {"textPlacement": mode}}), None),
            "journey HTML label",
        );
    }

    let mut diagram = model();
    diagram.tasks[0].people = vec!["<strong>Buyer</strong>".into()];
    assert_rejected(
        &Journey::new(diagram, json!({"journey": {"maxLabelWidth": 15}}), None),
        "journey HTML label",
    );
}

#[test]
fn budget_and_cancellation_stop_before_the_visitor() {
    let journey = Journey::new(model(), json!({}), None);
    let complete = meter();
    journey.visit(&complete, |_| Ok(())).unwrap();
    let policy = |limit| {
        RenderResourcePolicy::default()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, limit)
            .unwrap()
    };
    let exact = OperationWorkMeter::new(policy(complete.used()));
    journey.visit(&exact, |_| Ok(())).unwrap();
    assert_eq!(exact.used(), complete.used());
    for limit in [18, complete.used() - 1] {
        let limited = OperationWorkMeter::new(policy(limit));
        let result = journey.visit::<()>(&limited, |_| panic!("partially projected scene"));
        assert!(
            matches!(result, Err(Error::ResourceLimitExceeded(error)) if error.limit == "max_layout_work_units" && error.actual > limit)
        );
        assert!(limited.used() > 0);
    }

    for cancel_early in [true, false] {
        let control = OperationControl::new();
        let cancelled =
            OperationWorkMeter::new_with_control(RenderResourcePolicy::default(), control.clone());
        if cancel_early {
            control.cancel();
        }
        let result = with_journey_compact_scene::<()>(
            &journey.layout,
            &journey.model,
            &journey.style,
            &journey.config,
            None,
            &CancellingMeasurer(&control),
            &viewport(),
            None,
            true,
            &cancelled,
            |_| panic!("visitor called after cancellation"),
        );
        assert!(
            matches!(result, Err(Error::Cancelled(error)) if error.phase == OperationPhase::Emit)
        );
        assert_eq!(cancelled.used() == 0, cancel_early);
    }
}
