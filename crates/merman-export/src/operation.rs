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

#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    #[cfg(feature = "native-fonts")]
    #[error(transparent)]
    NativeFont(#[from] NativeFontError),
    #[error(transparent)]
    Cancelled(#[from] OperationCancelled),
    #[error("failed to parse SVG: {0}")]
    SvgParse(String),
    #[error("failed to set SVG Document size from tree")]
    SvgDocSize,
    #[error("failed to allocate pixmap for raster rendering")]
    PixmapAlloc,
    #[error("invalid raster scale; expected a finite positive number")]
    InvalidScale,
    #[error("invalid SVG export sizing option: {0}")]
    InvalidSizing(&'static str),
    #[error("failed to encode PNG: {0}")]
    PngEncode(String),
    #[error("invalid raster background color")]
    InvalidRasterMatte,
    #[error("JPG rendering requires an opaque background color (e.g. white)")]
    JpegOpaqueMatteRequired,
    #[error("failed to encode JPG: {0}")]
    JpegEncode(String),
    #[error("JPG dimensions exceed the 65535-pixel encoder limit")]
    JpegDimensionLimit,
    #[error("failed to convert SVG to PDF: {0}")]
    PdfConvert(String),
    #[error("invalid PDF page paint color")]
    InvalidPdfPagePaint,
    #[error("retained font catalog and host font-source policy have no usable source")]
    FontSourceUnavailable,
    #[error("embedded image resource limit exceeded: {limit_name} is {actual}, maximum is {max}")]
    EmbeddedImageLimit {
        limit_name: &'static str,
        actual: u64,
        max: u64,
    },
    #[error("SVG conversion resource limit exceeded: {limit_name} is {actual}, maximum is {max}")]
    SvgConversionLimit {
        limit_name: &'static str,
        actual: u64,
        max: u64,
    },
    #[cfg(feature = "pdf")]
    #[error(
        "PDF filter image resource limit exceeded: requested pixels are {actual}, maximum is {max}"
    )]
    PdfFilterImageLimit { actual: u64, max: u64 },
    #[error(
        "operation resource limit `{limit_id}` exceeded during {phase}: actual={actual} maximum={max}"
    )]
    ResourceLimitTerminal {
        limit_id: &'static str,
        phase: &'static str,
        actual: u64,
        max: u64,
    },
    #[error(
        "operation resource `{limit_id}` arithmetic overflow during {phase}: actual={actual} maximum={max}"
    )]
    ResourceArithmeticOverflow {
        limit_id: &'static str,
        phase: &'static str,
        actual: u64,
        max: u64,
    },
    #[doc(hidden)]
    #[error(transparent)]
    OperationResourceTerminal(OperationLedgerError),
    #[error("failed to start the recursive SVG backend worker")]
    BackendWorkerSpawn,
    #[error("the recursive SVG backend worker panicked")]
    BackendWorkerPanic,
}

/// Stable resource metadata for an export failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ExportResourceLimitDetails {
    pub limit_id: &'static str,
    pub phase: &'static str,
    pub actual: u64,
    pub max: u64,
    pub cause: ExportResourceLimitCause,
    #[doc(hidden)]
    pub detail_resource: Option<&'static str>,
}

/// Stable reason for an export resource rejection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExportResourceLimitCause {
    Ceiling,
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

    /// Returns transport-neutral resource metadata without exposing exporter-internal field names.
    #[must_use]
    pub fn resource_limit_details(&self) -> Option<ExportResourceLimitDetails> {
        let (limit_id, phase, actual, max, cause) = match self {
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
            Self::OperationResourceTerminal(OperationLedgerError::Cancelled(_)) => None,
            Self::OperationResourceTerminal(OperationLedgerError::ResourceLimitExceeded(error)) => {
                Some(error.provenance.clone())
            }
            Self::OperationResourceTerminal(OperationLedgerError::ArithmeticOverflow {
                provenance,
                ..
            }) => Some(provenance.clone()),
            _ => self
                .resource_limit_details()
                .map(|details| export_operation_resource_provenance(details.limit_id)),
        }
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

pub type Result<T> = std::result::Result<T, ExportError>;

pub const MAX_ENCODED_OUTPUT_BYTES_RESOURCE_LIMIT_ID: &str = "max_encoded_output_bytes";

pub(super) fn check_encoded_output_bytes(bytes: &[u8], max: Option<u64>) -> Result<()> {
    let Some(max) = max else {
        return Ok(());
    };
    let actual = bytes.len() as u64;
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

fn settle_export_result<T>(control: &OperationControl, result: Result<T>) -> Result<T> {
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

fn export_terminal_error(error: OperationLedgerError) -> ExportError {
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
