#![cfg(all(
    feature = "native-compact",
    any(
        feature = "diagram-kanban",
        feature = "diagram-packet",
        feature = "diagram-quadrant-chart",
        feature = "diagram-xychart"
    )
))]

use std::{
    collections::HashSet,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use merman::draw_list::{DrawBox, DrawColor, DrawGroup, DrawItem, DrawText};
use merman::svg::{
    HostMeasurementResult, HostTextMeasurement, HostTextMeasurementRequest, HostTextMeasurer,
    MeasurementProfileId, RenderResourcePolicy, ResourceLimitId, SvgOutputProfile,
    TextMeasurementOperation, TextMeasurementPhase, TextMeasurementPolicy,
    TextMeasurementProfileIdentity, TextMeasurementResultKind, TextMetrics,
};
use merman::theme::{Appearance, ThemeCompiler, ThemeSelection};
use merman::{DrawList, OperationControl, RenderError, Renderer, SvgRequest};

#[cfg(feature = "diagram-kanban")]
const KANBAN: &str = "---\nconfig:\n  kanban:\n    ticketBaseUrl: 'https://example.com/tasks/#TICKET#'\n---\nkanban\n  ready[Ready]\n    task[Ship the packet viewer]@{ ticket: OPS-12, assigned: Maya, priority: High }\n  review[Review]\n    check[Check layout]\n  done[Done]\n    signoff[Sign off]\n";
#[cfg(feature = "diagram-packet")]
const PACKET: &str = "packet-beta\ntitle Transport header\n0-3: \"Flags\"\n4-15: \"Payload length\"\n16-31: \"Checksum\"\n";
#[cfg(feature = "diagram-quadrant-chart")]
const QUADRANT: &str = "quadrantChart\ntitle Delivery priorities\nx-axis Low effort --> High effort\ny-axis Low value --> High value\nquadrant-1 Plan next\nquadrant-2 Start here\nquadrant-3 Small wins\nquadrant-4 Reconsider\nSearch: [0.22, 0.74]\nExports: [0.77, 0.09]\n";
#[cfg(feature = "diagram-xychart")]
const XY: &str = "---\nconfig:\n  xyChart:\n    showDataLabel: true\n    showDataLabelOutsideBar: true\n---\nxychart\ntitle \"Quarterly delivery\"\nx-axis \"Quarter\" [Q1, Q2, Q3]\ny-axis \"Items\" -10 --> 10\nbar \"Completed\" [-10, 5, 10]\nline \"Planned\" [3, 7, 10]\n";

struct Case {
    family: &'static str,
    source: &'static str,
    owner: &'static str,
    labels: &'static [&'static str],
}

const CASES: &[Case] = &[
    #[cfg(feature = "diagram-kanban")]
    Case {
        family: "kanban",
        source: KANBAN,
        owner: "task",
        labels: &[
            "Ready",
            "Ship the packet viewer",
            "OPS-12",
            "Maya",
            "Review",
            "Done",
        ],
    },
    #[cfg(feature = "diagram-packet")]
    Case {
        family: "packet",
        source: PACKET,
        owner: "row-0-field-0",
        labels: &[
            "Transport header",
            "Flags",
            "Payload length",
            "Checksum",
            "0",
            "3",
            "31",
        ],
    },
    #[cfg(feature = "diagram-quadrant-chart")]
    Case {
        family: "quadrantChart",
        source: QUADRANT,
        owner: "point-0",
        labels: &[
            "Delivery priorities",
            "Low effort",
            "High value",
            "Plan next",
            "Search",
            "Exports",
        ],
    },
    #[cfg(feature = "diagram-xychart")]
    Case {
        family: "xychart",
        source: XY,
        owner: "plot-bar-plot-0-0",
        labels: &["Quarterly delivery", "Q1", "Quarter", "Items", "-10"],
    },
];

fn compact() -> SvgRequest {
    SvgRequest::default().with_output_profile(SvgOutputProfile::NativeCompact)
}

fn theme(appearance: Appearance) -> ThemeSelection {
    ThemeSelection::compiled(
        ThemeCompiler::new()
            .compile_json(
                br#"{
            "schema_version": 2,
            "extends": "studio",
            "appearances": {
                "light": {"elevation": "flat", "canvas": {"padding_px": 8}},
                "dark": {"elevation": "flat", "canvas": {"padding_px": 8}}
            }
        }"#,
                Some(appearance),
            )
            .unwrap(),
    )
}

fn draw(case: &Case, request: SvgRequest) -> DrawList {
    Renderer::new()
        .render_draw_list_with(case.source, request.into(), OperationControl::new())
        .unwrap_or_else(|error| panic!("{} DrawList: {error}", case.family))
}

fn items(draw: &DrawList) -> impl Iterator<Item = &DrawItem> {
    draw.groups().iter().flat_map(|group| &group.items)
}

fn svg_box(element: roxmltree::Node<'_, '_>) -> DrawBox {
    let number = |key| element.attribute(key).unwrap().parse().unwrap();
    DrawBox {
        x: number("x"),
        y: number("y"),
        width: number("width"),
        height: number("height"),
    }
}

fn assert_contained(outer: DrawBox, inner: DrawBox) {
    let epsilon = 1e-5;
    assert!(
        inner.x >= outer.x - epsilon
            && inner.y >= outer.y - epsilon
            && inner.x + inner.width <= outer.x + outer.width + epsilon
            && inner.y + inner.height <= outer.y + outer.height + epsilon,
        "{inner:?} outside {outer:?}"
    );
}

fn bounds_tuple(bounds: DrawBox) -> [f64; 4] {
    [bounds.x, bounds.y, bounds.width, bounds.height]
}

fn assert_replay_matches_svg(draw: &DrawList, svg: &str) {
    let document = roxmltree::Document::parse(svg).unwrap();
    let root = document.root_element();
    let view_box = root
        .attribute("viewBox")
        .unwrap()
        .split_ascii_whitespace()
        .map(|value| value.parse::<f64>().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(view_box, bounds_tuple(draw.viewport().view_box));
    assert!(
        !document
            .descendants()
            .any(|node| node.has_tag_name("style") || node.has_tag_name("foreignObject"))
    );

    let groups = root
        .children()
        .filter(|element| element.has_tag_name("g"))
        .collect::<Vec<_>>();
    assert_eq!(groups.len(), draw.groups().len());
    for (svg_group, group) in groups.into_iter().zip(draw.groups()) {
        let primitives = svg_group
            .children()
            .filter(roxmltree::Node::is_element)
            .collect::<Vec<_>>();
        assert_eq!(primitives.len(), group.items.len());
        let clip = group.effects.and_then(|effects| effects.clip);
        if let Some(clip) = clip {
            let reference = svg_group
                .attribute("clip-path")
                .unwrap()
                .strip_prefix("url(#")
                .unwrap()
                .strip_suffix(')')
                .unwrap();
            let rect = root
                .descendants()
                .find(|node| node.attribute("id") == Some(reference))
                .unwrap()
                .first_element_child()
                .unwrap();
            assert_eq!(svg_box(rect), clip);
        }
        let mut transform = None;
        if let Some(expected) = group.effects.and_then(|effects| effects.transform) {
            let matrix = svg_group
                .attribute("transform")
                .unwrap()
                .strip_prefix("matrix(")
                .unwrap()
                .strip_suffix(')')
                .unwrap();
            let parts = matrix
                .split_ascii_whitespace()
                .map(|value| value.parse::<f64>().unwrap())
                .collect::<Vec<_>>();
            assert_eq!(
                parts,
                expected
                    .columns
                    .into_iter()
                    .flatten()
                    .chain(expected.translation)
                    .collect::<Vec<_>>()
            );
            transform = Some(expected);
        }
        for (element, item) in primitives.into_iter().zip(&group.items) {
            let attr = |name| {
                element
                    .attribute(name)
                    .or_else(|| svg_group.attribute(name))
            };
            let assert_color = |name, color: Option<DrawColor>| {
                let Some(color) = color else {
                    assert!(attr(name).is_none_or(|value| value == "none"));
                    return;
                };
                let css = merman::model::css_color::parse(attr(name).unwrap())
                    .unwrap()
                    .rgba;
                let opacity = element
                    .attribute(format!("{name}-opacity").as_str())
                    .map_or(1.0, |value| value.parse().unwrap());
                assert!(
                    (css.red - color.red).abs() < 1e-5
                        && (css.green - color.green).abs() < 1e-5
                        && (css.blue - color.blue).abs() < 1e-5
                        && (css.alpha * opacity - color.alpha).abs() < 1e-6
                );
            };
            let (paint, reserved) = match item {
                DrawItem::Rect {
                    bounds,
                    radius,
                    paint,
                } => {
                    assert!(element.has_tag_name("rect"));
                    assert_eq!(svg_box(element), *bounds);
                    assert_eq!(
                        attr("rx").map_or(0.0, |value| value.parse().unwrap()),
                        *radius
                    );
                    (Some(paint), None)
                }
                DrawItem::Circle {
                    center,
                    radius,
                    paint,
                } => {
                    assert!(element.has_tag_name("circle"));
                    for (key, expected) in [("cx", center[0]), ("cy", center[1]), ("r", *radius)] {
                        assert_eq!(attr(key).unwrap().parse::<f64>().unwrap(), expected);
                    }
                    (Some(paint), None)
                }
                DrawItem::Path(path) => {
                    assert!(element.has_tag_name("path"));
                    assert!(!path.commands.is_empty());
                    assert!(attr("d").unwrap().starts_with('M'));
                    (Some(&path.paint), None)
                }
                DrawItem::Text(text) => {
                    assert!(element.has_tag_name("text"));
                    assert_eq!(element.text(), Some(text.text.as_str()));
                    assert_eq!(attr("x").unwrap().parse::<f64>().unwrap(), text.position[0]);
                    assert_eq!(attr("y").unwrap().parse::<f64>().unwrap(), text.position[1]);
                    assert_color("fill", Some(text.style.fill));
                    (None, Some(text.reserved_bounds.unwrap()))
                }
                DrawItem::TextRuns(text) => {
                    assert!(element.has_tag_name("text"));
                    assert_eq!(
                        element
                            .children()
                            .filter_map(|node| node.text())
                            .collect::<Vec<_>>(),
                        text.runs
                            .iter()
                            .map(|run| run.text.as_str())
                            .collect::<Vec<_>>()
                    );
                    assert_eq!(
                        attr("textLength").map(|value| value.parse::<f64>().unwrap()),
                        text.text_length
                    );
                    assert_color("fill", Some(text.style.fill));
                    (None, Some(text.reserved_bounds.unwrap()))
                }
                other => panic!("unexpected primitive {other:?}"),
            };
            if let Some(paint) = paint {
                assert_color("fill", paint.fill);
                assert_color("stroke", paint.stroke.map(|stroke| stroke.color));
                if let Some(stroke) = paint.stroke {
                    assert_eq!(
                        attr("stroke-width").unwrap().parse::<f64>().unwrap(),
                        stroke.width
                    );
                    let dash = attr("stroke-dasharray").map(|value| {
                        value
                            .split_ascii_whitespace()
                            .map(|part| part.parse::<f64>().unwrap())
                            .collect::<Vec<_>>()
                    });
                    assert_eq!(
                        dash.as_deref(),
                        stroke.dash.as_ref().map(<[f64; 2]>::as_slice)
                    );
                }
            }
            if let Some(bounds) = reserved
                && clip.is_none()
                && transform.is_none()
            {
                assert_contained(draw.viewport().view_box, bounds);
            }
        }
    }
}

#[test]
fn compact_svg_and_draw_list_v1_share_visible_primitives() {
    let renderer = Renderer::new();
    for case in CASES {
        for request in [
            compact(),
            compact().with_native_theme(theme(Appearance::Light)),
        ] {
            let draw = draw(case, request.clone());
            let json = renderer
                .render_draw_list_json_with(
                    case.source,
                    request.clone().into(),
                    OperationControl::new(),
                )
                .unwrap();
            assert_eq!(DrawList::from_json(&json).unwrap(), draw);
            assert_eq!(draw.family(), case.family);
            assert_eq!(draw.schema_version(), 1);
            let mut ids = HashSet::new();
            for group in draw.groups() {
                assert!(
                    ids.insert(group.id.as_deref().unwrap()),
                    "duplicate group in {}",
                    case.family
                );
            }
            assert!(ids.contains(case.owner), "{}: {ids:?}", case.family);
            for &label in case.labels {
                assert!(
                    items(&draw).any(|item| match item {
                        DrawItem::Text(text) => text.text == label,
                        DrawItem::TextRuns(text) => text.runs.iter().any(|run| run.text == label),
                        _ => false,
                    }),
                    "{} missing {label:?}",
                    case.family
                );
            }
            if case.family == "kanban" {
                let group = draw
                    .groups()
                    .iter()
                    .find(|group| group.id.as_deref() == Some(case.owner))
                    .unwrap();
                assert_eq!(
                    group.interaction.as_ref().unwrap().href.as_deref(),
                    Some("https://example.com/tasks/OPS-12")
                );
            }
            let svg = renderer
                .render_svg_with(case.source, request, OperationControl::new())
                .unwrap();
            assert_replay_matches_svg(&draw, svg.svg());
        }
    }
}

#[cfg(feature = "diagram-xychart")]
#[test]
fn xychart_outside_bar_labels_survive_the_chart_clip() {
    let renderer = Renderer::new();
    for orientation in ["vertical", "horizontal"] {
        let source = format!(
            "---\nconfig:\n  xyChart:\n    showDataLabel: true\n    showDataLabelOutsideBar: true\n    xAxis: {{showLabel: false, showTitle: false, showTick: false, showAxisLine: false}}\n    yAxis: {{showLabel: false, showTitle: false, showTick: false, showAxisLine: false}}\n---\nxychart {orientation}\nx-axis [A, B]\ny-axis -10 --> 10\nbar [-10, 10]"
        );
        let request = compact().with_native_theme(theme(Appearance::Light));
        let draw = renderer
            .render_draw_list_with(&source, request.clone().into(), OperationControl::new())
            .unwrap();
        let background = geometry(&draw)
            .into_iter()
            .find(|(id, _)| *id == "background")
            .unwrap()
            .1;
        let series = draw
            .groups()
            .iter()
            .filter(|group| group.id.as_deref().unwrap().starts_with("plot-bar-plot-0-"));
        let mut bar_count = 0;
        let mut values = HashSet::new();
        for group in series {
            match &group.items[0] {
                DrawItem::Text(label) => {
                    assert!(group.effects.is_none(), "{orientation}: {label:?}");
                    assert_contained(draw.viewport().view_box, label.reserved_bounds.unwrap());
                    values.insert(label.text.as_str());
                }
                DrawItem::Path(_) | DrawItem::Rect { .. } => {
                    assert_eq!(group.effects.unwrap().clip, Some(background));
                    bar_count += 1;
                }
                other => panic!("unexpected series primitive {other:?}"),
            }
        }
        assert_eq!(bar_count, 2);
        assert_eq!(values, HashSet::from(["-10", "10"]));
        let svg = renderer
            .render_svg_with(&source, request, OperationControl::new())
            .unwrap();
        assert_replay_matches_svg(&draw, svg.svg());
    }
}

fn geometry(draw: &DrawList) -> Vec<(&str, DrawBox)> {
    draw.groups()
        .iter()
        .flat_map(|group| {
            group.items.iter().filter_map(|item| {
                let DrawItem::Rect { bounds, .. } = item else {
                    return None;
                };
                Some((group.id.as_deref().unwrap(), *bounds))
            })
        })
        .collect()
}

fn colors(draw: &DrawList) -> (Vec<DrawColor>, Vec<DrawColor>) {
    let mut fills = Vec::new();
    let mut text = Vec::new();
    for item in items(draw) {
        match item {
            DrawItem::Rect { paint, .. } | DrawItem::Circle { paint, .. } => {
                fills.extend(paint.fill)
            }
            DrawItem::Path(path) => fills.extend(path.paint.fill),
            DrawItem::Text(label) => text.push(label.style.fill),
            DrawItem::TextRuns(label) => text.push(label.style.fill),
            _ => {}
        }
    }
    (fills, text)
}

#[test]
fn theme_v2_resolves_light_and_dark_vector_paints() {
    for case in CASES {
        let light = draw(case, compact().with_native_theme(theme(Appearance::Light)));
        let dark = draw(case, compact().with_native_theme(theme(Appearance::Dark)));
        assert_eq!(geometry(&light), geometry(&dark), "{}", case.family);
        assert_ne!(
            light.viewport().canvas.unwrap(),
            dark.viewport().canvas.unwrap()
        );
        let (light_shapes, light_text) = colors(&light);
        let (dark_shapes, dark_text) = colors(&dark);
        assert_ne!(light_shapes, dark_shapes, "{} surfaces", case.family);
        assert_ne!(light_text, dark_text, "{} typography", case.family);
    }
}

struct HostMetrics {
    scale: f64,
    calls: AtomicUsize,
    cancel: Option<OperationControl>,
}

impl HostTextMeasurer for HostMetrics {
    fn measure(&self, request: HostTextMeasurementRequest<'_>) -> HostMeasurementResult {
        use TextMeasurementOperation as Op;
        self.calls.fetch_add(1, Ordering::Relaxed);
        if let Some(control) = &self.cancel {
            control.cancel();
        }
        let size = request.style.font_size * self.scale;
        let width = request.text.chars().count() as f64 * size * 0.55;
        let line_count = request
            .max_width
            .map_or(1, |max| ((width / max).ceil() as usize).max(1));
        let metrics = TextMetrics {
            width: request.max_width.map_or(width, |max| max.min(width)),
            height: size * line_count as f64,
            line_count,
        };
        Ok(Some(match request.operation.required_result_kind() {
            TextMeasurementResultKind::Metrics => HostTextMeasurement::Metrics(metrics),
            TextMeasurementResultKind::WrappedWithRawWidth => {
                HostTextMeasurement::WrappedWithRawWidth {
                    metrics,
                    raw_width: Some(width),
                }
            }
            TextMeasurementResultKind::HorizontalExtents => {
                HostTextMeasurement::HorizontalExtents {
                    left: width / 2.0,
                    right: width / 2.0,
                }
            }
            TextMeasurementResultKind::Length => {
                HostTextMeasurement::Length(match request.operation {
                    Op::RawBBoxHeight
                    | Op::SimpleBBoxHeight
                    | Op::TspanBBoxHeight
                    | Op::HtmlLineHeight => size,
                    Op::RawBBoxYOffset | Op::CreateTextBBoxYOffset => -0.8 * size,
                    Op::RawMiddleBBoxYOffset | Op::CreateTextMiddleBBoxYOffset => -0.5 * size,
                    Op::RawHangingBBoxYOffset => -0.2 * size,
                    _ => width,
                })
            }
        }))
    }
}

fn host_request(measurer: Arc<HostMetrics>) -> SvgRequest {
    let mut request = compact();
    request.environment =
        request
            .environment
            .with_text_measurement_policy(TextMeasurementPolicy::host_display(
                TextMeasurementProfileIdentity::new(
                    MeasurementProfileId::new("test.extended-chart-metrics").unwrap(),
                    "1",
                )
                .unwrap(),
                measurer,
                TextMeasurementPhase::ALL,
            ));
    request
}

fn label_position(group: &DrawGroup) -> Option<[f64; 2]> {
    match group.items.first()? {
        DrawItem::Text(DrawText { position, .. }) => Some(
            group
                .effects
                .and_then(|effects| effects.transform)
                .map_or(*position, |transform| transform.translation),
        ),
        _ => None,
    }
}

#[test]
fn host_metrics_change_layout_geometry() {
    for case in CASES {
        let render = |scale| {
            let host = Arc::new(HostMetrics {
                scale,
                calls: AtomicUsize::new(0),
                cancel: None,
            });
            let draw = draw(case, host_request(host.clone()));
            assert!(host.calls.load(Ordering::Relaxed) > 0, "{}", case.family);
            draw
        };
        let narrow = render(1.0);
        let wide = render(2.8);
        if case.family == "xychart" {
            // The chart background is fixed while host axis measurements resize the plot.
            let bars = |draw: &DrawList| {
                geometry(draw)
                    .into_iter()
                    .filter(|(id, _)| id.starts_with("plot-bar-plot-"))
                    .map(|(_, bounds)| bounds)
                    .collect::<Vec<_>>()
            };
            assert!(!bars(&narrow).is_empty());
            assert_ne!(bars(&narrow), bars(&wide));
        } else {
            assert_ne!(
                geometry(&narrow),
                geometry(&wide),
                "{} placement",
                case.family
            );
            assert_ne!(
                narrow.viewport().view_box,
                wide.viewport().view_box,
                "{} bounds",
                case.family
            );
        }
        if case.family == "quadrantChart" {
            let axis = |draw: &DrawList| {
                draw.groups()
                    .iter()
                    .find(|group| group.id.as_deref() == Some("axis-label-0"))
                    .and_then(label_position)
                    .unwrap()
            };
            assert_ne!(axis(&narrow), axis(&wide));
        }
    }
}

#[cfg(any(feature = "diagram-kanban", feature = "diagram-packet"))]
#[test]
fn fit_width_changes_painted_geometry_and_reports_the_viewport() {
    use merman::svg::LayoutAdaptation;

    let renderer = Renderer::new();
    let width = 320.0;
    for case in CASES
        .iter()
        .filter(|case| matches!(case.family, "kanban" | "packet"))
    {
        let request = compact().with_native_theme(theme(Appearance::Light));
        let natural = draw(case, request.clone());
        let layout = request
            .layout
            .clone()
            .with_adaptation(LayoutAdaptation::FitWidth)
            .with_container_size(width, 600.0);
        let request = request.with_layout(layout);
        let fitted = draw(case, request.clone());
        let actual = fitted.viewport().view_box;
        assert!(actual.width <= width, "{}: {actual:?}", case.family);
        assert!(actual.width < natural.viewport().view_box.width);
        assert_ne!(geometry(&natural), geometry(&fitted));
        for (_, bounds) in geometry(&fitted) {
            assert_contained(actual, bounds);
        }
        let svg = renderer
            .render_svg_with(case.source, request, OperationControl::new())
            .unwrap();
        let observed = svg.layout_adaptation().unwrap();
        assert_eq!(observed.requested_width(), width);
        assert_eq!(observed.actual_width(), actual.width);
        assert!(!observed.overflowed());
        assert_replay_matches_svg(&fitted, svg.svg());
    }
}

#[test]
fn extended_families_observe_cancellation_and_output_budgets() {
    let renderer = Renderer::new();
    for case in CASES {
        let control = OperationControl::new();
        let host = Arc::new(HostMetrics {
            scale: 1.0,
            calls: AtomicUsize::new(0),
            cancel: Some(control.clone()),
        });
        let mut bytes = Vec::new();
        let error = renderer
            .write_draw_list_json(
                case.source,
                host_request(host.clone()).into(),
                control,
                &mut bytes,
            )
            .unwrap_err();
        assert!(
            matches!(error, RenderError::Cancelled(_)),
            "{}: {error}",
            case.family
        );
        assert!(host.calls.load(Ordering::Relaxed) > 0);
        assert!(bytes.is_empty());
        for id in [
            ResourceLimitId::MaxLayoutWorkUnits,
            ResourceLimitId::MaxLayoutJsonBytes,
            ResourceLimitId::MaxSvgBytes,
        ] {
            let policy = RenderResourcePolicy::default().with_limit(id, 1).unwrap();
            let mut request = compact();
            request.environment = request.environment.with_resource_policy(policy);
            let error = if id == ResourceLimitId::MaxSvgBytes {
                renderer
                    .render_svg_with(case.source, request, OperationControl::new())
                    .unwrap_err()
            } else {
                renderer
                    .write_draw_list_json(
                        case.source,
                        request.into(),
                        OperationControl::new(),
                        &mut bytes,
                    )
                    .unwrap_err()
            };
            assert!(
                matches!(error, RenderError::ResourceLimitExceeded(ref error) if error.id == id.as_str()),
                "{}: {error}",
                case.family
            );
            assert!(bytes.is_empty());
        }
    }
}

fn assert_unsupported(renderer: &Renderer, source: &str, request: SvgRequest) {
    for result in [
        renderer
            .render_svg_with(source, request.clone(), OperationControl::new())
            .map(|_| ()),
        renderer
            .render_draw_list_with(source, request.into(), OperationControl::new())
            .map(|_| ()),
    ] {
        let error = result.unwrap_err();
        assert!(
            matches!(
                error,
                RenderError::Svg(merman_render::Error::UnsupportedSvgOutputProfile {
                    profile: SvgOutputProfile::NativeCompact,
                    ..
                })
            ),
            "{source}\n{error}"
        );
    }
}

fn gradient_canvas() -> SvgRequest {
    let theme = ThemeCompiler::new().compile_json(
        br##"{"schema_version":2,"extends":"studio","roles":{"canvas":{"kind":"linear_gradient","stops":[{"offset":0.0,"color":"#FFFFFF"},{"offset":1.0,"color":"#EEEEEE"}]}}}"##,
        None,
    ).unwrap();
    compact().with_native_theme(ThemeSelection::compiled(theme))
}

#[test]
fn unrepresentable_constructs_return_the_compact_profile_error() {
    let renderer = Renderer::new();
    for case in CASES {
        assert_unsupported(&renderer, case.source, gradient_canvas());
    }
    #[cfg(feature = "diagram-kanban")]
    assert_unsupported(
        &renderer,
        "kanban\n  ready[Ready]\n    task[**Bold card**]",
        compact(),
    );
    #[cfg(feature = "diagram-packet")]
    {
        let renderer = Renderer::new().with_presentation_engine(
            merman::MermaidEngine::new().with_site_config(merman::SourcePresentationConfig::from_value(
                serde_json::json!({"themeVariables": {"packet": {"blockFillColor": "var(--packet-fill)"}}}),
            )),
        );
        assert_unsupported(&renderer, PACKET, compact());
    }
    #[cfg(feature = "diagram-quadrant-chart")]
    assert_unsupported(&renderer, "quadrantChart\nP: [0,5,0.5]", compact());
    #[cfg(feature = "diagram-xychart")]
    assert_unsupported(
        &renderer,
        XY,
        compact().with_native_theme(ThemeSelection::preset(
            merman::theme::BuiltinPreset::Monograph,
            None,
        )),
    );
}

#[cfg(all(feature = "png", feature = "system-fonts"))]
#[test]
fn direct_paint_matches_the_compact_svg_raster_and_falls_back_for_gradients() {
    use merman::PngRequest;
    use merman::svg::export::{ExportTreeSource, RasterOptions, svg_to_png_with_report};
    use resvg::tiny_skia::Pixmap;

    let renderer = Renderer::new();
    for case in CASES {
        let request = compact().with_native_theme(theme(Appearance::Light));
        let png = |request| {
            renderer
                .render_png_with(
                    case.source,
                    PngRequest::default().with_svg(request),
                    OperationControl::new(),
                )
                .unwrap()
        };
        let direct = png(request.clone());
        assert_eq!(
            direct.export_report().tree_source,
            ExportTreeSource::DirectPaint,
            "{}",
            case.family
        );
        let svg = renderer
            .render_svg_with(case.source, request, OperationControl::new())
            .unwrap();
        let session = merman_render::environment::RenderEnvironment::deterministic()
            .begin_session()
            .unwrap();
        let sealed = merman_render::svg::finalize_resvg_svg(svg.svg(), &session).unwrap();
        let (expected, _) = svg_to_png_with_report(&sealed, &RasterOptions::default()).unwrap();
        let actual = Pixmap::decode_png(direct.bytes()).unwrap();
        let expected = Pixmap::decode_png(&expected).unwrap();
        assert_eq!(actual.width(), expected.width());
        assert_eq!(actual.height(), expected.height());
        assert!(
            expected
                .pixels()
                .iter()
                .filter(|pixel| pixel.red() < 180)
                .count()
                > 50,
            "{} visible ink",
            case.family
        );
        let error: usize = actual
            .data()
            .iter()
            .zip(expected.data())
            .map(|(&a, &b)| usize::from(a.abs_diff(b)))
            .sum();
        let relative = error as f64 / (expected.data().len() as f64 * 255.0);
        assert!(relative < 0.002, "{} raster error {relative}", case.family);

        let gradient = gradient_canvas();
        let fallback = png(gradient.clone());
        assert_eq!(
            fallback.export_report().tree_source,
            ExportTreeSource::SealedSvg
        );
        assert_eq!(
            fallback.bytes(),
            png(gradient.with_output_profile(SvgOutputProfile::MermaidV12Parity)).bytes()
        );
    }
}

#[cfg(all(
    feature = "diagram-flowchart",
    feature = "diagram-sequence",
    feature = "diagram-class",
    feature = "diagram-state",
    feature = "diagram-er",
    feature = "diagram-kanban",
    feature = "diagram-packet",
    feature = "diagram-quadrant-chart",
    feature = "diagram-xychart",
    feature = "layout-shoal",
    feature = "draw-list"
))]
#[test]
fn nine_family_shoal_recipe_renders_draw_list_v1() {
    let renderer = Renderer::new();
    let graph_config = "---\nconfig:\n  layout: shoal\n  look: classic\n  htmlLabels: false\n  flowchart:\n    htmlLabels: false\n    curve: linear\n  class:\n    htmlLabels: false\n  state:\n    htmlLabels: false\n---\n";
    for (family, source) in [
        ("flowchart", "flowchart LR\nA --> B"),
        ("sequence", "sequenceDiagram\nAlice->>Bob: Ready"),
        ("class", "classDiagram\nA --> B"),
        ("state", "stateDiagram-v2\nA --> B"),
        ("er", "erDiagram\nA ||--o{ B : owns"),
    ] {
        let source = if family == "sequence" {
            format!("---\nconfig: {{look: classic, theme: default}}\n---\n{source}")
        } else {
            format!("{graph_config}{source}")
        };
        let draw = renderer
            .render_draw_list(&source)
            .unwrap_or_else(|error| panic!("{family}: {error}"));
        assert_eq!(draw.family(), family);
        assert_eq!(draw.schema_version(), 1);
        assert!(items(&draw).count() > 0);
    }
    for case in CASES {
        let draw = draw(case, compact());
        assert_eq!(draw.family(), case.family);
        assert_eq!(draw.schema_version(), 1);
        assert!(items(&draw).count() > 0);
    }
}
