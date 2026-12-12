//! ASCII target-local types, capabilities, and terminal-safe diagnostic projection.
//!
//! Source-to-text operations use [`crate::Renderer`] so parsing, resource policy, cancellation,
//! and deadlines share one operation owner. Hosts that already own an operation-bound typed model
//! may use [`AsciiRenderer`](crate::ascii::AsciiRenderer) as the lower-level target backend.

pub use crate::{normalize_terminal_diagnostic, normalize_terminal_text};

pub use merman_ascii::{
    ASCII_OUTPUT_SCHEMA_VERSION, ASCII_RESOURCE_LIMIT_COUNT, ASCII_RESOURCE_LIMIT_DESCRIPTORS,
    AsciiCapability, AsciiCapabilityEvidence, AsciiCharset, AsciiColorMode, AsciiColorRole,
    AsciiColorTheme, AsciiDirection, AsciiError, AsciiEvidenceKind, AsciiExtent,
    AsciiFallbackCapability, AsciiFallbackReason, AsciiGraphPresentation, AsciiGraphRoutingSpace,
    AsciiLayoutProfile, AsciiOptionParseError, AsciiOutput, AsciiOutputEncoding,
    AsciiOutputMetadata, AsciiOutputOutcome, AsciiOutputReport, AsciiOverflowPolicy,
    AsciiPrimaryProjection, AsciiProjection, AsciiRenderOptions, AsciiRenderer,
    AsciiResourceLimitCause, AsciiResourceLimitDescriptor, AsciiResourceLimitExceeded,
    AsciiResourceLimitId, AsciiResourceLimitOverrideError, AsciiResourceLimitPhase,
    AsciiResourcePolicy, AsciiRgb, AsciiSemanticCoverage, AsciiSupportLevel, AsciiTerminalPalette,
    AsciiTrimPolicy, AsciiViewportPolicy, FallbackMetadata, Lossiness,
    MAX_ASCII_DOCUMENT_CELLS_RESOURCE_LIMIT_ID, MAX_ASCII_GRAPHEME_BYTES_RESOURCE_LIMIT_ID,
    MAX_ASCII_GRID_CELLS_RESOURCE_LIMIT_ID, MAX_ASCII_LAYOUT_WORK_UNITS_RESOURCE_LIMIT_ID,
    MAX_ASCII_NESTING_DEPTH_RESOURCE_LIMIT_ID, MAX_ASCII_OUTPUT_BYTES_RESOURCE_LIMIT_ID,
    OverflowPolicy, TerminalWidthProfile, ascii_resource_profile_value,
};

/// Reports terminal support for the source parsers available through this facade.
///
/// Independent model consumers can query `merman_ascii::ascii_capabilities` directly. The
/// source workflow also requires a parser, even when another dependency selects more model data.
pub fn ascii_capabilities() -> &'static [AsciiCapability] {
    static CAPABILITIES: std::sync::OnceLock<Vec<AsciiCapability>> = std::sync::OnceLock::new();
    CAPABILITIES.get_or_init(|| {
        merman_ascii::ascii_capabilities()
            .iter()
            .filter(|capability| {
                merman_core::diagram_family_capabilities()
                    .iter()
                    .any(|family| {
                        family.has_semantic_parser
                            && (merman_model::family::diagram_type_metadata_id(family.diagram_type)
                                == Some(capability.diagram_type)
                                || family.logical_family_kind == capability.diagram_type)
                    })
            })
            .copied()
            .collect()
    })
}

/// Returns source-to-terminal families with an available output projection.
pub fn ascii_supported_diagram_types() -> &'static [&'static str] {
    static SUPPORTED: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    SUPPORTED.get_or_init(|| {
        ascii_capabilities()
            .iter()
            .filter(|capability| capability.is_supported())
            .map(|capability| capability.diagram_type)
            .collect()
    })
}

/// Resolves the terminal capability entry for a detected diagram type or dialect alias.
pub fn ascii_capability_for_diagram_type(diagram_type: &str) -> Option<AsciiCapability> {
    let metadata_id =
        merman_model::family::diagram_type_metadata_id(diagram_type).unwrap_or(diagram_type);
    let canonical = match metadata_id {
        "gitGraph" => "gitgraph",
        "railroadEbnf" | "railroadAbnf" | "railroadPeg" => "railroad",
        other => other,
    };
    ascii_capabilities()
        .iter()
        .find(|capability| capability.diagram_type == canonical)
        .copied()
}

/// Returns source-to-terminal families with a diagrammatic projection.
pub fn ascii_diagrammatic_diagram_types() -> &'static [&'static str] {
    static DIAGRAMMATIC: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    DIAGRAMMATIC.get_or_init(|| {
        ascii_capabilities()
            .iter()
            .filter(|capability| {
                matches!(
                    capability.primary_projection,
                    AsciiPrimaryProjection::Diagrammatic
                )
            })
            .map(|capability| capability.diagram_type)
            .collect()
    })
}

/// Terminal-safe projection for ASCII target errors and shared facade diagnostics.
///
/// The canonical [`crate::RenderError`] remains the operation error contract. This type exists
/// for hosts that also need to project ASCII target-local failures. Parse failures use
/// [`crate::TerminalDiagnostic`]; runtime-policy failures use
/// [`crate::TerminalRuntimePolicyError`] so capability classification remains explicit.
#[non_exhaustive]
pub enum AsciiDiagnostic {
    Parse(crate::TerminalDiagnostic),
    Target(merman_ascii::AsciiError),
    RuntimePolicy(crate::TerminalRuntimePolicyError),
}

impl AsciiDiagnostic {
    pub fn terminal_safe_message(&self) -> String {
        match self {
            Self::Parse(error) => error.terminal_safe_message(),
            Self::Target(error) => safe_ascii_error(error),
            Self::RuntimePolicy(error) => error.terminal_safe_message(),
        }
    }

    pub fn terminal_diagnostic_details(&self) -> Option<crate::TerminalDiagnosticDetails> {
        match self {
            Self::Parse(error) => Some(error.terminal_diagnostic_details()),
            Self::Target(error) => safe_ascii_details(error),
            Self::RuntimePolicy(error) => Some(error.terminal_diagnostic_details()),
        }
    }

    fn kind(&self) -> &'static str {
        match self {
            Self::Parse(_) => "parse",
            Self::Target(_) => "ascii",
            Self::RuntimePolicy(_) => "runtime_policy",
        }
    }
}

impl std::fmt::Debug for AsciiDiagnostic {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AsciiDiagnostic")
            .field("kind", &self.kind())
            .field("message", &self.terminal_safe_message())
            .finish()
    }
}

impl std::fmt::Display for AsciiDiagnostic {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.terminal_safe_message())
    }
}

// The wrapped errors may retain authored source or host-adapter messages. This public display
// boundary therefore intentionally does not expose them through `Error::source()`.
impl std::error::Error for AsciiDiagnostic {}

impl From<merman_core::Error> for AsciiDiagnostic {
    fn from(error: merman_core::Error) -> Self {
        match error {
            merman_core::Error::RuntimePolicy(error) => {
                Self::RuntimePolicy(crate::TerminalRuntimePolicyError::from(error))
            }
            error => Self::Parse(crate::TerminalDiagnostic::from(error)),
        }
    }
}

impl From<merman_ascii::AsciiError> for AsciiDiagnostic {
    fn from(error: merman_ascii::AsciiError) -> Self {
        Self::Target(error)
    }
}

impl From<merman_model::runtime::RuntimePolicyError> for AsciiDiagnostic {
    fn from(error: merman_model::runtime::RuntimePolicyError) -> Self {
        Self::RuntimePolicy(crate::TerminalRuntimePolicyError::from(error))
    }
}

fn safe_ascii_error(error: &merman_ascii::AsciiError) -> String {
    match error {
        merman_ascii::AsciiError::InvalidOption { field, message } => {
            bounded_two_field_message("invalid ASCII render option `", field, "`: ", message)
        }
        merman_ascii::AsciiError::UnsupportedDiagram { diagram_type } => bounded_message(
            "ASCII rendering does not support diagram type `",
            diagram_type,
            "`",
        ),
        merman_ascii::AsciiError::UnsupportedFeature {
            diagram_type,
            feature,
        } => {
            let feature = normalize_terminal_diagnostic(feature);
            let diagram_type = normalize_terminal_diagnostic(diagram_type);
            normalize_terminal_diagnostic(&format!(
                "ASCII rendering does not support `{feature}` for `{diagram_type}` yet"
            ))
        }
        merman_ascii::AsciiError::RoutingSearchExhausted {
            diagram_type,
            edge_index,
        } => bounded_message(
            &format!(
                "ASCII bounded routing search did not find a valid scene for edge[{edge_index}] in `"
            ),
            diagram_type,
            "`",
        ),
        merman_ascii::AsciiError::PortCapacityExceeded {
            diagram_type,
            endpoint,
            required,
            available,
        } => {
            let endpoint = normalize_terminal_diagnostic(endpoint);
            let diagram_type = normalize_terminal_diagnostic(diagram_type);
            normalize_terminal_diagnostic(&format!(
                "ASCII fixed-terminal capacity exceeded in the current presentation: {required} independent markers > upper bound {available} for endpoint `{endpoint}` in `{diagram_type}`"
            ))
        }
        merman_ascii::AsciiError::WidthOverflow {
            max_width,
            actual_width,
            profile,
        } => normalize_terminal_diagnostic(&format!(
            "ASCII output exceeds requested width: actual {actual_width} cells > maximum {max_width} ({profile:?})"
        )),
        merman_ascii::AsciiError::FallbackUnavailable {
            diagram_type,
            max_width,
            actual_width,
        } => bounded_message(
            "ASCII structured fallback is unavailable for `",
            diagram_type,
            &format!("` within {max_width} cells (actual {actual_width})"),
        ),
        merman_ascii::AsciiError::ResourceLimitExceeded(details) => details.to_string(),
        _ => "ASCII rendering failed".to_string(),
    }
}

fn safe_ascii_details(
    error: &merman_ascii::AsciiError,
) -> Option<crate::TerminalDiagnosticDetails> {
    let mut details = crate::TerminalDiagnosticDetails {
        code: "merman.ascii.render".to_string(),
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
        merman_ascii::AsciiError::InvalidOption { field, .. } => {
            details.code = "merman.ascii.invalid_option".to_string();
            details.field = Some(normalize_terminal_diagnostic(field));
        }
        merman_ascii::AsciiError::UnsupportedDiagram { diagram_type } => {
            details.code = "merman.ascii.unsupported_diagram".to_string();
            details.diagram_type = Some(normalize_terminal_diagnostic(diagram_type));
        }
        merman_ascii::AsciiError::UnsupportedFeature {
            diagram_type,
            feature,
        } => {
            details.code = "merman.ascii.unsupported_feature".to_string();
            details.field = Some(normalize_terminal_diagnostic(feature));
            details.diagram_type = Some(normalize_terminal_diagnostic(diagram_type));
        }
        merman_ascii::AsciiError::RoutingSearchExhausted {
            diagram_type,
            edge_index,
        } => {
            details.code = "merman.ascii.routing_search_exhausted".to_string();
            details.field = Some(format!("edge[{edge_index}]"));
            details.diagram_type = Some(normalize_terminal_diagnostic(diagram_type));
        }
        merman_ascii::AsciiError::PortCapacityExceeded {
            diagram_type,
            endpoint,
            ..
        } => {
            details.code = "merman.ascii.port_capacity_exceeded".to_string();
            details.field = Some(normalize_terminal_diagnostic(endpoint));
            details.diagram_type = Some(normalize_terminal_diagnostic(diagram_type));
        }
        merman_ascii::AsciiError::WidthOverflow {
            max_width,
            actual_width,
            profile,
        } => {
            details.code = "merman.ascii.width_overflow".to_string();
            details.requested_max_width = Some(*max_width);
            details.actual_width = Some(*actual_width);
            details.width_profile = Some(profile.as_str().to_string());
        }
        merman_ascii::AsciiError::FallbackUnavailable {
            diagram_type,
            max_width,
            actual_width,
        } => {
            details.code = "merman.ascii.fallback_unavailable".to_string();
            details.diagram_type = Some(normalize_terminal_diagnostic(diagram_type));
            details.requested_max_width = Some(*max_width);
            details.actual_width = Some(*actual_width);
            details.fallback_reason =
                Some(AsciiFallbackReason::PrimaryOverflow.as_str().to_string());
        }
        merman_ascii::AsciiError::ResourceLimitExceeded(_) => return None,
        _ => {}
    }
    Some(details)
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
    fn diagnostic_classifies_target_failures_without_unsafe_text() {
        let cases = [
            (
                AsciiDiagnostic::from(merman_ascii::AsciiError::InvalidOption {
                    field: "box_border_padding",
                    message: "must be positive",
                }),
                "merman.ascii.invalid_option",
                Some("box_border_padding"),
                None,
            ),
            (
                AsciiDiagnostic::from(merman_ascii::AsciiError::UnsupportedDiagram {
                    diagram_type: "radar\u{1b}".to_string(),
                }),
                "merman.ascii.unsupported_diagram",
                None,
                Some("radar\\u{1B}"),
            ),
            (
                AsciiDiagnostic::from(merman_ascii::AsciiError::UnsupportedFeature {
                    diagram_type: "flowchart",
                    feature: "missing endpoint nodes",
                }),
                "merman.ascii.unsupported_feature",
                Some("missing endpoint nodes"),
                Some("flowchart"),
            ),
            (
                AsciiDiagnostic::from(merman_ascii::AsciiError::WidthOverflow {
                    max_width: 80,
                    actual_width: 101,
                    profile: merman_ascii::TerminalWidthProfile::Cjk,
                }),
                "merman.ascii.width_overflow",
                None,
                None,
            ),
        ];

        for (error, code, field, diagram_type) in cases {
            let message = error.terminal_safe_message();
            let details = error
                .terminal_diagnostic_details()
                .expect("renderer failure should have diagnostic details");

            assert!(!message.contains('\u{1b}'));
            assert_eq!(details.code, code);
            assert_eq!(details.field.as_deref(), field);
            assert_eq!(details.diagram_type.as_deref(), diagram_type);
        }

        let details = AsciiDiagnostic::from(merman_ascii::AsciiError::WidthOverflow {
            max_width: 80,
            actual_width: 101,
            profile: merman_ascii::TerminalWidthProfile::Cjk,
        })
        .terminal_diagnostic_details()
        .expect("width errors should expose structured dimensions");
        assert_eq!(details.requested_max_width, Some(80));
        assert_eq!(details.actual_width, Some(101));
        assert_eq!(details.width_profile.as_deref(), Some("cjk"));
    }

    #[test]
    fn fallback_unavailable_diagnostic_uses_the_canonical_reason() {
        let details = AsciiDiagnostic::from(merman_ascii::AsciiError::FallbackUnavailable {
            diagram_type: "xychart".to_string(),
            max_width: 20,
            actual_width: 42,
        })
        .terminal_diagnostic_details()
        .expect("fallback-unavailable errors should expose structured details");

        assert_eq!(details.code, "merman.ascii.fallback_unavailable");
        assert_eq!(details.fallback_reason.as_deref(), Some("primary_overflow"));
    }

    #[test]
    fn routing_search_exhaustion_preserves_typed_error_and_authored_edge_index() {
        for edge_index in [0, 7, usize::MAX] {
            let expected = AsciiError::RoutingSearchExhausted {
                diagram_type: "flowchart",
                edge_index,
            };
            let crate::RenderError::Ascii(target_error) =
                crate::RenderError::from(expected.clone())
            else {
                panic!("routing search exhaustion must retain its typed target error");
            };
            assert_eq!(target_error, expected);

            let diagnostic = AsciiDiagnostic::from(target_error);
            assert!(matches!(&diagnostic, AsciiDiagnostic::Target(error) if error == &expected));
            let message = diagnostic.terminal_safe_message();
            assert_eq!(message, expected.to_string());
            assert!(
                message.contains(&format!("edge[{edge_index}]")),
                "{message}"
            );
            assert!(message.contains("bounded routing search"), "{message}");
            assert!(message.contains("did not find a valid scene"), "{message}");
            for misleading in [
                "unsupported",
                "does not support",
                "impossible",
                "resource limit",
            ] {
                assert!(!message.contains(misleading), "{message}");
            }

            let details = diagnostic
                .terminal_diagnostic_details()
                .expect("routing search exhaustion should expose diagnostic details");
            assert_eq!(details.code, "merman.ascii.routing_search_exhausted");
            assert_eq!(details.field, Some(format!("edge[{edge_index}]")));
            assert_eq!(details.diagram_type.as_deref(), Some("flowchart"));
            assert_eq!(details.fallback_reason, None);
        }
    }

    #[test]
    fn routing_search_exhaustion_diagnostic_escapes_static_diagram_controls() {
        let diagnostic = AsciiDiagnostic::from(AsciiError::RoutingSearchExhausted {
            diagram_type: "flowchart\u{1b}\u{7}\u{9b}\u{202e}",
            edge_index: 7,
        });
        let safe_diagram_type = "flowchart\\u{1B}\\u{7}\\u{9B}\\u{202E}";
        let message = diagnostic.terminal_safe_message();

        assert!(message.contains(safe_diagram_type), "{message}");
        for display in [
            message.clone(),
            diagnostic.to_string(),
            format!("{diagnostic:?}"),
        ] {
            assert!(!display.chars().any(char::is_control), "{display:?}");
            assert!(!display.contains('\u{202e}'), "{display:?}");
        }
        let details = diagnostic
            .terminal_diagnostic_details()
            .expect("routing search exhaustion should expose safe diagram context");
        assert_eq!(details.diagram_type.as_deref(), Some(safe_diagram_type));
        assert_eq!(details.field.as_deref(), Some("edge[7]"));
    }

    #[test]
    fn port_capacity_preserves_typed_bounds_and_normalizes_endpoint_context() {
        let expected = AsciiError::PortCapacityExceeded {
            diagram_type: "flowchart\u{1b}\u{9b}",
            endpoint: "source\u{7}\u{202e}".to_string(),
            required: 33,
            available: 32,
        };
        let crate::RenderError::Ascii(target_error) = crate::RenderError::from(expected.clone())
        else {
            panic!("fixed-terminal capacity must retain its typed target error");
        };
        assert_eq!(target_error, expected);
        let diagnostic = AsciiDiagnostic::from(target_error);
        let message = diagnostic.terminal_safe_message();
        assert!(message.contains("current presentation"), "{message}");
        assert!(
            message.contains("33 independent markers > upper bound 32"),
            "{message}"
        );
        assert!(message.contains("source\\u{7}\\u{202E}"), "{message}");
        for misleading in [
            "impossible",
            "unsupported",
            "routing search",
            "resource limit",
        ] {
            assert!(!message.contains(misleading), "{message}");
        }
        for display in [message, diagnostic.to_string(), format!("{diagnostic:?}")] {
            assert!(!display.chars().any(char::is_control), "{display:?}");
            assert!(!display.contains('\u{202e}'), "{display:?}");
        }
        let details = diagnostic.terminal_diagnostic_details().unwrap();
        assert_eq!(details.code, "merman.ascii.port_capacity_exceeded");
        assert_eq!(details.field.as_deref(), Some("source\\u{7}\\u{202E}"));
        assert_eq!(
            details.diagram_type.as_deref(),
            Some("flowchart\\u{1B}\\u{9B}")
        );
        assert_eq!(details.fallback_reason, None);
    }

    #[test]
    fn core_runtime_policy_errors_keep_their_capability_classification() {
        let error = AsciiDiagnostic::from(merman_core::Error::RuntimePolicy(
            merman_model::runtime::RuntimePolicyError::MissingCapability(
                merman_model::runtime::RuntimeCapability::SystemRandom,
            ),
        ));

        assert!(matches!(error, AsciiDiagnostic::RuntimePolicy(_)));
        assert_eq!(
            error
                .terminal_diagnostic_details()
                .expect("runtime-policy failures expose diagnostic details")
                .code,
            "merman.runtime_policy"
        );
    }
}
