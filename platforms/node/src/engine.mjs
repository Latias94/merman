import { types } from "node:util";
import { BoundedExecutor } from "./bounded-executor.mjs";
import { isCandidateEngineTransport } from "./candidates/wrap-engine.mjs";
import {
  getInstalledWasmSvgResponseSync,
  supportsDirectNativeSvg,
  takeVersionCheckedRuntimeCatalog,
} from "./native-loader.mjs";
import { nodeWireContract } from "./transport-contract.mjs";
import {
  MermanInvalidTransportError,
  MermanDisposedError,
  MermanOperationError,
  NODE_TRANSPORT_FIELD_LIMITS,
  NODE_TRANSPORT_LIMITS,
  NODE_WIRE_CONTRACT,
  abortError,
  addJsonEnvelopeBytes,
  addJsonEnvelopeStringBytes,
  assertUtf8Field,
  decodeWireInvocationError,
  decodeWireResponse,
  encodeTransportJson,
  encodeOperationOptions,
  encodedOptionsText,
  jsonStringFieldBytes,
  nestedJsonStringFieldBytes,
  normalizeOperationSignal,
  parseRuntimeCatalogJsonText,
  parseTransportJsonText,
  sameJsonValue,
  snapshotTransportJsonValue,
  validateOperationOptionsJson,
} from "./errors.mjs";
import {
  BINDING_OPTION_GROUP_SPECS,
  BINDING_OPERATION_EXPECTATIONS,
  BINDING_OPTIONS_SCHEMA_VERSION,
  BINDING_PAYLOAD_SCHEMAS,
  BINDING_TRANSPORT_EXPOSURE_SPECS,
  CAPABILITY_SPECS,
  CONSTRUCTOR_SERVICE_SPECS,
  ICON_REGISTRY_CONSTRUCTOR_SERVICE_ID,
  METADATA_SPECS,
  RUNTIME_CATALOG_FIELD_IDENTIFIER_PATTERN,
  RUNTIME_CATALOG_IDENTIFIER_PATTERN,
  RUNTIME_CATALOG_MAX_SAFE_INTEGER,
  RUNTIME_CATALOG_SCHEMA_VERSION,
  TEXT_MEASUREMENT_PROTOCOL_VERSION,
  TEXT_MEASUREMENT_PROVIDER_IDS,
  TEXT_MEASUREMENT_PROVIDER_SPECS,
  DETERMINISTIC_TEXT_MEASUREMENT_PROVIDER_ID,
} from "./generated/binding-contract.mjs";

const RESOURCE_PROFILES = new Set([
  "interactive",
  "constrained",
  "trusted-native",
  "unbounded-for-trusted-input",
]);
const RUNTIME_CATALOG_IDENTIFIER = new RegExp(RUNTIME_CATALOG_IDENTIFIER_PATTERN);
const RUNTIME_CATALOG_FIELD_IDENTIFIER = new RegExp(
  RUNTIME_CATALOG_FIELD_IDENTIFIER_PATTERN,
);
const NODE_TRANSPORT_EXPOSURE = BINDING_TRANSPORT_EXPOSURE_SPECS.find(
  (spec) => spec.id === "node",
);
if (NODE_TRANSPORT_EXPOSURE === undefined) {
  throw new Error("Generated binding contract is missing the Node transport exposure.");
}
const PAYLOAD_SCHEMA_SPEC_BY_ID = new Map(
  BINDING_PAYLOAD_SCHEMAS.map((spec) => [spec.id, spec]),
);
const CAPABILITY_SPEC_BY_ID = new Map(CAPABILITY_SPECS.map((spec) => [spec.id, spec]));
const REQUIRED_PAYLOAD_SCHEMAS = new Map(
  NODE_TRANSPORT_EXPOSURE.payload_schema_ids.map((id) => [
    id,
    PAYLOAD_SCHEMA_SPEC_BY_ID.get(id).version,
  ]),
);
const OPTION_GROUP_SPEC_BY_ID = new Map(
  BINDING_OPTION_GROUP_SPECS.map((spec) => [spec.id, spec]),
);
const METADATA_SPEC_BY_ID = new Map(METADATA_SPECS.map((spec) => [spec.id, spec]));
const OPERATION_EXPECTATION_BY_ID = new Map(
  BINDING_OPERATION_EXPECTATIONS.map((expectation) => [
    expectation.operation_id,
    expectation,
  ]),
);
const CONSTRUCTOR_SERVICE_SPEC_BY_ID = new Map(
  CONSTRUCTOR_SERVICE_SPECS.map((spec) => [spec.id, spec]),
);
const NODE_CONSTRUCTOR_SERVICE_CANDIDATE_IDS = new Set(
  NODE_TRANSPORT_EXPOSURE.constructor_service_candidate_ids,
);
const TEXT_MEASUREMENT_PROVIDER_SPEC_BY_ID = new Map(
  TEXT_MEASUREMENT_PROVIDER_SPECS.map((spec) => [spec.id, spec]),
);
const KNOWN_TEXT_MEASUREMENT_PROVIDER_IDS = new Set(TEXT_MEASUREMENT_PROVIDER_IDS);
const COMPILED_PREREQUISITES_BY_OPERATION_ID = new Map(
  BINDING_OPERATION_EXPECTATIONS.map(({ operation_id, compiled_prerequisite_ids }) => [
    operation_id,
    compiled_prerequisite_ids,
  ]),
);
const KNOWN_OUTPUT_CONTRACT_BY_ID = new Map(
  NODE_WIRE_CONTRACT.artifact.output_contracts.map((contract) => [contract.id, contract]),
);
const THEME_REQUEST_LIMITS = Object.freeze({
  ...NODE_TRANSPORT_LIMITS.metadata,
  max_utf8_bytes: NODE_TRANSPORT_FIELD_LIMITS.source_utf8_bytes,
  max_string_utf8_bytes: NODE_TRANSPORT_FIELD_LIMITS.source_utf8_bytes,
});
const THEME_RESULT_LIMITS = Object.freeze({
  ...NODE_TRANSPORT_LIMITS.metadata,
  max_utf8_bytes: NODE_TRANSPORT_FIELD_LIMITS.data_utf8_bytes,
  max_string_utf8_bytes: NODE_TRANSPORT_FIELD_LIMITS.data_utf8_bytes,
});
const MAX_OPERATION_TIMEOUT_MS = 0xffff_ffff;
const OPERATION_REQUEST_FIELDS = new Set(["operationId", "source", "uri", "options", "optionsJson"]);
const SVG_REQUEST_FRAME_BYTES = '{"operation_id":"svg","source":"","uri":null,"include_metadata":false}'.length;
const DRAW_LIST_REQUEST_FRAME_BYTES = '{"operation_id":"draw-list-json","source":"","uri":null,"include_metadata":false}'.length;
const SVG_OPTIONS_FRAME_BYTES = ',"options_json":""'.length;
const SVG_TIMEOUT_FRAME_BYTES = ',"operation_control":{"timeout_ms":}'.length;
const SVG_ID_OPTIONS_BYTES = '{"svg":{"diagram_id":""}}'.length;
const MAX_SVG_BATCH_ITEMS = 64;
const SVG_LAYOUT_BACKENDS = new Set(["dagre", "elk", "cose-bilkent", "cytoscape", "shoal", "grid", "layered"]);
const SVG_PROFILES = new Set(["parity", "compact", "auto"]);
const SVG_TYPED_REQUEST_FIELDS = new Set(["diagramId", "timeoutMs", "svg", "layout", "signal", "options", "optionsJson"]);
const SVG_EXPECTATION = OPERATION_EXPECTATION_BY_ID.get("svg");
const DRAW_LIST_EXPECTATION = OPERATION_EXPECTATION_BY_ID.get("draw-list-json");
const ICON_PACK_ENTRY_JSON_FRAME_BYTES = '{"json":}'.length;
const ICON_PACK_REGISTRATION_NAME_KEY_BYTES = ',"registrationName":'.length;
const ICON_PACK_ENVELOPE_MIN_ENTRY_BYTES = '{"json":""}'.length;
const ICON_PACK_ENVELOPE_ARRAY_FRAME_BYTES = "[]".length;
const ICON_PACK_ENVELOPE_OVERHEAD_PER_PACK = '{"json":"","registrationName":""},'.length;
export const ICON_PACK_MAX_ENVELOPE_PACKS = 1024;
export const ICON_PACK_MAX_ENVELOPE_BYTES = deriveIconPackMaxEnvelopeBytes();
// Reserve the largest direct frame, timeout, and six escaped bytes per admitted options byte.
const DIRECT_SVG_SOURCE_UNIT_BOUND = Math.floor(Math.min(
  NODE_TRANSPORT_FIELD_LIMITS.source_utf8_bytes / 3,
  (NODE_TRANSPORT_LIMITS.request.max_utf8_bytes -
    directOperationFrameBytes(Math.max(SVG_REQUEST_FRAME_BYTES, DRAW_LIST_REQUEST_FRAME_BYTES), 0, MAX_OPERATION_TIMEOUT_MS) -
    SVG_OPTIONS_FRAME_BYTES - 6 * NODE_TRANSPORT_FIELD_LIMITS.options_json_utf8_bytes) / 6,
));
const MERMAN_ENGINE_CONSTRUCTION_TOKEN = Symbol("MermanEngine construction");

export async function createNodeEngine(
  {
    bindingOptions = {},
    preset,
    iconPacks,
    concurrency = 1,
    maxQueue = 64,
    eagerInit = false,
  } = {},
  { loadTransport, localLayout = null, candidate = null } = {},
) {
  if (typeof loadTransport !== "function") {
    throw new MermanInvalidTransportError("A concrete Node candidate transport loader is required.");
  }
  if (typeof eagerInit !== "boolean") throw new TypeError("eagerInit must be a boolean.");
  const normalizedOptions = normalizeBindingOptions(bindingOptions);
  if (preset !== undefined && preset !== "fast") {
    throw new RangeError("Unknown Node engine preset.");
  }
  if (preset === "fast") {
    normalizedOptions.svg ??= Object.create(null);
    if (isPlainObject(normalizedOptions.svg) && !Object.hasOwn(normalizedOptions.svg, "profile")) {
      normalizedOptions.svg.profile = "auto";
    }
  }
  const optionsJson = encodeTransportJson(
    normalizedOptions,
    "binding options",
    NODE_TRANSPORT_LIMITS.binding_options,
  );
  const iconPacksJson = encodeIconPacks(iconPacks);
  const transport = await loadTransport(optionsJson, iconPacksJson);
  try {
    assertTransport(transport);
    const catalogText = await transport.runtimeCatalogJson();
    const catalog = takeVersionCheckedRuntimeCatalog(transport, catalogText) ??
      parseRuntimeCatalogJsonText(catalogText);
    const runtimeCatalog = validateParsedRuntimeCatalog(catalog, { localLayout, candidate });
    const supportsSvg = runtimeCatalog.capabilities.operation_ids.includes("svg");
    const engine = new MermanEngine(
      MERMAN_ENGINE_CONSTRUCTION_TOKEN,
      transport,
      runtimeCatalog,
      { concurrency, maxQueue },
      supportsSvg && supportsDirectNativeSvg(transport),
      supportsSvg ? getInstalledWasmSvgResponseSync(transport) : undefined,
    );
    if (eagerInit) engine.warmup();
    return engine;
  } catch (error) {
    await disposeUnusableTransport(transport);
    throw error;
  }
}

function deriveIconPackMaxEnvelopeBytes() {
  const spec = CONSTRUCTOR_SERVICE_SPEC_BY_ID.get(ICON_REGISTRY_CONSTRUCTOR_SERVICE_ID);
  if (spec === undefined) {
    throw new Error("Generated binding contract is missing the icon-registry constructor service.");
  }
  const limitById = new Map(spec.resource_limits.map((limit) => [limit.id, limit.value]));
  const maxPacks = limitById.get("max_icon_registry_packs");
  const maxInputBytes = limitById.get("max_icon_registry_input_bytes");
  const maxPrefixBytes = limitById.get("max_icon_registry_prefix_bytes");
  if (
    !positiveSafeInteger(maxPacks) ||
    !positiveSafeInteger(maxInputBytes) ||
    !positiveSafeInteger(maxPrefixBytes)
  ) {
    throw new Error("Generated binding contract is missing icon-registry envelope resource limits.");
  }
  // Matches `build_icon_registry_from_json` in `crates/merman-bindings-core/src/services.rs`.
  return (
    6 * (maxInputBytes + maxPacks * maxPrefixBytes) +
    maxPacks * ICON_PACK_ENVELOPE_OVERHEAD_PER_PACK +
    ICON_PACK_ENVELOPE_ARRAY_FRAME_BYTES
  );
}

export function encodeIconPacks(packs, maxEnvelopeBytes = ICON_PACK_MAX_ENVELOPE_BYTES) {
  if (!Number.isSafeInteger(maxEnvelopeBytes) || maxEnvelopeBytes < 0) {
    throw new RangeError("iconPacks maxEnvelopeBytes must be a non-negative safe integer.");
  }
  if (packs === undefined) return undefined;
  if (!Array.isArray(packs)) throw new TypeError("iconPacks must be an array.");

  const packCount = packs.length;
  if (!Number.isSafeInteger(packCount) || packCount < 0) {
    throw new TypeError("iconPacks must be an array.");
  }
  if (packCount > ICON_PACK_MAX_ENVELOPE_PACKS) {
    throw new MermanInvalidTransportError(
      `Merman transport iconPacks exceeds the ${ICON_PACK_MAX_ENVELOPE_PACKS}-pack wire limit.`,
    );
  }
  const budget = { label: "iconPacks", max: maxEnvelopeBytes, used: 0 };
  addJsonEnvelopeBytes(budget, ICON_PACK_ENVELOPE_ARRAY_FRAME_BYTES);
  if (packCount > 0) {
    // Reject arrays whose minimum possible encoded envelope already exceeds the wire ceiling
    // before materializing Reflect.ownKeys() on oversized inputs.
    const minContentBytes = packCount * ICON_PACK_ENVELOPE_MIN_ENTRY_BYTES + (packCount - 1);
    if (minContentBytes > budget.max - budget.used) {
      addJsonEnvelopeBytes(budget, minContentBytes);
    }
  }

  const packKeys = Reflect.ownKeys(packs);
  if (packKeys.some((key) => typeof key === "symbol")) {
    throw new TypeError("iconPacks must not contain symbol keys.");
  }
  if (packKeys.length < packCount + 1) {
    throw new TypeError("iconPacks arrays must not contain holes.");
  }
  if (packKeys.length !== packCount + 1) {
    throw new TypeError("iconPacks arrays must not contain custom properties.");
  }

  const normalized = Object.setPrototypeOf([], null);
  for (let index = 0; index < packCount; index += 1) {
    const elementDescriptor = Object.getOwnPropertyDescriptor(packs, String(index));
    if (elementDescriptor === undefined) {
      throw new TypeError("iconPacks arrays must not contain holes.");
    }
    if (!elementDescriptor.enumerable || !("value" in elementDescriptor)) {
      throw new TypeError(`iconPacks[${index}] must be an enumerable data property.`);
    }
    const pack = elementDescriptor.value;
    const jsonCopyHint = "Pass a plain copy such as `{ json: pack.json }`.";
    if (!isPlainObject(pack)) {
      throw new TypeError(`iconPacks[${index}] must be a plain object with a json string. ${jsonCopyHint}`);
    }

    let json;
    let hasJson = false;
    let registrationName;
    for (const key of Reflect.ownKeys(pack)) {
      if (typeof key === "symbol") {
        throw new TypeError(`iconPacks[${index}] must not contain symbol keys.`);
      }
      if (key !== "json" && key !== "registrationName") {
        throw new TypeError("iconPacks entries only accept json and registrationName.");
      }
      const descriptor = Object.getOwnPropertyDescriptor(pack, key);
      if (!descriptor?.enumerable || !("value" in descriptor)) {
        const hint = key === "json" ? ` ${jsonCopyHint}` : "";
        throw new TypeError(`iconPacks[${index}].${key} must be an enumerable data property.${hint}`);
      }
      if (key === "json") {
        json = descriptor.value;
        hasJson = true;
      } else {
        registrationName = descriptor.value;
      }
    }

    if (!hasJson || typeof json !== "string") {
      throw new TypeError("iconPacks entries must contain an already loaded JSON string.");
    }
    if (registrationName !== undefined && typeof registrationName !== "string") {
      throw new TypeError("iconPacks registrationName must be a string.");
    }

    if (index > 0) addJsonEnvelopeBytes(budget, 1);
    addJsonEnvelopeBytes(budget, ICON_PACK_ENTRY_JSON_FRAME_BYTES);
    addJsonEnvelopeStringBytes(json, `iconPacks[${index}].json`, budget);

    const entry = Object.create(null);
    entry.json = json;
    if (registrationName !== undefined) {
      addJsonEnvelopeBytes(budget, ICON_PACK_REGISTRATION_NAME_KEY_BYTES);
      addJsonEnvelopeStringBytes(
        registrationName,
        `iconPacks[${index}].registrationName`,
        budget,
      );
      entry.registrationName = registrationName;
    }
    normalized[index] = entry;
  }

  return JSON.stringify(normalized);
}

export function normalizeBindingOptions(value = {}) {
  if (!isPlainObject(value)) throw new TypeError("bindingOptions must be a plain object.");
  const normalized = snapshotTransportJsonValue(
    value,
    "bindingOptions",
    NODE_TRANSPORT_LIMITS.binding_options,
  );
  normalized.version ??= BINDING_OPTIONS_SCHEMA_VERSION;
  if (normalized.version !== BINDING_OPTIONS_SCHEMA_VERSION) {
    const version = typeof normalized.version === "object" ? "non-scalar" : normalized.version;
    throw new RangeError(
      `Unsupported binding options schema version \`${version}\`; expected ${BINDING_OPTIONS_SCHEMA_VERSION}.`,
    );
  }
  normalized.runtime_policy ??= "deterministic";
  if (normalized.runtime_policy !== "deterministic") {
    throw new RangeError(
      "bindingOptions.runtime_policy must be `deterministic` for @mermanjs/node.",
    );
  }
  normalized.resources ??= Object.create(null);
  if (!isPlainObject(normalized.resources)) {
    throw new TypeError("bindingOptions.resources must be a plain object.");
  }
  normalized.resources.profile ??= "interactive";
  if (!RESOURCE_PROFILES.has(normalized.resources.profile)) {
    const profile = typeof normalized.resources.profile === "object"
      ? "non-scalar"
      : normalized.resources.profile;
    throw new RangeError(`Unknown resource profile \`${profile}\`.`);
  }
  if (normalized.environment !== undefined) {
    if (!isPlainObject(normalized.environment)) {
      throw new TypeError("bindingOptions.environment must be a plain object.");
    }
    if (
      normalized.environment.text_measurement !== undefined &&
      normalized.environment.text_measurement !== null &&
      normalized.environment.text_measurement !== "deterministic"
    ) {
      throw new RangeError(
        "bindingOptions.environment.text_measurement must be `deterministic` or null.",
      );
    }
  }
  return normalized;
}

export class MermanEngine {
  #candidateTransport;
  #directSvg;
  #executeWasmSvgResponseSync;
  #disposePromise = null;
  #executor;
  #metadataIds;
  #operationIds;
  #runtimeCatalog;
  #transport;

  constructor(
    constructionToken, transport, runtimeCatalog, queueOptions,
    directSvg, executeWasmSvgResponseSync = undefined,
  ) {
    if (constructionToken !== MERMAN_ENGINE_CONSTRUCTION_TOKEN) {
      throw new MermanInvalidTransportError(
        "MermanEngine instances must be created with createNodeEngine().",
      );
    }
    this.#transport = transport;
    this.#candidateTransport = isCandidateEngineTransport(transport) ? transport : null;
    this.#directSvg = directSvg;
    this.#executeWasmSvgResponseSync = executeWasmSvgResponseSync;
    this.#runtimeCatalog = runtimeCatalog;
    this.#metadataIds = new Set(
      runtimeCatalog.metadata_ids.filter((id) => METADATA_SPEC_BY_ID.has(id)),
    );
    this.#operationIds = new Set(runtimeCatalog.capabilities.operation_ids);
    this.#executor = new BoundedExecutor(queueOptions);
  }

  get queueState() {
    return this.#executor.snapshot;
  }

  get runtimeCatalog() {
    return structuredClone(this.#runtimeCatalog);
  }

  async renderSvg(source, options = {}) {
    const requestOptions = readSvgRequestOptions(options, this.#candidateTransport?.executeSvgTyped, true);
    const { signal: callerSignal, timeoutMs } = requestOptions;
    const typed = tryPrepareTypedSvgOptions(requestOptions, source);
    if (typed) {
      this.#executor.assertOpen();
      const signal = normalizeOperationSignal(callerSignal);
      const args = prepareTypedSvg(source, typed, timeoutMs, signal);
      return this.#submitOperation(
        (forwarded) => this.#transport.executeSvgTyped(...args, forwarded),
        SVG_EXPECTATION,
        { signal, timeoutMs, includeMetadata: false, directResponse: true },
      );
    }
    const { optionsJson, diagramId } = encodeSvgRequestOptions(requestOptions);
    return this.#execute(
      { operationId: "svg", source, optionsJson },
      { signal: callerSignal, timeoutMs },
      false,
      diagramId,
    );
  }

  renderSvgSync(source, options = {}) {
    return this.#renderSvgSync(source, options, false, "renderSvgSync");
  }

  renderSvgBufferSync(source, options = {}) {
    return this.#renderSvgSync(source, options, true, "renderSvgBufferSync");
  }

  #renderSvgSync(source, options, buffer, method) {
    this.#executor.assertSyncAvailable(method);
    const typedMethod = buffer ? "executeSvgBufferTypedSync" : "executeSvgTypedSync";
    const requestOptions = readSvgRequestOptions(options, this.#candidateTransport?.[typedMethod]);
    const { timeoutMs } = requestOptions;
    const typed = tryPrepareTypedSvgOptions(requestOptions, source);
    if (typed) {
      const args = prepareTypedSvg(source, typed, timeoutMs);
      this.#executor.assertSyncAvailable(method);
      return this.#invokeDirect(() => this.#transport[typedMethod](...args), timeoutMs, buffer);
    }
    const { optionsJson, diagramId } = encodeSvgRequestOptions(requestOptions);
    const request = { operationId: "svg", source, optionsJson };
    if (buffer && this.#candidateTransport?.executeSvgBufferSync) {
      const prepared = prepareOperationRequest(request, { timeoutMs, directSvg: true });
      if (diagramId !== undefined) prepareSvgDiagramId(prepared, diagramId, timeoutMs, false);
      const payload = prepareDirectOperationOptions(prepared, timeoutMs, SVG_REQUEST_FRAME_BYTES);
      this.#executor.assertSyncAvailable(method);
      return this.#invokeDirect(
        () => this.#transport.executeSvgBufferSync(source, payload, timeoutMs), timeoutMs, true,
      );
    }
    const svg = this.#executeSync(request, { timeoutMs }, false, diagramId, method);
    return buffer ? Buffer.from(svg, "utf8") : svg;
  }

  #invokeDirect(invoke, timeoutMs, buffer = false, expectation = SVG_EXPECTATION) {
    let response;
    try {
      response = invoke();
    } catch (cause) {
      throw decodeWireInvocationError(cause, "Merman operation");
    }
    return this.#decodeOperationResponse(response, expectation, {
      includeMetadata: false, directResponse: true, timeoutMs, buffer,
    });
  }

  warmup() {
    this.#executor.assertSyncAvailable("warmup");
    const warmup = this.#candidateMethod("warmupEngine");
    try {
      warmup();
    } catch (cause) {
      throw decodeWireInvocationError(cause, "Merman renderer warmup");
    }
  }

  prepare(source) {
    this.#executor.assertSyncAvailable("prepare");
    validateSvgSource(source);
    const prepare = this.#candidateMethod("prepareSource");
    let handle;
    try {
      handle = prepare(source);
    } catch (cause) {
      throw decodeWireInvocationError(cause, "Merman source preparation");
    }
    const render = (options, buffer) => {
      if (!handle) throw new MermanDisposedError();
      const method = buffer ? "renderSvgBufferTypedSync" : "renderSvgTypedSync";
      const requestOptions = readSvgRequestOptions(options, handle[method]);
      const { timeoutMs } = requestOptions;
      validateOperationTimeout(timeoutMs);
      if (!handle) throw new MermanDisposedError();
      const typed = tryPrepareTypedSvgOptions(requestOptions, "");
      if (typed && typed.backend === undefined) {
        prepareTypedSvg("", typed, timeoutMs);
        return this.#invokeDirect(
          () => handle[method](typed.diagramId, timeoutMs, typed.profile), timeoutMs, buffer,
        );
      }
      const { optionsJson, diagramId } = encodeSvgRequestOptions(requestOptions);
      const prepared = { request: { operation_id: "svg" }, value: { optionsJson }, sourceByteBound: 0 };
      if (diagramId !== undefined) prepareSvgDiagramId(prepared, diagramId, timeoutMs, false);
      const payload = prepareDirectOperationOptions(prepared, timeoutMs, SVG_REQUEST_FRAME_BYTES);
      if (!handle) throw new MermanDisposedError();
      if (buffer && typeof handle.renderSvgBufferSync === "function") {
        return this.#invokeDirect(() => handle.renderSvgBufferSync(payload, timeoutMs), timeoutMs, true);
      }
      const svg = this.#invokeDirect(() => handle.renderSvgSync(payload, timeoutMs), timeoutMs);
      return buffer ? Buffer.from(svg, "utf8") : svg;
    };
    const renderDrawList = (options, binary) => {
      if (!handle) throw new MermanDisposedError();
      const method = binary ? "drawListBinarySync" : "drawListJsonSync";
      if (!this.#operationIds.has("draw-list-json") || typeof handle[method] !== "function") {
        throw new MermanOperationError({
          code: 7, code_name: "MERMAN_UNSUPPORTED_OPERATION", kind: "missing-capability",
          capability_id: "draw-list",
          message: binary
            ? "This Node producer lacks prepared binary DrawList support. Upgrade the producer or use drawListJsonSync()."
            : "This Node producer lacks prepared DrawList support. Upgrade the producer or use drawListJsonSync().",
        });
      }
      if (options.diagramId !== undefined) {
        throw new TypeError("diagramId is only supported by renderSvg() and renderSvgSync().");
      }
      const { timeoutMs } = options;
      validateOperationTimeout(timeoutMs);
      const optionsJson = encodeRequestOptions(options);
      const prepared = { request: { operation_id: "draw-list-json" }, value: { optionsJson }, sourceByteBound: 0 };
      const payload = prepareDirectOperationOptions(prepared, timeoutMs, DRAW_LIST_REQUEST_FRAME_BYTES);
      if (!handle) throw new MermanDisposedError();
      return this.#invokeDirect(
        () => handle[method](payload, timeoutMs), timeoutMs, binary, DRAW_LIST_EXPECTATION,
      );
    };
    const dispose = () => {
      const owned = handle;
      handle = null;
      try {
        owned?.dispose();
      } finally {
        owned?.free?.();
      }
    };
    return Object.freeze({
      renderSvgSync: (options = {}) => render(options, false),
      renderSvgBufferSync: (options = {}) => render(options, true),
      drawListJsonSync: (options = {}) => renderDrawList(options, false),
      drawListBinarySync: (options = {}) => renderDrawList(options, true),
      dispose,
      [Symbol.dispose]: dispose,
    });
  }

  #candidateMethod(method) {
    const execute = this.#candidateTransport?.[method];
    if (typeof execute !== "function") {
      throw new MermanInvalidTransportError(`This Merman candidate does not implement ${method}().`);
    }
    return execute;
  }

  renderBatchSync(requests) {
    this.#executor.assertSyncAvailable("renderBatchSync");
    const batch = prepareSvgBatch(requests);
    this.#executor.assertSyncAvailable("renderBatchSync");
    return this.#decodeBatch(this.#invokeBatch(this.#candidateMethod("executeBatchSync"), batch), batch);
  }

  async renderBatch(requests, { signal: callerSignal } = {}) {
    this.#executor.assertOpen();
    const signal = normalizeOperationSignal(callerSignal);
    if (signal?.aborted) throw abortError();
    const batch = prepareSvgBatch(requests);
    const asyncExecute = this.#candidateTransport?.executeBatch;
    const execute = asyncExecute ?? this.#candidateMethod("executeBatchSync");
    return this.#executor.submit(async () => {
      if (signal?.aborted) throw abortError();
      const result = await executeTransportOperation(
        (forwarded) => this.#invokeBatch(execute, batch, asyncExecute ? forwarded : undefined), signal,
      ).catch((cause) => { throw decodeWireInvocationError(cause, "Merman SVG batch"); });
      return this.#decodeBatch(result, batch, asyncExecute ? signal : undefined);
    }, { signal });
  }

  #invokeBatch(execute, batch, signal) {
    try {
      return execute(batch.payloads, signal);
    } catch (cause) {
      throw decodeWireInvocationError(cause, "Merman SVG batch");
    }
  }

  #decodeBatch(response, { items, payloads }, signal) {
    if (!Array.isArray(response)) {
      this.#decodeOperationResponse(response, SVG_EXPECTATION, {
        includeMetadata: false, directResponse: true, signal,
      });
    }
    if (!Array.isArray(response) || response.length !== payloads.length) {
      throw new MermanInvalidTransportError("The SVG batch returned an invalid result count.");
    }
    return items.map((item) => {
      if (item.error) return { ok: false, error: item.error };
      try {
        const svg = this.#decodeOperationResponse(response[item.index], SVG_EXPECTATION, {
          includeMetadata: false, directResponse: true, signal, timeoutMs: item.timeoutMs,
        });
        return { ok: true, svg };
      } catch (error) {
        if (!(error instanceof MermanOperationError)) throw error;
        return { ok: false, error };
      }
    });
  }

  async svgPlanJson(source, options = {}) {
    return this.#execute(
      { operationId: "svg-plan-json", source, optionsJson: encodeRequestOptions(options) },
      { signal: options.signal, timeoutMs: options.timeoutMs },
      false,
      options.diagramId,
    );
  }

  svgPlanJsonSync(source, options = {}) {
    this.#executor.assertSyncAvailable("svgPlanJsonSync");
    return this.#executeSync(
      { operationId: "svg-plan-json", source, optionsJson: encodeRequestOptions(options) },
      { timeoutMs: options.timeoutMs },
      false,
      options.diagramId,
      "svgPlanJsonSync",
    );
  }

  async drawListJson(source, options = {}) {
    return this.#execute(
      { operationId: "draw-list-json", source, optionsJson: encodeRequestOptions(options) },
      { signal: options.signal, timeoutMs: options.timeoutMs },
      false,
      options.diagramId,
    );
  }

  drawListJsonSync(source, options = {}) {
    this.#executor.assertSyncAvailable("drawListJsonSync");
    return this.#executeSync(
      { operationId: "draw-list-json", source, optionsJson: encodeRequestOptions(options) },
      { timeoutMs: options.timeoutMs },
      false,
      options.diagramId,
      "drawListJsonSync",
    );
  }

  async drawListBinary(source, options = {}) {
    this.#executor.assertOpen();
    const signal = normalizeOperationSignal(options.signal);
    const { execute, payload, expectation, timeoutMs } = this.#binaryRequest(
      "executeDrawListBinary", source, options, signal,
    );
    return this.#submitOperation((forwarded) => execute(payload, forwarded, timeoutMs), expectation, {
      includeMetadata: false, directResponse: true, buffer: true, signal, timeoutMs,
    });
  }

  drawListBinarySync(source, options = {}) {
    this.#executor.assertSyncAvailable("drawListBinarySync");
    const { execute, payload, expectation, timeoutMs } = this.#binaryRequest(
      "executeDrawListBinarySync", source, options,
    );
    this.#executor.assertSyncAvailable("drawListBinarySync");
    return this.#invokeDirect(() => execute(payload, timeoutMs), timeoutMs, true, expectation);
  }

  #binaryRequest(method, source, options, signal) {
    const execute = this.#candidateTransport?.[method];
    if (!this.#operationIds.has("draw-list-json") || typeof execute !== "function") {
      throw new MermanOperationError({
        code: 7, code_name: "MERMAN_UNSUPPORTED_OPERATION", kind: "missing-capability",
        capability_id: "draw-list",
        message: "This Node producer lacks binary DrawList support. Upgrade the producer or use drawListJson().",
      });
    }
    if (options.diagramId !== undefined) {
      throw new TypeError("diagramId is only supported by renderSvg() and renderSvgSync().");
    }
    const { timeoutMs } = options;
    const prepared = prepareOperationRequest(
      { operationId: "draw-list-json", source, optionsJson: encodeRequestOptions(options) },
      { timeoutMs, directSvg: false },
    );
    if (signal?.aborted) throw abortError();
    return { execute, payload: operationRequestJson(prepared, false), expectation: prepared.expectation, timeoutMs };
  }

  async exportThemePreset(presetId, options = {}) {
    if (typeof presetId !== "string") {
      throw new TypeError("theme preset ID must be a string.");
    }
    return this.#executeThemeJson("export-theme-preset", presetId, options);
  }

  async resolveTheme(document, { appearance, auto_fix_contrast, expand, signal, timeoutMs } = {}) {
    if (typeof document !== "string" && !isPlainObject(document)) {
      throw new TypeError("theme document must be a plain object or JSON text.");
    }
    const source = encodeTransportJson(
      {
        document,
        ...(appearance === undefined ? {} : { appearance }),
        ...(auto_fix_contrast === undefined ? {} : { auto_fix_contrast }),
        ...(expand === undefined ? {} : { expand }),
      },
      "theme resolution request",
      THEME_REQUEST_LIMITS,
    );
    return this.#executeThemeJson("resolve-theme", source, { signal, timeoutMs });
  }

  async #executeThemeJson(operationId, source, options) {
    const json = await this.#execute({ operationId, source }, options, false);
    return parseTransportJsonText(json, "theme operation result", THEME_RESULT_LIMITS);
  }

  themeCatalog() {
    const { parsed } = this.#readMetadata("theme-catalog");
    if (parsed?.schema_version !== 2) {
      throw new MermanInvalidTransportError("Merman transport returned an unsupported theme catalog schema.");
    }
    return parsed;
  }

  metadataJson(id) {
    return this.#readMetadata(id).json;
  }

  #readMetadata(id) {
    this.#executor.assertOpen();
    if (typeof id !== "string" || id.length === 0) {
      throw new TypeError("metadata id must be a non-empty string.");
    }
    if (!this.#metadataIds.has(id)) {
      throw new RangeError(
        `metadata id \`${id}\` is not callable through this SDK and artifact contract.`,
      );
    }
    let json;
    try {
      json = this.#transport.metadataJson(id);
    } catch (cause) {
      throw decodeWireInvocationError(cause, `Merman metadata \`${id}\``);
    }
    const parsed = parseTransportJsonText(
      json,
      `metadata \`${id}\``,
      NODE_TRANSPORT_LIMITS.metadata,
    );
    return { json, parsed };
  }

  executeOperation(request, options = {}) {
    return this.#execute(request, options, true);
  }

  #execute(request, options = {}, includeMetadata, diagramId) {
    try {
      const { timeoutMs } = options;
      this.#executor.assertOpen();
      const signal = normalizeOperationSignal(options.signal);
      const directSvg = this.#usesDirectSvg(request, includeMetadata);
      const directDrawList = this.#usesDirectDrawList(request, includeMetadata, false);
      const directData = directSvg || directDrawList;
      const prepared = prepareOperationRequest(request, { timeoutMs, directSvg: directData });
      const { expectation } = prepared;
      if (signal?.aborted) return Promise.reject(abortError());
      const useTypedId = diagramId !== undefined && prepareSvgDiagramId(
        prepared, diagramId, timeoutMs, directSvg && !!this.#transport.executeSvgWithId,
      );
      let execute;
      if (useTypedId) {
        execute = (forwarded) => this.#transport.executeSvgWithId(request.source, diagramId, forwarded, timeoutMs);
      } else if (directSvg) {
        const optionsJson = prepareDirectOperationOptions(prepared, timeoutMs, SVG_REQUEST_FRAME_BYTES);
        const { source } = prepared.request;
        execute = (forwarded) => this.#transport.executeSvg(source, optionsJson, forwarded, timeoutMs);
      } else if (directDrawList) {
        const optionsJson = prepareDirectOperationOptions(prepared, timeoutMs, DRAW_LIST_REQUEST_FRAME_BYTES);
        const { source } = prepared.request;
        execute = (forwarded) => this.#transport.executeDrawList(source, optionsJson, forwarded, timeoutMs);
      } else {
        const requestJson = operationRequestJson(prepared, includeMetadata);
        execute = (forwarded) => this.#transport.execute(requestJson, forwarded, timeoutMs);
      }
      return this.#submitOperation(execute, expectation, {
        includeMetadata, directResponse: directData, signal, timeoutMs,
      });
    } catch (error) {
      return Promise.reject(error);
    }
  }

  #submitOperation(execute, expectation, responseOptions) {
    const { signal } = responseOptions;
    return this.#executor.submit(async () => {
      if (signal?.aborted) throw abortError();
      let response;
      try {
        response = await executeTransportOperation(execute, signal);
      } catch (cause) {
        throw decodeWireInvocationError(cause, "Merman operation");
      }
      return this.#decodeOperationResponse(response, expectation, responseOptions);
    }, { signal });
  }

  executeOperationSync(request, options = {}) {
    this.#executor.assertSyncAvailable("executeOperationSync");
    return this.#executeSync(request, options, true, undefined, "executeOperationSync");
  }

  #executeSync(request, { timeoutMs } = {}, includeMetadata, diagramId, syncMethod = "executeOperationSync") {
    const directSvg = this.#usesDirectSvg(request, includeMetadata);
    const directDrawList = this.#usesDirectDrawList(request, includeMetadata, true);
    const directData = directSvg || directDrawList;
    const prepared = prepareOperationRequest(request, { timeoutMs, directSvg: directData });
    const useTypedId = diagramId !== undefined && prepareSvgDiagramId(
      prepared, diagramId, timeoutMs, directSvg && !!this.#transport.executeSvgWithIdSync,
    );
    let payload = diagramId;
    if (!useTypedId) {
      payload = directSvg
        ? prepareDirectOperationOptions(prepared, timeoutMs, SVG_REQUEST_FRAME_BYTES)
        : directDrawList
          ? prepareDirectOperationOptions(prepared, timeoutMs, DRAW_LIST_REQUEST_FRAME_BYTES)
          : operationRequestJson(prepared, includeMetadata);
    }
    this.#executor.assertSyncAvailable(syncMethod);
    const wasmSvgResponse = this.#executeWasmSvgResponseSync !== undefined &&
      !includeMetadata && prepared.expectation.operation_id === "svg";
    let response;
    try {
      if (directSvg) {
        response = useTypedId
          ? this.#transport.executeSvgWithIdSync(request.source, payload, timeoutMs)
          : this.#transport.executeSvgSync(request.source, payload, timeoutMs);
      } else if (directDrawList) {
        response = this.#transport.executeDrawListSync(request.source, payload, timeoutMs);
      } else if (wasmSvgResponse) {
        response = this.#executeWasmSvgResponseSync(payload, timeoutMs);
      } else {
        response = this.#transport.executeSync(payload, timeoutMs);
      }
    } catch (cause) {
      throw decodeWireInvocationError(cause, "Merman operation");
    }
    return this.#decodeOperationResponse(response, prepared.expectation, {
      includeMetadata,
      directResponse: directData || wasmSvgResponse,
      timeoutMs,
    });
  }

  #usesDirectSvg(request, includeMetadata) {
    return this.#directSvg && !includeMetadata && request.operationId === "svg";
  }

  #usesDirectDrawList(request, includeMetadata, sync) {
    return this.#directSvg &&
      !includeMetadata &&
      request.operationId === "draw-list-json" &&
      Boolean(sync ? this.#transport.executeDrawListSync : this.#transport.executeDrawList);
  }

  #decodeOperationResponse(response, expectation, { includeMetadata, directResponse, signal, timeoutMs, buffer }) {
    if (directResponse) {
      if (buffer ? Buffer.isBuffer(response) : typeof response === "string") return response;
      if (response === null || typeof response !== "object" || !Object.hasOwn(response, "errorJson")) {
        const label = expectation.operation_id === "svg" ? "SVG" : "DrawList";
        throw new MermanInvalidTransportError(`The direct ${label} operation returned an invalid result.`);
      }
      response = response.errorJson;
    }
    return decodeWireResponse(response, expectation, {
      includeMetadata,
      requireError: directResponse,
      allowedCancellationReasons: invocationCancellationReasons(signal, timeoutMs),
      requireUnavailable: !this.#operationIds.has(expectation.operation_id),
      availableCapabilityIds: this.#runtimeCatalog.capabilities.capability_ids,
    });
  }

  dispose() {
    if (this.#disposePromise) return this.#disposePromise;
    this.#disposePromise = this.#executor.dispose().then(async () => {
      await this.#transport.dispose?.();
    });
    return this.#disposePromise;
  }

  [Symbol.dispose]() {
    // Synchronous resource management starts disposal without awaiting in-flight work.
    // dispose() and async disposal still expose the same promise and its result.
    void this.dispose().catch(() => {});
  }

  [Symbol.asyncDispose]() {
    return this.dispose();
  }
}

const SVG_FIELDS = { profile: SVG_PROFILES };
const LAYOUT_FIELDS = { backend: SVG_LAYOUT_BACKENDS, prefer_shoal: new Set([true, false]) };
const EMPTY_FIELDS = Object.freeze(Object.create(null));

function readSvgRequestOptions(value, typedMethod, asyncRequest = false) {
  const { options, optionsJson, diagramId, svg, layout, timeoutMs } = value;
  const signal = asyncRequest ? value.signal : undefined;
  const { profile } = readSvgShorthand(svg, "svg", SVG_FIELDS);
  const { backend: selectedBackend, prefer_shoal } = readSvgShorthand(layout, "layout", LAYOUT_FIELDS);
  const backend = selectedBackend === "cytoscape" ? "cose-bilkent" : selectedBackend;
  if ((profile !== undefined || backend !== undefined || prefer_shoal !== undefined) &&
      (options !== undefined || optionsJson !== undefined)) {
    throw new TypeError("SVG shorthand cannot be used together with options or optionsJson.");
  }
  const typed = typeof typedMethod === "function" &&
    optionsJson === undefined &&
    prefer_shoal === undefined &&
    !types.isProxy(value) &&
    Object.keys(value).every((key) => SVG_TYPED_REQUEST_FIELDS.has(key));
  return {
    options, optionsJson, diagramId, profile, backend, prefer_shoal,
    signal,
    timeoutMs,
    typed,
  };
}

function readSvgShorthand(value, group, fields) {
  if (value === undefined) return EMPTY_FIELDS;
  const result = Object.create(null);
  if (!isPlainObject(value)) throw new TypeError(group + " must be a plain object.");
  for (const key of Reflect.ownKeys(value)) {
    if (!Object.hasOwn(fields, key)) {
      throw new TypeError(group + " must be a plain object accepting only " + Object.keys(fields).join(", ") + ".");
    }
    const descriptor = Object.getOwnPropertyDescriptor(value, key);
    if (!descriptor?.enumerable || !Object.hasOwn(descriptor, "value")) {
      throw new TypeError(group + "." + key + " must be an enumerable data property.");
    }
    if (descriptor.value === undefined) continue;
    if (!fields[key].has(descriptor.value)) {
      throw new TypeError("Invalid " + group + "." + key + ". Expected " + [...fields[key]].join(", ") + ".");
    }
    result[key] = descriptor.value;
  }
  return result;
}

// Inspect only ordinary own data properties. Proxies go straight to the wire
// snapshot so that a failed fast path cannot observe their traps twice.
function typedFields(value, allowed) {
  if (types.isProxy(value) || !isPlainObject(value)) return null;
  const fields = Object.create(null);
  for (const key of Reflect.ownKeys(value)) {
    if (!allowed.includes(key)) return null;
    const descriptor = Object.getOwnPropertyDescriptor(value, key);
    if (!descriptor?.enumerable || !Object.hasOwn(descriptor, "value") || descriptor.value == null) return null;
    fields[key] = descriptor.value;
  }
  return fields;
}

function tryPrepareTypedSvgOptions(request, source) {
  if (!request.typed) return null;
  if (request.options === undefined) return request;
  if (request.diagramId !== undefined || typeof source !== "string" || source.length > DIRECT_SVG_SOURCE_UNIT_BOUND) return null;
  const options = typedFields(request.options, ["version", "svg", "layout"]);
  if (!options || (options.version !== undefined && options.version !== 4)) return null;
  const svg = options.svg === undefined ? EMPTY_FIELDS : typedFields(options.svg, ["profile", "diagram_id"]);
  const layout = options.layout === undefined ? EMPTY_FIELDS : typedFields(options.layout, ["backend"]);
  if (!svg || !layout) return null;
  const { profile, diagram_id: diagramId } = svg;
  const { backend } = layout;
  if ((profile !== undefined && !SVG_PROFILES.has(profile)) ||
      (backend !== undefined && !SVG_LAYOUT_BACKENDS.has(backend))) return null;
  // Preserve the original keys (including version and backend aliases) for exact
  // byte accounting and Unicode error precedence near either wire budget.
  if (diagramId !== undefined && (typeof diagramId !== "string" || !diagramId.isWellFormed() ||
      128 + diagramId.length * 6 > NODE_TRANSPORT_FIELD_LIMITS.options_json_utf8_bytes)) return null;
  return { diagramId, profile, backend: backend === "cytoscape" ? "cose-bilkent" : backend };
}

function encodeSvgRequestOptions(request) {
  const { diagramId, profile, backend, prefer_shoal } = request;
  if (profile === undefined && backend === undefined && prefer_shoal === undefined) {
    return { optionsJson: encodeRequestOptions(request), diagramId };
  }
  if (diagramId !== undefined && typeof diagramId !== "string") {
    throw new TypeError("diagramId must be a string when provided.");
  }
  if (diagramId !== undefined) {
    assertUtf8Field(diagramId, "operation request diagramId", NODE_TRANSPORT_FIELD_LIMITS.options_json_utf8_bytes);
  }
  const options = Object.create(null);
  if (diagramId !== undefined || profile !== undefined) {
    options.svg = Object.create(null);
    if (diagramId !== undefined) options.svg.diagram_id = diagramId;
    if (profile !== undefined) options.svg.profile = profile;
  }
  if (backend !== undefined || prefer_shoal !== undefined) {
    options.layout = Object.create(null);
    if (backend !== undefined) options.layout.backend = backend;
    if (prefer_shoal !== undefined) options.layout.prefer_shoal = prefer_shoal;
  }
  return { optionsJson: encodeRequestOptions({ options }) };
}

function validateSvgSource(source) {
  if (typeof source !== "string") throw new TypeError("source must be a string.");
  if (source.length <= NODE_TRANSPORT_FIELD_LIMITS.source_utf8_bytes / 3 && source.isWellFormed()) return;
  assertUtf8Field(source, "operation request source", NODE_TRANSPORT_FIELD_LIMITS.source_utf8_bytes);
}

function prepareTypedSvg(source, request, timeoutMs, signal) {
  const { diagramId, profile, backend } = request;
  const sourceBytes = measureDirectOperationSource(source);
  validateOperationTimeout(timeoutMs);
  if (signal?.aborted) throw abortError();
  if (diagramId !== undefined && typeof diagramId !== "string") {
    throw new TypeError("diagramId must be a string when provided.");
  }
  validateTypedSvgFraming(sourceBytes, request, timeoutMs);
  return [source, diagramId, timeoutMs, backend, profile];
}

function validateTypedSvgFraming(sourceBytes, { diagramId, profile, backend }, timeoutMs) {
  const requestLimit = NODE_TRANSPORT_LIMITS.request.max_utf8_bytes;
  const frame = directSvgFrameBytes(sourceBytes, timeoutMs);
  if (diagramId === undefined && profile === undefined && backend === undefined) {
    if (frame > requestLimit) {
      addJsonEnvelopeBytes({ label: "operation request", max: requestLimit, used: 0 }, frame);
    }
    return;
  }
  const optionsLimit = NODE_TRANSPORT_FIELD_LIMITS.options_json_utf8_bytes;
  const optionsBound = 128 + (diagramId?.length ?? 0) * 6;
  if (optionsBound <= optionsLimit && frame + SVG_OPTIONS_FRAME_BYTES + 2 * optionsBound <= requestLimit) {
    if (diagramId !== undefined && !diagramId.isWellFormed()) {
      assertUtf8Field(diagramId, "operation request diagramId", optionsLimit);
    }
    return;
  }
  const svgFields = [];
  if (diagramId !== undefined) svgFields.push('"diagram_id":""');
  if (profile !== undefined) svgFields.push(`"profile":"${profile}"`);
  const groups = [];
  if (svgFields.length) groups.push(`"svg":{${svgFields.join(",")}}`);
  if (backend !== undefined) groups.push(`"layout":{"backend":"${backend}"}`);
  const optionsFrame = `{${groups.join(",")}}`;
  const optionsQuotes = optionsFrame.match(/"/g).length;
  const id = diagramId === undefined ? { escaped: 0, nested: 0 } : nestedJsonStringFieldBytes(
    diagramId, "operation request diagramId.svg.diagram_id", optionsLimit,
  );
  const optionsBudget = {
    label: profile === undefined && backend === undefined ? "operation request diagramId" : "operation request options",
    max: optionsLimit, used: 0,
  };
  addJsonEnvelopeBytes(optionsBudget, optionsFrame.length + id.escaped);
  addJsonEnvelopeBytes(
    { label: "operation request", max: requestLimit, used: 0 },
    frame + SVG_OPTIONS_FRAME_BYTES + optionsFrame.length + optionsQuotes + id.nested,
  );
}

function prepareSvgBatch(requests) {
  if (!Array.isArray(requests)) throw new TypeError("SVG batch requests must be an array.");
  const count = requests.length;
  if (count > MAX_SVG_BATCH_ITEMS) {
    throw new MermanInvalidTransportError(`Merman transport SVG batch exceeds the ${MAX_SVG_BATCH_ITEMS}-item limit.`);
  }
  const budget = { label: "SVG batch aggregate request", max: NODE_TRANSPORT_LIMITS.request.max_utf8_bytes, used: 0 };
  const payloads = [];
  const items = [];
  for (let index = 0; index < count; index += 1) {
    let payload;
    let timeoutMs;
    try {
      const item = Object.getOwnPropertyDescriptor(requests, String(index))?.value;
      if (!isPlainObject(item)) throw new TypeError(`SVG batch request ${index} must be a plain object.`);
      const { source, options = {} } = item;
      const requestOptions = readSvgRequestOptions(options, undefined, true);
      if (requestOptions.signal != null) throw new TypeError("Pass the AbortSignal to renderBatch(), not to a request.");
      timeoutMs = requestOptions.timeoutMs;
      const { optionsJson, diagramId } = encodeSvgRequestOptions(requestOptions);
      const request = { operationId: "svg", source, optionsJson };
      const prepared = prepareOperationRequest(request, { timeoutMs, directSvg: false });
      if (diagramId !== undefined) prepareSvgDiagramId(prepared, diagramId, timeoutMs, false);
      payload = operationRequestJson(prepared, false);
    } catch (error) {
      items.push({ error: error instanceof Error ? error : new TypeError("Invalid SVG batch request.", { cause: error }) });
      continue;
    }
    addJsonEnvelopeBytes(budget, Buffer.byteLength(payload, "utf8"));
    items.push({ index: payloads.length, timeoutMs });
    payloads.push(payload);
  }
  return { payloads, items };
}

function encodeRequestOptions({ options, optionsJson, diagramId }) {
  if (options === undefined) return optionsJson;
  if (optionsJson !== undefined) {
    throw new TypeError("options and optionsJson cannot be used together.");
  }
  if (diagramId !== undefined) {
    throw new TypeError("Use options.svg.diagram_id when supplying options with an SVG ID.");
  }
  // The encoder checks a Proxy's prototype during its single snapshot.
  if (Array.isArray(options) || (!types.isProxy(options) && !isPlainObject(options))) {
    throw new TypeError("options must be a plain object.");
  }
  return encodeOperationOptions(options);
}

function invocationCancellationReasons(signal, timeoutMs) {
  const reasons = [];
  if (signal?.aborted) reasons.push("requested");
  if (timeoutMs !== undefined) reasons.push("deadline_exceeded");
  return reasons;
}

function validateOperationTimeout(timeoutMs) {
  if (timeoutMs !== undefined &&
      (!Number.isSafeInteger(timeoutMs) || timeoutMs < 0 || timeoutMs > MAX_OPERATION_TIMEOUT_MS)) {
    throw new RangeError(
      `operation timeoutMs must be an integer from 0 through ${MAX_OPERATION_TIMEOUT_MS}.`,
    );
  }
}

function measureDirectOperationSource(source) {
  if (typeof source !== "string") throw new TypeError("source must be a string.");
  if (source.length <= DIRECT_SVG_SOURCE_UNIT_BOUND && source.isWellFormed()) {
    return source.length * 6;
  }
  return jsonStringFieldBytes(source, "operation request source", NODE_TRANSPORT_FIELD_LIMITS.source_utf8_bytes);
}

function prepareOperationRequest(value, { timeoutMs, directSvg }) {
  if (!isPlainObject(value)) throw new TypeError("operation request must be a plain object.");
  for (const field of Object.keys(value)) {
    if (!OPERATION_REQUEST_FIELDS.has(field)) {
      throw new TypeError(`unknown operation request field \`${field}\`.`);
    }
  }
  const operationId = value.operationId;
  const source = value.source;
  const uri = value.uri === undefined ? null : value.uri;
  if (typeof operationId !== "string" || operationId.length === 0) {
    throw new TypeError("operationId must be a non-empty string.");
  }
  if (!OPERATION_EXPECTATION_BY_ID.has(operationId)) {
    throw new RangeError(
      `operation id \`${operationId}\` is not callable through this SDK version.`,
    );
  }
  const expectation = OPERATION_EXPECTATION_BY_ID.get(operationId);
  if (typeof source !== "string") throw new TypeError("source must be a string.");
  if (uri !== null && typeof uri !== "string") throw new TypeError("uri must be a string or null.");
  const normalizedUri = uri === "" ? null : uri;
  if (expectation.requires_uri && normalizedUri === null) {
    throw new TypeError(`operation \`${operationId}\` requires a non-empty uri.`);
  }
  if (!expectation.requires_uri && normalizedUri !== null) {
    throw new TypeError(`operation \`${operationId}\` does not accept a uri.`);
  }
  assertUtf8Field(
    operationId,
    "operation request operationId",
    NODE_TRANSPORT_FIELD_LIMITS.operation_id_utf8_bytes,
  );
  const sourceByteBound = directSvg
    ? measureDirectOperationSource(source)
    : assertUtf8Field(source, "operation request source", NODE_TRANSPORT_FIELD_LIMITS.source_utf8_bytes);
  if (normalizedUri !== null) {
    assertUtf8Field(
      normalizedUri,
      "operation request uri",
      NODE_TRANSPORT_FIELD_LIMITS.uri_utf8_bytes,
    );
  }
  const request = {
    operation_id: operationId,
    source,
    uri: normalizedUri,
  };
  validateOperationTimeout(timeoutMs);
  if (timeoutMs !== undefined) {
    request.operation_control = { timeout_ms: timeoutMs };
  }
  return { expectation, request, value, sourceByteBound, diagramIdOptionsJson: undefined };
}

function operationOptionsJsonBytes(optionsJson, alreadyEncoded, countJsonEscapes = false) {
  if (!alreadyEncoded) return validateOperationOptionsJson(optionsJson, countJsonEscapes);

  // The SDK already encoded and checked the binding options document.
  const measureField = countJsonEscapes ? jsonStringFieldBytes : assertUtf8Field;
  return measureField(
    optionsJson,
    "operation request optionsJson",
    NODE_TRANSPORT_FIELD_LIMITS.options_json_utf8_bytes,
  );
}

function operationRequestJson({ request, value, diagramIdOptionsJson }, includeMetadata) {
  if (!includeMetadata) request.include_metadata = false;
  const input = diagramIdOptionsJson ?? encodeRequestOptions(value);
  const encoded = encodedOptionsText(input);
  const optionsJson = encoded ?? input;
  if (optionsJson !== undefined) {
    operationOptionsJsonBytes(optionsJson, encoded !== undefined || diagramIdOptionsJson !== undefined);
    request.options_json = optionsJson;
  }
  return encodeTransportJson(request, "operation request", NODE_TRANSPORT_LIMITS.request);
}

function prepareDirectOperationOptions(
  { value, sourceByteBound, diagramIdOptionsJson },
  timeoutMs,
  baseFrameBytes,
) {
  // Match the former fixed request's byte budget without building or scanning the document.
  let requestByteBound = directOperationFrameBytes(baseFrameBytes, sourceByteBound, timeoutMs);
  const input = diagramIdOptionsJson ?? value.optionsJson;
  const encoded = encodedOptionsText(input);
  const optionsJson = encoded ?? input;
  if (optionsJson !== undefined) {
    const optionsBytes = operationOptionsJsonBytes(optionsJson, encoded !== undefined || diagramIdOptionsJson !== undefined, true);
    requestByteBound += SVG_OPTIONS_FRAME_BYTES + optionsBytes;
  }
  const max = NODE_TRANSPORT_LIMITS.request.max_utf8_bytes;
  if (requestByteBound > max) {
    throw new MermanInvalidTransportError(
      `Merman transport operation request exceeds the ${max}-byte wire limit.`,
    );
  }
  return optionsJson;
}

function directOperationFrameBytes(baseFrameBytes, sourceByteBound, timeoutMs) {
  const timeoutBytes = timeoutMs === undefined ? 0 : SVG_TIMEOUT_FRAME_BYTES + String(timeoutMs).length;
  return baseFrameBytes + sourceByteBound + timeoutBytes;
}

function directSvgFrameBytes(sourceByteBound, timeoutMs) {
  return directOperationFrameBytes(SVG_REQUEST_FRAME_BYTES, sourceByteBound, timeoutMs);
}

function prepareSvgDiagramId(prepared, diagramId, timeoutMs, typedTransport) {
  if (prepared.request.operation_id !== "svg") {
    throw new TypeError("diagramId is only supported by renderSvg() and renderSvgSync().");
  }
  if (typeof diagramId !== "string") throw new TypeError("diagramId must be a string when provided.");
  if (prepared.value.optionsJson !== undefined) {
    throw new TypeError("diagramId and optionsJson cannot be used together.");
  }

  // A UTF-16 unit needs at most six bytes in compact JSON, and enclosing that JSON as a
  // request field expands it by at most twice. Use the exact wire path near either limit.
  const optionsLimit = NODE_TRANSPORT_FIELD_LIMITS.options_json_utf8_bytes;
  const maxOptionsBytes = SVG_ID_OPTIONS_BYTES + diagramId.length * 6;
  if (typedTransport && maxOptionsBytes <= optionsLimit &&
      directSvgFrameBytes(prepared.sourceByteBound, timeoutMs) + SVG_OPTIONS_FRAME_BYTES + maxOptionsBytes * 2 <=
        NODE_TRANSPORT_LIMITS.request.max_utf8_bytes) {
    assertUtf8Field(diagramId, "operation request diagramId", optionsLimit);
    return true;
  }

  try {
    prepared.diagramIdOptionsJson = encodeTransportJson(
      { svg: { diagram_id: diagramId } }, "operation request diagramId", NODE_TRANSPORT_LIMITS.binding_options,
    );
  } catch (error) {
    // The encoder can exhaust the document budget before reaching the end of the ID.
    // Give raw ID field and UTF-16 errors the same priority as the typed input path.
    assertUtf8Field(diagramId, "operation request diagramId.svg.diagram_id", optionsLimit);
    throw error;
  }
  return false;
}

async function executeTransportOperation(execute, signal) {
  if (!signal) return execute(undefined);

  // Forward into a private signal so the N-API bridge cannot replace a caller-owned `onabort`
  // handler while it installs its cooperative cancellation callback.
  const transportAbort = new AbortController();
  let transportReady = false;
  let pendingAbort = false;
  const forwardAbort = () => {
    if (transportReady) {
      transportAbort.abort(signal.reason);
    } else {
      pendingAbort = true;
    }
  };
  signal.addEventListener("abort", forwardAbort, { once: true });
  try {
    const operation = execute(transportAbort.signal);
    transportReady = true;
    if (pendingAbort || signal.aborted) transportAbort.abort(signal.reason);
    return await operation;
  } finally {
    signal.removeEventListener("abort", forwardAbort);
  }
}

function assertTransport(transport) {
  if (
    !transport ||
    typeof transport.execute !== "function" ||
    typeof transport.executeSync !== "function" ||
    typeof transport.runtimeCatalogJson !== "function" ||
    typeof transport.metadataJson !== "function"
  ) {
    throw new MermanInvalidTransportError(
      "Merman transport must provide runtimeCatalogJson(), metadataJson(), execute(), and executeSync().",
    );
  }
}

async function disposeUnusableTransport(transport) {
  try {
    await transport?.dispose?.();
  } catch {
    // Preserve the construction failure that made the transport unusable.
  }
}

export function validateRuntimeCatalog(value, { localLayout = null, candidate = null } = {}) {
  return validateParsedRuntimeCatalog(parseRuntimeCatalogJsonText(value), { localLayout, candidate });
}

function validateParsedRuntimeCatalog(catalog, { localLayout, candidate }) {
  if (!isPlainObject(catalog)) {
    throw new MermanInvalidTransportError("Merman transport returned an invalid runtime catalog.");
  }
  if (
    catalog.schema_version !== RUNTIME_CATALOG_SCHEMA_VERSION ||
    catalog.transport_api_version !== NODE_WIRE_CONTRACT.transport_api_version
  ) {
    throw new MermanInvalidTransportError("Merman transport returned an unsupported runtime catalog version.");
  }
  if (typeof catalog.package_version !== "string" || catalog.package_version.length === 0) {
    throw new MermanInvalidTransportError("Merman runtime catalog has an invalid package version.");
  }
  assertUtf8Field(
    catalog.package_version,
    "runtime catalog package_version",
    NODE_TRANSPORT_FIELD_LIMITS.package_version_utf8_bytes,
  );
  const optionsSchemaVersions = sortedUniquePositiveIntegers(
    catalog.options_schema_versions,
    "options_schema_versions",
  );
  if (!optionsSchemaVersions.includes(BINDING_OPTIONS_SCHEMA_VERSION)) {
    throw new MermanInvalidTransportError(
      `Merman runtime catalog does not advertise options schema ${BINDING_OPTIONS_SCHEMA_VERSION}.`,
    );
  }
  validatePayloadSchemas(catalog.payload_schemas);

  const capabilities = catalog.capabilities;
  const registry = catalog.registry;
  const resources = catalog.resources;
  if (!isPlainObject(capabilities) || !isPlainObject(registry) || !isPlainObject(resources)) {
    throw new MermanInvalidTransportError("Merman runtime catalog has invalid required sections.");
  }
  const capabilityIds = sortedUniqueStrings(capabilities.capability_ids, "capability_ids");
  const outputIds = sortedUniqueStrings(capabilities.output_ids, "output_ids");
  const operationIds = sortedUniqueStrings(capabilities.operation_ids, "operation_ids");
  const systemAdapterIds = sortedUniqueStrings(
    capabilities.system_adapter_ids,
    "system_adapter_ids",
  );
  if (!systemAdapterIds.every((id) => capabilityIds.includes(id))) {
    throw new MermanInvalidTransportError(
      "Merman runtime catalog contains invalid capability relations.",
    );
  }
  validateCapabilityImplications(capabilityIds);
  validateOperationRelations({ capabilityIds, operationIds, outputIds });
  const metadataIds = validateMetadataIds(catalog.metadata_ids, new Set(capabilityIds));
  validateKnownArtifactIdentity({
    candidate,
    capabilityIds,
    localLayout,
    metadataIds,
    operationIds,
    outputIds,
    systemAdapterIds,
  });
  const requiresSvgPipeline = capabilityIds.includes("svg") || operationIds.some((id) =>
    COMPILED_PREREQUISITES_BY_OPERATION_ID.get(id)?.includes("svg")
  );
  const textMeasurementProviderIds = validateTextMeasurement(capabilities.text_measurement, {
    requiresSvgPipeline,
  });
  validateKnownIds(
    textMeasurementProviderIds,
    NODE_WIRE_CONTRACT.artifact.text_measurement_provider_ids,
    (id) => TEXT_MEASUREMENT_PROVIDER_SPEC_BY_ID.has(id),
    "text measurement providers",
  );
  // A valid provider record may describe a future operation whose prerequisite is unknown to this
  // SDK. Preserve that additive discovery while requiring the known SVG closure when recognized.
  const usesSvgPipeline = requiresSvgPipeline || capabilities.text_measurement !== null;
  const optionGroupIds = validateOptionGroupIds(catalog, {
    capabilityIds: new Set(capabilityIds),
    usesSvgPipeline,
  });
  const constructorServices = validateConstructorServices(catalog, {
    textMeasurementProviderIds: new Set(textMeasurementProviderIds),
    usesSvgPipeline,
  });
  validateOutputContracts(catalog.output_contracts, outputIds);
  validateRegistry(registry);
  validateResources(resources, new Set(operationIds));
  const normalized = structuredClone(catalog);
  normalized.option_group_ids = optionGroupIds;
  normalized.constructor_service_ids = constructorServices.ids;
  normalized.constructor_service_contracts = constructorServices.contracts;
  return normalized;
}

function validateKnownArtifactIdentity({
  candidate,
  capabilityIds,
  localLayout,
  metadataIds,
  operationIds,
  outputIds,
  systemAdapterIds,
}) {
  const expected = nodeWireContract(
    localLayout, candidate === "node-wasm" ? "wasm" : "napi", capabilityIds,
  ).artifact;
  validateKnownIds(
    capabilityIds,
    expected.capability_ids,
    (id) => CAPABILITY_SPEC_BY_ID.has(id),
    "capabilities",
  );
  validateKnownIds(
    operationIds,
    expected.operation_ids,
    (id) => OPERATION_EXPECTATION_BY_ID.has(id),
    "operations",
  );
  validateKnownIds(
    metadataIds,
    expected.metadata_ids,
    (id) => METADATA_SPEC_BY_ID.has(id),
    "metadata IDs",
  );
  const knownOutputIds = new Set(
    BINDING_OPERATION_EXPECTATIONS
      .map((expectation) => expectation.output_id)
      .filter((id) => id !== null),
  );
  validateKnownIds(
    outputIds,
    expected.output_ids,
    (id) => knownOutputIds.has(id),
    "outputs",
  );
  validateKnownIds(
    systemAdapterIds,
    expected.system_adapter_ids,
    (id) => CAPABILITY_SPEC_BY_ID.has(id),
    "system adapters",
  );
}

function validateKnownIds(actual, expected, isKnown, label) {
  const actualKnown = actual.filter(isKnown);
  if (!sameOrderedStrings(actualKnown, expected)) {
    throw new MermanInvalidTransportError(
      `Merman runtime catalog known ${label} do not match the Node artifact contract.`,
    );
  }
}

function validatePayloadSchemas(value) {
  if (!Array.isArray(value)) {
    throw new MermanInvalidTransportError("Merman runtime catalog has invalid payload schemas.");
  }
  const ids = [];
  for (const schema of value) {
    if (
      !isPlainObject(schema) ||
      typeof schema.id !== "string" ||
      schema.id.length === 0 ||
      !positiveSafeInteger(schema.version)
    ) {
      throw new MermanInvalidTransportError(
        "Merman runtime catalog has an invalid payload schema.",
      );
    }
    ids.push(schema.id);
  }
  sortedUniqueStrings(ids, "payload_schemas.id");
  const actualKnownIds = ids.filter((id) => PAYLOAD_SCHEMA_SPEC_BY_ID.has(id));
  if (!sameStringSet(actualKnownIds, new Set(REQUIRED_PAYLOAD_SCHEMAS.keys()))) {
    throw new MermanInvalidTransportError(
      "Merman runtime catalog payload schemas do not match the Node transport exposure.",
    );
  }
  for (const [id, version] of REQUIRED_PAYLOAD_SCHEMAS) {
    const schema = value.find((candidate) => candidate.id === id);
    if (!schema || schema.version !== version) {
      throw new MermanInvalidTransportError(
        `Merman runtime catalog must advertise payload schema ${id} version ${version}.`,
      );
    }
  }
}

function validateOperationRelations({ capabilityIds, operationIds, outputIds }) {
  const capabilityIdSet = new Set(capabilityIds);
  const outputIdSet = new Set(outputIds);
  for (const id of operationIds) {
    const expectation = OPERATION_EXPECTATION_BY_ID.get(id);
    if (!expectation) continue;
    if (
      expectation.availability_capability_id !== null &&
      !capabilityIdSet.has(expectation.availability_capability_id)
    ) {
      throw new MermanInvalidTransportError(
        `Merman runtime catalog operation ${id} is missing its advertised capability.`,
      );
    }
    if (expectation.output_id !== null && !outputIdSet.has(expectation.output_id)) {
      throw new MermanInvalidTransportError(
        `Merman runtime catalog operation ${id} is missing its output contract.`,
      );
    }
  }
}

function validateCapabilityImplications(capabilityIds) {
  const capabilityIdSet = new Set(capabilityIds);
  for (const capabilityId of capabilityIds) {
    const spec = CAPABILITY_SPEC_BY_ID.get(capabilityId);
    if (spec === undefined) continue;
    for (const implicationId of spec.implication_ids) {
      if (!capabilityIdSet.has(implicationId)) {
        throw new MermanInvalidTransportError(
          `Merman runtime capability ${capabilityId} is missing implied capability ${implicationId}.`,
        );
      }
    }
  }
}

function validateMetadataIds(value, capabilityIds) {
  const ids = sortedUniqueStrings(value, "metadata_ids");
  for (const id of ids) {
    const spec = METADATA_SPEC_BY_ID.get(id);
    if (
      spec?.required_capability_id !== null &&
      spec?.required_capability_id !== undefined &&
      !capabilityIds.has(spec.required_capability_id)
    ) {
      throw new MermanInvalidTransportError(
        `Merman runtime metadata ${id} requires capability ${spec.required_capability_id}.`,
      );
    }
  }
  return ids;
}

function validateOptionGroupIds(catalog, { capabilityIds, usesSvgPipeline }) {
  if (!Object.hasOwn(catalog, "option_group_ids")) return [];
  const ids = sortedUniqueFieldIdentifiers(catalog.option_group_ids, "option_group_ids");
  const applicable = new Set();
  for (const spec of BINDING_OPTION_GROUP_SPECS) {
    if (
      spec.always_available ||
      (spec.requires_svg_pipeline && usesSvgPipeline) ||
      spec.any_capability_ids.some((id) => capabilityIds.has(id))
    ) {
      applicable.add(spec.id);
    }
  }

  const knownIds = ids.filter((id) => OPTION_GROUP_SPEC_BY_ID.has(id));
  if (
    !knownIds.every((id) => applicable.has(id)) ||
    !sameOrderedStrings(knownIds, NODE_WIRE_CONTRACT.artifact.option_group_ids)
  ) {
    throw new MermanInvalidTransportError(
      "Merman runtime catalog option groups do not match the artifact capability closure.",
    );
  }
  return ids;
}

function validateConstructorServices(catalog, {
  textMeasurementProviderIds,
  usesSvgPipeline,
}) {
  const hasIds = Object.hasOwn(catalog, "constructor_service_ids");
  const hasContracts = Object.hasOwn(catalog, "constructor_service_contracts");
  if (!hasIds && !hasContracts) return { ids: [], contracts: [] };
  if (!hasIds || !hasContracts) {
    throw new MermanInvalidTransportError(
      "Merman runtime catalog must advertise constructor service IDs and contracts together.",
    );
  }
  const ids = sortedUniqueStrings(
    catalog.constructor_service_ids,
    "constructor_service_ids",
  );
  validateKnownIds(
    ids,
    NODE_WIRE_CONTRACT.artifact.constructor_service_ids,
    (id) => CONSTRUCTOR_SERVICE_SPEC_BY_ID.has(id),
    "constructor services",
  );
  const contracts = catalog.constructor_service_contracts;
  if (!Array.isArray(contracts)) {
    throw new MermanInvalidTransportError(
      "Merman runtime catalog has invalid constructor service contracts.",
    );
  }
  const contractIds = [];
  const providerOwners = new Map();
  for (const contract of contracts) {
    if (
      !isPlainObject(contract) ||
      typeof contract.id !== "string" ||
      contract.id.length === 0 ||
      !Array.isArray(contract.resource_limits)
    ) {
      throw new MermanInvalidTransportError(
        "Merman runtime catalog has an invalid constructor service contract.",
      );
    }
    const providerIds = sortedUniqueStrings(
      contract.provided_text_measurement_provider_ids,
      `constructor_service_contracts.${contract.id}.provided_text_measurement_provider_ids`,
    );
    validateConstructorResourceLimits(contract.resource_limits, contract.id);
    for (const providerId of providerIds) {
      if (providerOwners.has(providerId)) {
        throw new MermanInvalidTransportError(
          "Merman runtime catalog text measurement providers must have one constructor service owner.",
        );
      }
      providerOwners.set(providerId, contract.id);
      if (!textMeasurementProviderIds.has(providerId)) {
        throw new MermanInvalidTransportError(
          "Merman runtime catalog constructor services name an unavailable text measurement provider.",
        );
      }
      const providerSpec = TEXT_MEASUREMENT_PROVIDER_SPEC_BY_ID.get(providerId);
      if (
        providerSpec !== undefined &&
        (providerSpec.source !== "constructor-service" ||
          providerSpec.constructor_service_id !== contract.id)
      ) {
        throw new MermanInvalidTransportError(
          "Merman runtime catalog constructor service provider ownership is inconsistent.",
        );
      }
    }
    const knownSpec = CONSTRUCTOR_SERVICE_SPEC_BY_ID.get(contract.id);
    if (knownSpec?.requires_svg_pipeline && !usesSvgPipeline) {
      throw new MermanInvalidTransportError(
        "Merman runtime catalog advertises a constructor service without an SVG pipeline.",
      );
    }
    if (
      knownSpec !== undefined &&
      !sameStringSet(
        providerIds,
        new Set(knownSpec.provided_text_measurement_provider_ids),
      )
    ) {
      throw new MermanInvalidTransportError(
        "Merman runtime catalog constructor service providers do not match the generated contract.",
      );
    }
    contractIds.push(contract.id);
  }
  sortedUniqueStrings(contractIds, "constructor_service_contracts.id");
  if (!sameOrderedStrings(contractIds, ids)) {
    throw new MermanInvalidTransportError(
      "Merman runtime catalog constructor service contracts do not match constructor_service_ids.",
    );
  }
  for (const id of ids) {
    if (
      CONSTRUCTOR_SERVICE_SPEC_BY_ID.has(id) &&
      !NODE_CONSTRUCTOR_SERVICE_CANDIDATE_IDS.has(id)
    ) {
      throw new MermanInvalidTransportError(
        "Merman runtime catalog advertises a constructor service unavailable through the Node facade.",
      );
    }
  }
  return { ids, contracts };
}

function validateConstructorResourceLimits(limits, serviceId) {
  const ids = [];
  for (const limit of limits) {
    if (
      !isPlainObject(limit) ||
      typeof limit.id !== "string" ||
      limit.id.length === 0 ||
      typeof limit.phase !== "string" ||
      limit.phase.length === 0 ||
      typeof limit.unit !== "string" ||
      limit.unit.length === 0 ||
      typeof limit.description !== "string" ||
      limit.description.length === 0 ||
      !safeInteger(limit.value) ||
      limit.value < 0
    ) {
      throw new MermanInvalidTransportError(
        `Merman runtime catalog constructor service ${serviceId} has an invalid resource limit.`,
      );
    }
    ids.push(limit.id);
  }
  sortedUniqueFieldIdentifiers(
    ids,
    `constructor_service_contracts.${serviceId}.resource_limits.id`,
  );
}

function validateOutputContracts(value, outputIds) {
  if (!Array.isArray(value)) {
    throw new MermanInvalidTransportError(
      "Merman runtime catalog has invalid output contracts.",
    );
  }
  const contractIds = [];
  for (const contract of value) {
    if (
      !isPlainObject(contract) ||
      typeof contract.id !== "string" ||
      contract.id.length === 0 ||
      typeof contract.media_type !== "string" ||
      contract.media_type.length === 0
    ) {
      throw new MermanInvalidTransportError(
        "Merman runtime catalog has an invalid output contract.",
      );
    }
    contractIds.push(contract.id);
    assertUtf8Field(
      contract.media_type,
      `runtime catalog output_contracts.${contract.id}.media_type`,
      NODE_TRANSPORT_FIELD_LIMITS.media_type_utf8_bytes,
    );
    validateSystemFonts(contract.system_fonts);
    validateEmbeddedImages(contract.embedded_images);
    const known = KNOWN_OUTPUT_CONTRACT_BY_ID.get(contract.id);
    if (
      known !== undefined &&
      (contract.media_type !== known.media_type ||
        !sameJsonValue(contract.system_fonts, known.system_fonts) ||
        !sameJsonValue(contract.embedded_images, known.embedded_images))
    ) {
      throw new MermanInvalidTransportError(
        `Merman runtime catalog output contract ${contract.id} disagrees with the generated artifact profile.`,
      );
    }
  }
  if (
    contractIds.some((id, index) => index > 0 && contractIds[index - 1] >= id) ||
    contractIds.length !== outputIds.length ||
    contractIds.some((id, index) => id !== outputIds[index])
  ) {
    throw new MermanInvalidTransportError(
      "Merman runtime catalog output contracts do not match output_ids.",
    );
  }
}

function validateSystemFonts(value) {
  if (value === null) return;
  if (
    !isPlainObject(value) ||
    typeof value.source_id !== "string" ||
    !RUNTIME_CATALOG_IDENTIFIER.test(value.source_id) ||
    typeof value.discovery !== "string" ||
    !RUNTIME_CATALOG_IDENTIFIER.test(value.discovery) ||
    typeof value.cache_scope !== "string" ||
    !RUNTIME_CATALOG_IDENTIFIER.test(value.cache_scope) ||
    typeof value.host_dependent !== "boolean" ||
    typeof value.caller_configurable !== "boolean" ||
    typeof value.resource_bounded !== "boolean"
  ) {
    throw new MermanInvalidTransportError(
      "Merman runtime catalog has an invalid system-font output contract.",
    );
  }
}

function validateEmbeddedImages(value) {
  if (value === null) return;
  if (
    !isPlainObject(value) ||
    typeof value.filesystem_access !== "boolean" ||
    typeof value.network_access !== "boolean" ||
    typeof value.caller_configurable !== "boolean" ||
    !isPlainObject(value.limits)
  ) {
    throw new MermanInvalidTransportError(
      "Merman runtime catalog has an invalid embedded-image output contract.",
    );
  }
  sortedUniqueStrings(value.source_ids, "embedded_images.source_ids");
  for (const field of [
    "max_bytes_per_image",
    "max_total_bytes",
    "max_pixels_per_image",
    "max_total_pixels",
  ]) {
    const limit = value.limits[field];
    if (limit !== null && !positiveSafeInteger(limit)) {
      throw new MermanInvalidTransportError(
        `Merman runtime catalog embedded-image ${field} must be null or a positive safe integer.`,
      );
    }
  }
}

function validateTextMeasurement(value, { requiresSvgPipeline }) {
  if (value === null && !requiresSvgPipeline) return [];
  if (
    !isPlainObject(value) ||
    value.protocol_version !== TEXT_MEASUREMENT_PROTOCOL_VERSION
  ) {
    throw new MermanInvalidTransportError(
      "Merman runtime catalog has invalid text measurement metadata.",
    );
  }
  const providerIds = sortedUniqueStrings(
    value.provider_ids,
    "text_measurement.provider_ids",
  );
  if (providerIds.length === 0) {
    throw new MermanInvalidTransportError(
      "Merman runtime catalog text measurement must advertise at least one provider.",
    );
  }
  if (
    providerIds.some(
      (id) =>
        KNOWN_TEXT_MEASUREMENT_PROVIDER_IDS.has(id) &&
        id !== DETERMINISTIC_TEXT_MEASUREMENT_PROVIDER_ID,
    )
  ) {
    throw new MermanInvalidTransportError(
      "Merman runtime catalog advertises a known text measurement provider unavailable through the Node facade.",
    );
  }
  if (
    requiresSvgPipeline &&
    !providerIds.includes(DETERMINISTIC_TEXT_MEASUREMENT_PROVIDER_ID)
  ) {
    throw new MermanInvalidTransportError(
      "Merman runtime catalog must expose the callable deterministic text measurement provider for the SVG pipeline.",
    );
  }
  return providerIds;
}

function validateRegistry(value) {
  if (
    !safeInteger(value.diagram_family_count) ||
    value.diagram_family_count < 0 ||
    !Array.isArray(value.diagram_families) ||
    value.diagram_families.some((family, index) =>
      typeof family !== "string" || !/^[a-z][A-Za-z0-9]*$/.test(family) ||
      family === "error" || (index > 0 && value.diagram_families[index - 1] >= family)
    )
  ) {
    throw new MermanInvalidTransportError(
      "Merman runtime catalog has invalid registry metadata.",
    );
  }
}

function validateResources(value, operationIds) {
  if (
    typeof value.general_binding_default_profile !== "string" ||
    !RUNTIME_CATALOG_IDENTIFIER.test(value.general_binding_default_profile) ||
    typeof value.cli_default_profile !== "string" ||
    !RUNTIME_CATALOG_IDENTIFIER.test(value.cli_default_profile) ||
    !Array.isArray(value.limits) ||
    value.limits.length === 0 ||
    !Array.isArray(value.profiles) ||
    value.profiles.length === 0
  ) {
    throw new MermanInvalidTransportError(
      "Merman runtime catalog has invalid resource metadata.",
    );
  }
  const limitIds = new Set();
  const limitMinimums = new Map();
  const hardCapIds = new Set();
  for (const limit of value.limits) {
    if (
      !isPlainObject(limit) ||
      typeof limit.id !== "string" ||
      !RUNTIME_CATALOG_FIELD_IDENTIFIER.test(limit.id) ||
      limitIds.has(limit.id) ||
      typeof limit.phase !== "string" ||
      limit.phase.length === 0 ||
      typeof limit.description !== "string" ||
      limit.description.length === 0 ||
      typeof limit.overridable !== "boolean" ||
      typeof limit.hard_cap !== "boolean" ||
      !safeInteger(limit.minimum_value) ||
      limit.minimum_value < 0 ||
      !Array.isArray(limit.operation_ids)
    ) {
      throw new MermanInvalidTransportError(
        "Merman runtime catalog has an invalid resource limit.",
      );
    }
    const limitOperationIds = sortedUniqueStrings(
      limit.operation_ids,
      `resources.limits.${limit.id}.operation_ids`,
    );
    if (!limitOperationIds.every((id) => operationIds.has(id))) {
      throw new MermanInvalidTransportError(
        "Merman runtime catalog resource limit names an unavailable operation.",
      );
    }
    if (limit.hard_cap && limit.overridable) {
      throw new MermanInvalidTransportError(
        "Merman runtime catalog hard resource limits cannot be overridable.",
      );
    }
    limitIds.add(limit.id);
    limitMinimums.set(limit.id, limit.minimum_value);
    if (limit.hard_cap) hardCapIds.add(limit.id);
  }
  const profileIds = new Set();
  for (const profile of value.profiles) {
    if (
      !isPlainObject(profile) ||
      typeof profile.id !== "string" ||
      !RUNTIME_CATALOG_IDENTIFIER.test(profile.id) ||
      profileIds.has(profile.id) ||
      typeof profile.purpose !== "string" ||
      profile.purpose.length === 0 ||
      typeof profile.trust_assumption !== "string" ||
      profile.trust_assumption.length === 0 ||
      typeof profile.recommended_binding_default !== "boolean" ||
      !isPlainObject(profile.limits)
    ) {
      throw new MermanInvalidTransportError(
        "Merman runtime catalog has an invalid resource profile.",
      );
    }
    const profileLimitIds = Object.keys(profile.limits);
    if (!sameStringSet(profileLimitIds, limitIds)) {
      throw new MermanInvalidTransportError(
        "Merman runtime catalog resource profile does not cover the declared limits.",
      );
    }
    for (const [id, limit] of Object.entries(profile.limits)) {
      if (
        (limit === null && hardCapIds.has(id)) ||
        (limit !== null &&
          (!safeInteger(limit) || limit < limitMinimums.get(id)))
      ) {
        throw new MermanInvalidTransportError(
          "Merman runtime catalog resource profile has an invalid limit.",
        );
      }
    }
    profileIds.add(profile.id);
  }
  if (
    !profileIds.has(value.general_binding_default_profile) ||
    !profileIds.has(value.cli_default_profile)
  ) {
    throw new MermanInvalidTransportError(
      "Merman runtime catalog resource defaults do not name declared profiles.",
    );
  }
  const generalDefault = value.profiles.find(
    (profile) => profile.id === value.general_binding_default_profile,
  );
  const recommendedProfiles = value.profiles.filter(
    (profile) => profile.recommended_binding_default === true,
  );
  if (
    recommendedProfiles.length !== 1 ||
    recommendedProfiles[0].id !== generalDefault.id
  ) {
    throw new MermanInvalidTransportError(
      "Merman runtime catalog must recommend exactly the general binding default profile.",
    );
  }
}

function sameStringSet(values, expected) {
  return values.length === expected.size && values.every((value) => expected.has(value));
}

function sameOrderedStrings(left, right) {
  return left.length === right.length && left.every((value, index) => value === right[index]);
}

function positiveSafeInteger(value) {
  return safeInteger(value) && value > 0;
}

function safeInteger(value) {
  return Number.isInteger(value) && Math.abs(value) <= RUNTIME_CATALOG_MAX_SAFE_INTEGER;
}

function sortedUniquePositiveIntegers(value, field) {
  if (
    !Array.isArray(value) ||
    value.some((item) => !positiveSafeInteger(item)) ||
    value.some((item, index) => index > 0 && value[index - 1] >= item)
  ) {
    throw new MermanInvalidTransportError(
      `Merman runtime catalog field ${field} must be a sorted unique array of positive integers.`,
    );
  }
  return value;
}

function sortedUniqueStrings(value, field) {
  sortedUniqueNonEmptyStrings(value, field);
  if (value.some((item) => !RUNTIME_CATALOG_IDENTIFIER.test(item))) {
    throw new MermanInvalidTransportError(
      `Merman runtime catalog ${field} must contain valid identifiers.`,
    );
  }
  for (const item of value) {
    assertUtf8Field(
      item,
      `runtime catalog ${field}`,
      NODE_TRANSPORT_FIELD_LIMITS.capability_id_utf8_bytes,
    );
  }
  return value;
}

function sortedUniqueNonEmptyStrings(value, field) {
  if (
    !Array.isArray(value) ||
    value.some((item) => typeof item !== "string" || item.length === 0) ||
    value.some((item, index) => index > 0 && value[index - 1] >= item)
  ) {
    throw new MermanInvalidTransportError(
      `Merman runtime catalog ${field} must contain sorted unique non-empty strings.`,
    );
  }
  return value;
}

function sortedUniqueFieldIdentifiers(value, field) {
  sortedUniqueNonEmptyStrings(value, field);
  if (value.some((item) => !RUNTIME_CATALOG_FIELD_IDENTIFIER.test(item))) {
    throw new MermanInvalidTransportError(
      `Merman runtime catalog ${field} must contain valid field identifiers.`,
    );
  }
  for (const item of value) {
    assertUtf8Field(
      item,
      `runtime catalog ${field}`,
      NODE_TRANSPORT_FIELD_LIMITS.capability_id_utf8_bytes,
    );
  }
  return value;
}

function isPlainObject(value) {
  if (!value || typeof value !== "object" || Array.isArray(value)) return false;
  const prototype = Object.getPrototypeOf(value);
  return prototype === Object.prototype || prototype === null;
}
