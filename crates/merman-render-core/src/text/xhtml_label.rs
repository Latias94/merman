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

/// Lets a deliberately width-constrained card break an overwide plain XHTML word.
/// Ordinary spaces and Unicode line-break opportunities still take precedence.
#[cfg(feature = "resources")]
#[doc(hidden)]
pub fn add_plain_xhtml_emergency_breaks(
    fragment: &str,
    measurer: &dyn TextMeasurer,
    style: &TextStyle,
    width: f64,
    work: &crate::resources::OperationWorkMeter,
) -> crate::Result<Option<String>> {
    use merman_model::OperationPhase;

    work.charge(fragment.len())?;
    let Some(text) = mermaid_xhtml_label_plain_text(fragment) else {
        return Ok(None);
    };
    let segments = super::line_break::html_break_spaces_segments_with_metadata_and_checkpoints(
        &text,
        &mut || work.checkpoint(OperationPhase::Layout),
    )?;
    let mut cuts = Vec::new();
    let mut offset = 0;
    for segment in segments {
        let run = segment.text;
        work.checkpoint(OperationPhase::Layout)?;
        if measurer.measure_html_line_width_px(run, style) > width {
            let mut consumed = 0;
            let checkpoint = |candidate: &str, _: &str, _: bool| {
                work.charge(candidate.len())?;
                Ok::<_, crate::Error>(measurer.measure_html_line_width_px(candidate, style))
            };
            let mut allocation_failed = false;
            super::wrap::visit_grapheme_lines_to_width(run, width, checkpoint, |row| {
                consumed += row.len();
                if cuts.try_reserve(1).is_err() {
                    allocation_failed = true;
                    return false;
                }
                cuts.push(offset + consumed);
                true
            })?;
            if allocation_failed {
                return Err(crate::Error::LayoutAllocationFailed { backend: "shoal" });
            }
        }
        offset += run.len();
    }
    work.checkpoint(OperationPhase::Layout)?;
    if cuts.is_empty() {
        return Ok(None);
    }
    let escaped = text.chars().try_fold(0usize, |len, ch| {
        len.checked_add(match ch {
            '&' | '\'' => 5,
            '<' | '>' => 4,
            '"' => 6,
            _ => ch.len_utf8(),
        })
    });
    let extra_bytes = cuts
        .len()
        .checked_mul('\u{200b}'.len_utf8())
        .and_then(|extra| escaped?.checked_add(extra)?.checked_add(7))
        .ok_or_else(|| work.arithmetic_overflow())?;
    work.preflight_prepared_text_retained_bytes(extra_bytes)?;
    let mut xhtml = String::new();
    xhtml
        .try_reserve_exact(extra_bytes)
        .map_err(|_| crate::Error::LayoutAllocationFailed { backend: "shoal" })?;
    xhtml.push_str("<p>");
    let mut start = 0;
    for cut in cuts {
        crate::xml::escape_xml_serialized_text_into(&mut xhtml, &text[start..cut]);
        xhtml.push('\u{200b}');
        start = cut;
    }
    crate::xml::escape_xml_serialized_text_into(&mut xhtml, &text[start..]);
    xhtml.push_str("</p>");
    Ok(Some(xhtml))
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
            "<p>A\r&amp;\r\r<![CDATA[C\r\n<&\r]]>D&#x1F600;</p>",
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
