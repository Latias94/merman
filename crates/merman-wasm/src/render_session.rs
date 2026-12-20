//! Immutable, instance-scoped render services for browser hosts.

#[cfg(target_arch = "wasm32")]
use crate::{HostTextMeasureCallback, validate_host_text_measure_callback};
use crate::{
    binding_error_to_js, options_bytes, string_result, text_operation_result,
    wasm_artifact_contract, wasm_operation_control, wasm_options,
};
use merman_bindings_core::{
    BindingEngine, BindingEngineServices, BindingError, BindingOperationRequest,
    BindingOperationResult, DirectSvgRequest, LayoutBackendOption, SvgOutputProfileOption,
    build_icon_registry_from_json,
};
use std::cell::Cell;
#[cfg(target_arch = "wasm32")]
use std::cell::OnceCell;
use wasm_bindgen::prelude::*;

#[wasm_bindgen(js_name = RenderSession)]
pub struct WasmRenderSession {
    engine: BindingEngine,
    #[cfg(target_arch = "wasm32")]
    services: BindingEngineServices,
    #[cfg(target_arch = "wasm32")]
    callback_engine: OnceCell<Result<BindingEngine, BindingError>>,
    active: Cell<bool>,
}

#[wasm_bindgen(js_class = RenderSession)]
impl WasmRenderSession {
    #[wasm_bindgen(constructor)]
    pub fn new(icon_packs_json: Option<String>) -> Result<WasmRenderSession, JsValue> {
        let registry =
            build_icon_registry_from_json(icon_packs_json.as_deref().unwrap_or("[]").as_bytes())
                .map_err(binding_error_to_js)?;
        let services = BindingEngineServices::new().with_icon_registry(registry);
        let engine = wasm_artifact_contract()
            .create_engine_with_services(b"", services.clone())
            .map_err(binding_error_to_js)?;
        #[cfg(feature = "native-compact")]
        let engine = engine.with_web_session_compact_defaults();
        Ok(Self {
            engine,
            #[cfg(target_arch = "wasm32")]
            services,
            #[cfg(target_arch = "wasm32")]
            callback_engine: OnceCell::new(),
            active: Cell::new(false),
        })
    }

    #[wasm_bindgen(js_name = renderSvg)]
    pub fn render_svg(
        &self,
        source: &str,
        options_json: Option<String>,
    ) -> Result<String, JsValue> {
        self.with_operation(|| self.output("svg", source, options_json, &self.engine))
    }

    /// Renders source as Compact SVG with classic, plain-label defaults.
    #[wasm_bindgen(js_name = renderSvgCompact)]
    pub fn render_svg_compact(
        &self,
        source: &str,
        diagram_id: Option<String>,
        layout: Option<String>,
    ) -> Result<String, JsValue> {
        self.with_operation(|| {
            self.render_compact(source, diagram_id.as_deref(), layout.as_deref())
                .map_err(binding_error_to_js)
        })
    }

    pub fn warmup(&self) -> Result<(), JsValue> {
        self.with_operation(|| self.engine.warmup().map_err(binding_error_to_js))
    }

    #[wasm_bindgen(js_name = renderSvgResult)]
    pub fn render_svg_result(
        &self,
        source: &str,
        options_json: Option<String>,
    ) -> Result<JsValue, JsValue> {
        self.with_operation(|| self.svg_result(source, options_json, &self.engine))
    }

    #[wasm_bindgen(js_name = layoutJson)]
    pub fn layout_json(
        &self,
        source: &str,
        options_json: Option<String>,
    ) -> Result<String, JsValue> {
        self.with_operation(|| self.output("layout-json", source, options_json, &self.engine))
    }

    #[cfg(feature = "draw-list")]
    #[wasm_bindgen(js_name = drawListJson)]
    pub fn draw_list_json(
        &self,
        source: &str,
        options_json: Option<String>,
    ) -> Result<String, JsValue> {
        self.with_operation(|| self.output("draw-list-json", source, options_json, &self.engine))
    }

    #[cfg(feature = "draw-list")]
    #[wasm_bindgen(js_name = drawListBinary)]
    pub fn draw_list_binary(
        &self,
        source: &str,
        options_json: Option<String>,
    ) -> Result<Vec<u8>, JsValue> {
        self.with_operation(|| Self::binary_output(source, options_json, &self.engine))
    }

    #[wasm_bindgen(js_name = edgeGeometryJson)]
    pub fn edge_geometry_json(
        &self,
        source: &str,
        options_json: Option<String>,
    ) -> Result<String, JsValue> {
        self.with_operation(|| {
            self.output("edge-geometry-json", source, options_json, &self.engine)
        })
    }

    #[cfg(target_arch = "wasm32")]
    #[wasm_bindgen(js_name = renderSvgWithTextMeasurer)]
    pub fn render_svg_with_text_measurer(
        &self,
        source: &str,
        options_json: Option<String>,
        callback: js_sys::Function,
    ) -> Result<String, JsValue> {
        let callback = validate_host_text_measure_callback(callback)?;
        self.with_operation(|| {
            self.with_measurer(callback, |engine| {
                self.output("svg", source, options_json, engine)
            })
        })
    }

    #[cfg(target_arch = "wasm32")]
    #[wasm_bindgen(js_name = renderSvgResultWithTextMeasurer)]
    pub fn render_svg_result_with_text_measurer(
        &self,
        source: &str,
        options_json: Option<String>,
        callback: js_sys::Function,
    ) -> Result<JsValue, JsValue> {
        let callback = validate_host_text_measure_callback(callback)?;
        self.with_operation(|| {
            self.with_measurer(callback, |engine| {
                self.svg_result(source, options_json, engine)
            })
        })
    }

    #[cfg(target_arch = "wasm32")]
    #[wasm_bindgen(js_name = layoutJsonWithTextMeasurer)]
    pub fn layout_json_with_text_measurer(
        &self,
        source: &str,
        options_json: Option<String>,
        callback: js_sys::Function,
    ) -> Result<String, JsValue> {
        let callback = validate_host_text_measure_callback(callback)?;
        self.with_operation(|| {
            self.with_measurer(callback, |engine| {
                self.output("layout-json", source, options_json, engine)
            })
        })
    }

    #[cfg(all(feature = "draw-list", target_arch = "wasm32"))]
    #[wasm_bindgen(js_name = drawListJsonWithTextMeasurer)]
    pub fn draw_list_json_with_text_measurer(
        &self,
        source: &str,
        options_json: Option<String>,
        callback: js_sys::Function,
    ) -> Result<String, JsValue> {
        let callback = validate_host_text_measure_callback(callback)?;
        self.with_operation(|| {
            self.with_measurer(callback, |engine| {
                self.output("draw-list-json", source, options_json, engine)
            })
        })
    }

    #[cfg(all(feature = "draw-list", target_arch = "wasm32"))]
    #[wasm_bindgen(js_name = drawListBinaryWithTextMeasurer)]
    pub fn draw_list_binary_with_text_measurer(
        &self,
        source: &str,
        options_json: Option<String>,
        callback: js_sys::Function,
    ) -> Result<Vec<u8>, JsValue> {
        let callback = validate_host_text_measure_callback(callback)?;
        self.with_operation(|| {
            self.with_measurer(callback, |engine| {
                Self::binary_output(source, options_json, engine)
            })
        })
    }

    #[cfg(target_arch = "wasm32")]
    #[wasm_bindgen(js_name = edgeGeometryJsonWithTextMeasurer)]
    pub fn edge_geometry_json_with_text_measurer(
        &self,
        source: &str,
        options_json: Option<String>,
        callback: js_sys::Function,
    ) -> Result<String, JsValue> {
        let callback = validate_host_text_measure_callback(callback)?;
        self.with_operation(|| {
            self.with_measurer(callback, |engine| {
                self.output("edge-geometry-json", source, options_json, engine)
            })
        })
    }
}

impl WasmRenderSession {
    pub(super) fn render_compact(
        &self,
        source: &str,
        diagram_id: Option<&str>,
        layout: Option<&str>,
    ) -> Result<String, BindingError> {
        self.engine.render_svg_direct_typed(
            source.as_bytes(),
            DirectSvgRequest {
                diagram_id,
                layout: layout.map(LayoutBackendOption::from_id).transpose()?,
                output_profile: Some(SvgOutputProfileOption::Compact),
                ..DirectSvgRequest::default()
            },
            wasm_operation_control(None),
        )
    }

    #[cfg(feature = "draw-list")]
    fn binary_output(
        source: &str,
        options_json: Option<String>,
        engine: &BindingEngine,
    ) -> Result<Vec<u8>, JsValue> {
        let (options, timeout) =
            wasm_options(options_bytes(options_json.as_deref())).map_err(binding_error_to_js)?;
        engine
            .execute_session_draw_list_binary(
                source.as_bytes(),
                &options,
                wasm_operation_control(timeout),
            )
            .map_err(binding_error_to_js)
    }

    fn output(
        &self,
        operation: &'static str,
        source: &str,
        options_json: Option<String>,
        engine: &BindingEngine,
    ) -> Result<String, JsValue> {
        string_result(Self::request(
            operation,
            source,
            options_json.as_deref(),
            |request| engine.execute_session_render_data(request),
        ))
    }

    fn svg_result(
        &self,
        source: &str,
        options_json: Option<String>,
        engine: &BindingEngine,
    ) -> Result<JsValue, JsValue> {
        text_operation_result(
            Self::svg_operation_result(source, options_json.as_deref(), engine),
            "svg",
        )
    }

    pub(super) fn svg_operation_result(
        source: &str,
        options_json: Option<&str>,
        engine: &BindingEngine,
    ) -> Result<BindingOperationResult, BindingError> {
        Self::request("svg", source, options_json, |request| {
            engine.execute_session_render_result(request)
        })
    }

    fn request<T>(
        operation: &'static str,
        source: &str,
        options_json: Option<&str>,
        run: impl FnOnce(BindingOperationRequest<'_>) -> Result<T, BindingError>,
    ) -> Result<T, BindingError> {
        let (options, timeout) = wasm_options(options_bytes(options_json))?;
        run(BindingOperationRequest::new(operation, source.as_bytes())
            .with_options_json(&options)
            .with_control(wasm_operation_control(timeout)))
    }

    #[cfg(test)]
    pub(super) fn binding_engine(&self) -> &BindingEngine {
        &self.engine
    }

    fn with_operation<T>(&self, run: impl FnOnce() -> Result<T, JsValue>) -> Result<T, JsValue> {
        crate::render_operation::with_active(
            &self.active,
            "a render session cannot be re-entered from its text measurement callback",
            run,
        )
    }

    #[cfg(target_arch = "wasm32")]
    fn with_measurer<T>(
        &self,
        callback: HostTextMeasureCallback,
        run: impl FnOnce(&BindingEngine) -> Result<T, JsValue>,
    ) -> Result<T, JsValue> {
        // The callback environment has its own immutable renderer services. Keep its defaults
        // cached too, and only install the actual JS callback for this operation's scope.
        let engine = self.callback_engine.get_or_init(|| {
            let services = self
                .services
                .clone()
                .with_host_text_measurer(std::sync::Arc::new(crate::WasmHostTextMeasurer));
            let engine = wasm_artifact_contract().create_engine_with_services(b"", services);
            #[cfg(feature = "native-compact")]
            let engine = engine.map(BindingEngine::with_web_session_compact_defaults);
            engine
        });
        let engine = engine
            .as_ref()
            .map_err(|error| binding_error_to_js(error.clone()))?;
        crate::with_host_text_measure_callback(callback, || run(engine))
    }
}
