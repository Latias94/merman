use merman_model::{OperationControl, families::timeline::TimelineTask, family::DiagramFamilyId};
use merman_render_core::{
    paint_scene::draw_list::{DrawItem, DrawList, DrawLocalClip, DrawPathCommand, DrawRole},
    resources::{RenderResourcePolicy, ResourceLimitId},
    svg_css::SvgId,
    text::DeterministicTextMeasurer,
};
use merman_theme_contract::v2::{BuiltinPreset, FamilyTheme, ThemeCompiler};
use roxmltree::{Document, Node};
use serde_json::json;
use svgtypes::{SimplePathSegment, SimplifyingPathParser, Transform};

use super::*;
use crate::compact::CancellingMeasurer;
use crate::timeline::{prepare_timeline_diagram, render_timeline_svg, tests::presentation_config};

fn model() -> TimelineDiagramModel {
    TimelineDiagramModel {
        title: Some("Release timeline".into()),
        acc_title: Some("Release & followup".into()),
        acc_descr: Some("First < second".into()),
        sections: vec!["Planning".into(), "Delivery".into()],
        tasks: vec![
            TimelineTask {
                id: 0,
                section: "Planning".into(),
                section_index: Some(0),
                task_type: "Planning".into(),
                task: "Prepare<br>Review".into(),
                score: 0,
                events: vec!["First<br>Draft".into(), "Feedback".into()],
            },
            TimelineTask {
                id: 1,
                section: "Delivery".into(),
                section_index: Some(1),
                task_type: "Delivery".into(),
                task: "Ship".into(),
                score: 0,
                events: vec!["Publish".into()],
            },
        ],
        ..Default::default()
    }
}

fn meter() -> OperationWorkMeter {
    OperationWorkMeter::new(RenderResourcePolicy::default())
}

struct Timeline {
    model: TimelineDiagramModel,
    config: PresentationConfig,
    layout: TimelineDiagramLayout,
    style: TimelineStyle,
    measurer: DeterministicTextMeasurer,
}

impl Timeline {
    fn new(
        model: TimelineDiagramModel,
        config: PresentationConfig,
        native: Option<&FamilyTheme>,
    ) -> Self {
        let measurer = DeterministicTextMeasurer::default();
        let (layout, style) =
            prepare_timeline_diagram(&model, &config, native, &measurer, &meter()).unwrap();
        Self {
            model,
            config,
            layout,
            style,
            measurer,
        }
    }

    fn id() -> SvgId<'static> {
        SvgId::new("roadmap").unwrap()
    }

    fn viewport() -> RootViewportContext<'static> {
        RootViewportContext::new(DiagramFamilyId::TIMELINE, Self::id()).with_canvas_padding(3.0)
    }

    fn parity(&self) -> String {
        render_timeline_svg(
            &self.layout,
            &self.style,
            Self::id(),
            &Self::viewport(),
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
        with_timeline_compact_scene(
            &self.layout,
            &self.model,
            &self.style,
            &self.config,
            &self.measurer,
            &Self::viewport(),
            None,
            true,
            meter,
            visit,
        )
    }
}

fn translation(element: Node<'_, '_>) -> [f64; 2] {
    element
        .ancestors()
        .filter_map(|node| node.attribute("transform"))
        .map(|raw| raw.parse::<Transform>().unwrap())
        .fold([0.0; 2], |[x, y], next| [x + next.e, y + next.f])
}

fn number(element: Node<'_, '_>, name: &str) -> f64 {
    element.attribute(name).unwrap().parse().unwrap()
}

fn assert_point(point: [f64; 2], expected: [f64; 2]) {
    assert!(
        (point[0] - expected[0]).abs() < 1e-9 && (point[1] - expected[1]).abs() < 1e-9,
        "{point:?} != {expected:?}"
    );
}

fn assert_line(path: &ScenePath<'_>, element: Node<'_, '_>) {
    let [ox, oy] = translation(element);
    let [
        ScenePathCommand::MoveTo(start),
        ScenePathCommand::LineTo(end),
    ] = path.commands
    else {
        panic!("expected a line")
    };
    assert_point(
        *start,
        [ox + number(element, "x1"), oy + number(element, "y1")],
    );
    assert_point(
        *end,
        [ox + number(element, "x2"), oy + number(element, "y2")],
    );
}

fn assert_card_path(path: &ScenePath<'_>, element: Node<'_, '_>) {
    let [ox, oy] = translation(element);
    let mut segments = SimplifyingPathParser::from(element.attribute("d").unwrap());
    for command in path.commands {
        let segment = segments.next().expect("SVG path segment").unwrap();
        match (command, segment) {
            (ScenePathCommand::MoveTo(end), SimplePathSegment::MoveTo { x, y })
            | (ScenePathCommand::LineTo(end), SimplePathSegment::LineTo { x, y }) => {
                assert_point(*end, [ox + x, oy + y]);
            }
            (
                ScenePathCommand::QuadTo { control, end },
                SimplePathSegment::Quadratic { x1, y1, x, y },
            ) => {
                assert_point(*control, [ox + x1, oy + y1]);
                assert_point(*end, [ox + x, oy + y]);
            }
            (ScenePathCommand::Close, SimplePathSegment::ClosePath) => {}
            _ => panic!("card path diverged at {command:?}: {segment:?}"),
        }
    }
    assert!(segments.next().is_none());
}

#[test]
fn horizontal_timeline_replays_parity_geometry_text_and_paint_order() {
    let timeline = Timeline::new(
        model(),
        presentation_config(json!({
            "themeVariables": {"cScale0": "#19324b", "cScaleLabel0": "#4b7dff", "cScaleInv0": "#4b3219", "cScaleLabel11": "#123456"}
        })),
        None,
    );
    let parity = timeline.parity();
    let doc = Document::parse(&parity).unwrap();
    let meter = meter();
    timeline
        .visit(&meter, |scene| {
            assert_eq!(scene.metadata.title, timeline.model.acc_title.as_deref());
            assert_eq!(
                scene.metadata.description,
                timeline.model.acc_descr.as_deref()
            );
            let compact = write_svg(scene, Timeline::id(), &meter)?;
            let compact = Document::parse(&compact).unwrap();
            assert_eq!(
                doc.root_element().attribute("viewBox"),
                compact.root_element().attribute("viewBox")
            );
            let mut items = scene.groups.iter().flat_map(|group| group.items);
            let mut baseline = 0.0;
            for element in doc.descendants().filter(|node| {
                node.has_tag_name("line")
                    || node.has_tag_name("tspan")
                    || (node.has_tag_name("path")
                        && node.attribute("class") == Some("node-bkg node-undefined"))
                    || (node.has_tag_name("text") && node.attribute("font-size").is_some())
            }) {
                let item = items
                    .next()
                    .expect("one paint item per visible SVG element");
                let origin = translation(element);
                let event = element
                    .ancestors()
                    .any(|node| node.attribute("class") == Some("eventWrapper"));
                let first_section = element
                    .ancestors()
                    .any(|node| node.attribute("class") == Some("timeline-node section--1"));
                match (element.tag_name().name(), item) {
                    ("path", SceneItem::Path(path)) => {
                        assert_card_path(path, element);
                        if first_section {
                            assert_eq!(
                                path.paint.fill,
                                fill(if event { "#1e3c5a" } else { "#19324b" })?
                            );
                        }
                    }
                    ("line", SceneItem::Path(path)) => {
                        assert_line(path, element);
                        let stroke = path.paint.stroke.unwrap();
                        if element.attribute("marker-end").is_some() {
                            assert_eq!(path.end_marker, Some(SceneMarkerRef(0)));
                            let dashed = element.attribute("stroke-dasharray").is_some();
                            assert_eq!(stroke.dash, dashed.then_some([5.0, 5.0]));
                            assert_eq!(stroke.width, number(element, "stroke-width"));
                            assert_eq!(stroke.color, ink("#123456")?);
                        } else if first_section {
                            assert_eq!(
                                stroke.color,
                                ink(if event { "#5a3c1e" } else { "#4b3219" })?
                            );
                            assert_eq!(stroke.width, 3.0);
                        }
                    }
                    ("tspan", SceneItem::Text(text)) => {
                        let dy = element
                            .attribute("dy")
                            .unwrap()
                            .trim_end_matches("em")
                            .parse::<f64>()
                            .unwrap();
                        if element.prev_sibling_element().is_none() {
                            baseline = origin[1];
                        }
                        baseline += dy * 16.0;
                        assert_eq!(Some(text.text), element.text());
                        assert_point(text.position, [origin[0], baseline]);
                        assert_eq!(text.anchor, SceneTextAnchor::Middle);
                        assert!(matches!(text.baseline, SceneTextBaseline::Middle));
                        if first_section {
                            assert_eq!(
                                text.style.fill,
                                ink(if event { "#5a96ff" } else { "#4b7dff" })?
                            );
                        }
                    }
                    ("text", SceneItem::Text(text)) => {
                        assert_eq!(Some(text.text), element.text());
                        assert_eq!(text.style.size, 32.0);
                        assert_eq!(text.style.weight, Some(700));
                        assert_eq!(text.anchor, SceneTextAnchor::Start);
                        assert_point(text.position, [number(element, "x"), number(element, "y")]);
                    }
                    _ => panic!("paint order diverged at {element:?}: {item:?}"),
                }
            }
            assert!(items.next().is_none());
            Ok(())
        })
        .unwrap();
}

#[test]
fn horizontal_markers_resolve_in_svg_and_expand_for_direct_paint() {
    let timeline = Timeline::new(model(), PresentationConfig::default(), None);
    let parity = timeline.parity();
    let doc = Document::parse(&parity).unwrap();
    let marker = doc
        .descendants()
        .find(|node| node.has_tag_name("marker"))
        .unwrap();
    let dimension = ["markerWidth", "markerHeight"].map(|key| number(marker, key));
    let reference = ["refX", "refY"].map(|key| number(marker, key));
    assert_eq!(marker.attribute("id"), Some("roadmap-arrowhead"));
    assert_eq!(marker.attribute("orient"), Some("auto"));
    let shafts = doc
        .descendants()
        .filter(|node| node.attribute("marker-end").is_some())
        .collect::<Vec<_>>();
    assert_eq!(shafts.len(), 3);
    assert!(
        shafts
            .iter()
            .all(|shaft| shaft.attribute("marker-end") == Some("url(#roadmap-arrowhead)"))
    );
    let meter = meter();
    timeline.visit(&meter, |scene| {
        let [arrow] = scene.markers else { panic!("expected an arrow definition") };
        assert_eq!([arrow.width, arrow.height], dimension);
        assert_eq!(arrow.reference, reference);
        assert!(matches!(arrow.units, SceneMarkerUnits::StrokeWidth));
        assert!(matches!(arrow.orient, SceneMarkerOrient::Auto));
        let compact = write_svg(scene, Timeline::id(), &meter)?;
        let compact = Document::parse(&compact).unwrap();
        let marker_id = compact.descendants().find(|node| node.has_tag_name("marker")).unwrap().attribute("id").unwrap();
        let references = compact.descendants().filter_map(|node| node.attribute("marker-end")).collect::<Vec<_>>();
        assert_eq!(references, vec![format!("url(#{marker_id})"); shafts.len()]);
        // Horizontal Parity already has a live marker, so ResvgSafe preserves that reference.
        // The direct consumer expands the same marker after its shaft at each endpoint.
        let draw = DrawList::from_paint_scene("timeline", scene, SceneEdgeLayers::default(), &meter)?;
        let expanded = draw.into_expanded_markers(&meter)?;
        assert!(expanded.markers().is_empty());
        let edges = expanded.groups().iter().filter(|group| group.role == DrawRole::Edge).collect::<Vec<_>>();
        assert_eq!(edges.len(), shafts.len());
        for (edge, parity) in edges.into_iter().zip(shafts) {
            let [DrawItem::Path(shaft), DrawItem::Path(head)] = &edge.items[..] else { panic!("expected a shaft and an expanded arrow") };
            assert_eq!(shaft.end_marker, None);
            assert_eq!(head.end_marker, None);
            assert!(matches!(&head.clips[..], [DrawLocalClip::TransformedRect { bounds, .. }] if [bounds.width, bounds.height] == dimension));
            let [x, y] = ["x2", "y2"].map(|key| number(parity, key));
            let width = number(parity, "stroke-width");
            let [DrawPathCommand::MoveTo { end: a }, DrawPathCommand::LineTo { end: b }, DrawPathCommand::LineTo { end: tip }, DrawPathCommand::Close] = head.commands[..] else { panic!("expected a triangular marker") };
            if parity.attribute("stroke-dasharray").is_some() {
                assert_eq!(shaft.paint.stroke.unwrap().dash, Some([5.0, 5.0]));
                assert_point(a, [x + 2.0 * width, y - 5.0 * width]);
                assert_point(b, [x - 2.0 * width, y - 5.0 * width]);
                assert_point(tip, [x, y + width]);
            } else {
                assert_eq!(shaft.paint.stroke.unwrap().dash, None);
                assert_point(a, [x - 5.0 * width, y - 2.0 * width]);
                assert_point(b, [x - 5.0 * width, y + 2.0 * width]);
                assert_point(tip, [x + width, y]);
            }
        }
        Ok(())
    }).unwrap();
}

#[test]
fn native_cards_event_accents_markers_and_typography_match_svg() {
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, None)
        .unwrap();
    let family = theme.family("timeline");
    let timeline = Timeline::new(model(), PresentationConfig::default(), Some(family));
    let parity = timeline.parity();
    let doc = Document::parse(&parity).unwrap();
    timeline
        .visit(&meter(), |scene| {
            let marker_path = doc
                .descendants()
                .find(|node| {
                    node.parent_element()
                        .is_some_and(|parent| parent.has_tag_name("marker"))
                })
                .unwrap();
            assert_eq!(
                scene.markers[0].paint.fill,
                fill(marker_path.attribute("fill").unwrap())?
            );
            let mut items = scene.groups.iter().flat_map(|group| group.items);
            for element in doc.descendants().filter(|node| {
                matches!(node.tag_name().name(), "rect" | "line" | "tspan")
                    || (node.has_tag_name("text") && node.attribute("font-size").is_some())
            }) {
                match (element.tag_name().name(), items.next().unwrap()) {
                    ("rect", SceneItem::Rect(rect)) => {
                        assert_point([rect.bounds.x, rect.bounds.y], translation(element));
                        assert_point(
                            [rect.bounds.width, rect.bounds.height],
                            [number(element, "width"), number(element, "height")],
                        );
                        assert_eq!(rect.radius, number(element, "rx"));
                        assert_eq!(rect.paint.fill, fill(element.attribute("fill").unwrap())?);
                        assert_eq!(
                            rect.paint.stroke.unwrap().color,
                            ink(element.attribute("stroke").unwrap())?
                        );
                    }
                    ("line", SceneItem::Path(path)) => {
                        assert_line(path, element);
                        assert_eq!(
                            path.paint.stroke.unwrap().width,
                            number(element, "stroke-width")
                        );
                        assert_eq!(
                            path.paint.stroke.unwrap().color,
                            ink(element.attribute("stroke").unwrap())?
                        );
                    }
                    ("tspan" | "text", SceneItem::Text(text)) => {
                        let parent = if element.has_tag_name("tspan") {
                            element.parent_element().unwrap()
                        } else {
                            element
                        };
                        let weight = if element.has_tag_name("tspan") {
                            family.typography.label_weight
                        } else {
                            family.typography.title_weight
                        };
                        assert_eq!(text.style.weight, Some(weight));
                        assert_eq!(text.style.fill, ink(parent.attribute("fill").unwrap())?);
                        assert_eq!(Some(text.text), element.text());
                    }
                    (_, item) => panic!("native paint order diverged at {element:?}: {item:?}"),
                }
            }
            assert!(items.next().is_none());
            Ok(())
        })
        .unwrap();
}

#[test]
fn explicit_font_size_positions_wrapped_lines_and_host_relative_root_falls_back() {
    for raw in ["1.25rem", "125%"] {
        let host_relative = Timeline::new(
            model(),
            presentation_config(json!({
                "fontSize": 24, "themeVariables": {"fontSize": raw}
            })),
            None,
        );
        assert!(host_relative.visit::<()>(&meter(), |_| Ok(())).is_err());
    }

    let mut model = model();
    model.tasks[1].task = "ABCDEFGHIJKLMNOPQRSTUVWX abcdefghijklmnopqrstuvwx".into();
    let timeline = Timeline::new(
        model,
        presentation_config(json!({
            "fontSize": 24, "themeVariables": {"fontSize": "20px"}
        })),
        None,
    );
    let node = &timeline.layout.sections[1].tasks[0].node;
    assert_eq!(
        node.label_lines,
        ["ABCDEFGHIJKLMNOPQRSTUVWX", "abcdefghijklmnopqrstuvwx"]
    );
    timeline
        .visit(&meter(), |scene| {
            let labels = scene
                .groups
                .iter()
                .flat_map(|group| group.items)
                .filter_map(|item| match item {
                    SceneItem::Text(text) => Some(text),
                    _ => None,
                })
                .collect::<Vec<_>>();
            let first = labels
                .iter()
                .position(|text| text.text == node.label_lines[0])
                .unwrap();
            let [line1, line2] = &labels[first..first + 2] else {
                unreachable!()
            };
            assert_eq!(line2.text, node.label_lines[1]);
            assert_eq!(line1.style.size, 20.0);
            assert_eq!(line2.style.size, 20.0);
            assert_point(
                line1.position,
                [
                    node.x + node.width / 2.0,
                    svg_number(node.y) + node.padding / 2.0 + 20.0,
                ],
            );
            assert_point(
                line2.position,
                [line1.position[0], line1.position[1] + 22.0],
            );
            assert_eq!(labels.last().unwrap().style.size, 40.0);
            Ok(())
        })
        .unwrap();
}

#[test]
fn unsupported_direction_themes_and_html_fall_back() {
    let rejects = |timeline: &Timeline, reason: &str| {
        let result = timeline.visit::<()>(&meter(), |_| panic!("unsupported scene for {reason}"));
        assert!(
            matches!(result, Err(merman_render_core::Error::UnsupportedSvgOutputProfile { reason: actual, .. }) if actual == reason),
            "{result:?}"
        );
    };
    let mut vertical = model();
    vertical.direction = TimelineDirection::TopDown;
    let vertical = Timeline::new(vertical, PresentationConfig::default(), None);
    assert!(vertical.parity().contains("undefined-arrowhead"));
    rejects(&vertical, "timeline direction");
    for (value, reason) in [
        (
            json!({"theme": "redux-color"}),
            "timeline Redux drop shadow",
        ),
        (json!({"theme": "unknown"}), "timeline theme"),
        (json!({"look": "neo"}), "diagram look"),
        (json!({"look": "handDrawn"}), "diagram look"),
        (
            json!({"themeCSS": "text { fill: red; }"}),
            "custom theme CSS",
        ),
        (json!({"htmlLabels": true}), "timeline HTML labels"),
        (
            json!({"timeline": {"htmlLabels": true}}),
            "timeline HTML labels",
        ),
    ] {
        rejects(
            &Timeline::new(model(), presentation_config(value), None),
            reason,
        );
    }
    for (label, reason) in [
        ("fa:fa-user", "timeline label icons"),
        ("<strong>Ship</strong>", "timeline HTML label"),
        ("<foreignObject>Ship</foreignObject>", "timeline HTML label"),
    ] {
        let mut model = model();
        model.tasks[1].events[0] = label.into();
        rejects(
            &Timeline::new(model, PresentationConfig::default(), None),
            reason,
        );
    }
    let mut control_title = model();
    control_title.title = Some("Release\ttimeline".into());
    rejects(
        &Timeline::new(control_title, PresentationConfig::default(), None),
        "family SVG text whitespace normalization",
    );
    // Multi-word labels collapsed by SVG whitespace rules must succeed and match Parity.
    let mut spaced = model();
    spaced.tasks[1].events[0] = "Ship today".into();
    let timeline = Timeline::new(spaced, PresentationConfig::default(), None);
    let compact = timeline
        .visit(&meter(), |scene| write_svg(scene, Timeline::id(), &meter()))
        .expect("multi-word timeline label should succeed");
    assert!(compact.contains("Ship today"));
}

#[test]
fn emit_budget_and_mid_scene_cancellation_prevent_visitor_calls() {
    let timeline = Timeline::new(model(), PresentationConfig::default(), None);
    let run = |meter| timeline.visit::<()>(meter, |_| panic!("partial scene"));
    let limited = OperationWorkMeter::new(
        RenderResourcePolicy::default()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 18)
            .unwrap(),
    );
    assert!(
        matches!(run(&limited), Err(merman_render_core::Error::ResourceLimitExceeded(error)) if error.limit == "max_layout_work_units" && error.actual > 18)
    );
    assert!(limited.used() > 0);
    let control = OperationControl::new();
    let cancelled =
        OperationWorkMeter::new_with_control(RenderResourcePolicy::default(), control.clone());
    let result = with_timeline_compact_scene::<()>(
        &timeline.layout,
        &timeline.model,
        &timeline.style,
        &timeline.config,
        &CancellingMeasurer(&control),
        &Timeline::viewport(),
        None,
        true,
        &cancelled,
        |_| panic!("partial scene"),
    );
    assert!(
        matches!(result, Err(merman_render_core::Error::Cancelled(error)) if error.phase == OperationPhase::Emit)
    );
    assert!(cancelled.used() > 0);
}
