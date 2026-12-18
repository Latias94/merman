//! Target-neutral, terminal-safe projection for core diagnostics.
//!
//! Core errors may retain authored context or host-adapter messages. This module owns their
//! structured projection and consumes the shared bounded terminal normalization boundary so hosts
//! do not need an ASCII feature merely to report an error safely. Callers should branch on
//! [`TerminalDiagnosticClass`] to distinguish parse, resource, internal, cancellation, and
//! runtime-policy failures.

pub use merman_model::text::terminal::{normalize_terminal_diagnostic, normalize_terminal_text};

/// Sanitized secondary source location attached to [`TerminalDiagnosticDetails`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalDiagnosticRelated {
    pub message: String,
    pub span: merman_model::SourceSpan,
}

/// Machine-readable context for a terminal-safe core diagnostic.
///
/// Authored string fields are terminal-safe and bounded. Byte spans remain separate from the
/// human-readable message so bindings do not need to recover structure from display text.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct TerminalDiagnosticDetails {
    /// Stable namespaced diagnostic code (for example `"merman.parse.syntax"`).
    pub code: String,
    /// Optional byte span in the source document pointing to the failing construct.
    pub span: Option<merman_model::SourceSpan>,
    /// Semantic kind of `span` when available (token, directive, frontmatter, etc.).
    pub span_kind: Option<merman_core::ParseDiagnosticSpanKind>,
    /// Actionable, terminal-safe recovery hint associated with the diagnostic, if any.
    pub help: Option<String>,
    /// Secondary source locations linked to the diagnostic (such as unclosed block or delimiter openers).
    pub related: Vec<TerminalDiagnosticRelated>,
    /// Sanitized configuration or directive field name associated with the error, if any.
    pub field: Option<String>,
    /// Canonical diagram type identifier detected before failure, if any.
    pub diagram_type: Option<String>,
    /// Requested maximum terminal column width for ASCII overflow diagnostics.
    pub requested_max_width: Option<usize>,
    /// Measured terminal column width that exceeded `requested_max_width`.
    pub actual_width: Option<usize>,
    /// Terminal cell-width measurement profile active during an ASCII overflow diagnostic.
    pub width_profile: Option<String>,
    /// Reason structured-text fallback was triggered or rejected, if applicable.
    pub fallback_reason: Option<String>,
}

/// Stable top-level classification for a terminal-safe core diagnostic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TerminalDiagnosticClass {
    /// Syntax, frontmatter, directive, or diagram-detection failure.
    Parse,
    /// Input, theme-evaluation, or operation resource budget rejection.
    ResourceLimit,
    /// Unexpected internal invariant violation.
    Internal,
    /// Cooperative cancellation or deadline expiry.
    Cancelled,
    /// Missing or disallowed runtime capability (clock, timezone, randomness).
    RuntimePolicy,
}

/// Bounded terminal-safe projection of a core error.
///
/// The wrapped error is deliberately not exposed through [`std::error::Error::source`], because
/// its display and debug representations may retain authored source text or host-adapter error
/// messages. Use [`Self::terminal_diagnostic_details`] for stable machine-readable context.
pub struct TerminalDiagnostic {
    error: merman_core::Error,
}

/// Bounded terminal-safe projection of a runtime-policy failure.
///
/// This wrapper preserves capability classification without exposing host-adapter messages through
/// [`std::fmt::Display`], [`std::fmt::Debug`], or [`std::error::Error::source`].
#[derive(Clone, PartialEq, Eq)]
pub struct TerminalRuntimePolicyError {
    error: merman_model::runtime::RuntimePolicyError,
}

impl TerminalDiagnostic {
    /// Returns the coarse machine-readable classification for this diagnostic.
    #[must_use]
    pub const fn class(&self) -> TerminalDiagnosticClass {
        match &self.error {
            merman_core::Error::OperationCancelled(_) => TerminalDiagnosticClass::Cancelled,
            merman_core::Error::OperationResourceTerminal(_) => {
                TerminalDiagnosticClass::ResourceLimit
            }
            merman_core::Error::Internal(_) => TerminalDiagnosticClass::Internal,
            #[cfg(feature = "lean-presentation")]
            merman_core::Error::ThemeEvaluationLimit(_) => TerminalDiagnosticClass::ResourceLimit,
            merman_core::Error::RuntimePolicy(_) => TerminalDiagnosticClass::RuntimePolicy,
            #[cfg(feature = "lean-presentation")]
            merman_core::Error::ThemeColor(_) => TerminalDiagnosticClass::Parse,
            merman_core::Error::DetectType(_)
            | merman_core::Error::UnsupportedDiagram { .. }
            | merman_core::Error::UnsupportedCapability { .. }
            | merman_core::Error::DiagramParse { .. }
            | merman_core::Error::SourceConfig { .. }
            | merman_core::Error::MalformedFrontMatter { .. }
            | merman_core::Error::InvalidDirectiveJson { .. }
            | merman_core::Error::InvalidFrontMatterYaml { .. } => TerminalDiagnosticClass::Parse,
            _ => TerminalDiagnosticClass::Internal,
        }
    }

    /// Returns a bounded, control-character-sanitized message safe to print to a terminal.
    #[must_use]
    pub fn terminal_safe_message(&self) -> String {
        safe_parse_error(&self.error)
    }

    /// Returns structured, bounded diagnostic metadata without parsing the display string.
    #[must_use]
    pub fn terminal_diagnostic_details(&self) -> TerminalDiagnosticDetails {
        safe_parse_details(&self.error)
    }

    /// Reports whether the diagnostic represents a bounded resource rejection.
    ///
    /// Theme evaluation happens while materializing the parsed document, so the canonical
    /// rendering facade intentionally carries this failure through its parse-diagnostic
    /// channel. Consumers must still be able to preserve the resource-limit classification
    /// without parsing the human-readable message or depending on a diagnostic-code string.
    #[must_use]
    pub const fn is_resource_limit(&self) -> bool {
        matches!(self.class(), TerminalDiagnosticClass::ResourceLimit)
    }

    fn kind(&self) -> &'static str {
        match &self.error {
            merman_core::Error::OperationCancelled(_) => "cancelled",
            merman_core::Error::OperationResourceTerminal(_) => "resource_limit",
            merman_core::Error::Internal(_) => "internal_failure",
            #[cfg(feature = "lean-presentation")]
            merman_core::Error::ThemeColor(_) => "theme_color",
            #[cfg(feature = "lean-presentation")]
            merman_core::Error::ThemeEvaluationLimit(_) => "theme_evaluation_limit",
            merman_core::Error::RuntimePolicy(_) => "runtime_policy",
            merman_core::Error::DetectType(_) => "detect_type",
            merman_core::Error::UnsupportedDiagram { .. } => "unsupported_diagram",
            merman_core::Error::UnsupportedCapability { .. } => "unsupported_capability",
            merman_core::Error::DiagramParse { .. } => "diagram_parse",
            merman_core::Error::SourceConfig { .. } => "source_config",
            merman_core::Error::MalformedFrontMatter { .. } => "front_matter",
            merman_core::Error::InvalidDirectiveJson { .. } => "directive",
            merman_core::Error::InvalidFrontMatterYaml { .. } => "front_matter",
            _ => "unknown",
        }
    }
}

impl std::fmt::Debug for TerminalDiagnostic {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TerminalDiagnostic")
            .field("kind", &self.kind())
            .field("message", &self.terminal_safe_message())
            .field("details", &self.terminal_diagnostic_details())
            .finish()
    }
}

impl std::fmt::Display for TerminalDiagnostic {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.terminal_safe_message())
    }
}

impl std::error::Error for TerminalDiagnostic {}

impl From<merman_core::Error> for TerminalDiagnostic {
    fn from(error: merman_core::Error) -> Self {
        Self { error }
    }
}

impl From<merman_model::runtime::RuntimePolicyError> for TerminalDiagnostic {
    fn from(error: merman_model::runtime::RuntimePolicyError) -> Self {
        Self::from(merman_core::Error::RuntimePolicy(error))
    }
}

impl TerminalRuntimePolicyError {
    #[must_use]
    pub fn terminal_safe_message(&self) -> String {
        safe_runtime_policy_error(&self.error)
    }

    #[must_use]
    pub fn terminal_diagnostic_details(&self) -> TerminalDiagnosticDetails {
        runtime_policy_details()
    }

    #[must_use]
    pub const fn missing_capability(&self) -> Option<merman_model::runtime::RuntimeCapability> {
        self.error.missing_capability()
    }
}

impl std::fmt::Debug for TerminalRuntimePolicyError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TerminalRuntimePolicyError")
            .field("message", &self.terminal_safe_message())
            .field("details", &self.terminal_diagnostic_details())
            .finish()
    }
}

impl std::fmt::Display for TerminalRuntimePolicyError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.terminal_safe_message())
    }
}

impl std::error::Error for TerminalRuntimePolicyError {}

impl From<merman_model::runtime::RuntimePolicyError> for TerminalRuntimePolicyError {
    fn from(error: merman_model::runtime::RuntimePolicyError) -> Self {
        Self { error }
    }
}

fn safe_parse_error(error: &merman_core::Error) -> String {
    match error {
        merman_core::Error::OperationCancelled(_) => "parse operation cancelled".to_string(),
        merman_core::Error::OperationResourceTerminal(error) => {
            normalize_terminal_diagnostic(&error.to_string())
        }
        merman_core::Error::Internal(error) => normalize_terminal_diagnostic(error.message()),
        #[cfg(feature = "lean-presentation")]
        merman_core::Error::ThemeColor(error) => match error {
            merman_markup::theme_color::ColorError::UnsupportedFormat { input } => {
                bounded_message("Unsupported color format: \"", input, "\"")
            }
            merman_markup::theme_color::ColorError::MixedColorSpaces => {
                "Cannot change both RGB and HSL channels at the same time".to_string()
            }
        },
        #[cfg(feature = "lean-presentation")]
        merman_core::Error::ThemeEvaluationLimit(error) => bounded_message(
            "Mermaid theme evaluation limit exceeded: ",
            error.limit,
            "",
        ),
        merman_core::Error::RuntimePolicy(error) => safe_runtime_policy_error(error),
        merman_core::Error::DetectType(_) => "No Mermaid diagram type detected".to_string(),
        merman_core::Error::UnsupportedDiagram { diagram_type } => {
            let selector = merman_core::diagram_family_capabilities()
                .iter()
                .find(|family| {
                    family.diagram_type == diagram_type
                        && !family.has_semantic_parser
                        && !family.has_render_parser
                })
                .and_then(|family| {
                    merman_model::family::diagram_family_selectors()
                        .iter()
                        .find(|selector| {
                            selector.logical_family_kind == family.logical_family_kind
                        })
                });
            let suffix = selector.map_or_else(String::new, |selector| {
                format!(
                    "; enable the `{}` or `all-diagrams` Cargo feature",
                    selector.feature
                )
            });
            bounded_message("Unsupported diagram type: ", diagram_type, &suffix)
        }
        merman_core::Error::UnsupportedCapability { capability } => capability.to_string(),
        merman_core::Error::DiagramParse {
            diagram_type,
            diagnostic,
        } => bounded_two_field_message(
            "Diagram parse error (",
            diagram_type,
            "): ",
            diagnostic.message(),
        ),
        merman_core::Error::SourceConfig { diagnostic } => {
            normalize_terminal_diagnostic(diagnostic.message())
        }
        merman_core::Error::MalformedFrontMatter { .. } => {
            "Malformed YAML front-matter. If you were trying to use a YAML front-matter, please ensure that you've correctly opened and closed the YAML front-matter with un-indented `---` blocks".to_string()
        }
        merman_core::Error::InvalidDirectiveJson { message } => {
            bounded_message("Invalid directive JSON: ", message, "")
        }
        merman_core::Error::InvalidFrontMatterYaml { message, .. } => {
            bounded_message("Invalid YAML front-matter: ", message, "")
        }
        _ => "internal parser failure".to_string(),
    }
}

fn safe_parse_details(error: &merman_core::Error) -> TerminalDiagnosticDetails {
    let mut details = TerminalDiagnosticDetails {
        code: "merman.parse".to_string(),
        span: None,
        span_kind: None,
        help: None,
        related: Vec::new(),
        field: None,
        diagram_type: None,
        requested_max_width: None,
        actual_width: None,
        width_profile: None,
        fallback_reason: None,
    };
    match error {
        merman_core::Error::OperationCancelled(_) => {
            details.code = "merman.parse.cancelled".to_string();
        }
        merman_core::Error::OperationResourceTerminal(error) => {
            use merman_model::OperationLedgerError;
            details.code = "merman.parse.resource_limit".to_string();
            details.field = match error {
                OperationLedgerError::ResourceLimitExceeded(details) => {
                    Some(details.id.to_string())
                }
                OperationLedgerError::ArithmeticOverflow { id, .. } => Some(id.to_string()),
                OperationLedgerError::Cancelled(_) => None,
            };
        }
        merman_core::Error::Internal(_) => {
            details.code = "merman.internal.failure".to_string();
        }
        #[cfg(feature = "lean-presentation")]
        merman_core::Error::ThemeColor(_) => {
            details.code = "merman.parse.theme_color".to_string();
            details.field = Some("theme_color".to_string());
        }
        #[cfg(feature = "lean-presentation")]
        merman_core::Error::ThemeEvaluationLimit(error) => {
            details.code = "merman.parse.theme_evaluation_limit".to_string();
            details.field = Some(normalize_terminal_diagnostic(error.limit));
        }
        merman_core::Error::RuntimePolicy(_) => return runtime_policy_details(),
        merman_core::Error::DetectType(detect_error) => {
            details.code = "merman.parse.no_diagram_detected".to_string();
            details.help = detect_error
                .help()
                .map(|help| normalize_terminal_diagnostic(&help));
        }
        merman_core::Error::UnsupportedCapability { capability } => {
            details.code = "merman.parse.unsupported_capability".to_string();
            details.field = Some(capability.id().to_string());
        }
        merman_core::Error::UnsupportedDiagram { diagram_type } => {
            details.code = "merman.parse.unsupported_diagram".to_string();
            details.diagram_type = Some(normalize_terminal_diagnostic(diagram_type));
        }
        merman_core::Error::DiagramParse {
            diagram_type,
            diagnostic,
        } => {
            apply_parse_diagnostic_details(&mut details, diagnostic, "merman.parse.diagram_parse");
            details.diagram_type = Some(normalize_terminal_diagnostic(diagram_type));
        }
        merman_core::Error::SourceConfig { diagnostic } => {
            apply_parse_diagnostic_details(&mut details, diagnostic, "merman.parse.source_config");
        }
        merman_core::Error::MalformedFrontMatter { span } => {
            details.code = "merman.parse.front_matter.malformed".to_string();
            details.field = Some("front_matter".to_string());
            details.span = *span;
            details.span_kind = span.map(|_| merman_core::ParseDiagnosticSpanKind::Exact);
            details.help =
                Some("Close YAML front-matter with a matching un-indented `---` line.".to_string());
        }
        merman_core::Error::InvalidDirectiveJson { .. } => {
            details.code = "merman.parse.directive.invalid_json".to_string();
            details.field = Some("directive".to_string());
        }
        merman_core::Error::InvalidFrontMatterYaml { span, .. } => {
            details.code = "merman.parse.front_matter.invalid_yaml".to_string();
            details.field = Some("front_matter".to_string());
            details.span = *span;
            details.span_kind = span.map(|span| {
                if span.start == span.end {
                    merman_core::ParseDiagnosticSpanKind::InsertionPoint
                } else {
                    merman_core::ParseDiagnosticSpanKind::Exact
                }
            });
        }
        _ => {
            details.code = "merman.internal.failure".to_string();
        }
    }
    details
}

fn apply_parse_diagnostic_details(
    details: &mut TerminalDiagnosticDetails,
    diagnostic: &merman_core::ParseDiagnostic,
    fallback_code: &str,
) {
    details.code = diagnostic
        .code()
        .map(normalize_terminal_diagnostic)
        .filter(|code| !code.is_empty())
        .unwrap_or_else(|| fallback_code.to_string());
    details.span = diagnostic.span();
    details.span_kind = details.span.map(|_| diagnostic.span_kind());
    details.help = diagnostic
        .help()
        .map(normalize_terminal_diagnostic)
        .filter(|help| !help.is_empty());
    details.related = diagnostic
        .related()
        .iter()
        .map(|related| TerminalDiagnosticRelated {
            message: normalize_terminal_diagnostic(&related.message),
            span: related.span,
        })
        .collect();
}

fn runtime_policy_details() -> TerminalDiagnosticDetails {
    TerminalDiagnosticDetails {
        code: "merman.runtime_policy".to_string(),
        span: None,
        span_kind: None,
        help: None,
        related: Vec::new(),
        field: None,
        diagram_type: None,
        requested_max_width: None,
        actual_width: None,
        width_profile: None,
        fallback_reason: None,
    }
}

fn safe_runtime_policy_error(error: &merman_model::runtime::RuntimePolicyError) -> String {
    match error {
        merman_model::runtime::RuntimePolicyError::SystemTimeZone(message) => {
            bounded_message("system time-zone adapter failed: ", message, "")
        }
        merman_model::runtime::RuntimePolicyError::SystemRandom(message) => {
            bounded_message("system random adapter failed: ", message, "")
        }
        _ => normalize_terminal_diagnostic(&error.to_string()),
    }
}

fn bounded_message(prefix: &str, value: &str, suffix: &str) -> String {
    let value = normalize_terminal_diagnostic(value);
    normalize_terminal_diagnostic(&format!("{prefix}{value}{suffix}"))
}

fn bounded_two_field_message(prefix: &str, first: &str, separator: &str, second: &str) -> String {
    let first = normalize_terminal_diagnostic(first);
    let second = normalize_terminal_diagnostic(second);
    normalize_terminal_diagnostic(&format!("{prefix}{first}{separator}{second}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parser_projection_is_safe_and_preserves_structured_context() {
        const MAX_INPUT_BYTES: usize = 16 * 1024;
        const MAX_OUTPUT_BYTES: usize = 4 * 1024;
        let span = merman_model::SourceSpan::new(4, 9);
        let diagnostic = merman_core::ParseDiagnostic::new(format!(
            "bad\u{7}{}",
            "\u{301}".repeat(MAX_INPUT_BYTES)
        ))
        .with_span(span, merman_core::ParseDiagnosticSpanKind::Exact)
        .with_code("merman.test\u{1b}");
        let error = TerminalDiagnostic::from(merman_core::Error::diagram_parse_diagnostic(
            "flow\u{1b}",
            diagnostic,
        ));

        let display = error.to_string();
        let debug = format!("{error:?}");
        let details = error.terminal_diagnostic_details();

        assert!(display.len() <= MAX_OUTPUT_BYTES);
        assert!(!display.contains('\u{1b}'));
        assert!(!display.contains('\u{7}'));
        assert!(!debug.contains('\u{1b}'));
        assert!(!debug.contains('\u{7}'));
        assert_eq!(details.code, "merman.test\\u{1B}");
        assert_eq!(details.span, Some(span));
        assert_eq!(
            details.span_kind,
            Some(merman_core::ParseDiagnosticSpanKind::Exact)
        );
        assert_eq!(details.diagram_type.as_deref(), Some("flow\\u{1B}"));
        assert!(std::error::Error::source(&error).is_none());

        let render_error = crate::RenderError::from(merman_core::Error::diagram_parse_fallback(
            "state\u{1b}",
            "bad\u{7}input",
        ));
        assert!(!render_error.to_string().contains('\u{1b}'));
        assert!(!render_error.to_string().contains('\u{7}'));
        assert!(!format!("{render_error:?}").contains('\u{1b}'));

        let detect_error = TerminalDiagnostic::from(merman_core::Error::DetectType(
            merman_core::detect::DetectTypeError {
                text: "not-a-diagram".to_string(),
            },
        ));
        assert_eq!(detect_error.to_string(), "No Mermaid diagram type detected");
    }

    #[test]
    fn source_config_projection_is_bounded_and_preserves_structured_context() {
        let span = merman_model::SourceSpan::new(42, 45);
        let diagnostic = merman_core::ParseDiagnostic::new(format!(
            "invalid Grid row\u{7}: {}",
            "x".repeat(16 * 1024)
        ))
        .with_span(span, merman_core::ParseDiagnosticSpanKind::Exact)
        .with_code("GRID_INVALID_COORDINATE");
        let error = TerminalDiagnostic::from(merman_core::Error::SourceConfig { diagnostic });

        let display = error.to_string();
        assert!(display.starts_with("invalid Grid row\\u{7}: "));
        assert!(display.ends_with("..."));
        assert!(display.len() <= 4 * 1024);
        assert!(!format!("{error:?}").contains('\u{7}'));
        assert_eq!(error.class(), TerminalDiagnosticClass::Parse);

        let details = error.terminal_diagnostic_details();
        assert_eq!(details.code, "GRID_INVALID_COORDINATE");
        assert_eq!(details.span, Some(span));
        assert_eq!(
            details.span_kind,
            Some(merman_core::ParseDiagnosticSpanKind::Exact)
        );
        assert_eq!(details.diagram_type, None);
    }

    #[test]
    fn source_config_projection_supplies_a_default_code() {
        let error = TerminalDiagnostic::from(merman_core::Error::SourceConfig {
            diagnostic: merman_core::ParseDiagnostic::new("invalid source configuration"),
        });

        let details = error.terminal_diagnostic_details();
        assert_eq!(details.code, "merman.parse.source_config");
        assert_eq!(details.span, None);
        assert_eq!(details.span_kind, None);
    }

    #[test]
    #[cfg(feature = "directive-config")]
    fn frontmatter_projection_preserves_original_source_coordinates() {
        let source = "\u{feff}  ---\r\n  title: @invalid\r\n  ---\r\nerror\r\n";
        let start = source.find('@').unwrap();
        let error = TerminalDiagnostic::from(
            merman_core::SemanticParser::new()
                .parse_diagram_sync(source)
                .unwrap_err(),
        );
        let details = error.terminal_diagnostic_details();
        assert_eq!(error.class(), TerminalDiagnosticClass::Parse);
        assert_eq!(details.code, "merman.parse.front_matter.invalid_yaml");
        assert_eq!(details.field.as_deref(), Some("front_matter"));
        assert_eq!(
            details.span,
            Some(merman_model::SourceSpan::new(start, start + 1))
        );
        assert_eq!(
            details.span_kind,
            Some(merman_core::ParseDiagnosticSpanKind::Exact)
        );
    }

    #[test]
    fn unsupported_builtin_hint_follows_compiled_parser_availability() {
        for family in merman_core::diagram_family_capabilities() {
            let Some(selector) = merman_model::family::diagram_family_selectors()
                .iter()
                .find(|selector| selector.logical_family_kind == family.logical_family_kind)
            else {
                continue;
            };
            let error = TerminalDiagnostic::from(merman_core::Error::UnsupportedDiagram {
                diagram_type: family.diagram_type.to_string(),
            });
            let message = error.to_string();
            if family.has_semantic_parser || family.has_render_parser {
                assert_eq!(
                    message,
                    format!("Unsupported diagram type: {}", family.diagram_type)
                );
            } else {
                assert!(message.contains(selector.feature), "{message}");
                assert!(message.contains("all-diagrams"), "{message}");
            }
            let details = error.terminal_diagnostic_details();
            assert_eq!(details.code, "merman.parse.unsupported_diagram");
            assert_eq!(details.diagram_type.as_deref(), Some(family.diagram_type));
        }
    }

    #[test]
    fn unknown_diagram_has_no_builtin_feature_hint() {
        let error = TerminalDiagnostic::from(merman_core::Error::UnsupportedDiagram {
            diagram_type: "custom\u{1b}family".to_string(),
        });
        assert_eq!(
            error.to_string(),
            "Unsupported diagram type: custom\\u{1B}family"
        );
        assert!(!format!("{error:?}").contains('\u{1b}'));
        assert_eq!(
            error.terminal_diagnostic_details().code,
            "merman.parse.unsupported_diagram"
        );
    }

    #[test]
    fn runtime_policy_projection_is_safe_and_preserves_capability_classification() {
        let diagnostic = TerminalRuntimePolicyError::from(
            merman_model::runtime::RuntimePolicyError::SystemTimeZone(
                "adapter\u{1b}\u{7}".to_string(),
            ),
        );
        assert!(!diagnostic.to_string().contains('\u{1b}'));
        assert!(!diagnostic.to_string().contains('\u{7}'));
        assert!(!format!("{diagnostic:?}").contains('\u{1b}'));
        assert_eq!(
            diagnostic.terminal_diagnostic_details().code,
            "merman.runtime_policy"
        );
        assert_eq!(diagnostic.missing_capability(), None);

        let render_error =
            crate::RenderError::from(merman_model::runtime::RuntimePolicyError::SystemRandom(
                "adapter\u{1b}\u{7}".to_string(),
            ));
        assert!(!render_error.to_string().contains('\u{1b}'));
        assert!(!render_error.to_string().contains('\u{7}'));
        assert!(!format!("{render_error:?}").contains('\u{1b}'));

        let missing = TerminalRuntimePolicyError::from(
            merman_model::runtime::RuntimePolicyError::MissingCapability(
                merman_model::runtime::RuntimeCapability::SystemRandom,
            ),
        );
        assert_eq!(
            missing.missing_capability(),
            Some(merman_model::runtime::RuntimeCapability::SystemRandom)
        );
        assert!(std::error::Error::source(&missing).is_none());

        let nested = crate::RenderError::from(merman_core::Error::RuntimePolicy(
            merman_model::runtime::RuntimePolicyError::MissingCapability(
                merman_model::runtime::RuntimeCapability::SystemRandom,
            ),
        ));
        let crate::RenderError::RuntimePolicy(nested) = nested else {
            panic!("nested core runtime-policy errors must not become parse errors");
        };
        assert_eq!(
            nested.missing_capability(),
            Some(merman_model::runtime::RuntimeCapability::SystemRandom)
        );
    }

    #[test]
    fn internal_failure_projection_is_safe_and_classified() {
        let error = merman_core::Error::Internal(merman_core::InternalFailure::new(
            "flowchart\u{1b}: failure\u{7}",
        ));
        let diagnostic = TerminalDiagnostic::from(error);
        let details = diagnostic.terminal_diagnostic_details();

        assert!(!diagnostic.to_string().contains('\u{1b}'));
        assert!(!diagnostic.to_string().contains('\u{7}'));
        assert!(!format!("{diagnostic:?}").contains('\u{1b}'));
        assert_eq!(diagnostic.class(), TerminalDiagnosticClass::Internal);
        assert_eq!(details.code, "merman.internal.failure");
        assert_eq!(details.field, None);
        assert_eq!(details.diagram_type, None);
    }
}
