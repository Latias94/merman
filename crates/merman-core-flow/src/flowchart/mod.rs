//! Flowchart lexical events, source grammar actions, and semantic model construction.

#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
mod accessibility;
mod ast;
mod lex;
mod lexer;
mod lexer_iter;
mod link;
#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
mod parser;
#[cfg(feature = "editor-facts")]
mod shape_value;
#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
mod source;
#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
mod statement_sink;
mod text;
mod tokens;

#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
pub use accessibility::FlowchartAccessibility;
#[cfg(all(
    feature = "editor-facts",
    any(feature = "lean-flowchart", feature = "diagram-swimlane")
))]
pub use accessibility::{FlowchartAccessibilityDirective, FlowchartAccessibilityStatement};
pub use ast::{
    ClassAssignStmt, ClassDefStmt, ClickAction, ClickStmt, LinkStylePos, LinkStyleStmt, StyleStmt,
};
#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
pub use ast::{
    EdgeAction, EdgeSegment, FlowchartAst, NodeAction, ShapeData, StatementEvent, Stmt,
    SubgraphBlock,
};
#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
pub type NodeAttributes = ast::NodeAttributes<String>;
#[cfg(feature = "editor-facts")]
pub use ast::{FlowchartClickEditorEvidence, FlowchartDirectiveEditorEvidence};
use lexer::Lexer;
#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
pub use lexer::Lexer as FlowchartLexer;
#[cfg(feature = "editor-facts")]
pub use lexer::node_rename_text;
use link::{destruct_end_link, destruct_labeled_end_link, destruct_start_link};
use merman_model::families::flowchart::{FlowEdgeMarker, FlowEdgeStroke, FlowEdgeVisibility};
#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
pub use parser::{
    FlowchartExpectedTokens, FlowchartSyntaxDiagnostic, parse_flowchart,
    parse_flowchart_with_policy,
};
#[cfg(feature = "editor-facts")]
pub use shape_value::shape_value_expected_span;
#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
#[doc(hidden)]
pub use source::{
    IndexedFlowchartParseError, parse_indexed_flowchart, parse_indexed_flowchart_checked,
    parse_indexed_flowchart_with_policy_checked,
};
#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
pub use text::trim_flowdb_label_text;
use text::{is_ecmascript_trim_char, parse_edge_label_text, parse_label_text};
pub use tokens::LexError as FlowchartLexicalError;
pub use tokens::{ArrowToken, DirectionStatementToken, LinkToken, SubgraphHeader, TitleKind};
pub type LabeledText = tokens::LabeledText<String>;
pub type NodeLabelToken = tokens::NodeLabelToken<String>;
#[cfg(feature = "editor-facts")]
pub use tokens::{FlowchartExpectationKind, FlowchartLexicalExpectation};
#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
pub type FlowchartLexicalEvent<Text = String> = tokens::FlowchartLexicalEvent<Text>;
use tokens::LexError;
#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
pub use tokens::Tok as FlowchartToken;
#[cfg(any(feature = "editor-facts", test))]
use tokens::Tok;

#[cfg(all(test, any(feature = "lean-flowchart", feature = "diagram-swimlane")))]
#[test]
fn public_token_infers_identifier_type() {
    use FlowchartToken::Id;
    let token = FlowchartToken::Id("A");
    assert!(matches!(token, FlowchartToken::Id("A")));
    assert!(matches!(token, Id("A")));
}

#[cfg(any(
    feature = "lean-flowchart",
    feature = "diagram-swimlane",
    feature = "diagram-agentflow"
))]
pub(crate) mod retained {
    use super::LinkStylePos;
    use merman_model::resources::{InputResourceLimitId, InputResourcePolicy, ResourceProfile};
    use merman_model::{OperationControl, OperationControlResult};
    use std::collections::HashSet;

    pub(crate) const LIMIT_ERROR: &str = "Flow presentation exceeds the pre-admission limit for retained text bytes or directive items";
    const POLICY: InputResourcePolicy =
        InputResourcePolicy::for_profile(ResourceProfile::TrustedNative);

    #[derive(Clone, Copy, Default)]
    pub(crate) struct RetainedMaterialization {
        pub(crate) bytes: usize,
        pub(crate) items: usize,
    }

    impl RetainedMaterialization {
        pub(crate) fn charge(
            &mut self,
            copies: usize,
            bytes: usize,
            items: usize,
        ) -> Result<(), &'static str> {
            let bytes = copies
                .checked_mul(bytes)
                .and_then(|added| self.bytes.checked_add(added))
                .filter(|&total| {
                    POLICY
                        .value(InputResourceLimitId::MaxModelTextBytes)
                        .is_none_or(|max| total <= max)
                });
            let items = copies
                .checked_mul(items)
                .and_then(|added| self.items.checked_add(added))
                .filter(|&total| {
                    POLICY
                        .value(InputResourceLimitId::MaxModelItems)
                        .is_none_or(|max| total <= max)
                });
            let (Some(bytes), Some(items)) = (bytes, items) else {
                return Err(LIMIT_ERROR);
            };
            self.bytes = bytes;
            self.items = items;
            Ok(())
        }
    }

    pub(crate) fn style_size(
        styles: &[String],
        control: &OperationControl,
    ) -> OperationControlResult<(usize, bool)> {
        let mut bytes = 0usize;
        let mut has_fill = false;
        for (index, style) in styles.iter().enumerate() {
            if index.is_multiple_of(128) {
                control.checkpoint()?;
            }
            bytes = bytes.saturating_add(style.len());
            has_fill |= style.starts_with("fill");
        }
        Ok((bytes, has_fill))
    }

    pub(crate) fn unique_link_style_positions(
        positions: &[LinkStylePos],
        edge_count: usize,
        control: &OperationControl,
    ) -> OperationControlResult<Result<Vec<Option<usize>>, usize>> {
        let mut seen = HashSet::new();
        let mut unique = Vec::new();
        for (ordinal, position) in positions.iter().enumerate() {
            if ordinal.is_multiple_of(128) {
                control.checkpoint()?;
            }
            let index = match *position {
                LinkStylePos::Default => None,
                LinkStylePos::Index(index) if index < edge_count => Some(index),
                LinkStylePos::Index(index) => return Ok(Err(index)),
            };
            if seen.insert(index) {
                unique.push(index);
            }
        }
        Ok(Ok(unique))
    }

    pub(crate) fn extend_styles(
        destination: &mut Vec<String>,
        styles: &[String],
        control: &OperationControl,
    ) -> OperationControlResult<()> {
        for (index, style) in styles.iter().enumerate() {
            if index.is_multiple_of(128) {
                control.checkpoint()?;
            }
            destination.push(style.clone());
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn style_replay_checkpoints_inside_the_copy_and_deduplicates_positions() {
            let control = OperationControl::new();
            let mut positions = vec![LinkStylePos::Index(0); 25_000];
            positions.extend([LinkStylePos::Index(1), LinkStylePos::Index(0)]);
            assert_eq!(
                unique_link_style_positions(&positions, 2, &control)
                    .unwrap()
                    .unwrap(),
                [Some(0), Some(1)]
            );
            let styles = vec!["stroke:red".to_owned(); 512];
            let mut copied = Vec::new();
            control.cancel_after_checkpoints(1);
            assert!(extend_styles(&mut copied, &styles, &control).is_err());
            assert_eq!(copied, styles[..128]);
        }

        #[test]
        fn retained_materialization_ceiling_is_cumulative_and_checks_overflow() {
            let mut retained = RetainedMaterialization::default();
            retained.charge(1, 16 * 1024 * 1024, 200_000).unwrap();
            assert_eq!(retained.charge(1, 1, 0), Err(LIMIT_ERROR));
            assert_eq!(retained.charge(1, 0, 1), Err(LIMIT_ERROR));
            assert_eq!(retained.charge(usize::MAX, 2, 2), Err(LIMIT_ERROR));
            assert_eq!(retained.bytes, 16 * 1024 * 1024);
            assert_eq!(retained.items, 200_000);
        }
    }
}

/// The presentation statements whose lexical rules are shared by Flowchart and Agentflow.
#[cfg(feature = "diagram-agentflow")]
#[derive(Debug, Clone)]
pub enum PresentationStatement {
    Style(StyleStmt),
    ClassDef(ClassDefStmt),
    ClassAssign(ClassAssignStmt),
    Click(ClickStmt),
    LinkStyle(LinkStyleStmt),
}

#[cfg(feature = "diagram-agentflow")]
type PresentationLexResult = Result<(usize, PresentationStatement, usize), FlowchartLexicalError>;

/// Lexes a presentation statement using byte offsets relative to `source`.
///
/// The family applies the statement's effects in its own database replay.
#[cfg(feature = "diagram-agentflow")]
pub fn lex_presentation_statement(
    source: &str,
    control: &merman_model::OperationControl,
) -> merman_model::OperationControlResult<Option<PresentationLexResult>> {
    use tokens::ScannedTok as Tok;
    let lexer = Lexer::new(source);
    if !["style", "classDef", "class", "click", "linkStyle"]
        .iter()
        .any(|keyword| lexer.starts_with_kw(keyword))
    {
        return Ok(None);
    }
    for _ in source.as_bytes().chunks(4096) {
        control.checkpoint()?;
    }
    #[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
    let lexer = lexer.with_control(control);
    let mut lexer = lexer;
    let event = lexer
        .lex_style_stmt()
        .or_else(|| lexer.lex_classdef_stmt())
        .or_else(|| lexer.lex_class_assign_stmt())
        .or_else(|| lexer.lex_click_stmt())
        .or_else(|| lexer.lex_link_style_stmt());
    control.checkpoint()?;
    Ok(event.map(|event| {
        event.map(|(start, token, end)| {
            let statement = match token {
                Tok::StyleStmt(style) => PresentationStatement::Style(style),
                Tok::ClassDefStmt(class) => PresentationStatement::ClassDef(class),
                Tok::ClassAssignStmt(class) => PresentationStatement::ClassAssign(class),
                Tok::ClickStmt(click) => PresentationStatement::Click(click),
                Tok::LinkStyleStmt(style) => PresentationStatement::LinkStyle(style),
                _ => unreachable!("presentation lexer returns only presentation tokens"),
            };
            (start, statement, end)
        })
    }))
}

#[cfg(feature = "editor-facts")]
pub fn is_valid_editor_node_id(candidate: &str) -> bool {
    // A name is a fragment. The edited document supplies the actual following delimiter.
    let probe = [candidate, ";"].concat();
    let mut lexer = Lexer::new(&probe);
    matches!(
        (lexer.next(), lexer.next()),
        (Some(Ok((0, Tok::Id(_), end))), Some(Ok((_, Tok::Sep, _)))) if end == candidate.len()
    )
}
