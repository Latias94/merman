use wasm_bindgen::prelude::*;

use merman_bindings_core::{
    BindingEngine, BindingEngineServices, BindingError, BoundPreparedSource, OperationControl,
};

use crate::wire;

// Node-WASM executes on the caller thread. Use the host Promise directly so
// the async producer has the same admission point as its synchronous peer.
#[cfg(feature = "draw-list")]
#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = Promise, js_name = resolve)]
    fn resolve_bytes(bytes: Vec<u8>) -> JsValue;
    #[wasm_bindgen(js_namespace = Promise, js_name = reject)]
    fn reject_error(error: JsValue) -> JsValue;
}

#[wasm_bindgen(js_name = "WasmEngine")]
pub struct WasmEngine {
    engine: Option<(BindingEngine, BindingEngineServices)>,
}

impl WasmEngine {
    fn engine(&self) -> Result<&BindingEngine, JsValue> {
        self.state().map(|(engine, _)| engine)
    }

    fn state(&self) -> Result<&(BindingEngine, BindingEngineServices), JsValue> {
        self.engine
            .as_ref()
            .ok_or_else(|| wasm_binding_error(wire::disposed_error()))
    }
}

#[wasm_bindgen]
impl WasmEngine {
    #[wasm_bindgen(constructor)]
    pub fn new(
        options_json: String,
        icon_packs_json: Option<String>,
    ) -> Result<WasmEngine, JsValue> {
        wire::create_engine_with_icon_packs(&options_json, icon_packs_json.as_deref())
            .map(|engine| Self {
                engine: Some(engine),
            })
            .map_err(|error| JsValue::from_str(&wire::error_envelope(&error)))
    }

    pub fn execute(
        &self,
        request_json: String,
        timeout_ms: Option<u32>,
    ) -> Result<String, JsValue> {
        Ok(wire::execute_wire_with_admitted_control(
            self.engine()?,
            &request_json,
            wire::admitted_operation_control(timeout_ms),
            timeout_ms,
        ))
    }

    #[wasm_bindgen(js_name = "runtimeCatalogJson")]
    pub fn runtime_catalog_json(&self) -> Result<String, JsValue> {
        self.engine()?;
        wire::runtime_catalog_wire()
            .map_err(|error| JsValue::from_str(&wire::error_envelope(&error)))
    }

    #[wasm_bindgen(js_name = "metadataJson")]
    pub fn metadata_json(&self, id: String) -> Result<String, JsValue> {
        wire::metadata_wire_for_engine(self.engine()?, &id)
            .map_err(|error| JsValue::from_str(&wire::error_envelope(&error)))
    }

    #[wasm_bindgen(js_name = "executeSync")]
    pub fn execute_sync(
        &self,
        request_json: String,
        timeout_ms: Option<u32>,
    ) -> Result<String, JsValue> {
        Ok(wire::execute_wire_with_admitted_control(
            self.engine()?,
            &request_json,
            wire::admitted_operation_control(timeout_ms),
            timeout_ms,
        ))
    }

    #[cfg(feature = "draw-list")]
    #[wasm_bindgen(js_name = "executeDrawListBinary")]
    pub fn execute_draw_list_binary(
        &self,
        request_json: String,
        timeout_ms: Option<u32>,
    ) -> JsValue {
        self.execute_draw_list_binary_sync(request_json, timeout_ms)
            .map_or_else(reject_error, resolve_bytes)
    }

    #[cfg(feature = "draw-list")]
    #[wasm_bindgen(js_name = "executeDrawListBinarySync")]
    pub fn execute_draw_list_binary_sync(
        &self,
        request_json: String,
        timeout_ms: Option<u32>,
    ) -> Result<Vec<u8>, JsValue> {
        wire::execute_draw_list_binary(
            self.engine()?,
            &request_json,
            wire::admitted_operation_control(timeout_ms),
            timeout_ms,
        )
        .map_err(wasm_binding_error)
    }

    #[wasm_bindgen(js_name = "executeSvgResponseSync")]
    pub fn execute_svg_response_sync(
        &self,
        request_json: String,
        timeout_ms: Option<u32>,
    ) -> Result<String, JsValue> {
        wire::execute_svg_response_with_admitted_control(
            self.engine()?,
            &request_json,
            wire::admitted_operation_control(timeout_ms),
            timeout_ms,
        )
        .map_err(|error| JsValue::from_str(&wire::error_envelope(&error)))
    }

    #[wasm_bindgen(js_name = "warmupEngine")]
    pub fn warmup_engine(&self) -> Result<(), JsValue> {
        wire::warmup(self.engine()?).map_err(wasm_binding_error)
    }

    #[wasm_bindgen(js_name = "prepareSource")]
    pub fn prepare_source(&self, source: String) -> Result<WasmPreparedSource, JsValue> {
        let (engine, services) = self.state()?;
        let prepared =
            wire::prepare_source(engine, &source, services).map_err(wasm_binding_error)?;
        Ok(WasmPreparedSource {
            prepared: Some(prepared),
        })
    }

    #[wasm_bindgen(js_name = "executeBatchSync")]
    pub fn execute_batch_sync(&self, requests: Vec<String>) -> Result<Vec<String>, JsValue> {
        wire::execute_batch(self.engine()?, &requests, OperationControl::new())
            .map_err(wasm_binding_error)
            .map(|items| {
                items
                    .into_iter()
                    .map(|item| item.unwrap_or_else(|error| wire::error_envelope(&error)))
                    .collect()
            })
    }

    pub fn dispose(&mut self) {
        self.engine.take();
    }
}

#[wasm_bindgen]
pub struct WasmPreparedSource {
    prepared: Option<BoundPreparedSource>,
}

#[wasm_bindgen]
impl WasmPreparedSource {
    #[wasm_bindgen(js_name = "renderSvgSync")]
    pub fn render_svg_sync(
        &self,
        options_json: Option<String>,
        timeout_ms: Option<u32>,
    ) -> Result<String, JsValue> {
        let prepared = self
            .prepared
            .as_ref()
            .ok_or_else(|| wasm_binding_error(wire::disposed_error()))?;
        wire::render_prepared_svg(prepared, options_json.as_deref(), timeout_ms)
            .map_err(wasm_binding_error)
    }

    #[wasm_bindgen(js_name = "drawListJsonSync")]
    pub fn draw_list_json_sync(
        &self,
        options_json: Option<String>,
        timeout_ms: Option<u32>,
    ) -> Result<String, JsValue> {
        let prepared = self
            .prepared
            .as_ref()
            .ok_or_else(|| wasm_binding_error(wire::disposed_error()))?;
        wire::render_prepared_draw_list_json(prepared, options_json.as_deref(), timeout_ms)
            .map_err(wasm_binding_error)
    }

    #[cfg(feature = "draw-list")]
    #[wasm_bindgen(js_name = "drawListBinarySync")]
    pub fn draw_list_binary_sync(
        &self,
        options_json: Option<String>,
        timeout_ms: Option<u32>,
    ) -> Result<Vec<u8>, JsValue> {
        let prepared = self
            .prepared
            .as_ref()
            .ok_or_else(|| wasm_binding_error(wire::disposed_error()))?;
        wire::render_prepared_draw_list_binary(prepared, options_json.as_deref(), timeout_ms)
            .map_err(wasm_binding_error)
    }

    pub fn dispose(&mut self) {
        self.prepared.take();
    }
}

fn wasm_binding_error(error: BindingError) -> JsValue {
    JsValue::from_str(&wire::error_envelope(&error))
}

#[wasm_bindgen(js_name = "transportIdentityJson")]
pub fn transport_identity_json() -> Result<String, JsValue> {
    wire::transport_identity_wire(wire::NodeTransportKind::Wasm)
        .map_err(|error| JsValue::from_str(&wire::error_envelope(&error)))
}

#[cfg(test)]
mod tests {
    use super::WasmEngine;

    #[cfg(all(feature = "draw-list", feature = "all-diagrams"))]
    #[test]
    fn wasm_returns_raw_draw_list_bytes() {
        let engine = WasmEngine::new(String::new(), None).unwrap();
        let source = include_str!("../../../fixtures/bindings/draw-list-flowchart.mmd");
        let frame = serde_json::json!({"operation_id":"draw-list-json","source":source,"include_metadata":false});
        let bytes = engine
            .execute_draw_list_binary_sync(frame.to_string(), None)
            .unwrap();
        assert_eq!(
            bytes,
            engine
                .engine()
                .unwrap()
                .draw_list_binary(source.as_bytes())
                .unwrap()
        );
        let prepared = engine.prepare_source(source.to_owned()).unwrap();
        let json = prepared
            .draw_list_json_sync(
                Some(r#"{"draw_list":{"expand_markers":true}}"#.to_owned()),
                None,
            )
            .unwrap();
        assert!(json.contains(r#""schemaVersion":1"#));
        assert!(json.contains(r#""markers":[]"#));
        let prepared_bytes = prepared.draw_list_binary_sync(None, None).unwrap();
        assert_eq!(prepared_bytes, bytes);
    }

    #[test]
    fn dispose_is_idempotent_and_removes_the_engine() {
        let mut engine = WasmEngine::new(String::new(), None).expect("construct WasmEngine");
        engine.dispose();
        engine.dispose();
        assert!(engine.engine.is_none());
    }
}
