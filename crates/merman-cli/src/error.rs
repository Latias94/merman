use crate::input::InputReadError;
#[cfg(feature = "ascii")]
use serde::Serialize;
use std::path::Path;
#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InputRole {
    Primary,
    Auxiliary,
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileOperation {
    Inspect,
    InspectIdentity,
    Canonicalize,
    VerifyPublication,
    #[cfg(feature = "fixes")]
    VerifySourceSnapshot,
    #[cfg(feature = "markdown")]
    ReadDirectory,
    #[cfg(feature = "markdown")]
    CreateDirectory,
    OpenAtomicStaging,
    WriteAtomicStaging,
    CommitAtomicReplacement,
}

#[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
impl std::fmt::Display for FileOperation {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Inspect => "inspect",
            Self::InspectIdentity => "inspect the file identity of",
            Self::Canonicalize => "resolve",
            Self::VerifyPublication => "verify the preflight identity of",
            #[cfg(feature = "fixes")]
            Self::VerifySourceSnapshot => "verify the acquired source snapshot of",
            #[cfg(feature = "markdown")]
            Self::ReadDirectory => "scan",
            #[cfg(feature = "markdown")]
            Self::CreateDirectory => "create the output directory",
            Self::OpenAtomicStaging => "open an atomic staging file for",
            Self::WriteAtomicStaging => "write the atomic staging file for",
            Self::CommitAtomicReplacement => "atomically replace",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ErrorCategory {
    Success,
    Content,
    Usage,
    Operational,
    #[cfg(any(feature = "svg", feature = "ascii"))]
    Interrupted,
}

#[cfg(feature = "ascii")]
impl ErrorCategory {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Content | Self::Interrupted => "content",
            Self::Usage => "usage",
            Self::Operational => "operational",
        }
    }
}

#[cfg(feature = "ascii")]
pub(crate) const ASCII_ERROR_REPORT_SCHEMA_VERSION: u16 = 1;

#[cfg(feature = "ascii")]
#[derive(Debug, Serialize)]
pub(crate) struct AsciiErrorReport {
    schema_version: u16,
    kind: &'static str,
    encoding: &'static str,
    error: AsciiErrorReportBody,
}

#[cfg(feature = "ascii")]
#[derive(Debug, Serialize)]
struct AsciiErrorReportBody {
    code: String,
    category: &'static str,
    message: String,
    details: AsciiErrorReportDetails,
}

#[cfg(feature = "ascii")]
#[derive(Debug, Default, Serialize)]
struct AsciiErrorReportDetails {
    span: Option<AsciiErrorReportSpan>,
    span_kind: Option<&'static str>,
    field: Option<String>,
    diagram_type: Option<String>,
    requested_max_width: Option<usize>,
    actual_width: Option<usize>,
    width_profile: Option<String>,
    fallback_reason: Option<String>,
    resource_limit: Option<AsciiErrorReportResourceLimit>,
}

#[cfg(feature = "ascii")]
#[derive(Debug, Serialize)]
struct AsciiErrorReportSpan {
    start: usize,
    end: usize,
}

#[cfg(feature = "ascii")]
#[derive(Debug, Serialize)]
struct AsciiErrorReportResourceLimit {
    id: &'static str,
    phase: &'static str,
    actual: u64,
    maximum: u64,
    cause: &'static str,
    profile: Option<&'static str>,
}

#[cfg(feature = "ascii")]
#[derive(Debug)]
pub(crate) struct AsciiResourceError {
    details: merman::render::ResourceLimitExceeded,
    profile: merman::model::resources::ResourceProfile,
}

#[cfg(feature = "ascii")]
impl std::fmt::Display for AsciiResourceError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let label =
            if merman::ascii::AsciiResourceLimitId::from_stable_id(self.details.id).is_some() {
                "ASCII resource limit"
            } else {
                "resource limit"
            };
        write!(
            formatter,
            "{label} `{}` exceeded during `{}`: actual {}, maximum {} (profile `{}`)",
            self.details.id,
            self.details.phase,
            self.details.actual,
            self.details.maximum,
            self.profile.id(),
        )?;
        if self.details.cause == merman::render::ResourceLimitCause::ArithmeticOverflow {
            write!(
                formatter,
                " (cause `{}`)\nhelp: simplify the diagram; increasing a policy budget cannot remove an arithmetic overflow guard",
                self.details.cause,
            )?;
        } else {
            write!(
                formatter,
                "\nhelp: simplify the diagram or increase this budget with --resource-limit {}=COUNT above {}; actual is the first rejected charge, not the total required",
                self.details.id, self.details.maximum,
            )?;
            formatter.write_str(
                "\nhelp: for trusted input, --resource-profile unbounded-for-trusted-input removes all policy budgets while retaining hard guards; pair it with --operation-timeout-ms 30000 for a cooperative 30-second deadline",
            )?;
        }
        Ok(())
    }
}

#[cfg(feature = "native-fonts")]
#[derive(Debug)]
pub(crate) enum FontBudgetActivity {
    Load(Option<PathBuf>),
    Measure,
    Paint,
}

#[cfg(feature = "native-fonts")]
impl std::fmt::Display for FontBudgetActivity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Load(Some(path)) => write!(f, "loading fonts from {path:?}"),
            Self::Load(None) => f.write_str("loading the supplied fonts"),
            Self::Measure => f.write_str("measuring diagram text"),
            Self::Paint => f.write_str("painting text"),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum CliError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Diagnostic(Box<merman::TerminalDiagnostic>),
    #[error("{0}")]
    Render(Box<merman::RenderError>),
    #[cfg(feature = "svg")]
    #[error("{source}\nhelp: {hint}")]
    RenderWithHelp {
        source: Box<merman::RenderError>,
        hint: String,
    },
    #[cfg(feature = "svg")]
    #[error(
        "{0}\nhelp: retry with --native-math-fallback source-text to show the formula source or --native-math-fallback drop to omit the formula."
    )]
    NativeMathFallbackRequired(Box<merman::RenderError>),
    #[cfg(feature = "svg")]
    #[error(
        "{source}\nhelp: set {option} or simplify the input. The reported usage is the first rejected total."
    )]
    GraphicalResourceLimit {
        source: Box<merman::render::ResourceLimitExceeded>,
        option: String,
    },
    #[cfg(feature = "native-fonts")]
    #[error(
        "native font data exceeded the {budget} budget while {activity}. The requested fonts need at least {actual} bytes in total.\nhelp: {hint}",
        budget = font_budget_size(*maximum),
        hint = font_budget_hint(*actual, *maximum)
    )]
    NativeFontByteLimit {
        activity: FontBudgetActivity,
        actual: u64,
        maximum: u64,
    },
    #[cfg(feature = "native-fonts")]
    #[error("{0}")]
    NativeFontOperational(String),
    #[cfg(feature = "native-fonts")]
    #[error(
        "{source}\nhelp: {hint}",
        hint = font_discovery_limit_hint(*resource, *used_platform)
    )]
    NativeFontDiscoveryLimit {
        source: Box<dyn std::error::Error + Send + Sync>,
        resource: Option<&'static str>,
        used_platform: bool,
    },
    #[cfg(feature = "native-fonts")]
    #[error(
        "native font measurement budget (`native_font_measurements`) exhausted: actual={actual} maximum={maximum}\nhelp: simplify the diagram or retry with --font-max-measurements {suggested}. Actual counts the first rejected probe. Render resource profiles do not change this limit.",
        suggested = retry_budget(*actual, merman::svg::export::NativeFontLimits::default().max_measurements as u64).min(usize::MAX as u64)
    )]
    NativeFontMeasurementLimit { actual: u64, maximum: u64 },
    #[cfg(feature = "jpeg")]
    #[error(
        "JPEG does not support transparent backgrounds; use --format png or an opaque --background color (e.g. white)"
    )]
    JpegTransparentBackground,
    #[cfg(feature = "ascii")]
    #[error("{0}")]
    Ascii(Box<merman::ascii::AsciiDiagnostic>),
    #[cfg(feature = "ascii")]
    #[error("{0}")]
    AsciiResource(Box<AsciiResourceError>),
    #[cfg(feature = "ascii")]
    #[error(
        "--ascii-report requires plain output; use `--ascii-color plain` or `--ascii-color auto`"
    )]
    AsciiReportRequiresPlain,
    #[cfg(feature = "network-icons")]
    #[error("{0}")]
    Network(Box<merman_icon_fetch::NetworkError>),
    #[cfg(any(test, feature = "svg", feature = "ascii"))]
    #[error("{0}{help}", help = resource_ledger_help(.0))]
    Resource(Box<crate::resources::ResourceLedgerError>),
    #[cfg(feature = "markdown")]
    #[error("{0}")]
    Transaction(Box<merman_fs_tx::engine::TransactionError>),
    #[error("stdout closed before output finished")]
    BrokenStdoutPipe,
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("failed to serialize JSON output: {0}")]
    JsonOutput(serde_json::Error),
    #[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
    #[error("failed to {operation} {path:?}: {source}")]
    File {
        operation: FileOperation,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to write {stream}: {source}")]
    Stream {
        stream: &'static str,
        #[source]
        source: std::io::Error,
    },
    #[error("No Mermaid diagram detected")]
    NoDiagram,
    #[error("{error}{help}", help = Self::input_limit_help(error))]
    Input {
        role: InputRole,
        #[source]
        error: Box<InputReadError>,
    },
    #[error("no input was provided to `{command}`")]
    MissingInput { command: &'static str },
    #[error("{0}")]
    InvalidInput(String),
    #[cfg(any(
        feature = "icons",
        feature = "rustdoc",
        feature = "png",
        feature = "jpeg",
        feature = "pdf"
    ))]
    #[error("internal error: {0}")]
    Internal(String),
    #[cfg(feature = "rustdoc")]
    #[error("invalid Rustdoc configuration {path:?} at {location}: {source}")]
    RustdocConfig {
        path: PathBuf,
        location: String,
        #[source]
        source: Box<CliError>,
    },
    #[cfg(feature = "rustdoc")]
    #[error("Rustdoc source {path:?} at line {line}, column {column}: {message}")]
    RustdocContent {
        path: PathBuf,
        line: usize,
        column: usize,
        message: String,
    },
    #[cfg(feature = "rustdoc")]
    #[error("Rustdoc source {path:?} at line {line}, column {column}: {source}")]
    RustdocInput {
        path: PathBuf,
        line: usize,
        column: usize,
        #[source]
        source: Box<CliError>,
    },
    #[cfg(feature = "rustdoc")]
    #[error("invalid Rustdoc receipt {path:?}: {reason}")]
    RustdocReceipt { path: PathBuf, reason: String },
    #[cfg(feature = "rustdoc")]
    #[error("Rustdoc output is stale at {path:?}: {reason}")]
    RustdocStale { path: PathBuf, reason: String },
    #[cfg(feature = "rustdoc")]
    #[error("{}\nhelp: run 'merman-cli rustdoc build'", JoinedDiagnostics(.0))]
    RustdocStaleBundle(Vec<CliError>),
    #[cfg(feature = "rustdoc")]
    #[error(
        "Rustdoc chart {index} in {path:?} at line {line}, column {column}: {context}: {rendered_source}"
    )]
    RustdocChart {
        path: PathBuf,
        index: usize,
        line: usize,
        column: usize,
        context: std::sync::Arc<str>,
        rendered_source: std::sync::Arc<str>,
        source: std::sync::Arc<CliError>,
    },
    #[cfg(feature = "markdown")]
    #[error("{}", JoinedDiagnostics(.0))]
    ChartFailures(Vec<CliError>),
    #[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
    #[error("{0}")]
    InvalidOutput(String),
    #[cfg(feature = "fixes")]
    #[error("refusing to overwrite concurrently modified source {path:?}: {reason}")]
    ConcurrentModification { path: PathBuf, reason: String },
    #[cfg(feature = "fixes")]
    #[error("invalid diagnostic fix plan: {0}")]
    InvalidFixPlan(String),
    #[cfg(feature = "fixes")]
    #[error("{0}")]
    AnalysisResourceLimit(String),
    #[cfg(feature = "markdown")]
    #[error("Markdown chart {index} at line {line}, column {column}: {source}")]
    MarkdownChart {
        index: u64,
        line: usize,
        column: usize,
        #[source]
        source: Box<CliError>,
    },
}

#[cfg(feature = "svg")]
fn native_math_unavailable(error: &merman::RenderError) -> bool {
    let merman::RenderError::Svg(merman::svg::RenderError::SvgPostprocess { pass, message }) =
        error
    else {
        return false;
    };
    match pass.as_str() {
        "prepared-math-projection" => {
            matches!(
                message.as_str(),
                "browser-only math has no renderer-owned native projection"
                    | "prepared-math occurrence is marked native-unavailable"
            ) || message.starts_with("native projection is unavailable for ")
        }
        "prepared-math-terminal-receipt" => {
            message == "prepared-math occurrence is marked native-unavailable"
        }
        _ => false,
    }
}

#[cfg(feature = "markdown")]
struct JoinedDiagnostics<'a>(&'a [CliError]);

#[cfg(feature = "markdown")]
impl std::fmt::Display for JoinedDiagnostics<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (index, error) in self.0.iter().enumerate() {
            if index > 0 {
                formatter.write_str("\n")?;
            }
            write!(formatter, "{error}")?;
        }
        Ok(())
    }
}

#[cfg(any(test, feature = "svg", feature = "ascii"))]
fn resource_ledger_help(error: &crate::resources::ResourceLedgerError) -> String {
    use crate::resources::{CliResourceLimitId, ResourceLedgerError};

    let ResourceLedgerError::LimitExceeded {
        limit, actual, max, ..
    } = *error
    else {
        return String::new();
    };
    if actual <= max
        || CliResourceLimitId::from_stable_id(limit)
            .is_none_or(|id| id.descriptor().hard_cap.is_some_and(|cap| actual > cap))
    {
        return String::new();
    }
    format!(
        "\nhelp: set --resource-limit {limit}={actual} or reduce the workload. The reported usage is the first rejected total."
    )
}

impl From<merman::Error> for CliError {
    fn from(error: merman::Error) -> Self {
        Self::Diagnostic(Box::new(merman::TerminalDiagnostic::from(error)))
    }
}

#[cfg(feature = "network-icons")]
impl From<merman_icon_fetch::NetworkError> for CliError {
    fn from(error: merman_icon_fetch::NetworkError) -> Self {
        Self::Network(Box::new(error))
    }
}

#[cfg(any(test, feature = "svg", feature = "ascii"))]
impl From<crate::resources::ResourceLedgerError> for CliError {
    fn from(error: crate::resources::ResourceLedgerError) -> Self {
        Self::Resource(Box::new(error))
    }
}

#[cfg(feature = "markdown")]
impl From<merman_fs_tx::engine::TransactionError> for CliError {
    fn from(error: merman_fs_tx::engine::TransactionError) -> Self {
        Self::Transaction(Box::new(error))
    }
}

#[cfg(feature = "markdown")]
impl From<merman_fs_tx::identity::RootVerificationError> for CliError {
    fn from(error: merman_fs_tx::identity::RootVerificationError) -> Self {
        match error {
            merman_fs_tx::identity::RootVerificationError::Io { path, source } => {
                Self::file(FileOperation::VerifyPublication, path, source)
            }
            merman_fs_tx::identity::RootVerificationError::IdentityChanged { path } => Self::file(
                FileOperation::VerifyPublication,
                path,
                std::io::Error::other("output directory identity changed after local preflight"),
            ),
            merman_fs_tx::identity::RootVerificationError::DifferentFilesystem { path, root } => {
                Self::InvalidOutput(format!(
                    "transaction path {} is on a different filesystem than root {}",
                    safe_path(&path),
                    safe_path(&root)
                ))
            }
        }
    }
}

#[cfg(feature = "native-fonts")]
fn font_budget_size(bytes: u64) -> String {
    const MIB: u64 = 1024 * 1024;
    if bytes >= MIB && bytes.is_multiple_of(MIB) {
        format!("{} MiB", bytes / MIB)
    } else {
        format!("{bytes}-byte")
    }
}

#[cfg(feature = "native-fonts")]
fn font_budget_hint(actual: u64, maximum: u64) -> String {
    const MIB: u64 = 1024 * 1024;
    if actual > usize::MAX as u64 || actual <= maximum {
        return "select fewer or smaller fonts to fit this target's address space".to_owned();
    }
    let suggested = retry_budget(actual, MIB).min(usize::MAX as u64);
    let size = if suggested.is_multiple_of(MIB) {
        format!("{}MiB", suggested / MIB)
    } else {
        suggested.to_string()
    };
    format!("retry with --font-max-bytes {size} or select fewer or smaller fonts")
}

#[cfg(feature = "native-fonts")]
fn font_discovery_limit_hint(resource: Option<&str>, used_platform: bool) -> &'static str {
    if !used_platform
        && matches!(
            resource,
            Some(
                "system-cmap-bytes"
                    | "system-files"
                    | "system-scan-bytes"
                    | "system-font-faces"
                    | "system-directory-depth"
                    | "system-directory-entries"
                    | "system-discovery-bytes"
            )
        )
    {
        #[cfg(feature = "platform-system-font-query")]
        return "Retry with --font-system platform to query the OS font service on demand, or select fewer fonts with --font-file or --font-dir and --font-system off.";
        #[cfg(not(feature = "platform-system-font-query"))]
        return "Select fewer fonts with --font-file or --font-dir and --font-system off, or install platform discovery with `cargo install merman-cli --locked --features platform-system-font-default` or a prebuilt release archive.";
    }
    "Select fewer or smaller fonts with --font-file or --font-dir and use --font-system off to exclude system fonts."
}

#[cfg(feature = "svg")]
fn retry_budget(actual: u64, default: u64) -> u64 {
    let needed = actual.max(default);
    needed.checked_next_power_of_two().unwrap_or(needed)
}

#[cfg(feature = "svg")]
fn graphical_retry_option(limit: &merman::render::ResourceLimitExceeded) -> Option<String> {
    if limit.cause != merman::ResourceLimitCause::Ceiling || limit.actual <= limit.maximum {
        return None;
    }
    if let Some(id) = merman::svg::ResourceLimitId::from_stable_id(limit.id) {
        if !id.descriptor().overridable || limit.actual > usize::MAX as u64 {
            return None;
        }
        let default = limit
            .provenance
            .as_ref()
            .and_then(|p| p.profile)
            .and_then(|profile| merman::svg::RenderResourcePolicy::for_profile(profile).value(id));
        let size =
            retry_budget(limit.actual, default.unwrap_or_default() as u64).min(usize::MAX as u64);
        return Some(format!("--resource-limit {}={size}", limit.id));
    }
    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    {
        use merman::svg::export::*;
        let (flag, default) = match limit.id {
            MAX_ENCODED_OUTPUT_BYTES_RESOURCE_LIMIT_ID => {
                return Some(format!(
                    "--resource-limit max_scheduling_weight_bytes={}",
                    retry_budget(limit.actual, limit.maximum)
                ));
            }
            MAX_EMBEDDED_IMAGE_BYTES_RESOURCE_LIMIT_ID => (
                "--embedded-image-max-bytes",
                DEFAULT_MAX_EMBEDDED_IMAGE_BYTES,
            ),
            MAX_TOTAL_EMBEDDED_IMAGE_BYTES_RESOURCE_LIMIT_ID => (
                "--embedded-image-max-total-bytes",
                DEFAULT_MAX_TOTAL_EMBEDDED_IMAGE_BYTES,
            ),
            MAX_EMBEDDED_IMAGE_PIXELS_RESOURCE_LIMIT_ID => (
                "--embedded-image-max-pixels",
                DEFAULT_MAX_DECODED_IMAGE_PIXELS,
            ),
            MAX_TOTAL_EMBEDDED_IMAGE_PIXELS_RESOURCE_LIMIT_ID => (
                "--embedded-image-max-total-pixels",
                DEFAULT_MAX_TOTAL_DECODED_IMAGE_PIXELS,
            ),
            #[cfg(feature = "pdf")]
            MAX_PDF_FILTER_IMAGE_PIXELS_RESOURCE_LIMIT_ID => (
                "--pdf-max-filter-image-pixels",
                DEFAULT_MAX_PDF_FILTER_IMAGE_PIXELS,
            ),
            _ => return None,
        };
        Some(format!("{flag} {}", retry_budget(limit.actual, default)))
    }
    #[cfg(not(any(feature = "png", feature = "jpeg", feature = "pdf")))]
    None
}

impl From<merman::RenderError> for CliError {
    fn from(error: merman::RenderError) -> Self {
        match error {
            merman::RenderError::NoDiagram => Self::NoDiagram,
            merman::RenderError::Parse(error) => Self::Diagnostic(Box::new(error)),
            #[cfg(feature = "native-fonts")]
            merman::RenderError::ResourceLimitExceeded(limit)
                if limit.id == "native_font_bytes"
                    && limit.cause == merman::ResourceLimitCause::Ceiling =>
            {
                let activity = if limit.phase == "native-font-export" {
                    FontBudgetActivity::Paint
                } else {
                    FontBudgetActivity::Measure
                };
                Self::NativeFontByteLimit {
                    activity,
                    actual: limit.actual,
                    maximum: limit.maximum,
                }
            }
            #[cfg(feature = "native-fonts")]
            merman::RenderError::NativeFont(error) => {
                Self::native_font(error, FontBudgetActivity::Measure, false)
            }
            #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
            merman::RenderError::Export(merman::svg::export::ExportError::NativeFont(error)) => {
                Self::native_font(error, FontBudgetActivity::Paint, false)
            }
            #[cfg(feature = "jpeg")]
            merman::RenderError::Export(
                merman::svg::export::ExportError::JpegOpaqueMatteRequired,
            ) => Self::JpegTransparentBackground,
            #[cfg(any(feature = "png", feature = "jpeg"))]
            merman::RenderError::Export(merman::svg::export::ExportError::InvalidRasterMatte) => {
                Self::InvalidInput(
                    "invalid raster background color; use a CSS color such as white or #ffffff"
                        .to_owned(),
                )
            }
            #[cfg(feature = "native-fonts")]
            merman::RenderError::ResourceLimitExceeded(limit)
                if limit.id == "native_font_measurements"
                    && limit.cause == merman::ResourceLimitCause::Ceiling =>
            {
                Self::NativeFontMeasurementLimit {
                    actual: limit.actual,
                    maximum: limit.maximum,
                }
            }
            #[cfg(feature = "native-fonts")]
            merman::RenderError::ResourceLimitExceeded(limit)
                if limit.id == "native_font_resources" =>
            {
                let resource = limit.detail_resource();
                Self::NativeFontDiscoveryLimit {
                    source: Box::new(limit),
                    resource,
                    used_platform: false,
                }
            }
            other => Self::Render(Box::new(other)),
        }
    }
}

impl CliError {
    #[cfg(feature = "native-fonts")]
    pub(crate) fn native_font(
        error: merman::svg::export::NativeFontError,
        activity: FontBudgetActivity,
        used_platform: bool,
    ) -> Self {
        use merman::model::OperationLedgerError;
        use merman::svg::export::{NativeFontError, NativeFontErrorKind};

        match (error.kind(), error) {
            (NativeFontErrorKind::ByteBudget, NativeFontError::Limit { actual, limit, .. }) => {
                Self::NativeFontByteLimit {
                    activity,
                    actual: actual as u64,
                    maximum: limit as u64,
                }
            }
            (
                NativeFontErrorKind::DiscoveryLimit,
                error @ NativeFontError::Limit { resource, .. },
            ) => Self::NativeFontDiscoveryLimit {
                source: Box::new(error),
                resource: Some(resource),
                used_platform,
            },
            (
                NativeFontErrorKind::Measurement,
                NativeFontError::Limit {
                    resource: "measurements",
                    actual,
                    limit,
                },
            ) => Self::NativeFontMeasurementLimit {
                actual: actual as u64,
                maximum: limit as u64,
            },
            (NativeFontErrorKind::SourceIo, NativeFontError::Source { path, message }) => {
                Self::NativeFontOperational(format!(
                    "font source {}: {}\nhelp: pass an existing readable TTF/OTF/TTC font file with --font-file or a font directory with --font-dir, or omit explicit font sources to use --font-system.",
                    safe_path(path),
                    merman::normalize_terminal_diagnostic(&message)
                ))
            }
            (NativeFontErrorKind::EmptyFontSet, error) => {
                let hint = if cfg!(feature = "system-fonts") {
                    "provide a usable font with --font-file or --font-dir, or enable system fonts with --font-system on"
                } else {
                    "provide a usable font with --font-file or --font-dir"
                };
                Self::NativeFontOperational(format!("{error}\nhelp: {hint}."))
            }
            (NativeFontErrorKind::PlatformUnavailable, error) => {
                let hint = if matches!(error, NativeFontError::PlatformDiscoveryUnavailable { .. })
                {
                    "Retry with --font-system bounded, or provide --font-file or --font-dir and use --font-system off."
                } else {
                    "Provide --font-file or --font-dir and use --font-system off."
                };
                Self::NativeFontOperational(format!("{error}\nhelp: {hint}"))
            }
            (_, NativeFontError::Operation(OperationLedgerError::Cancelled(cancelled))) => {
                Self::cancelled(cancelled)
            }
            (_, NativeFontError::Operation(error)) => {
                Self::NativeFontOperational(error.to_string())
            }
            (_, error) => Self::Render(Box::new(merman::RenderError::NativeFont(error))),
        }
    }

    #[cfg(feature = "native-fonts")]
    pub(crate) fn font_source_preflight(error: Self) -> Self {
        Self::NativeFontOperational(format!(
            "{error}\nhelp: pass an existing readable TTF/OTF/TTC font file with --font-file or a font directory with --font-dir, or omit explicit font sources to use --font-system."
        ))
    }

    #[cfg(any(feature = "svg", feature = "ascii"))]
    pub(crate) fn cancelled(cancelled: merman::OperationCancelled) -> Self {
        Self::Render(Box::new(merman::RenderError::Cancelled(cancelled)))
    }

    #[cfg(all(test, any(feature = "svg", feature = "ascii")))]
    pub(crate) fn as_cancelled(&self) -> Option<&merman::OperationCancelled> {
        match self {
            Self::Render(render) => match render.as_ref() {
                merman::RenderError::Cancelled(cancelled) => Some(cancelled),
                _ => None,
            },
            _ => None,
        }
    }

    #[cfg(feature = "svg")]
    pub(crate) fn with_graphical_limit_help(self) -> Self {
        let Self::Render(render) = self else {
            return self;
        };
        let merman::RenderError::ResourceLimitExceeded(source) = *render else {
            return Self::Render(render);
        };
        match graphical_retry_option(&source) {
            Some(option) => Self::GraphicalResourceLimit {
                source: Box::new(source),
                option,
            },
            None => Self::Render(Box::new(source.into())),
        }
    }

    #[cfg(feature = "svg")]
    pub(crate) fn with_render_help(self, cli_layout: Option<&str>, source: &str) -> Self {
        use merman::svg::{RenderError as SvgError, SvgOutputProfile};
        let Self::Render(source_err) = self else {
            return self;
        };
        let merman::RenderError::Svg(error) = source_err.as_ref() else {
            return Self::Render(source_err);
        };
        let normalized_cli = cli_layout.map(|value| value.trim().to_ascii_lowercase());
        let may_have_source_config = source.contains("---") || source.contains("%%");
        let cli_only_hint = "--layout sets an explicit site layout for every diagram. For mixed-family Markdown or documents, omit --layout or use --prefer-shoal.";
        let source_hint = "Check the diagram's frontmatter or init directive and site config. Remove the layout or scope it to a supported family.";
        let combined_hint = "--layout sets an explicit site layout for every diagram (omit --layout or use --prefer-shoal for mixed-family documents); also check the diagram's frontmatter or init directive and site config.";
        let cli_matches_backend = |actual: &str| {
            let actual = actual.trim().to_ascii_lowercase();
            normalized_cli.as_deref().is_some_and(|cli| {
                cli == actual
                    || (cli == "cytoscape" && actual == "cose-bilkent")
                    || (cli == "tree" && actual == "tidy-tree")
                    || (actual == "elk" && (cli == "flowchart-elk" || cli.starts_with("elk.")))
            })
        };
        let cli_matches_capability = |cap_id: &str| {
            let Some(cli) = normalized_cli.as_deref() else {
                return false;
            };
            match cap_id {
                "layout-shoal" => cli == "shoal",
                "layout-dagre" => cli == "dagre",
                "layout-elk" => cli == "elk" || cli == "flowchart-elk" || cli.starts_with("elk."),
                "layout-cytoscape" => cli == "cose-bilkent" || cli == "cytoscape",
                "layout-grid" => cli == "grid",
                "layout-layered" => cli == "layered",
                _ => false,
            }
        };
        let hint = match error {
            SvgError::UnsupportedLayoutBackend { backend, .. } => {
                if !cli_matches_backend(backend) {
                    source_hint.to_owned()
                } else if may_have_source_config {
                    combined_hint.to_owned()
                } else {
                    cli_only_hint.to_owned()
                }
            }
            SvgError::UnsupportedSvgOutputProfile {
                profile: SvgOutputProfile::NativeCompact, ..
            } => "Try --svg-profile auto or use classic SVG labels (look: classic and htmlLabels: false).".to_owned(),
            SvgError::MissingCapability { capability, .. } => {
                let mut hint = format!("Use a CLI build with the `{capability}` feature enabled.");
                if capability.id().starts_with("layout-") {
                    hint.push(' ');
                    if !cli_matches_capability(capability.id()) {
                        hint.push_str(source_hint);
                    } else if may_have_source_config {
                        hint.push_str(combined_hint);
                    } else {
                        hint.push_str(cli_only_hint);
                    }
                }
                hint
            }
            _ => return Self::Render(source_err),
        };
        Self::RenderWithHelp {
            source: source_err,
            hint,
        }
    }

    #[cfg(feature = "svg")]
    pub(crate) fn with_native_math_fallback_help(self) -> Self {
        match self {
            Self::Render(error) if native_math_unavailable(&error) => {
                Self::NativeMathFallbackRequired(error)
            }
            other => other,
        }
    }

    #[cfg(feature = "ascii")]
    pub(crate) fn ascii_resource(
        details: merman::render::ResourceLimitExceeded,
        profile: merman::model::resources::ResourceProfile,
    ) -> Self {
        Self::AsciiResource(Box::new(AsciiResourceError { details, profile }))
    }

    fn input_limit_help(error: &InputReadError) -> String {
        use crate::input::{IO_CHUNK_BYTES, ObservedSize};

        let InputReadError::LimitExceeded {
            actual, limit_id, ..
        } = error
        else {
            return String::new();
        };
        use crate::resources::CliResourceLimitId;

        let mut max_buffer = isize::MAX as u64;
        if let Some(id) = CliResourceLimitId::from_stable_id(limit_id) {
            if let Some(cap) = id.descriptor().hard_cap {
                if actual.bytes() > cap {
                    return String::new();
                }
                max_buffer = max_buffer.min(cap);
            }
        } else if !matches!(*limit_id, "max_source_bytes" | "max_svg_bytes") {
            return String::new();
        }
        if actual.bytes() > max_buffer {
            return "\nhelp: reduce the source size to fit this target's address space".to_owned();
        }
        let (size, note) = match *actual {
            ObservedSize::Exact(bytes) => (bytes, ""),
            ObservedSize::AtLeast(bytes) => (
                bytes
                    .max(IO_CHUNK_BYTES as u64)
                    .next_power_of_two()
                    .min(max_buffer),
                " The full input size is unknown. Use a larger value if the source exceeds this budget.",
            ),
        };
        format!(
            "\nhelp: set `--resource-limit {limit_id}={size}`, replacing any existing {limit_id} override.{note}"
        )
    }

    pub(crate) fn primary_input(error: InputReadError) -> Self {
        Self::Input {
            role: InputRole::Primary,
            error: Box::new(error),
        }
    }

    pub(crate) fn auxiliary_input(error: InputReadError) -> Self {
        Self::Input {
            role: InputRole::Auxiliary,
            error: Box::new(error),
        }
    }

    #[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
    pub(crate) fn file(
        operation: FileOperation,
        path: impl AsRef<Path>,
        source: std::io::Error,
    ) -> Self {
        Self::File {
            operation,
            path: path.as_ref().to_path_buf(),
            source,
        }
    }

    pub(crate) fn stream(stream: &'static str, source: std::io::Error) -> Self {
        if stream == "stdout" && source.kind() == std::io::ErrorKind::BrokenPipe {
            Self::BrokenStdoutPipe
        } else {
            Self::Stream { stream, source }
        }
    }

    pub(crate) fn json_output(error: serde_json::Error) -> Self {
        if error.io_error_kind() == Some(std::io::ErrorKind::BrokenPipe) {
            Self::BrokenStdoutPipe
        } else {
            Self::JsonOutput(error)
        }
    }

    #[cfg(feature = "ascii")]
    pub(crate) fn ascii_error_report(&self) -> AsciiErrorReport {
        let mut code = match self.category() {
            ErrorCategory::Success => "merman.cli.success",
            ErrorCategory::Content | ErrorCategory::Interrupted => "merman.cli.content_error",
            ErrorCategory::Usage => "merman.cli.invalid_request",
            ErrorCategory::Operational => "merman.cli.operational_error",
        }
        .to_string();
        let mut details = AsciiErrorReportDetails::default();

        match self {
            Self::Diagnostic(diagnostic) => {
                let terminal = diagnostic.terminal_diagnostic_details();
                code = terminal.code.clone();
                details = AsciiErrorReportDetails::from_terminal(terminal);
            }
            Self::Ascii(diagnostic) => {
                if let Some(terminal) = diagnostic.terminal_diagnostic_details() {
                    code = terminal.code.clone();
                    details = AsciiErrorReportDetails::from_terminal(terminal);
                } else {
                    code = "merman.ascii.render".to_string();
                }
            }
            Self::AsciiResource(resource) => {
                code = if merman::ascii::AsciiResourceLimitId::from_stable_id(resource.details.id)
                    .is_some()
                {
                    "merman.ascii.resource_limit"
                } else if merman::model::resources::InputResourceLimitId::from_stable_id(
                    resource.details.id,
                )
                .is_some()
                {
                    "merman.input.resource_limit"
                } else {
                    "merman.render.resource_limit"
                }
                .to_string();
                details.resource_limit = Some(AsciiErrorReportResourceLimit {
                    id: resource.details.id,
                    phase: resource.details.phase,
                    actual: resource.details.actual,
                    maximum: resource.details.maximum,
                    cause: resource.details.cause.as_str(),
                    profile: Some(resource.profile.id()),
                });
            }
            Self::Input { error, .. } => {
                if let InputReadError::LimitExceeded {
                    actual,
                    limit,
                    limit_id,
                    profile,
                    ..
                } = error.as_ref()
                {
                    code = "merman.input.resource_limit".to_string();
                    let actual = match actual {
                        crate::input::ObservedSize::Exact(bytes)
                        | crate::input::ObservedSize::AtLeast(bytes) => *bytes,
                    };
                    let phase =
                        merman::model::resources::InputResourceLimitId::from_stable_id(limit_id)
                            .map_or("input", |id| id.descriptor().phase.as_str());
                    details.resource_limit = Some(AsciiErrorReportResourceLimit {
                        id: limit_id,
                        phase,
                        actual,
                        maximum: *limit as u64,
                        cause: "ceiling",
                        profile: profile.map(merman::model::resources::ResourceProfile::id),
                    });
                }
            }
            Self::AsciiReportRequiresPlain => {
                code = "merman.cli.ascii_report.requires_plain".to_string();
                details.field = Some("ascii_color".to_string());
            }
            Self::NoDiagram => {
                code = "merman.parse.no_diagram_detected".to_string();
            }
            Self::MissingInput { .. } => {
                code = "merman.cli.missing_input".to_string();
                details.field = Some("input".to_string());
            }
            Self::InvalidInput(_) => {
                code = "merman.cli.invalid_input".to_string();
            }
            _ => {}
        }

        AsciiErrorReport {
            schema_version: ASCII_ERROR_REPORT_SCHEMA_VERSION,
            kind: "ascii_error",
            encoding: "plain",
            error: AsciiErrorReportBody {
                code,
                category: self.category().as_str(),
                message: merman::normalize_terminal_diagnostic(&self.to_string()),
                details,
            },
        }
    }

    #[cfg(feature = "rustdoc")]
    pub(crate) fn rustdoc_config(
        path: impl AsRef<Path>,
        location: impl Into<String>,
        source: CliError,
    ) -> Self {
        Self::RustdocConfig {
            path: path.as_ref().to_path_buf(),
            location: location.into(),
            source: Box::new(source),
        }
    }

    #[cfg(feature = "rustdoc")]
    pub(crate) fn rustdoc_content(
        path: impl AsRef<Path>,
        line: usize,
        column: usize,
        message: impl Into<String>,
    ) -> Self {
        Self::RustdocContent {
            path: path.as_ref().to_path_buf(),
            line,
            column,
            message: message.into(),
        }
    }

    #[cfg(feature = "rustdoc")]
    pub(crate) fn rustdoc_input(
        path: impl AsRef<Path>,
        line: usize,
        column: usize,
        source: CliError,
    ) -> Self {
        Self::RustdocInput {
            path: path.as_ref().to_path_buf(),
            line,
            column,
            source: Box::new(source),
        }
    }

    #[cfg(feature = "rustdoc")]
    pub(crate) fn rustdoc_receipt(path: impl AsRef<Path>, reason: impl Into<String>) -> Self {
        Self::RustdocReceipt {
            path: path.as_ref().to_path_buf(),
            reason: reason.into(),
        }
    }

    #[cfg(feature = "rustdoc")]
    pub(crate) fn rustdoc_stale(path: impl AsRef<Path>, reason: impl Into<String>) -> Self {
        Self::RustdocStale {
            path: path.as_ref().to_path_buf(),
            reason: reason.into(),
        }
    }

    #[cfg(feature = "markdown")]
    pub(crate) fn markdown_chart(
        index: u64,
        location: crate::markdown::MarkdownFenceLocation,
        source: CliError,
    ) -> Self {
        Self::MarkdownChart {
            index,
            line: location.line,
            column: location.column,
            source: Box::new(source),
        }
    }

    pub(crate) fn exit_code(&self) -> ExitCode {
        match self.category() {
            ErrorCategory::Success => ExitCode::SUCCESS,
            ErrorCategory::Content => ExitCode::from(1),
            ErrorCategory::Usage => ExitCode::from(2),
            ErrorCategory::Operational => ExitCode::from(3),
            #[cfg(any(feature = "svg", feature = "ascii"))]
            ErrorCategory::Interrupted => ExitCode::from(crate::operation::SIGINT_EXIT_CODE),
        }
    }

    fn category(&self) -> ErrorCategory {
        match self {
            Self::InvalidInput(_) | Self::Json(_) | Self::MissingInput { .. } => {
                ErrorCategory::Usage
            }
            #[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
            Self::InvalidOutput(_) => ErrorCategory::Usage,
            Self::Io(_) | Self::JsonOutput(_) | Self::Stream { .. } => ErrorCategory::Operational,
            #[cfg(any(
                feature = "icons",
                feature = "rustdoc",
                feature = "png",
                feature = "jpeg",
                feature = "pdf"
            ))]
            Self::Internal(_) => ErrorCategory::Operational,
            #[cfg(feature = "rustdoc")]
            Self::RustdocConfig { source, .. } => source.category(),
            #[cfg(feature = "rustdoc")]
            Self::RustdocContent { .. } => ErrorCategory::Content,
            #[cfg(feature = "rustdoc")]
            Self::RustdocInput { source, .. } => source.category(),
            #[cfg(feature = "rustdoc")]
            Self::RustdocReceipt { .. } => ErrorCategory::Operational,
            #[cfg(feature = "rustdoc")]
            Self::RustdocStale { .. } | Self::RustdocStaleBundle(_) => ErrorCategory::Content,
            #[cfg(feature = "rustdoc")]
            Self::RustdocChart { source, .. } => source.category(),
            #[cfg(feature = "markdown")]
            Self::ChartFailures(errors) => errors
                .iter()
                .map(Self::category)
                .max()
                .unwrap_or(ErrorCategory::Content),
            #[cfg(feature = "markdown")]
            Self::Transaction(_) => ErrorCategory::Operational,
            #[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
            Self::File { .. } => ErrorCategory::Operational,
            #[cfg(feature = "fixes")]
            Self::ConcurrentModification { .. } => ErrorCategory::Operational,
            #[cfg(feature = "fixes")]
            Self::InvalidFixPlan(_) | Self::AnalysisResourceLimit(_) => ErrorCategory::Content,
            #[cfg(feature = "markdown")]
            Self::MarkdownChart { source, .. } => source.category(),
            Self::Input { error, .. } if error.is_operational() => ErrorCategory::Operational,
            #[cfg(feature = "network-icons")]
            Self::Network(error) if error.is_operational() => ErrorCategory::Operational,
            Self::Input {
                role: InputRole::Primary,
                error,
            } if matches!(
                error.as_ref(),
                InputReadError::LimitExceeded { .. } | InputReadError::InvalidUtf8 { .. }
            ) =>
            {
                ErrorCategory::Content
            }
            Self::Input { .. } => ErrorCategory::Usage,
            #[cfg(feature = "network-icons")]
            Self::Network(_) => ErrorCategory::Usage,
            Self::BrokenStdoutPipe => ErrorCategory::Success,
            Self::Diagnostic(_) | Self::NoDiagram => ErrorCategory::Content,
            #[cfg(feature = "ascii")]
            Self::Ascii(_) | Self::AsciiResource(_) => ErrorCategory::Content,
            #[cfg(feature = "ascii")]
            Self::AsciiReportRequiresPlain => ErrorCategory::Usage,
            #[cfg(any(test, feature = "svg", feature = "ascii"))]
            Self::Resource(_) => ErrorCategory::Content,
            #[cfg(any(feature = "svg", feature = "ascii"))]
            Self::Render(render) if matches!(render.as_ref(), merman::RenderError::Cancelled(cancelled) if cancelled.reason == merman::CancelReason::Requested) => {
                ErrorCategory::Interrupted
            }
            Self::Render(_) => ErrorCategory::Content,
            #[cfg(feature = "svg")]
            Self::GraphicalResourceLimit { .. }
            | Self::NativeMathFallbackRequired(_)
            | Self::RenderWithHelp { .. } => ErrorCategory::Content,
            #[cfg(feature = "native-fonts")]
            Self::NativeFontByteLimit {
                activity: FontBudgetActivity::Load(_),
                ..
            } => ErrorCategory::Operational,
            #[cfg(feature = "native-fonts")]
            Self::NativeFontByteLimit { .. } => ErrorCategory::Content,
            #[cfg(feature = "native-fonts")]
            Self::NativeFontDiscoveryLimit { .. } | Self::NativeFontOperational(_) => {
                ErrorCategory::Operational
            }
            #[cfg(feature = "native-fonts")]
            Self::NativeFontMeasurementLimit { .. } => ErrorCategory::Content,
            #[cfg(feature = "jpeg")]
            Self::JpegTransparentBackground => ErrorCategory::Usage,
        }
    }

    pub(crate) fn is_broken_stdout_pipe(&self) -> bool {
        matches!(self, Self::BrokenStdoutPipe)
    }

    pub(crate) fn missing_input_command(&self) -> Option<&'static str> {
        match self {
            Self::MissingInput { command } => Some(command),
            _ => None,
        }
    }
}

#[cfg(feature = "ascii")]
impl AsciiErrorReportDetails {
    fn from_terminal(details: merman::TerminalDiagnosticDetails) -> Self {
        Self {
            span: details.span.map(|span| AsciiErrorReportSpan {
                start: span.start,
                end: span.end,
            }),
            span_kind: details.span_kind.map(|kind| match kind {
                merman::ParseDiagnosticSpanKind::Exact => "exact",
                merman::ParseDiagnosticSpanKind::InsertionPoint => "insertion_point",
                merman::ParseDiagnosticSpanKind::Fallback => "fallback",
            }),
            field: details.field,
            diagram_type: details.diagram_type,
            requested_max_width: details.requested_max_width,
            actual_width: details.actual_width,
            width_profile: details.width_profile,
            fallback_reason: details.fallback_reason,
            resource_limit: None,
        }
    }
}

pub(crate) fn safe_path(path: impl AsRef<Path>) -> String {
    format!("{:?}", path.as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "svg")]
    #[test]
    fn missing_layout_help_preserves_the_diagnostic_and_uses_the_option_origin() {
        for (cli_layout, source, expect_cli, expect_source) in [
            (None, "flowchart-elk\nA-->B", false, true),
            (Some("elk"), "flowchart TD\nA-->B", true, false),
            (
                Some("dagre"),
                "---\nconfig:\n  layout: elk\n---\nflowchart TD\nA-->B",
                false,
                true,
            ),
            (
                Some("elk"),
                "---\nconfig:\n  layout: elk\n---\nflowchart TD\nA-->B",
                true,
                true,
            ),
        ] {
            let error = CliError::from(merman::RenderError::Svg(
                merman::svg::RenderError::MissingCapability {
                    capability: merman::svg::RenderCapability::LayoutElk,
                    diagram_type: "flowchart-elk".into(),
                },
            ));
            let original = error.to_string();
            let code = error.exit_code();
            let helped = error.with_render_help(cli_layout, source);
            assert_eq!(code, helped.exit_code());
            let message = helped.to_string();
            let (diagnostic, hint) = message.split_once("\nhelp: ").unwrap();
            assert_eq!(diagnostic, original);
            assert!(hint.contains("`layout-elk`"));
            assert_eq!(hint.contains("omit --layout"), expect_cli);
            assert_eq!(hint.contains("frontmatter"), expect_source);
        }
    }

    #[cfg(feature = "svg")]
    #[test]
    fn native_math_fallback_hint_requires_command_opt_in() {
        let render_error = || {
            merman::RenderError::Svg(merman::svg::RenderError::SvgPostprocess {
                pass: "prepared-math-projection".into(),
                message: "prepared-math occurrence is marked native-unavailable".into(),
            })
        };
        let rustdoc = CliError::from(render_error()).with_graphical_limit_help();
        assert!(!rustdoc.to_string().contains("--native-math-fallback"));
        let render = CliError::from(render_error())
            .with_graphical_limit_help()
            .with_native_math_fallback_help();
        let message = render.to_string();
        assert!(message.contains("--native-math-fallback source-text"));
        assert!(message.contains("--native-math-fallback drop"));
        assert_eq!(render.exit_code(), rustdoc.exit_code());
    }

    #[test]
    fn cli_error_fits_clippy_result_size_budget() {
        assert!(
            std::mem::size_of::<CliError>() <= 128,
            "CliError grew to {} bytes",
            std::mem::size_of::<CliError>()
        );
    }

    #[test]
    fn safe_paths_escape_terminal_control_characters() {
        let rendered = safe_path(Path::new("line\nname\u{1b}[31m.svg"));
        assert!(!rendered.contains('\n'));
        assert!(!rendered.contains('\u{1b}'));
        assert!(rendered.contains("\\n"));
        assert!(rendered.contains("\\u{1b}"));
    }

    #[cfg(all(feature = "ascii", feature = "diagram-flowchart"))]
    #[test]
    fn ascii_arithmetic_overflow_does_not_suggest_disabling_policy_budgets() {
        let error = merman::Renderer::new()
            .render(merman::RenderRequest::ascii(
                "flowchart LR\nA --> B",
                merman::OperationControl::new(),
                merman::AsciiRequest {
                    resources: merman::ascii::AsciiResourcePolicy::default()
                        .with_limit(merman::ascii::AsciiResourceLimitId::MaxLayoutWorkUnits, 1)
                        .expect("valid work budget"),
                    ..Default::default()
                },
            ))
            .expect_err("one work unit cannot render this graph");
        let merman::RenderError::ResourceLimitExceeded(mut details) = error else {
            panic!("expected a resource descriptor");
        };
        details.cause = merman::render::ResourceLimitCause::ArithmeticOverflow;
        let error = CliError::ascii_resource(
            details,
            merman::model::resources::ResourceProfile::TrustedNative,
        );
        let message = error.to_string();
        assert!(message.contains("arithmetic_overflow"), "{message}");
        assert!(message.contains("simplify the diagram"), "{message}");
        assert!(!message.contains("--resource-limit"), "{message}");
        assert!(!message.contains("--resource-profile"), "{message}");
    }

    #[cfg(any(feature = "svg", feature = "ascii"))]
    #[test]
    fn requested_cancellation_has_the_sigint_exit_status() {
        let requested =
            CliError::from(merman::RenderError::Cancelled(merman::OperationCancelled {
                reason: merman::CancelReason::Requested,
                phase: merman::OperationPhase::Export,
            }));
        let timed_out =
            CliError::from(merman::RenderError::Cancelled(merman::OperationCancelled {
                reason: merman::CancelReason::DeadlineExceeded,
                phase: merman::OperationPhase::Admission,
            }));
        assert_eq!(requested.exit_code(), ExitCode::from(130));
        assert_eq!(timed_out.exit_code(), ExitCode::from(1));
        #[cfg(feature = "ascii")]
        {
            let report = requested.ascii_error_report();
            assert_eq!(report.error.category, "content");
            assert_eq!(report.error.code, "merman.cli.content_error");
        }
    }

    #[cfg(feature = "native-fonts")]
    #[test]
    fn native_font_cancellation_exit_status_tracks_reason() {
        use merman::svg::export::NativeFontError;
        use merman::{CancelReason, OperationCancelled, OperationPhase, RenderError};

        for (reason, status) in [
            (CancelReason::Requested, 130),
            (CancelReason::DeadlineExceeded, 1),
        ] {
            let cancelled = OperationCancelled {
                phase: OperationPhase::Layout,
                reason,
            };
            let font_error = NativeFontError::Operation(cancelled.into());
            for error in [
                #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
                RenderError::from(merman::svg::export::ExportError::from(font_error.clone())),
                RenderError::NativeFont(font_error),
            ] {
                let error = CliError::from(error);
                assert_eq!(error.exit_code(), ExitCode::from(status));
                assert_eq!(error.to_string(), cancelled.to_string());
            }
        }
    }

    #[cfg(any(feature = "svg", feature = "ascii"))]
    #[test]
    fn parser_and_render_errors_use_terminal_safe_diagnostics() {
        let parser_error = merman::Error::diagram_parse_fallback("flow\u{1b}", "bad\u{7}input");
        let direct = CliError::from(parser_error);
        let rendered = CliError::from(merman::RenderError::from(
            merman::Error::diagram_parse_fallback("state\u{1b}", "bad\u{7}input"),
        ));

        for error in [direct, rendered] {
            let message = error.to_string();
            assert!(!message.contains('\u{1b}'));
            assert!(!message.contains('\u{7}'));
            assert!(message.contains("\\u{1B}"));
            assert!(message.contains("\\u{7}"));
            assert_eq!(error.category(), ErrorCategory::Content);
        }
    }

    #[cfg(all(
        feature = "native-fonts",
        any(feature = "png", feature = "jpeg", feature = "pdf")
    ))]
    #[test]
    fn export_native_font_discovery_limit_preserves_exit_code_and_help() {
        use merman::RenderError;
        use merman::svg::export::{ExportError, NativeFontError};

        let render_error = RenderError::from(ExportError::from(NativeFontError::Limit {
            resource: "system-cmap-bytes",
            actual: 2,
            limit: 1,
        }));
        assert!(matches!(
            render_error,
            RenderError::ResourceLimitExceeded(ref limit)
                if limit.id == "native_font_resources"
                    && limit.detail_resource() == Some("system-cmap-bytes")
        ));
        let cli_error = CliError::from(render_error);
        assert_eq!(cli_error.exit_code(), ExitCode::from(3));
        let rendered = cli_error.to_string();
        assert!(rendered.contains("\nhelp: "), "{rendered}");
        assert!(rendered.contains("--font-file"), "{rendered}");
    }
}
