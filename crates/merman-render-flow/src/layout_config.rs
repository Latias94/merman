#[cfg(feature = "diagram-agentflow")]
mod agentflow;
#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
mod render;
#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
mod typography;

#[cfg(feature = "diagram-agentflow")]
pub use agentflow::project_agentflow_flowchart_config;
#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
pub(crate) use render::prepare_flowchart_render_config_with_root;
#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
pub use render::{FlowchartRenderConfig, prepare_flowchart_render_config};
#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
pub use typography::{FlowchartBaseTypographyPlan, FlowchartBaseTypographyStyles};

use std::borrow::Cow;

use merman_model::families::flowchart::render_graph::RenderGraph as FlowchartModel;
use merman_model::presentation::PresentationConfig;
use merman_render_core::config::{
    self, ConfigLookup, FontFamilyPolicy, HtmlLabelsPolicy, ResolvedRootConfig, config_bool,
    config_f64, config_string,
};
#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
use merman_render_core::graph_layout::ResolvedMetric;
use merman_render_core::text::{self, TextStyle, WrapMode};
use merman_theme_contract::v2::Density;
use serde_json::Value;

const DEFAULT_NODE_SPACING: f64 = 50.0;
const DEFAULT_RANK_SPACING: f64 = 50.0;
const DEFAULT_NODE_PADDING: f64 = 15.0;
const FLOWDB_LEAF_PADDING_FALLBACK: f64 = 8.0;
const DEFAULT_STATE_PADDING: f64 = 8.0;
const DEFAULT_WRAPPING_WIDTH: f64 = 200.0;
const DEFAULT_DIAGRAM_PADDING: f64 = 8.0;
const DEFAULT_TITLE_TOP_MARGIN: f64 = 25.0;
const FIXED_CLUSTER_PADDING: f64 = 8.0;

// Mermaid `createText(...)` defaults its `width` argument to 200. Flowchart edge labels and
// markdown subgraph titles rely on that default instead of `flowchart.wrappingWidth`.
pub const FLOWCHART_FIXED_LABEL_WRAP_WIDTH: f64 = 200.0;

pub struct FlowchartConfigView<'a, C: ConfigLookup + ?Sized> {
    effective_config: &'a C,
    root: Cow<'a, ResolvedRootConfig>,
    flowchart_config: &'a Value,
    state_config: &'a Value,
    theme_variables: &'a Value,
}

impl<'a, C: ConfigLookup + ?Sized> FlowchartConfigView<'a, C> {
    pub fn new(effective_config: &'a C) -> Self {
        Self {
            effective_config,
            root: Cow::Owned(ResolvedRootConfig::from_config(effective_config)),
            flowchart_config: effective_config.get("flowchart").unwrap_or(&Value::Null),
            state_config: effective_config.get("state").unwrap_or(&Value::Null),
            theme_variables: effective_config
                .get("themeVariables")
                .unwrap_or(&Value::Null),
        }
    }

    #[cfg(any(
        feature = "diagram-agentflow",
        feature = "diagram-flowchart",
        feature = "diagram-swimlane"
    ))]
    pub(crate) fn with_root(effective_config: &'a C, root: &'a ResolvedRootConfig) -> Self {
        Self {
            effective_config,
            root: Cow::Borrowed(root),
            flowchart_config: effective_config.get("flowchart").unwrap_or(&Value::Null),
            state_config: effective_config.get("state").unwrap_or(&Value::Null),
            theme_variables: effective_config
                .get("themeVariables")
                .unwrap_or(&Value::Null),
        }
    }

    pub fn layout_settings(&self) -> FlowchartLayoutSettings {
        let node_html_labels = self.node_html_labels();
        let edge_html_labels = self.effective_html_labels();
        let cluster_html_labels = edge_html_labels;
        let node_wrap_mode = flowchart_wrap_mode(node_html_labels);
        let edge_wrap_mode = flowchart_wrap_mode(edge_html_labels);
        let cluster_wrap_mode = flowchart_wrap_mode(cluster_html_labels);
        let (title_margin_top, title_margin_bottom) = self.subgraph_title_margins();
        #[cfg(feature = "layout-dagre")]
        let title_total_margin = title_margin_top + title_margin_bottom;
        let text_style = self.layout_text_style();
        let html_label_text_style = self.html_label_measurement_base_style(&text_style);

        FlowchartLayoutSettings {
            nodesep: self.dagre_spacing_or_default("nodeSpacing", DEFAULT_NODE_SPACING),
            ranksep: self.dagre_spacing_or_default("rankSpacing", DEFAULT_RANK_SPACING),
            node_padding: self.leaf_node_padding(),
            state_padding: self
                .state_compat_f64("padding")
                .unwrap_or(DEFAULT_STATE_PADDING),
            wrapping_width: self
                .flowchart_compat_f64("wrappingWidth")
                .unwrap_or(DEFAULT_WRAPPING_WIDTH),
            edge_label_wrapping_width: FLOWCHART_FIXED_LABEL_WRAP_WIDTH,
            cluster_title_wrapping_width: FLOWCHART_FIXED_LABEL_WRAP_WIDTH,
            edge_html_labels,
            node_wrap_mode,
            edge_wrap_mode,
            cluster_wrap_mode,
            cluster_padding: FIXED_CLUSTER_PADDING,
            title_margin_top,
            title_margin_bottom,
            #[cfg(feature = "layout-dagre")]
            title_total_margin,
            #[cfg(feature = "layout-dagre")]
            y_shift: title_total_margin / 2.0,
            #[cfg(feature = "layout-dagre")]
            inherit_dir: self.flowchart_bool("inheritDir").unwrap_or(false),
            text_style,
            html_label_text_style,
        }
    }

    pub fn font_family(&self) -> String {
        self.root
            .font_family_css(FontFamilyPolicy::FlowchartGeneratedThemeAware)
            .to_owned()
    }

    pub fn render_font_size(&self) -> f64 {
        self.theme_font_size_px().unwrap_or(16.0).max(1.0)
    }

    pub fn render_wrapping_width(&self) -> f64 {
        self.flowchart_compat_f64("wrappingWidth")
            .unwrap_or(DEFAULT_WRAPPING_WIDTH)
            .max(1.0)
    }

    pub fn render_diagram_padding(&self) -> f64 {
        self.flowchart_compat_f64("diagramPadding")
            .unwrap_or(DEFAULT_DIAGRAM_PADDING)
            .max(0.0)
    }

    pub fn render_use_max_width(&self) -> bool {
        self.flowchart_bool("useMaxWidth").unwrap_or(true)
    }

    pub fn render_title_top_margin(&self) -> f64 {
        self.flowchart_compat_f64("titleTopMargin")
            .unwrap_or(DEFAULT_TITLE_TOP_MARGIN)
            .max(0.0)
    }

    pub fn render_node_padding(&self) -> f64 {
        self.leaf_node_padding().max(0.0)
    }

    fn leaf_node_padding(&self) -> f64 {
        // FlowDB projects `config.flowchart?.padding || 8` onto ordinary nodes.
        // Numeric zero is falsy; the compatibility string "0" remains truthy.
        match self.flowchart_config.get("padding") {
            Some(Value::Number(value)) if value.as_f64() == Some(0.0) => {
                FLOWDB_LEAF_PADDING_FALLBACK
            }
            _ => self
                .flowchart_compat_f64("padding")
                .unwrap_or(DEFAULT_NODE_PADDING),
        }
    }

    pub fn render_subgraph_title_y_shift(&self) -> f64 {
        let (top, bottom) = self.subgraph_title_margins();
        (top.max(0.0) + bottom.max(0.0)) / 2.0
    }

    pub fn render_curve(&self) -> Option<&'a str> {
        self.flowchart_config.get("curve").and_then(Value::as_str)
    }

    pub fn effective_edge_interpolation<'curve>(
        &'curve self,
        model: &'curve FlowchartModel,
        is_elk_layout: bool,
    ) -> &'curve str {
        let configured_curve = if is_elk_layout {
            Some("rounded")
        } else {
            self.render_curve()
        };
        model
            .edge_defaults
            .as_ref()
            .and_then(|defaults| defaults.interpolate.as_deref())
            .or(configured_curve)
            .unwrap_or("basis")
    }

    pub fn render_text_style(&self, font_family: &str, font_size: f64) -> TextStyle {
        TextStyle {
            font_family: Some(font_family.to_string()),
            font_size,
            font_weight: self.root_font_weight(),
            font_style: None,
        }
    }

    pub fn node_html_labels(&self) -> bool {
        // Mermaid 11.15 node shapes use `evaluate(getConfig()?.htmlLabels)` in labelHelper, while
        // edge and cluster labels use `getEffectiveHtmlLabels(...)` and still honor the deprecated
        // `flowchart.htmlLabels` fallback.
        self.root
            .html_labels_with(HtmlLabelsPolicy::RootDefaultTrue)
    }

    pub fn effective_html_labels(&self) -> bool {
        self.root.html_labels_with(HtmlLabelsPolicy::Effective)
    }

    pub fn swimlane_title_html_labels(&self) -> bool {
        // Mermaid 11.16's dedicated Swimlane cluster renderer bypasses the root-level setting and
        // calls `evaluate(siteConfig.flowchart.htmlLabels)` directly.
        self.root
            .html_labels_with(HtmlLabelsPolicy::EvaluateFlowchart)
    }

    pub fn node_wrap_mode(&self) -> WrapMode {
        flowchart_wrap_mode(self.node_html_labels())
    }

    pub fn edge_wrap_mode(&self) -> WrapMode {
        flowchart_wrap_mode(self.effective_html_labels())
    }

    pub fn html_label_measurement_base_style(&self, render_style: &TextStyle) -> TextStyle {
        let mut style = render_style.clone();
        // HTML labels inherit the same px value emitted on the SVG root.
        style.font_size = self.render_font_size();
        style
    }

    fn root_font_weight(&self) -> Option<String> {
        let raw = self.root_string("fontWeight")?;
        Some(text::resolve_css_font_weight(&raw, 400).map_or(raw, |weight| weight.to_string()))
    }

    fn layout_text_style(&self) -> TextStyle {
        TextStyle {
            font_family: Some(self.font_family()),
            font_size: self.theme_font_size_px().unwrap_or(16.0),
            font_weight: self.root_font_weight(),
            font_style: None,
        }
    }

    fn dagre_spacing_or_default(&self, key: &str, default: f64) -> f64 {
        let Some(raw) = self.flowchart_config.get(key) else {
            return default;
        };

        // Mermaid Flowchart assigns `conf?.nodeSpacing || 50` and `conf?.rankSpacing || 50`,
        // so numeric zero falls back to the default instead of becoming a real Dagre separation.
        if raw.is_number() {
            return raw
                .as_f64()
                .filter(|value| *value != 0.0)
                .unwrap_or(default);
        }

        self.flowchart_compat_f64(key).unwrap_or(default)
    }

    fn theme_font_size_px(&self) -> Option<f64> {
        self.theme_variables
            .get("fontSize")
            .and_then(parse_font_size_px)
    }

    fn subgraph_title_margins(&self) -> (f64, f64) {
        let margins = self.flowchart_config.get("subGraphTitleMargin");
        let read = |key| {
            margins
                .and_then(|margin| margin.get(key))
                .and_then(config::json_f64)
                .unwrap_or(0.0)
        };
        let (top, bottom) = (read("top"), read("bottom"));
        let [top, bottom] = finite_title_margins([top, bottom]);
        (top, bottom)
    }

    fn flowchart_bool(&self, key: &str) -> Option<bool> {
        config_bool(self.flowchart_config, &[key])
    }

    fn root_string(&self, key: &str) -> Option<String> {
        config_string(self.effective_config, &[key])
    }

    fn flowchart_compat_f64(&self, key: &str) -> Option<f64> {
        config_f64(self.flowchart_config, &[key])
    }

    fn state_compat_f64(&self, key: &str) -> Option<f64> {
        config_f64(self.state_config, &[key])
    }
}

impl FlowchartConfigView<'_, PresentationConfig> {
    #[cfg(any(
        feature = "diagram-agentflow",
        feature = "diagram-flowchart",
        feature = "diagram-swimlane"
    ))]
    fn resolved_node_padding(&self) -> ResolvedMetric {
        let explicit = self
            .effective_config
            .explicit_config_owns_path("flowchart.padding")
            && self
                .flowchart_config
                .get("padding")
                .filter(|raw| raw.as_f64() != Some(0.0))
                .and_then(config::json_f64)
                .is_some();
        ResolvedMetric::new(self.render_node_padding(), explicit)
    }

    #[cfg(feature = "layout-shoal-flat")]
    #[doc(hidden)]
    pub fn has_authored_diagram_padding(&self, agentflow: bool) -> bool {
        let owner = if agentflow { "agentflow" } else { "flowchart" };
        let path = if agentflow {
            "agentflow.diagramPadding"
        } else {
            "flowchart.diagramPadding"
        };
        self.effective_config.explicit_config_owns_path(path)
            && self
                .effective_config
                .get_path(&[owner, "diagramPadding"])
                .and_then(config::json_f64)
                .is_some()
    }

    #[cfg(feature = "layout-shoal-flat")]
    #[doc(hidden)]
    pub fn shoal_authored_spacing(&self, agentflow: bool, exact_classic: bool) -> [Option<f64>; 2] {
        let config = self.effective_config;
        ["nodeSpacing", "rankSpacing"].map(|key| {
            let (flow_path, agent_path, default) = if key == "nodeSpacing" {
                (
                    "flowchart.nodeSpacing",
                    "agentflow.nodeSpacing",
                    DEFAULT_NODE_SPACING,
                )
            } else {
                (
                    "flowchart.rankSpacing",
                    "agentflow.rankSpacing",
                    DEFAULT_RANK_SPACING,
                )
            };
            #[cfg(feature = "diagram-agentflow")]
            if agentflow {
                let (path, value) = [
                    (key, config.get(key)),
                    (agent_path, config.get_path(&["agentflow", key])),
                ]
                .into_iter()
                .find_map(|(path, value)| {
                    config::json_f64(value?)
                        .filter(|value| *value != 0.0)
                        .map(|value| (path, value))
                })?;
                return config.explicit_config_owns_path(path).then_some(value);
            }
            #[cfg(not(feature = "diagram-agentflow"))]
            let _ = (agentflow, agent_path);
            if !config.explicit_config_owns_path(flow_path) {
                return None;
            }
            let authored = self
                .flowchart_config
                .get(key)
                .and_then(config::json_f64)
                .filter(|value| *value != 0.0);
            authored.or(exact_classic.then_some(default))
        })
    }
}

pub struct FlowchartLayoutSettings {
    pub nodesep: f64,
    pub ranksep: f64,
    pub node_padding: f64,
    pub state_padding: f64,
    pub wrapping_width: f64,
    pub edge_label_wrapping_width: f64,
    pub cluster_title_wrapping_width: f64,
    pub edge_html_labels: bool,
    pub node_wrap_mode: WrapMode,
    pub edge_wrap_mode: WrapMode,
    pub cluster_wrap_mode: WrapMode,
    pub cluster_padding: f64,
    pub title_margin_top: f64,
    pub title_margin_bottom: f64,
    #[cfg(feature = "layout-dagre")]
    pub title_total_margin: f64,
    #[cfg(feature = "layout-dagre")]
    pub y_shift: f64,
    #[cfg(feature = "layout-dagre")]
    pub inherit_dir: bool,
    pub text_style: TextStyle,
    pub html_label_text_style: TextStyle,
}

#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
impl FlowchartLayoutSettings {
    pub fn resolve(
        effective_config: &PresentationConfig,
        typography: Option<&FlowchartBaseTypographyPlan>,
        density: Option<Density>,
    ) -> Self {
        let mut settings = typography.map_or_else(
            || FlowchartConfigView::new(effective_config).layout_settings(),
            |plan| plan.layout_settings(effective_config),
        );
        if let Some(density) = density {
            let config = FlowchartConfigView::new(effective_config);
            let (_, spacing) = density_scales(density);
            settings.node_padding =
                scale_resolved_node_padding(config.resolved_node_padding(), density);
            settings.nodesep = scale_density_dimension(settings.nodesep, spacing)
                .unwrap_or(DEFAULT_NODE_SPACING * spacing);
            settings.ranksep = scale_density_dimension(settings.ranksep, spacing)
                .unwrap_or(DEFAULT_RANK_SPACING * spacing);
        }
        settings
    }
}

pub fn density_scales(density: Density) -> (f64, f64) {
    density.scales()
}

#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
pub(crate) fn scale_resolved_node_padding(padding: ResolvedMetric, density: Density) -> f64 {
    let (scale, _) = density_scales(density);
    match scale_density_dimension(padding.value, scale) {
        Some(scaled) if !padding.explicit => scaled,
        Some(_) => padding.value,
        None => DEFAULT_NODE_PADDING * scale,
    }
}

pub(crate) fn finite_title_margins(margins: [f64; 2]) -> [f64; 2] {
    if (margins[0] + margins[1]).is_finite() {
        margins
    } else {
        [0.0; 2]
    }
}

#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
pub(crate) fn scale_density_dimension(value: f64, scale: f64) -> Option<f64> {
    let scaled = value * scale;
    scaled.is_finite().then_some(scaled)
}
fn flowchart_wrap_mode(html_labels: bool) -> WrapMode {
    if html_labels {
        WrapMode::HtmlLike
    } else {
        WrapMode::SvgLike
    }
}

fn parse_font_size_px(value: &Value) -> Option<f64> {
    let size = value.as_f64().or_else(|| {
        let text = value.as_str()?.trim();
        let text = text.strip_prefix('+').unwrap_or(text);
        let end = text.bytes().take_while(u8::is_ascii_digit).count();
        let integer = &text[..end];
        if integer.bytes().all(|digit| digit == b'0')
            && let Some(fraction) = text[end..].strip_prefix('.')
        {
            let decimals = fraction.bytes().take_while(u8::is_ascii_digit).count();
            return text[..end + 1 + decimals].parse::<f64>().ok();
        }
        integer.parse::<f64>().ok()
    })?;
    (size > 0.0 && (size * 1.5).is_finite()).then_some(size)
}

#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn flowchart_leaf_padding_preserves_flowdb_zero_fallback() {
        for (padding, expected) in [
            (json!(0), 8.0),
            (json!(8), 8.0),
            (json!(20), 20.0),
            (json!("0"), 0.0),
        ] {
            let cfg = json!({"flowchart": {"padding": padding}});
            let config = FlowchartConfigView::new(&cfg);
            let layout = config.layout_settings();
            assert_eq!(layout.node_padding, expected, "{cfg}");
            assert_eq!(config.render_node_padding(), expected, "{cfg}");
            assert_eq!(layout.cluster_padding, FIXED_CLUSTER_PADDING, "{cfg}");
        }
    }

    #[test]
    fn flowchart_layout_settings_preserve_dagre_spacing_compatibility() {
        let cfg = json!({
            "flowchart": {
                "nodeSpacing": 0,
                "rankSpacing": "70"
            }
        });

        let settings = FlowchartConfigView::new(&cfg).layout_settings();

        assert_eq!(settings.nodesep, 50.0);
        assert_eq!(settings.ranksep, 70.0);
    }

    #[test]
    fn flowchart_layout_settings_preserve_html_label_split_semantics() {
        let cfg = json!({
            "htmlLabels": false,
            "flowchart": {
                "htmlLabels": true
            }
        });

        let config = FlowchartConfigView::new(&cfg);
        let settings = config.layout_settings();

        assert!(!config.node_html_labels());
        assert!(!config.effective_html_labels());
        assert_eq!(settings.node_wrap_mode, WrapMode::SvgLike);
        assert_eq!(settings.edge_wrap_mode, WrapMode::SvgLike);
        assert!(!settings.edge_html_labels);

        let cfg = json!({
            "flowchart": {
                "htmlLabels": false
            }
        });
        let config = FlowchartConfigView::new(&cfg);
        let settings = config.layout_settings();

        assert!(config.node_html_labels());
        assert!(!config.effective_html_labels());
        assert_eq!(settings.node_wrap_mode, WrapMode::HtmlLike);
        assert_eq!(settings.edge_wrap_mode, WrapMode::SvgLike);
    }

    #[test]
    fn swimlane_title_html_labels_follow_mermaid_evaluate_semantics() {
        for false_like in [
            json!(false),
            Value::Null,
            json!(0),
            json!(0.0),
            json!(-0.0),
            json!("false"),
            json!("null"),
            json!("0"),
        ] {
            let cfg = json!({ "flowchart": { "htmlLabels": false_like } });
            assert!(
                !FlowchartConfigView::new(&cfg).swimlane_title_html_labels(),
                "{cfg}"
            );
        }

        for true_like in [json!(true), json!(1), json!(-1), json!("true"), json!("1")] {
            let cfg = json!({ "flowchart": { "htmlLabels": true_like } });
            assert!(
                FlowchartConfigView::new(&cfg).swimlane_title_html_labels(),
                "{cfg}"
            );
        }
    }

    #[test]
    fn flowchart_font_family_preserves_theme_default_root_override() {
        let cfg = json!({
            "fontFamily": "Root Sans, Arial",
            "themeVariables": {
                "fontFamily": "\"trebuchet ms\", verdana, arial, sans-serif"
            }
        });

        let config = FlowchartConfigView::new(&cfg);

        assert_eq!(config.font_family(), "Root Sans,Arial");

        let cfg = json!({
            "fontFamily": "Root Sans",
            "themeVariables": {
                "fontFamily": "Theme Sans, Arial"
            }
        });

        assert_eq!(
            FlowchartConfigView::new(&cfg).font_family(),
            "Theme Sans,Arial"
        );
    }

    #[test]
    fn flowchart_font_size_keeps_legacy_leading_integer_parsing() {
        let cfg = json!({
            "themeVariables": {
                "fontSize": "24.5px"
            }
        });
        let settings = FlowchartConfigView::new(&cfg).layout_settings();

        assert_eq!(settings.text_style.font_size, 24.0);
        assert_eq!(settings.html_label_text_style.font_size, 24.0);
        assert_eq!(FlowchartConfigView::new(&cfg).render_font_size(), 24.0);
    }

    #[test]
    fn flowchart_invalid_font_size_uses_default() {
        for value in [
            json!(format!("{}px", "9".repeat(310))),
            json!("-100px"),
            json!(-100),
            json!(0),
            json!(1.5e308),
            json!("0px"),
            json!("-1px"),
            json!("NaN"),
            json!("Infinity"),
        ] {
            let cfg = json!({"themeVariables": {"fontSize": value}});
            let config = FlowchartConfigView::new(&cfg);
            let settings = config.layout_settings();
            assert_eq!(settings.text_style.font_size, 16.0, "{value}");
            assert_eq!(config.render_font_size(), 16.0, "{value}");
        }
    }

    #[test]
    fn flowchart_fractional_subpixel_font_sizes_use_the_render_floor() {
        for value in [json!(0.5), json!("0.5px"), json!(".5px"), json!("+.5px")] {
            let cfg = json!({"themeVariables": {"fontSize": value}});
            let config = FlowchartConfigView::new(&cfg);
            assert_eq!(config.layout_settings().text_style.font_size, 0.5);
            assert_eq!(config.render_font_size(), 1.0);
        }
    }

    #[test]
    fn flowchart_overflowing_title_margins_use_defaults() {
        for margin in [1e308, -1e308] {
            let cfg =
                json!({"flowchart": {"subGraphTitleMargin": {"top": margin, "bottom": margin}}});
            let config = FlowchartConfigView::new(&cfg);
            let settings = config.layout_settings();
            assert_eq!(settings.title_margin_top, 0.0);
            assert_eq!(settings.title_margin_bottom, 0.0);
            assert_eq!(config.render_subgraph_title_y_shift(), 0.0);
            #[cfg(feature = "layout-dagre")]
            {
                assert_eq!(settings.title_total_margin, 0.0);
                assert_eq!(settings.y_shift, 0.0);
            }
        }
    }

    #[test]
    fn flowchart_airy_density_uses_scaled_defaults_on_overflow() {
        let cfg = PresentationConfig::from_config_controlled(
            merman_model::MermaidConfig::from_value(
                json!({"flowchart": {"nodeSpacing": 1.5e308, "rankSpacing": 1.5e308, "padding": 1.5e308}}),
            ),
            &merman_model::resources::InputResourcePolicy::for_profile(
                merman_model::resources::ResourceProfile::UnboundedForTrustedInput,
            ),
            &merman_model::OperationControl::default(),
        )
        .unwrap()
        .unwrap();
        let settings = FlowchartLayoutSettings::resolve(&cfg, None, Some(Density::Airy));
        assert_eq!(settings.nodesep, 60.0);
        assert_eq!(settings.ranksep, 60.0);
        assert_eq!(settings.node_padding, 18.75);
    }

    #[cfg(all(feature = "diagram-agentflow", feature = "layout-shoal-flat"))]
    #[test]
    fn classic_shoal_preserves_owned_agentflow_spacing() {
        for (raw, expected) in [
            (
                json!({"agentflow": {"nodeSpacing": 112, "rankSpacing": 136}}),
                [Some(112.0), Some(136.0)],
            ),
            (
                json!({"nodeSpacing": 112, "agentflow": {"nodeSpacing": 50, "rankSpacing": 136}}),
                [Some(112.0), Some(136.0)],
            ),
            (
                json!({"flowchart": {"rankSpacing": 136}, "agentflow": {"nodeSpacing": 112}}),
                [Some(112.0), None],
            ),
            (
                json!({"nodeSpacing": "0", "rankSpacing": 0, "agentflow": {"nodeSpacing": 112, "rankSpacing": 136}}),
                [Some(112.0), Some(136.0)],
            ),
            (json!({}), [None, None]),
        ] {
            let config = PresentationConfig::from_config_controlled(
                merman_model::MermaidConfig::from_value(raw),
                &merman_model::resources::InputResourcePolicy::default(),
                &merman_model::OperationControl::default(),
            )
            .unwrap()
            .unwrap();
            assert_eq!(
                FlowchartConfigView::new(&config).shoal_authored_spacing(true, true),
                expected
            );
        }
    }

    #[test]
    fn flowchart_html_font_size_matches_the_emitted_root_value() {
        for value in [
            json!(24),
            json!("24"),
            json!("24px"),
            json!("24.5px"),
            json!(0),
        ] {
            let cfg = json!({"themeVariables": {"fontSize": value}});
            let config = FlowchartConfigView::new(&cfg);
            assert_eq!(
                config.layout_settings().html_label_text_style.font_size,
                config.render_font_size(),
                "{value}"
            );
        }
    }

    #[test]
    fn flowchart_render_settings_keep_numeric_boundaries() {
        let cfg = json!({
            "themeVariables": {
                "fontSize": 0,
                "mainBkg": "#112233",
                "nodeBorder": "#445566"
            },
            "flowchart": {
                "wrappingWidth": 0,
                "diagramPadding": "-2",
                "useMaxWidth": false,
                "titleTopMargin": "-4",
                "padding": "-6",
                "curve": "linear",
                "subGraphTitleMargin": {
                    "top": "-3",
                    "bottom": "8"
                }
            }
        });
        let config = FlowchartConfigView::new(&cfg);

        assert_eq!(config.render_font_size(), 16.0);
        assert_eq!(config.render_wrapping_width(), 1.0);
        assert_eq!(config.render_diagram_padding(), 0.0);
        assert!(!config.render_use_max_width());
        assert_eq!(config.render_title_top_margin(), 0.0);
        assert_eq!(config.render_node_padding(), 0.0);
        assert_eq!(config.render_curve(), Some("linear"));
        assert_eq!(config.render_subgraph_title_y_shift(), 4.0);
    }

    #[test]
    fn flowchart_layout_settings_keep_fixed_label_wrap_widths() {
        let cfg = json!({
            "flowchart": {
                "wrappingWidth": 320
            }
        });

        let settings = FlowchartConfigView::new(&cfg).layout_settings();

        assert_eq!(settings.wrapping_width, 320.0);
        assert_eq!(
            settings.edge_label_wrapping_width,
            FLOWCHART_FIXED_LABEL_WRAP_WIDTH
        );
        assert_eq!(
            settings.cluster_title_wrapping_width,
            FLOWCHART_FIXED_LABEL_WRAP_WIDTH
        );
    }
}
