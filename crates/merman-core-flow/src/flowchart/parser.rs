//! Predictive grammar shared by Flowchart and Swimlane.

use super::ast::{EdgeSegment, NodeAttributes, StatementArena};
use super::statement_sink::{AstSink, FlowchartHeader, StatementSink};
use super::{FlowchartAst, LexError, Stmt, SubgraphHeader};
use merman_core_preprocess::scan::TokenStream;
use merman_model::config::CompatibilityPolicy;
use merman_model::{OperationCancelled, OperationControl, OperationControlResult, SourceSpan};

use super::tokens::{FlowchartLexicalEvent, Lexeme, NodeLabelToken, ScannedTok as Tok};

type ParserEvent<Text, Label> = Result<Lexeme<Text, Label>, LexError>;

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

            const fn of<Text, Label>(token: &Tok<Text, Label>) -> Self {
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
pub fn parse_flowchart<Text: AsRef<str>>(
    events: impl Iterator<Item = FlowchartLexicalEvent<Text>>,
    control: &OperationControl,
    max_edges: usize,
    source_len: usize,
) -> OperationControlResult<Result<FlowchartAst<Text>, FlowchartSyntaxDiagnostic>> {
    parse_flowchart_with_policy(
        events,
        control,
        max_edges,
        source_len,
        CompatibilityPolicy::Mermaid12,
    )
}

/// Parses and retains the input contract for the subsequent semantic replay.
pub fn parse_flowchart_with_policy<Text: AsRef<str>>(
    events: impl Iterator<Item = FlowchartLexicalEvent<Text>>,
    control: &OperationControl,
    max_edges: usize,
    source_len: usize,
    policy: CompatibilityPolicy,
) -> OperationControlResult<Result<FlowchartAst<Text>, FlowchartSyntaxDiagnostic>> {
    let events = events.map(|event| event.map(|(start, token, end)| (start, token.into(), end)));
    parse_into::<Text, String, AstSink>(events, control, max_edges, source_len, policy)
}

pub(super) fn parse_into<Text: AsRef<str>, Label, Sink: StatementSink<Text, Label>>(
    events: impl Iterator<Item = ParserEvent<Text, Label>>,
    control: &OperationControl,
    max_edges: usize,
    source_len: usize,
    policy: CompatibilityPolicy,
) -> OperationControlResult<Result<Sink::Output, FlowchartSyntaxDiagnostic>> {
    let outcome = Parser {
        input: TokenStream::new(events, control),
        statements: StatementArena::new(policy),
        control,
        remaining_edges: max_edges,
        source_len,
    }
    .document(Sink::default());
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

impl BodyPosition {
    fn expected(self, next: Option<Terminal>, nested: bool) -> Expected {
        match (self, next, nested) {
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
}

struct Parser<'a, I: Iterator, Text, Label> {
    input: TokenStream<'a, I>,
    statements: StatementArena<Text, Label>,
    control: &'a OperationControl,
    remaining_edges: usize,
    source_len: usize,
}

impl<Text: AsRef<str>, Label, I: Iterator<Item = ParserEvent<Text, Label>>>
    Parser<'_, I, Text, Label>
{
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

    fn peek_start(&mut self) -> ParseResult<Option<usize>> {
        match self.input.peek()? {
            Some(Ok((start, _, _))) => Ok(Some(*start)),
            Some(Err(error)) => {
                let error = error.clone();
                Err(self.user_error(error))
            }
            None => Ok(None),
        }
    }

    fn require(&mut self, expected: Expected) -> ParseResult<Lexeme<Text, Label>> {
        match self.input.bump()? {
            Some(Ok(token)) if expected.contains(Terminal::of(&token.1)) => Ok(token),
            event => Err(self.failed(event, expected)),
        }
    }

    fn unexpected<T>(&mut self, expected: Expected) -> ParseResult<T> {
        let event = self.input.bump()?;
        Err(self.failed(event, expected))
    }

    fn failed(&self, event: Option<ParserEvent<Text, Label>>, expected: Expected) -> Failure {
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

    fn header(&mut self) -> ParseResult<FlowchartHeader> {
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
        Ok(FlowchartHeader {
            keyword: keyword.to_owned(),
            direction,
            span: SourceSpan::new(start, end),
        })
    }

    fn document<Sink: StatementSink<Text, Label>>(
        mut self,
        mut sink: Sink,
    ) -> ParseResult<Sink::Output> {
        let header = self.header()?;
        let mut depth = 0usize;
        let mut body = BodyPosition::Start;
        loop {
            let next = self.peek()?;
            let nested = depth != 0;
            if next.is_none() && !nested {
                return Ok(sink.finish(header, self.statements));
            }
            let (start, token, end) = self.require(body.expected(next, nested))?;
            let statement = match token {
                Tok::Sep => {
                    body = BodyPosition::AfterSeparator;
                    continue;
                }
                Tok::AccessibilityValue(value) => {
                    sink.push(
                        Stmt::AccessibilityValue(value),
                        &mut self.statements,
                        self.control,
                    )?;
                    body = BodyPosition::AfterSeparator;
                    continue;
                }
                Tok::KwSubgraph => {
                    let header = self.subgraph_header(SourceSpan::new(start, end))?;
                    self.statements.mark_subgraph();
                    sink.open(header);
                    depth += 1;
                    body = BodyPosition::Start;
                    continue;
                }
                Tok::KwEnd => {
                    sink.close(&mut self.statements, self.control)?;
                    depth -= 1;
                    body = BodyPosition::AfterStatement;
                    continue;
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
            sink.push(statement, &mut self.statements, self.control)?;
            body = BodyPosition::AfterStatement;
        }
    }

    fn subgraph_header(&mut self, keyword_span: SourceSpan) -> ParseResult<SubgraphHeader> {
        if self.statements.compatibility_policy.is_mermaid_13() && self.peek()? == Some(Sep) {
            self.require(Expected::one(Sep))?;
            return Ok(SubgraphHeader {
                raw_id: String::new(),
                header_span: Some(keyword_span),
                raw_id_span: None,
                raw_title: String::new(),
                title_kind: super::TitleKind::Text,
                id_equals_title: true,
            });
        }
        let (_, Tok::SubgraphHeader(header), _) =
            self.require(Expected::one(SubgraphHeaderToken))?
        else {
            unreachable!();
        };
        self.require(Expected::one(Sep))?;
        Ok(header)
    }

    fn node_statement(
        &mut self,
        id: Text,
        span: SourceSpan,
        nested: bool,
    ) -> ParseResult<Stmt<Text>> {
        let attributes = self.node_attributes(span.end, nested)?;
        let is_chain = matches!(self.peek()?, Some(Amp | Arrow | EdgeId));
        if !is_chain
            && attributes.label.is_none()
            && attributes.classes.is_empty()
            && let Some(data) = attributes.shape_data
        {
            return Ok(Stmt::ShapeData {
                target: id,
                target_span: Some(span),
                data,
            });
        }
        let first = self.statements.push_occurrence(id, span, attributes);
        if is_chain {
            self.chain(first, nested)
        } else {
            Ok(Stmt::Node(first))
        }
    }

    fn node_group(&mut self, first: usize, nested: bool) -> ParseResult<()> {
        while self.peek()? == Some(Amp) {
            self.require(Expected::one(Amp))?;
            let (start, Tok::Id(id), end) = self.require(Expected::one(Id))? else {
                unreachable!();
            };
            let attributes = self.node_attributes(end, nested)?;
            self.statements
                .push_occurrence(id, SourceSpan::new(start, end), attributes);
        }
        self.statements
            .groups
            .push(first..self.statements.occurrences.len());
        Ok(())
    }

    fn node_attributes(
        &mut self,
        id_end: usize,
        nested: bool,
    ) -> ParseResult<NodeAttributes<Label>> {
        let mut next = self.peek()?;
        // flow.jison `vertex` requires the node shape opener to immediately follow `idString`
        // with no intervening whitespace (`withShape` only admits whitespace before `@{...}`).
        let detached_node_label = next == Some(NodeLabel) && self.peek_start()? != Some(id_end);
        let label = if next == Some(NodeLabel) && !detached_node_label {
            let (_, Tok::NodeLabel(label), _) = self.require(Expected::one(NodeLabel))? else {
                unreachable!();
            };
            next = self.peek()?;
            Some(label)
        } else {
            None
        };
        let classes = if next == Some(StyleSep) {
            self.require(Expected::one(StyleSep))?;
            let (_, Tok::Id(class), _) = self.require(Expected::one(Id))? else {
                unreachable!();
            };
            next = self.peek()?;
            vec![class.as_ref().to_owned()]
        } else {
            Vec::new()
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

        let mut expected = CONTINUE_GROUP.union(SEPARATORS);
        if nested {
            expected = expected.with(KwEnd);
        }
        if shape_data.is_none() {
            expected = expected.with(ShapeData);
            if classes.is_empty() {
                expected = expected.with(StyleSep);
                if label.is_none() && !detached_node_label {
                    expected = expected.with(NodeLabel);
                }
            }
        }
        // Both end and EOF can reduce a complete node or chain before the body checks scope.
        if !next.is_none_or(|token| expected.contains(token) || token == KwEnd) {
            return self.unexpected(expected);
        }

        let (shape, label) = label
            .map_or((None, None), |NodeLabelToken { shape, text, .. }| {
                (Some(shape), Some(text))
            });
        Ok(NodeAttributes {
            label,
            shape,
            shape_data,
            classes,
        })
    }

    fn chain(&mut self, first: usize, nested: bool) -> ParseResult<Stmt<Text>> {
        let group_start = self.statements.groups.len();
        let segment_start = self.statements.segments.len();
        self.node_group(first, nested)?;
        while matches!(self.peek()?, Some(Arrow | EdgeId)) {
            self.edge_segment(nested)?;
        }

        // Admit edges only once the entire chain can reduce. A malformed later segment
        // therefore wins over maxEdges on an earlier segment, as it did in the old grammar.
        let segment_end = self.statements.segments.len();
        for (offset, index) in (segment_start..segment_end).enumerate() {
            let edge_count = self.admit_edges(group_start + offset)?;
            self.statements.segments[index].edge_count = edge_count;
        }
        let node_count = self.statements.occurrences.len() - first;
        self.statements.record_chain_node_count(node_count);
        Ok(Stmt::Chain {
            node_groups: group_start..self.statements.groups.len(),
            edge_segments: segment_start..segment_end,
        })
    }

    fn edge_segment(&mut self, nested: bool) -> ParseResult<()> {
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
        let attributes = self.node_attributes(end, nested)?;
        let first =
            self.statements
                .push_occurrence(target, SourceSpan::new(start, end), attributes);
        self.node_group(first, nested)?;
        self.statements.edge_name_risk |= id.is_some();
        self.statements.segments.push(EdgeSegment {
            id,
            link: arrow.link,
            label,
            edge_count: 0,
        });
        Ok(())
    }

    fn admit_edges(&mut self, group: usize) -> ParseResult<usize> {
        let from = &self.statements.occurrences[self.statements.groups[group].clone()];
        let to = &self.statements.occurrences[self.statements.groups[group + 1].clone()];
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
        self.statements.edge_count += requested;

        // The arena counts each admitted pair as a construction step before replay.
        self.statements
            .advance_construction(requested, self.control)?;
        Ok(requested)
    }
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
    use crate::flowchart::statement_sink::StatementReplay;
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
        #[cfg(all(feature = "css-styles", feature = "source-config"))]
        use merman_model::families::flowchart::{FlowEdgeMarker, FlowEdgeStroke};
        #[cfg(not(all(feature = "css-styles", feature = "source-config")))]
        use merman_model::source::SourceCapability;

        let source = concat!(
            "flowchart TB\r\n",
            "A[Start]:::hot route@<-.->|雪 😀| B[End]\r\n",
            "B --> C --> D\r\n",
            "A route@--> B\r\n",
            "route@{ animate: true }\r\n",
            "linkStyle 0 stroke:red\r\n",
        );
        let control = OperationControl::new();
        let mut lexer = FlowchartLexer::new(source);
        let ast = parse_flowchart(lexer.borrowed_events(), &control, 4, source.len())
            .unwrap()
            .unwrap();
        let Some(StatementEvent::Enter(Stmt::Chain {
            node_groups,
            edge_segments,
        })) = ast.walk().next()
        else {
            panic!("expected a single-hop chain");
        };
        let node_groups = ast.node_groups(node_groups.clone()).collect::<Vec<_>>();
        let edge_segments = ast.edge_segments(edge_segments.clone());
        assert_eq!(
            node_groups
                .iter()
                .map(|group| group.len())
                .collect::<Vec<_>>(),
            [1, 1]
        );
        assert_eq!(edge_segments.len(), 1);
        assert_eq!(edge_segments[0].edge_count(), 1);
        let from = &node_groups[0][0];
        let from_span = from.id_span.unwrap();
        assert_eq!(&source[from_span.start..from_span.end], "A");
        assert_eq!(ast.node_attributes(from).unwrap().classes, ["hot"]);
        let target_start = source.find("B[End]").unwrap();
        assert_eq!(
            node_groups[1][0].id_span,
            Some(SourceSpan::new(target_start, target_start + 1))
        );
        let edge = edge_segments[0]
            .edges(node_groups[0], node_groups[1])
            .next()
            .unwrap();
        assert_eq!((edge.from, edge.to, edge.id), ("A", "B", Some("route")));
        let label = edge.label.unwrap();
        let span = label.span.unwrap();
        let selection = label.selection.unwrap();
        assert_eq!(&source[span.start..span.end], "|雪 😀|");
        assert_eq!(&source[selection.start..selection.end], "雪 😀");

        let result = ast
            .into_model_with_grid_coordinates_checked(
                "flowchart-v2",
                &MermaidConfig::empty_object(),
                None,
                None,
                &control,
            )
            .unwrap();
        #[cfg(not(all(feature = "css-styles", feature = "source-config")))]
        {
            let expected = if cfg!(feature = "css-styles") {
                SourceCapability::SourceConfig
            } else {
                SourceCapability::CssStyles
            };
            assert_eq!(result.err().unwrap().into_parse_error(), Err(expected));
        }
        #[cfg(all(feature = "css-styles", feature = "source-config"))]
        {
            let (model, _) = result.unwrap();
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
