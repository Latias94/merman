use crate::error::{Error, Result};
use crate::options::{FailMode, Options, SourceMode};
use crate::render::{DiagramOrigin, read_include_mmd, render_mermaid_diagram, source_preview};
use merman_doc::BlockKind;
use syn::LitStr;

const MAX_EMBEDDED_DOC_BYTES: usize = 32 * 1024 * 1024;

pub(crate) struct DocFragment {
    pub(crate) text: LitStr,
    pub(crate) sugared: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct DocIndentation {
    pub(crate) sugared: usize,
    pub(crate) raw: usize,
}

/// Prepare the lexical comment sugar before rustdoc's common indentation pass.
/// Raw doc attributes are Markdown and must not lose literal list markers.
pub(crate) fn prepare_literal(literal: LitStr) -> DocFragment {
    let source = literal.span().source_text().unwrap_or_default();
    let block = source.starts_with("/**") || source.starts_with("/*!");
    let sugared = block || source.starts_with("///") || source.starts_with("//!");
    let text = if block {
        LitStr::new(&prepare_block_comment(&literal.value()), literal.span())
    } else {
        literal
    };
    DocFragment { text, sugared }
}

fn prepare_block_comment(text: &str) -> String {
    if !text.contains('\n') {
        return text.to_owned();
    }

    let mut lines = text.lines().collect::<Vec<_>>();
    let first = lines
        .iter()
        .position(|line| !line.trim().is_empty())
        .unwrap_or(lines.len());
    let end = lines
        .iter()
        .rposition(|line| !line.trim().is_empty())
        .map_or(first, |index| index + 1);
    let lines = &mut lines[first..end];
    let decorated_start = usize::from(
        lines
            .first()
            .is_some_and(|line| !line.trim_start().starts_with('*')),
    );
    let decorated = &mut lines[decorated_start..];
    if let Some(first_line) = decorated
        .iter()
        .copied()
        .find(|line| !line.trim().is_empty())
    {
        let column = leading_indentation(first_line);
        let prefix = &first_line[..column];
        if decorated.iter().all(|line| {
            let indentation = leading_indentation(line);
            line.trim().is_empty()
                || (indentation == column && line[indentation..].starts_with('*'))
        }) {
            for line in decorated {
                if let Some(after_prefix) = line.strip_prefix(prefix) {
                    *line = if after_prefix == "*"
                        || after_prefix.starts_with("* ")
                        || after_prefix.starts_with("**")
                    {
                        &after_prefix[1..]
                    } else {
                        after_prefix
                    };
                }
            }
        }
    }
    lines.join("\n")
}

pub(crate) fn common_indentation(fragments: &[DocFragment], dynamic: bool) -> DocIndentation {
    let has_sugared = fragments.iter().any(|fragment| fragment.sugared);
    let has_raw = dynamic || fragments.iter().any(|fragment| !fragment.sugared);
    let raw_offset = usize::from(has_sugared && has_raw);
    let mut minimum = if dynamic { raw_offset } else { usize::MAX };
    for fragment in fragments {
        let offset = if fragment.sugared { 0 } else { raw_offset };
        for line in fragment
            .text
            .value()
            .lines()
            .filter(|line| !line.trim().is_empty())
        {
            minimum = minimum.min(leading_indentation(line) + offset);
        }
    }
    if minimum == usize::MAX {
        minimum = 0;
    }
    DocIndentation {
        sugared: minimum,
        raw: minimum.saturating_sub(raw_offset),
    }
}

fn leading_indentation(line: &str) -> usize {
    line.bytes()
        .take_while(|byte| matches!(byte, b' ' | b'\t'))
        .count()
}

pub(crate) fn normalize_document(fragments: &[DocFragment], indentation: DocIndentation) -> String {
    let mut document = String::new();
    for fragment in fragments {
        let indentation = if fragment.sugared {
            indentation.sugared
        } else {
            indentation.raw
        };
        let text = fragment.text.value();
        if text.is_empty() {
            document.push('\n');
        }
        for line in text.lines() {
            document.push_str(unindent_line(line, indentation));
            document.push('\n');
        }
    }
    document.pop();
    document
}

fn unindent_line(line: &str, indentation: usize) -> &str {
    if line.trim().is_empty() {
        line
    } else {
        &line[leading_indentation(line).min(indentation)..]
    }
}

pub(crate) fn rewrite_document(source: &str, options: &Options, namespace: &str) -> Result<String> {
    rewrite_document_with_budget(source, options, namespace, MAX_EMBEDDED_DOC_BYTES)
}

fn rewrite_document_with_budget(
    source: &str,
    options: &Options,
    namespace: &str,
    max_embedded_bytes: usize,
) -> Result<String> {
    let mut output = String::with_capacity(source.len());
    let mut copied = 0;
    let mut index = 0;
    let mut embedded_bytes = 0_usize;
    merman_doc::visit_blocks(
        source,
        || Ok(()),
        |block| {
            let before = source.get(copied..block.span.start);
            let original = source.get(block.span.clone());
            let (Some(before), Some(original)) = (before, original) else {
                return Err(Error::new("invalid Mermaid block range in Markdown"));
            };
            output.push_str(before);
            let at_block = |message: &str| {
                Error::new(format!(
                    "Mermaid block at doc line {}, column {}: {message}",
                    block.location.line, block.location.column
                ))
            };
            let rendered = (|| {
                let (diagram_source, origin) = match block.kind {
                    BlockKind::Mermaid(source) => (source, DiagramOrigin::Inline),
                    BlockKind::Include(path) => {
                        (read_include_mmd(&path, options)?, DiagramOrigin::Include)
                    }
                    BlockKind::Invalid(error) => return Err(Error::new(error.to_string())),
                };
                let diagram =
                    render_mermaid_diagram(&diagram_source, index, options, namespace, origin)
                        .map_err(|err| match origin {
                            DiagramOrigin::Inline => Error::new(format!(
                                "near `{}`: {err}",
                                source_preview(&diagram_source)
                            )),
                            DiagramOrigin::Include => err,
                        })?;
                let mut html = String::new();
                merman_doc::write_diagram_html(
                    &mut html,
                    None,
                    &diagram_source,
                    diagram.variants(),
                    options.source == SourceMode::Details,
                )
                .map_err(|_| Error::new("failed to embed rendered SVG in Markdown"))?;
                Ok(html)
            })();
            match rendered {
                Ok(html) => {
                    let embedding = block.embedding.with_trailing_boundary();
                    embedded_bytes = embedding
                    .html_len(&html)
                    .and_then(|len| embedded_bytes.checked_add(len))
                    .filter(|&total| total <= max_embedded_bytes)
                    .ok_or_else(|| {
                        at_block(&format!(
                            "embedded diagram byte budget exceeded (limit {max_embedded_bytes} bytes per doc expansion); split the diagrams across documented items"
                        ))
                    })?;
                    embedding.write_html(&mut output, &html).map_err(|_| {
                        at_block("failed to embed diagram in its Markdown container")
                    })?;
                }
                Err(_) if options.fail == FailMode::KeepSource => output.push_str(original),
                Err(err) => return Err(at_block(&err.to_string())),
            }
            copied = block.span.end;
            index += 1;
            Ok(())
        },
    )?;
    output.push_str(&source[copied..]);
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_comment_decoration_preserves_markdown_emphasis() {
        assert_eq!(prepare_block_comment(" *emphasis* "), " *emphasis* ");
        assert_eq!(
            prepare_block_comment("\n * *emphasis*\n * Continued\n "),
            " *emphasis*\n Continued"
        );
        assert_eq!(
            prepare_block_comment("\n * List\n   * Nested\n "),
            " * List\n   * Nested"
        );
    }

    #[test]
    fn fragment_line_endings_preserve_only_intentional_blank_lines() {
        for (first, expected) in [
            ("First\n", "First\nSecond"),
            ("First\r\n", "First\nSecond"),
            ("First\n\n", "First\n\nSecond"),
        ] {
            let fragments = [first, "Second"].map(|text| DocFragment {
                text: LitStr::new(text, proc_macro2::Span::call_site()),
                sugared: false,
            });
            let indentation = common_indentation(&fragments, false);
            assert_eq!(normalize_document(&fragments, indentation), expected);
        }
    }

    #[test]
    fn normalizes_lines_and_multiline_fragments_without_flattening_code() {
        let sugared = |text| DocFragment {
            text: LitStr::new(text, proc_macro2::Span::call_site()),
            sugared: true,
        };
        let raw = |text| DocFragment {
            text: LitStr::new(text, proc_macro2::Span::call_site()),
            sugared: false,
        };
        let normalize = |fragments: &[DocFragment]| {
            normalize_document(fragments, common_indentation(fragments, false))
        };
        assert_eq!(
            normalize(&[sugared(" Intro"), sugared(""), sugared("     example")]),
            "Intro\n\n    example"
        );
        assert_eq!(
            normalize(&[raw("Intro\n\n    example")]),
            "Intro\n\n    example"
        );
        assert_eq!(
            normalize(&[raw(" \tIntro"), sugared("\t\t continuation")]),
            "Intro\ncontinuation"
        );
        assert_eq!(
            normalize(&[sugared("Intro"), sugared(""), sugared("    example")]),
            "Intro\n\n    example"
        );
    }
    #[test]
    #[cfg(all(
        feature = "diagram-flowchart",
        any(feature = "layout-dagre", feature = "layout-elk")
    ))]
    fn tolerant_mode_keeps_a_failed_block_and_renders_the_next() {
        let source =
            "include_mmd!(\"missing-test.mmd\")\n\n```mermaid\nflowchart TD\nA-->B\n```\n**After**";
        let options = Options {
            fail: FailMode::KeepSource,
            ..Options::default()
        };
        let output = rewrite_document(source, &options, "test").unwrap();
        assert!(output.contains("include_mmd!(\"missing-test.mmd\")"));
        assert!(output.contains("<svg"));
        assert!(output.contains("\n\n**After**"));
    }

    #[test]
    #[cfg(all(
        feature = "diagram-flowchart",
        any(feature = "layout-dagre", feature = "layout-elk")
    ))]
    fn expansion_charges_both_svg_variants_and_container_bytes_cumulatively() {
        let first = "> ```mermaid\n> flowchart TD\n> A-->B\n> ```";
        let options = Options {
            fail: FailMode::KeepSource,
            source: SourceMode::Details,
            ..Options::default()
        };
        let rendered = rewrite_document(first, &options, "test").unwrap();
        assert_eq!(rendered.matches("<svg").count(), 2);
        let limit = rendered.len();
        assert_eq!(
            rewrite_document_with_budget(first, &options, "test", limit).unwrap(),
            rendered
        );
        let error = rewrite_document_with_budget(first, &options, "test", limit - 1)
            .unwrap_err()
            .to_string();
        assert!(error.contains("doc line 1, column 3"), "{error}");
        let source = format!("{first}\n\n{first}");
        let error = rewrite_document_with_budget(&source, &options, "test", limit)
            .unwrap_err()
            .to_string();
        assert!(error.contains("doc line 6, column 3"), "{error}");
        assert!(
            error.contains(&format!("{limit} bytes per doc expansion")),
            "{error}"
        );
    }
}
