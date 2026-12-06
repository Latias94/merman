use merman_model::{
    MermaidConfig, OperationControl, SourceSpan,
    families::railroad::{
        MAX_RAILROAD_EXPR_DEPTH, RailroadAstNode, RailroadDiagramModel, RailroadRepeatBound,
        RailroadRuleModel,
    },
    family::DiagramFamilyId,
    presentation::PresentationConfig,
    resources::InputResourcePolicy,
};
use merman_render_core::{
    paint_scene::draw_list::{DRAW_LIST_SCHEMA_VERSION, DrawList},
    resources::{RenderResourcePolicy, ResourceLimitId},
    svg_css::SvgId,
    text::DeterministicTextMeasurer,
};
use merman_theme_contract::v2::{Appearance, BuiltinPreset, ThemeCompiler};
use roxmltree::Node;
use svgtypes::{PathParser, PathSegment};

use super::*;
use crate::railroad::{prepare_railroad_render_with_work_meter, render_prepared_railroad_svg};

const SPAN: SourceSpan = SourceSpan { start: 0, end: 0 };

fn terminal(value: &str) -> RailroadAstNode {
    RailroadAstNode::Terminal {
        value: value.into(),
        span: SPAN,
        selection: SPAN,
    }
}

fn repetition(
    element: RailroadAstNode,
    min: RailroadRepeatBound,
    max: RailroadRepeatBound,
) -> RailroadAstNode {
    RailroadAstNode::Repetition {
        element: Box::new(element),
        min,
        max,
        separator: None,
        span: SPAN,
    }
}

fn model(definition: RailroadAstNode) -> RailroadDiagramModel {
    RailroadDiagramModel {
        acc_title: Some("Grammar & tokens".into()),
        acc_descr: Some("Terms < expressions".into()),
        title: Some("Grammar".into()),
        rules: vec![RailroadRuleModel {
            name: "expr".into(),
            definition,
        }],
    }
}

fn meter() -> OperationWorkMeter {
    OperationWorkMeter::new(RenderResourcePolicy::default())
}

fn config(value: serde_json::Value) -> PresentationConfig {
    PresentationConfig::from_config_controlled(
        MermaidConfig::from_value(value),
        &InputResourcePolicy::default(),
        &OperationControl::new(),
    )
    .unwrap()
    .unwrap()
}

fn number(node: Node<'_, '_>, attr: &str) -> f64 {
    node.attribute(attr).unwrap().parse().unwrap()
}

fn translation(node: Node<'_, '_>) -> [f64; 2] {
    let mut offset = [0.0; 2];
    for transform in node
        .ancestors()
        .filter_map(|node| node.attribute("transform"))
    {
        let (x, y) = transform
            .strip_prefix("translate(")
            .unwrap()
            .strip_suffix(')')
            .unwrap()
            .split_once(',')
            .unwrap();
        offset[0] += x.trim().parse::<f64>().unwrap();
        offset[1] += y.trim().parse::<f64>().unwrap();
    }
    offset
}

fn assert_point(actual: [f64; 2], local: [f64; 2], offset: [f64; 2]) {
    for index in 0..2 {
        let expected = local[index] + offset[index];
        assert!(
            (actual[index] - expected).abs() < 1e-9,
            "{actual:?} != {local:?} + {offset:?}"
        );
    }
}

fn assert_svg_paint(scene: &PaintScene<'_>, root: Node<'_, '_>) {
    let view_box = scene.viewport.view_box;
    let actual_view_box = [view_box.x, view_box.y, view_box.width, view_box.height]
        .map(|value| merman_render_core::number_format::canonical_number(value).to_string())
        .join(" ");
    assert_eq!(Some(actual_view_box.as_str()), root.attribute("viewBox"));
    assert_eq!(
        scene.metadata.title,
        root.children()
            .find(|node| node.has_tag_name("title"))
            .and_then(|node| node.text())
    );
    assert_eq!(
        scene.metadata.description,
        root.children()
            .find(|node| node.has_tag_name("desc"))
            .and_then(|node| node.text())
    );

    let mut items = scene.groups.iter().flat_map(|group| group.items);
    for node in root.descendants().filter(|node| {
        node.is_element() && matches!(node.tag_name().name(), "rect" | "text" | "circle" | "path")
    }) {
        let item = items
            .next()
            .expect("one paint item per visible parity element");
        let offset = translation(node);
        match (item, node.tag_name().name()) {
            (SceneItem::Rect(rect), "rect") => {
                assert_point(
                    [rect.bounds.x, rect.bounds.y],
                    [number(node, "x"), number(node, "y")],
                    offset,
                );
                assert_eq!(rect.bounds.width, number(node, "width"));
                assert_eq!(rect.bounds.height, number(node, "height"));
                assert_eq!(
                    rect.radius,
                    node.attribute("rx")
                        .map_or(0.0, |radius| radius.parse().unwrap())
                );
            }
            (SceneItem::Text(text), "text") => {
                assert_eq!(Some(text.text), node.text());
                assert_point(
                    text.position,
                    [number(node, "x"), number(node, "y")],
                    offset,
                );
                let rule_name = node.attribute("class") == Some("railroad-rule-name");
                assert_eq!(
                    text.anchor,
                    if rule_name {
                        SceneTextAnchor::Start
                    } else {
                        SceneTextAnchor::Middle
                    }
                );
                assert!(matches!(
                    (rule_name, text.baseline),
                    (true, SceneTextBaseline::Alphabetic) | (false, SceneTextBaseline::Middle)
                ));
            }
            (SceneItem::Circle(circle), "circle") => {
                assert_point(
                    circle.center,
                    [number(node, "cx"), number(node, "cy")],
                    offset,
                );
                assert_eq!(circle.radius, number(node, "r"));
            }
            (SceneItem::Path(path), "path") => {
                let expected = PathParser::from(node.attribute("d").unwrap())
                    .collect::<std::result::Result<Vec<_>, _>>()
                    .unwrap();
                assert_eq!(path.commands.len(), expected.len());
                for (command, segment) in path.commands.iter().zip(expected) {
                    match (command, segment) {
                        (
                            ScenePathCommand::MoveTo(point),
                            PathSegment::MoveTo { abs: true, x, y },
                        )
                        | (
                            ScenePathCommand::LineTo(point),
                            PathSegment::LineTo { abs: true, x, y },
                        ) => assert_point(*point, [x, y], offset),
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
                            assert_point(*end, [x, y], offset);
                        }
                        _ => panic!("paint command {command:?} diverges from SVG {segment:?}"),
                    }
                }
            }
            _ => panic!("paint order diverged at {node:?}: {item:?}"),
        }
    }
    assert!(items.next().is_none());
}

#[test]
fn simple_rule_matches_svg_and_draw_list() {
    let model = model(terminal("token & <"));
    let measurer = DeterministicTextMeasurer::default();
    let meter = meter();
    let config = config(serde_json::json!({ "railroad": { "useMaxWidth": false } }));
    let prepared = prepare_railroad_render_with_work_meter(
        &model, "railroad", &config, None, &measurer, &meter,
    )
    .unwrap();
    let id = SvgId::new("railroad-simple").unwrap();
    let viewport = RootViewportContext::new(DiagramFamilyId::RAILROAD, id).with_canvas_padding(2.5);
    let svg = render_prepared_railroad_svg(&prepared, id, &viewport, &meter).unwrap();
    let document = roxmltree::Document::parse(svg.as_str()).unwrap();
    let canvas = ink("#fff").unwrap();
    with_railroad_compact_scene(&prepared, &viewport, Some(canvas), &meter, |scene| {
        assert_svg_paint(scene, document.root_element());
        assert_eq!(scene.viewport.canvas, Some(canvas));
        let [
            SceneItem::Rect(terminal),
            SceneItem::Text(_),
            SceneItem::Text(name),
            SceneItem::Circle(start),
            SceneItem::Circle(end),
            SceneItem::Path(first),
            SceneItem::Path(last),
        ] = scene.groups[0].items
        else {
            panic!("unexpected simple rule paint: {:?}", scene.groups[0].items);
        };
        assert_eq!(terminal.radius, 10.0);
        assert_eq!(name.text, "expr =");
        assert_eq!(name.style.weight, Some(700));
        assert_eq!(start.radius, 5.0);
        assert_eq!(end.radius, 5.0);
        for path in [first, last] {
            let stroke = path.paint.stroke.unwrap();
            assert_eq!(stroke.width, 2.0);
            assert_eq!(stroke.line_cap, SceneLineCap::Butt);
            assert_eq!(stroke.line_join, SceneLineJoin::Miter);
        }
        let draw =
            DrawList::from_paint_scene("railroad", scene, SceneEdgeLayers::default(), &meter)?;
        assert_eq!(draw.schema_version(), DRAW_LIST_SCHEMA_VERSION);
        let compact = write_svg(scene, id, &meter)?;
        let compact = roxmltree::Document::parse(&compact).unwrap();
        assert_eq!(
            compact.root_element().attribute("viewBox"),
            document.root_element().attribute("viewBox")
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn compound_rule_matches_native_dark_svg_in_painter_order() {
    use RailroadRepeatBound as Bound;
    let mut model = model(RailroadAstNode::Sequence {
        elements: vec![
            RailroadAstNode::Optional {
                element: Box::new(RailroadAstNode::Choice {
                    alternatives: vec![
                        terminal("left"),
                        RailroadAstNode::NonTerminal {
                            name: "identifier".into(),
                            span: SPAN,
                            selection: SPAN,
                        },
                        RailroadAstNode::Special {
                            text: "special".into(),
                            span: SPAN,
                            selection: SPAN,
                        },
                    ],
                    span: SPAN,
                }),
                span: SPAN,
            },
            repetition(terminal("zero"), Bound::ZERO, Bound::INFINITY),
            repetition(terminal("one"), Bound::ONE, Bound::INFINITY),
            repetition(
                terminal("count"),
                Bound::try_from(2.0).unwrap(),
                Bound::try_from(4.0).unwrap(),
            ),
        ],
        span: SPAN,
    });
    model.rules.push(RailroadRuleModel {
        name: "next".into(),
        definition: terminal("last"),
    });
    let native = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Dark))
        .unwrap();
    let family = native.family("railroad");
    let config = config(serde_json::json!({ "railroad": {
        "arcRadius": 6.2537, "horizontalSeparation": 8.1747, "verticalSeparation": 3.7337
    } }));
    let measurer = DeterministicTextMeasurer::default();
    let meter = meter();
    let mut prepared = prepare_railroad_render_with_work_meter(
        &model,
        "railroadEbnf",
        &config,
        Some(family),
        &measurer,
        &meter,
    )
    .unwrap();
    let transformed_path = prepared.layout.rules[1].paths.last_mut().unwrap();
    transformed_path.x = 1.125;
    transformed_path.y = -0.25;
    let id = SvgId::new("railroad-native").unwrap();
    let viewport = RootViewportContext::new(DiagramFamilyId::RAILROAD, id);
    let svg = render_prepared_railroad_svg(&prepared, id, &viewport, &meter).unwrap();
    let document = roxmltree::Document::parse(svg.as_str()).unwrap();

    with_railroad_compact_scene(&prepared, &viewport, None, &meter, |scene| {
        assert_svg_paint(scene, document.root_element());
        let items = scene.groups[0].items;
        let [SceneItem::Rect(terminal), SceneItem::Text(terminal_text), ..] = items else { panic!("missing terminal paint") };
        assert_eq!(terminal.radius, family.form.radius);
        assert_eq!(terminal.paint.fill, ink(&family.roles.surface_emphasis.to_string()).ok());
        assert_eq!(terminal_text.style.fill, ink(&family.roles.text_on_emphasis.to_string())?);
        assert!(items.iter().any(|item| matches!(item, SceneItem::Rect(rect) if rect.radius == 0.0 && rect.paint.stroke.unwrap().dash == Some([5.0, 3.0]))));
        assert!(items.iter().any(|item| matches!(item, SceneItem::Text(text) if text.text == "2–4")));
        assert!(items.iter().any(|item| matches!(item, SceneItem::Path(path) if path.commands.iter().any(|command| matches!(command, ScenePathCommand::ArcTo { .. })) && path.paint.stroke.unwrap().color == ink(&family.roles.stroke_connector.to_string()).unwrap() && path.paint.stroke.unwrap().width == family.form.connector_width)));
        let SceneItem::Text(name) = items[items.len() - 5] else { panic!("missing rule name") };
        assert_eq!(name.style.weight, Some(family.typography.title_weight));
        assert_ne!(name.style.families, terminal_text.style.families);
        DrawList::from_paint_scene("railroadEbnf", scene, SceneEdgeLayers::default(), &meter)?;
        Ok(())
    }).unwrap();
}

#[test]
fn deep_definition_work_and_cancellation_stop_before_the_visitor() {
    let depth = MAX_RAILROAD_EXPR_DEPTH - 1;
    let definition = (0..depth).fold(terminal("leaf"), |inner, index| {
        if index.is_multiple_of(2) {
            RailroadAstNode::Choice {
                alternatives: vec![inner, terminal("branch")],
                span: SPAN,
            }
        } else {
            repetition(
                inner,
                RailroadRepeatBound::ZERO,
                RailroadRepeatBound::INFINITY,
            )
        }
    });
    let measurer = DeterministicTextMeasurer::default();
    let prepared = prepare_railroad_render_with_work_meter(
        &model(definition),
        "railroad",
        &PresentationConfig::empty_object(),
        None,
        &measurer,
        &meter(),
    )
    .unwrap();
    let viewport = RootViewportContext::new(DiagramFamilyId::RAILROAD, "deep-railroad");
    let complete = meter();
    with_railroad_compact_scene(&prepared, &viewport, None, &complete, |scene| {
        assert!(scene.groups[0].items.len() > depth);
        Ok(())
    })
    .unwrap();
    let ceiling = depth + 80;
    assert!(complete.used() > ceiling);
    let limited = OperationWorkMeter::new(
        RenderResourcePolicy::default()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, ceiling)
            .unwrap(),
    );
    let result = with_railroad_compact_scene::<()>(&prepared, &viewport, None, &limited, |_| {
        panic!("partial scene")
    });
    assert!(
        matches!(result, Err(Error::ResourceLimitExceeded(error)) if error.limit == "max_layout_work_units" && error.actual > ceiling)
    );
    assert!(limited.used() > depth);

    let control = OperationControl::new();
    control.cancel();
    let cancelled = OperationWorkMeter::new_with_control(RenderResourcePolicy::default(), control);
    let result = with_railroad_compact_scene::<()>(&prepared, &viewport, None, &cancelled, |_| {
        panic!("partial scene")
    });
    assert!(matches!(result, Err(Error::Cancelled(error)) if error.phase == OperationPhase::Emit));
}

#[test]
fn whitespace_requiring_svg_normalization_falls_back() {
    let measurer = DeterministicTextMeasurer::default();
    let meter = meter();
    let viewport = RootViewportContext::new(DiagramFamilyId::RAILROAD, "ws-railroad");
    for label in ["a  b", " leading", "trailing ", "line\nbreak", "tab\tsep"] {
        let prepared = prepare_railroad_render_with_work_meter(
            &model(terminal(label)),
            "railroad",
            &PresentationConfig::empty_object(),
            None,
            &measurer,
            &meter,
        )
        .unwrap();
        let result = with_railroad_compact_scene::<()>(&prepared, &viewport, None, &meter, |_| {
            panic!("normalized whitespace should fall back")
        });
        assert!(
            matches!(
                result,
                Err(Error::UnsupportedSvgOutputProfile {
                    reason: "railroad whitespace normalization",
                    ..
                })
            ),
            "expected fallback for label {label:?}, got {result:?}"
        );
    }
}

#[test]
fn unsupported_style_and_invalid_layout_keep_their_error_types() {
    let measurer = DeterministicTextMeasurer::default();
    let meter = meter();
    let mut prepared = prepare_railroad_render_with_work_meter(
        &model(terminal("token")),
        "railroad",
        &PresentationConfig::empty_object(),
        None,
        &measurer,
        &meter,
    )
    .unwrap();
    let viewport = RootViewportContext::new(DiagramFamilyId::RAILROAD, "invalid-railroad");
    prepared.style.terminal_radius = f64::INFINITY;
    let result = with_railroad_compact_scene::<()>(&prepared, &viewport, None, &meter, |_| {
        panic!("unsupported style")
    });
    assert!(matches!(
        result,
        Err(Error::UnsupportedSvgOutputProfile { .. })
    ));
    prepared.style.terminal_radius = 10.0;
    let line_color = std::mem::replace(&mut prepared.style.line_color, "currentColor".into());
    let result = with_railroad_compact_scene::<()>(&prepared, &viewport, None, &meter, |_| {
        panic!("unresolved color")
    });
    assert!(matches!(
        result,
        Err(Error::UnsupportedSvgOutputProfile { .. })
    ));
    prepared.style.line_color = line_color;
    prepared.layout.rules[0].y = f64::NAN;
    let result = with_railroad_compact_scene::<()>(&prepared, &viewport, None, &meter, |_| {
        panic!("invalid geometry")
    });
    assert!(matches!(result, Err(Error::InvalidModel { .. })));
}
