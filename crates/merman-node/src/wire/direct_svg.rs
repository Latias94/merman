//! Direct N-API SVG execution and its equivalent JSON wire limits.

use merman_bindings_core::{
    BindingEngine, BindingError, BindingOperationRequest, DirectSvgRequest, LayoutBackendOption,
    OperationControl, OperationKey, OperationPhase, SvgOutputProfileOption,
};
use serde::Serialize;

use super::{
    JsonByteCount, OPERATION_OPTIONS_JSON_LABEL, binding_boundary, caller_options_error,
    decode_operation_request_options, direct_draw_list_response, direct_svg_response, ensure_field,
    ensure_field_bytes, node_wire_contract, response_data_utf8_error, validate_document_bytes,
};

#[derive(Clone, Copy)]
pub(crate) enum DirectSvgOptions<'a> {
    Json(Option<&'a str>),
    DiagramId(&'a str),
}

impl<'a> DirectSvgOptions<'a> {
    fn json(self) -> Option<&'a str> {
        match self {
            Self::Json(json) => json,
            Self::DiagramId(_) => None,
        }
    }
}

pub(crate) fn execute_svg_with_admitted_control(
    engine: &BindingEngine,
    source: &str,
    options: DirectSvgOptions<'_>,
    control: OperationControl,
    admitted_timeout_ms: Option<u32>,
) -> Result<String, BindingError> {
    binding_boundary(|| {
        let fallback;
        let options = match options {
            DirectSvgOptions::DiagramId(id)
                if !direct_svg_id_fits(source, id, admitted_timeout_ms) =>
            {
                fallback =
                    prepare_direct_svg_id_fallback(source, id, &control, admitted_timeout_ms)?;
                DirectSvgOptions::Json(Some(fallback.as_str()))
            }
            options => {
                validate_direct_svg_framing(source, options.json(), admitted_timeout_ms)?;
                control
                    .checkpoint_at(OperationPhase::Admission)
                    .map_err(BindingError::cancelled)?;
                options
            }
        };
        let decoded = decode_operation_request_options(options.json())?;
        control
            .checkpoint_at(OperationPhase::Admission)
            .map_err(BindingError::cancelled)?;
        let data = match options {
            DirectSvgOptions::Json(_) => {
                engine.execute_svg_text_with_decoded_options(source.as_bytes(), decoded, control)?
            }
            DirectSvgOptions::DiagramId(id) => {
                engine.execute_svg_text_with_diagram_id(source.as_bytes(), id, control)?
            }
        };
        direct_svg_response(data)
    })
}

pub(crate) fn execute_svg_typed(
    engine: &BindingEngine,
    source: &str,
    options: DirectSvgRequest<'_>,
    profile: Option<&str>,
    control: OperationControl,
) -> Result<String, BindingError> {
    binding_boundary(|| {
        let profile = profile.or_else(|| {
            options.output_profile.map(|profile| match profile {
                SvgOutputProfileOption::Parity => "parity",
                SvgOutputProfileOption::Compact => "compact",
            })
        });
        validate_typed_svg_framing(source, options, profile)?;
        direct_svg_response(engine.render_svg_direct_typed_with_profile(
            source.as_bytes(),
            options,
            profile,
            control,
        )?)
    })
}

fn validate_typed_svg_framing(
    source: &str,
    options: DirectSvgRequest<'_>,
    profile: Option<&str>,
) -> Result<(), BindingError> {
    #[derive(Serialize)]
    struct Options<'a> {
        #[serde(skip_serializing_if = "Option::is_none")]
        svg: Option<Svg<'a>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        layout: Option<Layout>,
    }

    #[derive(Serialize)]
    struct Svg<'a> {
        #[serde(skip_serializing_if = "Option::is_none")]
        diagram_id: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        profile: Option<&'a str>,
    }

    #[derive(Serialize)]
    struct Layout {
        backend: LayoutBackendOption,
    }

    let contract = node_wire_contract();
    validate_direct_svg_source(source, contract.fields.source_utf8_bytes)?;
    let timeout = options
        .timeout_ms
        .map(u32::try_from)
        .transpose()
        .map_err(|_| caller_options_error("invalid SVG timeout".to_owned()))?;
    let has_svg = options.diagram_id.is_some() || profile.is_some();
    let has_options = has_svg || options.layout.is_some();
    let frame_bytes = direct_svg_frame_bytes(has_options, timeout);
    let options_bound = if has_options {
        128 + options
            .diagram_id
            .map_or(0, |id| id.len().saturating_mul(6))
    } else {
        0
    };
    let max = contract.documents.request.max_utf8_bytes;
    if options_bound <= contract.fields.options_json_utf8_bytes
        && frame_bytes
            .saturating_add(options_bound.saturating_mul(2))
            .saturating_add(source.len().saturating_mul(6))
            <= max
    {
        return Ok(());
    }
    let mut count = CompactJsonByteCount::default();
    if has_options {
        serde_json::to_writer(
            &mut count,
            &Options {
                svg: has_svg.then_some(Svg {
                    diagram_id: options.diagram_id,
                    profile,
                }),
                layout: options.layout.map(|backend| Layout { backend }),
            },
        )
        .map_err(direct_svg_size_error)?;
    }
    let mut request_bytes =
        JsonByteCount(frame_bytes - 2 + count.json_bytes + count.outer_escape_bytes);
    serde_json::to_writer(&mut request_bytes, source).map_err(direct_svg_size_error)?;
    validate_document_bytes(request_bytes.0, "operation request", max)
        .map_err(caller_options_error)?;
    ensure_field_bytes(
        count.json_bytes,
        OPERATION_OPTIONS_JSON_LABEL,
        contract.fields.options_json_utf8_bytes,
    )
    .map_err(caller_options_error)
}

pub(crate) fn execute_draw_list_with_admitted_control(
    engine: &BindingEngine,
    source: &str,
    options_json: Option<&str>,
    control: OperationControl,
    admitted_timeout_ms: Option<u32>,
) -> Result<String, BindingError> {
    binding_boundary(|| {
        validate_direct_operation_framing(
            DRAW_LIST_FRAME_BYTES,
            source,
            options_json,
            admitted_timeout_ms,
        )?;
        control
            .checkpoint_at(OperationPhase::Admission)
            .map_err(BindingError::cancelled)?;
        let decoded = decode_operation_request_options(options_json)?;
        control
            .checkpoint_at(OperationPhase::Admission)
            .map_err(BindingError::cancelled)?;
        let request =
            BindingOperationRequest::new(OperationKey::DrawListJson.id(), source.as_bytes())
                .with_control(control);
        let data = engine.execute_data_text_with_decoded_options(request, decoded, |error| {
            response_data_utf8_error(OperationKey::DrawListJson, error)
        })?;
        direct_draw_list_response(data)
    })
}

pub(crate) fn direct_svg_field_limits() -> (usize, usize) {
    let fields = node_wire_contract().fields;
    (fields.source_utf8_bytes, fields.options_json_utf8_bytes)
}

const SVG_FRAME_BYTES: usize =
    r#"{"operation_id":"svg","source":"","uri":null,"include_metadata":false}"#.len();
const DRAW_LIST_FRAME_BYTES: usize =
    r#"{"operation_id":"draw-list-json","source":"","uri":null,"include_metadata":false}"#.len();

fn direct_operation_frame_bytes(
    base_frame_bytes: usize,
    has_options: bool,
    timeout_ms: Option<u32>,
) -> usize {
    const OPTIONS_FRAME_BYTES: usize = r#","options_json":"""#.len();
    const TIMEOUT_FRAME_BYTES: usize = r#","operation_control":{"timeout_ms":}"#.len();

    base_frame_bytes
        + usize::from(has_options) * OPTIONS_FRAME_BYTES
        + timeout_ms.map_or(0, |timeout| {
            TIMEOUT_FRAME_BYTES + timeout.checked_ilog10().unwrap_or(0) as usize + 1
        })
}

fn direct_svg_frame_bytes(has_options: bool, timeout_ms: Option<u32>) -> usize {
    direct_operation_frame_bytes(SVG_FRAME_BYTES, has_options, timeout_ms)
}

pub(super) fn direct_svg_id_fits(source: &str, id: &str, timeout_ms: Option<u32>) -> bool {
    const ID_OPTIONS_BYTES: usize = br#"{"svg":{"diagram_id":""}}"#.len();
    let contract = node_wire_contract();
    // The virtual option document expands by at most twice when escaped as a request field.
    // Its structure and field bytes are otherwise bounded by this compact JSON shape.
    let max_options_bytes = ID_OPTIONS_BYTES.saturating_add(id.len().saturating_mul(6));
    let max_request_bytes = direct_svg_frame_bytes(true, timeout_ms)
        .saturating_add(source.len().saturating_mul(6))
        .saturating_add(max_options_bytes.saturating_mul(2));
    max_options_bytes <= contract.fields.options_json_utf8_bytes
        && max_request_bytes <= contract.documents.request.max_utf8_bytes
}

pub(super) fn prepare_direct_svg_id_fallback(
    source: &str,
    id: &str,
    control: &OperationControl,
    timeout_ms: Option<u32>,
) -> Result<String, BindingError> {
    #[derive(Serialize)]
    struct Svg<'a> {
        diagram_id: &'a str,
    }
    #[derive(Serialize)]
    struct Options<'a> {
        svg: Svg<'a>,
    }

    let contract = node_wire_contract();
    validate_direct_svg_source(source, contract.fields.source_utf8_bytes)?;
    let options = Options {
        svg: Svg { diagram_id: id },
    };
    let mut count = CompactJsonByteCount::default();
    serde_json::to_writer(&mut count, &options).map_err(direct_svg_size_error)?;
    let frame_bytes = direct_svg_frame_bytes(true, timeout_ms)
        .saturating_add(count.json_bytes)
        .saturating_add(count.outer_escape_bytes);
    let max = contract.documents.request.max_utf8_bytes;
    if frame_bytes.saturating_add(source.len().saturating_mul(6)) > max {
        let mut source_bytes = JsonByteCount(0);
        serde_json::to_writer(&mut source_bytes, source).map_err(direct_svg_size_error)?;
        validate_document_bytes(
            frame_bytes.saturating_add(source_bytes.0 - 2),
            "operation request",
            max,
        )
        .map_err(caller_options_error)?;
    }
    control
        .checkpoint_at(OperationPhase::Admission)
        .map_err(BindingError::cancelled)?;
    ensure_field_bytes(
        count.json_bytes,
        OPERATION_OPTIONS_JSON_LABEL,
        contract.fields.options_json_utf8_bytes,
    )
    .map_err(caller_options_error)?;
    serde_json::to_string(&options).map_err(|error| {
        BindingError::internal(format!("failed to serialize Node SVG options: {error}"))
    })
}

fn validate_direct_svg_source(source: &str, max_utf8_bytes: usize) -> Result<(), BindingError> {
    ensure_field(source, "operation request source", max_utf8_bytes).map_err(caller_options_error)
}

fn direct_svg_size_error(error: serde_json::Error) -> BindingError {
    BindingError::internal(format!("failed to size Node SVG request: {error}"))
}

pub(super) fn validate_direct_svg_framing(
    source: &str,
    options_json: Option<&str>,
    timeout_ms: Option<u32>,
) -> Result<(), BindingError> {
    validate_direct_operation_framing(SVG_FRAME_BYTES, source, options_json, timeout_ms)
}

#[cfg(test)]
pub(super) fn validate_direct_draw_list_framing(
    source: &str,
    options_json: Option<&str>,
    timeout_ms: Option<u32>,
) -> Result<(), BindingError> {
    validate_direct_operation_framing(DRAW_LIST_FRAME_BYTES, source, options_json, timeout_ms)
}

fn validate_direct_operation_framing(
    base_frame_bytes: usize,
    source: &str,
    options_json: Option<&str>,
    timeout_ms: Option<u32>,
) -> Result<(), BindingError> {
    let contract = node_wire_contract();
    validate_direct_svg_source(source, contract.fields.source_utf8_bytes)?;
    let frame_bytes =
        direct_operation_frame_bytes(base_frame_bytes, options_json.is_some(), timeout_ms);
    let text_bytes = source
        .len()
        .saturating_add(options_json.map_or(0, str::len));
    let max = contract.documents.request.max_utf8_bytes;
    // Only the encoded string contents can expand. All fixed fields fit the structural limits.
    if frame_bytes.saturating_add(text_bytes.saturating_mul(6)) > max {
        let mut count = JsonByteCount(frame_bytes - 2 - options_json.map_or(0, |_| 2));
        serde_json::to_writer(&mut count, source)
            .and_then(|()| {
                options_json.map_or(Ok(()), |json| serde_json::to_writer(&mut count, json))
            })
            .map_err(direct_svg_size_error)?;
        validate_document_bytes(count.0, "operation request", max).map_err(caller_options_error)?;
    }
    Ok(())
}

#[derive(Default)]
struct CompactJsonByteCount {
    json_bytes: usize,
    outer_escape_bytes: usize,
}

impl std::io::Write for CompactJsonByteCount {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let escapes = bytes
            .iter()
            .filter(|&&byte| matches!(byte, b'"' | b'\\'))
            .count();
        self.json_bytes = self.json_bytes.saturating_add(bytes.len());
        self.outer_escape_bytes = self.outer_escape_bytes.saturating_add(escapes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
