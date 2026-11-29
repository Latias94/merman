//! Text extraction from rendered XHTML label fragments.

use super::inline_html::measure_html_with_document_root;
use super::{TextMeasurer, TextMetrics, TextStyle, WrapMode};
use crate::svg_xml::prepared_fragment::{self, FragmentEvent};
use std::borrow::Cow;

/// Returns the rendered text when an XHTML label fragment is structurally plain.
///
/// Mermaid's HTML-label path always wraps ordinary inline text in one `<p>`. Parsing the
/// generated fragment lets callers preserve the host measurer's native precision for that common
/// case without guessing from Markdown punctuation. Any nested element, additional root node, or
/// malformed fragment remains on the structured HTML path.
/// Borrowed text is the literal content of one paragraph and needs no XML normalization.
pub fn mermaid_xhtml_label_plain_text(fragment: &str) -> Option<Cow<'_, str>> {
    if let Some(text) = fragment
        .strip_prefix("<p>")
        .and_then(|text| text.strip_suffix("</p>"))
    {
        // Printable XML text needs no entity decoding or newline normalization.
        if text
            .bytes()
            .all(|byte| (b' '..=b'~').contains(&byte) && !matches!(byte, b'<' | b'&' | b']'))
        {
            return Some(Cow::Borrowed(text));
        }
    }

    let wrapped = format!("<merman-fragment>{fragment}</merman-fragment>");
    let mut paragraph = false;
    let mut structured = false;
    let text = prepared_fragment::collect_text(&wrapped, &mut |depth, event| match event {
        FragmentEvent::Start(tag) if depth == 1 && !paragraph && tag.local_name == "p" => {
            paragraph = true;
        }
        FragmentEvent::Start(_) | FragmentEvent::Other if depth > 0 => {
            structured = true;
        }
        FragmentEvent::Text(_) if depth == 1 => {
            structured = true;
        }
        _ => {}
    })
    .ok()?;
    (paragraph && !structured).then_some(Cow::Owned(text))
}

pub fn mermaid_xhtml_label_text_content(fragment: &str) -> Option<String> {
    let wrapped = format!("<merman-fragment>{fragment}</merman-fragment>");
    prepared_fragment::collect_text(&wrapped, &mut |_, _| {}).ok()
}

pub fn measure_xhtml_label_fragment_with_terminal_fonts(
    measurer: &dyn TextMeasurer,
    fragment: &str,
    style: &TextStyle,
    max_width: Option<f64>,
    root_font_size: f64,
) -> TextMetrics {
    if fragment.starts_with("<p>")
        && let Some(plain) = mermaid_xhtml_label_plain_text(fragment)
        && !plain.contains('<')
    {
        return measurer.measure_wrapped(&plain, style, max_width, WrapMode::HtmlLike);
    }
    measure_html_with_document_root(measurer, fragment, style, max_width, root_font_size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xhtml_plain_text_is_decided_from_the_rendered_structure() {
        assert_eq!(
            mermaid_xhtml_label_plain_text(r#"<p>literal > "double" 'single'</p>"#).as_deref(),
            Some(r#"literal > "double" 'single'"#)
        );
        assert_eq!(
            mermaid_xhtml_label_plain_text("<p></p>").as_deref(),
            Some("")
        );
        assert_eq!(
            mermaid_xhtml_label_plain_text("<p>first\r\nsecond\rthird</p>").as_deref(),
            Some("first\nsecond\nthird")
        );
        assert_eq!(
            mermaid_xhtml_label_plain_text("<p>first]]>second</p>"),
            None
        );
        assert_eq!(
            mermaid_xhtml_label_plain_text("<p>first<!-- middle -->second</p>"),
            None
        );
        assert_eq!(
            mermaid_xhtml_label_plain_text("<p>Generic&lt;T&gt; driver_license</p>").as_deref(),
            Some("Generic<T> driver_license")
        );
        assert_eq!(
            mermaid_xhtml_label_plain_text("<p><a href='/'><code>Entity</code></a></p>"),
            None
        );
        assert_eq!(
            mermaid_xhtml_label_plain_text("<p>first<br/>second</p>"),
            None
        );
        assert_eq!(
            mermaid_xhtml_label_plain_text("<p>first</p><p>second</p>"),
            None
        );
        assert_eq!(
            mermaid_xhtml_label_text_content("<p><em>Result&lt;<strong>T</strong>&gt;</em></p>")
                .as_deref(),
            Some("Result<T>")
        );
    }

    #[test]
    fn xhtml_label_projection_matches_the_dom_oracle() {
        assert!(matches!(
            mermaid_xhtml_label_plain_text("<p>plain</p>"),
            Some(Cow::Borrowed("plain"))
        ));

        for fragment in [
            "",
            "<p/>",
            "<p a='&quot;'/>",
            "<p xmlns='urn:paragraph'>é😀</p>",
            "<prefix:p xmlns:prefix='urn:&#112;'>x</prefix:p>",
            "<p ignored:xmlns='urn:default'>x</p>",
            "<:p>legacy</p>",
            "<p>legacy</:p>",
            "<p><![CDATA[]]></p>",
            "<p>A\r\nB\rC&#13;\nD\r&amp;\r</p>",
            "<p>A\r&amp;\r\r<![CDATA[C\r\n<&\r]]>D&#x1F600;&#xD800;</p>",
            "<p>one<![CDATA[<&]]>two&#xD;three</p>",
            "<p>one<!-- gap -->two<?ordinary?x?>three</p>",
            "<p>one<?xml?>two<?xml\tdata?>three<?target!?>four</p>",
            "<p><b>a</b><br/>c</p><p>d</p>",
            "\n<p>x</p>",
            "<p>x</p><![CDATA[]]>",
            "<!--root child--><p>x</p>",
            "<p>x</p><!--tail--->",
            "<p>x</p>&unknown;",
            "<p>x</p>&",
            "<p>bad]]>data</p>",
            "<p>bad&#0;</p>",
            "<p>bad\u{1}</p>",
            "<p a='one'b='two'/>",
            "<p a='&unknown;'/>",
            "<p xmlns:x='urn:x' xmlns:y='urn:&#120;' x:a='' y:a=''/>",
            "<prefix:p/>",
            "<p>bad</:prefix:p>",
            "<p>bad</other>",
            "<p>bad<?xml version='1.0'?></p>",
            "<p>bad<!DOCTYPE x></p>",
        ] {
            let wrapped = format!("<merman-fragment>{fragment}</merman-fragment>");
            let document = roxmltree::Document::parse(&wrapped).ok();
            let plain = document.as_ref().and_then(|document| {
                let root = document.root_element();
                let mut children = root.children();
                let paragraph = children.next()?;
                if children.next().is_some()
                    || !paragraph.is_element()
                    || paragraph.tag_name().name() != "p"
                    || paragraph.children().any(|child| !child.is_text())
                {
                    return None;
                }
                Some(
                    paragraph
                        .children()
                        .filter_map(|child| child.text())
                        .collect::<String>(),
                )
            });
            let text = document.map(|document| {
                document
                    .root_element()
                    .descendants()
                    .filter_map(|node| node.text().filter(|_| node.is_text()))
                    .collect::<String>()
            });
            assert_eq!(
                mermaid_xhtml_label_plain_text(fragment).map(Cow::into_owned),
                plain,
                "plain choice for {fragment:?}"
            );
            assert_eq!(
                mermaid_xhtml_label_text_content(fragment),
                text,
                "text content for {fragment:?}"
            );
        }
    }
}
