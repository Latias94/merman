use merman_render_core::svg_safety::is_mermaid_missing_amount_hsl;
use std::borrow::Cow;

use crate::DiagramFamilyId;
use crate::svg::pipeline::SvgPostprocessMetadata;
use merman_render_core::svg_scan::{
    SvgTagScanner, checkpoint_loop, extract_quoted_attr_with_checkpoints,
    next_svg_quoted_attr_with_checkpoints, start_tag_name,
};
use merman_theme_contract::v2::Color;
#[cfg(test)]
use std::convert::Infallible;

const QUADRANT_BROWSER_POINT_FILL: &str = "#000000";
const QUADRANT_BROWSER_POINT_STROKE: &str = "none";
const QUADRANT_LIGHT_POINT_FILL: &str = "#FFFFFF";

struct QuadrantBackdrop {
    x: std::ops::RangeInclusive<f64>,
    y: std::ops::RangeInclusive<f64>,
    fill: Color,
}

#[cfg(test)]
pub(crate) fn resolve_quadrant_resvg_fallbacks<'a>(
    svg: Cow<'a, str>,
    metadata: &SvgPostprocessMetadata,
) -> Cow<'a, str> {
    let mut checkpoint = || Ok::<(), Infallible>(());
    match resolve_quadrant_resvg_fallbacks_with_checkpoints(svg, metadata, &mut checkpoint) {
        Ok(value) => value,
        Err(error) => match error {},
    }
}

pub(crate) fn resolve_quadrant_resvg_fallbacks_with_checkpoints<'a, E>(
    svg: Cow<'a, str>,
    metadata: &SvgPostprocessMetadata,
    checkpoint: &mut impl FnMut() -> Result<(), E>,
) -> Result<Cow<'a, str>, E> {
    checkpoint()?;
    if metadata.family_id() != Some(DiagramFamilyId::QUADRANT_CHART) {
        return Ok(svg);
    }

    resolve_quadrant_point_fallbacks(svg, checkpoint)
}

fn resolve_quadrant_point_fallbacks<'a, E>(
    svg: Cow<'a, str>,
    checkpoint: &mut impl FnMut() -> Result<(), E>,
) -> Result<Cow<'a, str>, E> {
    // Mermaid's invalid presentation attributes leave black fill and no stroke in the browser.
    // Preserve that portable fallback on light or unknown surfaces.
    let mut scanner = SvgTagScanner::new(svg.as_ref());
    let mut backdrops = None;
    let mut rewritten = None::<String>;
    let mut copied_until = 0usize;

    let mut iteration = 0usize;
    while let Some(tag) = scanner.next_with_checkpoints(checkpoint)? {
        checkpoint_loop(iteration, checkpoint)?;
        iteration = iteration.saturating_add(1);
        if backdrops.is_none() && tag.raw() == r#"<g class="quadrants">"# {
            let Some(end) = scanner.matching_end_with_checkpoints(tag, checkpoint)? else {
                break;
            };
            backdrops = Some(read_backdrops(&svg[tag.end()..end.start()], checkpoint)?);
            continue;
        }
        if !is_circle_start_tag(tag.raw()) {
            continue;
        }

        let Some(resolved_tag) = resolve_invalid_circle_presentation_with_checkpoints(
            tag.raw(),
            backdrops.as_deref().unwrap_or_default(),
            checkpoint,
        )?
        else {
            continue;
        };
        let out = rewritten.get_or_insert_with(|| String::with_capacity(svg.len()));
        out.push_str(&svg[copied_until..tag.start()]);
        out.push_str(&resolved_tag);
        copied_until = scanner.cursor();
    }

    let output = match rewritten {
        Some(mut out) => {
            out.push_str(&svg[copied_until..]);
            Cow::Owned(out)
        }
        None => svg,
    };
    checkpoint()?;
    Ok(output)
}

fn is_circle_start_tag(tag: &str) -> bool {
    start_tag_name(tag).is_some_and(|name| name.eq_ignore_ascii_case("circle"))
}

fn read_backdrops<E>(
    quadrants: &str,
    checkpoint: &mut impl FnMut() -> Result<(), E>,
) -> Result<Vec<QuadrantBackdrop>, E> {
    let mut scanner = SvgTagScanner::new(quadrants);
    let mut backdrops = Vec::new();
    while let Some(tag) = scanner.next_with_checkpoints(checkpoint)? {
        let tag = tag.raw();
        if start_tag_name(tag) != Some("rect") {
            continue;
        }
        let Some(fill) = extract_quoted_attr_with_checkpoints(tag, "fill", checkpoint)?
            .filter(|paint| paint.len() <= 128)
            .and_then(merman_model::css_color::parse)
            .map(|color| color.rgba.to_rgba8())
            .filter(|rgba| rgba[3] == u8::MAX)
        else {
            continue;
        };
        let mut number = |name| attribute_number(tag, name, checkpoint);
        let (Some(x), Some(y), Some(width), Some(height)) = (
            number("x")?,
            number("y")?,
            number("width")?,
            number("height")?,
        ) else {
            continue;
        };
        let (right, bottom) = (x + width, y + height);
        if width <= 0.0 || height <= 0.0 || !right.is_finite() || !bottom.is_finite() {
            continue;
        }
        backdrops.push(QuadrantBackdrop {
            x: x..=right,
            y: y..=bottom,
            fill: Color::rgba(fill[0], fill[1], fill[2], fill[3]),
        });
        if backdrops.len() == 4 {
            break;
        }
    }
    Ok(backdrops)
}

fn attribute_number<E>(
    tag: &str,
    name: &str,
    checkpoint: &mut impl FnMut() -> Result<(), E>,
) -> Result<Option<f64>, E> {
    Ok(extract_quoted_attr_with_checkpoints(tag, name, checkpoint)?
        .and_then(|text| text.parse::<f64>().ok())
        .filter(|number| number.is_finite()))
}

fn fallback_fill<E>(
    tag: &str,
    backdrops: &[QuadrantBackdrop],
    checkpoint: &mut impl FnMut() -> Result<(), E>,
) -> Result<&'static str, E> {
    if !backdrops.is_empty()
        && let (Some(x), Some(y)) = (
            attribute_number(tag, "cx", checkpoint)?,
            attribute_number(tag, "cy", checkpoint)?,
        )
    {
        let mut black = f64::INFINITY;
        let mut white = f64::INFINITY;
        for backdrop in backdrops
            .iter()
            .filter(|tile| tile.x.contains(&x) && tile.y.contains(&y))
        {
            black = black.min(Color::rgb(0, 0, 0).contrast(backdrop.fill));
            white = white.min(Color::rgb(255, 255, 255).contrast(backdrop.fill));
        }
        if black < 3.0 && white > black {
            return Ok(QUADRANT_LIGHT_POINT_FILL);
        }
    }
    Ok(QUADRANT_BROWSER_POINT_FILL)
}

fn resolve_invalid_circle_presentation_with_checkpoints<E>(
    tag: &str,
    backdrops: &[QuadrantBackdrop],
    checkpoint: &mut impl FnMut() -> Result<(), E>,
) -> Result<Option<String>, E> {
    let mut out = None::<String>;
    let mut copied_until = 0usize;
    let mut cursor = 0usize;

    let mut iteration = 0usize;
    while let Some(attr) = next_svg_quoted_attr_with_checkpoints(tag, cursor, checkpoint)? {
        checkpoint_loop(iteration, checkpoint)?;
        iteration = iteration.saturating_add(1);
        let name = &tag[attr.name_start..attr.name_end];
        let value = &tag[attr.value_start..attr.value_end];
        let fallback = if name.eq_ignore_ascii_case("fill") && is_mermaid_missing_amount_hsl(value)
        {
            Some(fallback_fill(tag, backdrops, checkpoint)?)
        } else if name.eq_ignore_ascii_case("stroke") && is_mermaid_missing_amount_hsl(value) {
            Some(QUADRANT_BROWSER_POINT_STROKE)
        } else {
            None
        };

        if let Some(fallback) = fallback {
            let out = out.get_or_insert_with(|| String::with_capacity(tag.len()));
            out.push_str(&tag[copied_until..attr.full_start]);
            out.push(' ');
            out.push_str(name);
            out.push_str(r#"=""#);
            out.push_str(fallback);
            out.push('"');
            copied_until = attr.full_end;
        }
        cursor = attr.full_end;
    }

    if let Some(mut out) = out {
        out.push_str(&tag[copied_until..]);
        Ok(Some(out))
    } else {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_quadrant_metadata_resolves_browser_initials_for_invalid_point_colors() {
        let svg = Cow::Borrowed(
            r#"<svg><g class="data-points"><g class="data-point"><circle cx="5" cy="6" r="5" fill="hsl(240, 100%, NaN%)" stroke="hsl(240, 100%, NaN%)" stroke-width="0px"/></g></g></svg>"#,
        );
        let metadata =
            SvgPostprocessMetadata::new().with_family_id(DiagramFamilyId::QUADRANT_CHART);

        let out = resolve_quadrant_resvg_fallbacks(svg, &metadata);

        assert!(out.contains(r##"fill="#000000""##), "{out}");
        assert!(out.contains(r#"stroke="none""#), "{out}");
        assert!(!out.contains("NaN"), "{out}");
    }

    #[test]
    fn invalid_point_fill_uses_the_quadrant_under_each_point() {
        let svg = Cow::Borrowed(concat!(
            r##"<svg><g class="main"><g class="quadrants">"##,
            r##"<g class="quadrant"><rect x="0" y="0" width="10" height="10" fill="#242525"/></g>"##,
            r##"<g class="quadrant"><rect x="10" y="0" width="10" height="10" fill="#EEEEEE"/></g>"##,
            r##"</g><g class="data-points"><g class="data-point">"##,
            r##"<circle cx="5" cy="5" r="1" fill="hsl(240, 100%, NaN%)"/></g>"##,
            r##"<g class="data-point"><circle cx="15" cy="5" r="1" fill="hsl(240, 100%, NaN%)"/></g>"##,
            r##"<g class="data-point"><circle cx="6" cy="5" r="1" fill="#facc15"/></g>"##,
            r##"</g></g></svg>"##,
        ));
        let metadata =
            SvgPostprocessMetadata::new().with_family_id(DiagramFamilyId::QUADRANT_CHART);
        let out = resolve_quadrant_resvg_fallbacks(svg, &metadata);
        assert!(out.contains(r##"cx="5" cy="5" r="1" fill="#FFFFFF""##));
        assert!(out.contains(r##"cx="15" cy="5" r="1" fill="#000000""##));
        assert!(out.contains(r##"cx="6" cy="5" r="1" fill="#facc15""##));
        assert!(!out.contains("NaN"));
    }

    #[test]
    fn quadrant_resvg_fallback_does_not_guess_the_diagram_from_svg_text() {
        let svg = Cow::Borrowed(
            r#"<svg><circle fill="hsl(240, 100%, NaN%)" stroke="hsl(240, 100%, NaN%)"/></svg>"#,
        );
        let metadata = SvgPostprocessMetadata::new().with_diagram_type("quadrantChart");

        let out = resolve_quadrant_resvg_fallbacks(svg, &metadata);

        assert!(matches!(out, Cow::Borrowed(_)));
        assert!(out.contains("NaN"));
    }

    #[test]
    fn explicit_quadrant_point_colors_are_not_rewritten() {
        let svg = Cow::Borrowed(r##"<svg><circle fill="#facc15" stroke="#facc15"/></svg>"##);
        let metadata =
            SvgPostprocessMetadata::new().with_family_id(DiagramFamilyId::QUADRANT_CHART);

        let out = resolve_quadrant_resvg_fallbacks(svg, &metadata);

        assert!(matches!(out, Cow::Borrowed(_)));
        assert!(out.contains(r##"fill="#facc15""##));
    }

    #[test]
    fn legal_local_paint_urls_with_similar_words_are_not_rewritten() {
        let svg = Cow::Borrowed(
            r##"<svg><circle fill="url(#undefined)" stroke="url(#nan)"/><circle fill="url(#undefined-gradient)" stroke="url(#nan-stroke)"/></svg>"##,
        );
        let metadata =
            SvgPostprocessMetadata::new().with_family_id(DiagramFamilyId::QUADRANT_CHART);

        let out = resolve_quadrant_resvg_fallbacks(svg, &metadata);

        assert!(matches!(out, Cow::Borrowed(_)));
        assert!(out.contains(r##"fill="url(#undefined)""##));
        assert!(out.contains(r##"stroke="url(#nan)""##));
        assert!(out.contains(r##"fill="url(#undefined-gradient)""##));
        assert!(out.contains(r##"stroke="url(#nan-stroke)""##));
    }

    #[test]
    fn mixed_valid_fill_and_source_backed_invalid_stroke_rewrites_only_stroke() {
        let svg =
            Cow::Borrowed(r##"<svg><circle fill="#facc15" stroke="hsl(240, 100%, NaN%)"/></svg>"##);
        let metadata =
            SvgPostprocessMetadata::new().with_family_id(DiagramFamilyId::QUADRANT_CHART);

        let out = resolve_quadrant_resvg_fallbacks(svg, &metadata);

        assert!(out.contains(r##"fill="#facc15""##), "{out}");
        assert!(out.contains(r#"stroke="none""#), "{out}");
        assert!(!out.contains(r##"fill="#000000""##), "{out}");
    }

    #[test]
    fn controlled_quadrant_resvg_fallback_stops_during_circle_traversal() {
        let svg = Cow::Owned(format!(
            "<svg>{}</svg>",
            r#"<circle fill="hsl(240, 100%, NaN%)"/>"#.repeat(256)
        ));
        let metadata =
            SvgPostprocessMetadata::new().with_family_id(DiagramFamilyId::QUADRANT_CHART);
        let mut checkpoints = 0usize;

        let result = resolve_quadrant_resvg_fallbacks_with_checkpoints(svg, &metadata, &mut || {
            checkpoints = checkpoints.saturating_add(1);
            if checkpoints == 4 {
                Err("cancelled")
            } else {
                Ok(())
            }
        });

        assert_eq!(result, Err("cancelled"));
        assert_eq!(checkpoints, 4);
    }

    #[test]
    fn unsupported_invalid_paint_shapes_do_not_match_the_source_backed_fallback() {
        for value in [
            "",
            "undefined",
            "Infinity",
            "hsl(NaN, 100%, 50%)",
            "hsl(240, NaN%, 50%)",
            "hsl(240, 100%, NaN%-suffix)",
            "rgb(0, 0, NaN)",
        ] {
            assert!(!is_mermaid_missing_amount_hsl(value), "{value}");
        }
    }
}
