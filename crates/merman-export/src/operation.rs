//! Export diagnostics, terminal resource state, and backend execution.

use merman_model::{
    OperationCancelled, OperationControl, OperationLedgerError, OperationPhase,
    OperationResourceDomain, OperationResourceLimitExceeded, OperationResourceProvenance,
};

#[cfg(feature = "pdf")]
use crate::MAX_PDF_FILTER_IMAGE_PIXELS_RESOURCE_LIMIT_ID;
#[cfg(feature = "native-fonts")]
use crate::NativeFontError;
use crate::{
    MAX_EMBEDDED_IMAGE_BYTES_RESOURCE_LIMIT_ID, MAX_EMBEDDED_IMAGE_PIXELS_RESOURCE_LIMIT_ID,
    MAX_NESTED_SVG_IMAGES_RESOURCE_LIMIT_ID,
    MAX_SVG_CONVERSION_FILTER_PRIMITIVES_PER_FILTER_RESOURCE_LIMIT_ID,
    MAX_SVG_CONVERSION_ISOLATION_DEPTH_RESOURCE_LIMIT_ID,
    MAX_SVG_CONVERSION_SUBROOTS_RESOURCE_LIMIT_ID,
    MAX_TOTAL_EMBEDDED_IMAGE_BYTES_RESOURCE_LIMIT_ID,
    MAX_TOTAL_EMBEDDED_IMAGE_PIXELS_RESOURCE_LIMIT_ID,
    MAX_TOTAL_SVG_CONVERSION_FILTER_PRIMITIVES_RESOURCE_LIMIT_ID,
};

/// Error returned by native SVG export backends (Outlined SVG, PNG, JPEG, and PDF).
#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    /// Native font loading, discovery, or shaping failure.
    #[cfg(feature = "native-fonts")]
    #[error(transparent)]
    NativeFont(#[from] NativeFontError),
    /// The operation was cancelled or exceeded its deadline.
    #[error(transparent)]
    Cancelled(#[from] OperationCancelled),
    /// Parsing the validated SVG into a `usvg` tree failed (sanitized backend cause).
    #[error("failed to parse SVG: {0}")]
    SvgParse(String),
    /// Computing the root SVG document dimensions from the parsed tree failed.
    #[error("failed to set SVG Document size from tree")]
    SvgDocSize,
    /// Allocating the target raster pixmap buffer failed.
    #[error("failed to allocate pixmap for raster rendering")]
    PixmapAlloc,
    /// Requested raster scale was non-finite or not strictly positive.
    #[error("invalid raster scale; expected a finite positive number")]
    InvalidScale,
    /// Export sizing, precision, or viewport option violated an API constraint.
    #[error("invalid SVG export sizing option: {0}")]
    InvalidSizing(&'static str),
    /// PNG encoding failed (sanitized backend cause).
    #[error("failed to encode PNG: {0}")]
    PngEncode(String),
    /// Requested raster matte background color could not be parsed as a CSS color.
    #[error("invalid raster background color")]
    InvalidRasterMatte,
    /// JPEG export requires an opaque matte color because JPEG has no alpha channel.
    #[error("JPG rendering requires an opaque background color (e.g. white)")]
    JpegOpaqueMatteRequired,
    /// JPEG encoding failed (sanitized backend cause).
    #[error("failed to encode JPG: {0}")]
    JpegEncode(String),
    /// Raster dimensions exceeded the 65,535-pixel JPEG encoder limit.
    #[error("JPG dimensions exceed the 65535-pixel encoder limit")]
    JpegDimensionLimit,
    /// PDF conversion or encoding failed (sanitized backend cause).
    #[error("failed to convert SVG to PDF: {0}")]
    PdfConvert(String),
    /// Requested PDF page background paint could not be parsed as a CSS color.
    #[error("invalid PDF page paint color")]
    InvalidPdfPagePaint,
    /// Requested outlined-SVG matte color could not be parsed as a CSS color.
    #[cfg(feature = "outlined-svg")]
    #[error("invalid outlined SVG matte background color")]
    InvalidOutlinedSvgMatte,
    /// Neither the retained font catalog nor host font policy provided a usable font source.
    #[error("retained font catalog and host font-source policy have no usable source")]
    FontSourceUnavailable,
    /// Process-global system font discovery failed.
    #[cfg(all(
        feature = "system-fonts",
        not(feature = "native-fonts"),
        not(target_family = "wasm")
    ))]
    #[error("system font discovery failed: {0}")]
    SystemFontDiscovery(String),
    /// An embedded image exceeded its decoded byte or pixel budget.
    #[error("embedded image resource limit exceeded: {limit_name} is {actual}, maximum is {max}")]
    EmbeddedImageLimit {
        /// Internal embedded-image limit field name.
        limit_name: &'static str,
        /// Observed byte or pixel count.
        actual: u64,
        /// Configured ceiling.
        max: u64,
    },
    /// Structural SVG conversion limits (filter primitives, isolation depth, subroots) were exceeded.
    #[error("SVG conversion resource limit exceeded: {limit_name} is {actual}, maximum is {max}")]
    SvgConversionLimit {
        /// Internal conversion limit identifier.
        limit_name: &'static str,
        /// Observed structural count or depth.
        actual: u64,
        /// Configured ceiling.
        max: u64,
    },
    /// Aggregate localized PDF filter image pixels exceeded the configured limit.
    #[cfg(feature = "pdf")]
    #[error(
        "PDF filter image resource limit exceeded: requested pixels are {actual}, maximum is {max}"
    )]
    PdfFilterImageLimit {
        /// Requested aggregate filter pixels.
        actual: u64,
        /// Configured ceiling.
        max: u64,
    },
    /// An operation-level export resource ceiling (such as encoded output bytes) was exceeded.
    #[error(
        "operation resource limit `{limit_id}` exceeded during {phase}: actual={actual} maximum={max}"
    )]
    ResourceLimitTerminal {
        /// Stable resource limit identifier.
        limit_id: &'static str,
        /// Export phase where the ceiling was reached.
        phase: &'static str,
        /// Observed resource consumption.
        actual: u64,
        /// Configured ceiling.
        max: u64,
    },
    /// Resource accounting overflowed representable integer bounds during export.
    #[error(
        "operation resource `{limit_id}` arithmetic overflow during {phase}: actual={actual} maximum={max}"
    )]
    ResourceArithmeticOverflow {
        /// Stable resource limit identifier.
        limit_id: &'static str,
        /// Export phase where overflow occurred.
        phase: &'static str,
        /// Observed value before saturation.
        actual: u64,
        /// Configured ceiling.
        max: u64,
    },
    #[doc(hidden)]
    #[error(transparent)]
    OperationResourceTerminal(OperationLedgerError),
    /// Spawning the dedicated large-stack recursive SVG backend worker thread failed.
    #[error("failed to start the recursive SVG backend worker")]
    BackendWorkerSpawn,
    /// The recursive SVG backend worker thread panicked during execution.
    #[error("the recursive SVG backend worker panicked")]
    BackendWorkerPanic,
}

/// Stable resource metadata for an export failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ExportResourceLimitDetails {
    /// Stable resource limit identifier (for example `"max_raster_pixels"`).
    pub limit_id: &'static str,
    /// Export phase in which the resource check tripped.
    pub phase: &'static str,
    /// Observed resource consumption.
    pub actual: u64,
    /// Configured resource ceiling.
    pub max: u64,
    /// Whether the failure hit a configured ceiling or overflowed accounting arithmetic.
    pub cause: ExportResourceLimitCause,
    #[doc(hidden)]
    pub detail_resource: Option<&'static str>,
}

/// Stable reason for an export resource rejection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExportResourceLimitCause {
    /// Observed consumption exceeded the configured ceiling.
    Ceiling,
    /// Resource accounting overflowed integer bounds.
    ArithmeticOverflow,
}

const MAX_BACKEND_CAUSE_BYTES: usize = 4 * 1024;
const BACKEND_CAUSE_ELLIPSIS: &str = "...";

fn is_unsafe_terminal_char(ch: char) -> bool {
    ch.is_control()
        || matches!(
            ch,
            '\u{061C}'
                | '\u{200E}'
                | '\u{200F}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
        )
}

struct BoundedSanitizingWriter {
    out: String,
    truncated: bool,
}

impl BoundedSanitizingWriter {
    fn new() -> Self {
        Self {
            out: String::new(),
            truncated: false,
        }
    }

    fn push_bounded(&mut self, piece: &str) -> std::fmt::Result {
        if self.truncated {
            return Err(std::fmt::Error);
        }
        if self.out.len().saturating_add(piece.len()) > MAX_BACKEND_CAUSE_BYTES {
            while self.out.len().saturating_add(BACKEND_CAUSE_ELLIPSIS.len())
                > MAX_BACKEND_CAUSE_BYTES
            {
                if self.out.pop().is_none() {
                    break;
                }
            }
            self.out.push_str(BACKEND_CAUSE_ELLIPSIS);
            self.truncated = true;
            return Err(std::fmt::Error);
        }
        self.out.push_str(piece);
        Ok(())
    }
}

impl std::fmt::Write for BoundedSanitizingWriter {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let mut utf8_buf = [0_u8; 4];
        let mut escaped_buf = [0_u8; 16];
        for ch in s.chars() {
            if is_unsafe_terminal_char(ch) {
                let mut len = 0;
                for escaped in ch.escape_default() {
                    let encoded = escaped.encode_utf8(&mut utf8_buf);
                    let end = len + encoded.len();
                    if end <= escaped_buf.len() {
                        escaped_buf[len..end].copy_from_slice(encoded.as_bytes());
                        len = end;
                    }
                }
                let piece = std::str::from_utf8(&escaped_buf[..len]).unwrap_or("?");
                self.push_bounded(piece)?;
            } else {
                let piece = ch.encode_utf8(&mut utf8_buf);
                self.push_bounded(piece)?;
            }
        }
        Ok(())
    }
}

pub(crate) fn sanitized_backend_cause(error: impl std::fmt::Display) -> String {
    use std::fmt::Write as _;

    let mut writer = BoundedSanitizingWriter::new();
    let _ = write!(&mut writer, "{error}");
    writer.out
}

impl ExportError {
    pub(crate) fn svg_parse(error: impl std::fmt::Display) -> Self {
        Self::SvgParse(sanitized_backend_cause(error))
    }

    /// Extracts an operation-ledger terminal error regardless of downstream feature gates.
    #[doc(hidden)]
    pub fn into_operation_terminal(self) -> std::result::Result<OperationLedgerError, Self> {
        match self {
            Self::Cancelled(cancelled) => Ok(OperationLedgerError::Cancelled(cancelled)),
            Self::OperationResourceTerminal(error) => Ok(error),
            #[cfg(feature = "native-fonts")]
            Self::NativeFont(NativeFontError::Operation(error)) => Ok(error),
            other => Err(other),
        }
    }

    /// Returns transport-neutral resource metadata without exposing exporter-internal field names.
    #[must_use]
    pub fn resource_limit_details(&self) -> Option<ExportResourceLimitDetails> {
        let (limit_id, phase, actual, max, cause) = match self {
            #[cfg(feature = "native-fonts")]
            Self::NativeFont(NativeFontError::Operation(error)) => {
                return operation_resource_limit_details(error);
            }
            #[cfg(feature = "native-fonts")]
            Self::NativeFont(error) => {
                let (id, actual, max) = error.resource_limit()?;
                (
                    id,
                    "native-font-export",
                    actual,
                    max,
                    ExportResourceLimitCause::Ceiling,
                )
            }
            Self::EmbeddedImageLimit {
                limit_name,
                actual,
                max,
            } => {
                let limit_id = match *limit_name {
                    "max_bytes_per_image" => MAX_EMBEDDED_IMAGE_BYTES_RESOURCE_LIMIT_ID,
                    "max_total_bytes" => MAX_TOTAL_EMBEDDED_IMAGE_BYTES_RESOURCE_LIMIT_ID,
                    "max_pixels_per_image" => MAX_EMBEDDED_IMAGE_PIXELS_RESOURCE_LIMIT_ID,
                    "max_total_pixels" => MAX_TOTAL_EMBEDDED_IMAGE_PIXELS_RESOURCE_LIMIT_ID,
                    _ => return None,
                };
                (
                    limit_id,
                    "embedded_image_decode",
                    *actual,
                    *max,
                    ExportResourceLimitCause::Ceiling,
                )
            }
            Self::SvgConversionLimit {
                limit_name,
                actual,
                max,
            } => {
                let (limit_id, phase) = match *limit_name {
                    "max_isolation_depth" => (
                        MAX_SVG_CONVERSION_ISOLATION_DEPTH_RESOURCE_LIMIT_ID,
                        "svg_conversion",
                    ),
                    "max_filter_primitives_per_filter" => (
                        MAX_SVG_CONVERSION_FILTER_PRIMITIVES_PER_FILTER_RESOURCE_LIMIT_ID,
                        "svg_conversion",
                    ),
                    "max_total_filter_primitives" => (
                        MAX_TOTAL_SVG_CONVERSION_FILTER_PRIMITIVES_RESOURCE_LIMIT_ID,
                        "svg_conversion",
                    ),
                    "max_subroots" => (
                        MAX_SVG_CONVERSION_SUBROOTS_RESOURCE_LIMIT_ID,
                        "svg_conversion",
                    ),
                    "max_nested_svg_images" => {
                        (MAX_NESTED_SVG_IMAGES_RESOURCE_LIMIT_ID, "svg_conversion")
                    }
                    limit_id @ merman_render::resources::SVG_BACKEND_TREE_NODES_HARD_CAP_ID => (
                        limit_id,
                        merman_render::resources::ResourceLimitPhase::SvgPostprocess.as_str(),
                    ),
                    limit_id @ merman_render::resources::SVG_BACKEND_TREE_DEPTH_HARD_CAP_ID => (
                        limit_id,
                        merman_render::resources::ResourceLimitPhase::SvgPostprocess.as_str(),
                    ),
                    _ => return None,
                };
                (
                    limit_id,
                    phase,
                    *actual,
                    *max,
                    ExportResourceLimitCause::Ceiling,
                )
            }
            #[cfg(feature = "pdf")]
            Self::PdfFilterImageLimit { actual, max } => (
                MAX_PDF_FILTER_IMAGE_PIXELS_RESOURCE_LIMIT_ID,
                "pdf_filter_rasterization",
                *actual,
                *max,
                ExportResourceLimitCause::Ceiling,
            ),
            Self::ResourceLimitTerminal {
                limit_id,
                phase,
                actual,
                max,
            } => (
                *limit_id,
                *phase,
                *actual,
                *max,
                ExportResourceLimitCause::Ceiling,
            ),
            Self::ResourceArithmeticOverflow {
                limit_id,
                phase,
                actual,
                max,
            } => (
                *limit_id,
                *phase,
                *actual,
                *max,
                ExportResourceLimitCause::ArithmeticOverflow,
            ),
            Self::OperationResourceTerminal(error) => {
                return operation_resource_limit_details(error);
            }
            _ => return None,
        };
        #[cfg(feature = "native-fonts")]
        let detail_resource = match self {
            Self::NativeFont(NativeFontError::Limit { resource, .. }) => Some(*resource),
            _ => None,
        };
        #[cfg(not(feature = "native-fonts"))]
        let detail_resource = None;
        Some(ExportResourceLimitDetails {
            limit_id,
            phase,
            actual,
            max,
            cause,
            detail_resource,
        })
    }

    /// Returns the resource owner recorded by the originating adapter.
    #[must_use]
    pub fn resource_limit_provenance(&self) -> Option<OperationResourceProvenance> {
        match self {
            Self::OperationResourceTerminal(error) => operation_resource_limit_provenance(error),
            #[cfg(feature = "native-fonts")]
            Self::NativeFont(NativeFontError::Operation(error)) => {
                operation_resource_limit_provenance(error)
            }
            _ => self
                .resource_limit_details()
                .map(|details| export_operation_resource_provenance(details.limit_id)),
        }
    }
}

fn operation_resource_limit_provenance(
    error: &OperationLedgerError,
) -> Option<OperationResourceProvenance> {
    match error {
        OperationLedgerError::Cancelled(_) => None,
        OperationLedgerError::ResourceLimitExceeded(error) => Some(error.provenance.clone()),
        OperationLedgerError::ArithmeticOverflow { provenance, .. } => Some(provenance.clone()),
    }
}

fn operation_resource_limit_details(
    error: &OperationLedgerError,
) -> Option<ExportResourceLimitDetails> {
    match error {
        OperationLedgerError::Cancelled(_) => None,
        OperationLedgerError::ResourceLimitExceeded(error) => Some(ExportResourceLimitDetails {
            limit_id: error.id,
            phase: error.resource_phase,
            actual: error.consumed.saturating_add(error.requested),
            max: error.limit,
            cause: ExportResourceLimitCause::Ceiling,
            detail_resource: None,
        }),
        OperationLedgerError::ArithmeticOverflow {
            id,
            resource_phase,
            actual,
            maximum,
            ..
        } => Some(ExportResourceLimitDetails {
            limit_id: id,
            phase: resource_phase,
            actual: *actual,
            max: *maximum,
            cause: ExportResourceLimitCause::ArithmeticOverflow,
            detail_resource: None,
        }),
    }
}

/// Convenience result alias for [`ExportError`].
pub type Result<T> = std::result::Result<T, ExportError>;

/// Stable resource limit identifier for the maximum encoded export byte length.
pub const MAX_ENCODED_OUTPUT_BYTES_RESOURCE_LIMIT_ID: &str = "max_encoded_output_bytes";

pub(super) fn check_encoded_output_len(actual: u64, max: Option<u64>) -> Result<()> {
    let Some(max) = max else {
        return Ok(());
    };
    if actual > max {
        return Err(ExportError::ResourceLimitTerminal {
            limit_id: MAX_ENCODED_OUTPUT_BYTES_RESOURCE_LIMIT_ID,
            phase: "encoded_output",
            actual,
            max,
        });
    }
    Ok(())
}

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
pub(super) fn check_encoded_output_bytes(bytes: &[u8], max: Option<u64>) -> Result<()> {
    check_encoded_output_len(bytes.len() as u64, max)
}

pub(super) fn export_checkpoint(control: &OperationControl) -> Result<()> {
    control
        .terminal_checkpoint_at(OperationPhase::Export)
        .map_err(export_terminal_error)
}

fn terminate_export_resource_error(control: &OperationControl, error: ExportError) -> ExportError {
    let Some(details) = error.resource_limit_details() else {
        return error;
    };
    let Some(provenance) = error.resource_limit_provenance() else {
        return error;
    };
    let previous = control.terminal_checkpoint_at(OperationPhase::Export).err();
    let (terminal, expected) = match details.cause {
        ExportResourceLimitCause::Ceiling => {
            let error = OperationResourceLimitExceeded {
                id: details.limit_id,
                phase: OperationPhase::Export,
                resource_phase: details.phase,
                limit: details.max,
                consumed: 0,
                requested: details.actual,
                provenance: provenance.clone(),
            };
            (
                previous.unwrap_or_else(|| control.terminate_resource_limit(error.clone())),
                OperationLedgerError::ResourceLimitExceeded(error),
            )
        }
        ExportResourceLimitCause::ArithmeticOverflow => {
            let expected = OperationLedgerError::ArithmeticOverflow {
                id: details.limit_id,
                phase: OperationPhase::Export,
                resource_phase: details.phase,
                actual: details.actual,
                maximum: details.max,
                provenance: provenance.clone(),
            };
            (
                previous.unwrap_or_else(|| {
                    control.terminate_resource_overflow(
                        details.limit_id,
                        OperationPhase::Export,
                        details.phase,
                        details.actual,
                        details.max,
                        provenance,
                    )
                }),
                expected,
            )
        }
    };
    if terminal == expected {
        error
    } else {
        export_terminal_error(terminal)
    }
}

fn export_operation_resource_provenance(limit_id: &str) -> OperationResourceProvenance {
    let domain = match limit_id {
        merman_render::resources::SVG_BACKEND_TREE_NODES_HARD_CAP_ID
        | merman_render::resources::SVG_BACKEND_TREE_DEPTH_HARD_CAP_ID => {
            OperationResourceDomain::Render
        }
        _ => OperationResourceDomain::Export,
    };
    OperationResourceProvenance::new(domain, None, [])
}

pub(super) fn settle_export_result<T>(control: &OperationControl, result: Result<T>) -> Result<T> {
    let result = result.map_err(|error| terminate_export_resource_error(control, error));
    observe_after_export_result(control, result)
}

fn observe_after_export_result<T>(control: &OperationControl, result: Result<T>) -> Result<T> {
    match result {
        Err(error) if error.resource_limit_details().is_some() => Err(error),
        result => {
            export_checkpoint(control)?;
            result
        }
    }
}

pub(super) fn export_terminal_error(error: OperationLedgerError) -> ExportError {
    match error {
        OperationLedgerError::Cancelled(error) => ExportError::Cancelled(error),
        terminal @ (OperationLedgerError::ResourceLimitExceeded(_)
        | OperationLedgerError::ArithmeticOverflow { .. }) => {
            ExportError::OperationResourceTerminal(terminal)
        }
    }
}

/// Minimum stack size required by recursive SVG export backends (usvg/resvg/krilla).
#[cfg(not(target_arch = "wasm32"))]
pub const RECURSIVE_SVG_BACKEND_STACK_BYTES: usize = 8 * 1024 * 1024;

/// Minimum stack size required by recursive SVG export backends (no-op on wasm32).
#[cfg(target_arch = "wasm32")]
pub const RECURSIVE_SVG_BACKEND_STACK_BYTES: usize = 0;

#[cfg(not(target_arch = "wasm32"))]
thread_local! {
    static HAS_LARGE_EXPORT_STACK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Marks the current worker thread as having been spawned with at least
/// [`RECURSIVE_SVG_BACKEND_STACK_BYTES`] of stack space so recursive SVG export phases
/// execute inline instead of spawning a fresh 8 MiB OS thread per phase.
#[cfg(not(target_arch = "wasm32"))]
pub fn mark_current_thread_has_large_export_stack() {
    HAS_LARGE_EXPORT_STACK.with(|flag| flag.set(true));
}

/// No-op on wasm32 where recursive SVG export already runs inline.
#[cfg(target_arch = "wasm32")]
pub fn mark_current_thread_has_large_export_stack() {}

/// Runs `job` on a thread guaranteed to have at least [`RECURSIVE_SVG_BACKEND_STACK_BYTES`]
/// of stack space, reusing the current thread when it is already inside an export stack frame.
pub fn run_on_export_stack<T, F>(control: &OperationControl, job: F) -> Result<T>
where
    T: Send,
    F: FnOnce(&OperationControl) -> Result<T> + Send,
{
    run_recursive_svg_backend(control, job)
}

/// Runs a fallible outer operation on a thread guaranteed to have at least
/// [`RECURSIVE_SVG_BACKEND_STACK_BYTES`] of stack space without running `ExportError` settlement
/// over an already-settled inner `Err(E)`.
pub fn run_on_export_stack_result<T, E, F>(
    control: &OperationControl,
    job: F,
) -> Result<std::result::Result<T, E>>
where
    T: Send,
    E: Send,
    F: FnOnce(&OperationControl) -> std::result::Result<T, E> + Send,
{
    export_checkpoint(control)?;
    #[cfg(not(target_arch = "wasm32"))]
    {
        if HAS_LARGE_EXPORT_STACK.with(std::cell::Cell::get) {
            let outcome =
                match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(control))) {
                    Ok(outcome) => outcome,
                    Err(_) => return Err(ExportError::BackendWorkerPanic),
                };
            if outcome.is_ok() {
                export_checkpoint(control)?;
            }
            return Ok(outcome);
        }
        let worker_control = control.clone();
        std::thread::scope(|scope| {
            let worker = std::thread::Builder::new()
                .name("merman-svg-backend".to_string())
                .stack_size(RECURSIVE_SVG_BACKEND_STACK_BYTES)
                .spawn_scoped(scope, move || {
                    mark_current_thread_has_large_export_stack();
                    export_checkpoint(&worker_control)?;
                    Ok(job(&worker_control))
                });
            let worker = match worker {
                Ok(worker) => worker,
                Err(_) => {
                    export_checkpoint(control)?;
                    return Err(ExportError::BackendWorkerSpawn);
                }
            };
            let outcome = worker
                .join()
                .unwrap_or(Err(ExportError::BackendWorkerPanic))?;
            if outcome.is_ok() {
                export_checkpoint(control)?;
            }
            Ok(outcome)
        })
    }
    #[cfg(target_arch = "wasm32")]
    {
        let outcome = job(control);
        if outcome.is_ok() {
            export_checkpoint(control)?;
        }
        Ok(outcome)
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn run_recursive_svg_backend<T, F>(control: &OperationControl, job: F) -> Result<T>
where
    T: Send,
    F: FnOnce(&OperationControl) -> Result<T> + Send,
{
    export_checkpoint(control)?;
    if HAS_LARGE_EXPORT_STACK.with(std::cell::Cell::get) {
        let result = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            settle_export_result(control, job(control))
        })) {
            Ok(result) => result,
            Err(_) => Err(ExportError::BackendWorkerPanic),
        };
        return observe_after_export_result(control, result);
    }
    let worker_control = control.clone();
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .name("merman-svg-backend".to_string())
            .stack_size(RECURSIVE_SVG_BACKEND_STACK_BYTES)
            .spawn_scoped(scope, move || {
                mark_current_thread_has_large_export_stack();
                export_checkpoint(&worker_control)?;
                settle_export_result(&worker_control, job(&worker_control))
            });
        let worker = match worker {
            Ok(worker) => worker,
            Err(_) => {
                export_checkpoint(control)?;
                return Err(ExportError::BackendWorkerSpawn);
            }
        };
        let result = worker
            .join()
            .unwrap_or(Err(ExportError::BackendWorkerPanic));
        observe_after_export_result(control, result)
    })
}

#[cfg(target_arch = "wasm32")]
pub(super) fn run_recursive_svg_backend<T, F>(control: &OperationControl, job: F) -> Result<T>
where
    T: Send,
    F: FnOnce(&OperationControl) -> Result<T> + Send,
{
    export_checkpoint(control)?;
    settle_export_result(control, job(control))
}

#[cfg(test)]
mod cause_sanitization_tests {
    use super::*;

    #[test]
    fn sanitized_backend_cause_escapes_controls_bidi_and_bounds_multibyte_output() {
        let raw = "line1\n\x1b[31mred\u{202e}txt — 中文";
        let sanitized = sanitized_backend_cause(raw);
        assert_eq!(sanitized, r"line1\n\u{1b}[31mred\u{202e}txt — 中文");

        let huge = "中".repeat(MAX_BACKEND_CAUSE_BYTES);
        let bounded = sanitized_backend_cause(huge);
        assert!(bounded.len() <= MAX_BACKEND_CAUSE_BYTES);
        assert!(bounded.ends_with(BACKEND_CAUSE_ELLIPSIS));
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod stack_tests {
    use super::*;

    #[test]
    fn large_stack_worker_runs_inline_without_spawning_a_new_thread() {
        let handle = std::thread::Builder::new()
            .stack_size(RECURSIVE_SVG_BACKEND_STACK_BYTES)
            .spawn(|| {
                let caller_tid = std::thread::current().id();
                mark_current_thread_has_large_export_stack();
                let control = OperationControl::new();
                let observed_tid =
                    run_recursive_svg_backend(&control, |_| Ok(std::thread::current().id()))
                        .expect("inline export backend should succeed");
                assert_eq!(observed_tid, caller_tid);

                let panic_err = run_recursive_svg_backend(&control, |_| -> Result<()> {
                    panic!("simulated backend panic")
                })
                .expect_err("panics on inline large-stack workers must remain BackendWorkerPanic");
                assert!(matches!(panic_err, ExportError::BackendWorkerPanic));
            })
            .expect("spawn large-stack test thread");
        handle.join().expect("join large-stack test thread");
    }
}

#[cfg(all(test, feature = "native-fonts"))]
mod native_font_operation_tests {
    use super::*;
    use merman_model::{CancelReason, OperationResourceOverride, resources::ResourceProfile};

    #[test]
    fn native_font_operation_errors_preserve_resource_details_and_provenance() {
        let cancelled = ExportError::NativeFont(NativeFontError::Operation(
            OperationLedgerError::Cancelled(OperationCancelled {
                phase: OperationPhase::Layout,
                reason: CancelReason::Requested,
            }),
        ));
        assert_eq!(cancelled.resource_limit_details(), None);
        assert_eq!(cancelled.resource_limit_provenance(), None);

        let limit_provenance = OperationResourceProvenance::new(
            OperationResourceDomain::Render,
            Some(ResourceProfile::Constrained),
            [OperationResourceOverride {
                id: "native_font_measurements",
                value: 64,
            }],
        );
        let limited = ExportError::NativeFont(NativeFontError::Operation(
            OperationResourceLimitExceeded {
                id: "native_font_measurements",
                phase: OperationPhase::Layout,
                resource_phase: "native-font-measurement",
                limit: 64,
                consumed: 60,
                requested: 5,
                provenance: limit_provenance.clone(),
            }
            .into(),
        ));
        assert_eq!(
            limited.resource_limit_details(),
            Some(ExportResourceLimitDetails {
                limit_id: "native_font_measurements",
                phase: "native-font-measurement",
                actual: 65,
                max: 64,
                cause: ExportResourceLimitCause::Ceiling,
                detail_resource: None,
            })
        );
        assert_eq!(limited.resource_limit_provenance(), Some(limit_provenance));

        let overflow_provenance = OperationResourceProvenance::new(
            OperationResourceDomain::Render,
            Some(ResourceProfile::Interactive),
            [OperationResourceOverride {
                id: "max_svg_bytes",
                value: 17,
            }],
        );
        let overflow = ExportError::NativeFont(NativeFontError::Operation(
            OperationLedgerError::ArithmeticOverflow {
                id: "max_svg_bytes",
                phase: OperationPhase::Postprocess,
                resource_phase: "svg_postprocess",
                actual: u64::MAX,
                maximum: 17,
                provenance: overflow_provenance.clone(),
            },
        ));
        assert_eq!(
            overflow.resource_limit_details(),
            Some(ExportResourceLimitDetails {
                limit_id: "max_svg_bytes",
                phase: "svg_postprocess",
                actual: u64::MAX,
                max: 17,
                cause: ExportResourceLimitCause::ArithmeticOverflow,
                detail_resource: None,
            })
        );
        assert_eq!(
            overflow.resource_limit_provenance(),
            Some(overflow_provenance)
        );
    }

    #[test]
    fn into_operation_terminal_extracts_cancelled_and_ledger_errors_without_downstream_cfg() {
        let cancelled = OperationCancelled {
            phase: OperationPhase::Layout,
            reason: CancelReason::Requested,
        };
        assert_eq!(
            ExportError::Cancelled(cancelled)
                .into_operation_terminal()
                .expect("direct cancelled"),
            OperationLedgerError::Cancelled(cancelled)
        );
        assert_eq!(
            ExportError::NativeFont(NativeFontError::Operation(OperationLedgerError::Cancelled(
                cancelled
            )))
            .into_operation_terminal()
            .expect("native-font cancelled"),
            OperationLedgerError::Cancelled(cancelled)
        );

        let limit_terminal =
            OperationLedgerError::ResourceLimitExceeded(OperationResourceLimitExceeded {
                id: "native_font_measurements",
                phase: OperationPhase::Layout,
                resource_phase: "native-font-measurement",
                limit: 64,
                consumed: 60,
                requested: 5,
                provenance: OperationResourceProvenance::new(
                    OperationResourceDomain::Render,
                    Some(ResourceProfile::Constrained),
                    [],
                ),
            });
        assert_eq!(
            ExportError::OperationResourceTerminal(limit_terminal.clone())
                .into_operation_terminal()
                .expect("direct operation terminal"),
            limit_terminal
        );
        assert_eq!(
            ExportError::NativeFont(NativeFontError::Operation(limit_terminal.clone()))
                .into_operation_terminal()
                .expect("native-font limit terminal"),
            limit_terminal
        );

        let overflow_terminal = OperationLedgerError::ArithmeticOverflow {
            id: "max_svg_bytes",
            phase: OperationPhase::Postprocess,
            resource_phase: "svg_postprocess",
            actual: u64::MAX,
            maximum: 17,
            provenance: OperationResourceProvenance::new(
                OperationResourceDomain::Render,
                Some(ResourceProfile::Interactive),
                [],
            ),
        };
        assert_eq!(
            ExportError::NativeFont(NativeFontError::Operation(overflow_terminal.clone()))
                .into_operation_terminal()
                .expect("native-font overflow terminal"),
            overflow_terminal
        );

        assert!(matches!(
            ExportError::NativeFont(NativeFontError::Limit {
                resource: "font-bytes",
                actual: 2,
                limit: 1,
            })
            .into_operation_terminal(),
            Err(ExportError::NativeFont(NativeFontError::Limit { .. }))
        ));
        assert!(matches!(
            ExportError::svg_parse("bad").into_operation_terminal(),
            Err(ExportError::SvgParse(_))
        ));
    }

    #[cfg(all(feature = "png", feature = "jpeg", feature = "pdf"))]
    #[test]
    fn native_font_context_operation_terminals_survive_png_jpeg_and_pdf_export_with_live_request_control()
     {
        use crate::{
            NativeFontContext, NativeFontLimits, PdfOptions, RasterOptions, svg_to_jpeg_controlled,
            svg_to_pdf_controlled, svg_to_png_controlled,
        };

        let session = merman_render::environment::RenderEnvironment::deterministic()
            .begin_session()
            .expect("deterministic render session");
        let svg = merman_render::svg::finalize_resvg_svg(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="24"><text x="4" y="16">Hello</text></svg>"#,
            &session,
        )
        .expect("sealed SVG");
        let font_bytes = include_bytes!("../tests/fonts/Cousine-Regular.ttf");

        let new_context = |ctx_control: &OperationControl| {
            NativeFontContext::from_font_bytes(
                [font_bytes.to_vec()],
                NativeFontLimits::default(),
                ctx_control,
            )
            .expect("fixture native font context")
        };

        // Cancelled font context + live request control.
        let c_ctx = OperationControl::new();
        let ctx = new_context(&c_ctx);
        c_ctx.cancel();
        let png_req = OperationControl::new();
        let jpeg_req = OperationControl::new();
        let pdf_req = OperationControl::new();
        let png_err = svg_to_png_controlled(
            &svg,
            &RasterOptions::default().with_font_context(ctx.clone()),
            png_req,
        )
        .expect_err("cancelled font context must fail PNG export");
        let jpeg_err = svg_to_jpeg_controlled(
            &svg,
            &RasterOptions::default().with_font_context(ctx.clone()),
            jpeg_req,
        )
        .expect_err("cancelled font context must fail JPEG export");
        let pdf_err =
            svg_to_pdf_controlled(&svg, &PdfOptions::default().with_font_context(ctx), pdf_req)
                .expect_err("cancelled font context must fail PDF export");
        for err in [png_err, jpeg_err, pdf_err] {
            assert!(matches!(
                err,
                ExportError::NativeFont(NativeFontError::Operation(
                    OperationLedgerError::Cancelled(OperationCancelled {
                        phase: OperationPhase::Layout,
                        reason: CancelReason::Requested,
                    })
                ))
            ));
            assert_eq!(err.resource_limit_details(), None);
            assert_eq!(err.resource_limit_provenance(), None);
        }

        // Resource-limit terminated font context + live request control.
        let c_ctx = OperationControl::new();
        let ctx = new_context(&c_ctx);
        let limit_provenance = OperationResourceProvenance::new(
            OperationResourceDomain::Render,
            Some(ResourceProfile::Constrained),
            [OperationResourceOverride {
                id: "native_font_measurements",
                value: 64,
            }],
        );
        c_ctx.terminate_resource_limit(OperationResourceLimitExceeded {
            id: "native_font_measurements",
            phase: OperationPhase::Layout,
            resource_phase: "native-font-measurement",
            limit: 64,
            consumed: 60,
            requested: 5,
            provenance: limit_provenance.clone(),
        });
        let png_req = OperationControl::new();
        let jpeg_req = OperationControl::new();
        let pdf_req = OperationControl::new();
        let png_err = svg_to_png_controlled(
            &svg,
            &RasterOptions::default().with_font_context(ctx.clone()),
            png_req.clone(),
        )
        .expect_err("resource-limited font context must fail PNG export");
        let jpeg_err = svg_to_jpeg_controlled(
            &svg,
            &RasterOptions::default().with_font_context(ctx.clone()),
            jpeg_req.clone(),
        )
        .expect_err("resource-limited font context must fail JPEG export");
        let pdf_err = svg_to_pdf_controlled(
            &svg,
            &PdfOptions::default().with_font_context(ctx),
            pdf_req.clone(),
        )
        .expect_err("resource-limited font context must fail PDF export");
        for (err, req) in [(png_err, png_req), (jpeg_err, jpeg_req), (pdf_err, pdf_req)] {
            assert_eq!(
                err.resource_limit_details(),
                Some(ExportResourceLimitDetails {
                    limit_id: "native_font_measurements",
                    phase: "native-font-measurement",
                    actual: 65,
                    max: 64,
                    cause: ExportResourceLimitCause::Ceiling,
                    detail_resource: None,
                })
            );
            assert_eq!(
                err.resource_limit_provenance(),
                Some(limit_provenance.clone())
            );
            assert!(matches!(
                req.terminal_checkpoint_at(OperationPhase::Export),
                Err(OperationLedgerError::ResourceLimitExceeded(terminal))
                    if terminal.id == "native_font_measurements"
                        && terminal.resource_phase == "native-font-measurement"
                        && terminal.limit == 64
                        && terminal.consumed.saturating_add(terminal.requested) == 65
                        && terminal.provenance == limit_provenance
            ));
        }

        // Arithmetic-overflow terminated font context + live request control.
        let c_ctx = OperationControl::new();
        let ctx = new_context(&c_ctx);
        let overflow_provenance = OperationResourceProvenance::new(
            OperationResourceDomain::Render,
            Some(ResourceProfile::Constrained),
            [OperationResourceOverride {
                id: "max_svg_bytes",
                value: 17,
            }],
        );
        c_ctx.terminate_resource_overflow(
            "max_svg_bytes",
            OperationPhase::Postprocess,
            "svg_postprocess",
            u64::MAX,
            17,
            overflow_provenance.clone(),
        );
        let png_req = OperationControl::new();
        let jpeg_req = OperationControl::new();
        let pdf_req = OperationControl::new();
        let png_err = svg_to_png_controlled(
            &svg,
            &RasterOptions::default().with_font_context(ctx.clone()),
            png_req.clone(),
        )
        .expect_err("overflow-terminated font context must fail PNG export");
        let jpeg_err = svg_to_jpeg_controlled(
            &svg,
            &RasterOptions::default().with_font_context(ctx.clone()),
            jpeg_req.clone(),
        )
        .expect_err("overflow-terminated font context must fail JPEG export");
        let pdf_err = svg_to_pdf_controlled(
            &svg,
            &PdfOptions::default().with_font_context(ctx),
            pdf_req.clone(),
        )
        .expect_err("overflow-terminated font context must fail PDF export");
        for (err, req) in [(png_err, png_req), (jpeg_err, jpeg_req), (pdf_err, pdf_req)] {
            assert_eq!(
                err.resource_limit_details(),
                Some(ExportResourceLimitDetails {
                    limit_id: "max_svg_bytes",
                    phase: "svg_postprocess",
                    actual: u64::MAX,
                    max: 17,
                    cause: ExportResourceLimitCause::ArithmeticOverflow,
                    detail_resource: None,
                })
            );
            assert_eq!(
                err.resource_limit_provenance(),
                Some(overflow_provenance.clone())
            );
            assert!(matches!(
                req.terminal_checkpoint_at(OperationPhase::Export),
                Err(OperationLedgerError::ArithmeticOverflow {
                    id: "max_svg_bytes",
                    resource_phase: "svg_postprocess",
                    actual: u64::MAX,
                    maximum: 17,
                    provenance,
                    ..
                }) if provenance == overflow_provenance
            ));
        }
    }
}
