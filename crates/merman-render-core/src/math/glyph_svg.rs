//! Paint ownership for the fixed SVG vocabulary emitted by the compiled RaTeX backend.

use quick_xml::XmlVersion;
use quick_xml::events::BytesStart;
#[cfg(feature = "math")]
use quick_xml::events::Event;
#[cfg(feature = "math")]
use quick_xml::{Reader, Writer};
#[cfg(feature = "math")]
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt::Write as _;

// RaTeX parses authored alpha as an 8-bit channel. Reserve the float immediately
// below 1 for the browser's inherited foreground.
// RaTeX rounds raster glyph opacity to six decimals, keeping those glyphs opaque.
pub(super) const INHERITED_FOREGROUND: ratex_types::Color =
    ratex_types::Color::new(0.0, 0.0, 0.0, 0.99999994);
const INHERITED_FOREGROUND_RGBA: &str = "rgba(0,0,0,0.99999994)";

const PAINT_DEFAULTS: &[(&str, &str)] = &[
    ("fill", "black"),
    ("fill-opacity", "1"),
    ("fill-rule", "nonzero"),
    ("stroke", "none"),
    ("stroke-opacity", "1"),
    ("stroke-width", "1"),
    ("stroke-linecap", "butt"),
    ("stroke-linejoin", "miter"),
    ("stroke-miterlimit", "4"),
    ("stroke-dasharray", "none"),
    ("stroke-dashoffset", "0"),
    ("opacity", "1"),
    ("filter", "none"),
];

const TEXT_DEFAULTS: &[(&str, &str)] = &[
    ("font-family", "serif"),
    ("font-size", "16"),
    ("font-weight", "normal"),
    ("font-style", "normal"),
    ("font-variant", "normal"),
    ("font-stretch", "normal"),
    ("text-anchor", "start"),
    ("dominant-baseline", "alphabetic"),
    ("white-space", "pre"),
];

fn owned_property(name: &str) -> Option<&'static str> {
    PAINT_DEFAULTS
        .iter()
        .chain(TEXT_DEFAULTS)
        .find_map(|&(property, _)| (property == name).then_some(property))
}

fn valid_property(name: &str, value: &str) -> bool {
    let finite = || value.parse::<f64>().ok().filter(|value| value.is_finite());
    match name {
        "fill" | "stroke" => {
            matches!(value, "none" | "currentColor")
                || ((value.starts_with("rgb(") || value.starts_with("rgba("))
                    && merman_model::css_color::parse(value).is_some())
        }
        "fill-opacity" | "stroke-opacity" | "opacity" => {
            finite().is_some_and(|value| (0.0..=1.0).contains(&value))
        }
        "stroke-width" | "stroke-miterlimit" | "font-size" => {
            finite().is_some_and(|value| value >= 0.0)
        }
        "stroke-dashoffset" => finite().is_some(),
        "stroke-dasharray" => {
            let mut parts = value.split_ascii_whitespace();
            let valid = |part: &str| {
                part.parse::<f64>()
                    .is_ok_and(|value| value.is_finite() && value >= 0.0)
            };
            parts.next().is_some_and(valid)
                && parts.next().is_some_and(valid)
                && parts.next().is_none()
        }
        "fill-rule" => value == "nonzero",
        "stroke-linecap" | "stroke-linejoin" => value == "round",
        "font-family" => crate::mermaid_style::is_safe_css_font_family_value(value),
        "font-weight" => matches!(value, "normal" | "bold"),
        "font-style" => matches!(value, "normal" | "italic"),
        "dominant-baseline" => value == "alphabetic",
        _ => false,
    }
}

/// Canonical declarations for a backend primitive, also used by maintenance admission.
///
/// Values come from validated presentation attributes, never from an input style declaration.
pub(crate) fn primitive_paint_style(element: &BytesStart<'_>) -> Option<String> {
    let name = element.name();
    let is_text = name.as_ref() == "text";
    let is_image = name.as_ref() == "image";
    if !matches!(name.as_ref(), "path" | "rect" | "line" | "text" | "image") {
        return None;
    }
    let mut values = BTreeMap::new();
    for attribute in element.attributes().with_checks(true) {
        let attribute = attribute.ok()?;
        let Some(property) = owned_property(attribute.key.as_ref()) else {
            continue;
        };
        let value = attribute.normalized_value(XmlVersion::Implicit1_0).ok()?;
        if !valid_property(property, &value) {
            return None;
        }
        values.insert(property, value.into_owned());
    }
    let mut style = String::new();
    for &(property, default) in
        PAINT_DEFAULTS
            .iter()
            .chain(if is_text { TEXT_DEFAULTS } else { &[] })
    {
        if is_image && !matches!(property, "opacity" | "filter") {
            continue;
        }
        let value = values.get(property).map_or(default, String::as_str);
        // Keep shape classDefs from overriding the formula's primitive paint.
        if !style.is_empty() {
            style.push(';');
        }
        let _ = write!(style, "{property}:{value}!important");
    }
    Some(style)
}

#[cfg(feature = "math")]
pub(super) struct RenderedFormula {
    pub(super) svg: String,
    #[cfg(any(test, feature = "lean-paint-scene", feature = "styled-html-labels"))]
    pub(super) view_box: [f64; 4],
    pub(super) width_em: f64,
    pub(super) height_em: f64,
}

#[cfg(feature = "math")]
pub(super) fn minimum_serialized_bytes(primitives: usize, path_commands: usize) -> usize {
    // fit_resolved_ink writes this root with at least one byte per number. Every retained
    // primitive has a tag name of at least four bytes and these two owned paint declarations.
    const MIN_ROOT_BYTES: usize = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 0 0" width="0em" height="0em" style="font-size:inherit!important"></svg>"#.len();
    const MIN_PRIMITIVE_BYTES: usize =
        r#"<path style="opacity:0!important;filter:none!important"/>"#.len();
    // Each structural path command adds at least its one-byte opcode. Glyph outline and raster
    // payload lengths depend on font resolution, so only the element itself is counted here.
    MIN_ROOT_BYTES
        .saturating_add(primitives.saturating_mul(MIN_PRIMITIVE_BYTES))
        .saturating_add(path_commands)
}

#[cfg(feature = "math")]
pub(super) fn render(
    display_list: &ratex_types::DisplayList,
    root_width: f64,
    inherit_foreground: bool,
    foreground_override: Option<ratex_types::Color>,
    vector_source: Option<&mut Option<String>>,
) -> Option<RenderedFormula> {
    let options = ratex_svg::SvgOptions {
        font_size: 1.0,
        padding: 0.0,
        stroke_width: 0.04,
        embed_glyphs: true,
        font_dir: String::new(),
    };
    let raw = ratex_svg::render_to_svg(display_list, &options);
    let svg = own_primitive_paint(&raw, inherit_foreground, foreground_override)?;
    if let Some(vector_source) = vector_source {
        *vector_source = Some(raw);
    }
    let recover_horizontal = root_width < 0.01;
    let mut logical_bounds = kurbo::Rect::new(
        0.0,
        0.0,
        display_list.width.max(0.0),
        display_list.total_height().max(0.0),
    );
    // Upstream visual bounds look up the original codepoint without mapping mathematical
    // Unicode to its KaTeX slot. Recover those missing extents from exact mapped metrics,
    // keeping ordinary KaTeX ink and structural paths on the upstream bounds policy.
    // Only glyphs without even mapped metrics need actual fallback outline/bitmap bounds.
    let candidates = ratex_types::DisplayList {
        items: display_list
            .items
            .iter()
            .filter(|item| {
                let ratex_types::DisplayItem::GlyphPath {
                    x,
                    y,
                    scale,
                    font,
                    char_code,
                    ..
                } = item
                else {
                    return false;
                };
                let Some(font) = ratex_font::FontId::parse(font) else {
                    return false;
                };
                if ratex_font::get_char_metrics(font, *char_code).is_some() {
                    return false;
                }
                let character = ratex_font::katex_ttf_glyph_char(font, *char_code);
                if let Some(metrics) = ratex_font::get_char_metrics(font, u32::from(character)) {
                    logical_bounds.y0 = logical_bounds.y0.min(y - metrics.height * scale);
                    logical_bounds.y1 = logical_bounds.y1.max(y + metrics.depth * scale);
                    if recover_horizontal {
                        logical_bounds.x0 = logical_bounds.x0.min(*x);
                        logical_bounds.x1 = logical_bounds.x1.max(x + metrics.width * scale);
                    }
                    return false;
                }
                true
            })
            .cloned()
            .collect(),
        width: display_list.width,
        height: display_list.height,
        depth: display_list.depth,
    };
    let candidate_svg =
        (!candidates.items.is_empty()).then(|| ratex_svg::render_to_svg(&candidates, &options));
    fit_resolved_ink(
        &svg,
        candidate_svg.as_deref(),
        logical_bounds,
        recover_horizontal,
    )
}

/// Reconcile the logical box with the actual self-contained glyphs emitted by RaTeX.
///
/// The backend resolves fallback outlines and PNG strikes after layout. Vertical ink
/// belongs to the formula viewport, just as in RaTeX's display-list bounds recovery.
/// Nonzero horizontal advances retain intentional nested lap clipping; only a
/// near-zero root advance is recovered, following ratex-layout's to_display_list.
#[cfg(feature = "math")]
fn fit_resolved_ink(
    svg: &str,
    ink_svg: Option<&str>,
    logical_bounds: kurbo::Rect,
    recover_horizontal: bool,
) -> Option<RenderedFormula> {
    use kurbo::Shape as _;
    let document = roxmltree::Document::parse(ink_svg.unwrap_or("<svg/>")).ok()?;
    let root = document.root_element();
    const UNITS_PER_EM: f64 = 1_000_000.0;
    // Quantize metric bounds like the upstream serializer, then retain integer micro-units.
    // Reapplying ceil after an f64 division can spuriously add a unit (e.g. 0.125008em).
    let mut bounds = kurbo::Rect::new(
        (logical_bounds.x0 * UNITS_PER_EM).round(),
        (logical_bounds.y0 * UNITS_PER_EM).round(),
        (logical_bounds.x1 * UNITS_PER_EM).round(),
        (logical_bounds.y1 * UNITS_PER_EM).round(),
    );
    for element in root.children().filter(|node| node.is_element()) {
        let number = |key, default| -> Option<f64> {
            let value = element
                .attribute(key)
                .map_or(Some(default), |value| value.parse::<f64>().ok())?;
            value.is_finite().then_some(value)
        };
        let ink = match element.tag_name().name() {
            "path" => {
                let path = kurbo::BezPath::from_svg(element.attribute("d")?).ok()?;
                if path.is_empty() {
                    continue;
                }
                path.bounding_box()
            }
            "image" => {
                let x = number("x", 0.0)?;
                let y = number("y", 0.0)?;
                kurbo::Rect::new(x, y, x + number("width", 0.0)?, y + number("height", 0.0)?)
            }
            // Unresolved text uses the host font. It has no renderer-owned outline to
            // measure here; do not invent a second font resolver or synthetic bbox.
            "text" => continue,
            _ => return None,
        };
        if ![ink.x0, ink.y0, ink.x1, ink.y1]
            .into_iter()
            .all(f64::is_finite)
        {
            return None;
        }
        bounds.y0 = bounds.y0.min((ink.y0 * UNITS_PER_EM).floor());
        bounds.y1 = bounds.y1.max((ink.y1 * UNITS_PER_EM).ceil());
        if recover_horizontal {
            bounds.x0 = bounds.x0.min((ink.x0 * UNITS_PER_EM).floor());
            bounds.x1 = bounds.x1.max((ink.x1 * UNITS_PER_EM).ceil());
        }
    }
    let x = bounds.x0 / UNITS_PER_EM;
    let y = bounds.y0 / UNITS_PER_EM;
    let width_em = (bounds.x1 - bounds.x0) / UNITS_PER_EM;
    let height_em = (bounds.y1 - bounds.y0) / UNITS_PER_EM;
    let open_end = svg.find('>')?;
    let body = svg.get(open_end + 1..)?.strip_suffix("</svg>")?;
    Some(RenderedFormula {
        svg: format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{x} {y} {width_em} {height_em}" width="{width_em}em" height="{height_em}em" style="font-size:inherit!important">{body}</svg>"#,
        ),
        #[cfg(any(test, feature = "lean-paint-scene", feature = "styled-html-labels"))]
        view_box: [x, y, width_em, height_em],
        width_em,
        height_em,
    })
}

#[cfg(feature = "math")]
fn own_primitive_paint(
    svg: &str,
    inherit_foreground: bool,
    foreground_override: Option<ratex_types::Color>,
) -> Option<String> {
    let image_opacity = foreground_override.and_then(|color| {
        (color.a < 1.0).then(|| {
            let opacity = format!("{:.6}", color.a.clamp(0.0, 1.0));
            opacity
                .trim_end_matches('0')
                .trim_end_matches('.')
                .to_owned()
        })
    });
    let foreground_override = foreground_override.map(|color| {
        let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
        format!(
            "rgba({},{},{},{})",
            channel(color.r),
            channel(color.g),
            channel(color.b),
            color.a.clamp(0.0, 1.0),
        )
    });
    let mut reader = Reader::from_str(svg);
    reader.config_mut().check_end_names = true;
    let mut writer = Writer::new(Vec::with_capacity(svg.len()));
    let mut depth = 0usize;
    let mut saw_root = false;
    loop {
        let event = reader.read_event().ok()?;
        let empty = matches!(event, Event::Empty(_));
        match event {
            Event::Start(mut tag) | Event::Empty(mut tag) => {
                if depth == 0 {
                    if saw_root || tag.name().as_ref() != "svg" || empty {
                        return None;
                    }
                    saw_root = true;
                } else {
                    if depth != 1 || tag.try_get_attribute("style").ok()?.is_some() {
                        return None;
                    }
                    if inherit_foreground {
                        let mut inherited = BytesStart::new(tag.name().as_ref().to_owned());
                        for attribute in tag.attributes().with_checks(true) {
                            let mut attribute = attribute.ok()?;
                            if matches!(attribute.key.as_ref(), "fill" | "stroke")
                                && attribute.value.as_ref() == INHERITED_FOREGROUND_RGBA
                            {
                                attribute.value = Cow::Borrowed(
                                    foreground_override.as_deref().unwrap_or("currentColor"),
                                );
                            }
                            if foreground_override.is_some()
                                && tag.name().as_ref() == "image"
                                && attribute.key.as_ref() == "opacity"
                                && attribute.value.as_ref() == "1"
                            {
                                let Some(opacity) = &image_opacity else {
                                    continue;
                                };
                                attribute.value = Cow::Borrowed(opacity);
                            }
                            inherited.push_attribute(attribute);
                        }
                        tag = inherited;
                    }
                    let style = primitive_paint_style(&tag)?;
                    tag.push_attribute(("style", style.as_str()));
                }
                if empty {
                    writer.write_event(Event::Empty(tag)).ok()?;
                } else {
                    depth += 1;
                    writer.write_event(Event::Start(tag)).ok()?;
                }
            }
            Event::End(tag) => {
                depth = depth.checked_sub(1)?;
                writer.write_event(Event::End(tag)).ok()?;
            }
            Event::Text(text) if depth == 2 => writer.write_event(Event::Text(text)).ok()?,
            Event::GeneralRef(reference) if depth == 2 => {
                writer.write_event(Event::GeneralRef(reference)).ok()?;
            }
            Event::Eof if saw_root && depth == 0 => break,
            _ => return None,
        }
    }
    String::from_utf8(writer.into_inner()).ok()
}

#[cfg(all(feature = "math", any(feature = "lean-paint-scene", test)))]
pub(super) fn decode_vector(
    svg: &str,
    view_box: [f64; 4],
    meter: &crate::resources::OperationWorkMeter,
    check_bytes: impl Fn(usize) -> Result<(), crate::resources::OperationWorkError>,
) -> Result<Option<super::PreparedMathVectorProjection>, crate::resources::OperationWorkError> {
    use super::{PreparedMathVectorPrimitive, PreparedMathVectorProjection};

    meter.charge(1 + svg.len().div_ceil(64))?;
    let Ok(document) = roxmltree::Document::parse(svg) else {
        return Ok(None);
    };
    let mut vector = PreparedMathVectorProjection {
        view_box,
        width_em: view_box[2],
        height_em: view_box[3],
        clips_viewport: false,
        primitives: Vec::new(),
    };
    let root = document.root_element();
    if root
        .children()
        .filter(roxmltree::Node::is_element)
        .any(|node| !matches!(node.tag_name().name(), "path" | "rect" | "line"))
    {
        return Ok(None);
    }
    let mut payload_bytes = 0usize;
    for node in root.children().filter(roxmltree::Node::is_element) {
        meter.charge(1)?;
        let Some((primitive, ink)) = decode_primitive(node) else {
            return Ok(None);
        };
        let (commands, stroke) = match &primitive {
            PreparedMathVectorPrimitive::Path {
                commands, stroke, ..
            } => (commands.capacity(), stroke.as_ref()),
            PreparedMathVectorPrimitive::Rect { stroke, .. } => (0, stroke.as_ref()),
            PreparedMathVectorPrimitive::Line { stroke, .. } => (0, Some(stroke)),
        };
        meter.charge(commands)?;
        let [left, top, width, height] = view_box;
        const EPSILON: f64 = 1e-9;
        vector.clips_viewport |= ink.x0 < left - EPSILON
            || ink.x1 > left + width + EPSILON
            || ink.y0 < top - EPSILON
            || ink.y1 > top + height + EPSILON;
        payload_bytes = payload_bytes
            .saturating_add(commands.saturating_mul(size_of::<super::PreparedMathPathCommand>()))
            .saturating_add(
                stroke.map_or(0, |stroke| stroke.dash_em.capacity() * size_of::<f64>()),
            );
        vector.primitives.push(primitive);
        check_bytes(
            size_of::<PreparedMathVectorProjection>()
                .saturating_add(
                    vector
                        .primitives
                        .capacity()
                        .saturating_mul(size_of::<PreparedMathVectorPrimitive>()),
                )
                .saturating_add(payload_bytes),
        )?;
    }
    Ok(Some(vector))
}

#[cfg(all(feature = "math", any(feature = "lean-paint-scene", test)))]
fn decode_primitive(
    node: roxmltree::Node<'_, '_>,
) -> Option<(super::PreparedMathVectorPrimitive, kurbo::Rect)> {
    use super::{
        PreparedMathColor, PreparedMathPathCommand, PreparedMathStroke, PreparedMathVectorPrimitive,
    };
    use kurbo::{Rect, Shape};

    let number = |name| {
        let value = node.attribute(name)?.parse::<f64>().ok()?;
        value.is_finite().then_some(value)
    };
    let color = |name, opacity, default| {
        let value = node.attribute(name).unwrap_or(default);
        if value == "none" {
            return Some(None);
        }
        if value == INHERITED_FOREGROUND_RGBA || value == "currentColor" {
            return Some(Some(PreparedMathColor::InheritForeground));
        }
        let rgba = merman_model::css_color::parse(value)?.rgba;
        let alpha = rgba.alpha
            * node
                .attribute(opacity)
                .map_or(Some(1.0), |_| number(opacity))?;
        Some(Some(PreparedMathColor::Rgba([
            rgba.red.round() as u8,
            rgba.green.round() as u8,
            rgba.blue.round() as u8,
            (alpha * 255.0).round() as u8,
        ])))
    };
    let stroke = if let Some(color) = color("stroke", "stroke-opacity", "none")? {
        let dash_em = node.attribute("stroke-dasharray").map_or_else(
            || Some(Vec::new()),
            |dash| {
                dash.split_ascii_whitespace()
                    .map(|part| part.parse::<f64>().ok())
                    .collect()
            },
        )?;
        Some(PreparedMathStroke {
            color,
            width_em: number("stroke-width")?,
            dash_em,
            round_cap_join: node.attribute("stroke-linecap") == Some("round")
                && node.attribute("stroke-linejoin") == Some("round"),
        })
    } else {
        None
    };
    let fill = || color("fill", "fill-opacity", "black");
    let outset = stroke.as_ref().map_or(0.0, |stroke| stroke.width_em / 2.0);
    Some(match node.tag_name().name() {
        "path" => {
            let path = kurbo::BezPath::from_svg(node.attribute("d")?).ok()?;
            let point = |point: kurbo::Point| [point.x, point.y];
            let commands = path
                .elements()
                .iter()
                .map(|command| match *command {
                    kurbo::PathEl::MoveTo(end) => PreparedMathPathCommand::MoveTo(point(end)),
                    kurbo::PathEl::LineTo(end) => PreparedMathPathCommand::LineTo(point(end)),
                    kurbo::PathEl::QuadTo(control, end) => PreparedMathPathCommand::QuadTo {
                        control: point(control),
                        end: point(end),
                    },
                    kurbo::PathEl::CurveTo(control1, control2, end) => {
                        PreparedMathPathCommand::CubicTo {
                            control1: point(control1),
                            control2: point(control2),
                            end: point(end),
                        }
                    }
                    kurbo::PathEl::ClosePath => PreparedMathPathCommand::Close,
                })
                .collect();
            let bounds = path.bounding_box().inflate(outset, outset);
            (
                PreparedMathVectorPrimitive::Path {
                    commands,
                    fill: fill()?,
                    stroke,
                },
                bounds,
            )
        }
        "rect" => {
            let x = number("x")?;
            let y = number("y")?;
            let width = number("width")?;
            let height = number("height")?;
            let bounds = Rect::new(x, y, x + width, y + height).inflate(outset, outset);
            (
                PreparedMathVectorPrimitive::Rect {
                    x,
                    y,
                    width,
                    height,
                    fill: fill()?,
                    stroke,
                },
                bounds,
            )
        }
        "line" => {
            let x1 = number("x1")?;
            let y1 = number("y1")?;
            let x2 = number("x2")?;
            let y2 = number("y2")?;
            let stroke = stroke?;
            let bounds = Rect::from_points((x1, y1), (x2, y2));
            let bounds = if stroke.round_cap_join {
                bounds.inflate(outset, outset)
            } else {
                let dx = x2 - x1;
                let dy = y2 - y1;
                let length = dx.hypot(dy);
                if length == 0.0 {
                    bounds
                } else {
                    bounds.inflate(outset * (dy / length).abs(), outset * (dx / length).abs())
                }
            };
            (
                PreparedMathVectorPrimitive::Line {
                    x1,
                    y1,
                    x2,
                    y2,
                    stroke,
                },
                bounds,
            )
        }
        _ => return None,
    })
}

#[cfg(all(test, feature = "math"))]
mod tests {
    use super::*;
    use crate::math::{PreparedMathColor, PreparedMathVectorPrimitive};
    use crate::resources::{OperationWorkMeter, RenderResourcePolicy};

    #[test]
    fn vector_decodes_ratex_ink_in_the_fitted_em_viewport() {
        let ast = ratex_parser::parse(r"\mathllap{𝐀}\frac{\color{red}{x}}{\sqrt{y}}").unwrap();
        let options = ratex_layout::LayoutOptions::default()
            .with_style(ratex_types::MathStyle::Display)
            .with_color(INHERITED_FOREGROUND);
        let layout = ratex_layout::layout(&ast, &options);
        let display = ratex_layout::to_display_list(&layout);
        let mut raw = None;
        let rendered = render(
            &display,
            layout.width,
            true,
            Some(ratex_types::Color::new(1.0, 0.0, 0.0, 1.0)),
            Some(&mut raw),
        )
        .unwrap();
        let meter = OperationWorkMeter::new(RenderResourcePolicy::interactive());
        let vector = decode_vector(&raw.unwrap(), rendered.view_box, &meter, |_| Ok(()))
            .unwrap()
            .unwrap();
        assert_eq!(
            [vector.width_em, vector.height_em],
            [rendered.width_em, rendered.height_em]
        );
        assert!(vector.primitives.iter().any(|primitive| matches!(
            primitive,
            PreparedMathVectorPrimitive::Rect {
                fill: Some(PreparedMathColor::InheritForeground),
                ..
            }
        )));
        for color in [
            PreparedMathColor::InheritForeground,
            PreparedMathColor::Rgba([255, 0, 0, 255]),
        ] {
            assert!(vector.primitives.iter().any(|primitive| matches!(primitive, PreparedMathVectorPrimitive::Path { fill: Some(fill), commands, .. } if *fill == color && !commands.is_empty())));
        }
        let raw = r#"<svg><path d="M-1 -2L1 1Z"/></svg>"#;
        let overhang = fit_resolved_ink(raw, Some(raw), kurbo::Rect::ZERO, true).unwrap();
        let vector = decode_vector(raw, overhang.view_box, &meter, |_| Ok(()))
            .unwrap()
            .unwrap();
        assert_eq!(vector.view_box, [-1.0, -2.0, 2.0, 3.0]);
    }

    #[test]
    fn vector_preserves_stroke_geometry_and_rejects_nonvector_glyphs() {
        let meter = OperationWorkMeter::new(RenderResourcePolicy::interactive());
        let fitted = [-0.5, -0.25, 2.0, 1.5];
        let raw = r#"<svg><line x1="0" y1="0" x2="1" y2="0" stroke="rgba(0,0,0,0.99999994)" stroke-width="0.04" stroke-dasharray="0.12 0.12"/><path d="M0 0L1 1" fill="none" stroke="rgba(255,0,0,1)" stroke-width="0.04" stroke-linecap="round" stroke-linejoin="round"/></svg>"#;
        let mut retained = 0;
        let vector = decode_vector(raw, fitted, &meter, |bytes| {
            assert!(bytes > 0);
            Ok(())
        })
        .unwrap()
        .unwrap();
        assert_eq!(vector.view_box, fitted);
        assert!(
            matches!(&vector.primitives[0], PreparedMathVectorPrimitive::Line { stroke, .. } if stroke.dash_em == [0.12, 0.12] && stroke.width_em == 0.04 && stroke.color == PreparedMathColor::InheritForeground)
        );
        assert!(
            matches!(&vector.primitives[1], PreparedMathVectorPrimitive::Path { stroke: Some(stroke), .. } if stroke.round_cap_join)
        );
        retained += vector.retained_bytes();
        let limited = OperationWorkMeter::new(
            RenderResourcePolicy::interactive()
                .with_limit(
                    crate::resources::ResourceLimitId::MaxPreparedTextRetainedBytes,
                    retained - 1,
                )
                .unwrap(),
        );
        assert!(
            decode_vector(raw, fitted, &limited, |bytes| limited
                .preflight_prepared_text_retained_bytes(bytes))
            .is_err()
        );
        for fallback in [
            r#"<image href="data:image/png;base64,AAAA"/>"#,
            "<text>fallback</text>",
        ] {
            let svg = format!("<svg>{fallback}</svg>");
            assert!(
                decode_vector(&svg, fitted, &meter, |_| Ok(()))
                    .unwrap()
                    .is_none()
            );
        }
    }

    fn render_formula(latex: &str) -> RenderedFormula {
        let ast = ratex_parser::parse(latex).unwrap();
        let options =
            ratex_layout::LayoutOptions::default().with_style(ratex_types::MathStyle::Display);
        let layout = ratex_layout::layout(&ast, &options);
        render(
            &ratex_layout::to_display_list(&layout),
            layout.width,
            false,
            None,
            None,
        )
        .unwrap()
    }

    fn assert_same_metric_viewport(latex: &str, katex: &str) -> RenderedFormula {
        let rendered = render_formula(latex);
        let expected = render_formula(katex);
        // Independent upstream recovery can round the extent and origin separately.
        // Allow one serialized micro-em when comparing their resulting dimensions.
        let precision = 0.000001 + f64::EPSILON;
        assert!(
            (rendered.width_em - expected.width_em).abs() <= precision
                && (rendered.height_em - expected.height_em).abs() <= precision,
            "{latex}: {} x {}, {katex}: {} x {}",
            rendered.width_em,
            rendered.height_em,
            expected.width_em,
            expected.height_em,
        );
        assert!(
            rendered.width_em > 0.0 && rendered.height_em > 0.0,
            "{latex}"
        );
        let relative_path_bounds = |svg: &str| {
            use kurbo::Shape as _;

            let document = roxmltree::Document::parse(svg).unwrap();
            let mut viewport = document
                .root_element()
                .attribute("viewBox")
                .unwrap()
                .split_ascii_whitespace()
                .map(|value| value.parse::<f64>().unwrap());
            let origin_x = viewport.next().unwrap();
            let origin_y = viewport.next().unwrap();
            document
                .descendants()
                .filter(|node| node.has_tag_name("path"))
                .map(|node| {
                    let path = kurbo::BezPath::from_svg(node.attribute("d").unwrap()).unwrap();
                    assert!(!path.is_empty());
                    let bounds = path.bounding_box();
                    [
                        bounds.x0 - origin_x,
                        bounds.y0 - origin_y,
                        bounds.x1 - origin_x,
                        bounds.y1 - origin_y,
                    ]
                })
                .collect::<Vec<_>>()
        };
        let actual_ink = relative_path_bounds(&rendered.svg);
        let expected_ink = relative_path_bounds(&expected.svg);
        assert!(
            !actual_ink.is_empty(),
            "bundled outline is missing: {latex}"
        );
        assert_eq!(actual_ink.len(), expected_ink.len(), "{latex}");
        for (actual, expected) in actual_ink.iter().zip(&expected_ink) {
            assert!(
                actual
                    .iter()
                    .zip(expected)
                    .all(|(actual, expected)| (actual - expected).abs() <= 2.0 * precision),
                "glyph bounds relative to the viewport differ: {latex}: {actual:?}, {katex}: {expected:?}",
            );
        }
        rendered
    }

    #[test]
    fn mapped_unicode_smash_recovers_metric_height() {
        for (latex, katex) in [
            (r"\smash{𝐀}", r"\smash{\mathbf{A}}"),
            (r"\smash[b]{𝐠}", r"\smash[b]{\mathbf{g}}"),
            (r"\smash{𝐀+x}", r"\smash{\mathbf{A}+x}"),
        ] {
            assert_same_metric_viewport(latex, katex);
        }
    }

    #[test]
    fn mapped_unicode_root_laps_recover_complete_advance() {
        for (latex, katex) in [
            (r"\mathllap{𝐀}", r"\mathllap{\mathbf{A}}"),
            (r"\mathrlap{𝐀}", r"\mathrlap{\mathbf{A}}"),
            (r"\mathclap{𝐀}", r"\mathclap{\mathbf{A}}"),
        ] {
            assert_same_metric_viewport(latex, katex);
        }
    }

    #[test]
    fn mapped_unicode_nested_sizes_preserve_metric_recovery() {
        for (latex, katex) in [
            (r"{\Huge\smash{𝐀}}", r"{\Huge\smash{\mathbf{A}}}"),
            (r"\smash{{\Huge\tiny 𝐀}}", r"\smash{{\Huge\tiny\mathbf{A}}}"),
            (
                r"\mathrlap{{\Huge\tiny 𝐀}}",
                r"\mathrlap{{\Huge\tiny\mathbf{A}}}",
            ),
            (
                r"\mathclap{{\tiny\Huge 𝐀}}",
                r"\mathclap{{\tiny\Huge\mathbf{A}}}",
            ),
            (r"\smash{𝐀^{𝐠}}", r"\smash{\mathbf{A}^{\mathbf{g}}}"),
        ] {
            assert_same_metric_viewport(latex, katex);
        }
    }

    #[test]
    fn mapped_unicode_complete_boxes_keep_upstream_viewports() {
        for (latex, katex) in [
            ("𝐀", r"\mathbf{A}"),
            ("𝐠", r"\mathbf{g}"),
            (r"{\Huge\tiny 𝐀}", r"{\Huge\tiny\mathbf{A}}"),
        ] {
            let rendered = assert_same_metric_viewport(latex, katex);
            assert!(rendered.svg.contains(r#"viewBox="0 0 "#), "{latex}");
        }
    }

    #[test]
    fn mapped_unicode_nested_laps_preserve_parent_advance() {
        use kurbo::Shape as _;

        let parent_width = render_formula("x").width_em;
        for (latex, katex) in [
            (r"\mathllap{𝐀}x", r"\mathllap{\mathbf{A}}x"),
            (r"x\mathrlap{𝐀}", r"x\mathrlap{\mathbf{A}}"),
            (r"x\mathclap{𝐀}", r"x\mathclap{\mathbf{A}}"),
        ] {
            let rendered = assert_same_metric_viewport(latex, katex);
            assert_eq!(rendered.width_em, parent_width, "{latex}");
            let document = roxmltree::Document::parse(&rendered.svg).unwrap();
            assert!(
                document
                    .descendants()
                    .filter(|node| node.has_tag_name("path"))
                    .any(|node| {
                        let path = kurbo::BezPath::from_svg(node.attribute("d").unwrap()).unwrap();
                        let bounds = path.bounding_box();
                        bounds.x0 < 0.0 || bounds.x1 > rendered.width_em
                    }),
                "nested lap ink must retain its intentional horizontal overflow: {latex}",
            );
        }
    }

    #[test]
    fn primitive_paint_preserves_each_backend_semantic_and_svg_defaults() {
        let input = concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg">"#,
            r#"<path d="M0 0L1 1" fill="rgba(255,0,0,0.5)" stroke="none"/>"#,
            r#"<rect width="2" height="0.04" fill="rgb(0,0,255)" fill-opacity="0.25"/>"#,
            r#"<path d="M0 0L1 1" fill="none" stroke="rgba(0,0,0,1)" stroke-width="0.04" stroke-linecap="round" stroke-linejoin="round"/>"#,
            r#"<line x1="0" x2="2" y1="1" y2="1" stroke="rgb(0,0,0)" stroke-width="0.06" stroke-dasharray="0.18 0.18"/>"#,
            r#"<text x="0" y="1" font-family="KaTeX_Main" font-size="1" font-weight="bold" font-style="italic" fill="rgb(0,0,0)">&lt;</text>"#,
            r#"<image href="data:image/png;base64,AAAA" width="1" height="1" opacity="0.5"/>"#,
            "</svg>",
        );
        let owned = own_primitive_paint(input, false, None).expect("fixed backend vocabulary");
        let before = roxmltree::Document::parse(input).unwrap();
        let after = roxmltree::Document::parse(&owned).unwrap();
        let children: Vec<_> = after
            .root_element()
            .children()
            .filter(|n| n.is_element())
            .collect();
        for (original, sealed) in before
            .root_element()
            .children()
            .filter(|n| n.is_element())
            .zip(&children)
        {
            for attribute in original.attributes() {
                assert_eq!(sealed.attribute(attribute.name()), Some(attribute.value()));
            }
        }
        let style = |index: usize| children[index].attribute("style").unwrap();
        assert!(style(0).contains("fill:rgba(255,0,0,0.5)!important"));
        assert!(style(1).contains("fill-opacity:0.25!important"));
        assert!(style(1).contains("stroke:none!important"));
        assert!(style(2).contains("fill:none!important"));
        assert!(style(2).contains("stroke-width:0.04!important"));
        assert!(style(3).contains("stroke-dasharray:0.18 0.18!important"));
        assert!(style(4).contains("font-family:KaTeX_Main!important"));
        assert!(style(4).contains("font-size:1!important"));
        assert!(style(4).contains("font-style:italic!important"));
        assert_eq!(children[4].text(), Some("<"));
        assert_eq!(style(5), "opacity:0.5!important;filter:none!important");
    }

    #[test]
    fn ordinary_katex_and_structural_paths_keep_upstream_display_bounds() {
        let list = ratex_types::DisplayList {
            items: vec![ratex_types::DisplayItem::Path {
                x: 0.0,
                y: 0.0,
                commands: vec![
                    ratex_types::PathCommand::MoveTo {
                        x: 0.0,
                        y: -100000.0,
                    },
                    ratex_types::PathCommand::LineTo {
                        x: 1.0,
                        y: 100000.0,
                    },
                ],
                fill: true,
                color: ratex_types::Color::BLACK,
            }],
            width: 1.0,
            height: 0.5,
            depth: 0.5,
        };
        let ordinary_glyph = ratex_types::DisplayItem::GlyphPath {
            x: -2.0,
            y: -10.0,
            scale: 1.0,
            font: "Main-Bold".to_owned(),
            char_code: u32::from('A'),
            color: ratex_types::Color::BLACK,
        };
        for items in [list.items.clone(), vec![ordinary_glyph]] {
            let list = ratex_types::DisplayList {
                items,
                ..list.clone()
            };
            let rendered = render(&list, 1.0, false, None, None).unwrap();
            assert_eq!((rendered.width_em, rendered.height_em), (1.0, 1.0));
            assert!(rendered.svg.contains(r#"viewBox="0 0 1 1""#));
        }
    }

    #[test]
    fn resolved_geometry_recovers_zero_boxes_without_expanding_nested_lap_advances() {
        let svg = r#"<svg><path d="M-0.2 -0.8L1.3 -0.8L1.3 0.2Z"/><image x="0" y="-0.01" width="1" height="1"/></svg>"#;
        let normal =
            fit_resolved_ink(svg, Some(svg), kurbo::Rect::new(0.0, 0.0, 1.0, 0.74), false).unwrap();
        let zero = fit_resolved_ink(svg, Some(svg), kurbo::Rect::ZERO, true).unwrap();
        assert_eq!(
            normal.width_em, 1.0,
            "nonzero parent advance retains nested lap clipping"
        );
        assert_eq!(
            zero.width_em, 1.5,
            "a zero-width root recovers actual horizontal ink"
        );
        for result in [normal, zero] {
            let document = roxmltree::Document::parse(&result.svg).unwrap();
            let viewport: Vec<f64> = document
                .root_element()
                .attribute("viewBox")
                .unwrap()
                .split_ascii_whitespace()
                .map(|value| value.parse().unwrap())
                .collect();
            assert_eq!(viewport[1], -0.8);
            assert!(viewport[1] + viewport[3] >= 0.99);
            assert_eq!(result.height_em, viewport[3]);
            assert!(
                result.svg.contains(r#"d="M-0.2 -0.8L1.3 -0.8L1.3 0.2Z""#),
                "preserve emitted geometry"
            );
        }
        let exact = fit_resolved_ink(
            "<svg></svg>",
            None,
            kurbo::Rect::new(0.0, 0.0, 0.125008, 1.0),
            false,
        )
        .unwrap();
        assert_eq!(exact.width_em, 0.125008);
        let empty = fit_resolved_ink("<svg></svg>", None, kurbo::Rect::ZERO, true).unwrap();
        assert_eq!(
            (empty.width_em, empty.height_em),
            (0.0, 0.0),
            "phantom/empty content must not gain synthetic ink"
        );
    }

    #[test]
    fn resolved_fallback_viewport_contains_real_ink() {
        for (font, character) in [("CJK-Regular", '中'), ("Emoji-Fallback", '😀')] {
            let list = ratex_types::DisplayList {
                items: vec![ratex_types::DisplayItem::GlyphPath {
                    x: 0.0,
                    y: 0.0,
                    scale: 1.0,
                    font: font.to_owned(),
                    char_code: u32::from(character),
                    color: ratex_types::Color::BLACK,
                }],
                width: 1.0,
                height: 0.0,
                depth: 0.0,
            };
            let rendered = render(&list, list.width, false, None, None).unwrap();
            let svg = rendered.svg;
            let document = roxmltree::Document::parse(&svg).unwrap();
            let root = document.root_element();
            // Font availability belongs to the platform; the synthetic bounds test below
            // remains unconditional when this backend cannot resolve a system glyph.
            if !root
                .children()
                .any(|node| matches!(node.tag_name().name(), "path" | "image"))
            {
                continue;
            }
            let viewport: Vec<f64> = root
                .attribute("viewBox")
                .unwrap()
                .split_ascii_whitespace()
                .map(|number| number.parse().unwrap())
                .collect();
            assert!(viewport[2] > 0.0 && viewport[3] > 0.0, "{font}: {svg}");
        }
    }

    #[test]
    fn backend_adapter_rejects_unexpected_markup_and_invalid_owned_values() {
        for body in [
            "<g><path/></g>",
            "<script/>",
            r#"<path style="fill:red"/>"#,
            r#"<path fill="url(https://example.com/paint)"/>"#,
            r#"<path stroke-width="NaN"/>"#,
            r#"<path fill="rgb(0,0,0)" fill="rgb(255,0,0)"/>"#,
        ] {
            assert!(
                own_primitive_paint(&format!("<svg>{body}</svg>"), false, None).is_none(),
                "{body}"
            );
        }
        assert!(own_primitive_paint("<svg></svg><svg></svg>", false, None).is_none());
    }
}
