//! Ishikawa physical-line syntax and flat cause-tree construction.

use merman_model::families::ishikawa::{IshikawaDiagramModel, IshikawaNode};
use merman_model::text::is_ecmascript_whitespace;
use merman_model::{OperationControl, OperationControlResult, SourceSpan};

#[derive(Debug)]
pub struct IshikawaSyntaxNode {
    pub raw_level: usize,
    pub text: String,
    #[cfg(feature = "editor-facts")]
    pub span: SourceSpan,
    #[cfg(feature = "editor-facts")]
    pub selection: SourceSpan,
}

#[derive(Debug)]
pub enum IshikawaSyntaxError {
    MissingHeader,
    InvalidHeader(SourceSpan),
    InvalidNode(SourceSpan),
}

#[derive(Debug)]
pub struct IshikawaSyntax {
    pub nodes: Vec<IshikawaSyntaxNode>,
    pub first_error: Option<IshikawaSyntaxError>,
}

/// Scans physical lines, retaining the first error and any later nodes for recovery.
///
/// Spans are UTF-8 byte offsets in `code`. The scan checkpoints before each physical
/// line, including trivia. The caller brackets the scan and any editor projection with
/// the operation's entry and successful-completion checkpoints.
pub fn scan_ishikawa_lines_controlled(
    code: &str,
    control: &OperationControl,
) -> OperationControlResult<IshikawaSyntax> {
    let mut nodes = Vec::new();
    let mut offset = 0usize;
    let mut header_seen = false;
    let mut header_end = None;
    let mut first_error = None;

    for segment in code.split_inclusive('\n') {
        control.checkpoint()?;
        let line_start = offset;
        offset += segment.len();
        let line = segment.strip_suffix('\n').unwrap_or(segment);
        let line = line.strip_suffix('\r').unwrap_or(line);
        let trimmed = line.trim_start_matches(is_ecmascript_whitespace);
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with("%%") {
            header_end = None;
            continue;
        }

        let text = if !header_seen {
            let Some(rest) = strip_ishikawa_keyword(trimmed) else {
                first_error.get_or_insert(IshikawaSyntaxError::InvalidHeader(SourceSpan::new(
                    line_start,
                    line_start + line.len(),
                )));
                continue;
            };
            header_seen = true;
            let body = rest.trim_start_matches(is_ecmascript_whitespace);
            if body.is_empty() {
                header_end = Some(line_start + line.len() - rest.len());
                continue;
            }
            if body.starts_with("%%") {
                continue;
            }
            body
        } else {
            if let Some(end) = header_end.take()
                && !matches!(&code[end..line_start], "\n" | "\r\n")
            {
                first_error.get_or_insert(IshikawaSyntaxError::InvalidNode(SourceSpan::new(
                    end, line_start,
                )));
            }
            trimmed
        };

        let span = SourceSpan::new(line_start, line_start + line.len());
        if strip_ishikawa_keyword(text).is_some() {
            first_error.get_or_insert(IshikawaSyntaxError::InvalidNode(span));
            continue;
        }
        let indent = line.len() - trimmed.len();
        #[cfg(feature = "editor-facts")]
        let start = line_start + line.len() - text.len();
        let text = text.trim_end_matches(is_ecmascript_whitespace);
        nodes.push(IshikawaSyntaxNode {
            raw_level: line[..indent].encode_utf16().count(),
            text: text.to_string(),
            #[cfg(feature = "editor-facts")]
            span,
            #[cfg(feature = "editor-facts")]
            selection: SourceSpan::new(start, start + text.len()),
        });
    }

    if !header_seen {
        first_error.get_or_insert(IshikawaSyntaxError::MissingHeader);
    }

    Ok(IshikawaSyntax { nodes, first_error })
}

fn strip_ishikawa_keyword(input: &str) -> Option<&str> {
    ["ishikawa-beta", "ishikawa"]
        .into_iter()
        .find_map(|keyword| {
            let (prefix, rest) = input.split_at_checked(keyword.len())?;
            (prefix.eq_ignore_ascii_case(keyword)
                && rest
                    .as_bytes()
                    .first()
                    .is_none_or(|byte| !byte.is_ascii_alphanumeric() && *byte != b'_'))
            .then_some(rest)
        })
}

/// Builds the flat cause tree from accepted nodes in source order.
///
/// The caller supplies labels after applying its configuration-dependent sanitization.
pub fn build_ishikawa_model_controlled(
    nodes: Vec<IshikawaSyntaxNode>,
    control: &OperationControl,
) -> OperationControlResult<IshikawaDiagramModel> {
    let mut iter = nodes.into_iter();
    let Some(root) = iter.next() else {
        return Ok(IshikawaDiagramModel::default());
    };
    let mut arena = vec![IshikawaNode {
        text: root.text,
        children: Vec::new(),
    }];
    let mut stack = vec![(0usize, 0usize)];
    let mut base_level = None;
    for flat in iter {
        control.checkpoint()?;
        let base = *base_level.get_or_insert(flat.raw_level);
        let level = flat.raw_level.saturating_sub(base) + 1;
        while stack.len() > 1
            && stack
                .last()
                .is_some_and(|(_, top_level)| *top_level >= level)
        {
            control.checkpoint()?;
            stack.pop();
        }
        let parent = stack.last().map(|(id, _)| *id).unwrap_or(0);
        let id = arena.len();
        arena.push(IshikawaNode {
            text: flat.text,
            children: Vec::new(),
        });
        arena[parent].children.push(id);
        stack.push((id, level));
    }
    control.checkpoint()?;
    Ok(IshikawaDiagramModel {
        title: Some(arena[0].text.clone()),
        root: Some(0),
        nodes: arena,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_model::OperationPhase;

    #[test]
    fn ishikawa_header_and_space_line_tokens_have_priority_over_text() {
        for source in [
            "Ishikawa-Beta\n\n\nR\n",
            "ishikawa \nR\n",
            "ishikawa\nProblem\n ISHIKAWA\n Cause\n",
            "ishikawa\nProblem\n ishikawa-beta extra\n",
            "ishikawa ISHIKAWA\n",
        ] {
            let parsed = scan_ishikawa_lines_controlled(source, &OperationControl::new()).unwrap();
            assert!(parsed.first_error.is_some(), "{source:?}");
        }
        for source in [
            "ishikawa\nR\n",
            "Ishikawa-Beta\nR\n\n Cause\n",
            "ishikawa R\n ishikawaX\n ishikawa_id\n",
        ] {
            let parsed = scan_ishikawa_lines_controlled(source, &OperationControl::new()).unwrap();
            assert!(parsed.first_error.is_none(), "{source:?}");
        }
    }

    #[test]
    fn ishikawa_builder_preserves_dedent_checkpoints_and_child_order() {
        let source = concat!(
            "ishikawa Problem\n",
            "  A\n",
            "    A detail\n",
            "      A subdetail\n",
            "  B\n",
        );
        let build = |allowed_checkpoints| {
            let control = OperationControl::new().for_phase(OperationPhase::Semantic);
            let syntax = scan_ishikawa_lines_controlled(source, &control).unwrap();
            assert!(syntax.first_error.is_none());
            control.cancel_after_checkpoints(allowed_checkpoints);
            build_ishikawa_model_controlled(syntax.nodes, &control)
        };

        // Four causes, three stack pops, and the final completion checkpoint.
        assert_eq!(build(7).unwrap_err().phase, OperationPhase::Semantic);
        let model = build(8).unwrap();
        assert_eq!(model.root, Some(0));
        assert_eq!(model.title.as_deref(), Some("Problem"));
        let labels: Vec<_> = model.nodes.iter().map(|node| node.text.as_str()).collect();
        assert_eq!(labels, ["Problem", "A", "A detail", "A subdetail", "B"]);
        assert_eq!(model.nodes[0].children, [1, 4]);
        assert_eq!(model.nodes[1].children, [2]);
        assert_eq!(model.nodes[2].children, [3]);
    }
}
