use crate::binding_error_to_js;
#[cfg(test)]
use merman_analysis::AnalysisPayload;
use merman_analysis::{
    AnalysisOptions, AnalysisRejection, AnalysisResourceLimit, Analyzer, FenceTextIndexSource,
    SourceDescriptor, Summary,
};
use merman_bindings_core::{BindingError, BindingStatus};
use merman_core::EditorSemanticKind;
use merman_editor_core::{
    COMPLETION_TRIGGER_CHARACTERS, DiagramDetectionValidity, DocumentAnalysisContext, DocumentKind,
    EditorDiagnostic, EditorDiagramDetection, EditorDocumentSymbol, EditorHover, EditorLocation,
    EditorPrepareRename, EditorTextEdit, EditorWorkspaceEdit, Position, Range, RenameError,
    analysis_payload_to_diagnostics, analyze_document_context_with_shared_text,
    code_actions_from_fixes, completion_for_snapshot, document_symbols, goto_definition, hover,
    prepare_rename, references, rename, search_document_symbols,
};
use serde::Serialize;
use std::{cell::RefCell, collections::HashMap, sync::Arc};
use wasm_bindgen::prelude::*;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WasmEditorDiagnostics {
    version: u32,
    valid: bool,
    summary: Summary,
    source: SourceDescriptor,
    diagnostics: Vec<EditorDiagnostic>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WasmEditorDiagramDetection {
    status: &'static str,
    validity: &'static str,
    diagram_type: Option<String>,
    syntax_id: Option<String>,
    effective_layout_id: Option<String>,
}

impl From<Option<&EditorDiagramDetection>> for WasmEditorDiagramDetection {
    fn from(value: Option<&EditorDiagramDetection>) -> Self {
        match value {
            Some(value) => Self {
                status: "available",
                validity: match value.validity {
                    DiagramDetectionValidity::Valid => "valid",
                    DiagramDetectionValidity::RecoverableInvalid => "recoverable-invalid",
                },
                diagram_type: Some(value.diagram_type.clone()),
                syntax_id: Some(value.syntax_id.clone()),
                effective_layout_id: Some(value.effective_layout_id.clone()),
            },
            None => Self {
                status: "unavailable",
                validity: "unknown",
                diagram_type: None,
                syntax_id: None,
                effective_layout_id: None,
            },
        }
    }
}

#[derive(Debug)]
struct EditorDocumentContext {
    options_json: String,
    analyzed: DocumentAnalysisContext,
}

impl EditorDocumentContext {
    fn matches(&self, source: &str, uri: &str, options_json: &str) -> bool {
        self.analyzed.snapshot().text() == source
            && self.analyzed.snapshot().uri().as_str() == uri
            && self.options_json == options_json
    }
}

#[wasm_bindgen(js_name = EditorSession)]
pub struct WasmEditorSession {
    version: i32,
    context: Arc<EditorDocumentContext>,
}

#[wasm_bindgen(js_class = EditorSession)]
impl WasmEditorSession {
    #[wasm_bindgen(constructor)]
    pub fn new(
        source: &str,
        version: f64,
        uri: Option<String>,
        options_json: Option<String>,
    ) -> Result<WasmEditorSession, JsValue> {
        let version = checked_editor_session_version(version, None).map_err(binding_error_to_js)?;
        let uri = editor_uri(uri);
        let context =
            build_editor_document_context(source, &uri, version, options_json.as_deref())?;
        Ok(Self { version, context })
    }

    #[wasm_bindgen(getter)]
    pub fn version(&self) -> i32 {
        self.version
    }

    #[wasm_bindgen(getter)]
    pub fn uri(&self) -> String {
        self.context.analyzed.snapshot().uri().as_str().to_string()
    }

    pub fn update(&mut self, source: &str, version: f64) -> Result<(), JsValue> {
        let version = checked_editor_session_version(version, Some(self.version))
            .map_err(binding_error_to_js)?;
        let uri = self.context.analyzed.snapshot().uri().as_str().to_string();
        let options_json = self.context.options_json.clone();
        self.context = build_editor_document_context(
            source,
            &uri,
            version,
            (!options_json.is_empty()).then_some(options_json.as_str()),
        )?;
        self.version = version;
        Ok(())
    }

    pub fn diagnostics(&self) -> Result<JsValue, JsValue> {
        diagnostics_for_context(&self.context)
    }

    #[wasm_bindgen(js_name = diagramDetection)]
    pub fn diagram_detection(&self) -> Result<JsValue, JsValue> {
        diagram_detection_for_context(&self.context)
    }

    #[wasm_bindgen(js_name = codeActions)]
    pub fn code_actions(&self) -> Result<JsValue, JsValue> {
        code_actions_for_context(&self.context)
    }

    pub fn completions(&self, line: f64, character: f64) -> Result<JsValue, JsValue> {
        let position = checked_editor_position(line, character).map_err(binding_error_to_js)?;
        completions_for_context(&self.context, position)
    }

    pub fn hover(&self, line: f64, character: f64) -> Result<JsValue, JsValue> {
        let position = checked_editor_position(line, character).map_err(binding_error_to_js)?;
        hover_for_context(&self.context, position)
    }

    #[wasm_bindgen(js_name = documentSymbols)]
    pub fn document_symbols(&self) -> Result<JsValue, JsValue> {
        document_symbols_for_context(&self.context)
    }

    #[wasm_bindgen(js_name = searchDocumentSymbols)]
    pub fn search_document_symbols(&self, query: &str) -> Result<JsValue, JsValue> {
        search_document_symbols_for_context(&self.context, query)
    }

    pub fn definition(&self, line: f64, character: f64) -> Result<JsValue, JsValue> {
        let position = checked_editor_position(line, character).map_err(binding_error_to_js)?;
        definition_for_context(&self.context, position)
    }

    pub fn references(
        &self,
        line: f64,
        character: f64,
        include_declaration: bool,
    ) -> Result<JsValue, JsValue> {
        let position = checked_editor_position(line, character).map_err(binding_error_to_js)?;
        references_for_context(&self.context, position, include_declaration)
    }

    #[wasm_bindgen(js_name = prepareRename)]
    pub fn prepare_rename(&self, line: f64, character: f64) -> Result<JsValue, JsValue> {
        let position = checked_editor_position(line, character).map_err(binding_error_to_js)?;
        prepare_rename_for_context(&self.context, position)
    }

    pub fn rename(&self, line: f64, character: f64, new_name: &str) -> Result<JsValue, JsValue> {
        let position = checked_editor_position(line, character).map_err(binding_error_to_js)?;
        rename_for_context(&self.context, position, new_name)
    }
}

thread_local! {
    static EDITOR_DOCUMENT_CONTEXT_CACHE: RefCell<Option<Arc<EditorDocumentContext>>> =
        const { RefCell::new(None) };
}

#[cfg(test)]
static EDITOR_DOCUMENT_CONTEXT_BUILDS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WasmHover {
    contents: WasmMarkupContent,
    fact_source: &'static str,
    range: Option<Range>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WasmMarkupContent {
    kind: &'static str,
    value: String,
}

impl From<EditorHover> for WasmHover {
    fn from(value: EditorHover) -> Self {
        Self {
            contents: WasmMarkupContent {
                kind: "markdown",
                value: value.contents.value,
            },
            fact_source: fact_source_name(value.fact_source),
            range: value.range,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WasmDocumentSymbol {
    name: String,
    detail: Option<String>,
    kind: &'static str,
    fact_source: &'static str,
    range: Range,
    selection_range: Range,
    children: Vec<WasmDocumentSymbol>,
}

impl From<EditorDocumentSymbol> for WasmDocumentSymbol {
    fn from(value: EditorDocumentSymbol) -> Self {
        Self {
            name: value.name,
            detail: value.detail,
            kind: symbol_kind_name(value.kind),
            fact_source: fact_source_name(value.fact_source),
            range: value.range,
            selection_range: value.selection_range,
            children: value.children.into_iter().map(Self::from).collect(),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WasmSymbolInformation {
    name: String,
    kind: &'static str,
    fact_source: &'static str,
    location: WasmLocation,
    container_name: Option<String>,
}

impl From<merman_editor_core::EditorSymbolInformation> for WasmSymbolInformation {
    fn from(value: merman_editor_core::EditorSymbolInformation) -> Self {
        Self {
            name: value.name,
            kind: symbol_kind_name(value.kind),
            fact_source: fact_source_name(value.fact_source),
            location: WasmLocation::from(value.location),
            container_name: value.container_name,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WasmLocation {
    uri: String,
    fact_source: &'static str,
    range: Range,
}

impl From<EditorLocation> for WasmLocation {
    fn from(value: EditorLocation) -> Self {
        Self {
            uri: value.uri.as_str().to_string(),
            fact_source: fact_source_name(value.fact_source),
            range: value.range,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WasmPrepareRename {
    fact_source: &'static str,
    range: Range,
    placeholder: String,
}

impl From<EditorPrepareRename> for WasmPrepareRename {
    fn from(value: EditorPrepareRename) -> Self {
        Self {
            fact_source: fact_source_name(value.fact_source),
            range: value.range,
            placeholder: value.placeholder,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WasmWorkspaceEdit {
    #[serde(skip_serializing_if = "Option::is_none")]
    fact_source: Option<&'static str>,
    changes: HashMap<String, Vec<WasmTextEdit>>,
}

impl From<EditorWorkspaceEdit> for WasmWorkspaceEdit {
    fn from(value: EditorWorkspaceEdit) -> Self {
        Self {
            fact_source: Some(fact_source_name(value.fact_source)),
            changes: value
                .changes
                .into_iter()
                .map(|(uri, edits)| {
                    (
                        uri.as_str().to_string(),
                        edits.into_iter().map(WasmTextEdit::from).collect(),
                    )
                })
                .collect(),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WasmTextEdit {
    #[serde(skip_serializing_if = "Option::is_none")]
    fact_source: Option<&'static str>,
    range: Range,
    new_text: String,
}

impl From<EditorTextEdit> for WasmTextEdit {
    fn from(value: EditorTextEdit) -> Self {
        Self {
            fact_source: Some(fact_source_name(value.fact_source)),
            range: value.range,
            new_text: value.new_text,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WasmCodeAction {
    title: String,
    kind: &'static str,
    diagnostics: Vec<EditorDiagnostic>,
    edit: WasmWorkspaceEdit,
    is_preferred: bool,
}

#[wasm_bindgen(js_name = editorDiagnostics)]
pub fn editor_diagnostics(
    source: &str,
    options_json: Option<String>,
    uri: Option<String>,
) -> Result<JsValue, JsValue> {
    let uri = editor_uri(uri);
    let context = editor_document_context(source, Some(uri), options_json.as_deref())?;
    diagnostics_for_context(&context)
}

fn diagnostics_for_context(context: &EditorDocumentContext) -> Result<JsValue, JsValue> {
    let payload = context.analyzed.payload();
    let response = WasmEditorDiagnostics {
        version: payload.version,
        valid: payload.valid,
        summary: payload.summary,
        source: payload.source.clone(),
        diagnostics: analysis_payload_to_diagnostics(payload),
    };
    js_value(&response)
}

#[wasm_bindgen(js_name = editorDiagramDetection)]
pub fn editor_diagram_detection(
    source: &str,
    options_json: Option<String>,
    uri: Option<String>,
) -> Result<JsValue, JsValue> {
    let context = editor_document_context(source, uri, options_json.as_deref())?;
    diagram_detection_for_context(&context)
}

fn diagram_detection_for_context(context: &EditorDocumentContext) -> Result<JsValue, JsValue> {
    js_value(&WasmEditorDiagramDetection::from(
        context.analyzed.detection(),
    ))
}

#[wasm_bindgen(js_name = editorCodeActions)]
pub fn editor_code_actions(
    source: &str,
    options_json: Option<String>,
    uri: Option<String>,
) -> Result<JsValue, JsValue> {
    let uri = editor_uri(uri);
    let context = editor_document_context(source, Some(uri.clone()), options_json.as_deref())?;
    code_actions_for_context(&context)
}

fn code_actions_for_context(context: &EditorDocumentContext) -> Result<JsValue, JsValue> {
    if !crate::wasm_artifact_contract()
        .capability_keys()
        .any(|key| key == merman_bindings_core::CapabilityKey::Fixes)
    {
        return Err(binding_error_to_js(BindingError::missing_capability(
            "fixes",
            "code-action generation requires the fixes capability",
        )));
    }
    #[cfg(feature = "fixes")]
    {
        let uri = context.analyzed.snapshot().uri().as_str();
        let payload = context.analyzed.project_with_requested_fixes();
        let diagnostics = analysis_payload_to_diagnostics(&payload);
        js_value(&code_actions_for_diagnostics(&diagnostics, uri))
    }
    #[cfg(not(feature = "fixes"))]
    {
        let _ = context;
        Err(binding_error_to_js(BindingError::missing_capability(
            "fixes",
            "code-action generation requires the fixes capability",
        )))
    }
}

#[wasm_bindgen(js_name = editorCompletions)]
pub fn editor_completions(
    source: &str,
    line: f64,
    character: f64,
    uri: Option<String>,
    options_json: Option<String>,
) -> Result<JsValue, JsValue> {
    let position = checked_editor_position(line, character).map_err(binding_error_to_js)?;
    let context = editor_document_context(source, uri, options_json.as_deref())?;
    completions_for_context(&context, position)
}

fn completions_for_context(
    context: &EditorDocumentContext,
    position: Position,
) -> Result<JsValue, JsValue> {
    js_value(&completion_for_snapshot(
        context.analyzed.snapshot(),
        position,
    ))
}

#[wasm_bindgen(js_name = editorHover)]
pub fn editor_hover(
    source: &str,
    line: f64,
    character: f64,
    uri: Option<String>,
    options_json: Option<String>,
) -> Result<JsValue, JsValue> {
    let position = checked_editor_position(line, character).map_err(binding_error_to_js)?;
    let context = editor_document_context(source, uri, options_json.as_deref())?;
    hover_for_context(&context, position)
}

fn hover_for_context(
    context: &EditorDocumentContext,
    position: Position,
) -> Result<JsValue, JsValue> {
    js_value(&hover(context.analyzed.snapshot(), position).map(WasmHover::from))
}

#[wasm_bindgen(js_name = editorDocumentSymbols)]
pub fn editor_document_symbols(
    source: &str,
    uri: Option<String>,
    options_json: Option<String>,
) -> Result<JsValue, JsValue> {
    let context = editor_document_context(source, uri, options_json.as_deref())?;
    document_symbols_for_context(&context)
}

fn document_symbols_for_context(context: &EditorDocumentContext) -> Result<JsValue, JsValue> {
    let symbols = document_symbols(context.analyzed.snapshot())
        .into_iter()
        .map(WasmDocumentSymbol::from)
        .collect::<Vec<_>>();
    js_value(&symbols)
}

#[wasm_bindgen(js_name = editorSearchDocumentSymbols)]
pub fn editor_search_document_symbols(
    source: &str,
    query: &str,
    uri: Option<String>,
    options_json: Option<String>,
) -> Result<JsValue, JsValue> {
    let context = editor_document_context(source, uri, options_json.as_deref())?;
    search_document_symbols_for_context(&context, query)
}

fn search_document_symbols_for_context(
    context: &EditorDocumentContext,
    query: &str,
) -> Result<JsValue, JsValue> {
    let symbols = search_document_symbols(context.analyzed.snapshot(), query)
        .into_iter()
        .map(WasmSymbolInformation::from)
        .collect::<Vec<_>>();
    js_value(&symbols)
}

#[wasm_bindgen(js_name = editorDefinition)]
pub fn editor_definition(
    source: &str,
    line: f64,
    character: f64,
    uri: Option<String>,
    options_json: Option<String>,
) -> Result<JsValue, JsValue> {
    let position = checked_editor_position(line, character).map_err(binding_error_to_js)?;
    let context = editor_document_context(source, uri, options_json.as_deref())?;
    definition_for_context(&context, position)
}

fn definition_for_context(
    context: &EditorDocumentContext,
    position: Position,
) -> Result<JsValue, JsValue> {
    js_value(&goto_definition(context.analyzed.snapshot(), position).map(WasmLocation::from))
}

#[wasm_bindgen(js_name = editorReferences)]
pub fn editor_references(
    source: &str,
    line: f64,
    character: f64,
    include_declaration: bool,
    uri: Option<String>,
    options_json: Option<String>,
) -> Result<JsValue, JsValue> {
    let position = checked_editor_position(line, character).map_err(binding_error_to_js)?;
    let context = editor_document_context(source, uri, options_json.as_deref())?;
    references_for_context(&context, position, include_declaration)
}

fn references_for_context(
    context: &EditorDocumentContext,
    position: Position,
    include_declaration: bool,
) -> Result<JsValue, JsValue> {
    let locations = references(context.analyzed.snapshot(), position, include_declaration)
        .unwrap_or_default()
        .into_iter()
        .map(WasmLocation::from)
        .collect::<Vec<_>>();
    js_value(&locations)
}

#[wasm_bindgen(js_name = editorPrepareRename)]
pub fn editor_prepare_rename(
    source: &str,
    line: f64,
    character: f64,
    uri: Option<String>,
    options_json: Option<String>,
) -> Result<JsValue, JsValue> {
    let position = checked_editor_position(line, character).map_err(binding_error_to_js)?;
    let context = editor_document_context(source, uri, options_json.as_deref())?;
    prepare_rename_for_context(&context, position)
}

fn prepare_rename_for_context(
    context: &EditorDocumentContext,
    position: Position,
) -> Result<JsValue, JsValue> {
    js_value(&prepare_rename(context.analyzed.snapshot(), position).map(WasmPrepareRename::from))
}

#[wasm_bindgen(js_name = editorRename)]
pub fn editor_rename(
    source: &str,
    line: f64,
    character: f64,
    new_name: &str,
    uri: Option<String>,
    options_json: Option<String>,
) -> Result<JsValue, JsValue> {
    let position = checked_editor_position(line, character).map_err(binding_error_to_js)?;
    let context = editor_document_context(source, uri, options_json.as_deref())?;
    rename_for_context(&context, position, new_name)
}

fn rename_for_context(
    context: &EditorDocumentContext,
    position: Position,
    new_name: &str,
) -> Result<JsValue, JsValue> {
    match rename(context.analyzed.snapshot(), position, new_name) {
        Ok(edit) => js_value(&edit.map(WasmWorkspaceEdit::from)),
        Err(err) => Err(rename_error_to_js(err)),
    }
}

#[wasm_bindgen(js_name = editorCompletionTriggerCharacters)]
pub fn editor_completion_trigger_characters() -> Result<JsValue, JsValue> {
    js_value(&COMPLETION_TRIGGER_CHARACTERS)
}

fn js_value<T: Serialize>(value: &T) -> Result<JsValue, JsValue> {
    value
        .serialize(&serde_wasm_bindgen::Serializer::json_compatible())
        .map_err(|err| JsValue::from_str(&err.to_string()))
}

fn editor_uri(uri: Option<String>) -> String {
    uri.filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "file:///merman/document.mmd".to_string())
}

fn checked_i32(value: f64, label: &str) -> Result<i32, BindingError> {
    if !value.is_finite() || value.fract() != 0.0 {
        return Err(BindingError::new(
            BindingStatus::InvalidArgument,
            format!("{label} must be a finite integer"),
        ));
    }
    if value < f64::from(i32::MIN) || value > f64::from(i32::MAX) {
        return Err(BindingError::new(
            BindingStatus::InvalidArgument,
            format!("{label} is out of 32-bit signed integer range"),
        ));
    }
    Ok(value as i32)
}

fn checked_non_neg_u32(value: f64, label: &str) -> Result<usize, BindingError> {
    if !value.is_finite() || value.fract() != 0.0 || value < 0.0 {
        return Err(BindingError::new(
            BindingStatus::InvalidArgument,
            format!("{label} must be a non-negative integer"),
        ));
    }
    if value > f64::from(u32::MAX) {
        return Err(BindingError::new(
            BindingStatus::InvalidArgument,
            format!("{label} exceeds 32-bit unsigned integer range"),
        ));
    }
    usize::try_from(value as u32).map_err(|_| {
        BindingError::new(
            BindingStatus::InvalidArgument,
            format!("{label} exceeds addressable integer range"),
        )
    })
}

fn checked_editor_position(line: f64, character: f64) -> Result<Position, BindingError> {
    let line = checked_non_neg_u32(line, "editor position line")?;
    let character = checked_non_neg_u32(character, "editor position character")?;
    Ok(Position::new(line, character))
}

fn checked_editor_session_version(
    version: f64,
    previous: Option<i32>,
) -> Result<i32, BindingError> {
    let version = checked_i32(version, "editor document version")?;
    if version <= 0 {
        return Err(BindingError::new(
            BindingStatus::InvalidArgument,
            "editor document version must be positive",
        ));
    }
    if previous.is_some_and(|previous| version <= previous) {
        return Err(BindingError::new(
            BindingStatus::InvalidArgument,
            "editor document version must increase",
        ));
    }
    Ok(version)
}

fn document_kind_for_uri(uri: &str) -> DocumentKind {
    DocumentKind::from_path(uri.split(['?', '#']).next().unwrap_or(uri))
}

#[cfg(test)]
fn editor_analysis_payload(
    source: &str,
    options_json: Option<&str>,
    uri: &str,
) -> Result<AnalysisPayload, JsValue> {
    Ok(
        editor_document_context(source, Some(uri.to_string()), options_json)?
            .analyzed
            .payload()
            .clone(),
    )
}

fn editor_document_context(
    source: &str,
    uri: Option<String>,
    options_json: Option<&str>,
) -> Result<Arc<EditorDocumentContext>, JsValue> {
    let uri = editor_uri(uri);
    let options_json_key = editor_options_cache_key(options_json);
    EDITOR_DOCUMENT_CONTEXT_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(context) = cache
            .as_ref()
            .filter(|context| context.matches(source, &uri, options_json_key))
        {
            return Ok(Arc::clone(context));
        }

        let context = build_editor_document_context(source, &uri, 1, options_json)?;
        *cache = Some(Arc::clone(&context));
        Ok(context)
    })
}

fn build_editor_document_context(
    source: &str,
    uri: &str,
    version: i32,
    options_json: Option<&str>,
) -> Result<Arc<EditorDocumentContext>, JsValue> {
    let analyzed = build_editor_document_analysis(source, uri, version, options_json)
        .map_err(binding_error_to_js)?;
    Ok(Arc::new(EditorDocumentContext {
        options_json: editor_options_cache_key(options_json).to_string(),
        analyzed,
    }))
}

fn build_editor_document_analysis(
    source: &str,
    uri: &str,
    version: i32,
    options_json: Option<&str>,
) -> Result<DocumentAnalysisContext, BindingError> {
    let (options, effective_profile) = parse_analysis_options_with_profile(options_json)?;
    let analyzer = Analyzer::with_options(options);
    let kind = document_kind_for_uri(uri);
    let text = Arc::<str>::from(source);
    record_editor_document_context_build();
    analyze_document_context_with_shared_text(&analyzer, uri.to_string(), version, text, kind)
        .map_err(|rejection| editor_rejection_to_binding_error(rejection, effective_profile))
}

fn editor_rejection_phase(limit: AnalysisResourceLimit) -> &'static str {
    match limit {
        AnalysisResourceLimit::SourceBytes { .. } => "source",
        AnalysisResourceLimit::DocumentDiagrams { .. } => "document_scan",
        _ => "analysis-admission",
    }
}

fn editor_rejection_to_binding_error(
    rejection: AnalysisRejection,
    effective_profile: &'static str,
) -> BindingError {
    let limit = rejection.resource_limit();
    let message = rejection
        .payload()
        .diagnostics
        .first()
        .map(|diagnostic| diagnostic.message.clone())
        .unwrap_or_else(|| limit.to_string());
    BindingError::resource_limit(
        editor_rejection_phase(limit),
        limit.id(),
        u64::try_from(limit.observed()).unwrap_or(u64::MAX),
        u64::try_from(limit.maximum()).unwrap_or(u64::MAX),
        effective_profile,
        message,
    )
}

fn editor_options_cache_key(options_json: Option<&str>) -> &str {
    match options_json {
        Some(options_json) if !options_json.trim().is_empty() => options_json,
        _ => "",
    }
}

fn record_editor_document_context_build() {
    #[cfg(test)]
    {
        EDITOR_DOCUMENT_CONTEXT_BUILDS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

fn parse_analysis_options_with_profile(
    options_json: Option<&str>,
) -> Result<(AnalysisOptions, &'static str), BindingError> {
    let options_json = options_json
        .filter(|options_json| !options_json.trim().is_empty())
        .unwrap_or_default();
    let ceiling = crate::wasm_runtime_catalog()
        .resources
        .general_binding_default_profile;
    merman_bindings_core::analysis_options_with_resource_ceiling_and_profile(
        options_json.as_bytes(),
        ceiling,
        &[],
    )
}

#[cfg(test)]
fn parse_analysis_options(options_json: Option<&str>) -> Result<AnalysisOptions, BindingError> {
    parse_analysis_options_with_profile(options_json).map(|(options, _)| options)
}

fn code_actions_for_diagnostics(
    diagnostics: &[EditorDiagnostic],
    uri: &str,
) -> Vec<WasmCodeAction> {
    diagnostics
        .iter()
        .flat_map(|diagnostic| {
            let Some(data) = diagnostic.data.as_ref() else {
                return Vec::new();
            };
            code_actions_from_fixes(&data.fixes)
                .into_iter()
                .map(|action| {
                    let edits = action
                        .edits
                        .into_iter()
                        .map(|edit| WasmTextEdit {
                            fact_source: None,
                            range: edit.range,
                            new_text: edit.new_text,
                        })
                        .collect::<Vec<_>>();

                    WasmCodeAction {
                        title: action.title,
                        kind: "quickfix",
                        diagnostics: vec![diagnostic.clone()],
                        edit: WasmWorkspaceEdit {
                            fact_source: None,
                            changes: HashMap::from([(uri.to_string(), edits)]),
                        },
                        is_preferred: action.is_preferred,
                    }
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

fn symbol_kind_name(kind: EditorSemanticKind) -> &'static str {
    match kind {
        EditorSemanticKind::Class => "class",
        EditorSemanticKind::Event => "event",
        EditorSemanticKind::Function => "function",
        EditorSemanticKind::Module => "module",
        EditorSemanticKind::Namespace => "namespace",
        EditorSemanticKind::Object => "object",
        EditorSemanticKind::Package => "package",
        EditorSemanticKind::Property => "property",
        EditorSemanticKind::String => "string",
        EditorSemanticKind::Struct => "struct",
        EditorSemanticKind::Variable => "variable",
    }
}

fn fact_source_name(source: FenceTextIndexSource) -> &'static str {
    match source {
        FenceTextIndexSource::Unavailable => "unavailable",
        FenceTextIndexSource::ParserComplete => "parser_complete",
        FenceTextIndexSource::ParserRecovered => "parser_recovered",
    }
}

fn rename_error_to_js(err: RenameError) -> JsValue {
    binding_error_to_js(BindingError::new(
        BindingStatus::InvalidArgument,
        err.to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fact_source_names_match_parser_contract() {
        assert_eq!(
            fact_source_name(FenceTextIndexSource::Unavailable),
            "unavailable"
        );
        assert_eq!(
            fact_source_name(FenceTextIndexSource::ParserComplete),
            "parser_complete"
        );
        assert_eq!(
            fact_source_name(FenceTextIndexSource::ParserRecovered),
            "parser_recovered"
        );
    }

    fn reset_editor_document_context_cache_for_tests() {
        EDITOR_DOCUMENT_CONTEXT_CACHE.with(|cache| {
            cache.replace(None);
        });
        EDITOR_DOCUMENT_CONTEXT_BUILDS.store(0, std::sync::atomic::Ordering::SeqCst);
    }

    fn editor_document_context_builds_for_tests() -> usize {
        EDITOR_DOCUMENT_CONTEXT_BUILDS.load(std::sync::atomic::Ordering::SeqCst)
    }

    #[test]
    fn editor_language_enforces_the_web_interactive_source_ceiling_by_default() {
        let ceiling = crate::wasm_runtime_catalog()
            .resources
            .general_binding_default_profile;
        assert_eq!(ceiling, "interactive");

        let options = parse_analysis_options(None).expect("default editor analysis options");
        assert_eq!(options.max_source_bytes(), Some(2 * 1024 * 1024));
        assert_eq!(options.max_document_diagrams(), Some(256));
        for empty in ["", " \n\t", "{}", r#"{"resources":{"limits":{}}}"#] {
            assert_eq!(parse_analysis_options(Some(empty)).unwrap(), options);
        }

        let source = "x".repeat(2 * 1024 * 1024 + 1);
        let error = build_editor_document_analysis(&source, "file:///tmp/oversized.mmd", 1, None)
            .expect_err("oversized editor source must not create a snapshot");
        assert_eq!(error.status(), BindingStatus::ResourceLimitExceeded);
        assert!(
            error
                .message()
                .contains("exceeding max_source_bytes 2097152")
        );
    }

    #[test]
    fn editor_language_accepts_resource_profiles_and_projects_analysis_limits() {
        let constrained =
            parse_analysis_options(Some(r#"{"resources":{"profile":"constrained"}}"#))
                .expect("constrained editor profile");
        assert_eq!(constrained.max_source_bytes(), Some(1024 * 1024));
        assert_eq!(constrained.max_document_diagrams(), Some(128));

        let wrapped = parse_analysis_options(Some(
            r#"{"analysis":{"fixed_today":"2026-08-01","fixed_local_offset_minutes":60,"site_config":{"theme":"dark"},"lint":{"profile":"recommended"},"resources":{"profile":"interactive"}}}"#,
        ))
        .expect("wrapped interactive editor options");
        assert_eq!(wrapped.max_source_bytes(), Some(2 * 1024 * 1024));
        assert_eq!(wrapped.max_document_diagrams(), Some(256));
        assert_eq!(
            wrapped.rule_config().profile(),
            merman_analysis::AnalysisRuleProfile::Recommended
        );
        assert_eq!(
            wrapped
                .site_config()
                .expect("wrapped site config")
                .as_value()["theme"],
            "dark"
        );
        assert_eq!(
            wrapped.runtime_policy().fixed_local_offset_minutes(),
            Some(60)
        );
        let operation = wrapped
            .runtime_policy()
            .begin_operation()
            .expect("wrapped fixed date must produce an operation context");
        let today = operation.today_local();
        assert_eq!((today.year(), today.month(), today.day()), (2026, 8, 1));
        assert!(operation.today_is_fixed());
    }

    fn markdown_with_mermaid_fences(count: usize) -> String {
        let mut source = String::new();
        for index in 0..count {
            source.push_str("```mermaid\nflowchart TD\n");
            source.push_str(&format!("A{index} --> B{index}\n"));
            source.push_str("```\n");
        }
        source
    }

    #[test]
    fn editor_language_constrained_profile_limits_markdown_and_mdx_to_128_diagrams() {
        let options_json = Some(r#"{"resources":{"profile":"constrained"}}"#);
        let exact = markdown_with_mermaid_fences(128);
        let excessive = markdown_with_mermaid_fences(129);

        for extension in ["md", "mdx"] {
            build_editor_document_analysis(
                &exact,
                &format!("file:///tmp/constrained.{extension}"),
                1,
                options_json,
            )
            .expect("128 Mermaid fences must fit the constrained editor profile");

            let error = build_editor_document_analysis(
                &excessive,
                &format!("file:///tmp/constrained.{extension}"),
                1,
                options_json,
            )
            .expect_err("the 129th Mermaid fence must exceed the constrained editor profile");
            assert_eq!(error.status(), BindingStatus::ResourceLimitExceeded);
            assert!(
                error
                    .message()
                    .contains("Mermaid fence 129 exceeds max_document_diagrams 128"),
                "unexpected {extension} rejection: {}",
                error.message()
            );
        }
    }

    #[test]
    fn editor_language_default_profile_limits_markdown_and_mdx_to_256_diagrams() {
        let exact = markdown_with_mermaid_fences(256);
        let excessive = markdown_with_mermaid_fences(257);

        for extension in ["md", "mdx"] {
            build_editor_document_analysis(
                &exact,
                &format!("file:///tmp/interactive.{extension}"),
                1,
                None,
            )
            .expect("256 Mermaid fences must fit the default interactive editor profile");

            let error = build_editor_document_analysis(
                &excessive,
                &format!("file:///tmp/interactive.{extension}"),
                1,
                None,
            )
            .expect_err("the 257th Mermaid fence must exceed the interactive editor profile");
            assert_eq!(error.status(), BindingStatus::ResourceLimitExceeded);
            assert!(
                error
                    .message()
                    .contains("Mermaid fence 257 exceeds max_document_diagrams 256"),
                "unexpected {extension} rejection: {}",
                error.message()
            );
        }
    }

    #[test]
    fn editor_language_extracts_analysis_options_from_the_shared_binding_envelope() {
        for wrapper in [None, Some("analysis"), Some("merman")] {
            let analysis = serde_json::json!({
                "resources": {
                    "profile": "constrained",
                    "limits": { "max_model_items": 1 }
                }
            });
            let mut input = wrapper
                .map(|wrapper| serde_json::json!({ wrapper: analysis.clone() }))
                .unwrap_or(analysis);
            input["version"] =
                serde_json::Value::from(merman_bindings_core::BINDING_OPTIONS_SCHEMA_VERSION);
            input["parse"] = serde_json::json!({ "suppress_errors": true });
            let input = input.to_string();
            let options = parse_analysis_options(Some(&input)).expect(
                "validated binding resource and parse policy must not leak into analysis decoding",
            );
            assert_eq!(options.max_source_bytes(), Some(1024 * 1024));
            assert_eq!(options.max_document_diagrams(), Some(128));
        }

        let error =
            parse_analysis_options(Some(r#"{"analysis":{"parse":{"suppress_errors":true}}}"#))
                .expect_err("removed analysis parse policy must remain rejected inside wrappers");
        assert_eq!(error.status(), BindingStatus::OptionsJsonError);
        assert!(
            error
                .message()
                .contains("analysis option `parse` was removed")
        );
    }

    #[test]
    fn editor_language_resource_limits_can_only_tighten_the_transport_ceiling() {
        let options = parse_analysis_options(Some(
            r#"{"resources":{"limits":{"max_source_bytes":32,"max_document_diagrams":2}}}"#,
        ))
        .expect("stricter editor analysis limits");
        assert_eq!(options.max_source_bytes(), Some(32));
        assert_eq!(options.max_document_diagrams(), Some(2));

        let zero = parse_analysis_options(Some(
            r#"{"merman":{"resources":{"limits":{"max_document_diagrams":0}}}}"#,
        ))
        .expect("zero diagram limit must remain a finite limit");
        assert_eq!(zero.max_source_bytes(), Some(2 * 1024 * 1024));
        assert_eq!(zero.max_document_diagrams(), Some(0));

        let error = build_editor_document_analysis(
            "flowchart TD\nA-->B\nA-->C\n",
            "file:///tmp/tightened.mmd",
            1,
            Some(r#"{"resources":{"limits":{"max_source_bytes":16}}}"#),
        )
        .expect_err("tightened source limit must reject the editor generation");
        assert_eq!(error.status(), BindingStatus::ResourceLimitExceeded);
        assert!(error.message().contains("exceeding max_source_bytes 16"));

        let error = build_editor_document_analysis(
            &markdown_with_mermaid_fences(3),
            "file:///tmp/tightened.md",
            1,
            Some(r#"{"resources":{"limits":{"max_document_diagrams":2}}}"#),
        )
        .expect_err("tightened diagram limit must reject the third Mermaid fence");
        assert_eq!(error.status(), BindingStatus::ResourceLimitExceeded);
        assert!(
            error
                .message()
                .contains("Mermaid fence 3 exceeds max_document_diagrams 2")
        );

        let error = parse_analysis_options(Some(
            r#"{"resources":{"limits":{"max_source_bytes":2097153}}}"#,
        ))
        .expect_err("editor options must not loosen the Web ceiling");
        assert_eq!(error.status(), BindingStatus::OptionsJsonError);
        assert!(error.message().contains("loosen the transport ceiling"));

        let error = parse_analysis_options(Some(
            r#"{"resources":{"limits":{"max_document_diagrams":257}}}"#,
        ))
        .expect_err("editor options must not loosen the Web diagram ceiling");
        assert_eq!(error.status(), BindingStatus::OptionsJsonError);
        assert!(error.message().contains("loosen the transport ceiling"));
    }

    #[test]
    fn editor_language_rejects_unknown_or_looser_resource_profiles() {
        let unknown = parse_analysis_options(Some(r#"{"resources":{"profile":"future-profile"}}"#))
            .expect_err("unknown editor resource profile");
        assert_eq!(unknown.status(), BindingStatus::InvalidArgument);
        assert!(unknown.message().contains("unsupported resources.profile"));

        for profile in ["trusted-native", "unbounded-for-trusted-input"] {
            let options = format!(r#"{{"resources":{{"profile":"{profile}"}}}}"#);
            let error =
                parse_analysis_options(Some(&options)).expect_err("looser editor resource profile");
            assert_eq!(error.status(), BindingStatus::OptionsJsonError);
            assert!(error.message().contains("loosen the transport ceiling"));
        }
    }

    #[test]
    fn editor_language_preserves_resource_and_envelope_error_precedence() {
        for (input, status, message) in [
            (
                r#"{"resources":{"limits":{"max_model_items":1000000000}}}"#,
                BindingStatus::OptionsJsonError,
                "loosen the transport ceiling for `max_model_items`",
            ),
            (
                r#"{"version":2,"resources":{"limits":{"max_source_bytes":2097153}}}"#,
                BindingStatus::OptionsJsonError,
                "loosen the transport ceiling",
            ),
            (
                r#"{"analysis":[],"resources":{"profile":"trusted-native"}}"#,
                BindingStatus::OptionsJsonError,
                "wrapper must be an object",
            ),
            (
                r#"{"resources":{"limits":{"max_source_bytes":0}},"fixed_today":"invalid"}"#,
                BindingStatus::InvalidArgument,
                "resources.limits.max_source_bytes must be at least 1",
            ),
            (
                r#"{"fixed_today":"invalid","fixed_local_offset_minutes":1440}"#,
                BindingStatus::InvalidArgument,
                "fixed_local_offset_minutes",
            ),
            (
                r#"{"fixed_today":"invalid"}"#,
                BindingStatus::InvalidArgument,
                "fixed_today must be a canonical civil date",
            ),
        ] {
            let error = parse_analysis_options(Some(input)).unwrap_err();
            assert_eq!(error.status(), status, "input={input}");
            assert!(error.message().contains(message), "{error:?}");
        }
    }

    #[test]
    fn editor_language_helpers_cover_browser_editor_surface() {
        reset_editor_document_context_cache_for_tests();

        let completion_context = editor_document_context(
            "flowchart TD\nA-->B\nC-->\n",
            Some("file:///tmp/example.mmd".to_string()),
            None,
        )
        .unwrap();
        let completions =
            completion_for_snapshot(completion_context.analyzed.snapshot(), Position::new(2, 4));
        assert!(completions.items.iter().any(|item| item.label == "B"));

        let reference_context = editor_document_context(
            "flowchart TD\nA-->B\nA-->C\n",
            Some("file:///tmp/example.mmd".to_string()),
            None,
        )
        .unwrap();
        assert_eq!(
            references(
                reference_context.analyzed.snapshot(),
                Position::new(1, 0),
                true,
            )
            .unwrap()
            .len(),
            2
        );
        assert!(!document_symbols(reference_context.analyzed.snapshot()).is_empty());

        let payload =
            editor_analysis_payload("flowchart TD\nA-->\n", None, "file:///tmp/example.mmd")
                .unwrap();
        let diagnostics = analysis_payload_to_diagnostics(&payload);
        assert!(!diagnostics.is_empty());

        let actions = code_actions_for_diagnostics(&diagnostics, "file:///tmp/example.mmd");
        assert!(actions.iter().all(|action| action.kind == "quickfix"));
    }

    #[test]
    fn editor_language_context_reuses_same_source_across_browser_calls() {
        reset_editor_document_context_cache_for_tests();

        let source = "flowchart TD\nA-->B\n";
        let uri = "file:///tmp/example.mmd";

        let payload = editor_analysis_payload(source, None, uri).unwrap();
        assert_eq!(editor_document_context_builds_for_tests(), 1);

        let context = editor_document_context(source, Some(uri.to_string()), None).unwrap();
        assert_eq!(editor_document_context_builds_for_tests(), 1);
        assert!(context.analyzed.detection().is_some());

        let repeated_payload = editor_analysis_payload(source, Some(" \n "), uri).unwrap();
        assert_eq!(repeated_payload, payload);
        assert_eq!(editor_document_context_builds_for_tests(), 1);
    }

    #[test]
    fn one_entry_cache_shares_and_releases_analysis_generations() {
        reset_editor_document_context_cache_for_tests();
        let source = "flowchart TD\nA-->B\n";
        let uri = "file:///tmp/cache.mmd";

        let first = editor_document_context(source, Some(uri.to_string()), None).unwrap();
        let repeated = editor_document_context(source, Some(uri.to_string()), None).unwrap();
        let first_generation = first.analyzed.shared_analysis_generation();
        let repeated_generation = repeated.analyzed.shared_analysis_generation();
        let displaced = Arc::downgrade(&first_generation);

        assert!(Arc::ptr_eq(&first_generation, &repeated_generation));
        assert_eq!(editor_document_context_builds_for_tests(), 1);

        let replacement = editor_document_context(source, Some(uri.to_string()), Some("{}"))
            .expect("options mismatch replaces the one-entry cache");
        let replacement_generation = replacement.analyzed.shared_analysis_generation();
        assert!(!Arc::ptr_eq(&replacement_generation, &first_generation));
        assert_eq!(editor_document_context_builds_for_tests(), 2);

        drop(first_generation);
        drop(repeated_generation);
        drop(first);
        drop(repeated);
        assert!(displaced.upgrade().is_none());
    }

    #[test]
    fn editor_language_context_invalidates_on_source_or_uri_change() {
        reset_editor_document_context_cache_for_tests();

        let uri = "file:///tmp/example.mmd";
        let source = "flowchart TD\nA-->B\n";
        let updated_source = "flowchart TD\nA-->C\n";

        let first = editor_document_context(source, Some(uri.to_string()), None).unwrap();
        assert_eq!(editor_document_context_builds_for_tests(), 1);

        let repeated = editor_document_context(source, Some(uri.to_string()), None).unwrap();
        assert!(Arc::ptr_eq(&repeated, &first));
        assert_eq!(editor_document_context_builds_for_tests(), 1);

        let updated = editor_document_context(updated_source, Some(uri.to_string()), None).unwrap();
        assert!(!Arc::ptr_eq(&updated, &first));
        assert_eq!(updated.analyzed.snapshot().text(), updated_source);
        assert_eq!(editor_document_context_builds_for_tests(), 2);

        let other_uri = "file:///tmp/other.mmd";
        let other_document =
            editor_document_context(updated_source, Some(other_uri.to_string()), None)
                .expect("uri change rebuilds cached context");
        assert_eq!(other_document.analyzed.snapshot().uri().as_str(), other_uri);
        assert!(!Arc::ptr_eq(&other_document, &updated));
        assert_eq!(editor_document_context_builds_for_tests(), 3);
    }

    #[test]
    fn editor_session_moves_source_transfer_to_open_and_change() {
        reset_editor_document_context_cache_for_tests();
        let uri = "file:///tmp/session.mmd";
        let mut session =
            WasmEditorSession::new("flowchart TD\nA-->B\n", 1.0, Some(uri.to_string()), None)
                .expect("open editor session");

        assert_eq!(session.version(), 1);
        assert_eq!(session.uri(), uri);
        assert_eq!(editor_document_context_builds_for_tests(), 1);
        assert!(!document_symbols(session.context.analyzed.snapshot()).is_empty());
        assert_eq!(editor_document_context_builds_for_tests(), 1);

        session
            .update("flowchart TD\nA-->C\n", 2.0)
            .expect("change editor session");
        assert_eq!(session.version(), 2);
        assert_eq!(
            session.context.analyzed.snapshot().text(),
            "flowchart TD\nA-->C\n"
        );
        assert_eq!(editor_document_context_builds_for_tests(), 2);
    }

    #[test]
    fn incomplete_flowchart_detection_comes_from_the_shared_analyzed_snapshot() {
        reset_editor_document_context_cache_for_tests();
        let context = editor_document_context(
            "flowchart TD\nA[unterminated\n",
            Some("file:///tmp/incomplete.mmd".to_string()),
            None,
        )
        .expect("shared editor analysis");
        let detection = context
            .analyzed
            .detection()
            .expect("recoverable diagram detection");

        assert_eq!(
            detection.validity,
            DiagramDetectionValidity::RecoverableInvalid
        );
        assert_eq!(detection.diagram_type, "flowchart");
        assert_eq!(detection.syntax_id, "flowchart-v2");
        assert_eq!(detection.effective_layout_id, "elk");
        assert_eq!(editor_document_context_builds_for_tests(), 1);
    }

    #[test]
    fn wasm_detection_projection_is_independent_from_diagnostic_severity() {
        let cases = [
            (
                concat!(
                    "cynefin-beta\n",
                    "  complex\n",
                    "  complicated\n",
                    "  complicated --> complicated : \"Self-loop\"\n",
                ),
                "merman.parse.recovered_editor_facts",
                "error",
                "valid",
            ),
            (
                "flowchart TD\nA[unterminated\n",
                "merman.parse.diagram_parse",
                "hint",
                "recoverable-invalid",
            ),
        ];

        for (source, rule_id, severity, expected_validity) in cases {
            reset_editor_document_context_cache_for_tests();
            let options = serde_json::json!({
                "lint": {
                    "rule_severities": [{
                        "rule_id": rule_id,
                        "severity": severity
                    }]
                }
            })
            .to_string();
            let context = editor_document_context(
                source,
                Some(format!("file:///tmp/{severity}.mmd")),
                Some(&options),
            )
            .expect("shared editor analysis");

            let projected = WasmEditorDiagramDetection::from(context.analyzed.detection());
            assert_eq!(projected.status, "available");
            assert_eq!(projected.validity, expected_validity);
        }
    }

    #[test]
    fn all_family_editor_queries_share_one_analyzed_snapshot() {
        let repository_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let manifest: serde_json::Value =
            serde_json::from_str(include_str!("../../../playground/examples/manifest.json"))
                .expect("playground example manifest");
        let baselines = manifest["examples"]
            .as_array()
            .expect("example list")
            .iter()
            .filter(|example| example["evidence"]["role"] == "family-baseline")
            .collect::<Vec<_>>();
        assert_eq!(baselines.len(), merman_core::supported_diagrams().len());

        for example in baselines {
            let family = example["diagramType"].as_str().expect("diagram family");
            let fixture = example["fixture"].as_str().expect("fixture path");
            let source = std::fs::read_to_string(repository_root.join(fixture))
                .unwrap_or_else(|error| panic!("read {family} fixture {fixture}: {error}"));
            let uri = format!("file:///tmp/{family}.mmd");
            reset_editor_document_context_cache_for_tests();

            let context = editor_document_context(&source, Some(uri.clone()), None)
                .unwrap_or_else(|_| panic!("analyze {family}"));
            let detection = context
                .analyzed
                .detection()
                .unwrap_or_else(|| panic!("detect {family}"));
            assert_eq!(detection.diagram_type, family, "{family} detection");
            let diagnostics = analysis_payload_to_diagnostics(context.analyzed.payload());
            let _ = code_actions_for_diagnostics(&diagnostics, &uri);
            let snapshot = context.analyzed.snapshot();
            let header_character = source
                .lines()
                .next()
                .unwrap_or_default()
                .encode_utf16()
                .count();
            let _ = completion_for_snapshot(snapshot, Position::new(0, header_character));
            let _ = hover(snapshot, Position::new(0, 0));
            let _ = document_symbols(snapshot);
            let _ = prepare_rename(snapshot, Position::new(0, 0));
            let _ = rename(snapshot, Position::new(0, 0), "RenamedNode");
            assert_eq!(
                editor_document_context_builds_for_tests(),
                1,
                "{family} editor capabilities rebuilt the analyzed snapshot"
            );
        }
    }

    #[test]
    fn wasm_code_actions_share_sorted_overlap_policy() {
        let map = merman_analysis::SourceMap::new("0123456789");
        let valid_later = map.span(5, 6).unwrap();
        let valid_earlier = map.span(1, 2).unwrap();
        let overlap_left = map.span(0, 4).unwrap();
        let overlap_right = map.span(2, 5).unwrap();
        let diagnostic = EditorDiagnostic {
            range: Range::default(),
            severity: merman_analysis::DiagnosticSeverity::Warning,
            code: "merman.test".to_string(),
            source: "merman".to_string(),
            tags: Vec::new(),
            message: "test".to_string(),
            related: Vec::new(),
            data: Some(merman_editor_core::DiagnosticCodeActionData {
                id: "merman.test".to_string(),
                code: None,
                code_name: None,
                category: merman_analysis::DiagnosticCategory::Semantic,
                diagram_type: None,
                help: None,
                fixes: vec![
                    merman_analysis::DiagnosticFix::new(
                        "Sort edits",
                        vec![
                            merman_analysis::DiagnosticFixEdit::new(valid_later, "late"),
                            merman_analysis::DiagnosticFixEdit::new(valid_earlier, "early"),
                        ],
                    ),
                    merman_analysis::DiagnosticFix::new(
                        "Reject overlaps",
                        vec![
                            merman_analysis::DiagnosticFixEdit::new(overlap_right, "right"),
                            merman_analysis::DiagnosticFixEdit::new(overlap_left, "left"),
                        ],
                    ),
                ],
            }),
        };

        let actions = code_actions_for_diagnostics(&[diagnostic], "file:///tmp/example.mmd");

        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].title, "Sort edits");
        let edits = actions[0]
            .edit
            .changes
            .get("file:///tmp/example.mmd")
            .expect("uri edits");
        assert_eq!(edits.len(), 2);
        assert_eq!(edits[0].range.start, Position::new(0, 1));
        assert_eq!(edits[0].new_text, "early");
        assert_eq!(edits[1].range.start, Position::new(0, 5));
        assert_eq!(edits[1].new_text, "late");
    }

    #[cfg(feature = "fixes")]
    #[test]
    fn wasm_code_actions_include_frontmatter_config_migration_quickfix() {
        let source = "%%{ init: {\"theme\":\"dark\"} }%%\nflowchart TD\nA-->B\n";
        let uri = "file:///tmp/example.mmd";
        let context = build_editor_document_analysis(
            source,
            uri,
            1,
            Some(
                r#"{"version":4,"parse":{"suppress_errors":true},"analysis":{"lint":{"profile":"recommended"},"resources":{"profile":"constrained"}}}"#,
            ),
        )
        .expect("analysis context");
        let generation = context.shared_analysis_generation();
        assert!(
            context
                .payload()
                .diagnostics
                .iter()
                .all(|diagnostic| diagnostic.fixes.is_empty())
        );
        let payload = context.project_with_requested_fixes();
        assert!(Arc::ptr_eq(
            &generation,
            &context.shared_analysis_generation()
        ));
        assert!(
            context
                .payload()
                .diagnostics
                .iter()
                .all(|diagnostic| diagnostic.fixes.is_empty())
        );
        let diagnostics = analysis_payload_to_diagnostics(&payload);
        let actions = code_actions_for_diagnostics(&diagnostics, uri);

        let action = actions
            .iter()
            .find(|action| action.title == "Move init directive config into frontmatter")
            .expect("frontmatter migration action");
        assert!(action.is_preferred);
        let edits = action.edit.changes.get(uri).expect("uri edits");
        assert_eq!(edits.len(), 1);
        assert!(edits[0].new_text.starts_with("---\nconfig:\n"));
        assert!(edits[0].new_text.contains("theme: dark\n"));
        assert_eq!(edits[0].range.start, Position::new(0, 0));
        assert_eq!(edits[0].range.end, Position::new(1, 0));
    }

    #[test]
    fn editor_rejection_to_binding_error_preserves_structured_resource_details() {
        let catalog_limits = crate::wasm_runtime_catalog().resources.limits;
        let catalog_phase = |limit_id: &str| {
            catalog_limits
                .iter()
                .find(|limit| limit.id == limit_id)
                .unwrap_or_else(|| panic!("missing runtime catalog limit `{limit_id}`"))
                .phase
        };

        let source_options =
            parse_analysis_options(Some(r#"{"resources":{"limits":{"max_source_bytes":16}}}"#))
                .expect("tightened source options");
        let source_rejection = Analyzer::with_options(source_options)
            .analyze_generation("flowchart TD\nA-->B\nA-->C\n")
            .into_ready()
            .expect_err("oversized source must be rejected");
        let direct_source_error =
            editor_rejection_to_binding_error(source_rejection, "interactive");
        assert_eq!(
            direct_source_error.status(),
            BindingStatus::ResourceLimitExceeded
        );
        let details = direct_source_error
            .resource_details()
            .expect("structured details.resource for max_source_bytes");
        assert_eq!(details.limit_id, "max_source_bytes");
        assert_eq!(details.phase, "source");
        assert_eq!(details.phase, catalog_phase(details.limit_id));
        assert_eq!(details.actual, "flowchart TD\nA-->B\nA-->C\n".len() as u64);
        assert_eq!(details.max, 16);
        assert_eq!(details.profile, "interactive");
        assert_eq!(
            details.cause,
            merman_bindings_core::BindingResourceLimitCause::Ceiling
        );
        let json = merman_bindings_core::binding_error_js_details_json(&direct_source_error)
            .expect("serialize binding error details")
            .expect("non-null details");
        assert_eq!(json["resource"]["limit_id"], "max_source_bytes");
        assert_eq!(json["resource"]["phase"], "source");
        assert_eq!(json["resource"]["profile"], "interactive");
        assert_eq!(json["resource"]["cause"], "ceiling");

        let diagram_options = parse_analysis_options(Some(
            r#"{"resources":{"profile":"constrained","limits":{"max_document_diagrams":2}}}"#,
        ))
        .expect("constrained diagram options");
        let diagram_rejection = analyze_document_context_with_shared_text(
            &Analyzer::with_options(diagram_options),
            "file:///tmp/reject.md".to_string(),
            1,
            Arc::from(markdown_with_mermaid_fences(3)),
            DocumentKind::Markdown,
        )
        .expect_err("excessive document diagrams must be rejected");
        let direct_diagram_error =
            editor_rejection_to_binding_error(diagram_rejection, "constrained");
        assert_eq!(
            direct_diagram_error.status(),
            BindingStatus::ResourceLimitExceeded
        );
        let details = direct_diagram_error
            .resource_details()
            .expect("structured details.resource for max_document_diagrams");
        assert_eq!(details.limit_id, "max_document_diagrams");
        assert_eq!(details.phase, "document_scan");
        assert_eq!(details.phase, catalog_phase(details.limit_id));
        assert_eq!(details.actual, 3);
        assert_eq!(details.max, 2);
        assert_eq!(details.profile, "constrained");
        assert_eq!(
            details.cause,
            merman_bindings_core::BindingResourceLimitCause::Ceiling
        );

        // Verify end-to-end effective profile propagation across direct and wrapped envelopes.
        for (options_json, expected_profile) in [
            (
                Some(r#"{"resources":{"limits":{"max_source_bytes":16}}}"#),
                "interactive",
            ),
            (
                Some(r#"{"resources":{"profile":"constrained","limits":{"max_source_bytes":16}}}"#),
                "constrained",
            ),
            (
                Some(
                    r#"{"analysis":{"resources":{"profile":"constrained","limits":{"max_source_bytes":16}}}}"#,
                ),
                "constrained",
            ),
            (
                Some(
                    r#"{"merman":{"resources":{"profile":"constrained","limits":{"max_source_bytes":16}}}}"#,
                ),
                "constrained",
            ),
        ] {
            let error = build_editor_document_analysis(
                "flowchart TD\nA-->B\nA-->C\n",
                "file:///tmp/profile.mmd",
                1,
                options_json,
            )
            .expect_err("source limit rejection");
            assert_eq!(error.status(), BindingStatus::ResourceLimitExceeded);
            let details = error.resource_details().expect("source resource details");
            assert_eq!(details.limit_id, "max_source_bytes");
            assert_eq!(details.phase, "source");
            assert_eq!(details.phase, catalog_phase(details.limit_id));
            assert_eq!(details.actual, "flowchart TD\nA-->B\nA-->C\n".len() as u64);
            assert_eq!(details.max, 16);
            assert_eq!(details.profile, expected_profile);
            assert_eq!(
                details.cause,
                merman_bindings_core::BindingResourceLimitCause::Ceiling
            );
        }

        let diagram_error = build_editor_document_analysis(
            &markdown_with_mermaid_fences(3),
            "file:///tmp/profile.md",
            1,
            Some(r#"{"analysis":{"resources":{"profile":"constrained","limits":{"max_document_diagrams":2}}}}"#),
        )
        .expect_err("document diagram limit rejection");
        assert_eq!(diagram_error.status(), BindingStatus::ResourceLimitExceeded);
        let details = diagram_error
            .resource_details()
            .expect("document diagram resource details");
        assert_eq!(details.limit_id, "max_document_diagrams");
        assert_eq!(details.phase, "document_scan");
        assert_eq!(details.phase, catalog_phase(details.limit_id));
        assert_eq!(details.actual, 3);
        assert_eq!(details.max, 2);
        assert_eq!(details.profile, "constrained");
        assert_eq!(
            details.cause,
            merman_bindings_core::BindingResourceLimitCause::Ceiling
        );
    }

    #[test]
    fn editor_abi_integer_guards_reject_nan_negative_fractional_infinity_and_overflow() {
        for invalid in [
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            -1.0,
            0.0,
            0.5,
            1.5,
            f64::from(i32::MAX) + 1.0,
            4_294_967_296.0,
        ] {
            let err = checked_editor_session_version(invalid, None)
                .expect_err(&format!("version {invalid} must be rejected"));
            assert_eq!(err.status(), BindingStatus::InvalidArgument);
        }
        assert_eq!(checked_editor_session_version(1.0, None).unwrap(), 1);
        assert_eq!(
            checked_editor_session_version(f64::from(i32::MAX), Some(1)).unwrap(),
            i32::MAX
        );
        assert_eq!(
            checked_editor_session_version(2.0, Some(2))
                .unwrap_err()
                .status(),
            BindingStatus::InvalidArgument
        );

        for invalid in [
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            -1.0,
            -0.5,
            0.5,
            4_294_967_296.0,
        ] {
            let line_err = checked_editor_position(invalid, 0.0)
                .expect_err(&format!("line {invalid} must be rejected"));
            assert_eq!(line_err.status(), BindingStatus::InvalidArgument);
            let char_err = checked_editor_position(0.0, invalid)
                .expect_err(&format!("character {invalid} must be rejected"));
            assert_eq!(char_err.status(), BindingStatus::InvalidArgument);
        }
        assert_eq!(
            checked_editor_position(0.0, 0.0).unwrap(),
            Position::new(0, 0)
        );
        assert_eq!(
            checked_editor_position(-0.0, 42.0).unwrap(),
            Position::new(0, 42)
        );
        assert_eq!(
            checked_editor_position(f64::from(u32::MAX), 0.0).unwrap(),
            Position::new(u32::MAX as usize, 0)
        );
    }
}
