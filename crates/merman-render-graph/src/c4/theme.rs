use merman_model::{
    config::MermaidThemeId, families::c4::C4DiagramModel, presentation::PresentationConfig,
};
use merman_render_core::{Result, resources::OperationWorkMeter};
use merman_theme_contract::v2::{Color, FamilyTheme, Paint};

use super::C4BoundaryTree;

const MERMAID_BOUNDARY_FILL: &str = "none";
const MERMAID_BOUNDARY_STROKE: &str = "#444444";
const MERMAID_BOUNDARY_RADIUS_PX: &str = "2.5";

#[derive(Debug)]
struct C4BoundaryStyle {
    fill: Box<str>,
    stroke: Box<str>,
    radius: Box<str>,
    theme_background: Option<Color>,
}

impl C4BoundaryStyle {
    fn has_separate_background(&self) -> bool {
        !self.fill.eq_ignore_ascii_case("none") && !self.fill.eq_ignore_ascii_case("transparent")
    }
}

pub(super) struct C4BoundaryBackground<'a> {
    pub(super) fill: &'a str,
    pub(super) radius: &'a str,
    pub(super) opacity: f64,
    #[cfg(feature = "layout-shoal")]
    pub(super) authored: bool,
}

/// Fill, stroke, and radius for the explicit boundaries rendered by C4.
#[derive(Debug)]
pub struct C4ClusterThemePlan {
    tree: C4BoundaryTree,
    boundaries: Vec<Option<C4BoundaryStyle>>,
    theme_canvas: Option<Color>,
}

impl C4ClusterThemePlan {
    pub fn resolve(
        native: Option<&FamilyTheme>,
        model: &C4DiagramModel,
        config: &PresentationConfig,
        uses_shoal: bool,
        work: &OperationWorkMeter,
    ) -> Result<Self> {
        let tree = C4BoundaryTree::new(model, work)?;
        let dark_shoal_stroke = if uses_shoal
            && native.is_none()
            && config
                .get_str("theme")
                .and_then(|name| MermaidThemeId::parse(name).ok())
                .is_some_and(MermaidThemeId::is_dark)
        {
            config.get_str("themeVariables.lineColor")
        } else {
            None
        };
        let owns =
            |path: &str| config.explicit_config_owns_path(path) && config.get_str(path).is_some();
        let native_colors = native.map(|theme| {
            (
                theme.roles.surface_container,
                theme.roles.surface_container.to_string(),
                theme.roles.stroke_border.to_string(),
                theme.form.container_radius.to_string(),
            )
        });
        let boundaries = model
            .boundaries
            .iter()
            .enumerate()
            .map(|(index, boundary)| {
                (index != tree.root()).then(|| {
                    let authored_fill = boundary.bg_color.as_deref().or_else(|| {
                        (native.is_none() || owns("c4.boundary_bg_color"))
                            .then(|| config.get_str("c4.boundary_bg_color"))
                            .flatten()
                    });
                    let authored_stroke = boundary.border_color.as_deref().or_else(|| {
                        (native.is_none() || owns("c4.boundary_border_color"))
                            .then(|| config.get_str("c4.boundary_border_color"))
                            .flatten()
                    });
                    let (fill, stroke, radius, theme_background) =
                        if let Some((theme_fill, fill, stroke, radius)) = &native_colors {
                            (
                                authored_fill.unwrap_or(fill),
                                authored_stroke.unwrap_or(stroke),
                                radius.as_str(),
                                authored_fill.is_none().then_some(*theme_fill),
                            )
                        } else {
                            (
                                authored_fill.unwrap_or(MERMAID_BOUNDARY_FILL),
                                authored_stroke
                                    .or(dark_shoal_stroke)
                                    .unwrap_or(MERMAID_BOUNDARY_STROKE),
                                MERMAID_BOUNDARY_RADIUS_PX,
                                None,
                            )
                        };
                    C4BoundaryStyle {
                        fill: fill.into(),
                        stroke: stroke.into(),
                        radius: radius.into(),
                        theme_background,
                    }
                })
            })
            .collect();
        Ok(Self {
            tree,
            boundaries,
            theme_canvas: native.and_then(|theme| match &theme.roles.canvas {
                Paint::Solid(color) => Some(*color),
                Paint::LinearGradient(_) => None,
            }),
        })
    }

    pub const fn tree(&self) -> &C4BoundaryTree {
        &self.tree
    }

    #[doc(hidden)]
    pub fn resolve_canvas_background(&self, background: Option<Color>) -> Option<Color> {
        background.or(self.theme_canvas)
    }

    pub fn boundary_tokens(&self, index: usize) -> Option<(&str, &str, &str)> {
        let style = self.boundaries.get(index)?.as_ref()?;
        Some((&style.fill, &style.stroke, &style.radius))
    }

    pub(crate) fn has_separate_background(&self, index: usize) -> bool {
        self.boundaries
            .get(index)
            .and_then(Option::as_ref)
            .is_some_and(C4BoundaryStyle::has_separate_background)
    }

    pub(super) fn boundary_background(
        &self,
        index: usize,
        soften: bool,
    ) -> Option<C4BoundaryBackground<'_>> {
        let style = self.boundaries.get(index)?.as_ref()?;
        let authored = style.theme_background.is_none();
        style
            .has_separate_background()
            .then_some(C4BoundaryBackground {
                fill: &style.fill,
                radius: &style.radius,
                opacity: if soften && !authored { 0.16 } else { 1.0 },
                #[cfg(feature = "layout-shoal")]
                authored,
            })
    }

    #[cfg(feature = "layout-shoal")]
    pub fn has_authored_background(&self) -> bool {
        use merman_render_core::theme_svg::edge_label_background::literal_fill;

        self.boundaries.iter().flatten().any(|style| {
            style.theme_background.is_none()
                && style.has_separate_background()
                && literal_fill(&style.fill).is_some_and(|fill| fill.channels()[3] != 0)
        })
    }

    pub(super) fn boundary_theme_background(&self, index: usize) -> Option<Color> {
        self.boundaries.get(index)?.as_ref()?.theme_background
    }
}

pub(super) fn literal_color(value: &str) -> Option<Color> {
    merman_render_core::theme_svg::parse_css_to_color(value)
}

pub(super) fn classic_canvas(
    config: &(impl merman_render_core::config::ConfigLookup + ?Sized),
) -> Color {
    merman_render_core::config::value_at(config, &["themeVariables", "background"])
        .and_then(serde_json::Value::as_str)
        .and_then(|fill| {
            if fill.trim().eq_ignore_ascii_case("none") {
                Some(Color::TRANSPARENT)
            } else {
                literal_color(fill)
            }
        })
        .unwrap_or_else(|| {
            let dark = config
                .get("theme")
                .and_then(serde_json::Value::as_str)
                .and_then(|theme| MermaidThemeId::parse(theme).ok())
                .is_some_and(MermaidThemeId::is_dark);
            if dark {
                Color::rgb(51, 51, 51)
            } else {
                Color::rgb(255, 255, 255)
            }
        })
}

pub(super) fn readable_opaque_background(preferred: Color, ink: Option<Color>) -> Color {
    let [r, g, b, _] = preferred.channels();
    let fill = Color::rgb(r, g, b);
    let Some(ink) = ink else {
        return fill;
    };
    let contrast = |fill| ink.composite(fill, 1.0).contrast(fill);
    if contrast(fill) >= 4.5 {
        return fill;
    }
    let black = Color::rgb(0, 0, 0);
    let white = Color::rgb(255, 255, 255);
    if contrast(black) >= contrast(white) {
        black
    } else {
        white
    }
}
