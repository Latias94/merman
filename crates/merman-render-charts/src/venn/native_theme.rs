use merman_model::presentation::PresentationConfig;

use merman_render_core::{
    Result,
    config::{ResolvedRootConfig, config_f64_css_px},
    mermaid_style::font_family_css,
    resources::OperationWorkMeter,
};
use merman_theme_contract::v2::{Color, FamilyTheme};

use super::{
    VennDiagramLayout,
    theme::{VennAreaPaintBinding, VennCssBinding},
};

const CIRCLE_OPACITY: f64 = 0.45;

pub(super) fn native_font_size(
    theme: Option<&FamilyTheme>,
    config: &PresentationConfig,
) -> Option<f64> {
    let theme = theme?;
    if config.explicit_config_owns_path("fontSize") {
        return config_f64_css_px(config, &["fontSize"]);
    }
    Some(theme.typography.base_size_px)
}

#[derive(Debug)]
pub(super) struct VennNativeTypography {
    pub(super) body_family: Option<String>,
    pub(super) title_family: Option<String>,
    pub(super) title_weight: u16,
    pub(super) label_weight: u16,
    pub(super) base_size: Option<f64>,
}

impl VennNativeTypography {
    pub(super) fn resolve(theme: &FamilyTheme, root: &ResolvedRootConfig) -> Self {
        let typography = &theme.typography;
        let native_family = !root.explicit().root_font_family();
        let base_size = if root.explicit().root_font_size() {
            root.root_font_size_css_px()
        } else {
            Some(typography.base_size_px)
        };
        Self {
            body_family: native_family
                .then(|| font_family_css(typography.stack(typography.body_family))),
            title_family: native_family
                .then(|| font_family_css(typography.stack(typography.title_family))),
            title_weight: typography.title_weight,
            label_weight: typography.label_weight,
            base_size,
        }
    }
}

fn css_color(css: &str) -> Option<Color> {
    let [r, g, b, a] = merman_model::css_color::parse(css.trim())?.rgba.to_rgba8();
    Some(Color::rgba(r, g, b, a))
}

fn contrast_ink(ink: Color, background: Color) -> String {
    if ink.contrast(background) >= 4.5 {
        return ink.to_string();
    }
    let black = Color::rgb(0, 0, 0);
    let white = Color::rgb(255, 255, 255);
    if white.contrast(background) > black.contrast(background) {
        white
    } else {
        black
    }
    .to_string()
}

fn canvas_for_contrast(
    theme: &FamilyTheme,
    override_color: Option<Color>,
    export_backdrop: Option<Color>,
) -> Color {
    let canvas = theme.roles.canvas.first_color();
    let painted = override_color.unwrap_or(canvas);
    if painted.channels()[3] == u8::MAX {
        return painted;
    }
    if let Some(backdrop) = export_backdrop {
        return painted.composite(backdrop, 1.0);
    }
    let ink = theme.roles.text_primary;
    let black = Color::rgb(0, 0, 0);
    let white = Color::rgb(255, 255, 255);
    let host = if ink.contrast(white) >= ink.contrast(black) {
        white
    } else {
        black
    };
    let matte = if override_color.is_some() {
        canvas.composite(host, 1.0)
    } else {
        host
    };
    painted.composite(matte, 1.0)
}

pub(super) fn apply_paints(
    binding: &mut VennCssBinding,
    theme: &FamilyTheme,
    layout: &VennDiagramLayout,
    canvas: Option<Color>,
    export_backdrop: Option<Color>,
    work: &OperationWorkMeter,
) -> Result<()> {
    use VennAreaPaintBinding::{Circle, Intersection};

    let roles = &theme.roles;
    let base = canvas_for_contrast(theme, canvas, export_backdrop);
    binding.title_color = roles.text_title.to_string();
    binding.inherited_text_fill = Some(roles.text_primary.to_string());
    binding.text_node_color = Some(roles.text_primary.to_string());

    let mut visible_circles = Vec::new();
    for (area, paint) in layout.areas.iter().zip(binding.areas.iter_mut()) {
        let Circle(paint) = paint else { continue };
        work.charge(1)?;
        let slot = visible_circles.len();
        if !paint.source_fill_owned {
            paint.fill = theme.data.fill(slot).to_string();
        }
        if !paint.source_stroke_owned && !paint.source_fill_owned {
            paint.stroke = theme.data.ink(slot).to_string();
        }
        if !paint.source_opacity_owned {
            paint.fill_opacity = CIRCLE_OPACITY.to_string();
        }
        let opacity = paint
            .fill_opacity
            .parse::<f64>()
            .ok()
            .filter(|opacity| opacity.is_finite())
            .unwrap_or(CIRCLE_OPACITY);
        visible_circles.push((area.circles.first(), css_color(&paint.fill), opacity));
    }

    let overlaid = |x: f64, y: f64| {
        visible_circles
            .iter()
            .fold(base, |bg, (circle, fill, opacity)| {
                let Some(circle) = circle else { return bg };
                let dx = x - circle.x;
                let dy = y - circle.y;
                if dx * dx + dy * dy <= circle.radius * circle.radius
                    && let Some(fill) = fill
                {
                    fill.composite(bg, *opacity)
                } else {
                    bg
                }
            })
    };
    for (area, paint) in layout.areas.iter().zip(binding.areas.iter_mut()) {
        if super::rendered_area_label(area).is_empty() {
            continue;
        }
        if match paint {
            Circle(paint) => paint.source_text_owned,
            Intersection {
                source_text_owned, ..
            } => *source_text_owned,
        } {
            continue;
        }
        work.charge(visible_circles.len().max(1))?;
        let background = overlaid(area.text_x, area.text_y);
        match paint {
            Circle(paint) => {
                paint.text = contrast_ink(roles.text_primary, background);
            }
            Intersection { fill, text, .. } => {
                let background = fill
                    .as_deref()
                    .and_then(css_color)
                    .map_or(background, |fill| fill.composite(background, 1.0));
                *text = Some(contrast_ink(roles.text_primary, background));
            }
        }
    }
    for node in &layout.text_nodes {
        if !binding.text_node_colors.contains_key(&node.id) {
            work.charge(visible_circles.len().max(1))?;
            let background = overlaid(node.x + node.width / 2.0, node.y + node.height / 2.0);
            binding.text_node_colors.insert(
                node.id.clone(),
                contrast_ink(roles.text_primary, background),
            );
        }
    }
    Ok(())
}
