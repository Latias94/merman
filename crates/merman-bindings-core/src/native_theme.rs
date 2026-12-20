use std::borrow::Cow;

use merman::theme::{
    Appearance, BuiltinPreset, ThemeCompiler, ThemeDocument, ThemeError, ThemePrecedence,
    ThemeSelection,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, value::RawValue};

use crate::common::{BindingError, internal_json_error};

const MAX_THEME_PRESET_ID_BYTES: usize = 128;

// One document byte can occupy six bytes in a JSON string escape. Leave room for the envelope.
const RESOLVE_REQUEST_MAX_BYTES: usize = ThemeCompiler::new().max_bytes() * 6 + 1024;

#[derive(Deserialize)]
struct OptionsWithTheme<'a> {
    #[serde(borrow)]
    theme: Option<&'a RawValue>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ThemeSelectionJson<'a> {
    #[serde(default, deserialize_with = "present")]
    preset: Option<String>,
    #[serde(default, borrow, deserialize_with = "present")]
    document: Option<&'a RawValue>,
    #[serde(default, deserialize_with = "present")]
    appearance: Option<Appearance>,
    #[serde(default)]
    precedence: ThemePrecedence,
}

fn present<'de, T, D>(deserializer: D) -> Result<Option<T>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    T::deserialize(deserializer).map(Some)
}

/// Uses the original JSON slice so duplicate keys in an embedded document reach the compiler.
pub(crate) fn binding_theme(
    options_json: &[u8],
    options: &Value,
) -> Result<Option<ThemeSelection>, BindingError> {
    let Some(value) = options.get("theme") else {
        return Ok(None);
    };
    let raw: OptionsWithTheme<'_> = serde_json::from_slice(options_json).map_err(|error| {
        BindingError::invalid_options_json(format!("invalid theme option: {error}"))
    })?;
    let Some(raw) = raw.theme else {
        return Ok(None);
    };

    if value.as_str() == Some("none") {
        return Ok(None);
    }
    if let Some(preset) = value.as_str() {
        return select_preset(preset, None, ThemePrecedence::Host).map(Some);
    }
    if value.get("schema_version").is_some() {
        return select_document(raw, None, ThemePrecedence::Host).map(Some);
    }
    if !value.is_object() {
        return Err(BindingError::invalid_options_json(
            "theme must be a preset ID, a v2 document, or a selection object",
        ));
    }

    let selection: ThemeSelectionJson<'_> = serde_json::from_str(raw.get()).map_err(|error| {
        BindingError::invalid_options_json(format!("invalid theme selection: {error}"))
    })?;
    let theme = match (selection.preset.as_deref(), selection.document) {
        (Some(preset), None) => select_preset(preset, selection.appearance, selection.precedence)?,
        (None, Some(document)) => {
            select_document(document, selection.appearance, selection.precedence)?
        }
        _ => {
            return Err(BindingError::invalid_options_json(
                "theme selection requires exactly one of `preset` or `document`",
            ));
        }
    };
    Ok(Some(theme.with_precedence(selection.precedence)))
}

#[cfg(feature = "svg-slim")]
pub(crate) fn deserialize_background<'de, D>(
    deserializer: D,
) -> Result<Option<merman::theme::Color>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let Some(color) = Option::<String>::deserialize(deserializer)? else {
        return Ok(None);
    };
    let color = merman::theme::parse_css_color(&color).ok_or_else(|| {
        serde::de::Error::custom("invalid background: expected a solid CSS color")
    })?;
    Ok(Some(color))
}

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
pub(crate) fn deserialize_export_matte<'de, D>(
    deserializer: D,
) -> Result<Option<merman::theme::Color>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let Some(value) = Option::<String>::deserialize(deserializer)? else {
        return Ok(None);
    };
    let color = merman::theme::parse_css_color(&value).ok_or_else(|| {
        serde::de::Error::custom("invalid export_matte: expected a solid CSS color")
    })?;
    if color.channels()[3] != u8::MAX {
        return Err(serde::de::Error::custom("export_matte must be opaque"));
    }
    Ok(Some(color))
}

fn select_preset(
    preset: &str,
    appearance: Option<Appearance>,
    precedence: ThemePrecedence,
) -> Result<ThemeSelection, BindingError> {
    let preset = preset_from_id(preset.as_bytes())?;
    if let Some(requested) = appearance
        && !preset.supported_appearances().contains(&requested)
    {
        return match precedence {
            ThemePrecedence::Source => Ok(ThemeSelection::preset(preset, appearance)),
            ThemePrecedence::Host => Err(BindingError::invalid_argument(format!(
                "theme.appearance `{requested}` is unavailable for preset `{preset}`"
            ))),
        };
    }
    ThemeSelection::resolved_preset(preset, appearance)
        .map_err(|error| compile_error("theme", error))
}

fn select_document(
    document: &RawValue,
    appearance: Option<Appearance>,
    precedence: ThemePrecedence,
) -> Result<ThemeSelection, BindingError> {
    let compiler = ThemeCompiler::new();
    let parsed = parse_document(&compiler, document.get().as_bytes()).map_err(|diagnostic| {
        invalid_theme(
            "theme.document",
            diagnostic.path.as_deref(),
            diagnostic.message,
        )
    })?;
    match precedence {
        ThemePrecedence::Host => compiler
            .compile(&parsed, appearance)
            .map(ThemeSelection::compiled),
        ThemePrecedence::Source => ThemeSelection::document(parsed, appearance),
    }
    .map_err(|error| compile_error("theme.document", error))
}

fn validate_preset_id(id: &[u8]) -> Result<&str, Cow<'static, str>> {
    if id.is_empty() || id.len() > MAX_THEME_PRESET_ID_BYTES {
        return Err(format!(
            "theme preset id must contain 1 to {MAX_THEME_PRESET_ID_BYTES} UTF-8 bytes"
        )
        .into());
    }
    let id = std::str::from_utf8(id).map_err(|_| "theme preset id must be valid UTF-8")?;
    if id.chars().any(char::is_control) {
        return Err("theme preset id must not contain control characters".into());
    }
    Ok(id)
}

fn can_echo_preset_id(id: &str) -> bool {
    id.bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

fn preset_from_id(id: &[u8]) -> Result<BuiltinPreset, BindingError> {
    let id = validate_preset_id(id).map_err(BindingError::invalid_argument)?;
    BuiltinPreset::from_id(id).ok_or_else(|| {
        if can_echo_preset_id(id) {
            BindingError::invalid_argument(format!("unknown theme.preset `{id}`"))
        } else {
            BindingError::invalid_argument("unknown theme.preset")
        }
    })
}

pub(crate) fn compile_error(field: &str, error: ThemeError) -> BindingError {
    invalid_theme(field, error.path(), &error)
}

fn invalid_theme(field: &str, path: Option<&str>, message: impl std::fmt::Display) -> BindingError {
    match path.filter(|path| !matches!(*path, "." | "")) {
        Some(path) => BindingError::invalid_argument(format!("invalid {field}.{path}: {message}")),
        None => BindingError::invalid_argument(format!("invalid {field}: {message}")),
    }
}

/// Exports a built-in preset as its editable v2 theme document.
pub fn export_theme_preset_json(preset_id: &[u8]) -> Result<Vec<u8>, BindingError> {
    Ok(preset_from_id(preset_id)?.json().as_bytes().to_vec())
}

#[cfg(feature = "svg-slim")]
impl crate::ValidatedArtifactContract {
    /// Renders SVG with theme-outcome metadata and a transport pipeline default applied after
    /// option admission. A caller-supplied pipeline takes precedence over the default.
    #[doc(hidden)]
    pub fn execute_svg_with_pipeline_default(
        &self,
        request: crate::BindingOperationRequest<'_>,
        ceiling_profile_id: &str,
        ceiling_overrides: &[(&str, usize)],
        allowed_request_limit_ids: &[&str],
        default_pipeline: &str,
        normalize: impl FnOnce(&mut Value) -> Result<(), BindingError>,
    ) -> Result<crate::BindingOperationResult, BindingError> {
        let operation = request.resolve_operation()?;
        if operation.key() != crate::OperationKey::Svg {
            return Err(BindingError::invalid_argument(
                "an SVG pipeline default requires an svg operation",
            ));
        }
        let control = request.control_or_default();
        control
            .checkpoint_at(crate::OperationPhase::Admission)
            .map_err(BindingError::cancelled)?;
        let (mut options, base_options) =
            crate::common::parse_one_shot_options_with_resource_ceiling(
                request.options_json(),
                ceiling_profile_id,
                ceiling_overrides,
                allowed_request_limit_ids,
                self,
                operation.resource_scope(),
                normalize,
            )?;
        options
            .svg
            .get_or_insert_with(Default::default)
            .pipeline
            .get_or_insert_with(|| default_pipeline.to_owned());
        let engine = crate::BindingEngine::from_parsed_options_for_contract(
            std::sync::Arc::new(*self),
            &options,
            base_options,
            crate::BindingEngineServices::new(),
        )?;
        control
            .checkpoint_at(crate::OperationPhase::Admission)
            .map_err(BindingError::cancelled)?;
        let admitted = self.admit_operation(operation)?;
        let output = engine.execute_admitted_output(
            admitted,
            request.source(),
            None,
            control,
            crate::operation::RenderOutputMode::WithMetadata,
        )?;
        crate::operation::operation_result(operation, engine.runtime_policy_id(), output)
    }
}

pub(crate) fn validate_operation_options(
    operation: &str,
    options_json: &[u8],
) -> Result<(), BindingError> {
    if options_json.is_empty() {
        return Ok(());
    }
    crate::common::enforce_options_json_byte_budget(options_json)?;
    let options: serde_json::Map<String, Value> =
        serde_json::from_slice(options_json).map_err(|error| {
            BindingError::invalid_options_json(format!("invalid {operation} options: {error}"))
        })?;
    if options.is_empty() {
        Ok(())
    } else {
        Err(BindingError::invalid_options_json(format!(
            "{operation} does not accept options_json fields"
        )))
    }
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ResolveOptions {
    #[serde(default, deserialize_with = "present")]
    appearance: Option<Appearance>,
    #[serde(default)]
    auto_fix_contrast: bool,
    #[serde(default)]
    expand: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResolveRequest<'a> {
    #[serde(borrow)]
    document: &'a RawValue,
    #[serde(default, deserialize_with = "present")]
    appearance: Option<Appearance>,
    #[serde(default)]
    auto_fix_contrast: bool,
    #[serde(default)]
    expand: bool,
}

/// Resolves a `resolve-theme` request with an inline document or its original JSON text.
pub fn resolve_theme_request_json(request_json: &[u8]) -> Result<Vec<u8>, BindingError> {
    if request_json.len() > RESOLVE_REQUEST_MAX_BYTES {
        return Err(BindingError::invalid_argument(format!(
            "resolve-theme request exceeds the {RESOLVE_REQUEST_MAX_BYTES} byte limit"
        )));
    }
    if !is_object(request_json) {
        return Err(BindingError::invalid_argument(
            "resolve-theme request must be a JSON object",
        ));
    }
    let request: ResolveRequest<'_> = serde_json::from_slice(request_json).map_err(|error| {
        BindingError::invalid_argument(format!("invalid resolve-theme request: {error}"))
    })?;
    let document_json = request.document.get();
    let document = if document_json.starts_with('"') {
        let text = serde_json::from_str::<String>(document_json).map_err(|error| {
            BindingError::invalid_argument(format!(
                "invalid resolve-theme document string: {error}"
            ))
        })?;
        Cow::Owned(text)
    } else {
        Cow::Borrowed(document_json)
    };
    resolve_document(
        document.as_bytes(),
        ResolveOptions {
            appearance: request.appearance,
            auto_fix_contrast: request.auto_fix_contrast,
            expand: request.expand,
        },
    )
}

/// Resolves a v2 theme document for inspection and returns its settings and contrast notices.
pub fn resolve_theme_json(document: &[u8], options_json: &[u8]) -> Result<Vec<u8>, BindingError> {
    crate::common::enforce_options_json_byte_budget(options_json)?;
    let options = if options_json.is_empty() {
        ResolveOptions::default()
    } else {
        if !is_object(options_json) {
            return Err(BindingError::invalid_options_json(
                "resolve-theme options must be a JSON object",
            ));
        }
        serde_json::from_slice(options_json).map_err(|error| {
            BindingError::invalid_options_json(format!("invalid resolve-theme options: {error}"))
        })?
    };
    resolve_document(document, options)
}

fn is_object(json: &[u8]) -> bool {
    json.iter().find(|byte| !byte.is_ascii_whitespace()) == Some(&b'{')
}

#[derive(Serialize)]
struct DocumentDiagnostic {
    path: Option<Cow<'static, str>>,
    line: Option<usize>,
    column: Option<usize>,
    message: Cow<'static, str>,
}

impl DocumentDiagnostic {
    fn extends(message: impl Into<Cow<'static, str>>) -> Self {
        Self {
            path: Some(Cow::Borrowed("extends")),
            line: None,
            column: None,
            message: message.into(),
        }
    }
}

impl From<ThemeError> for DocumentDiagnostic {
    fn from(error: ThemeError) -> Self {
        Self {
            path: error.path().map(|path| Cow::Owned(path.to_owned())),
            line: error.line(),
            column: error.column(),
            message: Cow::Owned(error.to_string()),
        }
    }
}

fn parse_document(
    compiler: &ThemeCompiler,
    bytes: &[u8],
) -> Result<ThemeDocument, DocumentDiagnostic> {
    let document = compiler.parse_json(bytes)?;
    if let Some(id) = document.extends() {
        let id = validate_preset_id(id.as_bytes()).map_err(DocumentDiagnostic::extends)?;
        if !can_echo_preset_id(id) && BuiltinPreset::from_id(id).is_none() {
            return Err(DocumentDiagnostic::extends("unknown built-in preset"));
        }
    }
    Ok(document)
}

fn resolve_document(document: &[u8], options: ResolveOptions) -> Result<Vec<u8>, BindingError> {
    let base_compiler = ThemeCompiler::new();
    let compiled = (|| -> Result<_, DocumentDiagnostic> {
        let parsed = parse_document(&base_compiler, document)?;
        let (resolved, fixed_document) = if options.auto_fix_contrast {
            let before = base_compiler.compile(&parsed, options.appearance)?;
            let after = base_compiler
                .clone()
                .with_auto_fix_contrast(true)
                .compile(&parsed, options.appearance)?;
            let fixed =
                if after.notices().iter().any(|notice| {
                    matches!(notice, merman::theme::ThemeNotice::ContrastAdjusted { .. })
                }) {
                    parsed.apply_contrast_fix(&before, &after)?
                } else {
                    None
                };
            (after, fixed)
        } else {
            (base_compiler.compile(&parsed, options.appearance)?, None)
        };
        let expanded_document = if options.expand {
            Some(parsed.expand()?)
        } else {
            None
        };
        Ok((resolved, expanded_document, fixed_document))
    })();

    match compiled {
        Ok((resolved, expanded_document, fixed_document)) => {
            #[derive(Serialize)]
            struct Resolution<'a> {
                ok: bool,
                resolved: &'a merman::theme::ResolvedTheme,
                notices: &'a [merman::theme::ThemeNotice],
                contrast_grade: merman::theme::ContrastGrade,
                contrast_rows: [merman::theme::ContrastRow; 13],
                #[serde(skip_serializing_if = "Option::is_none")]
                expanded_document: Option<merman::theme::ThemeDocument>,
                #[serde(skip_serializing_if = "Option::is_none")]
                fixed_document: Option<merman::theme::ThemeDocument>,
            }
            serde_json::to_vec(&Resolution {
                ok: true,
                contrast_grade: resolved.contrast_grade(),
                contrast_rows: resolved.contrast_rows(),
                resolved: &resolved,
                notices: resolved.notices(),
                expanded_document,
                fixed_document,
            })
        }
        Err(diagnostic) => {
            #[derive(Serialize)]
            struct ResolutionError {
                ok: bool,
                #[serde(flatten)]
                diagnostic: DocumentDiagnostic,
            }
            serde_json::to_vec(&ResolutionError {
                ok: false,
                diagnostic,
            })
        }
    }
    .map_err(internal_json_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_every_builtin_preset_within_the_id_budget() {
        for &preset in BuiltinPreset::ALL {
            let id = preset.as_str();
            assert!(id.len() <= MAX_THEME_PRESET_ID_BYTES, "{id}");
            assert_eq!(
                export_theme_preset_json(id.as_bytes()).unwrap(),
                preset.json().as_bytes(),
            );
        }
    }

    #[test]
    fn preset_export_bounds_and_sanitizes_invalid_id_errors() {
        let oversized = vec![b'x'; MAX_THEME_PRESET_ID_BYTES + 1];
        let oversized_escapes = vec![0x01; 8192];
        let oversized_invalid_utf8 = vec![0xff; 8192];
        let length_error = "theme preset id must contain 1 to 128 UTF-8 bytes";
        let control_error = "theme preset id must not contain control characters";
        for (id, message) in [
            (oversized.as_slice(), length_error),
            (oversized_escapes.as_slice(), length_error),
            (oversized_invalid_utf8.as_slice(), length_error),
            (b"", length_error),
            (b"studio\x00", control_error),
            (b"studio\x7f", control_error),
            ("studio\u{85}".as_bytes(), control_error),
            (b"\xff", "theme preset id must be valid UTF-8"),
            (b"not-a-preset", "unknown theme.preset `not-a-preset`"),
            (br#"escaped\"preset"#, "unknown theme.preset"),
        ] {
            let error = export_theme_preset_json(id).unwrap_err();
            assert_eq!(error.status(), crate::BindingStatus::InvalidArgument);
            assert_eq!(error.message(), message);
        }
    }

    #[cfg(feature = "svg-slim")]
    #[test]
    fn accepts_solid_css_colors_as_canvas_backgrounds() {
        for (input, expected) in [
            (r#"" #1238 ""#, [0x11, 0x22, 0x33, 0x88]),
            (r#""rgba(18, 52, 86, 0.5)""#, [18, 52, 86, 128]),
            (r#""hsl(120, 100%, 50%)""#, [0, 255, 0, 255]),
            (r#""LightGoldenrodYellow""#, [250, 250, 210, 255]),
            (r#""Transparent""#, [0, 0, 0, 0]),
        ] {
            let color = deserialize_background(&mut serde_json::Deserializer::from_str(input))
                .unwrap()
                .unwrap();
            assert_eq!(color.channels(), expected, "{input}");
        }
        let error =
            deserialize_background(&mut serde_json::Deserializer::from_str(r#""currentColor""#))
                .unwrap_err();
        assert!(error.to_string().contains("invalid background"));
    }

    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    #[test]
    fn accepts_only_opaque_solid_css_colors_as_export_mattes() {
        let color = deserialize_export_matte(&mut serde_json::Deserializer::from_str(
            r#""rgb(18, 52, 86)""#,
        ))
        .unwrap()
        .unwrap();
        assert_eq!(color.channels(), [18, 52, 86, 255]);
        let error = deserialize_export_matte(&mut serde_json::Deserializer::from_str(
            r#""rgba(18, 52, 86, 0.5)""#,
        ))
        .unwrap_err();
        assert!(error.to_string().contains("export_matte must be opaque"));
    }

    #[test]
    fn resolution_bounds_the_envelope_before_decoding() {
        let mut oversized = br#"{"document":{"schema_version":2,"extends":"studio"}}"#.to_vec();
        oversized.resize(RESOLVE_REQUEST_MAX_BYTES + 1, b' ');
        let error = resolve_theme_request_json(&oversized).unwrap_err();
        assert!(error.message().contains("resolve-theme request exceeds"));

        let document = r#"{\"schema_version\":2,\"extends\":\"studio\"}"#;
        let decoded_len = br#"{"schema_version":2,"extends":"studio"}"#.len();
        let padding = "\\u0020".repeat(ThemeCompiler::new().max_bytes() - decoded_len);
        let request = format!(r#"{{"document":"{document}{padding}"}}"#);
        let result: Value =
            serde_json::from_slice(&resolve_theme_request_json(request.as_bytes()).unwrap())
                .unwrap();
        assert_eq!(result["ok"], true);
    }

    #[test]
    fn raw_resolution_keeps_the_document_syntax_location() {
        let document = "{\n  \"schema_version\": 2,\n  \"extends\": }";
        let direct = resolve_theme_json(document.as_bytes(), b"").unwrap();
        let envelope = serde_json::to_vec(&serde_json::json!({ "document": document })).unwrap();
        assert_eq!(resolve_theme_request_json(&envelope).unwrap(), direct);
        let result: Value = serde_json::from_slice(&direct).unwrap();
        assert_eq!(result["ok"], false);
        assert_eq!(result["line"], 3);
        assert!(result["column"].as_u64().is_some_and(|column| column > 0));
    }

    #[test]
    fn document_extends_diagnostics_bound_and_sanitize_preset_ids() {
        let oversized = "x".repeat(MAX_THEME_PRESET_ID_BYTES + 1);
        for (id, message) in [
            (
                "bad\nid",
                "theme preset id must not contain control characters",
            ),
            (
                oversized.as_str(),
                "theme preset id must contain 1 to 128 UTF-8 bytes",
            ),
            (r#"bad"id"#, "unknown built-in preset"),
            (
                "studo",
                "unknown built-in preset `studo`. Did you mean `studio`?",
            ),
        ] {
            let document = serde_json::json!({ "schema_version": 2, "extends": id });
            let request = serde_json::to_vec(&serde_json::json!({ "document": document })).unwrap();
            let response = resolve_theme_request_json(&request).unwrap();
            let diagnostic: Value = serde_json::from_slice(&response).unwrap();
            assert_eq!(
                diagnostic,
                serde_json::json!({
                    "ok": false,
                    "path": "extends",
                    "line": null,
                    "column": null,
                    "message": message,
                }),
            );
            let options = serde_json::to_vec(&serde_json::json!({ "theme": document })).unwrap();
            let error = crate::BindingEngine::new(&options).err().unwrap();
            assert_eq!(error.status(), crate::BindingStatus::InvalidArgument);
            assert_eq!(
                error.message(),
                format!("invalid theme.document.extends: {message}")
            );
        }
    }

    #[test]
    fn options_pass_embedded_document_keys_through_to_the_compiler() {
        for options in [
            br#"{"theme":{"schema_version":2,"extends":"studio","extends":"paper"}}"#.as_slice(),
            br#"{"theme":{"document":{"schema_version":2,"extends":"studio","extends":"paper"}}}"#
                .as_slice(),
        ] {
            let error = crate::BindingEngine::new(options).err().unwrap();
            assert!(error.message().contains("duplicate key"), "{error:?}");
        }
    }

    #[test]
    fn resolve_theme_emits_contrast_grade_expanded_and_fixed_documents() {
        let low_contrast = serde_json::json!({
            "schema_version": 2,
            "extends": "studio",
            "roles": { "text.primary": "#EEEEEE" }
        });
        let request = serde_json::to_vec(&serde_json::json!({
            "document": low_contrast,
            "appearance": "light",
            "expand": true
        }))
        .unwrap();
        let response: Value =
            serde_json::from_slice(&resolve_theme_request_json(&request).unwrap()).unwrap();
        assert_eq!(response["ok"], true);
        assert_eq!(response["contrast_grade"], "warning");
        assert_eq!(response["contrast_rows"].as_array().unwrap().len(), 13);
        assert!(response["expanded_document"]["extends"].is_null());
        assert!(
            response["expanded_document"]["appearances"]["light"]["seed"]["canvas"].is_string()
        );
        assert!(response.get("fixed_document").is_none());

        let fix_request = serde_json::to_vec(&serde_json::json!({
            "document": low_contrast,
            "appearance": "light",
            "auto_fix_contrast": true
        }))
        .unwrap();
        let fixed: Value =
            serde_json::from_slice(&resolve_theme_request_json(&fix_request).unwrap()).unwrap();
        assert_eq!(fixed["ok"], true);
        assert_ne!(fixed["contrast_grade"], "warning");
        assert!(fixed["fixed_document"].is_object());
        assert_eq!(
            fixed["fixed_document"]["appearances"]["dark"]["roles"]["text.primary"],
            "#EEEEEE"
        );
    }
}
