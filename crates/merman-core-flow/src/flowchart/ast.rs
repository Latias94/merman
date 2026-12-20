#[cfg(feature = "editor-facts")]
use super::FlowchartLexicalExpectation;
#[cfg(any(test, feature = "editor-facts"))]
use super::LexError;
#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
use super::tokens::LabeledText;
#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
use super::{LinkToken, SubgraphHeader};
use merman_model::SourceSpan;
#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
use std::num::NonZeroUsize;
#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
use std::ops::Range;

#[derive(Debug, Clone, Copy, Default)]
#[cfg_attr(
    not(any(feature = "lean-flowchart", feature = "diagram-swimlane")),
    allow(
        dead_code,
        reason = "Agentflow shares presentation lexing but does not consume Flowchart grammar and recovery payloads."
    )
)]
#[cfg(feature = "editor-facts")]
pub struct FlowchartDirectiveEditorEvidence {
    expected_syntax: [Option<FlowchartLexicalExpectation>; 3],
}

#[cfg(feature = "editor-facts")]
impl FlowchartDirectiveEditorEvidence {
    pub fn new(
        directive: FlowchartLexicalExpectation,
        first: Option<FlowchartLexicalExpectation>,
        following: Option<FlowchartLexicalExpectation>,
    ) -> Self {
        Self {
            expected_syntax: [Some(directive), first, following],
        }
    }

    #[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
    pub fn iter(&self) -> impl Iterator<Item = FlowchartLexicalExpectation> + '_ {
        self.expected_syntax.iter().flatten().copied()
    }
}

#[derive(Debug, Clone, Copy, Default)]
#[cfg(feature = "editor-facts")]
pub struct FlowchartClickEditorEvidence {
    action: Option<FlowchartLexicalExpectation>,
    payload: Option<FlowchartLexicalExpectation>,
}

#[cfg(feature = "editor-facts")]
impl FlowchartClickEditorEvidence {
    pub fn new(action: Option<SourceSpan>, payload: Option<SourceSpan>) -> Self {
        Self {
            action: action.map(|span| {
                FlowchartLexicalExpectation::new(
                    super::FlowchartExpectationKind::InteractionAction,
                    span,
                )
            }),
            payload: payload.map(|span| {
                FlowchartLexicalExpectation::new(super::FlowchartExpectationKind::Payload, span)
            }),
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = FlowchartLexicalExpectation> + '_ {
        [self.action, self.payload].into_iter().flatten()
    }
}

#[derive(Debug, Clone)]
pub struct StyleStmt {
    pub target: String,
    pub target_span: Option<SourceSpan>,
    pub styles: Vec<String>,
    #[cfg(feature = "editor-facts")]
    pub styles_text: Option<String>,
    #[cfg(feature = "editor-facts")]
    pub styles_span: Option<SourceSpan>,
    #[cfg(feature = "editor-facts")]
    pub editor_evidence: FlowchartDirectiveEditorEvidence,
}

#[derive(Debug, Clone)]
pub struct ClassDefStmt {
    pub ids: Vec<String>,
    #[cfg(feature = "editor-facts")]
    pub id_spans: Vec<SourceSpan>,
    pub styles: Vec<String>,
    #[cfg(feature = "editor-facts")]
    pub styles_text: Option<String>,
    #[cfg(feature = "editor-facts")]
    pub styles_span: Option<SourceSpan>,
    #[cfg(feature = "editor-facts")]
    pub editor_evidence: FlowchartDirectiveEditorEvidence,
}

#[derive(Debug, Clone)]
pub struct ClassAssignStmt {
    pub targets: Vec<String>,
    #[cfg(feature = "editor-facts")]
    pub target_spans: Vec<SourceSpan>,
    pub class_name: String,
    #[cfg(feature = "editor-facts")]
    pub class_name_span: Option<SourceSpan>,
    #[cfg(feature = "editor-facts")]
    pub editor_evidence: FlowchartDirectiveEditorEvidence,
}

#[derive(Debug, Clone)]
pub enum ClickAction {
    Callback,
    Link {
        href: String,
        target: Option<String>,
    },
}

#[derive(Debug, Clone)]
#[cfg_attr(
    not(any(feature = "lean-flowchart", feature = "diagram-swimlane")),
    allow(
        dead_code,
        reason = "Agentflow shares presentation lexing but does not consume Flowchart grammar and recovery payloads."
    )
)]
pub struct ClickStmt {
    pub ids: Vec<String>,
    #[cfg(feature = "editor-facts")]
    pub id_spans: Vec<SourceSpan>,
    pub tooltip: Option<String>,
    pub action: ClickAction,
    #[cfg(feature = "editor-facts")]
    pub editor_evidence: FlowchartDirectiveEditorEvidence,
    #[cfg(feature = "editor-facts")]
    pub interaction_evidence: FlowchartClickEditorEvidence,
    #[cfg(any(test, feature = "editor-facts"))]
    pub recovery_error: Option<LexError>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkStylePos {
    Default,
    Index(usize),
}

#[derive(Debug, Clone)]
pub struct LinkStyleStmt {
    pub positions: Vec<LinkStylePos>,
    pub interpolate: Option<String>,
    pub styles: Vec<String>,
}

#[derive(Debug, Clone)]
#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
pub struct FlowchartAst<Text = String> {
    pub keyword: String,
    pub direction: Option<String>,
    pub header_span: SourceSpan,
    pub(super) statements: StatementArena<Text>,
    pub(super) root: StatementList,
}

#[derive(Debug, Clone)]
#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
pub struct SubgraphBlock {
    pub header: SubgraphHeader,
    pub(super) statements: StatementList,
}

#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
pub(super) const SHAPE_DATA_CHECKPOINT_INTERVAL: usize = 128;

#[derive(Debug, Clone)]
#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
pub struct ShapeData {
    pub yaml: String,
    pub span: SourceSpan,
}

/// An authored node occurrence. Database defaults and mutations are applied during replay.
#[derive(Debug, Clone)]
#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
pub struct NodeAction<Text = String> {
    pub id: Text,
    pub id_span: Option<SourceSpan>,
    attributes: Option<NonZeroUsize>,
}

#[derive(Debug, Clone)]
#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
pub struct NodeAttributes<Label = String> {
    pub label: Option<LabeledText<Label>>,
    pub shape: Option<Label>,
    pub shape_data: Option<ShapeData>,
    pub classes: Vec<String>,
}

#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
impl<Text> NodeAction<Text> {
    pub fn is_explicit(&self) -> bool {
        self.attributes.is_some()
    }
}

/// One authored operator between adjacent node groups, with its admitted Cartesian count.
#[derive(Debug, Clone)]
#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
pub struct EdgeSegment<Text = String> {
    pub(super) id: Option<Text>,
    pub(super) link: LinkToken<Text>,
    pub(super) label: Option<LabeledText>,
    pub(super) edge_count: usize,
}

#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
impl<Text: AsRef<str>> EdgeSegment<Text> {
    pub fn edge_count(&self) -> usize {
        self.edge_count
    }

    /// Replays the admitted pairs of the two adjacent groups in source expansion order.
    pub fn edges<'a>(
        &'a self,
        from: &'a [NodeAction<Text>],
        to: &'a [NodeAction<Text>],
    ) -> impl Iterator<Item = EdgeAction<'a, Text>> + 'a {
        let named_source = from.last().map(|node| node.id.as_ref());
        let named_target = to.first().map(|node| node.id.as_ref());
        let id = self.id.as_ref().map(AsRef::as_ref);
        let link = &self.link;
        let label = self.label.as_ref();
        from.iter().flat_map(move |source| {
            let from = source.id.as_ref();
            // Any occurrence of a matching ID is eligible, including repeated endpoints.
            let id = id.filter(|_| Some(from) == named_source);
            to.iter().map(move |target| {
                let to = target.id.as_ref();
                EdgeAction {
                    from,
                    to,
                    id: id.filter(|_| Some(to) == named_target),
                    link,
                    label,
                }
            })
        })
    }
}

/// A borrowed edge from an admitted Cartesian product.
#[derive(Debug, Clone, Copy)]
#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
pub struct EdgeAction<'a, Text = String> {
    pub from: &'a str,
    pub to: &'a str,
    pub id: Option<&'a str>,
    pub link: &'a LinkToken<Text>,
    pub label: Option<&'a LabeledText>,
}

#[derive(Debug, Clone)]
#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
pub enum Stmt<Text = String> {
    /// Segment `i` joins node groups `i` and `i + 1`.
    Chain {
        node_groups: Range<usize>,
        edge_segments: Range<usize>,
    },
    Node(usize),
    Subgraph(SubgraphBlock),
    AccessibilityValue(String),
    Direction(String),
    Style(StyleStmt),
    ClassDef(ClassDefStmt),
    ClassAssign(ClassAssignStmt),
    Click(ClickStmt),
    LinkStyle(LinkStyleStmt),
    ShapeData {
        target: Text,
        target_span: Option<SourceSpan>,
        data: ShapeData,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
pub(super) struct StatementId(usize);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
pub(super) struct StatementList {
    head: Option<StatementId>,
}

#[derive(Debug, Clone)]
#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
struct StatementRecord<Text> {
    statement: Stmt<Text>,
    next: Option<StatementId>,
}

/// Each parser fragment owns only IDs; the arena owns every statement exactly once.
#[derive(Debug, Clone)]
#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
pub(super) struct StatementArena<Text, Label = String> {
    pub(super) compatibility_policy: merman_model::config::CompatibilityPolicy,
    records: Vec<StatementRecord<Text>>,
    pub(super) occurrences: Vec<NodeAction<Text>>,
    node_attributes: Vec<NodeAttributes<Label>>,
    pub(super) groups: Vec<Range<usize>>,
    pub(super) segments: Vec<EdgeSegment<Text>>,
    pub(super) edge_count: usize,
    pub(super) edge_name_risk: bool,
    construction_steps: usize,
    subgraph_count: usize,
    shape_data_chain_checkpoints: usize,
    has_shape_data: bool,
}

#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
#[derive(Default)]
pub(super) struct StatementListBuilder {
    list: StatementList,
    tail: Option<StatementId>,
}

#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
impl StatementListBuilder {
    pub(super) fn finish(self) -> StatementList {
        self.list
    }

    pub(super) fn push<Text>(
        &mut self,
        statement: Stmt<Text>,
        arena: &mut StatementArena<Text>,
        control: &merman_model::OperationControl,
    ) -> merman_model::OperationControlResult<()> {
        arena.checkpoint(control)?;
        let id = StatementId(arena.records.len());
        arena.records.push(StatementRecord {
            statement,
            next: None,
        });
        arena.checkpoint(control)?;
        if let Some(tail) = self.tail.replace(id) {
            arena.records[tail.0].next = Some(id);
        } else {
            self.list.head = Some(id);
        }
        Ok(())
    }
}

#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
impl<Text, Label> StatementArena<Text, Label> {
    pub(super) fn new(compatibility_policy: merman_model::config::CompatibilityPolicy) -> Self {
        Self {
            compatibility_policy,
            records: Vec::new(),
            occurrences: Vec::new(),
            node_attributes: Vec::new(),
            groups: Vec::new(),
            segments: Vec::new(),
            edge_count: 0,
            construction_steps: 0,
            edge_name_risk: false,
            subgraph_count: 0,
            shape_data_chain_checkpoints: 0,
            has_shape_data: false,
        }
    }

    pub(super) fn push_occurrence(
        &mut self,
        id: Text,
        span: SourceSpan,
        attributes: NodeAttributes<Label>,
    ) -> usize
    where
        Text: AsRef<str>,
    {
        self.edge_name_risk |= id.as_ref().as_bytes().contains(&b'_');
        let attributes = if attributes.label.is_some()
            || attributes.shape_data.is_some()
            || !attributes.classes.is_empty()
        {
            self.node_attributes.push(attributes);
            NonZeroUsize::new(self.node_attributes.len())
        } else {
            None
        };
        let index = self.occurrences.len();
        self.occurrences.push(NodeAction {
            id,
            id_span: Some(span),
            attributes,
        });
        index
    }

    pub(super) fn mark_subgraph(&mut self) {
        self.subgraph_count += 1;
    }

    pub(super) fn mark_shape_data(&mut self) {
        self.has_shape_data = true;
    }

    pub(super) fn record_chain_node_count(&mut self, count: usize) {
        self.shape_data_chain_checkpoints += count.div_ceil(SHAPE_DATA_CHECKPOINT_INTERVAL);
    }

    pub(super) fn checkpoint(
        &mut self,
        control: &merman_model::OperationControl,
    ) -> merman_model::OperationControlResult<()> {
        self.advance_construction(1, control)
    }

    pub(super) fn advance_construction(
        &mut self,
        mut count: usize,
        control: &merman_model::OperationControl,
    ) -> merman_model::OperationControlResult<()> {
        while count > 0 {
            let offset = self.construction_steps % 128;
            if offset == 0 {
                control.checkpoint()?;
            }
            let batch = count.min(128 - offset);
            self.construction_steps = self.construction_steps.saturating_add(batch);
            count -= batch;
        }
        Ok(())
    }
}

#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
impl<Text, Label> StatementArena<Text, Label> {
    pub(super) fn node(&self, index: usize) -> &NodeAction<Text> {
        &self.occurrences[index]
    }

    pub(super) fn node_attributes(
        &self,
        node: &NodeAction<Text>,
    ) -> Option<&NodeAttributes<Label>> {
        node.attributes
            .map(|index| &self.node_attributes[index.get() - 1])
    }

    pub(super) fn node_groups(
        &self,
        groups: Range<usize>,
    ) -> impl DoubleEndedIterator<Item = &[NodeAction<Text>]> + ExactSizeIterator + '_ {
        self.groups[groups]
            .iter()
            .map(|range| &self.occurrences[range.clone()])
    }

    pub(super) fn edge_segments(&self, segments: Range<usize>) -> &[EdgeSegment<Text>] {
        &self.segments[segments]
    }

    pub(super) fn subgraph_count(&self) -> usize {
        self.subgraph_count
    }

    pub(super) fn shape_data_free_checkpoint_count(&self, events: usize) -> Option<usize> {
        if self.has_shape_data {
            return None;
        }
        let event_checkpoints = events.div_ceil(SHAPE_DATA_CHECKPOINT_INTERVAL);
        Some(event_checkpoints + self.shape_data_chain_checkpoints + 1)
    }

    pub(super) fn ast_event_count(&self) -> usize {
        self.records.len() + self.subgraph_count
    }
}

#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
impl<Text> FlowchartAst<Text> {
    pub fn node(&self, index: usize) -> &NodeAction<Text> {
        self.statements.node(index)
    }

    pub fn node_attributes(&self, node: &NodeAction<Text>) -> Option<&NodeAttributes> {
        self.statements.node_attributes(node)
    }

    pub fn node_groups(
        &self,
        groups: Range<usize>,
    ) -> impl DoubleEndedIterator<Item = &[NodeAction<Text>]> + ExactSizeIterator + '_ {
        self.statements.node_groups(groups)
    }

    pub fn edge_segments(&self, segments: Range<usize>) -> &[EdgeSegment<Text>] {
        self.statements.edge_segments(segments)
    }

    #[cfg(test)]
    pub(super) fn flat_statement_count(&self) -> Option<usize> {
        (self.statements.subgraph_count() == 0).then(|| self.statements.ast_event_count())
    }

    pub fn walk(&self) -> impl Iterator<Item = StatementEvent<'_, Text>> + '_ {
        StatementWalk {
            arena: &self.statements,
            frames: vec![StatementWalkFrame {
                next: self.root.head,
                finish: None,
            }],
        }
    }
}

#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
pub enum StatementEvent<'a, Text = String> {
    Enter(&'a Stmt<Text>),
    Exit(&'a SubgraphBlock),
}

#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
struct StatementWalkFrame {
    next: Option<StatementId>,
    finish: Option<StatementId>,
}

#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
pub(super) struct StatementWalk<'a, Text> {
    arena: &'a StatementArena<Text>,
    frames: Vec<StatementWalkFrame>,
}

#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
impl<'a, Text: 'a> Iterator for StatementWalk<'a, Text> {
    type Item = StatementEvent<'a, Text>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let frame = self.frames.last_mut()?;
            if let Some(id) = frame.next {
                let record = &self.arena.records[id.0];
                frame.next = record.next;
                if let Stmt::Subgraph(subgraph) = &record.statement {
                    self.frames.push(StatementWalkFrame {
                        next: subgraph.statements.head,
                        finish: Some(id),
                    });
                }
                return Some(StatementEvent::Enter(&record.statement));
            }
            let frame = self.frames.pop()?;
            if let Some(id) = frame.finish
                && let Stmt::Subgraph(subgraph) = &self.arena.records[id.0].statement
            {
                return Some(StatementEvent::Exit(subgraph));
            }
        }
    }
}

#[cfg(all(test, any(feature = "lean-flowchart", feature = "diagram-swimlane")))]
mod tests {
    use super::*;
    use merman_model::{CancelReason, OperationControl};

    #[test]
    fn batched_construction_stops_before_the_same_pair_as_single_steps() {
        for start in [0, 1, 127, 128, 129, usize::MAX - 130] {
            for count in [0, 1, 127, 128, 129, 385] {
                for allowed in 0..=4 {
                    let mut arena = syntax("flowchart TD\nA\n").statements;
                    arena.construction_steps = start;
                    let control = OperationControl::new();
                    control.cancel_after_checkpoints(allowed);
                    let mut expected = start;
                    let mut polls = 0;
                    for _ in 0..count {
                        if expected.is_multiple_of(128) {
                            polls += 1;
                            if polls > allowed {
                                break;
                            }
                        }
                        expected = expected.saturating_add(1);
                    }
                    assert_eq!(
                        arena.advance_construction(count, &control).is_err(),
                        polls > allowed
                    );
                    assert_eq!(arena.construction_steps, expected);
                }
            }
        }
    }

    fn syntax(source: &str) -> FlowchartAst {
        use super::super::{Lexer, parse_flowchart};

        let control = OperationControl::new();
        let lexer = Lexer::new(source).with_control(&control);
        parse_flowchart(lexer, &control, 500, source.len())
            .unwrap()
            .unwrap()
    }

    #[test]
    fn flowchart_statement_arena_keeps_wide_carrier_work_linear() {
        for width in [1, 32, 1024] {
            let mut source = String::from("flowchart TB\n");
            for index in 0..width {
                source.push_str(&format!("n{index}\n"));
            }
            let ast = syntax(&source);
            assert_eq!(ast.statements.records.len(), width);
            assert_eq!(ast.flat_statement_count(), Some(width));
            assert_eq!(ast.statements.construction_steps, width * 2);
            let ids = ast
                .walk()
                .map(|event| match event {
                    StatementEvent::Enter(Stmt::Node(node)) => ast.node(*node).id.clone(),
                    _ => panic!("expected a flat node statement"),
                })
                .collect::<Vec<_>>();
            assert_eq!(
                ids,
                (0..width)
                    .map(|index| format!("n{index}"))
                    .collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn flowchart_statement_walker_preserves_enter_and_completion_order() {
        let source = "flowchart TB\nsubgraph outer\nA\nsubgraph inner\nB\nend\nC\nend\nD\n";
        let ast = syntax(source);
        let events = ast
            .walk()
            .map(|event| match event {
                StatementEvent::Enter(Stmt::Subgraph(subgraph)) => {
                    format!("enter:{}", subgraph.header.raw_id)
                }
                StatementEvent::Exit(subgraph) => format!("exit:{}", subgraph.header.raw_id),
                StatementEvent::Enter(Stmt::Node(node)) => ast.node(*node).id.clone(),
                _ => panic!("unexpected statement"),
            })
            .collect::<Vec<_>>();
        assert_eq!(
            events,
            [
                "enter:outer",
                "A",
                "enter:inner",
                "B",
                "exit:inner",
                "C",
                "exit:outer",
                "D"
            ]
        );
        assert_eq!(ast.statements.records.len(), 6);
        assert_eq!(ast.flat_statement_count(), None);
        assert_eq!(ast.statements.construction_steps, 12);
    }

    #[test]
    fn flowchart_nested_parser_completion_observes_cancellation_with_flat_fragments() {
        use super::super::Tok;
        use std::cell::Cell;

        let mut tokens = vec![Tok::<String>::Sep; 126];
        tokens.extend([Tok::KwFlowchart, Tok::Sep]);
        for _ in 0..512 {
            tokens.extend([
                Tok::KwSubgraph,
                Tok::SubgraphHeader(SubgraphHeader {
                    raw_id: "g".to_string(),
                    raw_title: "g".to_string(),
                    ..SubgraphHeader::default()
                }),
                Tok::Sep,
            ]);
        }
        let first_close = tokens.len();
        tokens.extend(std::iter::repeat_n(Tok::KwEnd, 512));
        let seen = Cell::new(0);
        let control = OperationControl::new();
        // Arena construction checks again before the next token delivery checkpoint.
        control.cancel_after_checkpoints(first_close / 128 + 2);
        let result = super::super::parse_flowchart(
            tokens.into_iter().enumerate().map(|(index, token)| {
                seen.set(index + 1);
                Ok((index, token, index + 1))
            }),
            &control,
            500,
            first_close + 512,
        );
        assert_eq!(result.unwrap_err().reason, CancelReason::Requested);
        assert_eq!(seen.get(), first_close + 65);
        syntax("flowchart TB\nA-->B\n");
    }
}
