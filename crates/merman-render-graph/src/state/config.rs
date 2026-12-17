//! Shared helpers for state diagram layout.

use super::StateNode;
#[cfg(feature = "layout-shoal")]
use merman_model::presentation::PresentationConfig;
#[cfg(any(feature = "rough-svg", feature = "layout-shoal", test))]
use merman_render_core::config::HandDrawnSeedPolicy;
use merman_render_core::config::{ConfigLookup, ResolvedRootConfig, config_f64, config_f64_css_px};
#[cfg(feature = "layout-shoal")]
use merman_render_core::graph_layout::ResolvedMetric;
use merman_render_core::graph_layout::{Direction, direction_from_rank};
use merman_render_core::text::WrapMode;
use serde_json::Value;

const DEFAULT_STATE_NODE_SPACING: f64 = 50.0;
const DEFAULT_STATE_RANK_SPACING: f64 = 50.0;
const DEFAULT_STATE_PADDING: f64 = 8.0;
const DEFAULT_STATE_TITLE_TOP_MARGIN: f64 = 25.0;
// Mermaid state defaults set minNodeWidth to 120 in config.schema.yaml.
const DEFAULT_STATE_LABEL_MIN_WIDTH: f64 = 120.0;
const DEFAULT_HTML_LABEL_WRAPPING_WIDTH: f64 = 200.0;

pub fn state_node_is_effective_group(n: &StateNode) -> bool {
    n.is_group && n.shape != "note"
}

pub fn normalize_dir(direction: &str) -> String {
    match direction.trim().to_uppercase().as_str() {
        "TB" | "TD" => "TB".to_string(),
        "BT" => "BT".to_string(),
        "LR" => "LR".to_string(),
        "RL" => "RL".to_string(),
        other => other.to_string(),
    }
}

pub(super) fn decode_html_entities_once(text: &str) -> std::borrow::Cow<'_, str> {
    if text.contains('ﬂ') || text.contains('¶') || text.contains('#') {
        return merman_model::text::decode_mermaid_entities_to_unicode(text);
    }

    fn decode_html_entity(entity: &str) -> Option<char> {
        match entity {
            "nbsp" => Some(' '),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "#39" => Some('\''),
            "colon" => Some(':'),
            "equals" => Some('='),
            _ => {
                if let Some(hex) = entity
                    .strip_prefix("#x")
                    .or_else(|| entity.strip_prefix("#X"))
                {
                    u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
                } else if let Some(dec) = entity.strip_prefix('#') {
                    dec.parse::<u32>().ok().and_then(char::from_u32)
                } else {
                    None
                }
            }
        }
    }

    if !text.contains('&') {
        return std::borrow::Cow::Borrowed(text);
    }

    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    while let Some(rel) = text[i..].find('&') {
        let amp = i + rel;
        out.push_str(&text[i..amp]);
        let tail = &text[amp + 1..];
        if let Some(semi_rel) = tail.find(';') {
            let semi = amp + 1 + semi_rel;
            let entity = &text[amp + 1..semi];
            if let Some(decoded) = decode_html_entity(entity) {
                out.push(decoded);
            } else {
                out.push_str(&text[amp..=semi]);
            }
            i = semi + 1;
            continue;
        }
        out.push('&');
        i = amp + 1;
    }
    out.push_str(&text[i..]);
    std::borrow::Cow::Owned(out)
}

pub struct StateConfigView<'a> {
    effective_config: &'a dyn ConfigLookup,
    root: ResolvedRootConfig,
    flowchart_config: &'a Value,
    state_config: &'a Value,
}

impl<'a> StateConfigView<'a> {
    pub fn new(effective_config: &'a dyn ConfigLookup) -> Self {
        Self {
            effective_config,
            root: ResolvedRootConfig::from_config(effective_config),
            flowchart_config: effective_config.get("flowchart").unwrap_or(&Value::Null),
            state_config: effective_config.get("state").unwrap_or(&Value::Null),
        }
    }

    pub fn layout_settings(
        &self,
        direction: &str,
        compatibility: &super::StateCompatibilityPlan,
    ) -> StateLayoutSettings {
        let html_labels = compatibility.html_labels();
        let [padding_scale, node_scale, rank_scale] = compatibility.native_layout_scale;
        StateLayoutSettings {
            direction: direction_from_rank(direction),
            node_spacing: self.layout_spacing("nodeSpacing", DEFAULT_STATE_NODE_SPACING)
                * node_scale,
            rank_spacing: self.layout_spacing("rankSpacing", DEFAULT_STATE_RANK_SPACING)
                * rank_scale,
            html_labels,
            wrap_mode: state_wrap_mode(html_labels),
            wrapping_width: self.html_label_wrapping_width(),
            state_padding: self.state_padding() * padding_scale,
            label_min_width: self.state_label_min_width(),
        }
    }

    pub(crate) fn render_settings(
        &self,
        compatibility: &super::StateCompatibilityPlan,
    ) -> StateRenderSettings {
        let html_labels = compatibility.html_labels();
        StateRenderSettings {
            use_max_width: self
                .state_config
                .get("useMaxWidth")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            title_top_margin: self.title_top_margin(),
            diagram_look: compatibility.diagram_look().to_string(),
            #[cfg(any(feature = "rough-svg", feature = "layout-shoal", test))]
            hand_drawn_seed: self
                .root
                .hand_drawn_seed_or_zero(HandDrawnSeedPolicy::JsonNumber),
            html_labels,
            html_label_wrapping_width: self.html_label_wrapping_width(),
            label_min_width: self.state_label_min_width(),
            state_padding: self.state_padding() * compatibility.native_layout_scale[0],
            security_level_loose: self.root.is_security_level_loose(),
            navigation_security: self.root.navigation_security(),
        }
    }

    pub(crate) fn title_top_margin(&self) -> f64 {
        self.state_compat_f64("titleTopMargin")
            .unwrap_or(DEFAULT_STATE_TITLE_TOP_MARGIN)
            .max(0.0)
    }

    pub(crate) fn state_label_min_width(&self) -> f64 {
        self.state_compat_f64("minNodeWidth")
            .unwrap_or(DEFAULT_STATE_LABEL_MIN_WIDTH)
            .max(0.0)
    }

    pub(crate) fn html_label_wrapping_width(&self) -> f64 {
        config_f64_css_px(self.state_config, &["wrappingWidth"])
            .filter(|width| *width != 0.0)
            .or_else(|| config_f64_css_px(self.flowchart_config, &["wrappingWidth"]))
            .unwrap_or(DEFAULT_HTML_LABEL_WRAPPING_WIDTH)
            .max(0.0)
    }

    pub(crate) fn state_padding(&self) -> f64 {
        self.state_compat_f64("padding")
            .unwrap_or(DEFAULT_STATE_PADDING)
            .max(0.0)
    }

    fn root_compat_f64(&self, key: &str) -> Option<f64> {
        config_f64(self.effective_config, &[key])
    }

    fn flowchart_compat_f64(&self, key: &str) -> Option<f64> {
        config_f64(self.flowchart_config, &[key])
    }

    fn state_compat_f64(&self, key: &str) -> Option<f64> {
        config_f64(self.state_config, &[key])
    }

    fn layout_spacing(&self, key: &str, default: f64) -> f64 {
        let renderer_spacing = self
            .state_compat_f64(key)
            .filter(|value| *value != 0.0)
            .unwrap_or(default);
        [
            self.root_compat_f64(key),
            Some(renderer_spacing),
            self.flowchart_compat_f64(key),
        ]
        .into_iter()
        .flatten()
        .find(|value| *value != 0.0)
        .unwrap_or(default)
    }

    #[cfg(feature = "layout-shoal")]
    pub fn shoal_spacing(
        &self,
        config: &PresentationConfig,
        defaults: [f64; 2],
        density: f64,
        classic: bool,
    ) -> [ResolvedMetric; 2] {
        let resolve = |key, nested_key, flow_key, fallback, default| {
            let owned = |path| config.explicit_config_owns_path(path);
            if classic && [key, nested_key, flow_key].into_iter().any(owned) {
                return ResolvedMetric::new(self.layout_spacing(key, fallback), true);
            }
            [
                (key, self.root_compat_f64(key)),
                (nested_key, self.state_compat_f64(key)),
            ]
            .into_iter()
            .find_map(|(path, value)| {
                value
                    .filter(|&value| value != 0.0)
                    .map(|value| (path, value))
            })
            .filter(|(path, _)| owned(path))
            .map_or_else(
                || ResolvedMetric::new(default, false).scaled(density),
                |(_, value)| ResolvedMetric::new(value, true),
            )
        };
        [
            resolve(
                "nodeSpacing",
                "state.nodeSpacing",
                "flowchart.nodeSpacing",
                DEFAULT_STATE_NODE_SPACING,
                defaults[0],
            ),
            resolve(
                "rankSpacing",
                "state.rankSpacing",
                "flowchart.rankSpacing",
                DEFAULT_STATE_RANK_SPACING,
                defaults[1],
            ),
        ]
    }
}

pub struct StateLayoutSettings {
    pub direction: Direction,
    pub node_spacing: f64,
    pub rank_spacing: f64,
    pub(super) html_labels: bool,
    pub wrap_mode: WrapMode,
    pub wrapping_width: f64,
    pub state_padding: f64,
    pub(super) label_min_width: f64,
}

pub(crate) struct StateRenderSettings {
    pub(crate) use_max_width: bool,
    pub(crate) title_top_margin: f64,
    pub(crate) diagram_look: String,
    #[cfg(any(feature = "rough-svg", feature = "layout-shoal", test))]
    pub(crate) hand_drawn_seed: f64,
    pub(crate) html_labels: bool,
    pub(crate) html_label_wrapping_width: f64,
    pub(crate) label_min_width: f64,
    pub(crate) state_padding: f64,
    pub(crate) security_level_loose: bool,
    pub(crate) navigation_security: merman_render_core::svg_security::MermaidNavigationSecurity,
}

fn state_wrap_mode(html_labels: bool) -> WrapMode {
    if html_labels {
        WrapMode::HtmlLike
    } else {
        WrapMode::SvgLike
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::StateCompatibilityPlan;
    use merman_model::family::DiagramFamilyId;
    use merman_model::presentation::PresentationConfig;
    use merman_model::resources::InputResourcePolicy;
    use merman_model::{MermaidConfig, OperationControl};
    use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};
    use serde_json::json;

    fn compatibility(config: &Value) -> super::super::StateCompatibilityPlan {
        super::super::StateCompatibilityPlan::from_value(config)
    }

    #[test]
    fn state_layout_and_paint_borrow_section_backed_configuration() {
        let base = MermaidConfig::from_value(json!({
            "theme": "redux-dark-color",
            "look": "neo",
            "themeVariables": {
                "borderColorArray": [" red ", 12],
                "bkgColorArray": [" var(--tint) "],
                "strokeWidth": 0
            },
            "flowchart": {"htmlLabels": false, "wrappingWidth": "208px"},
            "state": {"padding": "12", "minNodeWidth": 0, "wrappingWidth": 0}
        }));
        let mut sections = base.clone().with_shared_sections();
        sections.set_value("state.nodeSpacing", json!(64));
        let control = OperationControl::new();
        let config = PresentationConfig::from_config_controlled(
            sections,
            &InputResourcePolicy::default(),
            &control,
        )
        .unwrap()
        .unwrap();
        let classic = StateCompatibilityPlan::from_config(&config);
        let raw = StateConfigView::new(&config);
        let layout = raw.layout_settings("LR", &classic);
        assert_eq!(classic.diagram_look(), "neo");
        assert_eq!(classic.redux_palette[1].0, "12");
        assert_eq!(classic.redux_palette[1].1.as_deref(), Some("var(--tint)"));
        assert_eq!(layout.node_spacing, 64.0);
        assert_eq!(layout.state_padding, 12.0);
        assert_eq!(layout.label_min_width, 0.0);
        assert_eq!(layout.wrapping_width, 208.0);
        assert_eq!(layout.wrap_mode, WrapMode::SvgLike);

        let masked = config
            .without_native_theme_keys_controlled(&control)
            .unwrap()
            .unwrap();
        let masked_view = StateConfigView::new(&masked);
        assert!(std::ptr::eq(
            masked_view.flowchart_config,
            base.get("flowchart").unwrap()
        ));
        assert!(std::ptr::eq(masked_view.state_config, raw.state_config));
        let theme = ThemeCompiler::new()
            .compile_preset(BuiltinPreset::Monograph, None)
            .unwrap();
        let native = StateCompatibilityPlan::from_native(
            theme.family(DiagramFamilyId::STATE.as_str()),
            &masked,
            None,
        );
        let render = masked_view.render_settings(&native);
        assert_eq!(render.diagram_look, "neo");
        assert!(!render.html_labels);
        assert_eq!(render.html_label_wrapping_width, 208.0);
        assert!(native.redux_palette.is_empty());
    }

    #[test]
    fn state_html_label_wrapping_width_honors_number_and_px_string() {
        let state_override =
            json!({"state": {"wrappingWidth": 120}, "flowchart": {"wrappingWidth": 320}});
        assert_eq!(
            StateConfigView::new(&state_override).html_label_wrapping_width(),
            120.0
        );

        let numeric = json!({
            "flowchart": {
                "wrappingWidth": 320
            }
        });
        assert_eq!(
            StateConfigView::new(&numeric).html_label_wrapping_width(),
            320.0
        );

        let px_string = json!({
            "flowchart": {
                "wrappingWidth": "280px"
            }
        });
        assert_eq!(
            StateConfigView::new(&px_string).html_label_wrapping_width(),
            280.0
        );

        let fallback = json!({});
        assert_eq!(
            StateConfigView::new(&fallback).html_label_wrapping_width(),
            200.0
        );
    }

    #[test]
    fn state_layout_settings_use_root_html_labels_before_deprecated_flowchart_fallback() {
        let root_false = json!({
            "htmlLabels": false,
            "flowchart": { "htmlLabels": true }
        });
        let settings =
            StateConfigView::new(&root_false).layout_settings("TB", &compatibility(&root_false));
        assert!(!settings.html_labels);
        assert_eq!(settings.wrap_mode, WrapMode::SvgLike);

        let root_true = json!({
            "htmlLabels": true,
            "flowchart": { "htmlLabels": false }
        });
        let settings =
            StateConfigView::new(&root_true).layout_settings("TB", &compatibility(&root_true));
        assert!(settings.html_labels);
        assert_eq!(settings.wrap_mode, WrapMode::HtmlLike);

        let deprecated_false = json!({
            "flowchart": { "htmlLabels": false }
        });
        let settings = StateConfigView::new(&deprecated_false)
            .layout_settings("TB", &compatibility(&deprecated_false));
        assert!(!settings.html_labels);
        assert_eq!(settings.wrap_mode, WrapMode::SvgLike);
    }

    #[test]
    fn state_layout_settings_project_direction_spacing_wrap_and_padding() {
        let cfg = json!({
            "flowchart": {
                "htmlLabels": false,
                "wrappingWidth": "260px"
            },
            "state": {
                "nodeSpacing": "70",
                "rankSpacing": 80,
                "padding": "9"
            }
        });

        let settings = StateConfigView::new(&cfg).layout_settings("LR", &compatibility(&cfg));

        assert_eq!(settings.direction, Direction::Right);
        assert_eq!(settings.node_spacing, 70.0);
        assert_eq!(settings.rank_spacing, 80.0);
        assert_eq!(settings.wrap_mode, WrapMode::SvgLike);
        assert_eq!(settings.wrapping_width, 260.0);
        assert_eq!(settings.state_padding, 9.0);
    }

    #[test]
    fn state_layout_settings_use_root_spacing_before_renderer_spacing() {
        let cfg = json!({
            "nodeSpacing": 90,
            "rankSpacing": "91",
            "state": {
                "nodeSpacing": 70,
                "rankSpacing": 80
            },
            "flowchart": {
                "nodeSpacing": 11,
                "rankSpacing": 12
            }
        });
        let settings = StateConfigView::new(&cfg).layout_settings("TB", &compatibility(&cfg));

        assert_eq!(settings.node_spacing, 90.0);
        assert_eq!(settings.rank_spacing, 91.0);
    }

    #[test]
    fn state_min_node_width_uses_mermaid_default_but_preserves_explicit_zero() {
        assert_eq!(
            StateConfigView::new(&json!({})).state_label_min_width(),
            120.0
        );
        assert_eq!(
            StateConfigView::new(&json!({"state": {"minNodeWidth": 0}})).state_label_min_width(),
            0.0
        );
        assert_eq!(
            StateConfigView::new(&json!({"state": {"minNodeWidth": 132}})).state_label_min_width(),
            132.0
        );
    }

    #[test]
    fn state_render_settings_project_svg_only_config() {
        let cfg = json!({
            "look": "neo",
            "handDrawnSeed": 42,
            "securityLevel": "loose",
            "htmlLabels": false,
            "flowchart": {
                "wrappingWidth": 0
            },
            "state": {
                "padding": "-4",
                "titleTopMargin": "-8"
            }
        });

        let settings = StateConfigView::new(&cfg).render_settings(&compatibility(&cfg));

        assert_eq!(settings.diagram_look, "neo");
        assert_eq!(settings.hand_drawn_seed, 42.0);
        assert!(!settings.html_labels);
        assert!(settings.security_level_loose);
        assert_eq!(settings.html_label_wrapping_width, 0.0);
        assert_eq!(settings.state_padding, 0.0);
        assert_eq!(settings.title_top_margin, 0.0);
    }

    #[test]
    fn state_layout_and_render_settings_take_look_and_html_labels_from_compatibility_plan() {
        let raw = json!({
            "look": "classic",
            "htmlLabels": true,
        });
        let compatibility = super::super::StateCompatibilityPlan::from_value(&json!({
            "look": "handDrawn",
            "htmlLabels": false,
        }));

        let layout = StateConfigView::new(&raw).layout_settings("TB", &compatibility);
        let render = StateConfigView::new(&raw).render_settings(&compatibility);

        assert_eq!(layout.html_labels, compatibility.html_labels());
        assert_eq!(layout.wrap_mode, WrapMode::SvgLike);
        assert_eq!(render.diagram_look, compatibility.diagram_look());
        assert_eq!(render.html_labels, compatibility.html_labels());
    }

    #[test]
    fn state_entity_decode_handles_mermaid_placeholders_and_colon_entity() {
        assert_eq!(
            super::decode_html_entities_once("test({ fooﬂ°colon¶ß 'far' })"),
            "test({ foo: 'far' })"
        );
        assert_eq!(
            super::decode_html_entities_once("test({ foo&colon; 'far' })"),
            "test({ foo: 'far' })"
        );
    }
}
