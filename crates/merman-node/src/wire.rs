#[cfg(not(feature = "svg"))]
compile_error!("the Node candidates must be built with the direct static SVG feature set");

#[cfg(not(feature = "layout-cytoscape"))]
compile_error!("the Node candidates require the static layout-cytoscape capability recipe");

#[cfg(not(feature = "layout-dagre"))]
compile_error!("the Node candidates require the static layout-dagre capability recipe");

#[cfg(not(feature = "layout-elk"))]
compile_error!("the Node candidates require the static layout-elk capability recipe");

use std::borrow::Cow;
use std::str::Utf8Error;
use std::sync::LazyLock;
use std::time::Duration;

#[cfg(not(target_arch = "wasm32"))]
use merman_bindings_core::transport_boundary::catch_transport_unwind;
use merman_bindings_core::{
    BINDING_OPERATION_SCHEMA_VERSION, BindingEngine, BindingEngineServices, BindingError,
    BindingErrorBody, BindingErrorKind, BindingStatus, BoundPreparedSource,
    DecodedOperationOptions, OperationControl, OperationKey, OperationPhase,
    RUNTIME_CATALOG_MAX_SAFE_INTEGER, build_icon_registry_from_json,
};
use serde::Serialize;
use serde_json::Value;

mod contract;
#[cfg(feature = "transport-napi")]
mod direct_svg;
mod json;

use contract::{NODE_BINDING_RESULT_PAYLOAD_VERSION, node_artifact_contract, node_wire_contract};
pub(crate) use contract::{NodeTransportKind, runtime_catalog_wire, transport_identity_wire};
#[cfg(feature = "transport-napi")]
pub(crate) use direct_svg::{
    DirectSvgOptions, direct_svg_field_limits, execute_draw_list_with_admitted_control,
    execute_svg_typed, execute_svg_with_admitted_control,
};
#[cfg(feature = "transport-napi")]
use json::OPERATION_OPTIONS_JSON_LABEL;
#[cfg(not(feature = "transport-napi"))]
use json::validate_document_bytes;
use json::{
    NodeOperationRequest, decode_operation_request_options, deserialize_bounded_json, ensure_field,
    parse_operation_request_framing, scan_bounded_json_text, serialize_bounded_json,
    validate_binding_options, validate_bounded_json_text,
};
#[cfg(feature = "transport-napi")]
pub(crate) use json::{caller_options_error, ensure_field_bytes, validate_document_bytes};

#[derive(Debug, Serialize)]
struct SuccessEnvelope<'a> {
    version: u32,
    ok: bool,
    result: SuccessResult<'a>,
}

#[derive(Debug, Serialize)]
struct SuccessResult<'a> {
    operation_id: &'static str,
    media_type: &'static str,
    data: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    metadata_json: Option<&'a str>,
}

impl<'a> SuccessEnvelope<'a> {
    fn new(operation: OperationKey, data: &'a str, metadata_json: Option<&'a str>) -> Self {
        Self {
            version: NODE_BINDING_RESULT_PAYLOAD_VERSION,
            ok: true,
            result: SuccessResult {
                operation_id: operation.id(),
                media_type: operation.spec().media_type,
                data,
                metadata_json,
            },
        }
    }
}

#[derive(Debug, Serialize)]
struct ErrorEnvelope<'a> {
    version: u32,
    ok: bool,
    error: BindingErrorBody<'a, Value>,
}

#[cfg(test)]
pub(crate) fn create_engine(options_json: &str) -> Result<BindingEngine, BindingError> {
    create_engine_with_icon_packs(options_json, None).map(|(engine, _)| engine)
}

pub(crate) fn create_engine_with_icon_packs(
    options_json: &str,
    icon_packs_json: Option<&str>,
) -> Result<(BindingEngine, BindingEngineServices), BindingError> {
    binding_boundary(|| {
        validate_binding_options(options_json)?;
        let mut services = BindingEngineServices::new();
        if let Some(packs) = icon_packs_json {
            services =
                services.with_icon_registry(build_icon_registry_from_json(packs.as_bytes())?);
        }
        let engine = node_artifact_contract()
            .create_engine_with_services(options_json.as_bytes(), services.clone())?;
        Ok((engine, services))
    })
}

pub(crate) fn warmup(engine: &BindingEngine) -> Result<(), BindingError> {
    binding_boundary(|| engine.warmup())
}

pub(crate) fn prepare_source(
    engine: &BindingEngine,
    source: &str,
    services: &BindingEngineServices,
) -> Result<BoundPreparedSource, BindingError> {
    binding_boundary(|| {
        ensure_field(
            source,
            "operation request source",
            node_wire_contract().fields.source_utf8_bytes,
        )
        .map_err(json::caller_options_error)?;
        engine
            .prepare_source(source.as_bytes(), OperationControl::new())?
            .bind_services(services.clone())
    })
}

fn validate_prepared_options(options_json: Option<&str>) -> Result<&str, BindingError> {
    let options = options_json.unwrap_or_default();
    if options_json.is_some() {
        let label = "operation request options_json";
        let contract = node_wire_contract();
        ensure_field(options, label, contract.fields.options_json_utf8_bytes)
            .map_err(json::caller_options_error)?;
        validate_bounded_json_text(options, label, contract.documents.binding_options)
            .map_err(json::caller_options_error)?;
    }
    Ok(options)
}

pub(crate) fn render_prepared_svg(
    prepared: &BoundPreparedSource,
    options_json: Option<&str>,
    timeout_ms: Option<u32>,
) -> Result<String, BindingError> {
    let control = admitted_operation_control(timeout_ms);
    binding_boundary(|| {
        let options = validate_prepared_options(options_json)?;
        direct_svg_response(prepared.render_svg_text(options.as_bytes(), control)?)
    })
}

pub(crate) fn render_prepared_draw_list_json(
    prepared: &BoundPreparedSource,
    options_json: Option<&str>,
    timeout_ms: Option<u32>,
) -> Result<String, BindingError> {
    let control = admitted_operation_control(timeout_ms);
    binding_boundary(|| {
        let options = validate_prepared_options(options_json)?;
        direct_draw_list_response(prepared.draw_list_json_text(options.as_bytes(), control)?)
    })
}

#[cfg(feature = "draw-list")]
pub(crate) fn render_prepared_draw_list_binary(
    prepared: &BoundPreparedSource,
    options_json: Option<&str>,
    timeout_ms: Option<u32>,
) -> Result<Vec<u8>, BindingError> {
    let control = admitted_operation_control(timeout_ms);
    binding_boundary(|| {
        let options = validate_prepared_options(options_json)?;
        let data = prepared.draw_list_binary(options.as_bytes(), control)?;
        validate_response_data_bytes(data.len())?;
        Ok(data)
    })
}

#[cfg(feature = "transport-napi")]
pub(crate) fn render_prepared_svg_typed(
    prepared: &BoundPreparedSource,
    diagram_id: Option<&str>,
    profile: Option<&str>,
    timeout_ms: Option<u32>,
) -> Result<String, BindingError> {
    let control = admitted_operation_control(timeout_ms);
    binding_boundary(|| {
        direct_svg_response(prepared.render_svg_typed(diagram_id, profile, control)?)
    })
}

pub(crate) const MAX_BATCH_ITEMS: u32 = 64;

pub(crate) fn batch_input_limit() -> usize {
    node_wire_contract().documents.request.max_utf8_bytes
}

pub(crate) fn validate_batch_count(count: usize) -> Result<(), BindingError> {
    if count > MAX_BATCH_ITEMS as usize {
        return Err(json::caller_options_error(format!(
            "SVG batch exceeds the {MAX_BATCH_ITEMS}-item limit"
        )));
    }
    Ok(())
}

pub(crate) fn add_batch_input_bytes(used: &mut usize, bytes: usize) -> Result<(), BindingError> {
    *used = used.saturating_add(bytes);
    let limit = batch_input_limit();
    if *used > limit {
        return Err(json::caller_options_error(format!(
            "SVG batch exceeds the {limit}-byte aggregate request limit"
        )));
    }
    Ok(())
}

pub(crate) fn execute_batch(
    engine: &BindingEngine,
    requests: &[String],
    control: OperationControl,
) -> Result<Vec<Result<String, BindingError>>, BindingError> {
    validate_batch_count(requests.len())?;
    let mut input_bytes = 0;
    for request in requests {
        add_batch_input_bytes(&mut input_bytes, request.len())?;
    }
    let mut output_bytes: usize = 0;
    Ok(requests
        .iter()
        .map(|request| {
            binding_boundary(|| {
                control
                    .checkpoint_at(OperationPhase::Admission)
                    .map_err(BindingError::cancelled)?;
                let request = parse_operation_request_framing(request)?;
                let timeout = request.timeout_ms();
                let item_control = match timeout {
                    Some(timeout) => control
                        .child()
                        .with_deadline(Duration::from_millis(u64::from(timeout))),
                    None => control.child(),
                };
                let svg = execute_framed_request(
                    engine,
                    request,
                    item_control,
                    timeout,
                    SuccessResponse::Svg,
                )?;
                add_batch_svg_bytes(&mut output_bytes, svg.len())?;
                Ok(svg)
            })
        })
        .collect())
}

fn add_batch_svg_bytes(used: &mut usize, bytes: usize) -> Result<(), BindingError> {
    let total = used.saturating_add(bytes);
    let limit = node_wire_contract().fields.data_utf8_bytes;
    if total > limit {
        return Err(BindingError::resource_limit(
            "postprocess",
            "max_batch_svg_bytes",
            total as u64,
            limit as u64,
            "node-batch",
            format!("SVG batch exceeds the {limit}-byte aggregate output limit"),
        ));
    }
    *used = total;
    Ok(())
}

pub(crate) fn disposed_error() -> BindingError {
    BindingError::invalid_argument("Node transport engine has been disposed")
}

pub(crate) fn metadata_wire_for_engine(
    engine: &BindingEngine,
    id: &str,
) -> Result<String, BindingError> {
    binding_boundary(|| metadata_wire_inner_for_engine(engine, id))
}

fn metadata_wire_inner_for_engine(
    engine: &BindingEngine,
    id: &str,
) -> Result<String, BindingError> {
    let contract = node_wire_contract();
    if id.is_empty() {
        return Err(BindingError::invalid_argument(
            "Node metadata id must be non-empty",
        ));
    }
    ensure_field(id, "metadata id", contract.fields.metadata_id_utf8_bytes)
        .map_err(caller_argument_error)?;
    let bytes = engine.metadata_json(id)?;
    let text = String::from_utf8(bytes)
        .map_err(|error| BindingError::internal(format!("Node metadata was not UTF-8: {error}")))?;
    deserialize_bounded_json::<Value>(&text, "metadata", contract.documents.metadata)
        .map_err(producer_error)?;
    Ok(text)
}

#[cfg(test)]
pub(crate) fn execute_wire(engine: &BindingEngine, request_json: &str) -> String {
    execute_wire_with_control(engine, request_json, admitted_operation_control(None))
}

#[cfg(test)]
pub(crate) fn execute_wire_with_control(
    engine: &BindingEngine,
    request_json: &str,
    control: OperationControl,
) -> String {
    execute_wire_with_admitted_control(engine, request_json, control, None)
}

pub(crate) fn execute_wire_with_admitted_control(
    engine: &BindingEngine,
    request_json: &str,
    control: OperationControl,
    admitted_timeout_ms: Option<u32>,
) -> String {
    match binding_boundary(|| {
        execute_wire_inner(
            engine,
            request_json,
            control,
            admitted_timeout_ms,
            SuccessResponse::Envelope,
        )
    }) {
        Ok(response) => response,
        Err(error) => error_envelope(&error),
    }
}

#[cfg(any(feature = "transport-wasm", test))]
pub(crate) fn execute_svg_response_with_admitted_control(
    engine: &BindingEngine,
    request_json: &str,
    control: OperationControl,
    admitted_timeout_ms: Option<u32>,
) -> Result<String, BindingError> {
    binding_boundary(|| {
        execute_wire_inner(
            engine,
            request_json,
            control,
            admitted_timeout_ms,
            SuccessResponse::Svg,
        )
    })
}

pub(crate) fn admitted_operation_control(timeout_ms: Option<u32>) -> OperationControl {
    timeout_ms.map_or_else(OperationControl::new, |timeout_ms| {
        OperationControl::new().with_deadline(Duration::from_millis(u64::from(timeout_ms)))
    })
}

enum SuccessResponse {
    Envelope,
    Svg,
}

fn execute_wire_inner(
    engine: &BindingEngine,
    request_json: &str,
    control: OperationControl,
    admitted_timeout_ms: Option<u32>,
    success_response: SuccessResponse,
) -> Result<String, BindingError> {
    let request = parse_operation_request_framing(request_json)?;
    execute_framed_request(
        engine,
        request,
        control,
        admitted_timeout_ms,
        success_response,
    )
}

fn execute_framed_request(
    engine: &BindingEngine,
    request: NodeOperationRequest,
    control: OperationControl,
    admitted_timeout_ms: Option<u32>,
    success_response: SuccessResponse,
) -> Result<String, BindingError> {
    let (key, options) = admit_framed_request(&request, &control, admitted_timeout_ms)?;
    if matches!(success_response, SuccessResponse::Svg)
        && (request.include_metadata || key != OperationKey::Svg)
    {
        return Err(BindingError::invalid_argument(
            "Node direct SVG response requires a data-only SVG request",
        ));
    }
    let operation_request = request.binding_request().with_control(control);
    if request.include_metadata {
        return success_envelope(&engine.execute_with_decoded_options(operation_request, options)?);
    }
    let data =
        engine.execute_data_text_with_decoded_options(operation_request, options, |error| {
            response_data_utf8_error(key, error)
        })?;
    match success_response {
        SuccessResponse::Envelope => success_data_envelope(key, &data, None),
        SuccessResponse::Svg => direct_svg_response(data),
    }
}

fn admit_framed_request<'a>(
    request: &'a NodeOperationRequest,
    control: &OperationControl,
    admitted_timeout_ms: Option<u32>,
) -> Result<(OperationKey, Option<DecodedOperationOptions<'a>>), BindingError> {
    let operation = request.binding_request().resolve_operation()?;
    validate_wire_control(request, control, admitted_timeout_ms)?;
    let options = admitted_options(request.options_json.as_deref(), control)?;
    Ok((operation.key(), options))
}

fn admitted_options<'a>(
    options_json: Option<&'a str>,
    control: &OperationControl,
) -> Result<Option<DecodedOperationOptions<'a>>, BindingError> {
    let options = decode_operation_request_options(options_json)?;
    control
        .checkpoint_at(OperationPhase::Admission)
        .map_err(BindingError::cancelled)?;
    Ok(options)
}

// Both producers accept the same bounded data-only frame. Binary is an alternate
// encoding of draw-list-json and never enters the UTF-8 success envelope.
#[cfg(feature = "draw-list")]
pub(crate) fn execute_draw_list_binary(
    engine: &BindingEngine,
    request_json: &str,
    control: OperationControl,
    admitted_timeout_ms: Option<u32>,
) -> Result<Vec<u8>, BindingError> {
    binding_boundary(|| {
        let request = parse_operation_request_framing(request_json)?;
        let (key, options) = admit_framed_request(&request, &control, admitted_timeout_ms)?;
        if request.include_metadata || key != OperationKey::DrawListJson {
            return Err(BindingError::invalid_argument(
                "Node binary DrawList requires a data-only draw-list-json request",
            ));
        }
        let data = engine.execute_draw_list_binary_with_decoded_options(
            request.binding_request().source(),
            options,
            control,
        )?;
        validate_response_data_bytes(data.len())?;
        Ok(data)
    })
}

fn validate_wire_control(
    request: &NodeOperationRequest,
    control: &OperationControl,
    admitted_timeout_ms: Option<u32>,
) -> Result<(), BindingError> {
    control
        .checkpoint_at(OperationPhase::Admission)
        .map_err(BindingError::cancelled)?;
    let request_timeout_ms = request.timeout_ms();
    match (request_timeout_ms, admitted_timeout_ms) {
        (Some(requested), Some(admitted)) if requested != admitted => {
            return Err(BindingError::invalid_argument(
                "Node operation-control timeout does not match transport admission",
            ));
        }
        (None, Some(_)) => {
            return Err(BindingError::invalid_argument(
                "Node transport admitted a timeout missing from the operation request",
            ));
        }
        (Some(_), None) => {
            return Err(BindingError::invalid_argument(
                "Node operation request timeout is missing transport admission",
            ));
        }
        (Some(_), Some(_)) | (None, None) => {}
    }
    Ok(())
}

pub(crate) fn error_envelope(error: &BindingError) -> String {
    match transport_unwind_boundary(|| try_error_envelope(error)) {
        Ok(Ok(envelope)) => envelope,
        Ok(Err(_)) => fallback_error_envelope(),
        Err(()) => fallback_panic_envelope(),
    }
}

fn success_envelope(
    result: &merman_bindings_core::BindingOperationResult,
) -> Result<String, BindingError> {
    let contract = node_wire_contract();
    let operation = result.operation();
    let media_type = result.media_type();
    let operation_id = operation.operation_id();
    let data_length = u64::try_from(result.data().len()).map_err(|_| {
        BindingError::internal("Node response data length exceeds the unsigned 64-bit range")
    })?;
    ensure_field(
        operation_id,
        "response operation_id",
        contract.fields.operation_id_utf8_bytes,
    )
    .map_err(producer_error)?;
    ensure_field(
        media_type,
        "response media_type",
        contract.fields.media_type_utf8_bytes,
    )
    .map_err(producer_error)?;
    let metadata = result.metadata();
    if metadata.version() != BINDING_OPERATION_SCHEMA_VERSION
        || metadata.operation_id() != operation_id
        || metadata.media_type() != media_type
        || metadata.runtime_policy() != "deterministic"
        || metadata.byte_length() != data_length
    {
        return Err(BindingError::internal(
            "Node operation metadata does not match its result envelope",
        ));
    }

    let metadata_json = std::str::from_utf8(metadata.json_bytes()).map_err(|error| {
        BindingError::internal(format!("binding metadata was not UTF-8: {error}"))
    })?;
    ensure_field(
        metadata_json,
        "response metadata_json",
        contract.fields.metadata_json_utf8_bytes,
    )
    .map_err(producer_error)?;
    deserialize_bounded_json::<Value>(
        metadata_json,
        "nested operation metadata",
        contract.documents.metadata,
    )
    .map_err(producer_error)?;

    let key = operation.key();
    let data = result
        .data_text()
        .map_err(|error| response_data_utf8_error(key, error))?;
    success_data_envelope(key, data, Some(metadata_json))
}

fn success_data_envelope(
    operation: OperationKey,
    data: &str,
    metadata_json: Option<&str>,
) -> Result<String, BindingError> {
    validate_response_data_bytes(data.len())?;
    serialize_bounded_json(
        &SuccessEnvelope::new(operation, data, metadata_json),
        "response",
        node_wire_contract().documents.response,
    )
    .map_err(producer_error)
}

fn response_data_utf8_error(operation: OperationKey, error: Utf8Error) -> BindingError {
    let operation_id = operation.id();
    BindingError::internal(format!(
        "Node static-SVG candidate received non-UTF-8 output for `{operation_id}`: {error}"
    ))
}

fn validate_response_data_bytes(bytes: usize) -> Result<(), BindingError> {
    json::ensure_field_bytes(
        bytes,
        "response data",
        node_wire_contract().fields.data_utf8_bytes,
    )
    .map_err(producer_error)
}

fn direct_svg_response(data: String) -> Result<String, BindingError> {
    static EMPTY_ENVELOPE: LazyLock<(usize, Result<(), String>)> = LazyLock::new(|| {
        let envelope = serde_json::to_string(&SuccessEnvelope::new(OperationKey::Svg, "", None))
            .expect("the fixed SVG response envelope is serializable");
        let shape = scan_bounded_json_text(
            &envelope,
            "response",
            node_wire_contract().documents.response,
        );
        (envelope.len(), shape)
    });
    direct_operation_response(OperationKey::Svg, &EMPTY_ENVELOPE, data)
}

fn direct_draw_list_response(data: String) -> Result<String, BindingError> {
    static EMPTY_ENVELOPE: LazyLock<(usize, Result<(), String>)> = LazyLock::new(|| {
        let envelope =
            serde_json::to_string(&SuccessEnvelope::new(OperationKey::DrawListJson, "", None))
                .expect("the fixed DrawList response envelope is serializable");
        let shape = scan_bounded_json_text(
            &envelope,
            "response",
            node_wire_contract().documents.response,
        );
        (envelope.len(), shape)
    });
    direct_operation_response(OperationKey::DrawListJson, &EMPTY_ENVELOPE, data)
}

fn direct_operation_response(
    operation: OperationKey,
    empty_envelope: &(usize, Result<(), String>),
    data: String,
) -> Result<String, BindingError> {
    validate_response_data_bytes(data.len())?;
    let (envelope_bytes, shape) = empty_envelope;
    let limits = node_wire_contract().documents.response;
    // serde_json emits at most six bytes per UTF-8 byte (an ASCII control becomes \u00XX).
    // The raw data field already fits the decoded-string ceiling, and its escaped content
    // cannot change the fixed envelope shape.
    const MAX_JSON_BYTES_PER_INPUT_BYTE: usize = 6;
    if envelope_bytes.saturating_add(data.len().saturating_mul(MAX_JSON_BYTES_PER_INPUT_BYTE))
        > limits.max_utf8_bytes
    {
        let mut count = JsonByteCount(0);
        serde_json::to_writer(&mut count, &SuccessEnvelope::new(operation, &data, None)).map_err(
            |error| producer_error(format!("failed to serialize Node response: {error}")),
        )?;
        validate_document_bytes(count.0, "response", limits.max_utf8_bytes)
            .map_err(producer_error)?;
    }
    shape
        .as_ref()
        .map_err(|reason| producer_error(reason.clone()))?;
    Ok(data)
}

struct JsonByteCount(usize);

impl std::io::Write for JsonByteCount {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn try_error_envelope(error: &BindingError) -> Result<String, String> {
    let contract = node_wire_contract();
    let fields = contract.fields;
    validate_error_relation(error)?;
    ensure_field(
        error.status().code_name(),
        "error code_name",
        fields.error_code_name_utf8_bytes,
    )?;
    ensure_field(
        error.kind().id(),
        "error kind",
        fields.error_kind_utf8_bytes,
    )?;
    if let Some(capability_id) = error.capability_id() {
        ensure_field(
            capability_id,
            "error capability_id",
            fields.capability_id_utf8_bytes,
        )?;
    }
    let diagnostic = error.diagnostic_details();
    if diagnostic
        .and_then(|details| details.span)
        .is_some_and(|span| {
            span.start > RUNTIME_CATALOG_MAX_SAFE_INTEGER
                || span.end > RUNTIME_CATALOG_MAX_SAFE_INTEGER
        })
    {
        return Err("error diagnostic span exceeds the JSON-safe integer range".to_owned());
    }
    let message = bounded_text(error.message(), fields.error_message_utf8_bytes);
    let error = BindingErrorBody::with_js_details(error, &message)
        .map_err(|error| format!("failed to encode binding error details: {error}"))?;
    let envelope = ErrorEnvelope {
        version: NODE_BINDING_RESULT_PAYLOAD_VERSION,
        ok: false,
        error,
    };
    let json = serialize_bounded_json(&envelope, "error", contract.documents.error)?;
    validate_bounded_json_text(&json, "response", contract.documents.response)?;
    Ok(json)
}

fn validate_error_relation(error: &BindingError) -> Result<(), String> {
    if error.status() == BindingStatus::Ok {
        return Err("error envelopes cannot carry MERMAN_OK".to_owned());
    }
    let valid = match error.kind() {
        BindingErrorKind::Generic => error.capability_id().is_none(),
        BindingErrorKind::UnknownOperation => {
            error.status() == BindingStatus::UnsupportedOperation && error.capability_id().is_none()
        }
        BindingErrorKind::MissingCapability => {
            error.status() == BindingStatus::UnsupportedOperation && error.capability_id().is_some()
        }
        BindingErrorKind::Busy => error.status() == BindingStatus::Busy,
        BindingErrorKind::ReentrantCall => {
            error.status() == BindingStatus::InvalidArgument && error.capability_id().is_none()
        }
    };
    if !valid {
        return Err("binding error kind/status/capability relation is inconsistent".to_owned());
    }
    Ok(())
}

fn fallback_error_envelope() -> String {
    format!(
        "{{\"version\":{NODE_BINDING_RESULT_PAYLOAD_VERSION},\"ok\":false,\"error\":{{\"code\":9,\"code_name\":\"MERMAN_INTERNAL_ERROR\",\"kind\":\"generic\",\"capability_id\":null,\"message\":\"failed to encode a bounded Node transport error\"}}}}"
    )
}

fn fallback_panic_envelope() -> String {
    format!(
        "{{\"version\":{NODE_BINDING_RESULT_PAYLOAD_VERSION},\"ok\":false,\"error\":{{\"code\":8,\"code_name\":\"MERMAN_PANIC\",\"kind\":\"generic\",\"capability_id\":null,\"message\":\"a Rust panic was caught at the Node transport boundary\"}}}}"
    )
}

fn panic_error() -> BindingError {
    BindingError::new(
        BindingStatus::Panic,
        "a Rust panic was caught at the Node transport boundary",
    )
}

fn binding_boundary<T>(
    operation: impl FnOnce() -> Result<T, BindingError>,
) -> Result<T, BindingError> {
    match transport_unwind_boundary(operation) {
        Ok(result) => result,
        Err(()) => Err(panic_error()),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn transport_unwind_boundary<T>(operation: impl FnOnce() -> T) -> Result<T, ()> {
    catch_transport_unwind(operation).ok_or(())
}

#[cfg(target_arch = "wasm32")]
fn transport_unwind_boundary<T>(operation: impl FnOnce() -> T) -> Result<T, ()> {
    // The wasm-size profile uses panic=abort, so the WebAssembly candidate cannot promise the
    // recoverable native unwind boundary. All ordinary typed failures still share the same wire.
    Ok(operation())
}

fn bounded_text(value: &str, max_utf8_bytes: usize) -> Cow<'_, str> {
    if value.len() <= max_utf8_bytes {
        return Cow::Borrowed(value);
    }
    let suffix = "...";
    let mut end = max_utf8_bytes.saturating_sub(suffix.len());
    while !value.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    Cow::Owned(format!("{}{}", &value[..end], suffix))
}

#[cfg(feature = "transport-napi")]
pub(crate) fn binding_options_max_bytes() -> usize {
    node_wire_contract().fields.options_json_utf8_bytes
}

#[cfg(feature = "transport-napi")]
pub(crate) fn operation_request_max_bytes() -> usize {
    node_wire_contract().documents.request.max_utf8_bytes
}

#[cfg(feature = "transport-napi")]
pub(crate) fn metadata_id_max_bytes() -> usize {
    node_wire_contract().fields.metadata_id_utf8_bytes
}

#[cfg(feature = "transport-napi")]
pub(crate) const fn icon_packs_envelope_max_bytes() -> usize {
    use merman_bindings_core::IconRegistryResourceLimitId as Limit;

    // Mirror `merman_bindings_core::build_icon_registry_from_json`'s fixed envelope ceiling so
    // N-API rejects oversized icon-pack strings before allocating on the Rust heap.
    const MAX_PACKS: usize = Limit::MaxPacks.fixed_value() as usize;
    6 * (Limit::MaxInputBytes.fixed_value() as usize
        + MAX_PACKS * Limit::MaxPrefixBytes.fixed_value() as usize)
        + MAX_PACKS * br#"{"json":"","registrationName":""},"#.len()
        + 2
}

#[cfg(feature = "transport-napi")]
pub(crate) fn icon_packs_envelope_limit_error() -> BindingError {
    BindingError::invalid_argument(
        "icon pack JSON envelope exceeds the capacity derived from fixed registry limits",
    )
}

pub(crate) fn caller_argument_error(message: String) -> BindingError {
    BindingError::invalid_argument(format!("invalid Node transport field: {message}"))
}

fn producer_error(message: String) -> BindingError {
    BindingError::internal(format!("invalid Node transport output: {message}"))
}

#[cfg(test)]
mod tests;
