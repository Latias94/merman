//! Single-pass typed decoding for root Mermaid render configuration.
//!
//! Decodes high-frequency root settings once per render operation so layout and SVG
//! emission never traverse JSON trees, repeat `explicit_config_owns_path` queries, or
//! re-run `cssparser` font-family normalization inside per-node, per-cluster, or per-edge loops.

use std::borrow::Cow;

use merman_model::presentation::PresentationConfig;
use serde_json::Value;

use super::{ConfigLookup, DiagramLook, config_bool, json_f64, value_at};
#[cfg(any(feature = "css-style", feature = "lean-text-layout"))]
use super::{
    MERMAID_DEFAULT_FONT_FAMILY_CSS, config_css_number_or_string, config_f64,
    config_f64_css_absolute_px, config_f64_css_px, json_str_or_first_array_ref,
    normalized_config_font_family_cow,
};

/// Upstream Mermaid `securityLevel` token decoded without heap allocation for standard levels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecurityLevel {
    Strict,
    /// Mermaid v13 relative-links-only security level.
    Stricter,
    Loose,
    Antiscript,
    Sandbox,
    /// Non-standard authored token (treated as non-loose by navigation guards).
    Other(Box<str>),
}

impl SecurityLevel {
    pub fn from_raw(raw: &str) -> Self {
        match raw {
            "strict" => Self::Strict,
            "stricter" => Self::Stricter,
            "loose" => Self::Loose,
            "antiscript" => Self::Antiscript,
            "sandbox" => Self::Sandbox,
            other => Self::Other(other.into()),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::Strict => "strict",
            Self::Stricter => "stricter",
            Self::Loose => "loose",
            Self::Antiscript => "antiscript",
            Self::Sandbox => "sandbox",
            Self::Other(other) => other,
        }
    }

    pub const fn is_loose(&self) -> bool {
        matches!(self, Self::Loose)
    }

    pub const fn is_stricter(&self) -> bool {
        matches!(self, Self::Stricter)
    }
}

/// Evaluates a JSON config value using Mermaid JS's `evaluate(...)` boolean coercion rules.
///
/// Absent values default to `true`; `false`, `null`, numeric `0`, and case-insensitive
/// `"false"` / `"null"` / `"0"` evaluate to `false`; all other values evaluate to `true`.
pub fn evaluate_mermaid_html_labels(value: Option<&Value>) -> bool {
    match value {
        None => true,
        Some(Value::Bool(false) | Value::Null) => false,
        Some(Value::Number(value)) => value.as_f64() != Some(0.0),
        Some(Value::String(value)) => !matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "false" | "null" | "0"
        ),
        Some(_) => true,
    }
}

/// Upstream Mermaid `htmlLabels` resolution policies preserved across diagram families.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HtmlLabelsPolicy {
    /// `htmlLabels ?? flowchart.htmlLabels ?? true` (Mermaid `getEffectiveHtmlLabels`).
    Effective,
    /// Root `htmlLabels` boolean, defaulting to `true` (Flowchart/Class/ER/Requirement/Usecase nodes).
    RootDefaultTrue,
    /// Root `htmlLabels` boolean, defaulting to `false` (ER raw `!config.htmlLabels` padding quirk).
    RootDefaultFalse,
    /// Mermaid JS `evaluate(config.htmlLabels)` (ER `uses_label_rect`).
    EvaluateRoot,
    /// Mermaid JS `evaluate(config.flowchart.htmlLabels)` (Flowchart & ER Swimlane cluster titles).
    EvaluateFlowchart,
}

/// Pre-decoded `htmlLabels` state serving all upstream family policies in O(1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HtmlLabelsConfig {
    root: Option<bool>,
    flowchart: Option<bool>,
    root_evaluated: bool,
    flowchart_evaluated: bool,
}

impl HtmlLabelsConfig {
    pub fn from_config(cfg: &(impl ConfigLookup + ?Sized)) -> Self {
        let root_value = cfg.get("htmlLabels");
        let flowchart_value = value_at(cfg, &["flowchart", "htmlLabels"]);
        Self {
            root: root_value.and_then(Value::as_bool),
            flowchart: flowchart_value.and_then(Value::as_bool),
            root_evaluated: evaluate_mermaid_html_labels(root_value),
            flowchart_evaluated: evaluate_mermaid_html_labels(flowchart_value),
        }
    }

    pub const fn resolve(self, policy: HtmlLabelsPolicy) -> bool {
        match policy {
            HtmlLabelsPolicy::Effective => self.effective(),
            HtmlLabelsPolicy::RootDefaultTrue => self.root_default_true(),
            HtmlLabelsPolicy::RootDefaultFalse => self.root_default_false(),
            HtmlLabelsPolicy::EvaluateRoot => self.root_evaluated,
            HtmlLabelsPolicy::EvaluateFlowchart => self.flowchart_evaluated,
        }
    }

    pub const fn root(self) -> Option<bool> {
        self.root
    }

    pub const fn flowchart(self) -> Option<bool> {
        self.flowchart
    }

    pub const fn effective(self) -> bool {
        match self.root {
            Some(value) => value,
            None => match self.flowchart {
                Some(value) => value,
                None => true,
            },
        }
    }

    pub const fn root_default_true(self) -> bool {
        match self.root {
            Some(value) => value,
            None => true,
        }
    }

    pub const fn root_default_false(self) -> bool {
        match self.root {
            Some(value) => value,
            None => false,
        }
    }

    pub const fn evaluate_root(self) -> bool {
        self.root_evaluated
    }

    pub const fn evaluate_flowchart(self) -> bool {
        self.flowchart_evaluated
    }
}

/// Upstream `handDrawnSeed` coercion policies preserved across diagram families.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandDrawnSeedPolicy {
    /// Strict JSON number (`Value::as_f64`), ignoring stringified numbers
    /// (Flowchart, Class, ER, State, Requirement, Block, Ishikawa, C4, Venn).
    JsonNumber,
    /// Compatibility numeric coercion (`json_f64`), accepting plain numeric strings
    /// (Architecture, Usecase).
    CompatNumber,
}

/// Pre-decoded `handDrawnSeed` state serving both strict JSON and compatibility numeric policies.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HandDrawnSeedConfig {
    json_number: Option<f64>,
    compat_number: Option<f64>,
}

impl HandDrawnSeedConfig {
    pub fn from_value(value: Option<&Value>) -> Self {
        let json_number = value.and_then(Value::as_f64);
        let compat_number = json_number.or_else(|| value.and_then(json_f64));
        Self {
            json_number,
            compat_number,
        }
    }

    pub const fn resolve(self, policy: HandDrawnSeedPolicy) -> Option<f64> {
        match policy {
            HandDrawnSeedPolicy::JsonNumber => self.json_number,
            HandDrawnSeedPolicy::CompatNumber => self.compat_number,
        }
    }

    pub fn resolve_or_zero(self, policy: HandDrawnSeedPolicy) -> f64 {
        self.resolve(policy).unwrap_or(0.0)
    }
}

/// Compact bitmask capturing high-frequency `PresentationConfig::explicit_config_owns_path` checks
/// once per render operation instead of repeating `BTreeSet` range scans in inner loops.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExplicitRootFlags(u16);

/// Returns whether the author explicitly selected a flowchart edge curve either at
/// `flowchart.curve` or through the Mermaid 13 top-level `curve` overlay.
pub fn flowchart_curve_is_explicit(config: &PresentationConfig) -> bool {
    config.explicit_config_owns_path("flowchart.curve")
        || (config.compatibility_policy().is_mermaid_13()
            && config.explicit_config_owns_path("curve")
            && config.get_str("curve").is_some())
}

impl ExplicitRootFlags {
    const HAS_PROVENANCE: u16 = 1 << 0;
    const THEME_FONT_FAMILY: u16 = 1 << 1;
    const ROOT_FONT_FAMILY: u16 = 1 << 2;
    const THEME_FONT_SIZE: u16 = 1 << 3;
    const ROOT_FONT_SIZE: u16 = 1 << 4;
    const THEME_NODE_TEXT_COLOR: u16 = 1 << 5;
    const THEME_TEXT_COLOR: u16 = 1 << 6;
    const THEME_BACKGROUND: u16 = 1 << 7;
    const THEME_RADIUS: u16 = 1 << 8;
    const THEME_STROKE_WIDTH: u16 = 1 << 9;
    const THEME_EDGE_LABEL_BACKGROUND: u16 = 1 << 10;
    const FLOWCHART_CURVE: u16 = 1 << 11;
    const THEME_TITLE_COLOR: u16 = 1 << 12;
    const THEME_LINE_COLOR: u16 = 1 << 13;
    const THEME_TRANSITION_COLOR: u16 = 1 << 14;

    pub fn from_presentation(config: &PresentationConfig) -> Self {
        let mut bits = Self::HAS_PROVENANCE;
        if config.explicit_config_owns_path("themeVariables.fontFamily") {
            bits |= Self::THEME_FONT_FAMILY;
        }
        if config.explicit_config_owns_path("fontFamily") {
            bits |= Self::ROOT_FONT_FAMILY;
        }
        if config.explicit_config_owns_path("themeVariables.fontSize") {
            bits |= Self::THEME_FONT_SIZE;
        }
        if config.explicit_config_owns_path("fontSize") {
            bits |= Self::ROOT_FONT_SIZE;
        }
        if config.explicit_config_owns_path("themeVariables.nodeTextColor") {
            bits |= Self::THEME_NODE_TEXT_COLOR;
        }
        if config.explicit_config_owns_path("themeVariables.textColor") {
            bits |= Self::THEME_TEXT_COLOR;
        }
        if config.explicit_config_owns_path("themeVariables.background") {
            bits |= Self::THEME_BACKGROUND;
        }
        if config.explicit_config_owns_path("themeVariables.radius") {
            bits |= Self::THEME_RADIUS;
        }
        if config.explicit_config_owns_path("themeVariables.strokeWidth") {
            bits |= Self::THEME_STROKE_WIDTH;
        }
        if config.explicit_config_owns_path("themeVariables.edgeLabelBackground") {
            bits |= Self::THEME_EDGE_LABEL_BACKGROUND;
        }
        if flowchart_curve_is_explicit(config) {
            bits |= Self::FLOWCHART_CURVE;
        }
        if config.explicit_config_owns_path("themeVariables.titleColor") {
            bits |= Self::THEME_TITLE_COLOR;
        }
        if config.explicit_config_owns_path("themeVariables.lineColor") {
            bits |= Self::THEME_LINE_COLOR;
        }
        if config.explicit_config_owns_path("themeVariables.transitionColor") {
            bits |= Self::THEME_TRANSITION_COLOR;
        }
        Self(bits)
    }

    pub const fn has_provenance(self) -> bool {
        self.0 & Self::HAS_PROVENANCE != 0
    }

    pub const fn theme_font_family(self) -> bool {
        self.0 & Self::THEME_FONT_FAMILY != 0
    }

    pub const fn root_font_family(self) -> bool {
        self.0 & Self::ROOT_FONT_FAMILY != 0
    }

    pub const fn theme_font_size(self) -> bool {
        self.0 & Self::THEME_FONT_SIZE != 0
    }

    pub const fn root_font_size(self) -> bool {
        self.0 & Self::ROOT_FONT_SIZE != 0
    }

    pub const fn theme_node_text_color(self) -> bool {
        self.0 & Self::THEME_NODE_TEXT_COLOR != 0
    }

    pub const fn theme_text_color(self) -> bool {
        self.0 & Self::THEME_TEXT_COLOR != 0
    }

    pub const fn node_or_root_text_color(self) -> bool {
        self.0 & (Self::THEME_NODE_TEXT_COLOR | Self::THEME_TEXT_COLOR) != 0
    }

    pub const fn theme_background(self) -> bool {
        self.0 & Self::THEME_BACKGROUND != 0
    }

    pub const fn theme_radius(self) -> bool {
        self.0 & Self::THEME_RADIUS != 0
    }

    pub const fn theme_stroke_width(self) -> bool {
        self.0 & Self::THEME_STROKE_WIDTH != 0
    }

    pub const fn theme_edge_label_background(self) -> bool {
        self.0 & Self::THEME_EDGE_LABEL_BACKGROUND != 0
    }

    pub const fn flowchart_curve(self) -> bool {
        self.0 & Self::FLOWCHART_CURVE != 0
    }

    pub const fn theme_title_color(self) -> bool {
        self.0 & Self::THEME_TITLE_COLOR != 0
    }

    pub const fn title_or_root_text_color(self) -> bool {
        self.0 & (Self::THEME_TITLE_COLOR | Self::THEME_TEXT_COLOR) != 0
    }

    pub const fn theme_line_color(self) -> bool {
        self.0 & Self::THEME_LINE_COLOR != 0
    }

    pub const fn theme_transition_color(self) -> bool {
        self.0 & Self::THEME_TRANSITION_COLOR != 0
    }

    pub const fn transition_or_line_color(self) -> bool {
        self.0 & (Self::THEME_TRANSITION_COLOR | Self::THEME_LINE_COLOR) != 0
    }
}

/// Upstream `fontFamily` resolution policies preserved across diagram families.
#[cfg(any(feature = "css-style", feature = "lean-text-layout"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontFamilyPolicy {
    /// `themeVariables.fontFamily` -> `fontFamily` -> Mermaid default (string values only).
    ThemeThenRoot,
    /// `themeVariables.fontFamily` -> `fontFamily` -> Mermaid default (strings or first array item).
    ThemeThenRootOrFirstArray,
    /// Root `fontFamily` only (`:root` CSS property semantics: blank string stays empty `""`,
    /// missing or CSS-rejected values fall back to the Mermaid default).
    RootOnlyCssProperty,
    /// Root `fontFamily` only (strings or first array item; blank/rejected falls back to default).
    RootOnlyOrFirstArray,
    /// Flowchart generated-default-aware policy: root `fontFamily` beats an un-authored default
    /// `themeVariables.fontFamily` while authored theme fonts retain priority.
    FlowchartGeneratedThemeAware,
    /// Class layout policy: root `fontFamily` -> `themeVariables.fontFamily` -> default.
    /// If a root string is present but fails CSS normalization, falls back to default rather than
    /// consulting `themeVariables.fontFamily`.
    RootThenTheme,
}

#[cfg(any(feature = "css-style", feature = "lean-text-layout"))]
#[derive(Debug, Clone, PartialEq)]
struct ResolvedTypographyConfig {
    root_font_family_raw_present: bool,
    root_font_family_blank: bool,
    root_font_family: Option<Cow<'static, str>>,
    root_font_family_array: Option<Cow<'static, str>>,
    theme_font_family: Option<Cow<'static, str>>,
    theme_font_family_array: Option<Cow<'static, str>>,
    root_font_size_css_px: Option<f64>,
    root_font_size_number_px: Option<f64>,
    theme_font_size_absolute_px: Option<f64>,
    root_font_weight: Option<Box<str>>,
}

#[cfg(any(feature = "css-style", feature = "lean-text-layout"))]
impl ResolvedTypographyConfig {
    fn from_lookup(cfg: &dyn ConfigLookup) -> Self {
        let root_font_value = cfg.get("fontFamily");
        let (root_font_family_raw_present, root_font_family_blank, root_font_family) =
            match root_font_value.and_then(Value::as_str) {
                Some(raw) if raw.trim().is_empty() => (true, true, None),
                Some(raw) => (true, false, normalized_config_font_family_cow(raw)),
                None => (false, false, None),
            };
        let root_font_family_array = if root_font_family_raw_present {
            None
        } else {
            root_font_value
                .and_then(json_str_or_first_array_ref)
                .and_then(normalized_config_font_family_cow)
        };

        let theme_font_value = value_at(cfg, &["themeVariables", "fontFamily"]);
        let theme_font_family = theme_font_value
            .and_then(Value::as_str)
            .and_then(normalized_config_font_family_cow);
        let theme_font_family_array = if theme_font_value.and_then(Value::as_str).is_some() {
            None
        } else {
            theme_font_value
                .and_then(json_str_or_first_array_ref)
                .and_then(normalized_config_font_family_cow)
        };

        Self {
            root_font_family_raw_present,
            root_font_family_blank,
            root_font_family,
            root_font_family_array,
            theme_font_family,
            theme_font_family_array,
            root_font_size_css_px: config_f64_css_px(cfg, &["fontSize"]),
            root_font_size_number_px: config_f64(cfg, &["fontSize"]),
            theme_font_size_absolute_px: config_f64_css_absolute_px(
                cfg,
                &["themeVariables", "fontSize"],
            ),
            root_font_weight: config_css_number_or_string(cfg, &["fontWeight"])
                .map(String::into_boxed_str),
        }
    }
}

/// Single-pass decoded root render configuration shared across layout and SVG emission.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedRootConfig {
    theme: Option<Cow<'static, str>>,
    look: DiagramLook<'static>,
    layout: Option<Cow<'static, str>>,
    security_level: Option<SecurityLevel>,
    hand_drawn_seed: HandDrawnSeedConfig,
    dark_mode: Option<bool>,
    html_labels: HtmlLabelsConfig,
    markdown_auto_wrap: bool,
    has_theme_css: bool,
    has_non_blank_theme_css: bool,
    theme_background: Option<Box<str>>,
    max_edges: Option<u64>,
    max_text_size: Option<u64>,
    explicit: ExplicitRootFlags,
    #[cfg(any(feature = "css-style", feature = "lean-text-layout"))]
    typography: ResolvedTypographyConfig,
}

struct BorrowedLookup<'a, C: ConfigLookup + ?Sized>(&'a C);

impl<C: ConfigLookup + ?Sized> ConfigLookup for BorrowedLookup<'_, C> {
    fn get(&self, key: &str) -> Option<&Value> {
        self.0.get(key)
    }
}

impl ResolvedRootConfig {
    /// Decodes root render configuration from any [`ConfigLookup`] source (such as `Value` or
    /// `MermaidConfig`) without presentation provenance.
    #[inline]
    pub fn from_config(cfg: &(impl ConfigLookup + ?Sized)) -> Self {
        Self::from_lookup(&BorrowedLookup(cfg), None)
    }

    /// Decodes root render configuration from a [`PresentationConfig`], capturing high-frequency
    /// explicit-path ownership flags once alongside the decoded values.
    #[inline]
    pub fn from_presentation(cfg: &PresentationConfig) -> Self {
        Self::from_lookup(cfg, Some(cfg))
    }

    fn from_lookup(cfg: &dyn ConfigLookup, provenance: Option<&PresentationConfig>) -> Self {
        let theme = cfg
            .get("theme")
            .and_then(Value::as_str)
            .map(intern_known_theme);
        let look = DiagramLook::from_raw(cfg.get("look").and_then(Value::as_str)).into_static();
        let layout = cfg
            .get("layout")
            .and_then(Value::as_str)
            .map(intern_known_layout);
        let security_level = cfg
            .get("securityLevel")
            .and_then(Value::as_str)
            .map(SecurityLevel::from_raw);
        let hand_drawn_seed = HandDrawnSeedConfig::from_value(cfg.get("handDrawnSeed"));
        let dark_mode = config_bool(cfg, &["darkMode"]);
        let html_labels = HtmlLabelsConfig::from_config(cfg);
        let markdown_auto_wrap = config_bool(cfg, &["markdownAutoWrap"]).unwrap_or(true);
        let theme_css_raw = cfg
            .get("themeCSS")
            .and_then(Value::as_str)
            .filter(|css| !css.is_empty());
        let has_theme_css = theme_css_raw.is_some();
        let has_non_blank_theme_css = theme_css_raw.is_some_and(|css| {
            let trimmed = css.trim();
            !trimmed.is_empty() && trimmed != super::UNBALANCED_CSS_SENTINEL
        });
        let theme_background = value_at(cfg, &["themeVariables", "background"])
            .and_then(Value::as_str)
            .map(Box::<str>::from);
        let max_edges = cfg.get("maxEdges").and_then(Value::as_u64);
        let max_text_size = cfg.get("maxTextSize").and_then(Value::as_u64);
        let explicit = provenance.map_or_else(ExplicitRootFlags::default, |config| {
            ExplicitRootFlags::from_presentation(config)
        });

        Self {
            theme,
            look,
            layout,
            security_level,
            hand_drawn_seed,
            dark_mode,
            html_labels,
            markdown_auto_wrap,
            has_theme_css,
            has_non_blank_theme_css,
            theme_background,
            max_edges,
            max_text_size,
            explicit,
            #[cfg(any(feature = "css-style", feature = "lean-text-layout"))]
            typography: ResolvedTypographyConfig::from_lookup(cfg),
        }
    }

    pub fn theme(&self) -> Option<&str> {
        self.theme.as_deref()
    }

    pub const fn look(&self) -> DiagramLook<'static> {
        self.look
    }

    pub fn layout(&self) -> Option<&str> {
        self.layout.as_deref()
    }

    pub fn security_level(&self) -> Option<&SecurityLevel> {
        self.security_level.as_ref()
    }

    pub fn security_level_str(&self) -> Option<&str> {
        self.security_level.as_ref().map(SecurityLevel::as_str)
    }

    pub const fn is_security_level_loose(&self) -> bool {
        matches!(self.security_level, Some(SecurityLevel::Loose))
    }

    #[cfg(feature = "html")]
    pub fn navigation_security(&self) -> crate::svg_security::MermaidNavigationSecurity {
        crate::svg_security::MermaidNavigationSecurity::from_security_level(
            self.security_level.as_ref(),
        )
    }

    pub const fn hand_drawn_seed(&self) -> HandDrawnSeedConfig {
        self.hand_drawn_seed
    }

    pub const fn hand_drawn_seed_with(&self, policy: HandDrawnSeedPolicy) -> Option<f64> {
        self.hand_drawn_seed.resolve(policy)
    }

    pub fn hand_drawn_seed_or_zero(&self, policy: HandDrawnSeedPolicy) -> f64 {
        self.hand_drawn_seed.resolve_or_zero(policy)
    }

    pub const fn dark_mode(&self) -> Option<bool> {
        self.dark_mode
    }

    pub const fn html_labels(&self) -> HtmlLabelsConfig {
        self.html_labels
    }

    pub const fn html_labels_with(&self, policy: HtmlLabelsPolicy) -> bool {
        self.html_labels.resolve(policy)
    }

    pub const fn markdown_auto_wrap(&self) -> bool {
        self.markdown_auto_wrap
    }

    pub const fn has_theme_css(&self) -> bool {
        self.has_theme_css
    }

    pub const fn has_non_blank_theme_css(&self) -> bool {
        self.has_non_blank_theme_css
    }

    pub fn theme_background(&self) -> Option<&str> {
        self.theme_background.as_deref()
    }

    pub const fn max_edges(&self) -> Option<u64> {
        self.max_edges
    }

    pub const fn max_text_size(&self) -> Option<u64> {
        self.max_text_size
    }

    pub const fn explicit(&self) -> ExplicitRootFlags {
        self.explicit
    }

    #[cfg(any(feature = "css-style", feature = "lean-text-layout"))]
    pub fn root_font_family(&self) -> Option<&str> {
        self.typography.root_font_family.as_deref()
    }

    #[cfg(any(feature = "css-style", feature = "lean-text-layout"))]
    pub fn theme_font_family(&self) -> Option<&str> {
        self.typography.theme_font_family.as_deref()
    }

    /// Resolves a normalized font-family stack together with its originating config path under the
    /// requested family policy without re-running `cssparser`.
    #[cfg(any(feature = "css-style", feature = "lean-text-layout"))]
    pub fn font_family_source(&self, policy: FontFamilyPolicy) -> Option<(&str, &'static str)> {
        let typo = &self.typography;
        match policy {
            FontFamilyPolicy::ThemeThenRoot => typo
                .theme_font_family
                .as_deref()
                .map(|font| (font, "themeVariables.fontFamily"))
                .or_else(|| {
                    typo.root_font_family
                        .as_deref()
                        .map(|font| (font, "fontFamily"))
                }),
            FontFamilyPolicy::ThemeThenRootOrFirstArray => typo
                .theme_font_family
                .as_deref()
                .or(typo.theme_font_family_array.as_deref())
                .map(|font| (font, "themeVariables.fontFamily"))
                .or_else(|| {
                    typo.root_font_family
                        .as_deref()
                        .or(typo.root_font_family_array.as_deref())
                        .map(|font| (font, "fontFamily"))
                }),
            FontFamilyPolicy::RootOnlyCssProperty => {
                if typo.root_font_family_blank {
                    Some(("", "fontFamily"))
                } else {
                    typo.root_font_family
                        .as_deref()
                        .map(|font| (font, "fontFamily"))
                }
            }
            FontFamilyPolicy::RootOnlyOrFirstArray => typo
                .root_font_family
                .as_deref()
                .or(typo.root_font_family_array.as_deref())
                .map(|font| (font, "fontFamily")),
            FontFamilyPolicy::FlowchartGeneratedThemeAware => {
                match (
                    typo.root_font_family.as_deref(),
                    typo.theme_font_family.as_deref(),
                ) {
                    (Some(top), Some(theme))
                        if theme == MERMAID_DEFAULT_FONT_FAMILY_CSS
                            && !self.explicit.theme_font_family() =>
                    {
                        Some((top, "fontFamily"))
                    }
                    (_, Some(theme)) => Some((theme, "themeVariables.fontFamily")),
                    (Some(top), None) => Some((top, "fontFamily")),
                    (None, None) => None,
                }
            }
            FontFamilyPolicy::RootThenTheme => {
                if typo.root_font_family_raw_present {
                    typo.root_font_family
                        .as_deref()
                        .map(|font| (font, "fontFamily"))
                } else {
                    typo.theme_font_family
                        .as_deref()
                        .map(|font| (font, "themeVariables.fontFamily"))
                }
            }
        }
    }

    /// Resolves the CSS font-family stack under the requested family policy, falling back to
    /// [`MERMAID_DEFAULT_FONT_FAMILY_CSS`] when no configured candidate applies.
    #[cfg(any(feature = "css-style", feature = "lean-text-layout"))]
    pub fn font_family_css(&self, policy: FontFamilyPolicy) -> &str {
        self.font_family_source(policy)
            .map_or(MERMAID_DEFAULT_FONT_FAMILY_CSS, |(font, _)| font)
    }

    /// Resolves the root `fontFamily` for ER measurement calculations: absent falls back to the
    /// Mermaid default, while a present string that fails CSS normalization yields `""`.
    #[cfg(any(feature = "css-style", feature = "lean-text-layout"))]
    pub fn root_font_family_normalized_or_empty(&self) -> &str {
        if !self.typography.root_font_family_raw_present {
            return MERMAID_DEFAULT_FONT_FAMILY_CSS;
        }
        self.typography.root_font_family.as_deref().unwrap_or("")
    }

    /// Returns the first explicitly owned normalized font family (`themeVariables.fontFamily`,
    /// then `fontFamily`) when decoded from a [`PresentationConfig`].
    #[cfg(any(feature = "css-style", feature = "lean-text-layout"))]
    pub fn owned_theme_or_root_font_family(&self) -> Option<&str> {
        if self.explicit.theme_font_family()
            && let Some(font) = self.typography.theme_font_family.as_deref()
        {
            return Some(font);
        }
        if self.explicit.root_font_family()
            && let Some(font) = self.typography.root_font_family.as_deref()
        {
            return Some(font);
        }
        None
    }

    /// Returns the explicitly owned root `fontFamily`, normalized, when decoded from a
    /// [`PresentationConfig`].
    #[cfg(any(feature = "css-style", feature = "lean-text-layout"))]
    pub fn owned_root_font_family(&self) -> Option<&str> {
        self.explicit
            .root_font_family()
            .then_some(self.typography.root_font_family.as_deref())
            .flatten()
    }

    #[cfg(any(feature = "css-style", feature = "lean-text-layout"))]
    pub const fn root_font_size_css_px(&self) -> Option<f64> {
        self.typography.root_font_size_css_px
    }

    #[cfg(any(feature = "css-style", feature = "lean-text-layout"))]
    pub const fn root_font_size_number_px(&self) -> Option<f64> {
        self.typography.root_font_size_number_px
    }

    #[cfg(any(feature = "css-style", feature = "lean-text-layout"))]
    pub const fn theme_font_size_absolute_px(&self) -> Option<f64> {
        self.typography.theme_font_size_absolute_px
    }

    #[cfg(any(feature = "css-style", feature = "lean-text-layout"))]
    pub fn theme_or_root_font_size_px(&self) -> Option<(f64, &'static str)> {
        self.typography
            .theme_font_size_absolute_px
            .filter(|size| size.is_finite() && *size >= 0.0)
            .map(|size| (size, "themeVariables.fontSize"))
            .or_else(|| {
                self.typography
                    .root_font_size_css_px
                    .filter(|size| size.is_finite() && *size >= 0.0)
                    .map(|size| (size, "fontSize"))
            })
    }

    #[cfg(any(feature = "css-style", feature = "lean-text-layout"))]
    pub fn theme_or_root_font_size_px_or(&self, default: f64) -> f64 {
        self.theme_or_root_font_size_px()
            .map_or(default, |(size, _)| size)
    }

    #[cfg(any(feature = "css-style", feature = "lean-text-layout"))]
    pub fn theme_css_or_root_number_font_size_px(&self) -> Option<(f64, &'static str)> {
        self.typography
            .theme_font_size_absolute_px
            .filter(|size| size.is_finite() && *size >= 0.0)
            .map(|size| (size, "themeVariables.fontSize"))
            .or_else(|| {
                self.typography
                    .root_font_size_number_px
                    .filter(|size| size.is_finite() && *size >= 0.0)
                    .map(|size| (size, "fontSize"))
            })
    }

    #[cfg(any(feature = "css-style", feature = "lean-text-layout"))]
    pub fn theme_css_or_root_number_font_size_px_or(&self, default: f64) -> f64 {
        self.theme_css_or_root_number_font_size_px()
            .map_or(default, |(size, _)| size)
    }

    #[cfg(any(feature = "css-style", feature = "lean-text-layout"))]
    pub fn owned_theme_or_root_font_size_px(&self) -> Option<f64> {
        self.explicit
            .theme_font_size()
            .then_some(self.typography.theme_font_size_absolute_px)
            .flatten()
            .filter(|size| size.is_finite() && *size >= 0.0)
            .or_else(|| {
                self.explicit
                    .root_font_size()
                    .then_some(self.typography.root_font_size_css_px)
                    .flatten()
                    .filter(|size| size.is_finite() && *size >= 0.0)
            })
    }

    #[cfg(any(feature = "css-style", feature = "lean-text-layout"))]
    pub fn root_font_weight(&self) -> Option<&str> {
        self.typography.root_font_weight.as_deref()
    }
}

fn intern_known_theme(raw: &str) -> Cow<'static, str> {
    match raw {
        "default" => Cow::Borrowed("default"),
        "dark" => Cow::Borrowed("dark"),
        "forest" => Cow::Borrowed("forest"),
        "neutral" => Cow::Borrowed("neutral"),
        "base" => Cow::Borrowed("base"),
        "neo" => Cow::Borrowed("neo"),
        "neo-dark" => Cow::Borrowed("neo-dark"),
        "redux" => Cow::Borrowed("redux"),
        "redux-dark" => Cow::Borrowed("redux-dark"),
        "redux-color" => Cow::Borrowed("redux-color"),
        "redux-dark-color" => Cow::Borrowed("redux-dark-color"),
        "mc" => Cow::Borrowed("mc"),
        other => Cow::Owned(other.to_owned()),
    }
}

fn intern_known_layout(raw: &str) -> Cow<'static, str> {
    match raw {
        "dagre" => Cow::Borrowed("dagre"),
        "dagre-d3" => Cow::Borrowed("dagre-d3"),
        "dagre-wrapper" => Cow::Borrowed("dagre-wrapper"),
        "elk" => Cow::Borrowed("elk"),
        "shoal" => Cow::Borrowed("shoal"),
        "grid" => Cow::Borrowed("grid"),
        "layered" => Cow::Borrowed("layered"),
        "cose-bilkent" => Cow::Borrowed("cose-bilkent"),
        "tidy-tree" => Cow::Borrowed("tidy-tree"),
        "swimlane" => Cow::Borrowed("swimlane"),
        "fixed" => Cow::Borrowed("fixed"),
        other => Cow::Owned(other.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_model::presentation::FrozenPresentationConfigParts;
    use merman_model::resources::InputResourcePolicy;
    use merman_model::{MermaidConfig, OperationControl};
    use serde_json::json;
    use std::collections::BTreeSet;
    use std::sync::Arc;

    fn presentation_with_explicit(value: Value, explicit: &[&str]) -> PresentationConfig {
        let paths = explicit
            .iter()
            .map(|path| Arc::from(*path))
            .collect::<BTreeSet<_>>();
        PresentationConfig::try_from_frozen_parts_controlled(
            FrozenPresentationConfigParts::new(MermaidConfig::from_value(value))
                .with_explicit_config_paths(Arc::new(paths)),
            &InputResourcePolicy::default(),
            &OperationControl::new(),
        )
        .unwrap()
        .unwrap()
    }

    #[test]
    fn resolved_root_config_decodes_all_scalar_root_fields_once() {
        let cfg = json!({
            "theme": "redux-dark-color",
            "look": " handDrawn ",
            "layout": "shoal",
            "securityLevel": "loose",
            "handDrawnSeed": 17,
            "darkMode": true,
            "markdownAutoWrap": false,
            "themeCSS": ".node { fill: red; }",
            "themeVariables": { "background": "#123456" },
            "maxEdges": 750,
            "maxTextSize": 80000
        });
        let resolved = ResolvedRootConfig::from_config(&cfg);

        assert_eq!(resolved.theme(), Some("redux-dark-color"));
        assert_eq!(resolved.look().as_str(), "handDrawn");
        assert!(resolved.look().is_hand_drawn());
        assert_eq!(resolved.layout(), Some("shoal"));
        assert_eq!(resolved.security_level(), Some(&SecurityLevel::Loose));
        assert_eq!(resolved.security_level_str(), Some("loose"));
        assert!(resolved.is_security_level_loose());
        assert_eq!(
            resolved.hand_drawn_seed_with(HandDrawnSeedPolicy::JsonNumber),
            Some(17.0)
        );
        assert_eq!(
            resolved.hand_drawn_seed_with(HandDrawnSeedPolicy::CompatNumber),
            Some(17.0)
        );
        assert_eq!(resolved.dark_mode(), Some(true));
        assert!(!resolved.markdown_auto_wrap());
        assert!(resolved.has_theme_css());
        assert!(resolved.has_non_blank_theme_css());
        assert_eq!(resolved.theme_background(), Some("#123456"));
        assert_eq!(resolved.max_edges(), Some(750));
        assert_eq!(resolved.max_text_size(), Some(80_000));

        let blank_css = ResolvedRootConfig::from_config(&json!({"themeCSS": "   \n\t "}));
        assert!(blank_css.has_theme_css());
        assert!(!blank_css.has_non_blank_theme_css());

        let sentinel_css = ResolvedRootConfig::from_config(&json!({
            "themeCSS": crate::config::UNBALANCED_CSS_SENTINEL
        }));
        assert!(sentinel_css.has_theme_css());
        assert!(!sentinel_css.has_non_blank_theme_css());
    }

    #[cfg(all(feature = "resources", feature = "svg-profile"))]
    #[test]
    fn admit_compact_theme_css_charges_work_and_enforces_uniform_sentinel_contract() {
        use crate::Error;
        use crate::config::{UNBALANCED_CSS_SENTINEL, admit_compact_theme_css};
        use crate::resources::{OperationWorkMeter, RenderResourcePolicy, ResourceLimitId};
        use crate::svg_output::SvgOutputProfile;

        let blank_meter = OperationWorkMeter::new(RenderResourcePolicy::default());
        let big_blank = " ".repeat(4096);
        admit_compact_theme_css(
            &json!({ "themeCSS": big_blank }),
            false,
            &blank_meter,
            "authored-css",
        )
        .expect("blank themeCSS must be admitted");
        assert_eq!(blank_meter.used(), 1 + 4096usize.div_ceil(32));

        let sentinel_meter = OperationWorkMeter::new(RenderResourcePolicy::default());
        admit_compact_theme_css(
            &json!({ "themeCSS": format!("  {UNBALANCED_CSS_SENTINEL}  ") }),
            false,
            &sentinel_meter,
            "authored-css",
        )
        .expect("unbalanced CSS sentinel must be admitted uniformly");
        assert!(sentinel_meter.used() > 0);

        let untrusted = admit_compact_theme_css(
            &json!({ "themeCSS": ".node { fill: red; }" }),
            false,
            &OperationWorkMeter::new(RenderResourcePolicy::default()),
            "authored-css",
        );
        assert!(matches!(untrusted, Err(Error::UntrustedThemeCss)));

        let trusted = admit_compact_theme_css(
            &json!({ "themeCSS": ".node { fill: red; }" }),
            true,
            &OperationWorkMeter::new(RenderResourcePolicy::default()),
            "family-authored-css",
        );
        assert!(matches!(
            trusted,
            Err(Error::UnsupportedSvgOutputProfile {
                profile: SvgOutputProfile::NativeCompact,
                reason: "family-authored-css",
            })
        ));

        let tight = OperationWorkMeter::new(
            RenderResourcePolicy::default()
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 4)
                .unwrap(),
        );
        let limited = admit_compact_theme_css(
            &json!({ "themeCSS": " ".repeat(1024) }),
            false,
            &tight,
            "authored-css",
        );
        assert!(matches!(limited, Err(Error::ResourceLimitExceeded(_))));
    }

    #[test]
    fn security_level_distinguishes_exact_loose_from_whitespace_and_unknown() {
        for (raw, expected_loose) in [
            ("loose", true),
            (" loose ", false),
            ("strict", false),
            ("antiscript", false),
            ("sandbox", false),
            ("custom", false),
        ] {
            let resolved = ResolvedRootConfig::from_config(&json!({"securityLevel": raw}));
            assert_eq!(resolved.security_level_str(), Some(raw));
            assert_eq!(resolved.is_security_level_loose(), expected_loose, "{raw}");
        }
        let absent = ResolvedRootConfig::from_config(&json!({}));
        assert_eq!(absent.security_level(), None);
        assert!(!absent.is_security_level_loose());
    }

    #[test]
    fn html_labels_policies_preserve_all_five_upstream_strategies() {
        let cfg = json!({
            "htmlLabels": false,
            "flowchart": { "htmlLabels": true }
        });
        let resolved = ResolvedRootConfig::from_config(&cfg);
        assert!(!resolved.html_labels_with(HtmlLabelsPolicy::Effective));
        assert!(!resolved.html_labels_with(HtmlLabelsPolicy::RootDefaultTrue));
        assert!(!resolved.html_labels_with(HtmlLabelsPolicy::RootDefaultFalse));
        assert!(!resolved.html_labels_with(HtmlLabelsPolicy::EvaluateRoot));
        assert!(resolved.html_labels_with(HtmlLabelsPolicy::EvaluateFlowchart));

        let fallback = ResolvedRootConfig::from_config(&json!({
            "flowchart": { "htmlLabels": false }
        }));
        assert!(!fallback.html_labels_with(HtmlLabelsPolicy::Effective));
        assert!(fallback.html_labels_with(HtmlLabelsPolicy::RootDefaultTrue));
        assert!(!fallback.html_labels_with(HtmlLabelsPolicy::RootDefaultFalse));
        assert!(fallback.html_labels_with(HtmlLabelsPolicy::EvaluateRoot));
        assert!(!fallback.html_labels_with(HtmlLabelsPolicy::EvaluateFlowchart));

        for falsy in [
            json!(false),
            json!(null),
            json!(0),
            json!("false"),
            json!(" FALSE "),
            json!("null"),
            json!("0"),
        ] {
            let resolved = ResolvedRootConfig::from_config(&json!({
                "htmlLabels": falsy,
                "flowchart": { "htmlLabels": falsy }
            }));
            assert!(
                !resolved.html_labels_with(HtmlLabelsPolicy::EvaluateRoot),
                "{falsy}"
            );
            assert!(
                !resolved.html_labels_with(HtmlLabelsPolicy::EvaluateFlowchart),
                "{falsy}"
            );
        }

        for truthy in [
            json!(true),
            json!(1),
            json!("true"),
            json!("yes"),
            json!({}),
        ] {
            let resolved = ResolvedRootConfig::from_config(&json!({
                "htmlLabels": truthy,
                "flowchart": { "htmlLabels": truthy }
            }));
            assert!(
                resolved.html_labels_with(HtmlLabelsPolicy::EvaluateRoot),
                "{truthy}"
            );
            assert!(
                resolved.html_labels_with(HtmlLabelsPolicy::EvaluateFlowchart),
                "{truthy}"
            );
        }
    }

    #[test]
    fn hand_drawn_seed_policies_distinguish_json_number_and_compat_string() {
        let numeric = ResolvedRootConfig::from_config(&json!({"handDrawnSeed": -7.5}));
        assert_eq!(
            numeric.hand_drawn_seed_with(HandDrawnSeedPolicy::JsonNumber),
            Some(-7.5)
        );
        assert_eq!(
            numeric.hand_drawn_seed_with(HandDrawnSeedPolicy::CompatNumber),
            Some(-7.5)
        );

        let stringified = ResolvedRootConfig::from_config(&json!({"handDrawnSeed": "17"}));
        assert_eq!(
            stringified.hand_drawn_seed_with(HandDrawnSeedPolicy::JsonNumber),
            None
        );
        assert_eq!(
            stringified.hand_drawn_seed_or_zero(HandDrawnSeedPolicy::JsonNumber),
            0.0
        );
        assert_eq!(
            stringified.hand_drawn_seed_with(HandDrawnSeedPolicy::CompatNumber),
            Some(17.0)
        );
    }

    #[test]
    fn explicit_root_flags_capture_presentation_provenance() {
        let presentation = presentation_with_explicit(
            json!({
                "fontFamily": "Inter, sans-serif",
                "themeVariables": {
                    "fontFamily": "\"trebuchet ms\", verdana, arial, sans-serif",
                    "nodeTextColor": "#111",
                    "radius": 6
                },
                "flowchart": { "curve": "linear" }
            }),
            &[
                "fontFamily",
                "themeVariables.nodeTextColor",
                "themeVariables.radius",
                "flowchart.curve",
            ],
        );
        let resolved = ResolvedRootConfig::from_presentation(&presentation);
        assert!(resolved.explicit().has_provenance());
        assert!(resolved.explicit().root_font_family());
        assert!(!resolved.explicit().theme_font_family());
        assert!(resolved.explicit().theme_node_text_color());
        assert!(resolved.explicit().node_or_root_text_color());
        assert!(!resolved.explicit().theme_text_color());
        assert!(resolved.explicit().theme_radius());
        assert!(!resolved.explicit().theme_stroke_width());
        assert!(resolved.explicit().flowchart_curve());
    }

    #[cfg(any(feature = "css-style", feature = "lean-text-layout"))]
    #[test]
    fn font_family_policies_converge_without_re_normalizing() {
        let (root_font, theme_font, array_root_font) = if cfg!(feature = "css-style") {
            ("Root Sans,sans-serif", "Georgia,serif", "Courier,monospace")
        } else {
            (
                r#""Root Sans", sans-serif"#,
                r#""Georgia", serif"#,
                r#""Courier", monospace"#,
            )
        };
        let presentation = presentation_with_explicit(
            json!({
                "fontFamily": "Root Sans, sans-serif",
                "themeVariables": {
                    "fontFamily": "\"trebuchet ms\", verdana, arial, sans-serif"
                }
            }),
            &["fontFamily"],
        );
        let resolved = ResolvedRootConfig::from_presentation(&presentation);
        assert_eq!(
            resolved.font_family_source(FontFamilyPolicy::ThemeThenRoot),
            Some((MERMAID_DEFAULT_FONT_FAMILY_CSS, "themeVariables.fontFamily"))
        );
        assert_eq!(
            resolved.font_family_source(FontFamilyPolicy::FlowchartGeneratedThemeAware),
            Some((root_font, "fontFamily"))
        );
        assert_eq!(
            resolved.font_family_css(FontFamilyPolicy::RootOnlyCssProperty),
            root_font
        );
        assert_eq!(
            resolved.font_family_source(FontFamilyPolicy::RootThenTheme),
            Some((root_font, "fontFamily"))
        );
        assert_eq!(resolved.owned_theme_or_root_font_family(), Some(root_font));

        let authored_default_theme = presentation_with_explicit(
            json!({
                "fontFamily": "Root Sans, sans-serif",
                "themeVariables": {
                    "fontFamily": "\"trebuchet ms\", verdana, arial, sans-serif"
                }
            }),
            &["fontFamily", "themeVariables.fontFamily"],
        );
        let resolved_authored = ResolvedRootConfig::from_presentation(&authored_default_theme);
        assert_eq!(
            resolved_authored.font_family_source(FontFamilyPolicy::FlowchartGeneratedThemeAware),
            Some((MERMAID_DEFAULT_FONT_FAMILY_CSS, "themeVariables.fontFamily"))
        );

        let blank_root = ResolvedRootConfig::from_config(&json!({"fontFamily": "   "}));
        assert_eq!(
            blank_root.font_family_css(FontFamilyPolicy::RootOnlyCssProperty),
            ""
        );
        assert_eq!(
            blank_root.font_family_css(FontFamilyPolicy::RootOnlyOrFirstArray),
            MERMAID_DEFAULT_FONT_FAMILY_CSS
        );
        assert_eq!(blank_root.root_font_family_normalized_or_empty(), "");

        let array_cfg = ResolvedRootConfig::from_config(&json!({
            "fontFamily": ["Courier, monospace", "Ignored"],
            "themeVariables": { "fontFamily": ["Georgia, serif", "Ignored"] }
        }));
        assert_eq!(
            array_cfg.font_family_source(FontFamilyPolicy::ThemeThenRoot),
            None
        );
        assert_eq!(
            array_cfg.font_family_source(FontFamilyPolicy::ThemeThenRootOrFirstArray),
            Some((theme_font, "themeVariables.fontFamily"))
        );
        assert_eq!(
            array_cfg.font_family_css(FontFamilyPolicy::RootOnlyOrFirstArray),
            array_root_font
        );

        let invalid_root_with_valid_theme = ResolvedRootConfig::from_config(&json!({
            "fontFamily": "24px",
            "themeVariables": { "fontFamily": "Georgia, serif" }
        }));
        assert_eq!(
            invalid_root_with_valid_theme.font_family_source(FontFamilyPolicy::RootThenTheme),
            None
        );
        assert_eq!(
            invalid_root_with_valid_theme.font_family_source(FontFamilyPolicy::ThemeThenRoot),
            Some((theme_font, "themeVariables.fontFamily"))
        );
    }
}
