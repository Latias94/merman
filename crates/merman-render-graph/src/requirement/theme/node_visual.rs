use super::*;
use indexmap::IndexMap;
use merman_render_core::mermaid_style::parse_css_absolute_length_px;
use merman_render_core::theme_svg::edge_label_background::{literal_fill, literal_opacity};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt::Write;

#[derive(Debug)]
pub(crate) struct RequirementNodeVisual {
    pub(crate) label_styles: String,
    pub(crate) label_div_style_prefix: String,
    pub(crate) svg_text_styles: String,
    pub(crate) node_styles: String,
    pub(crate) source_text_color: Option<String>,
    pub(crate) source_owns_fill: bool,
    pub(crate) source_fill_is_opaque: bool,
    pub(crate) source_owns_stroke: bool,
    pub(crate) fill: String,
    pub(crate) stroke: String,
    pub(crate) stroke_width: f64,
    pub(crate) native_stroke_outset: f64,
    pub(crate) fill_style_attr: String,
    pub(crate) stroke_style_attr: String,
    pub(crate) opacity: Option<String>,
}

#[derive(Debug)]
struct NodeStyleOverrides {
    label_styles: String,
    label_div_style_prefix: String,
    svg_text_styles: String,
    node_styles: String,
    fill: Option<String>,
    color: Option<String>,
    stroke: Option<String>,
    stroke_width: Option<f64>,
    stroke_is_hidden: bool,
    opacity: Option<String>,
    fill_opacity_is_full: bool,
}

fn parse_node_style_overrides(css_styles: &[String], html_labels: bool) -> NodeStyleOverrides {
    // Mirror Mermaid `styles2String(node)` output:
    // - De-duplicate by key (`Map` semantics) while preserving first insertion order.
    // - Split into label vs node styles via Mermaid `isLabelStyle`.
    // - Append ` !important` when emitting style strings.
    fn is_label_style(key: &str) -> bool {
        matches!(
            key,
            "color"
                | "font-size"
                | "font-family"
                | "font-weight"
                | "font-style"
                | "text-decoration"
                | "text-align"
                | "text-transform"
                | "line-height"
                | "letter-spacing"
                | "word-spacing"
                | "text-shadow"
                | "text-overflow"
                | "white-space"
                | "word-wrap"
                | "word-break"
                | "overflow-wrap"
                | "hyphens"
        )
    }

    let mut styles: IndexMap<String, String> = IndexMap::new();
    for raw in css_styles {
        let Some(parsed) = merman_render_core::mermaid_style::parse_style_declaration(raw) else {
            continue;
        };
        let k = parsed.property().to_string();
        let v = parsed.value().to_string();

        // JS `Map#set` overwrites the value without changing the key order.
        if let Some(existing) = styles.get_mut(&k) {
            *existing = v;
        } else {
            styles.insert(k, v);
        }
    }

    let mut label_kv: Vec<(&str, &str)> = Vec::new();
    let mut node_kv: Vec<(&str, &str)> = Vec::new();
    for (k, v) in &styles {
        if is_label_style(k.trim().to_ascii_lowercase().as_str()) {
            label_kv.push((k.as_str(), v.as_str()));
        } else {
            node_kv.push((k.as_str(), v.as_str()));
        }
    }

    let label_styles = label_kv
        .iter()
        .map(|(k, v)| format!("{k}:{v} !important"))
        .collect::<Vec<_>>()
        .join(";");
    // createText converts color only on <text>; requirementBox retains the
    // original declarations on the label group and first-row inner tspans.
    let svg_text_styles = if html_labels {
        String::new()
    } else {
        label_kv
            .iter()
            .map(|(key, value)| {
                let key = if *key == "color" { "fill" } else { key };
                format!("{key}:{value} !important")
            })
            .collect::<Vec<_>>()
            .join(";")
    };
    let label_div_style_prefix = label_kv
        .iter()
        .map(|(k, v)| format!("{k}: {v} !important; "))
        .collect::<Vec<_>>()
        .join("");
    let node_styles = node_kv
        .iter()
        .map(|(k, v)| format!("{k}:{v} !important"))
        .collect::<Vec<_>>()
        .join(";");

    let fill = styles.get("fill").cloned();
    let color = styles.get("color").cloned();
    let stroke = styles.get("stroke").cloned();
    let opacity = styles.get("opacity").cloned();
    let stroke_width = styles
        .get("stroke-width")
        .and_then(|value| parse_css_absolute_length_px(value));
    let stroke_is_hidden = ["opacity", "stroke-opacity"].iter().any(|property| {
        styles
            .get(*property)
            .and_then(|value| literal_opacity(value))
            == Some(0.0)
    }) || styles
        .get("display")
        .is_some_and(|value| value.eq_ignore_ascii_case("none"))
        || styles.get("visibility").is_some_and(|value| {
            value.eq_ignore_ascii_case("hidden") || value.eq_ignore_ascii_case("collapse")
        });

    NodeStyleOverrides {
        label_styles,
        label_div_style_prefix,
        svg_text_styles,
        node_styles,
        fill,
        color,
        stroke,
        stroke_width,
        stroke_is_hidden,
        opacity,
        fill_opacity_is_full: styles
            .get("fill-opacity")
            .is_none_or(|value| literal_opacity(value) == Some(1.0)),
    }
}

impl RequirementPaintThemePlan {
    pub(super) fn prepare_node_visuals(
        mut self,
        model: &RequirementDiagramModel,
        config: &PresentationConfig,
        work: &OperationWorkMeter,
    ) -> merman_render_core::Result<Self> {
        let config = config.as_value();
        let canonical = cfg!(feature = "layout-shoal")
            && config.get("layout").and_then(serde_json::Value::as_str) == Some("shoal");
        let html = merman_render_core::config::config_bool(config, &["htmlLabels"]).unwrap_or(true);
        let hand_drawn =
            merman_render_core::config::config_diagram_look(config).as_str() == "handDrawn";
        // Match the last declaration per kind for supplied typed models. Source ordinals
        // distinguish the two kinds and also preserve the Mermaid color order.
        let mut styles_by_entity = BTreeMap::new();
        for (ordinal, node) in model.requirements.iter().enumerate() {
            styles_by_entity.insert((node.name.as_str(), false), (ordinal, &node.css_styles));
        }
        for (ordinal, node) in model.elements.iter().enumerate() {
            styles_by_entity.insert(
                (node.name.as_str(), true),
                (model.requirements.len() + ordinal, &node.css_styles),
            );
        }
        for (source_ordinal, styles) in styles_by_entity.into_values() {
            work.charge(
                1usize.saturating_add(
                    styles
                        .iter()
                        .fold(0usize, |total, raw| total.saturating_add(raw.len())),
                ),
            )?;
            let source = parse_node_style_overrides(styles, html);
            let source_owns_fill = source.fill.is_some();
            let source_owns_stroke = source.stroke.is_some();
            let fill = source
                .fill
                .as_deref()
                .unwrap_or(&self.css.default_fill)
                .to_owned();
            let stroke = source
                .stroke
                .as_deref()
                .unwrap_or(&self.css.default_stroke)
                .to_owned();
            let stroke_width = source.stroke_width.unwrap_or_else(|| {
                self.css
                    .native
                    .as_ref()
                    .map_or(1.3, |native| native.border_width)
            });
            let native_stroke_outset = if self.css.native.is_some()
                && !hand_drawn
                && stroke_width.is_finite()
                && stroke_width > 0.0
                && !source.stroke_is_hidden
                && !literal_fill(&stroke).is_some_and(|color| color.channels()[3] == 0)
            {
                stroke_width / 2.0
            } else {
                0.0
            };
            let path_style = if !hand_drawn && self.css.source_path_style_active {
                if canonical && source.opacity.is_some() {
                    let mut path_style = String::new();
                    merman_render_core::mermaid_style::visit_parsed_style_declarations(
                        &source.node_styles,
                        |decl| {
                            if decl.property() != "opacity" {
                                if !path_style.is_empty() {
                                    path_style.push(';');
                                }
                                let _ = write!(
                                    path_style,
                                    "{}:{}",
                                    decl.property_source(),
                                    decl.source_value()
                                );
                            }
                        },
                    );
                    Cow::Owned(path_style)
                } else {
                    Cow::Borrowed(source.node_styles.as_str())
                }
            } else {
                Cow::Borrowed("")
            };
            let mut fill_style = path_style.as_ref().to_owned();
            if source_owns_fill {
                if !fill_style.is_empty() {
                    fill_style.push(';');
                }
                write!(fill_style, "fill:{fill} !important").unwrap();
            }
            let fill_style_attr = if fill_style.is_empty() {
                String::new()
            } else {
                format!(
                    r#" style="{}""#,
                    merman_render_core::xml::escape_attr_display(&fill_style)
                )
            };
            let mut stroke_style = path_style.into_owned();
            if source_owns_stroke {
                if !stroke_style.is_empty() {
                    stroke_style.push(';');
                }
                write!(stroke_style, "stroke:{stroke} !important").unwrap();
            }
            let stroke_style_attr = if stroke_style.is_empty() {
                String::new()
            } else {
                format!(
                    r#" style="{}""#,
                    merman_render_core::xml::escape_attr_display(&stroke_style)
                )
            };
            let visual = RequirementNodeVisual {
                label_styles: source.label_styles,
                label_div_style_prefix: source.label_div_style_prefix,
                svg_text_styles: source.svg_text_styles,
                node_styles: source.node_styles,
                source_text_color: source.color,
                source_owns_fill,
                source_fill_is_opaque: source_owns_fill
                    && source.fill_opacity_is_full
                    && source
                        .opacity
                        .as_deref()
                        .is_none_or(|value| literal_opacity(value) == Some(1.0)),
                source_owns_stroke,
                fill,
                stroke,
                stroke_width,
                native_stroke_outset,
                fill_style_attr,
                stroke_style_attr,
                opacity: canonical.then_some(source.opacity).flatten(),
            };
            let bytes = [
                &visual.label_styles,
                &visual.label_div_style_prefix,
                &visual.svg_text_styles,
                &visual.node_styles,
                &visual.fill,
                &visual.stroke,
                &visual.fill_style_attr,
                &visual.stroke_style_attr,
            ]
            .into_iter()
            .fold(0usize, |bytes, value| bytes.saturating_add(value.len()));
            work.charge(
                bytes
                    .saturating_add(visual.source_text_color.as_deref().map_or(0, str::len))
                    .saturating_add(visual.opacity.as_deref().map_or(0, str::len)),
            )?;
            self.css.node_visuals.insert(source_ordinal, visual);
        }
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_visual_keeps_property_order_last_value_and_each_entity() {
        let model: RequirementDiagramModel = serde_json::from_value(serde_json::json!({
            "requirements": [
                {"name": "same", "type": "Requirement", "cssStyles": ["fill:#000000"]},
                {"name": "same", "type": "Requirement", "cssStyles": ["fill:#112233", "stroke:#445566", "fill:#778899 !important", "color:#abcdef"]}
            ],
            "elements": [{"name": "same", "type": "component", "cssStyles": ["fill:#ffffff"]}]
        })).unwrap();
        let work = OperationWorkMeter::new(
            merman_render_core::resources::RenderResourcePolicy::unbounded_for_trusted_input(),
        );
        for html in [false, true] {
            let config = crate::requirement::test_config(serde_json::json!({"htmlLabels": html}));
            let plan = RequirementPaintThemePlan::resolve(None, &config, &model, &work).unwrap();
            assert!(plan.node_visual(0).is_none());
            let visual = plan.node_visual(1).unwrap();
            assert_eq!(visual.fill, "#778899");
            assert_eq!(visual.stroke, "#445566");
            assert_eq!(
                visual.node_styles,
                "fill:#778899 !important;stroke:#445566 !important"
            );
            assert!(visual.source_owns_fill && visual.source_owns_stroke);
            assert_eq!(visual.label_styles, "color:#abcdef !important");
            assert_eq!(
                visual.svg_text_styles,
                if html { "" } else { "fill:#abcdef !important" }
            );
            let element = plan.node_visual(2).unwrap();
            assert_eq!(element.fill, "#ffffff");
            assert!(element.source_owns_fill);
            assert!(!element.source_owns_stroke);
        }
    }
}
