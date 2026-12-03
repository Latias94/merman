use super::{
    MarkdownChart, MarkdownChartLimitExceeded, MarkdownFenceLocation, MarkdownLinkRelocation,
    MarkdownSeparator, ScannedMarkdown, admit_chart, next_line_end, trim_line_ending,
};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use std::borrow::Cow;
use std::ops::Range;

mod links;
mod projection;

const MARKDOWN_OPTIONS: Options = Options::ENABLE_TABLES
    .union(Options::ENABLE_FOOTNOTES)
    .union(Options::ENABLE_STRIKETHROUGH)
    .union(Options::ENABLE_TASKLISTS);

pub(super) fn scan<'source>(
    source: &'source str,
    max_charts: Option<u64>,
    relocation: Option<&'source MarkdownLinkRelocation>,
) -> Result<ScannedMarkdown<'source>, MarkdownChartLimitExceeded> {
    let bom = if source.starts_with('\u{feff}') {
        '\u{feff}'.len_utf8()
    } else {
        0
    };
    let body = &source[bom..];
    let projection = projection::project(body);
    let mut events = Parser::new_ext(&projection.text, MARKDOWN_OPTIONS).into_offset_iter();
    let mut links = relocation.map(|relocation| links::Collector::new(body, relocation));
    let mut document = ScannedMarkdown::default();
    let mut active = None;
    let mut containers = Vec::new();
    let mut line_start = 0;
    let mut line = 1;

    for (event, span) in events.by_ref() {
        if let Some(links) = &mut links {
            links.visit(&event, &span);
        }
        match event {
            Event::Start(
                tag @ (Tag::BlockQuote(_) | Tag::List(_) | Tag::Item | Tag::FootnoteDefinition(_)),
            ) => containers.push((tag.to_end(), span.end)),
            Event::End(
                tag @ (TagEnd::BlockQuote(_)
                | TagEnd::List(_)
                | TagEnd::Item
                | TagEnd::FootnoteDefinition),
            ) => {
                let parent = containers.pop();
                debug_assert_eq!(parent.map(|(kind, _)| kind), Some(tag));
            }
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info))) if is_mermaid(&info) => {
                while let Some(end) = next_line_start(body, line_start, span.start) {
                    line_start = end;
                    line += 1;
                }
                let location = MarkdownFenceLocation {
                    line,
                    column: body[line_start..span.start].chars().count() + 1,
                };
                admit_chart(document.charts.len(), max_charts, location)?;
                let body_start = next_line_end(body, span.start);
                active = Some((span, location, FenceBody::Span(body_start..body_start)));
            }
            Event::Text(text) => {
                if let Some((_, _, fence_body)) = &mut active {
                    fence_body.append(body, span, &text);
                }
            }
            Event::End(TagEnd::CodeBlock) => {
                if let Some((span, location, fence_body)) = active.take() {
                    let local_span = replacement_span(body, span);
                    let separator =
                        replacement_separator(body, local_span.end, &containers, &projection);
                    document.charts.push(MarkdownChart {
                        source_span: local_span.start + bom..local_span.end + bom,
                        definition: fence_body.finish(body),
                        #[cfg(test)]
                        definition_span: None,
                        location,
                        separator,
                    });
                }
            }
            _ => {}
        }
    }
    if let Some(links) = links {
        let mut edits = links.finish(events.reference_definitions());
        if bom > 0 {
            for edit in &mut edits {
                edit.span.start += bom;
                edit.span.end += bom;
            }
        }
        document.links = edits;
    }
    Ok(document)
}

fn next_line_start(source: &str, line_start: usize, marker: usize) -> Option<usize> {
    let end = next_line_end(source, line_start);
    (end <= marker).then_some(end)
}

fn is_mermaid(info: &str) -> bool {
    info.trim_start()
        .trim_start_matches('{')
        .split(|ch: char| ch.is_whitespace() || matches!(ch, '}' | ','))
        .next()
        .is_some_and(|language| language.eq_ignore_ascii_case("mermaid"))
}

fn replacement_span(source: &str, mut span: Range<usize>) -> Range<usize> {
    if span.end < source.len() {
        let end = trim_line_ending(&source[..span.end]).len();
        span.end = if end < span.end {
            end
        } else {
            end + source[end..]
                .bytes()
                .take_while(|byte| matches!(byte, b' ' | b'\t'))
                .count()
        };
    }
    span
}

fn replacement_separator<'source>(
    source: &'source str,
    end: usize,
    containers: &[(TagEnd, usize)],
    projection: &projection::ProjectedMarkdown<'source>,
) -> MarkdownSeparator<'source> {
    let tail = &source[end..];
    let line_ending = if tail.starts_with("\r\n") {
        "\r\n"
    } else if tail.starts_with('\n') {
        "\n"
    } else if tail.starts_with('\r') {
        "\r"
    } else {
        return MarkdownSeparator::default();
    };
    let following = end + line_ending.len();
    let continued_count = containers.partition_point(|(_, end)| *end > following);
    let (continued, exited) = containers.split_at(continued_count);
    if exited
        .first()
        .is_some_and(|(kind, _)| *kind == TagEnd::Item)
        && continued
            .last()
            .is_some_and(|(kind, _)| matches!(kind, TagEnd::List(_)))
    {
        return MarkdownSeparator::default();
    }
    if let Some(prefix) = projection.separator_prefix(following) {
        return MarkdownSeparator {
            line_ending,
            prefix,
        };
    }
    if exited.is_empty() {
        return MarkdownSeparator::default();
    }
    let quote_count = continued
        .iter()
        .filter(|(kind, _)| matches!(kind, TagEnd::BlockQuote(_)))
        .count();
    let next_line = trim_line_ending(&source[following..next_line_end(source, following)]);
    let mut content = next_line;
    for _ in 0..quote_count {
        let Some(rest) = content.trim_start_matches([' ', '\t']).strip_prefix('>') else {
            return MarkdownSeparator::default();
        };
        content = rest;
    }
    if content.trim_matches([' ', '\t']).is_empty() {
        return MarkdownSeparator::default();
    }
    MarkdownSeparator {
        line_ending,
        prefix: &next_line[..next_line.len() - content.len()],
    }
}

enum FenceBody {
    Span(Range<usize>),
    Owned(String),
}

impl FenceBody {
    fn append(&mut self, source: &str, mut part: Range<usize>, text: &str) {
        let text = if part.is_empty() {
            text
        } else {
            if part.start > 0 && source.as_bytes()[part.start - 1..].starts_with(b"\r\n") {
                part.start -= 1;
            }
            if let Self::Span(current) = self
                && (Range::is_empty(current) || current.end == part.start)
            {
                let start = if Range::is_empty(current) {
                    part.start
                } else {
                    current.start
                };
                *current = start..part.end;
                return;
            }
            &source[part]
        };
        match self {
            Self::Span(current) => {
                let mut definition = source[current.clone()].to_owned();
                definition.push_str(text);
                *self = Self::Owned(definition);
            }
            Self::Owned(definition) => definition.push_str(text),
        }
    }

    fn finish(self, source: &str) -> Cow<'_, str> {
        match self {
            Self::Span(span) => Cow::Borrowed(&source[span]),
            Self::Owned(definition) => Cow::Owned(definition),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn returns_borrowable_ranges_for_native_extensions() {
        let source = concat!(
            "before\r\n",
            "   ~~~~ Mermaid title=Main\r\n",
            "flowchart LR\r\n",
            "A-->B\r\n",
            "~~~~~~\r\n",
            "after\r\n",
        );

        let charts = scan(source, None, None).expect("scan").charts;

        assert_eq!(charts.len(), 1);
        assert_eq!(charts[0].definition(), "flowchart LR\r\nA-->B\r\n");
        assert_eq!(
            charts[0].location(),
            MarkdownFenceLocation { line: 2, column: 4 }
        );
        let definition = charts[0].definition();
        let source_start = source.as_ptr() as usize;
        let source_end = source_start + source.len();
        let definition_start = definition.as_ptr() as usize;
        assert!(definition_start >= source_start);
        assert!(definition_start < source_end);
    }

    #[test]
    fn protects_mermaid_markers_inside_other_fences() {
        let source = concat!(
            "````text\n",
            "```mermaid\n",
            "flowchart LR\n",
            "Ignored-->Fence\n",
            "```\n",
            "````\n",
            "~~~mermaid\n",
            "flowchart LR\n",
            "Rendered-->Diagram\n",
        );

        let charts = scan(source, None, None).expect("scan").charts;

        assert_eq!(charts.len(), 1);
        assert!(charts[0].definition().contains("Rendered-->Diagram"));
    }

    #[test]
    fn image_rewrite_preserves_explicit_and_implicit_quote_boundaries() {
        for (source, expected, outside_depth) in [
            (
                "> ```mermaid\r\n> flowchart LR\r\n> A-->B\r\nOutside\r\n",
                "> ![diagram](./chart.svg)\r\n\r\nOutside\r\n",
                0,
            ),
            (
                "> ```mermaid\n> flowchart LR\n> A-->B\n> ```\nOutside\n",
                "> ![diagram](./chart.svg)\n\nOutside\n",
                0,
            ),
            (
                "> ```mermaid\n> flowchart LR\n> A-->B\n> ```\n\nOutside\n",
                "> ![diagram](./chart.svg)\n\nOutside\n",
                0,
            ),
            (
                "> > :::mermaid\n> > flowchart LR\n> > A-->B\n> Outside\n",
                "> > ![diagram](./chart.svg)\n>\n> Outside\n",
                1,
            ),
            (
                "> > :::mermaid\n> > flowchart LR\n> > A-->B\n> > :::\n> Outside\n",
                "> > ![diagram](./chart.svg)\n>\n> Outside\n",
                1,
            ),
        ] {
            let document = scan(source, None, None).expect("scan");
            assert_eq!(document.charts.len(), 1);
            let ending = if source.contains('\r') { "\r\n" } else { "\n" };
            assert_eq!(
                document.charts[0].definition(),
                format!("flowchart LR{ending}A-->B{ending}")
            );
            let rewritten = rewrite_chart(&document, source);
            assert_eq!(rewritten, expected);

            let mut depth = 0;
            let mut outside = None;
            for event in Parser::new_ext(&rewritten, MARKDOWN_OPTIONS) {
                match event {
                    Event::Start(Tag::BlockQuote(_)) => depth += 1,
                    Event::End(TagEnd::BlockQuote(_)) => depth -= 1,
                    Event::Text(text) if text.as_ref() == "Outside" => outside = Some(depth),
                    _ => {}
                }
            }
            assert_eq!(outside, Some(outside_depth), "{source:?}");
        }
    }

    #[test]
    fn image_rewrite_separates_setext_candidates_and_indented_code() {
        for (opening, body_prefix, closing, following, blank_prefix) in [
            ("```mermaid", "", "```", "---", ""),
            ("~~~mermaid", "", "~~~", "  ===\t", ""),
            (":::mermaid", "", ":::", "    code", ""),
            ("```mermaid", "", "```", "\tcode", ""),
            ("> ```mermaid", "> ", "> ```", "> ---", "> "),
            ("> ~~~mermaid", "> ", "> ~~~", ">     code", "> "),
            ("- ```mermaid", "  ", "  ```", "  ===", "  "),
            ("- :::mermaid", "  ", "  :::", "      code", "  "),
            ("> 1. ```mermaid", ">    ", ">    ```", ">    ---", ">    "),
        ] {
            let marker = opening.find(['`', '~', ':']).unwrap();
            for ending in ["\n", "\r\n"] {
                let source = format!(
                    "{opening}{ending}{body_prefix}flowchart LR{ending}{closing}{ending}{following}{ending}"
                );
                let document = scan(&source, None, None).unwrap();
                assert_eq!(document.charts.len(), 1, "{source:?}");
                let rewritten = rewrite_chart(&document, &source);
                assert_eq!(
                    rewritten,
                    format!(
                        "{}![diagram](./chart.svg){ending}{blank_prefix}{ending}{following}{ending}",
                        &opening[..marker]
                    ),
                    "{source:?}"
                );
                assert!(
                    !Parser::new_ext(&rewritten, MARKDOWN_OPTIONS)
                        .any(|event| matches!(event, Event::Start(Tag::Heading { .. })))
                );
                if following.ends_with("code") {
                    assert!(
                        Parser::new_ext(&rewritten, MARKDOWN_OPTIONS).any(|event| matches!(
                            event,
                            Event::Start(Tag::CodeBlock(CodeBlockKind::Indented))
                        ))
                    );
                }
            }
        }
    }

    #[test]
    fn list_continuation_indentation_is_not_indented_code() {
        let source = "123. ```mermaid\n     flowchart LR\n     ```\n     After\n";
        let document = scan(source, None, None).unwrap();
        assert_eq!(document.charts.len(), 1);
        assert_eq!(
            rewrite_chart(&document, source),
            "123. ![diagram](./chart.svg)\n     After\n"
        );
    }

    #[test]
    fn image_rewrite_leaves_an_existing_block_separator_intact() {
        let source = "```mermaid\r\nflowchart LR\r\n```\r\n\r\n---\r\n";
        let document = scan(source, None, None).unwrap();
        assert_eq!(document.charts.len(), 1);
        assert_eq!(
            rewrite_chart(&document, source),
            "![diagram](./chart.svg)\r\n\r\n---\r\n"
        );
    }

    #[test]
    fn unicode_whitespace_does_not_close_a_protected_fence() {
        for whitespace in ['\u{a0}', '\u{2003}', '\u{202f}'] {
            let source = format!(
                "```text\n```{whitespace}\n:::mermaid\nignored\n:::\n```\n:::mermaid\nflowchart LR\n:::\n"
            );
            let projected = projection::project(&source);
            assert_eq!(projected.text.len(), source.len());
            assert!(
                projected
                    .text
                    .starts_with(&format!("```text\n```{whitespace}\n:::mermaid\n"))
            );
            let document = scan(&source, None, None).unwrap();
            assert_eq!(document.charts.len(), 1, "{source:?}");
            assert_eq!(document.charts[0].definition(), "flowchart LR\n");
        }
    }

    fn rewrite_chart(document: &ScannedMarkdown<'_>, source: &str) -> String {
        let images = [super::super::MarkdownImage {
            url: "./chart.svg".into(),
            alt: "diagram".into(),
            title: None,
        }];
        let len = document.rewritten_len(source, &images).unwrap();
        let rewritten = document.rewrite(source, &images, len);
        assert_eq!(len, rewritten.len());
        rewritten
    }

    #[test]
    fn recognizes_colon_fences_at_container_content_starts() {
        for (source, expected) in [
            (
                "> :::mermaid\n> flowchart LR\n> A-->B\n> :::\n> After\n",
                "> ![diagram](./chart.svg)\n> After\n",
            ),
            (
                "> > :::mermaid\n> > flowchart LR\n> > A-->B\n> > :::\n> > After\n",
                "> > ![diagram](./chart.svg)\n> > After\n",
            ),
            (
                "- :::mermaid\n  flowchart LR\n  A-->B\n  :::\n- After\n",
                "- ![diagram](./chart.svg)\n- After\n",
            ),
            (
                "- :::mermaid\n  flowchart LR\n  A-->B\nOutside\n",
                "- ![diagram](./chart.svg)\n\nOutside\n",
            ),
        ] {
            let document = scan(source, None, None).expect("scan");
            assert_eq!(document.charts.len(), 1, "{source:?}");
            assert_eq!(document.charts[0].definition(), "flowchart LR\nA-->B\n");
            assert_eq!(rewrite_chart(&document, source), expected);
        }
    }

    #[test]
    fn colon_fence_body_is_opaque_to_commonmark() {
        let source = concat!(
            ":::mermaid\n",
            "flowchart LR\n",
            "~~~\n",
            "<!--\n",
            ":::\n",
            "```mermaid\n",
            "flowchart LR\n",
            "Other-->Diagram\n",
            "```\n",
        );
        let document = scan(source, None, None).expect("scan");
        assert_eq!(document.charts.len(), 2);
        assert_eq!(document.charts[0].definition(), "flowchart LR\n~~~\n<!--\n");
        assert_eq!(
            document.charts[1].definition(),
            "flowchart LR\nOther-->Diagram\n"
        );
    }

    #[test]
    fn html_comment_in_a_colon_fence_cannot_hide_a_subsequent_colon_fence() {
        let source = ":::text\n<!--\n:::\n\n:::mermaid\nflowchart LR\n:::\n\n-->";
        let document = scan(source, None, None).expect("scan");
        assert_eq!(document.charts.len(), 1);
        assert_eq!(document.charts[0].definition(), "flowchart LR\n");
        assert_eq!(
            rewrite_chart(&document, source),
            ":::text\n<!--\n:::\n\n![diagram](./chart.svg)\n\n-->"
        );
    }

    #[test]
    fn colon_and_tilde_markers_do_not_close_each_others_fences() {
        let source = concat!(
            "```text\n",
            ":::mermaid\nignored\n:::\n",
            "```\n",
            "> ~~~mermaid\n",
            "> flowchart LR\n",
            "> :::\n",
            "> ~~~\n",
            "> ::::mermaid\n",
            "> flowchart LR\n",
            "> :::\n",
            "> ~~~~\n",
            "> <!--\n",
            "> ~~~~~\n",
            "> :::::\t\n",
        );
        let document = scan(source, None, None).expect("scan");
        assert_eq!(document.charts.len(), 2);
        assert_eq!(document.charts[0].definition(), "flowchart LR\n:::\n");
        assert_eq!(
            document.charts[1].definition(),
            "flowchart LR\n:::\n~~~~\n<!--\n~~~~~\n"
        );
    }

    #[test]
    fn closing_fence_tabs_do_not_hide_the_next_chart() {
        for (protected, chart, ending) in [
            (
                "~~~text\n:::mermaid\nignored\n:::\n~~~~ \t\n",
                ":::mermaid\nflowchart LR\nA-->B\n:::\t\n",
                "\n",
            ),
            (
                "````text\r\n```mermaid\r\nignored\r\n```\t\r\n````` \t\r\n",
                "```mermaid\r\nflowchart LR\r\nA-->B\r\n```\t\r\n",
                "\r\n",
            ),
            (
                ":::text\r<!--\r:::\t\r",
                "~~~mermaid\rflowchart LR\rA-->B\r~~~\t\r",
                "\r",
            ),
        ] {
            let source = format!("{protected}{chart}After{ending}");
            let document = scan(&source, None, None).expect("scan");
            assert_eq!(document.charts.len(), 1, "{source:?}");
            assert_eq!(
                document.charts[0].definition(),
                format!("flowchart LR{ending}A-->B{ending}")
            );
            assert_eq!(
                rewrite_chart(&document, &source),
                format!("{protected}![diagram](./chart.svg){ending}After{ending}")
            );
        }
    }

    #[test]
    fn colon_fence_projection_respects_opaque_html_blocks() {
        for (opening, closing) in [
            ("<!--\n", "-->\n"),
            ("<pre>\n", "</pre>\n"),
            ("<div>\n", "\n"),
            ("<custom data-label='a>b'>\n", "\n"),
            ("> <!--\n", ""),
        ] {
            let quote = if opening.starts_with('>') { "> " } else { "" };
            let source = format!(
                "{opening}{quote}:::text\n{quote}~~~\t\n{closing}:::mermaid\nflowchart LR\n:::\n"
            );
            let document = scan(&source, None, None).expect("scan");
            assert_eq!(document.charts.len(), 1, "{source:?}");
            assert_eq!(document.charts[0].definition(), "flowchart LR\n");
        }
    }

    #[test]
    fn colon_projection_resumes_in_the_parent_container() {
        let source = concat!(
            "> 1. :::text\n",
            ">    ~~~\n",
            ">    <!--\n",
            "> :::mermaid\n",
            "> flowchart LR\n",
            "> :::\t\n",
            "\n",
            "Paragraph text\n",
            "<custom>\n",
            ":::mermaid\n",
            "flowchart TB\n",
            ":::\n",
        );
        let document = scan(source, None, None).expect("scan");
        let definitions: Vec<_> = document
            .charts
            .iter()
            .map(MarkdownChart::definition)
            .collect();
        assert_eq!(definitions, ["flowchart LR\n", "flowchart TB\n"]);
    }

    #[test]
    fn ordered_list_after_a_table_can_contain_a_fence() {
        for marker in ["~~~", ":::"] {
            let source = format!(
                "| Heading |\n| --- |\n2. Item\n      {marker}mermaid\n      flowchart LR\n      {marker}\n"
            );
            let document = scan(&source, None, None).expect("scan");
            assert_eq!(document.charts.len(), 1, "{source:?}");
            assert_eq!(document.charts[0].definition(), "flowchart LR\n");
        }
    }

    #[test]
    fn inline_html_in_a_table_row_does_not_hide_a_fence() {
        let source = concat!(
            "| Heading |\n",
            "| --- |\n",
            "    :::table content\n",
            "<custom>\n",
            ":::mermaid\n",
            "flowchart LR\n",
            ":::\n",
        );
        let document = scan(source, None, None).expect("scan");
        assert_eq!(document.charts.len(), 1);
        assert_eq!(document.charts[0].definition(), "flowchart LR\n");
    }

    #[test]
    fn leading_utf8_bom_before_fences_keeps_bom_charts_and_links() {
        for marker in [":::", "```", "~~~"] {
            let source = format!(
                "\u{feff}{marker}mermaid\nflowchart LR\nA-->B\n{marker}\n\n[guide](./guide.md)\n"
            );
            let relocation = MarkdownLinkRelocation::between(
                std::path::Path::new("docs/readme.md"),
                std::path::Path::new("out/readme.md"),
                std::path::Path::new("."),
            )
            .expect("relocation")
            .expect("distinct dirs");
            let document = scan(&source, None, Some(&relocation)).expect("scan");
            assert_eq!(document.charts.len(), 1, "{source:?}");
            assert_eq!(document.charts[0].definition(), "flowchart LR\nA-->B\n");
            assert_eq!(
                document.charts[0].location(),
                MarkdownFenceLocation { line: 1, column: 1 }
            );
            assert_eq!(
                rewrite_chart(&document, &source),
                "\u{feff}![diagram](./chart.svg)\n\n[guide](../docs/guide.md)\n"
            );
        }
    }

    #[test]
    fn link_reference_definition_matches_commonmark_list_interruption_rules() {
        for marker in ["~~~", ":::"] {
            let interrupting = format!(
                "[ref]: guide.md\n1. Item\n      {marker}mermaid\n      flowchart LR\n      {marker}\n"
            );
            let document = scan(&interrupting, None, None).expect("scan");
            assert_eq!(document.charts.len(), 1, "{interrupting:?}");
            assert_eq!(document.charts[0].definition(), "flowchart LR\n");

            let non_interrupting = format!(
                "[ref]: guide.md\n2. Item\n      {marker}mermaid\n      flowchart LR\n      {marker}\n"
            );
            let document = scan(&non_interrupting, None, None).expect("scan");
            assert!(document.charts.is_empty(), "{non_interrupting:?}");
        }

        let after_non_interrupting = concat!(
            "[ref]: guide.md\n",
            "2. Item\n",
            "      :::text\n",
            "      <!--\n",
            "      :::\n",
            ":::mermaid\n",
            "flowchart TB\n",
            ":::\n",
        );
        let document = scan(after_non_interrupting, None, None).expect("scan");
        assert_eq!(document.charts.len(), 1);
        assert_eq!(document.charts[0].definition(), "flowchart TB\n");
    }
}
