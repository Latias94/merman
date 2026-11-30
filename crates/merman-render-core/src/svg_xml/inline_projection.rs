use super::{
    is_xml_name_char, is_xml_name_start_char, resolve_xml_reference_value,
    validate_xml_declaration, validate_xml_qname,
};
use crate::xml::is_xml_1_0_char;
use crate::xml_namespace::{XML_NAMESPACE, XMLNS_NAMESPACE};
use quick_xml::XmlVersion;
use quick_xml::escape::resolve_xml_entity;
use quick_xml::events::attributes::Attributes;
use quick_xml::events::{BytesRef, Event};
use quick_xml::name::{PrefixDeclaration, QName};
use quick_xml::reader::Reader;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::num::{NonZeroU32, NonZeroUsize};
use std::ops::Range;

type Namespace = NonZeroUsize;
type XmlResult<T> = Result<T, String>;

#[derive(Default)]
pub(crate) struct InlineXml<'xml> {
    elements: Vec<ElementFacts<'xml>>,
    attributes: Vec<AttributeFacts<'xml>>,
    namespaces: Vec<Cow<'xml, str>>,
    styles: Vec<Vec<Option<usize>>>,
    text: Vec<Cow<'xml, str>>,
    nodes_after_document_root: u32,
}

struct ElementFacts<'xml> {
    name: &'xml str,
    namespace: Option<Namespace>,
    attributes: Range<usize>,
    #[cfg(feature = "svg-animation")]
    parent: Option<usize>,
    #[cfg(feature = "svg-animation")]
    previous_element: Option<usize>,
    subtree_end: usize,
    #[cfg(feature = "svg-animation")]
    range: Range<usize>,
    first_non_whitespace_text: Option<NonZeroU32>,
    #[cfg(any(feature = "svg-validation", feature = "svg-fallback"))]
    document_ordinal: u32,
    #[cfg(feature = "svg-validation")]
    style: Option<usize>,
}

struct AttributeFacts<'xml> {
    name: &'xml str,
    #[cfg(feature = "svg-animation")]
    namespace: Option<Namespace>,
    value: Cow<'xml, str>,
}

#[derive(Clone, Copy)]
pub(crate) struct InlineElement<'view, 'xml> {
    xml: &'view InlineXml<'xml>,
    index: usize,
}

pub(crate) struct InlineAttribute<'view> {
    pub(crate) name: &'view str,
    #[cfg(feature = "svg-animation")]
    pub(crate) namespace: Option<&'view str>,
    pub(crate) value: &'view str,
}

impl<'xml> InlineXml<'xml> {
    pub(crate) fn read(source: &'xml str, collect_styles: bool) -> XmlResult<Self> {
        Projection::default().read(source, collect_styles)
    }

    fn element(&self, index: usize) -> InlineElement<'_, 'xml> {
        InlineElement { xml: self, index }
    }

    pub(crate) fn root(&self) -> InlineElement<'_, 'xml> {
        self.element(0)
    }

    pub(crate) fn elements(&self) -> impl ExactSizeIterator<Item = InlineElement<'_, 'xml>> {
        (0..self.elements.len()).map(|index| self.element(index))
    }

    pub(crate) fn len(&self) -> usize {
        self.elements.len()
    }

    #[cfg(any(feature = "svg-validation", feature = "svg-fallback"))]
    pub(crate) fn last_document_ordinal(&self) -> usize {
        self.nodes_after_document_root as usize
    }

    fn namespace(&self, namespace: Option<Namespace>) -> Option<&str> {
        namespace.map(|id| self.namespaces[id.get() - 1].as_ref())
    }
}

impl<'view, 'xml> InlineElement<'view, 'xml> {
    fn facts(self) -> &'view ElementFacts<'xml> {
        &self.xml.elements[self.index]
    }

    pub(crate) fn index(self) -> usize {
        self.index
    }

    #[cfg(any(feature = "svg-validation", feature = "svg-fallback"))]
    pub(crate) fn document_ordinal(self) -> usize {
        self.facts().document_ordinal as usize
    }

    pub(crate) fn name(self) -> &'xml str {
        self.facts().name
    }

    pub(crate) fn namespace(self) -> Option<&'view str> {
        self.xml.namespace(self.facts().namespace)
    }

    pub(crate) fn attributes(self) -> impl ExactSizeIterator<Item = InlineAttribute<'view>> {
        let xml = self.xml;
        xml.attributes[self.facts().attributes.clone()]
            .iter()
            .map(|attribute| InlineAttribute {
                name: attribute.name,
                #[cfg(feature = "svg-animation")]
                namespace: xml.namespace(attribute.namespace),
                value: attribute.value.as_ref(),
            })
    }

    #[cfg(feature = "svg-validation")]
    pub(crate) fn attribute(self, namespace: Option<&str>, name: &str) -> Option<&'view str> {
        self.attributes()
            .find(|attribute| attribute.namespace == namespace && attribute.name == name)
            .map(|attribute| attribute.value)
    }

    pub(crate) fn first_attribute_with_local_name(self, name: &str) -> Option<&'view str> {
        self.attributes()
            .find(|attribute| attribute.name == name)
            .map(|attribute| attribute.value)
    }

    #[cfg(feature = "svg-animation")]
    pub(crate) fn parent(self) -> Option<Self> {
        self.facts().parent.map(|index| self.xml.element(index))
    }

    #[cfg(feature = "svg-animation")]
    pub(crate) fn previous_element(self) -> Option<Self> {
        self.facts()
            .previous_element
            .map(|index| self.xml.element(index))
    }

    pub(crate) fn child_elements(self) -> impl Iterator<Item = Self> {
        let mut next = self.index + 1;
        let end = self.facts().subtree_end;
        std::iter::from_fn(move || {
            if next >= end {
                return None;
            }
            let child = self.xml.element(next);
            next = child.facts().subtree_end;
            Some(child)
        })
    }

    #[cfg(feature = "svg-animation")]
    pub(crate) fn has_non_whitespace_text(self) -> bool {
        self.facts().first_non_whitespace_text.is_some()
    }

    #[cfg(feature = "svg-fallback")]
    pub(crate) fn first_non_whitespace_text_ordinal(self) -> Option<usize> {
        self.facts()
            .first_non_whitespace_text
            .map(|ordinal| ordinal.get() as usize)
    }

    #[cfg(feature = "svg-animation")]
    pub(crate) fn range(self) -> Range<usize> {
        self.facts().range.clone()
    }

    #[cfg(feature = "svg-validation")]
    pub(crate) fn style_children(self) -> impl Iterator<Item = Option<&'view str>> {
        self.facts()
            .style
            .into_iter()
            .flat_map(move |style| self.xml.styles[style].iter())
            .map(move |child| child.map(|text| self.xml.text[text].as_ref()))
    }
}

type StyleSlot = (usize, usize);

struct OpenElement {
    index: usize,
    namespace_scope: usize,
    #[cfg(feature = "svg-animation")]
    last_child: Option<usize>,
    style: Option<usize>,
    outer_style_slot: Option<StyleSlot>,
    text_run: Option<usize>,
}

#[derive(Default)]
struct Projection<'xml> {
    xml: InlineXml<'xml>,
    open: Vec<OpenElement>,
    active_namespaces: HashMap<&'xml str, Namespace>,
    shadowed_namespaces: Vec<(&'xml str, Option<Namespace>)>,
    uri_ids: HashMap<Cow<'xml, str>, Namespace>,
    declared_namespaces: HashSet<(&'xml str, Option<Namespace>)>,
    pending_attributes: Vec<(&'xml str, &'xml str, Cow<'xml, str>)>,
    seen_attributes: HashSet<(Option<Namespace>, &'xml str)>,
    pending_text: Option<Range<usize>>,
    adjoining_text: bool,
}

impl<'xml> Projection<'xml> {
    fn read(mut self, source: &'xml str, collect_styles: bool) -> XmlResult<InlineXml<'xml>> {
        let mut reader = Reader::from_str(source);
        reader.config_mut().enable_all_checks(true);
        let bom = if source.starts_with('\u{feff}') { 3 } else { 0 };
        loop {
            let start = bom + reader.buffer_position() as usize;
            let event = reader.read_event().map_err(|error| error.to_string())?;
            let end = bom + reader.buffer_position() as usize;
            if !matches!(event, Event::Text(_) | Event::GeneralRef(_)) {
                self.finish_text(source)?;
            }
            if !matches!(
                event,
                Event::Text(_) | Event::GeneralRef(_) | Event::CData(_)
            ) {
                self.adjoining_text = false;
            }
            let raw = source.get(start..end).ok_or("invalid XML token range")?;
            let empty = matches!(event, Event::Empty(_));
            match event {
                Event::Start(tag) | Event::Empty(tag) => {
                    let body = raw
                        .strip_prefix('<')
                        .and_then(|raw| raw.strip_suffix(if empty { "/>" } else { ">" }))
                        .ok_or("invalid XML start tag")?;
                    self.start(
                        body,
                        tag.name().as_ref().len(),
                        start..end,
                        empty,
                        collect_styles,
                    )?;
                }
                Event::End(_) => {
                    let frame = self.open.pop().ok_or("unmatched XML end tag")?;
                    let subtree_end = self.xml.len();
                    let element = &mut self.xml.elements[frame.index];
                    element.subtree_end = subtree_end;
                    #[cfg(feature = "svg-animation")]
                    {
                        element.range.end = end;
                    }
                    self.restore(frame.namespace_scope);
                }
                Event::Text(_) => {
                    if raw.contains("]]>") || !raw.chars().all(is_xml_1_0_char) {
                        return Err("invalid XML character data".into());
                    }
                    if self.open.is_empty() {
                        if !raw.bytes().all(is_xml_whitespace) {
                            return Err("text outside the XML root".into());
                        }
                    } else if !raw.is_empty() {
                        self.observe_text(start..end, !raw.trim().is_empty())?;
                    }
                }
                Event::GeneralRef(reference) => {
                    if self.open.is_empty() {
                        return Err("character reference outside the XML root".into());
                    }
                    let value = resolve_xml_reference_value(&reference)?;
                    self.observe_text(start..end, !value.is_whitespace())?;
                }
                Event::CData(_) => {
                    let text = raw
                        .strip_prefix("<![CDATA[")
                        .and_then(|raw| raw.strip_suffix("]]>"))
                        .ok_or("invalid XML CDATA range")?;
                    if self.open.is_empty() || !text.chars().all(is_xml_1_0_char) {
                        return Err("invalid XML CDATA".into());
                    }
                    self.record_text(!text.trim().is_empty())?;
                    if self.retains_text() {
                        self.append_text(normalize_text(text, false)?);
                    }
                }
                Event::Comment(_) => {
                    let text = raw
                        .strip_prefix("<!--")
                        .and_then(|raw| raw.strip_suffix("-->"))
                        .ok_or("invalid XML comment range")?;
                    if !text.chars().all(is_xml_1_0_char) {
                        return Err("invalid XML comment".into());
                    }
                    self.record_separator()?;
                }
                Event::Decl(declaration) => {
                    if start != bom {
                        return Err("misplaced XML declaration".into());
                    }
                    validate_xml_declaration(&declaration).map_err(|error| error.to_string())?;
                    let body = raw
                        .strip_prefix("<?")
                        .and_then(|raw| raw.strip_suffix("?>"))
                        .ok_or("invalid XML declaration range")?;
                    for attribute in separated_attributes(body, 3) {
                        attribute?;
                    }
                }
                Event::PI(instruction) => {
                    let target = instruction.target();
                    if target.eq_ignore_ascii_case("xml") {
                        return Err("reserved XML processing instruction target".into());
                    }
                    let mut target_chars = target.chars();
                    if !target_chars
                        .next()
                        .is_some_and(|ch| ch == ':' || is_xml_name_start_char(ch))
                        || !target_chars.all(|ch| ch == ':' || is_xml_name_char(ch))
                        || !instruction.content().chars().all(is_xml_1_0_char)
                    {
                        return Err("invalid XML processing instruction".into());
                    }
                    self.record_separator()?;
                }
                Event::DocType(_) => return Err("XML with DTD detected".into()),
                Event::Eof => break,
            }
        }
        if self.xml.elements.is_empty() || !self.open.is_empty() {
            return Err("missing or unclosed XML root".into());
        }
        self.xml.namespaces = vec![Cow::Borrowed(""); self.uri_ids.len()];
        for (uri, id) in self.uri_ids {
            self.xml.namespaces[id.get() - 1] = uri;
        }
        Ok(self.xml)
    }

    fn start(
        &mut self,
        body: &'xml str,
        name_len: usize,
        range: Range<usize>,
        empty: bool,
        collect_styles: bool,
    ) -> XmlResult<()> {
        #[cfg(not(feature = "svg-animation"))]
        let _ = range;
        if self.open.is_empty() && !self.xml.elements.is_empty() {
            return Err("more than one XML root".into());
        }
        let qualified = body.get(..name_len).ok_or("invalid XML name range")?;
        validate_xml_qname(qualified).map_err(|error| error.to_string())?;
        let namespace_scope = self.shadowed_namespaces.len();
        for attribute in separated_attributes(body, name_len) {
            let (key, value) = attribute?;
            match QName(key).as_namespace_binding() {
                Some(PrefixDeclaration::Named(prefix)) => {
                    if prefix == "xmlns"
                        || value.is_empty()
                        || value == XMLNS_NAMESPACE
                        || (prefix == "xml") != (value == XML_NAMESPACE)
                    {
                        return Err("invalid XML namespace prefix binding".into());
                    }
                    if prefix != "xml" {
                        let namespace = self.declare_namespace(prefix, value)?;
                        self.bind(prefix, namespace);
                    }
                }
                Some(PrefixDeclaration::Default) => {
                    if matches!(value.as_ref(), XML_NAMESPACE | XMLNS_NAMESPACE) {
                        return Err("invalid reserved XML default namespace".into());
                    }
                    let namespace = self.declare_namespace("", value)?;
                    self.bind("", namespace);
                }
                None => {
                    let (prefix, name) = split_name(key);
                    self.pending_attributes.push((prefix, name, value));
                }
            }
        }

        let (prefix, name) = split_name(qualified);
        let namespace = self.resolve(prefix)?;
        let attributes_start = self.xml.attributes.len();
        if attributes_start.saturating_add(self.pending_attributes.len()) >= u32::MAX as usize {
            return Err("more than 2^32 attributes were parsed".into());
        }
        self.seen_attributes.clear();
        for (prefix, name, value) in self.pending_attributes.drain(..) {
            let namespace = match prefix {
                "" => None,
                "xml" => Some(intern(&mut self.uri_ids, Cow::Borrowed(XML_NAMESPACE))),
                prefix => Some(
                    *self
                        .active_namespaces
                        .get(prefix)
                        .ok_or("unbound XML attribute prefix")?,
                ),
            };
            if namespace.is_some() && !self.seen_attributes.insert((namespace, name)) {
                return Err("attributes must have unique normalized expanded names".into());
            }
            self.xml.attributes.push(AttributeFacts {
                name,
                #[cfg(feature = "svg-animation")]
                namespace,
                value,
            });
        }

        self.count_node()?;
        let index = self.xml.len();
        #[cfg(feature = "svg-animation")]
        let mut parent = None;
        #[cfg(feature = "svg-animation")]
        let mut previous_element = None;
        let mut outer_style_slot = None;
        if let Some(frame) = self.open.last_mut() {
            #[cfg(feature = "svg-animation")]
            {
                parent = Some(frame.index);
                previous_element = frame.last_child.replace(index);
            }
            frame.text_run = None;
            frame.outer_style_slot = None;
            if let Some(style) = frame.style {
                let slot = self.xml.styles[style].len();
                self.xml.styles[style].push(None);
                outer_style_slot = Some((style, slot));
            }
        }
        let style = (collect_styles && name.eq_ignore_ascii_case("style")).then(|| {
            let index = self.xml.styles.len();
            self.xml.styles.push(Vec::new());
            index
        });
        self.xml.elements.push(ElementFacts {
            name,
            namespace,
            attributes: attributes_start..self.xml.attributes.len(),
            #[cfg(feature = "svg-animation")]
            parent,
            #[cfg(feature = "svg-animation")]
            previous_element,
            subtree_end: index + 1,
            #[cfg(feature = "svg-animation")]
            range,
            first_non_whitespace_text: None,
            #[cfg(any(feature = "svg-validation", feature = "svg-fallback"))]
            document_ordinal: self.xml.nodes_after_document_root,
            #[cfg(feature = "svg-validation")]
            style,
        });
        if empty {
            self.restore(namespace_scope);
        } else {
            self.open.push(OpenElement {
                index,
                namespace_scope,
                #[cfg(feature = "svg-animation")]
                last_child: None,
                style,
                outer_style_slot,
                text_run: None,
            });
        }
        Ok(())
    }

    fn declare_namespace(
        &mut self,
        prefix: &'xml str,
        uri: Cow<'xml, str>,
    ) -> XmlResult<Option<Namespace>> {
        let namespace = (!uri.is_empty()).then(|| intern(&mut self.uri_ids, uri));
        self.declared_namespaces.insert((prefix, namespace));
        if self.declared_namespaces.len() > u16::MAX as usize {
            return Err("more than 2^16 unique namespaces were parsed".into());
        }
        Ok(namespace)
    }

    fn bind(&mut self, prefix: &'xml str, namespace: Option<Namespace>) {
        let previous = if let Some(namespace) = namespace {
            self.active_namespaces.insert(prefix, namespace)
        } else {
            self.active_namespaces.remove(prefix)
        };
        self.shadowed_namespaces.push((prefix, previous));
    }

    fn restore(&mut self, scope: usize) {
        for (prefix, previous) in self.shadowed_namespaces.drain(scope..).rev() {
            if let Some(namespace) = previous {
                self.active_namespaces.insert(prefix, namespace);
            } else {
                self.active_namespaces.remove(prefix);
            }
        }
    }

    fn resolve(&mut self, prefix: &str) -> XmlResult<Option<Namespace>> {
        if prefix == "xml" {
            return Ok(Some(intern(
                &mut self.uri_ids,
                Cow::Borrowed(XML_NAMESPACE),
            )));
        }
        let namespace = self.active_namespaces.get(prefix).copied();
        if prefix.is_empty() || namespace.is_some() {
            Ok(namespace)
        } else {
            Err(format!("unbound or reserved XML element prefix {prefix:?}"))
        }
    }

    fn count_node(&mut self) -> XmlResult<()> {
        self.xml.nodes_after_document_root = self
            .xml
            .nodes_after_document_root
            .checked_add(1)
            .filter(|&count| count < u32::MAX)
            .ok_or("nodes limit reached")?;
        Ok(())
    }

    fn record_separator(&mut self) -> XmlResult<()> {
        self.count_node()?;
        if let Some(frame) = self.open.last_mut() {
            frame.text_run = None;
            frame.outer_style_slot = None;
            if let Some(style) = frame.style {
                self.xml.styles[style].push(None);
            }
        }
        Ok(())
    }

    fn record_text(&mut self, non_whitespace: bool) -> XmlResult<()> {
        if !self.adjoining_text {
            self.count_node()?;
            self.adjoining_text = true;
        }
        if non_whitespace && let Some(frame) = self.open.last() {
            let first_text = &mut self.xml.elements[frame.index].first_non_whitespace_text;
            *first_text = first_text.or(NonZeroU32::new(self.xml.nodes_after_document_root));
        }
        Ok(())
    }

    fn retains_text(&self) -> bool {
        self.open.last().is_some_and(|frame| {
            frame.style.is_some() || frame.outer_style_slot.is_some() || frame.text_run.is_some()
        })
    }

    fn observe_text(&mut self, range: Range<usize>, non_whitespace: bool) -> XmlResult<()> {
        self.record_text(non_whitespace)?;
        if self.retains_text() {
            if let Some(pending) = self.pending_text.as_mut() {
                pending.end = range.end;
            } else {
                self.pending_text = Some(range);
            }
        }
        Ok(())
    }

    fn finish_text(&mut self, source: &'xml str) -> XmlResult<()> {
        if let Some(range) = self.pending_text.take() {
            let value = normalize_text(&source[range], true)?;
            self.append_text(value);
        }
        Ok(())
    }

    fn append_text(&mut self, value: Cow<'xml, str>) {
        if let Some(frame) = self.open.last_mut() {
            if let Some(run) = frame.text_run {
                self.xml.text[run].to_mut().push_str(&value);
            } else {
                let run = self.xml.text.len();
                self.xml.text.push(value);
                if let Some(style) = frame.style {
                    self.xml.styles[style].push(Some(run));
                }
                if let Some((style, slot)) = frame.outer_style_slot.take() {
                    self.xml.styles[style][slot] = Some(run);
                }
                frame.text_run = Some(run);
            }
        }
    }
}

fn intern<'xml>(ids: &mut HashMap<Cow<'xml, str>, Namespace>, uri: Cow<'xml, str>) -> Namespace {
    let next = ids.len() + 1;
    *ids.entry(uri)
        .or_insert_with(|| NonZeroUsize::new(next).expect("namespace ids are one-based"))
}

fn split_name(qualified: &str) -> (&str, &str) {
    qualified.split_once(':').unwrap_or(("", qualified))
}

fn is_xml_whitespace(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r')
}

fn separated_attributes(
    body: &str,
    name_len: usize,
) -> impl Iterator<Item = XmlResult<(&str, Cow<'_, str>)>> {
    let mut previous_end = name_len;
    Attributes::new(body, name_len).map(move |attribute| {
        let attribute = attribute.map_err(|error| error.to_string())?;
        let name = attribute.key.into_inner();
        let offset = name.as_ptr() as usize - body.as_ptr() as usize;
        if offset <= previous_end {
            return Err("XML attributes must be separated by whitespace".into());
        }
        validate_xml_qname(name).map_err(|error| error.to_string())?;
        let Cow::Borrowed(raw) = attribute.value else {
            return Err("invalid XML attribute range".into());
        };
        previous_end = raw.as_ptr() as usize - body.as_ptr() as usize + raw.len() + 1;
        if raw.contains('<') {
            return Err("unexpected < in an XML attribute value".into());
        }
        let value =
            match attribute.normalized_value_with(XmlVersion::Implicit1_0, 1, resolve_xml_entity) {
                Ok(Cow::Borrowed(_)) => Cow::Borrowed(raw),
                Ok(Cow::Owned(value)) => Cow::Owned(value),
                Err(error) => return Err(error.to_string()),
            };
        if !value.chars().all(is_xml_1_0_char) {
            return Err("invalid XML attribute character".into());
        }
        Ok((name, value))
    })
}

fn normalize_text(value: &str, references: bool) -> XmlResult<Cow<'_, str>> {
    if !value.contains('\r') && (!references || !value.contains('&')) {
        return Ok(Cow::Borrowed(value));
    }
    let mut result = String::with_capacity(value.len());
    let mut tail = value;
    let mut after_reference = false;
    if references {
        while let Some((text, reference)) = tail.split_once('&') {
            if let Some(text) = text.strip_suffix('\r') {
                push_normalized_eols(&mut result, text);
                result.push('\r');
            } else {
                push_normalized_eols(&mut result, text);
            }
            let (reference, remaining) = reference
                .split_once(';')
                .ok_or("unclosed XML character reference")?;
            result.push(resolve_xml_reference_value(&BytesRef::new(reference))?);
            tail = remaining;
            after_reference = true;
        }
    }
    if after_reference && tail == "\r" {
        result.push('\r');
    } else {
        push_normalized_eols(&mut result, tail);
    }
    Ok(Cow::Owned(result))
}

fn push_normalized_eols(output: &mut String, text: &str) {
    let mut tail = text;
    while let Some((line, rest)) = tail.split_once('\r') {
        output.push_str(line);
        output.push('\n');
        tail = rest.strip_prefix('\n').unwrap_or(rest);
    }
    output.push_str(tail);
}

#[cfg(all(test, feature = "svg-validation"))]
mod tests {
    use super::*;

    #[test]
    fn normalized_expanded_names_use_the_whole_tag_and_restore_scope() {
        let source = concat!(
            r#"<svg><p:g p:href='different' href='plain' xmlns:p='urn:&#97;'>"#,
            r#"<p:path xmlns:p='urn:b'/><p:path/></p:g><path/></svg>"#,
        );
        let view = InlineXml::read(source, true).unwrap();
        let elements: Vec<_> = view.elements().collect();
        assert_eq!(elements[1].namespace(), Some("urn:a"));
        assert_eq!(
            elements[1].attribute(Some("urn:a"), "href"),
            Some("different")
        );
        assert_eq!(elements[1].attribute(None, "href"), Some("plain"));
        assert_eq!(elements[2].namespace(), Some("urn:b"));
        assert_eq!(elements[3].namespace(), Some("urn:a"));
        assert_eq!(elements[4].namespace(), None);
        assert_eq!(
            InlineXml::read(
                "<svg xmlns:p='urn:a' xmlns:q='urn:&#97;' p:href='one' q:href='two'/>",
                true
            )
            .err()
            .as_deref(),
            Some("attributes must have unique normalized expanded names")
        );
    }

    #[test]
    fn namespace_projection_distinguishes_attributes_undeclarations_and_builtin_prefixes() {
        let source = concat!(
            "<svg xmlns='urn:outer' xmlns:m='urn:metadata'>",
            "<g m:xmlns='urn:value'/><g xmlns=''><g/></g>",
            "<xml:tag xml:lang='en'/><g/></svg>",
        );
        let view = InlineXml::read(source, false).unwrap();
        let elements = view.elements().collect::<Vec<_>>();
        assert_eq!(elements[1].namespace(), Some("urn:outer"));
        assert_eq!(
            elements[1].attribute(Some("urn:metadata"), "xmlns"),
            Some("urn:value")
        );
        assert_eq!(elements[2].namespace(), None);
        assert_eq!(elements[3].namespace(), None);
        assert_eq!(elements[4].namespace(), Some(XML_NAMESPACE));
        assert_eq!(
            elements[4].attribute(Some(XML_NAMESPACE), "lang"),
            Some("en")
        );
        assert_eq!(elements[5].namespace(), Some("urn:outer"));

        for invalid in [
            "<svg><g m:xmlns='urn:value'/></svg>",
            "<svg xmlns:m=''/>",
            "<svg xmlns:xmlns='urn:value'/>",
        ] {
            assert!(InlineXml::read(invalid, false).is_err(), "{invalid}");
        }
    }

    #[test]
    fn xml_prolog_and_attribute_references_use_only_xml_grammar() {
        let view = InlineXml::read("<?xml\tversion='1.0'?>\n<svg id='a&amp;b'/>", false).unwrap();
        assert_eq!(view.root().attribute(None, "id"), Some("a&b"));
        for invalid in [
            "<?xml\tversion='1.1'?><svg/>",
            "<svg><?xml\tversion='1.0'?></svg>",
            "<svg><?XML version='1.0'?></svg>",
            "<svg id='&nbsp;'/>",
        ] {
            assert!(InlineXml::read(invalid, false).is_err(), "{invalid}");
        }
    }

    #[test]
    fn processing_instructions_accept_xml_names_and_opaque_data() {
        for instruction in [
            "<?p?>",
            "<?:?>",
            "<?:part::end?>",
            "<?\u{10000}\u{540d}9-.\u{b7}\u{301}\u{203f}?>",
            "<?xml-stylesheet\ttype='text/css' href='style.css'?>",
            "<?p\r\n<not-markup &unknown; \"?>",
        ] {
            let source = format!("<svg>{instruction}</svg>");
            assert!(InlineXml::read(&source, false).is_ok(), "{instruction:?}");
        }
    }

    #[test]
    fn processing_instructions_reject_invalid_names_and_data() {
        for instruction in [
            "<??>",
            "<?\ttarget?>",
            "<?1target?>",
            "<?\u{301}target?>",
            "<?target/name?>",
            "<?target=data?>",
            "<?target\u{a0}data?>",
            "<?target\u{f0000}?>",
            "<?target \u{1}?>",
        ] {
            let source = format!("<svg>{instruction}</svg>");
            assert_eq!(
                InlineXml::read(&source, false).err().as_deref(),
                Some("invalid XML processing instruction"),
                "{instruction:?}"
            );
        }

        for instruction in ["<?XML?>", "<?xMl\tdata?>"] {
            let source = format!("<svg>{instruction}</svg>");
            assert_eq!(
                InlineXml::read(&source, false).err().as_deref(),
                Some("reserved XML processing instruction target"),
                "{instruction:?}"
            );
        }
    }

    #[test]
    fn style_text_omits_xml_comments_but_retains_document_ordinals() {
        let source = "<svg><style>.note{fill:<!-- annotation -->blue;}</style><g/></svg>";
        let view = InlineXml::read(source, true).unwrap();
        let mut children = view.root().child_elements();
        let style = children.next().unwrap();
        assert_eq!(
            style.style_children().collect::<Vec<_>>(),
            [Some(".note{fill:"), None, Some("blue;}")],
        );
        assert_eq!(style.document_ordinal(), 2);
        assert_eq!(children.next().unwrap().document_ordinal(), 6);
    }

    #[test]
    fn style_consumes_legacy_direct_child_text_and_preserves_child_slots() {
        let source = concat!(
            "<svg><style>a\r&amp;\r<![CDATA[\r]]><!--comment\r\n--><g>child&#13;\r</g>",
            "<g><!--not the first text node-->ignored</g><style><![CDATA[]]>nested</style>",
            "</style></svg>",
        );
        let view = InlineXml::read(source, true).unwrap();
        let styles: Vec<_> = view
            .elements()
            .filter(|node| node.name() == "style")
            .map(|node| node.style_children().collect::<Vec<_>>())
            .collect();
        assert_eq!(
            styles,
            [
                vec![
                    Some("a\r&\r\n"),
                    None,
                    Some("child\r\r"),
                    None,
                    Some("nested")
                ],
                vec![Some("nested")]
            ]
        );
    }
}
