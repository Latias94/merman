//! Mermaid break tags and Unicode line-breaking primitives for HTML labels.

fn opening_br_tag_len(text: &str, allow_closing: bool) -> Option<usize> {
    let rest = text.strip_prefix('<')?;
    let rest = if allow_closing {
        rest.strip_prefix('/').unwrap_or(rest)
    } else {
        rest
    };
    if !rest
        .get(..2)
        .is_some_and(|name| name.eq_ignore_ascii_case("br"))
    {
        return None;
    }
    let rest = rest[2..].trim_start_matches(super::is_ecmascript_whitespace);
    let rest = rest.strip_prefix('/').unwrap_or(rest);
    let after_tag = rest.strip_prefix('>')?;
    Some(text.len() - after_tag.len())
}

fn mermaid_br_ranges(text: &str, allow_closing: bool) -> impl Iterator<Item = (usize, usize)> {
    text.match_indices('<').filter_map(move |(start, _)| {
        let len = opening_br_tag_len(&text[start..], allow_closing)?;
        Some((start, start + len))
    })
}

struct BrLines<'a> {
    text: &'a str,
    cursor: usize,
    done: bool,
    allow_closing: bool,
}

impl<'a> Iterator for BrLines<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let rest = &self.text[self.cursor..];
        if let Some((rel_start, rel_end)) = mermaid_br_ranges(rest, self.allow_closing).next() {
            let line = &rest[..rel_start];
            self.cursor += rel_end;
            Some(line)
        } else {
            self.done = true;
            Some(rest)
        }
    }
}

fn split_br_lines(text: &str, allow_closing: bool) -> Vec<&str> {
    BrLines {
        text,
        cursor: 0,
        done: false,
        allow_closing,
    }
    .collect()
}

/// Returns whether `text` starts with an opening `<br>` tag matching `/<br\s*\/?>/i`.
pub fn starts_with_html_br_tag(text: &str) -> bool {
    opening_br_tag_len(text, false).is_some()
}

/// Lazily iterates lines split by opening `<br>` tags matching Mermaid's `/<br\s*\/?>/gi` rule.
pub fn iter_html_br_lines(text: &str) -> impl Iterator<Item = &str> {
    BrLines {
        text,
        cursor: 0,
        done: false,
        allow_closing: false,
    }
}

/// Splits opening `<br>` tags using Mermaid's `/<br\s*\/?>/gi` rule.
///
/// `nonMarkdownToLines` and Journey use this rule rather than `common.lineBreakRegex`.
/// ECMAScript whitespace is accepted; closing tags, attributes and literal `\\t` are not.
pub fn split_html_br_lines(text: &str) -> Vec<&str> {
    split_br_lines(text, false)
}

/// Splits tags matched by Mermaid's `common.lineBreakRegex` (`/<\/?br\s*\/?>/gi`).
pub fn split_mermaid_common_br_lines(text: &str) -> Vec<&str> {
    split_br_lines(text, true)
}

/// Replaces tags matched by Mermaid's `common.lineBreakRegex` (`/<\/?br\s*\/?>/gi`).
/// ELK applies this before Markdown parsing, including for State and Class edge labels.
pub fn mermaid_html_breaks_to_newlines(text: &str) -> std::borrow::Cow<'_, str> {
    let mut output: Option<String> = None;
    let mut copied_until = 0;
    for (start, end) in mermaid_br_ranges(text, true) {
        let output = output.get_or_insert_with(|| String::with_capacity(text.len()));
        output.push_str(&text[copied_until..start]);
        output.push('\n');
        copied_until = end;
    }
    match output {
        Some(mut output) => {
            output.push_str(&text[copied_until..]);
            std::borrow::Cow::Owned(output)
        }
        None => std::borrow::Cow::Borrowed(text),
    }
}

/// Returns the atomic line-box segments for Mermaid's wrapped HTML labels.
///
/// `unicode_linebreak` supplies the UAX #14 soft and mandatory opportunities. Chromium's CSS
/// line breaker suppresses the library's soft opportunity immediately after `/`; this keeps path
/// and URI components together while retaining opportunities after characters such as `-` and
/// `?`. Chromium additionally permits a break at an ASCII letter/digit followed by `-` and an
/// ASCII digit, where UAX #14 keeps the hyphen attached to the number. CSS `white-space:
/// break-spaces` additionally permits a break after every preserved U+0020, so runs of spaces
/// are divided without discarding the spaces themselves.
pub fn html_break_spaces_segments(text: &str) -> Vec<&str> {
    match html_break_spaces_segments_with_checkpoints(text, &mut || {
        Ok::<(), std::convert::Infallible>(())
    }) {
        Ok(segments) => segments,
        Err(error) => match error {},
    }
}

/// Shares browser break opportunities with cancellable SVG label conversion.
fn html_break_spaces_segments_with_checkpoints<'a, E>(
    text: &'a str,
    checkpoint: &mut impl FnMut() -> Result<(), E>,
) -> Result<Vec<&'a str>, E> {
    html_break_spaces_segments_with_metadata_and_checkpoints(text, checkpoint)
        .map(|segments| segments.into_iter().map(|segment| segment.text).collect())
}

/// The action available at the end of an atomic HTML line-box segment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HtmlBreakKind {
    /// An ordinary discretionary break without an inserted glyph.
    Ordinary,
    /// A U+00AD opportunity that displays a hyphen only when the break is selected.
    SoftHyphen,
    /// A hard break or the synthetic end-of-text opportunity.
    Mandatory,
}

/// A borrowed atomic segment together with its line break action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HtmlBreakSegment<'a> {
    pub text: &'a str,
    pub end: HtmlBreakKind,
}

/// Shares browser break opportunities and conditional glyphs with cancellable wrapping.
pub fn html_break_spaces_segments_with_metadata_and_checkpoints<'a, E>(
    text: &'a str,
    checkpoint: &mut (impl FnMut() -> Result<(), E> + ?Sized),
) -> Result<Vec<HtmlBreakSegment<'a>>, E> {
    break_segments_with_metadata_and_checkpoints(text, true, checkpoint)
}

#[cfg(feature = "svg-output")]
pub(super) fn svg_break_segments_with_checkpoints<'a, E>(
    text: &'a str,
    checkpoint: &mut (impl FnMut() -> Result<(), E> + ?Sized),
) -> Result<Vec<HtmlBreakSegment<'a>>, E> {
    // A collapsed SVG space still participates in the Unicode punctuation rules.
    break_segments_with_metadata_and_checkpoints(text, false, checkpoint)
}

fn break_segments_with_metadata_and_checkpoints<'a, E>(
    text: &'a str,
    break_spaces: bool,
    checkpoint: &mut (impl FnMut() -> Result<(), E> + ?Sized),
) -> Result<Vec<HtmlBreakSegment<'a>>, E> {
    let mut error = None;
    let mut dyn_checkpoint = || -> Result<(), ()> {
        match checkpoint() {
            Ok(()) => Ok(()),
            Err(err) => {
                error = Some(err);
                Err(())
            }
        }
    };
    match break_segments_with_metadata_and_checkpoints_dyn(text, break_spaces, &mut dyn_checkpoint)
    {
        Ok(segments) => Ok(segments),
        Err(()) => {
            Err(error
                .expect("break_segments_with_metadata_and_checkpoints_dyn failed without error"))
        }
    }
}

#[inline(never)]
fn break_segments_with_metadata_and_checkpoints_dyn<'a>(
    text: &'a str,
    break_spaces: bool,
    checkpoint: &mut dyn FnMut() -> Result<(), ()>,
) -> Result<Vec<HtmlBreakSegment<'a>>, ()> {
    checkpoint()?;
    if text.is_empty() {
        return Ok(vec![HtmlBreakSegment {
            text,
            end: HtmlBreakKind::Mandatory,
        }]);
    }

    let mut segments = Vec::new();
    let mut segment_start = 0usize;
    let checked_chars = CheckpointChars {
        chars: text.char_indices(),
        checkpoint,
        processed: 0,
        failed: false,
    };
    let mut opportunities = unicode_linebreak::linebreaks_iter(checked_chars, text.len());
    while let Some((segment_end, opportunity)) = opportunities.next() {
        let input = opportunities.get_mut();
        // Early input termination creates a synthetic EOT break. It must never turn a cancelled
        // scan into a successful segment or expose offsets beyond the characters actually read.
        if input.failed {
            return Err(());
        }
        (input.checkpoint)()?;
        if opportunity == unicode_linebreak::BreakOpportunity::Allowed
            && text[..segment_end].ends_with('/')
        {
            continue;
        }
        let end = match opportunity {
            unicode_linebreak::BreakOpportunity::Mandatory => HtmlBreakKind::Mandatory,
            unicode_linebreak::BreakOpportunity::Allowed
                if text[..segment_end].ends_with('\u{00ad}') =>
            {
                HtmlBreakKind::SoftHyphen
            }
            unicode_linebreak::BreakOpportunity::Allowed => HtmlBreakKind::Ordinary,
        };
        push_break_segments(
            text,
            segment_start,
            segment_end,
            end,
            break_spaces,
            &mut segments,
            input.checkpoint,
        )?;
        segment_start = segment_end;
    }

    let input = opportunities.get_mut();
    if input.failed {
        return Err(());
    }

    // UAX #14 emits a mandatory opportunity at the end of non-empty text. Keep the remainder as
    // a defensive fallback in case the dependency changes that iterator contract.
    if segment_start < text.len() {
        push_break_segments(
            text,
            segment_start,
            text.len(),
            HtmlBreakKind::Mandatory,
            break_spaces,
            &mut segments,
            input.checkpoint,
        )?;
    }

    (input.checkpoint)()?;
    if segments.is_empty() {
        Ok(vec![HtmlBreakSegment {
            text,
            end: HtmlBreakKind::Mandatory,
        }])
    } else {
        Ok(segments)
    }
}

/// Checks before the Unicode iterator consumes a batch, including when no break is yielded.
struct CheckpointChars<'a, 'c> {
    chars: std::str::CharIndices<'a>,
    checkpoint: &'c mut dyn FnMut() -> Result<(), ()>,
    processed: usize,
    failed: bool,
}

impl Iterator for CheckpointChars<'_, '_> {
    type Item = (usize, char);

    fn next(&mut self) -> Option<Self::Item> {
        if self.failed {
            return None;
        }
        if self.processed.is_multiple_of(64) && (self.checkpoint)().is_err() {
            self.failed = true;
            return None;
        }
        let item = self.chars.next()?;
        self.processed += 1;
        Some(item)
    }
}

/// Reports whether browser-like `white-space: break-spaces` layout has an internal soft break.
///
/// Deriving this from the same atomic segments used by wrapping and min-content sizing keeps
/// callers from guessing breakability from ASCII whitespace alone. A single segment means that
/// shrinking the containing block cannot reflow the text without an additional CSS breaking rule.
pub fn html_has_soft_break_opportunity(text: &str) -> bool {
    html_break_spaces_segments(text).len() > 1
}

fn push_break_segments<'a>(
    text: &'a str,
    start: usize,
    end: usize,
    end_kind: HtmlBreakKind,
    break_spaces: bool,
    segments: &mut Vec<HtmlBreakSegment<'a>>,
    checkpoint: &mut dyn FnMut() -> Result<(), ()>,
) -> Result<(), ()> {
    if start >= end {
        return Ok(());
    }

    let mut part_start = start;
    for (iteration, (offset, ch)) in text[start..end].char_indices().enumerate() {
        if iteration.is_multiple_of(64) {
            checkpoint()?;
        }
        let part_end = start + offset + ch.len_utf8();
        // The CSS ASCII opportunity is context-sensitive: a leading sign, or one following
        // punctuation/whitespace, remains attached to its number. Inspect adjacent bytes only
        // for this ASCII rule; UTF-8 continuation bytes cannot satisfy either predicate.
        let numeric_hyphen = ch == '-'
            && part_end >= 2
            && text.as_bytes()[part_end - 2].is_ascii_alphanumeric()
            && text
                .as_bytes()
                .get(part_end)
                .is_some_and(u8::is_ascii_digit);
        if !(break_spaces && ch == ' ' || numeric_hyphen) {
            continue;
        }
        segments.push(HtmlBreakSegment {
            text: &text[part_start..part_end],
            end: if part_end == end {
                end_kind
            } else {
                HtmlBreakKind::Ordinary
            },
        });
        part_start = part_end;
    }
    if part_start < end {
        segments.push(HtmlBreakSegment {
            text: &text[part_start..end],
            end: end_kind,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        CheckpointChars, HtmlBreakKind, HtmlBreakSegment, html_break_spaces_segments,
        html_break_spaces_segments_with_checkpoints,
        html_break_spaces_segments_with_metadata_and_checkpoints, html_has_soft_break_opportunity,
        mermaid_html_breaks_to_newlines, split_html_br_lines, split_mermaid_common_br_lines,
    };

    #[test]
    fn splitters_keep_the_two_upstream_break_rules_distinct() {
        for whitespace in [
            "", " ", "\t", "\n", "\u{000b}", "\u{000c}", "\u{00a0}", "\u{2028}", "\u{feff}",
        ] {
            for name in ["br", "BR", "bR"] {
                for slash in ["", "/"] {
                    let opening = format!("A<{name}{whitespace}{slash}>B");
                    assert_eq!(split_html_br_lines(&opening), ["A", "B"]);
                    assert_eq!(split_mermaid_common_br_lines(&opening), ["A", "B"]);
                    let closing = format!("A</{name}{whitespace}{slash}>B");
                    assert_eq!(split_html_br_lines(&closing), [closing.as_str()]);
                    assert_eq!(split_mermaid_common_br_lines(&closing), ["A", "B"]);
                }
            }
        }
        for literal in [
            "A\nB",
            "A\\nB",
            "A<br class=x>B",
            "A<br\\t/>B",
            "A<br / >B",
            "A<br\u{0085}>B",
            "A&lt;br&gt;B",
        ] {
            assert_eq!(split_html_br_lines(literal), [literal]);
            assert_eq!(split_mermaid_common_br_lines(literal), [literal]);
        }
        assert_eq!(split_mermaid_common_br_lines("<BR></br>"), ["", "", ""]);
        assert_eq!(split_html_br_lines(""), [""]);
    }

    #[test]
    fn mermaid_html_breaks_match_source_tags_and_javascript_whitespace() {
        assert_eq!(
            mermaid_html_breaks_to_newlines("a<BR />b</br>c<br\u{feff}/>d"),
            "a\nb\nc\nd"
        );
        let unchanged = "a<br class=x>b<br\u{0085}>c<br / >d<break>e\\n";
        assert!(
            matches!(mermaid_html_breaks_to_newlines(unchanged), std::borrow::Cow::Borrowed(value) if value == unchanged)
        );
        assert_eq!(
            mermaid_html_breaks_to_newlines("<broken<br/>中文</BR >"),
            "<broken\n中文\n"
        );
    }

    #[test]
    fn follows_browser_line_breaking_for_prose_cjk_and_url_boundaries() {
        assert_eq!(html_break_spaces_segments("alpha-beta"), ["alpha-", "beta"]);
        assert_eq!(
            html_break_spaces_segments("ab（ク）cd"),
            ["ab", "（ク）", "cd"]
        );
        assert_eq!(
            html_break_spaces_segments("alpha\u{200b}beta"),
            ["alpha\u{200b}", "beta"]
        );
        assert_eq!(
            html_break_spaces_segments("负责人审批"),
            ["负", "责", "人", "审", "批"]
        );
        assert_eq!(
            html_break_spaces_segments("https://x.test/(alpha)/z"),
            ["https://x.test/(alpha)/z"]
        );
        assert_eq!(
            html_break_spaces_segments(
                "https://example.com/api/v1/some(very-long)/resource-name?query=foo_bar&baz=qux"
            ),
            [
                "https://example.com/api/v1/some(very-",
                "long)/resource-",
                "name?",
                "query=foo_bar&baz=qux"
            ]
        );
    }

    #[test]
    fn numeric_hyphens_follow_css_ascii_context_without_splitting_number_signs() {
        for (text, expected) in [
            ("DOC-12345", vec!["DOC-", "12345"]),
            ("ID: DOC-12345", vec!["ID: ", "DOC-", "12345"]),
            ("12-345", vec!["12-", "345"]),
            ("A-1B", vec!["A-", "1B"]),
            ("A-1-2", vec!["A-", "1-", "2"]),
            (
                "https://example.com/id-123?x=4",
                vec!["https://example.com/id-", "123?", "x=4"],
            ),
            ("-12345", vec!["-12345"]),
            ("ID: -12345", vec!["ID: ", "-12345"]),
            ("(-12345)", vec!["(-12345)"]),
            ("12.345", vec!["12.345"]),
            ("a=-12345", vec!["a=-12345"]),
            ("a_-12345", vec!["a_-12345"]),
            ("é-12345", vec!["é-12345"]),
            ("A\u{301}-12345", vec!["A\u{301}-12345"]),
        ] {
            assert_eq!(html_break_spaces_segments(text), expected, "{text}");
        }
    }

    #[test]
    fn reports_soft_breaks_from_the_same_browser_segments() {
        assert!(!html_has_soft_break_opportunity(""));
        assert!(!html_has_soft_break_opportunity("unbroken"));
        assert!(!html_has_soft_break_opportunity("https://x.test/(alpha)/z"));
        assert!(html_has_soft_break_opportunity("alpha beta"));
        assert!(html_has_soft_break_opportunity("alpha-beta"));
        assert!(html_has_soft_break_opportunity("DOC-12345"));
        assert!(!html_has_soft_break_opportunity("-12345"));
        assert!(html_has_soft_break_opportunity("负责人审批"));
        assert!(html_has_soft_break_opportunity(
            "https://example.com/api/v1/some(very-long)/resource-name?query=foo_bar&baz=qux"
        ));
    }

    #[test]
    fn break_spaces_preserves_each_space_before_its_break() {
        assert_eq!(html_break_spaces_segments("a  b"), ["a ", " ", "b"]);
        assert_eq!(html_break_spaces_segments("  "), [" ", " "]);
    }

    #[test]
    fn controlled_segmentation_propagates_cancellation() {
        let text = "unbreakable".repeat(1024);
        let mut calls = 0;
        let result = html_break_spaces_segments_with_checkpoints(&text, &mut || {
            calls += 1;
            if calls == 4 { Err("cancelled") } else { Ok(()) }
        });
        assert_eq!(result, Err("cancelled"));
        assert_eq!(calls, 4);
    }

    #[test]
    fn first_unicode_scan_stops_before_consuming_the_65th_character() {
        // These include contexts that cannot be restarted safely at a fixed chunk boundary.
        for text in [
            "unbreakable".repeat(1024),
            "DOC-12345".repeat(1024),
            format!("a{}b", "\u{0301}".repeat(1024)),
            "\u{200d}".repeat(1024),
            "🇦".repeat(1024),
            " ".repeat(1024),
        ] {
            let mut calls = 0;
            let mut checkpoint = || {
                calls += 1;
                if calls == 2 { Err(()) } else { Ok(()) }
            };
            let chars = CheckpointChars {
                chars: text.char_indices(),
                checkpoint: &mut checkpoint,
                processed: 0,
                failed: false,
            };
            let mut opportunities = unicode_linebreak::linebreaks_iter(chars, text.len());
            while opportunities.next().is_some() {}
            let input = opportunities.get_mut();
            assert_eq!(input.processed, 64, "{text:?}");
            assert!(input.failed);
            let unread = text.char_indices().nth(64).unwrap().0;
            assert_eq!(input.chars.as_str(), &text[unread..]);
        }
    }

    #[test]
    fn checked_unicode_scan_keeps_context_across_checkpoint_boundaries() {
        for text in [
            format!("a{}b c", "\u{0301}".repeat(129)),
            format!("a{}b", " ".repeat(129)),
            "🇦".repeat(129),
            format!("👩{}👩", "\u{200d}".repeat(129)),
            "각나\r\n中文".repeat(32),
        ] {
            let mut checkpoint = || Ok(());
            let chars = CheckpointChars {
                chars: text.char_indices(),
                checkpoint: &mut checkpoint,
                processed: 0,
                failed: false,
            };
            assert!(
                unicode_linebreak::linebreaks_iter(chars, text.len())
                    .eq(unicode_linebreak::linebreaks(&text)),
                "{text:?}"
            );
        }
    }

    #[test]
    fn segment_metadata_distinguishes_conditional_glyphs_and_hard_breaks() {
        let mut checkpoint = || Ok::<(), &'static str>(());
        assert_eq!(
            html_break_spaces_segments_with_metadata_and_checkpoints(
                "alpha\u{00ad}beta\r\n中文",
                &mut checkpoint,
            )
            .unwrap(),
            [
                HtmlBreakSegment {
                    text: "alpha\u{00ad}",
                    end: HtmlBreakKind::SoftHyphen,
                },
                HtmlBreakSegment {
                    text: "beta\r\n",
                    end: HtmlBreakKind::Mandatory,
                },
                HtmlBreakSegment {
                    text: "中",
                    end: HtmlBreakKind::Ordinary,
                },
                HtmlBreakSegment {
                    text: "文",
                    end: HtmlBreakKind::Mandatory,
                },
            ]
        );
        assert_eq!(
            html_break_spaces_segments_with_metadata_and_checkpoints("a  ", &mut checkpoint)
                .unwrap(),
            [
                HtmlBreakSegment {
                    text: "a ",
                    end: HtmlBreakKind::Ordinary,
                },
                HtmlBreakSegment {
                    text: " ",
                    end: HtmlBreakKind::Mandatory,
                },
            ]
        );
        assert_eq!(
            html_break_spaces_segments_with_metadata_and_checkpoints(
                "alpha\u{00ad}",
                &mut checkpoint
            )
            .unwrap(),
            [HtmlBreakSegment {
                text: "alpha\u{00ad}",
                end: HtmlBreakKind::Mandatory,
            }]
        );
        assert_eq!(
            html_break_spaces_segments_with_metadata_and_checkpoints(
                "DOC-12345\r\nA-1",
                &mut checkpoint
            )
            .unwrap(),
            [
                HtmlBreakSegment {
                    text: "DOC-",
                    end: HtmlBreakKind::Ordinary,
                },
                HtmlBreakSegment {
                    text: "12345\r\n",
                    end: HtmlBreakKind::Mandatory,
                },
                HtmlBreakSegment {
                    text: "A-",
                    end: HtmlBreakKind::Ordinary,
                },
                HtmlBreakSegment {
                    text: "1",
                    end: HtmlBreakKind::Mandatory,
                },
            ]
        );
    }
}
