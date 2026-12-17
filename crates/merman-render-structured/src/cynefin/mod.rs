//! Cynefin preparation, layout, presentation binding, and SVG emission.

#[cfg(feature = "native-compact")]
mod compact;
mod font_binding;
mod model;
mod svg;
mod theme;

use theme::{CynefinNativeStyle, CynefinTextRole};

#[cfg(feature = "native-compact")]
pub use compact::with_cynefin_compact_scene;
pub use model::{
    CynefinDiagramLayout, CynefinDomainLayout, CynefinItemLayout, CynefinTransitionLayout,
};
pub use svg::{CynefinSvgContext, render_cynefin_svg};
pub use theme::CynefinStyle;

use merman_model::{families::cynefin::CynefinDiagramModel, presentation::PresentationConfig};
use merman_render_core::{
    Bounds, Error, Result,
    config::{config_bool, config_f64, config_string},
    text::{TextMeasurer, TextStyle},
};
use merman_theme_contract::v2::FamilyTheme;

const DOMAIN_COMPLEX: &str = "complex";
const DOMAIN_COMPLICATED: &str = "complicated";
const DOMAIN_CHAOTIC: &str = "chaotic";
const DOMAIN_CLEAR: &str = "clear";
const DOMAIN_CONFUSION: &str = "confusion";
// SVG quadrant order runs left to right, then top to bottom.
const QUADRANT_DOMAINS: [&str; 4] = [
    DOMAIN_COMPLEX,
    DOMAIN_COMPLICATED,
    DOMAIN_CHAOTIC,
    DOMAIN_CLEAR,
];
const ALL_DOMAINS: &[&str] = &[
    DOMAIN_COMPLEX,
    DOMAIN_COMPLICATED,
    DOMAIN_CHAOTIC,
    DOMAIN_CLEAR,
    DOMAIN_CONFUSION,
];
const ITEM_HEIGHT: f64 = 26.0;
const ITEM_GAP: f64 = 4.0;
const ITEM_PADDING_X: f64 = 10.0;
const MAX_CONFUSION_ITEMS: usize = 3;
const DOMAIN_OPACITY: f64 = 0.4;
const CONFUSION_OPACITY: f64 = 0.5;
const CONFUSION_RADIUS_FRACTION: f64 = 0.15;
const ITEM_OPACITY: f64 = 0.95;
const OVERFLOW_OPACITY: f64 = 0.6;

#[derive(Debug, Clone)]
pub(crate) struct CynefinLayoutSettings {
    pub width: f64,
    pub height: f64,
    pub padding: f64,
    pub show_domain_descriptions: bool,
    pub boundary_amplitude: f64,
    pub seed: Option<f64>,
    pub use_max_width: bool,
}

#[derive(Debug)]
pub(crate) struct CynefinTheme {
    pub complex_bg: String,
    pub complicated_bg: String,
    pub chaotic_bg: String,
    pub clear_bg: String,
    pub confusion_bg: String,
    pub font_binding: font_binding::CynefinFontBinding,
    pub boundary_color: String,
    pub boundary_width: f64,
    pub cliff_color: String,
    pub cliff_width: f64,
    pub arrow_color: String,
    pub arrow_width: f64,
    pub text_color: String,
    pub label_color: String,
    pub(crate) native: Option<Box<CynefinNativeStyle>>,
}

pub(crate) fn cynefin_layout_settings(
    effective_config: &(impl merman_render_core::config::ConfigLookup + ?Sized),
) -> CynefinLayoutSettings {
    // Mermaid only accepts a JavaScript `number` here. Do not reuse the general
    // config-number helper: it intentionally accepts YAML string numbers, while
    // upstream `resolveSeed` ignores strings based on `typeof configuredSeed`.
    let seed = effective_config
        .get("cynefin")
        .and_then(|config| config.get("seed"))
        .and_then(serde_json::Value::as_f64)
        .filter(|value| value.is_finite() && *value != 0.0);
    CynefinLayoutSettings {
        width: config_f64(effective_config, &["cynefin", "width"])
            .unwrap_or(800.0)
            .max(1.0),
        height: config_f64(effective_config, &["cynefin", "height"])
            .unwrap_or(600.0)
            .max(1.0),
        padding: config_f64(effective_config, &["cynefin", "padding"])
            .unwrap_or(40.0)
            .max(0.0),
        show_domain_descriptions: config_bool(
            effective_config,
            &["cynefin", "showDomainDescriptions"],
        )
        .unwrap_or(true),
        boundary_amplitude: config_f64(effective_config, &["cynefin", "boundaryAmplitude"])
            .filter(|value| value.is_finite())
            .unwrap_or(8.0),
        seed,
        use_max_width: config_bool(effective_config, &["cynefin", "useMaxWidth"]).unwrap_or(true),
    }
}

fn cynefin_theme(
    effective_config: &(impl merman_render_core::config::ConfigLookup + ?Sized),
) -> CynefinTheme {
    let color = |key, fallback: &str| {
        config_string(effective_config, &["themeVariables", "cynefin", key])
            .unwrap_or_else(|| fallback.to_owned())
    };
    let inherited_color = |key, root_key, fallback: &str| {
        config_string(effective_config, &["themeVariables", "cynefin", key])
            .or_else(|| config_string(effective_config, &["themeVariables", root_key]))
            .unwrap_or_else(|| fallback.to_owned())
    };
    let number = |key, fallback| {
        config_f64(effective_config, &["themeVariables", "cynefin", key]).unwrap_or(fallback)
    };

    CynefinTheme {
        complex_bg: color("complexBg", "#E8F5E9"),
        complicated_bg: color("complicatedBg", "#E3F2FD"),
        chaotic_bg: color("chaoticBg", "#FBE9E7"),
        clear_bg: color("clearBg", "#FFF8E1"),
        confusion_bg: color("confusionBg", "#F3E5F5"),
        font_binding: font_binding::CynefinFontBinding::new(effective_config),
        boundary_color: inherited_color("boundaryColor", "lineColor", "#333333"),
        boundary_width: number("boundaryWidth", 2.0),
        cliff_color: color("cliffColor", "#8B0000"),
        cliff_width: number("cliffWidth", 4.0),
        arrow_color: inherited_color("arrowColor", "lineColor", "#333333"),
        arrow_width: number("arrowWidth", 2.0),
        text_color: inherited_color("textColor", "textColor", "#333"),
        label_color: inherited_color("labelColor", "primaryTextColor", "#131300"),
        native: None,
    }
}

#[cfg(test)]
pub(crate) fn layout_cynefin_diagram_typed(
    model: &CynefinDiagramModel,
    effective_config: &serde_json::Value,
    measurer: &dyn TextMeasurer,
) -> Result<CynefinDiagramLayout> {
    let font_family_css = merman_render_core::config::config_font_family_css(effective_config);
    let colors = cynefin_theme(effective_config);
    layout_cynefin_diagram_with_font_family(
        model,
        effective_config,
        &font_family_css,
        &colors,
        measurer,
    )
}

/// Resolves the style once, then measures and lays out the diagram with that style.
pub fn prepare_cynefin_diagram(
    model: &CynefinDiagramModel,
    config: &PresentationConfig,
    native: Option<&FamilyTheme>,
    measurer: &dyn TextMeasurer,
) -> Result<(CynefinDiagramLayout, CynefinStyle)> {
    let style = CynefinStyle::resolve(config, native);
    let layout = layout_cynefin_diagram_with_font_family(
        model,
        config,
        style.font_family_css(),
        style.colors(),
        measurer,
    )?;
    Ok((layout, style))
}

fn layout_cynefin_diagram_with_font_family(
    model: &CynefinDiagramModel,
    effective_config: &(impl merman_render_core::config::ConfigLookup + ?Sized),
    font_family_css: &str,
    theme: &CynefinTheme,
    measurer: &dyn TextMeasurer,
) -> Result<CynefinDiagramLayout> {
    let mut settings = cynefin_layout_settings(effective_config);
    let mut domain_layouts = build_domain_layouts(settings.width, settings.height);
    let mut items = layout_items(
        model,
        &domain_layouts,
        &settings,
        theme,
        font_family_css,
        measurer,
    );
    if theme.native.is_some() {
        fit_native_items(&mut settings, &mut domain_layouts, &mut items)?;
    }
    let transitions = layout_transitions(model, &domain_layouts);
    let total_width = settings.width + settings.padding * 2.0;
    let total_height = settings.height + settings.padding * 2.0;

    Ok(CynefinDiagramLayout {
        bounds: Some(Bounds {
            min_x: 0.0,
            min_y: 0.0,
            max_x: total_width,
            max_y: total_height,
        }),
        width: settings.width,
        height: settings.height,
        padding: settings.padding,
        total_width,
        total_height,
        use_max_width: settings.use_max_width,
        show_domain_descriptions: settings.show_domain_descriptions,
        boundary_amplitude: settings.boundary_amplitude,
        seed: settings.seed,
        domain_layouts,
        items,
        transitions,
    })
}

pub(crate) fn quadrant_domains() -> &'static [&'static str] {
    &QUADRANT_DOMAINS
}

pub(crate) fn domain_title(name: &str) -> &str {
    match name {
        DOMAIN_COMPLEX => "Complex",
        DOMAIN_COMPLICATED => "Complicated",
        DOMAIN_CHAOTIC => "Chaotic",
        DOMAIN_CLEAR => "Clear",
        DOMAIN_CONFUSION => "Confusion",
        _ => name,
    }
}

pub(crate) fn domain_model_and_practice(name: &str) -> (&'static str, &'static str) {
    match name {
        DOMAIN_COMPLEX => (
            "Probe \u{2192} Sense \u{2192} Respond",
            "Emergent Practices",
        ),
        DOMAIN_COMPLICATED => ("Sense \u{2192} Analyse \u{2192} Respond", "Good Practices"),
        DOMAIN_CLEAR => (
            "Sense \u{2192} Categorise \u{2192} Respond",
            "Best Practices",
        ),
        DOMAIN_CHAOTIC => ("Act \u{2192} Sense \u{2192} Respond", "Novel Practices"),
        DOMAIN_CONFUSION => ("", "Disorder"),
        _ => ("", ""),
    }
}

pub(crate) fn domain_fill<'a>(theme: &'a CynefinTheme, name: &str) -> &'a str {
    match name {
        DOMAIN_COMPLEX => &theme.complex_bg,
        DOMAIN_COMPLICATED => &theme.complicated_bg,
        DOMAIN_CHAOTIC => &theme.chaotic_bg,
        DOMAIN_CLEAR => &theme.clear_bg,
        DOMAIN_CONFUSION => &theme.confusion_bg,
        _ => &theme.confusion_bg,
    }
}

pub(crate) fn resolve_seed(configured_seed: Option<f64>, id: &str) -> f64 {
    configured_seed.unwrap_or_else(|| f64::from(hash_string(id)))
}

pub(crate) fn generate_fold_path(
    width: f64,
    height: f64,
    seed: f64,
    amplitude_override: Option<f64>,
) -> Result<String> {
    let cx = width / 2.0;
    let amplitude = amplitude_override.unwrap_or(width * 0.015);
    let segments = 7usize;
    let seg_height = height / segments as f64;
    let mut points = Vec::with_capacity(segments + 1);
    for i in 0..=segments {
        let jitter = seeded_random(seed + i as f64 * 17.0) * amplitude * 2.0 - amplitude;
        points.push((cx + jitter, i as f64 * seg_height));
    }
    let mut d = format!("M{},{}", fmt_number(points[0].0)?, fmt_number(points[0].1)?);
    for i in 0..points.len() - 1 {
        let p0 = points[i];
        let p1 = points[i + 1];
        let mid_y = (p0.1 + p1.1) / 2.0;
        let dir = if i % 2 == 0 { 1.0 } else { -1.0 };
        let offset = amplitude * 1.5 * dir * seeded_random(seed + i as f64 * 31.0 + 7.0);
        d.push_str(&format!(
            " C{},{} {},{} {},{}",
            fmt_number(p0.0 + offset)?,
            fmt_number(mid_y)?,
            fmt_number(p1.0 - offset)?,
            fmt_number(mid_y)?,
            fmt_number(p1.0)?,
            fmt_number(p1.1)?
        ));
    }
    Ok(d)
}

pub(crate) fn generate_horizontal_boundary(
    width: f64,
    height: f64,
    seed: f64,
    amplitude_override: Option<f64>,
) -> Result<String> {
    let cy = height / 2.0;
    let amplitude = amplitude_override.unwrap_or(height * 0.015);
    let segments = 7usize;
    let seg_width = width / segments as f64;
    let mut points = Vec::with_capacity(segments + 1);
    for i in 0..=segments {
        let jitter = seeded_random(seed + i as f64 * 23.0) * amplitude * 2.0 - amplitude;
        points.push((i as f64 * seg_width, cy + jitter));
    }
    let mut d = format!("M{},{}", fmt_number(points[0].0)?, fmt_number(points[0].1)?);
    for i in 0..points.len() - 1 {
        let p0 = points[i];
        let p1 = points[i + 1];
        let mid_x = (p0.0 + p1.0) / 2.0;
        let dir = if i % 2 == 0 { 1.0 } else { -1.0 };
        let offset = amplitude * 1.5 * dir * seeded_random(seed + i as f64 * 37.0 + 11.0);
        d.push_str(&format!(
            " C{},{} {},{} {},{}",
            fmt_number(mid_x)?,
            fmt_number(p0.1 + offset)?,
            fmt_number(mid_x)?,
            fmt_number(p1.1 - offset)?,
            fmt_number(p1.0)?,
            fmt_number(p1.1)?
        ));
    }
    Ok(d)
}

pub(crate) fn generate_cliff_path(width: f64, height: f64) -> Result<String> {
    let cx = width / 2.0;
    let top_y = height * 0.5;
    let bottom_y = height;
    let amplitude = width * 0.03;
    Ok(format!(
        "M{},{} C{},{} {},{} {},{} C{},{} {},{} {},{}",
        fmt_number(cx)?,
        fmt_number(top_y)?,
        fmt_number(cx + amplitude)?,
        fmt_number(top_y + (bottom_y - top_y) * 0.2)?,
        fmt_number(cx - amplitude * 1.5)?,
        fmt_number(top_y + (bottom_y - top_y) * 0.55)?,
        fmt_number(cx + amplitude * 0.5)?,
        fmt_number(top_y + (bottom_y - top_y) * 0.75)?,
        fmt_number(cx - amplitude)?,
        fmt_number(top_y + (bottom_y - top_y) * 0.85)?,
        fmt_number(cx + amplitude * 0.3)?,
        fmt_number(top_y + (bottom_y - top_y) * 0.95)?,
        fmt_number(cx)?,
        fmt_number(bottom_y)?
    ))
}

pub(crate) fn generate_confusion_path(cx: f64, cy: f64, rx: f64, ry: f64) -> Result<String> {
    Ok(format!(
        "M{},{} A{},{} 0 1,1 {},{} A{},{} 0 1,1 {},{} Z",
        fmt_number(cx - rx)?,
        fmt_number(cy)?,
        fmt_number(rx)?,
        fmt_number(ry)?,
        fmt_number(cx + rx)?,
        fmt_number(cy)?,
        fmt_number(rx)?,
        fmt_number(ry)?,
        fmt_number(cx - rx)?,
        fmt_number(cy)?
    ))
}

fn build_domain_layouts(width: f64, height: f64) -> Vec<CynefinDomainLayout> {
    let hw = width / 2.0;
    let hh = height / 2.0;
    vec![
        CynefinDomainLayout {
            name: DOMAIN_COMPLEX.to_string(),
            cx: hw / 2.0,
            cy: hh / 2.0,
            x: 0.0,
            y: 0.0,
            width: hw,
            height: hh,
        },
        CynefinDomainLayout {
            name: DOMAIN_COMPLICATED.to_string(),
            cx: hw + hw / 2.0,
            cy: hh / 2.0,
            x: hw,
            y: 0.0,
            width: hw,
            height: hh,
        },
        CynefinDomainLayout {
            name: DOMAIN_CHAOTIC.to_string(),
            cx: hw / 2.0,
            cy: hh + hh / 2.0,
            x: 0.0,
            y: hh,
            width: hw,
            height: hh,
        },
        CynefinDomainLayout {
            name: DOMAIN_CLEAR.to_string(),
            cx: hw + hw / 2.0,
            cy: hh + hh / 2.0,
            x: hw,
            y: hh,
            width: hw,
            height: hh,
        },
        CynefinDomainLayout {
            name: DOMAIN_CONFUSION.to_string(),
            cx: hw,
            cy: hh,
            x: hw * 0.7,
            y: hh * 0.7,
            width: hw * 0.6,
            height: hh * 0.6,
        },
    ]
}

fn layout_items(
    model: &CynefinDiagramModel,
    domain_layouts: &[CynefinDomainLayout],
    settings: &CynefinLayoutSettings,
    theme: &CynefinTheme,
    font_family_css: &str,
    measurer: &dyn TextMeasurer,
) -> Vec<CynefinItemLayout> {
    let style = TextStyle {
        font_family: Some(font_family_css.to_string()),
        font_size: theme.font_binding.measurement_px(CynefinTextRole::Item),
        font_weight: theme
            .native
            .as_ref()
            .map(|native| native.label_weight.to_string()),
        ..Default::default()
    };
    let mut out = Vec::new();
    for domain_name in ALL_DOMAINS {
        let Some(domain) = model
            .domains
            .iter()
            .find(|domain| domain.name == *domain_name)
        else {
            continue;
        };
        if domain.items.is_empty() {
            continue;
        }
        let Some(layout) = domain_layouts
            .iter()
            .find(|layout| layout.name == *domain_name)
        else {
            continue;
        };
        let is_confusion = *domain_name == DOMAIN_CONFUSION;
        let visible_count = if is_confusion {
            domain.items.len().min(MAX_CONFUSION_ITEMS)
        } else {
            domain.items.len()
        };
        let start_y = if is_confusion {
            layout.cy
                + if settings.show_domain_descriptions {
                    22.0
                } else {
                    14.0
                }
        } else {
            layout.cy
                + if settings.show_domain_descriptions {
                    25.0
                } else {
                    15.0
                }
        };
        for (idx, item) in domain.items.iter().take(visible_count).enumerate() {
            push_item_layout(
                &mut out,
                layout,
                domain_name,
                &item.label,
                idx,
                start_y,
                &style,
                measurer,
                false,
            );
        }
        if is_confusion && domain.items.len() > MAX_CONFUSION_ITEMS {
            let label = format!("+{} more", domain.items.len() - MAX_CONFUSION_ITEMS);
            push_item_layout(
                &mut out,
                layout,
                domain_name,
                &label,
                visible_count,
                start_y,
                &style,
                measurer,
                true,
            );
        }
    }
    out
}

fn fit_native_items(
    settings: &mut CynefinLayoutSettings,
    domains: &mut Vec<CynefinDomainLayout>,
    items: &mut [CynefinItemLayout],
) -> Result<()> {
    let clearance = 2.0 * ITEM_GAP;
    let requested_radii =
        [settings.width, settings.height].map(|span| span * CONFUSION_RADIUS_FRACTION);
    let corner = |item: &CynefinItemLayout| {
        let center_y = settings.height * 0.5;
        [
            item.width * 0.5 + clearance,
            (item.y + item.height - center_y).max(center_y - item.y) + clearance,
        ]
    };
    let confusion = || items.iter().filter(|item| item.domain == DOMAIN_CONFUSION);
    let radii = confusion()
        .map(corner)
        .fold(requested_radii, |[rx, ry], [x, y]| [rx.max(x), ry.max(y)]);
    // Use the farthest card corner. Separate width and height checks would admit a
    // corner outside the ellipse when both axes are close to their painted boundary.
    let scale = confusion()
        .map(|item| {
            let [x, y] = corner(item);
            (x / radii[0]).hypot(y / radii[1])
        })
        .fold(1.0, f64::max);
    let [rx, ry] = radii.map(|r| r * scale);
    let mut width = settings.width.max(2.0 * (rx + clearance));
    let mut height = settings.height.max(2.0 * (ry + clearance));
    for item in items.iter().filter(|item| item.domain != DOMAIN_CONFUSION) {
        let domain = domains
            .iter()
            .find(|domain| domain.name == item.domain)
            .unwrap();
        width = width.max(2.0 * (item.width + 2.0 * clearance));
        height = height.max(4.0 * (item.y + item.height - domain.cy + clearance));
    }
    if !(width + settings.padding * 2.0).is_finite()
        || !(height + settings.padding * 2.0).is_finite()
    {
        return Err(Error::InvalidModel {
            message: "Cynefin item bounds exceed finite geometry".to_owned(),
        });
    }
    if width != settings.width || height != settings.height {
        let recentered = build_domain_layouts(width, height);
        for item in items {
            let (old, new) = domains
                .iter()
                .zip(&recentered)
                .find(|(old, _)| old.name == item.domain)
                .unwrap();
            item.x = new.cx - item.width * 0.5;
            item.y = new.cy + (item.y - old.cy);
        }
        *domains = recentered;
    }
    let center = domains.last_mut().unwrap();
    center.x = center.cx - rx;
    center.y = center.cy - ry;
    center.width = 2.0 * rx;
    center.height = 2.0 * ry;
    settings.width = width;
    settings.height = height;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn push_item_layout(
    out: &mut Vec<CynefinItemLayout>,
    domain_layout: &CynefinDomainLayout,
    domain_name: &str,
    label: &str,
    idx: usize,
    start_y: f64,
    style: &TextStyle,
    measurer: &dyn TextMeasurer,
    overflow: bool,
) {
    let bbox_width = measurer.measure(label, style).width;
    let measured_width = if bbox_width > 0.0 {
        bbox_width
    } else {
        // Mermaid uses JavaScript `String.length`, so preserve UTF-16 code-unit semantics in the
        // browser-only fallback instead of replacing a valid bbox with a character estimate.
        label.encode_utf16().count() as f64 * 7.0
    };
    let width = measured_width + ITEM_PADDING_X * 2.0;
    let x = domain_layout.cx - width / 2.0;
    let y = start_y + idx as f64 * (ITEM_HEIGHT + ITEM_GAP);
    out.push(CynefinItemLayout {
        domain: domain_name.to_string(),
        label: label.to_string(),
        x,
        y,
        width,
        height: ITEM_HEIGHT,
        text_x: width / 2.0,
        text_y: ITEM_HEIGHT / 2.0,
        overflow,
    });
}

fn layout_transitions(
    model: &CynefinDiagramModel,
    domain_layouts: &[CynefinDomainLayout],
) -> Vec<CynefinTransitionLayout> {
    let mut out = Vec::new();
    for transition in &model.transitions {
        if transition.from == transition.to {
            continue;
        }
        let Some(from) = domain_layouts
            .iter()
            .find(|layout| layout.name == transition.from)
        else {
            continue;
        };
        let Some(to) = domain_layouts
            .iter()
            .find(|layout| layout.name == transition.to)
        else {
            continue;
        };
        let dx = to.cx - from.cx;
        let dy = to.cy - from.cy;
        let len = (dx * dx + dy * dy).sqrt();
        if len <= f64::EPSILON {
            continue;
        }
        let mx = (from.cx + to.cx) / 2.0;
        let my = (from.cy + to.cy) / 2.0;
        let offset_amount = len * 0.15;
        let nx = -dy / len;
        let ny = dx / len;
        out.push(CynefinTransitionLayout {
            from: transition.from.clone(),
            to: transition.to.clone(),
            label: transition.label.clone(),
            x1: from.cx,
            y1: from.cy,
            x2: to.cx,
            y2: to.cy,
            cpx: mx + nx * offset_amount,
            cpy: my + ny * offset_amount,
        });
    }
    out
}

fn seeded_random(seed: f64) -> f64 {
    let mut t = javascript_to_uint32(seed + f64::from(0x6d2b_79f5_u32));
    t = (t ^ (t >> 15)).wrapping_mul(t | 1);
    t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
    ((t ^ (t >> 14)) as f64) / 4_294_967_296.0
}

fn javascript_to_uint32(value: f64) -> u32 {
    if !value.is_finite() || value == 0.0 {
        return 0;
    }
    value.trunc().rem_euclid(4_294_967_296.0) as u32
}

fn hash_string(value: &str) -> i32 {
    let mut hash: i32 = 0;
    for ch in value.encode_utf16() {
        hash = hash
            .wrapping_shl(5)
            .wrapping_sub(hash)
            .wrapping_add(ch as i32);
    }
    hash
}

fn fmt_number(value: f64) -> Result<String> {
    if !value.is_finite() {
        return Err(Error::InvalidModel {
            message: "Cynefin path coordinates exceed finite geometry".to_owned(),
        });
    }
    if value.abs() < 0.0005 {
        return Ok("0".to_string());
    }
    let rounded = if value.abs() < f64::MAX / 1000.0 {
        (value * 1000.0).round() / 1000.0
    } else {
        value
    };
    let mut s = format!("{rounded:.3}");
    while s.contains('.') && s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    Ok(if s == "-0" { "0".to_string() } else { s })
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_render_core::text::{DeterministicTextMeasurer, TextMetrics};

    #[test]
    fn cynefin_boundary_amplitude_preserves_finite_svg_path_coordinates() {
        use merman_model::family::DiagramFamilyId;
        use merman_model::resources::{InputResourcePolicy, ResourceProfile};
        use merman_model::{MermaidConfig, OperationControl};
        use merman_render_core::{
            resources::{OperationWorkMeter, RenderResourcePolicy},
            root_svg::RootViewportContext,
            svg_css::SvgId,
        };

        let model = CynefinDiagramModel::default();
        let diagram_id = SvgId::new("amplitude").unwrap();
        let meter = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        let render = |amplitude| {
            let config = PresentationConfig::from_config_controlled(
                MermaidConfig::from_value(serde_json::json!({
                    "cynefin": {"boundaryAmplitude": amplitude, "seed": 42},
                })),
                &InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput),
                &OperationControl::new(),
            )
            .unwrap()
            .unwrap();
            let (layout, style) = prepare_cynefin_diagram(
                &model,
                &config,
                None,
                &DeterministicTextMeasurer::default(),
            )
            .unwrap();
            render_cynefin_svg(
                &layout,
                &model,
                None,
                &style,
                CynefinSvgContext {
                    diagram_id,
                    viewport: RootViewportContext::new(DiagramFamilyId::CYNEFIN, diagram_id),
                    work_meter: &meter,
                },
            )
        };

        let svg = render(1e306).unwrap();
        let doc = roxmltree::Document::parse(&svg).unwrap();
        let paths = doc
            .descendants()
            .filter(|node| node.attribute("class") == Some("cynefinBoundary"))
            .collect::<Vec<_>>();
        assert_eq!(paths.len(), 2);
        for path in paths {
            let data = path.attribute("d").unwrap();
            let coordinates = data
                .split(['M', 'C', ',', ' '])
                .filter(|token| !token.is_empty())
                .map(|token| token.parse::<f64>().unwrap())
                .collect::<Vec<_>>();
            assert!(coordinates.iter().all(|value| value.is_finite()));
            assert!(
                coordinates
                    .iter()
                    .any(|value| value.abs() > f64::MAX / 1000.0)
            );
        }
        assert!(
            matches!(render(f64::MAX), Err(Error::InvalidModel { message }) if message.contains("finite geometry"))
        );
        assert_eq!(fmt_number(12.3456).unwrap(), "12.346");
        assert_eq!(fmt_number(-0.0004).unwrap(), "0");
    }

    #[test]
    fn inherited_colors_fall_back_for_absent_and_non_string_values() {
        for nested in [
            serde_json::Value::Null,
            serde_json::json!(7),
            serde_json::json!(""),
            serde_json::json!("#446688"),
        ] {
            let colors = cynefin_theme(&serde_json::json!({
                "themeVariables": {
                    "textColor": "#125634",
                    "primaryTextColor": "#735310",
                    "lineColor": "#1C5674",
                    "cynefin": {
                        "textColor": nested,
                        "labelColor": nested,
                        "boundaryColor": nested,
                        "arrowColor": nested
                    }
                }
            }));
            for (color, fallback) in [
                (&colors.text_color, "#125634"),
                (&colors.label_color, "#735310"),
                (&colors.boundary_color, "#1C5674"),
                (&colors.arrow_color, "#1C5674"),
            ] {
                assert_eq!(color, nested.as_str().unwrap_or(fallback));
            }
        }
    }

    struct FixedWidthMeasurer(f64);

    impl TextMeasurer for FixedWidthMeasurer {
        fn measure(&self, _text: &str, style: &TextStyle) -> TextMetrics {
            TextMetrics {
                width: self.0,
                height: style.font_size,
                line_count: 1,
            }
        }
    }

    #[test]
    fn cynefin_boundary_seed_is_stable() {
        assert_eq!(seeded_random(42.0), seeded_random(42.0));
        assert_ne!(hash_string("cynefin-1"), hash_string("cynefin-2"));
        assert_eq!(resolve_seed(Some(7.0), "a"), resolve_seed(Some(7.0), "b"));
    }

    #[test]
    fn cynefin_seed_uses_ecmascript_to_uint32_semantics() {
        assert_eq!(seeded_random(4_294_967_297.0), seeded_random(1.0));
        assert_eq!(javascript_to_uint32(-1.0), u32::MAX);
        assert_eq!(javascript_to_uint32(-1.5), u32::MAX);
        assert_eq!(javascript_to_uint32(f64::INFINITY), 0);
    }

    #[test]
    fn cynefin_seed_requires_a_json_number_like_mermaid() {
        let string_seed = cynefin_layout_settings(&serde_json::json!({
            "cynefin": {"seed": "4294967297"}
        }));
        assert_eq!(string_seed.seed, None);
        assert_eq!(
            resolve_seed(string_seed.seed, "cynefin-string-seed"),
            f64::from(hash_string("cynefin-string-seed")),
            "a string seed must fall back to Mermaid's diagram-id hash"
        );

        let numeric_seed = cynefin_layout_settings(&serde_json::json!({
            "cynefin": {"seed": 4294967297_u64}
        }));
        assert_eq!(numeric_seed.seed, Some(4_294_967_297.0));
        assert_eq!(
            seeded_random(numeric_seed.seed.unwrap()),
            seeded_random(1.0)
        );
    }

    #[test]
    fn cynefin_layout_caps_confusion_overflow() {
        let model = CynefinDiagramModel {
            domains: vec![merman_model::families::cynefin::CynefinDomainModel {
                name: DOMAIN_CONFUSION.to_string(),
                items: vec![
                    merman_model::families::cynefin::CynefinItemModel { label: "A".into() },
                    merman_model::families::cynefin::CynefinItemModel { label: "B".into() },
                    merman_model::families::cynefin::CynefinItemModel { label: "C".into() },
                    merman_model::families::cynefin::CynefinItemModel { label: "D".into() },
                ],
            }],
            ..Default::default()
        };
        let layout = layout_cynefin_diagram_typed(
            &model,
            &serde_json::json!({}),
            &DeterministicTextMeasurer::default(),
        )
        .unwrap();

        assert_eq!(layout.items.len(), 4);
        assert!(layout.items.last().unwrap().overflow);
        assert_eq!(layout.items.last().unwrap().label, "+1 more");
    }

    #[test]
    fn cynefin_item_width_prefers_a_positive_bbox_over_the_character_fallback() {
        let model = CynefinDiagramModel {
            domains: vec![merman_model::families::cynefin::CynefinDomainModel {
                name: DOMAIN_COMPLEX.to_string(),
                items: vec![merman_model::families::cynefin::CynefinItemModel {
                    label: "a deliberately long label".into(),
                }],
            }],
            ..Default::default()
        };
        let layout =
            layout_cynefin_diagram_typed(&model, &serde_json::json!({}), &FixedWidthMeasurer(3.5))
                .unwrap();

        assert_eq!(layout.items[0].width, 3.5 + ITEM_PADDING_X * 2.0);
    }

    #[test]
    fn cynefin_item_width_uses_the_utf16_character_fallback_for_a_zero_bbox() {
        let label = "A\u{1f642}";
        let model = CynefinDiagramModel {
            domains: vec![merman_model::families::cynefin::CynefinDomainModel {
                name: DOMAIN_COMPLEX.to_string(),
                items: vec![merman_model::families::cynefin::CynefinItemModel {
                    label: label.into(),
                }],
            }],
            ..Default::default()
        };
        let layout =
            layout_cynefin_diagram_typed(&model, &serde_json::json!({}), &FixedWidthMeasurer(0.0))
                .unwrap();

        assert_eq!(
            layout.items[0].width,
            label.encode_utf16().count() as f64 * 7.0 + ITEM_PADDING_X * 2.0
        );
    }
}
