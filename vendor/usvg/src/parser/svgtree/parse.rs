// Copyright 2021 the Resvg Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use std::collections::{HashMap, HashSet};

use roxmltree::Error;
use simplecss::Declaration;
use svgtypes::FontShorthand;

use super::{AId, Attribute, Document, EId, NodeData, NodeId, NodeKind, ShortRange, SvgNode};

const SVG_NS: &str = "http://www.w3.org/2000/svg";
const XLINK_NS: &str = "http://www.w3.org/1999/xlink";
const XML_NAMESPACE_NS: &str = "http://www.w3.org/XML/1998/namespace";

impl<'input> Document<'input> {
    /// Parses a [`Document`] from a [`roxmltree::Document`].
    pub fn parse_tree(
        xml: &roxmltree::Document<'input>,
        injected_stylesheet: Option<&'input str>,
        max_depth: u32,
    ) -> Result<Document<'input>, Error> {
        parse(xml, injected_stylesheet, max_depth)
    }

    pub(crate) fn append(&mut self, parent_id: NodeId, kind: NodeKind) -> NodeId {
        let new_child_id = NodeId::from(self.nodes.len());
        self.nodes.push(NodeData {
            parent: Some(parent_id),
            next_sibling: None,
            children: None,
            kind,
        });

        let last_child_id = self.nodes[parent_id.get_usize()].children.map(|(_, id)| id);

        if let Some(id) = last_child_id {
            self.nodes[id.get_usize()].next_sibling = Some(new_child_id);
        }

        self.nodes[parent_id.get_usize()].children = Some(
            if let Some((first_child_id, _)) = self.nodes[parent_id.get_usize()].children {
                (first_child_id, new_child_id)
            } else {
                (new_child_id, new_child_id)
            },
        );

        new_child_id
    }

    fn append_attribute(
        &mut self,
        name: AId,
        value: roxmltree::StringStorage<'input>,
        important: bool,
    ) {
        self.attrs.push(Attribute {
            name,
            value,
            important,
        });
    }
}

fn parse<'input>(
    xml: &roxmltree::Document<'input>,
    injected_stylesheet: Option<&'input str>,
    max_depth: u32,
) -> Result<Document<'input>, Error> {
    let mut doc = Document {
        nodes: Vec::new(),
        attrs: Vec::new(),
        links: HashMap::new(),
        circular_references: HashSet::new(),
    };

    // build a map of id -> node for resolve_href
    let mut id_map = HashMap::new();
    for node in xml.descendants() {
        if let Some(id) = node.attribute("id") {
            id_map.entry(id).or_insert(node);
        }
    }

    // Add a root node.
    doc.nodes.push(NodeData {
        parent: None,
        next_sibling: None,
        children: None,
        kind: NodeKind::Root,
    });

    let style_texts = style_texts(xml);
    let injected_stripped = injected_stylesheet.map(preprocess_css_for_usvg);
    let style_sheet = resolve_css(&style_texts, injected_stripped.as_deref());

    parse_xml_node_children(
        xml.root(),
        xml.root(),
        doc.root().id,
        &style_sheet,
        false,
        0,
        max_depth,
        &mut doc,
        &id_map,
    )?;

    // Check that the root element is `svg`.
    match doc.root().first_element_child() {
        Some(child) => {
            if child.tag_name() != Some(EId::Svg) {
                return Err(roxmltree::Error::NoRootNode);
            }
        }
        None => return Err(roxmltree::Error::NoRootNode),
    }

    let mut links = HashMap::new();
    for node in doc.descendants() {
        if let Some(id) = node.attribute::<&str>(AId::Id) {
            links.insert(id.to_string(), node.id);
        }
    }
    doc.links = links;

    doc.circular_references = find_circular_references(&doc);

    Ok(doc)
}

pub(crate) fn parse_tag_name(node: roxmltree::Node) -> Option<EId> {
    if !node.is_element() {
        return None;
    }

    if !matches!(node.tag_name().namespace(), None | Some(SVG_NS)) {
        return None;
    }

    EId::from_str(node.tag_name().name())
}

fn parse_xml_node_children<'input>(
    parent: roxmltree::Node<'_, 'input>,
    origin: roxmltree::Node,
    parent_id: NodeId,
    style_sheet: &IndexedStyleSheet<'_>,
    ignore_ids: bool,
    depth: u32,
    max_depth: u32,
    doc: &mut Document<'input>,
    id_map: &HashMap<&str, roxmltree::Node<'_, 'input>>,
) -> Result<(), Error> {
    for node in parent.children() {
        parse_xml_node(
            node,
            origin,
            parent_id,
            style_sheet,
            ignore_ids,
            depth,
            max_depth,
            doc,
            id_map,
        )?;
    }

    Ok(())
}

fn parse_xml_node<'input>(
    node: roxmltree::Node<'_, 'input>,
    origin: roxmltree::Node,
    parent_id: NodeId,
    style_sheet: &IndexedStyleSheet<'_>,
    ignore_ids: bool,
    depth: u32,
    max_depth: u32,
    doc: &mut Document<'input>,
    id_map: &HashMap<&str, roxmltree::Node<'_, 'input>>,
) -> Result<(), Error> {
    if depth > max_depth {
        return Err(Error::NodesLimitReached);
    }

    let mut tag_name = match parse_tag_name(node) {
        Some(id) => id,
        None => return Ok(()),
    };

    if tag_name == EId::Style {
        return Ok(());
    }

    // TODO: remove?
    // Treat links as groups.
    if tag_name == EId::A {
        tag_name = EId::G;
    }

    let node_id = parse_svg_element(node, parent_id, tag_name, style_sheet, ignore_ids, doc)?;
    if tag_name == EId::Text {
        super::text::parse_svg_text_element(node, node_id, style_sheet, doc)?;
    } else if tag_name == EId::Use {
        parse_svg_use_element(
            node,
            origin,
            node_id,
            style_sheet,
            depth + 1,
            max_depth,
            doc,
            id_map,
        )?;
    } else {
        parse_xml_node_children(
            node,
            origin,
            node_id,
            style_sheet,
            ignore_ids,
            depth + 1,
            max_depth,
            doc,
            id_map,
        )?;
    }

    Ok(())
}

pub(crate) fn parse_svg_element<'input>(
    xml_node: roxmltree::Node<'_, 'input>,
    parent_id: NodeId,
    tag_name: EId,
    style_sheet: &IndexedStyleSheet<'_>,
    ignore_ids: bool,
    doc: &mut Document<'input>,
) -> Result<NodeId, Error> {
    let attrs_start_idx = doc.attrs.len();
    let mut href_idx: Option<usize> = None;

    // Copy presentational attributes first.
    for attr in xml_node.attributes() {
        match attr.namespace() {
            None | Some(SVG_NS) | Some(XLINK_NS) | Some(XML_NAMESPACE_NS) => {}
            _ => continue,
        }

        let aid = if attr.namespace() == Some(XML_NAMESPACE_NS) && attr.name() == "lang" {
            AId::XmlLang
        } else {
            match AId::from_str(attr.name()) {
                Some(v) => v,
                None => continue,
            }
        };

        // During a `use` resolving, all `id` attributes must be ignored.
        // Otherwise we will get elements with duplicated id's.
        if ignore_ids && aid == AId::Id {
            continue;
        }

        // For some reason those properties are allowed only inside a `style` attribute and CSS.
        if matches!(
            aid,
            AId::MixBlendMode
                | AId::Isolation
                | AId::FontKerning
                | AId::FontFeatureSettings
                | AId::FontVariantNumeric
                | AId::MaskMode
        ) {
            continue;
        } else if aid == AId::ImageRendering
            && matches!(
                attr.value(),
                "smooth" | "high-quality" | "crisp-edges" | "pixelated"
            )
        {
            continue;
        }

        // SVG 2: when both `href` and `xlink:href` are present, the unprefixed
        // `href` takes precedence and the XLink one must be ignored, regardless
        // of their order in the source document.
        // https://www.w3.org/TR/SVG2/linking.html#XLinkRefAttrs
        if aid == AId::Href {
            let is_unprefixed = attr.namespace().is_none();
            let is_xlink = attr.namespace() == Some(XLINK_NS);
            if !is_unprefixed && !is_xlink {
                continue;
            }

            if let Some(idx) = href_idx {
                // An `href` was already stored. Only an unprefixed `href` is
                // allowed to override it; an `xlink:href` is ignored.
                if is_unprefixed {
                    doc.attrs[idx].value = attr.value_storage().clone();
                }
                continue;
            }
        }

        let added = append_attribute(
            parent_id,
            tag_name,
            aid,
            attr.value_storage().clone(),
            false,
            doc,
        );
        if added && aid == AId::Href {
            href_idx = Some(doc.attrs.len() - 1);
        }
    }

    let mut insert_attribute = |aid, value: roxmltree::StringStorage<'input>, important: bool| {
        // Check that attribute already exists.
        let idx = doc.attrs[attrs_start_idx..]
            .iter_mut()
            .position(|a| a.name == aid);

        // Append an attribute as usual.
        let added = append_attribute(parent_id, tag_name, aid, value, important, doc);

        // Check that attribute was actually added, because it could be skipped.
        if added {
            if let Some(idx) = idx {
                let last_idx = doc.attrs.len() - 1;
                let existing_idx = attrs_start_idx + idx;

                // See https://developer.mozilla.org/en-US/docs/Web/CSS/important
                // When a declaration is important, the order of precedence is reversed.
                // Declarations marked as important in the user-agent style sheets override
                // all important declarations in the user style sheets. Similarly, all important
                // declarations in the user style sheets override all important declarations in the
                // author's style sheets. Finally, all important declarations take precedence over
                // all animations.
                //
                // Which means:
                // 1) Existing is not important, new is not important -> swap
                // 2) Existing is important, new is not important -> don't swap
                // 3) Existing is not important, new is important -> swap
                // 4) Existing is important, new is important -> don't swap (since the order
                // is reversed, so existing important attributes take precedence over new
                // important attributes)
                let has_precedence = !doc.attrs[existing_idx].important;

                if has_precedence {
                    doc.attrs.swap(existing_idx, last_idx);
                }

                // Remove last.
                doc.attrs.pop();
            }
        }
    };

    // Apply CSS (indexed by rightmost compound selector, evaluated in exact sorted rule order).
    style_sheet.for_each_matching_rule(xml_node, |rule| {
        for declaration in &rule.declarations {
            write_declaration(
                declaration,
                roxmltree::StringStorage::new_owned,
                &mut insert_attribute,
            );
        }
    });

    // Split an unbound `style` attribute (ignore namespaced attributes like `xml:style` or `x:style`).
    if let Some(style) = xml_node
        .attributes()
        .find(|a| a.name() == "style" && a.namespace().is_none())
    {
        match style.value_storage() {
            roxmltree::StringStorage::Borrowed(value) => write_declarations(
                value,
                roxmltree::StringStorage::Borrowed,
                &mut insert_attribute,
            ),
            roxmltree::StringStorage::Owned(_) => write_declarations(
                style.value(),
                roxmltree::StringStorage::new_owned,
                &mut insert_attribute,
            ),
        }
    }

    if doc.nodes.len() > 1_000_000 {
        return Err(Error::NodesLimitReached);
    }

    let node_id = doc.append(
        parent_id,
        NodeKind::Element {
            tag_name,
            attributes: ShortRange::new(attrs_start_idx as u32, doc.attrs.len() as u32),
        },
    );

    Ok(node_id)
}

fn write_declarations<'a, 'input>(
    text: &'a str,
    storage: fn(&'a str) -> roxmltree::StringStorage<'input>,
    insert: &mut impl FnMut(AId, roxmltree::StringStorage<'input>, bool),
) {
    match strip_css_comments(text) {
        std::borrow::Cow::Borrowed(clean) => {
            for_each_css_declaration(clean, |declaration| {
                write_declaration(&declaration, storage, insert);
            });
        }
        std::borrow::Cow::Owned(clean) => {
            for_each_css_declaration(&clean, |declaration| {
                write_declaration(&declaration, roxmltree::StringStorage::new_owned, insert);
            });
        }
    }
}

fn write_declaration<'a, 'input>(
    declaration: &Declaration<'a>,
    storage: fn(&'a str) -> roxmltree::StringStorage<'input>,
    insert: &mut impl FnMut(AId, roxmltree::StringStorage<'input>, bool),
) {
    // TODO: perform XML attribute normalization
    let imp = declaration.important;
    let val = declaration.value;

    if declaration.name == "marker" {
        insert(AId::MarkerStart, storage(val), imp);
        insert(AId::MarkerMid, storage(val), imp);
        insert(AId::MarkerEnd, storage(val), imp);
    } else if declaration.name == "font" {
        if let Ok(shorthand) = FontShorthand::from_str(val) {
            // First we need to reset all values to their default.
            for (aid, value) in [
                (AId::FontStyle, "normal"),
                (AId::FontVariant, "normal"),
                (AId::FontWeight, "normal"),
                (AId::FontStretch, "normal"),
                (AId::LineHeight, "normal"),
                (AId::FontSizeAdjust, "none"),
                (AId::FontKerning, "auto"),
                (AId::FontFeatureSettings, "normal"),
                (AId::FontVariantCaps, "normal"),
                (AId::FontVariantLigatures, "normal"),
                (AId::FontVariantNumeric, "normal"),
                (AId::FontVariantEastAsian, "normal"),
                (AId::FontVariantPosition, "normal"),
            ] {
                insert(aid, roxmltree::StringStorage::Borrowed(value), imp);
            }

            // Then, we set the properties that have been declared.
            if let Some(s) = shorthand.font_stretch {
                insert(AId::FontStretch, storage(s), imp);
            }
            if let Some(s) = shorthand.font_weight {
                insert(AId::FontWeight, storage(s), imp);
            }
            if let Some(s) = shorthand.font_variant {
                insert(AId::FontVariant, storage(s), imp);
            }
            if let Some(s) = shorthand.font_style {
                insert(AId::FontStyle, storage(s), imp);
            }
            insert(AId::FontSize, storage(shorthand.font_size), imp);
            insert(AId::FontFamily, storage(shorthand.font_family), imp);
        } else {
            log::warn!(
                "Failed to parse {} value: '{}'",
                AId::Font,
                declaration.value
            );
        }
    } else if let Some(aid) = AId::from_str(declaration.name) {
        // Parse only the presentation attributes.
        if aid.is_presentation() {
            insert(aid, storage(val), imp);
        }
    }
}

fn append_attribute<'input>(
    parent_id: NodeId,
    tag_name: EId,
    aid: AId,
    value: roxmltree::StringStorage<'input>,
    important: bool,
    doc: &mut Document<'input>,
) -> bool {
    match aid {
        // The `style` attribute will be split into attributes, so we don't need it.
        AId::Style |
        // No need to copy a `class` attribute since CSS were already resolved.
        AId::Class => return false,
        _ => {}
    }

    // Ignore `xlink:href` on `tspan` (which was originally `tref` or `a`),
    // because we will convert `tref` into `tspan` anyway.
    if tag_name == EId::Tspan && aid == AId::Href {
        return false;
    }

    if aid.allows_inherit_value() && &*value == "inherit" {
        return resolve_inherit(parent_id, aid, doc);
    }

    doc.append_attribute(aid, value, important);
    true
}

fn resolve_inherit(parent_id: NodeId, aid: AId, doc: &mut Document) -> bool {
    if aid.is_inheritable() {
        // Inheritable attributes can inherit a value from an any ancestor.
        let node_id = doc
            .get(parent_id)
            .ancestors()
            .find(|n| n.has_attribute(aid))
            .map(|n| n.id);
        if let Some(node_id) = node_id {
            if let Some(attr) = doc
                .get(node_id)
                .attributes()
                .iter()
                .find(|a| a.name == aid)
                .cloned()
            {
                doc.attrs.push(Attribute {
                    name: aid,
                    value: attr.value,
                    important: attr.important,
                });

                return true;
            }
        }
    } else {
        // Non-inheritable attributes can inherit a value only from a direct parent.
        if let Some(attr) = doc
            .get(parent_id)
            .attributes()
            .iter()
            .find(|a| a.name == aid)
            .cloned()
        {
            doc.attrs.push(Attribute {
                name: aid,
                value: attr.value,
                important: attr.important,
            });

            return true;
        }
    }

    // Fallback to a default value if possible.
    let value = match aid {
        AId::ImageRendering | AId::ShapeRendering | AId::TextRendering => "auto",

        AId::ClipPath
        | AId::Filter
        | AId::MarkerEnd
        | AId::MarkerMid
        | AId::MarkerStart
        | AId::Mask
        | AId::Stroke
        | AId::StrokeDasharray
        | AId::TextDecoration => "none",

        AId::FontStretch
        | AId::FontStyle
        | AId::FontVariant
        | AId::FontWeight
        | AId::LetterSpacing
        | AId::WordSpacing => "normal",

        AId::Fill | AId::FloodColor | AId::StopColor => "black",

        AId::FillOpacity
        | AId::FloodOpacity
        | AId::Opacity
        | AId::StopOpacity
        | AId::StrokeOpacity => "1",

        AId::ClipRule | AId::FillRule => "nonzero",

        AId::BaselineShift => "baseline",
        AId::ColorInterpolationFilters => "linearRGB",
        AId::Direction => "ltr",
        AId::Display => "inline",
        AId::FontSize => "medium",
        AId::Overflow => "visible",
        AId::StrokeDashoffset => "0",
        AId::StrokeLinecap => "butt",
        AId::StrokeLinejoin => "miter",
        AId::StrokeMiterlimit => "4",
        AId::StrokeWidth => "1",
        AId::TextAnchor => "start",
        AId::Visibility => "visible",
        AId::WritingMode => "lr-tb",
        _ => return false,
    };

    doc.append_attribute(aid, roxmltree::StringStorage::Borrowed(value), false);
    true
}

fn resolve_href<'a, 'input: 'a>(
    node: roxmltree::Node<'a, 'input>,
    id_map: &HashMap<&str, roxmltree::Node<'a, 'input>>,
) -> Option<roxmltree::Node<'a, 'input>> {
    // See the comment in `parse_svg_element` about `href` precedence.
    //
    // Note: `roxmltree::Node::attribute("href")` matches by local name only and
    // would return whichever `href`/`xlink:href` comes first, so we have to
    // filter by namespace explicitly.
    let link_value = node
        .attributes()
        .find(|a| a.name() == "href" && a.namespace().is_none())
        .or_else(|| {
            node.attributes()
                .find(|a| a.name() == "href" && a.namespace() == Some(XLINK_NS))
        })
        .map(|a| a.value())?;

    let link_id = svgtypes::IRI::from_str(link_value).ok()?.0;

    id_map.get(link_id).copied()
}

fn parse_svg_use_element<'input>(
    node: roxmltree::Node<'_, 'input>,
    origin: roxmltree::Node,
    parent_id: NodeId,
    style_sheet: &IndexedStyleSheet<'_>,
    depth: u32,
    max_depth: u32,
    doc: &mut Document<'input>,
    id_map: &HashMap<&str, roxmltree::Node<'_, 'input>>,
) -> Result<(), Error> {
    let link = match resolve_href(node, id_map) {
        Some(v) => v,
        None => return Ok(()),
    };

    if link == node || link == origin {
        log::warn!(
            "Recursive 'use' detected. '{}' will be skipped.",
            node.attribute((SVG_NS, "id")).unwrap_or_default()
        );
        return Ok(());
    }

    // Make sure we're linked to an SVG element.
    if parse_tag_name(link).is_none() {
        return Ok(());
    }

    // Check that none of the linked node's children reference current `use` node
    // via other `use` node.
    //
    // Example:
    // <g id="g1">
    //     <use xlink:href="#use1" id="use2"/>
    // </g>
    // <use xlink:href="#g1" id="use1"/>
    //
    // `use2` should be removed.
    //
    // Also, child should not reference its parent:
    // <g id="g1">
    //     <use xlink:href="#g1" id="use1"/>
    // </g>
    //
    // `use1` should be removed.
    let mut is_recursive = false;
    for link_child in link
        .descendants()
        .skip(1)
        .filter(|n| n.has_tag_name((SVG_NS, "use")))
    {
        if let Some(link2) = resolve_href(link_child, id_map) {
            if link2 == node || link2 == link {
                is_recursive = true;
                break;
            }
        }
    }

    if is_recursive {
        log::warn!(
            "Recursive 'use' detected. '{}' will be skipped.",
            node.attribute((SVG_NS, "id")).unwrap_or_default()
        );
        return Ok(());
    }

    parse_xml_node(
        link,
        node,
        parent_id,
        style_sheet,
        true,
        depth + 1,
        max_depth,
        doc,
        id_map,
    )
}

/// The child text content of each CSS `style` element (SVG or unbound namespace only),
/// preprocessed with a CSS3 string-, escape-, comment-, and delimiter-aware scanner.
fn style_texts(xml: &roxmltree::Document) -> Vec<String> {
    xml.descendants()
        .filter(|n| parse_tag_name(*n) == Some(EId::Style))
        .filter(|n| {
            n.attribute("type")
                .is_none_or(|t| t.is_empty() || t.eq_ignore_ascii_case("text/css"))
        })
        .map(|n| {
            let raw: String = n
                .children()
                .filter(|c| c.is_text())
                .filter_map(|c| c.text())
                .collect();
            preprocess_css_for_usvg(&raw).into_owned()
        })
        .collect()
}

#[inline]
fn is_css_whitespace(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0c)
}

#[inline]
fn is_css_newline(b: u8) -> bool {
    matches!(b, b'\n' | b'\r' | 0x0c)
}

#[inline]
fn is_css_ident_start_byte(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b >= 0x80
}

#[inline]
fn is_css_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b >= 0x80
}

/// Decodes a valid CSS3 escape sequence starting at `bytes[i] == b'\\'` per CSS Syntax Level 3
/// §4.3.7. Returns `None` if `\` is immediately followed by an unescaped newline (not a valid
/// escape outside string literals).
#[inline]
fn decode_css_escape(css: &str, bytes: &[u8], i: usize) -> Option<(char, usize)> {
    let len = bytes.len();
    let next = i + 1;
    if next >= len {
        return Some(('\u{FFFD}', len));
    }
    if is_css_newline(bytes[next]) {
        return None;
    }
    if bytes[next].is_ascii_hexdigit() {
        let mut val = 0u32;
        let mut j = next;
        let max_end = (next + 6).min(len);
        while j < max_end && bytes[j].is_ascii_hexdigit() {
            let digit = match bytes[j] {
                b'0'..=b'9' => u32::from(bytes[j] - b'0'),
                b'a'..=b'f' => u32::from(bytes[j] - b'a' + 10),
                b'A'..=b'F' => u32::from(bytes[j] - b'A' + 10),
                _ => unreachable!(),
            };
            val = (val << 4) | digit;
            j += 1;
        }
        if j < len {
            if bytes[j] == b'\r' && j + 1 < len && bytes[j + 1] == b'\n' {
                j += 2;
            } else if is_css_whitespace(bytes[j]) {
                j += 1;
            }
        }
        let ch = if val == 0 || val > 0x10_FFFF || (0xD800..=0xDFFF).contains(&val) {
            '\u{FFFD}'
        } else {
            char::from_u32(val).unwrap_or('\u{FFFD}')
        };
        return Some((ch, j));
    }
    let ch = css[next..].chars().next().unwrap_or('\u{FFFD}');
    Some((ch, next + ch.len_utf8()))
}

/// Advances past a CSS backslash escape inside a string literal (supporting both line
/// continuations and CSS3 hex escapes) starting at `bytes[i] == b'\\'`.
#[inline]
fn scan_css_escape_in_string(css: &str, bytes: &[u8], i: usize) -> usize {
    let len = bytes.len();
    let next = i + 1;
    if next >= len {
        return len;
    }
    if bytes[next] == b'\r' && next + 1 < len && bytes[next + 1] == b'\n' {
        return next + 2;
    }
    if is_css_newline(bytes[next]) {
        return next + 1;
    }
    decode_css_escape(css, bytes, i).map_or(next + 1, |(_, end)| end)
}

#[inline]
fn starts_css_ident(bytes: &[u8], pos: usize) -> bool {
    let len = bytes.len();
    if pos >= len {
        return false;
    }
    let b = bytes[pos];
    if is_css_ident_start_byte(b) {
        return true;
    }
    if b == b'\\' {
        return pos + 1 >= len || !is_css_newline(bytes[pos + 1]);
    }
    if b == b'-' {
        let next = pos + 1;
        if next >= len {
            return false;
        }
        let nb = bytes[next];
        if nb == b'-' || is_css_ident_start_byte(nb) {
            return true;
        }
        if nb == b'\\' {
            return next + 1 >= len || !is_css_newline(bytes[next + 1]);
        }
    }
    false
}

/// Consumes a CSS3 ident sequence starting at `start`, decoding up to 4 characters on the stack
/// so exact 3-character `"url"` (including escapes like `\75rl` or `\75 rl`) can be detected
/// with zero heap allocation.
#[inline]
fn scan_css_ident_chars(css: &str, bytes: &[u8], start: usize) -> (usize, [char; 4], u8) {
    let len = bytes.len();
    let mut i = start;
    let mut chars = ['\0'; 4];
    let mut count = 0u8;
    while i < len {
        let b = bytes[i];
        if b == b'\\' {
            let Some((ch, next)) = decode_css_escape(css, bytes, i) else {
                break;
            };
            if (count as usize) < 4 {
                chars[count as usize] = ch;
            }
            count = count.saturating_add(1).min(4);
            i = next;
        } else if is_css_ident_byte(b) {
            let (ch, next) = if b < 0x80 {
                (b as char, i + 1)
            } else {
                let c = css[i..].chars().next().unwrap_or('\u{FFFD}');
                (c, i + c.len_utf8())
            };
            if (count as usize) < 4 {
                chars[count as usize] = ch;
            }
            count = count.saturating_add(1).min(4);
            i = next;
        } else {
            break;
        }
    }
    (i, chars, count)
}

/// Consumes an atomic CSS3 unquoted `<url-token>` (or `<bad-url-token>` remnant per CSS Syntax
/// Level 3 §4.3.6 and §4.3.14) starting immediately after `url(`. Returns `None` if the first
/// non-whitespace byte is `"` or `'` (a quoted `url("...")` `<function-token>`).
#[inline]
fn scan_css_unquoted_url_body(css: &str, bytes: &[u8], after_lparen: usize) -> Option<usize> {
    let len = bytes.len();
    let mut i = after_lparen;
    while i < len && is_css_whitespace(bytes[i]) {
        i += 1;
    }
    if i < len && (bytes[i] == b'"' || bytes[i] == b'\'') {
        return None;
    }
    while i < len {
        let b = bytes[i];
        if b == b')' {
            return Some(i + 1);
        }
        if b == b'\\' {
            if let Some((_, next)) = decode_css_escape(css, bytes, i) {
                i = next;
                continue;
            }
        }
        i += 1;
    }
    Some(len)
}

/// Consumes a CSS3 ident-like, hash (`#ident`), at-keyword (`@ident` when `allow_at_keyword`),
/// or number/dimension token starting at `start`, treating any unquoted `url(...)` (including
/// `URL(...)` and escaped forms like `\75rl(...)`) as an atomic `<url-token>`.
#[inline]
fn scan_css_ident_or_unquoted_url(
    css: &str,
    bytes: &[u8],
    start: usize,
    allow_at_keyword: bool,
) -> Option<usize> {
    let len = bytes.len();
    let b = bytes[start];

    if b == b'#' {
        let next = start + 1;
        if next < len
            && (is_css_ident_byte(bytes[next])
                || (bytes[next] == b'\\' && (next + 1 >= len || !is_css_newline(bytes[next + 1]))))
        {
            let (end, _, _) = scan_css_ident_chars(css, bytes, next);
            return Some(end);
        }
        return None;
    }

    if b == b'@' && allow_at_keyword {
        if starts_css_ident(bytes, start + 1) {
            let (end, _, _) = scan_css_ident_chars(css, bytes, start + 1);
            return Some(end);
        }
        return None;
    }

    if b.is_ascii_digit() || (b == b'.' && start + 1 < len && bytes[start + 1].is_ascii_digit()) {
        let mut i = if b == b'.' { start + 1 } else { start };
        while i < len && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i + 1 < len && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
            i += 2;
            while i < len && bytes[i].is_ascii_digit() {
                i += 1;
            }
        }
        if i < len && matches!(bytes[i], b'e' | b'E') {
            let exp_digit = if i + 1 < len && matches!(bytes[i + 1], b'+' | b'-') {
                i + 2
            } else {
                i + 1
            };
            if exp_digit < len && bytes[exp_digit].is_ascii_digit() {
                i = exp_digit + 1;
                while i < len && bytes[i].is_ascii_digit() {
                    i += 1;
                }
            }
        }
        if starts_css_ident(bytes, i) {
            let (end, _, _) = scan_css_ident_chars(css, bytes, i);
            return Some(end);
        }
        return Some(i);
    }

    if starts_css_ident(bytes, start) {
        let (end, chars, count) = scan_css_ident_chars(css, bytes, start);
        if count == 3
            && chars[0].eq_ignore_ascii_case(&'u')
            && chars[1].eq_ignore_ascii_case(&'r')
            && chars[2].eq_ignore_ascii_case(&'l')
            && bytes.get(end) == Some(&b'(')
        {
            if let Some(url_end) = scan_css_unquoted_url_body(css, bytes, end + 1) {
                return Some(url_end);
            }
        }
        return Some(end);
    }

    None
}

/// Advances past a CSS string literal starting at `bytes[start]` (`"` or `'`), handling
/// consecutive backslash escapes accurately (e.g. `"\\"`) and terminating on unescaped newlines
/// per CSS3.
#[inline]
fn scan_css_string(css: &str, bytes: &[u8], start: usize) -> usize {
    let quote = bytes[start];
    let len = bytes.len();
    let mut i = start + 1;
    while i < len {
        let c = bytes[i];
        if c == b'\\' {
            i = scan_css_escape_in_string(css, bytes, i);
            continue;
        }
        if c == quote {
            return i + 1;
        }
        if is_css_newline(c) {
            // Unescaped newline ends a CSS bad-string token without consuming the newline.
            return i;
        }
        i += 1;
    }
    len
}

/// Advances past a CSS `/* ... */` comment starting at `bytes[start..start+2] == b"/*"`.
#[inline]
fn scan_css_comment(bytes: &[u8], start: usize) -> usize {
    let len = bytes.len();
    let mut i = start + 2;
    while i < len {
        if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
            return i + 2;
        }
        i += 1;
    }
    len
}

/// Strips `/* ... */` comments outside strings, escapes, and atomic unquoted `<url-token>`s,
/// replacing each comment with a single space so adjacent tokens cannot merge.
fn strip_css_comments(css: &str) -> std::borrow::Cow<'_, str> {
    if !css.contains("/*") {
        return std::borrow::Cow::Borrowed(css);
    }

    let bytes = css.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0usize;
    let mut chunk_start = 0usize;

    while i < len {
        let b = bytes[i];
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            out.push_str(&css[chunk_start..i]);
            out.push(' ');
            i = scan_css_comment(bytes, i);
            chunk_start = i;
            continue;
        }
        if b == b'"' || b == b'\'' {
            i = scan_css_string(css, bytes, i);
            continue;
        }
        if let Some(next) = scan_css_ident_or_unquoted_url(css, bytes, i, true) {
            i = next;
            continue;
        }
        i += 1;
    }

    if chunk_start < len {
        out.push_str(&css[chunk_start..len]);
    }
    std::borrow::Cow::Owned(out)
}

/// Strips top-level CSS `@`-rules and all `/* ... */` comments outside strings, escapes, and
/// atomic unquoted `<url-token>`s using CSS Syntax Level 3 tokenization rules.
fn preprocess_css_for_usvg(css: &str) -> std::borrow::Cow<'_, str> {
    if !css.as_bytes().contains(&b'@') && !css.contains("/*") {
        return std::borrow::Cow::Borrowed(css);
    }

    let bytes = css.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0usize;
    let mut chunk_start = 0usize;
    let mut delim_stack: Vec<u8> = Vec::new();
    let mut in_at_rule = false;
    let mut saw_at_block = false;
    let mut at_stack: Vec<u8> = Vec::new();

    while i < len {
        let b = bytes[i];

        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let comment_end = scan_css_comment(bytes, i);
            if !in_at_rule {
                out.push_str(&css[chunk_start..i]);
                if !delim_stack.is_empty() {
                    out.push(' ');
                } else {
                    let is_ident = |byte: u8| {
                        byte.is_ascii_alphanumeric()
                            || byte == b'-'
                            || byte == b'_'
                            || !byte.is_ascii()
                    };
                    if i > 0
                        && is_ident(bytes[i - 1])
                        && comment_end < len
                        && is_ident(bytes[comment_end])
                    {
                        // Prevent adjacent identifiers from fusing without fabricating a combinator.
                        out.push('/');
                    }
                }
                chunk_start = comment_end;
            }
            i = comment_end;
            continue;
        }

        if b == b'"' || b == b'\'' {
            i = scan_css_string(css, bytes, i);
            continue;
        }

        let allow_at_keyword = in_at_rule || !delim_stack.is_empty();
        if let Some(next) = scan_css_ident_or_unquoted_url(css, bytes, i, allow_at_keyword) {
            i = next;
            continue;
        }

        if in_at_rule {
            match b {
                b';' if at_stack.is_empty() && !saw_at_block => {
                    in_at_rule = false;
                    out.push(' ');
                    i += 1;
                    chunk_start = i;
                }
                b'{' => {
                    if at_stack.is_empty() {
                        saw_at_block = true;
                    }
                    at_stack.push(b'}');
                    i += 1;
                }
                b'(' => {
                    at_stack.push(b')');
                    i += 1;
                }
                b'[' => {
                    at_stack.push(b']');
                    i += 1;
                }
                b'}' | b')' | b']' => {
                    if at_stack.last() == Some(&b) {
                        at_stack.pop();
                        if saw_at_block && at_stack.is_empty() {
                            in_at_rule = false;
                            saw_at_block = false;
                            out.push(' ');
                            i += 1;
                            chunk_start = i;
                            continue;
                        }
                    }
                    i += 1;
                }
                _ => {
                    i += 1;
                }
            }
            continue;
        }

        match b {
            b'@' if delim_stack.is_empty() => {
                out.push_str(&css[chunk_start..i]);
                in_at_rule = true;
                saw_at_block = false;
                at_stack.clear();
                i += 1;
            }
            b'{' => {
                delim_stack.push(b'}');
                i += 1;
            }
            b'(' => {
                delim_stack.push(b')');
                i += 1;
            }
            b'[' => {
                delim_stack.push(b']');
                i += 1;
            }
            b'}' | b')' | b']' => {
                if delim_stack.last() == Some(&b) {
                    delim_stack.pop();
                }
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }

    if !in_at_rule && chunk_start < len {
        out.push_str(&css[chunk_start..len]);
    }

    std::borrow::Cow::Owned(out)
}

/// Validates that a single selector segment contains no CSS escapes, no unclosed strings or
/// brackets, and no top-level terminator characters (`/`, `,`, `{`, `}`, `;`) that would
/// cause `simplecss::Selector::parse` to silently truncate trailing tokens.
fn is_safe_simplecss_selector(sel: &str) -> bool {
    let bytes = sel.as_bytes();
    if bytes.is_empty() || bytes.contains(&b'\\') {
        return false;
    }
    let len = bytes.len();
    let mut i = 0usize;
    let mut stack: Vec<u8> = Vec::new();

    while i < len {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            let quote = b;
            let end = scan_css_string(sel, bytes, i);
            // Require a properly closed string inside attribute selectors.
            if end <= i + 1 || bytes[end - 1] != quote {
                return false;
            }
            i = end;
            continue;
        }
        match b {
            b'[' => stack.push(b']'),
            b'(' => stack.push(b')'),
            b']' | b')' => {
                if stack.last() != Some(&b) {
                    return false;
                }
                stack.pop();
            }
            b'/' | b',' | b'{' | b'}' | b';' if stack.is_empty() => {
                return false;
            }
            _ => {}
        }
        i += 1;
    }

    stack.is_empty()
}

/// Splits a CSS selector list on top-level `,` outside strings, escapes, atomic unquoted URLs,
/// `(...)`, and `[...]`.
fn for_each_selector_segment<'a>(prelude: &'a str, mut emit: impl FnMut(&'a str)) {
    let bytes = prelude.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut seg_start = 0usize;
    let mut stack: Vec<u8> = Vec::new();

    while i < len {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            i = scan_css_string(prelude, bytes, i);
            continue;
        }
        if let Some(next) = scan_css_ident_or_unquoted_url(prelude, bytes, i, true) {
            i = next;
            continue;
        }
        match b {
            b'(' => stack.push(b')'),
            b'[' => stack.push(b']'),
            b'{' => stack.push(b'}'),
            b')' | b']' | b'}' => {
                if stack.last() == Some(&b) {
                    stack.pop();
                }
            }
            b',' if stack.is_empty() => {
                emit(&prelude[seg_start..i]);
                seg_start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }

    if seg_start <= len {
        emit(&prelude[seg_start..len]);
    }
}

/// Splits a comment-free CSS declaration list on top-level `;` outside strings, escapes, atomic
/// unquoted URLs, and nested `(...)`/`[...]`/`{...}` blocks, then parses each
/// `name: value [!important]` pair.
fn for_each_css_declaration<'a>(text: &'a str, mut emit: impl FnMut(Declaration<'a>)) {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut seg_start = 0usize;
    let mut stack: Vec<u8> = Vec::new();

    while i < len {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            i = scan_css_string(text, bytes, i);
            continue;
        }
        if let Some(next) = scan_css_ident_or_unquoted_url(text, bytes, i, true) {
            i = next;
            continue;
        }
        match b {
            b'(' => stack.push(b')'),
            b'[' => stack.push(b']'),
            b'{' => stack.push(b'}'),
            b')' | b']' | b'}' => {
                if stack.last() == Some(&b) {
                    stack.pop();
                }
            }
            b';' if stack.is_empty() => {
                if let Some(decl) = parse_single_css_declaration(&text[seg_start..i]) {
                    emit(decl);
                }
                seg_start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }

    if seg_start < len {
        if let Some(decl) = parse_single_css_declaration(&text[seg_start..len]) {
            emit(decl);
        }
    }
}

fn parse_single_css_declaration<'a>(segment: &'a str) -> Option<Declaration<'a>> {
    let trimmed = segment.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Property name must precede the first `:` and contain only plain ASCII identifier bytes
    // (rejecting CSS escapes, quotes, or brackets in the property name).
    let colon_pos = trimmed.find(':')?;
    let name = trimmed[..colon_pos].trim();
    if name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }

    let raw_value = trimmed[colon_pos + 1..].trim();
    if raw_value.is_empty() {
        return None;
    }

    // Locate the last top-level `!` outside strings, escapes, atomic unquoted URLs, and nested
    // blocks to check for trailing `!important`.
    let bytes = raw_value.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut stack: Vec<u8> = Vec::new();
    let mut last_top_bang: Option<usize> = None;

    while i < len {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            i = scan_css_string(raw_value, bytes, i);
            continue;
        }
        if let Some(next) = scan_css_ident_or_unquoted_url(raw_value, bytes, i, true) {
            i = next;
            continue;
        }
        match b {
            b'(' => stack.push(b')'),
            b'[' => stack.push(b']'),
            b'{' => stack.push(b'}'),
            b')' | b']' | b'}' => {
                if stack.last() == Some(&b) {
                    stack.pop();
                }
            }
            b'!' if stack.is_empty() => {
                last_top_bang = Some(i);
            }
            _ => {}
        }
        i += 1;
    }

    let (value, important) = if let Some(bang_pos) = last_top_bang {
        let suffix = raw_value[bang_pos + 1..].trim();
        if suffix.eq_ignore_ascii_case("important") {
            (raw_value[..bang_pos].trim(), true)
        } else {
            return None;
        }
    } else {
        (raw_value, false)
    };

    if value.is_empty() {
        return None;
    }

    Some(Declaration {
        name,
        value,
        important,
    })
}

/// Parses a preprocessed (at-rule- and comment-free) CSS stylesheet into `simplecss::Rule`s
/// using strict CSS3 string, escape, and nested-delimiter boundaries instead of `simplecss`'s
/// byte-scanning error recovery.
fn parse_css_stylesheet_into<'a>(
    css: &'a str,
    rules: &mut Vec<(simplecss::Rule<'a>, RightmostSelectorKey<'a>)>,
) {
    let bytes = css.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= len {
            break;
        }

        // Scan selector prelude until a top-level `{` outside strings, escapes, atomic unquoted
        // URLs, `(...)`, and `[...]`.
        let prelude_start = i;
        let mut prelude_stack: Vec<u8> = Vec::new();
        let mut found_block = false;
        while i < len {
            let b = bytes[i];
            if b == b'"' || b == b'\'' {
                i = scan_css_string(css, bytes, i);
                continue;
            }
            if let Some(next) = scan_css_ident_or_unquoted_url(css, bytes, i, true) {
                i = next;
                continue;
            }
            match b {
                b'(' => {
                    prelude_stack.push(b')');
                    i += 1;
                }
                b'[' => {
                    prelude_stack.push(b']');
                    i += 1;
                }
                b')' | b']' => {
                    if prelude_stack.last() == Some(&b) {
                        prelude_stack.pop();
                    }
                    i += 1;
                }
                b'{' if prelude_stack.is_empty() => {
                    found_block = true;
                    break;
                }
                b';' | b'}' if prelude_stack.is_empty() => {
                    // Discard malformed statement or stray closing brace before any block.
                    i += 1;
                    break;
                }
                _ => {
                    i += 1;
                }
            }
        }

        if !found_block {
            continue;
        }

        let prelude = &css[prelude_start..i];
        let body_start = i + 1;
        i = body_start;

        // Scan declaration block until its matching top-level `}` outside strings, escapes,
        // atomic unquoted URLs, and nested `(...)`/`[...]`/`{...}`.
        let mut body_stack: Vec<u8> = vec![b'}'];
        let mut body_end = len;
        while i < len {
            let b = bytes[i];
            if b == b'"' || b == b'\'' {
                i = scan_css_string(css, bytes, i);
                continue;
            }
            if let Some(next) = scan_css_ident_or_unquoted_url(css, bytes, i, true) {
                i = next;
                continue;
            }
            match b {
                b'{' => body_stack.push(b'}'),
                b'(' => body_stack.push(b')'),
                b'[' => body_stack.push(b']'),
                b'}' | b')' | b']' => {
                    if body_stack.last() == Some(&b) {
                        body_stack.pop();
                        if body_stack.is_empty() {
                            body_end = i;
                            i += 1;
                            break;
                        }
                    }
                }
                _ => {}
            }
            i += 1;
        }

        // Only accept blocks that closed cleanly or hit EOF directly at top-level `{`
        // (matching CSS3 EOF block closure while rejecting unclosed inner `(` / `[`).
        if !body_stack.is_empty() && body_stack.as_slice() != [b'}'] {
            continue;
        }

        let body = &css[body_start..body_end];
        let mut declarations = Vec::new();
        for_each_css_declaration(body, |decl| declarations.push(decl));
        if declarations.is_empty() {
            continue;
        }

        for_each_selector_segment(prelude, |segment| {
            let trimmed = segment.trim();
            if !is_safe_simplecss_selector(trimmed) {
                return;
            }
            if let Some(selector) = simplecss::Selector::parse(trimmed) {
                rules.push((
                    simplecss::Rule {
                        selector,
                        declarations: declarations.clone(),
                    },
                    extract_rightmost_selector_key(trimmed),
                ));
            }
        });
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RightmostSelectorKey<'a> {
    Id(&'a str),
    Class(&'a str),
    Tag(&'a str),
    Universal,
}

pub(crate) struct IndexedStyleSheet<'a> {
    rules: Vec<simplecss::Rule<'a>>,
    by_id: HashMap<&'a str, Vec<usize>>,
    by_class: HashMap<&'a str, Vec<usize>>,
    by_tag: HashMap<&'a str, Vec<usize>>,
    universal: Vec<usize>,
}

impl<'a> IndexedStyleSheet<'a> {
    fn from_rules(mut entries: Vec<(simplecss::Rule<'a>, RightmostSelectorKey<'a>)>) -> Self {
        // Preserve simplecss specificity sorting order (stable sort keeps source order on ties).
        entries.sort_by_cached_key(|(rule, _)| rule.selector.specificity());

        let mut rules = Vec::with_capacity(entries.len());
        let mut by_id: HashMap<&'a str, Vec<usize>> = HashMap::new();
        let mut by_class: HashMap<&'a str, Vec<usize>> = HashMap::new();
        let mut by_tag: HashMap<&'a str, Vec<usize>> = HashMap::new();
        let mut universal = Vec::new();

        for (idx, (rule, key)) in entries.into_iter().enumerate() {
            rules.push(rule);
            match key {
                RightmostSelectorKey::Id(id) => by_id.entry(id).or_default().push(idx),
                RightmostSelectorKey::Class(cls) => by_class.entry(cls).or_default().push(idx),
                RightmostSelectorKey::Tag(tag) => by_tag.entry(tag).or_default().push(idx),
                RightmostSelectorKey::Universal => universal.push(idx),
            }
        }

        Self {
            rules,
            by_id,
            by_class,
            by_tag,
            universal,
        }
    }

    fn for_each_matching_rule(
        &self,
        xml_node: roxmltree::Node<'_, '_>,
        mut apply: impl FnMut(&simplecss::Rule<'a>),
    ) {
        if self.rules.is_empty() {
            return;
        }
        let mut id_slice: Option<&[usize]> = None;
        let mut tag_slice: Option<&[usize]> = None;
        let mut class_attr: Option<&str> = None;

        if !self.by_id.is_empty() || !self.by_class.is_empty() {
            for attr in xml_node.attributes() {
                if attr.namespace().is_some() {
                    continue;
                }
                if attr.name() == "id" && !self.by_id.is_empty() {
                    if let Some(bucket) = self.by_id.get(attr.value()) {
                        id_slice = Some(bucket.as_slice());
                    }
                } else if attr.name() == "class" && !self.by_class.is_empty() {
                    class_attr = Some(attr.value());
                }
            }
        }

        if !self.by_tag.is_empty() && matches!(xml_node.tag_name().namespace(), None | Some(SVG_NS))
        {
            if let Some(bucket) = self.by_tag.get(xml_node.tag_name().name()) {
                tag_slice = Some(bucket.as_slice());
            }
        }

        let univ_slice = (!self.universal.is_empty()).then_some(self.universal.as_slice());

        // Fast path: zero allocation when only a single bucket contributes candidates.
        // Deduplicate repeated class tokens before looking up buckets so a long repeated
        // `class="a a a ..."` attribute cannot amplify candidate memory.
        fn push_bucket<'b>(
            slice: &'b [usize],
            single_bucket: &mut Option<&'b [usize]>,
            candidates: &mut Vec<usize>,
            spilled: &mut bool,
        ) {
            if slice.is_empty() {
                return;
            }
            if !*spilled {
                if let Some(first) = *single_bucket {
                    candidates.reserve(first.len() + slice.len());
                    candidates.extend_from_slice(first);
                    candidates.extend_from_slice(slice);
                    *single_bucket = None;
                    *spilled = true;
                } else {
                    *single_bucket = Some(slice);
                }
            } else {
                candidates.extend_from_slice(slice);
            }
        }

        let mut single_bucket: Option<&[usize]> = None;
        let mut candidates: Vec<usize> = Vec::new();
        let mut spilled = false;

        for slice in [univ_slice, tag_slice, id_slice].into_iter().flatten() {
            push_bucket(slice, &mut single_bucket, &mut candidates, &mut spilled);
        }
        if let Some(classes) = class_attr {
            let mut inline_seen = [""; 8];
            let mut inline_len = 0usize;
            let mut overflow_seen: Option<std::collections::HashSet<&str>> = None;
            for cls in classes.split_ascii_whitespace() {
                let is_new = if let Some(seen) = overflow_seen.as_mut() {
                    seen.insert(cls)
                } else if inline_seen[..inline_len].contains(&cls) {
                    false
                } else if inline_len < inline_seen.len() {
                    inline_seen[inline_len] = cls;
                    inline_len += 1;
                    true
                } else {
                    let mut seen: std::collections::HashSet<&str> =
                        inline_seen.into_iter().collect();
                    let inserted = seen.insert(cls);
                    overflow_seen = Some(seen);
                    inserted
                };
                if is_new {
                    if let Some(bucket) = self.by_class.get(cls) {
                        push_bucket(
                            bucket.as_slice(),
                            &mut single_bucket,
                            &mut candidates,
                            &mut spilled,
                        );
                    }
                }
            }
        }

        if !spilled {
            let Some(indices) = single_bucket else {
                return;
            };
            let element = XmlNode(xml_node);
            for &idx in indices {
                let rule = &self.rules[idx];
                if rule.selector.matches(&element) {
                    apply(rule);
                }
            }
            return;
        }

        let element = XmlNode(xml_node);
        candidates.sort_unstable();
        candidates.dedup();
        for idx in candidates {
            let rule = &self.rules[idx];
            if rule.selector.matches(&element) {
                apply(rule);
            }
        }
    }
}

fn is_plain_css_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b'-'
}

fn is_plain_css_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

/// Conservatively extracts one mandatory `#id`, `.class`, or `tag` constraint from the
/// rightmost compound selector. Any selector with escapes, non-ASCII characters, or non-plain
/// syntax falls back to `Universal` so no matching rule can ever be skipped.
fn extract_rightmost_selector_key<'a>(selector: &'a str) -> RightmostSelectorKey<'a> {
    if selector.is_empty()
        || !selector.is_ascii()
        || selector.contains('\\')
        || selector.contains(',')
    {
        return RightmostSelectorKey::Universal;
    }
    let bytes = selector.as_bytes();
    let mut i = 0usize;
    let mut bracket_depth = 0usize;
    let mut paren_depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut rightmost_start = 0usize;

    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' | b'\'' => quote = Some(b),
            b'[' => bracket_depth += 1,
            b']' => bracket_depth = bracket_depth.saturating_sub(1),
            b'(' => paren_depth += 1,
            b')' => paren_depth = paren_depth.saturating_sub(1),
            b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' | b'>' | b'+' | b'~'
                if bracket_depth == 0 && paren_depth == 0 =>
            {
                rightmost_start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }

    if quote.is_some() || bracket_depth != 0 || paren_depth != 0 {
        return RightmostSelectorKey::Universal;
    }

    let compound = &selector[rightmost_start..];
    if compound.is_empty() {
        return RightmostSelectorKey::Universal;
    }
    let cbytes = compound.as_bytes();
    let mut pos = 0usize;
    let mut tag: Option<&'a str> = None;
    let mut class: Option<&'a str> = None;
    let mut id: Option<&'a str> = None;

    // Optional leading type selector (skip `*` and namespace-prefixed `ns|tag`).
    if is_plain_css_ident_start(cbytes[0]) {
        let start = 0usize;
        pos = 1;
        while pos < cbytes.len() && is_plain_css_ident_continue(cbytes[pos]) {
            pos += 1;
        }
        if cbytes.get(pos) == Some(&b'|') {
            return RightmostSelectorKey::Universal;
        }
        tag = Some(&compound[start..pos]);
    } else if cbytes[0] == b'*' {
        pos = 1;
        if cbytes.get(pos) == Some(&b'|') {
            return RightmostSelectorKey::Universal;
        }
    }

    let mut c_bracket = 0usize;
    let mut c_paren = 0usize;
    let mut c_quote: Option<u8> = None;
    while pos < cbytes.len() {
        let b = cbytes[pos];
        if let Some(q) = c_quote {
            if b == q {
                c_quote = None;
            }
            pos += 1;
            continue;
        }
        match b {
            b'"' | b'\'' => {
                c_quote = Some(b);
                pos += 1;
            }
            b'[' => {
                c_bracket += 1;
                pos += 1;
            }
            b']' => {
                c_bracket = c_bracket.saturating_sub(1);
                pos += 1;
            }
            b'(' => {
                c_paren += 1;
                pos += 1;
            }
            b')' => {
                c_paren = c_paren.saturating_sub(1);
                pos += 1;
            }
            b'#' if c_bracket == 0 && c_paren == 0 => {
                let start = pos + 1;
                let mut end = start;
                if end < cbytes.len() && is_plain_css_ident_start(cbytes[end]) {
                    end += 1;
                    while end < cbytes.len() && is_plain_css_ident_continue(cbytes[end]) {
                        end += 1;
                    }
                    if id.is_none() {
                        id = Some(&compound[start..end]);
                    }
                    pos = end;
                } else {
                    return RightmostSelectorKey::Universal;
                }
            }
            b'.' if c_bracket == 0 && c_paren == 0 => {
                let start = pos + 1;
                let mut end = start;
                if end < cbytes.len() && is_plain_css_ident_start(cbytes[end]) {
                    end += 1;
                    while end < cbytes.len() && is_plain_css_ident_continue(cbytes[end]) {
                        end += 1;
                    }
                    if class.is_none() {
                        class = Some(&compound[start..end]);
                    }
                    pos = end;
                } else {
                    return RightmostSelectorKey::Universal;
                }
            }
            _ => pos += 1,
        }
    }

    if let Some(id) = id {
        RightmostSelectorKey::Id(id)
    } else if let Some(class) = class {
        RightmostSelectorKey::Class(class)
    } else if let Some(tag) = tag {
        RightmostSelectorKey::Tag(tag)
    } else {
        RightmostSelectorKey::Universal
    }
}

fn resolve_css<'a>(
    style_texts: &'a [String],
    style_sheet: Option<&'a str>,
) -> IndexedStyleSheet<'a> {
    let mut rules = Vec::new();

    // Injected style sheets do not override internal ones (we mimic the logic of rsvg-convert),
    // so we need to parse it first.
    if let Some(style_sheet) = style_sheet {
        parse_css_stylesheet_into(style_sheet, &mut rules);
    }

    for text in style_texts {
        parse_css_stylesheet_into(text, &mut rules);
    }

    IndexedStyleSheet::from_rules(rules)
}

struct XmlNode<'a, 'input: 'a>(roxmltree::Node<'a, 'input>);

impl simplecss::Element for XmlNode<'_, '_> {
    fn parent_element(&self) -> Option<Self> {
        self.0.parent_element().map(XmlNode)
    }

    fn prev_sibling_element(&self) -> Option<Self> {
        self.0.prev_sibling_element().map(XmlNode)
    }

    fn has_local_name(&self, local_name: &str) -> bool {
        matches!(self.0.tag_name().namespace(), None | Some(SVG_NS))
            && self.0.tag_name().name() == local_name
    }

    fn attribute_matches(&self, local_name: &str, operator: simplecss::AttributeOperator) -> bool {
        self.0
            .attributes()
            .find(|a| a.name() == local_name && a.namespace().is_none())
            .is_some_and(|a| operator.matches(a.value()))
    }

    fn pseudo_class_matches(&self, class: simplecss::PseudoClass) -> bool {
        match class {
            simplecss::PseudoClass::FirstChild => self.prev_sibling_element().is_none(),
            // TODO: lang
            _ => false, // Since we are querying a static SVG we can ignore other pseudo-classes.
        }
    }
}

fn find_circular_references(doc: &Document) -> HashSet<(NodeId, AId)> {
    let mut search = CycleSearch::default();
    for node in doc.descendants().filter(|n| is_resource(*n)) {
        search.visit(node);
    }

    search.circular_references
}

#[derive(PartialEq)]
enum Visit {
    InProgress,
    Done,
}

#[derive(Default)]
struct CycleSearch {
    visits: HashMap<NodeId, Visit>,
    templates: HashMap<NodeId, NodeId>,
    chain: Vec<NodeId>,
    circular_references: HashSet<(NodeId, AId)>,
}

impl CycleSearch {
    fn visit(&mut self, node: SvgNode) {
        let node = self.with_content(node);
        if self.visits.contains_key(&node.id) {
            return;
        }

        self.visits.insert(node.id, Visit::InProgress);
        let mut stack = vec![(node.id, references(node).into_iter())];
        while let Some((node_id, references_left)) = stack.last_mut() {
            match references_left.next() {
                Some((user, aid, target)) => {
                    let content = self.with_content(target);
                    match self.visits.get(&content.id) {
                        Some(Visit::InProgress) => {
                            log::warn!(
                                "Circular reference to '{}' via '{}' ignored.",
                                target.element_id(),
                                aid
                            );
                            self.circular_references.insert((user.id, aid));
                        }
                        Some(Visit::Done) => {}
                        None => {
                            self.visits.insert(content.id, Visit::InProgress);
                            stack.push((content.id, references(content).into_iter()));
                        }
                    }
                }
                None => {
                    self.visits.insert(*node_id, Visit::Done);
                    stack.pop();
                }
            }
        }
    }

    /// Returns the first element in the `xlink:href` chain of a pattern or filter that has
    /// children, since its children are used instead. Elements sharing a template are resolved to
    /// the same element, so its content is only walked once, and results are cached along the
    /// chain.
    fn with_content<'a, 'input: 'a>(&mut self, node: SvgNode<'a, 'input>) -> SvgNode<'a, 'input> {
        if !matches!(node.tag_name(), Some(EId::Pattern | EId::Filter)) {
            return node;
        }

        let mut current = node;
        let content = loop {
            if let Some(id) = self.templates.get(&current.id) {
                break node.document().get(*id);
            }

            if current.has_children() {
                break current;
            }

            // Resolves to `node` until the chain is done, which also ends an `xlink:href` cycle.
            self.templates.insert(current.id, node.id);
            self.chain.push(current.id);
            match current.node_attribute(AId::Href) {
                Some(link) if link.tag_name() == node.tag_name() => current = link,
                _ => break node,
            }
        };

        for id in self.chain.drain(..) {
            self.templates.insert(id, content.id);
        }

        content
    }
}

type Reference<'a, 'input> = (SvgNode<'a, 'input>, AId, SvgNode<'a, 'input>);

/// Returns the references that are followed when rendering `node`,
/// as `(element that uses the reference, attribute, referenced element)`.
fn references<'a, 'input: 'a>(node: SvgNode<'a, 'input>) -> Vec<Reference<'a, 'input>> {
    let mut references = Vec::new();
    match node.tag_name() {
        // Masks, filters, paint servers and markers are ignored inside clip paths.
        Some(EId::ClipPath) => {
            push_link(node, AId::ClipPath, EId::ClipPath, &mut references);
            for_each_content_descendant(node, &mut |child| {
                push_link(child, AId::ClipPath, EId::ClipPath, &mut references)
            });
        }
        Some(EId::Mask) => {
            push_link(node, AId::Mask, EId::Mask, &mut references);
            for_each_content_descendant(node, &mut |child| push_references(child, &mut references));
        }
        Some(EId::Pattern) => {
            for_each_content_descendant(node, &mut |child| push_references(child, &mut references));
        }
        Some(EId::Filter) => {
            for child in node.descendants() {
                if child.tag_name() == Some(EId::FeImage) {
                    if let Some(link) = child.node_attribute(AId::Href) {
                        if link.tag_name().is_some_and(|tag| {
                            tag.is_graphic() || matches!(tag, EId::G | EId::Switch | EId::Svg)
                        }) {
                            references.push((child, AId::Href, link));
                        }
                    }
                }
            }
        }
        Some(EId::Marker) => {
            for_each_content_descendant(node, &mut |child| push_references(child, &mut references));
        }
        // An element referenced by `feImage`.
        _ => {
            push_references(node, &mut references);
            for_each_content_descendant(node, &mut |child| push_references(child, &mut references));
        }
    }

    references
}

/// Calls `f` for each displayed descendant of `node`, skipping nested resources and other
/// definitions. Those are only rendered where they are referenced, and resources are visited on
/// their own.
fn for_each_content_descendant<'a, 'input: 'a>(
    node: SvgNode<'a, 'input>,
    f: &mut impl FnMut(SvgNode<'a, 'input>),
) {
    for child in node.children() {
        // A `use` stores a copy of the `symbol` it references as its child.
        let is_definition = is_resource(child)
            || child.tag_name() == Some(EId::Defs)
            || (child.tag_name() == Some(EId::Symbol) && node.tag_name() != Some(EId::Use));
        let is_hidden = child.attribute(AId::Display) == Some("none");
        if !is_definition && !is_hidden {
            f(child);
            for_each_content_descendant(child, f);
        }
    }
}

fn is_resource(node: SvgNode) -> bool {
    matches!(
        node.tag_name(),
        Some(EId::ClipPath | EId::Mask | EId::Pattern | EId::Filter | EId::Marker)
    )
}

fn push_references<'a, 'input: 'a>(
    node: SvgNode<'a, 'input>,
    references: &mut Vec<Reference<'a, 'input>>,
) {
    if !node.is_element() {
        return;
    }

    push_link(node, AId::ClipPath, EId::ClipPath, references);
    push_link(node, AId::Mask, EId::Mask, references);

    if let Some(value) = node.attribute::<&str>(AId::Filter) {
        for filter in svgtypes::FilterValueListParser::from(value).flatten() {
            if let svgtypes::FilterValue::Url(id) = filter {
                if let Some(link) = node.document().element_by_id(id) {
                    if link.tag_name() == Some(EId::Filter) {
                        references.push((node, AId::Filter, link));
                    }
                }
            }
        }
    }

    // Paint and markers are inherited, so they have to be resolved like during conversion.
    for aid in [AId::Fill, AId::Stroke] {
        if let Some(value) = node.find_attribute::<&str>(aid) {
            if let Ok(svgtypes::Paint::FuncIRI(id, _)) = svgtypes::Paint::from_str(value) {
                if let Some(link) = node.document().element_by_id(id) {
                    if link.tag_name() == Some(EId::Pattern) {
                        references.push((node, aid, link));
                    }
                }
            }
        }
    }

    let is_shape = matches!(
        node.tag_name(),
        Some(
            EId::Rect
                | EId::Circle
                | EId::Ellipse
                | EId::Line
                | EId::Polyline
                | EId::Polygon
                | EId::Path
        )
    );
    // Markers are never drawn inside a clip path.
    if is_shape
        && !node
            .ancestors()
            .any(|n| n.tag_name() == Some(EId::ClipPath))
    {
        for aid in [AId::MarkerStart, AId::MarkerMid, AId::MarkerEnd] {
            if let Some(link) = node.find_attribute::<SvgNode>(aid) {
                if link.tag_name() == Some(EId::Marker) {
                    references.push((node, aid, link));
                }
            }
        }
    }
}

fn push_link<'a, 'input: 'a>(
    node: SvgNode<'a, 'input>,
    aid: AId,
    tag_name: EId,
    references: &mut Vec<Reference<'a, 'input>>,
) {
    if let Some(link) = node.node_attribute(aid) {
        if link.tag_name() == Some(tag_name) {
            references.push((node, aid, link));
        }
    }
}

#[cfg(test)]
mod css_index_tests {
    use super::*;

    #[test]
    fn indexed_stylesheet_matches_linear_scan_in_exact_order() {
        let css = r#"
            * { opacity: 0.9; }
            rect { fill: #111; }
            .node rect { fill: #222; }
            #root .node > rect.box { fill: #333; }
            #hero { stroke: #444; }
            .alpha.beta { stroke-width: 2; }
            .beta { stroke-width: 1; }
            [data-kind="edge"] { fill: none; }
            g > path:first-child { stroke: #555; }
            rect.box { fill: #666 !important; }
        "#;
        let svg = r#"
            <svg xmlns="http://www.w3.org/2000/svg" id="root">
                <g class="node">
                    <rect id="hero" class="box alpha beta" width="10" height="10"/>
                    <path data-kind="edge" d="M0 0 L10 10"/>
                </g>
                <g>
                    <path d="M0 0 L5 5"/>
                    <path class="beta" d="M1 1 L6 6"/>
                </g>
            </svg>
        "#;
        let doc = roxmltree::Document::parse(svg).unwrap();
        let style_texts = [css.to_string()];
        let sheet = resolve_css(&style_texts, None);

        for node in doc.descendants().filter(|n| n.is_element()) {
            let mut linear_ptrs = Vec::new();
            let element = XmlNode(node);
            for rule in &sheet.rules {
                if rule.selector.matches(&element) {
                    linear_ptrs.push(rule as *const simplecss::Rule<'_>);
                }
            }

            let mut indexed_ptrs = Vec::new();
            sheet.for_each_matching_rule(node, |rule| {
                indexed_ptrs.push(rule as *const simplecss::Rule<'_>);
            });

            assert_eq!(
                indexed_ptrs,
                linear_ptrs,
                "selector index mismatch on <{}> id={:?} class={:?}",
                node.tag_name().name(),
                node.attribute("id"),
                node.attribute("class"),
            );
        }
    }

    #[test]
    fn rightmost_selector_key_extracts_selectively_and_falls_back_safely() {
        assert_eq!(
            extract_rightmost_selector_key("#root .node rect.box"),
            RightmostSelectorKey::Class("box")
        );
        assert_eq!(
            extract_rightmost_selector_key("#root .node > rect"),
            RightmostSelectorKey::Tag("rect")
        );
        assert_eq!(
            extract_rightmost_selector_key("#root > g#hero.box"),
            RightmostSelectorKey::Id("hero")
        );
        assert_eq!(
            extract_rightmost_selector_key(".node [data-x=\"a.b\"]"),
            RightmostSelectorKey::Universal
        );
        assert_eq!(
            extract_rightmost_selector_key("*"),
            RightmostSelectorKey::Universal
        );
        assert_eq!(
            extract_rightmost_selector_key(".escaped\\:cls"),
            RightmostSelectorKey::Universal
        );
        assert_eq!(
            extract_rightmost_selector_key(".foo中文"),
            RightmostSelectorKey::Universal
        );
        assert_eq!(
            extract_rightmost_selector_key("#id_日本"),
            RightmostSelectorKey::Universal
        );
    }

    #[test]
    fn stylesheet_index_handles_unicode_selectors_and_repeated_classes() {
        let css = r#"
            .foo中文 { fill: #123456; }
            #id_日本 { stroke: #654321; }
            .dup { opacity: 0.5; }
        "#;
        let svg = r#"
            <svg xmlns="http://www.w3.org/2000/svg">
                <rect id="id_日本" class="foo中文 dup dup dup dup dup dup" width="10" height="10"/>
            </svg>
        "#;
        let doc = roxmltree::Document::parse(svg).unwrap();
        let style_texts = [css.to_string()];
        let sheet = resolve_css(&style_texts, None);
        let rect = doc
            .descendants()
            .find(|n| n.is_element() && n.tag_name().name() == "rect")
            .unwrap();

        let mut linear_ptrs = Vec::new();
        let element = XmlNode(rect);
        for rule in &sheet.rules {
            if rule.selector.matches(&element) {
                linear_ptrs.push(rule as *const simplecss::Rule<'_>);
            }
        }
        let mut indexed_ptrs = Vec::new();
        sheet.for_each_matching_rule(rect, |rule| {
            indexed_ptrs.push(rule as *const simplecss::Rule<'_>);
        });
        assert_eq!(indexed_ptrs.len(), 3);
        assert_eq!(indexed_ptrs, linear_ptrs);
    }
}
