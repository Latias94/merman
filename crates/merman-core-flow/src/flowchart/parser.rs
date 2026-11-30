//! Predictive grammar shared by Flowchart and Swimlane.

use super::ast::{EdgeSegment, NodeAction, StatementArena, StatementListBuilder};
use super::{
    FlowchartAst, FlowchartLexicalEvent, LabeledText, LexError, LinkToken, NodeLabelToken, Stmt,
    SubgraphBlock, SubgraphHeader, Tok,
};
use merman_core_preprocess::scan::TokenStream;
use merman_model::{OperationCancelled, OperationControl, OperationControlResult, SourceSpan};

type Token = (usize, Tok, usize);

macro_rules! terminals {
    ($($variant:ident $(($payload:tt))? => $name:literal),+ $(,)?) => {
        #[derive(Clone, Copy, PartialEq, Eq)]
        #[repr(u8)]
        enum Terminal { $($variant),+ }

        const TERMINAL_NAMES: &[&str] = &[$($name),+];

        impl Terminal {
            const fn variant_name(self) -> &'static str {
                match self {
                    $(Self::$variant => stringify!($variant)),+
                }
            }

            const fn of(token: &Tok) -> Self {
                match token {
                    $(Tok::$variant $(($payload))? => Self::$variant),+
                }
            }
        }
    };
}

// The ordered expectations are part of the existing diagnostic text.
terminals! {
    KwGraph => "\"graph\"",
    KwFlowchart => "\"flowchart\"",
    KwFlowchartElk => "\"flowchart-elk\"",
    KwSwimlane => "\"swimlane-beta\"",
    KwSubgraph => "\"subgraph\"",
    KwEnd => "\"end\"",
    Sep => "Sep",
    AccessibilityValue(_) => "AccessibilityValue",
    Amp => "Amp",
    StyleSep => "StyleSep",
    Direction(_) => "Direction",
    DirectionStmt(_) => "DirectionStmt",
    Id(_) => "Id",
    NodeLabel(_) => "NodeLabel",
    Arrow(_) => "Arrow",
    EdgeLabel(_) => "EdgeLabel",
    SubgraphHeader(_) => "SubgraphHeader",
    StyleStmt(_) => "StyleStmt",
    ClassDefStmt(_) => "ClassDefStmt",
    ClassAssignStmt(_) => "ClassAssignStmt",
    ClickStmt(_) => "ClickStmt",
    LinkStyleStmt(_) => "LinkStyleStmt",
    EdgeId(_) => "EdgeId",
    ShapeData(_) => "ShapeData",
}

use Terminal::{
    AccessibilityValue, Amp, Arrow, ClassAssignStmt, ClassDefStmt, ClickStmt, Direction,
    DirectionStmt, EdgeId, EdgeLabel, Id, KwEnd, KwFlowchart, KwFlowchartElk, KwGraph, KwSubgraph,
    KwSwimlane, LinkStyleStmt, NodeLabel, Sep, ShapeData, StyleSep, StyleStmt,
    SubgraphHeader as SubgraphHeaderToken,
};

/// Terminals accepted at a failing position, in Mermaid-compatible order.
#[derive(Debug, Clone, Copy, Default)]
pub struct FlowchartExpectedTokens(u32);

use FlowchartExpectedTokens as Expected;

impl Expected {
    const fn new(terminals: &[Terminal]) -> Self {
        let mut result = Self(0);
        let mut index = 0;
        while index < terminals.len() {
            result = result.with(terminals[index]);
            index += 1;
        }
        result
    }

    const fn one(terminal: Terminal) -> Self {
        Self(1 << terminal as u8)
    }

    const fn with(self, terminal: Terminal) -> Self {
        self.union(Self::one(terminal))
    }

    const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    const fn contains(self, terminal: Terminal) -> bool {
        self.0 & Self::one(terminal).0 != 0
    }

    pub fn names(self) -> impl Iterator<Item = &'static str> {
        TERMINAL_NAMES
            .iter()
            .copied()
            .enumerate()
            .filter_map(move |(index, name)| (self.0 & (1 << index) != 0).then_some(name))
    }
}

const SEPARATORS: Expected = Expected::new(&[Sep, AccessibilityValue]);
const HEADERS: Expected = Expected::new(&[KwGraph, KwFlowchart, KwFlowchartElk, KwSwimlane]);
const STATEMENTS: Expected = Expected::new(&[
    KwSubgraph,
    DirectionStmt,
    Id,
    StyleStmt,
    ClassDefStmt,
    ClassAssignStmt,
    ClickStmt,
    LinkStyleStmt,
]);
const BODY: Expected = STATEMENTS.union(SEPARATORS);
const CONTINUE_GROUP: Expected = Expected::new(&[Amp, Arrow, EdgeId]);

/// A failure in parser-input byte coordinates. Core assigns public wording and maps the spans.
#[derive(Debug)]
pub enum FlowchartSyntaxDiagnostic {
    User {
        message: String,
        span: Option<SourceSpan>,
        recovery_span: SourceSpan,
    },
    UnexpectedToken {
        token: &'static str,
        span: SourceSpan,
        expected: FlowchartExpectedTokens,
    },
    UnexpectedEof {
        offset: usize,
        expected: FlowchartExpectedTokens,
    },
}

enum Failure {
    Syntax(FlowchartSyntaxDiagnostic),
    Cancelled(OperationCancelled),
}

impl From<OperationCancelled> for Failure {
    fn from(error: OperationCancelled) -> Self {
        Self::Cancelled(error)
    }
}

type ParseResult<T> = Result<T, Failure>;

/// Parses one strict lexical stream with the resolved maxEdges limit.
pub fn parse_flowchart(
    events: impl Iterator<Item = FlowchartLexicalEvent>,
    control: &OperationControl,
    max_edges: usize,
    source_len: usize,
) -> OperationControlResult<Result<FlowchartAst, FlowchartSyntaxDiagnostic>> {
    let outcome = Parser {
        input: TokenStream::new(events, control),
        statements: StatementArena::default(),
        control,
        remaining_edges: max_edges,
        source_len,
    }
    .document();
    control.checkpoint()?;
    match outcome {
        Ok(ast) => Ok(Ok(ast)),
        Err(Failure::Syntax(error)) => Ok(Err(error)),
        Err(Failure::Cancelled(error)) => Err(error),
    }
}

#[derive(Clone, Copy, Default)]
enum BodyPosition {
    #[default]
    Start,
    AfterSeparator,
    AfterStatement,
}

#[derive(Default)]
struct Body {
    statements: StatementListBuilder,
    position: BodyPosition,
}

impl Body {
    fn expected(&self, next: Option<Terminal>, nested: bool) -> Expected {
        match (self.position, next, nested) {
            // These lookaheads completed the old statement list before failing at its boundary.
            (BodyPosition::AfterSeparator | BodyPosition::AfterStatement, None, true) => {
                Expected::one(KwEnd)
            }
            (BodyPosition::AfterSeparator | BodyPosition::AfterStatement, Some(KwEnd), false) => {
                Expected::default()
            }
            (position, _, _) => {
                let follow = match position {
                    BodyPosition::Start | BodyPosition::AfterSeparator => BODY,
                    BodyPosition::AfterStatement => SEPARATORS,
                };
                if nested { follow.with(KwEnd) } else { follow }
            }
        }
    }

    fn push(
        &mut self,
        statement: Stmt,
        arena: &mut StatementArena,
        control: &OperationControl,
    ) -> OperationControlResult<()> {
        self.position = BodyPosition::AfterStatement;
        self.statements.push(statement, arena, control)
    }
}

struct SubgraphFrame {
    header: SubgraphHeader,
    outer: Body,
}

struct Parser<'a, I: Iterator> {
    input: TokenStream<'a, I>,
    statements: StatementArena,
    control: &'a OperationControl,
    remaining_edges: usize,
    source_len: usize,
}

impl<I: Iterator<Item = FlowchartLexicalEvent>> Parser<'_, I> {
    fn peek(&mut self) -> ParseResult<Option<Terminal>> {
        match self.input.peek()? {
            Some(Ok((_, token, _))) => Ok(Some(Terminal::of(token))),
            Some(Err(error)) => {
                let error = error.clone();
                Err(self.user_error(error))
            }
            None => Ok(None),
        }
    }

    fn require(&mut self, expected: Expected) -> ParseResult<Token> {
        match self.input.bump()? {
            Some(Ok(token)) if expected.contains(Terminal::of(&token.1)) => Ok(token),
            event => Err(self.failed(event, expected)),
        }
    }

    fn unexpected<T>(&mut self, expected: Expected) -> ParseResult<T> {
        let event = self.input.bump()?;
        Err(self.failed(event, expected))
    }

    fn failed(&self, event: Option<FlowchartLexicalEvent>, expected: Expected) -> Failure {
        Failure::Syntax(match event {
            Some(Ok((start, token, end))) => FlowchartSyntaxDiagnostic::UnexpectedToken {
                token: Terminal::of(&token).variant_name(),
                span: SourceSpan::new(start, end),
                expected,
            },
            Some(Err(error)) => return self.user_error(error),
            None => FlowchartSyntaxDiagnostic::UnexpectedEof {
                offset: self.input.previous_end(),
                expected,
            },
        })
    }

    fn user_error(&self, error: LexError) -> Failure {
        Failure::Syntax(FlowchartSyntaxDiagnostic::User {
            message: error.message,
            span: error.span,
            recovery_span: SourceSpan::new(self.source_len, self.source_len),
        })
    }

    fn header(&mut self) -> ParseResult<(String, Option<String>, SourceSpan)> {
        let (start, token, mut end) = loop {
            let token = self.require(HEADERS.union(SEPARATORS))?;
            if HEADERS.contains(Terminal::of(&token.1)) {
                break token;
            }
        };
        let keyword = match token {
            Tok::KwGraph => "graph",
            Tok::KwFlowchart => "flowchart",
            Tok::KwFlowchartElk => "flowchart-elk",
            Tok::KwSwimlane => "swimlane-beta",
            _ => unreachable!("Flowchart header requires a diagram keyword"),
        };
        let direction = match self.peek()? {
            Some(Direction) => {
                let (_, Tok::Direction(direction), direction_end) =
                    self.require(Expected::one(Direction))?
                else {
                    unreachable!();
                };
                end = direction_end;
                Some(direction)
            }
            Some(next) if !BODY.contains(next) => return self.unexpected(BODY.with(Direction)),
            _ => None,
        };
        Ok((keyword.to_string(), direction, SourceSpan::new(start, end)))
    }

    fn document(mut self) -> ParseResult<FlowchartAst> {
        let (keyword, direction, header_span) = self.header()?;
        let mut frames = Vec::new();
        let mut body = Body::default();
        loop {
            let next = self.peek()?;
            let nested = !frames.is_empty();
            if next.is_none() && !nested {
                return Ok(FlowchartAst {
                    keyword,
                    direction,
                    header_span,
                    statements: self.statements,
                    root: body.statements.finish(),
                });
            }
            let (start, token, end) = self.require(body.expected(next, nested))?;
            let statement = match token {
                Tok::Sep => {
                    body.position = BodyPosition::AfterSeparator;
                    continue;
                }
                Tok::AccessibilityValue(value) => {
                    body.push(
                        Stmt::AccessibilityValue(value),
                        &mut self.statements,
                        self.control,
                    )?;
                    body.position = BodyPosition::AfterSeparator;
                    continue;
                }
                Tok::KwSubgraph => {
                    let header = self.subgraph_header()?;
                    self.statements.mark_subgraph();
                    frames.push(SubgraphFrame {
                        header,
                        outer: std::mem::take(&mut body),
                    });
                    continue;
                }
                Tok::KwEnd => {
                    let frame = frames
                        .pop()
                        .expect("Flowchart end requires an open subgraph");
                    let statements = body.statements.finish();
                    body = frame.outer;
                    Stmt::Subgraph(SubgraphBlock {
                        header: frame.header,
                        statements,
                    })
                }
                Tok::Id(id) => self.node_statement(id, SourceSpan::new(start, end), nested)?,
                Tok::DirectionStmt(direction) => Stmt::Direction(direction.direction),
                Tok::StyleStmt(style) => Stmt::Style(style),
                Tok::ClassDefStmt(class) => Stmt::ClassDef(class),
                Tok::ClassAssignStmt(class) => Stmt::ClassAssign(class),
                Tok::ClickStmt(click) => Stmt::Click(click),
                Tok::LinkStyleStmt(style) => Stmt::LinkStyle(style),
                _ => unreachable!("Flowchart body expects a statement or a separator"),
            };
            body.push(statement, &mut self.statements, self.control)?;
        }
    }

    fn subgraph_header(&mut self) -> ParseResult<SubgraphHeader> {
        let (_, token, _) = self.require(Expected::new(&[Sep, SubgraphHeaderToken]))?;
        Ok(match token {
            Tok::Sep => SubgraphHeader::default(),
            Tok::SubgraphHeader(header) => {
                self.require(Expected::one(Sep))?;
                header
            }
            _ => unreachable!(),
        })
    }

    fn node_statement(&mut self, id: String, span: SourceSpan, nested: bool) -> ParseResult<Stmt> {
        let first = self.node(id, span, nested, true)?;
        match self.peek()? {
            Some(Amp | Arrow | EdgeId) => {
                let first = self.node_group(first, nested)?;
                self.chain(first, nested)
            }
            _ if first.label.is_none() && first.shape_data.is_some() => Ok(Stmt::ShapeData {
                target: first.id,
                target_span: first.id_span,
                data: first.shape_data.expect("shape data checked above"),
            }),
            _ => Ok(Stmt::Node(Box::new(first))),
        }
    }

    fn node_group(&mut self, first: NodeAction, nested: bool) -> ParseResult<Vec<NodeAction>> {
        let mut nodes = vec![first];
        while self.peek()? == Some(Amp) {
            self.require(Expected::one(Amp))?;
            let (start, Tok::Id(id), end) = self.require(Expected::one(Id))? else {
                unreachable!();
            };
            nodes.push(self.node(id, SourceSpan::new(start, end), nested, false)?);
        }
        Ok(nodes)
    }

    fn node(
        &mut self,
        id: String,
        span: SourceSpan,
        nested: bool,
        statement_head: bool,
    ) -> ParseResult<NodeAction> {
        let mut next = self.peek()?;
        let label = if next == Some(NodeLabel) {
            let (_, Tok::NodeLabel(label), _) = self.require(Expected::one(NodeLabel))? else {
                unreachable!();
            };
            next = self.peek()?;
            Some(label)
        } else {
            None
        };
        let shape_data = if next == Some(ShapeData) {
            let (start, Tok::ShapeData(yaml), end) = self.require(Expected::one(ShapeData))? else {
                unreachable!();
            };
            next = self.peek()?;
            self.statements.mark_shape_data();
            Some(super::ShapeData {
                yaml,
                span: SourceSpan::new(start, end),
            })
        } else {
            None
        };
        let classes = if next == Some(StyleSep) {
            self.require(Expected::one(StyleSep))?;
            let (_, Tok::Id(class), _) = self.require(Expected::one(Id))? else {
                unreachable!();
            };
            next = self.peek()?;
            vec![class]
        } else {
            Vec::new()
        };

        let mut expected = CONTINUE_GROUP;
        // Bare shape data is a statement. Adding an inline class to it requires a group or edge.
        let needs_group =
            statement_head && label.is_none() && shape_data.is_some() && !classes.is_empty();
        if !needs_group {
            expected = expected.union(SEPARATORS);
            if nested {
                expected = expected.with(KwEnd);
            }
        }
        if classes.is_empty() {
            expected = expected.with(StyleSep);
            if shape_data.is_none() {
                expected = expected.with(ShapeData);
                if label.is_none() {
                    expected = expected.with(NodeLabel);
                }
            }
        }
        // Both end and EOF can reduce a complete node or chain before the body checks scope.
        if !next.map_or(!needs_group, |token| {
            expected.contains(token) || (!needs_group && token == KwEnd)
        }) {
            return self.unexpected(expected);
        }

        let (shape, label) = label
            .map_or((None, None), |NodeLabelToken { shape, text, .. }| {
                (Some(shape), Some(text))
            });
        Ok(NodeAction {
            id,
            id_span: Some(span),
            label,
            shape,
            shape_data,
            classes,
        })
    }

    fn chain(&mut self, first: Vec<NodeAction>, nested: bool) -> ParseResult<Stmt> {
        // A single authored segment can stay local until the whole chain reduces.
        let mut later_segments = Vec::new();
        let first_segment = if matches!(self.peek()?, Some(Arrow | EdgeId)) {
            let segment = self.edge_segment(nested)?;
            while matches!(self.peek()?, Some(Arrow | EdgeId)) {
                later_segments.push(self.edge_segment(nested)?);
            }
            Some(segment)
        } else {
            None
        };

        // Admit edges only once the entire chain can reduce. A malformed later segment
        // therefore wins over maxEdges on an earlier segment, as it did in the old grammar.
        let segment_count = later_segments.len() + usize::from(first_segment.is_some());
        let group_capacity = if segment_count == 1 { 2 } else { 1 };
        let mut node_count = first.len();
        let mut node_groups = Vec::with_capacity(group_capacity);
        node_groups.push(first);
        let mut edge_segments = Vec::with_capacity(segment_count);
        for segment in first_segment.into_iter().chain(later_segments) {
            let previous = node_groups
                .last()
                .expect("Flowchart chain starts with a node group");
            let edge_count = self.admit_edges(previous, &segment.target)?;
            edge_segments.push(EdgeSegment {
                id: segment.id,
                link: segment.link,
                label: segment.label,
                edge_count,
            });
            node_count += segment.target.len();
            node_groups.push(segment.target);
        }
        self.statements.record_chain_node_count(node_count);
        Ok(Stmt::Chain {
            node_groups,
            edge_segments,
        })
    }

    fn edge_segment(&mut self, nested: bool) -> ParseResult<PendingEdgeSegment> {
        let id = if self.peek()? == Some(EdgeId) {
            let (_, Tok::EdgeId(id), _) = self.require(Expected::one(EdgeId))? else {
                unreachable!();
            };
            Some(id)
        } else {
            None
        };
        let (_, Tok::Arrow(arrow), _) = self.require(Expected::one(Arrow))? else {
            unreachable!();
        };
        let first = self.require(Expected::new(&[Id, EdgeLabel]))?;
        let (label, (start, token, end)) = match first {
            (_, Tok::EdgeLabel(label), _) => (Some(label), self.require(Expected::one(Id))?),
            first => (None, first),
        };
        let Tok::Id(target) = token else {
            unreachable!()
        };
        let first = self.node(target, SourceSpan::new(start, end), nested, false)?;
        Ok(PendingEdgeSegment {
            id,
            link: arrow.link,
            label,
            target: self.node_group(first, nested)?,
        })
    }

    fn admit_edges(&mut self, from: &[NodeAction], to: &[NodeAction]) -> ParseResult<usize> {
        let span = from
            .first()
            .and_then(|node| node.id_span)
            .or_else(|| to.first().and_then(|node| node.id_span));
        let requested = from.len().checked_mul(to.len()).ok_or_else(|| {
            self.user_error(flowchart_edge_limit_error(
                "Flowchart edge limit exceeded: edge-group expansion exceeds the maxEdges budget",
                span,
            ))
        })?;
        let remaining = self.remaining_edges;
        if requested > remaining {
            return Err(self.user_error(flowchart_edge_limit_error(
                format!("Flowchart edge limit exceeded: this edge group would create {requested} edges, but only {remaining} of the maxEdges budget remain"),
                span,
            )));
        }
        self.remaining_edges = remaining - requested;

        // The arena counts each admitted pair as a construction step before replay.
        for _ in 0..requested {
            self.statements.checkpoint(self.control)?;
        }
        Ok(requested)
    }
}

struct PendingEdgeSegment {
    id: Option<String>,
    link: LinkToken,
    label: Option<LabeledText>,
    target: Vec<NodeAction>,
}

fn flowchart_edge_limit_error(message: impl Into<String>, span: Option<SourceSpan>) -> LexError {
    let message = message.into();
    match span {
        Some(span) => LexError::with_span(message, span),
        None => LexError::new(message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flowchart::{FlowchartLexer, StatementEvent};

    fn error(source: &str, max_edges: usize) -> FlowchartSyntaxDiagnostic {
        let control = OperationControl::new();
        let lexer = FlowchartLexer::new(source).with_control(&control);
        parse_flowchart(lexer, &control, max_edges, source.len())
            .unwrap()
            .unwrap_err()
    }

    #[test]
    fn malformed_later_segment_wins_over_the_edge_budget_for_the_same_chain() {
        for source in [
            "flowchart TB\na & b --> c & d -->",
            "flowchart TB\na --> b -->",
        ] {
            let FlowchartSyntaxDiagnostic::UnexpectedEof { offset, expected } = error(source, 0)
            else {
                panic!("expected the last segment's missing target");
            };
            assert_eq!(offset, source.len());
            assert_eq!(expected.names().collect::<Vec<_>>(), ["Id", "EdgeLabel"]);
        }
    }

    #[test]
    fn finished_chain_charges_its_budget_before_the_next_statement() {
        let source = "flowchart TB\na & b --> c & d\nend";
        let FlowchartSyntaxDiagnostic::User {
            message,
            span,
            recovery_span,
        } = error(source, 3)
        else {
            panic!("expected the completed edge chain to exceed maxEdges first");
        };
        assert_eq!(
            message,
            "Flowchart edge limit exceeded: this edge group would create 4 edges, but only 3 of the maxEdges budget remain"
        );
        let start = "flowchart TB\n".len();
        assert_eq!(span, Some(SourceSpan::new(start, start + 1)));
        assert_eq!(recovery_span, SourceSpan::new(source.len(), source.len()));
    }

    #[test]
    fn single_hop_chain_preserves_authored_payload_and_source_order() {
        use merman_model::config::MermaidConfig;
        use merman_model::families::flowchart::{FlowEdgeMarker, FlowEdgeStroke};

        let source = concat!(
            "flowchart TB\r\n",
            "A[Start]:::hot route@<-.->|雪 😀| B[End]\r\n",
            "B --> C --> D\r\n",
            "A route@--> B\r\n",
            "route@{ animate: true }\r\n",
            "linkStyle 0 stroke:red\r\n",
        );
        let control = OperationControl::new();
        let ast = parse_flowchart(FlowchartLexer::new(source), &control, 4, source.len())
            .unwrap()
            .unwrap();
        let Some(StatementEvent::Enter(Stmt::Chain {
            node_groups,
            edge_segments,
        })) = ast.walk().next()
        else {
            panic!("expected a single-hop chain");
        };
        assert_eq!(node_groups.iter().map(Vec::len).collect::<Vec<_>>(), [1, 1]);
        assert_eq!(node_groups.capacity(), 2);
        assert_eq!(edge_segments.len(), 1);
        assert_eq!(edge_segments[0].edge_count(), 1);
        let from = &node_groups[0][0];
        let from_span = from.id_span.unwrap();
        assert_eq!(&source[from_span.start..from_span.end], "A");
        assert_eq!(from.classes, ["hot"]);
        let target_start = source.find("B[End]").unwrap();
        assert_eq!(
            node_groups[1][0].id_span,
            Some(SourceSpan::new(target_start, target_start + 1))
        );
        let edge = edge_segments[0]
            .edges(&node_groups[0], &node_groups[1])
            .next()
            .unwrap();
        assert_eq!((edge.from, edge.to, edge.id), ("A", "B", Some("route")));
        let label = edge.label.unwrap();
        let span = label.span.unwrap();
        let selection = label.selection.unwrap();
        assert_eq!(&source[span.start..span.end], "|雪 😀|");
        assert_eq!(&source[selection.start..selection.end], "雪 😀");

        let model = ast
            .into_model(
                "flowchart-v2",
                &MermaidConfig::empty_object(),
                None,
                None,
                &control,
            )
            .unwrap()
            .unwrap();
        let ids = model
            .edges
            .iter()
            .map(|edge| edge.id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(ids, ["route", "L_B_C_0", "L_C_D_0", "L_A_B_2"]);
        assert_eq!(model.vertex_calls, ["A", "B", "B", "C", "D", "A", "B"]);
        let first = &model.edges[0];
        assert_eq!(first.label.as_deref(), Some("雪 😀"));
        assert_eq!(first.start_marker, FlowEdgeMarker::Point);
        assert_eq!(first.end_marker, FlowEdgeMarker::Point);
        assert_eq!(first.stroke_kind, FlowEdgeStroke::Dotted);
        assert_eq!(first.style, ["stroke:red\r", "fill:none"]);
        assert_eq!(first.animate, Some(true));
        assert!(!model.edges[3].is_user_defined_id);
    }

    #[test]
    fn single_hop_shares_the_edge_budget_with_grouped_links() {
        let source = "flowchart TB\na & b --> c & d\ne --> f\n";
        let FlowchartSyntaxDiagnostic::User {
            message,
            span,
            recovery_span,
        } = error(source, 4)
        else {
            panic!("expected the last hop to exceed the remaining maxEdges budget");
        };
        assert_eq!(
            message,
            "Flowchart edge limit exceeded: this edge group would create 1 edges, but only 0 of the maxEdges budget remain"
        );
        let start = source.find("e --> f").unwrap();
        assert_eq!(span, Some(SourceSpan::new(start, start + 1)));
        assert_eq!(recovery_span, SourceSpan::new(source.len(), source.len()));
        assert!(
            parse_flowchart(
                FlowchartLexer::new(source),
                &OperationControl::new(),
                5,
                source.len()
            )
            .unwrap()
            .is_ok()
        );
    }

    #[test]
    fn admitted_edges_keep_the_arena_checkpoint_cadence() {
        use merman_model::{CancelReason, OperationPhase};

        let targets = (0..65)
            .map(|index| format!("n{index}"))
            .collect::<Vec<_>>()
            .join(" & ");
        for (source, edge_count, statements) in [
            (
                format!("flowchart TB\na & b --> {targets} --> c\n"),
                195usize,
                1usize,
            ),
            (
                format!("flowchart TB\n{}", "a --> b\n".repeat(130)),
                130,
                130,
            ),
        ] {
            let events: Vec<_> = FlowchartLexer::new(&source).collect();
            // Each admitted pair adds one arena step and each linked statement adds two. The
            // wrapper also polls once after the parser returns.
            let checkpoints =
                events.len().div_ceil(128) + (edge_count + 2 * statements).div_ceil(128) + 1;
            for budget in 0..=checkpoints {
                let control = OperationControl::new().for_phase(OperationPhase::Parse);
                control.cancel_after_checkpoints(budget);
                let result =
                    parse_flowchart(events.iter().cloned(), &control, edge_count, source.len());
                if budget < checkpoints {
                    let cancelled = result.unwrap_err();
                    assert_eq!(cancelled.reason, CancelReason::Requested);
                    assert_eq!(cancelled.phase, OperationPhase::Parse);
                } else {
                    let ast = result.unwrap().unwrap();
                    assert_eq!(ast.flat_statement_count(), Some(statements));
                    // Both cases have fewer than 128 node occurrences per statement.
                    assert_eq!(
                        ast.shape_data_free_checkpoint_count(),
                        Some(statements.div_ceil(128) + statements + 1)
                    );
                }
            }
        }
    }
}
