//! Layout, prepared XHTML, and complete SVG emission for Event Modeling diagrams.

use merman_model::families::event_modeling::{
    EventModelingDataEntity, EventModelingDiagramModel, EventModelingFrame,
};
use merman_model::presentation::PresentationConfig;
use merman_render_core::{
    Bounds, Error, Result,
    html::{HtmlOutputError, HtmlSanitizeSink},
    layout_work::OperationLayoutWorkControl,
    resources::{OperationWorkMeter, PreparedTextRetainedReservation},
    text::{
        TextMeasurer, TextStyle, line_break::split_mermaid_common_br_lines,
        wrap_label_like_mermaid_lines_with_checkpoint,
    },
};
use merman_theme_contract::v2::FamilyTheme;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

#[cfg(feature = "native-compact")]
mod compact;
mod config;
mod css_binding;
mod model;
mod native_theme;
mod svg;
mod theme;

#[cfg(feature = "native-compact")]
pub use compact::with_eventmodeling_compact_scene;
use css_binding::EventModelingCssBinding;
pub use model::{
    EventModelingBoxLayout, EventModelingDiagramLayout, EventModelingRelationLayout,
    EventModelingSwimlaneLayout,
};
use native_theme::EventModelingNativeStyle;
pub use svg::{EventModelingSvgContext, render_eventmodeling_diagram_svg};
use theme::EventModelingStyle;

const SWIMLANE_MIN_HEIGHT: f64 = 70.0;
const SWIMLANE_PADDING: f64 = 15.0;
const SWIMLANE_GAP: f64 = 10.0;
const BOX_PADDING: f64 = 10.0;
const BOX_OVERLAP: f64 = 90.0;
const BOX_MIN_WIDTH: f64 = 80.0;
const BOX_MAX_WIDTH: f64 = 450.0;
const BOX_MIN_HEIGHT: f64 = 80.0;
const BOX_MAX_HEIGHT: f64 = 750.0;
const CONTENT_START_X: f64 = 250.0;
const TEXT_MAX_WIDTH: f64 = 430.0;
const BOX_TEXT_PADDING: f64 = 10.0;
const TEXT_FONT_SIZE: f64 = 16.0;
const HTML_LABEL_BBOX_LINE_HEIGHT: f64 = 19.0;

/// Layout-bound presentation and XHTML terminals for the operation's SVG emission.
#[derive(Debug)]
pub struct EventModelingPrepared {
    style: EventModelingStyle,
    labels: EventModelingPreparedLabels,
    relation_endpoints: Vec<(usize, usize)>,
    heading_rects: Vec<Option<[f64; 4]>>,
    vertical_fit_width: bool,
}

impl EventModelingPrepared {
    /// Returns the `(source_box_idx, target_box_idx)` pair for each relation in layout order.
    pub fn relation_endpoints(&self) -> &[(usize, usize)] {
        &self.relation_endpoints
    }

    /// Returns measured `[x, y, width, height]` swimlane heading obstacles parallel to `layout.swimlanes`.
    pub fn heading_rects(&self) -> &[Option<[f64; 4]>] {
        &self.heading_rects
    }

    /// Returns `true` when `FitWidth` switched the diagram to a vertical card-and-rail layout.
    pub fn is_vertical_fit_width(&self) -> bool {
        self.vertical_fit_width
    }
}

/// Optional Shoal/adaptive controls layered on top of Event Modeling preparation.
#[derive(Debug, Clone, Copy, Default)]
pub struct EventModelingLayoutOptions {
    /// Prevent interleaved frames in the same swimlane from overlapping each other,
    /// and reserve horizontal room for exact measured swimlane heading widths.
    pub prevent_same_lane_overlap: bool,
    /// When set and the horizontal swimlane layout exceeds this width, switch to a
    /// vertical card-and-rail layout (mirroring Pele's `verticalEventModel`).
    pub fit_width_max_width: Option<f64>,
}

/// Final XHTML terminals from the pinned `calculateTextProps` producer, indexed by box index.
#[derive(Debug, Default)]
struct EventModelingPreparedLabels {
    boxes: Vec<EventModelingPreparedHtmlLabel>,
}

#[derive(Debug)]
struct EventModelingPreparedHtmlLabel {
    xhtml: String,
    dimension: TextDimension,
    _retained_reservation: PreparedTextRetainedReservation,
}

impl EventModelingPreparedLabels {
    fn box_xhtml(&self, index: usize) -> Result<&str> {
        self.boxes
            .get(index)
            .map(|label| label.xhtml.as_str())
            .ok_or_else(|| Error::InvalidModel {
                message: format!("missing prepared Event Modeling XHTML label for box `{index}`"),
            })
    }
}

/// Resolves presentation and prepares geometry and bounded XHTML using the operation's services.
pub fn prepare_eventmodeling_diagram(
    model: &EventModelingDiagramModel,
    effective_config: &PresentationConfig,
    native: Option<&FamilyTheme>,
    measurer: &dyn TextMeasurer,
    work_meter: &Arc<OperationWorkMeter>,
) -> Result<(EventModelingDiagramLayout, EventModelingPrepared)> {
    prepare_eventmodeling_diagram_with_options(
        model,
        effective_config,
        native,
        measurer,
        work_meter,
        EventModelingLayoutOptions::default(),
    )
}

/// Resolves presentation and prepares geometry with explicit Shoal / FitWidth controls.
pub fn prepare_eventmodeling_diagram_with_options(
    model: &EventModelingDiagramModel,
    effective_config: &PresentationConfig,
    native: Option<&FamilyTheme>,
    measurer: &dyn TextMeasurer,
    work_meter: &Arc<OperationWorkMeter>,
    layout_options: EventModelingLayoutOptions,
) -> Result<(EventModelingDiagramLayout, EventModelingPrepared)> {
    let style = EventModelingStyle::resolve(effective_config, native);
    let theme = style.css_binding();
    let native = style.native();
    work_meter.checkpoint(merman_model::OperationPhase::Layout)?;
    let cfg = theme.layout_settings;
    let base_config = effective_config.as_config();
    let label_config: Cow<'_, merman_model::MermaidConfig> =
        if base_config.get_str("securityLevel").is_some() {
            Cow::Borrowed(base_config)
        } else {
            let mut owned = base_config.clone().with_shared_sections();
            owned.set_value("securityLevel", serde_json::json!("strict"));
            Cow::Owned(owned)
        };
    // Author text is sanitized before wrapping, as in pinned db.ts::calculateTextProps.
    // The second pass serializes generated markup; it must not escape it as author text.
    let fragment_config: Cow<'_, merman_model::MermaidConfig> =
        if base_config.get_str("securityLevel") == Some("loose") {
            Cow::Borrowed(base_config)
        } else {
            let mut owned = base_config.clone().with_shared_sections();
            owned.set_value("securityLevel", serde_json::json!("loose"));
            Cow::Owned(owned)
        };
    let heading_fallback_style = TextStyle {
        font_family: Some(style.font_family_css().to_string()),
        font_size: TEXT_FONT_SIZE,
        font_weight: Some("700".to_string()),
        font_style: None,
    };
    let heading_style = native.map_or(&heading_fallback_style, |s| &s.heading);
    let heading_baseline = native.map_or(30.0, |s| (s.heading.font_size + 15.0).max(30.0));
    let enforce_non_overlap = native.is_some() || layout_options.prevent_same_lane_overlap;

    let mut prepared_labels = EventModelingPreparedLabels::default();
    let mut data_entities = HashMap::new();
    for entity in &model.data_entities {
        work_meter.checkpoint(merman_model::OperationPhase::Layout)?;
        data_entities.entry(entity.name.as_str()).or_insert(entity);
    }

    let mut swimlanes: BTreeMap<i64, SwimlaneState> = BTreeMap::new();
    let mut swimlane_by_namespace: HashMap<(usize, &str), i64> = HashMap::new();
    let mut max_swimlane_in_bucket: [i64; 3] = [0, 100, 200];
    let mut boxes = Vec::new();
    let mut frame_to_box = HashMap::new();
    let mut relation_specs = Vec::new();
    let mut previous_frame = None;
    let mut last_frame_before_current_lane_run = None;
    let mut max_r: f64 = 0.0;

    for (index, frame) in model.frames.iter().enumerate() {
        let body = resolve_frame_body(frame, &data_entities);
        let text = frame_text(frame, body);
        let label = EventModelingPreparedHtmlLabel::prepare(
            frame,
            body,
            label_config.as_ref(),
            fragment_config.as_ref(),
            native,
            measurer,
            work_meter,
        )?;
        let text_dimension = label.dimension;
        work_meter.checkpoint(merman_model::OperationPhase::Layout)?;
        prepared_labels.boxes.push(label);
        let event_width = text_dimension.width + 2.0 * BOX_TEXT_PADDING;
        let event_height = text_dimension.height + 2.0 * BOX_TEXT_PADDING;
        let width = event_width.clamp(BOX_MIN_WIDTH, BOX_MAX_WIDTH) + 2.0 * BOX_PADDING;
        let height = event_height.clamp(BOX_MIN_HEIGHT, BOX_MAX_HEIGHT) + 2.0 * BOX_PADDING;
        let (swimlane_index, swimlane_namespace, default_label, prefix) = resolve_swimlane_target(
            frame,
            &mut swimlane_by_namespace,
            &mut max_swimlane_in_bucket,
        );
        let swimlane = swimlanes.entry(swimlane_index).or_insert_with(|| {
            let label = match swimlane_namespace {
                Some(ns) => format!("{prefix}{ns}"),
                None => default_label.to_string(),
            };
            let heading_metrics = measurer.measure(&label, heading_style);
            let heading_width = heading_metrics.width.max(0.0);
            let heading_height = heading_metrics
                .height
                .max(heading_style.font_size)
                .max(16.0);
            let content_start_x = if enforce_non_overlap {
                (heading_width + 45.0).max(CONTENT_START_X)
            } else {
                CONTENT_START_X
            };
            SwimlaneState {
                index: swimlane_index,
                label,
                namespace: swimlane_namespace.map(str::to_owned),
                r: 0.0,
                y: 0.0,
                height: SWIMLANE_MIN_HEIGHT,
                max_height: SWIMLANE_MIN_HEIGHT,
                content_start_x,
                heading_width,
                heading_height,
            }
        });

        let previous_swimlane_index = previous_frame.map(|(_, lane)| lane);
        let x = calculate_x(swimlane, previous_swimlane_index, boxes.last());
        // Interleaving a different swimlane can place the next box over its own lane's
        // previous box. Keep room for a horizontal relation between their facing edges.
        let x = if enforce_non_overlap {
            x.max(swimlane.r + BOX_PADDING)
        } else {
            x
        };
        let r = x + width + BOX_PADDING;
        swimlane.r = x + width;
        swimlane.max_height = swimlane.max_height.max(height);
        swimlane.height = swimlane.max_height.max(SWIMLANE_MIN_HEIGHT) + 2.0 * SWIMLANE_PADDING;
        max_r = max_r.max(swimlane.r).max(r);

        let visual = entity_visual_props(theme, native, &frame.model_entity_type);
        let box_state = BoxState {
            index,
            frame_name: frame.name.clone(),
            frame_kind: frame.frame_kind.clone(),
            model_entity_type: frame.model_entity_type.clone(),
            entity_identifier: frame.entity_identifier.clone(),
            text,
            x,
            width,
            height,
            fill: visual.fill,
            stroke: visual.stroke,
            swimlane_index: swimlane.index,
            r,
        };
        let target_box_idx = boxes.len();
        frame_to_box.insert(frame.name.clone(), target_box_idx);
        boxes.push(box_state);

        if previous_swimlane_index != Some(swimlane_index) {
            last_frame_before_current_lane_run = previous_frame.map(|(index, _)| index);
        }
        if frame.source_frames.is_empty() {
            if frame.frame_kind != "resetframe"
                && let Some(source_idx) = last_frame_before_current_lane_run
            {
                relation_specs.push((source_idx, target_box_idx));
            }
        } else {
            // Pinned db.ts::getState filters ast.frames by source membership.
            // Box indices preserve declaration order without changing authored references.
            let mut source_indices = BTreeSet::new();
            for source_name in &frame.source_frames {
                work_meter.checkpoint(merman_model::OperationPhase::Layout)?;
                if let Some(source_idx) = frame_to_box.get(source_name).copied() {
                    source_indices.insert(source_idx);
                }
            }
            for source_idx in source_indices {
                work_meter.checkpoint(merman_model::OperationPhase::Layout)?;
                relation_specs.push((source_idx, target_box_idx));
            }
        }

        previous_frame = Some((target_box_idx, swimlane_index));
    }

    recalculate_swimlane_y(&mut swimlanes);
    let swimlane_width = max_r + SWIMLANE_PADDING;
    let swimlane_layouts: Vec<_> = swimlanes
        .values()
        .map(|swimlane| EventModelingSwimlaneLayout {
            index: swimlane.index,
            label: swimlane.label.clone(),
            namespace: swimlane.namespace.clone(),
            x: 0.0,
            y: swimlane.y,
            width: swimlane_width.max(1.0),
            height: swimlane.height,
        })
        .collect();
    let heading_rects: Vec<Option<[f64; 4]>> = swimlanes
        .values()
        .map(|swimlane| {
            (!swimlane.label.is_empty() && swimlane.heading_width > 0.0).then(|| {
                let top = (swimlane.y + heading_baseline - swimlane.heading_height).max(swimlane.y);
                [
                    24.0,
                    top,
                    swimlane.heading_width + 12.0,
                    swimlane.heading_height + 6.0,
                ]
            })
        })
        .collect();

    let box_layouts: Vec<_> = boxes
        .iter()
        .map(|box_state| {
            let swimlane = &swimlanes[&box_state.swimlane_index];
            EventModelingBoxLayout {
                index: box_state.index,
                frame_name: box_state.frame_name.clone(),
                frame_kind: box_state.frame_kind.clone(),
                model_entity_type: box_state.model_entity_type.clone(),
                entity_identifier: box_state.entity_identifier.clone(),
                text: box_state.text.clone(),
                x: box_state.x,
                y: swimlane.y + SWIMLANE_PADDING,
                width: box_state.width,
                height: box_state.height,
                fill: box_state.fill.clone(),
                stroke: box_state.stroke.clone(),
                swimlane_index: box_state.swimlane_index,
            }
        })
        .collect();

    let relation_stroke = theme.relation_stroke.clone();
    let relation_layouts: Vec<_> = relation_specs
        .iter()
        .copied()
        .map(|(source_idx, target_idx)| {
            let source = &box_layouts[source_idx];
            let target = &box_layouts[target_idx];
            let (x1, y1, x2, y2) = if enforce_non_overlap
                && source.swimlane_index == target.swimlane_index
                && source_idx != target_idx
            {
                let y = source.y + source.height.min(target.height) / 2.0;
                let (start, finish) = if source.x < target.x {
                    (source.x + source.width, target.x)
                } else {
                    (source.x, target.x + target.width)
                };
                (start, y, finish, y)
            } else {
                let x1 = source.x + (source.width * 2.0) / 3.0;
                let x2 = target.x + target.width / 3.0;
                let (y1, y2) = if source.y > target.y {
                    (source.y, target.y + target.height)
                } else {
                    (source.y + source.height, target.y)
                };
                (x1, y1, x2, y2)
            };
            EventModelingRelationLayout {
                source_frame: source.frame_name.clone(),
                target_frame: target.frame_name.clone(),
                x1,
                y1,
                x2,
                y2,
                stroke: relation_stroke.clone(),
                points: Vec::new(),
            }
        })
        .collect();

    let mut bounds = BoundsAcc::new();
    for swimlane in &swimlane_layouts {
        bounds.include_rect(swimlane.x, swimlane.y, swimlane.width, swimlane.height);
    }
    for box_layout in &box_layouts {
        bounds.include_rect(
            box_layout.x,
            box_layout.y,
            box_layout.width,
            box_layout.height,
        );
    }
    for relation in &relation_layouts {
        bounds.include_point(relation.x1, relation.y1);
        bounds.include_point(relation.x2, relation.y2);
    }

    let padded = bounds.finish(cfg.padding).unwrap_or(Bounds {
        min_x: 0.0,
        min_y: 0.0,
        max_x: 1.0,
        max_y: 1.0,
    });
    let total_width = (padded.max_x - padded.min_x).max(1.0);
    let total_height = (padded.max_y - padded.min_y).max(1.0);
    let viewbox_x = padded.min_x;
    let viewbox_y = padded.min_y;

    if let Some(max_width) = layout_options
        .fit_width_max_width
        .filter(|w| w.is_finite() && *w > 0.0)
        && total_width > max_width
        && boxes.len() >= 2
    {
        let vertical_layout = build_vertical_fit_width_layout(
            &boxes,
            &swimlanes,
            &relation_specs,
            &relation_stroke,
            heading_baseline,
            cfg.padding,
            cfg.use_max_width,
            max_width,
        );
        return Ok((
            vertical_layout,
            EventModelingPrepared {
                style,
                labels: prepared_labels,
                relation_endpoints: relation_specs,
                heading_rects: Vec::new(),
                vertical_fit_width: true,
            },
        ));
    }

    Ok((
        EventModelingDiagramLayout {
            bounds: Some(padded),
            total_width,
            total_height,
            viewbox_x,
            viewbox_y,
            padding: cfg.padding,
            use_max_width: cfg.use_max_width,
            swimlanes: swimlane_layouts,
            boxes: box_layouts,
            relations: relation_layouts,
        },
        EventModelingPrepared {
            style,
            labels: prepared_labels,
            relation_endpoints: relation_specs,
            heading_rects,
            vertical_fit_width: false,
        },
    ))
}

#[allow(clippy::too_many_arguments)]
fn build_vertical_fit_width_layout(
    boxes: &[BoxState],
    swimlanes: &BTreeMap<i64, SwimlaneState>,
    relation_specs: &[(usize, usize)],
    relation_stroke: &str,
    heading_baseline: f64,
    padding: f64,
    use_max_width: bool,
    max_width: f64,
) -> EventModelingDiagramLayout {
    const RAIL_GAP: f64 = 10.0;
    const CARD_MIN_WIDTH: f64 = 160.0;
    const CARD_GAP_Y: f64 = 24.0;
    const RAIL_OFFSET_X: f64 = 16.0;

    // Group skip-card relations (`|s - t| >= 2`) by target card so relations into the same
    // target share a vertical rail on the right while overlapping runs take distinct rails.
    let mut target_runs: BTreeMap<usize, (usize, usize)> = BTreeMap::new();
    for &(s, t) in relation_specs {
        if s == t || s.abs_diff(t) < 2 {
            continue;
        }
        let lo = s.min(t);
        let hi = s.max(t);
        target_runs
            .entry(t)
            .and_modify(|run| {
                run.0 = run.0.min(lo);
                run.1 = run.1.max(hi);
            })
            .or_insert((lo, hi));
    }
    let mut ordered_runs: Vec<(usize, (usize, usize))> = target_runs.into_iter().collect();
    ordered_runs.sort_by_key(|&(target, (from, _))| (from, target));
    let mut rail_of: HashMap<usize, usize> = HashMap::new();
    let mut rail_ends: Vec<usize> = Vec::new();
    for (target, (from, to)) in ordered_runs {
        let rail = match rail_ends.iter().position(|&end| end < from) {
            Some(existing) => {
                rail_ends[existing] = to;
                existing
            }
            None => {
                let idx = rail_ends.len();
                rail_ends.push(to);
                idx
            }
        };
        rail_of.insert(target, rail);
    }
    let rail_count = rail_ends.len();
    let gutter = if rail_count == 0 {
        0.0
    } else {
        RAIL_OFFSET_X + 10.0 + RAIL_GAP * (rail_count - 1) as f64
    };
    let room = (max_width - 2.0 * padding).max(CARD_MIN_WIDTH);
    let target_card_width = (room - gutter).max(CARD_MIN_WIDTH);
    let mut card_width = target_card_width;
    for box_state in boxes {
        let lane = &swimlanes[&box_state.swimlane_index];
        let heading_need = lane.heading_width + 48.0;
        let box_need = box_state.width + 2.0 * BOX_PADDING;
        card_width = card_width.max(heading_need).max(box_need);
    }

    let head_height = (heading_baseline + 12.0).max(40.0);
    let mut swimlane_layouts = Vec::with_capacity(boxes.len());
    let mut box_layouts = Vec::with_capacity(boxes.len());
    let mut y = 0.0;
    for (ordinal, box_state) in boxes.iter().enumerate() {
        let lane = &swimlanes[&box_state.swimlane_index];
        let card_height = head_height + box_state.height + SWIMLANE_PADDING;
        swimlane_layouts.push(EventModelingSwimlaneLayout {
            index: lane.index * 10_000 + ordinal as i64,
            label: lane.label.clone(),
            namespace: lane.namespace.clone(),
            x: 0.0,
            y,
            width: card_width,
            height: card_height,
        });
        let inner_width = (card_width - 2.0 * BOX_PADDING).max(box_state.width);
        box_layouts.push(EventModelingBoxLayout {
            index: box_state.index,
            frame_name: box_state.frame_name.clone(),
            frame_kind: box_state.frame_kind.clone(),
            model_entity_type: box_state.model_entity_type.clone(),
            entity_identifier: box_state.entity_identifier.clone(),
            text: box_state.text.clone(),
            x: BOX_PADDING,
            y: y + head_height,
            width: inner_width,
            height: box_state.height,
            fill: box_state.fill.clone(),
            stroke: box_state.stroke.clone(),
            swimlane_index: box_state.swimlane_index,
        });
        y += card_height + CARD_GAP_Y;
    }

    let mut relation_layouts = Vec::with_capacity(relation_specs.len());
    for &(source_idx, target_idx) in relation_specs {
        let source = &box_layouts[source_idx];
        let target = &box_layouts[target_idx];
        let (x1, y1, x2, y2, points) = if source_idx == target_idx {
            let x = source.x + source.width;
            let mid = source.y + source.height * 0.5;
            (x, mid, x, mid, Vec::new())
        } else if source_idx.abs_diff(target_idx) == 1 {
            let down = target.y > source.y;
            let sy = if down {
                source.y + source.height
            } else {
                source.y
            };
            let ty = if down {
                target.y
            } else {
                target.y + target.height
            };
            let lower_idx = if down { target_idx } else { source_idx };
            let lower_lane = &swimlanes[&boxes[lower_idx].swimlane_index];
            let clear_x = 30.0 + lower_lane.heading_width + 16.0;
            let cx = (source.x + source.width * 0.5)
                .max(clear_x)
                .min(source.x + source.width - 12.0);
            (cx, sy, cx, ty, vec![[cx, sy], [cx, ty]])
        } else {
            let rail = rail_of.get(&target_idx).copied().unwrap_or(0);
            let rail_x = card_width + RAIL_OFFSET_X + RAIL_GAP * rail as f64;
            let sx = source.x + source.width;
            let sy = source.y + source.height * 0.5 - 5.0;
            let tx = target.x + target.width;
            let ty = target.y + target.height * 0.5 + 5.0;
            (
                sx,
                sy,
                tx,
                ty,
                vec![[sx, sy], [rail_x, sy], [rail_x, ty], [tx, ty]],
            )
        };
        relation_layouts.push(EventModelingRelationLayout {
            source_frame: source.frame_name.clone(),
            target_frame: target.frame_name.clone(),
            x1,
            y1,
            x2,
            y2,
            stroke: relation_stroke.to_string(),
            points,
        });
    }

    let mut bounds = BoundsAcc::new();
    for swimlane in &swimlane_layouts {
        bounds.include_rect(swimlane.x, swimlane.y, swimlane.width, swimlane.height);
    }
    for box_layout in &box_layouts {
        bounds.include_rect(
            box_layout.x,
            box_layout.y,
            box_layout.width,
            box_layout.height,
        );
    }
    for relation in &relation_layouts {
        bounds.include_point(relation.x1, relation.y1);
        bounds.include_point(relation.x2, relation.y2);
        for &[px, py] in &relation.points {
            bounds.include_point(px, py);
        }
    }
    let padded = bounds.finish(padding).unwrap_or(Bounds {
        min_x: 0.0,
        min_y: 0.0,
        max_x: 1.0,
        max_y: 1.0,
    });
    let total_width = (padded.max_x - padded.min_x).max(1.0);
    let total_height = (padded.max_y - padded.min_y).max(1.0);
    let viewbox_x = padded.min_x;
    let viewbox_y = padded.min_y;
    EventModelingDiagramLayout {
        bounds: Some(padded),
        total_width,
        total_height,
        viewbox_x,
        viewbox_y,
        padding,
        use_max_width,
        swimlanes: swimlane_layouts,
        boxes: box_layouts,
        relations: relation_layouts,
    }
}

#[derive(Debug, Clone)]
struct SwimlaneState {
    index: i64,
    label: String,
    namespace: Option<String>,
    r: f64,
    y: f64,
    height: f64,
    max_height: f64,
    content_start_x: f64,
    heading_width: f64,
    heading_height: f64,
}

#[derive(Debug, Clone)]
struct BoxState {
    index: usize,
    frame_name: String,
    frame_kind: String,
    model_entity_type: String,
    entity_identifier: String,
    text: String,
    x: f64,
    width: f64,
    height: f64,
    fill: String,
    stroke: String,
    swimlane_index: i64,
    r: f64,
}

#[derive(Debug, Clone)]
struct VisualProps {
    fill: String,
    stroke: String,
}

#[derive(Debug, Clone, Copy)]
struct TextDimension {
    width: f64,
    height: f64,
}

fn resolve_swimlane_target<'a>(
    frame: &'a EventModelingFrame,
    swimlane_by_namespace: &mut HashMap<(usize, &'a str), i64>,
    max_in_bucket: &mut [i64; 3],
) -> (i64, Option<&'a str>, &'static str, &'static str) {
    let namespace = extract_namespace(&frame.entity_identifier);
    let (bucket, boundary_min, boundary_max, default_label, prefix) = match frame
        .model_entity_type
        .as_str()
    {
        "ui" | "pcr" | "processor" => (0, 0, 100, "UI/Automation", "UI/A: "),
        "rmo" | "readmodel" | "cmd" | "command" => (1, 100, 200, "Command/Read Model", "C/RM: "),
        // "evt", "event", and unrecognized types default to the Events bucket.
        _ => (2, 200, 300, "Events", "Stream: "),
    };
    let Some(namespace) = namespace else {
        return (boundary_min, None, default_label, prefix);
    };
    if let Some(&index) = swimlane_by_namespace.get(&(bucket, namespace)) {
        return (index, Some(namespace), default_label, prefix);
    }
    let next_index = max_in_bucket[bucket] + 1;
    if next_index < boundary_max {
        max_in_bucket[bucket] = next_index;
        swimlane_by_namespace.insert((bucket, namespace), next_index);
    }
    (next_index, Some(namespace), default_label, prefix)
}

fn extract_namespace(entity_identifier: &str) -> Option<&str> {
    let mut parts = entity_identifier.split('.');
    let namespace = parts.next()?;
    let name = parts.next()?;
    (parts.next().is_none() && !namespace.is_empty() && !name.is_empty()).then_some(namespace)
}

fn extract_name(entity_identifier: &str) -> &str {
    let mut parts = entity_identifier.split('.');
    let Some(first) = parts.next() else {
        return entity_identifier;
    };
    let Some(second) = parts.next() else {
        return entity_identifier;
    };
    if parts.next().is_none() {
        second
    } else {
        first
    }
}

fn calculate_x(
    swimlane: &SwimlaneState,
    previous_swimlane_index: Option<i64>,
    last_box: Option<&BoxState>,
) -> f64 {
    if previous_swimlane_index.is_none() {
        return swimlane.content_start_x;
    }
    if previous_swimlane_index == Some(swimlane.index) && swimlane.r > 0.0 {
        return swimlane.r + BOX_PADDING;
    }
    if let Some(last_box) = last_box {
        return (last_box.r - BOX_OVERLAP + BOX_PADDING).max(swimlane.content_start_x);
    }
    swimlane.content_start_x
}

fn recalculate_swimlane_y(swimlanes: &mut BTreeMap<i64, SwimlaneState>) {
    let mut next_y = 0.0;
    for swimlane in swimlanes.values_mut() {
        swimlane.y = next_y;
        next_y += swimlane.height + SWIMLANE_GAP;
    }
}

#[derive(Clone, Copy)]
enum FrameBody<'a> {
    Inline(&'a str),
    Reference(&'a str),
}

impl<'a> FrameBody<'a> {
    fn text(self) -> &'a str {
        match self {
            Self::Inline(text) | Self::Reference(text) => text,
        }
    }
}

fn resolve_frame_body<'a>(
    frame: &'a EventModelingFrame,
    data_entities: &HashMap<&str, &'a EventModelingDataEntity>,
) -> Option<FrameBody<'a>> {
    frame
        .data_reference
        .as_deref()
        .and_then(|reference| data_entities.get(reference))
        .map(|entity| FrameBody::Reference(&entity.data_block_value))
        .or_else(|| frame.data_inline_value.as_deref().map(FrameBody::Inline))
}

fn frame_text(frame: &EventModelingFrame, body: Option<FrameBody<'_>>) -> String {
    let mut text = extract_name(&frame.entity_identifier).to_string();
    if let Some(body) = body {
        text.push('\n');
        text.push_str(body.text());
    }
    text
}

fn eventmodeling_label_style() -> TextStyle {
    TextStyle {
        font_size: TEXT_FONT_SIZE,
        font_weight: Some("700".to_string()),
        ..Default::default()
    }
}

fn measure_eventmodeling_label_html(
    html: &str,
    measurer: &dyn TextMeasurer,
    style: &TextStyle,
) -> TextDimension {
    let sans_style = TextStyle {
        font_family: Some("sans-serif".to_string()),
        font_size: style.font_size,
        font_weight: style.font_weight.clone(),
        font_style: None,
    };
    let default_font_style = TextStyle {
        font_family: Some("\"trebuchet ms\", verdana, arial, sans-serif".to_string()),
        font_size: style.font_size,
        font_weight: style.font_weight.clone(),
        font_style: None,
    };
    let sans = measure_eventmodeling_label_html_with_style(
        html,
        measurer,
        &sans_style,
        HTML_LABEL_BBOX_LINE_HEIGHT,
    );
    let default_font = measure_eventmodeling_label_html_with_style(
        html,
        measurer,
        &default_font_style,
        HTML_LABEL_BBOX_LINE_HEIGHT,
    );

    if sans.height > default_font.height
        && sans.width > default_font.width
        && sans.line_height > default_font.line_height
    {
        sans.into_dimension()
    } else {
        default_font.into_dimension()
    }
}

#[derive(Debug, Clone, Copy)]
struct EventModelingHtmlTextDimension {
    width: f64,
    height: f64,
    line_height: f64,
}

impl EventModelingHtmlTextDimension {
    fn into_dimension(self) -> TextDimension {
        TextDimension {
            width: self.width,
            height: self.height,
        }
    }
}

fn measure_eventmodeling_label_html_with_style(
    html: &str,
    measurer: &dyn TextMeasurer,
    style: &TextStyle,
    min_line_height: f64,
) -> EventModelingHtmlTextDimension {
    let mut width: f64 = 0.0;
    let mut height: f64 = 0.0;
    let mut line_height: f64 = 0.0;
    for line in split_mermaid_common_br_lines(html) {
        let line = line.replace(['\r', '\n'], " ");
        width = width.max(
            measurer
                .measure_svg_simple_text_bbox_width_px(&line, style)
                .round(),
        );
        let current_height = measurer
            .measure_svg_simple_text_bbox_height_px(&line, style)
            .round()
            .max(min_line_height);
        height += current_height;
        line_height = line_height.max(current_height);
    }
    EventModelingHtmlTextDimension {
        width,
        height,
        line_height,
    }
}

impl EventModelingPreparedHtmlLabel {
    fn prepare(
        frame: &EventModelingFrame,
        body: Option<FrameBody<'_>>,
        label_config: &merman_model::MermaidConfig,
        fragment_config: &merman_model::MermaidConfig,
        native: Option<&EventModelingNativeStyle>,
        measurer: &dyn TextMeasurer,
        work_meter: &Arc<OperationWorkMeter>,
    ) -> Result<Self> {
        // Include the vector owner slot, consistently with Block's prepared-label accounting.
        const OWNER_SLOT_BYTES: usize = 192;
        let owner_bytes = std::mem::size_of::<Self>().saturating_add(OWNER_SLOT_BYTES);
        work_meter.preflight_prepared_text_retained_bytes(owner_bytes)?;
        let parse_work = std::cell::Cell::new(0);
        let max = work_meter
            .remaining_prepared_text_retained_bytes()
            .map_or(usize::MAX, |remaining| {
                remaining.saturating_sub(owner_bytes)
            });
        let sink = HtmlSanitizeSink::new(
            max,
            work_meter,
            &parse_work,
            merman_model::OperationPhase::Layout,
        );
        // Author sanitization is transient and may shrink during wrapLabel whitespace folding.
        // Its parser/storage work is metered separately from final retained XHTML bytes.
        let author_sink = HtmlSanitizeSink::new(
            usize::MAX,
            work_meter,
            &parse_work,
            merman_model::OperationPhase::Layout,
        );
        let sanitize_author = |raw: &str| {
            eventmodeling_sanitize_result(
                merman_markup::sanitize::sanitize_text_with_sink(raw, label_config, &author_sink),
                owner_bytes,
                work_meter,
            )
        };
        let baseline = eventmodeling_label_style();
        let (title_style, code_style) =
            native.map_or((&baseline, &baseline), |style| (&style.label, &style.code));
        let wrap = |text: &str, style: &TextStyle| {
            wrap_label_like_mermaid_lines_with_checkpoint(
                text,
                measurer,
                style,
                TEXT_MAX_WIDTH,
                || Ok(work_meter.checkpoint(merman_model::OperationPhase::Layout)?),
            )
            .map(|lines| lines.join("<br/>"))
        };
        let title = wrap(
            &sanitize_author(extract_name(&frame.entity_identifier))?,
            title_style,
        )?;
        let native_measure = |text: &str, style: &TextStyle| {
            measure_eventmodeling_label_html_with_style(
                text,
                measurer,
                style,
                style.font_size * 1.2,
            )
            .into_dimension()
        };
        let mut native_dimension = native.map(|_| native_measure(&title, title_style));
        let mut html = format!("<b>{title}</b>");
        if let Some(body) = body {
            let data = sanitize_author(&normalize_eventmodeling_data(body.text()))?;
            let wrapped_data = wrap(&data, code_style)?;
            if let Some(dimension) = native_dimension.as_mut() {
                let code = native_measure(&wrapped_data, code_style);
                dimension.width = dimension.width.max(code.width);
                dimension.height += code.height + title_style.font_size * 1.2;
            }
            html.push_str(
                r#"<br/><br/><code style="text-align: left; display: block;max-width:430px">"#,
            );
            html.push_str(&wrapped_data.replace(' ', "&nbsp;"));
            if matches!(body, FrameBody::Reference(_)) {
                html.push_str("<br/>");
                if let Some(dimension) = native_dimension.as_mut() {
                    dimension.height += code_style.font_size * 1.2;
                }
            }
            html.push_str("</code>");
        }
        // Pinned calculateTextDimensions probes generated HTML source with SVG text APIs.
        // Preserve entity spellings here; XHTML serialization is a separate terminal projection.
        let mut dimension = native_dimension.unwrap_or_else(|| {
            let mut dimension = measure_eventmodeling_label_html(&html, measurer, &baseline);
            if body.is_some() {
                dimension.width /= 3.0;
            }
            dimension
        });
        dimension.width = dimension.width.min(TEXT_MAX_WIDTH);
        // Keep entity-authored angle brackets encoded until this HTML parse consumes them.
        // Only this sanitized, XML-serialized terminal may be written beneath the XHTML span.
        let xhtml = eventmodeling_sanitize_result(
            merman_markup::sanitize::sanitize_xhtml_with_sink(&html, fragment_config, &sink),
            owner_bytes,
            work_meter,
        )?;
        let work_control = OperationLayoutWorkControl::new(Arc::clone(work_meter));
        let reservation = work_control
            .reserve_prepared_text_retained_bytes(owner_bytes.saturating_add(xhtml.capacity()))?;
        Ok(Self {
            xhtml,
            dimension,
            _retained_reservation: reservation,
        })
    }
}

fn eventmodeling_sanitize_result(
    result: std::result::Result<String, merman_markup::sanitize::SanitizeFailure<HtmlOutputError>>,
    owner_bytes: usize,
    work_meter: &OperationWorkMeter,
) -> Result<String> {
    use merman_markup::sanitize::SanitizeFailure;

    match result {
        Ok(text) => Ok(text),
        Err(SanitizeFailure::Output(HtmlOutputError::Operation(error))) => Err(error.into()),
        Err(SanitizeFailure::Output(HtmlOutputError::Limit { attempted })) => {
            work_meter
                .preflight_prepared_text_retained_bytes(owner_bytes.saturating_add(attempted))?;
            Ok(String::new())
        }
        // Preserve the sanitizer's fail-closed behavior for malformed input/allocation.
        Err(_) => Ok(String::new()),
    }
}

fn normalize_eventmodeling_data(raw: &str) -> String {
    let trimmed = raw.trim();
    let without_outer_braces = trimmed
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .unwrap_or(trimmed);
    without_outer_braces.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_render_core::{resources::RenderResourcePolicy, text::DeterministicTextMeasurer};

    fn frame(name: &str, entity_type: &str) -> EventModelingFrame {
        EventModelingFrame {
            name: name.into(),
            frame_kind: "tf".into(),
            model_entity_type: entity_type.into(),
            entity_identifier: name.into(),
            source_frames: Vec::new(),
            data_inline_value: None,
            data_reference: None,
        }
    }

    fn prepare(
        model: &EventModelingDiagramModel,
    ) -> (EventModelingDiagramLayout, EventModelingPrepared) {
        let meter = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input(),
        ));
        prepare_eventmodeling_diagram(
            model,
            &PresentationConfig::default(),
            None,
            &DeterministicTextMeasurer::default(),
            &meter,
        )
        .unwrap()
    }

    #[test]
    fn eventmodeling_implicit_sources_follow_lane_runs_and_reset_frames() {
        let mut frames = vec![frame("initial", "ui"), frame("reset", "ui")];
        frames[1].frame_kind = "resetframe".into();
        frames.extend((0..2_000).map(|index| frame(&format!("event{index}"), "evt")));
        frames.push(frame("explicit", "evt"));
        frames.last_mut().unwrap().source_frames = vec!["initial".into()];
        frames.push(frame("return", "ui"));
        frames.push(frame("same_lane", "ui"));
        let (layout, _) = prepare(&EventModelingDiagramModel {
            frames,
            ..Default::default()
        });

        let relations = layout
            .relations
            .iter()
            .map(|relation| {
                (
                    relation.source_frame.as_str(),
                    relation.target_frame.as_str(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(relations.len(), 2_003);
        for (index, relation) in relations[..2_000].iter().enumerate() {
            assert_eq!(*relation, ("reset", format!("event{index}").as_str()));
        }
        assert_eq!(
            relations[2_000..],
            [
                ("initial", "explicit"),
                ("explicit", "return"),
                ("explicit", "same_lane"),
            ]
        );
    }

    #[test]
    fn final_lane_heights_position_boxes_and_cross_category_relations() {
        let mut frames = vec![
            frame("first", "evt"),
            frame("screen", "ui"),
            frame("command", "cmd"),
            frame("details", "ui"),
        ];
        for frame in &mut frames {
            frame.entity_identifier = format!("Retail.{}", frame.name);
        }
        frames[3].entity_identifier = format!("Retail.{}", "wrapped label ".repeat(50).trim_end());
        frames[3].source_frames = vec!["first".into()];
        let (layout, _) = prepare(&EventModelingDiagramModel {
            frames,
            ..Default::default()
        });

        let [screen, command, event] = layout.swimlanes.as_slice() else {
            panic!("expected one Retail lane per category");
        };
        assert_eq!([screen.index, command.index, event.index], [1, 101, 201]);
        assert!(screen.height > command.height);
        assert_eq!(command.y, screen.y + screen.height + SWIMLANE_GAP);
        assert_eq!(event.y, command.y + command.height + SWIMLANE_GAP);
        let [first, _, _, details] = layout.boxes.as_slice() else {
            panic!("expected one box per frame");
        };
        assert_eq!(first.y, event.y + SWIMLANE_PADDING);
        assert_eq!(details.y, screen.y + SWIMLANE_PADDING);
        let relation = layout.relations.last().unwrap();
        assert_eq!(
            (
                relation.source_frame.as_str(),
                relation.target_frame.as_str()
            ),
            ("first", "details")
        );
        assert_eq!(
            (relation.y1, relation.y2),
            (first.y, details.y + details.height)
        );
    }

    #[test]
    fn eventmodeling_resolved_body_uses_first_definition_and_overrides_inline_data() {
        let mut resolved = frame("resolved", "evt");
        resolved.data_reference = Some("Payload".into());
        resolved.data_inline_value = Some("{ inline }".into());
        let mut unresolved = frame("unresolved", "evt");
        unresolved.data_reference = Some("Missing".into());
        unresolved.data_inline_value = resolved.data_inline_value.clone();
        let (layout, prepared) = prepare(&EventModelingDiagramModel {
            frames: vec![resolved, unresolved],
            data_entities: ["{\nfirst\n}", "{\nsecond\n}"]
                .into_iter()
                .map(|value| EventModelingDataEntity {
                    name: "Payload".into(),
                    data_block_value: value.into(),
                })
                .collect(),
            ..Default::default()
        });

        assert_eq!(layout.boxes[0].text, "resolved\n{\nfirst\n}");
        assert_eq!(layout.boxes[1].text, "unresolved\n{ inline }");
        for (index, text, trailing_break) in [(0, "first", true), (1, "inline", false)] {
            let xhtml = format!("<span>{}</span>", prepared.labels.box_xhtml(index).unwrap());
            let document = roxmltree::Document::parse(&xhtml).unwrap();
            let code = document
                .descendants()
                .find(|node| node.has_tag_name("code"))
                .unwrap();
            assert_eq!(code.text(), Some(text));
            assert_eq!(
                code.last_child().unwrap().has_tag_name("br"),
                trailing_break
            );
        }
    }

    #[test]
    fn shoal_options_measure_headings_prevent_same_lane_overlap_and_support_vertical_fit_width() {
        let mut f0 = frame("f0", "ui");
        f0.entity_identifier = "客户端入口.提交订单".into();
        let mut f1 = frame("f1", "cmd");
        f1.entity_identifier = "订单服务.创建订单".into();
        let mut f2 = frame("f2", "ui");
        f2.entity_identifier = "客户端入口.确认页".into();
        f2.source_frames = vec!["f0".into(), "f1".into()];
        let model = EventModelingDiagramModel {
            frames: vec![f0, f1, f2],
            ..Default::default()
        };
        let config = PresentationConfig::default();
        let measurer = DeterministicTextMeasurer::default();
        let meter = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input(),
        ));

        // 1. Horizontal Shoal mode: measured CJK heading rects + non-overlapping same-lane boxes.
        let (horiz, prep_h) = prepare_eventmodeling_diagram_with_options(
            &model,
            &config,
            None,
            &measurer,
            &meter,
            EventModelingLayoutOptions {
                prevent_same_lane_overlap: true,
                fit_width_max_width: None,
            },
        )
        .unwrap();
        assert!(!prep_h.is_vertical_fit_width());
        assert_eq!(prep_h.heading_rects().len(), horiz.swimlanes.len());
        assert!(prep_h.heading_rects().iter().all(Option::is_some));
        assert!(
            horiz.boxes[2].x >= horiz.boxes[0].x + horiz.boxes[0].width + BOX_PADDING - 1e-6,
            "same-lane boxes must not overlap under Shoal: {:?} vs {:?}",
            horiz.boxes[0],
            horiz.boxes[2]
        );

        // 2. Narrow FitWidth mode: vertical card-and-rail layout with orthogonal right rail for skip edge f0 -> f2.
        let (vert, prep_v) = prepare_eventmodeling_diagram_with_options(
            &model,
            &config,
            None,
            &measurer,
            &meter,
            EventModelingLayoutOptions {
                prevent_same_lane_overlap: true,
                fit_width_max_width: Some(360.0),
            },
        )
        .unwrap();
        assert!(prep_v.is_vertical_fit_width());
        assert!(vert.total_width < horiz.total_width);
        assert!(vert.boxes[1].y > vert.boxes[0].y + vert.boxes[0].height);
        assert!(vert.boxes[2].y > vert.boxes[1].y + vert.boxes[1].height);
        let skip_rel = vert
            .relations
            .iter()
            .find(|r| r.source_frame == "f0" && r.target_frame == "f2")
            .expect("skip relation f0 -> f2");
        assert_eq!(
            skip_rel.points.len(),
            4,
            "skip relation should use a 4-point right-side rail"
        );
        assert!(skip_rel.points[1][0] > vert.boxes[0].x + vert.boxes[0].width);
    }
}

fn entity_visual_props(
    theme: &EventModelingCssBinding,
    native: Option<&EventModelingNativeStyle>,
    entity_type: &str,
) -> VisualProps {
    if let Some(native) = native {
        let (fill, stroke) = native.box_paint(entity_type);
        return VisualProps {
            fill: fill.to_string(),
            stroke: stroke.to_string(),
        };
    }
    match entity_type {
        "ui" => VisualProps {
            fill: theme.ui_fill.clone(),
            stroke: theme.ui_stroke.clone(),
        },
        "pcr" | "processor" => VisualProps {
            fill: theme.processor_fill.clone(),
            stroke: theme.processor_stroke.clone(),
        },
        "rmo" | "readmodel" => VisualProps {
            fill: theme.read_model_fill.clone(),
            stroke: theme.read_model_stroke.clone(),
        },
        "cmd" | "command" => VisualProps {
            fill: theme.command_fill.clone(),
            stroke: theme.command_stroke.clone(),
        },
        "evt" | "event" => VisualProps {
            fill: theme.event_fill.clone(),
            stroke: theme.event_stroke.clone(),
        },
        _ => VisualProps {
            fill: "red".to_string(),
            stroke: "black".to_string(),
        },
    }
}

#[derive(Debug, Clone, Copy)]
struct BoundsAcc {
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
    has_value: bool,
}

impl BoundsAcc {
    fn new() -> Self {
        Self {
            min_x: 0.0,
            min_y: 0.0,
            max_x: 0.0,
            max_y: 0.0,
            has_value: false,
        }
    }

    fn include_point(&mut self, x: f64, y: f64) {
        if !self.has_value {
            self.min_x = x;
            self.max_x = x;
            self.min_y = y;
            self.max_y = y;
            self.has_value = true;
            return;
        }
        self.min_x = self.min_x.min(x);
        self.max_x = self.max_x.max(x);
        self.min_y = self.min_y.min(y);
        self.max_y = self.max_y.max(y);
    }

    fn include_rect(&mut self, x: f64, y: f64, width: f64, height: f64) {
        self.include_point(x, y);
        self.include_point(x + width, y + height);
    }

    fn finish(self, padding: f64) -> Option<Bounds> {
        self.has_value.then_some(Bounds {
            min_x: self.min_x - padding,
            min_y: self.min_y - padding,
            max_x: self.max_x + padding,
            max_y: self.max_y + padding,
        })
    }
}
