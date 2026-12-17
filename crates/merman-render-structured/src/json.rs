//! Deterministic layered box-and-edge layout, parity SVG, and `PaintScene` projection
//! for the single logical `json` diagram family (`json`, `json-beta`, `yaml`, `yaml-beta`).

use merman_markup::style::is_safe_paint_declaration;
use merman_model::OperationPhase;
use merman_model::families::json::{
    DEFAULT_JSON_DIRECTION, JsonDiagramModel, JsonValue, assign_ast_id, child_index_path,
    child_key_path,
};
use merman_model::presentation::PresentationConfig;
use merman_render_core::{
    Error, Result,
    number_format::canonical_number as fmt,
    resources::OperationWorkMeter,
    root_svg::{
        DiagramBounds, RootChrome, RootViewportContext, RootViewportSpec, RootedSvg,
        SvgRootStyleViewBoxOrder,
    },
    svg_css::SvgId,
    svg_output::{BoundedSvgOutput, SvgOutput},
    text::{TextMeasurer, TextStyle},
    xml::{escape_attr_into, escape_xml},
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

const FONT_FAMILY: &str = "trebuchet ms, verdana, arial, sans-serif";
const FONT_SIZE: f64 = 12.5;
const HEADER_FONT_SIZE: f64 = 12.5;
const LINE_HEIGHT: f64 = 16.5;
const ROW_PAD_Y: f64 = 6.0;
const HEADER_HEIGHT: f64 = 26.0;
const BOX_PAD_X: f64 = 11.0;
const KEY_VAL_GAP: f64 = 12.0;
const SWATCH_SIZE: f64 = 10.0;
const SWATCH_GAP: f64 = 5.0;
const MIN_BOX_WIDTH: f64 = 64.0;
const BOX_RADIUS: f64 = 6.0;
const RANK_GAP_H: f64 = 48.0;
const NODE_GAP_H: f64 = 16.0;
const RANK_GAP_V: f64 = 42.0;
const NODE_GAP_V: f64 = 20.0;
const CANVAS_PADDING: f64 = 16.0;
const DEFAULT_MAX_VALUE_WIDTH: f64 = 300.0;
const ARROW_LEN: f64 = 7.0;
const ARROW_HALF_W: f64 = 3.5;

/// Semantic kind of a displayed row inside a JSON/YAML card box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum JsonRowKind {
    Null,
    Bool,
    Number,
    String,
    ContainerRef,
    Collapsed,
}

/// Laid-out single row inside a [`JsonBoxLayout`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JsonRowLayout {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    pub lines: Vec<String>,
    pub kind: JsonRowKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swatch: Option<String>,
    pub y_offset: f64,
    pub height: f64,
    pub key_width: f64,
}

/// Laid-out rounded card box representing a JSON/YAML object, array, or root scalar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JsonBoxLayout {
    pub id: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
    pub rows: Vec<JsonRowLayout>,
    pub collapsed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke_width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_color: Option<String>,
}

/// Laid-out cubic Bezier edge connecting a parent box/row to a child box.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JsonEdgeLayout {
    pub from_box: usize,
    pub to_box: usize,
    pub from_row: Option<usize>,
    pub start: [f64; 2],
    pub ctrl1: [f64; 2],
    pub ctrl2: [f64; 2],
    pub end: [f64; 2],
}

/// Complete deterministic layout for a `json` diagram.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JsonDiagramLayout {
    pub width: f64,
    pub height: f64,
    pub direction: String,
    pub use_max_width: bool,
    pub boxes: Vec<JsonBoxLayout>,
    pub edges: Vec<JsonEdgeLayout>,
    pub palette: JsonPalette,
}

/// Resolved palette colors shared identically between parity SVG and `PaintScene`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JsonPalette {
    pub box_fill: String,
    pub header_fill: String,
    pub box_stroke: String,
    pub divider: String,
    pub key_color: String,
    pub text_color: String,
    pub string_color: String,
    pub number_color: String,
    pub bool_color: String,
    pub null_color: String,
    pub badge_color: String,
    pub edge_color: String,
}

impl JsonPalette {
    fn from_config(config: &PresentationConfig) -> Self {
        let dark = config.get_bool("darkMode").unwrap_or(false)
            || matches!(config.get_str("theme"), Some("dark"));
        let tv = |k: &str| {
            config
                .get_str(&format!("themeVariables.{k}"))
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.len() <= 64)
                .map(str::to_owned)
        };
        if dark {
            Self {
                box_fill: tv("mainBkg").unwrap_or_else(|| "#1f2430".to_owned()),
                header_fill: tv("clusterBkg").unwrap_or_else(|| "#2a3140".to_owned()),
                box_stroke: tv("nodeBorder").unwrap_or_else(|| "#64748b".to_owned()),
                divider: "#334155".to_owned(),
                key_color: "#93c5fd".to_owned(),
                text_color: tv("textColor").unwrap_or_else(|| "#e2e8f0".to_owned()),
                string_color: "#86efac".to_owned(),
                number_color: "#fcd34d".to_owned(),
                bool_color: "#c4b5fd".to_owned(),
                null_color: "#94a3b8".to_owned(),
                badge_color: "#94a3b8".to_owned(),
                edge_color: tv("lineColor").unwrap_or_else(|| "#94a3b8".to_owned()),
            }
        } else {
            Self {
                box_fill: tv("mainBkg").unwrap_or_else(|| "#ffffff".to_owned()),
                header_fill: tv("clusterBkg").unwrap_or_else(|| "#f1f5f9".to_owned()),
                box_stroke: tv("nodeBorder").unwrap_or_else(|| "#94a3b8".to_owned()),
                divider: "#e2e8f0".to_owned(),
                key_color: "#1e3a8a".to_owned(),
                text_color: tv("textColor").unwrap_or_else(|| "#0f172a".to_owned()),
                string_color: "#166534".to_owned(),
                number_color: "#9a3412".to_owned(),
                bool_color: "#6b21a8".to_owned(),
                null_color: "#64748b".to_owned(),
                badge_color: "#475569".to_owned(),
                edge_color: tv("lineColor").unwrap_or_else(|| "#64748b".to_owned()),
            }
        }
    }

    fn row_value_color(&self, kind: JsonRowKind) -> &str {
        match kind {
            JsonRowKind::String => &self.string_color,
            JsonRowKind::Number => &self.number_color,
            JsonRowKind::Bool => &self.bool_color,
            JsonRowKind::Null => &self.null_color,
            JsonRowKind::ContainerRef | JsonRowKind::Collapsed => &self.badge_color,
        }
    }
}

fn body_text_style() -> TextStyle {
    TextStyle {
        font_family: Some(FONT_FAMILY.to_owned()),
        font_size: FONT_SIZE,
        font_weight: None,
        font_style: None,
    }
}

fn header_text_style() -> TextStyle {
    TextStyle {
        font_family: Some(FONT_FAMILY.to_owned()),
        font_size: HEADER_FONT_SIZE,
        font_weight: Some("600".to_owned()),
        font_style: None,
    }
}

#[derive(Default, Clone)]
struct StyleOverrides {
    fill: Option<String>,
    stroke: Option<String>,
    stroke_width: Option<f64>,
    text_color: Option<String>,
}

fn resolve_style_overrides(model: &JsonDiagramModel) -> HashMap<String, StyleOverrides> {
    let mut class_map: HashMap<&str, &[String]> = HashMap::new();
    for def in &model.class_defs {
        class_map.insert(def.name.as_str(), def.styles.as_slice());
    }
    let mut out = HashMap::new();
    for styled in &model.styled {
        let mut ov = StyleOverrides::default();
        for cls in &styled.classes {
            if let Some(decls) = class_map.get(cls.as_str()) {
                apply_safe_decls(&mut ov, decls);
            }
        }
        apply_safe_decls(&mut ov, &styled.styles);
        out.insert(styled.ast.clone(), ov);
    }
    out
}

fn apply_safe_decls(ov: &mut StyleOverrides, decls: &[String]) {
    for decl in decls {
        let trimmed = decl.trim();
        if !is_safe_paint_declaration(trimmed) {
            continue;
        }
        let Some((prop, val)) = trimmed.split_once(':') else {
            continue;
        };
        let prop = prop.trim();
        let val = val.trim().trim_end_matches(';').trim();
        if val.is_empty() {
            continue;
        }
        match prop {
            "fill" => ov.fill = Some(val.to_owned()),
            "stroke" => ov.stroke = Some(val.to_owned()),
            "color" => ov.text_color = Some(val.to_owned()),
            "stroke-width" => {
                if let Ok(w) = val.trim_end_matches("px").trim().parse::<f64>()
                    && w.is_finite()
                    && (0.0..=16.0).contains(&w)
                {
                    ov.stroke_width = Some(w);
                }
            }
            _ => {}
        }
    }
}

fn is_hex_color(value: &str) -> bool {
    let Some(hex) = value.strip_prefix('#') else {
        return false;
    };
    matches!(hex.len(), 3 | 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

fn truncate_to_width(
    text: &str,
    max_width: f64,
    measurer: &dyn TextMeasurer,
    style: &TextStyle,
) -> String {
    if measurer.measure(text, style).width <= max_width {
        return text.to_owned();
    }
    let ellipsis = "...";
    let mut out = String::new();
    for ch in text.chars() {
        let candidate = format!("{out}{ch}{ellipsis}");
        if measurer.measure(&candidate, style).width > max_width {
            break;
        }
        out.push(ch);
    }
    format!("{out}{ellipsis}")
}

fn format_json_string_display(value: &str, multiline: bool) -> Vec<String> {
    if multiline {
        let trimmed = value.strip_suffix('\n').unwrap_or(value);
        if trimmed.is_empty() {
            vec!["\"\"".to_owned()]
        } else {
            trimmed.split('\n').map(str::to_owned).collect()
        }
    } else {
        let mut out = String::with_capacity(value.len());
        for ch in value.chars() {
            match ch {
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                _ => out.push(ch),
            }
        }
        vec![out]
    }
}

fn container_summary(value: &JsonValue) -> String {
    match value {
        JsonValue::Object { members } => {
            if members.len() == 1 {
                "{1 key}".to_owned()
            } else {
                format!("{{{} keys}}", members.len())
            }
        }
        JsonValue::Array { items } => {
            if items.len() == 1 {
                "[1 item]".to_owned()
            } else {
                format!("[{} items]", items.len())
            }
        }
        _ => String::new(),
    }
}

fn is_container(value: &JsonValue) -> bool {
    matches!(value, JsonValue::Object { .. } | JsonValue::Array { .. })
}

/// Computes deterministic layout geometry for a [`JsonDiagramModel`].
pub fn prepare_json_diagram(
    model: &JsonDiagramModel,
    config: &PresentationConfig,
    diagram_title: Option<&str>,
    work_meter: &OperationWorkMeter,
    measurer: &dyn TextMeasurer,
) -> Result<JsonDiagramLayout> {
    work_meter.checkpoint(OperationPhase::Layout)?;
    let max_value_width = config
        .get_path(&["json", "maxValueWidth"])
        .and_then(|v| v.as_f64())
        .filter(|v| v.is_finite() && *v >= 40.0)
        .unwrap_or(DEFAULT_MAX_VALUE_WIDTH);
    let collapse_depth = config
        .get_path(&["json", "collapseDepth"])
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_i64().filter(|n| *n >= 0).map(|n| n as u64))
        })
        .map(|v| usize::try_from(v).unwrap_or(usize::MAX));
    let use_max_width = config.get_bool("json.useMaxWidth").unwrap_or(true);
    let direction = match model.direction.as_str() {
        "LR" | "RL" | "TB" | "TD" | "BT" => model.direction.clone(),
        _ => DEFAULT_JSON_DIRECTION.to_owned(),
    };
    let palette = JsonPalette::from_config(config);
    let styles = resolve_style_overrides(model);
    let folded: HashSet<&str> = model.folded.iter().map(String::as_str).collect();
    let expanded: HashSet<&str> = model.expanded.iter().map(String::as_str).collect();
    let body_style = body_text_style();
    let header_style = header_text_style();

    let mut boxes: Vec<JsonBoxLayout> = Vec::new();
    let mut children: Vec<Vec<(usize, Option<usize>)>> = Vec::new();

    if let Some(root) = &model.root {
        let root_header = model
            .title
            .as_deref()
            .or(diagram_title)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        struct WorkItem<'a> {
            value: &'a JsonValue,
            path: String,
            ast: String,
            header: Option<String>,
            depth: usize,
            force_expanded: bool,
            parent: Option<(usize, Option<usize>)>,
        }
        let mut seen = HashMap::new();
        let root_ast = assign_ast_id(&mut seen, "$");
        let mut queue = std::collections::VecDeque::new();
        queue.push_back(WorkItem {
            value: root,
            path: "$".to_owned(),
            ast: root_ast,
            header: root_header,
            depth: 0,
            force_expanded: false,
            parent: None,
        });

        while let Some(item) = queue.pop_front() {
            work_meter.charge_work(1, OperationPhase::Layout)?;
            let is_explicit_expanded = expanded.contains(item.ast.as_str()) || item.force_expanded;
            let is_explicit_folded = folded.contains(item.ast.as_str());
            let depth_collapsed =
                collapse_depth.is_some_and(|limit| item.depth >= limit) && !is_explicit_expanded;
            let collapsed = is_container(item.value) && (is_explicit_folded || depth_collapsed);

            let box_idx = boxes.len();
            children.push(Vec::new());
            if let Some((parent_idx, from_row)) = item.parent {
                children[parent_idx].push((box_idx, from_row));
            }

            let mut rows = Vec::new();
            let mut badge = None;
            let mut header = item.header;

            if collapsed {
                let summary = container_summary(item.value);
                if header.is_none() {
                    header = Some(match item.value {
                        JsonValue::Object { .. } => "object".to_owned(),
                        JsonValue::Array { .. } => "array".to_owned(),
                        _ => String::new(),
                    });
                }
                badge = Some(summary);
            } else {
                match item.value {
                    JsonValue::Object { members } => {
                        if members.is_empty() {
                            rows.push(JsonRowLayout {
                                key: None,
                                lines: vec!["{}".to_owned()],
                                kind: JsonRowKind::Null,
                                swatch: None,
                                y_offset: 0.0,
                                height: 0.0,
                                key_width: 0.0,
                            });
                        } else {
                            if header.is_some() {
                                badge = Some(format!("{{{}}}", members.len()));
                            }
                            for member in members {
                                work_meter.charge_work(1, OperationPhase::Layout)?;
                                let c_path = child_key_path(&item.path, &member.key);
                                let c_ast = assign_ast_id(&mut seen, &c_path);
                                let row_idx = rows.len();
                                if is_container(&member.value) {
                                    let child_exp =
                                        expanded.contains(c_ast.as_str()) || is_explicit_expanded;
                                    let child_fold = folded.contains(c_ast.as_str());
                                    let child_collapsed = child_fold
                                        || (collapse_depth
                                            .is_some_and(|limit| item.depth + 1 >= limit)
                                            && !child_exp);
                                    let summary = container_summary(&member.value);
                                    rows.push(JsonRowLayout {
                                        key: Some(member.key.clone()),
                                        lines: vec![summary],
                                        kind: if child_collapsed {
                                            JsonRowKind::Collapsed
                                        } else {
                                            JsonRowKind::ContainerRef
                                        },
                                        swatch: None,
                                        y_offset: 0.0,
                                        height: 0.0,
                                        key_width: 0.0,
                                    });
                                    if !child_collapsed {
                                        queue.push_back(WorkItem {
                                            value: &member.value,
                                            path: c_path,
                                            ast: c_ast,
                                            header: Some(member.key.clone()),
                                            depth: item.depth + 1,
                                            force_expanded: child_exp,
                                            parent: Some((box_idx, Some(row_idx))),
                                        });
                                    }
                                } else {
                                    rows.push(build_scalar_row(
                                        Some(member.key.clone()),
                                        &member.value,
                                        max_value_width,
                                        measurer,
                                        &body_style,
                                    ));
                                }
                            }
                        }
                    }
                    JsonValue::Array { items } => {
                        badge = Some(format!("[{}]", items.len()));
                        if header.is_none() {
                            header = Some("array".to_owned());
                        }
                        if items.is_empty() {
                            rows.push(JsonRowLayout {
                                key: None,
                                lines: vec!["[]".to_owned()],
                                kind: JsonRowKind::Null,
                                swatch: None,
                                y_offset: 0.0,
                                height: 0.0,
                                key_width: 0.0,
                            });
                        } else {
                            for (idx, elem) in items.iter().enumerate() {
                                work_meter.charge_work(1, OperationPhase::Layout)?;
                                let c_path = child_index_path(&item.path, idx);
                                let c_ast = assign_ast_id(&mut seen, &c_path);
                                let row_idx = rows.len();
                                let label_key = format!("[{idx}]");
                                if is_container(elem) {
                                    let child_exp =
                                        expanded.contains(c_ast.as_str()) || is_explicit_expanded;
                                    let child_fold = folded.contains(c_ast.as_str());
                                    let child_collapsed = child_fold
                                        || (collapse_depth
                                            .is_some_and(|limit| item.depth + 1 >= limit)
                                            && !child_exp);
                                    rows.push(JsonRowLayout {
                                        key: Some(label_key.clone()),
                                        lines: vec![container_summary(elem)],
                                        kind: if child_collapsed {
                                            JsonRowKind::Collapsed
                                        } else {
                                            JsonRowKind::ContainerRef
                                        },
                                        swatch: None,
                                        y_offset: 0.0,
                                        height: 0.0,
                                        key_width: 0.0,
                                    });
                                    if !child_collapsed {
                                        queue.push_back(WorkItem {
                                            value: elem,
                                            path: c_path,
                                            ast: c_ast,
                                            header: Some(label_key),
                                            depth: item.depth + 1,
                                            force_expanded: child_exp,
                                            parent: Some((box_idx, Some(row_idx))),
                                        });
                                    }
                                } else {
                                    rows.push(build_scalar_row(
                                        Some(label_key),
                                        elem,
                                        max_value_width,
                                        measurer,
                                        &body_style,
                                    ));
                                }
                            }
                        }
                    }
                    scalar => {
                        rows.push(build_scalar_row(
                            None,
                            scalar,
                            max_value_width,
                            measurer,
                            &body_style,
                        ));
                    }
                }
            }

            let mut max_key_w = 0.0f64;
            let mut max_val_w = 0.0f64;
            for row in &mut rows {
                if let Some(key) = &row.key {
                    let kw = measurer.measure(key, &body_style).width;
                    row.key_width = kw;
                    max_key_w = max_key_w.max(kw);
                }
                let extra = if row.swatch.is_some() {
                    SWATCH_SIZE + SWATCH_GAP
                } else {
                    0.0
                };
                for line in &row.lines {
                    let vw = measurer.measure(line, &body_style).width + extra;
                    max_val_w = max_val_w.max(vw);
                }
            }
            for row in &mut rows {
                if row.key.is_some() {
                    row.key_width = max_key_w;
                }
            }
            let content_w = if max_key_w > 0.0 {
                max_key_w + KEY_VAL_GAP + max_val_w
            } else {
                max_val_w
            };
            let has_header = header.is_some() || badge.is_some();
            let header_w = if has_header {
                let hw = header
                    .as_deref()
                    .map_or(0.0, |h| measurer.measure(h, &header_style).width);
                let bw = badge
                    .as_deref()
                    .map_or(0.0, |b| measurer.measure(b, &body_style).width);
                let gap = if header.is_some() && badge.is_some() {
                    10.0
                } else {
                    0.0
                };
                hw + gap + bw
            } else {
                0.0
            };
            let box_w = (content_w.max(header_w) + 2.0 * BOX_PAD_X).max(MIN_BOX_WIDTH);
            let mut cur_y = if has_header { HEADER_HEIGHT } else { 0.0 };
            for row in &mut rows {
                let h = (row.lines.len().max(1) as f64 * LINE_HEIGHT) + 2.0 * ROW_PAD_Y;
                row.y_offset = cur_y;
                row.height = h;
                cur_y += h;
            }
            let box_h = cur_y.max(HEADER_HEIGHT);
            let ov = styles.get(item.ast.as_str()).cloned().unwrap_or_default();
            boxes.push(JsonBoxLayout {
                id: item.ast,
                x: 0.0,
                y: 0.0,
                width: box_w,
                height: box_h,
                header,
                badge,
                rows,
                collapsed,
                fill: ov.fill,
                stroke: ov.stroke,
                stroke_width: ov.stroke_width,
                text_color: ov.text_color,
            });
        }
    }

    let (width, height, edges) = if boxes.is_empty() {
        (120.0, 48.0, Vec::new())
    } else {
        position_tree(&mut boxes, &children, &direction, work_meter)?
    };

    Ok(JsonDiagramLayout {
        width,
        height,
        direction,
        use_max_width,
        boxes,
        edges,
        palette,
    })
}

fn build_scalar_row(
    key: Option<String>,
    value: &JsonValue,
    max_value_width: f64,
    measurer: &dyn TextMeasurer,
    style: &TextStyle,
) -> JsonRowLayout {
    match value {
        JsonValue::Null => JsonRowLayout {
            key,
            lines: vec!["null".to_owned()],
            kind: JsonRowKind::Null,
            swatch: None,
            y_offset: 0.0,
            height: 0.0,
            key_width: 0.0,
        },
        JsonValue::Bool { value } => JsonRowLayout {
            key,
            lines: vec![value.to_string()],
            kind: JsonRowKind::Bool,
            swatch: None,
            y_offset: 0.0,
            height: 0.0,
            key_width: 0.0,
        },
        JsonValue::Number { text } => JsonRowLayout {
            key,
            lines: vec![truncate_to_width(text, max_value_width, measurer, style)],
            kind: JsonRowKind::Number,
            swatch: None,
            y_offset: 0.0,
            height: 0.0,
            key_width: 0.0,
        },
        JsonValue::String { value, multiline } => {
            let swatch = (!*multiline && is_hex_color(value)).then(|| value.clone());
            let budget = if swatch.is_some() {
                (max_value_width - SWATCH_SIZE - SWATCH_GAP).max(24.0)
            } else {
                max_value_width
            };
            let lines = format_json_string_display(value, *multiline)
                .into_iter()
                .map(|line| truncate_to_width(&line, budget, measurer, style))
                .collect();
            JsonRowLayout {
                key,
                lines,
                kind: JsonRowKind::String,
                swatch,
                y_offset: 0.0,
                height: 0.0,
                key_width: 0.0,
            }
        }
        JsonValue::Object { .. } | JsonValue::Array { .. } => unreachable!(),
    }
}

fn position_tree(
    boxes: &mut [JsonBoxLayout],
    children: &[Vec<(usize, Option<usize>)>],
    direction: &str,
    work_meter: &OperationWorkMeter,
) -> Result<(f64, f64, Vec<JsonEdgeLayout>)> {
    let n = boxes.len();
    let horizontal = matches!(direction, "LR" | "RL");
    let reversed = matches!(direction, "RL" | "BT");

    // Compute iterative topological post-order for subtree spans.
    let mut order = Vec::with_capacity(n);
    let mut stack = vec![0usize];
    while let Some(u) = stack.pop() {
        work_meter.checkpoint(OperationPhase::Layout)?;
        order.push(u);
        for &(v, _) in &children[u] {
            stack.push(v);
        }
    }

    let mut span = vec![0.0f64; n];
    for &u in order.iter().rev() {
        let self_cross = if horizontal {
            boxes[u].height
        } else {
            boxes[u].width
        };
        let gap = if horizontal { NODE_GAP_H } else { NODE_GAP_V };
        if children[u].is_empty() {
            span[u] = self_cross;
        } else {
            let sum: f64 = children[u].iter().map(|&(v, _)| span[v]).sum::<f64>()
                + gap * (children[u].len() - 1) as f64;
            span[u] = self_cross.max(sum);
        }
    }

    // Assign coordinates in positive LR or TB space first.
    let mut place = vec![(0usize, CANVAS_PADDING, CANVAS_PADDING)];
    while let Some((u, main_pos, cross_start)) = place.pop() {
        let self_main = if horizontal {
            boxes[u].width
        } else {
            boxes[u].height
        };
        let self_cross = if horizontal {
            boxes[u].height
        } else {
            boxes[u].width
        };
        let cross_pos = cross_start + (span[u] - self_cross) / 2.0;
        if horizontal {
            boxes[u].x = main_pos;
            boxes[u].y = cross_pos;
        } else {
            boxes[u].x = cross_pos;
            boxes[u].y = main_pos;
        }
        if !children[u].is_empty() {
            let rank_gap = if horizontal { RANK_GAP_H } else { RANK_GAP_V };
            let node_gap = if horizontal { NODE_GAP_H } else { NODE_GAP_V };
            let child_main = main_pos + self_main + rank_gap;
            let total_children: f64 = children[u].iter().map(|&(v, _)| span[v]).sum::<f64>()
                + node_gap * (children[u].len() - 1) as f64;
            let mut cur_cross = cross_start + (span[u] - total_children) / 2.0;
            for &(v, _) in &children[u] {
                place.push((v, child_main, cur_cross));
                cur_cross += span[v] + node_gap;
            }
        }
    }

    let mut max_x = 0.0f64;
    let mut max_y = 0.0f64;
    for b in boxes.iter() {
        max_x = max_x.max(b.x + b.width);
        max_y = max_y.max(b.y + b.height);
    }
    let total_w = (max_x + CANVAS_PADDING).max(1.0);
    let total_h = (max_y + CANVAS_PADDING).max(1.0);

    if reversed {
        for b in boxes.iter_mut() {
            if horizontal {
                b.x = total_w - b.x - b.width;
            } else {
                b.y = total_h - b.y - b.height;
            }
        }
    }

    let mut edges = Vec::new();
    for (u, kids) in children.iter().enumerate() {
        for &(v, from_row) in kids {
            work_meter.charge_work(1, OperationPhase::Layout)?;
            let pb = &boxes[u];
            let cb = &boxes[v];
            let (start, ctrl1, ctrl2, end) = if horizontal {
                let sy = from_row
                    .and_then(|r| pb.rows.get(r))
                    .map_or(pb.y + pb.height / 2.0, |row| {
                        pb.y + row.y_offset + row.height / 2.0
                    });
                let ey = cb.y + cb.height / 2.0;
                if reversed {
                    let sx = pb.x;
                    let ex = cb.x + cb.width + ARROW_LEN;
                    let mid = (sx + ex) / 2.0;
                    ([sx, sy], [mid, sy], [mid, ey], [ex, ey])
                } else {
                    let sx = pb.x + pb.width;
                    let ex = cb.x - ARROW_LEN;
                    let mid = (sx + ex) / 2.0;
                    ([sx, sy], [mid, sy], [mid, ey], [ex, ey])
                }
            } else {
                let sx = pb.x + pb.width / 2.0;
                let ex = cb.x + cb.width / 2.0;
                if reversed {
                    let sy = pb.y;
                    let ey = cb.y + cb.height + ARROW_LEN;
                    let mid = (sy + ey) / 2.0;
                    ([sx, sy], [sx, mid], [ex, mid], [ex, ey])
                } else {
                    let sy = pb.y + pb.height;
                    let ey = cb.y - ARROW_LEN;
                    let mid = (sy + ey) / 2.0;
                    ([sx, sy], [sx, mid], [ex, mid], [ex, ey])
                }
            };
            edges.push(JsonEdgeLayout {
                from_box: u,
                to_box: v,
                from_row,
                start,
                ctrl1,
                ctrl2,
                end,
            });
        }
    }
    Ok((total_w, total_h, edges))
}

fn arrowhead_points(edge: &JsonEdgeLayout, direction: &str) -> [[f64; 2]; 3] {
    let [ex, ey] = edge.end;
    match direction {
        "RL" => [
            [ex - ARROW_LEN, ey],
            [ex, ey - ARROW_HALF_W],
            [ex, ey + ARROW_HALF_W],
        ],
        "TB" | "TD" => [
            [ex, ey + ARROW_LEN],
            [ex - ARROW_HALF_W, ey],
            [ex + ARROW_HALF_W, ey],
        ],
        "BT" => [
            [ex, ey - ARROW_LEN],
            [ex - ARROW_HALF_W, ey],
            [ex + ARROW_HALF_W, ey],
        ],
        _ => [
            [ex + ARROW_LEN, ey],
            [ex, ey - ARROW_HALF_W],
            [ex, ey + ARROW_HALF_W],
        ],
    }
}

/// Emits the parity-safe SVG for a prepared [`JsonDiagramLayout`].
pub fn render_json_svg(
    layout: &JsonDiagramLayout,
    model: &JsonDiagramModel,
    diagram_id: SvgId<'_>,
    root_viewport: &RootViewportContext<'_>,
    work_meter: &OperationWorkMeter,
) -> Result<RootedSvg> {
    work_meter.checkpoint(OperationPhase::Emit)?;
    let mut out = BoundedSvgOutput::new(work_meter);
    let root_bounds = DiagramBounds::from_view_box(0.0, 0.0, layout.width, layout.height);
    let root_spec = RootViewportSpec::mermaid(root_bounds, layout.use_max_width);
    let mut root_chrome = RootChrome::new(diagram_id, "json");
    let aria_labelledby = model
        .acc_title
        .as_deref()
        .map(|_| format!("chart-title-{diagram_id}"));
    let aria_describedby = model
        .acc_descr
        .as_deref()
        .map(|_| format!("chart-desc-{diagram_id}"));
    root_chrome.aria_labelledby = aria_labelledby.as_deref();
    root_chrome.aria_describedby = aria_describedby.as_deref();
    root_chrome.dom.style_viewbox_order = SvgRootStyleViewBoxOrder::ViewBoxThenStyle;
    root_chrome.dom.trailing_newline = false;
    let root_document = root_viewport.write_open(&mut out, root_spec, root_chrome)?;

    if let (Some(id), Some(title)) = (&aria_labelledby, model.acc_title.as_deref()) {
        out.push_str("<title id=\"");
        escape_attr_into(&mut out, id);
        out.push_str("\">");
        out.push_str(&escape_xml(title));
        out.push_str("</title>");
    }
    if let (Some(id), Some(descr)) = (&aria_describedby, model.acc_descr.as_deref()) {
        out.push_str("<desc id=\"");
        escape_attr_into(&mut out, id);
        out.push_str("\">");
        out.push_str(&escape_xml(descr));
        out.push_str("</desc>");
    }

    let pal = &layout.palette;
    out.push_str("<g class=\"json-edges\">");
    for edge in &layout.edges {
        work_meter.charge_emit_work(1)?;
        let _ = write!(
            out,
            "<path d=\"M{sx} {sy} C{c1x} {c1y} {c2x} {c2y} {ex} {ey}\" fill=\"none\" stroke=\"{stroke}\" stroke-width=\"1.25\"/>",
            sx = fmt(edge.start[0]),
            sy = fmt(edge.start[1]),
            c1x = fmt(edge.ctrl1[0]),
            c1y = fmt(edge.ctrl1[1]),
            c2x = fmt(edge.ctrl2[0]),
            c2y = fmt(edge.ctrl2[1]),
            ex = fmt(edge.end[0]),
            ey = fmt(edge.end[1]),
            stroke = escape_xml(&pal.edge_color),
        );
        let tri = arrowhead_points(edge, &layout.direction);
        let _ = write!(
            out,
            "<polygon points=\"{x0},{y0} {x1},{y1} {x2},{y2}\" fill=\"{fill}\"/>",
            x0 = fmt(tri[0][0]),
            y0 = fmt(tri[0][1]),
            x1 = fmt(tri[1][0]),
            y1 = fmt(tri[1][1]),
            x2 = fmt(tri[2][0]),
            y2 = fmt(tri[2][1]),
            fill = escape_xml(&pal.edge_color),
        );
    }
    out.push_str("</g><g class=\"json-nodes\">");
    for (idx, b) in layout.boxes.iter().enumerate() {
        work_meter.charge_emit_work(1 + b.rows.len())?;
        let fill = b.fill.as_deref().unwrap_or(&pal.box_fill);
        let stroke = b.stroke.as_deref().unwrap_or(&pal.box_stroke);
        let sw = b.stroke_width.unwrap_or(1.25);
        let _ = write!(out, "<g class=\"json-box\" data-index=\"{idx}\">");
        let _ = write!(
            out,
            "<rect x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\" rx=\"{r}\" ry=\"{r}\" fill=\"{fill}\" stroke=\"{stroke}\" stroke-width=\"{sw}\"/>",
            x = fmt(b.x),
            y = fmt(b.y),
            w = fmt(b.width),
            h = fmt(b.height),
            r = fmt(BOX_RADIUS),
            fill = escape_xml(fill),
            stroke = escape_xml(stroke),
            sw = fmt(sw),
        );
        let has_header = b.header.is_some() || b.badge.is_some();
        if has_header {
            let hdr_fill = b.fill.as_deref().unwrap_or(&pal.header_fill);
            let _ = write!(
                out,
                "<rect x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\" rx=\"{r}\" ry=\"{r}\" fill=\"{fill}\"/>",
                x = fmt(b.x + 0.75),
                y = fmt(b.y + 0.75),
                w = fmt((b.width - 1.5).max(0.0)),
                h = fmt((HEADER_HEIGHT - 0.75).max(0.0)),
                r = fmt((BOX_RADIUS - 0.5).max(0.0)),
                fill = escape_xml(hdr_fill),
            );
            if !b.rows.is_empty() {
                let hy = b.y + HEADER_HEIGHT;
                let _ = write!(
                    out,
                    "<line x1=\"{x0}\" y1=\"{y}\" x2=\"{x1}\" y2=\"{y}\" stroke=\"{stroke}\" stroke-width=\"1\"/>",
                    x0 = fmt(b.x),
                    x1 = fmt(b.x + b.width),
                    y = fmt(hy),
                    stroke = escape_xml(&pal.divider),
                );
            }
            let cy = b.y + HEADER_HEIGHT / 2.0;
            if let Some(h) = &b.header {
                let _ = write!(
                    out,
                    "<text x=\"{x}\" y=\"{y}\" font-family=\"{ff}\" font-size=\"{fs}px\" font-weight=\"600\" dominant-baseline=\"middle\" alignment-baseline=\"middle\" text-anchor=\"start\" fill=\"{fill}\">{text}</text>",
                    x = fmt(b.x + BOX_PAD_X),
                    y = fmt(cy),
                    ff = FONT_FAMILY,
                    fs = fmt(HEADER_FONT_SIZE),
                    fill = escape_xml(b.text_color.as_deref().unwrap_or(&pal.text_color)),
                    text = escape_xml(h),
                );
            }
            if let Some(badge) = &b.badge {
                let _ = write!(
                    out,
                    "<text x=\"{x}\" y=\"{y}\" font-family=\"{ff}\" font-size=\"{fs}px\" dominant-baseline=\"middle\" alignment-baseline=\"middle\" text-anchor=\"end\" fill=\"{fill}\">{text}</text>",
                    x = fmt(b.x + b.width - BOX_PAD_X),
                    y = fmt(cy),
                    ff = FONT_FAMILY,
                    fs = fmt(FONT_SIZE),
                    fill = escape_xml(&pal.badge_color),
                    text = escape_xml(badge),
                );
            }
        }
        for (r_idx, row) in b.rows.iter().enumerate() {
            if r_idx > 0 {
                let ry = b.y + row.y_offset;
                let _ = write!(
                    out,
                    "<line x1=\"{x0}\" y1=\"{y}\" x2=\"{x1}\" y2=\"{y}\" stroke=\"{stroke}\" stroke-width=\"0.75\"/>",
                    x0 = fmt(b.x + 1.0),
                    x1 = fmt(b.x + b.width - 1.0),
                    y = fmt(ry),
                    stroke = escape_xml(&pal.divider),
                );
            }
            let first_line_cy = b.y + row.y_offset + ROW_PAD_Y + LINE_HEIGHT / 2.0;
            if let Some(key) = &row.key {
                let _ = write!(
                    out,
                    "<text x=\"{x}\" y=\"{y}\" font-family=\"{ff}\" font-size=\"{fs}px\" dominant-baseline=\"middle\" alignment-baseline=\"middle\" text-anchor=\"start\" fill=\"{fill}\">{text}</text>",
                    x = fmt(b.x + BOX_PAD_X),
                    y = fmt(first_line_cy),
                    ff = FONT_FAMILY,
                    fs = fmt(FONT_SIZE),
                    fill = escape_xml(b.text_color.as_deref().unwrap_or(&pal.key_color)),
                    text = escape_xml(key),
                );
            }
            let mut val_x = if row.key.is_some() {
                b.x + BOX_PAD_X + row.key_width + KEY_VAL_GAP
            } else {
                b.x + BOX_PAD_X
            };
            if let Some(swatch) = &row.swatch {
                let sy = first_line_cy - SWATCH_SIZE / 2.0;
                let _ = write!(
                    out,
                    "<rect x=\"{x}\" y=\"{y}\" width=\"{s}\" height=\"{s}\" rx=\"2\" fill=\"{fill}\" stroke=\"{stroke}\" stroke-width=\"0.75\"/>",
                    x = fmt(val_x),
                    y = fmt(sy),
                    s = fmt(SWATCH_SIZE),
                    fill = escape_xml(swatch),
                    stroke = escape_xml(&pal.box_stroke),
                );
                val_x += SWATCH_SIZE + SWATCH_GAP;
            }
            let val_color = b
                .text_color
                .as_deref()
                .unwrap_or_else(|| pal.row_value_color(row.kind));
            for (l_idx, line) in row.lines.iter().enumerate() {
                let ly = first_line_cy + l_idx as f64 * LINE_HEIGHT;
                let _ = write!(
                    out,
                    "<text x=\"{x}\" y=\"{y}\" font-family=\"{ff}\" font-size=\"{fs}px\" dominant-baseline=\"middle\" alignment-baseline=\"middle\" text-anchor=\"start\" fill=\"{fill}\">{text}</text>",
                    x = fmt(val_x),
                    y = fmt(ly),
                    ff = FONT_FAMILY,
                    fs = fmt(FONT_SIZE),
                    fill = escape_xml(val_color),
                    text = escape_xml(line),
                );
            }
        }
        out.push_str("</g>");
    }
    out.push_str("</g></svg>\n");
    root_document.complete(out.finish()?)
}

/// Projects a prepared [`JsonDiagramLayout`] into `PaintScene` with an identical viewport to
/// [`render_json_svg`] so `DirectPaint` and `SealedSvg` rasterizations align pixel-for-pixel.
#[cfg(feature = "native-compact")]
#[allow(clippy::too_many_arguments)]
pub fn with_json_compact_scene<T>(
    layout: &JsonDiagramLayout,
    model: &JsonDiagramModel,
    config: &PresentationConfig,
    allows_trusted_theme_css: bool,
    measurer: &dyn TextMeasurer,
    root_viewport: &RootViewportContext<'_>,
    canvas: Option<merman_render_core::paint_scene::SceneColor>,
    meter: &OperationWorkMeter,
    visit: impl FnOnce(&merman_render_core::paint_scene::PaintScene<'_>) -> Result<T>,
) -> Result<T> {
    use kurbo::Point;
    use merman_render_core::paint_scene::{positioned::*, *};

    if matches!(config.get_str("look"), Some("handDrawn")) {
        return Err(unsupported("json look"));
    }
    if let Some(css) = config.get_str("themeCSS") {
        meter.charge_emit_work(css.len().div_ceil(32))?;
        if !matches!(css.trim(), "" | "{ /* ERROR: Unbalanced CSS */ }") {
            if !allows_trusted_theme_css {
                return Err(Error::UntrustedThemeCss);
            }
            return Err(unsupported("json authored CSS"));
        }
    }

    let pal = &layout.palette;
    let body_font = body_text_style();
    let header_font = header_text_style();
    let edge_color = ink(&pal.edge_color)?;
    let divider_color = ink(&pal.divider)?;
    let badge_color = ink(&pal.badge_color)?;
    let edge_stroke = SceneStroke::new(edge_color, 1.25);

    let mut groups = Vec::new();
    for (idx, edge) in layout.edges.iter().enumerate() {
        meter.charge_emit_work(1)?;
        let mut group = PositionedGroup::new(format!("json-edge-{idx}"), SceneRole::Edge);
        group.path(
            vec![
                ScenePathCommand::MoveTo(edge.start),
                ScenePathCommand::CubicTo {
                    control1: edge.ctrl1,
                    control2: edge.ctrl2,
                    end: edge.end,
                },
            ],
            ScenePaint {
                fill: None,
                stroke: Some(edge_stroke),
            },
        );
        let tri = arrowhead_points(edge, &layout.direction);
        group.polygon(
            tri.to_vec(),
            ScenePaint {
                fill: Some(edge_color),
                stroke: None,
            },
        );
        groups.push(group);
    }

    for (idx, b) in layout.boxes.iter().enumerate() {
        meter.charge_emit_work(1 + b.rows.len())?;
        let fill_str = b.fill.as_deref().unwrap_or(&pal.box_fill);
        let stroke_str = b.stroke.as_deref().unwrap_or(&pal.box_stroke);
        let sw = b.stroke_width.unwrap_or(1.25);
        let box_paint = paint(fill_str, stroke_str, sw)?;
        let mut group = PositionedGroup::new(format!("json-box-{idx}"), SceneRole::Node);
        group.push(SceneItem::Rect(SceneRect {
            bounds: scene_box(rect(b.x, b.y, b.width, b.height)?),
            radius: BOX_RADIUS,
            paint: box_paint,
        }));
        let has_header = b.header.is_some() || b.badge.is_some();
        if has_header {
            let hdr_fill = b.fill.as_deref().unwrap_or(&pal.header_fill);
            if let Some(c) = fill(hdr_fill)? {
                let hw = (b.width - 1.5).max(0.0);
                let hh = (HEADER_HEIGHT - 0.75).max(0.0);
                if hw > 0.0 && hh > 0.0 {
                    group.push(SceneItem::Rect(SceneRect {
                        bounds: scene_box(rect(b.x + 0.75, b.y + 0.75, hw, hh)?),
                        radius: (BOX_RADIUS - 0.5).max(0.0),
                        paint: ScenePaint {
                            fill: Some(c),
                            stroke: None,
                        },
                    }));
                }
            }
            if !b.rows.is_empty() {
                let hy = b.y + HEADER_HEIGHT;
                group.line(
                    [b.x, hy],
                    [b.x + b.width, hy],
                    SceneStroke::new(divider_color, 1.0),
                );
            }
            let cy = b.y + HEADER_HEIGHT / 2.0;
            if let Some(h) = &b.header {
                let style = LabelStyle::from_text_style(
                    &header_font,
                    ink(b.text_color.as_deref().unwrap_or(&pal.text_color))?,
                )?;
                if let Some(lbl) = label(
                    h,
                    Point::new(b.x + BOX_PAD_X, cy),
                    SceneTextAnchor::Start,
                    LabelBaseline::Middle,
                    style,
                    measurer,
                )? {
                    group.push_label(lbl);
                }
            }
            if let Some(badge) = &b.badge {
                let style = LabelStyle::from_text_style(&body_font, badge_color)?;
                if let Some(lbl) = label(
                    badge,
                    Point::new(b.x + b.width - BOX_PAD_X, cy),
                    SceneTextAnchor::End,
                    LabelBaseline::Middle,
                    style,
                    measurer,
                )? {
                    group.push_label(lbl);
                }
            }
        }
        for (r_idx, row) in b.rows.iter().enumerate() {
            if r_idx > 0 {
                let ry = b.y + row.y_offset;
                group.line(
                    [b.x + 1.0, ry],
                    [b.x + b.width - 1.0, ry],
                    SceneStroke::new(divider_color, 0.75),
                );
            }
            let first_line_cy = b.y + row.y_offset + ROW_PAD_Y + LINE_HEIGHT / 2.0;
            if let Some(key) = &row.key {
                let style = LabelStyle::from_text_style(
                    &body_font,
                    ink(b.text_color.as_deref().unwrap_or(&pal.key_color))?,
                )?;
                if let Some(lbl) = label(
                    key,
                    Point::new(b.x + BOX_PAD_X, first_line_cy),
                    SceneTextAnchor::Start,
                    LabelBaseline::Middle,
                    style,
                    measurer,
                )? {
                    group.push_label(lbl);
                }
            }
            let mut val_x = if row.key.is_some() {
                b.x + BOX_PAD_X + row.key_width + KEY_VAL_GAP
            } else {
                b.x + BOX_PAD_X
            };
            if let Some(swatch) = &row.swatch {
                let sy = first_line_cy - SWATCH_SIZE / 2.0;
                group.push(SceneItem::Rect(SceneRect {
                    bounds: scene_box(rect(val_x, sy, SWATCH_SIZE, SWATCH_SIZE)?),
                    radius: 2.0,
                    paint: paint(swatch, &pal.box_stroke, 0.75)?,
                }));
                val_x += SWATCH_SIZE + SWATCH_GAP;
            }
            let val_style = LabelStyle::from_text_style(
                &body_font,
                ink(b
                    .text_color
                    .as_deref()
                    .unwrap_or_else(|| pal.row_value_color(row.kind)))?,
            )?;
            for (l_idx, line) in row.lines.iter().enumerate() {
                let ly = first_line_cy + l_idx as f64 * LINE_HEIGHT;
                if let Some(lbl) = label(
                    line,
                    Point::new(val_x, ly),
                    SceneTextAnchor::Start,
                    LabelBaseline::Middle,
                    val_style,
                    measurer,
                )? {
                    group.push_label(lbl);
                }
            }
        }
        groups.push(group);
    }

    let vp = viewport(
        rect(0.0, 0.0, layout.width, layout.height)?,
        root_viewport,
        canvas,
    )?;
    with_scene(
        &groups,
        vp,
        SceneMetadata {
            title: model.acc_title.as_deref(),
            description: model.acc_descr.as_deref(),
        },
        meter,
        visit,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_model::families::json::JsonMember;
    use merman_model::family::DiagramFamilyId;
    use merman_render_core::text::TextMetrics;

    struct DummyMeasurer;
    impl TextMeasurer for DummyMeasurer {
        fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
            TextMetrics {
                width: text.chars().count() as f64 * style.font_size * 0.55,
                height: style.font_size * 1.2,
                line_count: 1,
            }
        }
    }

    #[test]
    fn renders_valid_svg_with_swatch_and_collapse() {
        let model = JsonDiagramModel {
            root: Some(JsonValue::Object {
                members: vec![
                    JsonMember {
                        key: "color".into(),
                        value: JsonValue::String {
                            value: "#3b82f6".into(),
                            multiline: false,
                        },
                    },
                    JsonMember {
                        key: "nested".into(),
                        value: JsonValue::Object {
                            members: vec![JsonMember {
                                key: "deep".into(),
                                value: JsonValue::Number { text: "42".into() },
                            }],
                        },
                    },
                ],
            }),
            folded: vec!["nested".into()],
            ..Default::default()
        };
        let cfg = PresentationConfig::default();
        let meter = OperationWorkMeter::new(Default::default());
        let measurer = DummyMeasurer;
        let layout = prepare_json_diagram(&model, &cfg, Some("Demo"), &meter, &measurer).unwrap();
        assert_eq!(layout.boxes.len(), 1);
        assert_eq!(layout.boxes[0].rows[0].swatch.as_deref(), Some("#3b82f6"));
        let id = SvgId::new("json").unwrap();
        let vp = RootViewportContext::new(DiagramFamilyId::JSON, id);
        let svg = render_json_svg(&layout, &model, id, &vp, &meter)
            .unwrap()
            .as_str()
            .to_owned();
        assert!(roxmltree::Document::parse(&svg).is_ok());
        assert!(svg.contains("#3b82f6"));
        assert!(svg.contains("{1 key}"));
    }
}
