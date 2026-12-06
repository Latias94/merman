use merman_model::OperationPhase;
use merman_render_core::{
    Result,
    mermaid_style::{
        parse_style_declaration, parse_svg_number_or_px, visit_comma_separated_style_declarations,
    },
    paint_scene::{SceneLineCap, SceneLineJoin, SceneStroke, positioned::*},
    resources::OperationWorkMeter,
    svg_css::decode_mermaid_css_hash_placeholders,
};

pub(super) fn stroke(
    default_color: &str,
    source: &str,
    meter: &OperationWorkMeter,
) -> Result<Option<SceneStroke>> {
    let invalid = || unsupported("gantt todayMarker style");
    let mut checkpoint = || meter.checkpoint(OperationPhase::Emit).map_err(Into::into);
    let source = decode_mermaid_css_hash_placeholders(source, &mut checkpoint)?;
    let mut color = fill(default_color)?;
    let mut width = 2.0;
    let mut dash = None;
    let mut line_cap = SceneLineCap::Butt;
    let mut line_join = SceneLineJoin::Miter;
    let mut opacity = 1.0;
    let mut stroke_opacity = 1.0;
    let mut important = 0_u8;
    // Like the SVG emitter, a top-level comma separates declarations in this directive.
    visit_comma_separated_style_declarations(&source, &mut checkpoint, |boundary| {
        let raw = boundary.raw();
        let declaration =
            parse_style_declaration(raw.strip_suffix(',').unwrap_or(raw)).ok_or_else(invalid)?;
        let value = declaration.value();
        let mut wins = |property| -> Result<bool> {
            // `merman-usvg` currently preserves the first `!important` declaration on a property
            // rather than overriding with later `!important` declarations; fall back to Parity when
            // duplicate `!important` declarations appear on the same property.
            if important & property != 0 && declaration.important() {
                return Err(invalid());
            }
            let wins = important & property == 0 || declaration.important();
            if declaration.important() {
                important |= property;
            }
            Ok(wins)
        };
        match declaration.property() {
            "stroke" => {
                let parsed = fill(value)?;
                if wins(1 << 0)? {
                    color = parsed;
                }
            }
            "stroke-width" => {
                let parsed = declaration.svg_number_or_px().ok_or_else(invalid)?;
                if wins(1 << 1)? {
                    width = parsed;
                }
            }
            "stroke-dasharray" => {
                let parsed = dash_array(value)?;
                if wins(1 << 2)? {
                    dash = parsed;
                }
            }
            "stroke-dashoffset" if declaration.font_size_is_literal_zero() => {}
            "stroke-linecap" => {
                let parsed = match declaration.analysis().single_ident() {
                    Some("butt") => SceneLineCap::Butt,
                    Some("round") => SceneLineCap::Round,
                    Some("square") => SceneLineCap::Square,
                    _ => return Err(invalid()),
                };
                if wins(1 << 3)? {
                    line_cap = parsed;
                }
            }
            "stroke-linejoin" => {
                let parsed = match declaration.analysis().single_ident() {
                    Some("miter") => SceneLineJoin::Miter,
                    Some("round") => SceneLineJoin::Round,
                    Some("bevel") => SceneLineJoin::Bevel,
                    _ => return Err(invalid()),
                };
                if wins(1 << 4)? {
                    line_join = parsed;
                }
            }
            "opacity" | "stroke-opacity" => {
                let (number, scale) = value
                    .strip_suffix('%')
                    .map_or((value, 1.0), |raw| (raw, 0.01));
                let parsed = number
                    .parse::<f64>()
                    .ok()
                    .map(|number| number * scale)
                    .filter(|number| (0.0..=1.0).contains(number))
                    .ok_or_else(invalid)?;
                if declaration.property() == "opacity" {
                    if wins(1 << 5)? {
                        opacity = parsed;
                    }
                } else if wins(1 << 6)? {
                    stroke_opacity = parsed;
                }
            }
            "fill" if value.eq_ignore_ascii_case("none") => {}
            _ => return Err(invalid()),
        }
        Ok(true)
    })?;
    color
        .map(|color| {
            Ok(SceneStroke {
                color: opacity_color(color, opacity * stroke_opacity)?,
                width,
                dash,
                line_cap,
                line_join,
            })
        })
        .transpose()
}

fn dash_array(value: &str) -> Result<Option<[f64; 2]>> {
    if value.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    let invalid = || unsupported("gantt todayMarker stroke-dasharray");
    let mut segments = value.split_ascii_whitespace();
    let first = segments
        .next()
        .and_then(parse_svg_number_or_px)
        .ok_or_else(invalid)?;
    let second = match segments.next() {
        Some(value) => parse_svg_number_or_px(value).ok_or_else(invalid)?,
        None => first,
    };
    if segments.next().is_some() {
        return Err(invalid());
    }
    Ok((first > 0.0 || second > 0.0).then_some([first, second]))
}
