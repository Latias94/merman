//! Journey preparation, layout, and complete SVG emission.

use std::collections::{BTreeMap, BTreeSet};

use merman_model::{
    families::journey::{JourneyDiagramModel, JourneyTask},
    presentation::PresentationConfig,
};
use merman_render_core::{
    Bounds, Result,
    text::{TextMeasurer, TextStyle},
};
use merman_theme_contract::v2::FamilyTheme;

mod config;
mod css_binding;
mod model;
mod native_theme;
mod svg;
mod typography;

use config::JourneyTextPlacement;
use css_binding::JourneyCssBinding;
use native_theme::JourneyNativeStyle;

pub use model::{
    JourneyActorLegendItemLayout, JourneyActorLegendLineLayout, JourneyDiagramLayout,
    JourneyLineLayout, JourneyMouthKind, JourneySectionLayout, JourneyTaskActorCircleLayout,
    JourneyTaskLayout,
};
pub use svg::render_journey_svg;
pub use typography::JourneyStyle;

const JOURNEY_LEGEND_CIRCLE_R_PX: f64 = 7.0;
const JOURNEY_VIEWBOX_TOP_PAD_PX: f64 = 25.0;
const JOURNEY_TITLE_EXTRA_HEIGHT_PX: f64 = 70.0;
const JOURNEY_FACE_RADIUS_PX: f64 = 15.0;
const JOURNEY_FACE_BASE_Y_PX: f64 = 300.0;
const JOURNEY_FACE_SCORE_STEP_Y_PX: f64 = 30.0;

fn actors_from_tasks(tasks: &[JourneyTask]) -> Vec<String> {
    let mut set = BTreeSet::<String>::new();
    for t in tasks {
        for p in &t.people {
            set.insert(p.to_string());
        }
    }
    let mut actors: Vec<_> = set.into_iter().collect();
    actors.sort_by(|left, right| left.encode_utf16().cmp(right.encode_utf16()));
    actors
}

fn actor_legend_array_index(actor: &str) -> Option<u32> {
    if (actor.len() > 1 && actor.starts_with('0'))
        || !actor.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    actor.parse::<u32>().ok().filter(|index| *index < u32::MAX)
}

fn wrap_actor_label_lines(
    person: &str,
    max_label_width: f64,
    measurer: &dyn TextMeasurer,
    style: &TextStyle,
) -> Vec<String> {
    let max_label_width = max_label_width.max(1.0);
    let full_text_width =
        journey_actor_legend_text_bounding_client_rect_width_px(person, measurer, style);
    if full_text_width <= max_label_width {
        return vec![person.to_string()];
    }

    let words = person.split(' ').collect::<Vec<_>>();
    let mut lines = Vec::new();
    let mut current_line = String::new();

    for word in words {
        let test_line = if current_line.is_empty() {
            word.to_string()
        } else {
            format!("{current_line} {word}")
        };

        let test_width =
            journey_actor_legend_text_bounding_client_rect_width_px(&test_line, measurer, style);
        if test_width > max_label_width {
            if !current_line.is_empty() {
                lines.push(std::mem::take(&mut current_line));
            }
            current_line = word.to_string();

            let word_width =
                journey_actor_legend_text_bounding_client_rect_width_px(word, measurer, style);
            if word_width > max_label_width {
                let mut broken_word = String::new();
                for ch in word.chars() {
                    broken_word.push(ch);
                    let candidate = format!("{broken_word}-");
                    let candidate_width = journey_actor_legend_text_bounding_client_rect_width_px(
                        &candidate, measurer, style,
                    );
                    if candidate_width > max_label_width {
                        let mut head = broken_word.clone();
                        head.pop();
                        if !head.is_empty() {
                            lines.push(format!("{head}-"));
                        }
                        broken_word = ch.to_string();
                    }
                }
                current_line = broken_word;
            }
        } else {
            current_line = test_line;
        }
    }

    if !current_line.is_empty() {
        lines.push(current_line);
    }

    if lines.is_empty() {
        vec![person.to_string()]
    } else {
        lines
    }
}

fn journey_actor_legend_text_bounding_client_rect_width_px(
    line: &str,
    measurer: &dyn TextMeasurer,
    style: &TextStyle,
) -> f64 {
    measurer
        .measure_svg_text_bounding_client_rect_width_px(line, style)
        .max(0.0)
}

fn journey_actor_legend_line_width_px(
    line: &str,
    measurer: &dyn TextMeasurer,
    style: &TextStyle,
) -> f64 {
    let width = journey_actor_legend_text_bounding_client_rect_width_px(line, measurer, style);
    if width.is_finite() && width > 0.0 {
        width
    } else {
        0.0
    }
}

/// Resolves the selected Journey style before measuring and laying out the diagram.
pub fn prepare_journey_diagram(
    model: &JourneyDiagramModel,
    diagram_title: Option<&str>,
    config: &PresentationConfig,
    native: Option<&FamilyTheme>,
    measurer: &dyn TextMeasurer,
) -> Result<(JourneyDiagramLayout, JourneyStyle)> {
    let mut style = JourneyStyle::resolve(config, native);
    style.prepare_native_text(&model.tasks, measurer);
    let layout = layout_journey_diagram_typed_with_resolved_typography(
        model,
        diagram_title,
        &style,
        measurer,
    )?;
    Ok((layout, style))
}

#[cfg(test)]
fn presentation_config(value: serde_json::Value) -> PresentationConfig {
    use merman_model::{
        MermaidConfig, OperationControl,
        resources::{InputResourcePolicy, ResourceProfile},
    };

    PresentationConfig::from_config_controlled(
        MermaidConfig::from_value(value),
        &InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput),
        &OperationControl::new(),
    )
    .unwrap()
    .unwrap()
}

#[cfg(test)]
fn layout_journey_diagram_typed(
    model: &JourneyDiagramModel,
    effective_config: &serde_json::Value,
    measurer: &dyn TextMeasurer,
) -> Result<JourneyDiagramLayout> {
    let typography = JourneyStyle::resolve(&presentation_config(effective_config.clone()), None);
    layout_journey_diagram_typed_with_resolved_typography(model, None, &typography, measurer)
}

fn layout_journey_diagram_typed_with_resolved_typography(
    model: &JourneyDiagramModel,
    diagram_title: Option<&str>,
    typography: &JourneyStyle,
    measurer: &dyn TextMeasurer,
) -> Result<JourneyDiagramLayout> {
    let _ = (
        model.acc_title.as_deref(),
        model.acc_descr.as_deref(),
        model.sections.as_slice(),
    );

    let cfg = typography.layout_settings();

    let actors = if model.actors.is_empty() {
        actors_from_tasks(&model.tasks)
    } else {
        model.actors.clone()
    };

    let mut actor_map: BTreeMap<String, (i64, String)> = BTreeMap::new();
    for (i, actor) in actors.iter().enumerate() {
        let pos = i as i64;
        let source = cfg
            .actor_colours
            .get(i % cfg.actor_colours.len().max(1))
            .map_or("#8FBC8F", String::as_str);
        let color = typography
            .native()
            .map_or_else(|| source.to_owned(), |native| native.actor_fill(i, source));
        actor_map.insert(actor.clone(), (pos, color));
    }

    let legend_style = typography.legend_text_style();
    let mut max_actor_label_width: f64 = 0.0;
    let mut actor_legend: Vec<JourneyActorLegendItemLayout> = Vec::new();

    let legend_circle_r = JOURNEY_LEGEND_CIRCLE_R_PX;
    let legend_line_step_y = typography
        .native()
        .map_or(20.0_f64, |_| legend_style.font_size.max(20.0));
    let mut y_pos = 60.0;
    let mut legend_bottom: f64 = 0.0;
    let mut legend_actors: Vec<_> = actors.iter().collect();
    legend_actors.sort_by_key(|actor| actor_legend_array_index(actor).unwrap_or(u32::MAX));
    for actor in legend_actors {
        let (pos, color) = actor_map
            .get(actor)
            .cloned()
            .unwrap_or((0_i64, "#8FBC8F".to_string()));

        let lines = wrap_actor_label_lines(actor, cfg.max_label_width, measurer, &legend_style);
        let mut label_lines: Vec<JourneyActorLegendLineLayout> = Vec::new();
        for (index, line) in lines.iter().enumerate() {
            let x = 40.0;
            let y = y_pos + legend_circle_r + (index as f64) * legend_line_step_y;
            legend_bottom = legend_bottom.max(y + legend_style.font_size);
            let tspan_x = x + cfg.box_text_margin * 2.0;
            label_lines.push(JourneyActorLegendLineLayout {
                text: line.to_string(),
                x,
                y,
                tspan_x,
                text_margin: cfg.box_text_margin,
            });

            let line_width = journey_actor_legend_line_width_px(line, measurer, &legend_style);
            if line_width > max_actor_label_width && line_width > cfg.left_margin_base - line_width
            {
                max_actor_label_width = line_width;
            }
        }

        actor_legend.push(JourneyActorLegendItemLayout {
            actor: actor.to_string(),
            pos,
            color,
            circle_cx: 20.0,
            circle_cy: y_pos,
            circle_r: legend_circle_r,
            label_lines,
        });

        y_pos += legend_line_step_y * (lines.len().max(1) as f64);
    }

    let left_margin = cfg.left_margin_base + max_actor_label_width;
    let native = typography.native().is_some();
    let (section_height, task_height) = typography
        .native_text()
        .map_or((cfg.cell_height, cfg.cell_height), |text| {
            (text.section_height, text.task_height)
        });
    let section_y = 50.0;
    let section_offset = if native {
        cfg.cell_height.max(section_y)
    } else {
        cfg.cell_height
    };
    let task_y = section_height + section_offset + cfg.diagram_margin_y;
    let mut axis_y = cfg.cell_height * 4.0;
    let mut face_base = JOURNEY_FACE_BASE_Y_PX;
    if native {
        let row_growth = section_height + task_height - cfg.cell_height * 2.0;
        axis_y = (axis_y + row_growth).max(task_y + task_height + cfg.diagram_margin_y);
        face_base = face_base.max(axis_y + cfg.diagram_margin_y + JOURNEY_FACE_RADIUS_PX + 1.0);
    }
    let max_height = face_base + 5.0 * JOURNEY_FACE_SCORE_STEP_Y_PX;
    let mut painted_bottom = axis_y + 2.0;

    let mut sections: Vec<JourneySectionLayout> = Vec::new();
    let mut tasks: Vec<JourneyTaskLayout> = Vec::new();

    let mut last_section = String::new();
    let mut section_number: i64 = 0;
    let mut current_fill = "#CCC";
    let mut current_num: i64 = 0;

    let mut stopx = left_margin;
    for (i, task) in model.tasks.iter().enumerate() {
        let x = (i as f64) * cfg.task_margin + (i as f64) * cfg.cell_width + left_margin;
        let is_new_section = last_section != task.section;

        if is_new_section {
            (current_num, current_fill) = cfg.section_paint(section_number);

            let mut count = 0;
            for t in model.tasks.iter().skip(i) {
                if t.section == task.section {
                    count += 1;
                } else {
                    break;
                }
            }
            sections.push(JourneySectionLayout {
                section: task.section.to_string(),
                num: current_num,
                x,
                y: section_y,
                width: cfg.section_width(count),
                height: section_height,
                fill: typography.native().map_or_else(
                    || current_fill.to_owned(),
                    |native| {
                        native.section_fill(
                            section_number as usize,
                            current_num as usize,
                            current_fill,
                        )
                    },
                ),
                task_count: count as i64,
            });

            last_section = task.section.to_string();
            section_number += 1;
        }

        let center_x = x + cfg.cell_width / 2.0;
        let mut score = if task.score_is_nan {
            f64::NAN
        } else {
            task.score
        };
        if native {
            score = if score.is_nan() {
                3.0
            } else {
                score.clamp(0.0, 5.0)
            };
        }
        let face_cy =
            (!score.is_nan()).then_some(face_base + (5.0 - score) * JOURNEY_FACE_SCORE_STEP_Y_PX);
        if native && let Some(y) = face_cy {
            painted_bottom = painted_bottom
                .max(y + JOURNEY_FACE_RADIUS_PX + 1.0)
                .max(max_height);
        }
        let mouth = if score > 3.0 {
            JourneyMouthKind::Smile
        } else if score < 3.0 {
            JourneyMouthKind::Sad
        } else {
            JourneyMouthKind::Ambivalent
        };

        let mut actor_circles = Vec::new();
        let mut cx = x + 14.0;
        for p in &task.people {
            let Some((pos, color)) = actor_map.get(p).cloned() else {
                continue;
            };
            actor_circles.push(JourneyTaskActorCircleLayout {
                actor: p.to_string(),
                pos,
                color,
                cx,
                cy: task_y,
                r: JOURNEY_LEGEND_CIRCLE_R_PX,
            });
            cx += 10.0;
        }

        let line_id = format!("task{i}");
        tasks.push(JourneyTaskLayout {
            index: i as i64,
            section: task.section.to_string(),
            task: task.task.to_string(),
            score: task.score,
            x,
            y: task_y,
            width: cfg.cell_width,
            height: task_height,
            fill: typography.native().map_or_else(
                || current_fill.to_owned(),
                |native| native.task_fill(current_num as usize, current_fill, section_number != 0),
            ),
            num: current_num,
            people: task.people.clone(),
            actor_circles,
            line_id,
            line_x1: center_x,
            line_y1: task_y,
            line_x2: center_x,
            line_y2: max_height,
            face_cx: center_x,
            face_cy,
            mouth,
        });

        stopx = stopx.max(x + cfg.diagram_margin_x + cfg.task_margin);
    }

    let mut stopy =
        (actors.len() as f64 * 50.0).max(if tasks.is_empty() { 0.0 } else { max_height });
    if native {
        stopy = stopy.max(legend_bottom);
        painted_bottom = painted_bottom.max(legend_bottom);
    }

    let mut height = (stopy + 2.0 * cfg.diagram_margin_y).max(1.0);
    if native {
        height = height.max(painted_bottom + JOURNEY_VIEWBOX_TOP_PAD_PX + cfg.diagram_margin_y);
    }
    let chart_width = (left_margin + stopx + 2.0 * cfg.diagram_margin_x).max(1.0);

    let title = model
        .title
        .as_deref()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            typography.native()?;
            diagram_title
                .map(str::trim)
                .filter(|title| !title.is_empty())
                .map(str::to_owned)
        });
    let extra_vert_for_title = if title.is_some() {
        JOURNEY_TITLE_EXTRA_HEIGHT_PX
    } else {
        0.0
    };

    let viewbox_top_pad = JOURNEY_VIEWBOX_TOP_PAD_PX;
    let title_style = typography.native_title_style();
    let width = title
        .as_deref()
        .zip(title_style)
        .map_or(chart_width, |(title, style)| {
            chart_width
                .max(left_margin + measurer.measure(title, &style).width + cfg.diagram_margin_x)
        });
    let bounds = Bounds {
        min_x: 0.0,
        min_y: -viewbox_top_pad,
        max_x: width,
        max_y: -viewbox_top_pad + height + extra_vert_for_title,
    };

    let svg_height = height + extra_vert_for_title + viewbox_top_pad;

    let activity_line = JourneyLineLayout {
        x1: left_margin,
        y1: axis_y,
        x2: chart_width - left_margin - 4.0,
        y2: axis_y,
    };

    Ok(JourneyDiagramLayout {
        bounds: Some(bounds),
        left_margin,
        max_actor_label_width,
        width,
        height,
        svg_height,
        use_max_width: cfg.use_max_width,
        title,
        title_x: left_margin,
        title_y: viewbox_top_pad,
        actor_legend,
        sections,
        tasks,
        activity_line,
    })
}

#[cfg(test)]
mod tests {
    use super::JourneyMouthKind;
    use merman_model::families::journey::{JourneyDiagramModel, JourneyTask};
    use merman_render_core::text::{
        DeterministicTextMeasurer, TextMeasurer, TextMetrics, TextStyle,
    };
    use serde_json::json;

    #[test]
    fn journey_legend_enumerates_array_indices_without_changing_actor_identity() {
        let actor_names = [
            "A2",
            "10",
            "2",
            "A10",
            "01",
            "0",
            "4294967294",
            "4294967295",
        ];
        let people = ["10", "2", "10", "01", "A2"];
        let model = JourneyDiagramModel {
            actors: actor_names
                .iter()
                .map(|actor| (*actor).to_string())
                .collect(),
            tasks: vec![JourneyTask {
                score: 4.0,
                score_is_nan: false,
                people: people.iter().map(|actor| (*actor).to_string()).collect(),
                section: String::new(),
                section_index: None,
                task_type: String::new(),
                task: "Pay".to_string(),
            }],
            ..Default::default()
        };
        let layout = super::layout_journey_diagram_typed(
            &model,
            &json!({"journey": {"actorColours": ["#112233", "#445566"]}}),
            &BoundingClientRectMeasurer,
        )
        .unwrap();

        assert_eq!(
            layout
                .actor_legend
                .iter()
                .map(|item| (item.actor.as_str(), item.pos, item.color.as_str()))
                .collect::<Vec<_>>(),
            [
                ("0", 5, "#445566"),
                ("2", 2, "#112233"),
                ("10", 1, "#445566"),
                ("4294967294", 6, "#112233"),
                ("A2", 0, "#112233"),
                ("A10", 3, "#445566"),
                ("01", 4, "#112233"),
                ("4294967295", 7, "#445566"),
            ]
        );
        assert_eq!(
            layout.tasks[0]
                .actor_circles
                .iter()
                .map(|item| (item.actor.as_str(), item.pos, item.color.as_str()))
                .collect::<Vec<_>>(),
            [
                ("10", 1, "#445566"),
                ("2", 2, "#112233"),
                ("10", 1, "#445566"),
                ("01", 4, "#112233"),
                ("A2", 0, "#112233"),
            ]
        );
        assert_eq!(layout.tasks[0].people, people);
    }

    #[test]
    fn journey_fallback_actor_order_uses_utf16_before_assigning_identity() {
        let model = JourneyDiagramModel {
            tasks: vec![JourneyTask {
                score: 4.0,
                score_is_nan: false,
                people: vec![
                    "\u{e000}".to_string(),
                    "😀".to_string(),
                    "\u{e000}".to_string(),
                ],
                section: String::new(),
                section_index: None,
                task_type: String::new(),
                task: "Pay".to_string(),
            }],
            ..Default::default()
        };
        let layout = super::layout_journey_diagram_typed(
            &model,
            &json!({"journey": {"actorColours": ["#112233", "#445566"]}}),
            &BoundingClientRectMeasurer,
        )
        .unwrap();

        assert_eq!(
            layout
                .actor_legend
                .iter()
                .map(|item| (item.actor.as_str(), item.pos, item.color.as_str()))
                .collect::<Vec<_>>(),
            [("😀", 0, "#112233"), ("\u{e000}", 1, "#445566")]
        );
        assert_eq!(
            layout.tasks[0]
                .actor_circles
                .iter()
                .map(|item| (item.actor.as_str(), item.pos, item.color.as_str()))
                .collect::<Vec<_>>(),
            [
                ("\u{e000}", 1, "#445566"),
                ("😀", 0, "#112233"),
                ("\u{e000}", 1, "#445566"),
            ]
        );
    }

    #[test]
    fn journey_zero_cell_dimensions_reach_sections_tasks_and_lines() {
        let model = JourneyDiagramModel {
            sections: vec!["Checkout".to_string(), "Complete".to_string()],
            tasks: [
                ("Pay", "Checkout", 0),
                ("Confirm", "Checkout", 0),
                ("Finish", "Complete", 1),
            ]
            .into_iter()
            .map(|(task, section, section_index)| JourneyTask {
                score: 4.0,
                score_is_nan: false,
                people: Vec::new(),
                section: section.to_string(),
                section_index: Some(section_index),
                task_type: section.to_string(),
                task: task.to_string(),
            })
            .collect(),
            ..Default::default()
        };
        for (width, height) in [(0.0, 0.0), (0.0, 50.0), (150.0, 0.0), (1.0, 1.0)] {
            let layout = super::layout_journey_diagram_typed(
                &model,
                &json!({"journey": {"width": width, "height": height}}),
                &DeterministicTextMeasurer::default(),
            )
            .unwrap();

            assert_eq!(layout.sections.len(), 2);
            assert_eq!(layout.sections[0].width, 2.0 * width + 50.0);
            assert_eq!(layout.sections[1].width, width);
            for section in &layout.sections {
                assert_eq!(section.height, height);
            }
            for (index, task) in layout.tasks.iter().enumerate() {
                let x = 150.0 + index as f64 * (50.0 + width);
                assert_eq!((task.x, task.y), (x, 2.0 * height + 10.0));
                assert_eq!((task.width, task.height), (width, height));
                assert_eq!(task.face_cx, x + width / 2.0);
                assert_eq!((task.line_x1, task.line_x2), (task.face_cx, task.face_cx));
                assert_eq!((task.line_y1, task.line_y2), (task.y, 450.0));
            }
            assert_eq!(
                (layout.activity_line.y1, layout.activity_line.y2),
                (4.0 * height, 4.0 * height)
            );
        }
    }

    #[test]
    fn journey_direct_scores_preserve_fractional_geometry_and_mouth_thresholds() {
        for (score, score_is_nan, expected_y, expected_mouth) in [
            (3.5, false, Some(345.0), JourneyMouthKind::Smile),
            (3.01, false, Some(359.7), JourneyMouthKind::Smile),
            (2.75, false, Some(367.5), JourneyMouthKind::Sad),
            (3.0, false, Some(360.0), JourneyMouthKind::Ambivalent),
            (4.0, false, Some(330.0), JourneyMouthKind::Smile),
            (0.0, false, Some(450.0), JourneyMouthKind::Sad),
            (4.0, true, None, JourneyMouthKind::Ambivalent),
            (f64::NAN, false, None, JourneyMouthKind::Ambivalent),
            (
                f64::INFINITY,
                false,
                Some(f64::NEG_INFINITY),
                JourneyMouthKind::Smile,
            ),
            (
                f64::NEG_INFINITY,
                false,
                Some(f64::INFINITY),
                JourneyMouthKind::Sad,
            ),
        ] {
            let model = JourneyDiagramModel {
                tasks: vec![JourneyTask {
                    score,
                    score_is_nan,
                    people: Vec::new(),
                    section: String::new(),
                    section_index: None,
                    task_type: String::new(),
                    task: "Pay".to_string(),
                }],
                ..Default::default()
            };
            let layout = super::layout_journey_diagram_typed(
                &model,
                &json!({}),
                &DeterministicTextMeasurer::default(),
            )
            .unwrap();
            let task = &layout.tasks[0];
            if score.is_nan() {
                assert!(task.score.is_nan());
            } else {
                assert_eq!(task.score, score);
            }
            match (task.face_cy, expected_y) {
                (Some(actual), Some(expected)) if expected.is_infinite() => {
                    assert_eq!(actual, expected);
                }
                (Some(actual), Some(expected)) => assert!((actual - expected).abs() < 1e-9),
                (None, None) => {}
                other => panic!("unexpected face geometry for score {score:?}: {other:?}"),
            }
            assert_eq!(
                std::mem::discriminant(&task.mouth),
                std::mem::discriminant(&expected_mouth),
                "score {score:?}"
            );
        }
    }

    #[test]
    fn journey_layout_carries_use_max_width_config() {
        let model = JourneyDiagramModel::default();
        let measurer = DeterministicTextMeasurer::default();
        let layout = super::layout_journey_diagram_typed(
            &model,
            &json!({"journey": {"useMaxWidth": false}}),
            &measurer,
        )
        .expect("layout");

        assert!(!layout.use_max_width);
    }

    #[test]
    fn journey_geometry_constants_match_mermaid() {
        assert_eq!(super::JOURNEY_VIEWBOX_TOP_PAD_PX, 25.0);
        assert_eq!(super::JOURNEY_TITLE_EXTRA_HEIGHT_PX, 70.0);
        assert_eq!(super::JOURNEY_LEGEND_CIRCLE_R_PX, 7.0);
        assert_eq!(super::JOURNEY_FACE_RADIUS_PX, 15.0);
        assert_eq!(super::JOURNEY_FACE_BASE_Y_PX, 300.0);
        assert_eq!(super::JOURNEY_FACE_SCORE_STEP_Y_PX, 30.0);
    }

    #[test]
    fn journey_actor_legend_width_preserves_profile_bounding_client_rect_result() {
        let measurer = DeterministicTextMeasurer::default();
        let typography = super::JourneyStyle::resolve(
            &merman_model::presentation::PresentationConfig::empty_object(),
            None,
        );
        let style = typography.legend_text_style();

        for line in [
            "Giancarlo Esposito and is a",
            "split into multiple lines to test the wrapping",
        ] {
            assert_eq!(
                super::journey_actor_legend_line_width_px(line, &measurer, &style),
                measurer.measure_svg_text_bounding_client_rect_width_px(line, &style)
            );
        }
    }

    struct BoundingClientRectMeasurer;

    impl TextMeasurer for BoundingClientRectMeasurer {
        fn measure(&self, _text: &str, _style: &TextStyle) -> TextMetrics {
            panic!("journey actor labels must use the source-backed browser primitive")
        }

        fn measure_svg_raw_text_bbox_width_px(&self, _text: &str, _style: &TextStyle) -> f64 {
            panic!("getBBox must not stand in for getBoundingClientRect")
        }

        fn measure_svg_text_bounding_client_rect_width_px(
            &self,
            _text: &str,
            _style: &TextStyle,
        ) -> f64 {
            123.456_789
        }
    }

    #[test]
    fn journey_actor_legend_width_uses_exact_bounding_client_rect_result() {
        let typography = super::JourneyStyle::resolve(
            &merman_model::presentation::PresentationConfig::empty_object(),
            None,
        );
        let style = typography.legend_text_style();

        assert_eq!(
            super::journey_actor_legend_line_width_px("actor", &BoundingClientRectMeasurer, &style,),
            123.456_789
        );
    }

    #[test]
    fn journey_actor_legend_wraps_with_the_configured_width() {
        let measurer = DeterministicTextMeasurer::default();
        let typography = super::JourneyStyle::resolve(
            &merman_model::presentation::PresentationConfig::empty_object(),
            None,
        );
        let style = typography.legend_text_style();

        let lines = super::wrap_actor_label_lines(
            "This is a long label that will be split into multiple lines to test the wrapping functionality",
            320.0,
            &measurer,
            &style,
        );

        assert!(lines.len() > 1, "{lines:?}");
        assert_eq!(
            lines.join(" "),
            "This is a long label that will be split into multiple lines to test the wrapping functionality"
        );
        assert!(
            lines.iter().all(|line| {
                super::journey_actor_legend_line_width_px(line, &measurer, &style) <= 320.0
            }),
            "{lines:?}"
        );
    }
}
