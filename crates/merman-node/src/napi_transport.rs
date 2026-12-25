use merman_bindings_core::{
    BindingEngine, BindingEngineServices, BindingError, BoundPreparedSource, DirectSvgRequest,
    LayoutBackendOption, OperationControl,
};
use napi::{
    Env, JsString, JsValue, Property, Status, Task, ValueType,
    bindgen_prelude::{
        Array, Buffer, Either, FnArgs, FromNapiValue, Function, FunctionRef, JsObjectValue, Object,
        PromiseRaw, ToNapiValue, TypeName, Unknown, ValidateNapiValue,
    },
};
use napi_derive::napi;
use std::sync::{Arc, Mutex};

use crate::wire;

#[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
#[global_allocator]
static GLOBAL_ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[napi(js_name = "NativeEngine")]
pub struct NativeEngine {
    engine: Option<Arc<BindingEngine>>,
    services: Option<BindingEngineServices>,
}

#[napi(object, object_from_js = false)]
pub struct SvgOperationFailure {
    #[napi(js_name = "errorJson")]
    pub error_json: String,
}

impl NativeEngine {
    fn from_wire_options(options_json: &str, icon_packs_json: Option<&str>) -> napi::Result<Self> {
        wire::create_engine_with_icon_packs(options_json, icon_packs_json)
            .map(|(engine, services)| Self {
                engine: Some(Arc::new(engine)),
                services: Some(services),
            })
            .map_err(napi_binding_error)
    }

    fn engine(&self) -> Result<&Arc<BindingEngine>, napi::Error> {
        self.engine
            .as_ref()
            .ok_or_else(|| napi_binding_error(wire::disposed_error()))
    }

    fn admit_task<F>(
        &self,
        env: &Env,
        signal: Option<Object<'_>>,
        timeout_ms: Option<u32>,
        execute: F,
    ) -> napi::Result<ExecuteTask<F>> {
        let engine = Arc::clone(self.engine()?);
        let control = wire::admitted_operation_control(timeout_ms);
        // Use cooperative cancellation so queued libuv work still computes the canonical error.
        let abort_cleanup = signal
            .map(|signal| attach_abort_signal(env, signal, &control))
            .transpose()?
            .flatten();
        Ok(ExecuteTask {
            control,
            engine,
            execute,
            abort_cleanup,
        })
    }

    #[cfg(test)]
    fn admit_task_without_signal<F>(
        &self,
        timeout_ms: Option<u32>,
        execute: F,
    ) -> napi::Result<ExecuteTask<F>> {
        let engine = Arc::clone(self.engine()?);
        let control = wire::admitted_operation_control(timeout_ms);
        Ok(ExecuteTask {
            control,
            engine,
            execute,
            abort_cleanup: None,
        })
    }
}

#[napi]
impl NativeEngine {
    #[napi(constructor)]
    pub fn new(
        options_json: JsString<'_>,
        icon_packs_json: Option<JsString<'_>>,
    ) -> napi::Result<Self> {
        let options_json = read_binding_options_json(options_json)?;
        let icon_packs_json = icon_packs_json.map(read_icon_packs_json).transpose()?;
        Self::from_wire_options(&options_json, icon_packs_json.as_deref())
    }

    #[napi]
    pub fn execute(
        &self,
        env: Env,
        request_json: JsString<'_>,
        signal: Option<Object<'_>>,
        timeout_ms: Option<u32>,
    ) -> napi::Result<PromiseRaw<'_, String>> {
        self.engine()?;
        let request_json = match read_async_request_json(request_json, signal.as_ref())? {
            Ok(request_json) => request_json,
            Err(error) => return PromiseRaw::resolve(&env, wire::error_envelope(&error)),
        };
        let task = self.admit_task(
            &env,
            signal,
            timeout_ms,
            move |engine: &BindingEngine, control| {
                Ok(wire::execute_wire_with_admitted_control(
                    engine,
                    &request_json,
                    control,
                    timeout_ms,
                ))
            },
        )?;
        spawn_task(&env, task)
    }

    #[napi(js_name = "executeSvg")]
    pub fn execute_svg(
        &self,
        env: Env,
        source: JsString<'_>,
        options_json: Option<JsString<'_>>,
        signal: Option<Object<'_>>,
        timeout_ms: Option<u32>,
    ) -> napi::Result<PromiseRaw<'_, Either<String, SvgOperationFailure>>> {
        self.engine()?;
        let (source, options_json) = read_svg_input(source, options_json)?;
        let task = self.admit_task(
            &env,
            signal,
            timeout_ms,
            move |engine: &BindingEngine, control| {
                Ok(execute_direct_svg(
                    engine,
                    &source,
                    wire::DirectSvgOptions::Json(options_json.as_deref()),
                    control,
                    timeout_ms,
                ))
            },
        )?;
        spawn_task(&env, task)
    }

    #[napi(js_name = "executeSvgWithId")]
    pub fn execute_svg_with_id(
        &self,
        env: Env,
        source: JsString<'_>,
        diagram_id: JsString<'_>,
        signal: Option<Object<'_>>,
        timeout_ms: Option<u32>,
    ) -> napi::Result<PromiseRaw<'_, Either<String, SvgOperationFailure>>> {
        self.engine()?;
        let (source, diagram_id) = read_svg_id_input(source, diagram_id)?;
        let task = self.admit_task(
            &env,
            signal,
            timeout_ms,
            move |engine: &BindingEngine, control| {
                Ok(execute_direct_svg(
                    engine,
                    &source,
                    wire::DirectSvgOptions::DiagramId(&diagram_id),
                    control,
                    timeout_ms,
                ))
            },
        )?;
        spawn_task(&env, task)
    }

    #[napi(js_name = "executeDrawList")]
    pub fn execute_draw_list(
        &self,
        env: Env,
        source: JsString<'_>,
        options_json: Option<JsString<'_>>,
        signal: Option<Object<'_>>,
        timeout_ms: Option<u32>,
    ) -> napi::Result<PromiseRaw<'_, Either<String, SvgOperationFailure>>> {
        self.engine()?;
        let (source, options_json) = read_svg_input(source, options_json)?;
        let task = self.admit_task(
            &env,
            signal,
            timeout_ms,
            move |engine: &BindingEngine, control| {
                Ok(execute_direct_draw_list(
                    engine,
                    &source,
                    options_json.as_deref(),
                    control,
                    timeout_ms,
                ))
            },
        )?;
        spawn_task(&env, task)
    }

    #[cfg(feature = "draw-list")]
    #[napi(js_name = "executeDrawListBinary")]
    pub fn execute_draw_list_binary(
        &self,
        env: Env,
        request_json: JsString<'_>,
        signal: Option<Object<'_>>,
        timeout_ms: Option<u32>,
    ) -> napi::Result<PromiseRaw<'_, Buffer>> {
        self.engine()?;
        let request_json =
            read_async_request_json(request_json, signal.as_ref())?.map_err(napi_binding_error)?;
        let task = self.admit_task(
            &env,
            signal,
            timeout_ms,
            move |engine: &BindingEngine, control| {
                draw_list_buffer(engine, &request_json, control, timeout_ms)
            },
        )?;
        spawn_task(&env, task)
    }

    #[cfg(feature = "draw-list")]
    #[napi(js_name = "executeDrawListBinarySync")]
    pub fn execute_draw_list_binary_sync(
        &self,
        request_json: JsString<'_>,
        timeout_ms: Option<u32>,
    ) -> napi::Result<Buffer> {
        let engine = self.engine()?;
        let request_json = read_request_json(request_json)?.map_err(napi_binding_error)?;
        draw_list_buffer(
            engine,
            &request_json,
            wire::admitted_operation_control(timeout_ms),
            timeout_ms,
        )
    }

    #[napi(js_name = "runtimeCatalogJson")]
    pub fn runtime_catalog_json(&self) -> napi::Result<String> {
        self.engine()?;
        wire::runtime_catalog_wire().map_err(napi_binding_error)
    }

    #[napi(js_name = "metadataJson")]
    pub fn metadata_json(&self, id: JsString<'_>) -> napi::Result<String> {
        let engine = self.engine()?;
        let id = read_metadata_id(id)?;
        wire::metadata_wire_for_engine(engine.as_ref(), &id).map_err(napi_binding_error)
    }

    #[napi(js_name = "executeSync")]
    pub fn execute_sync(
        &self,
        request_json: JsString<'_>,
        timeout_ms: Option<u32>,
    ) -> napi::Result<String> {
        let engine = self.engine()?;
        let request_json = match read_request_json(request_json)? {
            Ok(request_json) => request_json,
            Err(error) => return Ok(wire::error_envelope(&error)),
        };
        Ok(wire::execute_wire_with_admitted_control(
            engine.as_ref(),
            &request_json,
            wire::admitted_operation_control(timeout_ms),
            timeout_ms,
        ))
    }

    #[napi(js_name = "executeSvgSync")]
    pub fn execute_svg_sync(
        &self,
        source: JsString<'_>,
        options_json: Option<JsString<'_>>,
        timeout_ms: Option<u32>,
    ) -> napi::Result<Either<String, SvgOperationFailure>> {
        let engine = self.engine()?;
        let (source, options_json) = read_svg_input(source, options_json)?;
        Ok(execute_direct_svg(
            engine.as_ref(),
            &source,
            wire::DirectSvgOptions::Json(options_json.as_deref()),
            wire::admitted_operation_control(timeout_ms),
            timeout_ms,
        ))
    }

    #[napi(js_name = "executeSvgWithIdSync")]
    pub fn execute_svg_with_id_sync(
        &self,
        source: JsString<'_>,
        diagram_id: JsString<'_>,
        timeout_ms: Option<u32>,
    ) -> napi::Result<Either<String, SvgOperationFailure>> {
        let engine = self.engine()?;
        let (source, diagram_id) = read_svg_id_input(source, diagram_id)?;
        Ok(execute_direct_svg(
            engine.as_ref(),
            &source,
            wire::DirectSvgOptions::DiagramId(&diagram_id),
            wire::admitted_operation_control(timeout_ms),
            timeout_ms,
        ))
    }

    #[napi(js_name = "executeDrawListSync")]
    pub fn execute_draw_list_sync(
        &self,
        source: JsString<'_>,
        options_json: Option<JsString<'_>>,
        timeout_ms: Option<u32>,
    ) -> napi::Result<Either<String, SvgOperationFailure>> {
        let engine = self.engine()?;
        let (source, options_json) = read_svg_input(source, options_json)?;
        Ok(execute_direct_draw_list(
            engine.as_ref(),
            &source,
            options_json.as_deref(),
            wire::admitted_operation_control(timeout_ms),
            timeout_ms,
        ))
    }

    #[napi(js_name = "executeSvgTypedSync")]
    pub fn execute_svg_typed_sync(
        &self,
        source: JsString<'_>,
        diagram_id: Option<JsString<'_>>,
        timeout_ms: Option<f64>,
        layout: Option<JsString<'_>>,
        profile: Option<JsString<'_>>,
    ) -> napi::Result<SvgResult<String>> {
        let engine = self.engine()?;
        let timeout_ms = read_typed_timeout(timeout_ms)?;
        let input = TypedSvgInput::read(source, diagram_id, timeout_ms, layout, profile)?;
        Ok(svg_result(input.render(
            engine,
            wire::admitted_operation_control(timeout_ms),
        )))
    }

    #[napi(js_name = "executeSvgTyped")]
    #[allow(clippy::too_many_arguments)]
    pub fn execute_svg_typed(
        &self,
        env: Env,
        source: JsString<'_>,
        diagram_id: Option<JsString<'_>>,
        timeout_ms: Option<f64>,
        layout: Option<JsString<'_>>,
        profile: Option<JsString<'_>>,
        signal: Option<Object<'_>>,
    ) -> napi::Result<PromiseRaw<'_, SvgResult<String>>> {
        self.engine()?;
        let timeout_ms = read_typed_timeout(timeout_ms)?;
        let input = TypedSvgInput::read(source, diagram_id, timeout_ms, layout, profile)?;
        let task = self.admit_task(
            &env,
            signal,
            timeout_ms,
            move |engine: &BindingEngine, control| Ok(svg_result(input.render(engine, control))),
        )?;
        spawn_task(&env, task)
    }

    #[napi(js_name = "executeSvgBufferTypedSync")]
    pub fn execute_svg_buffer_typed_sync(
        &self,
        source: JsString<'_>,
        diagram_id: Option<JsString<'_>>,
        timeout_ms: Option<f64>,
        layout: Option<JsString<'_>>,
        profile: Option<JsString<'_>>,
    ) -> napi::Result<SvgResult<Buffer>> {
        let engine = self.engine()?;
        let timeout_ms = read_typed_timeout(timeout_ms)?;
        let input = TypedSvgInput::read(source, diagram_id, timeout_ms, layout, profile)?;
        Ok(svg_buffer(input.render(
            engine,
            wire::admitted_operation_control(timeout_ms),
        )))
    }

    #[napi(js_name = "executeSvgBufferSync")]
    pub fn execute_svg_buffer_sync(
        &self,
        source: JsString<'_>,
        options_json: Option<JsString<'_>>,
        timeout_ms: Option<u32>,
    ) -> napi::Result<SvgResult<Buffer>> {
        let engine = self.engine()?;
        let (source, options_json) = read_svg_input(source, options_json)?;
        Ok(svg_buffer(wire::execute_svg_with_admitted_control(
            engine,
            &source,
            wire::DirectSvgOptions::Json(options_json.as_deref()),
            wire::admitted_operation_control(timeout_ms),
            timeout_ms,
        )))
    }

    #[napi(js_name = "warmupEngine")]
    pub fn warmup_engine(&self) -> napi::Result<()> {
        wire::warmup(self.engine()?).map_err(napi_binding_error)
    }

    #[napi(js_name = "prepareSource")]
    pub fn prepare_source(&self, source: JsString<'_>) -> napi::Result<NativePreparedSource> {
        let engine = self.engine()?;
        let source = read_svg_source(source)?;
        let services = self.services.as_ref().expect("open engine services");
        let prepared =
            wire::prepare_source(engine, &source, services).map_err(napi_binding_error)?;
        Ok(NativePreparedSource {
            prepared: Some(prepared),
        })
    }

    #[napi(js_name = "executeBatchSync")]
    pub fn execute_batch_sync(&self, requests: Array<'_>) -> napi::Result<BatchResult> {
        let engine = self.engine()?;
        let requests = read_batch_requests(requests)?;
        Ok(batch_result(engine, &requests, OperationControl::new()))
    }

    #[napi(js_name = "executeBatch")]
    pub fn execute_batch(
        &self,
        env: Env,
        requests: Array<'_>,
        signal: Option<Object<'_>>,
    ) -> napi::Result<PromiseRaw<'_, BatchResult>> {
        self.engine()?;
        let requests = read_batch_requests(requests)?;
        let task = self.admit_task(
            &env,
            signal,
            None,
            move |engine: &BindingEngine, control| Ok(batch_result(engine, &requests, control)),
        )?;
        spawn_task(&env, task)
    }

    #[napi]
    pub fn dispose(&mut self) {
        self.engine.take();
        self.services.take();
    }
}

type SvgResult<T> = Either<T, SvgOperationFailure>;
type BatchResult = SvgResult<Vec<SvgResult<String>>>;

fn svg_result<T>(result: Result<T, BindingError>) -> SvgResult<T> {
    match result {
        Ok(data) => Either::A(data),
        Err(error) => Either::B(SvgOperationFailure {
            error_json: wire::error_envelope(&error),
        }),
    }
}

#[cfg(feature = "draw-list")]
fn draw_list_buffer(
    engine: &BindingEngine,
    request: &str,
    control: OperationControl,
    timeout_ms: Option<u32>,
) -> napi::Result<Buffer> {
    wire::execute_draw_list_binary(engine, request, control, timeout_ms)
        .map(Buffer::from)
        .map_err(napi_binding_error)
}

fn svg_buffer(result: Result<String, BindingError>) -> SvgResult<Buffer> {
    svg_result(result.map(|svg| Buffer::from(svg.into_bytes())))
}

fn batch_result(
    engine: &BindingEngine,
    requests: &[String],
    control: OperationControl,
) -> BatchResult {
    svg_result(
        wire::execute_batch(engine, requests, control)
            .map(|items| items.into_iter().map(svg_result).collect()),
    )
}

fn read_batch_requests(requests: Array<'_>) -> napi::Result<Vec<String>> {
    wire::validate_batch_count(requests.len() as usize).map_err(napi_binding_error)?;
    let mut input_bytes = 0;
    let mut admitted = Vec::with_capacity(requests.len() as usize);
    for index in 0..requests.len() {
        let request = requests
            .get::<JsString<'_>>(index)?
            .expect("index is within the batch");
        let remaining = wire::batch_input_limit() - input_bytes;
        let request = match read_bounded_js_string(request, remaining)? {
            Ok(request) => request,
            Err(BoundedStringRejection::LimitExceeded { bytes, .. }) => {
                return Err(napi_binding_error(
                    wire::add_batch_input_bytes(&mut input_bytes, bytes).unwrap_err(),
                ));
            }
            Err(rejection) => {
                return Err(napi_binding_error(map_field_options_rejection(
                    "SVG batch request",
                    rejection,
                )));
            }
        };
        input_bytes += request.len();
        admitted.push(request);
    }
    Ok(admitted)
}

struct TypedSvgInput {
    source: String,
    diagram_id: Option<String>,
    timeout_ms: Option<u32>,
    layout: Option<LayoutBackendOption>,
    profile: Option<&'static str>,
}

impl TypedSvgInput {
    fn read(
        source: JsString<'_>,
        diagram_id: Option<JsString<'_>>,
        timeout_ms: Option<u32>,
        layout: Option<JsString<'_>>,
        profile: Option<JsString<'_>>,
    ) -> napi::Result<Self> {
        let source = read_svg_source(source)?;
        let (_, options_limit) = wire::direct_svg_field_limits();
        let diagram_id = diagram_id
            .map(|value| read_svg_text(value, "operation request diagramId", options_limit))
            .transpose()?;
        let layout = read_svg_enum(layout, "layout.backend", |value| match value {
            "dagre" => Some(LayoutBackendOption::Dagre),
            "elk" => Some(LayoutBackendOption::Elk),
            "cose-bilkent" | "cytoscape" => Some(LayoutBackendOption::Cytoscape),
            "shoal" => Some(LayoutBackendOption::Shoal),
            "grid" => Some(LayoutBackendOption::Grid),
            "layered" => Some(LayoutBackendOption::Layered),
            _ => None,
        })?;
        let profile = read_svg_profile(profile)?;
        Ok(Self {
            source,
            diagram_id,
            timeout_ms,
            layout,
            profile,
        })
    }

    fn render(
        &self,
        engine: &BindingEngine,
        control: OperationControl,
    ) -> Result<String, BindingError> {
        wire::execute_svg_typed(
            engine,
            &self.source,
            DirectSvgRequest {
                diagram_id: self.diagram_id.as_deref(),
                timeout_ms: self.timeout_ms.map(u64::from),
                layout: self.layout,
                output_profile: None,
            },
            self.profile,
            control,
        )
    }
}

fn read_svg_profile(profile: Option<JsString<'_>>) -> napi::Result<Option<&'static str>> {
    read_svg_enum(profile, "svg.profile", |value| match value {
        "parity" => Some("parity"),
        "compact" => Some("compact"),
        "auto" => Some("auto"),
        _ => None,
    })
}

fn read_svg_enum<T>(
    value: Option<JsString<'_>>,
    field: &str,
    parse: impl FnOnce(&str) -> Option<T>,
) -> napi::Result<Option<T>> {
    value
        .map(|value| {
            let value = read_svg_text(value, field, "cose-bilkent".len())?;
            parse(&value).ok_or_else(|| {
                napi_binding_error(wire::caller_options_error(format!("invalid {field}")))
            })
        })
        .transpose()
}

fn read_typed_timeout(timeout: Option<f64>) -> napi::Result<Option<u32>> {
    timeout
        .map(|value| {
            if (0.0..=f64::from(u32::MAX)).contains(&value) && value.fract() == 0.0 {
                Ok(value as u32)
            } else {
                Err(napi_binding_error(wire::caller_options_error(
                    "timeoutMs must be an integer from 0 through 4294967295".to_owned(),
                )))
            }
        })
        .transpose()
}

#[napi]
pub struct NativePreparedSource {
    prepared: Option<BoundPreparedSource>,
}

impl NativePreparedSource {
    fn render_typed(
        &self,
        diagram_id: Option<JsString<'_>>,
        timeout_ms: Option<f64>,
        profile: Option<JsString<'_>>,
    ) -> napi::Result<Result<String, BindingError>> {
        let prepared = self
            .prepared
            .as_ref()
            .ok_or_else(|| napi_binding_error(wire::disposed_error()))?;
        let timeout_ms = read_typed_timeout(timeout_ms)?;
        let (_, limit) = wire::direct_svg_field_limits();
        let id = diagram_id
            .map(|value| read_svg_text(value, "operation request diagramId", limit))
            .transpose()?;
        Ok(wire::render_prepared_svg_typed(
            prepared,
            id.as_deref(),
            read_svg_profile(profile)?,
            timeout_ms,
        ))
    }

    fn render(
        &self,
        options_json: Option<JsString<'_>>,
        timeout_ms: Option<u32>,
    ) -> napi::Result<Result<String, BindingError>> {
        let prepared = self
            .prepared
            .as_ref()
            .ok_or_else(|| napi_binding_error(wire::disposed_error()))?;
        let options_json = read_svg_options(options_json)?;
        Ok(wire::render_prepared_svg(
            prepared,
            options_json.as_deref(),
            timeout_ms,
        ))
    }
}

#[napi]
impl NativePreparedSource {
    #[napi(js_name = "renderSvgTypedSync")]
    pub fn render_svg_typed_sync(
        &self,
        diagram_id: Option<JsString<'_>>,
        timeout_ms: Option<f64>,
        profile: Option<JsString<'_>>,
    ) -> napi::Result<SvgResult<String>> {
        Ok(svg_result(
            self.render_typed(diagram_id, timeout_ms, profile)?,
        ))
    }

    #[napi(js_name = "renderSvgBufferTypedSync")]
    pub fn render_svg_buffer_typed_sync(
        &self,
        diagram_id: Option<JsString<'_>>,
        timeout_ms: Option<f64>,
        profile: Option<JsString<'_>>,
    ) -> napi::Result<SvgResult<Buffer>> {
        Ok(svg_buffer(
            self.render_typed(diagram_id, timeout_ms, profile)?,
        ))
    }

    #[napi(js_name = "renderSvgSync")]
    pub fn render_svg_sync(
        &self,
        options_json: Option<JsString<'_>>,
        timeout_ms: Option<u32>,
    ) -> napi::Result<SvgResult<String>> {
        Ok(svg_result(self.render(options_json, timeout_ms)?))
    }

    #[napi(js_name = "renderSvgBufferSync")]
    pub fn render_svg_buffer_sync(
        &self,
        options_json: Option<JsString<'_>>,
        timeout_ms: Option<u32>,
    ) -> napi::Result<SvgResult<Buffer>> {
        Ok(svg_buffer(self.render(options_json, timeout_ms)?))
    }

    #[napi(js_name = "drawListJsonSync")]
    pub fn draw_list_json_sync(
        &self,
        options_json: Option<JsString<'_>>,
        timeout_ms: Option<u32>,
    ) -> napi::Result<SvgResult<String>> {
        let prepared = self
            .prepared
            .as_ref()
            .ok_or_else(|| napi_binding_error(wire::disposed_error()))?;
        let options_json = read_svg_options(options_json)?;
        Ok(svg_result(wire::render_prepared_draw_list_json(
            prepared,
            options_json.as_deref(),
            timeout_ms,
        )))
    }

    #[cfg(feature = "draw-list")]
    #[napi(js_name = "drawListBinarySync")]
    pub fn draw_list_binary_sync(
        &self,
        options_json: Option<JsString<'_>>,
        timeout_ms: Option<u32>,
    ) -> napi::Result<Buffer> {
        let prepared = self
            .prepared
            .as_ref()
            .ok_or_else(|| napi_binding_error(wire::disposed_error()))?;
        let options_json = read_svg_options(options_json)?;
        wire::render_prepared_draw_list_binary(prepared, options_json.as_deref(), timeout_ms)
            .map(Buffer::from)
            .map_err(napi_binding_error)
    }

    #[napi]
    pub fn dispose(&mut self) {
        self.prepared.take();
    }
}

type AbortListenerFn<'env> = Function<'env, (), ()>;
type AddEventListenerFn<'env> =
    Function<'env, FnArgs<(&'static str, AbortListenerFn<'env>, Object<'env>)>, Unknown<'env>>;
type RemoveEventListenerFn<'env> =
    Function<'env, FnArgs<(&'static str, AbortListenerFn<'env>)>, Unknown<'env>>;
type BindRemoveEventListenerFn<'env> = Function<
    'env,
    FnArgs<(Object<'env>, &'static str, AbortListenerFn<'env>)>,
    Function<'env, (), Unknown<'static>>,
>;

struct InspectedAbortSignal<'env> {
    aborted: bool,
    add_event_listener: AddEventListenerFn<'env>,
    remove_event_listener: RemoveEventListenerFn<'env>,
}

struct AbortListenerCleanup {
    detach: FunctionRef<(), Unknown<'static>>,
}

impl AbortListenerCleanup {
    fn detach(self, env: &Env) {
        if let Ok(detach_fn) = self.detach.borrow_back(env) {
            let _ = detach_fn.call(());
        }
        // `self.detach` drops on the owning JS thread and deletes its `napi_ref`.
    }
}

type AbortCleanupSlot = Arc<Mutex<Option<AbortListenerCleanup>>>;

fn detach_abort_cleanup(env: &Env, slot: Option<&AbortCleanupSlot>) {
    let Some(slot) = slot else {
        return;
    };
    let cleanup = slot
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take();
    if let Some(cleanup) = cleanup {
        cleanup.detach(env);
    }
}

fn inspect_abort_signal<'env>(signal: &Object<'env>) -> napi::Result<InspectedAbortSignal<'env>> {
    let add_event_listener = get_abort_signal_property(signal, "addEventListener")?;
    let remove_event_listener = get_abort_signal_property(signal, "removeEventListener")?;
    let aborted = get_abort_signal_property(signal, "aborted")?;
    Ok(InspectedAbortSignal {
        aborted,
        add_event_listener,
        remove_event_listener,
    })
}

fn get_abort_signal_property<T>(signal: &Object<'_>, name: &str) -> napi::Result<T>
where
    T: FromNapiValue + ValidateNapiValue,
{
    signal.get_named_property::<T>(name).map_err(|error| {
        if error.status == Status::PendingException {
            error
        } else {
            napi::Error::new(
                Status::InvalidArg,
                format!("Value is not an AbortSignal (invalid `{name}` property)"),
            )
        }
    })
}

fn attach_abort_signal(
    env: &Env,
    signal: Object<'_>,
    control: &OperationControl,
) -> napi::Result<Option<AbortCleanupSlot>> {
    let inspected = inspect_abort_signal(&signal)?;
    if inspected.aborted {
        control.cancel();
        return Ok(None);
    }

    let cancellation = control.clone();
    let listener: AbortListenerFn<'_> =
        env.create_function_from_closure("mermanAbort", move |_ctx| {
            cancellation.cancel();
            Ok(())
        })?;
    let bind: BindRemoveEventListenerFn<'_> = inspected
        .remove_event_listener
        .get_named_property("bind")
        .map_err(|error| {
            if error.status == Status::PendingException {
                error
            } else {
                napi::Error::new(
                    Status::InvalidArg,
                    "Value is not an AbortSignal (invalid `removeEventListener.bind` property)",
                )
            }
        })?;
    let detach_fn = bind.apply(
        inspected.remove_event_listener,
        (signal, "abort", listener).into(),
    )?;
    if detach_fn.to_unknown().get_type()? != ValueType::Function {
        return Err(napi::Error::new(
            Status::InvalidArg,
            "Value is not an AbortSignal (`removeEventListener.bind` did not return a function)",
        ));
    }
    let cleanup = AbortListenerCleanup {
        detach: detach_fn.create_ref()?,
    };

    let mut options = Object::new(env)?;
    // Define own properties directly so polluted `Object.prototype` accessors or defaults
    // (`once`, `capture`, `passive`, `signal`) cannot hijack or suppress listener registration.
    options.define_properties(&[
        Property::new()
            .with_utf8_name("once")?
            .with_napi_value(env, true)?,
        Property::new()
            .with_utf8_name("capture")?
            .with_napi_value(env, false)?,
        Property::new()
            .with_utf8_name("passive")?
            .with_napi_value(env, false)?,
        Property::new()
            .with_utf8_name("signal")?
            .with_napi_value(env, ())?,
    ])?;
    inspected
        .add_event_listener
        .apply(signal, ("abort", listener, options).into())?;

    // Close the listener-registration race for custom or re-entrant signals that flip `aborted`
    // while attaching the listener without invoking it.
    match get_abort_signal_property::<bool>(&signal, "aborted") {
        Ok(true) => {
            control.cancel();
            cleanup.detach(env);
            Ok(None)
        }
        Ok(false) => Ok(Some(Arc::new(Mutex::new(Some(cleanup))))),
        Err(error) => {
            // Calling JS via `cleanup.detach` while a JS exception is pending fails or clears the
            // original exception; skip detach on `PendingException` while `cleanup`'s `FunctionRef`
            // still drops safely on the owning JS thread.
            if error.status != Status::PendingException {
                cleanup.detach(env);
            }
            Err(error)
        }
    }
}

fn spawn_task<'env, F, T>(env: &Env, task: ExecuteTask<F>) -> napi::Result<PromiseRaw<'env, T>>
where
    F: Fn(&BindingEngine, OperationControl) -> napi::Result<T> + Send + 'static,
    T: ToNapiValue + TypeName + Send + 'static,
{
    let abort_cleanup = task.abort_cleanup.clone();
    match env.spawn(task) {
        Ok(work) => Ok(work.promise_object()),
        Err(error) => {
            detach_abort_cleanup(env, abort_cleanup.as_ref());
            Err(error)
        }
    }
}

struct ExecuteTask<F> {
    control: OperationControl,
    engine: Arc<BindingEngine>,
    execute: F,
    abort_cleanup: Option<AbortCleanupSlot>,
}

impl<F, T> Task for ExecuteTask<F>
where
    F: Fn(&BindingEngine, OperationControl) -> napi::Result<T> + Send + 'static,
    T: ToNapiValue + TypeName + Send + 'static,
{
    type Output = T;
    type JsValue = T;

    fn compute(&mut self) -> napi::Result<Self::Output> {
        (self.execute)(self.engine.as_ref(), self.control.clone())
    }

    fn resolve(&mut self, env: Env, output: Self::Output) -> napi::Result<Self::JsValue> {
        detach_abort_cleanup(&env, self.abort_cleanup.as_ref());
        Ok(output)
    }

    fn reject(&mut self, env: Env, err: napi::Error) -> napi::Result<Self::JsValue> {
        detach_abort_cleanup(&env, self.abort_cleanup.as_ref());
        Err(err)
    }

    fn finally(self, env: Env) -> napi::Result<()> {
        detach_abort_cleanup(&env, self.abort_cleanup.as_ref());
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BoundedStringRejection {
    LimitExceeded { bytes: usize, limit: usize },
    IsolatedSurrogate,
}

fn check_utf16_byte_budget<E>(
    utf16_units: usize,
    limit: usize,
    utf8_len: impl FnOnce() -> Result<usize, E>,
) -> Result<Result<(), BoundedStringRejection>, E> {
    // UTF-8 uses between one and three bytes per UTF-16 unit in aggregate, including
    // replacement scalars. Query the exact size only when the bounds straddle the cap.
    if utf16_units > limit / 3 {
        let bytes = if utf16_units > limit {
            // This lower bound is enough to trigger the limit error without scanning UTF-8 length.
            utf16_units
        } else {
            utf8_len()?
        };
        if bytes > limit {
            return Ok(Err(BoundedStringRejection::LimitExceeded { bytes, limit }));
        }
    }
    Ok(Ok(()))
}

fn read_bounded_js_string(
    value: JsString<'_>,
    limit: usize,
) -> napi::Result<Result<String, BoundedStringRejection>> {
    let units = value.utf16_len()?;
    if let Err(rejection) = check_utf16_byte_budget(units, limit, || value.utf8_len())? {
        return Ok(Err(rejection));
    }
    // UTF-8 conversion in N-API can replace lone UTF-16 surrogates. Decode those units strictly,
    // including for callers invoking the private addon without going through the facade.
    match value.into_utf16()?.as_str() {
        Ok(text) => Ok(Ok(text)),
        Err(_) => Ok(Err(BoundedStringRejection::IsolatedSurrogate)),
    }
}

fn map_field_options_rejection(field: &str, rejection: BoundedStringRejection) -> BindingError {
    match rejection {
        BoundedStringRejection::LimitExceeded { bytes, limit } => {
            wire::caller_options_error(match wire::ensure_field_bytes(bytes, field, limit) {
                Err(message) => message,
                Ok(()) => format!("{field} exceeds the {limit}-byte field limit"),
            })
        }
        BoundedStringRejection::IsolatedSurrogate => {
            wire::caller_options_error(format!("{field} contains an isolated UTF-16 surrogate"))
        }
    }
}

fn map_request_document_rejection(rejection: BoundedStringRejection) -> BindingError {
    match rejection {
        BoundedStringRejection::LimitExceeded { bytes, limit } => wire::caller_options_error(
            match wire::validate_document_bytes(bytes, "operation request", limit) {
                Err(message) => message,
                Ok(()) => format!("operation request exceeds the {limit}-byte wire limit"),
            },
        ),
        BoundedStringRejection::IsolatedSurrogate => wire::caller_options_error(
            "operation request contains an isolated UTF-16 surrogate".to_owned(),
        ),
    }
}

fn map_metadata_id_rejection(rejection: BoundedStringRejection) -> BindingError {
    match rejection {
        BoundedStringRejection::LimitExceeded { bytes, limit } => wire::caller_argument_error(
            match wire::ensure_field_bytes(bytes, "metadata id", limit) {
                Err(message) => message,
                Ok(()) => format!("metadata id exceeds the {limit}-byte field limit"),
            },
        ),
        BoundedStringRejection::IsolatedSurrogate => wire::caller_argument_error(
            "metadata id contains an isolated UTF-16 surrogate".to_owned(),
        ),
    }
}

fn map_icon_packs_rejection(rejection: BoundedStringRejection) -> BindingError {
    match rejection {
        BoundedStringRejection::LimitExceeded { .. } => wire::icon_packs_envelope_limit_error(),
        BoundedStringRejection::IsolatedSurrogate => BindingError::invalid_argument(
            "icon pack JSON envelope contains an isolated UTF-16 surrogate",
        ),
    }
}

fn read_binding_options_json(value: JsString<'_>) -> napi::Result<String> {
    let limit = wire::binding_options_max_bytes();
    read_bounded_js_string(value, limit)?
        .map_err(|rejection| map_field_options_rejection("binding options", rejection))
        .map_err(napi_binding_error)
}

fn read_icon_packs_json(value: JsString<'_>) -> napi::Result<String> {
    let limit = wire::icon_packs_envelope_max_bytes();
    read_bounded_js_string(value, limit)?
        .map_err(map_icon_packs_rejection)
        .map_err(napi_binding_error)
}

fn read_async_request_json(
    value: JsString<'_>,
    signal: Option<&Object<'_>>,
) -> napi::Result<Result<String, BindingError>> {
    let request = read_request_json(value)?;
    if request.is_err()
        && let Some(signal) = signal
    {
        inspect_abort_signal(signal)?;
    }
    Ok(request)
}

fn read_request_json(value: JsString<'_>) -> napi::Result<Result<String, BindingError>> {
    let limit = wire::operation_request_max_bytes();
    Ok(read_bounded_js_string(value, limit)?.map_err(map_request_document_rejection))
}

fn read_metadata_id(value: JsString<'_>) -> napi::Result<String> {
    let limit = wire::metadata_id_max_bytes();
    read_bounded_js_string(value, limit)?
        .map_err(map_metadata_id_rejection)
        .map_err(napi_binding_error)
}

fn read_svg_input(
    source: JsString<'_>,
    options_json: Option<JsString<'_>>,
) -> napi::Result<(String, Option<String>)> {
    Ok((read_svg_source(source)?, read_svg_options(options_json)?))
}

fn read_svg_source(source: JsString<'_>) -> napi::Result<String> {
    read_svg_text(
        source,
        "operation request source",
        wire::direct_svg_field_limits().0,
    )
}

fn read_svg_options(options_json: Option<JsString<'_>>) -> napi::Result<Option<String>> {
    let (_, options_limit) = wire::direct_svg_field_limits();
    options_json
        .map(|value| read_svg_text(value, "operation request options_json", options_limit))
        .transpose()
}

fn read_svg_id_input(
    source: JsString<'_>,
    diagram_id: JsString<'_>,
) -> napi::Result<(String, String)> {
    let (source_limit, options_limit) = wire::direct_svg_field_limits();
    let source = read_svg_text(source, "operation request source", source_limit)?;
    let diagram_id = read_svg_text(diagram_id, "operation request diagram_id", options_limit)?;
    Ok((source, diagram_id))
}

fn read_svg_text(value: JsString<'_>, field: &str, limit: usize) -> napi::Result<String> {
    read_bounded_js_string(value, limit)?
        .map_err(|rejection| map_field_options_rejection(field, rejection))
        .map_err(napi_binding_error)
}

fn napi_binding_error(error: BindingError) -> napi::Error {
    napi::Error::from_reason(wire::error_envelope(&error))
}

fn execute_direct_svg(
    engine: &BindingEngine,
    source: &str,
    options: wire::DirectSvgOptions<'_>,
    control: OperationControl,
    admitted_timeout_ms: Option<u32>,
) -> Either<String, SvgOperationFailure> {
    match wire::execute_svg_with_admitted_control(
        engine,
        source,
        options,
        control,
        admitted_timeout_ms,
    ) {
        Ok(svg) => Either::A(svg),
        Err(error) => Either::B(SvgOperationFailure {
            error_json: wire::error_envelope(&error),
        }),
    }
}

fn execute_direct_draw_list(
    engine: &BindingEngine,
    source: &str,
    options_json: Option<&str>,
    control: OperationControl,
    admitted_timeout_ms: Option<u32>,
) -> Either<String, SvgOperationFailure> {
    match wire::execute_draw_list_with_admitted_control(
        engine,
        source,
        options_json,
        control,
        admitted_timeout_ms,
    ) {
        Ok(json) => Either::A(json),
        Err(error) => Either::B(SvgOperationFailure {
            error_json: wire::error_envelope(&error),
        }),
    }
}

#[napi(js_name = "transportIdentityJson")]
#[allow(dead_code)] // The N-API registration consumes this private-module export at load time.
pub fn transport_identity_json() -> napi::Result<String> {
    wire::transport_identity_wire(wire::NodeTransportKind::Napi).map_err(napi_binding_error)
}

#[cfg(test)]
mod tests {
    use super::{
        BindingEngine, BoundedStringRejection, NativeEngine, check_utf16_byte_budget,
        map_field_options_rejection, map_icon_packs_rejection, map_metadata_id_rejection,
        map_request_document_rejection,
        wire::{
            self, binding_options_max_bytes, execute_wire_with_admitted_control,
            icon_packs_envelope_max_bytes, metadata_id_max_bytes, operation_request_max_bytes,
        },
    };
    use merman_bindings_core::BindingStatus;
    #[cfg(feature = "all-diagrams")]
    use napi::Task;
    use std::sync::Arc;

    #[cfg(all(
        feature = "all-diagrams",
        feature = "native-compact",
        feature = "layout-shoal"
    ))]
    #[test]
    fn typed_svg_matches_v4_and_buffers_preserve_utf8_bytes() {
        use super::{Either, LayoutBackendOption, OperationControl, TypedSvgInput};
        let engine = wire::create_engine("{}").unwrap();
        let source = "---\nconfig:\n  theme: default\n  look: classic\n  htmlLabels: false\n  flowchart:\n    htmlLabels: false\n    curve: linear\n---\nflowchart LR\nA[你好] --> B";
        let render = |profile| {
            let input = TypedSvgInput {
                source: source.to_owned(),
                diagram_id: Some("preview".into()),
                timeout_ms: None,
                layout: Some(LayoutBackendOption::Shoal),
                profile: Some(profile),
            };
            let svg = input.render(&engine, OperationControl::new()).unwrap();
            let v4 = serde_json::json!({
                "version": 4, "svg": { "diagram_id": "preview", "profile": profile },
                "layout": { "backend": "shoal" }
            })
            .to_string();
            let legacy = wire::execute_svg_with_admitted_control(
                &engine,
                source,
                wire::DirectSvgOptions::Json(Some(&v4)),
                OperationControl::new(),
                None,
            )
            .unwrap();
            assert_eq!(svg, legacy);
            let Either::A(buffer) =
                super::svg_buffer(input.render(&engine, OperationControl::new()))
            else {
                panic!("expected an SVG buffer");
            };
            assert_eq!(buffer.as_ref(), svg.as_bytes());
            svg
        };
        let parity = render("parity");
        let compact = render("compact");
        let auto = render("auto");
        assert_eq!(auto, compact);
        assert!(compact.contains("你好"));
        assert!(compact.len() < parity.len());
    }

    #[cfg(all(feature = "all-diagrams", feature = "native-compact"))]
    #[test]
    fn typed_compact_rejects_unsupported_gradients_without_falling_back() {
        use super::{DirectSvgRequest, OperationControl};
        use merman_bindings_core::SvgOutputProfileOption;
        let engine = wire::create_engine("{}").unwrap();
        let source = "---\nconfig:\n  sankey:\n    linkColor: gradient\n---\nsankey\nA,B,1";
        assert!(
            wire::execute_svg_typed(
                &engine,
                source,
                DirectSvgRequest::default(),
                None,
                OperationControl::new()
            )
            .is_ok()
        );
        let error = wire::execute_svg_typed(
            &engine,
            source,
            DirectSvgRequest {
                output_profile: Some(SvgOutputProfileOption::Compact),
                ..Default::default()
            },
            None,
            OperationControl::new(),
        )
        .unwrap_err();
        assert_eq!(error.status(), BindingStatus::UnsupportedOperation);
        assert_eq!(
            error.diagnostic_details().unwrap().code,
            "merman.render.unsupported_svg_output_profile"
        );
    }

    #[cfg(all(feature = "draw-list", feature = "all-diagrams"))]
    #[test]
    fn binary_task_rejects_with_the_wire_cancellation_after_dispose() {
        let mut engine = NativeEngine::from_wire_options("", None).unwrap();
        let frame = r#"{"operation_id":"draw-list-json","source":"bad","include_metadata":false}"#;
        let mut task = engine
            .admit_task_without_signal(None, |engine: &BindingEngine, control| {
                super::draw_list_buffer(engine, frame, control, None)
            })
            .unwrap();
        task.control.cancel();
        engine.dispose();
        let expected =
            execute_wire_with_admitted_control(&task.engine, frame, task.control.clone(), None);
        let Err(error) = task.compute() else {
            panic!("cancelled task returned bytes")
        };
        assert_eq!(error.reason, expected);
    }

    #[test]
    fn async_tasks_share_the_retained_engine_until_their_final_release() {
        let mut engine = NativeEngine::from_wire_options("", None).expect("construct NativeEngine");
        let retained = Arc::downgrade(engine.engine().unwrap());
        assert_eq!(retained.strong_count(), 1);
        let request =
            r#"{"operation_id":"semantic-json","source":"flowchart TD\nA --> B","uri":null}"#;
        let execute = |engine: &BindingEngine, control| {
            execute_wire_with_admitted_control(engine, request, control, None)
        };
        let admit = || engine.admit_task_without_signal(None, execute);
        let first = admit().unwrap();
        let second = admit().unwrap();
        assert_eq!(retained.strong_count(), 3);
        assert!(Arc::ptr_eq(&first.engine, engine.engine().unwrap()));
        assert!(Arc::ptr_eq(&second.engine, &first.engine));

        engine.dispose();
        assert!(engine.admit_task_without_signal(None, execute).is_err());
        assert_eq!(retained.strong_count(), 2);
        drop(first);
        assert_eq!(retained.strong_count(), 1);
        drop(second);
        assert!(retained.upgrade().is_none());
    }

    #[cfg(feature = "all-diagrams")]
    #[test]
    fn accepted_tasks_compute_after_dispose_with_independent_controls() {
        let mut engine = NativeEngine::from_wire_options("", None).expect("construct NativeEngine");
        let request =
            r#"{"operation_id":"semantic-json","source":"flowchart TD\nA --> B","uri":null}"#;
        let admit = || {
            engine.admit_task_without_signal(None, |engine: &BindingEngine, control| {
                Ok(execute_wire_with_admitted_control(
                    engine, request, control, None,
                ))
            })
        };
        let mut cancelled = admit().unwrap();
        let mut accepted = admit().unwrap();
        assert!(Arc::ptr_eq(&cancelled.engine, &accepted.engine));
        cancelled.control.cancel();
        engine.dispose();

        let payload: serde_json::Value =
            serde_json::from_str(&cancelled.compute().unwrap()).unwrap();
        assert_eq!(payload["error"]["code_name"], "MERMAN_CANCELLED");
        assert_eq!(
            payload["error"]["details"]["cancellation"]["reason"],
            "requested",
        );
        let payload: serde_json::Value =
            serde_json::from_str(&accepted.compute().unwrap()).unwrap();
        assert_eq!(payload["ok"], true, "{payload}");
    }

    #[test]
    fn dispose_is_idempotent_and_removes_the_engine() {
        let mut engine = NativeEngine::from_wire_options("", None).expect("construct NativeEngine");
        engine.dispose();
        engine.dispose();
        assert!(engine.engine.is_none());
        let error = engine.engine().err().expect("disposed engine must fail");
        let payload: serde_json::Value =
            serde_json::from_str(&error.reason).expect("disposed error envelope");
        assert_eq!(payload["error"]["code_name"], "MERMAN_INVALID_ARGUMENT");
        assert_eq!(
            payload["error"]["message"],
            "Node transport engine has been disposed"
        );
    }

    #[test]
    fn utf16_byte_budget_short_circuits_below_third_and_above_limit() {
        let limit = 128;

        // Units <= limit / 3 cannot exceed `limit` even at 3 UTF-8 bytes per unit.
        assert_eq!(
            check_utf16_byte_budget::<()>(limit / 3, limit, || {
                panic!("utf8_len must not be queried below limit / 3")
            }),
            Ok(Ok(()))
        );

        // Units > limit always exceed `limit` even for ASCII, avoiding UTF-8 length scans.
        assert_eq!(
            check_utf16_byte_budget::<()>(limit + 1, limit, || {
                panic!("utf8_len must not be queried above limit")
            }),
            Ok(Err(BoundedStringRejection::LimitExceeded {
                bytes: limit + 1,
                limit,
            }))
        );

        // Units in (limit / 3, limit] consult exact UTF-8 byte length.
        assert_eq!(
            check_utf16_byte_budget::<()>(limit / 3 + 1, limit, || Ok(limit)),
            Ok(Ok(()))
        );
        assert_eq!(
            check_utf16_byte_budget::<()>(limit / 3 + 1, limit, || Ok(limit + 1)),
            Ok(Err(BoundedStringRejection::LimitExceeded {
                bytes: limit + 1,
                limit,
            }))
        );

        // Huge untrusted string lengths (e.g., 512 MiB) reject in O(1) without scanning.
        let huge_units = 512 * 1024 * 1024;
        for cap in [
            binding_options_max_bytes(),
            operation_request_max_bytes(),
            metadata_id_max_bytes(),
            icon_packs_envelope_max_bytes(),
        ] {
            assert_eq!(
                check_utf16_byte_budget::<()>(huge_units, cap, || {
                    panic!("utf8_len must not be queried for huge input")
                }),
                Ok(Err(BoundedStringRejection::LimitExceeded {
                    bytes: huge_units,
                    limit: cap,
                }))
            );
        }
    }

    #[test]
    fn bounded_js_string_rejections_preserve_wire_error_contracts() {
        let options_limit = binding_options_max_bytes();
        let options_over = map_field_options_rejection(
            "binding options",
            BoundedStringRejection::LimitExceeded {
                bytes: options_limit + 1,
                limit: options_limit,
            },
        );
        assert_eq!(options_over.status(), BindingStatus::OptionsJsonError);
        assert_eq!(
            options_over.message(),
            format!(
                "invalid Node transport JSON: binding options exceeds the {options_limit}-byte field limit"
            ),
        );
        let options_surrogate = map_field_options_rejection(
            "binding options",
            BoundedStringRejection::IsolatedSurrogate,
        );
        assert_eq!(options_surrogate.status(), BindingStatus::OptionsJsonError);
        assert!(
            options_surrogate
                .message()
                .contains("isolated UTF-16 surrogate")
        );

        let request_limit = operation_request_max_bytes();
        let request_over = map_request_document_rejection(BoundedStringRejection::LimitExceeded {
            bytes: request_limit + 1,
            limit: request_limit,
        });
        assert_eq!(request_over.status(), BindingStatus::OptionsJsonError);
        assert_eq!(
            request_over.message(),
            format!(
                "invalid Node transport JSON: operation request exceeds the {request_limit}-byte wire limit"
            ),
        );
        let request_envelope: serde_json::Value =
            serde_json::from_str(&wire::error_envelope(&request_over)).expect("wire envelope");
        assert_eq!(request_envelope["ok"], false);
        assert_eq!(
            request_envelope["error"]["code_name"],
            "MERMAN_OPTIONS_JSON_ERROR"
        );
        let request_surrogate =
            map_request_document_rejection(BoundedStringRejection::IsolatedSurrogate);
        assert_eq!(request_surrogate.status(), BindingStatus::OptionsJsonError);
        assert!(
            request_surrogate
                .message()
                .contains("isolated UTF-16 surrogate")
        );

        let metadata_limit = metadata_id_max_bytes();
        let metadata_over = map_metadata_id_rejection(BoundedStringRejection::LimitExceeded {
            bytes: metadata_limit + 1,
            limit: metadata_limit,
        });
        assert_eq!(metadata_over.status(), BindingStatus::InvalidArgument);
        assert_eq!(
            metadata_over.message(),
            format!(
                "invalid Node transport field: metadata id exceeds the {metadata_limit}-byte field limit"
            ),
        );
        let metadata_surrogate =
            map_metadata_id_rejection(BoundedStringRejection::IsolatedSurrogate);
        assert_eq!(metadata_surrogate.status(), BindingStatus::InvalidArgument);
        assert!(
            metadata_surrogate
                .message()
                .contains("isolated UTF-16 surrogate")
        );

        let icon_packs_limit = icon_packs_envelope_max_bytes();
        assert_eq!(icon_packs_limit, 201_333_282);
        let icon_packs_over = map_icon_packs_rejection(BoundedStringRejection::LimitExceeded {
            bytes: icon_packs_limit + 1,
            limit: icon_packs_limit,
        });
        assert_eq!(icon_packs_over.status(), BindingStatus::InvalidArgument);
        assert_eq!(
            icon_packs_over.message(),
            "icon pack JSON envelope exceeds the capacity derived from fixed registry limits",
        );
        let icon_packs_surrogate =
            map_icon_packs_rejection(BoundedStringRejection::IsolatedSurrogate);
        assert_eq!(
            icon_packs_surrogate.status(),
            BindingStatus::InvalidArgument
        );
        assert!(
            icon_packs_surrogate
                .message()
                .contains("isolated UTF-16 surrogate")
        );
    }
}
