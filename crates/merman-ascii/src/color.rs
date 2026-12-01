#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AsciiColorMode {
    #[default]
    Plain,
    Ansi16,
    Ansi256,
    TrueColor,
    Html,
}

impl std::str::FromStr for AsciiColorMode {
    type Err = crate::options::AsciiOptionParseError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "plain" | "none" => Ok(Self::Plain),
            "ansi16" | "ansi-16" | "ansi_16" => Ok(Self::Ansi16),
            "ansi256" | "ansi-256" | "ansi_256" => Ok(Self::Ansi256),
            "truecolor" | "true-color" | "true_color" => Ok(Self::TrueColor),
            "html" => Ok(Self::Html),
            _ => Err(crate::options::AsciiOptionParseError::new(
                "expected `plain`, `ansi16`, `ansi256`, `truecolor`, or `html`",
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AsciiRgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl AsciiRgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub const fn from_hex24(rgb: u32) -> Self {
        Self {
            r: ((rgb >> 16) & 0xff) as u8,
            g: ((rgb >> 8) & 0xff) as u8,
            b: (rgb & 0xff) as u8,
        }
    }

    pub fn parse_css(value: &str) -> Option<Self> {
        crate::style_color::parse_css_color(value)
    }
}

#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AsciiColorRole {
    /// A semantic canvas or filled-surface region.
    Surface,
    /// Primary authored and renderer-owned text.
    Text,
    /// Secondary text that may be de-emphasized by an explicit palette.
    MutedText,
    /// A diagram or document title.
    Title,
    /// A group, section, or control-frame heading.
    Section,
    /// A renderer-owned diagnostic or lossiness explanation.
    Diagnostic,
    /// A positive or active status emphasis.
    StatusEmphasis,
    NodeBorder,
    GroupBorder,
    EdgeLine,
    EdgeArrow,
    EdgeLabel,
    Junction,
    SequenceLifeline,
    SequenceActivation,
    SequenceFrame,
    ChartAxis,
    ChartSeries(usize),
}

const CHART_SERIES_COLORS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct AsciiTerminalPalette {
    pub foreground: AsciiRgb,
    pub background: AsciiRgb,
    pub line: Option<AsciiRgb>,
    pub accent: Option<AsciiRgb>,
    pub muted: Option<AsciiRgb>,
    pub surface: Option<AsciiRgb>,
    pub border: Option<AsciiRgb>,
}

impl AsciiTerminalPalette {
    pub const fn new(foreground: AsciiRgb, background: AsciiRgb) -> Self {
        Self {
            foreground,
            background,
            line: None,
            accent: None,
            muted: None,
            surface: None,
            border: None,
        }
    }

    pub const fn with_line(mut self, color: AsciiRgb) -> Self {
        self.line = Some(color);
        self
    }

    pub const fn with_accent(mut self, color: AsciiRgb) -> Self {
        self.accent = Some(color);
        self
    }

    pub const fn with_muted(mut self, color: AsciiRgb) -> Self {
        self.muted = Some(color);
        self
    }

    pub const fn with_surface(mut self, color: AsciiRgb) -> Self {
        self.surface = Some(color);
        self
    }

    pub const fn with_border(mut self, color: AsciiRgb) -> Self {
        self.border = Some(color);
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AsciiColorTheme {
    surface: AsciiRgb,
    text: AsciiRgb,
    muted_text: AsciiRgb,
    title: AsciiRgb,
    section: AsciiRgb,
    diagnostic: AsciiRgb,
    status_emphasis: AsciiRgb,
    node_border: AsciiRgb,
    group_border: AsciiRgb,
    edge_line: AsciiRgb,
    edge_arrow: AsciiRgb,
    edge_label: AsciiRgb,
    junction: AsciiRgb,
    sequence_lifeline: AsciiRgb,
    sequence_activation: AsciiRgb,
    sequence_frame: AsciiRgb,
    chart_axis: AsciiRgb,
    chart_series: [AsciiRgb; CHART_SERIES_COLORS],
}

impl Default for AsciiColorTheme {
    fn default() -> Self {
        Self::default_light()
    }
}

impl AsciiColorTheme {
    /// Projects a native theme's semantic colors into the terminal palette.
    pub fn from_resolved_v2(theme: &merman_theme_contract::v2::ResolvedThemeV2) -> Self {
        Self::from_resolved_v2_with_background(theme, None)
    }

    /// Projects a native theme's semantic colors into the terminal palette using an optional host
    /// background override for alpha compositing.
    pub fn from_resolved_v2_with_background(
        theme: &merman_theme_contract::v2::ResolvedThemeV2,
        background: Option<merman_theme_contract::v2::Color>,
    ) -> Self {
        Self::from_v2_colors(theme.roles(), theme.data(), theme.appearance(), background)
    }

    /// Projects the effective colors for a specific diagram family.
    pub fn from_family_v2(
        theme: &merman_theme_contract::v2::FamilyTheme,
        appearance: merman_theme_contract::v2::Appearance,
    ) -> Self {
        Self::from_family_v2_with_background(theme, appearance, None)
    }

    /// Projects the effective colors for a specific diagram family using an optional host
    /// background override for alpha compositing.
    pub fn from_family_v2_with_background(
        theme: &merman_theme_contract::v2::FamilyTheme,
        appearance: merman_theme_contract::v2::Appearance,
        background: Option<merman_theme_contract::v2::Color>,
    ) -> Self {
        Self::from_v2_colors(&theme.roles, &theme.data, appearance, background)
    }

    fn from_v2_colors(
        roles: &merman_theme_contract::v2::Roles,
        data: &merman_theme_contract::v2::DataPalette,
        appearance: merman_theme_contract::v2::Appearance,
        background: Option<merman_theme_contract::v2::Color>,
    ) -> Self {
        use merman_theme_contract::v2::{Appearance, Color};

        let backdrop = match appearance {
            Appearance::Light => Color::rgb(255, 255, 255),
            Appearance::Dark => Color::rgb(0, 0, 0),
        };
        let canvas = background
            .unwrap_or_else(|| roles.canvas.first_color())
            .composite(backdrop, 1.0);
        let rgb = |color: Color| {
            let [r, g, b, _] = color.composite(canvas, 1.0).channels();
            AsciiRgb::new(r, g, b)
        };
        let text = rgb(roles.text_primary);
        let title = rgb(roles.text_title);
        let connector = rgb(roles.stroke_connector);
        let guide = rgb(roles.stroke_guide);
        let border = rgb(roles.stroke_border);
        let status_info = rgb(roles.status_info);
        let edge_arrow = mix_rgb(connector, text, 35);
        let junction = mix_rgb(connector, border, 40);
        let sequence_frame = mix_rgb(guide, border, 50);

        Self {
            surface: rgb(roles.surface_node),
            text,
            muted_text: rgb(roles.text_muted),
            title,
            section: status_info,
            diagnostic: rgb(roles.status_warn),
            status_emphasis: rgb(roles.status_success),
            node_border: border,
            group_border: guide,
            edge_line: connector,
            edge_arrow,
            edge_label: text,
            junction,
            sequence_lifeline: guide,
            sequence_activation: rgb(roles.surface_emphasis),
            sequence_frame,
            chart_axis: connector,
            chart_series: std::array::from_fn(|index| rgb(data.ink(index))),
        }
    }

    /// Maps a Mermaid theme name (`dark`, `forest`, `neutral`, `default`, `base`, `neo`,
    /// `neo-dark`, `redux`, `redux-dark`, `mc`) into a terminal palette.
    #[must_use]
    pub fn from_mermaid_theme_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "dark" | "neo-dark" | "redux-dark" => Some(Self::default_dark()),
            "forest" => Some(Self::default_forest()),
            "neutral" => Some(Self::default_neutral()),
            "default" | "base" | "neo" | "redux" | "mc" => Some(Self::default_light()),
            _ => None,
        }
    }

    /// Derives a terminal palette from explicit Mermaid `theme`, `darkMode`, or `themeVariables`
    /// config entries. Returns `None` when the config carries no explicit Mermaid color intent.
    #[must_use]
    pub fn from_mermaid_config(config: &merman_model::MermaidConfig) -> Option<Self> {
        let raw_theme_name = config.get_str("theme").map(str::trim);
        let is_default_theme =
            raw_theme_name.is_some_and(|name| name.eq_ignore_ascii_case("default"));
        let explicit_theme = if is_default_theme {
            None
        } else {
            raw_theme_name.and_then(Self::from_mermaid_theme_name)
        };
        let explicit_dark_mode = config
            .get_bool("darkMode")
            .or_else(|| config.get_bool("themeVariables.darkMode"));

        let var_color = |key: &str| {
            let path = format!("themeVariables.{key}");
            config.get_str(&path).and_then(AsciiRgb::parse_css)
        };

        let background = var_color("background")
            .or_else(|| var_color("mainBkg"))
            .or_else(|| var_color("primaryColor"));
        let text = var_color("primaryTextColor").or_else(|| var_color("textColor"));
        let title = var_color("titleColor").or_else(|| var_color("textColor"));
        let line = var_color("lineColor");
        let border = var_color("primaryBorderColor").or_else(|| var_color("nodeBorder"));
        let group_border = var_color("clusterBorder").or_else(|| var_color("secondaryBorderColor"));
        let muted = var_color("secondaryTextColor").or_else(|| var_color("tertiaryTextColor"));
        let section = var_color("secondaryColor").or_else(|| var_color("clusterBkg"));
        let lifeline = var_color("actorLineColor");
        let activation =
            var_color("activationBkgColor").or_else(|| var_color("activationBorderColor"));
        let series_overrides: [Option<AsciiRgb>; CHART_SERIES_COLORS] = [
            var_color("cScale0"),
            var_color("cScale1"),
            var_color("cScale2"),
            var_color("cScale3"),
            var_color("cScale4"),
            var_color("cScale5"),
            var_color("cScale6"),
            var_color("cScale7"),
        ];

        let has_var_overrides = background.is_some()
            || text.is_some()
            || title.is_some()
            || line.is_some()
            || border.is_some()
            || group_border.is_some()
            || muted.is_some()
            || section.is_some()
            || lifeline.is_some()
            || activation.is_some()
            || series_overrides.iter().any(Option::is_some);

        let is_non_default_theme = raw_theme_name.is_some() && !is_default_theme;

        if !is_non_default_theme && explicit_dark_mode.is_none() && !has_var_overrides {
            return None;
        }

        let infer_dark = explicit_dark_mode.unwrap_or_else(|| {
            if let Some(bg) = background {
                is_dark_rgb(bg)
            } else {
                false
            }
        });

        let mut theme = explicit_theme.unwrap_or_else(|| {
            if infer_dark {
                Self::default_dark()
            } else {
                Self::default_light()
            }
        });

        if let Some(bg) = background {
            theme.surface = bg;
        }
        if let Some(fg) = text {
            theme.text = fg;
            theme.edge_label = fg;
        }
        if let Some(t) = title {
            theme.title = t;
        }
        if let Some(m) = muted {
            theme.muted_text = m;
        }
        if let Some(s) = section {
            theme.section = s;
        }
        if let Some(b) = border {
            theme.node_border = b;
            theme.sequence_frame = b;
        }
        if let Some(gb) = group_border {
            theme.group_border = gb;
        }
        if let Some(l) = line {
            theme.edge_line = l;
            theme.edge_arrow = mix_rgb(l, theme.text, 30);
            theme.junction = l;
            theme.chart_axis = l;
            if lifeline.is_none() {
                theme.sequence_lifeline = l;
            }
        }
        if let Some(ll) = lifeline {
            theme.sequence_lifeline = ll;
        }
        if let Some(act) = activation {
            theme.sequence_activation = act;
        }
        for (slot, override_color) in theme.chart_series.iter_mut().zip(series_overrides) {
            if let Some(color) = override_color {
                *slot = color;
            }
        }
        Some(theme)
    }

    pub const fn default_forest() -> Self {
        Self {
            surface: AsciiRgb::from_hex24(0xf0fdf4),
            text: AsciiRgb::from_hex24(0x14532d),
            muted_text: AsciiRgb::from_hex24(0x4d7c0f),
            title: AsciiRgb::from_hex24(0x15803d),
            section: AsciiRgb::from_hex24(0x0f766e),
            diagnostic: AsciiRgb::from_hex24(0xb45309),
            status_emphasis: AsciiRgb::from_hex24(0x16a34a),
            node_border: AsciiRgb::from_hex24(0x22c55e),
            group_border: AsciiRgb::from_hex24(0x86efac),
            edge_line: AsciiRgb::from_hex24(0x166534),
            edge_arrow: AsciiRgb::from_hex24(0x14532d),
            edge_label: AsciiRgb::from_hex24(0x14532d),
            junction: AsciiRgb::from_hex24(0x15803d),
            sequence_lifeline: AsciiRgb::from_hex24(0x4d7c0f),
            sequence_activation: AsciiRgb::from_hex24(0x16a34a),
            sequence_frame: AsciiRgb::from_hex24(0x22c55e),
            chart_axis: AsciiRgb::from_hex24(0x166534),
            chart_series: [
                AsciiRgb::from_hex24(0x15803d),
                AsciiRgb::from_hex24(0x0f766e),
                AsciiRgb::from_hex24(0x4d7c0f),
                AsciiRgb::from_hex24(0xb45309),
                AsciiRgb::from_hex24(0x0369a1),
                AsciiRgb::from_hex24(0x7c3aed),
                AsciiRgb::from_hex24(0xbe123c),
                AsciiRgb::from_hex24(0x3f6212),
            ],
        }
    }

    pub const fn default_neutral() -> Self {
        Self {
            surface: AsciiRgb::from_hex24(0xfafafa),
            text: AsciiRgb::from_hex24(0x171717),
            muted_text: AsciiRgb::from_hex24(0x525252),
            title: AsciiRgb::from_hex24(0x262626),
            section: AsciiRgb::from_hex24(0x404040),
            diagnostic: AsciiRgb::from_hex24(0xa16207),
            status_emphasis: AsciiRgb::from_hex24(0x15803d),
            node_border: AsciiRgb::from_hex24(0x737373),
            group_border: AsciiRgb::from_hex24(0xa3a3a3),
            edge_line: AsciiRgb::from_hex24(0x525252),
            edge_arrow: AsciiRgb::from_hex24(0x262626),
            edge_label: AsciiRgb::from_hex24(0x171717),
            junction: AsciiRgb::from_hex24(0x525252),
            sequence_lifeline: AsciiRgb::from_hex24(0x737373),
            sequence_activation: AsciiRgb::from_hex24(0x404040),
            sequence_frame: AsciiRgb::from_hex24(0x737373),
            chart_axis: AsciiRgb::from_hex24(0x525252),
            chart_series: [
                AsciiRgb::from_hex24(0x262626),
                AsciiRgb::from_hex24(0x525252),
                AsciiRgb::from_hex24(0x737373),
                AsciiRgb::from_hex24(0x404040),
                AsciiRgb::from_hex24(0x64748b),
                AsciiRgb::from_hex24(0x475569),
                AsciiRgb::from_hex24(0x334155),
                AsciiRgb::from_hex24(0x1e293b),
            ],
        }
    }

    pub const fn default_light() -> Self {
        Self {
            surface: AsciiRgb::from_hex24(0xf4f4f5),
            text: AsciiRgb::from_hex24(0x27272a),
            muted_text: AsciiRgb::from_hex24(0x71717a),
            title: AsciiRgb::from_hex24(0x1d4ed8),
            section: AsciiRgb::from_hex24(0x7c3aed),
            diagnostic: AsciiRgb::from_hex24(0xb45309),
            status_emphasis: AsciiRgb::from_hex24(0x15803d),
            node_border: AsciiRgb::from_hex24(0xa1a1aa),
            group_border: AsciiRgb::from_hex24(0xa1a1aa),
            edge_line: AsciiRgb::from_hex24(0x71717a),
            edge_arrow: AsciiRgb::from_hex24(0x52525b),
            edge_label: AsciiRgb::from_hex24(0x27272a),
            junction: AsciiRgb::from_hex24(0x71717a),
            sequence_lifeline: AsciiRgb::from_hex24(0x71717a),
            sequence_activation: AsciiRgb::from_hex24(0x2563eb),
            sequence_frame: AsciiRgb::from_hex24(0xa1a1aa),
            chart_axis: AsciiRgb::from_hex24(0x71717a),
            chart_series: [
                AsciiRgb::from_hex24(0x2563eb),
                AsciiRgb::from_hex24(0x16a34a),
                AsciiRgb::from_hex24(0xdc2626),
                AsciiRgb::from_hex24(0x9333ea),
                AsciiRgb::from_hex24(0xea580c),
                AsciiRgb::from_hex24(0x0891b2),
                AsciiRgb::from_hex24(0x4f46e5),
                AsciiRgb::from_hex24(0xbe123c),
            ],
        }
    }

    pub const fn default_dark() -> Self {
        Self {
            surface: AsciiRgb::from_hex24(0x18181b),
            text: AsciiRgb::from_hex24(0xe4e4e7),
            muted_text: AsciiRgb::from_hex24(0xa1a1aa),
            title: AsciiRgb::from_hex24(0x93c5fd),
            section: AsciiRgb::from_hex24(0xc4b5fd),
            diagnostic: AsciiRgb::from_hex24(0xfbbf24),
            status_emphasis: AsciiRgb::from_hex24(0x86efac),
            node_border: AsciiRgb::from_hex24(0x71717a),
            group_border: AsciiRgb::from_hex24(0x71717a),
            edge_line: AsciiRgb::from_hex24(0xa1a1aa),
            edge_arrow: AsciiRgb::from_hex24(0xd4d4d8),
            edge_label: AsciiRgb::from_hex24(0xe4e4e7),
            junction: AsciiRgb::from_hex24(0xa1a1aa),
            sequence_lifeline: AsciiRgb::from_hex24(0xa1a1aa),
            sequence_activation: AsciiRgb::from_hex24(0x60a5fa),
            sequence_frame: AsciiRgb::from_hex24(0x71717a),
            chart_axis: AsciiRgb::from_hex24(0xa1a1aa),
            chart_series: [
                AsciiRgb::from_hex24(0x60a5fa),
                AsciiRgb::from_hex24(0x4ade80),
                AsciiRgb::from_hex24(0xf87171),
                AsciiRgb::from_hex24(0xc084fc),
                AsciiRgb::from_hex24(0xfb923c),
                AsciiRgb::from_hex24(0x22d3ee),
                AsciiRgb::from_hex24(0x818cf8),
                AsciiRgb::from_hex24(0xfb7185),
            ],
        }
    }

    pub const fn from_terminal_palette(palette: AsciiTerminalPalette) -> Self {
        let surface = match palette.surface {
            Some(color) => color,
            None => palette.background,
        };
        let muted = match palette.muted {
            Some(color) => color,
            None => mix_rgb(palette.foreground, palette.background, 55),
        };
        let line = match palette.line {
            Some(color) => color,
            None => mix_rgb(palette.foreground, palette.background, 60),
        };
        let border = match palette.border {
            Some(color) => color,
            None => mix_rgb(palette.foreground, surface, 45),
        };
        let accent = match palette.accent {
            Some(color) => color,
            None => line,
        };
        let accent_soft = mix_rgb(accent, palette.background, 75);
        let accent_muted = mix_rgb(accent, palette.background, 55);
        let line_soft = mix_rgb(line, palette.background, 75);

        Self {
            surface,
            text: palette.foreground,
            muted_text: muted,
            title: accent,
            section: mix_rgb(accent, line, 60),
            diagnostic: accent,
            status_emphasis: accent,
            node_border: border,
            group_border: border,
            edge_line: line,
            edge_arrow: accent,
            edge_label: palette.foreground,
            junction: border,
            sequence_lifeline: line,
            sequence_activation: accent,
            sequence_frame: border,
            chart_axis: line,
            chart_series: [
                accent,
                line,
                accent_soft,
                line_soft,
                accent_muted,
                mix_rgb(line, palette.background, 55),
                mix_rgb(accent, line, 50),
                mix_rgb(palette.foreground, accent, 50),
            ],
        }
    }

    pub fn color_for(&self, role: AsciiColorRole) -> AsciiRgb {
        match role {
            AsciiColorRole::Surface => self.surface,
            AsciiColorRole::Text => self.text,
            AsciiColorRole::MutedText => self.muted_text,
            AsciiColorRole::Title => self.title,
            AsciiColorRole::Section => self.section,
            AsciiColorRole::Diagnostic => self.diagnostic,
            AsciiColorRole::StatusEmphasis => self.status_emphasis,
            AsciiColorRole::NodeBorder => self.node_border,
            AsciiColorRole::GroupBorder => self.group_border,
            AsciiColorRole::EdgeLine => self.edge_line,
            AsciiColorRole::EdgeArrow => self.edge_arrow,
            AsciiColorRole::EdgeLabel => self.edge_label,
            AsciiColorRole::Junction => self.junction,
            AsciiColorRole::SequenceLifeline => self.sequence_lifeline,
            AsciiColorRole::SequenceActivation => self.sequence_activation,
            AsciiColorRole::SequenceFrame => self.sequence_frame,
            AsciiColorRole::ChartAxis => self.chart_axis,
            AsciiColorRole::ChartSeries(index) => self.chart_series[index % CHART_SERIES_COLORS],
        }
    }

    pub fn with_role(mut self, role: AsciiColorRole, color: AsciiRgb) -> Self {
        match role {
            AsciiColorRole::Surface => self.surface = color,
            AsciiColorRole::Text => self.text = color,
            AsciiColorRole::MutedText => self.muted_text = color,
            AsciiColorRole::Title => self.title = color,
            AsciiColorRole::Section => self.section = color,
            AsciiColorRole::Diagnostic => self.diagnostic = color,
            AsciiColorRole::StatusEmphasis => self.status_emphasis = color,
            AsciiColorRole::NodeBorder => self.node_border = color,
            AsciiColorRole::GroupBorder => self.group_border = color,
            AsciiColorRole::EdgeLine => self.edge_line = color,
            AsciiColorRole::EdgeArrow => self.edge_arrow = color,
            AsciiColorRole::EdgeLabel => self.edge_label = color,
            AsciiColorRole::Junction => self.junction = color,
            AsciiColorRole::SequenceLifeline => self.sequence_lifeline = color,
            AsciiColorRole::SequenceActivation => self.sequence_activation = color,
            AsciiColorRole::SequenceFrame => self.sequence_frame = color,
            AsciiColorRole::ChartAxis => self.chart_axis = color,
            AsciiColorRole::ChartSeries(index) => {
                self.chart_series[index % CHART_SERIES_COLORS] = color;
            }
        }
        self
    }
}

const fn mix_rgb(foreground: AsciiRgb, background: AsciiRgb, foreground_percent: u8) -> AsciiRgb {
    let fg = foreground_percent as u16;
    let bg = 100 - fg;
    AsciiRgb::new(
        mix_channel(foreground.r, background.r, fg, bg),
        mix_channel(foreground.g, background.g, fg, bg),
        mix_channel(foreground.b, background.b, fg, bg),
    )
}

const fn mix_channel(foreground: u8, background: u8, fg: u16, bg: u16) -> u8 {
    (((foreground as u16 * fg) + (background as u16 * bg) + 50) / 100) as u8
}

/// Approximate perceived luminance check (BT.601 luma < 128) for inferring dark backgrounds.
const fn is_dark_rgb(color: AsciiRgb) -> bool {
    (299 * color.r as u32 + 587 * color.g as u32 + 114 * color.b as u32) < 128_000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_theme_projects_connectors_text_and_chart_inks() {
        use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};

        let theme = ThemeCompiler::new()
            .compile_preset(BuiltinPreset::Cyberpunk, None)
            .unwrap();
        let terminal = AsciiColorTheme::from_resolved_v2(&theme);
        assert_eq!(
            terminal.color_for(AsciiColorRole::Text),
            AsciiRgb::from_hex24(0xeaf4f0)
        );
        assert_eq!(
            terminal.color_for(AsciiColorRole::EdgeLine),
            AsciiRgb::from_hex24(0x29f3ec)
        );
        let [r, g, b, _] = theme.data().ink(1).channels();
        assert_eq!(
            terminal.color_for(AsciiColorRole::ChartSeries(1)),
            AsciiRgb::new(r, g, b)
        );
    }

    #[test]
    fn terminal_palette_derives_stable_roles_from_two_colors() {
        let theme = AsciiColorTheme::from_terminal_palette(AsciiTerminalPalette::new(
            AsciiRgb::from_hex24(0x000000),
            AsciiRgb::from_hex24(0xffffff),
        ));

        assert_eq!(
            theme.color_for(AsciiColorRole::Text),
            AsciiRgb::from_hex24(0x000000)
        );
        assert_eq!(
            theme.color_for(AsciiColorRole::MutedText),
            AsciiRgb::from_hex24(0x737373)
        );
        assert_eq!(
            theme.color_for(AsciiColorRole::NodeBorder),
            AsciiRgb::from_hex24(0x8c8c8c)
        );
        assert_eq!(
            theme.color_for(AsciiColorRole::EdgeLine),
            AsciiRgb::from_hex24(0x666666)
        );
        assert_eq!(
            theme.color_for(AsciiColorRole::EdgeArrow),
            AsciiRgb::from_hex24(0x666666)
        );
        assert_eq!(
            theme.color_for(AsciiColorRole::ChartSeries(0)),
            AsciiRgb::from_hex24(0x666666)
        );
    }

    #[test]
    fn terminal_palette_enrichment_changes_accent_and_preserves_explicit_overrides() {
        let theme = AsciiColorTheme::from_terminal_palette(
            AsciiTerminalPalette::new(
                AsciiRgb::from_hex24(0x101010),
                AsciiRgb::from_hex24(0xf0f0f0),
            )
            .with_line(AsciiRgb::from_hex24(0x202020))
            .with_accent(AsciiRgb::from_hex24(0x3366ff))
            .with_muted(AsciiRgb::from_hex24(0x777777))
            .with_surface(AsciiRgb::from_hex24(0xe0e0e0))
            .with_border(AsciiRgb::from_hex24(0x999999)),
        )
        .with_role(AsciiColorRole::EdgeArrow, AsciiRgb::from_hex24(0xff0000));

        assert_eq!(
            theme.color_for(AsciiColorRole::Text),
            AsciiRgb::from_hex24(0x101010)
        );
        assert_eq!(
            theme.color_for(AsciiColorRole::MutedText),
            AsciiRgb::from_hex24(0x777777)
        );
        assert_eq!(
            theme.color_for(AsciiColorRole::NodeBorder),
            AsciiRgb::from_hex24(0x999999)
        );
        assert_eq!(
            theme.color_for(AsciiColorRole::EdgeLine),
            AsciiRgb::from_hex24(0x202020)
        );
        assert_eq!(
            theme.color_for(AsciiColorRole::EdgeArrow),
            AsciiRgb::from_hex24(0xff0000)
        );
        assert_eq!(
            theme.color_for(AsciiColorRole::ChartSeries(0)),
            AsciiRgb::from_hex24(0x3366ff)
        );
    }

    #[test]
    fn rgb_parses_css_colors_for_public_theme_inputs() {
        assert_eq!(
            AsciiRgb::parse_css("#123456"),
            Some(AsciiRgb::from_hex24(0x123456))
        );
        assert_eq!(
            AsciiRgb::parse_css("rgb(1, 2, 3)"),
            Some(AsciiRgb::new(1, 2, 3))
        );
        assert_eq!(AsciiRgb::parse_css("transparent"), None);
    }

    #[test]
    fn mermaid_config_maps_dark_forest_neutral_and_theme_variables() {
        use merman_model::MermaidConfig;

        assert_eq!(
            AsciiColorTheme::from_mermaid_config(&MermaidConfig::default()),
            None,
            "default empty MermaidConfig should not override caller palette"
        );

        let dark = MermaidConfig::from_value(serde_json::json!({ "theme": "dark" }));
        assert_eq!(
            AsciiColorTheme::from_mermaid_config(&dark),
            Some(AsciiColorTheme::default_dark())
        );

        let forest = MermaidConfig::from_value(serde_json::json!({ "theme": "forest" }));
        assert_eq!(
            AsciiColorTheme::from_mermaid_config(&forest),
            Some(AsciiColorTheme::default_forest())
        );

        let neutral = MermaidConfig::from_value(serde_json::json!({ "theme": "neutral" }));
        assert_eq!(
            AsciiColorTheme::from_mermaid_config(&neutral),
            Some(AsciiColorTheme::default_neutral())
        );

        let custom = MermaidConfig::from_value(serde_json::json!({
            "theme": "dark",
            "themeVariables": {
                "primaryTextColor": "#f8fafc",
                "lineColor": "#38bdf8",
                "primaryBorderColor": "#818cf8",
                "cScale0": "#22c55e",
                "badColor": "not-a-color"
            }
        }));
        let resolved = AsciiColorTheme::from_mermaid_config(&custom).unwrap();
        assert_eq!(
            resolved.color_for(AsciiColorRole::Text),
            AsciiRgb::from_hex24(0xf8fafc)
        );
        assert_eq!(
            resolved.color_for(AsciiColorRole::EdgeLine),
            AsciiRgb::from_hex24(0x38bdf8)
        );
        assert_eq!(
            resolved.color_for(AsciiColorRole::NodeBorder),
            AsciiRgb::from_hex24(0x818cf8)
        );
        assert_eq!(
            resolved.color_for(AsciiColorRole::ChartSeries(0)),
            AsciiRgb::from_hex24(0x22c55e)
        );

        let dark_mode_only = MermaidConfig::from_value(serde_json::json!({ "darkMode": true }));
        assert_eq!(
            AsciiColorTheme::from_mermaid_config(&dark_mode_only),
            Some(AsciiColorTheme::default_dark())
        );

        let default_with_dark_mode = MermaidConfig::from_value(serde_json::json!({
            "theme": "default",
            "darkMode": true
        }));
        assert_eq!(
            AsciiColorTheme::from_mermaid_config(&default_with_dark_mode),
            Some(AsciiColorTheme::default_dark())
        );
    }

    #[test]
    fn v2_projection_differentiates_section_arrow_junction_and_sequence_frame() {
        use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};

        let theme = ThemeCompiler::new()
            .compile_preset(BuiltinPreset::Studio, None)
            .unwrap();
        let terminal = AsciiColorTheme::from_resolved_v2(&theme);
        assert_ne!(
            terminal.color_for(AsciiColorRole::EdgeArrow),
            terminal.color_for(AsciiColorRole::EdgeLine)
        );
        assert_ne!(
            terminal.color_for(AsciiColorRole::Junction),
            terminal.color_for(AsciiColorRole::EdgeLine)
        );
        assert_ne!(
            terminal.color_for(AsciiColorRole::SequenceFrame),
            terminal.color_for(AsciiColorRole::SequenceLifeline)
        );
    }
}
