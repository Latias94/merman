use indexmap::IndexMap;
use merman_render_core::config::{
    ConfigLookup, FontFamilyPolicy, HtmlLabelsPolicy, ResolvedRootConfig, value_at,
};
use merman_render_core::{
    Result, mermaid_style::parse_style_declaration, resources::OperationWorkMeter,
};
use serde_json::Value;
use std::borrow::Cow;

#[derive(Debug, Clone)]
pub(crate) struct BlockClassCssDeclarations {
    pub(crate) id: String,
    pub(crate) shape: Vec<(String, String)>,
    pub(crate) text: Vec<(String, String)>,
    pub(crate) stroke_width: Option<Option<f64>>,
}

#[derive(Debug, Clone)]
pub struct BlockCssThemeBinding {
    pub(crate) class_definitions: IndexMap<String, BlockClassCssDeclarations>,
    pub(crate) look_defs: Option<merman_render_core::svg_css::PreparedLookDefs>,
    pub(crate) text_color: String,
    pub(crate) node_text_color: String,
    pub(crate) title_color: String,
    pub(crate) main_bkg: String,
    pub(crate) node_border: String,
    pub(crate) line_color: String,
    pub(crate) arrowhead_color: String,
    pub(crate) stroke_width: String,
    pub(crate) edge_label_background: String,
    pub(crate) cluster_bkg: String,
    pub(crate) cluster_border: String,
    pub(crate) html_labels: bool,
    pub(crate) palette_look: String,
    pub(crate) palette: Vec<(String, Option<String>)>,
    pub(crate) root_font_family: String,
    pub edge_stroke_width_px: Option<f64>,
    pub(crate) look: String,
    #[cfg(feature = "rough-svg")]
    pub(crate) hand_drawn_seed: Option<f64>,
}

impl BlockCssThemeBinding {
    #[doc(hidden)]
    pub fn is_hand_drawn(&self) -> bool {
        merman_render_core::config::DiagramLook::from_raw(Some(&self.look)).is_hand_drawn()
    }

    fn stroke_width(config: &(impl ConfigLookup + ?Sized)) -> String {
        merman_render_core::config::config_css_number_or_string(
            config,
            &["themeVariables", "strokeWidth"],
        )
        .unwrap_or_else(|| "1".to_owned())
    }

    fn parse_stroke_width_px(value: &str) -> Option<f64> {
        let value = value
            .trim()
            .trim_end_matches(';')
            .trim()
            .trim_end_matches("!important")
            .trim();
        merman_render_core::mermaid_style::parse_svg_number_or_px(value)
    }

    pub(crate) fn stroke_width_css(&self) -> Cow<'_, str> {
        let value = self.stroke_width.trim().trim_end_matches(';').trim_end();
        let number = value.trim_end_matches("!important").trim_end();
        if number.parse::<f64>().is_ok_and(f64::is_finite) {
            Cow::Owned(format!("{number}px{}", &value[number.len()..]))
        } else {
            Cow::Borrowed(value)
        }
    }

    pub(super) fn palette_look(config: &(impl ConfigLookup + ?Sized)) -> String {
        config
            .get("look")
            .and_then(|look| match look {
                Value::String(value) => Some(value.clone()),
                Value::Number(value) => Some(value.to_string()),
                _ => None,
            })
            .filter(|look: &String| {
                !look.is_empty()
                    && look
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            })
            .unwrap_or_else(|| "classic".to_owned())
    }

    pub(super) fn palette_arrays<'a>(
        config: &'a (impl ConfigLookup + ?Sized),
        theme: Option<&str>,
    ) -> Option<(&'a [Value], Option<&'a [Value]>)> {
        if !matches!(theme, Some("redux-color" | "redux-dark-color")) {
            return None;
        }
        let colors = |key: &str| {
            value_at(config, &["themeVariables", key])?
                .as_array()
                .filter(|colors| !colors.is_empty())
                .map(Vec::as_slice)
        };
        Some((colors("borderColorArray")?, colors("bkgColorArray")))
    }

    pub(super) fn node_text_color_source(
        config: &(impl ConfigLookup + ?Sized),
    ) -> (&'static str, Option<&str>) {
        if let Some(color) = value_at(config, &["themeVariables", "nodeTextColor"])
            .and_then(Value::as_str)
            .filter(|color| !color.is_empty())
        {
            ("themeVariables.nodeTextColor", Some(color))
        } else {
            (
                "themeVariables.textColor",
                value_at(config, &["themeVariables", "textColor"]).and_then(Value::as_str),
            )
        }
    }

    pub(crate) fn prepare_class_definitions(
        &mut self,
        definitions: &IndexMap<String, merman_model::families::block::BlockClassDef>,
        work: &OperationWorkMeter,
    ) -> Result<()> {
        use super::{allocation_failed, try_string, try_vec};

        work.charge(definitions.len())?;
        for (key, definition) in definitions {
            work.charge(
                key.len().div_ceil(32)
                    + definition.id.len().div_ceil(32)
                    + definition.styles.len()
                    + definition.text_styles.len(),
            )?;
            for style in definition.styles.iter().chain(&definition.text_styles) {
                work.charge(style.len().div_ceil(32))?;
            }
        }
        self.class_definitions
            .try_reserve(definitions.len())
            .map_err(allocation_failed)?;
        let declarations = |styles: &[String], stroke_width: &mut Option<Option<f64>>| {
            let mut declarations = try_vec(styles.len())?;
            for raw in styles {
                let Some(style) = parse_style_declaration(raw) else {
                    continue;
                };
                if style.property() == "stroke-width" {
                    *stroke_width = Some(style.svg_number_or_px().filter(|width| *width >= 0.0));
                }
                declarations.push((
                    try_string(style.property_source())?,
                    try_string(style.value())?,
                ));
            }
            Ok::<_, super::Error>(declarations)
        };
        for (key, definition) in definitions {
            work.checkpoint(merman_model::OperationPhase::Layout)?;
            let mut stroke_width = None;
            self.class_definitions.insert(
                try_string(key)?,
                BlockClassCssDeclarations {
                    id: try_string(&definition.id)?,
                    shape: declarations(&definition.styles, &mut stroke_width)?,
                    text: declarations(&definition.text_styles, &mut None)?,
                    stroke_width,
                },
            );
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn resolve(
        config: &(impl ConfigLookup + ?Sized),
    ) -> merman_render_core::Result<Self> {
        let root = ResolvedRootConfig::from_config(config);
        Self::resolve_with_root(config, &root)
    }

    pub(crate) fn resolve_with_root(
        config: &(impl ConfigLookup + ?Sized),
        root: &ResolvedRootConfig,
    ) -> merman_render_core::Result<Self> {
        let token = |key: &str, fallback: &str| {
            merman_render_core::config::config_string(config, &["themeVariables", key])
                .unwrap_or_else(|| fallback.to_owned())
        };
        let text_color = token("textColor", "#333");
        let node_text_color = Self::node_text_color_source(config)
            .1
            .unwrap_or("#333")
            .to_owned();
        let main_bkg = token("mainBkg", "#ECECFF");
        let node_border = token("nodeBorder", "#9370DB");
        let line_color = token("lineColor", "#333333");
        let title_color = token("titleColor", &text_color);
        let arrowhead_color = token("arrowheadColor", &line_color);
        let fade = |raw: String, opacity| -> merman_render_core::Result<String> {
            use merman_markup::theme_color::{ColorChannel, ThemeColor, rgba};
            let color = ThemeColor::parse(raw.trim())?;
            Ok(rgba(
                color.channel(ColorChannel::Red),
                color.channel(ColorChannel::Green),
                color.channel(ColorChannel::Blue),
                opacity,
            )?)
        };
        let cluster_bkg = fade(token("clusterBkg", "#ffffde"), 0.5)?;
        let cluster_border = fade(token("clusterBorder", "#aaaa33"), 0.2)?;
        let stroke_width = Self::stroke_width(config);
        let edge_stroke_width_px = Self::parse_stroke_width_px(&stroke_width);
        let palette_look = Self::palette_look(config);
        let palette = Self::palette_arrays(config, root.theme())
            .map(|(borders, backgrounds)| {
                borders
                    .iter()
                    .enumerate()
                    .map(|(i, border)| {
                        let color = |value: &Value| {
                            value
                                .as_str()
                                .map(|value| value.trim().to_owned())
                                .unwrap_or_else(|| value.to_string())
                        };
                        let border = color(border);
                        let background = backgrounds.map(|values| color(&values[i % values.len()]));
                        (border, background)
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(Self {
            class_definitions: IndexMap::new(),
            look_defs: Some(merman_render_core::svg_css::PreparedLookDefs::new(config)),
            text_color,
            node_text_color,
            title_color,
            main_bkg,
            node_border,
            line_color,
            arrowhead_color,
            stroke_width,
            edge_stroke_width_px,
            edge_label_background: token("edgeLabelBackground", "rgba(232,232,232, 0.8)"),
            cluster_bkg,
            cluster_border,
            html_labels: root.html_labels_with(HtmlLabelsPolicy::Effective),
            palette_look,
            palette,
            root_font_family: root
                .font_family_css(FontFamilyPolicy::RootOnlyCssProperty)
                .to_owned(),
            look: root.look().serialized().to_owned(),
            #[cfg(feature = "rough-svg")]
            hand_drawn_seed: root
                .hand_drawn_seed_with(merman_render_core::config::HandDrawnSeedPolicy::JsonNumber),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn class_declarations_preserve_duplicates_order_and_safe_source_spelling() {
        let mut definition = merman_model::families::block::BlockClassDef::default();
        definition.id = "branded".into();
        definition.styles = vec![
            "fill:red".into(),
            "stroke:var(--border)".into(),
            "fill:blue !important".into(),
            "fill:red;stroke:black".into(),
        ];
        definition.text_styles = vec!["COLOR:currentColor".into()];
        let definitions = indexmap::IndexMap::from([("branded".into(), definition)]);
        let mut binding = BlockCssThemeBinding::resolve(&serde_json::json!({})).unwrap();
        binding
            .prepare_class_definitions(
                &definitions,
                &OperationWorkMeter::new(
                    merman_render_core::resources::RenderResourcePolicy::unbounded_for_trusted_input(),
                ),
            )
            .unwrap();
        let class = &binding.class_definitions[0];
        assert_eq!(class.id, "branded");
        assert_eq!(
            class.shape,
            vec![
                ("fill".into(), "red".into()),
                ("stroke".into(), "var(--border)".into()),
                ("fill".into(), "blue".into()),
            ]
        );
        assert_eq!(class.text, vec![("COLOR".into(), "currentColor".into())]);
    }

    #[test]
    fn class_definitions_precharge_all_source_bytes_before_parsing() {
        use merman_render_core::resources::{
            RenderResourcePolicy, ResourceLimitId, ResourceLimitPhase,
        };

        let mut short = merman_model::families::block::BlockClassDef::new("short");
        short.styles.push("fill:red".into());
        let mut long = merman_model::families::block::BlockClassDef::new("long");
        long.styles.push("x".repeat(16_384));
        let definitions = IndexMap::from([("short".into(), short), ("long".into(), long)]);
        let mut binding = BlockCssThemeBinding::resolve(&serde_json::json!({})).unwrap();
        let work = OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 64)
                .unwrap(),
        );
        let error = binding
            .prepare_class_definitions(&definitions, &work)
            .unwrap_err();
        let merman_render_core::Error::ResourceLimitExceeded(error) = error else {
            panic!("expected class source work rejection");
        };
        assert_eq!(error.limit, ResourceLimitId::MaxLayoutWorkUnits.as_str());
        assert_eq!(error.phase, ResourceLimitPhase::LayoutModel);
        assert!(binding.class_definitions.is_empty());
    }

    #[test]
    fn raw_defaults_and_nonfinite_width_do_not_fabricate_native_values() {
        let binding = BlockCssThemeBinding::resolve(&serde_json::json!({
            "themeVariables": {"textColor":"var(--text)", "lineColor":"currentColor", "strokeWidth":"NaNpx", "mainBkg":"var(--node)"}
        })).unwrap();
        assert_eq!(binding.title_color, "var(--text)");
        assert_eq!(binding.node_text_color, "var(--text)");
        assert_eq!(binding.arrowhead_color, "currentColor");
        assert_eq!(binding.main_bkg, "var(--node)");
        assert_eq!(binding.stroke_width, "NaNpx");
        assert_eq!(binding.edge_stroke_width_px, None);
        assert!(
            BlockCssThemeBinding::resolve(
                &serde_json::json!({"themeVariables":{"clusterBkg":"var(--cluster)"}})
            )
            .is_err()
        );
    }

    #[test]
    fn palette_keeps_numeric_values_cycles_backgrounds_and_sanitizes_look() {
        let binding = BlockCssThemeBinding::resolve(&serde_json::json!({
            "theme":"redux-color", "look":7,
            "themeVariables":{"borderColorArray":[" red ",12],"bkgColorArray":[" transparent "]}
        }))
        .unwrap();
        assert_eq!(binding.palette_look, "7");
        assert_eq!(
            binding.palette,
            [
                ("red".to_owned(), Some("transparent".to_owned())),
                ("12".to_owned(), Some("transparent".to_owned()))
            ]
        );
        let unsafe_look = BlockCssThemeBinding::resolve(&serde_json::json!({"theme":"redux-color","look":"x\"] .node","themeVariables":{"borderColorArray":["red"]}})).unwrap();
        assert_eq!(unsafe_look.palette_look, "classic");
        assert_eq!(unsafe_look.palette[0].1, None);
    }
}
