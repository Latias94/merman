#![cfg(any(target_os = "android", test))]
#![deny(unsafe_op_in_unsafe_fn)]

//! Android's direct bindings-core transport.
//!
//! JNI is intentionally not layered over the C ABI. `JNI_OnLoad` registers this module's small,
//! typed method set, and every diagram operation goes through `BindingEngine::execute` with the
//! generated operation vocabulary.

mod artifact_contract;
mod error;
mod operation_control;

use artifact_contract::android_artifact_contract;
use error::binding_error_text;
#[cfg(feature = "svg")]
use jni::objects::Global;
use jni::{
    Env, JavaVM, NativeMethod,
    errors::{Error as JniError, Result as JniResult},
    objects::{JClass, JObject, JObjectArray, JString, JValue, Weak},
    strings::{JNIStr, JNIString},
    sys::{JNI_ERR, JNI_FALSE, JNI_TRUE, JNI_VERSION_1_6, jboolean, jint, jlong},
};
use merman_bindings_core::transport_boundary::catch_transport_unwind;
use merman_bindings_core::transport_handles::HandleRegistry;
use merman_bindings_core::{
    BindingEngineAdmission, BindingEngineServices, BindingEngineSlot, BindingError,
    BindingOperationRequest, BindingOperationResult, BindingStatus, OperationControl,
};
#[cfg(feature = "svg")]
use merman_bindings_core::{
    BindingIconRegistry, IconRegistryResourceLimitId, build_icon_registry,
    icon_pack_with_optional_name, preflight_icon_pack_json_bytes,
    preflight_icon_pack_registration_name_bytes,
};
use operation_control::JniOperationControlRegistry;
#[cfg(feature = "svg")]
use std::cell::Cell;
use std::{
    ffi::c_void,
    sync::{Arc, Mutex, MutexGuard},
};

const ANDROID_TRANSPORT_API_VERSION: u32 = 2;

struct JniClasses {
    exception: Weak<JClass<'static>>,
    strings: Weak<JClass<'static>>,
    operation_result: Weak<JClass<'static>>,
    #[cfg(feature = "svg")]
    text_measure_request: Weak<JClass<'static>>,
    #[cfg(feature = "svg")]
    boxed_double: Global<JClass<'static>>,
}

static JNI_CLASSES: Mutex<Option<Arc<JniClasses>>> = Mutex::new(None);
static ENGINE_REGISTRY: Mutex<HandleRegistry<Arc<BindingEngineSlot>>> =
    Mutex::new(HandleRegistry::new(i64::MAX as u64));
static OPERATION_CONTROL_REGISTRY: Mutex<JniOperationControlRegistry> =
    Mutex::new(JniOperationControlRegistry::new());

#[cfg(feature = "svg")]
struct JniHostTextMeasurer {
    vm: JavaVM,
    callback: Weak<JObject<'static>>,
    admission: Arc<BindingEngineAdmission>,
}

#[cfg(feature = "svg")]
impl JniHostTextMeasurer {
    const DEFAULT_FONT_STYLE: &'static str = "normal";
    const DEFAULT_FONT_WEIGHT: &'static str = "normal";

    fn new(
        vm: JavaVM,
        callback: Weak<JObject<'static>>,
        admission: Arc<BindingEngineAdmission>,
    ) -> Self {
        Self {
            vm,
            callback,
            admission,
        }
    }

    fn call_host(
        &self,
        request: merman_bindings_core::HostTextMeasurementRequest<'_>,
    ) -> merman_bindings_core::HostMeasurementResult {
        let _callback = self.admission.enter_callback().map_err(|error| {
            merman_bindings_core::HostTextMeasurementError::new(error.to_string())
        })?;
        let callback_failed = Cell::new(false);
        let result = self
            .vm
            .attach_current_thread(
                |env| -> JniResult<Option<merman_bindings_core::HostTextMeasurementRecord>> {
                    let callback = self.callback.upgrade_local(env)?.ok_or(JniError::ObjectFreed)?;
                    let request_object = new_text_measure_request(env, request)?;
                    let result = env
                        .call_method(
                            &callback,
                            jni::jni_str!("measure"),
                            jni::jni_sig!(
                                (request: io.merman.MermanTextMeasureRequest) -> io.merman.MermanTextMeasureResult
                            ),
                            &[JValue::Object(&request_object)],
                        )
                        .and_then(|value| value.l());
                    let Some(result) =
                        recover_host_callback_result(env, result, &callback_failed)?
                    else {
                        return Ok(None);
                    };
                    if result.is_null() {
                        return Ok(None);
                    }

                    let result: JObject<'_> = result;
                    let result_kind = read_callback_field_i32(
                        env,
                        &result,
                        "resultKind",
                        &callback_failed,
                    )?;
                    let Some(result_kind) = result_kind else {
                        return Ok(None);
                    };
                    let width = read_callback_field_f64(env, &result, "width", &callback_failed)?;
                    let Some(width) = width else {
                        return Ok(None);
                    };
                    let height =
                        read_callback_field_f64(env, &result, "height", &callback_failed)?;
                    let Some(height) = height else {
                        return Ok(None);
                    };
                    let length =
                        read_callback_field_f64(env, &result, "length", &callback_failed)?;
                    let Some(length) = length else {
                        return Ok(None);
                    };
                    let line_count =
                        read_callback_field_i64(env, &result, "lineCount", &callback_failed)?;
                    let Some(line_count) = line_count else {
                        return Ok(None);
                    };
                    let bbox_left =
                        read_callback_field_f64(env, &result, "bboxLeft", &callback_failed)?;
                    let Some(bbox_left) = bbox_left else {
                        return Ok(None);
                    };
                    let bbox_right =
                        read_callback_field_f64(env, &result, "bboxRight", &callback_failed)?;
                    let Some(bbox_right) = bbox_right else {
                        return Ok(None);
                    };
                    let raw_width =
                        read_callback_field_f64(env, &result, "rawWidth", &callback_failed)?;
                    let Some(raw_width) = raw_width else {
                        return Ok(None);
                    };
                    let has_raw_width = read_callback_field_bool(
                        env,
                        &result,
                        "hasRawWidth",
                        &callback_failed,
                    )?;
                    let Some(has_raw_width) = has_raw_width else {
                        return Ok(None);
                    };

                    Ok(Some(merman_bindings_core::HostTextMeasurementRecord::from_fields(
                        merman_bindings_core::HostTextMeasurementResultKind::from_external_code(result_kind),
                        width,
                        height,
                        i128::from(line_count),
                        length,
                        (Some(bbox_left), Some(bbox_right)),
                        has_raw_width.then_some(raw_width),
                    )))
                },
            )
            .map_err(|error| {
                merman_bindings_core::HostTextMeasurementError::new(format!(
                    "JNI host text measurer failed: {error}"
                ))
            })?;
        if callback_failed.get() {
            return Err(merman_bindings_core::HostTextMeasurementError::new(
                "JNI host text measurer callback failed or returned invalid metrics",
            ));
        }
        result
            .map(|record| merman_bindings_core::decode_host_text_measurement(request, record))
            .transpose()
    }
}

#[cfg(feature = "svg")]
impl merman_bindings_core::HostTextMeasurer for JniHostTextMeasurer {
    fn measure(
        &self,
        request: merman_bindings_core::HostTextMeasurementRequest<'_>,
    ) -> merman_bindings_core::HostMeasurementResult {
        self.call_host(request)
    }
}

#[cfg(feature = "svg")]
fn recover_host_callback_result<T>(
    env: &mut Env<'_>,
    result: JniResult<T>,
    callback_failed: &Cell<bool>,
) -> JniResult<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if is_pending_host_exception(env, &error) => {
            callback_failed.set(true);
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

#[cfg(feature = "svg")]
fn is_pending_host_exception(env: &mut Env<'_>, error: &JniError) -> bool {
    let is_java_exception = matches!(error, JniError::JavaException);
    if env.exception_check() {
        env.exception_clear();
        return true;
    }
    is_java_exception
}

#[cfg(feature = "svg")]
fn read_callback_field_i32(
    env: &mut Env<'_>,
    object: &JObject<'_>,
    field: &str,
    callback_failed: &Cell<bool>,
) -> JniResult<Option<jint>> {
    let value = env
        .get_field(object, JNIString::new(field), jni::jni_sig!(jint))
        .and_then(|value| value.i());
    recover_host_callback_result(env, value, callback_failed)
}

#[cfg(feature = "svg")]
fn read_callback_field_i64(
    env: &mut Env<'_>,
    object: &JObject<'_>,
    field: &str,
    callback_failed: &Cell<bool>,
) -> JniResult<Option<jlong>> {
    let value = env
        .get_field(object, JNIString::new(field), jni::jni_sig!(jlong))
        .and_then(|value| value.j());
    recover_host_callback_result(env, value, callback_failed)
}

#[cfg(feature = "svg")]
fn read_callback_field_f64(
    env: &mut Env<'_>,
    object: &JObject<'_>,
    field: &str,
    callback_failed: &Cell<bool>,
) -> JniResult<Option<f64>> {
    let value = env
        .get_field(object, JNIString::new(field), jni::jni_sig!(f64))
        .and_then(|value| value.d());
    recover_host_callback_result(env, value, callback_failed)
}

#[cfg(feature = "svg")]
fn read_callback_field_bool(
    env: &mut Env<'_>,
    object: &JObject<'_>,
    field: &str,
    callback_failed: &Cell<bool>,
) -> JniResult<Option<bool>> {
    let value = env
        .get_field(object, JNIString::new(field), jni::jni_sig!("Z"))
        .and_then(|value| value.z());
    recover_host_callback_result(env, value, callback_failed)
}

/// Registers Merman's native method table when the JVM loads this library.
///
/// # Safety
///
/// `vm` must be a valid, live `JavaVM` pointer supplied by the JVM for this load event.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn JNI_OnLoad(
    vm: *mut jni::sys::JavaVM,
    _reserved: *mut c_void,
) -> jint {
    if vm.is_null() {
        return JNI_ERR;
    }
    let outcome = catch_transport_unwind(|| {
        let vm = unsafe { JavaVM::from_raw(vm) };
        vm.with_top_local_frame(register_native_methods)
    });
    match outcome {
        Some(Ok(())) => JNI_VERSION_1_6,
        Some(Err(_)) | None => JNI_ERR,
    }
}

/// Releases the cached JNI class references when the JVM unloads the library.
///
/// # Safety
///
/// `vm` must be the live `JavaVM` pointer supplied by the JVM for this unload event.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn JNI_OnUnload(vm: *mut jni::sys::JavaVM, _reserved: *mut c_void) {
    if !vm.is_null() {
        let _ = catch_transport_unwind(|| {
            let vm = unsafe { JavaVM::from_raw(vm) };
            vm.with_top_local_frame(|_env| -> JniResult<()> {
                let classes = jni_classes_slot().take();
                drop(classes);
                Ok(())
            })
        });
    }
}

#[allow(
    deprecated,
    reason = "jni-macros 0.22.4 uses AtomicBool::fetch_update in its generated ABI checks"
)]
const MERMAN_METHODS: &[NativeMethod] = &[
    jni::native_method! {
        static fn native_runtime_catalog_json() -> java.lang.String,
    },
    jni::native_method! {
        static fn native_execute(
            operation_id: java.lang.String,
            source: java.lang.String,
            options_json: java.lang.String,
            uri: java.lang.String,
        ) -> io.merman.MermanOperationResult,
    },
    jni::native_method! {
        static fn native_execute_controlled(
            operation_id: java.lang.String,
            source: java.lang.String,
            options_json: java.lang.String,
            uri: java.lang.String,
            control_token: jlong,
        ) -> io.merman.MermanOperationResult,
        name = "nativeExecuteControlled",
    },
    jni::native_method! {
        static fn native_metadata_json(id: java.lang.String) -> java.lang.String,
    },
];

#[allow(
    deprecated,
    reason = "jni-macros 0.22.4 uses AtomicBool::fetch_update in its generated ABI checks"
)]
const OPERATION_CONTROL_METHODS: &[NativeMethod] = &[
    jni::native_method! {
        static fn native_operation_control_new(
            timeout_ms: jlong,
            has_timeout_ms: jboolean,
        ) -> jlong,
        name = "nativeNew",
    },
    jni::native_method! {
        static fn native_operation_control_cancel(token: jlong) -> void,
        name = "nativeCancel",
    },
    jni::native_method! {
        static fn native_operation_control_is_cancelled(token: jlong) -> jboolean,
        name = "nativeIsCancelled",
    },
    jni::native_method! {
        static fn native_operation_control_release(token: jlong) -> void,
        name = "nativeRelease",
    },
];

#[allow(
    deprecated,
    reason = "jni-macros 0.22.4 uses AtomicBool::fetch_update in its generated ABI checks"
)]
const ENGINE_METHODS: &[NativeMethod] = &[
    jni::native_method! {
        static fn native_engine_new(
            options_json: java.lang.String,
            icon_pack_json: [java.lang.String],
            icon_pack_registration_names: [java.lang.String],
            measurer: io.merman.MermanTextMeasurer,
        ) -> jlong,
        name = "nativeNew",
    },
    jni::native_method! {
        static fn native_engine_try_close(handle: jlong) -> jboolean,
        name = "nativeTryClose",
    },
    jni::native_method! {
        static fn native_engine_execute(
            handle: jlong,
            operation_id: java.lang.String,
            source: java.lang.String,
            options_json: java.lang.String,
            uri: java.lang.String,
        ) -> io.merman.MermanOperationResult,
        name = "nativeExecute",
    },
    jni::native_method! {
        static fn native_engine_execute_controlled(
            handle: jlong,
            operation_id: java.lang.String,
            source: java.lang.String,
            options_json: java.lang.String,
            uri: java.lang.String,
            control_token: jlong,
        ) -> io.merman.MermanOperationResult,
        name = "nativeExecuteControlled",
    },
];

fn register_native_methods(env: &mut Env<'_>) -> JniResult<()> {
    let classes = JniClasses {
        exception: cache_app_class(env, jni::jni_str!("io/merman/MermanException"))?,
        strings: cache_app_class(env, jni::jni_str!("io/merman/MermanJniStrings"))?,
        operation_result: cache_app_class(env, jni::jni_str!("io/merman/MermanOperationResult"))?,
        #[cfg(feature = "svg")]
        text_measure_request: cache_app_class(
            env,
            jni::jni_str!("io/merman/MermanTextMeasureRequest"),
        )?,
        #[cfg(feature = "svg")]
        boxed_double: cache_bootstrap_class(env, jni::jni_str!("java/lang/Double"))?,
    };
    let merman_class = env.find_class(jni::jni_str!("io/merman/Merman"))?;
    // Safety: `jni::native_method!` generates an ABI-checked wrapper for every descriptor.
    unsafe { env.register_native_methods(merman_class, MERMAN_METHODS)? };

    let operation_control_class =
        env.find_class(jni::jni_str!("io/merman/MermanOperationControl"))?;
    // Safety: `jni::native_method!` generates an ABI-checked wrapper for every descriptor.
    unsafe {
        env.register_native_methods(operation_control_class, OPERATION_CONTROL_METHODS)?;
    }

    let engine_class = env.find_class(jni::jni_str!("io/merman/MermanEngine"))?;
    // Safety: `jni::native_method!` generates an ABI-checked wrapper for every descriptor.
    unsafe { env.register_native_methods(engine_class, ENGINE_METHODS)? };
    *jni_classes_slot() = Some(Arc::new(classes));
    Ok(())
}

fn cache_app_class(env: &mut Env<'_>, name: &JNIStr) -> JniResult<Weak<JClass<'static>>> {
    let class = env.find_class(name)?;
    env.new_weak_ref(&class)
}

#[cfg(feature = "svg")]
fn cache_bootstrap_class(env: &mut Env<'_>, name: &JNIStr) -> JniResult<Global<JClass<'static>>> {
    let class = env.find_class(name)?;
    env.new_global_ref(class)
}

fn resolve_app_class<'local>(
    env: &mut Env<'local>,
    cached: &Weak<JClass<'static>>,
    fallback_name: &JNIStr,
) -> JniResult<JClass<'local>> {
    if let Some(class) = cached.upgrade_local(env)? {
        return Ok(class);
    }
    env.find_class(fallback_name)
}

fn jni_classes_slot() -> MutexGuard<'static, Option<Arc<JniClasses>>> {
    JNI_CLASSES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn jni_classes() -> JniResult<Arc<JniClasses>> {
    jni_classes_slot()
        .as_ref()
        .cloned()
        .ok_or(JniError::NullPtr("Merman JNI class cache"))
}

fn native_runtime_catalog_json<'local>(
    env: &mut Env<'local>,
    _class: JClass<'local>,
) -> JniResult<JString<'local>> {
    result_to_java_string(
        env,
        android_artifact_contract().runtime_catalog_json(ANDROID_TRANSPORT_API_VERSION),
    )
}

fn native_execute<'local>(
    env: &mut Env<'local>,
    _class: JClass<'local>,
    operation_id: JString<'local>,
    source: JString<'local>,
    options_json: JString<'local>,
    uri: JString<'local>,
) -> JniResult<JObject<'local>> {
    decode_and_execute_request(env, None, operation_id, source, options_json, uri, None)
}

fn native_execute_controlled<'local>(
    env: &mut Env<'local>,
    _class: JClass<'local>,
    operation_id: JString<'local>,
    source: JString<'local>,
    options_json: JString<'local>,
    uri: JString<'local>,
    control_token: jlong,
) -> JniResult<JObject<'local>> {
    let Some(operation_control) = operation_control_for_execution(env, control_token) else {
        return Ok(JObject::null());
    };
    decode_and_execute_request(
        env,
        None,
        operation_id,
        source,
        options_json,
        uri,
        Some(operation_control),
    )
}

fn decode_and_execute_request<'local>(
    env: &mut Env<'local>,
    token: Option<u64>,
    operation_id: JString<'local>,
    source: JString<'local>,
    options_json: JString<'local>,
    uri: JString<'local>,
    operation_control: Option<OperationControl>,
) -> JniResult<JObject<'local>> {
    let Some(operation_id) = required_java_string(env, operation_id, "operationId") else {
        return Ok(JObject::null());
    };
    let Some(source) = required_java_string(env, source, "source") else {
        return Ok(JObject::null());
    };
    let options_json = match bounded_options_java_string(env, options_json) {
        Ok(options_json) => options_json,
        Err(error) => return result_to_java_operation_result(env, Err(error)),
    };
    let Some(uri) = nullable_java_string(env, uri, "uri") else {
        return Ok(JObject::null());
    };
    let request = binding_operation_request(
        &operation_id,
        &source,
        &options_json,
        uri.as_deref(),
        operation_control,
    );
    let Some(token) = token else {
        return result_to_java_operation_result(
            env,
            android_artifact_contract().execute_once(request),
        );
    };
    let Some(state) = acquire_engine_state(env, token) else {
        return Ok(JObject::null());
    };
    let result = state
        .with_operation(|engine| engine.execute(request))
        .unwrap_or_else(|error| Err(error.into()));
    result_to_java_operation_result(env, result)
}

fn native_operation_control_new<'local>(
    env: &mut Env<'local>,
    _class: JClass<'local>,
    timeout_ms: jlong,
    has_timeout_ms: jboolean,
) -> JniResult<jlong> {
    let result = operation_control_timeout_ms(timeout_ms, has_timeout_ms)
        .and_then(|timeout_ms| operation_control_registry().issue(timeout_ms));
    match result {
        Ok(token) => Ok(token as jlong),
        Err(error) => {
            throw_binding_error(env, error);
            Ok(0)
        }
    }
}

fn native_operation_control_cancel<'local>(
    env: &mut Env<'local>,
    _class: JClass<'local>,
    token: jlong,
) -> JniResult<()> {
    match acquire_operation_control(token) {
        Ok(control) => control.cancel(),
        Err(error) => throw_binding_error(env, error),
    }
    Ok(())
}

fn native_operation_control_is_cancelled<'local>(
    env: &mut Env<'local>,
    _class: JClass<'local>,
    token: jlong,
) -> JniResult<jboolean> {
    match acquire_operation_control(token) {
        Ok(control) => Ok(if control.is_cancelled() {
            JNI_TRUE
        } else {
            JNI_FALSE
        }),
        Err(error) => {
            throw_binding_error(env, error);
            Ok(JNI_FALSE)
        }
    }
}

fn native_operation_control_release<'local>(
    env: &mut Env<'local>,
    _class: JClass<'local>,
    token: jlong,
) -> JniResult<()> {
    let result = operation_control_token(token)
        .and_then(|token| operation_control_registry().release(token));
    if let Err(error) = result {
        throw_binding_error(env, error);
    }
    Ok(())
}

fn native_metadata_json<'local>(
    env: &mut Env<'local>,
    _class: JClass<'local>,
    id: JString<'local>,
) -> JniResult<JString<'local>> {
    let Some(id) = required_java_string(env, id, "metadataId") else {
        return Ok(JString::null());
    };
    result_to_java_string(env, android_artifact_contract().metadata_json(&id))
}

fn native_engine_new<'local>(
    env: &mut Env<'local>,
    _class: JClass<'local>,
    options_json: JString<'local>,
    icon_pack_json: JObjectArray<'local, JString<'local>>,
    icon_pack_registration_names: JObjectArray<'local, JString<'local>>,
    measurer: JObject<'local>,
) -> JniResult<jlong> {
    let options_json = match bounded_options_java_string(env, options_json) {
        Ok(options_json) => options_json,
        Err(error) => {
            throw_binding_error(env, error);
            return Ok(0);
        }
    };
    let admission = BindingEngineAdmission::for_host_callback(!measurer.is_null());

    let result = (|| {
        #[cfg(feature = "svg")]
        let mut services = BindingEngineServices::new();
        #[cfg(feature = "svg")]
        if let Some(registry) =
            build_jni_icon_registry(env, &icon_pack_json, &icon_pack_registration_names)?
        {
            services = services.with_icon_registry(registry);
        }
        #[cfg(feature = "svg")]
        if !measurer.is_null() {
            let callback = env.new_weak_ref(&measurer).map_err(jni_binding_error)?;
            let vm = env.get_java_vm().map_err(jni_binding_error)?;
            services = services.with_host_text_measurer(Arc::new(JniHostTextMeasurer::new(
                vm,
                callback,
                Arc::clone(&admission),
            )));
        }

        #[cfg(not(feature = "svg"))]
        let services = {
            if icon_pack_array_len(env, &icon_pack_json, &icon_pack_registration_names)? != 0 {
                return Err(BindingError::missing_capability(
                    "svg",
                    "icon registries require the svg capability",
                ));
            }
            if !measurer.is_null() {
                return Err(BindingError::missing_capability(
                    "svg",
                    "host text measurement requires the svg capability",
                ));
            }
            BindingEngineServices::new()
        };

        let engine = android_artifact_contract()
            .create_engine_with_services(options_json.as_bytes(), services)?;
        let state = Arc::new(BindingEngineSlot::new(engine, admission));
        let publication = engine_registry().try_insert(state);
        publication
            .map(|handle| handle as jlong)
            .map_err(|_| BindingError::internal("Android engine token space is exhausted"))
    })();
    match result {
        Ok(handle) => Ok(handle),
        Err(error) => {
            throw_binding_error(env, error);
            Ok(0)
        }
    }
}

fn native_engine_try_close<'local>(
    env: &mut Env<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> JniResult<jboolean> {
    let Some(token) = jni_token(handle) else {
        return Ok(JNI_TRUE);
    };
    let state = engine_registry().get(token).cloned();
    let Some(state) = state else {
        return Ok(JNI_TRUE);
    };
    let close = state.try_close(|| {
        let retired = engine_registry().remove(token);
        drop(retired);
    });
    match close {
        Ok(()) | Err(merman_bindings_core::BindingEngineAdmissionError::Closed) => Ok(JNI_TRUE),
        Err(error) => {
            throw_binding_error(env, error.into());
            Ok(JNI_FALSE)
        }
    }
}

fn native_engine_execute<'local>(
    env: &mut Env<'local>,
    _class: JClass<'local>,
    handle: jlong,
    operation_id: JString<'local>,
    source: JString<'local>,
    options_json: JString<'local>,
    uri: JString<'local>,
) -> JniResult<JObject<'local>> {
    native_engine_execute_impl(env, handle, operation_id, source, options_json, uri, None)
}

#[allow(
    clippy::too_many_arguments,
    reason = "JNI entry point parameters must match the registered Java native method signature"
)]
fn native_engine_execute_controlled<'local>(
    env: &mut Env<'local>,
    _class: JClass<'local>,
    handle: jlong,
    operation_id: JString<'local>,
    source: JString<'local>,
    options_json: JString<'local>,
    uri: JString<'local>,
    control_token: jlong,
) -> JniResult<JObject<'local>> {
    let Some(operation_control) = operation_control_for_execution(env, control_token) else {
        return Ok(JObject::null());
    };
    native_engine_execute_impl(
        env,
        handle,
        operation_id,
        source,
        options_json,
        uri,
        Some(operation_control),
    )
}

fn native_engine_execute_impl<'local>(
    env: &mut Env<'local>,
    handle: jlong,
    operation_id: JString<'local>,
    source: JString<'local>,
    options_json: JString<'local>,
    uri: JString<'local>,
    operation_control: Option<OperationControl>,
) -> JniResult<JObject<'local>> {
    let Some(token) = engine_token(env, handle) else {
        return Ok(JObject::null());
    };
    decode_and_execute_request(
        env,
        Some(token),
        operation_id,
        source,
        options_json,
        uri,
        operation_control,
    )
}

fn binding_operation_request<'a>(
    operation_id: &'a str,
    source: &'a str,
    options_json: &'a str,
    uri: Option<&'a str>,
    operation_control: Option<OperationControl>,
) -> BindingOperationRequest<'a> {
    BindingOperationRequest::new(operation_id, source.as_bytes())
        .with_optional_uri(uri.map(str::as_bytes))
        .with_options_json(options_json.as_bytes())
        .with_optional_control(operation_control)
}

fn engine_registry() -> MutexGuard<'static, HandleRegistry<Arc<BindingEngineSlot>>> {
    ENGINE_REGISTRY
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn operation_control_registry() -> MutexGuard<'static, JniOperationControlRegistry> {
    OPERATION_CONTROL_REGISTRY
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn operation_control_timeout_ms(
    timeout_ms: jlong,
    has_timeout_ms: jboolean,
) -> Result<Option<u64>, BindingError> {
    match has_timeout_ms {
        JNI_FALSE => Ok(None),
        JNI_TRUE => u64::try_from(timeout_ms).map(Some).map_err(|_| {
            BindingError::invalid_argument("operation-control timeoutMs must be non-negative")
        }),
    }
}

fn operation_control_token(token: jlong) -> Result<u64, BindingError> {
    jni_token(token).ok_or_else(|| {
        BindingError::invalid_argument(
            "operation-control token must be a positive opaque Android token",
        )
    })
}

fn acquire_operation_control(token: jlong) -> Result<OperationControl, BindingError> {
    let token = operation_control_token(token)?;
    operation_control_registry().acquire(token)
}

// Token lifetime belongs to JNI, but request identity and cancellation precedence belong to the
// transport-neutral bindings-core executor. Do not checkpoint while borrowing this clone.
fn operation_control_for_execution(env: &mut Env<'_>, token: jlong) -> Option<OperationControl> {
    match acquire_operation_control(token) {
        Ok(operation_control) => Some(operation_control),
        Err(error) => {
            throw_binding_error(env, error);
            None
        }
    }
}

fn jni_token(handle: jlong) -> Option<u64> {
    u64::try_from(handle).ok().filter(|token| *token != 0)
}

fn engine_token(env: &mut Env<'_>, handle: jlong) -> Option<u64> {
    let token = jni_token(handle);
    if token.is_none() {
        throw_binding_error(
            env,
            BindingError::invalid_argument("Merman engine is closed"),
        );
    }
    token
}

fn acquire_engine_state(env: &mut Env<'_>, token: u64) -> Option<Arc<BindingEngineSlot>> {
    let state = engine_registry().get(token).cloned();
    if state.is_none() {
        throw_binding_error(
            env,
            BindingError::invalid_argument("Merman engine is closed"),
        );
    }
    state
}

fn required_java_string(env: &mut Env<'_>, value: JString<'_>, name: &str) -> Option<String> {
    if value.is_null() {
        throw_binding_error(
            env,
            BindingError::invalid_argument(format!("{name} must not be null")),
        );
        return None;
    }
    java_string(env, value, name)
}

fn bounded_options_java_string(
    env: &mut Env<'_>,
    value: JString<'_>,
) -> Result<String, BindingError> {
    if value.is_null() {
        return Ok(String::new());
    }
    let expected_utf8_bytes =
        measure_java_string_utf8(env, &value).map_err(|error| match error {
            JavaStringMeasureError::Jni(error) => BindingError::internal(format!(
                "failed to measure optionsJson UTF-8 length: {error}"
            )),
            JavaStringMeasureError::InvalidUnicode => {
                BindingError::invalid_options_json("optionsJson was not valid Unicode")
            }
            JavaStringMeasureError::LengthOverflow => {
                BindingError::internal("optionsJson UTF-8 length did not fit usize")
            }
        })?;
    merman_bindings_core::enforce_options_json_byte_len(expected_utf8_bytes)?;

    let decoded = match decode_java_string_strict(env, &value) {
        Ok(decoded) => decoded,
        Err(JavaStringDecodeError::Jni(error)) => {
            return Err(BindingError::internal(format!(
                "failed to decode optionsJson after byte preflight: {error}"
            )));
        }
        Err(JavaStringDecodeError::InvalidModifiedUtf8(_)) => {
            return Err(BindingError::invalid_options_json(
                "optionsJson was not valid Unicode",
            ));
        }
    };
    if decoded.len() != expected_utf8_bytes {
        return Err(BindingError::internal(
            "optionsJson UTF-8 length changed after byte preflight",
        ));
    }
    Ok(decoded)
}

fn nullable_java_string(
    env: &mut Env<'_>,
    value: JString<'_>,
    name: &str,
) -> Option<Option<String>> {
    if value.is_null() {
        return Some(None);
    }
    java_string(env, value, name).map(Some)
}

fn java_string(env: &mut Env<'_>, value: JString<'_>, name: &str) -> Option<String> {
    let error = match decode_java_string_strict(env, &value) {
        Ok(value) => return Some(value),
        Err(JavaStringDecodeError::Jni(error)) => {
            BindingError::internal(format!("failed to read {name}: {error}"))
        }
        Err(JavaStringDecodeError::InvalidModifiedUtf8(error)) => BindingError::new(
            BindingStatus::Utf8Error,
            format!("{name} was not valid Unicode: {error}"),
        ),
    };
    throw_binding_error(env, error);
    None
}

enum JavaStringDecodeError {
    Jni(JniError),
    InvalidModifiedUtf8(simd_cesu8::DecodingError),
}

enum JavaStringMeasureError {
    Jni(JniError),
    InvalidUnicode,
    LengthOverflow,
}

fn measure_java_string_utf8(
    env: &mut Env<'_>,
    value: &JString<'_>,
) -> Result<usize, JavaStringMeasureError> {
    let classes = jni_classes().map_err(JavaStringMeasureError::Jni)?;
    let strings_class = resolve_app_class(
        env,
        &classes.strings,
        jni::jni_str!("io/merman/MermanJniStrings"),
    )
    .map_err(JavaStringMeasureError::Jni)?;
    let utf8_bytes = env
        .call_static_method(
            &strings_class,
            jni::jni_str!("utf8Length"),
            jni::jni_sig!((value: java.lang.String) -> jlong),
            &[JValue::Object(value)],
        )
        .and_then(|value| value.j())
        .map_err(JavaStringMeasureError::Jni)?;
    if utf8_bytes < 0 {
        return Err(JavaStringMeasureError::InvalidUnicode);
    }
    usize::try_from(utf8_bytes).map_err(|_| JavaStringMeasureError::LengthOverflow)
}

fn decode_java_string_strict(
    env: &mut Env<'_>,
    value: &JString<'_>,
) -> Result<String, JavaStringDecodeError> {
    let chars = value.mutf8_chars(env).map_err(JavaStringDecodeError::Jni)?;
    let decoded = simd_cesu8::mutf8::decode_strict(chars.to_bytes())
        .map_err(JavaStringDecodeError::InvalidModifiedUtf8)?;
    Ok(decoded.into_owned())
}

#[cfg(feature = "svg")]
struct JniIconPackInput {
    json: String,
    registration_name: Option<String>,
}

#[cfg(feature = "svg")]
struct JniIconPackReference<'local> {
    json: JString<'local>,
    json_utf8_bytes: usize,
    registration_name: Option<(JString<'local>, usize)>,
}

#[cfg(feature = "svg")]
fn build_jni_icon_registry<'local>(
    env: &mut Env<'local>,
    icon_pack_json: &JObjectArray<'local, JString<'local>>,
    icon_pack_registration_names: &JObjectArray<'local, JString<'local>>,
) -> Result<Option<BindingIconRegistry>, BindingError> {
    let json_len = icon_pack_array_len(env, icon_pack_json, icon_pack_registration_names)?;
    if json_len == 0 {
        return Ok(None);
    }

    let max_packs = icon_registry_limit_usize(IconRegistryResourceLimitId::MaxPacks)?;
    if json_len > max_packs {
        return Err(BindingError::icon_registry_resource_limit(
            IconRegistryResourceLimitId::MaxPacks,
            u64::try_from(json_len).unwrap_or(u64::MAX),
            None,
            "icon pack count exceeds the fixed registry ceiling",
        ));
    }

    // Phase one and two run inside a dedicated JNI local frame sized for up to `2 * json_len`
    // simultaneous `JString` references plus transient `JClass` references during UTF-8 preflight,
    // so JNI's 16-local-reference guarantee is never exceeded and every local reference is freed
    // before building the icon registry.
    let local_capacity = json_len.saturating_mul(4).saturating_add(4);
    let inputs = env
        .with_local_frame(local_capacity, |env| -> JniResult<_> {
            Ok(collect_jni_icon_pack_inputs(
                env,
                icon_pack_json,
                icon_pack_registration_names,
                json_len,
            ))
        })
        .map_err(|error| {
            jni_icon_input_error("allocate JNI local frame for icon packs", error)
        })??;

    build_icon_registry(inputs.iter().map(|input| {
        icon_pack_with_optional_name(input.json.as_bytes(), input.registration_name.as_deref())
    }))
    .map(Some)
}

#[cfg(feature = "svg")]
fn collect_jni_icon_pack_inputs<'local>(
    env: &mut Env<'local>,
    icon_pack_json: &JObjectArray<'_, JString<'_>>,
    icon_pack_registration_names: &JObjectArray<'_, JString<'_>>,
    json_len: usize,
) -> Result<Vec<JniIconPackInput>, BindingError> {
    // Phase one keeps only bounded local references and exact byte counts. No Java string is
    // copied or decoded until every pack and registration name passes the complete preflight.
    let mut references = Vec::with_capacity(json_len);
    let mut input_bytes = 0usize;
    for index in 0..json_len {
        let json = icon_pack_json
            .get_element(env, index)
            .map_err(|error| jni_icon_input_error("read icon-pack JSON element", error))?;
        if json.is_null() {
            return Err(BindingError::invalid_argument(format!(
                "icon-pack JSON element {index} must not be null"
            )));
        }
        let json_utf8_bytes = measure_icon_java_string_utf8(
            env,
            &json,
            index,
            "icon pack contains an unpaired UTF-16 surrogate",
        )?;
        let next_input_bytes = preflight_icon_pack_json_bytes(index, json_utf8_bytes, input_bytes)?;

        let registration_name = icon_pack_registration_names
            .get_element(env, index)
            .map_err(|error| {
                jni_icon_input_error("read icon-pack registration-name element", error)
            })?;
        let registration_name = if registration_name.is_null() {
            None
        } else {
            let utf8_bytes = measure_icon_java_string_utf8(
                env,
                &registration_name,
                index,
                "icon registry registration name contains an unpaired UTF-16 surrogate",
            )?;
            preflight_icon_pack_registration_name_bytes(index, utf8_bytes)?;
            Some((registration_name, utf8_bytes))
        };
        references.push(JniIconPackReference {
            json,
            json_utf8_bytes,
            registration_name,
        });
        input_bytes = next_input_bytes;
    }

    // Phase two performs the bounded copies and strict MUTF-8 decoding only after the complete
    // transaction has passed the byte preflight.
    let mut inputs = Vec::with_capacity(references.len());
    for (index, reference) in references.iter().enumerate() {
        let json = decode_icon_java_string(
            env,
            &reference.json,
            reference.json_utf8_bytes,
            index,
            "read icon-pack JSON element",
            "icon pack was not valid Unicode",
        )?;
        let registration_name = match reference.registration_name.as_ref() {
            Some((value, utf8_bytes)) => Some(decode_icon_java_string(
                env,
                value,
                *utf8_bytes,
                index,
                "read icon-pack registration name",
                "icon registry registration name was not valid Unicode",
            )?),
            None => None,
        };
        inputs.push(JniIconPackInput {
            json,
            registration_name,
        });
    }

    Ok(inputs)
}

fn icon_pack_array_len<'local>(
    env: &mut Env<'local>,
    icon_pack_json: &JObjectArray<'local, JString<'local>>,
    icon_pack_registration_names: &JObjectArray<'local, JString<'local>>,
) -> Result<usize, BindingError> {
    if icon_pack_json.is_null() || icon_pack_registration_names.is_null() {
        return Err(BindingError::invalid_argument(
            "icon-pack JSON and registration-name arrays must not be null",
        ));
    }
    let json_len = icon_pack_json
        .len(env)
        .map_err(|error| jni_icon_input_error("read icon-pack JSON array", error))?;
    let registration_name_len = icon_pack_registration_names
        .len(env)
        .map_err(|error| jni_icon_input_error("read icon-pack registration-name array", error))?;
    if json_len != registration_name_len {
        return Err(BindingError::invalid_argument(format!(
            "icon-pack JSON and registration-name arrays must have the same length ({json_len} != {registration_name_len})"
        )));
    }
    Ok(json_len)
}

#[cfg(feature = "svg")]
fn decode_icon_java_string(
    env: &mut Env<'_>,
    value: &JString<'_>,
    expected_utf8_bytes: usize,
    pack_index: usize,
    context: &'static str,
    invalid_message: &'static str,
) -> Result<String, BindingError> {
    let decoded = match decode_java_string_strict(env, value) {
        Ok(decoded) => decoded,
        Err(JavaStringDecodeError::Jni(error)) => {
            return Err(jni_icon_input_error(context, error));
        }
        Err(JavaStringDecodeError::InvalidModifiedUtf8(_)) => {
            return Err(BindingError::icon_registry_invalid_utf8(
                pack_index,
                invalid_message,
            ));
        }
    };
    if decoded.len() != expected_utf8_bytes {
        return Err(BindingError::internal(format!(
            "Java UTF-8 preflight changed during {context} for icon pack {pack_index}"
        )));
    }
    Ok(decoded)
}

#[cfg(feature = "svg")]
fn measure_icon_java_string_utf8(
    env: &mut Env<'_>,
    value: &JString<'_>,
    pack_index: usize,
    invalid_message: &'static str,
) -> Result<usize, BindingError> {
    measure_java_string_utf8(env, value).map_err(|error| match error {
        JavaStringMeasureError::Jni(error) => {
            jni_icon_input_error("measure Java string UTF-8 length", error)
        }
        JavaStringMeasureError::InvalidUnicode => {
            BindingError::icon_registry_invalid_utf8(pack_index, invalid_message)
        }
        JavaStringMeasureError::LengthOverflow => {
            BindingError::internal("Java UTF-8 byte length did not fit usize")
        }
    })
}

#[cfg(feature = "svg")]
fn icon_registry_limit_usize(limit: IconRegistryResourceLimitId) -> Result<usize, BindingError> {
    usize::try_from(limit.fixed_value()).map_err(|_| {
        BindingError::internal(format!(
            "Android cannot represent icon registry limit `{}`",
            limit.stable_id(),
        ))
    })
}

fn jni_icon_input_error(context: &str, error: JniError) -> BindingError {
    BindingError::internal(format!("failed to {context}: {error}"))
}

fn result_to_java_operation_result<'local>(
    env: &mut Env<'local>,
    result: Result<BindingOperationResult, BindingError>,
) -> JniResult<JObject<'local>> {
    match result {
        Ok(result) => match new_operation_result(env, result) {
            Ok(result) => Ok(result),
            Err(error) => {
                throw_binding_error(
                    env,
                    BindingError::internal(format!(
                        "failed to allocate Java operation result: {error}"
                    )),
                );
                Ok(JObject::null())
            }
        },
        Err(error) => {
            throw_binding_error(env, error);
            Ok(JObject::null())
        }
    }
}

fn new_operation_result<'local>(
    env: &mut Env<'local>,
    result: BindingOperationResult,
) -> Result<JObject<'local>, String> {
    let classes = jni_classes().map_err(|error| error.to_string())?;
    let operation_result_class = resolve_app_class(
        env,
        &classes.operation_result,
        jni::jni_str!("io/merman/MermanOperationResult"),
    )
    .map_err(|error| error.to_string())?;
    let (operation, media_type, data, metadata) = result.into_parts();
    let operation_id = env
        .new_string(operation.operation_id())
        .map_err(|error| error.to_string())?;
    let media_type = env
        .new_string(media_type)
        .map_err(|error| error.to_string())?;
    let data = env
        .byte_array_from_slice(&data)
        .map_err(|error| error.to_string())?;
    let metadata_json = std::str::from_utf8(metadata.json_bytes())
        .map_err(|error| format!("native operation metadata was not UTF-8: {error}"))?;
    let metadata_json = env
        .new_string(metadata_json)
        .map_err(|error| error.to_string())?;

    env.new_object(
        &operation_result_class,
        jni::jni_sig!("(Ljava/lang/String;Ljava/lang/String;[BLjava/lang/String;)V"),
        &[
            JValue::Object(&JObject::from(operation_id)),
            JValue::Object(&JObject::from(media_type)),
            JValue::Object(&JObject::from(data)),
            JValue::Object(&JObject::from(metadata_json)),
        ],
    )
    .map_err(|error| error.to_string())
}

#[cfg(feature = "svg")]
fn jni_binding_error(error: JniError) -> BindingError {
    BindingError::new(
        BindingStatus::InternalError,
        format!("failed to retain Android text measurer: {error}"),
    )
}

fn result_to_java_string<'local>(
    env: &mut Env<'local>,
    result: Result<Vec<u8>, BindingError>,
) -> JniResult<JString<'local>> {
    match result {
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(text) => match env.new_string(text) {
                Ok(value) => Ok(value),
                Err(error) => {
                    if !env.exception_check() {
                        throw_binding_error(
                            env,
                            BindingError::internal(format!(
                                "failed to allocate Java string: {error}"
                            )),
                        );
                    }
                    Ok(JString::null())
                }
            },
            Err(error) => {
                throw_binding_error(
                    env,
                    BindingError::internal(format!("native metadata was not UTF-8: {error}")),
                );
                Ok(JString::null())
            }
        },
        Err(error) => {
            throw_binding_error(env, error);
            Ok(JString::null())
        }
    }
}

fn throw_binding_error(env: &mut Env<'_>, error: BindingError) {
    if env.exception_check() {
        env.exception_clear();
    }
    let exception_class = jni_classes()
        .and_then(|classes| {
            resolve_app_class(
                env,
                &classes.exception,
                jni::jni_str!("io/merman/MermanException"),
            )
        })
        .or_else(|_| {
            if env.exception_check() {
                env.exception_clear();
            }
            env.find_class(jni::jni_str!("io/merman/MermanException"))
        });
    if let Ok(exception_class) = exception_class {
        let message = JNIString::new(binding_error_text(error));
        let _ = env.throw_new(&exception_class, &message);
    }
}

#[cfg(feature = "svg")]
fn new_text_measure_request<'local>(
    env: &mut Env<'local>,
    request: merman_bindings_core::HostTextMeasurementRequest<'_>,
) -> JniResult<JObject<'local>> {
    let classes = jni_classes()?;
    let request_class = resolve_app_class(
        env,
        &classes.text_measure_request,
        jni::jni_str!("io/merman/MermanTextMeasureRequest"),
    )?;
    let transport = merman_bindings_core::host_text_measurement_transport_fields(request);
    let style = request.style;
    let text = env.new_string(request.text)?;
    let font_family = env.new_string(style.font_family.as_deref().unwrap_or_default())?;
    let font_weight = env.new_string(
        style
            .font_weight
            .as_deref()
            .unwrap_or(JniHostTextMeasurer::DEFAULT_FONT_WEIGHT),
    )?;
    let font_style = env.new_string(
        style
            .font_style
            .as_deref()
            .unwrap_or(JniHostTextMeasurer::DEFAULT_FONT_STYLE),
    )?;
    let max_width = request.max_width.unwrap_or(0.0);
    let max_width_object = if request.max_width.is_some() {
        env.call_static_method(
            &*classes.boxed_double,
            jni::jni_str!("valueOf"),
            jni::jni_sig!((v: f64) -> java.lang.Double),
            &[JValue::Double(max_width)],
        )?
        .l()?
    } else {
        JObject::null()
    };

    env.new_object(
        &request_class,
        jni::jni_sig!(
            "(Ljava/lang/String;Ljava/lang/String;DLjava/lang/String;Ljava/lang/String;Ljava/lang/Double;DDDIIIII)V"
        ),
        &[
            JValue::Object(&JObject::from(text)),
            JValue::Object(&JObject::from(font_family)),
            JValue::Double(style.font_size),
            JValue::Object(&JObject::from(font_weight)),
            JValue::Object(&JObject::from(font_style)),
            JValue::Object(&max_width_object),
            JValue::Double(transport.line_height),
            JValue::Double(0.0),
            JValue::Double(0.0),
            JValue::Int(transport.wrap_mode),
            JValue::Int(transport.direction),
            JValue::Int(transport.white_space),
            JValue::Int(transport.phase),
            JValue::Int(transport.operation),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(
        feature = "draw-list",
        feature = "all-diagrams",
        feature = "layout-dagre"
    ))]
    #[test]
    fn draw_list_operation_routes_through_jni_request() {
        let artifact = android_artifact_contract();
        assert!(artifact.runtime_capabilities().has_capability("draw-list"));
        let engine = artifact.create_engine(b"").unwrap();
        let request = binding_operation_request(
            "draw-list-json",
            include_str!("../../../fixtures/bindings/draw-list-flowchart.mmd"),
            r#"{"draw_list":{"expand_markers":true}}"#,
            None,
            Some(OperationControl::new()),
        );
        let result = engine.execute(request).unwrap();
        assert_eq!(result.operation().operation_id(), "draw-list-json");
        assert_eq!(result.media_type(), "application/json");
        let text = std::str::from_utf8(result.data()).unwrap();
        assert!(text.contains(r#""schemaVersion":1"#));
        assert!(text.contains(r#""markers":[]"#));

        let bin_request = binding_operation_request(
            "draw-list-bin",
            include_str!("../../../fixtures/bindings/draw-list-flowchart.mmd"),
            r#"{"draw_list":{"expand_markers":true}}"#,
            None,
            Some(OperationControl::new()),
        );
        let bin_result = engine.execute(bin_request).unwrap();
        assert_eq!(bin_result.operation().operation_id(), "draw-list-bin");
        assert_eq!(
            bin_result.media_type(),
            "application/vnd.merman.draw-list+bin"
        );
        assert!(bin_result.data().starts_with(b"MDLB"));
        let expected = engine
            .draw_list_binary_with_options(
                include_bytes!("../../../fixtures/bindings/draw-list-flowchart.mmd"),
                br#"{"draw_list":{"expand_markers":true}}"#,
                OperationControl::new(),
            )
            .unwrap();
        assert_eq!(bin_result.data(), expected.as_slice());
    }

    #[cfg(not(feature = "draw-list"))]
    #[test]
    fn jni_dispatch_reports_missing_draw_list_capability() {
        let artifact = android_artifact_contract();
        assert!(!artifact.runtime_capabilities().has_capability("draw-list"));
        let engine = artifact.create_engine(b"").unwrap();
        for operation_id in ["draw-list-json", "draw-list-bin"] {
            let request =
                binding_operation_request(operation_id, "flowchart LR\nA --> B", "", None, None);
            let error = engine.execute(request).unwrap_err();
            assert_eq!(error.status(), BindingStatus::UnsupportedOperation);
            assert_eq!(error.capability_id(), Some("draw-list"));
        }
    }
}
