use super::tokens::{FlowchartLexicalEvent, ScannedEvent, ScannedTok as Tok};
use super::{LexError, Lexer};

impl<'input> Iterator for Lexer<'input> {
    type Item = FlowchartLexicalEvent;

    fn next(&mut self) -> Option<Self::Item> {
        self.next_borrowed()
            .map(|item| item.map(|(start, token, end)| (start, token.map_text(str::to_owned), end)))
    }
}

impl<'input> Lexer<'input> {
    #[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
    pub fn borrowed_events(
        &mut self,
    ) -> impl Iterator<Item = FlowchartLexicalEvent<&'input str>> + '_ {
        self.scanned_events().map(|item| {
            item.map(|(start, token, end)| (start, token.map_text(std::convert::identity), end))
        })
    }

    #[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
    pub(super) fn scanned_events(&mut self) -> impl Iterator<Item = ScannedEvent<'input>> + '_ {
        std::iter::from_fn(|| self.next_borrowed())
    }

    fn next_borrowed(&mut self) -> Option<ScannedEvent<'input>> {
        let item = self.next_token();
        self.after_vertex = matches!(
            &item,
            Some(Ok((
                _,
                Tok::Id(_) | Tok::NodeLabel(_) | Tok::ShapeData(_),
                _
            )))
        );
        #[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
        if let Some(Ok((_, token, _))) = &item {
            self.at_statement_start =
                matches!(token, Tok::Sep | Tok::KwEnd | Tok::AccessibilityValue(_));
        }
        item
    }
    fn next_token(&mut self) -> Option<ScannedEvent<'input>> {
        if let Some(tok) = self.pending.pop_front() {
            return Some(tok);
        }

        if self.pos >= self.input.len() {
            return None;
        }
        #[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
        if self.at_statement_start
            && !self.allow_header_direction
            && let Some(token) = self.lex_plain_arrow_statement()
        {
            return Some(Ok(token));
        }

        if let Some(token) = self.lex_whole_line_direction() {
            return Some(token);
        }

        // Mermaid's LINK and START_LINK rules precede NEWLINE/SPACE and include leading `\s*`.
        // Give an operator spanning line or Unicode whitespace the same longest-match priority.
        if let Some(res) = self.lex_arrow_and_label() {
            return Some(res);
        }

        if let Some(sep) = self.lex_sep() {
            self.allow_header_direction = false;
            return Some(Ok(sep));
        }
        self.skip_ws();
        if self.pos >= self.input.len() {
            return None;
        }
        if let Some(sep) = self.lex_sep() {
            self.allow_header_direction = false;
            return Some(Ok(sep));
        }
        if self.allow_header_direction {
            if let Some(direction) = self.lex_direction() {
                return Some(Ok(direction));
            }
            let start = self.pos;
            let rest = &self.input[start..];
            let value_len = rest
                .find(|ch| ch == ';' || super::is_ecmascript_trim_char(ch))
                .unwrap_or(rest.len());
            self.pos += rest.find(['\n', ';']).unwrap_or(rest.len());
            self.allow_header_direction = false;
            let span = merman_model::SourceSpan::new(start, start + value_len);
            return Some(Err({
                let error = LexError::with_span("invalid flowchart direction", span);
                #[cfg(feature = "editor-facts")]
                let error = error.expecting(super::FlowchartExpectationKind::DirectionValue, span);
                error
            }));
        }
        let start = self.pos;
        #[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
        if let Some(statement) = self.lex_accessibility_statement() {
            return Some(statement);
        }
        if let Some(error) = self.lex_reserved_token_error() {
            return Some(Err(error));
        }
        if let Some(tok) = self.lex_whole_line_direction() {
            return Some(tok);
        }
        #[cfg(feature = "editor-facts")]
        if let Some(tok) = self.lex_partial_direction_stmt() {
            return Some(tok);
        }
        if let Some(res) = self.lex_style_stmt() {
            return Some(res);
        }
        if let Some(res) = self.lex_classdef_stmt() {
            return Some(res);
        }
        if let Some(res) = self.lex_class_assign_stmt() {
            return Some(res);
        }
        if let Some(res) = self.lex_click_stmt() {
            return Some(res);
        }
        if let Some(res) = self.lex_link_style_stmt() {
            return Some(res);
        }
        if let Some(res) = self.lex_shape_data() {
            return Some(res);
        }
        if self.starts_with_kw("flowchart-elk") {
            self.pos += "flowchart-elk".len();
            self.allow_header_direction = true;
            return Some(Ok((start, Tok::KwFlowchartElk, self.pos)));
        }
        if self.starts_with_kw("swimlane-beta") {
            self.pos += "swimlane-beta".len();
            self.allow_header_direction = true;
            return Some(Ok((start, Tok::KwSwimlane, self.pos)));
        }
        if self.starts_with_kw("flowchart") {
            self.pos += "flowchart".len();
            self.allow_header_direction = true;
            return Some(Ok((start, Tok::KwFlowchart, self.pos)));
        }
        if self.starts_with_kw("graph") {
            self.pos += "graph".len();
            self.allow_header_direction = true;
            return Some(Ok((start, Tok::KwGraph, self.pos)));
        }
        if self.starts_with_kw("subgraph") {
            self.pos += "subgraph".len();
            let keyword_end = self.pos;
            if let Some(header) = self.lex_subgraph_header_after_keyword(start) {
                self.pending.push_back(header);
            }
            return Some(Ok((start, Tok::KwSubgraph, keyword_end)));
        }
        if self.starts_with_kw("end") {
            let end = start + "end".len();
            // The upstream END token owns its trailing whitespace, including the indentation
            // of the next statement. Keep a separator for the Rust statement-list grammar.
            let rest = &self.input[end..];
            let next = rest.trim_start_matches(super::is_ecmascript_trim_char);
            self.pos = self.input.len() - next.len();
            if self.pos > end {
                self.pending.push_back(Ok((end, Tok::Sep, self.pos)));
            }
            return Some(Ok((start, Tok::KwEnd, end)));
        }

        if let Some(tok) = self.lex_style_sep() {
            return Some(Ok(tok));
        }

        if let Some(res) = self.lex_node_label() {
            return Some(res);
        }

        if let Some(tok) = self.lex_edge_id() {
            return Some(Ok(tok));
        }

        if let Some(tok) = self.lex_amp() {
            return Some(Ok(tok));
        }

        if let Some(tok) = self.lex_id() {
            return Some(Ok(tok));
        }

        // Keep recovery and error spans on UTF-8 boundaries after an unsupported character.
        self.pos += self.input[start..].chars().next().unwrap().len_utf8();
        Some(Err(LexError::with_span(
            format!("Unexpected character at {start}"),
            merman_model::SourceSpan::new(start, self.pos),
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::super::Tok;
    use super::*;

    #[test]
    fn percent_markers_remain_identifier_tokens() {
        let source = "% %A A% A%%B %% %%tail\nC";
        let tokens = Lexer::new(source)
            .collect::<Result<Vec<_>, _>>()
            .expect("percent identifiers must tokenize");
        let ids = tokens
            .iter()
            .filter_map(|(start, token, end)| match token {
                Tok::Id(id) => {
                    assert_eq!(&source[*start..*end], id);
                    Some(id.as_str())
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(ids, ["%", "%A", "A%", "A%%B", "%%", "%%tail", "C"]);
        assert!(tokens.iter().any(|(_, token, _)| matches!(token, Tok::Sep)));
    }

    #[test]
    fn comma_identifiers_keep_literal_unicode_tokens_and_exact_byte_spans() {
        let source = "甲,乙:::hot\n,甲,,乙,\n";
        let tokens = Lexer::new(source)
            .collect::<Result<Vec<_>, _>>()
            .expect("Mermaid idStringToken accepts commas in literal identifiers");
        let ids = tokens
            .iter()
            .filter_map(|(start, token, end)| match token {
                Tok::Id(id) => {
                    assert_eq!(&source[*start..*end], id);
                    Some((id.as_str(), (*start, *end)))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            ids,
            [("甲,乙", (0, 7)), ("hot", (10, 13)), (",甲,,乙,", (14, 24))]
        );
        assert!(
            tokens
                .iter()
                .any(|(_, token, _)| matches!(token, Tok::StyleSep))
        );
    }

    #[test]
    fn leading_dot_identifiers_tokenize_without_consuming_dotted_links() {
        let source = "...\n.a\nA --> ...\nB .-> C\n";
        let tokens = Lexer::new(source)
            .collect::<Result<Vec<_>, _>>()
            .expect("Mermaid NODE_STRING accepts a leading dot");
        let ids = tokens
            .iter()
            .filter_map(|(start, token, end)| match token {
                Tok::Id(id) => {
                    assert_eq!(&source[*start..*end], id);
                    Some((id.as_str(), (*start, *end)))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            ids,
            [
                ("...", (0, 3)),
                (".a", (4, 6)),
                ("A", (7, 8)),
                ("...", (13, 16)),
                ("B", (17, 18)),
                ("C", (23, 24)),
            ]
        );
    }

    #[test]
    fn unsupported_unicode_recovery_keeps_character_boundaries() {
        let mut lexer = Lexer::new("😀A");
        assert!(lexer.next().unwrap().is_err());
        let (start, token, end) = lexer.next().unwrap().unwrap();
        assert!(matches!(token, Tok::Id(ref id) if id == "A"));
        assert_eq!((start, end), (4, 5));
        assert!(lexer.next().is_none());
    }
}
