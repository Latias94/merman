use std::borrow::Cow;

use merman_model::presentation::PresentationConfig;
use merman_render_core::config::{
    ConfigLookup, FontFamilyPolicy, HandDrawnSeedPolicy, HtmlLabelsPolicy, ResolvedRootConfig,
    config_bool, config_f64, config_f64_explicit_css_absolute_px, config_string,
};
use merman_render_core::text::{TextStyle, WrapMode};
use merman_theme_contract::v2::Density;
use serde_json::Value;

const DEFAULT_CLASS_FONT_FAMILY: &str = "\"trebuchet ms\", verdana, arial, sans-serif";
const DEFAULT_CLASS_HTML_CALC_FONT_FAMILY: &str = "\"trebuchet ms\", verdana, arial, sans-serif;";

pub(super) struct ClassConfigView<'a, Config: ConfigLookup + ?Sized> {
    effective_config: &'a Config,
    root: Cow<'a, ResolvedRootConfig>,
    flowchart_config: &'a Value,
    class_config: &'a Value,
    state_config: &'a Value,
    theme_variables: &'a Value,
}

impl<'a, Config: ConfigLookup + ?Sized> ClassConfigView<'a, Config> {
    pub(super) fn new(effective_config: &'a Config) -> Self {
        Self {
            effective_config,
            root: Cow::Owned(ResolvedRootConfig::from_config(effective_config)),
            flowchart_config: effective_config.get("flowchart").unwrap_or(&Value::Null),
            class_config: effective_config.get("class").unwrap_or(&Value::Null),
            state_config: effective_config.get("state").unwrap_or(&Value::Null),
            theme_variables: effective_config
                .get("themeVariables")
                .unwrap_or(&Value::Null),
        }
    }

    pub(super) fn with_root(effective_config: &'a Config, root: &'a ResolvedRootConfig) -> Self {
        Self {
            effective_config,
            root: Cow::Borrowed(root),
            flowchart_config: effective_config.get("flowchart").unwrap_or(&Value::Null),
            class_config: effective_config.get("class").unwrap_or(&Value::Null),
            state_config: effective_config.get("state").unwrap_or(&Value::Null),
            theme_variables: effective_config
                .get("themeVariables")
                .unwrap_or(&Value::Null),
        }
    }

    fn class_bool(&self, key: &str) -> Option<bool> {
        config_bool(self.class_config, &[key])
    }

    fn render_use_max_width(&self) -> bool {
        config_bool(self.state_config, &["useMaxWidth"]).unwrap_or(true)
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

    fn class_compat_f64(&self, key: &str) -> Option<f64> {
        config_f64(self.class_config, &[key])
    }

    fn class_json_number(&self, key: &str) -> Option<f64> {
        self.class_config.get(key).and_then(Value::as_f64)
    }

    fn theme_string(&self, key: &str) -> Option<String> {
        config_string(self.theme_variables, &[key])
    }

    fn layout_settings(&self) -> ClassLayoutSettings {
        let nodesep = self.layout_spacing("nodeSpacing");
        let ranksep = self.layout_spacing("rankSpacing");

        let node_html_labels = self.render_diagram_html_labels();
        let edge_html_labels = self.render_edge_html_labels();
        let wrap_mode_node = class_wrap_mode(node_html_labels);
        let wrap_mode_label = class_wrap_mode(edge_html_labels);
        let text_style = self.render_text_style(self.render_font_size());
        let html_calc_text_style = self.html_calculate_text_style();

        ClassLayoutSettings {
            nodesep,
            ranksep,
            wrap_mode_node,
            wrap_mode_label,
            wrap_mode_note: wrap_mode_node,
            class_padding: self.class_compat_f64("padding").unwrap_or(12.0),
            // ClassDB.getData uses class.padding ?? 16 for namespace containers.
            namespace_padding: self.class_compat_f64("padding").unwrap_or(16.0),
            // ClassDB gives notes their own per-side padding, consumed twice by note.ts.
            note_padding: self.class_compat_f64("padding").unwrap_or(6.0),
            hide_empty_members_box: self.class_bool("hideEmptyMembersBox").unwrap_or(false),
            text_style,
            html_calc_text_style,
            wrap_probe_font_size: self.wrap_probe_font_size(),
            title_margin_top: config_f64(self.flowchart_config, &["subGraphTitleMargin", "top"])
                .unwrap_or(0.0),
            title_margin_bottom: config_f64(
                self.flowchart_config,
                &["subGraphTitleMargin", "bottom"],
            )
            .unwrap_or(0.0),
        }
    }

    fn layout_spacing(&self, key: &str) -> f64 {
        let renderer_spacing = self
            .state_compat_f64(key)
            .filter(|value| *value != 0.0)
            .unwrap_or(50.0);
        [
            self.root_compat_f64(key),
            Some(renderer_spacing),
            self.flowchart_compat_f64(key),
        ]
        .into_iter()
        .flatten()
        .find(|value| *value != 0.0)
        .unwrap_or(50.0)
    }

    fn html_calculate_text_style(&self) -> TextStyle {
        TextStyle {
            font_family: config_string(self.effective_config, &["fontFamily"])
                .or_else(|| Some(DEFAULT_CLASS_HTML_CALC_FONT_FAMILY.to_string())),
            font_size: self.root.root_font_size_css_px().unwrap_or(16.0).max(1.0),
            font_weight: None,
            font_style: None,
        }
    }

    fn interface_wrapping_width(&self) -> f64 {
        self.flowchart_compat_f64("wrappingWidth")
            .filter(|width| width.is_finite() && *width > 0.0)
            .unwrap_or(merman_render_core::text::MERMAID_CREATE_TEXT_DEFAULT_WIDTH_PX)
    }

    fn render_diagram_html_labels(&self) -> bool {
        self.root
            .html_labels_with(HtmlLabelsPolicy::RootDefaultTrue)
    }

    fn render_edge_html_labels(&self) -> bool {
        self.root.html_labels_with(HtmlLabelsPolicy::Effective)
    }

    fn render_font_size(&self) -> f64 {
        // HTML labels inherit the same root SVG theme font size as SVG labels.
        config_f64_explicit_css_absolute_px(self.theme_variables, &["fontSize"])
            .filter(|size| *size >= 0.0)
            .or_else(|| {
                merman_render_core::config::config_css_number_or_string(
                    self.theme_variables,
                    &["fontSize"],
                )
                .as_deref()
                .is_some_and(merman_render_core::mermaid_style::css_font_size_is_zero)
                .then_some(0.0)
            })
            .unwrap_or(16.0)
    }

    fn wrap_probe_font_size(&self) -> f64 {
        self.root
            .root_font_size_number_px()
            .unwrap_or(16.0)
            .max(1.0)
    }

    fn render_class_padding(&self) -> f64 {
        self.class_json_number("padding").unwrap_or(12.0).max(0.0)
    }

    fn render_text_style(&self, font_size: f64) -> TextStyle {
        TextStyle {
            font_family: self.text_font_family(),
            font_size,
            font_weight: None,
            font_style: None,
        }
    }

    fn diagram_look(&self) -> String {
        self.root.look().as_str().to_string()
    }

    fn text_font_family(&self) -> Option<String> {
        config_string(self.effective_config, &["fontFamily"])
            .or_else(|| self.theme_string("fontFamily"))
            .or_else(|| Some(DEFAULT_CLASS_FONT_FAMILY.to_string()))
    }

    pub(super) fn layout_font_family_css(&self) -> String {
        if let Some((font, _)) = self
            .root
            .font_family_source(FontFamilyPolicy::RootThenTheme)
        {
            return font.to_owned();
        }
        if config_string(self.effective_config, &["fontFamily"]).is_some()
            || self.theme_string("fontFamily").is_some()
        {
            DEFAULT_CLASS_FONT_FAMILY.to_string()
        } else {
            merman_render_core::config::MERMAID_DEFAULT_FONT_FAMILY_CSS.to_string()
        }
    }
}

/// Operation-owned configuration shared by layout and terminal SVG emission.
#[derive(Debug)]
pub struct ClassRenderConfig {
    layout: ClassLayoutSettings,
    pub(crate) native_style: Option<super::ClassNativeStyle>,
    /// Shoal and Theme v2 share native source styling and terminal math behavior.
    pub(super) uses_native_rendering: bool,
    #[cfg(feature = "layout-shoal")]
    pub(super) relation_stroke_width: f64,
    pub(crate) diagram_use_html_labels: bool,
    pub(crate) edge_use_html_labels: bool,
    pub(crate) label_ink: String,
    pub(crate) line_height: f64,
    pub(crate) class_padding: f64,
    pub(crate) viewport_padding: f64,
    pub(crate) use_max_width: bool,
    pub(crate) security_level_loose: bool,
    pub(crate) navigation_security: merman_render_core::svg_security::MermaidNavigationSecurity,
    pub(crate) look: String,
    pub(crate) interface_wrapping_width: f64,
    pub(crate) hand_drawn_seed: Option<f64>,
}

impl ClassRenderConfig {
    pub fn resolve(
        effective_config: &PresentationConfig,
        typography: &super::ClassTextThemePlan,
    ) -> Self {
        let root = ResolvedRootConfig::from_presentation(effective_config);
        let config = ClassConfigView::with_root(effective_config, &root);
        let mut layout = config.layout_settings();
        typography
            .apply_layout_text_styles(&mut layout.text_style, &mut layout.html_calc_text_style);
        let line_height = layout.text_style.font_size * 1.5;
        let diagram_use_html_labels = matches!(layout.wrap_mode_node, WrapMode::HtmlLike);
        let edge_use_html_labels = matches!(layout.wrap_mode_label, WrapMode::HtmlLike);
        Self {
            layout,
            native_style: None,
            uses_native_rendering: false,
            #[cfg(feature = "layout-shoal")]
            relation_stroke_width: 1.0,
            diagram_use_html_labels,
            edge_use_html_labels,
            label_ink: typography.css_binding().class_text.clone(),
            line_height,
            class_padding: config.render_class_padding(),
            // The unified Class renderer passes a fixed padding to setupViewPortForSVG.
            viewport_padding: 8.0,
            use_max_width: config.render_use_max_width(),
            security_level_loose: root.is_security_level_loose(),
            navigation_security: root.navigation_security(),
            look: config.diagram_look(),
            interface_wrapping_width: config.interface_wrapping_width(),
            hand_drawn_seed: root.hand_drawn_seed_with(HandDrawnSeedPolicy::JsonNumber),
        }
    }

    pub fn with_native_style(
        mut self,
        native: &merman_theme_contract::v2::FamilyTheme,
        config: &PresentationConfig,
    ) -> Self {
        self.uses_native_rendering = true;
        if !config.explicit_config_owns_path("fontSize")
            && !config.explicit_config_owns_path("themeVariables.fontSize")
        {
            self.layout.text_style.font_size = native.typography.base_size_px;
            self.layout.html_calc_text_style.font_size = native.typography.base_size_px;
            self.layout.wrap_probe_font_size = native.typography.base_size_px;
            self.line_height = native.typography.base_size_px * 1.5;
        }
        if !config.explicit_config_owns_path("class.padding") {
            let scale = match native.form.density {
                Density::Compact => 0.85,
                Density::Balanced => 1.0,
                Density::Airy => 1.25,
            };
            self.layout.class_padding *= scale;
            self.class_padding *= scale;
        }
        self.native_style = Some(super::ClassNativeStyle::resolve(
            native,
            config,
            self.text_style(),
        ));
        self
    }

    pub(crate) fn code_text_style(&self) -> &TextStyle {
        self.native_style
            .as_ref()
            .map_or(self.text_style(), |native| &native.code_style)
    }

    pub const fn hand_drawn_seed(&self) -> Option<f64> {
        self.hand_drawn_seed
    }

    #[cfg(feature = "layout-shoal")]
    pub fn uses_neo_look(&self) -> bool {
        self.look == "neo"
    }

    #[doc(hidden)]
    #[cfg(feature = "layout-shoal")]
    pub fn relation_stroke_width(&self) -> f64 {
        self.relation_stroke_width
    }

    #[doc(hidden)]
    #[cfg(feature = "layout-shoal")]
    pub const fn viewport_padding(&self) -> f64 {
        self.viewport_padding
    }

    pub const fn layout_settings(&self) -> &ClassLayoutSettings {
        &self.layout
    }

    pub(crate) const fn text_style(&self) -> &TextStyle {
        &self.layout.text_style
    }

    pub(crate) const fn html_calc_text_style(&self) -> &TextStyle {
        &self.layout.html_calc_text_style
    }

    pub(crate) const fn wrap_probe_font_size(&self) -> f64 {
        self.layout.wrap_probe_font_size
    }

    pub(crate) const fn hide_empty_members_box(&self) -> bool {
        self.layout.hide_empty_members_box
    }
}

#[derive(Debug)]
pub struct ClassLayoutSettings {
    pub nodesep: f64,
    pub ranksep: f64,
    pub wrap_mode_node: WrapMode,
    pub wrap_mode_label: WrapMode,
    pub wrap_mode_note: WrapMode,
    pub class_padding: f64,
    pub namespace_padding: f64,
    pub note_padding: f64,
    pub hide_empty_members_box: bool,
    pub text_style: TextStyle,
    pub html_calc_text_style: TextStyle,
    pub wrap_probe_font_size: f64,
    pub title_margin_top: f64,
    pub title_margin_bottom: f64,
}

fn class_wrap_mode(html_labels: bool) -> WrapMode {
    if html_labels {
        WrapMode::HtmlLike
    } else {
        WrapMode::SvgLike
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::class::{ClassRelationThemePlan, ClassTextThemePlan};
    use merman_model::family::DiagramFamilyId;
    use merman_model::presentation::FrozenPresentationConfigParts;
    use merman_model::resources::InputResourcePolicy;
    use merman_model::{MermaidConfig, OperationControl};
    use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};
    use serde_json::json;
    use std::{collections::BTreeSet, sync::Arc};

    #[test]
    fn class_preparation_borrows_section_backed_native_theme_mask() {
        let base = MermaidConfig::from_value(json!({
            "theme": "redux-dark-color",
            "fontFamily": "Author Sans",
            "fontSize": "18",
            "themeVariables": {
                "fontSize": "24px",
                "strokeWidth": "2.5px",
                "bkgColorArray": [" transparent "],
                "borderColorArray": ["var(--class-border)"]
            },
            "look": "handDrawn",
            "flowchart": {"htmlLabels": false, "subGraphTitleMargin": {"top": "3"}},
            "class": {"padding": "30"},
            "state": {"useMaxWidth": false}
        }));
        let mut sections = base.clone().with_shared_sections();
        sections.set_value("flowchart.wrappingWidth", json!("210"));
        let control = OperationControl::new();
        let source = PresentationConfig::try_from_frozen_parts_controlled(
            FrozenPresentationConfigParts::new(sections).with_explicit_config_paths(Arc::new(
                BTreeSet::from([
                    Arc::from("class.padding"),
                    Arc::from("fontFamily"),
                    Arc::from("fontSize"),
                    Arc::from("themeVariables"),
                ]),
            )),
            &InputResourcePolicy::default(),
            &control,
        )
        .unwrap()
        .unwrap();
        let masked = source
            .without_native_theme_keys_controlled(&control)
            .unwrap()
            .unwrap();
        let view = ClassConfigView::new(&masked);
        assert!(std::ptr::eq(view.class_config, base.get("class").unwrap()));
        assert!(std::ptr::eq(
            view.flowchart_config,
            source.get("flowchart").unwrap()
        ));
        assert!(!std::ptr::eq(
            view.flowchart_config,
            base.get("flowchart").unwrap()
        ));

        let compatibility = ClassTextThemePlan::resolve(None, &source);
        let relations = ClassRelationThemePlan::resolve(None, &source, None);
        assert_eq!(compatibility.common_css().font_size_css(), "24px");
        assert_eq!(
            compatibility.css_binding().palette,
            vec![(
                "var(--class-border)".to_owned(),
                Some("transparent".to_owned())
            )]
        );
        assert_eq!(relations.relation_width().css(), "2.5px");
        assert_eq!(relations.relation_width().paint_width(), Some(2.5));

        let theme = ThemeCompiler::new()
            .compile_preset(BuiltinPreset::Monograph, None)
            .unwrap();
        let native = theme.family(DiagramFamilyId::CLASS.as_str());
        let typography = ClassTextThemePlan::resolve(Some(native), &masked);
        let prepared =
            ClassRenderConfig::resolve(&masked, &typography).with_native_style(native, &masked);
        assert_eq!(
            prepared.text_style().font_size,
            native.typography.base_size_px
        );
        assert_eq!(
            prepared.text_style().font_family.as_deref(),
            Some(
                merman_render_core::mermaid_style::font_family_css(
                    native.typography.stack(native.typography.body_family),
                )
                .as_str()
            )
        );
        assert_eq!(prepared.layout_settings().class_padding, 30.0);
        assert_eq!(prepared.class_padding, 12.0);
        assert_eq!(prepared.layout_settings().title_margin_top, 3.0);
        assert_eq!(prepared.interface_wrapping_width, 210.0);
        assert!(prepared.diagram_use_html_labels);
        assert!(!prepared.edge_use_html_labels);
        assert!(!prepared.use_max_width);
        assert_eq!(prepared.look, "handDrawn");
    }

    #[test]
    fn prepared_config_preserves_font_probe_and_padding_domains() {
        let source = crate::test_support::presentation_config(json!({
            "fontFamily": "Root Sans, monospace",
            "fontSize": "18",
            "htmlLabels": false,
            "themeVariables": { "fontFamily": "Theme Sans, sans-serif", "fontSize": "24px" },
            "flowchart": { "htmlLabels": true, "wrappingWidth": "210", "diagramPadding": "20" },
            "class": { "padding": "30", "hideEmptyMembersBox": true },
            "look": "neo"
        }));
        let typography = super::super::ClassTextThemePlan::resolve(None, &source);
        let config = ClassRenderConfig::resolve(&source, &typography);
        assert_eq!(
            config.text_style().font_family.as_deref(),
            Some("Theme Sans,sans-serif")
        );
        assert_eq!(
            config.html_calc_text_style().font_family.as_deref(),
            Some("Root Sans,monospace")
        );
        assert!(std::ptr::eq(
            config.text_style(),
            &config.layout_settings().text_style
        ));
        assert!(std::ptr::eq(
            config.html_calc_text_style(),
            &config.layout_settings().html_calc_text_style
        ));
        assert_eq!(config.text_style().font_size, 24.0);
        assert_eq!(config.html_calc_text_style().font_size, 18.0);
        assert_eq!(config.wrap_probe_font_size(), 18.0);
        assert_eq!(config.layout_settings().class_padding, 30.0);
        assert_eq!(config.layout_settings().namespace_padding, 30.0);
        assert_eq!(config.layout_settings().note_padding, 30.0);
        assert_eq!(config.class_padding, 12.0);
        assert_eq!(config.viewport_padding, 8.0);
        assert!(config.use_max_width);
        assert!(!config.diagram_use_html_labels);
        assert!(!config.edge_use_html_labels);
        assert_eq!(config.interface_wrapping_width, 210.0);
        assert_eq!(config.look, "neo");
        assert!(config.hide_empty_members_box());
    }

    #[test]
    fn prepared_interface_width_and_seed_keep_existing_coercion_boundaries() {
        for (width, expected) in [
            (json!("200"), 200.0),
            (
                json!(0),
                merman_render_core::text::MERMAID_CREATE_TEXT_DEFAULT_WIDTH_PX,
            ),
            (
                json!(-2),
                merman_render_core::text::MERMAID_CREATE_TEXT_DEFAULT_WIDTH_PX,
            ),
            (
                json!("Infinity"),
                merman_render_core::text::MERMAID_CREATE_TEXT_DEFAULT_WIDTH_PX,
            ),
        ] {
            let source = crate::test_support::presentation_config(
                json!({ "flowchart": { "wrappingWidth": width } }),
            );
            let typography = super::super::ClassTextThemePlan::resolve(None, &source);
            let config = ClassRenderConfig::resolve(&source, &typography);
            assert_eq!(config.interface_wrapping_width, expected);
            assert_eq!(config.hand_drawn_seed, None);
        }
        for (seed, expected) in [
            (json!(-7.5), Some(-7.5)),
            (json!("17"), None),
            (json!(null), None),
        ] {
            let source = crate::test_support::presentation_config(json!({ "handDrawnSeed": seed }));
            let typography = super::super::ClassTextThemePlan::resolve(None, &source);
            let config = ClassRenderConfig::resolve(&source, &typography);
            assert_eq!(config.hand_drawn_seed, expected);
        }
    }

    #[test]
    fn class_layout_settings_preserve_layout_numeric_string_config() {
        let cfg = json!({
            "htmlLabels": false,
            "fontFamily": "Root Sans",
            "fontSize": "18",
            "themeVariables": {
                "fontFamily": "Theme Sans",
                "fontSize": "24px"
            },
            "flowchart": {
                "htmlLabels": true,
                "nodeSpacing": "11",
                "rankSpacing": "12",
                "padding": "17",
                "subGraphTitleMargin": {
                    "top": "3",
                    "bottom": "4"
                }
            },
            "state": {
                "nodeSpacing": "70",
                "rankSpacing": "80"
            },
            "class": {
                "padding": "30",
                "hideEmptyMembersBox": true
            }
        });

        let settings = ClassConfigView::new(&cfg).layout_settings();

        assert_eq!(settings.nodesep, 70.0);
        assert_eq!(settings.ranksep, 80.0);
        assert_eq!(settings.wrap_mode_node, WrapMode::SvgLike);
        assert_eq!(settings.wrap_mode_label, WrapMode::SvgLike);
        assert_eq!(settings.wrap_mode_note, WrapMode::SvgLike);
        assert_eq!(settings.class_padding, 30.0);
        assert_eq!(settings.namespace_padding, 30.0);
        assert!(settings.hide_empty_members_box);
        assert_eq!(
            settings.text_style.font_family.as_deref(),
            Some("Root Sans")
        );
        assert_eq!(settings.text_style.font_size, 24.0);
        assert_eq!(
            settings.html_calc_text_style.font_family.as_deref(),
            Some("Root Sans")
        );
        assert_eq!(settings.html_calc_text_style.font_size, 18.0);
        assert_eq!(settings.wrap_probe_font_size, 18.0);
        assert_eq!(settings.title_margin_top, 3.0);
        assert_eq!(settings.title_margin_bottom, 4.0);
    }

    #[test]
    fn class_namespace_padding_defaults_to_sixteen_from_native_config() {
        let source = crate::test_support::presentation_config_from_config(
            merman_core::generated::default_site_config(),
        );
        assert!(source.get_path(&["class", "padding"]).is_none());
        assert_eq!(source.get_path(&["flowchart", "padding"]), Some(&json!(15)));

        let typography = super::super::ClassTextThemePlan::resolve(None, &source);
        let config = ClassRenderConfig::resolve(&source, &typography);

        assert_eq!(config.layout_settings().namespace_padding, 16.0);
        assert_eq!(config.layout_settings().class_padding, 12.0);
        assert_eq!(config.class_padding, 12.0);
        assert_eq!(config.viewport_padding, 8.0);
    }

    #[test]
    fn class_namespace_padding_uses_class_config_without_flowchart_fallback() {
        for (cfg, expected) in [
            (
                json!({ "class": { "padding": 23 }, "flowchart": { "padding": 83 } }),
                23.0,
            ),
            (json!({ "flowchart": { "padding": 83 } }), 16.0),
            (json!({ "class": {}, "flowchart": { "padding": 83 } }), 16.0),
            (
                json!({ "class": { "padding": null }, "flowchart": { "padding": 83 } }),
                16.0,
            ),
        ] {
            let settings = ClassConfigView::new(&cfg).layout_settings();
            assert_eq!(settings.namespace_padding, expected, "config={cfg}");
        }
    }

    #[test]
    fn class_namespace_padding_preserves_compat_numeric_boundaries() {
        for (padding, expected) in [
            (json!(0), 0.0),
            (json!(null), 16.0),
            (json!(7.5), 7.5),
            (json!(-2.5), -2.5),
            (json!("30"), 30.0),
            (json!("0"), 0.0),
            (json!(" 7.5 "), 7.5),
            (json!("30px"), 16.0),
            (json!("NaN"), 16.0),
            (json!("Infinity"), 16.0),
            (json!(false), 16.0),
        ] {
            let cfg = json!({ "class": { "padding": padding }, "flowchart": { "padding": 83 } });
            let settings = ClassConfigView::new(&cfg).layout_settings();
            assert_eq!(
                settings.namespace_padding, expected,
                "class.padding={padding}"
            );
        }
    }

    #[test]
    fn class_edge_html_labels_use_root_config_before_deprecated_flowchart_fallback() {
        for (cfg, expected) in [
            (
                json!({
                    "htmlLabels": false,
                    "flowchart": { "htmlLabels": true }
                }),
                false,
            ),
            (
                json!({
                    "htmlLabels": true,
                    "flowchart": { "htmlLabels": false }
                }),
                true,
            ),
            (json!({ "flowchart": { "htmlLabels": false } }), false),
        ] {
            let config = ClassConfigView::new(&cfg);
            let expected_wrap_mode = class_wrap_mode(expected);

            assert_eq!(config.layout_settings().wrap_mode_label, expected_wrap_mode);
            assert_eq!(config.render_edge_html_labels(), expected);
        }
    }

    #[test]
    fn class_layout_font_family_rejects_empty_or_unsafe_config_values() {
        assert_eq!(
            ClassConfigView::new(&json!({})).layout_font_family_css(),
            merman_render_core::config::MERMAID_DEFAULT_FONT_FAMILY_CSS
        );
        for font_family in ["", " ; ", "url(javascript:alert(1))"] {
            let cfg = json!({ "fontFamily": font_family });
            assert_eq!(
                ClassConfigView::new(&cfg).layout_font_family_css(),
                DEFAULT_CLASS_FONT_FAMILY,
                "fontFamily={font_family:?}"
            );
        }
    }

    #[test]
    fn class_layout_settings_use_root_spacing_before_renderer_spacing() {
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
        let settings = ClassConfigView::new(&cfg).layout_settings();

        assert_eq!(settings.nodesep, 90.0);
        assert_eq!(settings.ranksep, 91.0);
    }

    #[test]
    fn class_render_settings_preserve_svg_numeric_boundaries() {
        let cfg = json!({
            "htmlLabels": false,
            "fontSize": "18",
            "themeVariables": {
                "fontFamily": "Theme Sans",
                "fontSize": "24px",
                "primaryColor": "#112233",
                "primaryBorderColor": "#445566"
            },
            "flowchart": {
                "htmlLabels": true,
                "diagramPadding": "20"
            },
            "class": {
                "padding": "30"
            }
        });
        let config = ClassConfigView::new(&cfg);

        assert!(!config.render_diagram_html_labels());
        assert!(!config.render_edge_html_labels());
        assert_eq!(config.render_font_size(), 24.0);
        assert_eq!(config.wrap_probe_font_size(), 18.0);
        assert_eq!(config.render_class_padding(), 12.0);
        assert_eq!(
            config.render_text_style(24.0).font_family.as_deref(),
            Some("Theme Sans")
        );
    }

    #[test]
    fn class_viewport_padding_is_fixed_independently_of_diagram_config() {
        for source in [
            json!({}),
            json!({"flowchart": {"diagramPadding": 64}}),
            json!({"flowchart": {"diagramPadding": "20"}}),
            json!({"class": {"diagramPadding": 31, "padding": 23}}),
            json!({"diagramPadding": 99, "flowchart": {"diagramPadding": 0}}),
        ] {
            let source = crate::test_support::presentation_config(source);
            let typography = super::super::ClassTextThemePlan::resolve(None, &source);
            let config = ClassRenderConfig::resolve(&source, &typography);
            assert_eq!(config.viewport_padding, 8.0, "{source:?}");
        }
    }

    #[test]
    fn class_use_max_width_follows_the_unified_renderer_state_config() {
        for (source, expected) in [
            (json!({}), true),
            (json!({"state": {"useMaxWidth": null}}), true),
            (json!({"state": {"useMaxWidth": true}}), true),
            (json!({"state": {"useMaxWidth": false}}), false),
            (json!({"useMaxWidth": false}), true),
            (json!({"class": {"useMaxWidth": false}}), true),
            (json!({"flowchart": {"useMaxWidth": false}}), true),
            (
                json!({
                    "state": {"useMaxWidth": false},
                    "class": {"useMaxWidth": true},
                    "flowchart": {"useMaxWidth": true}
                }),
                false,
            ),
        ] {
            let source = crate::test_support::presentation_config(source);
            let typography = super::super::ClassTextThemePlan::resolve(None, &source);
            let config = ClassRenderConfig::resolve(&source, &typography);
            assert_eq!(config.use_max_width, expected, "{source:?}");
        }
    }
}
