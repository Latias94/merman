use merman_model::{
    MermaidConfig, OperationControl,
    families::gantt::{GanttClickEvent, GanttRenderTask, GanttTask},
    family::DiagramFamilyId,
    presentation::PresentationConfig,
    resources::{InputResourcePolicy, ResourceProfile},
    time::{CivilDate, LocalTimeZone},
};
use merman_render_core::{
    number_format::canonical_number,
    resources::{OperationWorkMeter, RenderResourcePolicy, ResourceLimitId},
    root_svg::RootViewportContext,
    svg_css::SvgId,
    text::DeterministicTextMeasurer,
};
use merman_theme_contract::v2::{BuiltinPreset, FamilyTheme, ThemeCompiler};
use roxmltree::{Document, Node};
use serde_json::json;
use svgtypes::Transform;

use super::*;
use crate::compact::CancellingMeasurer;
use crate::gantt::{GanttLayoutContext, MS_PER_DAY, prepare_gantt_diagram, render_gantt_svg};

fn config(value: serde_json::Value) -> PresentationConfig {
    PresentationConfig::from_config_controlled(
        MermaidConfig::from_value(value),
        &InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput),
        &OperationControl::new(),
    )
    .unwrap()
    .unwrap()
}

fn meter() -> OperationWorkMeter {
    OperationWorkMeter::new(RenderResourcePolicy::default())
}

fn first_day(zone: &LocalTimeZone) -> i64 {
    zone.resolve_local(CivilDate::new(2026, 1, 2).unwrap().at_midnight())
        .unwrap()
        .timestamp_millis()
}

fn schedule(zone: &LocalTimeZone) -> GanttDiagramRenderModel {
    let mut model = GanttDiagramRenderModel::default();
    model.title = Some("Release plan".into());
    model.acc_title = Some("Milestones & dates".into());
    model.acc_descr = Some("Build before delivery".into());
    model.date_format = "YYYY-MM-DD".into();
    model.axis_format = "%d".into();
    model.tick_interval = Some("1day".into());
    model.top_axis = true;
    model.excludes = vec!["weekends".into()];
    model.today_marker = "stroke:#406080,stroke-dasharray:5 2,opacity:0.5".into();
    let start = first_day(zone);
    let task = |id: &str, label: &str, section: &str, order, day, end| GanttTask {
        id: id.into(),
        task: label.into(),
        section: section.into(),
        task_type: section.into(),
        order,
        start_ms: start + day * MS_PER_DAY,
        end_ms: start + end * MS_PER_DAY,
        ..Default::default()
    };
    model.tasks = [
        GanttTask {
            milestone: true,
            crit: true,
            ..task("ship", "Ship", "Release", 4, 7, 7)
        },
        task("build", "Build", "Build<br>Core", 0, 0, 6),
        GanttTask {
            vert: true,
            ..task("freeze", "Freeze", "Build<br>Core", 0, 3, 3)
        },
        GanttTask {
            active: true,
            ..task("qa", "Quality assurance and approval", "Release", 1, 4, 5)
        },
        GanttTask {
            done: true,
            crit: true,
            ..task("review", "Review", "Release", 2, 5, 6)
        },
        GanttTask {
            done: true,
            ..task(
                "docs",
                "Publish the customer documentation",
                "Release",
                3,
                6,
                7,
            )
        },
    ]
    .into_iter()
    .map(|semantic| GanttRenderTask {
        semantic,
        ..Default::default()
    })
    .collect();
    model
}

struct Schedule {
    model: GanttDiagramRenderModel,
    config: PresentationConfig,
    zone: LocalTimeZone,
    measurer: DeterministicTextMeasurer,
    layout: GanttDiagramLayout,
    style: GanttStyle,
    sources: Vec<usize>,
}

impl Schedule {
    fn new(config: PresentationConfig, theme: Option<&FamilyTheme>) -> Self {
        let zone = LocalTimeZone::fixed(330).unwrap();
        let model = schedule(&zone);
        let measurer = DeterministicTextMeasurer::default();
        let (layout, style, sources) = prepare_gantt_diagram(
            &model,
            None,
            &config,
            theme,
            GanttLayoutContext {
                text_measurer: &measurer,
                container_width: 800.0,
                local_time_zone: &zone,
                work_meter: &meter(),
            },
        )
        .unwrap();
        Self {
            model,
            config,
            zone,
            measurer,
            layout,
            style,
            sources,
        }
    }

    fn context<'a>(&'a self, meter: &'a OperationWorkMeter) -> GanttSvgContext<'a> {
        let diagram_id = SvgId::new("schedule").unwrap();
        GanttSvgContext {
            diagram_id,
            viewport: RootViewportContext::new(DiagramFamilyId::GANTT, diagram_id)
                .with_canvas_padding(3.0),
            local_time_zone: &self.zone,
            unix_ms: first_day(&self.zone) + 4 * MS_PER_DAY + 3_600_000,
            work_meter: meter,
        }
    }

    fn parity(&self) -> String {
        render_gantt_svg(
            &self.layout,
            &self.model,
            &self.style,
            &self.sources,
            &self.config,
            self.context(&meter()),
        )
        .unwrap()
        .to_string()
    }

    fn visit<T>(
        &self,
        meter: &OperationWorkMeter,
        visit: impl FnOnce(&PaintScene<'_>) -> Result<T>,
    ) -> Result<T> {
        with_gantt_compact_scene(
            &self.layout,
            &self.model,
            &self.style,
            &self.sources,
            &self.config,
            &self.context(meter),
            None,
            true,
            &self.measurer,
            visit,
        )
    }
}

fn number(element: Node<'_, '_>, name: &str) -> f64 {
    element.attribute(name).unwrap().parse().unwrap()
}

fn assert_close<const N: usize>(actual: [f64; N], expected: [f64; N]) {
    for (actual, expected) in actual.into_iter().zip(expected) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }
}

#[test]
fn fixed_clock_and_dual_axes_match_parity_paint_order() {
    let schedule = Schedule::new(
        config(json!({
            "themeVariables": {
                "gantt": {"axisColor": "#295067"}, "taskTextDarkColor": "#234567",
                "taskTextOutsideColor": "#523014"
            }
        })),
        None,
    );
    assert_eq!(schedule.sources, [1, 2, 3, 4, 5, 0]);
    let [weekend] = &schedule.layout.excludes[..] else {
        panic!("expected one excluded weekend")
    };
    assert_eq!(weekend.id, "exclude-2026-01-03");
    assert_eq!(weekend.start_ms, first_day(&schedule.zone) + MS_PER_DAY);
    assert_eq!(
        weekend.end_ms,
        first_day(&schedule.zone) + 3 * MS_PER_DAY - 1
    );
    let svg = schedule.parity();
    let doc = Document::parse(&svg).unwrap();
    let root = doc.root_element();
    assert_eq!(
        root.descendants()
            .filter(|node| node.attribute("class") == Some("grid"))
            .count(),
        2
    );
    schedule.visit(&meter(), |scene| {
        let vb = scene.viewport.view_box;
        let values = [vb.x, vb.y, vb.width, vb.height].map(|value| canonical_number(value).to_string()).join(" ");
        assert_eq!(root.attribute("viewBox"), Some(values.as_str()));
        assert_eq!(scene.metadata.title, Some("Milestones & dates"));
        assert_eq!(scene.metadata.description, Some("Build before delivery"));
        let mut items = scene.groups.iter().flat_map(|group| group.items.iter().map(move |item| (group, item)));
        for element in root.descendants().filter(|node| {
            matches!(node.tag_name().name(), "rect" | "line" | "tspan")
                || node.has_tag_name("text") && !node.children().any(|child| child.has_tag_name("tspan"))
        }) {
            let (group, item) = items.next().expect("one paint item per visible SVG element");
            match (element.tag_name().name(), item) {
                ("rect", SceneItem::Rect(rect)) => {
                    assert_close([rect.bounds.x, rect.bounds.y, rect.bounds.width, rect.bounds.height],
                        ["x", "y", "width", "height"].map(|key| number(element, key)));
                    if let Some(transform) = element.attribute("transform") {
                        let transform: Transform = transform.parse().unwrap();
                        let effect = group.effects.unwrap().transform.unwrap();
                        assert_close(effect.columns[0], [transform.a, transform.b]);
                        assert_close(effect.columns[1], [transform.c, transform.d]);
                        assert_close(effect.translation, [transform.e, transform.f]);
                    }
                    if let Some(id) = element.attribute("id").and_then(|id| id.strip_prefix("schedule-")) {
                        let color = match id {
                            "build" | "freeze" => "#8a90dd",
                            "qa" => "#bfc7ff",
                            "review" | "docs" => "lightgrey",
                            "ship" => "red",
                            "exclude-2026-01-03" => "#eee",
                            _ => panic!("unexpected rectangle ID {id}"),
                        };
                        assert_eq!(rect.paint.fill, fill(color)?);
                        if id == "freeze" {
                            assert_eq!(rect.paint.stroke.unwrap().color, ink("navy")?);
                        }
                        if id == "review" || id == "ship" {
                            assert_eq!(rect.paint.stroke.unwrap().color, ink("#ff8888")?);
                        }
                    }
                }
                ("line", SceneItem::Path(path)) => {
                    let stroke = path.paint.stroke.unwrap();
                    let (origin, endpoint) = if element.attribute("class") == Some("today") {
                        assert_eq!(stroke.dash, Some([5.0, 2.0]));
                        assert_eq!(stroke.color, opacity_color(ink("#406080")?, 0.5)?);
                        let x = number(element, "x1");
                        assert_eq!(x, 450.0);
                        ([x, number(element, "y1")], [x, number(element, "y2")])
                    } else {
                        assert_eq!(group.effects.unwrap().opacity, Some(0.8));
                        assert_eq!(stroke.color, ink("#295067")?);
                        let tick: Transform = element.parent().unwrap().attribute("transform").unwrap().parse().unwrap();
                        let grid: Transform = element.parent().unwrap().parent().unwrap().attribute("transform").unwrap().parse().unwrap();
                        let x = grid.e + tick.e;
                        ([x, grid.f], [x, grid.f + number(element, "y2")])
                    };
                    assert!(matches!(path.commands, [ScenePathCommand::MoveTo(a), ScenePathCommand::LineTo(b)] if *a == origin && *b == endpoint));
                }
                ("tspan", SceneItem::Text(text)) => {
                    assert_eq!(Some(text.text), element.text());
                    assert!(matches!(text.baseline, SceneTextBaseline::Central));
                    let parent = element.parent().unwrap();
                    let dy = parent.attribute("dy").unwrap().trim_end_matches("em").parse::<f64>().unwrap();
                    let line_dy = if element.attribute("dy").is_some() { 1.0 } else { 0.0 };
                    assert_close(text.position, [number(parent, "x"), number(parent, "y") + (dy + line_dy) * 11.0]);
                }
                ("text", SceneItem::Text(text)) => {
                    assert_eq!(Some(text.text), element.text());
                    assert!(matches!(text.baseline, SceneTextBaseline::Alphabetic));
                    if element.attribute("id").is_some() {
                        let (anchor, color, size) = match text.text {
                            "Build" => (SceneTextAnchor::Middle, "white", 11.0),
                            "Ship" => (SceneTextAnchor::Middle, "white", 11.0),
                            "Quality assurance and approval" => (SceneTextAnchor::Start, "#234567", 11.0),
                            "Publish the customer documentation" => (SceneTextAnchor::End, "#523014", 11.0),
                            "Review" => (SceneTextAnchor::Middle, "#234567", 11.0),
                            "Freeze" => (SceneTextAnchor::Middle, "navy", 15.0),
                            _ => panic!("unexpected task label {text:?}"),
                        };
                        assert_eq!(text.anchor, anchor);
                        assert_eq!(text.style.size, size);
                        assert_eq!(text.style.fill, ink(color)?);
                        assert_eq!(text.style.style, if text.text == "Ship" { FontStyle::Italic } else { FontStyle::Normal });
                        assert_close(text.position, [number(element, "x"), number(element, "y")]);
                    }
                }
                _ => panic!("paint order diverged at {element:?}: {item:?}"),
            }
        }
        assert!(items.next().is_none());
        Ok(())
    }).unwrap();
}

#[test]
fn native_themes_keep_source_occurrence_paint_and_grid_setting() {
    for preset in [BuiltinPreset::Blueprint, BuiltinPreset::PaperCut] {
        let theme = ThemeCompiler::new().compile_preset(preset, None).unwrap();
        let family = theme.family("gantt");
        let schedule = Schedule::new(PresentationConfig::default(), Some(family));
        let svg = schedule.parity();
        let doc = Document::parse(&svg).unwrap();
        schedule
            .visit(&meter(), |scene| {
                assert_eq!(scene.groups[0].id.unwrap().semantic_str(), "rows");
                assert_eq!(scene.groups[1].id.unwrap().semantic_str(), "excluded-dates");
                for group in scene.groups {
                    let id = group.id.unwrap().semantic_str();
                    if id.contains("-tick-") {
                        assert_eq!(
                            group
                                .items
                                .iter()
                                .any(|item| matches!(item, SceneItem::Path(_))),
                            family.form.chart.gridlines
                        );
                    }
                    let scoped_id = format!("schedule-{id}");
                    let Some(parity) = doc
                        .descendants()
                        .find(|node| node.attribute("id") == Some(&scoped_id))
                    else {
                        continue;
                    };
                    match group.items {
                        [SceneItem::Rect(rect)] => {
                            let opacity = parity
                                .attribute("fill-opacity")
                                .map_or(1.0, |raw| raw.parse().unwrap());
                            assert_eq!(
                                rect.paint.fill,
                                fill(parity.attribute("fill").unwrap())?
                                    .map(|color| opacity_color(color, opacity).unwrap())
                            );
                            assert_eq!(
                                rect.paint.stroke.unwrap().color,
                                ink(parity.attribute("stroke").unwrap())?
                            );
                            assert_eq!(
                                rect.paint.stroke.unwrap().width,
                                svg_number(family.form.stroke_width)
                            );
                        }
                        [SceneItem::Text(text)] => {
                            assert_eq!(text.style.fill, ink(parity.attribute("fill").unwrap())?);
                            assert_eq!(text.style.weight, Some(family.typography.label_weight));
                        }
                        _ => panic!("unexpected painted task {group:?}"),
                    }
                }
                let [SceneItem::Text(title)] = scene.groups.last().unwrap().items else {
                    panic!("expected the title")
                };
                assert_eq!(title.style.weight, Some(family.typography.title_weight));
                assert_eq!(title.style.fill, ink(&family.roles.text_title.to_string())?);
                Ok(())
            })
            .unwrap();
    }
}

#[test]
fn section_em_uses_diagram_font_size_and_rem_falls_back() {
    let rem_schedule = Schedule::new(
        config(json!({
            "themeVariables": {"fontSize": "24px"},
            "gantt": {"sectionFontSize": "1.25rem"}
        })),
        None,
    );
    assert!(rem_schedule.visit::<()>(&meter(), |_| Ok(())).is_err());

    for (raw, expected) in [("1.25em", 30.0), ("125%", 30.0)] {
        let schedule = Schedule::new(
            config(json!({
                "themeVariables": {"fontSize": "24px"},
                "gantt": {"sectionFontSize": raw}
            })),
            None,
        );
        schedule
            .visit(&meter(), |scene| {
                let section = scene
                    .groups
                    .iter()
                    .find(|group| group.id.unwrap().semantic_str() == "section-titles")
                    .unwrap();
                let [
                    SceneItem::Text(release),
                    SceneItem::Text(build),
                    SceneItem::Text(core),
                ] = section.items
                else {
                    panic!("expected section lines")
                };
                assert_eq!(
                    [release.text, build.text, core.text],
                    ["Release", "Build", "Core"]
                );
                assert_eq!(
                    [build.style.size, core.style.size, release.style.size],
                    [expected; 3]
                );
                assert_eq!(core.position[1] - build.position[1], expected);
                Ok(())
            })
            .unwrap();
    }
}

#[test]
fn today_marker_projects_supported_css_and_its_cascade() {
    let mut schedule = Schedule::new(PresentationConfig::default(), None);
    for (source, offset, expected) in [
        ("stroke-dasharray:7px", "0px", Some([7.0, 7.0])),
        ("stroke-dasharray:0 0", "0%", None),
        ("stroke-dasharray:none", "0", None),
        ("stroke-dasharray:3 2", "0em", Some([3.0, 2.0])),
    ] {
        schedule.model.today_marker = format!(
            "{source},stroke-dashoffset:{offset};stroke-width:3!important,stroke-width:4;stroke:rgba(32,64,96,0.5),stroke-opacity:50%,opacity:0.5,stroke-linecap:round,stroke-linejoin:bevel,fill:none"
        );
        let svg = schedule.parity();
        let doc = Document::parse(&svg).unwrap();
        let line = doc
            .descendants()
            .find(|node| node.has_tag_name("line") && node.attribute("class") == Some("today"))
            .unwrap();
        assert!(line.attribute("style").unwrap().starts_with(&format!(
            "{source};stroke-dashoffset:{offset};stroke-width:3!important"
        )));
        schedule
            .visit(&meter(), |scene| {
                let today = scene
                    .groups
                    .iter()
                    .find(|group| group.id.unwrap().semantic_str() == "today")
                    .unwrap();
                let [SceneItem::Path(path)] = today.items else {
                    panic!("expected the today line")
                };
                let stroke = path.paint.stroke.unwrap();
                assert_eq!(stroke.dash, expected);
                assert_eq!(stroke.width, 3.0);
                assert_eq!(
                    stroke.color,
                    opacity_color(ink("rgba(32,64,96,0.5)")?, 0.25)?
                );
                assert_eq!(stroke.line_cap, SceneLineCap::Round);
                assert_eq!(stroke.line_join, SceneLineJoin::Bevel);
                Ok(())
            })
            .unwrap();
    }
    for source in ["off", "stroke:none"] {
        schedule.model.today_marker = source.into();
        schedule
            .visit(&meter(), |scene| {
                assert!(
                    scene
                        .groups
                        .iter()
                        .all(|group| group.id.unwrap().semantic_str() != "today")
                );
                Ok(())
            })
            .unwrap();
    }
}

#[test]
fn today_marker_rejects_unrepresentable_or_malformed_css() {
    let mut schedule = Schedule::new(PresentationConfig::default(), None);
    for source in [
        "stroke-dasharray:1 2 3",
        "stroke-dasharray:1 -2",
        "stroke-dasharray:5,2",
        "stroke-dashoffset:1px",
        "stroke-dashoffset:1e-350",
        "stroke-dashoffset:0nonsense",
        "stroke-width:-1",
        "stroke:url(#gradient)",
        "opacity:2",
        "fill:red",
        "filter:blur(1px)",
        "stroke:red; broken",
    ] {
        schedule.model.today_marker = source.into();
        let result = schedule.visit::<()>(&meter(), |_| panic!("unexpected scene for {source}"));
        assert!(
            matches!(result, Err(Error::UnsupportedSvgOutputProfile { .. })),
            "{source}: {result:?}"
        );
    }
}

#[test]
fn interactions_custom_css_and_unsupported_looks_fall_back() {
    let mut schedule = Schedule::new(config(json!({"securityLevel": "loose"})), None);
    let rejects = |schedule: &Schedule| {
        assert!(matches!(
            schedule.visit::<()>(&meter(), |_| panic!("unsupported scene")),
            Err(Error::UnsupportedSvgOutputProfile { .. })
        ));
    };
    schedule.model.tasks[1].classes.push("clickable".into());
    rejects(&schedule);
    schedule.model.tasks[1].classes.clear();
    schedule.model.click_events.insert(
        "build".into(),
        GanttClickEvent {
            function_name: "showTask".into(),
            function_args: vec!["build".into()],
            raw_function_args: None,
        },
    );
    rejects(&schedule);
    schedule.model.click_events.clear();
    schedule
        .model
        .links
        .insert("build".into(), "https://example.com/build".into());
    rejects(&schedule);
    schedule.model.links.clear();
    for (key, value) in [
        ("themeCSS", ".task { fill: red; }"),
        ("look", "handDrawn"),
        ("look", "neo"),
    ] {
        rejects(&Schedule::new(config(json!({(key): value})), None));
    }
    schedule.layout.tasks[0].bar.class.push_str(" clickable");
    rejects(&schedule);
    let class = &mut schedule.layout.tasks[0].bar.class;
    class.truncate(class.len() - " clickable".len());
    for label in ["<a href='/build'>Build</a>", "Build\tCore"] {
        schedule.layout.tasks[0].label.text = label.into();
        rejects(&schedule);
    }
    for (raw, expected) in [("Build ", "Build"), ("Build  core", "Build core")] {
        schedule.layout.tasks[0].label.text = raw.into();
        let svg = schedule
            .visit(&meter(), |scene| {
                write_svg(scene, SvgId::new("gantt").unwrap(), &meter())
            })
            .expect("SVG default ASCII space normalization should succeed");
        assert!(svg.contains(expected), "missing normalized `{expected}`");
    }
}

#[test]
fn emit_budget_and_mid_scene_cancellation_prevent_visitor_calls() {
    let schedule = Schedule::new(PresentationConfig::default(), None);
    let run = |meter| schedule.visit::<()>(meter, |_| panic!("partial scene"));
    let limited = OperationWorkMeter::new(
        RenderResourcePolicy::default()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 32)
            .unwrap(),
    );
    assert!(
        matches!(run(&limited), Err(Error::ResourceLimitExceeded(error)) if error.limit == "max_layout_work_units" && error.actual > 32)
    );
    assert!(limited.used() >= schedule.layout.tasks.len());
    let control = OperationControl::new();
    let cancelled =
        OperationWorkMeter::new_with_control(RenderResourcePolicy::default(), control.clone());
    let result = with_gantt_compact_scene::<()>(
        &schedule.layout,
        &schedule.model,
        &schedule.style,
        &schedule.sources,
        &schedule.config,
        &schedule.context(&cancelled),
        None,
        true,
        &CancellingMeasurer(&control),
        |_| panic!("partial scene"),
    );
    assert!(matches!(result, Err(Error::Cancelled(error)) if error.phase == OperationPhase::Emit));
    assert!(cancelled.used() > 0);
}
