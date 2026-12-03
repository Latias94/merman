use crate::mermaid_style::trim_css_component_source;
use crate::svg_security::{MermaidSvgUriRepresentation, admit_mermaid_svg_uri_attribute};
use crate::xml::is_xml_1_0_char;
use cssparser::{CowRcStr, Delimiter, Parser};
use std::borrow::Cow;
use std::collections::HashMap;
use std::convert::Infallible;

use super::css::{
    NativeFontSizeValue, css_value_passes_sanitizer_with_checkpoints,
    join_with_native_font_size_winner, native_font_size_declaration,
    prepare_native_font_size_value, sanitize_css_value_into_with_checkpoints,
};
use crate::svg_scan::{
    SvgTagScanner, checkpoint_loop, end_tag_name, escape_xml_attr,
    extract_quoted_attr_with_checkpoints, is_svg_attr_whitespace,
    next_svg_quoted_attr_with_checkpoints, start_tag_name,
};

#[cfg(test)]
fn sanitize_element_attributes(svg: &str) -> String {
    infallible(sanitize_element_attributes_cow_with_checkpoints(
        Cow::Borrowed(svg),
        &mut || Ok::<(), Infallible>(()),
    ))
    .into_owned()
}

fn infallible<T>(result: std::result::Result<T, Infallible>) -> T {
    match result {
        Ok(value) => value,
        Err(error) => match error {},
    }
}

pub fn sanitize_element_attributes_cow_with_checkpoints<'a, E>(
    svg: Cow<'a, str>,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
) -> std::result::Result<Cow<'a, str>, E> {
    let source = svg.as_ref();
    let mut out = None::<String>;
    let mut scanner = SvgTagScanner::new(source);
    let mut close_index = None::<CloseTagIndex>;
    let mut copied_until = 0;
    let mut tag_index = 0usize;

    while let Some(tag) = scanner.next_with_checkpoints(checkpoint)? {
        checkpoint_loop(tag_index, checkpoint)?;
        tag_index = tag_index.saturating_add(1);
        let raw_tag = tag.raw();
        if let Some(strip_name) = stripped_element_name(raw_tag, checkpoint)? {
            let output = out.get_or_insert_with(|| String::with_capacity(source.len()));
            output.push_str(&source[copied_until..tag.start()]);
            copied_until = if tag.is_self_closing() {
                scanner.cursor()
            } else {
                resolve_close_tag_end(
                    source,
                    tag.start(),
                    scanner.cursor(),
                    strip_name,
                    &mut close_index,
                    checkpoint,
                )?
                .unwrap_or(scanner.cursor())
            };
            scanner.skip_to(copied_until);
            continue;
        }

        match sanitize_tag_attributes(raw_tag, checkpoint)? {
            Cow::Borrowed(_) => {
                if let Some(output) = out.as_mut() {
                    output.push_str(&source[copied_until..scanner.cursor()]);
                    copied_until = scanner.cursor();
                }
            }
            Cow::Owned(sanitized) => {
                let output = out.get_or_insert_with(|| String::with_capacity(source.len()));
                output.push_str(&source[copied_until..tag.start()]);
                output.push_str(&sanitized);
                copied_until = scanner.cursor();
            }
        }
    }

    let Some(mut out) = out else {
        checkpoint()?;
        return Ok(svg);
    };
    out.push_str(&source[copied_until..]);
    checkpoint()?;
    Ok(Cow::Owned(out))
}

fn sanitize_tag_attributes<'a, E>(
    tag: &'a str,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
) -> std::result::Result<Cow<'a, str>, E> {
    if tag.starts_with("</")
        || tag.starts_with("<!--")
        || tag.starts_with("<!")
        || tag.starts_with("<?")
    {
        return Ok(Cow::Borrowed(tag));
    }

    let element_name = start_tag_name(tag).map(local_name).unwrap_or_default();
    let mut changed = false;
    let mut out = String::new();
    let mut copied_until = 0usize;
    let mut cursor = 0usize;
    let mut attr_index = 0usize;

    while let Some(attr) = next_svg_quoted_attr_with_checkpoints(tag, cursor, checkpoint)? {
        checkpoint_loop(attr_index, checkpoint)?;
        attr_index = attr_index.saturating_add(1);
        let name = &tag[attr.name_start..attr.name_end];
        let value = &tag[attr.value_start..attr.value_end];

        let replacement = sanitized_attr_replacement(element_name, name, value, checkpoint)?;
        if let AttrReplacement::Unchanged = replacement {
            cursor = attr.full_end;
            continue;
        }

        if !changed {
            out = String::with_capacity(tag.len());
            changed = true;
        }
        out.push_str(&tag[copied_until..attr.full_start]);
        match replacement {
            AttrReplacement::Unchanged => {}
            AttrReplacement::Drop => {
                if tag
                    .get(attr.full_end..)
                    .and_then(|tail| tail.chars().next())
                    .is_some_and(|next| !is_svg_attr_whitespace(next) && !matches!(next, '/' | '>'))
                    && !out.chars().next_back().is_some_and(is_svg_attr_whitespace)
                {
                    out.push(' ');
                }
            }
            AttrReplacement::Replace(replacement) => out.push_str(&replacement),
        }
        copied_until = attr.full_end;
        cursor = attr.full_end;
    }

    if changed {
        out.push_str(&tag[copied_until..]);
        Ok(Cow::Owned(out))
    } else {
        Ok(Cow::Borrowed(tag))
    }
}

enum AttrReplacement {
    Unchanged,
    Drop,
    Replace(String),
}

fn sanitized_attr_replacement<E>(
    element_name: &str,
    name: &str,
    value: &str,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
) -> std::result::Result<AttrReplacement, E> {
    checkpoint()?;
    if !value.chars().all(is_xml_1_0_char) {
        return Ok(
            if local_name(name).eq_ignore_ascii_case("href")
                && !is_anchor_navigation_attribute(element_name, name)
            {
                AttrReplacement::Replace(format!(" {name}=\"\""))
            } else {
                AttrReplacement::Drop
            },
        );
    }
    if is_namespace_declaration(name) {
        return Ok(AttrReplacement::Unchanged);
    }

    if is_anchor_navigation_attribute(element_name, name) {
        let Some(normalized_value) =
            admit_mermaid_svg_uri_attribute(value, MermaidSvgUriRepresentation::SerializedSvg)
        else {
            return Ok(AttrReplacement::Drop);
        };
        let normalized_value = escape_xml_attr(&normalized_value);
        if normalized_value != value {
            return Ok(AttrReplacement::Replace(format!(
                r#" {name}="{normalized_value}""#
            )));
        }
        return Ok(AttrReplacement::Unchanged);
    }

    let semantic_name = ascii_lowercase_cow(local_name(name.trim()));
    if should_drop_attribute_with_checkpoints(
        element_name,
        name,
        &semantic_name,
        value,
        MermaidSvgUriRepresentation::SerializedSvg,
        checkpoint,
    )? {
        if local_name(name) == "href" {
            return Ok(AttrReplacement::Replace(format!(" {name}=\"\"")));
        }
        return Ok(AttrReplacement::Drop);
    }

    if let Some(value) = normalize_px_attribute(&semantic_name, value) {
        return Ok(AttrReplacement::Replace(format!(r#" {name}="{value}""#)));
    }

    if name.eq_ignore_ascii_case("font-size") {
        let decoded = merman_model::text::decode_html_entities_to_unicode(value);
        match prepare_native_font_size_value(&decoded, true) {
            NativeFontSizeValue::Unchanged => {}
            NativeFontSizeValue::Invalid => return Ok(AttrReplacement::Drop),
            NativeFontSizeValue::Normalized(normalized) => {
                return Ok(AttrReplacement::Replace(format!(
                    r#" {name}="{normalized}""#
                )));
            }
        }
    }

    if local_name(name).eq_ignore_ascii_case("style") {
        let decoded = merman_model::text::decode_html_entities_to_unicode(value);
        if !decoded.chars().all(is_xml_1_0_char) {
            return Ok(AttrReplacement::Drop);
        }
        let sanitized = sanitize_style_attribute(&decoded, checkpoint)?;
        if sanitized.trim().is_empty() {
            return Ok(AttrReplacement::Drop);
        }
        if sanitized != value {
            return Ok(AttrReplacement::Replace(format!(
                r#" {name}="{sanitized}""#
            )));
        }
    }

    checkpoint()?;
    Ok(AttrReplacement::Unchanged)
}

fn should_drop_attribute_with_checkpoints<E>(
    element_name: &str,
    name: &str,
    semantic_name: &str,
    value: &str,
    representation: MermaidSvgUriRepresentation,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
) -> std::result::Result<bool, E> {
    if is_namespace_declaration(name) {
        return Ok(false);
    }

    if semantic_name == "style" {
        return Ok(false);
    }

    let value = match representation {
        MermaidSvgUriRepresentation::DomValue => Cow::Borrowed(value),
        MermaidSvgUriRepresentation::SerializedSvg => {
            merman_model::text::decode_html_entities_to_unicode(value)
        }
    };
    let value = value.as_ref();
    if !value.chars().all(is_xml_1_0_char) {
        return Ok(true);
    }
    if is_event_handler_attribute(semantic_name)
        || is_unsafe_url_attribute(element_name, semantic_name, value)
        || is_base_url_attribute(name)
    {
        return Ok(true);
    }

    if is_url_function_attribute(semantic_name) && css_value_violates_url_safety(value, checkpoint)?
    {
        return Ok(true);
    }

    if value.trim().is_empty() {
        return Ok(matches!(
            semantic_name,
            "fill"
                | "stroke"
                | "width"
                | "height"
                | "x"
                | "y"
                | "x1"
                | "x2"
                | "y1"
                | "y2"
                | "r"
                | "cx"
                | "cy"
                | "rx"
                | "ry"
                | "stroke-width"
                | "transform"
                | "d"
                | "points"
        ));
    }

    let drop = match semantic_name {
        "fill" | "stroke" => is_mermaid_missing_amount_hsl(value),
        "width" | "height" | "x" | "y" | "x1" | "x2" | "y1" | "y2" | "r" | "cx" | "cy" | "rx"
        | "ry" | "stroke-width" => is_provably_invalid_scalar(value),
        "transform" => is_invalid_svg_transform(value),
        "d" | "points" => contains_non_finite_numeric_token(value),
        _ => false,
    };
    checkpoint()?;
    Ok(drop)
}

pub fn parsed_attribute_violates_resvg_contract(
    element_name: &str,
    name: &str,
    value: &str,
) -> bool {
    if !value.chars().all(is_xml_1_0_char) {
        return true;
    }
    if is_anchor_navigation_attribute(element_name, name) {
        return admit_mermaid_svg_uri_attribute(value, MermaidSvgUriRepresentation::DomValue)
            .is_none_or(|normalized| normalized != value);
    }

    infallible(should_drop_attribute_with_checkpoints(
        element_name,
        name,
        &ascii_lowercase_cow(local_name(name.trim())),
        value,
        MermaidSvgUriRepresentation::DomValue,
        &mut || Ok::<(), Infallible>(()),
    ))
}

fn is_event_handler_attribute(name: &str) -> bool {
    name.starts_with("on") && name.as_bytes().get(2).is_some_and(u8::is_ascii_alphabetic)
}

fn is_base_url_attribute(name: &str) -> bool {
    let Some((prefix, local)) = name.trim().rsplit_once(':') else {
        return false;
    };
    !prefix.eq_ignore_ascii_case("xmlns") && local.eq_ignore_ascii_case("base")
}

fn is_unsafe_url_attribute(element_name: &str, semantic_name: &str, value: &str) -> bool {
    match semantic_name {
        // An empty href still participates in usvg's link precedence, including when it
        // replaces a blocked value. Keep the original qualified name and its position.
        "href" if value.trim().is_empty() => false,
        "href" => {
            let element_name = local_name(element_name);
            if element_name.eq_ignore_ascii_case("a") {
                admit_mermaid_svg_uri_attribute(value, MermaidSvgUriRepresentation::DomValue)
                    .is_none()
            } else if element_name.eq_ignore_ascii_case("image") {
                !is_safe_data_image_url(value)
            } else if element_name.eq_ignore_ascii_case("feimage") {
                is_unsafe_render_resource_url_value(value)
            } else {
                !is_same_document_fragment(value)
            }
        }
        "src" => !is_safe_data_image_url(value),
        "srcset" => true,
        _ => false,
    }
}

fn is_anchor_navigation_attribute(element_name: &str, name: &str) -> bool {
    local_name(element_name).eq_ignore_ascii_case("a")
        && local_name(name.trim()).eq_ignore_ascii_case("href")
}

fn is_url_function_attribute(name: &str) -> bool {
    matches!(
        name,
        "fill"
            | "stroke"
            | "filter"
            | "clip-path"
            | "mask"
            | "marker"
            | "marker-start"
            | "marker-mid"
            | "marker-end"
            | "cursor"
            | "background"
            | "background-image"
            | "color-profile"
    )
}

/// Checks a URI already decoded by an XML or CSS parser.
pub(super) fn is_unsafe_render_resource_url_value(value: &str) -> bool {
    !is_same_document_fragment(value) && !is_safe_data_image_url(value)
}

fn is_same_document_fragment(value: &str) -> bool {
    value
        .trim()
        .strip_prefix('#')
        .is_some_and(|fragment| !fragment.is_empty() && fragment.chars().all(is_xml_1_0_char))
}

fn css_value_violates_url_safety<E>(
    value: &str,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
) -> std::result::Result<bool, E> {
    checkpoint()?;
    Ok(!css_value_passes_sanitizer_with_checkpoints(
        value, checkpoint,
    )?)
}

/// Validates an inline raster URL after XML and CSS reference decoding.
pub fn is_safe_data_image_url(value: &str) -> bool {
    super::raster_url::inline_raster_url(value).is_some_and(|url| {
        url.decode(|_| Ok::<(), std::convert::Infallible>(()))
            .is_ok()
    })
}

fn normalize_px_attribute<'a>(semantic_name: &str, value: &'a str) -> Option<&'a str> {
    let guarded = matches!(
        semantic_name,
        "width"
            | "height"
            | "x"
            | "y"
            | "x1"
            | "x2"
            | "y1"
            | "y2"
            | "r"
            | "cx"
            | "cy"
            | "rx"
            | "ry"
            | "stroke-width"
    );
    if !guarded {
        return None;
    }

    let trimmed = value.trim();
    let number = trimmed.strip_suffix("px")?.trim();
    if number.parse::<f64>().is_ok_and(f64::is_finite) {
        Some(number)
    } else {
        None
    }
}

fn stripped_element_name<'a, E>(
    tag: &'a str,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
) -> std::result::Result<Option<&'a str>, E> {
    let Some(name) = start_tag_name(tag) else {
        return Ok(None);
    };
    if matches_active_svg_element(name) {
        return Ok(Some(name));
    }
    if name.eq_ignore_ascii_case("rect") && is_bad_rect_dimensions(tag, checkpoint)? {
        return Ok(Some(name));
    }
    Ok(None)
}

pub fn matches_active_svg_element(name: &str) -> bool {
    let local = local_name(name);
    [
        "animate",
        "animatecolor",
        "animatemotion",
        "animatetransform",
        "applet",
        "audio",
        "canvas",
        "discard",
        "embed",
        "foreignobject",
        "form",
        "iframe",
        "link",
        "mpath",
        "object",
        "script",
        "set",
        "video",
    ]
    .iter()
    .any(|candidate| local.eq_ignore_ascii_case(candidate))
}

fn is_tracked_strip_tag_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("rect") || matches_active_svg_element(name)
}

fn ascii_lowercase_cow(name: &str) -> Cow<'_, str> {
    if name.bytes().any(|byte| byte.is_ascii_uppercase()) {
        Cow::Owned(name.to_ascii_lowercase())
    } else {
        Cow::Borrowed(name)
    }
}

fn local_name(name: &str) -> &str {
    name.rsplit_once(':')
        .map_or(name, |(_, local_name)| local_name)
}

fn is_namespace_declaration(name: &str) -> bool {
    let name = name.trim();
    name == "xmlns" || name.starts_with("xmlns:")
}

enum CloseTagScan {
    Found(usize),
    Missing { saw_tracked_close: bool },
}

struct CloseTagIndex {
    matched_close_end: HashMap<usize, usize>,
}

impl CloseTagIndex {
    fn empty() -> Self {
        Self {
            matched_close_end: HashMap::new(),
        }
    }

    fn build<E>(
        svg: &str,
        from: usize,
        checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
    ) -> std::result::Result<Self, E> {
        let mut open_stacks: HashMap<Cow<'_, str>, Vec<usize>> = HashMap::new();
        let mut matched_close_end = HashMap::new();
        let mut scanner = SvgTagScanner::new(svg);
        scanner.skip_to(from);
        let mut tag_index = 0usize;

        while let Some(tag) = scanner.next_with_checkpoints(checkpoint)? {
            checkpoint_loop(tag_index, checkpoint)?;
            tag_index = tag_index.saturating_add(1);
            let raw = tag.raw();
            if let Some(close_name) = end_tag_name(raw) {
                if is_tracked_strip_tag_name(close_name) {
                    let key = ascii_lowercase_cow(close_name);
                    if let Some(open_end) = open_stacks.get_mut(&key).and_then(Vec::pop) {
                        matched_close_end.insert(open_end, scanner.cursor());
                    }
                }
            } else if !tag.is_self_closing()
                && let Some(open_name) = start_tag_name(raw)
                && is_tracked_strip_tag_name(open_name)
            {
                let key = ascii_lowercase_cow(open_name);
                open_stacks.entry(key).or_default().push(scanner.cursor());
            }
        }
        checkpoint()?;
        Ok(Self { matched_close_end })
    }

    fn close_end_after(&self, open_tag_end: usize) -> Option<usize> {
        self.matched_close_end.get(&open_tag_end).copied()
    }
}

fn resolve_close_tag_end<E>(
    source: &str,
    open_tag_start: usize,
    open_tag_end: usize,
    name: &str,
    close_index: &mut Option<CloseTagIndex>,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
) -> std::result::Result<Option<usize>, E> {
    if let Some(index) = close_index.as_ref() {
        return Ok(index.close_end_after(open_tag_end));
    }

    match find_close_tag_end(source, open_tag_end, name, checkpoint)? {
        CloseTagScan::Found(end) => Ok(Some(end)),
        CloseTagScan::Missing {
            saw_tracked_close: false,
        } => {
            *close_index = Some(CloseTagIndex::empty());
            Ok(None)
        }
        CloseTagScan::Missing {
            saw_tracked_close: true,
        } => {
            let index = CloseTagIndex::build(source, open_tag_start, checkpoint)?;
            let matched = index.close_end_after(open_tag_end);
            debug_assert!(matched.is_none());
            *close_index = Some(index);
            Ok(matched)
        }
    }
}

fn find_close_tag_end<E>(
    svg: &str,
    from: usize,
    name: &str,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
) -> std::result::Result<CloseTagScan, E> {
    let mut scanner = SvgTagScanner::new(svg);
    scanner.skip_to(from);
    let mut depth = 1usize;
    let mut saw_tracked_close = false;
    let mut tag_index = 0usize;
    while let Some(tag) = scanner.next_with_checkpoints(checkpoint)? {
        checkpoint_loop(tag_index, checkpoint)?;
        tag_index = tag_index.saturating_add(1);
        let raw = tag.raw();
        if let Some(close_name) = end_tag_name(raw) {
            if close_name.eq_ignore_ascii_case(name) {
                depth -= 1;
                if depth == 0 {
                    return Ok(CloseTagScan::Found(scanner.cursor()));
                }
            }
            if is_tracked_strip_tag_name(close_name) {
                saw_tracked_close = true;
            }
        } else if !tag.is_self_closing()
            && start_tag_name(raw).is_some_and(|open_name| open_name.eq_ignore_ascii_case(name))
        {
            depth = depth.saturating_add(1);
        }
    }
    checkpoint()?;
    Ok(CloseTagScan::Missing { saw_tracked_close })
}

fn is_missing_or_invalid_rect_dimension(value: Option<&str>) -> bool {
    let Some(value) = value.map(str::trim) else {
        return true;
    };
    if value.is_empty() {
        return true;
    }
    if let Ok(n) = value.parse::<f64>() {
        return !n.is_finite() || n <= 0.0;
    }
    false
}

fn is_bad_rect_dimensions<E>(
    tag: &str,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
) -> std::result::Result<bool, E> {
    let width = extract_quoted_attr_with_checkpoints(tag, "width", checkpoint)?;
    if is_missing_or_invalid_rect_dimension(width) {
        return Ok(true);
    }
    let height = extract_quoted_attr_with_checkpoints(tag, "height", checkpoint)?;
    Ok(is_missing_or_invalid_rect_dimension(height))
}

fn sanitize_style_attribute<E>(
    value: &str,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
) -> std::result::Result<String, E> {
    let declarations = parse_css_declarations(value, checkpoint)?;
    let mut serialized = String::new();
    let mut output_ranges = Vec::with_capacity(declarations.len());

    for (index, (property, value)) in declarations.into_iter().enumerate() {
        checkpoint_loop(index, checkpoint)?;
        let start = serialized.len();
        cssparser::serialize_identifier(&property, &mut serialized)
            .expect("writing a CSS identifier to String cannot fail");
        serialized.push(':');
        let value_start = serialized.len();
        let valid = sanitize_css_value_into_with_checkpoints(value, &mut serialized, checkpoint)?;
        let normalized_property = ascii_lowercase_cow(&property);
        let normalized_value = &serialized[value_start..];
        if !valid
            || normalized_value.is_empty()
            || is_invalid_style_property_value(&normalized_property, normalized_value)
            || normalized_property.starts_with("animation")
        {
            serialized.truncate(start);
            continue;
        }

        if normalized_property == "font-size" {
            match prepare_native_font_size_value(normalized_value, false) {
                NativeFontSizeValue::Unchanged => {}
                NativeFontSizeValue::Invalid => {
                    serialized.truncate(start);
                    continue;
                }
                NativeFontSizeValue::Normalized(normalized) => {
                    serialized.truncate(value_start);
                    serialized.push_str(&normalized);
                }
            }
        }

        let priority =
            native_font_size_declaration(&normalized_property, &serialized[value_start..]);
        output_ranges.push((start..serialized.len(), priority));
    }

    checkpoint()?;
    Ok(escape_xml_attr(&join_with_native_font_size_winner(
        output_ranges
            .iter()
            .map(|(range, priority)| (&serialized[range.clone()], *priority)),
        ";",
    )))
}

fn parse_css_declarations<'a, E>(
    value: &'a str,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
) -> std::result::Result<Vec<(CowRcStr<'a>, &'a str)>, E> {
    checkpoint()?;
    let mut parser = Parser::new(value);
    let mut declarations = Vec::new();

    while !parser.is_exhausted() {
        checkpoint()?;
        let declaration = parser.parse_until_after(Delimiter::Semicolon, |declaration| {
            let property = declaration.expect_ident_cloned()?;
            if !property.chars().all(is_xml_1_0_char) {
                return Err(cssparser::ParseError::unexpected_token());
            }
            declaration.expect_colon()?;
            let value_start = declaration.position();
            // `expect_no_error_token` recursively descends into every block. The bounded
            // sanitizer below validates the raw value after this iterative boundary scan.
            while declaration.next_including_whitespace().is_ok() {}
            let value = trim_css_component_source(declaration.slice_from(value_start));
            Ok::<_, cssparser::ParseError<()>>((property, value))
        });
        checkpoint()?;
        if let Ok(declaration) = declaration {
            declarations.push(declaration);
        }
    }
    Ok(declarations)
}

fn is_invalid_style_property_value(property: &str, value: &str) -> bool {
    match property {
        "-moz-binding" => true,
        // CSS marker declarations cannot be included in the static marker fanout preflight.
        "marker" | "marker-start" | "marker-mid" | "marker-end" => true,
        "fill" | "stroke" | "color" | "flood-color" | "lighting-color" | "stop-color" => {
            is_mermaid_missing_amount_hsl(value)
        }
        "stroke-width" | "stroke-dashoffset" | "fill-opacity" | "stroke-opacity" | "opacity"
        | "x" | "y" | "width" | "height" | "rx" | "ry" => is_provably_invalid_scalar(value),
        "transform" => is_invalid_svg_transform(value),
        "d" => contains_non_finite_numeric_token(value),
        _ => false,
    }
}

fn is_provably_invalid_scalar(value: &str) -> bool {
    let value = value.trim();
    if value.eq_ignore_ascii_case("undefined") {
        return true;
    }

    let number = ["rem", "px", "%", "em", "ex", "in", "cm", "mm", "pt", "pc"]
        .into_iter()
        .find_map(|unit| value.strip_suffix(unit))
        .unwrap_or(value)
        .trim();
    number
        .parse::<f64>()
        .is_ok_and(|number| !number.is_finite())
}

fn is_invalid_svg_transform(value: &str) -> bool {
    let mut remaining = value.trim();
    if remaining.eq_ignore_ascii_case("none") {
        return false;
    }

    while !remaining.is_empty() {
        remaining = remaining.trim_start_matches(|ch: char| ch.is_whitespace() || ch == ',');
        if remaining.is_empty() {
            break;
        }
        let name_end = remaining
            .find(|ch: char| !ch.is_ascii_alphabetic())
            .unwrap_or(remaining.len());
        let name = &remaining[..name_end];
        let Some(expected) = transform_argument_counts(name) else {
            return false;
        };
        remaining = &remaining[name_end..];
        let Some(after_open) = remaining.strip_prefix('(') else {
            return true;
        };
        let Some(close) = after_open.find(')') else {
            return true;
        };
        let arguments_text = &after_open[..close];
        let arguments = arguments_text
            .split(|ch: char| ch.is_whitespace() || ch == ',')
            .filter(|argument| !argument.is_empty())
            .collect::<Vec<_>>();
        if !expected.contains(&arguments.len())
            || arguments.iter().any(|argument| {
                argument
                    .parse::<f64>()
                    .map_or(true, |number| !number.is_finite())
            })
        {
            return true;
        }
        remaining = &after_open[close + 1..];
    }
    false
}

fn transform_argument_counts(name: &str) -> Option<&'static [usize]> {
    match name {
        "matrix" => Some(&[6]),
        "translate" | "scale" => Some(&[1, 2]),
        "rotate" => Some(&[1, 3]),
        "skewX" | "skewY" => Some(&[1]),
        _ => None,
    }
}

fn contains_non_finite_numeric_token(value: &str) -> bool {
    ["NaN", "Infinity", "-Infinity", "+Infinity"]
        .into_iter()
        .any(|token| contains_delimited_numeric_token(value, token))
}

fn contains_delimited_numeric_token(value: &str, token: &str) -> bool {
    value.match_indices(token).any(|(start, _)| {
        let before = value[..start].chars().next_back();
        let after = value[start + token.len()..].chars().next();
        is_numeric_token_boundary(before) && is_numeric_token_boundary(after)
    })
}

fn is_numeric_token_boundary(ch: Option<char>) -> bool {
    ch.is_none_or(|ch| {
        ch.is_whitespace()
            || matches!(ch, ',' | '(' | ')')
            || matches!(
                ch,
                'M' | 'm'
                    | 'Z'
                    | 'z'
                    | 'L'
                    | 'l'
                    | 'H'
                    | 'h'
                    | 'V'
                    | 'v'
                    | 'C'
                    | 'c'
                    | 'S'
                    | 's'
                    | 'Q'
                    | 'q'
                    | 'T'
                    | 't'
                    | 'A'
                    | 'a'
            )
    })
}

pub fn is_mermaid_missing_amount_hsl(value: &str) -> bool {
    let Some(body) = value
        .trim()
        .strip_prefix("hsl(")
        .and_then(|value| value.strip_suffix(')'))
    else {
        return false;
    };
    let mut channels = body.split(',');
    let (Some(hue), Some(saturation), Some(lightness), None) = (
        channels.next(),
        channels.next(),
        channels.next(),
        channels.next(),
    ) else {
        return false;
    };

    is_finite_css_number(hue) && is_finite_css_percentage(saturation) && lightness.trim() == "NaN%"
}

fn is_finite_css_number(value: &str) -> bool {
    value.trim().parse::<f64>().is_ok_and(f64::is_finite)
}

fn is_finite_css_percentage(value: &str) -> bool {
    value
        .trim()
        .strip_suffix('%')
        .is_some_and(is_finite_css_number)
}

#[cfg(test)]
mod tests {
    use super::{
        parse_css_declarations, parsed_attribute_violates_resvg_contract,
        sanitize_element_attributes, sanitize_element_attributes_cow_with_checkpoints,
    };
    use std::borrow::Cow;
    use std::convert::Infallible;

    fn sanitize_counting_checkpoints(svg: &str) -> (String, usize) {
        let mut checkpoints = 0usize;
        let out = sanitize_element_attributes_cow_with_checkpoints(Cow::Borrowed(svg), &mut || {
            checkpoints += 1;
            Ok::<(), Infallible>(())
        })
        .unwrap()
        .into_owned();
        (out, checkpoints)
    }

    #[test]
    fn resvg_checks_css_references_after_exactly_one_xml_decode() {
        let source =
            r##"<svg><path fill='url("#paint")'/><path fill='url("&amp;#35;paint")'/></svg>"##;
        let output = sanitize_element_attributes(source);
        let xml = roxmltree::Document::parse(&output).unwrap();
        let mut paths = xml.descendants().filter(|node| node.has_tag_name("path"));
        assert_eq!(
            paths.next().unwrap().attribute("fill"),
            Some("url(\"#paint\")")
        );
        assert!(paths.next().unwrap().attribute("fill").is_none());
        assert!(parsed_attribute_violates_resvg_contract(
            "path",
            "fill",
            "url(\"&#35;paint\")"
        ));
        assert!(!parsed_attribute_violates_resvg_contract(
            "path",
            "prefix:FiLL",
            "var(--paint, url(#paint))"
        ));
    }

    #[test]
    fn zero_font_size_attributes_and_inline_priority_keep_their_own_syntax() {
        let output = sanitize_element_attributes(
            r#"<svg><text font-size="0r&#101;m" style="font-size:0cap !important">Hidden</text><text font-size="0rem !important">Visible</text><text font-size="0rem;">Visible</text></svg>"#,
        );
        let document = roxmltree::Document::parse(&output).unwrap();
        let nodes = document
            .descendants()
            .filter(|node| node.has_tag_name("text"))
            .collect::<Vec<_>>();
        assert_eq!(nodes[0].attribute("font-size"), Some("0px"));
        assert_eq!(nodes[0].attribute("style"), Some("font-size:0px!important"));
        assert_eq!(nodes[1].attribute("font-size"), Some("0rem !important"));
        assert_eq!(nodes[2].attribute("font-size"), Some("0rem;"));
    }

    #[test]
    fn sanitize_style_attribute_drops_invalid_bare_declarations() {
        let svg = r#"<svg><path style="undefined; stroke: #333; undefined"/></svg>"#;
        let out = sanitize_element_attributes(svg);

        assert!(!out.contains("undefined"), "got: {out}");
        assert!(out.contains(r#"style="stroke:#333""#), "got: {out}");
    }

    #[test]
    fn sanitize_style_attribute_preserves_order_around_the_font_size_winner() {
        let source = r#"<svg><text style="FONT-SIZE:10px!important;fill:red;font-size:20px;transform:rotate(45deg);f\6f nt-size:30px!important;stroke:#333">A</text></svg>"#;
        assert_eq!(
            sanitize_element_attributes(source),
            r#"<svg><text style="fill:red;transform:rotate(45);font-size:30px!important;stroke:#333">A</text></svg>"#,
        );
    }

    #[test]
    fn sanitize_style_attribute_serializes_decoded_css_identifiers() {
        let svg = r#"<svg><path style="--Brand\:accent:red;--space\20 :blue;--tone\&amp;:green;f\69ll:white;--letter\ffff:orange;stroke:#333"/></svg>"#;
        let out = sanitize_element_attributes(svg);
        assert_eq!(
            out,
            r#"<svg><path style="--Brand\:accent:red;--space\ :blue;--tone\&amp;:green;fill:white;stroke:#333"/></svg>"#,
        );
        assert_eq!(sanitize_element_attributes(&out), out);

        let document = roxmltree::Document::parse(&out).unwrap();
        let style = document
            .root_element()
            .first_element_child()
            .unwrap()
            .attribute("style")
            .unwrap();
        let decoded = parse_css_declarations(style, &mut || Ok::<_, Infallible>(())).unwrap();
        assert_eq!(
            decoded
                .iter()
                .map(|(name, value)| (name.as_ref(), *value))
                .collect::<Vec<_>>(),
            [
                ("--Brand:accent", "red"),
                ("--space ", "blue"),
                ("--tone&", "green"),
                ("fill", "white"),
                ("stroke", "#333")
            ],
        );
    }

    #[test]
    fn sanitize_attributes_apply_resource_checks_and_keep_marker_preflight_contract() {
        let svg = r##"<svg><path marker="url(#arrow)" marker-end="url(#arrow)" color-profile="url(#profile)" style="marker:url(#arrow);m\61 rker-mid:url(#arrow);fill:red"/><path marker="url(#arrow" color-profile="url(&quot;#profile&quot;"/></svg>"##;
        let out = sanitize_element_attributes(svg);
        assert_eq!(
            out,
            r##"<svg><path marker="url(#arrow)" marker-end="url(#arrow)" color-profile="url(#profile)" style="fill:red"/><path/></svg>"##,
        );

        for (name, value) in [
            ("marker", "url(#arrow)"),
            ("color-profile", "url(#profile)"),
        ] {
            assert!(!parsed_attribute_violates_resvg_contract(
                "path", name, value
            ));
            assert!(parsed_attribute_violates_resvg_contract(
                "path",
                name,
                value.strip_suffix(')').unwrap()
            ));
        }
    }

    #[test]
    fn sanitize_element_attributes_drops_rects_without_positive_dimensions() {
        let svg = r#"<svg><rect/><rect width="0" height="10"/><rect width="12" height="8"/><g><rect width="NaN" height="10"><title>bad</title></rect></g></svg>"#;
        let out = sanitize_element_attributes(svg);

        assert!(!out.contains("<rect/>"), "got: {out}");
        assert!(!out.contains(r#"width="0""#), "got: {out}");
        assert!(!out.contains("NaN"), "got: {out}");
        assert!(!out.contains("<title>bad</title>"), "got: {out}");
        assert!(
            out.contains(r#"<rect width="12" height="8"/>"#),
            "got: {out}"
        );
    }

    #[test]
    fn sanitize_element_attributes_scans_double_quoted_attrs_without_regex() {
        let svg = r#"<svg><path data-keep = "ok" x = "10px" stroke="" style="transform: rotate(45deg); animation: dash 1s; stroke: #333;"/></svg>"#;
        let out = sanitize_element_attributes(svg);

        assert!(out.contains(r#"data-keep = "ok""#), "got: {out}");
        assert!(out.contains(r#" x="10""#), "got: {out}");
        assert!(!out.contains(r#"stroke="""#), "got: {out}");
        assert!(
            out.contains(r#"style="transform:rotate(45);stroke:#333""#),
            "got: {out}"
        );
        assert!(!out.contains("animation"), "got: {out}");
    }

    #[test]
    fn sanitize_element_attributes_scans_single_quoted_attrs() {
        let svg = r#"<svg><path x = '10px' style='animation: dash 1s; stroke: #333;'/></svg>"#;
        let out = sanitize_element_attributes(svg);

        assert!(out.contains(r#" x="10""#), "got: {out}");
        assert!(out.contains(r#"style="stroke:#333""#), "got: {out}");
        assert!(!out.contains("animation"), "got: {out}");
    }

    #[test]
    fn sanitize_element_attributes_uses_scanned_attrs_for_bad_rect_detection() {
        let svg = r#"<svg><rect WIDTH = "12" HEIGHT = "8"/><rect width = "NaN" height = "8"><title>bad</title></rect></svg>"#;
        let out = sanitize_element_attributes(svg);

        assert!(
            out.contains(r#"<rect WIDTH = "12" HEIGHT = "8"/>"#),
            "got: {out}"
        );
        assert!(!out.contains("NaN"), "got: {out}");
        assert!(!out.contains("<title>bad</title>"), "got: {out}");
    }

    #[test]
    fn sanitize_element_attributes_strips_active_svg_elements() {
        let svg = r##"<svg><script>alert(1)</script><svg:script>alert(2)</svg:script><SCRIPT/><iframe src="https://example.com"></iframe><object data="x"></object><animate attributeName="x"/><animateMotion><mpath href="#route"/></animateMotion><animateTransform/><animateColor/><set attributeName="fill" to="red"/><discard/><rect width="12" height="8"/></svg>"##;
        let out = sanitize_element_attributes(svg);
        let lower = out.to_ascii_lowercase();

        for element in [
            "script",
            "svg:script",
            "iframe",
            "object",
            "animate",
            "animatemotion",
            "animatetransform",
            "animatecolor",
            "mpath",
            "set",
            "discard",
        ] {
            assert!(!lower.contains(&format!("<{element}")), "got: {out}");
        }
        assert!(
            out.contains(r#"<rect width="12" height="8"/>"#),
            "got: {out}"
        );
    }

    #[test]
    fn sanitize_element_attributes_strips_event_and_unsafe_url_attrs() {
        let svg = r##"<svg><a href="#local"><use href="#shape" xlink:href="#shape"/></a><a href="javascript&colon;alert(1)" onclick="alert(1)" svg:onload="alert(1)"><text>bad</text></a><image href="data:image/png;base64,AAAA"/><image href="data:text/html;base64,AAAA"/><image href="file:///etc/passwd"/><a href="java&#x3a;script:alert(1)"/></svg>"##;
        let out = sanitize_element_attributes(svg);
        let lower = out.to_ascii_lowercase();

        assert!(out.contains(r##"href="#local""##), "got: {out}");
        assert!(out.contains(r##"href="#shape""##), "got: {out}");
        assert!(out.contains(r##"xlink:href="#shape""##), "got: {out}");
        assert!(
            out.contains(r#"href="data:image/png;base64,AAAA""#),
            "got: {out}"
        );
        assert!(!lower.contains("onclick"), "got: {out}");
        assert!(!lower.contains("svg:onload"), "got: {out}");
        assert!(!lower.contains("javascript"), "got: {out}");
        assert!(!lower.contains("data:text/html"), "got: {out}");
        assert!(!lower.contains("file:///"), "got: {out}");
    }

    #[test]
    fn sanitize_element_attributes_decodes_exactly_one_svg_serialization_layer() {
        let svg = r##"<svg>
<a href="jav&#x61;script:alert(1)"><text>decoded by the SVG parser</text></a>
<a href="jav&amp;#x61;script:alert(2)"><text>literal DOM entity spelling</text></a>
<a href=""><text>empty href</text></a>
</svg>"##;

        let out = sanitize_element_attributes(svg);

        assert!(!out.contains(r#"href="jav&#x61;script:alert(1)""#), "{out}");
        assert!(
            out.contains(r#"href="jav&amp;#x61;script:alert(2)""#),
            "{out}"
        );
        assert!(out.contains(r#"href="""#), "{out}");
    }

    #[test]
    fn sanitize_element_attributes_normalizes_anchor_dom_values_like_dompurify() {
        let svg = format!(
            r##"<svg>
<a href="  https://example.test/ticket  "><text>trimmed</text></a>
<a href="   "><text>empty</text></a>
<a href="{}javascript:alert(1)"><text>bom</text></a>
</svg>"##,
            '\u{FEFF}'
        );

        let out = sanitize_element_attributes(&svg);

        assert!(
            out.contains(r#"href="https://example.test/ticket""#),
            "{out}"
        );
        assert!(out.contains(r#"href="""#), "{out}");
        assert!(!out.contains("javascript:alert(1)"), "{out}");
    }

    #[test]
    fn parsed_resvg_contract_does_not_decode_navigation_entities_twice() {
        assert!(!parsed_attribute_violates_resvg_contract(
            "a",
            "href",
            "javascript&colon;ticket"
        ));
        assert!(parsed_attribute_violates_resvg_contract(
            "a",
            "href",
            "javascript:ticket"
        ));
        assert!(parsed_attribute_violates_resvg_contract(
            "a",
            "href",
            " https://example.test "
        ));
    }

    #[test]
    fn sanitize_element_attributes_applies_contract_to_usvg_namespace_aliases() {
        let svg = r##"<svg xmlns:s="http://www.w3.org/2000/svg" xmlns:q="http://www.w3.org/1999/xlink" xmlns:style="urn:example:ignored">
<path
    s:style="animation:spin 1s;stroke:#333"
    q:fill="url(file:///tmp/paint.svg#paint)"
    xml:width="NaN"
    s:transform="rotate(NaN)"
    q:d="M 0 NaN"
    xml:x="10px"
/>
</svg>"##;

        let out = sanitize_element_attributes(svg);

        assert!(
            out.contains(r#"xmlns:s="http://www.w3.org/2000/svg""#),
            "{out}"
        );
        assert!(
            out.contains(r#"xmlns:q="http://www.w3.org/1999/xlink""#),
            "{out}"
        );
        assert!(
            out.contains(r#"xmlns:style="urn:example:ignored""#),
            "{out}"
        );
        assert!(out.contains(r#"s:style="stroke:#333""#), "{out}");
        assert!(out.contains(r#"xml:x="10""#), "{out}");
        for unsafe_value in [
            "animation",
            "file:///",
            "q:fill",
            "xml:width",
            "s:transform",
            "q:d",
            "NaN",
        ] {
            assert!(
                !out.contains(unsafe_value),
                "{unsafe_value:?} survived: {out}"
            );
        }
    }

    #[test]
    fn sanitize_element_attributes_requires_decodable_data_image_payloads() {
        let svg = r#"<svg>
<image href="data:image/png;base64,AAAA"/>
<image href="data:image/png,%89PNG%0D%0A"/>
<image href="data:image/png;base64,AA*A"/>
<image href="data:image/png;base64,A==="/>
<image href="data:image/png,%"/>
<image href="data:image/png,%GG"/>
<image href="data:image/png;base64,AA%GG"/>
</svg>"#;

        let out = sanitize_element_attributes(svg);

        assert!(
            out.contains(r#"href="data:image/png;base64,AAAA""#),
            "{out}"
        );
        assert!(
            out.contains(r#"href="data:image/png,%89PNG%0D%0A""#),
            "{out}"
        );
        for malformed in [
            "base64,AA*A",
            "base64,A===",
            r#"href="data:image/png,%""#,
            "data:image/png,%GG",
            "base64,AA%GG",
        ] {
            assert!(!out.contains(malformed), "{malformed:?} survived: {out}");
        }
    }

    #[test]
    fn sanitize_element_attributes_closes_non_navigation_render_resources() {
        let svg = r##"<svg xmlns:q="http://www.w3.org/1999/xlink" xmlns:b="http://www.w3.org/XML/1998/namespace" xml:base="/tmp/">
<a href="https://example.com/docs" q:href="../guide" data-bad="data:image/png;base64,CCCC"><text>links</text></a>
<a href="data:image/png;base64,BBBB"><text>data link</text></a>
<g b:base="../nested/"><image href="#nested-image"/></g>
<image href="/tmp/absolute.png"/>
<image href="../relative.png"/>
<image href="./sibling.png"/>
<image href="bare.png"/>
<image href="//example.com/protocol-relative.png"/>
<image href="\\server\share\image.png"/>
<image href="C:\private\image.png"/>
<image href="https://example.com/remote.png"/>
<image href="data:image/png;base64,AAAA"/>
<image href="data:image/png"/>
<image href="d a t a:image/png;base64,EEEE"/>
<image href="data:image /png;base64,FFFF"/>
<image href="data:image/svg+xml;base64,PHN2Zy8+"/>
<image href="#embedded-image"/>
<feImage href="#embedded-filter-source"/>
<feImage href="data:image/png;base64,GGGG"/>
<feImage q:href="../filter.png"/>
<use href="#shape" q:href="#shape"/>
<use href="data:image/png;base64,DDDD"/>
<use href="https://example.com/sprite.svg#shape"/>
<textPath href="#path">safe</textPath>
<textPath href="../text.svg#path">unsafe</textPath>
</svg>"##;

        let out = sanitize_element_attributes(svg);

        assert!(out.contains(r#"href="https://example.com/docs""#), "{out}");
        assert!(out.contains(r#"q:href="../guide""#), "{out}");
        assert!(
            out.contains(r#"href="data:image/png;base64,AAAA""#),
            "{out}"
        );
        assert!(out.contains(r##"href="#embedded-filter-source""##), "{out}");
        assert!(
            out.contains(r#"href="data:image/png;base64,GGGG""#),
            "{out}"
        );
        assert!(out.contains(r##"href="#shape""##), "{out}");
        assert!(out.contains(r##"q:href="#shape""##), "{out}");
        assert!(out.contains(r##"href="#path""##), "{out}");

        for external in [
            "/tmp/",
            "absolute.png",
            "relative.png",
            "sibling.png",
            "bare.png",
            "protocol-relative.png",
            r"\\server\share",
            r"C:\private",
            "remote.png",
            r#"href="data:image/png""#,
            "d a t a:",
            "image /png",
            "image/svg+xml",
            "embedded-image",
            "base64,DDDD",
            "filter.png",
            "sprite.svg",
            "text.svg",
            "xml:base",
            "b:base",
        ] {
            assert!(!out.contains(external), "{external:?} survived: {out}");
        }
        assert!(
            out.contains(r#"data-bad="data:image/png;base64,CCCC""#),
            "{out}"
        );
        assert!(!out.contains("data:image/png;base64,BBBB"), "{out}");
        assert_eq!(sanitize_element_attributes(&out), out);
    }

    #[test]
    fn sanitize_element_attributes_preserves_dompurify_safe_anchor_schemes() {
        let svg = r##"<svg>
<a href="ftp://example.com/file"><text>ftp</text></a>
<a href="ftps://example.com/file"><text>ftps</text></a>
<a href="tel:+123"><text>tel</text></a>
<a href="callto:+123"><text>call</text></a>
<a href="sms:+123"><text>sms</text></a>
<a href="cid:part@example.com"><text>cid</text></a>
<a href="xmpp:user@example.com"><text>xmpp</text></a>
<a href="matrix:r/room:example.com"><text>matrix</text></a>
<a href="javascript:alert(1)"><text>script</text></a>
</svg>"##;

        let out = sanitize_element_attributes(svg);

        for href in [
            "ftp://example.com/file",
            "ftps://example.com/file",
            "tel:+123",
            "callto:+123",
            "sms:+123",
            "cid:part@example.com",
            "xmpp:user@example.com",
            "matrix:r/room:example.com",
        ] {
            assert!(out.contains(&format!(r#"href="{href}""#)), "{href}: {out}");
        }
        assert!(!out.contains("javascript:alert(1)"), "{out}");
    }

    #[test]
    fn sanitize_element_attributes_drops_external_css_resource_urls() {
        let svg = r##"<svg><path
            fill="url(#paint)"
            cursor="url(../cursor.svg)"
            background="url(https://example.com/background.png)"
            style="clip-path:url(#clip);background-image:url(/tmp/background.png);--inline:url(data:image/webp;base64,AAAA);--missing-comma:url(data:image/png);--spaced:url(&quot;d a t a:image/png;base64,BBBB&quot;);stroke:#333"
        /></svg>"##;

        let out = sanitize_element_attributes(svg);

        assert!(out.contains(r##"fill="url(#paint)""##), "{out}");
        assert!(out.contains("clip-path:url(#clip)"), "{out}");
        assert!(
            out.contains("--inline:url(data:image/webp;base64,AAAA)"),
            "{out}"
        );
        assert!(out.contains("stroke:#333"), "{out}");
        assert!(!out.contains("cursor="), "{out}");
        assert!(!out.contains("background="), "{out}");
        assert!(!out.contains("background-image"), "{out}");
        assert!(!out.contains("missing-comma"), "{out}");
        assert!(!out.contains("--spaced"), "{out}");
        assert!(!out.contains("/tmp/"), "{out}");
        assert!(!out.contains("https://"), "{out}");
    }

    #[test]
    fn sanitize_element_attributes_preserves_safe_fragment_ids_with_invalid_token_prefixes() {
        let svg = r##"<svg><defs><linearGradient id="undefined"/><linearGradient id="nan"/><linearGradient id="undefined-gradient"/><linearGradient id="nan-stroke"/></defs><circle fill="url(#undefined)" stroke="url(#nan)"/><circle fill="url(#undefined-gradient)" stroke="url(#nan-stroke)"/></svg>"##;

        let out = sanitize_element_attributes(svg);

        assert!(out.contains(r##"fill="url(#undefined)""##), "{out}");
        assert!(out.contains(r##"stroke="url(#nan)""##), "{out}");
        assert!(
            out.contains(r##"fill="url(#undefined-gradient)""##),
            "{out}"
        );
        assert!(out.contains(r##"stroke="url(#nan-stroke)""##), "{out}");
    }

    #[test]
    fn sanitize_style_preserves_custom_property_identifier_values() {
        let svg =
            r#"<svg><path style="--state: undefined; --number-kind: NaN; stroke: #333"/></svg>"#;

        let out = sanitize_element_attributes(svg);

        assert!(out.contains("--state:undefined"), "{out}");
        assert!(out.contains("--number-kind:NaN"), "{out}");
        assert!(out.contains("stroke:#333"), "{out}");
    }

    #[test]
    fn sanitize_style_keeps_xml_entities_and_nested_semicolons_inside_values() {
        let svg = r#"<svg><text style="font-family:&quot;a;b&quot;,sans-serif;--data:url(data:image/png;base64,AAAA);stroke:#333"/></svg>"#;

        let out = sanitize_element_attributes(svg);
        roxmltree::Document::parse(&out).expect("sanitized style must remain valid XML");

        assert!(
            out.contains("font-family:&quot;a;b&quot;,sans-serif"),
            "{out}"
        );
        assert!(
            out.contains("--data:url(data:image/png;base64,AAAA)"),
            "{out}"
        );
        assert!(out.contains("stroke:#333"), "{out}");
    }

    #[test]
    fn css_url_tokens_handle_quoted_parentheses_escapes_and_nested_functions() {
        let svg = r##"<svg><defs><linearGradient id="paint)close"/></defs><circle fill="url(&quot;#paint)close&quot;)" stroke="u\72l(&quot;j\61vascript:alert(1)&quot;)" filter="drop-shadow(0 0 2px u\72l(&quot;j\61vascript:alert(1)&quot;))"/></svg>"##;

        let out = sanitize_element_attributes(svg);

        assert!(
            out.contains(r##"fill="url(&quot;#paint)close&quot;)""##),
            "{out}"
        );
        assert!(!out.contains(" stroke="), "{out}");
        assert!(!out.contains(" filter="), "{out}");
        assert!(!out.contains(r"u\72l"), "{out}");
    }

    #[test]
    fn sanitize_element_attributes_strips_unsafe_css_url_functions() {
        let svg = r##"<svg><path fill="url(#paint)" stroke="url(javascript:alert(1))" style="clip-path: url(#clip); filter: url('java&#x73;cript:alert(1)'); stroke: #333"/></svg>"##;
        let out = sanitize_element_attributes(svg);
        let lower = out.to_ascii_lowercase();

        assert!(out.contains(r##"fill="url(#paint)""##), "got: {out}");
        assert!(out.contains("clip-path:url(#clip)"), "got: {out}");
        assert!(out.contains("stroke:#333"), "got: {out}");
        assert!(!lower.contains("javascript"), "got: {out}");
        assert!(!lower.contains(r#"stroke="url("#), "got: {out}");
        assert!(!lower.contains("filter:"), "got: {out}");
    }

    #[test]
    fn sanitize_style_rewrites_angle_tokens_without_corrupting_text() {
        let svg = r##"<svg><path style="transform:rotate(45deg);content:&quot;45deg&quot;;background:url(#a45deg);--label:foo45deg"/></svg>"##;
        let out = sanitize_element_attributes(svg);

        assert!(out.contains("transform:rotate(45)"), "{out}");
        assert!(out.contains("content:&quot;45deg&quot;"), "{out}");
        assert!(out.contains("background:url(#a45deg)"), "{out}");
        assert!(out.contains("--label:foo45deg"), "{out}");
    }

    #[test]
    fn sanitize_element_attributes_handles_unclosed_rect_flood_in_linear_time() {
        let small = format!("<svg>{}</svg>", "<rect>".repeat(2_000));
        let large = format!("<svg>{}</svg>", "<rect>".repeat(20_000));
        let (small_out, small_checkpoints) = sanitize_counting_checkpoints(&small);
        let (large_out, large_checkpoints) = sanitize_counting_checkpoints(&large);

        assert_eq!(small_out, "<svg></svg>");
        assert_eq!(large_out, "<svg></svg>");
        roxmltree::Document::parse(&large_out).expect("output must be valid XML");
        assert!(
            large_checkpoints <= small_checkpoints.saturating_mul(15),
            "expected linear checkpoint growth for unclosed <rect> flood: small={small_checkpoints}, large={large_checkpoints}"
        );

        let partial_small = format!("<svg>{}</rect></svg>", "<rect>".repeat(2_000));
        let partial_large = format!("<svg>{}</rect></svg>", "<rect>".repeat(20_000));
        let (partial_small_out, partial_small_checkpoints) =
            sanitize_counting_checkpoints(&partial_small);
        let (partial_large_out, partial_large_checkpoints) =
            sanitize_counting_checkpoints(&partial_large);

        assert_eq!(partial_small_out, "<svg></svg>");
        assert_eq!(partial_large_out, "<svg></svg>");
        roxmltree::Document::parse(&partial_large_out).expect("output must be valid XML");
        assert!(
            partial_large_checkpoints <= partial_small_checkpoints.saturating_mul(15),
            "expected linear checkpoint growth for partially closed <rect> flood: small={partial_small_checkpoints}, large={partial_large_checkpoints}"
        );
    }

    #[test]
    fn sanitize_element_attributes_handles_unclosed_active_element_flood_in_linear_time() {
        let small = format!("<svg>{}</svg>", "<script>".repeat(2_000));
        let large = format!("<svg>{}</svg>", "<script>".repeat(20_000));
        let (small_out, small_checkpoints) = sanitize_counting_checkpoints(&small);
        let (large_out, large_checkpoints) = sanitize_counting_checkpoints(&large);

        assert_eq!(small_out, "<svg></svg>");
        assert_eq!(large_out, "<svg></svg>");
        roxmltree::Document::parse(&large_out).expect("output must be valid XML");
        assert!(
            large_checkpoints <= small_checkpoints.saturating_mul(15),
            "expected linear checkpoint growth for unclosed <script> flood: small={small_checkpoints}, large={large_checkpoints}"
        );

        let half_small = format!(
            "<svg>{}{}</svg>",
            "<script>".repeat(1_000),
            "</script>".repeat(500)
        );
        let half_large = format!(
            "<svg>{}{}</svg>",
            "<script>".repeat(10_000),
            "</script>".repeat(5_000)
        );
        let (half_small_out, half_small_checkpoints) = sanitize_counting_checkpoints(&half_small);
        let (half_large_out, half_large_checkpoints) = sanitize_counting_checkpoints(&half_large);

        assert_eq!(half_small_out, "<svg></svg>");
        assert_eq!(half_large_out, "<svg></svg>");
        roxmltree::Document::parse(&half_large_out).expect("output must be valid XML");
        assert!(
            half_large_checkpoints <= half_small_checkpoints.saturating_mul(15),
            "expected linear checkpoint growth for partially closed <script> flood: small={half_small_checkpoints}, large={half_large_checkpoints}"
        );

        let prefixed_small = format!(
            "<svg>{}</svg>",
            (0..500)
                .map(|index| format!("<p{index}:script>"))
                .collect::<String>()
        );
        let prefixed_large = format!(
            "<svg>{}</svg>",
            (0..5_000)
                .map(|index| format!("<p{index}:script>"))
                .collect::<String>()
        );
        let (prefixed_small_out, prefixed_small_checkpoints) =
            sanitize_counting_checkpoints(&prefixed_small);
        let (prefixed_large_out, prefixed_large_checkpoints) =
            sanitize_counting_checkpoints(&prefixed_large);

        assert_eq!(prefixed_small_out, "<svg></svg>");
        assert_eq!(prefixed_large_out, "<svg></svg>");
        roxmltree::Document::parse(&prefixed_large_out).expect("output must be valid XML");
        assert!(
            prefixed_large_checkpoints <= prefixed_small_checkpoints.saturating_mul(15),
            "expected linear checkpoint growth for distinct prefixed active elements: small={prefixed_small_checkpoints}, large={prefixed_large_checkpoints}"
        );
    }

    #[test]
    fn sanitize_element_attributes_ignores_close_tags_in_attrs_comments_cdata_and_pis() {
        for (input, expected) in [
            (
                r#"<svg><rect><g data-x="</rect>"/></rect></svg>"#,
                "<svg></svg>",
            ),
            (
                r#"<svg><rect><g data-x='a > </rect> b'/></rect><path d="M0 0"/></svg>"#,
                r#"<svg><path d="M0 0"/></svg>"#,
            ),
            (
                r#"<svg><rect><!-- </rect> <rect> --><title>bad</title></rect><path d="M0 0"/></svg>"#,
                r#"<svg><path d="M0 0"/></svg>"#,
            ),
            (
                r#"<svg><rect><![CDATA[</rect><rect>]]></rect><path d="M0 0"/></svg>"#,
                r#"<svg><path d="M0 0"/></svg>"#,
            ),
            (
                r#"<svg><rect><?pi </rect> ?></rect><path d="M0 0"/></svg>"#,
                r#"<svg><path d="M0 0"/></svg>"#,
            ),
            (
                r#"<svg><script><![CDATA[if (a < b) { const s = "</script><script>"; }]]><!-- </script> --><g data-x="</script>"/></script><path d="M0 0"/></svg>"#,
                r#"<svg><path d="M0 0"/></svg>"#,
            ),
        ] {
            let out = sanitize_element_attributes(input);
            assert_eq!(out, expected, "input: {input}");
            roxmltree::Document::parse(&out)
                .unwrap_or_else(|err| panic!("invalid XML for {input:?}: {out:?} ({err})"));
        }
    }

    #[test]
    fn sanitize_element_attributes_tracks_nesting_depth_for_stripped_elements() {
        for (input, expected) in [
            ("<svg><rect><rect></rect></rect></svg>", "<svg></svg>"),
            (
                r#"<svg><rect><rect width="10" height="10"></rect></rect><path d="M0 0"/></svg>"#,
                r#"<svg><path d="M0 0"/></svg>"#,
            ),
            (
                r#"<svg><rect><rect width="10" height="10"/></rect><path d="M0 0"/></svg>"#,
                r#"<svg><path d="M0 0"/></svg>"#,
            ),
            (
                r#"<svg><rect><rect width="10" height="10"></rect></svg>"#,
                r#"<svg><rect width="10" height="10"></rect></svg>"#,
            ),
            (
                r#"<svg><rect id="bad1"><rect width="10" height="10" id="good"></rect><rect id="bad2"></svg>"#,
                r#"<svg><rect width="10" height="10" id="good"></rect></svg>"#,
            ),
            (
                "<svg><script><script></script></script></svg>",
                "<svg></svg>",
            ),
            (
                r#"<svg><script><script/></script><path d="M0 0"/></svg>"#,
                r#"<svg><path d="M0 0"/></svg>"#,
            ),
            (
                r#"<svg><RECT width="0"><rect></RECT ></rect ><path d="M0 0"/></svg>"#,
                r#"<svg><path d="M0 0"/></svg>"#,
            ),
            (
                r#"<svg><svg:script><script></script><svg:script></svg:script></svg:script><path d="M0 0"/></svg>"#,
                r#"<svg><path d="M0 0"/></svg>"#,
            ),
        ] {
            let out = sanitize_element_attributes(input);
            assert_eq!(out, expected, "input: {input}");
            roxmltree::Document::parse(&out)
                .unwrap_or_else(|err| panic!("invalid XML for {input:?}: {out:?} ({err})"));
        }
    }

    #[test]
    fn sanitize_element_attributes_observes_checkpoints_during_close_tag_indexing() {
        let partial_flood = format!("<svg>{}</rect></svg>", "<rect>".repeat(512));
        let mut seen = 0usize;
        let result = sanitize_element_attributes_cow_with_checkpoints(
            Cow::Borrowed(&partial_flood),
            &mut || {
                seen += 1;
                if seen == 20 { Err("cancelled") } else { Ok(()) }
            },
        );
        assert_eq!(result, Err("cancelled"));
    }

    #[test]
    fn sanitize_element_attributes_preserves_ogham_space_marks_in_tag_names() {
        let scripts = "<svg><\u{1680}:script>alert(1)</\u{1680}:script><a\u{1680}:script>alert(2)</a\u{1680}:script><path d=\"M0 0\"/></svg>";
        let out = sanitize_element_attributes(scripts);
        assert_eq!(out, r#"<svg><path d="M0 0"/></svg>"#);
        roxmltree::Document::parse(&out).expect("output must remain valid XML");

        let image = "<svg xmlns:a\u{1680}=\"http://www.w3.org/2000/svg\"><a\u{1680}:image href=\"https://example.invalid/x.png\"/></svg>";
        let out = sanitize_element_attributes(image);
        assert!(!out.contains("example.invalid"), "got: {out}");
        assert!(out.contains(r#"href="""#), "got: {out}");
        roxmltree::Document::parse(&out).expect("output must remain valid XML");

        let nested_rect = "<svg><rect width=\"10\" height=\"10\"><rect width=\"0\"><rect\u{1680}x></rect\u{1680}x></rect><path d=\"M0 0\"/></rect></svg>";
        let out = sanitize_element_attributes(nested_rect);
        assert_eq!(
            out,
            r#"<svg><rect width="10" height="10"><path d="M0 0"/></rect></svg>"#
        );
        roxmltree::Document::parse(&out).expect("output must remain valid XML");
    }

    #[test]
    fn sanitize_element_attributes_prevents_drop_splicing_and_strips_adjacent_attrs() {
        let spliced_event = r#"<svg><g on onclick="x"load="payload()"/></svg>"#;
        let out = sanitize_element_attributes(spliced_event);
        assert_eq!(out, r#"<svg><g on load="payload()"/></svg>"#);
        assert!(!out.to_ascii_lowercase().contains("onload"), "got: {out}");

        let spliced_anchor_href = r#"<svg><a h onclick="x"ref="javascript:payload()"/></svg>"#;
        let out = sanitize_element_attributes(spliced_anchor_href);
        assert_eq!(out, r#"<svg><a h ref="javascript:payload()"/></svg>"#);
        assert!(!out.to_ascii_lowercase().contains("href"), "got: {out}");

        let spliced_image_href = r#"<svg><image h onclick="x"ref="file:///etc/passwd"/></svg>"#;
        let out = sanitize_element_attributes(spliced_image_href);
        assert_eq!(out, r#"<svg><image h ref="file:///etc/passwd"/></svg>"#);
        assert!(!out.to_ascii_lowercase().contains("href"), "got: {out}");

        let adjacent_event = r#"<svg><g a="1"onload="payload()"/></svg>"#;
        let out = sanitize_element_attributes(adjacent_event);
        assert_eq!(out, r#"<svg><g a="1"/></svg>"#);
        roxmltree::Document::parse(&out).expect("output must remain valid XML");

        let adjacent_multi_drop = r#"<svg><g a="1"onclick="x"onmouseover="y"b="2"/></svg>"#;
        let out = sanitize_element_attributes(adjacent_multi_drop);
        assert_eq!(out, r#"<svg><g a="1" b="2"/></svg>"#);
        roxmltree::Document::parse(&out).expect("output must remain valid XML");

        let adjacent_drop_and_href = r#"<svg><a h onclick="x"href="javascript:payload()"/></svg>"#;
        let out = sanitize_element_attributes(adjacent_drop_and_href);
        assert!(!out.to_ascii_lowercase().contains("onclick"), "got: {out}");
        assert!(!out.to_ascii_lowercase().contains("href"), "got: {out}");
    }

    #[test]
    fn sanitize_element_attributes_strips_active_elements_after_dtd_comment_quotes() {
        let with_comment = r#"<!DOCTYPE svg [ <!-- " --> ]><svg><script>alert(1)</script><rect width="10" height="10"/></svg>"#;
        let out = sanitize_element_attributes(with_comment);
        assert_eq!(
            out,
            r#"<!DOCTYPE svg [ <!-- " --> ]><svg><rect width="10" height="10"/></svg>"#
        );
        assert!(!out.to_ascii_lowercase().contains("script"), "got: {out}");

        let with_pi = r#"<!DOCTYPE svg [ <?pi " ]> ?> ]><svg><script>alert(1)</script><path d="M0 0"/></svg>"#;
        let out = sanitize_element_attributes(with_pi);
        assert_eq!(
            out,
            r#"<!DOCTYPE svg [ <?pi " ]> ?> ]><svg><path d="M0 0"/></svg>"#
        );
        assert!(!out.to_ascii_lowercase().contains("script"), "got: {out}");
    }
}
