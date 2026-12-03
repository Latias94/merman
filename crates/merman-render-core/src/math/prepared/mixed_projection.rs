//! Native layout for the inline prose supported beside compiled RaTeX formulas.

use std::fmt::Write as _;

use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};

use super::{
    ClassifiedMathLine, ClassifiedMathSegment, CompactMathPart, CompiledRatexFormula,
    PrepareMathLabelRequest, effective_font_size, format_number, preflight_raw_math_output,
    write_positioned_ratex_svg,
};
use crate::mermaid_style::{
    CssFontSizeContext, is_safe_css_font_family_value, is_supported_css_color_value,
    is_supported_css_font_style_value, is_supported_css_font_weight_value, parse_style_declaration,
    visit_style_declaration_boundaries_with_checkpoints,
};
use crate::resources::{OperationWorkError, OperationWorkMeter};
use crate::svg_scan::{escape_xml_attr_with_checkpoints, escape_xml_text_with_checkpoints};
use crate::text::html_wrap::HtmlWhiteSpace;
use crate::text::styled_html::{
    cascade::{CascadeIndex, MAX_SELECTOR_ANCESTRY_DEPTH},
    normalized_foreign_object_text,
};
use crate::text::{
    TextMeasurer, TextStyle, svg_text_vertical_extents_px, svg_title_bbox_vertical_extents_px,
};
use merman_model::OperationPhase;

#[derive(Default)]
pub(super) struct Line {
    width: f64,
    ascent: f64,
    descent: f64,
    parts: Vec<(f64, Part)>,
}

enum Part {
    Prose(String, Vec<CompactMathPart>),
    Formula {
        rendered: CompiledRatexFormula,
        source: String,
        font_size: f64,
        width: f64,
        height: f64,
        ascent: f64,
    },
}

impl Line {
    pub(super) fn width(&self) -> f64 {
        self.width
    }

    pub(super) fn height(&self) -> f64 {
        self.ascent + self.descent
    }

    pub(super) fn append_prose(&mut self, line: Self) {
        self.parts.extend(
            line.parts
                .into_iter()
                .map(|(x, part)| (self.width + x, part)),
        );
        self.width += line.width;
        self.ascent = self.ascent.max(line.ascent);
        self.descent = self.descent.max(line.descent);
    }

    pub(super) fn append_formula(
        &mut self,
        rendered: CompiledRatexFormula,
        source: String,
        width: f64,
        height: f64,
        font_size: f64,
    ) {
        // The fitted viewport may extend above the display-list origin to contain ink.
        let ascent = rendered.baseline_em * font_size;
        self.parts.push((
            self.width,
            Part::Formula {
                rendered,
                source,
                font_size,
                width,
                height,
                ascent,
            },
        ));
        self.width += width;
        self.ascent = self.ascent.max(ascent);
        self.descent = self.descent.max(height - ascent);
    }

    pub(super) fn paint(self, top: f64) -> Option<(f64, String, Vec<CompactMathPart>)> {
        let baseline = top + self.ascent;
        let mut svg = String::new();
        let mut compact = Vec::new();
        for (x, part) in self.parts {
            match part {
                Part::Prose(spans, parts) => {
                    write!(
                        svg,
                        r#"<text x="{}" y="{}" xml:space="preserve" style="text-anchor:start!important;dominant-baseline:alphabetic!important;white-space:pre!important;stroke:none!important">{spans}</text>"#,
                        format_number(x),
                        format_number(baseline),
                    ).ok()?;
                    compact.extend(parts.into_iter().map(|mut part| {
                        part.translate([x, baseline]);
                        part
                    }));
                }
                Part::Formula {
                    rendered,
                    source,
                    font_size,
                    width,
                    height,
                    ascent,
                } => {
                    let origin = [x, baseline - ascent];
                    write_positioned_ratex_svg(
                        &mut svg, &rendered, origin[0], origin[1], width, height,
                    )?;
                    compact.push(rendered.into_compact(source, origin, font_size));
                }
            }
        }
        Some((self.width, svg, compact))
    }
}

pub(super) fn supports_source(
    lines: &[ClassifiedMathLine],
    meter: &OperationWorkMeter,
) -> Result<bool, OperationWorkError> {
    // The browser sanitizer sees the entire row. Recovery of an open element at a formula
    // boundary can change the formula's font or hide content. Admit independently balanced
    // inline fragments whose styles can be resolved without the rest of the SVG document.
    let mut checkpoint = || meter.checkpoint(OperationPhase::Layout);
    for line in lines {
        let has_formula = line
            .segments
            .iter()
            .any(|segment| matches!(segment, ClassifiedMathSegment::Formula(_)));
        for segment in &line.segments {
            let ClassifiedMathSegment::Text(text) = segment else {
                continue;
            };
            meter.charge(1 + text.len().div_ceil(64))?;
            if (has_formula && text.contains("\\n")) || !is_inline_fragment(text, &mut checkpoint)?
            {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

pub(super) fn plan_prose(
    xhtml: &str,
    request: PrepareMathLabelRequest<'_>,
    measurer: &dyn TextMeasurer,
    max_width: Option<f64>,
    meter: &OperationWorkMeter,
    planned_bytes: &mut usize,
) -> Result<Option<Vec<Line>>, OperationWorkError> {
    meter.charge(1 + xhtml.len().div_ceil(64))?;
    let mut checkpoint = || meter.checkpoint(OperationPhase::Layout);
    let mut style = TextStyle {
        font_size: effective_font_size(request.style.font_size),
        ..request.style.clone()
    };
    style.font_family = style
        .font_family
        .filter(|value| is_safe_css_font_family_value(value));
    style.font_weight = style
        .font_weight
        .filter(|value| is_supported_css_font_weight_value(value));
    style.font_style = style
        .font_style
        .filter(|value| is_supported_css_font_style_value(value));
    let color = escape_xml_attr_with_checkpoints(request.foreground.trim(), &mut checkpoint)?;
    let content = format!(r#"<span style="color:{color}">{xhtml}</span>"#);
    let Some(resolved) = CascadeIndex::resolve_label_for_layout(
        &content,
        &style,
        Default::default(),
        HtmlWhiteSpace::Normal,
        &mut checkpoint,
    )?
    else {
        return Ok(None);
    };
    let text = normalized_foreign_object_text(&resolved, &mut checkpoint)?;
    let lines = text.wrap(max_width, measurer, &style, &mut checkpoint)?;
    if matches!(lines.as_slice(), [line] if line.text.is_empty()) {
        return Ok(Some(Vec::new()));
    }
    let mut result = Vec::with_capacity(lines.len());
    for line in lines {
        meter.charge(1)?;
        if !line.width.is_finite() || line.width < 0.0 {
            return Ok(None);
        }
        let mut ascent = 0.0_f64;
        let mut descent = 0.0_f64;
        let mut spans = String::new();
        let mut compact = Vec::new();
        let mut run_x = 0.0;
        let line_height = text.line_box_height(&line, resolved.typography.line_height);
        for run in text.line_runs(&line) {
            let typography = run.typography;
            let run_bytes = run.text.len().saturating_add(typography.font_family.len());
            meter.charge(1 + run_bytes.div_ceil(64))?;
            preflight_raw_math_output(request, meter, planned_bytes.saturating_add(run_bytes))?;
            let style = typography.text_style();
            let (above, below) = svg_text_vertical_extents_px(
                measurer,
                run.text,
                &style,
                svg_title_bbox_vertical_extents_px(&style),
            );
            if !above.is_finite() || !below.is_finite() {
                return Ok(None);
            }
            ascent = ascent.max(above);
            descent = descent.max(below);
            let color = (typography.fill.as_ref() != request.foreground.trim())
                .then(|| merman_model::css_color::parse(&typography.fill))
                .flatten()
                .map(|color| {
                    let color = color.rgba;
                    super::super::PreparedMathColor::Rgba([
                        color.red.round() as u8,
                        color.green.round() as u8,
                        color.blue.round() as u8,
                        (color.alpha * 255.0).round() as u8,
                    ])
                });
            compact.push(CompactMathPart::Prose {
                position: [run_x, 0.0],
                text: run.text.to_owned(),
                size: typography.font_size,
                weight: typography
                    .font_weight
                    .as_deref()
                    .and_then(|weight| weight.parse().ok())
                    .or_else(|| (typography.font_weight.as_deref() == Some("bold")).then_some(700)),
                italic: typography.font_style.as_deref() == Some("italic"),
                fill: color,
            });
            run_x += measurer.measure(run.text, &style).width;
            let text = escape_xml_text_with_checkpoints(run.text, &mut checkpoint)?;
            let declarations = format!(
                "font-family:{}!important;font-size:{}px!important;font-weight:{}!important;font-style:{}!important;fill:{}!important",
                typography.font_family,
                typography.font_size,
                typography.font_weight.as_deref().unwrap_or("normal"),
                typography.font_style.as_deref().unwrap_or("normal"),
                typography.fill,
            );
            let declarations = escape_xml_attr_with_checkpoints(&declarations, &mut checkpoint)?;
            *planned_bytes = planned_bytes
                .saturating_add(r#"<tspan style=""></tspan>"#.len())
                .saturating_add(declarations.len())
                .saturating_add(text.len());
            preflight_raw_math_output(request, meter, *planned_bytes)?;
            let _ = write!(spans, r#"<tspan style="{declarations}">{text}</tspan>"#);
        }
        // Keep the prose line box while aligning its alphabetic baseline with the math.
        let leading = (line_height - ascent - descent).max(0.0) / 2.0;
        let parts = (!spans.is_empty())
            .then_some((0.0, Part::Prose(spans, compact)))
            .into_iter()
            .collect();
        result.push(Line {
            width: crate::text::round_to_1_64_px(line.width),
            ascent: ascent + leading,
            descent: descent + leading,
            parts,
        });
    }
    Ok(Some(result))
}

fn is_inline_fragment(
    source: &str,
    checkpoint: &mut impl FnMut() -> Result<(), OperationWorkError>,
) -> Result<bool, OperationWorkError> {
    if !source.as_bytes().windows(2).any(|pair| {
        pair[0] == b'<' && (pair[1].is_ascii_alphabetic() || matches!(pair[1], b'/' | b'!' | b'?'))
    }) {
        return Ok(true);
    }
    let mut reader = Reader::from_str(source);
    reader.config_mut().allow_dangling_amp = true;
    let mut depth = 0usize;
    loop {
        checkpoint()?;
        match reader.read_event() {
            Ok(Event::Start(tag))
                if depth + 2 < MAX_SELECTOR_ANCESTRY_DEPTH
                    && supported_inline_tag(&tag, checkpoint)? =>
            {
                depth += 1;
            }
            Ok(Event::End(_)) if depth > 0 => depth -= 1,
            Ok(Event::Text(_) | Event::GeneralRef(_)) => {}
            Ok(Event::Eof) => return Ok(depth == 0),
            // HTML expands a self-closing inline tag into a start tag. Reject it along with
            // replaced elements and other content the native text plan cannot reproduce.
            _ => return Ok(false),
        }
    }
}

fn supported_inline_tag(
    tag: &BytesStart<'_>,
    checkpoint: &mut impl FnMut() -> Result<(), OperationWorkError>,
) -> Result<bool, OperationWorkError> {
    if !matches!(tag.name().as_ref(), "span" | "b" | "strong" | "i" | "em") {
        return Ok(false);
    }
    for attribute in tag.attributes() {
        checkpoint()?;
        let Ok(attribute) = attribute else {
            return Ok(false);
        };
        if attribute.key.as_ref() != "style" {
            return Ok(false);
        }
        let Ok(css) = attribute.normalized_value(XmlVersion::Implicit1_0) else {
            return Ok(false);
        };
        let mut supported = true;
        visit_style_declaration_boundaries_with_checkpoints(&css, checkpoint, |boundary| {
            supported = parse_style_declaration(boundary.raw()).is_some_and(|declaration| {
                let value = declaration.value();
                match declaration.property() {
                    "color" => is_supported_css_color_value(value),
                    "font-size" => declaration
                        .resolve_font_size_px(CssFontSizeContext::uniform(16.0))
                        .is_some_and(|size| size > 0.0),
                    "font-family" => is_safe_css_font_family_value(value),
                    "font-style" => is_supported_css_font_style_value(value),
                    "font-weight" => is_supported_css_font_weight_value(value),
                    _ => false,
                }
            });
            Ok(supported)
        })?;
        if !supported {
            return Ok(false);
        }
    }
    Ok(true)
}
