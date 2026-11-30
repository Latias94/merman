use merman_model::presentation::PresentationConfig;

use merman_render_core::{mermaid_style::font_family_css, svg_css::PreparedCommonCss};
use merman_theme_contract::v2::{Color, FamilyTheme};

use super::{CynefinDiagramLayout, CynefinTheme};

#[derive(Debug)]
pub(crate) struct CynefinNativeStyle {
    domain_accents: [String; 5],
    source_domains: [bool; 5],
    item_fill: String,
    pub(crate) item_border_color: String,
    pub(crate) title_family: Option<String>,
    pub(crate) title_weight: u16,
    pub(crate) label_weight: u16,
}

impl CynefinNativeStyle {
    fn domain_slot(domain: &str) -> usize {
        match domain {
            super::DOMAIN_CLEAR => 0,
            super::DOMAIN_COMPLICATED => 1,
            super::DOMAIN_COMPLEX => 2,
            super::DOMAIN_CHAOTIC => 3,
            _ => 4,
        }
    }

    pub(crate) fn domain_accent(&self, domain: &str) -> &str {
        &self.domain_accents[Self::domain_slot(domain)]
    }

    pub(crate) fn item_fill<'a>(&'a self, domain: &str, domain_fill: &'a str) -> &'a str {
        if self.source_domains[Self::domain_slot(domain)] {
            domain_fill
        } else {
            &self.item_fill
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CynefinTextRole {
    DomainLabel,
    Subtitle,
    Item,
    TransitionLabel,
    Title,
}

impl CynefinTextRole {
    fn uses_label_color(self) -> bool {
        matches!(self, Self::DomainLabel | Self::Title)
    }
}

/// Style shared by Cynefin layout measurement and SVG emission.
#[derive(Debug)]
pub struct CynefinStyle {
    common_css: PreparedCommonCss,
    colors: CynefinTheme,
    dark_ink: Option<CynefinBaseDarkInk>,
}

impl CynefinStyle {
    pub(crate) fn resolve(config: &PresentationConfig, native: Option<&FamilyTheme>) -> Self {
        let values = config.as_value();
        let mut colors = super::cynefin_theme(values);
        let dark_ink = native
            .is_none()
            .then(|| CynefinBaseDarkInk::resolve(&colors, config))
            .flatten();
        let common_css = match native {
            Some(theme) => Self::apply_native(&mut colors, theme, config),
            None => {
                let font_family = merman_render_core::config::config_font_family_css(values);
                // Match layout measurement and both stylesheet font declarations.
                PreparedCommonCss::new(values, Some(&font_family))
            }
        };
        Self {
            common_css,
            colors,
            dark_ink,
        }
    }

    fn apply_native(
        colors: &mut super::CynefinTheme,
        theme: &FamilyTheme,
        config: &PresentationConfig,
    ) -> PreparedCommonCss {
        let values = config.as_value();
        let variables = &values["themeVariables"];
        let owns = |path: &str| config.explicit_config_owns_path(path);
        let authored_local = |key: &str| {
            owns(&format!("themeVariables.cynefin.{key}"))
                .then(|| variables["cynefin"][key].as_str())
                .flatten()
        };
        let authored_root = |key: &str| {
            owns(&format!("themeVariables.{key}"))
                .then(|| variables[key].as_str())
                .flatten()
        };
        let paint = |key, root: Option<&str>, color: Color| {
            authored_local(key)
                .or_else(|| root.and_then(authored_root))
                .map_or_else(|| color.to_string(), str::to_owned)
        };
        let roles = &theme.roles;
        let mut source_domains = [false; 5];
        let mut domain_accents = std::array::from_fn(|slot| theme.data.fill(slot).to_string());
        let container_color = roles.surface_container.first_color().to_string();
        for (slot, (key, fill)) in [
            ("clearBg", &mut colors.clear_bg),
            ("complicatedBg", &mut colors.complicated_bg),
            ("complexBg", &mut colors.complex_bg),
            ("chaoticBg", &mut colors.chaotic_bg),
            ("confusionBg", &mut colors.confusion_bg),
        ]
        .into_iter()
        .enumerate()
        {
            if let Some(color) = authored_local(key) {
                color.clone_into(fill);
                color.clone_into(&mut domain_accents[slot]);
                source_domains[slot] = true;
            } else {
                fill.clone_from(&container_color);
            }
        }
        let line = Some("lineColor");
        let connector = roles.stroke_connector.first_color();
        colors.boundary_color = paint("boundaryColor", line, roles.stroke_guide.first_color());
        colors.cliff_color = paint("cliffColor", None, connector);
        colors.arrow_color = paint("arrowColor", line, connector);
        if !owns("themeVariables.cynefin.arrowWidth") {
            colors.arrow_width = theme.form.connector_width;
        }
        colors.text_color = paint("textColor", Some("textColor"), roles.text_primary);
        colors.label_color = paint("labelColor", Some("primaryTextColor"), roles.text_title);

        let typography = &theme.typography;
        let native_family = !owns("fontFamily") && !owns("themeVariables.fontFamily");
        let family = if native_family {
            font_family_css(typography.stack(typography.body_family))
        } else {
            merman_render_core::config::config_font_family_css(values)
        };
        let base_size = [
            (
                "themeVariables.fontSize",
                merman_render_core::config::config_f64_css_absolute_px(
                    values,
                    &["themeVariables", "fontSize"],
                ),
            ),
            (
                "fontSize",
                merman_render_core::config::config_f64(values, &["fontSize"]),
            ),
        ]
        .into_iter()
        .find_map(|(path, size)| size.filter(|size| owns(path) && size.is_finite() && *size >= 0.0))
        .unwrap_or(typography.base_size_px);
        colors.font_binding = super::font_binding::CynefinFontBinding::native(config, base_size);
        colors.native = Some(Box::new(CynefinNativeStyle {
            domain_accents,
            source_domains,
            item_fill: roles.surface_node.first_color().to_string(),
            item_border_color: paint("boundaryColor", line, roles.stroke_border.first_color()),
            title_family: native_family
                .then(|| font_family_css(typography.stack(typography.title_family))),
            title_weight: typography.title_weight,
            label_weight: typography.label_weight,
        }));
        PreparedCommonCss::with_resolved_typography(
            values,
            family,
            format!(
                "{}px",
                merman_render_core::number_format::canonical_number(base_size)
            ),
        )
    }

    pub(crate) fn font_family_css(&self) -> &str {
        self.common_css.font_family()
    }

    pub(crate) fn common_css(&self) -> &PreparedCommonCss {
        &self.common_css
    }

    pub(crate) fn colors(&self) -> &super::CynefinTheme {
        &self.colors
    }

    pub(super) fn text_fill(&self, role: CynefinTextRole) -> &str {
        if let Some(fill) = self
            .dark_ink
            .as_ref()
            .and_then(|ink| ink.rule_fills[role as usize])
        {
            fill
        } else if role.uses_label_color() {
            &self.colors.label_color
        } else {
            &self.colors.text_color
        }
    }

    pub(super) fn text_fill_override(
        &self,
        role: CynefinTextRole,
        layout: &CynefinDiagramLayout,
        at: (f64, f64),
        card: Option<(&str, f64)>,
    ) -> Option<&'static str> {
        let ink = self.dark_ink.as_ref()?;
        // Only inferred ink can receive a local override of its stylesheet rule.
        let original = if role.uses_label_color() {
            ink.label
        } else {
            ink.text
        }?;
        let default = ink.rule_fills[role as usize]
            .and_then(parse_color)
            .unwrap_or(original);
        let card = card.and_then(|(fill, opacity)| parse_color(fill).map(|color| (color, opacity)));
        let surfaces = ink.surfaces_at(layout, at).map(|surface| {
            card.map_or(surface, |(fill, opacity)| fill.composite(surface, opacity))
        });
        repair_ink(default, surfaces)
    }
}

#[derive(Debug)]
struct CynefinBaseDarkInk {
    canvas: Color,
    domains: [Color; 4],
    center: [Color; 4],
    label: Option<Color>,
    text: Option<Color>,
    rule_fills: [Option<&'static str>; 5],
}

impl CynefinBaseDarkInk {
    fn resolve(colors: &CynefinTheme, config: &PresentationConfig) -> Option<Self> {
        let values = config.as_value();
        let variables = &values["themeVariables"];
        // The generated base dark-mode variables lighten the ink while retaining the pastel fills.
        if values["theme"].as_str() != Some("base") || variables["darkMode"].as_bool() != Some(true)
        {
            return None;
        }
        let inferred = |ink, local, root| {
            if config.explicit_config_owns_path(local) || config.explicit_config_owns_path(root) {
                None
            } else {
                parse_color(ink)
            }
        };
        let label = inferred(
            &colors.label_color,
            "themeVariables.cynefin.labelColor",
            "themeVariables.primaryTextColor",
        );
        let text = inferred(
            &colors.text_color,
            "themeVariables.cynefin.textColor",
            "themeVariables.textColor",
        );
        if label.is_none() && text.is_none() {
            return None;
        }
        let canvas = variables["background"]
            .as_str()
            .and_then(parse_color)
            .filter(|color| color.channels()[3] == u8::MAX)?;
        let [Some(complex), Some(complicated), Some(chaotic), Some(clear)] =
            super::QUADRANT_DOMAINS.map(|domain| parse_color(super::domain_fill(colors, domain)))
        else {
            return None;
        };
        let fills = [complex, complicated, chaotic, clear];
        let confusion = parse_color(&colors.confusion_bg)?;
        let domains = fills.map(|fill| fill.composite(canvas, super::DOMAIN_OPACITY));
        let center = domains.map(|domain| confusion.composite(domain, super::CONFUSION_OPACITY));
        let cards = fills
            .into_iter()
            .zip(domains)
            .map(|(fill, domain)| fill.composite(domain, super::ITEM_OPACITY))
            .chain(center.map(|surface| confusion.composite(surface, super::ITEM_OPACITY)));
        let mut rule_fills = [None; 5];
        rule_fills[CynefinTextRole::DomainLabel as usize] =
            label.and_then(|ink| repair_ink(ink, domains.into_iter()));
        rule_fills[CynefinTextRole::Subtitle as usize] =
            text.and_then(|ink| repair_ink(ink, domains.into_iter()));
        rule_fills[CynefinTextRole::Item as usize] = text.and_then(|ink| repair_ink(ink, cards));
        rule_fills[CynefinTextRole::TransitionLabel as usize] =
            text.and_then(|ink| repair_ink(ink, domains.into_iter().chain(center)));
        rule_fills[CynefinTextRole::Title as usize] =
            label.and_then(|ink| repair_ink(ink, std::iter::once(canvas)));
        Some(Self {
            canvas,
            domains,
            center,
            label,
            text,
            rule_fills,
        })
    }

    fn surfaces_at(
        &self,
        layout: &CynefinDiagramLayout,
        (x, y): (f64, f64),
    ) -> impl Iterator<Item = Color> + Clone {
        let inside = (0.0..=layout.width).contains(&x) && (0.0..=layout.height).contains(&y);
        let (cx, cy) = (layout.width / 2.0, layout.height / 2.0);
        let in_center = ((x - cx) / (layout.width * super::CONFUSION_RADIUS_FRACTION))
            .hypot((y - cy) / (layout.height * super::CONFUSION_RADIUS_FRACTION))
            <= 1.0;
        let quadrants = if in_center { self.center } else { self.domains };
        quadrants
            .into_iter()
            .enumerate()
            .filter_map(move |(index, surface)| {
                let column = if index % 2 == 0 { x <= cx } else { x >= cx };
                let row = if index < 2 { y <= cy } else { y >= cy };
                (inside && column && row).then_some(surface)
            })
            .chain((!inside).then_some(self.canvas))
    }
}

fn parse_color(paint: &str) -> Option<Color> {
    let [r, g, b, a] = merman_model::css_color::parse(paint)?.rgba.to_rgba8();
    Some(Color::rgba(r, g, b, a))
}

fn repair_ink(ink: Color, backdrops: impl Iterator<Item = Color> + Clone) -> Option<&'static str> {
    let min_contrast = |ink: Color| {
        backdrops
            .clone()
            .map(|surface| ink.composite(surface, 1.0).contrast(surface))
            .fold(f64::INFINITY, f64::min)
    };
    if min_contrast(ink) >= 4.5 {
        return None;
    }
    [
        (Color::rgb(15, 23, 42), "#0F172A"),
        (Color::rgb(255, 255, 255), "#FFFFFF"),
        (Color::rgb(0, 0, 0), "#000000"),
    ]
    .into_iter()
    .find_map(|(color, hex)| (min_contrast(color) >= 4.5).then_some(hex))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binding_preserves_scoped_roles_and_shared_measurement_values() {
        let values = serde_json::json!({
            "themeVariables": {
                "fontFamily": "Config Sans", "textColor": "root-text",
                "lineColor": "root-line", "primaryTextColor": "root-label",
                "cynefin": {
                    "textColor": "var(--text)", "boundaryColor": "currentColor",
                    "complexBg": "var(--complex)", "domainFontSize": "23",
                    "itemFontSize": 15
                }
            }
        });
        let config = PresentationConfig::from_config_controlled(
            merman_model::MermaidConfig::from_value(values),
            &merman_model::resources::InputResourcePolicy::for_profile(
                merman_model::resources::ResourceProfile::UnboundedForTrustedInput,
            ),
            &merman_model::OperationControl::new(),
        )
        .unwrap()
        .unwrap();
        let plan = CynefinStyle::resolve(&config, None);
        assert_eq!(plan.colors().text_color, "var(--text)");
        assert_eq!(plan.colors().boundary_color, "currentColor");
        assert_eq!(plan.colors().arrow_color, "root-line");
        assert_eq!(plan.colors().label_color, "root-label");
        assert_eq!(plan.colors().complex_bg, "var(--complex)");
        let fonts = &plan.colors().font_binding;
        assert_eq!(fonts.used_px(CynefinTextRole::DomainLabel), Some(23.0));
        assert_eq!(fonts.used_px(CynefinTextRole::Item), Some(15.0));
        assert_eq!(fonts.css(CynefinTextRole::Title), "232px");
        assert_eq!(plan.font_family_css(), "Config Sans");
    }
}
