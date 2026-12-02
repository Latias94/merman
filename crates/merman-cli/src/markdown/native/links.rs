use super::super::{LinkEdit, MarkdownLinkRelocation};
use pulldown_cmark::{Event, LinkType, RefDefs, Tag, TagEnd};
use std::ops::Range;

struct InlineLink<'source> {
    span: Range<usize>,
    label_end: usize,
    prefix: &'source str,
}

pub(super) struct Collector<'source> {
    source: &'source str,
    relocation: &'source MarkdownLinkRelocation,
    quote_depth: usize,
    inline: Vec<InlineLink<'source>>,
    edits: Vec<LinkEdit<'source>>,
}

impl<'source> Collector<'source> {
    pub(super) fn new(source: &'source str, relocation: &'source MarkdownLinkRelocation) -> Self {
        Self {
            source,
            relocation,
            quote_depth: 0,
            inline: Vec::new(),
            edits: Vec::new(),
        }
    }

    pub(super) fn visit(&mut self, event: &Event<'_>, span: &Range<usize>) {
        if let Some(link) = self.inline.last_mut()
            && span.end < link.span.end
        {
            link.label_end = link.label_end.max(span.end);
        }
        match event {
            Event::Start(Tag::BlockQuote(_)) => self.quote_depth += 1,
            Event::End(TagEnd::BlockQuote(_)) => self.quote_depth -= 1,
            Event::Start(
                Tag::Link {
                    link_type: LinkType::Inline,
                    dest_url,
                    ..
                }
                | Tag::Image {
                    link_type: LinkType::Inline,
                    dest_url,
                    ..
                },
            ) => {
                if let Some(prefix) = self.prefix(dest_url) {
                    let label_start = span.start
                        + if self.source.as_bytes()[span.start] == b'!' {
                            2
                        } else {
                            1
                        };
                    self.inline.push(InlineLink {
                        span: span.clone(),
                        label_end: label_start,
                        prefix,
                    });
                }
            }
            Event::End(TagEnd::Link | TagEnd::Image)
                if self.inline.last().is_some_and(|link| link.span == *span) =>
            {
                let link = self.inline.pop().expect("matched inline link");
                let tail = &self.source[link.label_end..span.end];
                let suffix = if self.source[..link.label_end].ends_with(['\r', '\n']) {
                    after_quote_prefix(tail, self.quote_depth)
                } else {
                    after_separator(tail, self.quote_depth)
                };
                if let Some(destination) = suffix.strip_prefix("](") {
                    self.add_edit(
                        span.end - destination.len()..span.end,
                        self.quote_depth,
                        link.prefix,
                    );
                }
            }
            _ => {}
        }
    }

    pub(super) fn finish(mut self, definitions: &RefDefs<'_>) -> Vec<LinkEdit<'source>> {
        for (_, definition) in definitions.iter() {
            let Some(prefix) = self.prefix(&definition.dest) else {
                continue;
            };
            let text = &self.source[definition.span.clone()];
            let Some(offset) = reference_label_end(text) else {
                continue;
            };
            let quote_depth = self.source[..definition.span.start]
                .rsplit(['\r', '\n'])
                .next()
                .unwrap_or("")
                .bytes()
                .filter(|&byte| byte == b'>')
                .count();
            self.add_edit(
                definition.span.start + offset..definition.span.end,
                quote_depth,
                prefix,
            );
        }
        self.edits.sort_unstable_by_key(|edit| edit.span.start);
        self.edits
    }

    fn prefix(&self, destination: &str) -> Option<&'source str> {
        if destination.is_empty()
            || destination.starts_with(['/', '\\', '#'])
            || has_scheme(destination)
        {
            None
        } else if destination.starts_with('?') {
            Some(&self.relocation.document_path)
        } else {
            Some(&self.relocation.directory_prefix)
        }
    }

    fn add_edit(&mut self, span: Range<usize>, quote_depth: usize, prefix: &'source str) {
        let destination = after_separator(&self.source[span.clone()], quote_depth);
        let destination = destination.strip_prefix('<').unwrap_or(destination);
        let start = span.end - destination.len();
        let removed = 2 * usize::from(destination.starts_with("./"));
        self.edits.push(LinkEdit {
            span: start..start + removed,
            replacement: prefix,
        });
    }
}

fn reference_label_end(text: &str) -> Option<usize> {
    let mut escaped = false;
    for (index, byte) in text.bytes().enumerate() {
        if escaped {
            escaped = false;
        } else if byte == b'\\' {
            escaped = true;
        } else if byte == b']' && text.as_bytes().get(index + 1) == Some(&b':') {
            return Some(index + 2);
        }
    }
    None
}

fn after_separator(tail: &str, quote_depth: usize) -> &str {
    let tail = trim_horizontal_space(tail);
    let Some(continuation) = tail
        .strip_prefix("\r\n")
        .or_else(|| tail.strip_prefix(['\r', '\n']))
    else {
        return tail;
    };
    after_quote_prefix(continuation, quote_depth)
}

fn after_quote_prefix(mut continuation: &str, quote_depth: usize) -> &str {
    for _ in 0..quote_depth {
        let Some(tail) = trim_horizontal_space(continuation).strip_prefix('>') else {
            break;
        };
        continuation = tail;
    }
    trim_horizontal_space(continuation)
}

fn trim_horizontal_space(text: &str) -> &str {
    text.trim_start_matches([' ', '\t', '\x0b', '\x0c'])
}

fn has_scheme(destination: &str) -> bool {
    destination.split_once(':').is_some_and(|(scheme, _)| {
        let mut bytes = scheme.bytes();
        bytes
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic())
            && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'.' | b'-'))
    })
}
