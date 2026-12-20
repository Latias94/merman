use super::{ClassAssignStmt, ClassDefStmt, ClickStmt, LinkStyleStmt, StyleStmt};
use merman_model::SourceSpan;
use merman_model::families::flowchart::{FlowEdgeMarker, FlowEdgeStroke, FlowEdgeVisibility};

pub type FlowchartLexicalEvent<Text = String> = Result<(usize, Tok<Text>, usize), LexError>;
pub(super) type Lexeme<Text, Label> = (usize, ScannedTok<Text, Label>, usize);
pub(super) type ScannedLexeme<'a> = Lexeme<&'a str, std::borrow::Cow<'a, str>>;
pub(super) type ScannedEvent<'a> = Result<ScannedLexeme<'a>, LexError>;

// Keep the public enum constructible from Text alone. Only the internal
// scanner and grammar vary the storage of plain node labels.
macro_rules! token_enum {
    ($vis:vis enum $name:ident<$text:ident $(, $label:ident)?>) => {
        #[derive(Debug, Clone)]
        #[cfg_attr(
            not(any(feature = "lean-flowchart", feature = "diagram-swimlane")),
            allow(dead_code, reason = "Agentflow consumes only presentation tokens.")
        )]
        $vis enum $name<$text = String $(, $label = String)?> {
            KwGraph,
            KwFlowchart,
            KwFlowchartElk,
            KwSwimlane,
            KwSubgraph,
            KwEnd,
            Sep,
            AccessibilityValue(String),
            Amp,
            StyleSep,
            NodeLabel(NodeLabelToken $(<$label>)?),
            Direction(String),
            DirectionStmt(DirectionStatementToken),
            Id($text),
            Arrow(ArrowToken<$text>),
            EdgeLabel(LabeledText),
            SubgraphHeader(SubgraphHeader),
            StyleStmt(StyleStmt),
            ClassDefStmt(ClassDefStmt),
            ClassAssignStmt(ClassAssignStmt),
            ClickStmt(ClickStmt),
            LinkStyleStmt(LinkStyleStmt),
            EdgeId($text),
            ShapeData(String),
        }
    };
}

token_enum!(pub enum Tok<Text>);
token_enum!(pub(super) enum ScannedTok<Text, Label>);

#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
impl<Text> From<Tok<Text>> for ScannedTok<Text, String> {
    fn from(token: Tok<Text>) -> Self {
        match token {
            Tok::KwGraph => Self::KwGraph,
            Tok::KwFlowchart => Self::KwFlowchart,
            Tok::KwFlowchartElk => Self::KwFlowchartElk,
            Tok::KwSwimlane => Self::KwSwimlane,
            Tok::KwSubgraph => Self::KwSubgraph,
            Tok::KwEnd => Self::KwEnd,
            Tok::Sep => Self::Sep,
            Tok::AccessibilityValue(value) => Self::AccessibilityValue(value),
            Tok::Amp => Self::Amp,
            Tok::StyleSep => Self::StyleSep,
            Tok::NodeLabel(label) => Self::NodeLabel(label),
            Tok::Direction(direction) => Self::Direction(direction),
            Tok::DirectionStmt(direction) => Self::DirectionStmt(direction),
            Tok::Id(id) => Self::Id(id),
            Tok::Arrow(arrow) => Self::Arrow(arrow),
            Tok::EdgeLabel(label) => Self::EdgeLabel(label),
            Tok::SubgraphHeader(header) => Self::SubgraphHeader(header),
            Tok::StyleStmt(style) => Self::StyleStmt(style),
            Tok::ClassDefStmt(class) => Self::ClassDefStmt(class),
            Tok::ClassAssignStmt(class) => Self::ClassAssignStmt(class),
            Tok::ClickStmt(click) => Self::ClickStmt(click),
            Tok::LinkStyleStmt(style) => Self::LinkStyleStmt(style),
            Tok::EdgeId(id) => Self::EdgeId(id),
            Tok::ShapeData(data) => Self::ShapeData(data),
        }
    }
}

impl<Text> ScannedTok<Text, std::borrow::Cow<'_, str>> {
    pub(super) fn map_text<Mapped>(self, map: impl FnOnce(Text) -> Mapped) -> Tok<Mapped> {
        match self {
            Self::KwGraph => Tok::KwGraph,
            Self::KwFlowchart => Tok::KwFlowchart,
            Self::KwFlowchartElk => Tok::KwFlowchartElk,
            Self::KwSwimlane => Tok::KwSwimlane,
            Self::KwSubgraph => Tok::KwSubgraph,
            Self::KwEnd => Tok::KwEnd,
            Self::Sep => Tok::Sep,
            Self::AccessibilityValue(value) => Tok::AccessibilityValue(value),
            Self::Amp => Tok::Amp,
            Self::StyleSep => Tok::StyleSep,
            Self::NodeLabel(label) => Tok::NodeLabel(NodeLabelToken {
                shape: label.shape.into_owned(),
                text: label.text.map_text(std::borrow::Cow::into_owned),
                #[cfg(feature = "editor-facts")]
                trigger_span: label.trigger_span,
                #[cfg(any(test, feature = "editor-facts"))]
                recovery_error: label.recovery_error,
            }),
            Self::Direction(direction) => Tok::Direction(direction),
            Self::DirectionStmt(direction) => Tok::DirectionStmt(direction),
            Self::Id(id) => Tok::Id(map(id)),
            Self::Arrow(arrow) => Tok::Arrow(ArrowToken {
                link: arrow.link.map_end(map),
                recovery_error: arrow.recovery_error,
            }),
            Self::EdgeLabel(label) => Tok::EdgeLabel(label),
            Self::SubgraphHeader(header) => Tok::SubgraphHeader(header),
            Self::StyleStmt(style) => Tok::StyleStmt(style),
            Self::ClassDefStmt(class) => Tok::ClassDefStmt(class),
            Self::ClassAssignStmt(class) => Tok::ClassAssignStmt(class),
            Self::ClickStmt(click) => Tok::ClickStmt(click),
            Self::LinkStyleStmt(style) => Tok::LinkStyleStmt(style),
            Self::EdgeId(id) => Tok::EdgeId(map(id)),
            Self::ShapeData(data) => Tok::ShapeData(data),
        }
    }
}

#[derive(Debug, Clone)]
#[cfg_attr(
    not(any(feature = "lean-flowchart", feature = "diagram-swimlane")),
    allow(
        dead_code,
        reason = "Agentflow shares presentation lexing but does not consume Flowchart grammar and recovery payloads."
    )
)]
pub struct ArrowToken<Text = String> {
    pub link: LinkToken<Text>,
    pub recovery_error: Option<LexError>,
}

#[derive(Debug, Clone)]
#[cfg_attr(
    not(any(feature = "lean-flowchart", feature = "diagram-swimlane")),
    allow(
        dead_code,
        reason = "Agentflow shares presentation lexing but does not consume Flowchart grammar and recovery payloads."
    )
)]
pub struct NodeLabelToken<Label = String> {
    pub shape: Label,
    pub text: LabeledText<Label>,
    #[cfg(feature = "editor-facts")]
    pub trigger_span: Option<SourceSpan>,
    /// Strict parser error represented by this editor-recovery token.
    ///
    /// The combined semantic path lexes once. An incomplete label therefore carries both the
    /// token needed for editor facts and the error projected to the strict parser.
    #[cfg(any(test, feature = "editor-facts"))]
    pub recovery_error: Option<LexError>,
}

#[derive(Debug, Clone)]
#[cfg_attr(
    not(any(feature = "lean-flowchart", feature = "diagram-swimlane")),
    allow(
        dead_code,
        reason = "Agentflow shares presentation lexing but does not consume Flowchart grammar and recovery payloads."
    )
)]
pub struct DirectionStatementToken {
    pub direction: String,
    #[cfg(any(test, feature = "editor-facts"))]
    pub completion_span: Option<SourceSpan>,
    #[cfg(any(test, feature = "editor-facts"))]
    pub recovery_error: Option<LexError>,
}

#[derive(Debug, Clone, thiserror::Error)]
#[error("{message}")]
pub struct LexError {
    pub message: String,
    pub span: Option<SourceSpan>,
    #[cfg(feature = "editor-facts")]
    pub expected_syntax: Vec<FlowchartLexicalExpectation>,
    #[cfg(feature = "editor-facts")]
    pub directive_prefix: Option<&'static str>,
}

impl LexError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            span: None,
            #[cfg(feature = "editor-facts")]
            expected_syntax: Vec::new(),
            #[cfg(feature = "editor-facts")]
            directive_prefix: None,
        }
    }

    pub fn with_span(message: impl Into<String>, span: SourceSpan) -> Self {
        Self {
            message: message.into(),
            span: Some(span),
            #[cfg(feature = "editor-facts")]
            expected_syntax: Vec::new(),
            #[cfg(feature = "editor-facts")]
            directive_prefix: None,
        }
    }

    #[cfg(feature = "editor-facts")]
    pub fn expecting(mut self, kind: FlowchartExpectationKind, span: SourceSpan) -> Self {
        let expected = FlowchartLexicalExpectation::new(kind, span);
        if !self.expected_syntax.contains(&expected) {
            self.expected_syntax.push(expected);
        }
        self
    }

    #[cfg(feature = "editor-facts")]
    pub fn in_directive(mut self, prefix: &'static str, span: SourceSpan) -> Self {
        self.directive_prefix = Some(prefix);
        self.expecting(FlowchartExpectationKind::Directive, span)
    }
}

#[derive(Debug, Clone)]
#[cfg_attr(
    not(any(feature = "lean-flowchart", feature = "diagram-swimlane")),
    allow(
        dead_code,
        reason = "Agentflow shares presentation lexing but does not consume Flowchart grammar and recovery payloads."
    )
)]
pub struct LinkToken<Text = String> {
    pub end: Text,
    pub start_marker: FlowEdgeMarker,
    pub end_marker: FlowEdgeMarker,
    pub stroke_kind: FlowEdgeStroke,
    pub visibility: FlowEdgeVisibility,
    pub length: usize,
}

impl<Text> LinkToken<Text> {
    pub(super) fn map_end<Mapped>(self, map: impl FnOnce(Text) -> Mapped) -> LinkToken<Mapped> {
        LinkToken {
            end: map(self.end),
            start_marker: self.start_marker,
            end_marker: self.end_marker,
            stroke_kind: self.stroke_kind,
            visibility: self.visibility,
            length: self.length,
        }
    }
}

#[cfg(any(feature = "lean-flowchart", feature = "diagram-swimlane"))]
impl<Text: AsRef<str>> LinkToken<Text> {
    /// Reads the marker at the start of the final operator captured by the lexer.
    pub fn final_operator_start_marker(&self) -> FlowEdgeMarker {
        super::link::operator_start_marker(self.end.as_ref())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TitleKind {
    Text,
    String,
    Markdown,
}

#[derive(Debug, Clone)]
pub struct LabeledText<Label = String> {
    pub text: Label,
    pub kind: TitleKind,
    pub span: Option<SourceSpan>,
    pub selection: Option<SourceSpan>,
}

impl<Label> LabeledText<Label> {
    pub(super) fn map_text<T>(self, map: impl FnOnce(Label) -> T) -> LabeledText<T> {
        LabeledText {
            text: map(self.text),
            kind: self.kind,
            span: self.span,
            selection: self.selection,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubgraphHeader {
    pub raw_id: String,
    pub header_span: Option<SourceSpan>,
    pub raw_id_span: Option<SourceSpan>,
    pub raw_title: String,
    pub title_kind: TitleKind,
    pub id_equals_title: bool,
}

impl Default for SubgraphHeader {
    fn default() -> Self {
        Self {
            raw_id: String::new(),
            header_span: None,
            raw_id_span: None,
            raw_title: String::new(),
            title_kind: TitleKind::Text,
            id_equals_title: true,
        }
    }
}

impl TitleKind {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::String => "string",
            Self::Markdown => "markdown",
        }
    }
}

/// A lexical slot with no editor policy or source remapping applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg(feature = "editor-facts")]
pub struct FlowchartLexicalExpectation {
    pub kind: FlowchartExpectationKind,
    pub span: SourceSpan,
}

#[cfg(feature = "editor-facts")]
impl FlowchartLexicalExpectation {
    pub(super) const fn new(kind: FlowchartExpectationKind, span: SourceSpan) -> Self {
        Self { kind, span }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg(feature = "editor-facts")]
pub enum FlowchartExpectationKind {
    Directive,
    NodeIdentifier,
    StyleValue,
    ClassName,
    IdList,
    InteractionAction,
    Payload,
    ShapeValue,
    DirectionValue,
    Operator,
}
