use crate::artifact_contract::ValidatedArtifactContract;
use crate::capability::{OperationKey, operation_is_compiled};
use crate::common::BindingRequestOptions;
use crate::payload_contract::BINDING_OPERATION_SCHEMA_VERSION;
use crate::resource_contract::BindingResourceScope;
use crate::{
    BindingEngine, BindingEngineServices, BindingError, BindingStatus, DecodedOperationOptions,
};
use merman::{OperationControl, OperationPhase};
use serde::Serialize;
use serde_json::value::RawValue;
use serde_json::{Map, Value};
#[cfg(test)]
use std::cell::Cell;
use std::fmt;
use std::str::Utf8Error;
use std::sync::Arc;

/// Binary projection is available to dedicated data-only entry points and `draw-list-bin`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RenderOutputMode {
    Data,
    WithMetadata,
    DrawListBinary,
}

impl RenderOutputMode {
    pub(crate) fn metadata(self) -> bool {
        self == Self::WithMetadata
    }
}

mod output_plan;

use output_plan::parse_output_plan;
pub use output_plan::{
    BindingAsciiOutputPlan, BindingOutputPlan, BindingPdfFilterImageOutputPlan,
    BindingRasterOutputPlan, BindingUnknownOutputPlan,
};

#[cfg(test)]
thread_local! {
    static METADATA_SERIALIZATION_COUNT: Cell<u64> = const { Cell::new(0) };
}

#[cfg(all(
    test,
    any(feature = "diagram-flowchart", feature = "svg-slim", feature = "png")
))]
fn reset_metadata_serialization_count() {
    METADATA_SERIALIZATION_COUNT.with(|count| count.set(0));
}

#[cfg(all(
    test,
    any(feature = "diagram-flowchart", feature = "svg-slim", feature = "png")
))]
fn metadata_serialization_count() -> u64 {
    METADATA_SERIALIZATION_COUNT.with(Cell::get)
}

/// A versioned, transport-neutral operation selected from the canonical capability descriptor.
///
/// Operation IDs, maturity, capability prerequisites, media types, and URI requirements come
/// exclusively from `capabilities/feature-surface-v1.json`. Transport-specific numeric codes are
/// deliberately outside this type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BindingOperationKind(OperationKey);

/// An operation admitted by one immutable artifact contract.
///
/// The private field prevents dispatchers from constructing this token without passing contract
/// admission first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AdmittedArtifactOperation(BindingOperationKind);

impl AdmittedArtifactOperation {
    pub(crate) const fn operation(self) -> BindingOperationKind {
        self.0
    }
}

impl BindingOperationKind {
    pub fn all() -> impl Iterator<Item = Self> + 'static {
        OperationKey::ALL.iter().copied().map(Self)
    }

    pub fn from_id(id: &str) -> Result<Self, BindingError> {
        OperationKey::from_id(id)
            .map(Self)
            .ok_or_else(|| BindingError::unknown_operation(format!("unknown operation `{id}`")))
    }

    #[must_use]
    pub const fn key(self) -> OperationKey {
        self.0
    }

    #[must_use]
    pub const fn operation_id(self) -> &'static str {
        self.0.spec().id
    }

    /// Returns the open maturity identifier owned by the canonical capability descriptor.
    #[must_use]
    pub const fn maturity(self) -> &'static str {
        self.0.spec().maturity
    }

    #[must_use]
    pub const fn media_type(self) -> &'static str {
        self.0.spec().media_type
    }

    /// Returns the stable semantic kind of bytes carried in the request's physical `source` slot.
    #[must_use]
    pub const fn input_kind(self) -> &'static str {
        self.0.spec().input_kind
    }

    /// Returns the optional public capability that gates this operation's availability.
    ///
    /// Semantic JSON deliberately returns `None`: canonical parsing is a base binding operation,
    /// not a fake `semantic` feature.
    #[must_use]
    pub const fn availability_capability_id(self) -> Option<&'static str> {
        match self.0.spec().capability {
            Some(capability) => Some(capability.id()),
            None => None,
        }
    }

    #[must_use]
    pub const fn requires_uri(self) -> bool {
        self.0.spec().requires_uri
    }

    const fn is_theme_operation(self) -> bool {
        matches!(
            self.key(),
            OperationKey::ExportThemePreset | OperationKey::ResolveTheme
        )
    }

    fn prepare_with_admission<T>(
        self,
        admit: impl FnOnce() -> Result<AdmittedArtifactOperation, BindingError>,
        prepare_options: impl FnOnce() -> Result<T, BindingError>,
    ) -> Result<(AdmittedArtifactOperation, T), BindingError> {
        if matches!(
            self.key(),
            OperationKey::DrawListJson | OperationKey::DrawListBin
        ) {
            let admitted = admit()?;
            return Ok((admitted, prepare_options()?));
        }
        let prepared = prepare_options()?;
        Ok((admit()?, prepared))
    }

    pub(crate) const fn resource_scope(self) -> BindingResourceScope {
        match self.key() {
            OperationKey::AnalysisJson
            | OperationKey::AnalysisFactsJson
            | OperationKey::ValidationJson => BindingResourceScope::AnalysisDiagram,
            OperationKey::DocumentAnalysisJson | OperationKey::DocumentAnalysisFactsJson => {
                BindingResourceScope::DocumentAnalysis
            }
            OperationKey::ExportThemePreset | OperationKey::ResolveTheme => {
                BindingResourceScope::ThemeAuthoring
            }
            OperationKey::SemanticJson => BindingResourceScope::Model,
            OperationKey::SvgPlanJson => BindingResourceScope::SvgPlan,
            OperationKey::Ascii => BindingResourceScope::Ascii,
            OperationKey::LayoutJson => BindingResourceScope::Layout,
            OperationKey::DrawListJson | OperationKey::DrawListBin => {
                BindingResourceScope::DrawList
            }
            OperationKey::EdgeGeometryJson => BindingResourceScope::EdgeGeometry,
            OperationKey::Svg => BindingResourceScope::Svg,
            OperationKey::Png => BindingResourceScope::Png,
            OperationKey::Jpeg => BindingResourceScope::Jpeg,
            OperationKey::Pdf => BindingResourceScope::Pdf,
        }
    }
}

impl ValidatedArtifactContract {
    pub(crate) fn admit_operation(
        &self,
        operation: BindingOperationKind,
    ) -> Result<AdmittedArtifactOperation, BindingError> {
        let id = operation.operation_id();
        if self.exposes_operation(operation.key()) {
            return Ok(AdmittedArtifactOperation(operation));
        }
        if let Some(capability) = operation.key().spec().capability
            && !self.exposes_capability(capability)
        {
            return Err(BindingError::missing_capability(
                capability.id(),
                format!(
                    "operation `{id}` requires capability `{}`, which is not exposed by target `{}`",
                    capability.id(),
                    self.target().id()
                ),
            ));
        }
        Err(BindingError::unsupported_operation(format!(
            "operation `{id}` is not exposed by target `{}`",
            self.target().id()
        )))
    }
}

/// Borrowed request consumed by the shared binding execution path.
#[derive(Debug, Clone)]
pub struct BindingOperationRequest<'a> {
    operation_id: &'a str,
    source: &'a [u8],
    uri: Option<&'a [u8]>,
    options_json: &'a [u8],
    operation_control: Option<OperationControl>,
}

impl<'a> BindingOperationRequest<'a> {
    /// Creates a request with no document URI and no request-local option overlay.
    ///
    /// The constructor defers validation so operation resolution and URI-shape errors keep
    /// their documented precedence over malformed option JSON.
    #[must_use]
    pub const fn new(operation_id: &'a str, source: &'a [u8]) -> Self {
        Self {
            operation_id,
            source,
            uri: None,
            options_json: b"",
            operation_control: None,
        }
    }

    /// Attaches a document URI; an empty byte slice is normalized to omission.
    #[must_use]
    pub const fn with_uri(mut self, uri: &'a [u8]) -> Self {
        self.uri = if uri.is_empty() { None } else { Some(uri) };
        self
    }

    /// Attaches an optional document URI; `None` and an empty byte slice are equivalent.
    #[must_use]
    pub const fn with_optional_uri(mut self, uri: Option<&'a [u8]>) -> Self {
        self.uri = match uri {
            Some(uri) if !uri.is_empty() => Some(uri),
            Some(_) | None => None,
        };
        self
    }

    #[must_use]
    pub const fn with_options_json(mut self, options_json: &'a [u8]) -> Self {
        self.options_json = options_json;
        self
    }

    /// Attaches a caller-owned operation control. Execution creates a request-local child so
    /// cancellation and deadline changes remain visible without leaking one request's terminal
    /// resource outcome into later requests that reuse the caller's control token.
    #[must_use]
    pub fn with_control(self, control: OperationControl) -> Self {
        self.with_optional_control(Some(control))
    }

    #[doc(hidden)]
    #[must_use]
    pub fn with_optional_control(mut self, control: Option<OperationControl>) -> Self {
        self.operation_control = control;
        self
    }

    /// Resolves the operation ID and checks document URI presence.
    ///
    /// Transports can call this at their existing request validation boundary.
    #[doc(hidden)]
    pub fn resolve_operation(&self) -> Result<BindingOperationKind, BindingError> {
        let operation = BindingOperationKind::from_id(self.operation_id)?;
        if operation.requires_uri() != self.uri.is_some() {
            return Err(BindingError::new(
                BindingStatus::InvalidArgument,
                format!(
                    "operation `{}` {} a document URI",
                    operation.operation_id(),
                    if operation.requires_uri() {
                        "requires"
                    } else {
                        "does not accept"
                    }
                ),
            ));
        }
        Ok(operation)
    }

    #[must_use]
    pub const fn operation_id(&self) -> &'a str {
        self.operation_id
    }

    #[must_use]
    pub const fn source(&self) -> &'a [u8] {
        self.source
    }

    /// Returns the operation input bytes using the descriptor-owned input semantics.
    ///
    /// `source()` remains as the physical wire-field compatibility projection.
    #[must_use]
    pub const fn input(&self) -> &'a [u8] {
        self.source
    }

    #[must_use]
    pub const fn uri(&self) -> Option<&'a [u8]> {
        self.uri
    }

    #[must_use]
    pub const fn options_json(&self) -> &'a [u8] {
        self.options_json
    }

    #[must_use]
    pub fn operation_control(&self) -> Option<&OperationControl> {
        self.operation_control.as_ref()
    }

    #[must_use]
    pub(crate) fn control_or_default(&self) -> OperationControl {
        self.operation_control
            .as_ref()
            .map_or_else(OperationControl::new, OperationControl::child)
    }
}

/// Owned result from a binding operation.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct BindingOperationResult {
    operation: BindingOperationKind,
    media_type: &'static str,
    data: BindingOperationData,
    metadata: BindingOperationMetadata,
}

impl BindingOperationResult {
    #[must_use]
    pub const fn operation(&self) -> BindingOperationKind {
        self.operation
    }

    #[must_use]
    pub const fn media_type(&self) -> &'static str {
        self.media_type
    }

    #[must_use]
    pub fn data(&self) -> &[u8] {
        self.data.as_bytes()
    }

    /// Borrows the result as text, validating UTF-8 only for byte-backed output.
    #[doc(hidden)]
    pub fn data_text(&self) -> Result<&str, Utf8Error> {
        self.data.as_text()
    }

    #[must_use]
    pub const fn metadata(&self) -> &BindingOperationMetadata {
        &self.metadata
    }

    #[must_use]
    pub fn metadata_json(&self) -> &[u8] {
        self.metadata.json_bytes()
    }

    #[must_use]
    pub fn into_data(self) -> Vec<u8> {
        self.data.into_bytes()
    }

    #[must_use]
    pub fn into_parts(
        self,
    ) -> (
        BindingOperationKind,
        &'static str,
        Vec<u8>,
        BindingOperationMetadata,
    ) {
        (
            self.operation,
            self.media_type,
            self.data.into_bytes(),
            self.metadata,
        )
    }
}

#[derive(Debug)]
pub(crate) struct BindingOperationOutput {
    data: BindingOperationData,
    details: BindingOperationDetails,
}

#[derive(Clone)]
enum BindingOperationData {
    Bytes(Vec<u8>),
    #[cfg(feature = "svg-slim")]
    Svg(String),
}

impl BindingOperationData {
    fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Bytes(bytes) => bytes,
            #[cfg(feature = "svg-slim")]
            Self::Svg(svg) => svg.as_bytes(),
        }
    }

    fn into_bytes(self) -> Vec<u8> {
        match self {
            Self::Bytes(bytes) => bytes,
            #[cfg(feature = "svg-slim")]
            Self::Svg(svg) => svg.into_bytes(),
        }
    }

    fn as_text(&self) -> Result<&str, Utf8Error> {
        match self {
            Self::Bytes(bytes) => std::str::from_utf8(bytes),
            #[cfg(feature = "svg-slim")]
            Self::Svg(svg) => Ok(svg),
        }
    }

    fn into_text(self) -> Result<String, Utf8Error> {
        match self {
            Self::Bytes(bytes) => String::from_utf8(bytes).map_err(|error| error.utf8_error()),
            #[cfg(feature = "svg-slim")]
            Self::Svg(svg) => Ok(svg),
        }
    }
}

impl fmt::Debug for BindingOperationData {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_bytes(), formatter)
    }
}

impl PartialEq for BindingOperationData {
    fn eq(&self, other: &Self) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

#[derive(Debug, Default)]
struct BindingOperationDetails {
    svg_profile: Option<&'static str>,
    output_plan: Option<BindingOutputPlan>,
    layout_adaptation: Option<BindingLayoutAdaptationObservation>,
    native_math_fallback: Option<BindingNativeMathFallbackObservation>,
    theme_outcome: Option<Value>,
    shoal_layout_frame: Option<Box<RawValue>>,
}

#[derive(Debug)]
struct BindingOperationExecution {
    operation: BindingOperationKind,
    output: BindingOperationOutput,
}

impl BindingOperationExecution {
    fn into_data(self) -> Vec<u8> {
        self.output.into_data()
    }

    #[cfg(feature = "svg-slim")]
    fn into_svg_text(self) -> Result<String, BindingError> {
        self.output.into_svg_text()
    }

    fn into_result(
        self,
        runtime_policy_id: &'static str,
    ) -> Result<BindingOperationResult, BindingError> {
        operation_result(self.operation, runtime_policy_id, self.output)
    }
}

struct PreparedEngineExecution {
    engine: BindingEngine,
    admitted: AdmittedArtifactOperation,
    control: OperationControl,
}

fn execute_theme_output(
    admitted: AdmittedArtifactOperation,
    source: &[u8],
    options_json: &[u8],
    control: &OperationControl,
) -> Result<BindingOperationOutput, BindingError> {
    execute_controlled_output(control, || {
        #[cfg(any(feature = "svg-slim", feature = "ascii"))]
        {
            crate::native_theme::validate_operation_options(
                admitted.operation().operation_id(),
                options_json,
            )?;
            let data = match admitted.operation().key() {
                OperationKey::ExportThemePreset => {
                    crate::native_theme::export_theme_preset_json(source)?
                }
                OperationKey::ResolveTheme => {
                    crate::native_theme::resolve_theme_request_json(source)?
                }
                _ => unreachable!("expected a theme operation"),
            };
            Ok(BindingOperationOutput::plain(data))
        }
        #[cfg(not(any(feature = "svg-slim", feature = "ascii")))]
        {
            let _ = (admitted, source, options_json);
            Err(crate::common::feature_required_error(
                "theme operations",
                "svg",
            ))
        }
    })
}

fn execute_controlled_output(
    control: &OperationControl,
    execute: impl FnOnce() -> Result<BindingOperationOutput, BindingError>,
) -> Result<BindingOperationOutput, BindingError> {
    control
        .checkpoint_at(OperationPhase::Parse)
        .map_err(BindingError::cancelled)?;
    let output = execute()?;
    control
        .checkpoint_at(OperationPhase::Postprocess)
        .map_err(BindingError::cancelled)?;
    Ok(output)
}

pub(crate) fn finish_semantic_json(
    result: Result<Vec<u8>, BindingError>,
    control: &OperationControl,
) -> Result<BindingOperationOutput, BindingError> {
    use crate::BindingResourceLimitCause;
    use merman::model::operation::OperationLedgerError;

    if let Err(terminal) = control.terminal_checkpoint_at(OperationPhase::Semantic) {
        let result_profile = result
            .as_ref()
            .err()
            .and_then(|error| error.resource_details())
            .map(|details| details.profile);
        let profile = |terminal_profile: Option<merman::model::resources::ResourceProfile>| {
            terminal_profile
                .or_else(|| {
                    control
                        .input_resource_policy()
                        .map(|policy| policy.profile())
                })
                .map(merman::model::resources::ResourceProfile::id)
                .or(result_profile)
                .unwrap_or("unknown")
        };
        return Err(match terminal {
            OperationLedgerError::Cancelled(cancelled) => BindingError::cancelled(cancelled),
            OperationLedgerError::ResourceLimitExceeded(limit) => {
                let actual = limit.consumed.saturating_add(limit.requested);
                BindingError::resource_limit(
                    limit.resource_phase,
                    limit.id,
                    actual,
                    limit.limit,
                    profile(limit.provenance.profile),
                    format!(
                        "resource limit exceeded during {}: {} actual={actual} max={}",
                        limit.resource_phase, limit.id, limit.limit
                    ),
                )
            }
            ref overflow @ OperationLedgerError::ArithmeticOverflow {
                id,
                resource_phase,
                actual,
                maximum,
                ref provenance,
                ..
            } => BindingError::resource_limit_with_cause(
                BindingResourceLimitCause::ArithmeticOverflow,
                resource_phase,
                id,
                actual,
                maximum,
                profile(provenance.profile),
                overflow.to_string(),
            ),
        });
    }
    result.map(BindingOperationOutput::plain)
}

/// Actual layout width retained beside operation metadata, independently of terminal output plans.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[non_exhaustive]
pub struct BindingLayoutAdaptationObservation {
    mode: String,
    requested_width: f64,
    actual_width: f64,
    overflowed: bool,
}

impl BindingLayoutAdaptationObservation {
    pub fn mode(&self) -> &str {
        &self.mode
    }
    pub const fn requested_width(&self) -> f64 {
        self.requested_width
    }
    pub const fn actual_width(&self) -> f64 {
        self.actual_width
    }
    pub const fn overflowed(&self) -> bool {
        self.overflowed
    }

    #[cfg(feature = "svg-slim")]
    pub(crate) fn from_render(value: merman::svg::LayoutAdaptationObservation) -> Self {
        Self {
            mode: value.mode().id().to_owned(),
            requested_width: value.requested_width(),
            actual_width: value.actual_width(),
            overflowed: value.overflowed(),
        }
    }
}

/// Typed schema-1 metadata plus the exact JSON bytes received or produced at the boundary.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct BindingOperationMetadata {
    version: u32,
    operation_id: String,
    media_type: String,
    runtime_policy: String,
    byte_length: u64,
    svg_profile: Option<String>,
    output_plan: Option<BindingOutputPlan>,
    layout_adaptation: Option<BindingLayoutAdaptationObservation>,
    native_math_fallback: Option<BindingNativeMathFallbackObservation>,
    theme_outcome: Option<Value>,
    shoal_layout_frame: Option<Value>,
    #[cfg(feature = "svg-slim")]
    svg_viewport: Option<crate::BindingSvgViewport>,
    json: Arc<[u8]>,
}

/// Reports how many emitted occurrences required the selected native math fallback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BindingNativeMathFallbackObservation {
    policy: String,
    fallback_count: u64,
}

impl BindingNativeMathFallbackObservation {
    pub fn policy(&self) -> &str {
        &self.policy
    }

    pub const fn fallback_count(&self) -> u64 {
        self.fallback_count
    }
}

impl BindingOperationMetadata {
    pub fn from_json_bytes(json: &[u8]) -> Result<Self, BindingError> {
        let value: Value = serde_json::from_slice(json).map_err(|error| {
            BindingError::invalid_argument(format!("invalid operation metadata JSON: {error}"))
        })?;
        let object = value.as_object().ok_or_else(|| {
            BindingError::invalid_argument(
                "invalid operation metadata JSON: root must be an object",
            )
        })?;
        let version = required_u32(object, "version")?;
        if version != BINDING_OPERATION_SCHEMA_VERSION {
            return Err(BindingError::invalid_argument(format!(
                "unsupported operation metadata schema version {version}; expected {BINDING_OPERATION_SCHEMA_VERSION}"
            )));
        }
        let operation_id = required_string(object, "operation_id")?.to_owned();
        let media_type = required_string(object, "media_type")?.to_owned();
        let runtime_policy = required_string(object, "runtime_policy")?.to_owned();
        let byte_length = required_u64(object, "byte_length")?;
        let svg_profile = optional_string(object, "svg_profile")?.map(str::to_owned);
        let output_plan = match object.get("output_plan") {
            None | Some(Value::Null) => None,
            Some(value) => Some(parse_output_plan(value)?),
        };
        let layout_adaptation = match object.get("layout_adaptation") {
            None | Some(Value::Null) => None,
            Some(value) => {
                let object = value.as_object().ok_or_else(|| {
                    BindingError::invalid_argument("layout_adaptation must be an object")
                })?;
                let requested_width = required_f64(object, "requested_width")?;
                let actual_width = required_f64(object, "actual_width")?;
                if !requested_width.is_finite()
                    || requested_width <= 0.0
                    || !actual_width.is_finite()
                    || actual_width < 0.0
                {
                    return Err(BindingError::invalid_argument(
                        "layout_adaptation requested_width must be positive and actual_width must be nonnegative",
                    ));
                }
                Some(BindingLayoutAdaptationObservation {
                    mode: required_string(object, "mode")?.to_owned(),
                    requested_width,
                    actual_width,
                    overflowed: required_bool(object, "overflowed")?,
                })
            }
        };
        let native_math_fallback = match object.get("native_math_fallback") {
            None | Some(Value::Null) => None,
            Some(value) => {
                let object = value.as_object().ok_or_else(|| {
                    BindingError::invalid_argument("native_math_fallback must be an object")
                })?;
                let policy = required_string(object, "policy")?;
                let fallback_count = required_u64(object, "fallback_count")?;
                if !matches!(policy, "source-text" | "drop") || fallback_count == 0 {
                    return Err(BindingError::invalid_argument(
                        "native_math_fallback requires policy source-text or drop and a positive fallback_count",
                    ));
                }
                Some(BindingNativeMathFallbackObservation {
                    policy: policy.to_owned(),
                    fallback_count,
                })
            }
        };
        let theme_outcome = match object.get("theme_outcome") {
            None | Some(Value::Null) => None,
            Some(value @ Value::Object(fields)) => {
                required_string(fields, "mode")?;
                optional_string(fields, "preset_id")?;
                optional_string(fields, "appearance")?;
                if !required_value(fields, "notices")?.is_array() {
                    return Err(BindingError::invalid_argument(
                        "theme_outcome.notices must be an array",
                    ));
                }
                Some(value.clone())
            }
            Some(_) => {
                return Err(BindingError::invalid_argument(
                    "theme_outcome must be an object",
                ));
            }
        };
        let shoal_layout_frame = match object.get("shoal_layout_frame") {
            None | Some(Value::Null) => None,
            Some(value @ Value::Object(_)) => Some(value.clone()),
            Some(_) => {
                return Err(BindingError::invalid_argument(
                    "shoal_layout_frame must be an object",
                ));
            }
        };

        #[cfg(feature = "svg-slim")]
        let svg_viewport = object
            .get("svg_viewport")
            .filter(|value| !value.is_null())
            .map(|value| {
                serde_json::from_value::<crate::BindingSvgViewport>(value.clone())
                    .map_err(|_| BindingError::invalid_argument("invalid SVG viewport metadata"))
                    .and_then(crate::BindingSvgViewport::validate)
            })
            .transpose()?;

        Ok(Self {
            version,
            operation_id,
            media_type,
            runtime_policy,
            byte_length,
            svg_profile,
            output_plan,
            layout_adaptation,
            native_math_fallback,
            theme_outcome,
            shoal_layout_frame,
            #[cfg(feature = "svg-slim")]
            svg_viewport,
            json: Arc::from(json),
        })
    }

    fn from_execution(
        operation: BindingOperationKind,
        runtime_policy: &str,
        byte_length: u64,
        details: BindingOperationDetails,
        #[cfg(feature = "svg-slim")] svg_viewport: Option<crate::BindingSvgViewport>,
    ) -> Result<Self, BindingError> {
        #[cfg(test)]
        METADATA_SERIALIZATION_COUNT.with(|count| count.set(count.get() + 1));
        let BindingOperationDetails {
            svg_profile,
            output_plan,
            layout_adaptation,
            native_math_fallback,
            theme_outcome,
            shoal_layout_frame,
        } = details;

        let json = serde_json::to_vec(&BindingOperationMetadataWire {
            version: BINDING_OPERATION_SCHEMA_VERSION,
            operation_id: operation.operation_id(),
            media_type: operation.media_type(),
            runtime_policy,
            byte_length,
            svg_profile,
            output_plan: output_plan.as_ref(),
            layout_adaptation: layout_adaptation.as_ref(),
            native_math_fallback: native_math_fallback.as_ref(),
            theme_outcome: theme_outcome.as_ref(),
            #[cfg(feature = "svg-slim")]
            svg_viewport,
            shoal_layout_frame: shoal_layout_frame.as_deref(),
        })
        .map_err(|error| {
            BindingError::internal(format!("failed to serialize operation metadata: {error}"))
        })?;
        let shoal_layout_frame = shoal_layout_frame
            .as_deref()
            .map(|frame| serde_json::from_str(frame.get()))
            .transpose()
            .map_err(crate::common::internal_json_error)?;

        Ok(Self {
            version: BINDING_OPERATION_SCHEMA_VERSION,
            operation_id: operation.operation_id().to_owned(),
            media_type: operation.media_type().to_owned(),
            runtime_policy: runtime_policy.to_owned(),
            byte_length,
            svg_profile: svg_profile.map(str::to_owned),
            output_plan,
            layout_adaptation,
            native_math_fallback,
            theme_outcome,
            shoal_layout_frame,
            #[cfg(feature = "svg-slim")]
            svg_viewport,
            json: Arc::from(json),
        })
    }

    #[must_use]
    pub const fn version(&self) -> u32 {
        self.version
    }

    #[must_use]
    pub fn operation_id(&self) -> &str {
        &self.operation_id
    }

    #[must_use]
    pub fn media_type(&self) -> &str {
        &self.media_type
    }

    #[must_use]
    pub fn runtime_policy(&self) -> &str {
        &self.runtime_policy
    }

    #[must_use]
    pub const fn byte_length(&self) -> u64 {
        self.byte_length
    }

    /// Actual standalone SVG producer, when present in metadata schema 1.
    pub fn svg_profile(&self) -> Option<&str> {
        self.svg_profile.as_deref()
    }

    #[must_use]
    pub const fn layout_adaptation(&self) -> Option<&BindingLayoutAdaptationObservation> {
        self.layout_adaptation.as_ref()
    }

    #[must_use]
    pub const fn native_math_fallback(&self) -> Option<&BindingNativeMathFallbackObservation> {
        self.native_math_fallback.as_ref()
    }

    #[must_use]
    pub const fn shoal_layout_frame(&self) -> Option<&Value> {
        self.shoal_layout_frame.as_ref()
    }

    #[must_use]
    pub const fn output_plan(&self) -> Option<&BindingOutputPlan> {
        self.output_plan.as_ref()
    }

    #[must_use]
    pub const fn theme_outcome(&self) -> Option<&Value> {
        self.theme_outcome.as_ref()
    }

    #[must_use]
    #[cfg(feature = "svg-slim")]
    pub const fn svg_viewport(&self) -> Option<crate::BindingSvgViewport> {
        self.svg_viewport
    }

    #[must_use]
    pub fn json_bytes(&self) -> &[u8] {
        &self.json
    }

    #[must_use]
    pub fn into_json_bytes(self) -> Vec<u8> {
        self.json.as_ref().to_vec()
    }
}

impl BindingOperationOutput {
    #[cfg(feature = "svg-slim")]
    pub(crate) fn into_svg_text(self) -> Result<String, BindingError> {
        match self.data {
            BindingOperationData::Svg(svg) => Ok(svg),
            BindingOperationData::Bytes(_) => Err(BindingError::internal(
                "SVG execution did not produce SVG text",
            )),
        }
    }

    #[cfg(feature = "svg-slim")]
    pub(crate) fn with_svg_profile(mut self, profile: merman::svg::SvgOutputProfile) -> Self {
        self.details.svg_profile = Some(match profile {
            merman::svg::SvgOutputProfile::MermaidV12Parity => "parity",
            merman::svg::SvgOutputProfile::NativeCompact => "compact",
        });
        self
    }

    #[cfg(feature = "svg-slim")]
    pub(crate) fn with_layout_adaptation(
        mut self,
        value: Option<merman::svg::LayoutAdaptationObservation>,
    ) -> Self {
        self.details.layout_adaptation = value.map(BindingLayoutAdaptationObservation::from_render);
        self
    }

    #[cfg(feature = "svg-slim")]
    pub(crate) fn with_native_math_fallback(
        mut self,
        policy: merman::svg::NativeMathFallbackPolicy,
        count: usize,
    ) -> Self {
        if count != 0 {
            self.details.native_math_fallback = Some(BindingNativeMathFallbackObservation {
                policy: policy.id().to_owned(),
                fallback_count: count as u64,
            });
        }
        self
    }

    #[cfg(feature = "layout-shoal")]
    pub(crate) fn with_shoal_layout_frame(mut self, frame: Option<Box<RawValue>>) -> Self {
        self.details.shoal_layout_frame = frame;
        self
    }

    pub(crate) fn into_data(self) -> Vec<u8> {
        self.data.into_bytes()
    }

    pub(crate) fn plain(data: Vec<u8>) -> Self {
        Self {
            data: BindingOperationData::Bytes(data),
            details: BindingOperationDetails::default(),
        }
    }

    #[cfg(feature = "svg-slim")]
    pub(crate) fn svg(data: String, theme_outcome: Option<Value>) -> Self {
        Self {
            data: BindingOperationData::Svg(data),
            details: BindingOperationDetails {
                theme_outcome,
                ..Default::default()
            },
        }
    }

    #[cfg(feature = "ascii")]
    pub(crate) fn ascii(
        output: merman::ascii::AsciiOutput,
        theme_outcome: Option<Value>,
        include_metadata: bool,
    ) -> Self {
        if !include_metadata {
            return Self::plain(output.into_bytes());
        }
        let plan = BindingOutputPlan::Ascii(Box::new(BindingAsciiOutputPlan::from_output(&output)));
        Self {
            data: BindingOperationData::Bytes(output.into_bytes()),
            details: BindingOperationDetails {
                output_plan: Some(plan),
                theme_outcome,
                ..Default::default()
            },
        }
    }

    #[cfg(any(feature = "png", feature = "jpeg"))]
    pub(crate) fn raster(
        data: Vec<u8>,
        plan: merman::svg::export::RasterPlan,
        theme_outcome: Value,
    ) -> Self {
        Self {
            data: BindingOperationData::Bytes(data),
            details: BindingOperationDetails {
                output_plan: Some(BindingOutputPlan::Raster(BindingRasterOutputPlan {
                    requested_width_px: plan.requested_width_px,
                    requested_height_px: plan.requested_height_px,
                    width_px: plan.width_px,
                    height_px: plan.height_px,
                    requested_scale: plan.requested_scale,
                    effective_scale: plan.effective_scale,
                    limited: plan.limited,
                })),
                theme_outcome: Some(theme_outcome),
                ..Default::default()
            },
        }
    }

    #[cfg(feature = "pdf")]
    pub(crate) fn pdf(
        data: Vec<u8>,
        plan: merman::svg::export::PdfFilterImagePlan,
        theme_outcome: Value,
    ) -> Self {
        Self {
            data: BindingOperationData::Bytes(data),
            details: BindingOperationDetails {
                output_plan: Some(BindingOutputPlan::PdfFilterImages(
                    BindingPdfFilterImageOutputPlan {
                        filtered_groups: plan.filtered_groups as u64,
                        requested_scale: plan.requested_scale,
                        effective_scale: plan.effective_scale,
                        requested_image_pixels: plan.requested_image_pixels,
                        effective_image_pixels: plan.effective_image_pixels,
                        limited: plan.limited,
                    },
                )),
                theme_outcome: Some(theme_outcome),
                ..Default::default()
            },
        }
    }
}

#[derive(Debug, Serialize)]
struct BindingOperationMetadataWire<'a> {
    version: u32,
    operation_id: &'a str,
    media_type: &'a str,
    runtime_policy: &'a str,
    byte_length: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    svg_profile: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    output_plan: Option<&'a BindingOutputPlan>,
    #[serde(skip_serializing_if = "Option::is_none")]
    layout_adaptation: Option<&'a BindingLayoutAdaptationObservation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    native_math_fallback: Option<&'a BindingNativeMathFallbackObservation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    theme_outcome: Option<&'a Value>,
    #[cfg(feature = "svg-slim")]
    #[serde(skip_serializing_if = "Option::is_none")]
    svg_viewport: Option<crate::BindingSvgViewport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    shoal_layout_frame: Option<&'a RawValue>,
}

fn required_value<'a>(
    object: &'a Map<String, Value>,
    field: &str,
) -> Result<&'a Value, BindingError> {
    object.get(field).ok_or_else(|| {
        BindingError::invalid_argument(format!(
            "invalid operation metadata JSON: missing required field `{field}`"
        ))
    })
}

fn required_string<'a>(
    object: &'a Map<String, Value>,
    field: &str,
) -> Result<&'a str, BindingError> {
    required_value(object, field)?.as_str().ok_or_else(|| {
        BindingError::invalid_argument(format!(
            "invalid operation metadata JSON: `{field}` must be a string"
        ))
    })
}

fn required_bool(object: &Map<String, Value>, field: &str) -> Result<bool, BindingError> {
    required_value(object, field)?.as_bool().ok_or_else(|| {
        BindingError::invalid_argument(format!(
            "invalid operation metadata JSON: `{field}` must be a boolean"
        ))
    })
}

fn required_u64(object: &Map<String, Value>, field: &str) -> Result<u64, BindingError> {
    required_value(object, field)?.as_u64().ok_or_else(|| {
        BindingError::invalid_argument(format!(
            "invalid operation metadata JSON: `{field}` must be an unsigned 64-bit integer"
        ))
    })
}

fn required_u32(object: &Map<String, Value>, field: &str) -> Result<u32, BindingError> {
    let value = required_u64(object, field)?;
    u32::try_from(value).map_err(|_| {
        BindingError::invalid_argument(format!(
            "invalid operation metadata JSON: `{field}` exceeds unsigned 32-bit range"
        ))
    })
}

fn optional_string<'a>(
    object: &'a Map<String, Value>,
    field: &str,
) -> Result<Option<&'a str>, BindingError> {
    match object.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value.as_str().map(Some).ok_or_else(|| {
            BindingError::invalid_argument(format!(
                "invalid operation metadata JSON: `{field}` must be a string or null"
            ))
        }),
    }
}

fn required_f64(object: &Map<String, Value>, field: &str) -> Result<f64, BindingError> {
    required_value(object, field)?.as_f64().ok_or_else(|| {
        BindingError::invalid_argument(format!(
            "invalid operation metadata JSON: `{field}` must be a finite JSON number"
        ))
    })
}

/// Executes one operation through the same transport-neutral semantics as a reusable engine.
pub fn execute_once(
    request: BindingOperationRequest<'_>,
) -> Result<BindingOperationResult, BindingError> {
    crate::artifact_contract::default_artifact_contract()
        .execute_once_with_services(request, BindingEngineServices::new())
}

pub(crate) fn execute_once_data(
    request: BindingOperationRequest<'_>,
) -> Result<Vec<u8>, BindingError> {
    crate::artifact_contract::default_artifact_contract().execute_once_data(request)
}

impl ValidatedArtifactContract {
    /// Executes one operation against this exact transport contract without retaining an engine.
    pub fn execute_once(
        &self,
        request: BindingOperationRequest<'_>,
    ) -> Result<BindingOperationResult, BindingError> {
        self.execute_once_with_services(request, BindingEngineServices::new())
    }

    /// Executes one operation with immutable constructor services against this exact transport
    /// contract without retaining an engine.
    pub fn execute_once_with_services(
        &self,
        request: BindingOperationRequest<'_>,
        services: BindingEngineServices,
    ) -> Result<BindingOperationResult, BindingError> {
        self.execute_once_request(request, services, RenderOutputMode::WithMetadata)
            .and_then(|(execution, runtime_policy)| execution.into_result(runtime_policy))
    }

    fn execute_once_request(
        &self,
        request: BindingOperationRequest<'_>,
        services: BindingEngineServices,
        mode: RenderOutputMode,
    ) -> Result<(BindingOperationExecution, &'static str), BindingError> {
        let (operation, control) = resolve_one_shot_request(&request)?;
        let (output, runtime_policy) = if operation.is_theme_operation() {
            let admitted = self.admit_operation(operation)?;
            self.validate_engine_services(&services)?;
            let output =
                execute_theme_output(admitted, request.source, request.options_json, &control)?;
            (output, crate::BindingRuntimePolicy::Deterministic.id())
        } else {
            let PreparedEngineExecution {
                engine,
                admitted,
                control,
            } =
                self.prepare_engine_execution(operation, request.options_json, services, control)?;
            let output = engine.execute_admitted_output(
                admitted,
                request.source,
                request.uri,
                control,
                mode,
            )?;
            (output, engine.runtime_policy_id())
        };
        Ok((
            BindingOperationExecution { operation, output },
            runtime_policy,
        ))
    }

    fn prepare_engine_execution(
        &self,
        operation: BindingOperationKind,
        options_json: &[u8],
        services: BindingEngineServices,
        control: OperationControl,
    ) -> Result<PreparedEngineExecution, BindingError> {
        let (admitted, engine) = operation.prepare_with_admission(
            || self.admit_operation(operation),
            || {
                crate::common::validate_one_shot_resource_options(
                    options_json,
                    operation.resource_scope(),
                )?;
                let engine = self.create_engine_with_services(options_json, services)?;
                control
                    .checkpoint_at(OperationPhase::Admission)
                    .map_err(BindingError::cancelled)?;
                Ok(engine)
            },
        )?;
        Ok(PreparedEngineExecution {
            engine,
            admitted,
            control,
        })
    }

    /// Executes one operation without producing result metadata.
    pub fn execute_once_data(
        &self,
        request: BindingOperationRequest<'_>,
    ) -> Result<Vec<u8>, BindingError> {
        self.execute_once_data_with_services(request, BindingEngineServices::new())
    }

    /// Executes one data-only operation with immutable constructor services.
    pub fn execute_once_data_with_services(
        &self,
        request: BindingOperationRequest<'_>,
        services: BindingEngineServices,
    ) -> Result<Vec<u8>, BindingError> {
        self.execute_once_request(request, services, RenderOutputMode::Data)
            .map(|(execution, _)| execution.into_data())
    }

    /// Executes a diagram operation with a transport-owned resource ceiling and optional theme outcome.
    ///
    /// The caller can tighten the ceiling or use an explicit host-approved limit override.
    /// After validating the request options, `normalize` may set only the `runtime_policy` and
    /// `environment` options. The normalized options remain subject to the artifact contract.
    #[doc(hidden)]
    pub fn execute_once_with_resource_ceiling(
        &self,
        request: BindingOperationRequest<'_>,
        ceiling_profile_id: &str,
        ceiling_overrides: &[(&str, usize)],
        allowed_request_limit_ids: &[&str],
        include_theme_outcome: bool,
        normalize: impl FnOnce(&mut Value) -> Result<(), BindingError>,
    ) -> Result<(Vec<u8>, Option<Value>), BindingError> {
        let (operation, control) = resolve_one_shot_request(&request)?;
        if operation.is_theme_operation() {
            return Err(BindingError::invalid_argument(
                "transport resource ceilings apply only to diagram operations",
            ));
        }
        let (admitted, engine) = operation.prepare_with_admission(
            || self.admit_operation(operation),
            || {
                let (options, base_options) =
                    crate::common::parse_one_shot_options_with_resource_ceiling(
                        request.options_json,
                        ceiling_profile_id,
                        ceiling_overrides,
                        allowed_request_limit_ids,
                        self,
                        operation.resource_scope(),
                        normalize,
                    )?;
                let engine = BindingEngine::from_parsed_options_for_contract(
                    Arc::new(*self),
                    &options,
                    base_options,
                    BindingEngineServices::new(),
                )?;
                control
                    .checkpoint_at(OperationPhase::Admission)
                    .map_err(BindingError::cancelled)?;
                Ok(engine)
            },
        )?;
        let output = engine.execute_admitted_output(
            admitted,
            request.source,
            request.uri,
            control,
            if include_theme_outcome {
                RenderOutputMode::WithMetadata
            } else {
                RenderOutputMode::Data
            },
        )?;
        Ok((output.data.into_bytes(), output.details.theme_outcome))
    }

    /// Executes only SVG rendering, without result metadata or the general operation dispatcher.
    ///
    /// Uses the same request preparation, artifact admission, services, resource validation and
    /// cancellation checkpoints as `execute_once_data_with_services` for an `svg` request.
    pub fn render_svg_once_data_with_services(
        &self,
        source: &[u8],
        options_json: &[u8],
        services: BindingEngineServices,
        operation_control: Option<OperationControl>,
    ) -> Result<Vec<u8>, BindingError> {
        let request = BindingOperationRequest {
            operation_control,
            ..BindingOperationRequest::new("svg", source).with_options_json(options_json)
        };
        let (operation, control) = resolve_one_shot_request(&request)?;
        let PreparedEngineExecution {
            engine,
            control,
            admitted,
        } = self.prepare_engine_execution(operation, options_json, services, control)?;
        engine
            .execute_admitted_output(admitted, source, None, control, RenderOutputMode::Data)
            .map(BindingOperationOutput::into_data)
    }

    /// Executes only diagram analysis JSON, without the general operation dispatcher.
    ///
    /// Uses the same request preparation, artifact admission, services, resource validation and
    /// cancellation checkpoints as `execute_once_data_with_services` for an `analysis-json` request.
    pub fn analyze_json_once_data_with_services(
        &self,
        source: &[u8],
        options_json: &[u8],
        services: BindingEngineServices,
        operation_control: Option<OperationControl>,
    ) -> Result<Vec<u8>, BindingError> {
        let request = BindingOperationRequest {
            operation_control,
            ..BindingOperationRequest::new("analysis-json", source).with_options_json(options_json)
        };
        let (operation, control) = resolve_one_shot_request(&request)?;
        let PreparedEngineExecution {
            engine, control, ..
        } = self.prepare_engine_execution(operation, options_json, services, control)?;
        execute_controlled_output(&control, || {
            engine
                .execute_cached_analysis(operation.key(), source, None, &control)
                .map(BindingOperationOutput::plain)
        })
        .map(BindingOperationOutput::into_data)
    }
}

impl BindingEngine {
    /// Executes a session render request using one-shot JSON option semantics and without metadata.
    #[doc(hidden)]
    #[cfg(feature = "svg-slim")]
    pub fn execute_session_render_data(
        &self,
        request: BindingOperationRequest<'_>,
    ) -> Result<Vec<u8>, BindingError> {
        self.execute_session_render(request, RenderOutputMode::Data)
            .map(BindingOperationExecution::into_data)
    }

    /// Executes a session render request using one-shot JSON option semantics and with metadata.
    #[doc(hidden)]
    #[cfg(feature = "svg-slim")]
    pub fn execute_session_render_result(
        &self,
        request: BindingOperationRequest<'_>,
    ) -> Result<BindingOperationResult, BindingError> {
        self.execute_session_render(request, RenderOutputMode::WithMetadata)
            .and_then(|execution| execution.into_result(self.runtime_policy_id()))
    }

    #[cfg(feature = "svg-slim")]
    fn execute_session_render(
        &self,
        request: BindingOperationRequest<'_>,
        mode: RenderOutputMode,
    ) -> Result<BindingOperationExecution, BindingError> {
        let (operation, control) = resolve_one_shot_request(&request)?;
        let (_, config) = operation.prepare_with_admission(
            || self.admit_operation(operation),
            || {
                crate::common::validate_one_shot_resource_options(
                    request.options_json,
                    operation.resource_scope(),
                )?;
                let config = match request.options_json {
                    b"" | b"{}" => None,
                    options => Some(self.session_render_config(options)?),
                };
                control
                    .checkpoint_at(OperationPhase::Admission)
                    .map_err(BindingError::cancelled)?;
                Ok(config)
            },
        )?;
        let override_renderer;
        let render = if let Some(config) = config {
            override_renderer = self.materialize_session_render(config, operation.key())?;
            &override_renderer
        } else {
            self.validate_svg_outlines(operation.key())?;
            self.render_engine()
        };
        let output = execute_controlled_output(&control, || match operation.key() {
            OperationKey::Svg => {
                render.render_svg_output(request.source, control.clone(), mode.metadata(), None)
            }
            OperationKey::LayoutJson => render
                .layout_json(request.source, control.clone())
                .map(BindingOperationOutput::plain),
            OperationKey::DrawListJson => render
                .draw_list(request.source, control.clone(), mode)
                .map(BindingOperationOutput::plain),
            OperationKey::DrawListBin => render
                .draw_list(
                    request.source,
                    control.clone(),
                    RenderOutputMode::DrawListBinary,
                )
                .map(BindingOperationOutput::plain),
            OperationKey::EdgeGeometryJson => render
                .edge_geometry_json(request.source, control.clone())
                .map(BindingOperationOutput::plain),
            _ => Err(BindingError::invalid_argument(
                "unsupported render session operation",
            )),
        })?;
        Ok(BindingOperationExecution { operation, output })
    }

    /// Executes one operation against this immutable reusable engine.
    pub fn execute(
        &self,
        request: BindingOperationRequest<'_>,
    ) -> Result<BindingOperationResult, BindingError> {
        self.execute_with_decoded_options(request, None)
    }

    /// Executes a reusable request with options already decoded by the transport.
    #[doc(hidden)]
    pub fn execute_with_decoded_options<'a>(
        &self,
        request: BindingOperationRequest<'a>,
        options: Option<DecodedOperationOptions<'a>>,
    ) -> Result<BindingOperationResult, BindingError> {
        self.execute_request(request, options, RenderOutputMode::WithMetadata)
            .and_then(|execution| execution.into_result(self.runtime_policy_id()))
    }

    /// Executes one operation without producing result metadata.
    pub fn execute_data(
        &self,
        request: BindingOperationRequest<'_>,
    ) -> Result<Vec<u8>, BindingError> {
        self.execute_data_with_decoded_options(request, None)
    }

    /// Executes a data-only request with options already decoded by the transport.
    #[doc(hidden)]
    pub fn execute_data_with_decoded_options<'a>(
        &self,
        request: BindingOperationRequest<'a>,
        options: Option<DecodedOperationOptions<'a>>,
    ) -> Result<Vec<u8>, BindingError> {
        self.execute_request(request, options, RenderOutputMode::Data)
            .map(BindingOperationExecution::into_data)
    }

    /// Executes a data-only request and projects its output to owned UTF-8 for the transport.
    /// `invalid_utf8` classifies invalid producer bytes after successful operation execution.
    #[doc(hidden)]
    pub fn execute_data_text_with_decoded_options<'a>(
        &self,
        request: BindingOperationRequest<'a>,
        options: Option<DecodedOperationOptions<'a>>,
        invalid_utf8: impl FnOnce(Utf8Error) -> BindingError,
    ) -> Result<String, BindingError> {
        self.execute_request(request, options, RenderOutputMode::Data)?
            .output
            .data
            .into_text()
            .map_err(invalid_utf8)
    }

    /// Executes data-only SVG as owned text using options already decoded by the transport.
    #[cfg(feature = "svg-slim")]
    #[doc(hidden)]
    pub fn execute_svg_text_with_decoded_options<'a>(
        &self,
        source: &'a [u8],
        options: Option<DecodedOperationOptions<'a>>,
        control: OperationControl,
    ) -> Result<String, BindingError> {
        let request =
            BindingOperationRequest::new(OperationKey::Svg.id(), source).with_control(control);
        self.execute_request(request, options, RenderOutputMode::Data)
            .and_then(BindingOperationExecution::into_svg_text)
    }

    /// Executes data-only SVG with a request-local ID from a typed transport.
    #[cfg(feature = "svg-slim")]
    #[doc(hidden)]
    pub fn execute_svg_data_with_diagram_id(
        &self,
        source: &[u8],
        diagram_id: &str,
        control: OperationControl,
    ) -> Result<Vec<u8>, BindingError> {
        self.execute_svg_text_with_diagram_id(source, diagram_id, control)
            .map(String::into_bytes)
    }

    /// Executes data-only SVG as owned text with a request-local ID from a typed transport.
    #[cfg(feature = "svg-slim")]
    #[doc(hidden)]
    pub fn execute_svg_text_with_diagram_id(
        &self,
        source: &[u8],
        diagram_id: &str,
        control: OperationControl,
    ) -> Result<String, BindingError> {
        self.render_svg_direct_typed(
            source,
            crate::DirectSvgRequest {
                diagram_id: Some(diagram_id),
                ..Default::default()
            },
            control,
        )
    }

    /// Renders SVG as owned UTF-8 text using a typed request and this engine's cached defaults.
    /// A request timeout can shorten the supplied control's deadline.
    #[cfg(feature = "svg-slim")]
    pub fn render_svg_direct_typed(
        &self,
        source: &[u8],
        options: crate::DirectSvgRequest<'_>,
        control: OperationControl,
    ) -> Result<String, BindingError> {
        self.render_svg_direct_typed_with_profile(source, options, None, control)
    }

    /// Typed transport path for the full wire producer selection vocabulary.
    #[cfg(feature = "svg-slim")]
    #[doc(hidden)]
    pub fn render_svg_direct_typed_with_profile(
        &self,
        source: &[u8],
        options: crate::DirectSvgRequest<'_>,
        profile: Option<&str>,
        control: OperationControl,
    ) -> Result<String, BindingError> {
        let profile = match profile {
            Some(id) => Some(crate::svg_options::SvgOutputProfileSelection::from_id(id)?),
            None => options.output_profile.map(Into::into),
        };
        let control = options.control(control)?;
        let request =
            BindingOperationRequest::new(OperationKey::Svg.id(), source).with_control(control);
        self.execute_request_with_options(request, RenderOutputMode::Data, |_| {
            self.prepare_direct_svg_request(options, profile)
        })
        .and_then(BindingOperationExecution::into_svg_text)
    }

    fn execute_request<'a>(
        &self,
        request: BindingOperationRequest<'a>,
        options: Option<DecodedOperationOptions<'a>>,
        mode: RenderOutputMode,
    ) -> Result<BindingOperationExecution, BindingError> {
        let (request, options) = match options {
            Some(options) => (
                request.with_options_json(options.json.as_bytes()),
                BindingRequestOptions::Decoded(options),
            ),
            None => {
                let options = BindingRequestOptions::Raw(request.options_json);
                (request, options)
            }
        };
        self.execute_request_with_options(request, mode, |operation| {
            self.prepare_request_overlay(operation, options)
        })
    }

    fn execute_request_with_options(
        &self,
        request: BindingOperationRequest<'_>,
        mode: RenderOutputMode,
        prepare_options: impl FnOnce(
            BindingOperationKind,
        )
            -> Result<crate::engine::PreparedRequestOverlay, BindingError>,
    ) -> Result<BindingOperationExecution, BindingError> {
        let operation = request.resolve_operation()?;
        let control = request.control_or_default();
        control
            .checkpoint_at(OperationPhase::Admission)
            .map_err(BindingError::cancelled)?;
        if operation.is_theme_operation() {
            let admitted = self.admit_operation(operation)?;
            let output =
                execute_theme_output(admitted, request.source, request.options_json, &control)?;
            return Ok(BindingOperationExecution { operation, output });
        }
        let (admitted, prepared) = operation.prepare_with_admission(
            || self.admit_operation(operation),
            || prepare_options(operation),
        )?;
        let output = match prepared {
            crate::engine::PreparedRequestOverlay::Unchanged => self.execute_admitted_output(
                admitted,
                request.source,
                request.uri,
                control.clone(),
                mode,
            ),
            #[cfg(feature = "svg-slim")]
            crate::engine::PreparedRequestOverlay::Svg(overlay) => {
                self.execute_svg_override(overlay, request.source, control.clone(), mode.metadata())
            }
            crate::engine::PreparedRequestOverlay::Override(configs) => self
                .execute_request_projection(
                    admitted,
                    *configs,
                    request.source,
                    request.uri,
                    control.clone(),
                    mode,
                ),
        }?;
        control
            .checkpoint_at(OperationPhase::Postprocess)
            .map_err(BindingError::cancelled)?;
        Ok(BindingOperationExecution { operation, output })
    }

    pub(crate) fn execute_admitted_output(
        &self,
        admitted: AdmittedArtifactOperation,
        source: &[u8],
        uri: Option<&[u8]>,
        control: OperationControl,
        mode: RenderOutputMode,
    ) -> Result<BindingOperationOutput, BindingError> {
        let include_metadata = mode.metadata();
        #[cfg(feature = "svg-slim")]
        self.validate_svg_outlines(admitted.operation().key())?;
        execute_controlled_output(&control, || match admitted.operation().key() {
            OperationKey::ExportThemePreset | OperationKey::ResolveTheme => {
                unreachable!("theme operations own their request options")
            }
            OperationKey::Png => self.render_png_output(source, control.clone(), include_metadata),
            OperationKey::Jpeg => {
                self.render_jpeg_output(source, control.clone(), include_metadata)
            }
            OperationKey::Pdf => self.render_pdf_output(source, control.clone(), include_metadata),
            OperationKey::Svg => self.render_svg_output(source, control.clone(), include_metadata),
            OperationKey::SvgPlanJson => self
                .svg_plan_json_data(source, control.clone())
                .map(BindingOperationOutput::plain),
            #[cfg(feature = "ascii")]
            OperationKey::Ascii => self
                .render_ascii_output(source, control.clone(), include_metadata)
                .map(|(output, theme_outcome)| {
                    BindingOperationOutput::ascii(output, theme_outcome, include_metadata)
                }),
            #[cfg(not(feature = "ascii"))]
            OperationKey::Ascii => self
                .render_ascii_data(source, control.clone())
                .map(BindingOperationOutput::plain),
            OperationKey::SemanticJson => {
                let control = control
                    .clone()
                    .with_input_resource_policy(self.semantic_resources);
                let result = self.parse_json_data_controlled(source, &control);
                finish_semantic_json(result, &control)
            }
            OperationKey::LayoutJson => self
                .layout_json_data(source, control.clone())
                .map(BindingOperationOutput::plain),
            OperationKey::DrawListJson => self
                .draw_list_data(source, control.clone(), mode)
                .map(BindingOperationOutput::plain),
            OperationKey::DrawListBin => self
                .draw_list_data(source, control.clone(), RenderOutputMode::DrawListBinary)
                .map(BindingOperationOutput::plain),
            OperationKey::EdgeGeometryJson => self
                .edge_geometry_json_data(source, control.clone())
                .map(BindingOperationOutput::plain),
            operation @ (OperationKey::AnalysisJson
            | OperationKey::AnalysisFactsJson
            | OperationKey::ValidationJson
            | OperationKey::DocumentAnalysisJson
            | OperationKey::DocumentAnalysisFactsJson) => self
                .execute_cached_analysis(operation, source, uri, &control)
                .map(BindingOperationOutput::plain),
        })
    }
}

pub(crate) fn operation_result(
    operation: BindingOperationKind,
    runtime_policy_id: &'static str,
    output: BindingOperationOutput,
) -> Result<BindingOperationResult, BindingError> {
    let BindingOperationOutput { data, details } = output;
    let data_bytes = data.as_bytes();
    let byte_length = u64::try_from(data_bytes.len()).map_err(|_| {
        BindingError::internal("operation result byte length exceeds unsigned 64-bit range")
    })?;
    #[cfg(feature = "svg-slim")]
    let svg_viewport = if operation.key() == OperationKey::Svg {
        crate::svg_viewport::from_svg(data_bytes)?
    } else {
        None
    };
    let metadata = BindingOperationMetadata::from_execution(
        operation,
        runtime_policy_id,
        byte_length,
        details,
        #[cfg(feature = "svg-slim")]
        svg_viewport,
    )?;

    Ok(BindingOperationResult {
        operation,
        media_type: operation.media_type(),
        data,
        metadata,
    })
}

fn resolve_one_shot_request(
    request: &BindingOperationRequest<'_>,
) -> Result<(BindingOperationKind, OperationControl), BindingError> {
    let operation = request.resolve_operation()?;
    let control = request.control_or_default();
    control
        .checkpoint_at(OperationPhase::Admission)
        .map_err(BindingError::cancelled)?;
    Ok((operation, control))
}

pub fn compiled_operation_kind_ids() -> Vec<&'static str> {
    BindingOperationKind::all()
        .filter(|operation| operation.is_compiled())
        .map(|operation| operation.operation_id())
        .collect()
}

#[cfg(feature = "draw-list")]
impl ValidatedArtifactContract {
    /// Encode MDLB under the existing DrawList admission and budget.
    pub fn draw_list_binary_once_with_services(
        &self,
        source: &[u8],
        options_json: &[u8],
        services: BindingEngineServices,
        control: OperationControl,
    ) -> Result<Vec<u8>, BindingError> {
        let request = BindingOperationRequest::new(OperationKey::DrawListJson.id(), source)
            .with_options_json(options_json)
            .with_control(control);
        self.execute_once_request(request, services, RenderOutputMode::DrawListBinary)
            .map(|(execution, _)| execution.into_data())
    }
}

#[cfg(feature = "draw-list")]
impl BindingEngine {
    /// Merge request options over the engine's immutable defaults and resource ceiling.
    pub fn draw_list_binary_with_options(
        &self,
        source: &[u8],
        options_json: &[u8],
        control: OperationControl,
    ) -> Result<Vec<u8>, BindingError> {
        let request = BindingOperationRequest::new(OperationKey::DrawListJson.id(), source)
            .with_options_json(options_json)
            .with_control(control);
        self.execute_request(request, None, RenderOutputMode::DrawListBinary)
            .map(BindingOperationExecution::into_data)
    }

    /// Project the admitted DrawList request as MDLB using the transport's decoded options.
    #[doc(hidden)]
    pub fn execute_draw_list_binary_with_decoded_options<'a>(
        &self,
        source: &'a [u8],
        options: Option<DecodedOperationOptions<'a>>,
        control: OperationControl,
    ) -> Result<Vec<u8>, BindingError> {
        let request = BindingOperationRequest::new(OperationKey::DrawListJson.id(), source)
            .with_control(control);
        self.execute_request(request, options, RenderOutputMode::DrawListBinary)
            .map(BindingOperationExecution::into_data)
    }

    /// Web render sessions use one-shot option semantics for every output.
    #[doc(hidden)]
    pub fn execute_session_draw_list_binary(
        &self,
        source: &[u8],
        options_json: &[u8],
        control: OperationControl,
    ) -> Result<Vec<u8>, BindingError> {
        let request = BindingOperationRequest::new("draw-list-json", source)
            .with_options_json(options_json)
            .with_control(control);
        self.execute_session_render(request, RenderOutputMode::DrawListBinary)
            .map(BindingOperationExecution::into_data)
    }
}

impl BindingOperationKind {
    #[must_use]
    pub fn is_compiled(self) -> bool {
        operation_is_compiled(self.key())
    }
}

#[cfg(test)]
mod tests;
