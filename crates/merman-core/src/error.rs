use crate::{SourceSpan, detect::DetectTypeError};

pub type Result<T> = std::result::Result<T, Error>;

/// An internal engine subsystem failed without assigning blame to authored Mermaid input.
///
/// Callers can classify the stable [`Error::Internal`] variant while treating the human-readable
/// message as diagnostic context.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct InternalFailure {
    message: String,
}

impl InternalFailure {
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Creates an internal subsystem failure without attributing it to authored input.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

#[cfg(feature = "lean-presentation")]
use merman_model::presentation::ThemeEvaluationLimitExceeded;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseDiagnosticSpanKind {
    Exact,
    InsertionPoint,
    Fallback,
}

/// Secondary source location linked to a [`ParseDiagnostic`], such as the opening keyword or
/// delimiter of an unclosed block, label, or quoted string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseDiagnosticRelated {
    pub message: String,
    pub span: SourceSpan,
}

impl ParseDiagnosticRelated {
    pub fn new(message: impl Into<String>, span: SourceSpan) -> Self {
        Self {
            message: message.into(),
            span,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParseDiagnosticInner {
    message: String,
    span: Option<SourceSpan>,
    span_kind: ParseDiagnosticSpanKind,
    code: Option<String>,
    help: Option<String>,
    related: Vec<ParseDiagnosticRelated>,
}

/// Structured parser diagnostic carried by [`Error::DiagramParse`] or [`Error::SourceConfig`].
///
/// `message()` is the human-readable text that older callers previously matched through a
/// top-level `Error::DiagramParse { message, .. }` field. Prefer the structured accessors when an
/// integration can use spans, related locations, actionable help text, or stable diagnostic codes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseDiagnostic(Box<ParseDiagnosticInner>);

#[cfg(test)]
mod tests {
    use super::{Error, ParseDiagnostic, ParseDiagnosticSpanKind};
    use crate::SourceSpan;

    #[test]
    fn diagram_parse_fallback_builds_structured_fallback_diagnostic() {
        let error = Error::diagram_parse_fallback("flowchart", "bad syntax");
        let display = error.to_string();

        let Error::DiagramParse {
            diagram_type,
            diagnostic,
        } = error
        else {
            panic!("expected diagram parse error");
        };

        assert_eq!(diagram_type, "flowchart");
        assert_eq!(diagnostic.message(), "bad syntax");
        assert_eq!(diagnostic.span(), None);
        assert_eq!(diagnostic.span_kind(), ParseDiagnosticSpanKind::Fallback);
        assert_eq!(diagnostic.code(), None);
        assert_eq!(display, "Diagram parse error (flowchart): bad syntax");
    }

    #[test]
    fn diagram_parse_diagnostic_preserves_structured_metadata() {
        let span = SourceSpan::new(2, 5);
        let error = Error::diagram_parse_diagnostic(
            "state",
            ParseDiagnostic::new("unexpected token")
                .with_span(span, ParseDiagnosticSpanKind::Exact)
                .with_code("merman.test"),
        );

        let Error::DiagramParse {
            diagram_type,
            diagnostic,
        } = error
        else {
            panic!("expected diagram parse error");
        };

        assert_eq!(diagram_type, "state");
        assert_eq!(diagnostic.message(), "unexpected token");
        assert_eq!(diagnostic.span(), Some(span));
        assert_eq!(diagnostic.span_kind(), ParseDiagnosticSpanKind::Exact);
        assert_eq!(diagnostic.code(), Some("merman.test"));
    }

    #[test]
    fn source_config_displays_the_diagnostic_message() {
        let error = Error::SourceConfig {
            diagnostic: ParseDiagnostic::new("invalid Grid row"),
        };

        assert_eq!(error.to_string(), "invalid Grid row");
    }
}

impl ParseDiagnostic {
    pub fn new(message: impl Into<String>) -> Self {
        Self(Box::new(ParseDiagnosticInner {
            message: message.into(),
            span: None,
            span_kind: ParseDiagnosticSpanKind::Fallback,
            code: None,
            help: None,
            related: Vec::new(),
        }))
    }

    pub fn with_span(mut self, span: SourceSpan, span_kind: ParseDiagnosticSpanKind) -> Self {
        self.0.span = Some(span);
        self.0.span_kind = span_kind;
        self
    }

    pub fn with_code(mut self, code: impl Into<String>) -> Self {
        self.0.code = Some(code.into());
        self
    }

    pub fn with_help(mut self, help: impl Into<String>) -> Self {
        self.0.help = Some(help.into());
        self
    }

    pub fn with_related(mut self, message: impl Into<String>, span: SourceSpan) -> Self {
        self.0
            .related
            .push(ParseDiagnosticRelated::new(message, span));
        self
    }

    pub fn with_related_locations(
        mut self,
        related: impl IntoIterator<Item = ParseDiagnosticRelated>,
    ) -> Self {
        self.0.related.extend(related);
        self
    }

    pub fn map_span(mut self, map: impl FnOnce(SourceSpan) -> SourceSpan) -> Self {
        self.0.span = self.0.span.map(map);
        self
    }

    pub(crate) fn remap_related_spans(
        mut self,
        mut map: impl FnMut(SourceSpan) -> Option<SourceSpan>,
    ) -> Self {
        let mut remapped = Vec::with_capacity(self.0.related.len());
        for mut item in std::mem::take(&mut self.0.related) {
            if let Some(span) = map(item.span) {
                item.span = span;
                remapped.push(item);
            }
        }
        self.0.related = remapped;
        self
    }

    pub(crate) fn without_span(mut self) -> Self {
        self.0.span = None;
        self.0.span_kind = ParseDiagnosticSpanKind::Fallback;
        self
    }

    pub fn message(&self) -> &str {
        &self.0.message
    }

    pub fn span(&self) -> Option<SourceSpan> {
        self.0.span
    }

    pub fn span_kind(&self) -> ParseDiagnosticSpanKind {
        self.0.span_kind
    }

    pub fn code(&self) -> Option<&str> {
        self.0.code.as_deref()
    }

    pub fn help(&self) -> Option<&str> {
        self.0.help.as_deref()
    }

    pub fn related(&self) -> &[ParseDiagnosticRelated] {
        &self.0.related
    }
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error(transparent)]
    OperationCancelled(#[from] crate::OperationCancelled),

    #[error(transparent)]
    OperationResourceTerminal(merman_model::OperationLedgerError),

    #[error(transparent)]
    Internal(#[from] InternalFailure),

    #[error(transparent)]
    #[cfg(feature = "lean-presentation")]
    ThemeColor(#[from] crate::theme_color::ColorError),

    #[error(transparent)]
    #[cfg(feature = "lean-presentation")]
    ThemeEvaluationLimit(#[from] ThemeEvaluationLimitExceeded),

    #[error(transparent)]
    RuntimePolicy(#[from] merman_model::runtime::RuntimePolicyError),

    #[error(transparent)]
    DetectType(#[from] DetectTypeError),

    #[error("Unsupported diagram type: {diagram_type}")]
    UnsupportedDiagram { diagram_type: String },

    /// The source uses an optional input capability unavailable in this build.
    #[error("{capability}")]
    UnsupportedCapability { capability: crate::SourceCapability },

    /// Parser failure for a detected diagram.
    ///
    /// This API now carries `diagnostic: ParseDiagnostic` instead of a top-level `message`
    /// field. Call `diagnostic.message()` for the display text and `diagnostic.span()` /
    /// `diagnostic.span_kind()` when projecting editor or CLI diagnostics.
    #[error("Diagram parse error ({diagram_type}): {}", diagnostic.message())]
    DiagramParse {
        diagram_type: String,
        diagnostic: ParseDiagnostic,
    },

    /// Authored source configuration failure before the diagram body is parsed.
    ///
    /// A diagnostic span refers to bytes in the original diagram source.
    #[error("{}", diagnostic.message())]
    SourceConfig { diagnostic: ParseDiagnostic },

    /// An unconsumed opening frontmatter delimiter. The span addresses the original source.
    #[error(
        "Malformed YAML front-matter. If you were trying to use a YAML front-matter, please ensure that you've correctly opened and closed the YAML front-matter with un-indented `---` blocks"
    )]
    MalformedFrontMatter { span: Option<SourceSpan> },

    #[error("Invalid directive JSON: {message}")]
    InvalidDirectiveJson { message: String },

    /// A YAML scan or projection error. A scanner span addresses the original source.
    #[error("Invalid YAML front-matter: {message}")]
    InvalidFrontMatterYaml {
        message: String,
        span: Option<SourceSpan>,
    },
}

impl Error {
    pub(crate) fn check_operation_terminal(
        control: &crate::OperationControl,
        phase: crate::OperationPhase,
    ) -> crate::OperationControlResult<Result<()>> {
        match control.terminal_checkpoint_at(phase) {
            Ok(()) => Ok(Ok(())),
            Err(merman_model::OperationLedgerError::Cancelled(error)) => Err(error),
            Err(error) => Ok(Err(Self::OperationResourceTerminal(error))),
        }
    }

    pub fn diagram_parse_fallback(
        diagram_type: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self::diagram_parse_diagnostic(diagram_type, ParseDiagnostic::new(message))
    }

    pub fn diagram_parse_exact(
        diagram_type: impl Into<String>,
        message: impl Into<String>,
        span: SourceSpan,
    ) -> Self {
        Self::diagram_parse_diagnostic(
            diagram_type,
            ParseDiagnostic::new(message).with_span(span, ParseDiagnosticSpanKind::Exact),
        )
    }

    pub fn diagram_parse_insertion_point(
        diagram_type: impl Into<String>,
        message: impl Into<String>,
        offset: usize,
    ) -> Self {
        Self::diagram_parse_diagnostic(
            diagram_type,
            ParseDiagnostic::new(message).with_span(
                SourceSpan::new(offset, offset),
                ParseDiagnosticSpanKind::InsertionPoint,
            ),
        )
    }

    pub fn diagram_parse_fallback_at(
        diagram_type: impl Into<String>,
        message: impl Into<String>,
        span: SourceSpan,
    ) -> Self {
        Self::diagram_parse_diagnostic(
            diagram_type,
            ParseDiagnostic::new(message).with_span(span, ParseDiagnosticSpanKind::Fallback),
        )
    }

    pub fn diagram_parse_diagnostic(
        diagram_type: impl Into<String>,
        diagnostic: ParseDiagnostic,
    ) -> Self {
        Self::DiagramParse {
            diagram_type: diagram_type.into(),
            diagnostic,
        }
    }
}

#[cfg(feature = "compat-json")]
impl From<merman_model::presentation::compat::CompatProjectionError> for Error {
    fn from(error: merman_model::presentation::compat::CompatProjectionError) -> Self {
        let (diagram_type, message) = error.into_parts();
        Self::diagram_parse_fallback(diagram_type, message)
    }
}
