//! Source positions in complete, renderer-produced label fragments.

use super::{
    is_xml_name_char, is_xml_name_start_char, resolve_xml_reference_value, validate_xml_characters,
    validate_xml_qname, xml_validation_error,
};
use crate::xml_namespace::{Namespace, NamespaceScopes, XML_NAMESPACE, XMLNS_NAMESPACE};
use crate::{Error, Result};
use quick_xml::errors::IllFormedError;
use quick_xml::escape::{EscapeError, ParseCharRefError, resolve_xml_entity};
use quick_xml::events::{
    BytesEnd, BytesRef, Event,
    attributes::{Attribute, Attributes},
};
use quick_xml::name::{PrefixDeclaration, QName};
use quick_xml::{Reader, XmlVersion};
use std::borrow::Cow;
use std::collections::{HashSet, TryReserveError};
use std::ops::Range;

pub struct AttributeSpan<'xml> {
    pub range: Range<usize>,
    pub value_end: usize,
    pub value: Cow<'xml, str>,
}

pub struct StartTag<'xml> {
    pub local_name: &'xml str,
    pub name_end: usize,
    pub end: usize,
    pub empty: bool,
    pub attribute: Option<AttributeSpan<'xml>>,
}

pub enum FragmentEvent<'xml> {
    Start(StartTag<'xml>),
    End(usize),
    Text(Range<usize>),
    Other,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FragmentPurpose {
    Prepared,
    RawXhtml,
}

#[derive(Default)]
enum TextRun {
    #[default]
    None,
    Plain(Range<usize>),
    Reported,
}

impl TextRun {
    fn append(&mut self, range: Range<usize>) {
        match self {
            Self::None => *self = Self::Plain(range),
            Self::Plain(previous) => previous.end = range.end,
            Self::Reported => {}
        }
    }
}

struct XhtmlTextProjection<'edit> {
    namespace: Option<Namespace>,
    verbatim_depth: Option<usize>,
    rewrite: &'edit mut dyn FnMut(&Range<usize>, &str),
}

#[derive(Default)]
struct DecodedText<'edit> {
    output: String,
    after_reference: bool,
    trailing_literal_cr: bool,
    xhtml: Option<XhtmlTextProjection<'edit>>,
}

impl DecodedText<'_> {
    fn active(&mut self) -> Option<&mut Self> {
        self.xhtml
            .as_ref()
            .is_none_or(|xhtml| xhtml.verbatim_depth.is_none())
            .then_some(self)
    }

    fn literal(&mut self, raw: &str) -> Result<()> {
        if raw.is_empty() {
            return Ok(());
        }
        let keep_cr = self.after_reference && raw == "\r";
        if keep_cr {
            self.output.try_reserve(1).map_err(allocation_error)?;
            self.output.push('\r');
        } else {
            self.normalized(raw)?;
        }
        self.after_reference = false;
        self.trailing_literal_cr = !keep_cr && raw.ends_with('\r');
        Ok(())
    }

    fn reference(&mut self, value: char) -> Result<()> {
        self.output
            .try_reserve(value.len_utf8())
            .map_err(allocation_error)?;
        if self.trailing_literal_cr {
            self.output.pop();
            self.output.push('\r');
        }
        self.output.push(value);
        self.after_reference = true;
        self.trailing_literal_cr = false;
        Ok(())
    }

    fn boundary(&mut self) {
        self.after_reference = false;
        self.trailing_literal_cr = false;
    }

    fn normalized(&mut self, mut raw: &str) -> Result<()> {
        self.output
            .try_reserve(raw.len())
            .map_err(allocation_error)?;
        while let Some((line, rest)) = raw.split_once('\r') {
            self.output.push_str(line);
            self.output.push('\n');
            raw = rest.strip_prefix('\n').unwrap_or(rest);
        }
        self.output.push_str(raw);
        Ok(())
    }
}

/// Walk a complete, caller-bounded prepared label root, including any producer-owned wrapper.
///
/// Positions refer to the original UTF-8 bytes. The first attribute with the requested local
/// name excludes namespace declarations and retains its normalized value and original range.
/// Consecutive character data is one node, with the span of its first plain token or CDATA.
/// Visitors may reserve temporary position storage, but must not apply edits or charge work
/// until the entire walk succeeds.
pub fn visit<'xml>(
    xml: &'xml str,
    attribute_name: Option<&str>,
    visit: &mut dyn FnMut(usize, FragmentEvent<'xml>) -> std::result::Result<(), TryReserveError>,
) -> Result<()> {
    visit_impl(
        xml,
        attribute_name,
        &mut |depth, event| visit(depth, event).map_err(allocation_error),
        FragmentPurpose::Prepared,
        None,
    )
}

#[cfg(feature = "markdown-labels")]
pub(crate) fn admit_raw_xhtml(xml: &str) -> Result<()> {
    visit_impl(
        xml,
        None,
        &mut |_, _| Ok(()),
        FragmentPurpose::RawXhtml,
        None,
    )
}

#[cfg(feature = "xhtml-labels")]
pub(crate) fn collect_text<'xml>(
    xml: &'xml str,
    visit: &mut dyn FnMut(usize, FragmentEvent<'xml>),
) -> Result<String> {
    let mut decoded = DecodedText::default();
    visit_impl(
        xml,
        None,
        &mut |depth, event| {
            visit(depth, event);
            Ok(())
        },
        FragmentPurpose::Prepared,
        Some(&mut decoded),
    )?;
    Ok(decoded.output)
}

/// Rewrites line breaks in text from an already serialized XHTML fragment.
///
/// The writer receives decoded text. Native text elements and foreign elements shield their
/// entire subtree, including any XHTML integration points. Untouched bytes are copied verbatim. CDATA is
/// not part of the serializer's output. A failed XML projection does not return partial edits.
pub fn rewrite_xhtml_text_line_breaks(
    xhtml: String,
    mut write_lines: impl FnMut(&mut String, &str),
) -> Option<String> {
    if !xhtml.contains(['\n', '\r']) && !xhtml.contains("\\n") {
        return Some(xhtml);
    }

    const ROOT: &str = r#"<div xmlns="http://www.w3.org/1999/xhtml">"#;
    let wrapped = format!("{ROOT}{xhtml}</div>");
    let mut output = String::new();
    let mut cursor = ROOT.len();
    let mut rewrite = |range: &Range<usize>, text: &str| {
        if text.contains(['\n', '\r']) || text.contains("\\n") {
            output.push_str(&wrapped[cursor..range.start]);
            write_lines(&mut output, text);
            cursor = range.end;
        }
    };
    visit_impl(
        &wrapped,
        None,
        &mut |_, _| Ok(()),
        FragmentPurpose::RawXhtml,
        Some(&mut DecodedText {
            xhtml: Some(XhtmlTextProjection {
                namespace: None,
                verbatim_depth: None,
                rewrite: &mut rewrite,
            }),
            ..Default::default()
        }),
    )
    .ok()?;
    if cursor == ROOT.len() {
        return Some(xhtml);
    }
    output.push_str(&wrapped[cursor..ROOT.len() + xhtml.len()]);
    Some(output)
}

fn visit_impl<'xml>(
    xml: &'xml str,
    attribute_name: Option<&str>,
    observe: &mut dyn FnMut(usize, FragmentEvent<'xml>) -> Result<()>,
    purpose: FragmentPurpose,
    mut decoded: Option<&mut DecodedText<'_>>,
) -> Result<()> {
    let bom_bytes = if xml.starts_with('\u{feff}') { 3 } else { 0 };
    let mut reader = Reader::from_str(xml);
    reader.config_mut().enable_all_checks(true);
    let mut namespaces = NamespaceScopes::default();
    let mut namespace_scopes = Vec::new();
    let mut depth = 0usize;
    let mut root_seen = false;
    let mut text_run = TextRun::None;
    let project_xhtml_text = decoded.as_ref().is_some_and(|text| text.xhtml.is_some());

    loop {
        let start = bom_bytes + reader.buffer_position() as usize;
        let event = match reader.read_event() {
            Ok(event) => event,
            Err(quick_xml::Error::IllFormed(IllFormedError::MismatchedEndTag {
                expected,
                found,
            })) if purpose == FragmentPurpose::Prepared
                && prepared_qname(&expected, purpose).is_ok_and(|name| {
                    prepared_qname(&found, purpose).is_ok_and(|other| name == other)
                }) =>
            {
                Event::End(BytesEnd::new(found))
            }
            Err(error) => return Err(xml_validation_error(error.to_string())),
        };
        let end = bom_bytes + reader.buffer_position() as usize;
        match &event {
            Event::Text(text) => {
                validate_xml_characters(text, &mut || Ok(()))?;
                if text.contains("]]>") || (depth == 0 && !text.bytes().all(is_xml_space)) {
                    return Err(xml_validation_error("invalid prepared XML text"));
                }
                if depth != 0 && !text.is_empty() {
                    text_run.append(start..end);
                    if let Some(decoded) = decoded.as_deref_mut().and_then(DecodedText::active) {
                        decoded.literal(text)?;
                    }
                }
                continue;
            }
            Event::GeneralRef(reference) => {
                if depth == 0 {
                    return Err(xml_validation_error(
                        "XML reference outside the prepared root",
                    ));
                }
                let value = match resolve_xml_reference_value(reference) {
                    Ok(value) => value,
                    Err(_)
                        if purpose == FragmentPurpose::Prepared
                            && reference
                                .resolve_char_ref()
                                .is_err_and(|error| replaces_non_scalar(&error)) =>
                    {
                        '\u{fffd}'
                    }
                    Err(message) => return Err(xml_validation_error(message)),
                };
                if let Some(decoded) = decoded.as_deref_mut().and_then(DecodedText::active) {
                    decoded.reference(value)?;
                }
                text_run.append(start..end);
                continue;
            }
            Event::CData(text) => {
                if project_xhtml_text {
                    return Err(xml_validation_error("CDATA in serialized XHTML text"));
                }
                if depth == 0 {
                    return Err(xml_validation_error("CDATA outside the prepared root"));
                }
                validate_xml_characters(text, &mut || Ok(()))?;
                if let Some(decoded) = decoded.as_deref_mut().and_then(DecodedText::active) {
                    decoded.boundary();
                    decoded.normalized(text)?;
                }
                match std::mem::replace(&mut text_run, TextRun::Reported) {
                    TextRun::None => observe(depth, FragmentEvent::Text(start..end))?,
                    TextRun::Plain(range) => observe(depth, FragmentEvent::Text(range))?,
                    TextRun::Reported => {}
                }
                continue;
            }
            _ => {}
        }

        if let Some(decoded) = decoded.as_deref_mut() {
            decoded.boundary();
        }
        if let TextRun::Plain(range) = std::mem::take(&mut text_run) {
            if let Some(text) = decoded.as_deref_mut()
                && let Some(xhtml) = &mut text.xhtml
                && xhtml.verbatim_depth.is_none()
            {
                (xhtml.rewrite)(&range, &text.output);
                text.output.clear();
            }
            observe(depth, FragmentEvent::Text(range))?;
        }
        let empty = matches!(&event, Event::Empty(_));
        match event {
            Event::Start(element) | Event::Empty(element) => {
                if depth == 0 && root_seen {
                    return Err(xml_validation_error("more than one prepared XML root"));
                }
                root_seen = true;
                let name_offset = end - element.len() - if empty { 2 } else { 1 };
                let tag = &xml[name_offset..name_offset + element.len()];
                let name_len = element.name().as_ref().len();
                let scope = namespaces.scope_start();
                let attribute = read_attributes(
                    tag,
                    name_offset,
                    name_len,
                    attribute_name,
                    &mut namespaces,
                    purpose,
                    project_xhtml_text,
                )?;
                if !empty
                    && let Some(xhtml) = decoded.as_deref_mut().and_then(|text| text.xhtml.as_mut())
                {
                    if depth == 0 {
                        xhtml.namespace = namespaces.lookup("");
                    } else if xhtml.verbatim_depth.is_none() {
                        let name = QName(&tag[..name_len]);
                        let prefix = name.prefix().map_or("", |prefix| prefix.into_inner());
                        if lookup_namespace(&namespaces, prefix) != xhtml.namespace
                            || matches!(
                                name.local_name().into_inner(),
                                "textarea"
                                    | "title"
                                    | "option"
                                    | "style"
                                    | "script"
                                    | "xmp"
                                    | "iframe"
                                    | "noscript"
                            )
                        {
                            xhtml.verbatim_depth = Some(depth);
                        }
                    }
                }
                if namespaces.scope_start() != scope {
                    if empty {
                        namespaces.restore(scope);
                    } else {
                        namespace_scopes.try_reserve(1).map_err(allocation_error)?;
                        namespace_scopes.push((depth, scope));
                    }
                }
                observe(
                    depth,
                    FragmentEvent::Start(StartTag {
                        local_name: QName(&tag[..name_len]).local_name().into_inner(),
                        name_end: name_offset + name_len,
                        end,
                        empty,
                        attribute,
                    }),
                )?;
                depth += usize::from(!empty);
            }
            Event::End(_) => {
                depth = depth
                    .checked_sub(1)
                    .ok_or_else(|| xml_validation_error("unmatched prepared XML end tag"))?;
                if let Some(&(scope_depth, scope)) = namespace_scopes.last()
                    && scope_depth == depth
                {
                    namespaces.restore(scope);
                    namespace_scopes.pop();
                }
                if let Some(xhtml) = decoded.as_deref_mut().and_then(|text| text.xhtml.as_mut())
                    && xhtml.verbatim_depth == Some(depth)
                {
                    xhtml.verbatim_depth = None;
                }
                observe(depth, FragmentEvent::End(start))?;
            }
            Event::Comment(comment) => {
                validate_xml_characters(&comment, &mut || Ok(()))?;
                observe(depth, FragmentEvent::Other)?;
            }
            Event::PI(instruction) => {
                validate_prepared_instruction(instruction.target(), instruction.as_ref(), purpose)?;
                observe(depth, FragmentEvent::Other)?;
            }
            Event::Decl(declaration)
                if purpose == FragmentPurpose::Prepared
                    && depth != 0
                    && !declaration.as_ref().starts_with("xml ") =>
            {
                validate_prepared_instruction("xml", declaration.as_ref(), purpose)?;
                observe(depth, FragmentEvent::Other)?;
            }
            Event::Eof if root_seen && depth == 0 => return Ok(()),
            Event::Eof => {
                return Err(xml_validation_error(
                    "missing or unclosed prepared XML root",
                ));
            }
            Event::Decl(_) | Event::DocType(_) => {
                return Err(xml_validation_error(
                    "declaration in a prepared label fragment",
                ));
            }
            Event::Text(_) | Event::GeneralRef(_) | Event::CData(_) => unreachable!(),
        }
    }
}

fn read_attributes<'xml>(
    tag: &'xml str,
    name_offset: usize,
    name_len: usize,
    attribute_name: Option<&str>,
    namespaces: &mut NamespaceScopes<'xml>,
    purpose: FragmentPurpose,
    track_default_namespace: bool,
) -> Result<Option<AttributeSpan<'xml>>> {
    let name = prepared_qname(&tag[..name_len], purpose)?;
    let scope = namespaces.scope_start();
    let mut attributes = Vec::new();
    let mut projected = None;
    let mut previous_end = name_len;
    let mut default_namespace_declared = false;
    let mut xml_namespace_declared = false;
    for attribute in Attributes::new(tag, name_len).with_checks(false) {
        let attribute = attribute.map_err(|error| xml_validation_error(error.to_string()))?;
        let qualified_name = attribute.key.into_inner();
        let key = prepared_qname(qualified_name, purpose)?;
        let raw = match &attribute.value {
            Cow::Borrowed(raw) => *raw,
            Cow::Owned(_) => return Err(xml_validation_error("missing source attribute span")),
        };
        let start = qualified_name.as_ptr() as usize - tag.as_ptr() as usize;
        let value_end = raw.as_ptr() as usize - tag.as_ptr() as usize + raw.len();
        if start <= previous_end
            || !tag[previous_end..start].bytes().all(is_xml_space)
            || raw.contains('<')
        {
            return Err(xml_validation_error("invalid prepared XML attribute"));
        }
        previous_end = value_end + 1;
        let value = normalize_attribute(&attribute, purpose)?;
        validate_xml_characters(&value, &mut || Ok(()))?;

        match key.as_namespace_binding() {
            Some(PrefixDeclaration::Default) => {
                if std::mem::replace(&mut default_namespace_declared, true) {
                    return Err(xml_validation_error("duplicate XML default namespace"));
                }
                if matches!(value.as_ref(), XML_NAMESPACE | XMLNS_NAMESPACE) {
                    return Err(xml_validation_error(
                        "reserved URI in the default namespace",
                    ));
                }
                if track_default_namespace {
                    namespaces.bind("", value).map_err(allocation_error)?;
                }
            }
            Some(PrefixDeclaration::Named(prefix)) => {
                if prefix == "xmlns"
                    || value == XMLNS_NAMESPACE
                    || (prefix == "xml") != (value == XML_NAMESPACE)
                    || (purpose == FragmentPurpose::RawXhtml && value.is_empty())
                {
                    return Err(xml_validation_error("reserved XML namespace binding"));
                }
                if prefix == "xml" {
                    if std::mem::replace(&mut xml_namespace_declared, true) {
                        return Err(xml_validation_error("duplicate XML namespace prefix"));
                    }
                } else {
                    if namespaces.declared_in_scope(prefix, scope) {
                        return Err(xml_validation_error("duplicate XML namespace prefix"));
                    }
                    namespaces.bind(prefix, value).map_err(allocation_error)?;
                }
            }
            None => {
                attributes.try_reserve(1).map_err(allocation_error)?;
                attributes.push(key);
                if projected.is_none() && attribute_name == Some(key.local_name().into_inner()) {
                    projected = Some(AttributeSpan {
                        range: name_offset + start..name_offset + previous_end,
                        value_end: name_offset + value_end,
                        value,
                    });
                }
            }
        }
    }

    if let Some(prefix) = name.prefix()
        && (prefix.is_xmlns() || lookup_namespace(namespaces, prefix.into_inner()).is_none())
    {
        return Err(xml_validation_error(
            "invalid prepared XML element namespace",
        ));
    }
    let mut expanded = HashSet::new();
    for name in attributes {
        let (local_name, prefix) = name.decompose();
        let namespace = if let Some(prefix) = prefix {
            match lookup_namespace(namespaces, prefix.into_inner()) {
                Some(namespace) => Some(namespace),
                None if purpose == FragmentPurpose::Prepared
                    && local_name.into_inner() == "xmlns" =>
                {
                    continue;
                }
                None => {
                    return Err(xml_validation_error(
                        "undeclared prepared XML attribute prefix",
                    ));
                }
            }
        } else {
            None
        };
        expanded.try_reserve(1).map_err(allocation_error)?;
        if !expanded.insert((namespace, local_name.into_inner())) {
            return Err(xml_validation_error(
                "duplicate expanded prepared XML attribute name",
            ));
        }
    }
    Ok(projected)
}

fn lookup_namespace(namespaces: &NamespaceScopes<'_>, prefix: &str) -> Option<Namespace> {
    if prefix == "xml" {
        Some(Namespace::Xml)
    } else {
        namespaces.lookup(prefix)
    }
}

fn allocation_error(_: TryReserveError) -> Error {
    xml_validation_error("prepared XML position allocation failed")
}

fn prepared_qname(raw: &str, purpose: FragmentPurpose) -> Result<QName<'_>> {
    let name = match (purpose, raw.strip_prefix(':')) {
        (FragmentPurpose::Prepared, Some(local)) if !local.contains(':') => local,
        _ => raw,
    };
    validate_xml_qname(name)?;
    Ok(QName(name))
}

fn validate_prepared_instruction(target: &str, body: &str, purpose: FragmentPurpose) -> Result<()> {
    let mut name = target.chars();
    if !name
        .next()
        .is_some_and(|ch| ch == ':' || is_xml_name_start_char(ch))
        || (purpose == FragmentPurpose::RawXhtml
            && (target.eq_ignore_ascii_case("xml")
                || !name.all(|ch| ch == ':' || is_xml_name_char(ch))))
    {
        return Err(xml_validation_error("invalid XML instruction target"));
    }
    validate_xml_characters(body, &mut || Ok(()))
}

fn is_xml_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\r' | b'\n' | b'\t')
}

fn replaces_non_scalar(error: &quick_xml::Error) -> bool {
    matches!(
        error,
        quick_xml::Error::Escape(EscapeError::InvalidCharRef(
            ParseCharRefError::InvalidCodepoint(_)
        ))
    )
}

fn normalize_attribute<'xml>(
    attribute: &Attribute<'xml>,
    purpose: FragmentPurpose,
) -> Result<Cow<'xml, str>> {
    match attribute.normalized_value_with(XmlVersion::Implicit1_0, 1, resolve_xml_entity) {
        Ok(value) => Ok(value),
        Err(error) if purpose == FragmentPurpose::Prepared && replaces_non_scalar(&error) => {
            let mut input = String::new();
            input
                .try_reserve_exact(attribute.value.len())
                .map_err(allocation_error)?;
            for chunk in attribute.value.split_inclusive(';') {
                if let Some((literal, reference)) = chunk
                    .strip_suffix(';')
                    .and_then(|body| body.rsplit_once('&'))
                    && BytesRef::new(reference)
                        .resolve_char_ref()
                        .is_err_and(|error| replaces_non_scalar(&error))
                {
                    input.push_str(literal);
                    input.push('\u{fffd}');
                } else {
                    input.push_str(chunk);
                }
            }
            Attribute {
                key: attribute.key,
                value: Cow::Owned(input),
            }
            .normalized_value_with(XmlVersion::Implicit1_0, 1, resolve_xml_entity)
            .map_err(|error| xml_validation_error(error.to_string()))
        }
        Err(error) => Err(xml_validation_error(error.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write as _;

    fn assert_positions_match_dom(xml: &str) {
        let document = roxmltree::Document::parse(xml).unwrap();
        let mut actual = Vec::new();
        visit(xml, Some("style"), &mut |depth, event| {
            match event {
                FragmentEvent::Start(tag) => actual.push((
                    depth,
                    tag.local_name,
                    None,
                    tag.attribute.map(|attribute| {
                        (
                            attribute.range,
                            attribute.value_end,
                            attribute.value.into_owned(),
                        )
                    }),
                )),
                FragmentEvent::Text(range) => actual.push((depth, "", Some(range), None)),
                FragmentEvent::Other => actual.push((depth, "", None, None)),
                FragmentEvent::End(_) => {}
            }
            Ok(())
        })
        .unwrap();
        let expected: Vec<_> = document
            .root_element()
            .descendants()
            .map(|node| {
                let depth = node.ancestors().count() - 2;
                let attribute = node.attribute_node("style").map(|attribute| {
                    (
                        attribute.range(),
                        attribute.range_value().end,
                        attribute.value().to_owned(),
                    )
                });
                (
                    depth,
                    if node.is_element() {
                        node.tag_name().name()
                    } else {
                        ""
                    },
                    node.is_text().then(|| node.range()),
                    attribute,
                )
            })
            .collect();
        assert_eq!(actual, expected);
    }

    #[test]
    fn prepared_fragment_positions_match_the_dom_across_text_and_attributes() {
        assert_positions_match_dom(concat!(
            "\u{feff}<g xmlns='urn:outer' xmlns:x='urn:&#x78;'>",
            "<x:p x:style \t= '\r\né&amp;&#9;' style='other' xmlns:y='urn:y'>",
            "é&amp;文<![CDATA[tail]]>tail<!--gap-->before<?probe test?>",
            "<x:span style=''/><span style='&#xD800;&amp;&#1114112;'>&#xD800;</span><![CDATA[]]>after",
            "</x:p><p xmlns:x=''><x:span x:style='empty namespace'/></p>",
            "<x:span x:style='restored namespace'/><span :style='local style'/>",
            "</g>",
        ));
    }

    #[test]
    fn prepared_fragment_wide_tags_preserve_namespace_resolution() {
        const WIDTH: usize = 512;
        let uri = format!("urn:metadata:{}", "x".repeat(4_096));
        let mut tag = format!("<p0:g xmlns:m='{uri}'");
        for index in 0..WIDTH {
            write!(
                tag,
                " p{index}:style='{index}' m:field{index}='' xmlns:p{index}='urn:prefix:{index}'"
            )
            .unwrap();
        }
        assert_positions_match_dom(&format!("{tag}/>"));
        let duplicate = format!("{tag} xmlns:p0='urn:duplicate'/>");
        assert!(roxmltree::Document::parse(&duplicate).is_err());
        let error = visit(&duplicate, None, &mut |_, _| Ok(())).unwrap_err();
        assert!(error.to_string().contains("duplicate XML namespace prefix"));
    }

    #[test]
    fn prepared_fragment_interns_normalized_aliases_and_restores_shadowed_bindings() {
        let uri = format!("urn:metadata:{}", "x".repeat(4_096));
        let open = format!("<g xmlns:a='{uri}y' xmlns:b='{uri}&#121;'>");
        let children = concat!(
            "<p xmlns:a=''><a:span style='none' a:style='empty' b:style='outer'/></p>",
            "<a:span a:style='short' b:style='outer' xmlns:a='urn:shadow'/>",
            "<a:span b:style='alias' a:class='restored'/>",
        );
        assert_positions_match_dom(&format!("{open}{children}</g>"));
        let duplicate = format!("{open}{children}<a:span a:style='' b:style=''/></g>");
        assert!(roxmltree::Document::parse(&duplicate).is_err());
        let error = visit(&duplicate, Some("style"), &mut |_, _| Ok(())).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("duplicate expanded prepared XML attribute name")
        );
    }

    #[test]
    fn prepared_fragment_propagates_a_position_storage_failure() {
        let mut visited = 0;
        let error = visit("<g><p>text</p></g>", None, &mut |depth, _| {
            visited += 1;
            if depth == 1 {
                Vec::<u8>::new().try_reserve(usize::MAX)?;
            }
            Ok(())
        })
        .unwrap_err();
        assert_eq!(visited, 2);
        assert!(
            error
                .to_string()
                .contains("prepared XML position allocation failed")
        );
    }

    #[test]
    fn prepared_fragment_admits_the_whole_root_before_publishing_edits() {
        for xml in [
            "<g><p>ok</p><p>&unknown;</p></g>",
            "<g><p style='&nbsp;'>ok</p></g>",
            "<g><p>ok&</p></g>",
            "<g><p>ok]]></p></g>",
            "<g><p>ok&#0;</p></g>",
            "<g><p style='&#xD800;&nbsp;'/></g>",
            "<g><p style='&#xFFFE;'/></g>",
            "<g><p>ok\u{1}</p></g>",
            "<g><p style='literal<angle'/></g>",
            "<g><p a='one'b='two'/></g>",
            "<g><p a='one' a='two'/></g>",
            "<g><p xmlns:a='urn:x' xmlns:b='urn:&#120;' a:k='' b:k=''/></g>",
            "<g><p xmlns='http://www.w3.org/XML/1998/namespac&#101;'/></g>",
            "<g><xmlns:p/></g>",
            "<g><p xmlns:x='urn:x'/><x:p/></g>",
            "<g><p></p></g><p/>",
            "<g><p></g>",
            "<g><p></p>",
        ] {
            assert!(roxmltree::Document::parse(xml).is_err(), "{xml}");
            assert!(
                visit(xml, Some("style"), &mut |_, _| Ok(())).is_err(),
                "{xml}"
            );
        }
    }

    #[test]
    fn prepared_fragment_distinguishes_namespace_declarations_from_attributes() {
        let source = "<g xmlns='urn:outer' xmlns:m='urn:metadata' m:xmlns='urn:value'/>";
        visit(source, Some("xmlns"), &mut |_, event| {
            let FragmentEvent::Start(tag) = event else {
                panic!("expected the empty root");
            };
            assert_eq!(tag.attribute.unwrap().value, "urn:value");
            Ok(())
        })
        .unwrap();

        for invalid in [
            "<g xmlns='urn:a' xmlns='urn:b'/>",
            "<g xmlns:xmlns='urn:value'/>",
            "<g xmlns:xml='http://www.w3.org/XML/1998/namespace' xmlns:xml='http://www.w3.org/XML/1998/namespace'/>",
        ] {
            assert!(
                visit(invalid, None, &mut |_, _| Ok(())).is_err(),
                "{invalid}"
            );
        }
    }
}
