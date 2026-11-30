use super::terminal::validate_well_formed_svg_with_controls;
use super::{SvgValidation, is_css_value_attribute, is_svg_idref_attribute};
use crate::resources::ResourceLimitPhase;
use crate::{Error, Result};
use cssparser::{
    BasicParseErrorKind, CssStringWriter, ParseError, ParseErrorKind, Parser, SourcePosition,
    Token, serialize_identifier, serialize_name,
};
use merman_model::OperationPhase;
use quick_xml::XmlVersion;
use quick_xml::events::{BytesRef, BytesStart, BytesText, Event};
use quick_xml::reader::Reader;
use quick_xml::writer::Writer;
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fmt;
use std::io::Write as IoWrite;

/// Prepared document ID rebase with a prefix safe in XML IDs and CSS selectors.
#[derive(Debug, Clone)]
pub struct SvgIdRebase {
    prefix: String,
}

impl SvgIdRebase {
    pub fn new(prefix: &str) -> Self {
        Self {
            prefix: crate::svg_css::sanitize_svg_id(prefix),
        }
    }

    /// Rebases IDs and references after admitting the original XML and projected output.
    pub fn apply<'a>(
        &self,
        svg: Cow<'a, str>,
        execution: SvgValidation<'_>,
    ) -> Result<Cow<'a, str>> {
        execution.checkpoint()?;
        execution.preflight_svg_byte_count(svg.len())?;
        validate_well_formed_svg_with_controls(
            &svg,
            &mut || execution.checkpoint(),
            &mut |elements, _| execution.preflight_svg_element_count(elements),
        )?;
        let mut cadence = RebaseCadence::new(execution);
        let (ids, has_reference_candidates) = collect_ids(&svg, &mut cadence)?;
        if ids.is_empty() && !has_reference_candidates {
            return Ok(svg);
        }

        let projected_bytes = projected_rebased_xml_bytes(&svg, &ids, &self.prefix, &mut cadence)?;
        execution.checkpoint()?;
        if !cadence.substituted {
            // XML and CSS normalization can change the projected size without rebasing an ID.
            return Ok(svg);
        }
        let Some(projected_bytes) = projected_bytes else {
            return Err(execution
                .meter
                .terminate_svg_byte_count_overflow(
                    ResourceLimitPhase::SvgPostprocess,
                    OperationPhase::Postprocess,
                )
                .into());
        };
        execution.preflight_svg_byte_count(projected_bytes)?;
        execution.checkpoint()?;

        rebase_xml(&svg, &ids, &self.prefix, projected_bytes, &mut cadence).map(Cow::Owned)
    }
}

const REBASE_CHECKPOINT_BATCH: usize = 64;
const REBASE_PREFIX_CHECKPOINT_BYTES: usize = 4096;
const CSS_NESTING_HARD_LIMIT: u8 = 64;

struct RebaseCadence<'a> {
    execution: SvgValidation<'a>,
    iterations: usize,
    substituted: bool,
}

impl<'a> RebaseCadence<'a> {
    const fn new(execution: SvgValidation<'a>) -> Self {
        Self {
            execution,
            iterations: 0,
            substituted: false,
        }
    }

    fn checkpoint(&self) -> Result<()> {
        self.execution.checkpoint()
    }

    fn tick(&mut self) -> Result<()> {
        if self.iterations.is_multiple_of(REBASE_CHECKPOINT_BATCH) {
            self.checkpoint()?;
        }
        self.iterations = self.iterations.wrapping_add(1);
        Ok(())
    }
}

#[derive(Debug)]
struct CollectedIds {
    ids: BTreeSet<String>,
}

impl CollectedIds {
    fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    fn contains_id(&self, id: &str) -> bool {
        self.ids.contains(id)
    }

    fn href_target<'a>(
        &self,
        value: &'a str,
        preserve_host_anchor: bool,
    ) -> Option<(&'a str, &'a str, &'a str)> {
        let (before, id, after) = href_fragment(value)?;
        (!preserve_host_anchor || self.contains_id(id)).then_some((before, id, after))
    }
}

fn href_fragment(value: &str) -> Option<(&str, &str, &str)> {
    let fragment = value.trim_ascii_start().strip_prefix('#')?;
    let id = fragment.trim_ascii_end();
    (!id.is_empty()).then(|| {
        let before = &value[..value.len() - fragment.len()];
        (before, id, &fragment[id.len()..])
    })
}

fn preserves_host_anchor(start: &BytesStart<'_>) -> bool {
    // Navigation can point at an anchor in the embedding document. Structural hrefs are local.
    start.local_name().as_ref().eq_ignore_ascii_case("a")
}

fn is_href(name: &str) -> bool {
    name.rsplit(':')
        .next()
        .is_some_and(|local| local.eq_ignore_ascii_case("href"))
}

fn collect_ids(svg: &str, cadence: &mut RebaseCadence<'_>) -> Result<(CollectedIds, bool)> {
    let mut reader = Reader::from_str(svg);
    reader.config_mut().check_end_names = true;
    let mut ids = BTreeSet::new();
    let mut has_reference_candidates = false;

    loop {
        cadence.tick()?;
        let event = reader.read_event();
        cadence.checkpoint()?;
        let event = event.map_err(|error| rebase_error(format!("invalid SVG XML: {error}")))?;
        match event {
            Event::Start(start) | Event::Empty(start) => {
                has_reference_candidates |=
                    start.local_name().as_ref().eq_ignore_ascii_case("style");
                collect_start_id(&start, &mut ids, &mut has_reference_candidates, cadence)?;
            }
            Event::Eof => break,
            _ => {}
        }
    }

    cadence.checkpoint()?;
    Ok((CollectedIds { ids }, has_reference_candidates))
}

fn collect_start_id(
    start: &BytesStart<'_>,
    ids: &mut BTreeSet<String>,
    has_reference_candidates: &mut bool,
    cadence: &mut RebaseCadence<'_>,
) -> Result<()> {
    for attribute in start.attributes().with_checks(true) {
        cadence.tick()?;
        let attribute =
            attribute.map_err(|error| rebase_error(format!("invalid SVG attribute: {error}")))?;
        if attribute.key.as_ref() != "id" {
            if ids.is_empty() && !*has_reference_candidates {
                let key = attribute.key.as_ref();
                let name = key.rsplit(':').next().unwrap_or(key);
                *has_reference_candidates = if is_href(key) && !preserves_host_anchor(start) {
                    let value = attribute
                        .normalized_value(XmlVersion::Implicit1_0)
                        .map_err(|error| rebase_error(format!("invalid href value: {error}")))?;
                    href_fragment(&value).is_some()
                } else {
                    is_svg_idref_attribute(name)
                        || is_css_value_attribute(name)
                            && attribute
                                .value
                                .bytes()
                                .any(|byte| matches!(byte, b'(' | b'&'))
                };
            }
            continue;
        }
        let id = attribute
            .normalized_value(XmlVersion::Implicit1_0)
            .map_err(|error| rebase_error(format!("invalid SVG id: {error}")))?;
        if id.is_empty() {
            return Err(rebase_error("SVG id must not be empty"));
        }
        let id = id.into_owned();
        if ids.contains(id.as_str()) {
            return Err(rebase_error(format!("duplicate SVG id {id:?}")));
        }
        ids.insert(id);
    }
    Ok(())
}

#[derive(Default)]
struct ProjectedByteCounter {
    bytes: usize,
    overflowed: bool,
}

impl ProjectedByteCounter {
    fn add(&mut self, bytes: usize) {
        if !self.overflowed {
            match self.bytes.checked_add(bytes) {
                Some(bytes) => self.bytes = bytes,
                None => self.overflowed = true,
            }
        }
    }

    fn projected_bytes(self) -> Option<usize> {
        (!self.overflowed).then_some(self.bytes)
    }
}

impl IoWrite for ProjectedByteCounter {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        self.add(buffer.len());
        Ok(buffer.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct ProjectedTextCounter<'a> {
    bytes: &'a mut ProjectedByteCounter,
    attribute: bool,
}

impl<'a> ProjectedTextCounter<'a> {
    fn xml_text(bytes: &'a mut ProjectedByteCounter) -> Self {
        Self {
            bytes,
            attribute: false,
        }
    }

    fn xml_attribute(bytes: &'a mut ProjectedByteCounter) -> Self {
        Self {
            bytes,
            attribute: true,
        }
    }
}

impl fmt::Write for ProjectedTextCounter<'_> {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        let mut plain_start = 0usize;
        for (index, byte) in value.bytes().enumerate() {
            let escaped_bytes = match byte {
                b'<' | b'>' => 4,
                b'&' | b'\r' => 5,
                b'\n' if self.attribute => 5,
                b'\t' if self.attribute => 4,
                b'\'' | b'"' => 6,
                _ => continue,
            };
            self.bytes.add(index - plain_start);
            self.bytes.add(escaped_bytes);
            plain_start = index + 1;
        }
        self.bytes.add(value.len() - plain_start);
        Ok(())
    }
}

#[derive(Default)]
struct LogicalStyleText {
    css: String,
}

impl LogicalStyleText {
    fn push_text(&mut self, text: &BytesText<'_>, cadence: &mut RebaseCadence<'_>) -> Result<()> {
        let text = text.xml10_content();
        self.push_str(&text, cadence)
    }

    fn push_cdata(
        &mut self,
        text: &quick_xml::events::BytesCData<'_>,
        cadence: &mut RebaseCadence<'_>,
    ) -> Result<()> {
        let text = text.xml10_content();
        self.push_str(&text, cadence)
    }

    fn push_reference(
        &mut self,
        reference: &BytesRef<'_>,
        cadence: &mut RebaseCadence<'_>,
    ) -> Result<()> {
        cadence.checkpoint()?;
        self.css.push(resolve_style_reference(reference)?);
        cadence.checkpoint()
    }

    fn push_str(&mut self, value: &str, cadence: &mut RebaseCadence<'_>) -> Result<()> {
        cadence.checkpoint()?;
        self.css.try_reserve(value.len()).map_err(|error| {
            rebase_error(format!("failed to allocate logical style text: {error}"))
        })?;
        self.css.push_str(value);
        cadence.checkpoint()
    }

    fn rewrite_to<W: fmt::Write>(
        &self,
        ids: &CollectedIds,
        prefix: &str,
        output: &mut W,
        cadence: &mut RebaseCadence<'_>,
    ) -> Result<()> {
        rewrite_stylesheet_to(&self.css, ids, prefix, output, cadence)
    }
}

fn resolve_style_reference(reference: &BytesRef<'_>) -> Result<char> {
    if let Some(value) = reference
        .resolve_char_ref()
        .map_err(|error| rebase_error(format!("invalid style character reference: {error}")))?
    {
        return Ok(value);
    }

    let name = reference.as_ref();
    match name {
        "amp" => Ok('&'),
        "apos" => Ok('\''),
        "gt" => Ok('>'),
        "lt" => Ok('<'),
        "quot" => Ok('"'),
        _ => Err(rebase_error(format!(
            "invalid style entity reference: unknown entity &{name};"
        ))),
    }
}

fn nested_style_xml_error() -> Error {
    rebase_error("a <style> element contains nested XML elements")
}

fn projected_rebased_xml_bytes(
    svg: &str,
    ids: &CollectedIds,
    prefix: &str,
    cadence: &mut RebaseCadence<'_>,
) -> Result<Option<usize>> {
    let mut writer = Writer::new(ProjectedByteCounter::default());
    let mut reader = Reader::from_str(svg);
    reader.config_mut().check_end_names = true;
    let mut style_text = None::<LogicalStyleText>;

    loop {
        cadence.tick()?;
        let event = reader.read_event();
        cadence.checkpoint()?;
        let event = event.map_err(|error| rebase_error(format!("invalid SVG XML: {error}")))?;
        match event {
            Event::Start(start) => {
                if style_text.is_some() {
                    return Err(nested_style_xml_error());
                }
                let is_style = start.local_name().as_ref().eq_ignore_ascii_case("style");
                project_start(&start, ids, prefix, writer.get_mut(), false, cadence)?;
                if is_style {
                    style_text = Some(LogicalStyleText::default());
                }
            }
            Event::Empty(start) => {
                if style_text.is_some() {
                    return Err(nested_style_xml_error());
                }
                project_start(&start, ids, prefix, writer.get_mut(), true, cadence)?;
            }
            Event::End(end) => {
                if let Some(style) = style_text.take() {
                    if !end.local_name().as_ref().eq_ignore_ascii_case("style") {
                        return Err(nested_style_xml_error());
                    }
                    let mut output = ProjectedTextCounter::xml_text(writer.get_mut());
                    style.rewrite_to(ids, prefix, &mut output, cadence)?;
                }
                writer.write_event(Event::End(end)).map_err(write_error)?;
            }
            Event::Text(text) if style_text.is_some() => {
                style_text
                    .as_mut()
                    .expect("guarded above")
                    .push_text(&text, cadence)?;
            }
            Event::CData(text) if style_text.is_some() => {
                style_text
                    .as_mut()
                    .expect("guarded above")
                    .push_cdata(&text, cadence)?;
            }
            Event::GeneralRef(reference) if style_text.is_some() => {
                style_text
                    .as_mut()
                    .expect("guarded above")
                    .push_reference(&reference, cadence)?;
            }
            Event::Comment(_) if style_text.is_some() => {
                // XML comments are not part of the effective CSS text. Waiting until </style>
                // lets selectors and url() tokens span Text/CDATA/comment boundaries exactly as
                // they do in the browser.
            }
            Event::Eof => break,
            other => writer.write_event(other).map_err(write_error)?,
        }
    }
    Ok(writer.into_inner().projected_bytes())
}

fn project_start(
    start: &BytesStart<'_>,
    ids: &CollectedIds,
    prefix: &str,
    output: &mut ProjectedByteCounter,
    empty: bool,
    cadence: &mut RebaseCadence<'_>,
) -> Result<()> {
    let start_name = start.name();
    let name = start_name.as_ref();
    let preserve_host_anchor = preserves_host_anchor(start);
    output.add(1);
    output.add(name.len());
    for attribute in start.attributes().with_checks(true) {
        cadence.tick()?;
        let attribute =
            attribute.map_err(|error| rebase_error(format!("invalid SVG attribute: {error}")))?;
        let key = attribute.key.as_ref();
        let value = attribute
            .normalized_value(XmlVersion::Implicit1_0)
            .map_err(|error| rebase_error(format!("invalid attribute value: {error}")))?;
        output.add(1 + key.len() + 2);
        let mut escaped = ProjectedTextCounter::xml_attribute(output);
        rewrite_attribute_to(
            key,
            &value,
            ids,
            prefix,
            preserve_host_anchor,
            &mut escaped,
            cadence,
        )?;
        output.add(1);
    }
    output.add(if empty { 2 } else { 1 });
    Ok(())
}

fn rebase_xml(
    svg: &str,
    ids: &CollectedIds,
    prefix: &str,
    projected_bytes: usize,
    cadence: &mut RebaseCadence<'_>,
) -> Result<String> {
    let mut output = Vec::new();
    output
        .try_reserve_exact(projected_bytes)
        .map_err(|error| rebase_error(format!("failed to allocate rebased SVG: {error}")))?;
    let mut writer = Writer::new(output);
    write_rebased_xml(svg, ids, prefix, &mut writer, cadence)?;
    cadence.checkpoint()?;
    let output = writer.into_inner();
    if output.len() != projected_bytes {
        return Err(rebase_error(
            "rebased SVG byte projection changed during materialization",
        ));
    }
    String::from_utf8(output)
        .map_err(|error| rebase_error(format!("rebased SVG is not UTF-8: {error}")))
}

fn write_rebased_xml<W: IoWrite>(
    svg: &str,
    ids: &CollectedIds,
    prefix: &str,
    writer: &mut Writer<W>,
    cadence: &mut RebaseCadence<'_>,
) -> Result<()> {
    let mut reader = Reader::from_str(svg);
    reader.config_mut().check_end_names = true;
    let mut style_text = None::<LogicalStyleText>;

    loop {
        cadence.tick()?;
        let event = reader.read_event();
        cadence.checkpoint()?;
        let event = event.map_err(|error| rebase_error(format!("invalid SVG XML: {error}")))?;
        match event {
            Event::Start(start) => {
                if style_text.is_some() {
                    return Err(nested_style_xml_error());
                }
                let is_style = start.local_name().as_ref().eq_ignore_ascii_case("style");
                let rewritten = rewrite_start(start, ids, prefix, cadence)?;
                writer
                    .write_event(Event::Start(rewritten))
                    .map_err(write_error)?;
                cadence.checkpoint()?;
                if is_style {
                    style_text = Some(LogicalStyleText::default());
                }
            }
            Event::Empty(start) => {
                if style_text.is_some() {
                    return Err(nested_style_xml_error());
                }
                let rewritten = rewrite_start(start, ids, prefix, cadence)?;
                writer
                    .write_event(Event::Empty(rewritten))
                    .map_err(write_error)?;
                cadence.checkpoint()?;
            }
            Event::End(end) => {
                if let Some(style) = style_text.take() {
                    if !end.local_name().as_ref().eq_ignore_ascii_case("style") {
                        return Err(nested_style_xml_error());
                    }
                    let mut css = String::new();
                    style.rewrite_to(ids, prefix, &mut css, cadence)?;
                    writer
                        .write_event(Event::Text(BytesText::new(&css)))
                        .map_err(write_error)?;
                    cadence.checkpoint()?;
                }
                writer.write_event(Event::End(end)).map_err(write_error)?;
            }
            Event::Text(text) if style_text.is_some() => {
                style_text
                    .as_mut()
                    .expect("guarded above")
                    .push_text(&text, cadence)?;
            }
            Event::CData(text) if style_text.is_some() => {
                style_text
                    .as_mut()
                    .expect("guarded above")
                    .push_cdata(&text, cadence)?;
            }
            Event::GeneralRef(reference) if style_text.is_some() => {
                style_text
                    .as_mut()
                    .expect("guarded above")
                    .push_reference(&reference, cadence)?;
            }
            Event::Comment(_) if style_text.is_some() => {
                // See the projection pass: comments do not contribute to style text.
            }
            Event::Eof => break,
            other => writer.write_event(other).map_err(write_error)?,
        }
    }
    Ok(())
}

fn rewrite_start(
    start: BytesStart<'_>,
    ids: &CollectedIds,
    prefix: &str,
    cadence: &mut RebaseCadence<'_>,
) -> Result<BytesStart<'static>> {
    let name = start.name().as_ref().to_owned();
    let mut rewritten = BytesStart::new(name);
    let preserve_host_anchor = preserves_host_anchor(&start);
    for attribute in start.attributes().with_checks(true) {
        cadence.tick()?;
        let attribute =
            attribute.map_err(|error| rebase_error(format!("invalid SVG attribute: {error}")))?;
        let key = attribute.key.as_ref();
        let value = attribute
            .normalized_value(XmlVersion::Implicit1_0)
            .map_err(|error| rebase_error(format!("invalid attribute value: {error}")))?;
        let value = rewrite_attribute(key, &value, ids, prefix, preserve_host_anchor, cadence)?;
        rewritten.push_attribute((key, value.as_str()));
    }
    Ok(rewritten)
}

fn rewrite_attribute(
    qualified_name: &str,
    value: &str,
    ids: &CollectedIds,
    prefix: &str,
    preserve_host_anchor: bool,
    cadence: &mut RebaseCadence<'_>,
) -> Result<String> {
    let mut output = String::new();
    rewrite_attribute_to(
        qualified_name,
        value,
        ids,
        prefix,
        preserve_host_anchor,
        &mut output,
        cadence,
    )?;
    Ok(output)
}

fn rewrite_attribute_to<W: fmt::Write>(
    qualified_name: &str,
    value: &str,
    ids: &CollectedIds,
    prefix: &str,
    preserve_host_anchor: bool,
    output: &mut W,
    cadence: &mut RebaseCadence<'_>,
) -> Result<()> {
    let name = qualified_name.rsplit(':').next().unwrap_or(qualified_name);
    let normalized_name = name.to_ascii_lowercase();
    if is_css_value_attribute(name) {
        return rewrite_component_values_to(value, ids, prefix, false, output, cadence);
    }
    match normalized_name.as_str() {
        "id" => {
            if ids.contains_id(value) {
                write_rebased_reference(prefix, value, output, cadence)?;
            } else {
                write_rebased(output, value)?;
            }
        }
        "href" => write_rebased_href(value, ids, prefix, preserve_host_anchor, output, cadence)?,
        name if is_svg_idref_attribute(name) => {
            for (index, id) in value.split_ascii_whitespace().enumerate() {
                cadence.tick()?;
                if index != 0 {
                    write_rebased(output, " ")?;
                }
                write_rebased_reference(prefix, id, output, cadence)?;
            }
        }
        "begin" | "end" => rewrite_smil_timing_to(value, ids, prefix, output, cadence)?,
        _ => write_rebased(output, value)?,
    }
    Ok(())
}

fn write_rebased_href<W: fmt::Write>(
    value: &str,
    ids: &CollectedIds,
    prefix: &str,
    preserve_host_anchor: bool,
    output: &mut W,
    cadence: &mut RebaseCadence<'_>,
) -> Result<()> {
    if let Some((before_id, id, after_id)) = ids.href_target(value, preserve_host_anchor) {
        write_rebased(output, before_id)?;
        write_rebased_reference(prefix, id, output, cadence)?;
        write_rebased(output, after_id)
    } else {
        write_rebased(output, value)
    }
}

fn write_rebased_reference<W: fmt::Write>(
    prefix: &str,
    id: &str,
    output: &mut W,
    cadence: &mut RebaseCadence<'_>,
) -> Result<()> {
    write_sanitized_prefix(prefix, output, cadence)?;
    write_rebased(output, "-")?;
    cadence.checkpoint()?;
    let result = write_rebased(output, id);
    cadence.checkpoint()?;
    result
}

fn write_sanitized_prefix<W: fmt::Write>(
    prefix: &str,
    output: &mut W,
    cadence: &mut RebaseCadence<'_>,
) -> Result<()> {
    cadence.substituted = true;
    for chunk in prefix.as_bytes().chunks(REBASE_PREFIX_CHECKPOINT_BYTES) {
        cadence.checkpoint()?;
        let chunk = std::str::from_utf8(chunk)
            .map_err(|_| rebase_error("sanitized SVG ID prefix is not ASCII"))?;
        write_rebased(output, chunk)?;
    }
    Ok(())
}

fn serialize_sanitized_prefix<W: fmt::Write>(
    prefix: &str,
    output: &mut W,
    cadence: &mut RebaseCadence<'_>,
    context: &'static str,
) -> Result<()> {
    cadence.substituted = true;
    for chunk in prefix.as_bytes().chunks(REBASE_PREFIX_CHECKPOINT_BYTES) {
        cadence.checkpoint()?;
        let chunk = std::str::from_utf8(chunk)
            .map_err(|_| rebase_error("sanitized SVG ID prefix is not ASCII"))?;
        serialize_name(chunk, output)
            .map_err(|_| rebase_error(format!("failed to serialize rebased {context}")))?;
    }
    Ok(())
}

fn serialize_rebased_identifier<W: fmt::Write>(
    prefix: &str,
    id: &str,
    output: &mut W,
    context: &'static str,
    cadence: &mut RebaseCadence<'_>,
) -> Result<()> {
    // `sanitize_svg_id` guarantees an ASCII alphabetic first prefix byte. Therefore the
    // serialization of `prefix-id` is exactly the CSS name serialization of these three pieces,
    // without constructing the potentially much larger joined identifier.
    serialize_sanitized_prefix(prefix, output, cadence, context)?;
    output
        .write_char('-')
        .map_err(|_| rebase_error(format!("failed to serialize rebased {context}")))?;
    serialize_name_with_checkpoints(id, output, cadence, context)
}

fn serialize_rebased_unquoted_url(
    prefix: &str,
    id: &str,
    output: &mut impl fmt::Write,
    cadence: &mut RebaseCadence<'_>,
) -> Result<()> {
    write_rebased(output, "url(#")?;
    write_sanitized_prefix(prefix, output, cadence)?;
    write_rebased(output, "-")?;
    let mut start = 0;
    for (index, byte) in id.bytes().enumerate() {
        if index.is_multiple_of(REBASE_PREFIX_CHECKPOINT_BYTES) {
            cadence.checkpoint()?;
        }
        // An unquoted URL permits punctuation such as dots and colons as literal bytes.
        // Native SVG consumers use those bytes to look up the referenced paint server.
        let hex = match byte {
            0..=b' ' | 0x7f => true,
            b'(' | b')' | b'"' | b'\'' | b'\\' => false,
            _ => continue,
        };
        write_rebased(output, &id[start..index])?;
        let written = if hex {
            write!(output, "\\{byte:x} ")
        } else {
            write!(output, "\\{}", char::from(byte))
        };
        written.map_err(|_| rebase_error("failed to serialize rebased CSS URL"))?;
        start = index + 1;
    }
    cadence.checkpoint()?;
    write_rebased(output, &id[start..])?;
    write_rebased(output, ")")
}

fn serialize_identifier_with_checkpoints<W: fmt::Write>(
    value: &str,
    output: &mut W,
    cadence: &mut RebaseCadence<'_>,
    context: &'static str,
) -> Result<()> {
    cadence.checkpoint()?;
    let result = serialize_identifier(value, output);
    cadence.checkpoint()?;
    result.map_err(|_| rebase_error(format!("failed to serialize rebased {context}")))
}

fn serialize_name_with_checkpoints<W: fmt::Write>(
    value: &str,
    output: &mut W,
    cadence: &mut RebaseCadence<'_>,
    context: &'static str,
) -> Result<()> {
    cadence.checkpoint()?;
    let result = serialize_name(value, output);
    cadence.checkpoint()?;
    result.map_err(|_| rebase_error(format!("failed to serialize rebased {context}")))
}

fn write_rebased(output: &mut (impl fmt::Write + ?Sized), value: &str) -> Result<()> {
    output
        .write_str(value)
        .map_err(|_| rebase_error("failed to write rebased SVG component"))
}

fn rewrite_smil_timing_to<W: fmt::Write>(
    value: &str,
    ids: &CollectedIds,
    prefix: &str,
    output: &mut W,
    cadence: &mut RebaseCadence<'_>,
) -> Result<()> {
    for (part_index, part) in value.split(';').enumerate() {
        cadence.tick()?;
        if part_index != 0 {
            write_rebased(output, ";")?;
        }
        let trimmed = part.trim();
        let Some(index) = trimmed.find('.') else {
            write_rebased(output, trimmed)?;
            continue;
        };
        let eventbase = &trimmed[..index];
        if !ids.contains_id(eventbase)
            || !trimmed[index + 1..]
                .chars()
                .next()
                .is_some_and(|character| character.is_ascii_alphabetic())
        {
            write_rebased(output, trimmed)?;
            continue;
        }
        write_rebased_reference(prefix, eventbase, output, cadence)?;
        write_rebased(output, &trimmed[index..])?;
    }
    Ok(())
}

fn rewrite_stylesheet_to<W: fmt::Write>(
    css: &str,
    ids: &CollectedIds,
    prefix: &str,
    output: &mut W,
    cadence: &mut RebaseCadence<'_>,
) -> Result<()> {
    rewrite_component_values_to(css, ids, prefix, true, output, cadence)
}

fn rewrite_component_values_to<W: fmt::Write>(
    css: &str,
    ids: &CollectedIds,
    prefix: &str,
    rewrite_hashes: bool,
    output: &mut W,
    cadence: &mut RebaseCadence<'_>,
) -> Result<()> {
    let mut parser = Parser::new(css);
    parser.set_nested_block_limit(CSS_NESTING_HARD_LIMIT);
    rewrite_parser(&mut parser, ids, prefix, rewrite_hashes, output, cadence)
}

fn rewrite_parser<W: fmt::Write>(
    input: &mut Parser<'_>,
    ids: &CollectedIds,
    prefix: &str,
    rewrite_hashes: bool,
    output: &mut W,
    cadence: &mut RebaseCadence<'_>,
) -> Result<()> {
    let mut group_at_rule = None::<String>;
    loop {
        cadence.tick()?;
        let start = input.position();
        let token = input.next_including_whitespace_and_comments();
        cadence.checkpoint()?;
        let token = match token {
            Ok(token) => token.clone(),
            Err(error) if matches!(error.kind, BasicParseErrorKind::EndOfInput) => {
                write_rebased(output, input.slice_from(start))?;
                break;
            }
            Err(error) => return Err(rebase_error(format!("invalid CSS: {error:?}"))),
        };
        let end = input.position();
        match token {
            Token::AtKeyword(name) => {
                let name = name.to_ascii_lowercase();
                group_at_rule = (matches!(
                    name.as_str(),
                    "container" | "document" | "layer" | "media" | "scope" | "supports"
                ) || (rewrite_hashes && name == "starting-style"))
                    .then_some(name);
                write_rebased(output, input.slice(start..end))?;
            }
            Token::IDHash(id) | Token::Hash(id)
                if rewrite_hashes && group_at_rule.is_none() && ids.contains_id(id.as_ref()) =>
            {
                output
                    .write_char('#')
                    .map_err(|_| rebase_error("failed to write rebased CSS selector prefix"))?;
                serialize_rebased_identifier(prefix, id.as_ref(), output, "CSS selector", cadence)?;
            }
            Token::UnquotedUrl(url) => {
                if let Some(id) = url.strip_prefix('#') {
                    serialize_rebased_unquoted_url(prefix, id, output, cadence)?;
                } else {
                    write_rebased(output, input.slice(start..end))?;
                }
            }
            Token::Function(name) => {
                write_rebased(output, input.slice(start..end))?;
                let is_url = name.eq_ignore_ascii_case("url");
                let nested_hashes = name.eq_ignore_ascii_case("selector")
                    || (rewrite_hashes && group_at_rule.is_none());
                let mut rewrite_error = None;
                let nested = input.parse_nested_block(|nested| {
                    match rewrite_url_or_nested_to(
                        nested,
                        ids,
                        prefix,
                        nested_hashes,
                        is_url,
                        output,
                        cadence,
                    ) {
                        Ok(()) => Ok(()),
                        Err(error) => {
                            rewrite_error = Some(error);
                            Err(cssparser::ParseError::<()>::custom(()))
                        }
                    }
                });
                cadence.checkpoint()?;
                if let Some(error) = rewrite_error {
                    return Err(error);
                }
                nested.map_err(|error| rebase_css_block_error(error, "invalid CSS function"))?;
                output
                    .write_char(')')
                    .map_err(|_| rebase_error("failed to write rebased CSS function terminator"))?;
            }
            Token::ParenthesisBlock | Token::SquareBracketBlock | Token::CurlyBracketBlock => {
                write_rebased(output, input.slice(start..end))?;
                let nested_hashes = if matches!(token, Token::CurlyBracketBlock) {
                    group_at_rule.is_some()
                } else if matches!(token, Token::ParenthesisBlock)
                    && group_at_rule.as_deref() == Some("scope")
                {
                    true
                } else {
                    rewrite_hashes && group_at_rule.is_none()
                };
                let mut rewrite_error = None;
                let nested = input.parse_nested_block(|nested| {
                    let result = if matches!(token, Token::SquareBracketBlock) && nested_hashes {
                        rewrite_attribute_selector_to(nested, ids, prefix, output, cadence)
                    } else {
                        rewrite_parser(nested, ids, prefix, nested_hashes, output, cadence)
                    };
                    match result {
                        Ok(()) => Ok(()),
                        Err(error) => {
                            rewrite_error = Some(error);
                            Err(cssparser::ParseError::<()>::custom(()))
                        }
                    }
                });
                cadence.checkpoint()?;
                if let Some(error) = rewrite_error {
                    return Err(error);
                }
                nested
                    .map_err(|error| rebase_css_block_error(error, "invalid nested CSS block"))?;
                output
                    .write_char(match token {
                        Token::ParenthesisBlock => ')',
                        Token::SquareBracketBlock => ']',
                        Token::CurlyBracketBlock => '}',
                        _ => unreachable!(),
                    })
                    .map_err(|_| rebase_error("failed to write rebased CSS block terminator"))?;
                if matches!(token, Token::CurlyBracketBlock) {
                    group_at_rule = None;
                }
            }
            Token::Semicolon => {
                group_at_rule = None;
                write_rebased(output, input.slice(start..end))?;
            }
            Token::BadUrl(_) | Token::BadString(_) => {
                return Err(rebase_error("invalid CSS token"));
            }
            _ => write_rebased(output, input.slice(start..end))?,
        }
    }
    Ok(())
}

fn rewrite_attribute_selector_to<W: fmt::Write>(
    input: &mut Parser<'_>,
    ids: &CollectedIds,
    prefix: &str,
    output: &mut W,
    cadence: &mut RebaseCadence<'_>,
) -> Result<()> {
    let mut attribute_name = None::<String>;
    let mut operator = None::<AttributeMatchOperator>;
    loop {
        cadence.tick()?;
        let start = input.position();
        let token = input.next_including_whitespace_and_comments();
        cadence.checkpoint()?;
        let token = match token {
            Ok(token) => token.clone(),
            Err(error) if matches!(error.kind, BasicParseErrorKind::EndOfInput) => {
                write_rebased(output, input.slice_from(start))?;
                break;
            }
            Err(error) => {
                return Err(rebase_error(format!(
                    "invalid CSS attribute selector: {error:?}"
                )));
            }
        };
        let end = input.position();
        match token {
            Token::Ident(name) if operator.is_none() => {
                attribute_name = Some(name.to_ascii_lowercase());
                write_rebased(output, input.slice(start..end))?;
            }
            Token::Delim('=') => {
                operator = Some(AttributeMatchOperator::Exact);
                write_rebased(output, input.slice(start..end))?;
            }
            Token::IncludeMatch => {
                operator = Some(AttributeMatchOperator::Includes);
                write_rebased(output, input.slice(start..end))?;
            }
            Token::DashMatch => {
                operator = Some(AttributeMatchOperator::Dash);
                write_rebased(output, input.slice(start..end))?;
            }
            Token::PrefixMatch => {
                operator = Some(AttributeMatchOperator::Prefix);
                write_rebased(output, input.slice(start..end))?;
            }
            Token::SuffixMatch => {
                operator = Some(AttributeMatchOperator::Suffix);
                write_rebased(output, input.slice(start..end))?;
            }
            Token::SubstringMatch => {
                operator = Some(AttributeMatchOperator::Substring);
                write_rebased(output, input.slice(start..end))?;
            }
            Token::QuotedString(value) if operator.is_some() => {
                output.write_char('"').map_err(|_| {
                    rebase_error("failed to write rebased CSS attribute selector quote")
                })?;
                {
                    let mut escaped = CssStringWriter::new(output);
                    rewrite_selector_attribute_value_to(
                        attribute_name.as_deref(),
                        operator.take().expect("guarded above"),
                        &value,
                        ids,
                        prefix,
                        &mut escaped,
                        cadence,
                    )?;
                }
                output.write_char('"').map_err(|_| {
                    rebase_error("failed to write rebased CSS attribute selector quote")
                })?;
            }
            Token::Ident(value) if operator.is_some() => {
                serialize_selector_attribute_ident_to(
                    attribute_name.as_deref(),
                    operator.take().expect("guarded above"),
                    &value,
                    ids,
                    prefix,
                    output,
                    cadence,
                )?;
            }
            Token::IDHash(value) if operator.is_some() => {
                output.write_char('#').map_err(|_| {
                    rebase_error("failed to write rebased CSS attribute selector prefix")
                })?;
                serialize_selector_attribute_id_hash_to(
                    attribute_name.as_deref(),
                    operator.take().expect("guarded above"),
                    &value,
                    ids,
                    prefix,
                    output,
                    cadence,
                )?;
            }
            Token::BadUrl(_) | Token::BadString(_) => {
                return Err(rebase_error("invalid CSS token"));
            }
            _ => write_rebased(output, input.slice(start..end))?,
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum AttributeMatchOperator {
    Exact,
    Includes,
    Dash,
    Prefix,
    Suffix,
    Substring,
}

impl AttributeMatchOperator {
    fn preserves_id_value(self) -> bool {
        matches!(self, Self::Suffix | Self::Substring)
    }
}

fn serialize_selector_attribute_ident_to<W: fmt::Write>(
    attribute_name: Option<&str>,
    operator: AttributeMatchOperator,
    value: &str,
    ids: &CollectedIds,
    prefix: &str,
    output: &mut W,
    cadence: &mut RebaseCadence<'_>,
) -> Result<()> {
    let context = "CSS attribute selector";
    match attribute_name {
        Some("id") if operator.preserves_id_value() => {
            serialize_identifier_with_checkpoints(value, output, cadence, context)
        }
        Some("id") => serialize_rebased_identifier(prefix, value, output, context, cadence),
        Some("href" | "xlink:href") => {
            if let Some((before_id, id, after_id)) = ids.href_target(value, true) {
                serialize_name_with_checkpoints(before_id, output, cadence, context)?;
                serialize_rebased_identifier(prefix, id, output, context, cadence)?;
                serialize_name_with_checkpoints(after_id, output, cadence, context)
            } else {
                serialize_identifier_with_checkpoints(value, output, cadence, context)
            }
        }
        Some(name) if is_svg_idref_attribute(name) => {
            for (index, id) in value.split_ascii_whitespace().enumerate() {
                cadence.tick()?;
                if index != 0 {
                    write_rebased(output, r"\ ")?;
                }
                serialize_rebased_identifier(prefix, id, output, context, cadence)?;
            }
            Ok(())
        }
        _ => serialize_identifier_with_checkpoints(value, output, cadence, context),
    }
}

fn serialize_selector_attribute_id_hash_to<W: fmt::Write>(
    attribute_name: Option<&str>,
    operator: AttributeMatchOperator,
    value: &str,
    ids: &CollectedIds,
    prefix: &str,
    output: &mut W,
    cadence: &mut RebaseCadence<'_>,
) -> Result<()> {
    let context = "CSS attribute selector";
    match attribute_name {
        Some("id") if operator.preserves_id_value() => {
            serialize_identifier_with_checkpoints(value, output, cadence, context)
        }
        Some("id") => {
            serialize_sanitized_prefix(prefix, output, cadence, context)?;
            write_rebased(output, r"-\#")?;
            serialize_name_with_checkpoints(value, output, cadence, context)
        }
        Some("href" | "xlink:href") if ids.contains_id(value) => {
            serialize_rebased_identifier(prefix, value, output, context, cadence)
        }
        Some(name) if is_svg_idref_attribute(name) => {
            serialize_sanitized_prefix(prefix, output, cadence, context)?;
            write_rebased(output, r"-\#")?;
            serialize_name_with_checkpoints(value, output, cadence, context)
        }
        _ => serialize_identifier_with_checkpoints(value, output, cadence, context),
    }
}

fn rewrite_selector_attribute_value_to<W: fmt::Write>(
    attribute_name: Option<&str>,
    operator: AttributeMatchOperator,
    value: &str,
    ids: &CollectedIds,
    prefix: &str,
    output: &mut W,
    cadence: &mut RebaseCadence<'_>,
) -> Result<()> {
    match attribute_name {
        Some("id") if operator.preserves_id_value() => write_rebased(output, value)?,
        Some("id") => write_rebased_reference(prefix, value, output, cadence)?,
        Some("href" | "xlink:href") => {
            write_rebased_href(value, ids, prefix, true, output, cadence)?
        }
        Some(name) if is_svg_idref_attribute(name) => {
            for (index, id) in value.split_ascii_whitespace().enumerate() {
                cadence.tick()?;
                if index != 0 {
                    write_rebased(output, " ")?;
                }
                write_rebased_reference(prefix, id, output, cadence)?;
            }
        }
        _ => write_rebased(output, value)?,
    }
    Ok(())
}

fn rewrite_url_or_nested_to<W: fmt::Write>(
    input: &mut Parser<'_>,
    ids: &CollectedIds,
    prefix: &str,
    rewrite_hashes: bool,
    is_url: bool,
    output: &mut W,
    cadence: &mut RebaseCadence<'_>,
) -> Result<()> {
    if !is_url {
        return rewrite_parser(input, ids, prefix, rewrite_hashes, output, cadence);
    }
    let body_start = input.position();
    let mut payload = None::<(SourcePosition, SourcePosition, Token<'_>)>;
    let mut has_multiple_payload_tokens = false;
    let body_end = loop {
        cadence.tick()?;
        let token_start = input.position();
        let token = input.next_including_whitespace_and_comments();
        cadence.checkpoint()?;
        let token = match token {
            Ok(token) => token.clone(),
            Err(error) if matches!(error.kind, BasicParseErrorKind::EndOfInput) => {
                break input.position();
            }
            Err(error) => return Err(rebase_error(format!("invalid CSS URL: {error:?}"))),
        };
        let token_end = input.position();
        match token {
            Token::WhiteSpace(_) | Token::Comment(_) => {}
            Token::BadUrl(_) | Token::BadString(_) => {
                return Err(rebase_error("invalid CSS URL token"));
            }
            token if payload.is_none() => payload = Some((token_start, token_end, token)),
            _ => has_multiple_payload_tokens = true,
        }
    };

    if has_multiple_payload_tokens {
        return write_rebased(output, input.slice(body_start..body_end));
    }
    let Some((token_start, token_end, token)) = payload else {
        return write_rebased(output, input.slice(body_start..body_end));
    };

    write_rebased(output, input.slice(body_start..token_start))?;
    match token {
        Token::QuotedString(value) => {
            if let Some(id) = value.trim_ascii().strip_prefix('#') {
                output
                    .write_char('"')
                    .map_err(|_| rebase_error("failed to write rebased CSS URL quote"))?;
                {
                    let mut escaped = CssStringWriter::new(output);
                    write_rebased(&mut escaped, "#")?;
                    write_rebased_reference(prefix, id, &mut escaped, cadence)?;
                }
                output
                    .write_char('"')
                    .map_err(|_| rebase_error("failed to write rebased CSS URL quote"))?;
            } else {
                write_rebased(output, input.slice(token_start..token_end))?;
            }
        }
        Token::IDHash(value) => {
            output
                .write_char('#')
                .map_err(|_| rebase_error("failed to write rebased CSS URL prefix"))?;
            serialize_rebased_identifier(prefix, value.as_ref(), output, "CSS URL", cadence)?;
        }
        _ => write_rebased(output, input.slice(token_start..token_end))?,
    }
    write_rebased(output, input.slice(token_end..body_end))
}

fn rebase_css_block_error(error: ParseError<()>, fallback: &'static str) -> Error {
    match error.kind {
        ParseErrorKind::Basic(BasicParseErrorKind::TooManyNestedBlocks) => rebase_error(format!(
            "CSS nesting exceeds the SVG ID rebase limit of {CSS_NESTING_HARD_LIMIT}"
        )),
        _ => rebase_error(fallback),
    }
}

fn rebase_error(message: impl Into<String>) -> Error {
    Error::svg_postprocess("rebase-svg-ids", message)
}

fn write_error(error: std::io::Error) -> Error {
    rebase_error(format!("failed to write rebased SVG: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::{OperationWorkMeter, RenderResourcePolicy, ResourceLimitId};
    use merman_model::{CancelReason, OperationControl};

    #[test]
    fn rebasing_keeps_host_fragment_links_and_their_css_selectors() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink">
          <style>
            @namespace xlink url(http://www.w3.org/1999/xlink);
            a[href="#details"], a[href=\#details], a[xlink|href="#details"]{fill:white}
            a[href="#internal"], a[href=\#internal], a[xlink|href="#internal"]{fill:black}
            a[href="guide.html#internal"], a[href="https://example.test/#internal"]{fill:green}
            use[xlink|href="#symbol"]{fill:url(#paint)}
            use[href=" #symbol "]{stroke:red}
          </style>
          <defs><path id="symbol"/><linearGradient id="paint"/></defs>
          <g id="internal"/>
          <use href="#symbol" xlink:href="#symbol"/>
          <a href="#details" xlink:href="#details"><text>Details</text></a>
          <a href="#internal" xlink:href="#internal"><text>Local</text></a>
          <a href="guide.html#internal"><text>Guide</text></a>
          <a href="https://example.test/#internal"><text>Site</text></a>
          <use href=" #symbol "/>
        </svg>"##;
        let meter = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        let rebased = SvgIdRebase::new("diagram")
            .apply(Cow::Borrowed(svg), SvgValidation::new(&meter))
            .unwrap();
        let document = roxmltree::Document::parse(&rebased).unwrap();
        let root = document.root_element();
        let css = root.first_element_child().unwrap().text().unwrap();
        let hrefs = root
            .children()
            .filter(|node| node.has_tag_name("a"))
            .map(|node| node.attribute("href").unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            hrefs,
            [
                "#details",
                "#diagram-internal",
                "guide.html#internal",
                "https://example.test/#internal",
            ]
        );
        for href in hrefs {
            assert!(css.contains(&format!(r#"a[href="{href}"]"#)), "{css}");
        }
        let xlink = "http://www.w3.org/1999/xlink";
        for (node, href) in root
            .children()
            .filter(|node| node.has_tag_name("use") || node.has_tag_name("a"))
            .zip(["#diagram-symbol", "#details", "#diagram-internal"])
        {
            assert_eq!(node.attribute("href"), Some(href));
            assert_eq!(node.attribute((xlink, "href")), Some(href));
            let tag = node.tag_name().name();
            assert!(
                css.contains(&format!(r#"{tag}[xlink|href="{href}"]"#)),
                "{css}"
            );
        }
        assert!(css.contains(r"a[href=\#details]"), "{css}");
        assert!(css.contains(r"a[href=\#diagram-internal]"), "{css}");
        assert!(css.contains("fill:url(#diagram-paint)"), "{css}");
        assert_eq!(
            root.last_element_child().unwrap().attribute("href"),
            Some(" #diagram-symbol ")
        );
        assert!(css.contains(r##"use[href=" #diagram-symbol "]"##), "{css}");
        for id in ["diagram-internal", "diagram-symbol", "diagram-paint"] {
            assert!(
                root.descendants()
                    .any(|node| node.attribute("id") == Some(id))
            );
        }
    }

    #[test]
    fn idless_diagram_rebases_structural_fragments_and_preserves_navigation() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"><defs><linearGradient href="#missing"/><pattern href="base.svg#pattern"/></defs><use href="#host" xlink:href=" #missing "/><feImage href="&#35;missing"/><text><textPath href="#missing"/></text><a href="#host"/></svg>"##;
        let meter = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        let rendered = SvgIdRebase::new("diagram")
            .apply(Cow::Borrowed(svg), SvgValidation::new(&meter))
            .unwrap();
        let document = roxmltree::Document::parse(&rendered).unwrap();
        for (tag, href) in [
            ("linearGradient", "#diagram-missing"),
            ("pattern", "base.svg#pattern"),
            ("use", "#diagram-host"),
            ("feImage", "#diagram-missing"),
            ("textPath", "#diagram-missing"),
            ("a", "#host"),
        ] {
            let element = document
                .descendants()
                .find(|node| node.has_tag_name(tag))
                .unwrap();
            assert_eq!(element.attribute("href"), Some(href), "{tag}");
            if tag == "use" {
                assert_eq!(
                    element.attribute(("http://www.w3.org/1999/xlink", "href")),
                    Some(" #diagram-missing ")
                );
            }
        }
        let policy = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxSvgBytes, rendered.len() - 1)
            .unwrap();
        let meter = OperationWorkMeter::new(policy);
        assert!(rendered.len() > svg.len());
        assert!(
            SvgIdRebase::new("diagram")
                .apply(Cow::Borrowed(svg), SvgValidation::new(&meter))
                .is_err()
        );
    }

    #[test]
    fn idless_diagram_isolates_each_kind_of_paint_and_id_reference() {
        let meter = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        let scope = SvgIdRebase::new("diagram");
        for (svg, expected) in [
            (
                r##"<svg><path fill="url&#40;#host)"/></svg>"##,
                "url(#diagram-host)",
            ),
            (
                r##"<svg><path filter="url(#host)"/></svg>"##,
                "url(#diagram-host)",
            ),
            (
                r##"<svg><path clip-path="url(#host)"/></svg>"##,
                "url(#diagram-host)",
            ),
            (
                r#"<svg aria-labelledby="host title"/>"#,
                "diagram-host diagram-title",
            ),
            (
                r##"<svg><style>.edge{fill:url(#host)}</style></svg>"##,
                "url(#diagram-host)",
            ),
            (
                r#"<svg><style>[id=host]{fill:red}</style></svg>"#,
                "[id=diagram-host]",
            ),
        ] {
            let output = scope
                .apply(Cow::Borrowed(svg), SvgValidation::new(&meter))
                .unwrap();
            assert!(output.contains(expected), "{output}");
        }
        let anchor = r##"<svg><a href="#host" fill="#123456"/></svg>"##;
        let output = scope
            .apply(Cow::Borrowed(anchor), SvgValidation::new(&meter))
            .unwrap();
        assert!(matches!(output, Cow::Borrowed(value) if value == anchor));
    }

    #[test]
    fn no_op_id_rebase_keeps_admitted_svg_with_a_stylesheet() {
        let svg = r##"<svg><style>g > path{fill:#fff} a[href="#host"]{opacity:.5}</style><a href="#host"/></svg>"##;
        let policy = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxSvgBytes, svg.len())
            .unwrap();
        let scope = SvgIdRebase::new("diagram");
        for input in [Cow::Borrowed(svg), Cow::Owned(svg.to_owned())] {
            let input_ptr = input.as_ptr();
            let meter = OperationWorkMeter::new(policy);
            let rebased = scope.apply(input, SvgValidation::new(&meter)).unwrap();
            assert_eq!(rebased, svg);
            assert_eq!(rebased.as_ptr(), input_ptr);
        }
    }

    #[test]
    fn id_rebase_checks_stylesheet_errors_without_substitutions() {
        let svg = "<svg><style>g {fill: 'red\n}</style></svg>";
        let meter = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        assert!(matches!(
            SvgIdRebase::new("diagram").apply(Cow::Borrowed(svg), SvgValidation::new(&meter)),
            Err(Error::SvgPostprocess { pass, message })
                if pass == "rebase-svg-ids" && message.contains("invalid CSS token")
        ));
    }

    #[test]
    fn css_id_rebase_limits_nested_components_inclusively() {
        let meter = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        let mut cadence = RebaseCadence::new(SvgValidation::new(&meter));
        let ids = CollectedIds {
            ids: BTreeSet::new(),
        };
        let limit = usize::from(CSS_NESTING_HARD_LIMIT);

        for (open, close) in [("f(", ")"), ("(", ")"), ("[", "]"), ("{", "}")] {
            for nesting in [limit, limit + 1] {
                let css = format!(
                    "--sample:{}0{}",
                    open.repeat(nesting),
                    close.repeat(nesting)
                );
                let mut output = String::new();
                let result = rewrite_component_values_to(
                    &css,
                    &ids,
                    "scope",
                    false,
                    &mut output,
                    &mut cadence,
                );
                if nesting == limit {
                    result.unwrap();
                    assert_eq!(output, css);
                } else {
                    assert!(matches!(
                        result,
                        Err(Error::SvgPostprocess { pass, message })
                            if pass == "rebase-svg-ids" && message.contains("CSS nesting exceeds")
                    ));
                }
            }
        }
    }

    #[test]
    fn css_id_rebase_preserves_literal_punctuation_for_native_svg_paint_lookup() {
        let source = r##"<svg><defs><linearGradient id="paint.blue"/></defs><rect fill="url(#paint.blue)"/></svg>"##;
        let meter = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        let output = SvgIdRebase::new("scope")
            .apply(Cow::Borrowed(source), SvgValidation::new(&meter))
            .unwrap();
        let document = roxmltree::Document::parse(&output).unwrap();
        let paint = document
            .descendants()
            .find(|node| node.has_tag_name("linearGradient"))
            .unwrap();
        let fill = document
            .descendants()
            .find(|node| node.has_tag_name("rect"))
            .unwrap()
            .attribute("fill")
            .unwrap();
        let svgtypes::Paint::FuncIRI(id, _) = svgtypes::Paint::from_str(fill).unwrap() else {
            panic!("expected a local paint reference");
        };
        assert_eq!(Some(id), paint.attribute("id"));
    }

    #[test]
    fn css_id_rebase_escapes_local_fragments_and_preserves_exact_byte_admission() {
        let source = r##"<svg id="drawing"><defs><linearGradient id="paint(blue)"/></defs><path fill="url(#paint\(blue\))" stroke="url( ' #paint(blue) ' )"/></svg>"##;
        let policy = RenderResourcePolicy::unbounded_for_trusted_input();
        let rebase = |policy| {
            let meter = OperationWorkMeter::new(policy);
            SvgIdRebase::new("scope").apply(Cow::Borrowed(source), SvgValidation::new(&meter))
        };
        let output = rebase(policy).unwrap();
        let document = roxmltree::Document::parse(&output).unwrap();
        let path = document
            .descendants()
            .find(|node| node.has_tag_name("path"))
            .unwrap();
        let fill = path.attribute("fill").unwrap();
        assert_eq!(fill, r"url(#scope-paint\(blue\))");
        assert!(matches!(
            Parser::new(fill).next().unwrap(),
            Token::UnquotedUrl(url) if url.as_ref() == "#scope-paint(blue)"
        ));
        assert_eq!(
            path.attribute("stroke"),
            Some(r##"url( "#scope-paint(blue)" )"##)
        );
        assert!(
            document
                .descendants()
                .any(|node| node.attribute("id") == Some("scope-paint(blue)"))
        );

        let exact_limit = policy
            .with_limit(ResourceLimitId::MaxSvgBytes, output.len())
            .unwrap();
        assert_eq!(rebase(exact_limit).unwrap(), output);
        let below_limit = policy
            .with_limit(ResourceLimitId::MaxSvgBytes, output.len() - 1)
            .unwrap();
        assert!(matches!(
            rebase(below_limit),
            Err(Error::ResourceLimitExceeded(_))
        ));
    }

    #[test]
    fn rebases_fragment_padding_and_preserves_selector_match_flags() {
        let source = concat!(
            r#"<svg><style>@starting-style { [id="sample" i] { opacity: 0 } }"#,
            r#"[href=" #sample " s] { opacity: 0.5 }</style>"#,
            r#"<g id="sample"/><use href=" #sample "/></svg>"#,
        );
        let meter = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        let output = SvgIdRebase::new("scope")
            .apply(Cow::Borrowed(source), SvgValidation::new(&meter))
            .unwrap();
        let document = roxmltree::Document::parse(&output).unwrap();
        let style = document
            .descendants()
            .find(|node| node.has_tag_name("style"))
            .and_then(|node| node.text())
            .unwrap();
        assert!(style.contains(r#"[id="scope-sample" i]"#), "{style}");
        let href = document
            .descendants()
            .find(|node| node.has_tag_name("use"))
            .and_then(|node| node.attribute("href"))
            .unwrap();
        assert_eq!(href, " #scope-sample ");
        assert!(style.contains(&format!(r#"[href="{href}" s]"#)), "{style}");
    }

    #[test]
    fn id_collection_observes_mid_stream_cancellation() {
        let svg = r#"<svg id="root"><g id="first"/><g id="second"/></svg>"#;
        let control = OperationControl::new();
        let meter = OperationWorkMeter::new_with_control(
            RenderResourcePolicy::unbounded_for_trusted_input(),
            control.clone(),
        );
        let mut cadence = RebaseCadence::new(SvgValidation::new(&meter));
        control.cancel_after_checkpoints(2);

        let error = collect_ids(svg, &mut cadence)
            .expect_err("the ID scan must observe cancellation between XML events");

        let Error::Cancelled(cancelled) = error else {
            panic!("expected structured cancellation, got {error}");
        };
        assert_eq!(cancelled.phase, OperationPhase::Postprocess);
        assert_eq!(cancelled.reason, CancelReason::Requested);
    }
}
