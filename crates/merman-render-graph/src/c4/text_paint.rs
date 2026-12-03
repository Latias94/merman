use std::collections::BTreeMap;

use merman_model::config::MermaidThemeId;
use merman_model::families::c4::C4DiagramModel;
use merman_model::presentation::PresentationConfig;
use merman_render_core::mermaid_style::is_safe_css_interpolation_value;
#[cfg(feature = "layout-shoal")]
use merman_render_core::theme_svg::best_ink;
use merman_theme_contract::v2::Color;

use super::{
    C4DiagramLayout,
    theme::{literal_color, readable_opaque_background},
};

const MINIMUM_CONTRAST: f64 = 4.5;
const WHITE: Color = Color::rgb(255, 255, 255);
const SLATE: Color = Color::rgb(15, 23, 42);
const BLACK: Color = Color::rgb(0, 0, 0);

/// Source-owned colors and theme fallbacks for each prepared layout occurrence.
#[derive(Debug)]
pub(super) struct C4TextPaintPlan {
    elements: Vec<C4ElementTerminalPaint>,
    relations: Vec<C4RelationPaintOverride>,
    relationship_text: String,
    relationship_line: String,
    #[cfg(feature = "layout-shoal")]
    relationship_line_is_authored: bool,
    #[cfg(feature = "layout-shoal")]
    relationship_text_is_authored: bool,
    boundary_text: Vec<Option<C4BoundaryTextPaint>>,
}

#[derive(Debug)]
struct C4BoundaryTextPaint {
    ink: String,
    adaptive: bool,
}

#[derive(Debug)]
pub(crate) struct C4ElementTerminalPaint {
    pub(crate) background: String,
    pub(crate) border: String,
    pub(crate) text: String,
}

#[derive(Debug)]
struct C4RelationPaintOverride {
    text: Option<String>,
    line: Option<String>,
}

impl C4TextPaintPlan {
    pub(super) fn prepare(
        model: &C4DiagramModel,
        layout: &C4DiagramLayout,
        typography: &mut super::C4TypographyThemePlan,
        config: &PresentationConfig,
        uses_shoal: bool,
    ) -> merman_render_core::Result<Self> {
        let view = super::C4ConfigView::new(config.as_value());
        let native_style = typography.native_style();
        let native = native_style.is_some();
        let node_palette = native_style.and_then(|style| style.node_palette.clone());
        let config_color = |path: &str| {
            config.get_str(path).filter(|value| {
                (!native || config.explicit_config_owns_path(path))
                    && is_safe_css_interpolation_value(value)
            })
        };
        #[cfg(feature = "layout-shoal")]
        let owns_color =
            |path| config.explicit_config_owns_path(path) && config_color(path).is_some();
        let dark_shoal = uses_shoal
            && !native
            && config
                .get_str("theme")
                .and_then(|name| MermaidThemeId::parse(name).ok())
                .is_some_and(MermaidThemeId::is_dark);
        let dark_color = |path| {
            if dark_shoal {
                config
                    .get_str(path)
                    .filter(|value| is_safe_css_interpolation_value(value))
            } else {
                None
            }
        };
        let dark_text = dark_color("themeVariables.textColor");
        let relationship_text = config_color("c4.relationship_text_color")
            .or(dark_text)
            .unwrap_or(typography.relationship_text_color())
            .to_owned();
        let relationship_line = config_color("c4.relationship_line_color")
            .or_else(|| dark_color("themeVariables.lineColor"))
            .unwrap_or(typography.relationship_line_color())
            .to_owned();
        let mut elements = Vec::with_capacity(layout.shapes.len());
        for (ordinal, shape) in layout.shapes.iter().enumerate() {
            let source = model.shapes.get(ordinal).ok_or_else(|| {
                merman_render_core::Error::InvalidModel {
                    message: format!("c4: missing model shape {}", shape.alias),
                }
            })?;
            let defaults = typography
                .prepare_element_colors(&shape.type_c4_shape, &view)
                .ok_or_else(|| merman_render_core::Error::InvalidModel {
                    message: format!("c4: missing prepared element style {}", shape.type_c4_shape),
                })?;
            let text_path = format!("c4.{}_font_color", shape.type_c4_shape);
            let ordinal_colors = node_palette.as_ref().map(|palette| {
                [
                    palette.fill(ordinal).to_string(),
                    palette.ink(ordinal).to_string(),
                    palette.fill_ink(ordinal).to_string(),
                ]
            });
            let authored_background = source
                .bg_color
                .as_deref()
                .filter(|value| is_safe_css_interpolation_value(value))
                .or_else(|| {
                    ordinal_colors.as_ref()?;
                    config_color(&format!("c4.{}_bg_color", shape.type_c4_shape))
                });
            let ordinal_fill = ordinal_colors
                .as_ref()
                .filter(|_| authored_background.is_none());
            let background = authored_background
                .or_else(|| ordinal_fill.map(|colors| colors[0].as_str()))
                .unwrap_or(&defaults.background);
            let source_text = source
                .font_color
                .as_deref()
                .filter(|value| is_safe_css_interpolation_value(value));
            let text = source_text.or_else(|| config_color(&text_path));
            #[cfg(feature = "layout-shoal")]
            let authored_text = source_text.is_some()
                || text.is_some() && config.explicit_config_owns_path(&text_path);
            let text = text
                .or_else(|| ordinal_fill.map(|colors| colors[2].as_str()))
                .unwrap_or(&defaults.text);
            #[cfg(feature = "layout-shoal")]
            let text = if uses_shoal
                && !authored_text
                && ordinal_fill.is_none()
                && let Some(backdrop) = literal_color(background)
            {
                adaptive_text_ink(backdrop, text)
            } else {
                text
            };
            elements.push(C4ElementTerminalPaint {
                background: background.to_owned(),
                border: source
                    .border_color
                    .as_deref()
                    .filter(|value| is_safe_css_interpolation_value(value))
                    .or_else(|| {
                        let colors = ordinal_colors.as_ref()?;
                        config_color(&format!("c4.{}_border_color", shape.type_c4_shape))
                            .or(Some(colors[1].as_str()))
                    })
                    .unwrap_or(&defaults.border)
                    .to_owned(),
                text: text.to_owned(),
            });
        }
        let source_relations = (!uses_shoal).then(|| {
            model
                .rels
                .iter()
                .map(|relation| {
                    (
                        (relation.from_alias.as_str(), relation.to_alias.as_str()),
                        relation,
                    )
                })
                .collect::<BTreeMap<_, _>>()
        });
        let relations = layout
            .rels
            .iter()
            .enumerate()
            .map(|(index, relation)| {
                let source = if let Some(source_relations) = &source_relations {
                    source_relations
                        .get(&(relation.from.as_str(), relation.to.as_str()))
                        .copied()
                } else {
                    model.rels.get(index)
                };
                C4RelationPaintOverride {
                    text: source
                        .and_then(|source| source.text_color.as_deref())
                        .filter(|value| is_safe_css_interpolation_value(value))
                        .map(str::to_owned),
                    line: source
                        .and_then(|source| source.line_color.as_deref())
                        .filter(|value| is_safe_css_interpolation_value(value))
                        .map(str::to_owned),
                }
            })
            .collect();
        let boundary_text = model
            .boundaries
            .iter()
            .map(|boundary| {
                (!boundary.parent_boundary.is_empty()).then(|| {
                    let source_font = boundary
                        .font_color
                        .as_deref()
                        .filter(|value| is_safe_css_interpolation_value(value));
                    let config_font = config_color("c4.boundary_font_color");
                    let authored_text = source_font.is_some()
                        || (config_font.is_some()
                            && config.explicit_config_owns_path("c4.boundary_font_color"));
                    let text = source_font
                        .or(config_font)
                        .or(dark_text)
                        .unwrap_or_else(|| {
                            typography
                                .native_style()
                                .map_or("#444444", |native| native.text_ink.as_str())
                        });
                    C4BoundaryTextPaint {
                        ink: text.to_owned(),
                        adaptive: (uses_shoal || native) && !authored_text,
                    }
                })
            })
            .collect();
        Ok(Self {
            elements,
            relations,
            relationship_text,
            relationship_line,
            #[cfg(feature = "layout-shoal")]
            relationship_line_is_authored: owns_color("c4.relationship_line_color"),
            #[cfg(feature = "layout-shoal")]
            relationship_text_is_authored: owns_color("c4.relationship_text_color"),
            boundary_text,
        })
    }

    pub(super) fn boundary_title_paint(
        &self,
        index: usize,
        backdrop: Color,
        theme_background: Option<Color>,
    ) -> Option<(&str, Option<Color>)> {
        let paint = self.boundary_text.get(index)?.as_ref()?;
        let ink = literal_color(&paint.ink);
        if paint.adaptive && ink.is_some() {
            if let Some(readable) = readable_title_ink(backdrop, &paint.ink) {
                return Some((readable, None));
            }
            return Some((
                &paint.ink,
                Some(readable_opaque_background(
                    theme_background.unwrap_or(backdrop),
                    ink,
                )),
            ));
        }
        let plate = theme_background
            .filter(|_| ink.is_none_or(|ink| title_contrast(backdrop, ink) < MINIMUM_CONTRAST))
            .map(|background| readable_opaque_background(background, ink));
        Some((&paint.ink, plate))
    }

    pub(crate) fn element_paint(&self, index: usize) -> Option<&C4ElementTerminalPaint> {
        self.elements.get(index)
    }

    pub(crate) fn relation_paint(&self, index: usize) -> Option<(&str, &str)> {
        let paint = self.relations.get(index)?;
        Some((
            paint.text.as_deref().unwrap_or(&self.relationship_text),
            paint.line.as_deref().unwrap_or(&self.relationship_line),
        ))
    }

    pub(crate) fn relationship_line(&self) -> &str {
        &self.relationship_line
    }

    #[cfg(feature = "layout-shoal")]
    pub(super) fn uses_default_line(&self, index: usize) -> bool {
        !self.relationship_line_is_authored
            && self
                .relations
                .get(index)
                .is_some_and(|paint| paint.line.is_none())
    }

    #[cfg(feature = "layout-shoal")]
    pub(super) fn uses_default_text(&self, index: usize) -> bool {
        !self.relationship_text_is_authored
            && self
                .relations
                .get(index)
                .is_some_and(|paint| paint.text.is_none())
    }
}

fn title_contrast(backdrop: Color, ink: Color) -> f64 {
    let against = |background| ink.composite(background, 1.0).contrast(background);
    if backdrop.channels()[3] == u8::MAX {
        against(backdrop)
    } else {
        against(backdrop.composite(BLACK, 1.0)).min(against(backdrop.composite(WHITE, 1.0)))
    }
}

fn readable_title_ink(backdrop: Color, text: &str) -> Option<&str> {
    if title_contrast(backdrop, literal_color(text)?) >= MINIMUM_CONTRAST {
        return Some(text);
    }
    let mut candidates = [(WHITE, "#FFFFFF"), (SLATE, "#0F172A"), (BLACK, "#000000")];
    if title_contrast(backdrop, SLATE) > title_contrast(backdrop, WHITE) {
        candidates.swap(0, 1);
    }
    candidates
        .into_iter()
        .find_map(|(ink, css)| (title_contrast(backdrop, ink) >= MINIMUM_CONTRAST).then_some(css))
}

#[cfg(feature = "layout-shoal")]
fn adaptive_text_ink(backdrop: Color, text: &str) -> &str {
    let Some(ink) = literal_color(text) else {
        return text;
    };
    if backdrop.channels()[3] != u8::MAX
        || ink.composite(backdrop, 1.0).contrast(backdrop) >= MINIMUM_CONTRAST
    {
        return text;
    }
    let candidates = if WHITE.contrast(backdrop) >= SLATE.contrast(backdrop) {
        [WHITE, SLATE, BLACK]
    } else {
        [SLATE, WHITE, BLACK]
    };
    match best_ink(backdrop, None, &candidates, MINIMUM_CONTRAST) {
        WHITE => "#FFFFFF",
        SLATE => "#0F172A",
        _ => "#000000",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_terminal_binding_preserves_occurrence_metadata_and_layout_defaults() {
        let model = serde_json::from_value(serde_json::json!({
            "shapes": [
                {"alias": "duplicate", "typeC4Shape": "person", "bgColor": "red", "fontColor": "blue"},
                {"alias": "duplicate", "typeC4Shape": "custom", "bgColor": "", "fontColor": "var(--label)"}
            ],
            "rels": [
                {"from": "duplicate", "to": "duplicate", "type": "rel", "lineColor": "red"},
                {"from": "duplicate", "to": "duplicate", "type": "rel", "textColor": ""}
            ]
        })).expect("C4 source metadata fixture");
        let block =
            serde_json::json!({"text": "", "y": 0.0, "width": 0.0, "height": 0.0, "line_count": 0});
        let shape = serde_json::json!({
            "alias": "duplicate", "parent_boundary": "", "type_c4_shape": "person",
            "x": 0.0, "y": 0.0, "width": 10.0, "height": 10.0, "margin": 0.0,
            "image": {"width": 0.0, "height": 0.0, "y": 0.0}, "type_block": block, "label": block
        });
        let relation = serde_json::json!({
            "from": "duplicate", "to": "duplicate", "rel_type": "rel",
            "start_point": {"x": 0.0, "y": 0.0}, "end_point": {"x": 1.0, "y": 1.0}, "label": block
        });
        let mut external_shape = shape.clone();
        external_shape["type_c4_shape"] = serde_json::json!("external_person");
        let layout = serde_json::from_value(serde_json::json!({
            "bounds": null, "width": 10.0, "height": 10.0,
            "container_width": 100.0, "container_height": 100.0, "c4_type": "C4Context", "title": null,
            "boundaries": [], "shapes": [shape, external_shape], "rels": [relation, relation]
        })).expect("C4 actual layout fixture");
        let config = super::super::test_config(serde_json::json!({"c4": {
            "person_border_color": "var(--actual-border)", "custom_border_color": "red"
        }}));
        let mut typography = super::super::C4TypographyThemePlan::resolve(None, &config, &model);
        let plan = C4TextPaintPlan::prepare(&model, &layout, &mut typography, &config, false)
            .expect("C4 source paint");
        let paint = plan.element_paint(0).expect("bound occurrence");
        assert_eq!(paint.background, "red");
        assert_eq!(paint.border, "var(--actual-border)");
        assert_eq!(paint.text, "blue");
        let external = plan.element_paint(1).expect("second bound occurrence");
        assert_eq!(external.background, "");
        assert_eq!(external.border, "#8A8A8A");
        assert_eq!(external.text, "var(--label)");
        let (text, line) = plan
            .relation_paint(0)
            .expect("bound relationship occurrence");
        assert_eq!(text, "");
        assert_eq!(line, "#444444");
    }
}
