use std::borrow::Cow;

use merman_model::text::{decode_mermaid_entity_placeholders, is_xml_1_0_char};

/// Identifies the representation layer of an SVG URI attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MermaidSvgUriRepresentation {
    /// The value has already been parsed into a DOM attribute value.
    DomValue,
    /// The value still belongs to serialized SVG markup.
    SerializedSvg,
}

/// Selects Mermaid's final navigation cleanup behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MermaidNavigationSecurity {
    /// Match Mermaid's trusted `securityLevel: loose` output.
    Loose,
    /// Match Mermaid's DOMPurify-backed strict-like security levels.
    Sanitized,
    /// Match Mermaid v13's `securityLevel: stricter` (strictly relative URLs only).
    RelativeOnly,
}

impl MermaidNavigationSecurity {
    pub const fn from_security_level_loose(loose: bool) -> Self {
        if loose { Self::Loose } else { Self::Sanitized }
    }

    #[cfg(feature = "config")]
    pub const fn from_security_level(level: Option<&crate::config::SecurityLevel>) -> Self {
        match level {
            Some(crate::config::SecurityLevel::Loose) => Self::Loose,
            Some(crate::config::SecurityLevel::Stricter) => Self::RelativeOnly,
            _ => Self::Sanitized,
        }
    }

    pub const fn is_loose(self) -> bool {
        matches!(self, Self::Loose)
    }
}

/// A navigation URL serialized exactly once for insertion between SVG attribute quotes.
/// Immutable terminal storage has no spare capacity beyond its serialized byte length.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SerializedMermaidNavigationHref(Box<str>);

impl SerializedMermaidNavigationHref {
    pub fn as_serialized_str(&self) -> &str {
        &self.0
    }
}

/// An admitted navigation URL with an unescaped attribute value.
#[derive(Debug)]
pub struct ResolvedMermaidNavigationHref<'a> {
    value: Cow<'a, str>,
    loose_entity_source: Option<&'a str>,
}

impl ResolvedMermaidNavigationHref<'_> {
    pub fn as_str(&self) -> &str {
        &self.value
    }

    /// Serializes the admitted value, retaining Mermaid's original entity spelling in loose SVG.
    pub fn serialize_for_svg(&self) -> SerializedMermaidNavigationHref {
        let serialized = if let Some(source) = self.loose_entity_source {
            let escaped = serialize_svg_attribute_value(source);
            decode_mermaid_entity_placeholders(&escaped).into_owned()
        } else {
            serialize_svg_attribute_value(&self.value)
        };
        SerializedMermaidNavigationHref(serialized.into_boxed_str())
    }
}

/// Applies Mermaid's final renderer-created navigation transition.
///
/// Mermaid serializes its renderer DOM, restores `encodeEntities` placeholders, and then applies
/// DOMPurify for strict-like security levels. The returned value remains serialized markup so
/// renderers cannot accidentally validate or escape the wrong representation layer.
pub fn prepare_mermaid_navigation_href(
    value: &str,
    security: MermaidNavigationSecurity,
) -> Option<SerializedMermaidNavigationHref> {
    resolve_mermaid_navigation_href(value, security).map(|href| href.serialize_for_svg())
}

/// Resolves the attribute value as seen by a host after Mermaid's final navigation cleanup.
pub fn resolve_mermaid_navigation_href(
    value: &str,
    security: MermaidNavigationSecurity,
) -> Option<ResolvedMermaidNavigationHref<'_>> {
    if !value.chars().all(is_xml_1_0_char) {
        return None;
    }
    let loose = security == MermaidNavigationSecurity::Loose;
    if loose && !value.contains("ﬂ°") && !value.contains("¶ß") {
        return Some(ResolvedMermaidNavigationHref {
            value: Cow::Borrowed(value),
            loose_entity_source: None,
        });
    }
    let serialized_before_cleanup = serialize_svg_attribute_value(value);
    let cleaned_serialized = decode_mermaid_entity_placeholders(&serialized_before_cleanup);

    if loose {
        return Some(ResolvedMermaidNavigationHref {
            value: Cow::Owned(merman_markup::sanitize::decode_attr_html_entities(
                &cleaned_serialized,
            )),
            loose_entity_source: Some(value),
        });
    }

    let normalized_dom = admit_mermaid_svg_uri_attribute(
        cleaned_serialized.as_ref(),
        MermaidSvgUriRepresentation::SerializedSvg,
    )?;
    if security == MermaidNavigationSecurity::RelativeOnly
        && !merman_markup::is_relative_navigation_url(&normalized_dom)
    {
        return None;
    }
    Some(ResolvedMermaidNavigationHref {
        value: Cow::Owned(normalized_dom),
        loose_entity_source: None,
    })
}

/// Normalizes a URI attribute at a declared SVG representation boundary.
pub fn admit_mermaid_svg_uri_attribute(
    value: &str,
    representation: MermaidSvgUriRepresentation,
) -> Option<String> {
    match representation {
        MermaidSvgUriRepresentation::DomValue => {
            merman_markup::sanitize::dompurify_normalize_dom_uri_attribute(value)
        }
        MermaidSvgUriRepresentation::SerializedSvg => {
            merman_markup::sanitize::dompurify_normalize_serialized_uri_attribute(value)
        }
    }
}

/// Applies Mermaid's strict-like normalization to a renderer-created tooltip attribute.
pub fn normalize_mermaid_tooltip_attribute(value: &str) -> &str {
    merman_markup::sanitize::dompurify_normalize_dom_attribute_value("title", value)
}

fn serialize_svg_attribute_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            '\t' => out.push_str("&#9;"),
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{
        MermaidNavigationSecurity, MermaidSvgUriRepresentation, admit_mermaid_svg_uri_attribute,
        prepare_mermaid_navigation_href, resolve_mermaid_navigation_href,
    };

    fn strict(value: &str) -> Option<String> {
        prepare_mermaid_navigation_href(value, MermaidNavigationSecurity::Sanitized)
            .map(|href| href.as_serialized_str().to_string())
    }

    fn loose(value: &str) -> String {
        prepare_mermaid_navigation_href(value, MermaidNavigationSecurity::Loose)
            .expect("loose security preserves renderer-created navigation")
            .as_serialized_str()
            .to_string()
    }

    #[test]
    fn strict_security_runs_cleanup_before_uri_admission() {
        assert_eq!(strict("javascriptﬂ°colon¶ßalert(1)"), None);
        assert_eq!(strict("\u{FEFF}javascript:alert(1)"), None);
        assert_eq!(
            strict(" https://example.test/ticket "),
            Some("https://example.test/ticket".into())
        );
        assert_eq!(strict("   "), Some(String::new()));
    }

    #[test]
    fn strict_security_consumes_exactly_one_serialization_layer() {
        assert_eq!(
            strict("jav&#x61;script:ticket"),
            Some("jav&amp;#x61;script:ticket".into())
        );
        assert_eq!(
            strict("javascript&colon;ticket"),
            Some("javascript&amp;colon;ticket".into())
        );
        assert_eq!(strict("javascript:ticket"), None);
    }

    #[test]
    fn relative_only_security_rejects_schemes_and_encoded_external_urls() {
        let rel = |value: &str| {
            resolve_mermaid_navigation_href(value, MermaidNavigationSecurity::RelativeOnly)
                .map(|href| href.as_str().to_owned())
        };
        assert_eq!(rel("/docs/guide"), Some("/docs/guide".into()));
        assert_eq!(rel("./local?a=1#b"), Some("./local?a=1#b".into()));
        assert_eq!(rel("#anchor"), Some("#anchor".into()));
        assert_eq!(rel("   "), None);
        assert_eq!(rel("https://example.test/page"), None);
        assert_eq!(rel("//evil.example/path"), None);
        assert_eq!(rel(r"/\evil.example"), None);
        assert_eq!(rel("javascript:alert(1)"), None);
        assert_eq!(rel("javascriptﬂ°colon¶ßalert(1)"), None);
        assert_eq!(rel("httpsﬂ°#x3a¶ß//evil.example"), None);
        assert_eq!(rel("ﬂ°#x2f¶ßﬂ°#x2f¶ßevil.example"), None);
    }

    #[test]
    fn loose_security_stops_after_mermaid_cleanup() {
        assert_eq!(
            loose("javascriptﬂ°colon¶ßalert(1)"),
            "javascript&colon;alert(1)"
        );
        assert_eq!(loose("A&B"), "A&amp;B");
    }

    #[test]
    fn resolved_navigation_decodes_only_restored_entities() {
        let raw = "https://example.test/?a=1ﬂ°amp¶ßb=&amp;";
        for security in [
            MermaidNavigationSecurity::Sanitized,
            MermaidNavigationSecurity::Loose,
        ] {
            let href = resolve_mermaid_navigation_href(raw, security).unwrap();
            assert_eq!(href.as_str(), "https://example.test/?a=1&b=&amp;");
            assert_eq!(
                href.serialize_for_svg().as_serialized_str(),
                "https://example.test/?a=1&amp;b=&amp;amp;"
            );
        }
    }

    #[test]
    fn representation_kind_controls_entity_decoding() {
        assert_eq!(
            admit_mermaid_svg_uri_attribute(
                "javascript&amp;colon;ticket",
                MermaidSvgUriRepresentation::SerializedSvg,
            ),
            Some("javascript&colon;ticket".into())
        );
        assert_eq!(
            admit_mermaid_svg_uri_attribute(
                "javascript&amp;colon;ticket",
                MermaidSvgUriRepresentation::DomValue,
            ),
            Some("javascript&amp;colon;ticket".into())
        );
    }
}
