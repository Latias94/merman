import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { getEventListeners } from "node:events";
import { readFileSync } from "node:fs";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import vm from "node:vm";

import { assembleWasmPackage } from "../scripts/assemble-packages.mjs";
import { stageWasmPackage } from "../scripts/benchmark/footprint.mjs";
import {
  ICON_PACK_MAX_ENVELOPE_PACKS,
  MermanEngine,
  createNodeEngine,
  normalizeBindingOptions,
} from "../src/engine.mjs";
import { BoundedExecutor } from "../src/bounded-executor.mjs";
import { loadNativeTransport } from "../src/candidates/native.mjs";
import { loadNodeWasmTransport } from "../src/candidates/wasm.mjs";
import { wrapCandidateEngine } from "../src/candidates/wrap-engine.mjs";
import * as publicApi from "../src/index.mjs";
import {
  MermanDisposedError,
  MermanInvalidTransportError,
  MermanOperationError,
  MermanQueueSaturatedError,
  NODE_TRANSPORT_FIELD_LIMITS,
  NODE_TRANSPORT_LIMITS,
  NODE_WIRE_CONTRACT,
  parseTransportJsonText,
  parseRuntimeCatalogJsonText,
} from "../src/errors.mjs";
import {
  BINDING_OPTIONS_SCHEMA_VERSION,
  BINDING_OPTION_GROUP_SPECS,
  BINDING_OPERATION_EXPECTATIONS,
  CONSTRUCTOR_SERVICE_SPECS,
  METADATA_SPECS,
  TEXT_MEASUREMENT_PROTOCOL_VERSION,
} from "../src/generated/binding-contract.mjs";
import {
  CAPABILITY_DESCRIPTOR_DIGEST,
  NODE_BINDING_OPERATIONS,
} from "../src/generated/capability-surface.mjs";

const nodeRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const repositoryRoot = path.resolve(nodeRoot, "..", "..");
const PACKAGE_VERSION = JSON.parse(
  readFileSync(path.join(nodeRoot, "package-surfaces.json"), "utf8"),
).version;

function optionGroupIds(capabilityIds, { usesSvgPipeline = false } = {}) {
  const capabilities = new Set(capabilityIds);
  return BINDING_OPTION_GROUP_SPECS
    .filter(
      (spec) =>
        spec.always_available ||
        (spec.requires_svg_pipeline && usesSvgPipeline) ||
        spec.any_capability_ids.some((id) => capabilities.has(id)),
    )
    .map((spec) => spec.id);
}

function metadataIds(capabilityIds) {
  const capabilities = new Set(capabilityIds);
  return METADATA_SPECS
    .filter(
      (spec) =>
        spec.required_capability_id === null ||
        capabilities.has(spec.required_capability_id),
    )
    .map((spec) => spec.id);
}

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((resolvePromise, rejectPromise) => {
    resolve = resolvePromise;
    reject = rejectPromise;
  });
  return { promise, reject, resolve };
}

function success(svg = "<svg />", includeMetadata = true) {
  return JSON.stringify({
    version: 1,
    ok: true,
    result: {
      operation_id: "svg",
      media_type: "image/svg+xml",
      data: svg,
      ...(includeMetadata ? {
        metadata_json: JSON.stringify({
          version: 1,
          operation_id: "svg",
          media_type: "image/svg+xml",
          runtime_policy: "deterministic",
          byte_length: Buffer.byteLength(svg),
        }),
      } : {}),
    },
  });
}

function jsonSuccess(operationId, value, includeMetadata = true) {
  const data = JSON.stringify(value);
  return JSON.stringify({
    version: 1,
    ok: true,
    result: {
      operation_id: operationId,
      media_type: "application/json",
      data,
      ...(includeMetadata ? {
        metadata_json: JSON.stringify({
          version: 1,
          operation_id: operationId,
          media_type: "application/json",
          runtime_policy: "deterministic",
          byte_length: Buffer.byteLength(data),
        }),
      } : {}),
    },
  });
}

function operationSuccess(expectation, data = "payload", additions = {}) {
  const metadata = {
    version: expectation.metadata_schema_version,
    operation_id: expectation.operation_id,
    media_type: expectation.media_type,
    runtime_policy: "deterministic",
    byte_length: Buffer.byteLength(data),
    ...additions.metadata,
  };
  return JSON.stringify({
    version: 1,
    ok: true,
    result: {
      operation_id: expectation.operation_id,
      media_type: expectation.media_type,
      data,
      metadata_json: JSON.stringify(metadata),
      ...additions.result,
    },
    ...additions.envelope,
  });
}

function failure({ kind, capabilityId = null }) {
  return JSON.stringify({
    version: 1,
    ok: false,
    error: {
      code: 7,
      code_name: "MERMAN_UNSUPPORTED_OPERATION",
      kind,
      capability_id: capabilityId,
      message:
        kind === "unknown-operation"
          ? "unknown operation `bitmap`"
          : `operation requires missing capability \`${capabilityId}\``,
    },
  });
}

function cancellationFailure(reason = "requested", phase = "future_phase") {
  return JSON.stringify({
    version: 1,
    ok: false,
    error: {
      code: 12,
      code_name: "MERMAN_CANCELLED",
      kind: "generic",
      capability_id: null,
      details: {
        cancellation: { reason, phase, future_context: true },
        future_details: true,
      },
      message: `operation cancelled during ${phase}: ${reason}`,
    },
  });
}

test("operation errors preserve structured resource details", () => {
  const resource = {
    cause: "arithmetic_overflow",
    limit_id: "max_embedded_image_bytes",
    phase: "embedded_image_decode",
    actual: "18446744073709551615",
    max: 4,
    profile: "constrained",
  };
  const error = new MermanOperationError({
    code: 10,
    code_name: "MERMAN_RESOURCE_LIMIT_EXCEEDED",
    kind: "generic",
    capability_id: null,
    details: { resource },
    message: "embedded image is too large",
  });

  assert.deepEqual(error.resourceDetails, resource);
});

test("resource error declarations match the runtime detail shape", () => {
  const declarations = readFileSync(path.join(nodeRoot, "src", "index.d.ts"), "utf8");
  const resourceDetails = declarations.match(
    /export interface MermanResourceErrorDetails\s*{(?<body>[^}]*)}/s,
  );
  assert.ok(resourceDetails?.groups?.body);
  assert.match(resourceDetails.groups.body, /readonly\s+cause:\s*string;/);

  const declaredFields = [...resourceDetails.groups.body.matchAll(/readonly\s+(\w+)\s*:/g)]
    .map((match) => match[1])
    .sort();
  const runtimeFields = Object.keys(
    new MermanOperationError({
      code: 10,
      code_name: "MERMAN_RESOURCE_LIMIT_EXCEEDED",
      kind: "generic",
      capability_id: null,
      details: {
        resource: {
          cause: "arithmetic_overflow",
          limit_id: "max_layout_work_units",
          phase: "layout_model",
          actual: "18446744073709551615",
          max: 800_000,
          profile: "interactive",
        },
      },
      message: "layout work overflowed",
    }).resourceDetails,
  ).sort();

  assert.deepEqual(declaredFields, runtimeFields);
});

test("operation errors preserve structured diagnostic details", () => {
  const diagnostic = {
    code: "merman.test",
    span: { start: 3, end: 8, kind: "exact" },
    field: null,
    diagram_type: "flowchart-v2",
    requested_max_width: 10,
    actual_width: 42,
    width_profile: "unicode",
    fallback_reason: "primary_overflow",
  };
  const error = new MermanOperationError({
    code: 5,
    code_name: "MERMAN_PARSE_ERROR",
    kind: "generic",
    capability_id: null,
    details: { diagnostic },
    message: "invalid flowchart",
  });

  assert.deepEqual(error.diagnosticDetails, diagnostic);
});

test("runtime catalog lossless integer scanning covers every known numeric path", () => {
  const unsafe = "9007199254740991.1";
  const catalogs = [
    `{"schema_version":${unsafe}}`,
    `{"transport_api_version":${unsafe}}`,
    `{"options_schema_versions":[${unsafe}]}`,
    `{"payload_schemas":[{"version":${unsafe}}]}`,
    `{"capabilities":{"text_measurement":{"protocol_version":${unsafe}}}}`,
    `{"constructor_service_contracts":[{"resource_limits":[{"value":${unsafe}}]}]}`,
    `{"output_contracts":[{"embedded_images":{"limits":{"max_bytes_per_image":${unsafe}}}}]}`,
    `{"output_contracts":[{"embedded_images":{"limits":{"max_total_bytes":${unsafe}}}}]}`,
    `{"output_contracts":[{"embedded_images":{"limits":{"max_pixels_per_image":${unsafe}}}}]}`,
    `{"output_contracts":[{"embedded_images":{"limits":{"max_total_pixels":${unsafe}}}}]}`,
    `{"registry":{"diagram_family_count":${unsafe}}}`,
    `{"resources":{"limits":[{"minimum_value":${unsafe}}]}}`,
    `{"resources":{"profiles":[{"limits":{"future_limit":${unsafe}}}]}}`,
  ];
  for (const catalog of catalogs) {
    assert.throws(
      () => parseRuntimeCatalogJsonText(catalog),
      /known integer fields as exact JSON-safe integers/i,
    );
  }

  const additive = parseRuntimeCatalogJsonText(
    `{"future_ratio":0.5,"future_nested":{"values":[${unsafe}]}}`,
  );
  assert.equal(additive.future_ratio, 0.5);
  assert.equal(additive.future_nested.values.length, 1);
});

function runtimeCatalog(overrides = {}) {
  const artifact = NODE_WIRE_CONTRACT.artifact;
  return {
    schema_version: 1,
    transport_api_version: NODE_WIRE_CONTRACT.transport_api_version,
    package_version: PACKAGE_VERSION,
    options_schema_versions: [BINDING_OPTIONS_SCHEMA_VERSION],
    payload_schemas: [
      { id: "binding-result", version: 1 },
      { id: "operation-metadata", version: 1 },
    ],
    metadata_ids: metadataIds(artifact.capability_ids),
    option_group_ids: optionGroupIds(artifact.capability_ids, { usesSvgPipeline: true }),
    constructor_service_ids: [...NODE_WIRE_CONTRACT.artifact.constructor_service_ids],
    constructor_service_contracts: NODE_WIRE_CONTRACT.artifact.constructor_service_ids.map((id) => {
      const spec = CONSTRUCTOR_SERVICE_SPECS.find((spec) => spec.id === id);
      return {
        id,
        provided_text_measurement_provider_ids: [...spec.provided_text_measurement_provider_ids],
        resource_limits: structuredClone(spec.resource_limits),
      };
    }),
    capabilities: {
      capability_ids: [...artifact.capability_ids],
      output_ids: [...artifact.output_ids],
      operation_ids: [...artifact.operation_ids],
      system_adapter_ids: [],
      text_measurement: {
        protocol_version: TEXT_MEASUREMENT_PROTOCOL_VERSION,
        provider_ids: ["deterministic"],
      },
    },
    output_contracts: structuredClone(artifact.output_contracts),
    registry: { diagram_family_count: 35, diagram_families: ["flowchart", "gitGraph"] },
    resources: {
      general_binding_default_profile: "interactive",
      cli_default_profile: "trusted-native",
      limits: [{
        id: "max_source_bytes",
        phase: "source",
        description: "Maximum source bytes.",
        overridable: true,
        hard_cap: false,
        minimum_value: 1,
        operation_ids: ["draw-list-json", "layout-json", "semantic-json", "svg", "svg-plan-json"],
      }],
      profiles: [
        {
          id: "interactive",
          purpose: "Interactive rendering.",
          trust_assumption: "Cooperative input.",
          recommended_binding_default: true,
          limits: { max_source_bytes: 1024 },
        },
        {
          id: "trusted-native",
          purpose: "Trusted rendering.",
          trust_assumption: "Trusted input.",
          recommended_binding_default: false,
          limits: { max_source_bytes: null },
        },
      ],
    },
    ...overrides,
  };
}

test("runtime catalog accepts additive fields within schema 1", async () => {
  const catalog = runtimeCatalog();
  catalog.future_root_metadata = true;
  catalog.future_ratio = 0.5;
  catalog.capabilities.future_capability_metadata = true;
  catalog.output_contracts[0].future_output_metadata = true;
  catalog.registry.future_registry_metadata = true;
  catalog.resources.future_resource_metadata = true;
  const factory = transportFactory({
    runtimeCatalogJson() {
      return JSON.stringify(catalog);
    },
  });

  const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });
  assert.deepEqual(engine.runtimeCatalog.capabilities.capability_ids, [
    "draw-list",
    "layout-cytoscape",
    "layout-dagre",
    "layout-elk",
    "layout-shoal",
    "math",
    "parity-svg",
    "rough-svg",
    "svg",
  ]);
  assert.equal(engine.runtimeCatalog.output_contracts[0].future_output_metadata, true);
  assert.equal(engine.runtimeCatalog.future_ratio, 0.5);
  await engine.dispose();
});

for (const layout of ["shoal", "grid", "layered"]) {
  test(`assembled Node WASM selects the exact ${layout} identity for the matching private package`, async (context) => {
    const root = await mkdtemp(path.join(os.tmpdir(), "merman-wasm-shoal-identity-"));
    context.after(() => rm(root, { recursive: true, force: true }));
    const wasm = path.join(root, "merman_node_bg.wasm");
    const loader = path.join(root, "merman_node.js");
    const catalog = runtimeCatalog();
    catalog.capabilities.capability_ids = [
      ...new Set([...catalog.capabilities.capability_ids, `layout-${layout}`]),
    ].sort();
    const wire = structuredClone(NODE_WIRE_CONTRACT);
    wire.artifact.capability_ids = catalog.capabilities.capability_ids;
    const identity = {
      schema_version: 1,
      package_id: wire.package_id,
      artifact_id: wire.artifact_id,
      package_version: PACKAGE_VERSION,
      transport_kind: "wasm",
      transport_api_version: wire.transport_api_version,
      binding_result_payload_version: wire.binding_result_payload_version,
      capability_descriptor_digest: CAPABILITY_DESCRIPTOR_DIGEST,
      wire_contract: wire,
    };
    const source = `---\nconfig:\n  layout: ${layout}\n---\nflowchart LR\nA --> B`;
    const svg = '<svg xmlns="http://www.w3.org/2000/svg" />';
    await writeFile(wasm, "synthetic WASM used with a mock binding");
    await writeFile(loader, `
      exports.transportIdentityJson = () => ${JSON.stringify(JSON.stringify(identity))};
      exports.WasmEngine = class {
        execute(request) { return this.executeSync(request); }
        executeSync(request) {
          const { source, operation_id } = JSON.parse(request);
          if (source !== ${JSON.stringify(source)} || operation_id !== "svg") throw new Error("Unexpected request");
          return ${JSON.stringify(success(svg, false))};
        }
        metadataJson() { return "{}"; }
        runtimeCatalogJson() { return ${JSON.stringify(JSON.stringify(catalog))}; }
      };
    `);

    const otherLayout = layout === "grid" ? "layered" : "grid";
    for (const localLayout of [layout, null, otherLayout]) {
      const packageRoot = path.join(root, localLayout ?? "published");
      assembleWasmPackage(packageRoot, wasm, {
        localLayout,
        readReceipt: () => ({ candidate: "node-wasm", target: null }),
      });
      const { createNodeEngine: createPackagedEngine } = await import(
        pathToFileURL(path.join(packageRoot, "node-wasm", "dist", "index.mjs")).href
      );
      if (localLayout === layout || (layout === "shoal" && localLayout === null)) {
        const engine = await createPackagedEngine();
        try {
          assert.deepEqual(engine.runtimeCatalog.capabilities.capability_ids, wire.artifact.capability_ids);
          assert.equal(engine.renderSvgSync(source), svg);
        } finally {
          await engine.dispose();
        }
      } else {
        await assert.rejects(createPackagedEngine(), /candidate module identity is incompatible/i);
      }
    }
  });
}

test("assembled Node WASM raw SVG responses preserve the generic request and contextual errors", async (context) => {
  const root = await mkdtemp(path.join(os.tmpdir(), "merman-wasm-svg-response-"));
  context.after(() => rm(root, { recursive: true, force: true }));
  const artifactRoot = path.join(root, "artifact-source");
  await mkdir(artifactRoot);
  const wasm = path.join(artifactRoot, "merman_node_bg.wasm");
  const loader = path.join(artifactRoot, "merman_node.js");
  const packageRoot = path.join(root, "package");
  const catalog = runtimeCatalog();
  const identity = {
    schema_version: NODE_WIRE_CONTRACT.schema_version,
    package_id: NODE_WIRE_CONTRACT.package_id,
    artifact_id: NODE_WIRE_CONTRACT.artifact_id,
    package_version: PACKAGE_VERSION,
    transport_kind: "wasm",
    transport_api_version: NODE_WIRE_CONTRACT.transport_api_version,
    binding_result_payload_version: NODE_WIRE_CONTRACT.binding_result_payload_version,
    capability_descriptor_digest: CAPABILITY_DESCRIPTOR_DIGEST,
    wire_contract: NODE_WIRE_CONTRACT,
  };
  const source = 'flowchart LR\r\nA["你好 🧪"] --> B';
  const diagramId = 'diagram-"🧪';
  const svg = "<svg />";
  const deadline = cancellationFailure("deadline_exceeded", "admission");
  await writeFile(path.join(artifactRoot, "package.json"), '{"type":"commonjs"}\n');
  await writeFile(wasm, "synthetic WASM used with a mock binding");
  await writeFile(loader, `
    const calls = exports.calls = [];
    exports.transportIdentityJson = () => ${JSON.stringify(JSON.stringify(identity))};
    const envelope = (request) => JSON.parse(request).include_metadata === false
      ? ${JSON.stringify(success(svg, false))} : ${JSON.stringify(success(svg))};
    exports.WasmEngine = class {
      execute(request, timeout) {
        calls.push(["async", request, timeout]);
        return envelope(request);
      }
      executeSync(request, timeout) {
        calls.push(["wire", request, timeout]);
        return envelope(request);
      }
      executeSvgResponseSync(request, timeout) {
        calls.push(["raw", request, timeout]);
        if (timeout === 0 || JSON.parse(request).source === "unexpected deadline") {
          throw ${JSON.stringify(deadline)};
        }
        return ${JSON.stringify(svg)};
      }
      metadataJson() { return "{}"; }
      runtimeCatalogJson() { return ${JSON.stringify(JSON.stringify(catalog))}; }
      dispose() {}
    };
  `);
  assembleWasmPackage(packageRoot, wasm, {
    readReceipt: () => ({ candidate: "node-wasm", target: null }),
  });
  const entry = pathToFileURL(path.join(packageRoot, "node-wasm", "dist", "index.mjs"));
  const packaged = await import(entry.href);
  const binding = createRequire(entry)("../artifact/merman_node.cjs");
  const { calls, WasmEngine } = binding;
  const prototype = WasmEngine.prototype;
  const property = "executeSvgResponseSync";
  const method = Object.getOwnPropertyDescriptor(prototype, property);
  Object.defineProperty(prototype, property, { ...method, value: undefined });
  const masked = await packaged.createNodeEngine();
  context.after(() => masked.dispose());
  Object.defineProperty(prototype, property, method);
  const direct = await packaged.createNodeEngine();
  context.after(() => direct.dispose());
  const custom = await createNodeEngine({}, {
    loadTransport: (optionsJson, iconPacksJson) => loadNodeWasmTransport(optionsJson, {
      modulePath: "candidate:node-wasm", loadModule: () => binding, directSvgResponse: true,
    }, iconPacksJson),
  });
  context.after(() => custom.dispose());

  const request = JSON.stringify({
    operation_id: "svg", source, uri: null, include_metadata: false,
    options_json: JSON.stringify({ svg: { diagram_id: diagramId } }),
  });
  assert.equal(masked.renderSvgSync(source, { diagramId }), svg);
  assert.equal(direct.renderSvgSync(source, { diagramId }), svg);
  assert.equal(custom.renderSvgSync(source, { diagramId }), svg);
  assert.deepEqual(calls.splice(0), [
    ["wire", request, undefined], ["raw", request, undefined], ["wire", request, undefined],
  ]);

  const stagedRoot = stageWasmPackage(path.join(root, "benchmark"), wasm);
  const stagedEntry = pathToFileURL(path.join(stagedRoot, "index.mjs"));
  const stagedPackage = await import(stagedEntry.href);
  const staged = await stagedPackage.createNodeEngine();
  context.after(() => staged.dispose());
  assert.equal(staged.renderSvgSync(source, { diagramId }), svg);
  assert.deepEqual(createRequire(stagedEntry)("./artifact/merman_node.js").calls, [
    ["raw", request, undefined],
  ]);

  assert.throws(() => direct.renderSvgSync(source, { diagramId, optionsJson: "{}" }), TypeError);
  assert.throws(() => direct.renderSvgSync("\uD800"), /isolated UTF-16 surrogate/);
  assert.equal(calls.length, 0);
  assert.throws(() => direct.renderSvgSync(source, { timeoutMs: 0 }), (err) =>
    err instanceof packaged.MermanOperationError &&
    err.codeName === "MERMAN_CANCELLED" &&
    err.cancellationDetails?.reason === "deadline_exceeded" &&
    err.cancellationDetails?.phase === "admission",
  );
  assert.equal(calls[0][2], 0);
  assert.equal(JSON.parse(calls[0][1]).operation_control.timeout_ms, 0);
  assert.throws(
    () => direct.renderSvgSync("unexpected deadline"),
    { code: "MERMAN_INVALID_TRANSPORT", message: /matching invocation control/ },
  );
  calls.length = 0;

  assert.equal(await direct.renderSvg(source, { diagramId }), svg);
  const genericRequest = { operationId: "svg", source };
  const expected = JSON.parse(success(svg)).result;
  assert.deepEqual(direct.executeOperationSync(genericRequest), expected);
  assert.deepEqual(await direct.executeOperation(genericRequest), expected);
  const fullRequest = JSON.stringify({ operation_id: "svg", source, uri: null });
  assert.deepEqual(calls.splice(0), [
    ["async", request, undefined], ["wire", fullRequest, undefined], ["async", fullRequest, undefined],
  ]);
  await direct.dispose();
  assert.throws(() => direct.renderSvgSync(source), packaged.MermanDisposedError);
  assert.equal(calls.length, 0);
});

test("Node catalogs require the selected local layout and reject other known layouts", async () => {
  for (const layout of ["grid", "layered"]) {
    const catalog = runtimeCatalog();
    catalog.capabilities.capability_ids = [
      ...new Set([...catalog.capabilities.capability_ids, `layout-${layout}`]),
    ].sort();
    const factory = transportFactory({ runtimeCatalogJson: () => JSON.stringify(catalog) });
    const other = layout === "grid" ? "layered" : "grid";
    for (const localLayout of [null, other]) {
      await assert.rejects(
        createNodeEngine({}, { loadTransport: factory.loadTransport, localLayout }),
        /known capabilities do not match the Node artifact contract/i,
      );
    }
  }
});

test("Node catalogs admit outlined SVG on a custom native transport", async () => {
  const catalog = runtimeCatalog();
  catalog.capabilities.capability_ids.push("outlined-svg");
  catalog.capabilities.capability_ids.sort();
  const factory = transportFactory({ runtimeCatalogJson: () => JSON.stringify(catalog) });
  const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });
  assert.ok(engine.runtimeCatalog.capabilities.capability_ids.includes("outlined-svg"));
  assert.deepEqual(engine.runtimeCatalog.capabilities.output_ids, ["draw-list-json", "svg"]);
  await engine.dispose();
  await assert.rejects(
    createNodeEngine({}, { loadTransport: factory.loadTransport, candidate: "node-wasm" }),
    /known capabilities do not match the Node artifact contract/i,
  );
});

test("runtime catalog validates logical parser family sets", async () => {
  for (const families of [undefined, ["gantt", "flowchart"], ["flowchart", "flowchart"], ["error"]]) {
    const catalog = runtimeCatalog();
    catalog.registry.diagram_families = families;
    const factory = transportFactory({ runtimeCatalogJson: () => JSON.stringify(catalog) });
    await assert.rejects(createNodeEngine({}, { loadTransport: factory.loadTransport }), /registry metadata/i);
  }
  const factory = transportFactory({ runtimeCatalogJson: () => JSON.stringify(runtimeCatalog()) });
  const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });
  assert.deepEqual(engine.runtimeCatalog.registry.diagram_families, ["flowchart", "gitGraph"]);
  await engine.dispose();
});

test("runtime catalog identifiers enforce the shared exact UTF-8 field ceiling", async () => {
  const exactCatalog = runtimeCatalog();
  exactCatalog.capabilities.capability_ids.push(
    "z".repeat(NODE_TRANSPORT_FIELD_LIMITS.capability_id_utf8_bytes),
  );
  exactCatalog.capabilities.capability_ids.sort();
  const exactFactory = transportFactory({
    runtimeCatalogJson: () => JSON.stringify(exactCatalog),
  });
  const engine = await createNodeEngine({}, { loadTransport: exactFactory.loadTransport });
  await engine.dispose();

  const oversizedCatalog = structuredClone(exactCatalog);
  oversizedCatalog.capabilities.capability_ids[oversizedCatalog.capabilities.capability_ids.length - 1] +=
    "z";
  const oversizedFactory = transportFactory({
    runtimeCatalogJson: () => JSON.stringify(oversizedCatalog),
  });
  await assert.rejects(
    createNodeEngine({}, { loadTransport: oversizedFactory.loadTransport }),
    /field limit/i,
  );
});

test("runtime catalog preserves unknown future output contracts without weakening the known profile", async () => {
  const catalog = runtimeCatalog();
  catalog.capabilities.capability_ids = [
    ...catalog.capabilities.capability_ids,
    "future-image",
  ].sort();
  catalog.capabilities.output_ids.push("future-image");
  catalog.capabilities.output_ids.sort();
  catalog.capabilities.operation_ids = [
    ...catalog.capabilities.operation_ids,
    "future-render",
  ].sort();
  catalog.option_group_ids = [
    ...catalog.option_group_ids,
    "future-raster",
  ].sort();
  catalog.output_contracts = [
    {
      id: "future-image",
      media_type: "image/future",
      system_fonts: {
        source_id: "future-font-source",
        discovery: "first-use",
        cache_scope: "process-global",
        host_dependent: true,
        caller_configurable: false,
        resource_bounded: false,
        future_font_metadata: true,
      },
      embedded_images: {
        source_ids: ["future-data-url"],
        filesystem_access: false,
        network_access: false,
        caller_configurable: false,
        limits: {
          max_bytes_per_image: 16 * 1024 * 1024,
          max_total_bytes: 32 * 1024 * 1024,
          max_pixels_per_image: 16 * 1024 * 1024,
          max_total_pixels: 32 * 1024 * 1024,
          future_limit_metadata: true,
        },
        future_image_metadata: true,
      },
    },
    ...catalog.output_contracts,
  ].sort((left, right) => left.id.localeCompare(right.id));
  catalog.resources.limits[0].operation_ids = [
    ...catalog.resources.limits[0].operation_ids,
    "future-render",
  ].sort();
  const factory = transportFactory({
    runtimeCatalogJson() {
      return JSON.stringify(catalog);
    },
  });

  const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });
  assert.deepEqual(
    engine.runtimeCatalog.output_contracts.map(({ id }) => id),
    catalog.capabilities.output_ids,
  );
  const futureOutput = engine.runtimeCatalog.output_contracts.find(({ id }) => id === "future-image");
  assert.equal(futureOutput.system_fonts.future_font_metadata, true);
  assert.equal(futureOutput.embedded_images.limits.future_limit_metadata, true);
  await engine.dispose();
});

test("runtime catalog output contracts fail closed on ID and nested-shape drift", async () => {
  const futureContract = {
    id: "future-image",
    media_type: "image/future",
    system_fonts: {
      source_id: "future-font-source",
      discovery: "first-use",
      cache_scope: "process-global",
      host_dependent: true,
      caller_configurable: false,
      resource_bounded: false,
    },
    embedded_images: {
      source_ids: ["data-url"],
      filesystem_access: false,
      network_access: false,
      caller_configurable: false,
      limits: {
        max_bytes_per_image: 16 * 1024 * 1024,
        max_total_bytes: 32 * 1024 * 1024,
        max_pixels_per_image: 16 * 1024 * 1024,
        max_total_pixels: 32 * 1024 * 1024,
      },
    },
  };
  const addFutureOutput = (catalog, contract = futureContract) => {
    catalog.capabilities.capability_ids.push("future-image");
    catalog.capabilities.capability_ids.sort();
    catalog.capabilities.output_ids.splice(1, 0, "future-image");
    catalog.capabilities.operation_ids.push("future-render");
    catalog.capabilities.operation_ids.sort();
    catalog.output_contracts.splice(1, 0, contract);
    catalog.resources.limits[0].operation_ids.push("future-render");
    catalog.resources.limits[0].operation_ids.sort();
    return catalog;
  };
  const invalidCatalogs = [];

  const missingContracts = runtimeCatalog();
  delete missingContracts.output_contracts;
  invalidCatalogs.push(missingContracts);

  const missingOutputId = runtimeCatalog();
  missingOutputId.output_contracts = [];
  invalidCatalogs.push(missingOutputId);

  const extraOutputContract = runtimeCatalog();
  extraOutputContract.output_contracts.unshift(futureContract);
  invalidCatalogs.push(extraOutputContract);

  const knownMediaDrift = runtimeCatalog();
  knownMediaDrift.output_contracts[0].media_type = "image/png";
  invalidCatalogs.push(knownMediaDrift);

  const knownEnvironmentDrift = runtimeCatalog();
  knownEnvironmentDrift.output_contracts[0].system_fonts = {
    source_id: "future-font-source",
    discovery: "first-use",
    cache_scope: "process-global",
    host_dependent: true,
    caller_configurable: false,
    resource_bounded: false,
  };
  invalidCatalogs.push(knownEnvironmentDrift);

  const malformedFonts = addFutureOutput(runtimeCatalog(), structuredClone(futureContract));
  delete malformedFonts.output_contracts[1].system_fonts.discovery;
  invalidCatalogs.push(malformedFonts);

  const malformedImages = structuredClone(malformedFonts);
  malformedImages.output_contracts[1] = structuredClone(futureContract);
  malformedImages.output_contracts[1].embedded_images.filesystem_access = "false";
  invalidCatalogs.push(malformedImages);

  const malformedImageLimits = structuredClone(malformedFonts);
  malformedImageLimits.output_contracts[1] = structuredClone(futureContract);
  delete malformedImageLimits.output_contracts[1].embedded_images.limits.max_total_pixels;
  invalidCatalogs.push(malformedImageLimits);

  const malformedSourceIds = structuredClone(malformedFonts);
  malformedSourceIds.output_contracts[1] = structuredClone(futureContract);
  malformedSourceIds.output_contracts[1].embedded_images.source_ids = [
    "future-source",
    "data-url",
  ];
  invalidCatalogs.push(malformedSourceIds);

  for (const catalog of invalidCatalogs) {
    const factory = transportFactory({
      runtimeCatalogJson() {
        return JSON.stringify(catalog);
      },
    });
    await assert.rejects(
      createNodeEngine({}, { loadTransport: factory.loadTransport }),
      MermanInvalidTransportError,
    );
  }
});

function transportFactory(overrides = {}) {
  const calls = [];
  const createdWith = [];
  const createdIconPacks = [];
  const transportCalls = [];
  const transport = {
    async execute(requestJson, signal, timeoutMs) {
      const request = JSON.parse(requestJson);
      calls.push(request);
      transportCalls.push({ kind: "async", signal, timeoutMs });
      return success("<svg />", request.include_metadata !== false);
    },
    executeSync(requestJson, timeoutMs) {
      const request = JSON.parse(requestJson);
      calls.push(request);
      transportCalls.push({ kind: "sync", timeoutMs });
      return success("<svg />", request.include_metadata !== false);
    },
    runtimeCatalogJson() {
      return JSON.stringify(runtimeCatalog());
    },
    metadataJson(id) {
      return JSON.stringify({ id, future_metadata: true });
    },
    async dispose() {},
    ...overrides,
  };
  return {
    calls,
    createdWith,
    createdIconPacks,
    loadTransport: async (optionsJson, iconPacksJson) => {
      createdWith.push(JSON.parse(optionsJson));
      createdIconPacks.push(iconPacksJson);
      return transport;
    },
    transport,
    transportCalls,
  };
}

test("icon packs use a separate immutable constructor argument, including empty arrays", async () => {
  const packs = [{ json: '{"prefix":"test","icons":{}}', registrationName: "fleet" }];
  for (const iconPacks of [undefined, [], packs]) {
    const factory = transportFactory();
    const engine = await createNodeEngine({ iconPacks }, { loadTransport: factory.loadTransport });
    assert.equal(Object.hasOwn(factory.createdWith[0], "iconPacks"), false);
    assert.equal(factory.createdIconPacks[0], iconPacks === undefined ? undefined : JSON.stringify(iconPacks));
    if (iconPacks?.length) {
      iconPacks[0].json = "changed after admission";
      assert.match(factory.createdIconPacks[0], /prefix/);
    }
    await engine.dispose();
  }
});

test("icon pack wire shape rejects host acquisition and non-string content before loading", async () => {
  for (const iconPacks of [
    null, {}, [{ json: {} }], [{ url: "https://example.invalid/pack.json" }],
    [{ json: "{}", registrationName: 1 }], [{ json: "{}", load: () => "{}" }],
  ]) {
    const factory = transportFactory();
    await assert.rejects(
      createNodeEngine({ iconPacks }, { loadTransport: factory.loadTransport }), TypeError,
    );
    assert.equal(factory.createdWith.length, 0);
  }
});

test("createNodeEngine rejects control-char icon pack envelope overflow before stringify while forwarding fixed-limit violations", async (context) => {
  const sharedControlChunk = "\u0000".repeat(2_000_000);
  const oversizedPacks = Array.from({ length: 17 }, () => ({ json: sharedControlChunk }));
  let arrayStringifyCalls = 0;
  const originalStringify = JSON.stringify;
  context.mock.method(JSON, "stringify", (value, ...rest) => {
    if (Array.isArray(value)) arrayStringifyCalls += 1;
    return originalStringify(value, ...rest);
  });

  const overflowFactory = transportFactory();
  await assert.rejects(
    createNodeEngine({ iconPacks: oversizedPacks }, { loadTransport: overflowFactory.loadTransport }),
    {
      name: "MermanInvalidTransportError",
      code: "MERMAN_INVALID_TRANSPORT",
      message: /iconPacks exceeds the \d+-byte wire limit/i,
    },
  );
  assert.equal(arrayStringifyCalls, 0);
  assert.equal(overflowFactory.createdWith.length, 0);
  assert.equal(overflowFactory.createdIconPacks.length, 0);

  let toctouCalls = 0;
  const toctouPack = {
    get json() {
      toctouCalls += 1;
      return toctouCalls === 1 ? "{}" : { toJSON: () => "evil" };
    },
  };
  const toctouFactory = transportFactory();
  await assert.rejects(
    createNodeEngine({ iconPacks: [toctouPack] }, { loadTransport: toctouFactory.loadTransport }),
    TypeError,
  );
  assert.equal(toctouCalls, 0);
  assert.equal(toctouFactory.createdWith.length, 0);

  const densePackLimitFactory = transportFactory();
  const denseTooManyPacks = new Array(ICON_PACK_MAX_ENVELOPE_PACKS + 1).fill({ json: "" });
  await assert.rejects(
    createNodeEngine(
      { iconPacks: denseTooManyPacks },
      { loadTransport: densePackLimitFactory.loadTransport },
    ),
    {
      name: "MermanInvalidTransportError",
      code: "MERMAN_INVALID_TRANSPORT",
      message: new RegExp(`exceeds the ${ICON_PACK_MAX_ENVELOPE_PACKS}-pack wire limit`),
    },
  );
  assert.equal(arrayStringifyCalls, 0);
  assert.equal(densePackLimitFactory.createdWith.length, 0);

  // Small payloads violating Rust fixed constructor limits (17/32 packs, 65-byte registrationName)
  // must still cross to the transport so Rust produces canonical MERMAN_RESOURCE_LIMIT_EXCEEDED.
  const seventeenSmallPacks = Array.from({ length: 17 }, () => ({
    json: '{"prefix":"test","icons":{}}',
  }));
  const thirtyTwoSmallPacks = Array.from({ length: 32 }, () => ({
    json: '{"prefix":"test","icons":{}}',
  }));
  const longRegistrationName = [{ json: '{"icons":{}}', registrationName: "a".repeat(65) }];
  for (const iconPacks of [seventeenSmallPacks, thirtyTwoSmallPacks, longRegistrationName]) {
    const factory = transportFactory();
    const engine = await createNodeEngine({ iconPacks }, { loadTransport: factory.loadTransport });
    assert.equal(factory.createdIconPacks.length, 1);
    assert.equal(factory.createdIconPacks[0], originalStringify(iconPacks));
    await engine.dispose();
  }
});

test("default construction is explicit deterministic interactive policy", async () => {
  const factory = transportFactory();
  const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });

  assert.deepEqual(factory.createdWith, [
    {
      version: BINDING_OPTIONS_SCHEMA_VERSION,
      runtime_policy: "deterministic",
      resources: { profile: "interactive" },
    },
  ]);

  const rendered = engine.renderSvg("flowchart TD\nA --> B");
  assert.ok(rendered instanceof Promise);
  assert.equal(await rendered, "<svg />");
  assert.deepEqual(factory.calls, [
    {
      operation_id: "svg",
      source: "flowchart TD\nA --> B",
      uri: null,
      include_metadata: false,
    },
  ]);
  await engine.dispose();
});

test("construction preserves an explicit null text measurement selector", async () => {
  const factory = transportFactory();
  const engine = await createNodeEngine(
    { bindingOptions: { environment: { text_measurement: null } } },
    { loadTransport: factory.loadTransport },
  );

  assert.deepEqual(factory.createdWith[0].environment, { text_measurement: null });
  await engine.dispose();
});

test("binding option defaults can exhaust an otherwise admissible byte or member budget", async () => {
  const limits = NODE_TRANSPORT_LIMITS.binding_options;
  const normalizedOverhead = Buffer.byteLength(
    `{"payload":"","version":${BINDING_OPTIONS_SCHEMA_VERSION},"runtime_policy":"deterministic","resources":{"profile":"interactive"}}`,
  );
  const exactOptions = { payload: "x".repeat(limits.max_utf8_bytes - normalizedOverhead) };
  const exactFactory = transportFactory();
  const exactEngine = await createNodeEngine(
    { bindingOptions: exactOptions }, { loadTransport: exactFactory.loadTransport },
  );
  assert.equal(Buffer.byteLength(JSON.stringify(exactFactory.createdWith[0])), limits.max_utf8_bytes);
  await exactEngine.dispose();
  exactOptions.payload += "x";
  await assert.rejects(
    createNodeEngine({ bindingOptions: exactOptions }, { loadTransport: exactFactory.loadTransport }),
    MermanInvalidTransportError,
  );
  assert.equal(exactFactory.createdWith.length, 1);

  const options = {
    payload: "x".repeat(limits.max_utf8_bytes - Buffer.byteLength('{"payload":""}')),
  };
  assert.equal(
    Buffer.byteLength(JSON.stringify(options)),
    limits.max_utf8_bytes,
  );
  assert.doesNotThrow(() => normalizeBindingOptions(options));
  const byteFactory = transportFactory();
  await assert.rejects(
    createNodeEngine({ bindingOptions: options }, { loadTransport: byteFactory.loadTransport }),
    /wire limit/i,
  );
  assert.equal(byteFactory.createdWith.length, 0);
  assert.deepEqual(Object.keys(options), ["payload"]);

  const members = Object.fromEntries(
    Array.from({ length: limits.max_members - 4 }, (_, index) => [
      `k${index.toString(36)}`, null,
    ]),
  );
  const memberFactory = transportFactory();
  const engine = await createNodeEngine(
    { bindingOptions: members },
    { loadTransport: memberFactory.loadTransport },
  );
  assert.equal(Object.keys(memberFactory.createdWith[0]).length, limits.max_members - 1);
  await engine.dispose();
  members.extra = null;
  await assert.rejects(
    createNodeEngine({ bindingOptions: members }, { loadTransport: memberFactory.loadTransport }),
    /member-work limit/i,
  );
  assert.equal(memberFactory.createdWith.length, 1);
  assert.equal(Object.hasOwn(members, "version"), false);
});

test("binding options classify isolated surrogates against the remaining JSON wire budget", async () => {
  const limits = NODE_TRANSPORT_LIMITS.binding_options;
  const rejectOptions = (bindingOptions, message) =>
    assert.rejects(publicApi.createNodeEngine({ bindingOptions }), {
      code: "MERMAN_INVALID_TRANSPORT", message,
    });
  const wireError = new RegExp(`bindingOptions exceeds the ${limits.max_utf8_bytes}-byte wire limit`);

  for (const [options, trailingBytes] of [
    [(padding) => ({ padding, value: "\ud800\u0000é" }), 1],
    [(padding) => ({ padding, ["é\udc00"]: null }), ":null}".length],
  ]) {
    const throughStringEnd = Buffer.byteLength(JSON.stringify(options(""))) - trailingBytes;
    const padding = "\u0000" + "x".repeat(limits.max_utf8_bytes - throughStringEnd - 6);
    await rejectOptions(options(padding), /isolated UTF-16 surrogate/i);
    await rejectOptions(options(`${padding}x`), wireError);
  }

  const tail = "x".repeat(limits.max_string_utf8_bytes - 2);
  for (const firstCharacter of ["\ufffd", "\ud800"]) {
    await rejectOptions({ padding: "prefix", value: firstCharacter + tail }, wireError);
  }
});

test("native and WASM constructors use identical bounded snapshots without mutating input", async () => {
  const limits = NODE_TRANSPORT_LIMITS.binding_options;
  const shared = Object.freeze([Object.freeze({ escaped: '"\\\u0000é😀' })]);
  const input = Object.freeze({ first: shared, second: shared });
  const cycle = {};
  cycle.self = cycle;
  let hookCalls = 0;
  const hook = () => { hookCalls += 1; };
  const invalidInputs = [
    [cycle, TypeError, /cyclic references/i],
    [{ value: new Array(1) }, TypeError, /holes/i],
    [{ value: new Map() }, TypeError, /plain objects/i],
    [{ value: "\ud800" }, MermanInvalidTransportError, /surrogate/i],
    [{ toJSON: hook }, TypeError, /JSON wire value/i],
    [Object.defineProperty({}, "value", { enumerable: true, get: hook }), TypeError, /data property/i],
    [{ value: "\u0000".repeat(Math.floor(limits.max_utf8_bytes / 6)) }, MermanInvalidTransportError, /wire limit/i],
    [{
      first: "x".repeat(Math.floor(limits.max_utf8_bytes * 0.6)),
      second: "x".repeat(Math.floor(limits.max_utf8_bytes * 0.6)),
    }, MermanInvalidTransportError, /wire limit/i],
  ];
  const optionsByKind = [];
  for (const kind of ["napi", "wasm"]) {
    const createdWith = [];
    class CandidateEngine {
      constructor(optionsJson) {
        createdWith.push(optionsJson);
      }
      execute() {
        return success();
      }
      executeSync() {
        return success();
      }
      metadataJson() {
        return "{}";
      }
      runtimeCatalogJson() {
        return JSON.stringify(runtimeCatalog());
      }
      dispose() {}
    }
    const binding = {
      NativeEngine: CandidateEngine,
      WasmEngine: CandidateEngine,
      transportIdentityJson: () => JSON.stringify({
        schema_version: 1,
        package_id: NODE_WIRE_CONTRACT.package_id,
        artifact_id: NODE_WIRE_CONTRACT.artifact_id,
        package_version: PACKAGE_VERSION,
        transport_kind: kind,
        transport_api_version: NODE_WIRE_CONTRACT.transport_api_version,
        binding_result_payload_version: NODE_WIRE_CONTRACT.binding_result_payload_version,
        capability_descriptor_digest: CAPABILITY_DESCRIPTOR_DIGEST,
        wire_contract: NODE_WIRE_CONTRACT,
      }),
    };
    const loadTransport = (optionsJson) => kind === "napi"
      ? loadNativeTransport(optionsJson, {
        platform: "darwin", arch: "arm64", loadPackage: () => binding,
      })
      : loadNodeWasmTransport(optionsJson, {
        modulePath: "candidate:node-wasm", loadModule: async () => binding,
      });
    const engine = await createNodeEngine({ bindingOptions: input }, { loadTransport });
    optionsByKind.push(createdWith[0]);
    assert.equal(input.first, input.second);
    assert.equal(Object.hasOwn(input, "version"), false);
    await engine.dispose();

    const exact = { values: Array(limits.max_members - 5).fill(null) };
    const exactEngine = await createNodeEngine({ bindingOptions: exact }, { loadTransport });
    await exactEngine.dispose();
    exact.values.push(null);
    await assert.rejects(
      createNodeEngine({ bindingOptions: exact }, { loadTransport }),
      MermanInvalidTransportError,
    );
    for (const [bindingOptions, errorType, message] of invalidInputs) {
      await assert.rejects(
        createNodeEngine({ bindingOptions }, { loadTransport }),
        (error) => {
          assert.ok(error instanceof errorType);
          assert.match(error.message, message);
          return true;
        },
      );
    }
    assert.equal(createdWith.length, 2);
    assert.equal(Object.hasOwn(exact, "resources"), false);
  }
  assert.equal(hookCalls, 0);
  assert.equal(optionsByKind[0], optionsByKind[1]);
});

test("generic operations preserve request-local options JSON", async () => {
  const factory = transportFactory();
  const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });
  const optionsJson = JSON.stringify({
    resources: { limits: { max_source_bytes: 4096 } },
  });

  await engine.executeOperation({
    operationId: "svg",
    source: "flowchart TD\nA --> B",
    optionsJson,
  });

  assert.deepEqual(factory.calls, [
    {
      operation_id: "svg",
      source: "flowchart TD\nA --> B",
      uri: null,
      options_json: optionsJson,
    },
  ]);
  await engine.dispose();
});

test("operation deadlines use the additive request control field", async () => {
  const factory = transportFactory();
  const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });
  const request = { operationId: "svg", source: "flowchart TD\nA --> B" };

  await engine.executeOperation(request, { timeoutMs: 25 });
  engine.executeOperationSync(request, { timeoutMs: 0 });

  assert.deepEqual(factory.calls, [
    {
      operation_id: "svg",
      source: "flowchart TD\nA --> B",
      uri: null,
      operation_control: { timeout_ms: 25 },
    },
    {
      operation_id: "svg",
      source: "flowchart TD\nA --> B",
      uri: null,
      operation_control: { timeout_ms: 0 },
    },
  ]);
  assert.deepEqual(factory.transportCalls, [
    { kind: "async", signal: undefined, timeoutMs: 25 },
    { kind: "sync", timeoutMs: 0 },
  ]);
  for (const timeoutMs of [-1, 0.5, 0x1_0000_0000, Number.POSITIVE_INFINITY, "1"]) {
    await assert.rejects(
      engine.executeOperation(request, { timeoutMs }),
      /timeoutMs must be an integer from 0 through 4294967295/i,
    );
  }
  await engine.dispose();
});

test("already-aborted operations preserve canonical request precedence", async () => {
  const factory = transportFactory();
  const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });
  const controller = new AbortController();
  controller.abort();

  const malformedOptionsJson = "{";
  const cases = [
    {
      name: "unknown operation",
      request: {
        operationId: "unknown-operation",
        source: "flowchart TD\nA --> B",
        optionsJson: malformedOptionsJson,
      },
      error: /operation id `unknown-operation` is not callable/i,
    },
    {
      name: "required URI missing",
      request: {
        operationId: "document-analysis-json",
        source: "flowchart TD\nA --> B",
        optionsJson: malformedOptionsJson,
      },
      error: /requires a non-empty uri/i,
    },
    {
      name: "invalid source Unicode",
      request: {
        operationId: "svg",
        source: "\ud800",
        optionsJson: malformedOptionsJson,
      },
      error: /isolated UTF-16 surrogate/i,
    },
  ];

  for (const { name, request, error } of cases) {
    await assert.rejects(
      engine.executeOperation(request, { signal: controller.signal }),
      error,
      name,
    );
  }

  let optionsRead = false;
  const validRequest = {
    operationId: "svg",
    source: "flowchart TD\nA --> B",
    get optionsJson() {
      optionsRead = true;
      throw new Error("options should not be materialized after cancelled admission");
    },
  };

  await assert.rejects(
    engine.executeOperation(validRequest, { signal: controller.signal }),
    (error) => error?.name === "AbortError",
  );
  assert.equal(optionsRead, false);
  assert.equal(factory.calls.length, 0);
  await engine.dispose();

  await assert.rejects(
    engine.executeOperation(validRequest, { signal: controller.signal }),
    MermanDisposedError,
  );
  assert.equal(optionsRead, false);
});

test("operation URI policy normalizes empty values and rejects forbidden identifiers", async () => {
  const factory = transportFactory();
  const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });

  await engine.executeOperation({
    operationId: "svg",
    source: "flowchart TD\nA --> B",
    uri: "",
  });
  assert.deepEqual(factory.calls, [
    {
      operation_id: "svg",
      source: "flowchart TD\nA --> B",
      uri: null,
    },
  ]);

  await assert.rejects(
    engine.executeOperation({
      operationId: "svg",
      source: "flowchart TD\nA --> B",
      uri: "file:///diagram.mmd",
    }),
    /does not accept a uri/i,
  );
  assert.equal(factory.calls.length, 1);
  await engine.dispose();
});

test("operation request fields accept exact UTF-8 ceilings and reject plus one", async () => {
  const factory = transportFactory({
    async execute(requestJson) {
      const request = JSON.parse(requestJson);
      factory.calls.push(request);
      if (request.operation_id === "document-analysis-json") {
        return failure({ kind: "missing-capability", capabilityId: "analysis" });
      }
      return success("<svg />", request.include_metadata !== false);
    },
  });
  const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });

  const exactSource = "x".repeat(NODE_TRANSPORT_FIELD_LIMITS.source_utf8_bytes);
  assert.equal(await engine.renderSvg(exactSource), "<svg />");
  await assert.rejects(
    engine.renderSvg(`${exactSource}x`),
    /field limit/i,
  );
  const exactInvalidSource = `${exactSource.slice(3)}\ud800`;
  await assert.rejects(engine.renderSvg(exactInvalidSource), /isolated UTF-16 surrogate/i);
  await assert.rejects(engine.renderSvg(`${exactInvalidSource}x`), /field limit/i);

  const exactOptionsJson = "{}" + " ".repeat(
    NODE_TRANSPORT_FIELD_LIMITS.options_json_utf8_bytes - 2,
  );
  assert.equal(
    await engine.renderSvg("flowchart TD\nA", { optionsJson: exactOptionsJson }),
    "<svg />",
  );
  await assert.rejects(
    engine.renderSvg("flowchart TD\nA", { optionsJson: `${exactOptionsJson} ` }),
    /field limit|wire limit/i,
  );

  const exactUri = `file:///${"x".repeat(
    NODE_TRANSPORT_FIELD_LIMITS.uri_utf8_bytes - Buffer.byteLength("file:///"),
  )}`;
  await assert.rejects(
    engine.executeOperation({
      operationId: "document-analysis-json",
      source: "flowchart TD\nA",
      uri: exactUri,
    }),
    MermanOperationError,
  );
  await assert.rejects(
    engine.executeOperation({
      operationId: "document-analysis-json",
      source: "flowchart TD\nA",
      uri: "",
    }),
    /requires a non-empty uri/i,
  );
  await assert.rejects(
    engine.executeOperation({
      operationId: "document-analysis-json",
      source: "flowchart TD\nA",
      uri: `${exactUri}x`,
    }),
    /field limit/i,
  );

  assert.equal(factory.calls.length, 3);
  await engine.dispose();
});

test("generic operations invoke descriptor-owned SVG planning", async () => {
  const plan = {
    schema_version: 1,
    planned_operation_id: "svg",
    diagram_type: "flowchart-v2",
    required_capability_ids: [],
    missing_capability_ids: [],
    ready: true,
  };
  const factory = transportFactory();
  factory.transport.execute = async (requestJson) => {
    const request = JSON.parse(requestJson);
    factory.calls.push(request);
    return jsonSuccess(request.operation_id, plan, request.include_metadata !== false);
  };
  const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });

  const result = await engine.executeOperation({
    operationId: "svg-plan-json",
    source: "flowchart TD\nA --> B",
  });

  assert.equal(result.operation_id, "svg-plan-json");
  assert.equal(result.media_type, "application/json");
  assert.deepEqual(JSON.parse(result.data), plan);
  assert.deepEqual(factory.calls, [
    {
      operation_id: "svg-plan-json",
      source: "flowchart TD\nA --> B",
      uri: null,
    },
  ]);
  await engine.dispose();
});

test("named metadata and SVG-plan helpers preserve text JSON payloads", async () => {
  const plan = {
    schema_version: 1,
    planned_operation_id: "svg",
    ready: true,
    future_plan_metadata: { source: "descriptor" },
  };
  const metadataCalls = [];
  const factory = transportFactory({
    async execute(requestJson) {
      const request = JSON.parse(requestJson);
      factory.calls.push(request);
      return jsonSuccess(request.operation_id, plan, request.include_metadata !== false);
    },
    executeSync(requestJson) {
      const request = JSON.parse(requestJson);
      factory.calls.push(request);
      return jsonSuccess(request.operation_id, plan, request.include_metadata !== false);
    },
    metadataJson(id) {
      metadataCalls.push(id);
      return JSON.stringify({ id, future_metadata: { preserved: true } });
    },
  });
  const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });

  assert.equal(
    engine.metadataJson("supported-diagrams"),
    JSON.stringify({
      id: "supported-diagrams",
      future_metadata: { preserved: true },
    }),
  );
  const source = "flowchart TD\nA --> B";
  const optionsJson = '{ "svg": { "diagram_id": "raw-plan-id" } }';
  assert.equal(await engine.svgPlanJson(source), JSON.stringify(plan));
  assert.equal(engine.svgPlanJsonSync(source), JSON.stringify(plan));
  assert.equal(await engine.svgPlanJson(source, { optionsJson }), JSON.stringify(plan));
  assert.equal(engine.svgPlanJsonSync(source, { optionsJson }), JSON.stringify(plan));
  const unsupportedId = { name: "TypeError", message: /diagramId is only supported/ };
  await assert.rejects(engine.svgPlanJson(source, { diagramId: "plan-id" }), unsupportedId);
  assert.throws(
    () => engine.svgPlanJsonSync(source, { diagramId: "plan-id", optionsJson }),
    unsupportedId,
  );
  assert.deepEqual(metadataCalls, ["supported-diagrams"]);
  const request = {
    operation_id: "svg-plan-json",
    source,
    uri: null,
    include_metadata: false,
  };
  const requestWithOptions = { ...request, options_json: optionsJson };
  assert.deepEqual(factory.calls, [request, request, requestWithOptions, requestWithOptions]);
  await engine.dispose();
  assert.throws(
    () => engine.metadataJson("supported-diagrams"),
    MermanDisposedError,
  );
});

test("asynchronous SVG methods reject invalid options instead of throwing synchronously", async () => {
  const factory = transportFactory();
  const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });
  try {
    const source = "flowchart TD\nA --> B";
    await assert.rejects(engine.renderSvg(source, null), TypeError);
    await assert.rejects(engine.svgPlanJson(source, null), TypeError);
    assert.throws(() => engine.renderSvgSync(source, null), TypeError);
    assert.throws(() => engine.svgPlanJsonSync(source, null), TypeError);
    assert.deepEqual(factory.calls, []);
  } finally {
    await engine.dispose();
  }
});

test("SVG convenience methods encode typed options and reject ambiguous options", async () => {
  const calls = [];
  const plan = { planned_operation_id: "svg", ready: true };
  function execute(requestJson) {
    const request = JSON.parse(requestJson);
    calls.push(request);
    return request.operation_id === "svg"
      ? success("<svg />", false)
      : jsonSuccess("svg-plan-json", plan, false);
  }
  const factory = transportFactory({ execute, executeSync: execute });
  const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });
  const source = "flowchart TD\nA --> B";
  const options = { svg: { pipeline: "static", diagram_id: "preview" }, parse: { suppress_errors: false } };
  try {
    assert.equal(await engine.renderSvg(source, { options }), "<svg />");
    assert.equal(engine.renderSvgSync(source, { options }), "<svg />");
    assert.equal(await engine.svgPlanJson(source, { options }), JSON.stringify(plan));
    assert.equal(engine.svgPlanJsonSync(source, { options }), JSON.stringify(plan));
    assert.deepEqual(calls.map((request) => JSON.parse(request.options_json)), [
      options, options, options, options,
    ]);

    const conflict = { options, optionsJson: "{}" };
    const expected = { name: "TypeError", message: /options and optionsJson cannot be used together/ };
    await assert.rejects(engine.renderSvg(source, conflict), expected);
    await assert.rejects(engine.svgPlanJson(source, conflict), expected);
    assert.throws(() => engine.renderSvgSync(source, conflict), expected);
    assert.throws(() => engine.svgPlanJsonSync(source, conflict), expected);
    assert.equal(calls.length, 4);
  } finally {
    await engine.dispose();
  }
});

test("DrawList convenience and generic methods forward typed marker expansion", async () => {
  const source = "flowchart LR\nA --> B";
  const options = { draw_list: { expand_markers: true } };
  const drawList = { schemaVersion: 1, markers: [] };
  const execute = (requestJson) => {
    const request = JSON.parse(requestJson);
    assert.equal(request.operation_id, "draw-list-json");
    assert.equal(request.source, source);
    assert.deepEqual(JSON.parse(request.options_json), options);
    return jsonSuccess(request.operation_id, drawList, request.include_metadata !== false);
  };
  const factory = transportFactory({ execute, executeSync: execute });
  const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });
  try {
    assert.equal(await engine.drawListJson(source, { options }), JSON.stringify(drawList));
    assert.equal(engine.drawListJsonSync(source, { optionsJson: JSON.stringify(options) }), JSON.stringify(drawList));
    const request = { operationId: "draw-list-json", source, options };
    const result = await engine.executeOperation(request);
    assert.deepEqual(engine.executeOperationSync(request), result);
    assert.equal(result.media_type, "application/json");
    assert.deepEqual(JSON.parse(result.data), drawList);
    await assert.rejects(engine.executeOperation({ ...request, optionsJson: "{}" }), /cannot be used together/);
    assert.throws(() => engine.executeOperationSync({ ...request, optionsJson: "{}" }), /cannot be used together/);
  } finally {
    await engine.dispose();
  }
});

test("both API 3 transports keep JSON and SVG when the binary extension is absent", async () => {
  for (const forwardsAbortSignal of [false, true]) {
    const wire = (text) => JSON.parse(text).operation_id === "svg"
      ? success("<svg />", false) : jsonSuccess("draw-list-json", { schemaVersion: 1 }, false);
    const { transport } = transportFactory({ execute: wire, executeSync: wire });
    const wrapped = wrapCandidateEngine(transport, "older producer", { forwardsAbortSignal });
    const engine = await createNodeEngine({}, { loadTransport: async () => wrapped });
    const unsupported = (error) => error instanceof MermanOperationError &&
      error.code === "MERMAN_UNSUPPORTED_OPERATION" && error.capabilityId === "draw-list";
    try {
      await assert.rejects(engine.drawListBinary("source"), unsupported);
      assert.throws(() => engine.drawListBinarySync("source"), unsupported);
      assert.equal(await engine.renderSvg("source"), "<svg />");
      assert.equal(engine.renderSvgSync("source"), "<svg />");
      assert.equal(await engine.drawListJson("source"), '{"schemaVersion":1}');
      assert.equal(engine.drawListJsonSync("source"), '{"schemaVersion":1}');
    } finally {
      await engine.dispose();
    }
  }
});

test("binary DrawList bypasses JSON success decoding and shares the bounded executor", async () => {
  const source = "sequenceDiagram\nA->>B: 你好 🌍";
  const options = { draw_list: { expand_markers: true } };
  const bytes = new Uint8Array(16).subarray(3, 11);
  const started = deferred();
  const release = deferred();
  const { transport } = transportFactory({
    execute() { assert.fail("unexpected JSON fallback"); },
    executeSync() { assert.fail("unexpected JSON fallback"); },
    executeDrawListBinarySync(text, timeout) {
      if (timeout === 0) throw cancellationFailure("deadline_exceeded", "admission");
      const request = JSON.parse(text);
      assert.equal(request.operation_id, "draw-list-json");
      assert.equal(request.include_metadata, false);
      assert.equal(request.source, source);
      assert.deepEqual(JSON.parse(request.options_json), options);
      assert.equal(request.operation_control.timeout_ms, timeout);
      return bytes;
    },
    async executeDrawListBinary(text, timeout) {
      started.resolve();
      await release.promise;
      return this.executeDrawListBinarySync(text, timeout);
    },
  });
  const wrapped = wrapCandidateEngine(transport, "WASM without direct SVG");
  const engine = await createNodeEngine({ maxQueue: 1 }, { loadTransport: async () => wrapped });
  const request = { options, timeoutMs: 42 };
  const check = (result) => {
    assert.ok(Buffer.isBuffer(result));
    assert.equal(result.buffer, bytes.buffer);
    assert.equal(result.byteOffset, bytes.byteOffset);
    assert.equal(result.byteLength, bytes.byteLength);
  };
  check(engine.drawListBinarySync(source, request));
  assert.throws(() => engine.drawListBinarySync(source, { timeoutMs: 0 }), MermanOperationError);
  assert.throws(() => engine.drawListBinarySync(source, { options, optionsJson: "{}" }), TypeError);
  assert.throws(() => engine.drawListBinarySync(source, { diagramId: "x" }), TypeError);
  const aborted = { signal: AbortSignal.abort(), optionsJson: "{" };
  await assert.rejects(engine.drawListJson(source, aborted), { name: "AbortError" });
  await assert.rejects(engine.drawListBinary(source, aborted), { name: "AbortError" });
  await assert.rejects(engine.drawListBinary(source, { ...aborted, timeoutMs: -1 }), RangeError);
  const active = engine.drawListBinary(source, request);
  await started.promise;
  assert.throws(() => engine.drawListBinarySync(source), /drawListBinarySync/);
  const controller = new AbortController();
  const queued = engine.drawListBinary(source, { signal: controller.signal });
  await assert.rejects(engine.drawListBinary(source), MermanQueueSaturatedError);
  controller.abort();
  await assert.rejects(queued, { name: "AbortError" });
  const disposing = engine.dispose();
  release.resolve();
  check(await active);
  await disposing;
  await assert.rejects(engine.drawListBinary(source), MermanDisposedError);
  assert.throws(() => engine.drawListBinarySync(source), MermanDisposedError);
});

test("binary DrawList rejects oversized output and errors without matching controls", async (context) => {
  const { transport } = transportFactory({
    executeDrawListBinarySync() { return Buffer.alloc(NODE_TRANSPORT_FIELD_LIMITS.data_utf8_bytes + 1); },
    async executeDrawListBinary() { throw new Error(cancellationFailure("requested")); },
  });
  const wrapped = wrapCandidateEngine(transport, "native candidate", { forwardsAbortSignal: true });
  const engine = await createNodeEngine({}, { loadTransport: async () => wrapped });
  context.after(() => engine.dispose());
  assert.throws(() => engine.drawListBinarySync("source"), MermanInvalidTransportError);
  await assert.rejects(engine.drawListBinary("source"), MermanInvalidTransportError);
});

test("Node uses the Web DrawList view and its default materialization limit", async () => {
  const web = await import("../../web/src/draw-list-binary.ts");
  assert.equal(publicApi.openDrawList, web.openDrawList);
  assert.equal(publicApi.DEFAULT_MATERIALIZATION_BYTES, 64 * 1024 * 1024);
  assert.throws(() => publicApi.openDrawList(Buffer.from("MDLB")), RangeError);
});

test("prepared sources expose DrawList JSON and binary on N-API and WASM transports", async () => {
  const source = "flowchart LR\nA --> B";
  const options = { draw_list: { expand_markers: true } };
  const rawBytes = new Uint8Array(16).subarray(2, 12);
  for (const forwardsAbortSignal of [true, false]) {
    const calls = [];
    const { transport } = transportFactory({
      prepareSource(received) {
        assert.equal(received, source);
        return {
          renderSvgSync: () => "<svg />",
          drawListJsonSync(optionsJson, timeoutMs) {
            calls.push(["json", optionsJson, timeoutMs]);
            if (timeoutMs === 0) {
              const failure = cancellationFailure("deadline_exceeded", "admission");
              if (forwardsAbortSignal) return { errorJson: failure };
              throw failure;
            }
            return '{"schemaVersion":1,"markers":[]}';
          },
          drawListBinarySync(optionsJson, timeoutMs) {
            calls.push(["bin", optionsJson, timeoutMs]);
            if (timeoutMs === 0) {
              const failure = cancellationFailure("deadline_exceeded", "admission");
              throw forwardsAbortSignal ? new Error(failure) : failure;
            }
            return rawBytes;
          },
          dispose() {},
          free() {},
        };
      },
    });
    const wrapped = wrapCandidateEngine(transport, "prepared draw-list candidate", { forwardsAbortSignal });
    const engine = await createNodeEngine({}, { loadTransport: async () => wrapped });
    const prepared = engine.prepare(source);
    try {
      assert.equal(prepared.drawListJsonSync({ options, timeoutMs: 25 }), '{"schemaVersion":1,"markers":[]}');
      const bin = prepared.drawListBinarySync({ options, timeoutMs: 30 });
      assert.ok(Buffer.isBuffer(bin));
      assert.equal(bin.buffer, rawBytes.buffer);
      assert.equal(bin.byteOffset, rawBytes.byteOffset);
      assert.equal(bin.byteLength, rawBytes.byteLength);
      assert.deepEqual(calls, [
        ["json", JSON.stringify(options), 25],
        ["bin", JSON.stringify(options), 30],
      ]);
      assert.throws(() => prepared.drawListJsonSync({ timeoutMs: 0 }), MermanOperationError);
      assert.throws(() => prepared.drawListBinarySync({ timeoutMs: 0 }), MermanOperationError);
      assert.throws(() => prepared.drawListJsonSync({ diagramId: "x" }), TypeError);
      assert.throws(() => prepared.drawListBinarySync({ diagramId: "x" }), TypeError);
      assert.throws(() => prepared.drawListBinarySync({ options, optionsJson: "{}" }), TypeError);
      assert.throws(() => prepared.drawListBinarySync({ timeoutMs: -1 }), RangeError);
      prepared.dispose();
      assert.throws(() => prepared.drawListJsonSync(), MermanDisposedError);
      assert.throws(() => prepared.drawListBinarySync(), MermanDisposedError);
    } finally {
      await engine.dispose();
    }
  }
});

test("prepared DrawList reports missing-capability on older API 3 handles and rejects oversized binary output", async () => {
  for (const forwardsAbortSignal of [true, false]) {
    const { transport } = transportFactory({
      prepareSource: () => ({ renderSvgSync: () => "<svg />", dispose() {}, free() {} }),
    });
    const wrapped = wrapCandidateEngine(transport, "older prepared candidate", { forwardsAbortSignal });
    const engine = await createNodeEngine({}, { loadTransport: async () => wrapped });
    const prepared = engine.prepare("flowchart LR\nA --> B");
    const unsupported = (error) => error instanceof MermanOperationError &&
      error.code === "MERMAN_UNSUPPORTED_OPERATION" && error.capabilityId === "draw-list";
    try {
      assert.equal(prepared.renderSvgSync(), "<svg />");
      assert.throws(() => prepared.drawListJsonSync(), unsupported);
      assert.throws(() => prepared.drawListBinarySync(), unsupported);
    } finally {
      prepared.dispose();
      await engine.dispose();
    }
  }
  const { transport } = transportFactory({
    prepareSource: () => ({
      renderSvgSync: () => "<svg />",
      drawListBinarySync: () => Buffer.alloc(NODE_TRANSPORT_FIELD_LIMITS.data_utf8_bytes + 1),
      dispose() {},
      free() {},
    }),
  });
  const wrapped = wrapCandidateEngine(transport, "oversized prepared candidate", { forwardsAbortSignal: true });
  const engine = await createNodeEngine({}, { loadTransport: async () => wrapped });
  const prepared = engine.prepare("flowchart LR\nA --> B");
  try {
    assert.throws(() => prepared.drawListBinarySync(), MermanInvalidTransportError);
  } finally {
    prepared.dispose();
    await engine.dispose();
  }
});

test("themeCatalog returns schema 2 from the shared metadata route", async () => {
  const catalog = {
    schema_version: 2,
    presets: [{
      id: "studio", name: "Studio", description: "A reading theme", category: "reading",
      appearances: ["light", "dark"], default_appearance: "light",
      swatches: ["#f8fafc", "#ffffff", "#eff4fa", "#2563eb", "#0f172a", "#bfdbfe"],
    }],
    mermaid_themes: ["dark"],
    families: [{ id: "flowchart", capabilities: 17 }],
  };
  const calls = [];
  const factory = transportFactory({
    metadataJson(id) {
      calls.push(id);
      return JSON.stringify(catalog);
    },
  });
  const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });
  try {
    assert.deepEqual(engine.themeCatalog(), catalog);
    assert.deepEqual(calls, ["theme-catalog"]);
    catalog.schema_version = 1;
    assert.throws(() => engine.themeCatalog(), /unsupported theme catalog schema/i);
  } finally {
    await engine.dispose();
  }
  assert.throws(() => engine.themeCatalog(), MermanDisposedError);
});

test("theme helpers queue generic operations and preserve raw document diagnostics", async () => {
  const document = {
    schema_version: 2, id: "my-theme", extends: "studio", seed: { accent: "#0052cc" },
  };
  const preset = { schema_version: 2, id: "studio", default_appearance: "light" };
  const notice = { kind: "contrast_adjusted", foreground: "text.primary", color: "#cccccc" };
  const resolution = { ok: true, resolved: { appearance: "dark" }, notices: [notice] };
  const diagnostic = {
    ok: false, path: ".", line: 3, column: 18, message: "duplicate key `schema_version`",
  };
  const raw = '{\n  "schema_version": 2,\n  "schema_version": 2\n}';
  const factory = transportFactory();
  factory.transport.execute = async (requestJson) => {
    const request = JSON.parse(requestJson);
    factory.calls.push(request);
    const { operation_id, source, include_metadata } = request;
    if (operation_id === "export-theme-preset") {
      return jsonSuccess(operation_id, preset, include_metadata !== false);
    }
    const result = typeof JSON.parse(source).document === "string" ? diagnostic : resolution;
    return jsonSuccess(operation_id, result, include_metadata !== false);
  };
  const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });
  try {
    assert.deepEqual(await engine.exportThemePreset("studio"), preset);
    assert.deepEqual(factory.calls.at(-1), {
      operation_id: "export-theme-preset", source: "studio", uri: null, include_metadata: false,
    });

    assert.deepEqual(await engine.resolveTheme(document, {
      appearance: "dark", auto_fix_contrast: true, timeoutMs: 42,
    }), resolution);
    const request = factory.calls.at(-1);
    assert.equal(request.operation_id, "resolve-theme");
    assert.equal(request.include_metadata, false);
    assert.deepEqual(request.operation_control, { timeout_ms: 42 });
    assert.deepEqual(JSON.parse(request.source), { document, appearance: "dark", auto_fix_contrast: true });

    assert.deepEqual(await engine.resolveTheme(raw), diagnostic);
    assert.deepEqual(JSON.parse(factory.calls.at(-1).source), { document: raw });

    const callsBeforeRejection = factory.calls.length;
    await assert.rejects(engine.resolveTheme({ ...document, form: { radius: NaN } }), /JSON|finite/i);
    await assert.rejects(engine.resolveTheme(null), TypeError);
    await assert.rejects(engine.exportThemePreset({ preset: "studio" }), TypeError);
    await assert.rejects(engine.resolveTheme(document, { signal: AbortSignal.abort() }), { name: "AbortError" });
    assert.equal(factory.calls.length, callsBeforeRejection);
  } finally {
    await engine.dispose();
  }
  await assert.rejects(engine.resolveTheme(document), MermanDisposedError);
});

test("metadata helper rejects non-text, oversized, unadvertised, and typed-error responses", async () => {
  const directObjectFactory = transportFactory({
    metadataJson(id) {
      return { id };
    },
  });
  const directObjectEngine = await createNodeEngine(
    {},
    { loadTransport: directObjectFactory.loadTransport },
  );
  assert.throws(
    () => directObjectEngine.metadataJson("supported-diagrams"),
    MermanInvalidTransportError,
  );
  assert.throws(
    () => directObjectEngine.metadataJson("future-metadata"),
    /not callable/i,
  );
  await directObjectEngine.dispose();

  const exactMetadata = "{}" + " ".repeat(
    NODE_TRANSPORT_LIMITS.metadata.max_utf8_bytes - 2,
  );
  const boundaryFactory = transportFactory({
    metadataJson() {
      return exactMetadata;
    },
  });
  const boundaryEngine = await createNodeEngine(
    {},
    { loadTransport: boundaryFactory.loadTransport },
  );
  assert.equal(boundaryEngine.metadataJson("supported-diagrams"), exactMetadata);
  boundaryFactory.transport.metadataJson = () => `${exactMetadata} `;
  assert.throws(
    () => boundaryEngine.metadataJson("supported-diagrams"),
    /wire limit/i,
  );
  await boundaryEngine.dispose();

  const typedErrorFactory = transportFactory({
    metadataJson() {
      throw new Error(failure({ kind: "unknown-operation" }));
    },
  });
  const typedErrorEngine = await createNodeEngine(
    {},
    { loadTransport: typedErrorFactory.loadTransport },
  );
  assert.throws(
    () => typedErrorEngine.metadataJson("supported-diagrams"),
    MermanOperationError,
  );
  await typedErrorEngine.dispose();
});

test("generic results preserve the candidate operation metadata JSON", async () => {
  const factory = transportFactory();
  const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });

  const result = await engine.executeOperation({
    operationId: "svg",
    source: "flowchart TD\nA --> B",
  });

  assert.equal(typeof result.metadata_json, "string");
  assert.deepEqual(JSON.parse(result.metadata_json), {
    version: 1,
    operation_id: "svg",
    media_type: "image/svg+xml",
    runtime_policy: "deterministic",
    byte_length: 7,
  });
  await engine.dispose();
});

test("SVG convenience calls request data only while generic results retain metadata", async () => {
  const factory = transportFactory();
  const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });
  const source = "flowchart TD\nA --> B";
  const result = await engine.executeOperation({ operationId: "svg", source });

  assert.equal(await engine.renderSvg(source), result.data);
  assert.equal(engine.renderSvgSync(source), result.data);
  assert.deepEqual(factory.calls.map(({ include_metadata }) => include_metadata), [
    undefined, false, false,
  ]);
  assert.equal(typeof result.metadata_json, "string");

  factory.transport.execute = async () => success();
  await assert.rejects(engine.renderSvg(source), /metadata for a data-only operation/i);
  await engine.dispose();
});

test("custom adapters cannot opt out of SVG envelope validation", async () => {
  const rawSvg = "<svg />";
  const factory = transportFactory({
    async execute() { return rawSvg; },
    executeSync() { return rawSvg; },
    async executeSvg() { assert.fail("custom adapter SVG method was called"); },
    executeSvgSync() { assert.fail("custom adapter SVG sync method was called"); },
    async executeSvgWithId() { assert.fail("custom adapter typed SVG method was called"); },
    executeSvgWithIdSync() { assert.fail("custom adapter typed SVG sync method was called"); },
    async executeDrawList() { assert.fail("custom adapter DrawList method was called"); },
    executeDrawListSync() { assert.fail("custom adapter DrawList sync method was called"); },
  });
  const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });
  try {
    const source = "flowchart TD\nA";
    await assert.rejects(engine.renderSvg(source), MermanInvalidTransportError);
    assert.throws(() => engine.renderSvgSync(source), MermanInvalidTransportError);
    await assert.rejects(engine.renderSvg(source, { diagramId: "unsafe-bypass" }), MermanInvalidTransportError);
    assert.throws(() => engine.renderSvgSync(source, { diagramId: "unsafe-bypass" }), MermanInvalidTransportError);
    await assert.rejects(engine.drawListJson(source), MermanInvalidTransportError);
    assert.throws(() => engine.drawListJsonSync(source), MermanInvalidTransportError);
  } finally {
    await engine.dispose();
  }
});

test("SVG diagramId reuses validated options on the generic transport", async (context) => {
  const factory = transportFactory();
  const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });
  try {
    const source = "flowchart LR\nA --> B";
    const diagramId = 'deployment: café 🧪 "quoted" \\ \r\n'.repeat(1024);
    const optionsJson = JSON.stringify({ svg: { diagram_id: diagramId } });
    const parse = JSON.parse;
    let optionParses = 0;
    context.mock.method(JSON, "parse", (text, reviver) => {
      if (text === optionsJson) optionParses += 1;
      return parse(text, reviver);
    });

    assert.equal(await engine.renderSvg(source, { diagramId }), "<svg />");
    assert.equal(engine.renderSvgSync(source, { diagramId }), "<svg />");
    assert.equal(optionParses, 0);

    assert.equal(engine.renderSvgSync(source, { optionsJson }), "<svg />");
    assert.equal(optionParses, 1);
    for (const request of factory.calls) {
      assert.equal(request.options_json, optionsJson);
      assert.equal(request.include_metadata, false);
    }
    assert.throws(() => engine.renderSvgSync(source, { diagramId, optionsJson: "{}" }), /cannot be used together/);
    assert.throws(() => engine.renderSvgSync(source, { diagramId: 42 }), /must be a string/);
    assert.throws(() => engine.renderSvgSync(source, { diagramId: "\ud800" }), /isolated UTF-16 surrogate/);
    await assert.rejects(engine.renderSvg(source, { diagramId, optionsJson: "{}" }), /cannot be used together/);
    assert.equal(factory.calls.length, 3);
  } finally {
    await engine.dispose();
  }
});

test("SVG diagramId fallback preserves raw field and UTF-16 error priority", async (context) => {
  const factory = transportFactory();
  const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });
  context.after(() => engine.dispose());

  const source = "flowchart LR\nA --> B";
  const fieldLimit = NODE_TRANSPORT_FIELD_LIMITS.options_json_utf8_bytes;
  const wireLimit = NODE_TRANSPORT_LIMITS.binding_options.max_utf8_bytes;
  const exactPrefix = "x".repeat(fieldLimit - 3);
  const escapedOverflow = "\0".repeat(Math.ceil(wireLimit / 6));
  const fieldError = new RegExp(`diagram_id exceeds the ${fieldLimit}-byte field limit`);
  const utf16Error = /isolated UTF-16 surrogate/;
  const cases = [
    [`\ud800${exactPrefix}x`, fieldError],
    [`${exactPrefix}x\udc00`, fieldError],
    [`${exactPrefix}\udc00`, utf16Error],
    [`${escapedOverflow}\ud800`, utf16Error],
    [escapedOverflow, new RegExp(`diagramId exceeds the ${wireLimit}-byte wire limit`)],
  ];
  for (const [diagramId, message] of cases) {
    const error = { code: "MERMAN_INVALID_TRANSPORT", message };
    assert.throws(() => engine.renderSvgSync(source, { diagramId }), error);
    await assert.rejects(engine.renderSvg(source, { diagramId }), error);
  }
  assert.deepEqual(factory.calls, []);
});

test("generic operations reject superseded request fields", async () => {
  const factory = transportFactory();
  const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });

  assert.throws(
    () => engine.executeOperationSync({
      operationId: "svg",
      source: "flowchart TD\nA --> B",
      formatOptions: { version: 1 },
    }),
    /unknown operation request field `formatOptions`/i,
  );
  assert.deepEqual(factory.calls, []);
  await engine.dispose();
});

test("construction validates and exposes the loaded artifact runtime catalog", async () => {
  const factory = transportFactory();
  const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });

  assert.deepEqual(engine.runtimeCatalog, runtimeCatalog());
  const callerCopy = engine.runtimeCatalog;
  callerCopy.capabilities.capability_ids.length = 0;
  assert.deepEqual(engine.runtimeCatalog, runtimeCatalog());
  await engine.dispose();

  const malformed = transportFactory({
    runtimeCatalogJson() {
      return JSON.stringify(runtimeCatalog({
        capabilities: {
          ...runtimeCatalog().capabilities,
          operation_ids: ["semantic-json"],
        },
      }));
    },
  });
  await assert.rejects(
    createNodeEngine({}, { loadTransport: malformed.loadTransport }),
    MermanInvalidTransportError,
  );
});

test("candidate construction decodes the runtime catalog once", async (context) => {
  const catalog = runtimeCatalog();
  const catalogText = `${JSON.stringify(catalog)}\n`;
  for (const kind of ["napi", "wasm"]) {
    await context.test(kind, async (candidateTest) => {
      const events = [];
      const identityText = JSON.stringify({
        schema_version: 1,
        package_id: NODE_WIRE_CONTRACT.package_id,
        artifact_id: NODE_WIRE_CONTRACT.artifact_id,
        package_version: PACKAGE_VERSION,
        transport_kind: kind,
        transport_api_version: NODE_WIRE_CONTRACT.transport_api_version,
        binding_result_payload_version: NODE_WIRE_CONTRACT.binding_result_payload_version,
        capability_descriptor_digest: CAPABILITY_DESCRIPTOR_DIGEST,
        wire_contract: NODE_WIRE_CONTRACT,
      });
      const parse = JSON.parse;
      candidateTest.mock.method(JSON, "parse", (text, reviver) => {
        if (text === identityText) events.push("decode identity");
        if (text === catalogText) events.push("decode catalog");
        return parse(text, reviver);
      });

      let reply = catalogText;
      let disposeCalls = 0;
      class CandidateEngine {
        constructor() { events.push("construct candidate"); }
        execute() {}
        executeSync() {}
        metadataJson() {}
        runtimeCatalogJson() {
          events.push("read candidate catalog");
          return reply;
        }
        dispose() { disposeCalls += 1; }
      }
      const binding = {
        NativeEngine: CandidateEngine,
        WasmEngine: CandidateEngine,
        transportIdentityJson() {
          events.push("read identity");
          return identityText;
        },
      };
      const load = (optionsJson) => kind === "napi"
        ? loadNativeTransport(optionsJson, { loadPackage: () => binding })
        : loadNodeWasmTransport(optionsJson, {
          modulePath: "candidate:node-wasm", loadModule: async () => binding,
        });
      let transport;
      const engine = await createNodeEngine({}, {
        async loadTransport(optionsJson) {
          transport = await load(optionsJson);
          return transport;
        },
      });
      try {
        assert.deepEqual(engine.runtimeCatalog, catalog);
        assert.equal(transport.runtimeCatalogJson(), catalogText);
      } finally {
        await engine.dispose();
      }
      const startupEvents = events.slice();
      candidateTest.diagnostic(JSON.stringify(startupEvents));

      const modified = await load("{}");
      modified.runtimeCatalogJson = () => catalog;
      await assert.rejects(
        createNodeEngine({}, { loadTransport: () => modified }),
        /runtime catalog must be JSON text/i,
      );

      reply = JSON.stringify(runtimeCatalog({
        capabilities: {
          ...catalog.capabilities,
          capability_ids: [...catalog.capabilities.capability_ids, "layout-grid"].sort(),
        },
      }));
      await assert.rejects(
        createNodeEngine({}, { loadTransport: load }),
        /known capabilities do not match the Node artifact contract/i,
      );
      assert.equal(disposeCalls, 3);
      assert.deepEqual(startupEvents, [
        "read identity", "decode identity", "construct candidate", "read candidate catalog",
        "decode catalog",
      ]);
    });
  }
});

test("construction disposes every unusable transport exactly once", async () => {
  const cases = [
    {
      name: "transport shape",
      options: {},
      overrides: { executeSync: undefined },
      expected: MermanInvalidTransportError,
    },
    {
      name: "runtime catalog",
      options: {},
      overrides: {
        runtimeCatalogJson() {
          return JSON.stringify(runtimeCatalog({ schema_version: 2 }));
        },
      },
      expected: MermanInvalidTransportError,
    },
    {
      name: "engine construction",
      options: { concurrency: 0 },
      overrides: {},
      expected: RangeError,
    },
  ];

  for (const item of cases) {
    let disposeCalls = 0;
    const factory = transportFactory({
      ...item.overrides,
      async dispose() {
        disposeCalls += 1;
      },
    });
    await assert.rejects(
      createNodeEngine(item.options, { loadTransport: factory.loadTransport }),
      item.expected,
      item.name,
    );
    assert.equal(disposeCalls, 1, item.name);
  }
});

test("construction cleanup never obscures the primary transport failure", async () => {
  const primary = new Error("runtime catalog probe failed");
  let disposeCalls = 0;
  const factory = transportFactory({
    runtimeCatalogJson() {
      throw primary;
    },
    async dispose() {
      disposeCalls += 1;
      throw new Error("dispose failed");
    },
  });

  await assert.rejects(
    createNodeEngine({}, { loadTransport: factory.loadTransport }),
    (error) => error === primary,
  );
  assert.equal(disposeCalls, 1);
});

test("runtime catalog validates text measurement and resource local relations", async () => {
  const invalidCatalogs = [];

  const missingProtocol = runtimeCatalog();
  delete missingProtocol.capabilities.text_measurement.protocol_version;
  invalidCatalogs.push(missingProtocol);

  const missingDeterministic = runtimeCatalog();
  missingDeterministic.capabilities.text_measurement.provider_ids = ["host-callback"];
  invalidCatalogs.push(missingDeterministic);

  const uncallableHostCallback = runtimeCatalog();
  uncallableHostCallback.capabilities.text_measurement.provider_ids = [
    "deterministic",
    "host-callback",
  ];
  invalidCatalogs.push(uncallableHostCallback);

  const malformedLimit = runtimeCatalog();
  malformedLimit.resources.limits = [{ id: "max-source-bytes" }];
  invalidCatalogs.push(malformedLimit);

  const staleOptionsSchema = runtimeCatalog();
  staleOptionsSchema.options_schema_versions = [1];
  invalidCatalogs.push(staleOptionsSchema);

  const malformedPayloadSchema = runtimeCatalog();
  malformedPayloadSchema.payload_schemas[0].version = 0;
  invalidCatalogs.push(malformedPayloadSchema);

  const unavailableLimitOperation = runtimeCatalog();
  unavailableLimitOperation.resources.limits[0].operation_ids = ["future-operation"];
  invalidCatalogs.push(unavailableLimitOperation);

  const malformedProfile = runtimeCatalog();
  malformedProfile.resources.profiles = [{
    id: "interactive",
    purpose: "Interactive rendering.",
    trust_assumption: "Untrusted input.",
    recommended_binding_default: true,
    limits: { max_source_bytes: -1 },
  }];
  invalidCatalogs.push(malformedProfile);

  const missingProfileLimit = runtimeCatalog();
  missingProfileLimit.resources.profiles[0].limits = {};
  invalidCatalogs.push(missingProfileLimit);

  const unknownDefaultProfile = runtimeCatalog();
  unknownDefaultProfile.resources.general_binding_default_profile = "missing";
  invalidCatalogs.push(unknownDefaultProfile);

  const duplicateLimit = runtimeCatalog();
  duplicateLimit.resources.limits.push({ ...duplicateLimit.resources.limits[0] });
  invalidCatalogs.push(duplicateLimit);

  const duplicateProfile = runtimeCatalog();
  duplicateProfile.resources.profiles.push({ ...duplicateProfile.resources.profiles[0] });
  invalidCatalogs.push(duplicateProfile);

  const nonrecommendedDefault = runtimeCatalog();
  nonrecommendedDefault.resources.general_binding_default_profile = "trusted-native";
  invalidCatalogs.push(nonrecommendedDefault);

  const multipleRecommendedProfiles = runtimeCatalog();
  multipleRecommendedProfiles.resources.profiles[1].recommended_binding_default = true;
  invalidCatalogs.push(multipleRecommendedProfiles);

  const hardCapOverridable = runtimeCatalog();
  hardCapOverridable.resources.limits[0].hard_cap = true;
  invalidCatalogs.push(hardCapOverridable);

  const hardCapUnbounded = runtimeCatalog();
  hardCapUnbounded.resources.limits[0].hard_cap = true;
  hardCapUnbounded.resources.limits[0].overridable = false;
  invalidCatalogs.push(hardCapUnbounded);

  for (const catalog of invalidCatalogs) {
    const factory = transportFactory({
      runtimeCatalogJson() {
        return JSON.stringify(catalog);
      },
    });
    await assert.rejects(
      createNodeEngine({}, { loadTransport: factory.loadTransport }),
      MermanInvalidTransportError,
    );
  }
});

test("runtime catalog follows descriptor-owned SVG compiled prerequisites", async () => {
  const descriptor = JSON.parse(
    readFileSync(
      path.join(repositoryRoot, "capabilities", "feature-surface-v1.json"),
      "utf8",
    ),
  );
  const pipelineOperations = descriptor.binding_operations.filter((operation) =>
    operation.compiled_prerequisites.includes("svg")
  );
  assert.deepEqual(
    NODE_BINDING_OPERATIONS,
    descriptor.binding_operations
      .map(({ id, maturity, compiled_prerequisites, input_kind }) => ({
        id,
        maturity,
        compiled_prerequisites,
        input_kind,
      }))
      .sort((left, right) => left.id.localeCompare(right.id)),
  );
  assert.notEqual(pipelineOperations.length, 0);
  const catalog = runtimeCatalog();
  const capabilityIds = new Set(catalog.capabilities.capability_ids);
  const outputIds = new Set(catalog.capabilities.output_ids);
  for (const operationId of catalog.capabilities.operation_ids) {
    const operation = descriptor.binding_operations.find(({ id }) => id === operationId);
    assert.ok(operation, operationId);
    assert.equal(
      operation.compiled_prerequisites.every((id) => capabilityIds.has(id)),
      true,
      operationId,
    );
    if (operation.output !== null) {
      assert.equal(outputIds.has(operation.output), true, operationId);
    }
  }

  const factory = transportFactory({
    runtimeCatalogJson() {
      return JSON.stringify(catalog);
    },
  });
  const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });
  assert.deepEqual(
    engine.runtimeCatalog.capabilities.capability_ids,
    NODE_WIRE_CONTRACT.artifact.capability_ids,
  );
  await engine.dispose();

  const missingCompiledPrerequisite = runtimeCatalog();
  missingCompiledPrerequisite.capabilities.capability_ids =
    missingCompiledPrerequisite.capabilities.capability_ids.filter((id) => id !== "svg");
  const missingProviderFactory = transportFactory({
    runtimeCatalogJson() {
      return JSON.stringify(missingCompiledPrerequisite);
    },
  });
  await assert.rejects(
    createNodeEngine({}, { loadTransport: missingProviderFactory.loadTransport }),
    /missing implied capability|known capabilities do not match the Node artifact contract/i,
  );
});

test("schema-1 catalog extensions validate strictly and preserve open discovery", async () => {
  const additive = runtimeCatalog();
  additive.payload_schemas.splice(1, 0, { id: "future-payload", version: 9 });
  additive.metadata_ids.splice(1, 0, "future-metadata");
  additive.option_group_ids.push("future-option-group");
  additive.option_group_ids.sort();
  additive.constructor_service_ids.unshift("future-constructor-service");
  additive.constructor_service_contracts.unshift({
    id: "future-constructor-service",
    provided_text_measurement_provider_ids: ["future-provider"],
    resource_limits: [{
      id: "future-constructor-limit",
      phase: "future-construction",
      unit: "items",
      description: "Future constructor-owned resource ceiling.",
      value: 0,
      future_limit_metadata: true,
    }],
    future_service_metadata: true,
  });
  additive.capabilities.text_measurement.provider_ids = ["deterministic", "future-provider"];
  additive.future_root = { preserved: true };
  const additiveFactory = transportFactory({
    runtimeCatalogJson() {
      return JSON.stringify(additive);
    },
  });
  const additiveEngine = await createNodeEngine(
    {},
    { loadTransport: additiveFactory.loadTransport },
  );
  assert.deepEqual(additiveEngine.runtimeCatalog.payload_schemas, additive.payload_schemas);
  assert.deepEqual(additiveEngine.runtimeCatalog.option_group_ids, additive.option_group_ids);
  assert.deepEqual(
    additiveEngine.runtimeCatalog.capabilities.text_measurement.provider_ids,
    additive.capabilities.text_measurement.provider_ids,
  );
  assert.deepEqual(
    additiveEngine.runtimeCatalog.constructor_service_ids,
    additive.constructor_service_ids,
  );
  assert.deepEqual(
    additiveEngine.runtimeCatalog.constructor_service_contracts,
    additive.constructor_service_contracts,
  );
  assert.deepEqual(additiveEngine.runtimeCatalog.future_root, { preserved: true });
  assert.throws(
    () => additiveEngine.metadataJson("future-metadata"),
    /not callable through this SDK/i,
  );
  await additiveEngine.dispose();

  const futureOutput = runtimeCatalog();
  futureOutput.capabilities.capability_ids.push("future-image");
  futureOutput.capabilities.capability_ids.sort();
  futureOutput.capabilities.output_ids.splice(1, 0, "future-image");
  futureOutput.capabilities.operation_ids.push("future-render");
  futureOutput.capabilities.operation_ids.sort();
  futureOutput.option_group_ids.push("future-image-options");
  futureOutput.option_group_ids.sort();
  futureOutput.output_contracts.splice(1, 0, {
    id: "future-image",
    media_type: "image/future",
    system_fonts: null,
    embedded_images: null,
    future_output_contract: true,
  });
  futureOutput.resources.limits[0].operation_ids.push("future-render");
  futureOutput.resources.limits[0].operation_ids.sort();
  const futureOutputFactory = transportFactory({
    runtimeCatalogJson() {
      return JSON.stringify(futureOutput);
    },
  });
  const futureOutputEngine = await createNodeEngine(
    {},
    { loadTransport: futureOutputFactory.loadTransport },
  );
  assert.deepEqual(futureOutputEngine.runtimeCatalog.capabilities.output_ids, [
    "draw-list-json",
    "future-image",
    "svg",
  ]);
  assert.equal(
    futureOutputEngine.runtimeCatalog.output_contracts[1].future_output_contract,
    true,
  );
  assert.throws(
    () => futureOutputEngine.executeOperationSync({
      operationId: "future-render",
      source: "flowchart TD\nA --> B",
    }),
    /not callable through this SDK version/i,
  );
  await futureOutputEngine.dispose();

  const legacy = runtimeCatalog();
  delete legacy.option_group_ids;
  delete legacy.constructor_service_ids;
  delete legacy.constructor_service_contracts;
  const legacyFactory = transportFactory({
    runtimeCatalogJson() {
      return JSON.stringify(legacy);
    },
  });
  const legacyEngine = await createNodeEngine({}, { loadTransport: legacyFactory.loadTransport });
  assert.deepEqual(legacyEngine.runtimeCatalog.option_group_ids, []);
  assert.deepEqual(legacyEngine.runtimeCatalog.constructor_service_ids, []);
  assert.deepEqual(legacyEngine.runtimeCatalog.constructor_service_contracts, []);
  await legacyEngine.dispose();

  const hiddenKnownOperation = runtimeCatalog();
  hiddenKnownOperation.capabilities.operation_ids = hiddenKnownOperation.capabilities.operation_ids
    .filter((id) => id !== "svg-plan-json");
  hiddenKnownOperation.resources.limits[0].operation_ids =
    hiddenKnownOperation.resources.limits[0].operation_ids
      .filter((id) => id !== "svg-plan-json");
  const hiddenOperationFactory = transportFactory({
    runtimeCatalogJson() {
      return JSON.stringify(hiddenKnownOperation);
    },
  });
  await assert.rejects(
    createNodeEngine({}, { loadTransport: hiddenOperationFactory.loadTransport }),
    /known operations do not match the Node artifact contract/i,
  );

  const metadataSubset = runtimeCatalog();
  metadataSubset.metadata_ids = ["supported-diagrams"];
  const metadataSubsetFactory = transportFactory({
    runtimeCatalogJson() {
      return JSON.stringify(metadataSubset);
    },
  });
  await assert.rejects(
    createNodeEngine({}, { loadTransport: metadataSubsetFactory.loadTransport }),
    /known metadata ids do not match the Node artifact contract/i,
  );

  const invalidCatalogs = [];
  const missingRequiredPayload = runtimeCatalog();
  missingRequiredPayload.payload_schemas = [{ id: "binding-result", version: 1 }];
  invalidCatalogs.push(missingRequiredPayload);

  const wrongRequiredPayloadVersion = runtimeCatalog();
  wrongRequiredPayloadVersion.payload_schemas[1].version = 2;
  invalidCatalogs.push(wrongRequiredPayloadVersion);

  const missingKnownOptionGroup = runtimeCatalog();
  missingKnownOptionGroup.option_group_ids = missingKnownOptionGroup.option_group_ids.filter(
    (id) => id !== "svg",
  );
  invalidCatalogs.push(missingKnownOptionGroup);

  const unavailableKnownOptionGroup = runtimeCatalog();
  unavailableKnownOptionGroup.option_group_ids.push("lint");
  unavailableKnownOptionGroup.option_group_ids.sort();
  invalidCatalogs.push(unavailableKnownOptionGroup);

  const unavailableKnownMetadata = runtimeCatalog();
  unavailableKnownMetadata.metadata_ids.unshift("ascii-capabilities");
  invalidCatalogs.push(unavailableKnownMetadata);

  const missingImpliedCapability = runtimeCatalog();
  missingImpliedCapability.capabilities.capability_ids = ["layout-elk"];
  missingImpliedCapability.capabilities.output_ids = [];
  missingImpliedCapability.capabilities.operation_ids = ["semantic-json"];
  missingImpliedCapability.capabilities.text_measurement = null;
  invalidCatalogs.push(missingImpliedCapability);

  const unsupportedKnownService = runtimeCatalog();
  unsupportedKnownService.constructor_service_ids = ["host-text-measurement"];
  unsupportedKnownService.constructor_service_contracts = [{
    id: "host-text-measurement",
    provided_text_measurement_provider_ids: ["host-callback"],
    resource_limits: [],
  }];
  unsupportedKnownService.capabilities.text_measurement.provider_ids = [
    "deterministic",
    "host-callback",
  ];
  invalidCatalogs.push(unsupportedKnownService);

  const missingServiceContracts = runtimeCatalog();
  delete missingServiceContracts.constructor_service_contracts;
  invalidCatalogs.push(missingServiceContracts);

  const orphanServiceContracts = runtimeCatalog();
  delete orphanServiceContracts.constructor_service_ids;
  invalidCatalogs.push(orphanServiceContracts);

  const mismatchedServiceContracts = runtimeCatalog();
  mismatchedServiceContracts.constructor_service_ids = ["future-service"];
  mismatchedServiceContracts.constructor_service_contracts = [{
    id: "different-future-service",
    provided_text_measurement_provider_ids: [],
    resource_limits: [],
  }];
  invalidCatalogs.push(mismatchedServiceContracts);

  const malformedServiceLimit = runtimeCatalog();
  malformedServiceLimit.constructor_service_ids = ["future-service"];
  malformedServiceLimit.constructor_service_contracts = [{
    id: "future-service",
    provided_text_measurement_provider_ids: [],
    resource_limits: [{
      id: "future-limit",
      phase: "construction",
      unit: "items",
      description: "Future limit.",
      value: -1,
    }],
  }];
  invalidCatalogs.push(malformedServiceLimit);

  const unsafeServiceLimit = runtimeCatalog();
  unsafeServiceLimit.constructor_service_ids = ["future-service"];
  unsafeServiceLimit.constructor_service_contracts = [{
    id: "future-service",
    provided_text_measurement_provider_ids: [],
    resource_limits: [{
      id: "future-limit",
      phase: "construction",
      unit: "items",
      description: "Future limit.",
      value: Number.MAX_SAFE_INTEGER + 1,
    }],
  }];
  invalidCatalogs.push(unsafeServiceLimit);

  const duplicateProviderOwner = runtimeCatalog();
  duplicateProviderOwner.constructor_service_ids = ["future-service-a", "future-service-b"];
  duplicateProviderOwner.constructor_service_contracts = [
    {
      id: "future-service-a",
      provided_text_measurement_provider_ids: ["future-provider"],
      resource_limits: [],
    },
    {
      id: "future-service-b",
      provided_text_measurement_provider_ids: ["future-provider"],
      resource_limits: [],
    },
  ];
  duplicateProviderOwner.capabilities.text_measurement.provider_ids = [
    "deterministic",
    "future-provider",
  ];
  invalidCatalogs.push(duplicateProviderOwner);

  const pipelineProviderOwnedByService = runtimeCatalog();
  pipelineProviderOwnedByService.constructor_service_ids = ["future-service"];
  pipelineProviderOwnedByService.constructor_service_contracts = [{
    id: "future-service",
    provided_text_measurement_provider_ids: ["deterministic"],
    resource_limits: [],
  }];
  invalidCatalogs.push(pipelineProviderOwnedByService);

  const invalidSystemFontIdentifier = runtimeCatalog();
  invalidSystemFontIdentifier.output_contracts[0].system_fonts = {
    source_id: "Bad ID",
    discovery: "first-use",
    cache_scope: "process-global",
    host_dependent: true,
    caller_configurable: false,
    resource_bounded: false,
  };
  invalidCatalogs.push(invalidSystemFontIdentifier);

  const invalidResourceLimitIdentifier = runtimeCatalog();
  invalidResourceLimitIdentifier.resources.limits[0].id = "Bad ID";
  invalidResourceLimitIdentifier.resources.profiles[0].limits = { "Bad ID": 1024 };
  invalidResourceLimitIdentifier.resources.profiles[1].limits = { "Bad ID": null };
  invalidCatalogs.push(invalidResourceLimitIdentifier);

  const invalidResourceProfileIdentifier = runtimeCatalog();
  invalidResourceProfileIdentifier.resources.profiles[0].id = "Bad ID";
  invalidResourceProfileIdentifier.resources.general_binding_default_profile = "Bad ID";
  invalidCatalogs.push(invalidResourceProfileIdentifier);

  for (const catalog of invalidCatalogs) {
    const factory = transportFactory({
      runtimeCatalogJson() {
        return JSON.stringify(catalog);
      },
    });
    await assert.rejects(
      createNodeEngine({}, { loadTransport: factory.loadTransport }),
      MermanInvalidTransportError,
    );
  }
});

test("runtime catalog transport boundary accepts JSON text only", async () => {
  const factory = transportFactory({
    runtimeCatalogJson() {
      return runtimeCatalog();
    },
  });

  await assert.rejects(
    createNodeEngine({}, { loadTransport: factory.loadTransport }),
    MermanInvalidTransportError,
  );

  const catalogJson = JSON.stringify(runtimeCatalog());
  const exactCatalog = catalogJson + " ".repeat(
    NODE_TRANSPORT_LIMITS.runtime_catalog.max_utf8_bytes - Buffer.byteLength(catalogJson),
  );
  const boundaryFactory = transportFactory({
    runtimeCatalogJson() {
      return exactCatalog;
    },
  });
  const engine = await createNodeEngine({}, { loadTransport: boundaryFactory.loadTransport });
  await engine.dispose();

  boundaryFactory.transport.runtimeCatalogJson = () => `${exactCatalog} `;
  await assert.rejects(
    createNodeEngine({}, { loadTransport: boundaryFactory.loadTransport }),
    /wire limit/i,
  );

  const denseUnknownValueCount = 400_000;
  const denseUnknownCatalog = `${catalogJson.slice(0, -1)},"future_values":[${"0,".repeat(
    denseUnknownValueCount - 1,
  )}0]}`;
  assert.ok(
    Buffer.byteLength(denseUnknownCatalog) <
      NODE_TRANSPORT_LIMITS.runtime_catalog.max_utf8_bytes,
  );
  const denseUnknownFactory = transportFactory({
    runtimeCatalogJson() {
      return denseUnknownCatalog;
    },
  });
  await assert.rejects(
    createNodeEngine({}, { loadTransport: denseUnknownFactory.loadTransport }),
    /member-work|token-work/i,
  );

  const roundedUnsafeInteger = JSON.stringify(runtimeCatalog()).replace(
    '"diagram_family_count":35',
    '"diagram_family_count":9007199254740991.1',
  );
  const roundedUnsafeIntegerFactory = transportFactory({
    runtimeCatalogJson() {
      return roundedUnsafeInteger;
    },
  });
  await assert.rejects(
    createNodeEngine({}, { loadTransport: roundedUnsafeIntegerFactory.loadTransport }),
    /exact JSON-safe integers/i,
  );
});

test("public TypeScript declarations match the options schema and Node transport", () => {
  const declarations = readFileSync(path.join(nodeRoot, "src", "index.d.ts"), "utf8");
  assert.match(declarations, new RegExp(
    `interface MermanBindingOptions\\s*\\{\\s*version\\?:\\s*${BINDING_OPTIONS_SCHEMA_VERSION};`,
  ));
  assert.match(declarations, /\btheme\?:\s*DiagramThemeSelection\s*\|\s*null;/);
  assert.match(declarations, new RegExp(
    `\\btransport_api_version:\\s*${NODE_WIRE_CONTRACT.transport_api_version};`,
  ));
  const options = normalizeBindingOptions({ version: BINDING_OPTIONS_SCHEMA_VERSION, theme: null });
  assert.equal(options.theme, null);
  assert.throws(() => normalizeBindingOptions({ version: 3 }), {
    name: "RangeError", message: /Unsupported binding options schema version/,
  });
});

test("public TypeScript declarations cover the generic operation API", () => {
  const declarations = readFileSync(path.join(nodeRoot, "src", "index.d.ts"), "utf8");
  for (const method of [
    "dispose",
    "executeOperation",
    "executeOperationSync",
    "metadataJson",
    "renderSvg",
    "renderSvgSync",
    "svgPlanJson",
    "svgPlanJsonSync",
  ]) {
    assert.equal(typeof MermanEngine.prototype[method], "function", method);
    assert.match(declarations, new RegExp(`\\b${method}\\s*\\(`));
  }
  assert.match(declarations, /\btimeoutMs\??:\s*number/);
  assert.match(declarations, /\bcancellationDetails\b/);
  assert.equal(publicApi.MermanEngine, MermanEngine);
  assert.equal(publicApi.MermanInvalidTransportError, MermanInvalidTransportError);
  assert.equal("MermanNodeEngine" in publicApi, false);
  assert.doesNotMatch(declarations, /\bMermanNodeEngine\b/);
  assert.match(
    declarations,
    /export declare class MermanEngine\s*{[^}]*private constructor\(\);/s,
  );
  assert.doesNotMatch(declarations, /"deterministic"\s*\|\s*"native"/);
  assert.match(declarations, /text_measurement\?:\s*"deterministic"\s*\|\s*null;/);
  assert.doesNotMatch(declarations, /text_measurement[^;]*(?:"vendored"|"parity")/);
  assert.match(declarations, /class MermanInvalidTransportError extends MermanError/);
  assert.match(declarations, /type MermanResourceCount\s*=\s*number\s*\|\s*string/);
  assert.match(declarations, /readonly actual:\s*MermanResourceCount/);
  assert.match(declarations, /readonly max:\s*MermanResourceCount/);
  assert.match(declarations, /readonly requested_max_width\?:\s*number \| null/);
  assert.match(declarations, /readonly actual_width\?:\s*number \| null/);
  assert.match(declarations, /readonly width_profile\?:\s*string \| null/);
  assert.match(declarations, /readonly fallback_reason\?:\s*string \| null/);
  assert.match(declarations, /\breadonly runtimeCatalog:/);
  assert.match(declarations, /\boptionsJson\?: string;/);
  assert.match(declarations, /\boptions\?: MermanBindingOptions;/);
  assert.match(declarations, /\bsvg\?:\s*\{/);
  assert.match(declarations, /\bsite_config\?:\s*\{/);
  assert.match(declarations, /\blayout\?:\s*\{/);
  assert.match(declarations, /\bparse\?:\s*\{/);
  assert.doesNotMatch(declarations, /\bMermanAsciiRenderOptions\b|\bMermanAsciiGraphPresentation\b|\bexport_matte\b/);
  assert.equal("renderAscii" in MermanEngine.prototype, false);
  assert.equal("renderAsciiResult" in MermanEngine.prototype, false);
  assert.match(declarations, /\biconPacks\?: readonly MermanIconPack\[\];/);
  assert.match(declarations, /interface MermanIconPack\s*{\s*json: string;\s*registrationName\?: string;/);
  assert.match(declarations, /provider_ids:\s*string\[\]/);
  assert.match(declarations, /options_schema_versions:\s*number\[\]/);
  assert.match(declarations, /option_group_ids:\s*string\[\]/);
  assert.match(declarations, /constructor_service_ids:\s*string\[\]/);
  assert.match(
    declarations,
    /constructor_service_contracts:\s*MermanRuntimeConstructorServiceContract\[\]/,
  );
  assert.match(declarations, /operation_ids:\s*string\[\]/);
  assert.match(declarations, /output_contracts:\s*MermanRuntimeOutputContract\[\]/);
  assert.match(declarations, /system_fonts:\s*MermanRuntimeSystemFontContract\s*\|\s*null/);
  assert.match(
    declarations,
    /embedded_images:\s*MermanRuntimeEmbeddedImageContract\s*\|\s*null/,
  );
  assert.match(declarations, /limits:\s*MermanRuntimeResourceLimit\[\]/);
  assert.match(declarations, /profiles:\s*MermanRuntimeResourceProfile\[\]/);
  assert.doesNotMatch(declarations, /\b(?:limits|output_contracts|profiles):\s*unknown\[\]/);
  assert.doesNotMatch(declarations, /\bformatOptions\??:/);
});

test("MermanEngine construction is factory-only", async () => {
  const factoryOnly = (construct) => {
    assert.throws(construct, (error) => {
      assert.ok(error instanceof MermanInvalidTransportError);
      assert.match(error.message, /createNodeEngine/);
      return true;
    });
  };

  factoryOnly(() => new publicApi.MermanEngine());
  factoryOnly(
    () => new publicApi.MermanEngine(
      transportFactory().transport,
      runtimeCatalog(),
      { concurrency: 1, maxQueue: 1 },
    ),
  );

  const factory = transportFactory();
  const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });
  assert.ok(engine instanceof MermanEngine);
  assert.ok(engine instanceof publicApi.MermanEngine);
  await engine.dispose();
});

test("binding options preserve the shared profile vocabulary and reject host measurement", () => {
  const normalized = normalizeBindingOptions({
    resources: { profile: "trusted-native" },
    fixed_today: "2026-07-23",
  });
  assert.equal(Object.getPrototypeOf(normalized), null);
  assert.equal(Object.getPrototypeOf(normalized.resources), null);
  assert.deepEqual(
    { ...normalized, resources: { ...normalized.resources } },
    {
      version: BINDING_OPTIONS_SCHEMA_VERSION,
      runtime_policy: "deterministic",
      resources: { profile: "trusted-native" },
      fixed_today: "2026-07-23",
    },
  );

  assert.throws(
    () => normalizeBindingOptions({ version: 1 }),
    new RegExp(
      `unsupported binding options schema version \`1\`; expected ${BINDING_OPTIONS_SCHEMA_VERSION}`,
      "i",
    ),
  );
  for (const value of [{}, [], [{ nested: true }]]) {
    assert.throws(
      () => normalizeBindingOptions({ version: value }),
      { name: "RangeError", message: /unsupported binding options schema version/i },
    );
    assert.throws(
      () => normalizeBindingOptions({ resources: { profile: value } }),
      { name: "RangeError", message: /unknown resource profile/i },
    );
  }
  assert.throws(
    () => normalizeBindingOptions({ runtime_policy: "native" }),
    /runtime_policy.*deterministic/i,
  );
  assert.equal(
    normalizeBindingOptions({
      environment: { text_measurement: "deterministic" },
    }).environment.text_measurement,
    "deterministic",
  );
  assert.equal(
    normalizeBindingOptions({
      environment: { text_measurement: null },
    }).environment.text_measurement,
    null,
  );
  for (const textMeasurement of ["vendored", "parity"]) {
    assert.throws(
      () => normalizeBindingOptions({
        environment: { text_measurement: textMeasurement },
      }),
      /environment\.text_measurement.*deterministic/i,
    );
  }
  assert.throws(
    () => normalizeBindingOptions({ textMeasurer: () => ({ width: 1 }) }),
    /not a JSON wire value/i,
  );
  assert.throws(
    () => normalizeBindingOptions({ resources: { profile: "default" } }),
    /unknown resource profile `default`/i,
  );
});

test("capability-gated errors survive while advertised-operation contradictions fail closed", async () => {
  for (const expected of [
    { kind: "missing-capability", capabilityId: "png", operationId: "png" },
  ]) {
    const factory = transportFactory({
      async execute(requestJson) {
        if (JSON.parse(requestJson).operation_control !== undefined) {
          return cancellationFailure("deadline_exceeded", "admission");
        }
        return failure({ kind: expected.kind, capabilityId: expected.capabilityId });
      },
    });
    const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });
    await assert.rejects(
      engine.executeOperation({
        operationId: expected.operationId,
        source: "flowchart TD\nA",
      }),
      (error) => {
        assert.ok(error instanceof MermanOperationError);
        assert.equal(error.kind, expected.kind);
        assert.equal(error.capabilityId, expected.capabilityId);
        assert.equal(error.codeName, "MERMAN_UNSUPPORTED_OPERATION");
        return true;
      },
    );
    await assert.rejects(
      engine.executeOperation(
        {
          operationId: expected.operationId,
          source: "flowchart TD\nA",
        },
        { timeoutMs: 0 },
      ),
      (error) => {
        assert.ok(error instanceof MermanOperationError);
        assert.equal(error.codeName, "MERMAN_CANCELLED");
        assert.equal(error.cancellationDetails.reason, "deadline_exceeded");
        assert.equal(error.cancellationDetails.phase, "admission");
        return true;
      },
    );
    await engine.dispose();
  }

  const contradictory = transportFactory({
    async execute() {
      return failure({ kind: "unknown-operation", capabilityId: null });
    },
  });
  const engine = await createNodeEngine({}, { loadTransport: contradictory.loadTransport });
  await assert.rejects(
    engine.executeOperation({ operationId: "svg", source: "flowchart TD\nA" }),
    MermanInvalidTransportError,
  );
  await engine.dispose();
});

test("advertised SVG preserves missing content capabilities in sync and async calls", async () => {
  for (const capabilityId of ["embedded-fonts", "math", "future-content"]) {
    const response = failure({ kind: "missing-capability", capabilityId });
    const factory = transportFactory({
      async execute() { return response; },
      executeSync() { return response; },
    });
    const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });
    try {
      const check = (error) => {
        assert.ok(error instanceof MermanOperationError);
        assert.equal(error.codeName, "MERMAN_UNSUPPORTED_OPERATION");
        assert.equal(error.kind, "missing-capability");
        assert.equal(error.capabilityId, capabilityId);
        return true;
      };
      const options = capabilityId === "math"
        ? { optionsJson: '{"environment":{"math_renderer":"none"}}' }
        : {};
      await assert.rejects(engine.renderSvg("flowchart TD\nA", options), check);
      assert.throws(() => engine.renderSvgSync("flowchart TD\nA", options), check);
    } finally {
      await engine.dispose();
    }
  }
});

test("missing advertised capabilities still contradict the runtime catalog", async () => {
  for (const capabilityId of ["svg", "layout-dagre", "layout-elk"]) {
    const response = failure({ kind: "missing-capability", capabilityId });
    const factory = transportFactory({
      async execute() { return response; },
      executeSync() { return response; },
    });
    const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });
    try {
      await assert.rejects(engine.renderSvg("flowchart TD\nA"), MermanInvalidTransportError);
      assert.throws(() => engine.renderSvgSync("flowchart TD\nA"), MermanInvalidTransportError);
    } finally {
      await engine.dispose();
    }
  }
});

test("cancellation responses must match this invocation control", async () => {
  for (const {
    label,
    operationId = "svg",
    responseReason,
    signal,
    timeoutMs,
  } of [
    {
      label: "no operation control",
      operationId: "png",
      responseReason: "requested",
    },
    {
      label: "an untriggered signal",
      responseReason: "requested",
      signal: new AbortController().signal,
    },
    {
      label: "a signal-only deadline response",
      responseReason: "deadline_exceeded",
      signal: new AbortController().signal,
    },
    {
      label: "a timeout-only requested response",
      responseReason: "requested",
      timeoutMs: 1_000,
    },
  ]) {
    const factory = transportFactory({
      async execute() {
        return cancellationFailure(responseReason, "admission");
      },
    });
    const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });
    await assert.rejects(
      engine.executeOperation(
        { operationId, source: "flowchart TD\nA" },
        { signal, timeoutMs },
      ),
      (error) => {
        assert.ok(error instanceof MermanInvalidTransportError, label);
        assert.match(error.message, /without a matching invocation control/i);
        return true;
      },
    );
    await engine.dispose();
  }
});

test("generic execution covers the complete descriptor operation matrix", async () => {
  const expectations = new Map(
    BINDING_OPERATION_EXPECTATIONS.map((expectation) => [
      expectation.operation_id,
      expectation,
    ]),
  );
  const advertised = new Set(NODE_WIRE_CONTRACT.artifact.operation_ids);
  const factory = transportFactory({
    async execute(requestJson) {
      const request = JSON.parse(requestJson);
      factory.calls.push(request);
      const expectation = expectations.get(request.operation_id);
      assert.ok(expectation, request.operation_id);
      if (!advertised.has(request.operation_id)) {
        assert.ok(expectation.unavailable);
        return failure({
          kind: expectation.unavailable.error_kind,
          capabilityId: expectation.unavailable.capability_id,
        });
      }
      const data =
        expectation.media_type === "image/svg+xml"
          ? "<svg />"
          : JSON.stringify({ operation_id: request.operation_id });
      return operationSuccess(expectation, data);
    },
  });
  const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });

  for (const expectation of BINDING_OPERATION_EXPECTATIONS) {
    const request = {
      operationId: expectation.operation_id,
      source: "flowchart TD\nA --> B",
    };
    if (expectation.requires_uri) request.uri = "file:///fixture.mmd";
    if (advertised.has(expectation.operation_id)) {
      const result = await engine.executeOperation(request);
      assert.equal(result.operation_id, expectation.operation_id);
      assert.equal(result.media_type, expectation.media_type);
    } else {
      await assert.rejects(
        engine.executeOperation(request),
        (error) => {
          assert.ok(error instanceof MermanOperationError);
          assert.equal(error.kind, expectation.unavailable.error_kind);
          assert.equal(error.capabilityId, expectation.unavailable.capability_id);
          return true;
        },
      );
    }
  }

  assert.deepEqual(
    factory.calls.map(({ operation_id }) => operation_id).sort(),
    BINDING_OPERATION_EXPECTATIONS.map(({ operation_id }) => operation_id).sort(),
  );
  assert.equal(
    factory.calls.filter(({ uri }) => uri !== null).length,
    BINDING_OPERATION_EXPECTATIONS.filter(({ requires_uri }) => requires_uri).length,
  );
  await engine.dispose();
});

test("direct transport execution failures normalize across async and sync calls", async () => {
  const typedFactory = transportFactory({
    async execute() {
      throw new Error(failure({ kind: "unknown-operation" }));
    },
    executeSync() {
      throw new Error(failure({ kind: "unknown-operation" }));
    },
  });
  const typedEngine = await createNodeEngine(
    {},
    { loadTransport: typedFactory.loadTransport },
  );
  const request = {
    operationId: "svg",
    source: "flowchart TD\nA",
  };
  const assertTypedError = (error) => {
    assert.ok(error instanceof MermanOperationError);
    assert.equal(error.kind, "unknown-operation");
    assert.equal(error.codeName, "MERMAN_UNSUPPORTED_OPERATION");
    return true;
  };
  await assert.rejects(typedEngine.executeOperation(request), assertTypedError);
  assert.throws(() => typedEngine.executeOperationSync(request), assertTypedError);
  await typedEngine.dispose();

  const transportFailure = new Error("transport failed before returning a wire envelope");
  const plainFactory = transportFactory({
    async execute() {
      throw transportFailure;
    },
    executeSync() {
      throw transportFailure;
    },
  });
  const plainEngine = await createNodeEngine(
    {},
    { loadTransport: plainFactory.loadTransport },
  );
  const assertTransportError = (error) => {
    assert.ok(error instanceof MermanInvalidTransportError);
    assert.equal(error.message, "Merman operation failed.");
    assert.equal(error.cause, transportFailure);
    return true;
  };
  await assert.rejects(plainEngine.executeOperation(request), assertTransportError);
  assert.throws(() => plainEngine.executeOperationSync(request), assertTransportError);
  await plainEngine.dispose();
});

test("executor releases capacity before immediate and queued promises settle", async (context) => {
  for (const admission of ["immediate", "queued"]) {
    for (const outcome of ["success", "reject", "throw", "cancel"]) {
      await context.test(`${admission} ${outcome}`, async () => {
        const executor = new BoundedExecutor({ concurrency: 1, maxQueue: 1 });
        const release = deferred();
        const started = deferred();
        const controller = new AbortController();
        const expectedError = outcome === "success" ? null : outcome === "cancel"
          ? new DOMException("Operation aborted", "AbortError")
          : new Error("operation failed");
        const blocker = admission === "queued"
          ? executor.submit(() => release.promise)
          : Promise.resolve();
        const operation = executor.submit(() => {
          started.resolve();
          if (outcome === "success") return "result";
          if (outcome === "throw") throw expectedError;
          if (outcome === "reject") return Promise.reject(expectedError);
          return new Promise((_resolve, reject) => {
            controller.signal.addEventListener("abort", () => reject(expectedError), { once: true });
          });
        }, { signal: controller.signal });
        const observe = (error, value) => {
          assert.equal(error, expectedError);
          if (!error) assert.equal(value, "result");
          assert.equal(executor.snapshot.active, 0);
          assert.equal(executor.snapshot.pending, 0);
          executor.assertSyncAvailable();
          assert.equal(getEventListeners(controller.signal, "abort").length, 0);
          return Promise.all([
            executor.submit(() => "next"),
            executor.submit(() => "following"),
          ]);
        };
        const observed = operation.then(
          (value) => observe(null, value),
          (error) => observe(error),
        );
        try {
          release.resolve();
          if (outcome === "cancel") {
            await started.promise;
            controller.abort();
          }
          const [, values] = await Promise.all([blocker, observed]);
          assert.deepEqual(values, ["next", "following"]);
        } finally {
          controller.abort();
          await executor.dispose();
        }
      });
    }
  }
});

test("executor pumps FIFO before queued settlement observers submit more work", async () => {
  const executor = new BoundedExecutor({ concurrency: 1, maxQueue: 2 });
  const releaseFirst = deferred();
  const releaseNext = deferred();
  const events = [];
  const first = executor.submit(() => {
    events.push("first");
    return releaseFirst.promise;
  });
  const queued = executor.submit(() => events.push("queued"));
  const next = executor.submit(() => {
    events.push("next");
    return releaseNext.promise;
  });
  const observed = queued.then(() => {
    assert.deepEqual(events, ["first", "queued", "next"]);
    assert.equal(executor.snapshot.active, 1);
    assert.equal(executor.snapshot.pending, 0);
    return executor.submit(() => events.push("observer"));
  });
  try {
    releaseFirst.resolve();
    await first;
    // Flush the caller's first reaction before releasing the FIFO successor.
    await queued;
    releaseNext.resolve();
    await Promise.all([next, observed]);
    assert.deepEqual(events, ["first", "queued", "next", "observer"]);
  } finally {
    releaseFirst.resolve();
    releaseNext.resolve();
    await executor.dispose();
  }
});

test("executor completes dispose before a running queued rejection is observed", async () => {
  const executor = new BoundedExecutor({ concurrency: 1, maxQueue: 1 });
  const releaseFirst = deferred();
  const releaseQueued = deferred();
  const started = deferred();
  const runningSignal = new AbortController().signal;
  const pendingSignal = new AbortController().signal;
  const expectedError = new Error("queued operation failed during dispose");
  const first = executor.submit(() => releaseFirst.promise);
  const queued = executor.submit(() => {
    started.resolve();
    return releaseQueued.promise;
  }, { signal: runningSignal });
  const observed = queued.then(
    () => assert.fail("the queued operation must reject"),
    (error) => {
      assert.equal(error, expectedError);
      assert.equal(executor.snapshot.active, 0);
      assert.equal(executor.snapshot.pending, 0);
      assert.equal(executor.snapshot.state, "disposed");
    },
  );
  try {
    releaseFirst.resolve();
    await started.promise;
    assert.equal(getEventListeners(runningSignal, "abort").length, 0);
    const pending = executor.submit(() => assert.fail("disposed work must not start"), {
      signal: pendingSignal,
    });
    const pendingRejected = assert.rejects(pending, MermanDisposedError);
    assert.equal(getEventListeners(pendingSignal, "abort").length, 1);
    const disposing = executor.dispose();
    assert.equal(executor.dispose(), disposing);
    await pendingRejected;
    assert.equal(getEventListeners(pendingSignal, "abort").length, 0);
    assert.equal(executor.snapshot.active, 1);
    assert.equal(executor.snapshot.state, "disposing");
    releaseQueued.reject(expectedError);
    await Promise.all([first, observed, disposing]);
  } finally {
    releaseFirst.resolve();
    releaseQueued.resolve();
    await executor.dispose();
  }
});

test("queue admission is bounded and dispose drains only executing work", async () => {
  const started = deferred();
  const release = deferred();
  let executions = 0;
  let transportDisposed = false;
  const factory = transportFactory({
    async execute() {
      executions += 1;
      started.resolve();
      await release.promise;
      return success(`<svg data-execution="${executions}" />`, false);
    },
    async dispose() {
      transportDisposed = true;
    },
  });
  const engine = await createNodeEngine(
    { concurrency: 1, maxQueue: 1 },
    { loadTransport: factory.loadTransport },
  );

  const active = engine.renderSvg("flowchart TD\nA");
  await started.promise;
  const queued = engine.renderSvg("flowchart TD\nB");
  await assert.rejects(
    engine.renderSvg("flowchart TD\nC"),
    MermanQueueSaturatedError,
  );

  const disposing = engine[Symbol.asyncDispose]();
  assert.equal(engine.dispose(), disposing);
  await assert.rejects(queued, MermanDisposedError);
  assert.equal(transportDisposed, false);
  release.resolve();
  assert.match(await active, /data-execution="1"/);
  await disposing;
  assert.equal(transportDisposed, true);
  assert.equal(executions, 1);
  await assert.rejects(engine.renderSvg("flowchart TD\nD"), MermanDisposedError);
  assert.throws(
    () => engine.executeOperationSync({ operationId: "svg", source: "flowchart TD\nD" }),
    MermanDisposedError,
  );
  assert.equal(engine.dispose(), disposing);
});

test(
  "AbortSignal keeps queued cancellation and cooperatively cancels executing work",
  { timeout: 2_000 },
  async () => {
    const started = deferred();
    const executingAbort = new AbortController();
    let executions = 0;
    const factory = transportFactory({
      async execute(_requestJson, signal) {
        executions += 1;
        if (executions === 1) {
          assert.ok(signal instanceof AbortSignal);
          assert.notEqual(signal, executingAbort.signal);
          started.resolve();
          await new Promise((resolve) => {
            signal.addEventListener("abort", resolve, { once: true });
          });
          return cancellationFailure();
        }
        return success("<svg />", false);
      },
    });
    const engine = await createNodeEngine(
      { concurrency: 1, maxQueue: 1 },
      { loadTransport: factory.loadTransport },
    );

    const active = engine.renderSvg("flowchart TD\nA", {
      signal: executingAbort.signal,
    });
    await started.promise;

    const queuedAbort = new AbortController();
    const queued = engine.renderSvg("flowchart TD\nB", {
      signal: queuedAbort.signal,
    });
    queuedAbort.abort();
    await assert.rejects(queued, (error) => error?.name === "AbortError");

    const replacement = engine.renderSvg("flowchart TD\nC");
    executingAbort.abort();
    await assert.rejects(active, (error) => {
      assert.ok(error instanceof MermanOperationError);
      assert.equal(error.codeName, "MERMAN_CANCELLED");
      assert.equal(error.cancellationDetails.reason, "requested");
      assert.equal(error.cancellationDetails.phase, "future_phase");
      assert.equal(error.cancellationDetails.future_context, true);
      return true;
    });
    assert.equal(await replacement, "<svg />");
    assert.equal(executions, 2);
    await engine.dispose();
  },
);

test("queued cancellation closes the listener-registration race", async () => {
  const release = deferred();
  const executor = new BoundedExecutor({ concurrency: 1, maxQueue: 1 });
  const active = executor.submit(() => release.promise);
  let abortedReads = 0;
  const signal = {
    get aborted() {
      abortedReads += 1;
      return abortedReads > 1;
    },
    addEventListener() {},
    removeEventListener() {},
  };

  await assert.rejects(
    executor.submit(() => Promise.resolve(), { signal }),
    (error) => error?.name === "AbortError",
  );
  release.resolve();
  await active;
  await executor.dispose();
});

test(
  "executing cancellation closes the transport-registration race",
  { timeout: 2_000 },
  async () => {
    const controller = new AbortController();
    const factory = transportFactory({
      async execute(_requestJson, signal) {
        controller.abort();
        await new Promise((resolve) => {
          signal.addEventListener("abort", resolve, { once: true });
        });
        return cancellationFailure();
      },
    });
    const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });

    await assert.rejects(
      engine.renderSvg("flowchart TD\nA", { signal: controller.signal }),
      (error) => {
        assert.ok(error instanceof MermanOperationError);
        assert.equal(error.codeName, "MERMAN_CANCELLED");
        assert.equal(error.cancellationDetails.reason, "requested");
        return true;
      },
    );
    await engine.dispose();
  },
);

test("renderSvgSync is explicit and refuses lifecycle races", async () => {
  const factory = transportFactory();
  const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });
  assert.equal(engine.renderSvgSync("flowchart TD\nA"), "<svg />");
  await engine.dispose();
  assert.throws(() => engine.renderSvgSync("flowchart TD\nB"), MermanDisposedError);
});

test("public binding options match the Node wire contract, not the ASCII surface", () => {
  const declarations = readFileSync(path.join(nodeRoot, "src", "index.d.ts"), "utf8");
  const options = declarations.match(/export interface MermanBindingOptions \{\r?\n([\s\S]*?)\r?\n\}/)[1];
  const groups = Array.from(options.matchAll(/^  (\w+)\?:/gm), (match) => match[1]).sort();
  assert.deepEqual(groups, NODE_WIRE_CONTRACT.artifact.option_group_ids);
  assert.doesNotMatch(declarations, /MermanAscii|ascii-capabilities|export_matte/);
});

test("TypeScript accepts only admitted SVG options and declares both disposal hooks", () => {
  const result = spawnSync(process.execPath, [
    path.join(nodeRoot, "node_modules", "typescript", "bin", "tsc"),
    "--noEmit", "--strict", "--target", "esnext", "--module", "nodenext",
    "type-tests/binding-options.ts",
  ], { cwd: nodeRoot, encoding: "utf8" });
  assert.ifError(result.error);
  assert.equal(result.status, 0, result.stdout + result.stderr);
});

test("sync methods name the blocked caller and Symbol.dispose drains the engine once", async () => {
  const started = deferred();
  const release = deferred();
  let disposeCalls = 0;
  const factory = transportFactory({
    async execute() {
      started.resolve();
      await release.promise;
      return success("<svg />", false);
    },
    async dispose() { disposeCalls += 1; },
  });
  const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });
  const source = "flowchart TD\nA";
  const running = engine.renderSvg(source);
  await started.promise;
  try {
    assert.throws(() => engine.renderSvgSync(source), /renderSvgSync\(\) cannot run/);
    assert.throws(() => engine.svgPlanJsonSync(source), /svgPlanJsonSync\(\) cannot run/);
    assert.throws(
      () => engine.executeOperationSync({ operationId: "svg", source }),
      /executeOperationSync\(\) cannot run/,
    );
    assert.equal(engine[Symbol.dispose](), undefined);
    await assert.rejects(engine.renderSvg(source), MermanDisposedError);
    assert.equal(disposeCalls, 0);
  } finally {
    release.resolve();
    await running;
    await engine[Symbol.asyncDispose]();
  }
  engine[Symbol.dispose]();
  assert.equal(disposeCalls, 1);
});

test("sync methods re-check lifecycle after reading caller options", async () => {
  let syncCalls = 0;
  const factory = transportFactory({
    executeSvgSync() {
      syncCalls += 1;
      return success("<svg />", false);
    },
    executeSync() {
      syncCalls += 1;
      return success("<svg />", false);
    },
  });
  const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });
  const options = {
    get optionsJson() {
      void engine.dispose();
      return "{}";
    },
  };
  assert.throws(() => engine.renderSvgSync("flowchart TD\nA", options), MermanDisposedError);
  assert.equal(syncCalls, 0);
});

test("async operations validate signal upfront with TypeError before transport execution and preserve duck-typed signals", async () => {
  const started = deferred();
  const release = deferred();
  let holdFirst = false;
  let executions = 0;
  const factory = transportFactory({
    async execute(requestJson) {
      executions += 1;
      if (holdFirst) {
        holdFirst = false;
        started.resolve();
        await release.promise;
      }
      const parsed = JSON.parse(requestJson);
      if (parsed.operation_id === "export-theme-preset" || parsed.operation_id === "resolve-theme") {
        return jsonSuccess(parsed.operation_id, {}, false);
      }
      return success("<svg />", parsed.include_metadata !== false);
    },
  });
  const engine = await createNodeEngine(
    { concurrency: 1, maxQueue: 2 },
    { loadTransport: factory.loadTransport },
  );

  const invalidSignals = [
    {},
    new EventTarget(),
    { addEventListener() {}, removeEventListener() {} },
    { aborted: false, addEventListener() {} },
    { aborted: false, removeEventListener() {} },
    { aborted: true },
    123,
    "abort",
    false,
    () => {},
  ];
  const assertInvalidSignalError = (error) => {
    assert.ok(error instanceof TypeError);
    assert.ok(!(error instanceof MermanInvalidTransportError));
    assert.match(error.message, /operation signal must be an AbortSignal/i);
    return true;
  };

  for (const signal of invalidSignals) {
    await assert.rejects(
      engine.renderSvg("flowchart TD\nA", { signal }),
      assertInvalidSignalError,
    );
    await assert.rejects(
      engine.svgPlanJson("flowchart TD\nA", { signal }),
      assertInvalidSignalError,
    );
    await assert.rejects(
      engine.exportThemePreset("default", { signal }),
      assertInvalidSignalError,
    );
    await assert.rejects(
      engine.resolveTheme({ schema_version: 2 }, { signal }),
      assertInvalidSignalError,
    );
    await assert.rejects(
      engine.executeOperation({ operationId: "svg", source: "flowchart TD\nA" }, { signal }),
      assertInvalidSignalError,
    );
  }
  assert.equal(executions, 0);

  // Verify the same TypeError when the executor is busy/queued.
  holdFirst = true;
  const active = engine.renderSvg("flowchart TD\nA");
  await started.promise;
  try {
    for (const signal of invalidSignals) {
      await assert.rejects(
        engine.renderSvg("flowchart TD\nB", { signal }),
        assertInvalidSignalError,
      );
    }
    assert.equal(engine.queueState.pending, 0);
  } finally {
    release.resolve();
    await active;
  }
  assert.equal(executions, 1);

  // Duck-typed AbortSignal-compatible objects and undefined still work cleanly.
  const added = [];
  const removed = [];
  const duckSignal = {
    aborted: false,
    addEventListener(type, listener) {
      added.push([type, listener]);
    },
    removeEventListener(type, listener) {
      removed.push([type, listener]);
    },
  };
  assert.equal(await engine.renderSvg("flowchart TD\nC", { signal: duckSignal }), "<svg />");
  assert.equal(added.length, 1);
  assert.equal(added[0][0], "abort");
  assert.deepEqual(removed, added);
  assert.equal(await engine.renderSvg("flowchart TD\nD", { signal: undefined }), "<svg />");
  assert.equal(await engine.renderSvg("flowchart TD\nD", { signal: null }), "<svg />");
  assert.equal(
    await engine.renderSvg("flowchart TD\nE", { signal: AbortSignal.timeout(100) }),
    "<svg />",
  );
  const crossRealmSignal = vm.runInNewContext(
    "Object.assign(Object.create({ get aborted() { return false; } }), { addEventListener() {}, removeEventListener() {} })",
  );
  assert.equal(crossRealmSignal instanceof Object, false);
  assert.equal(
    await engine.renderSvg("flowchart TD\nF", { signal: crossRealmSignal }),
    "<svg />",
  );
  await assert.rejects(
    engine.renderSvg("flowchart TD\nG", { signal: AbortSignal.abort() }),
    (error) => error?.name === "AbortError",
  );

  // Direct BoundedExecutor.submit also enforces the same upfront TypeError.
  const executor = new BoundedExecutor({ concurrency: 1, maxQueue: 1 });
  let executorRan = 0;
  for (const signal of invalidSignals) {
    await assert.rejects(
      executor.submit(() => {
        executorRan += 1;
        return Promise.resolve();
      }, { signal }),
      assertInvalidSignalError,
    );
  }
  assert.equal(executorRan, 0);

  await executor.dispose();
  await engine.dispose();

  // Disposed engine still preserves MermanDisposedError precedence even when signal is invalid.
  await assert.rejects(
    engine.renderSvg("flowchart TD\nH", { signal: {} }),
    MermanDisposedError,
  );
});

test("SVG profile and layout shorthand preserve Options JSON v4 on the wire", async () => {
  const factory = transportFactory();
  const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });
  const source = "flowchart LR\nA[你好] --> B";
  const compact = { svg: { profile: "compact" }, layout: { backend: "shoal" }, diagramId: "preview" };
  try {
    assert.equal(engine.renderSvgSync(source, compact), "<svg />");
    assert.deepEqual(JSON.parse(factory.calls.at(-1).options_json), {
      svg: { diagram_id: "preview", profile: "compact" }, layout: { backend: "shoal" },
    });
    assert.deepEqual(engine.renderSvgBufferSync(source, compact), Buffer.from("<svg />"));
    assert.throws(() => engine.renderSvgSync(source, { svg: { profile: "unknown" } }), TypeError);
    const optionsJson = '{ "version": 4, "svg": { "profile": "parity" } }';
    assert.equal(await engine.renderSvg(source, { optionsJson }), "<svg />");
    assert.equal(factory.calls.at(-1).options_json, optionsJson);
  } finally {
    await engine.dispose();
  }
});

test("native typed SVG shortcuts don't encode or scan options JSON", async (context) => {
  const source = "flowchart LR\nA[你好] --> B";
  const options = { svg: { profile: "compact" }, layout: { backend: "shoal" }, diagramId: "preview", timeoutMs: 42 };
  const expected = [source, "preview", 42, "shoal", "compact"];
  const svg = '<svg id="preview">你好</svg>';
  const factory = transportFactory({
    execute() { assert.fail("typed SVG fell back to a wire request"); },
    executeSync() { assert.fail("typed SVG fell back to a wire request"); },
  });
  const transport = wrapCandidateEngine({
    ...factory.transport,
    executeSvgTypedSync(...args) {
      assert.deepEqual(args, expected);
      return svg;
    },
    executeSvgTyped(...args) {
      assert.deepEqual(args.slice(0, -1), expected);
      assert.ok(args.at(-1) instanceof AbortSignal);
      return svg;
    },
    executeSvgBufferTypedSync(...args) {
      assert.deepEqual(args, expected);
      return Buffer.from(svg);
    },
  }, "test native candidate", { forwardsAbortSignal: true });
  const engine = await createNodeEngine({}, { loadTransport: async () => transport });
  context.after(() => engine.dispose());
  const rejectJson = () => assert.fail("typed SVG called JSON");
  const stringify = context.mock.method(JSON, "stringify", rejectJson);
  const parse = context.mock.method(JSON, "parse", rejectJson);
  try {
    assert.equal(engine.renderSvgSync(source, options), svg);
    assert.deepEqual(engine.renderSvgBufferSync(source, options), Buffer.from(svg));
    const controller = new AbortController();
    assert.equal(await engine.renderSvg(source, { ...options, signal: controller.signal }), svg);
    assert.deepEqual(getEventListeners(controller.signal, "abort"), []);
    const nearLimit = "\0".repeat(Math.ceil(NODE_TRANSPORT_FIELD_LIMITS.options_json_utf8_bytes / 6));
    assert.throws(
      () => engine.renderSvgSync(source, { diagramId: nearLimit }),
      { code: "MERMAN_INVALID_TRANSPORT", message: /diagramId exceeds.*wire limit/ },
    );
  } finally {
    stringify.mock.restore();
    parse.mock.restore();
  }
});

test("nested typed SVG requests observe mutations and bypass JSON on native handles", async (context) => {
  const calls = [];
  const record = (...args) => { calls.push(args); return "<svg />"; };
  const buffer = (...args) => Buffer.from(record(...args));
  const factory = transportFactory();
  const transport = wrapCandidateEngine({
    ...factory.transport,
    executeSvgTypedSync: record, executeSvgTyped: record, executeSvgBufferTypedSync: buffer,
    prepareSource: () => ({ renderSvgTypedSync: record, renderSvgBufferTypedSync: buffer, dispose() {} }),
  }, "native", { forwardsAbortSignal: true });
  const engine = await createNodeEngine({}, { loadTransport: async () => transport });
  context.after(() => engine.dispose());
  const source = "flowchart LR\nA --> B";
  const prepared = engine.prepare(source);
  const options = { version: 4, svg: { profile: "auto", diagram_id: "first" }, layout: { backend: "shoal" } };
  const forbid = () => assert.fail("unexpected JSON operation");
  const stringify = context.mock.method(JSON, "stringify", forbid);
  const parse = context.mock.method(JSON, "parse", forbid);
  try {
    engine.renderSvgSync(source, { options: {} });
    engine.renderSvgSync(source, { options: { version: 4 } });
    assert.equal(engine.renderSvgSync(source, { options }), "<svg />");
    assert.deepEqual(calls.at(-1), [source, "first", undefined, "shoal", "auto"]);
    options.svg.diagram_id = "second";
    options.layout.backend = "cytoscape";
    assert.ok(Buffer.isBuffer(engine.renderSvgBufferSync(source, { options })));
    assert.deepEqual(calls.at(-1), [source, "second", undefined, "cose-bilkent", "auto"]);
    delete options.layout;
    await engine.renderSvg(source, { options });
    assert.deepEqual(calls.at(-1).slice(0, 5), [source, "second", undefined, undefined, "auto"]);
    assert.equal(prepared.renderSvgSync({ options }), "<svg />");
    assert.ok(Buffer.isBuffer(prepared.renderSvgBufferSync({ options })));
    assert.deepEqual(calls.at(-1), ["second", undefined, "auto"]);
  } finally {
    stringify.mock.restore();
    parse.mock.restore();
    prepared.dispose();
  }
  let reads = 0;
  const proxy = new Proxy({ profile: "auto" }, { ownKeys(target) { reads++; return Reflect.ownKeys(target); } });
  engine.renderSvgSync(source, { options: { svg: proxy } });
  assert.equal(reads, 1);
  const invalid = { get profile() { assert.fail("getter invoked"); } };
  let topLevelReads = 0;
  assert.equal(engine.renderSvgSync(source, {
    get options() {
      topLevelReads += 1;
      return { version: 4, svg: { profile: "auto" } };
    },
  }), "<svg />");
  assert.equal(topLevelReads, 1);
  let fallbackReads = 0;
  engine.renderSvgSync(source, {
    get options() {
      fallbackReads += 1;
      return { svg: { future: true } };
    },
  });
  assert.equal(fallbackReads, 1);
  assert.throws(() => engine.renderSvgSync(source, {
    layout: { get prefer_shoal() { assert.fail("shorthand getter invoked"); } },
  }), TypeError);
  const before = calls.length;
  for (const options of [{ version: "4" }, { version: 3 }, { svg: { profile: null } },
    { layout: { backend: "unknown" } }, { svg: { diagram_id: null } }, { svg: { future: true } }]) {
    engine.renderSvgSync(source, { options });
    assert.deepEqual(JSON.parse(factory.calls.at(-1).options_json), options);
  }
  assert.equal(calls.length, before);
  assert.throws(() => engine.renderSvgSync(source, { options: { svg: { diagram_id: "\ud800" } } }), /isolated UTF-16/);
  for (const svg of [invalid, { [Symbol()]: true }, Object.defineProperty({}, "profile", { value: "auto" })]) {
    assert.throws(() => engine.renderSvgSync(source, { options: { svg } }), MermanInvalidTransportError);
  }
  assert.throws(() => engine.renderSvgSync(source, { diagramId: "id", options }), /options.svg.diagram_id/);
  assert.throws(() => engine.renderSvgSync(source, { optionsJson: "{}", options }), /cannot be used together/);
  assert.throws(() => engine.renderSvgSync(source, { options, layout: { prefer_shoal: false } }), /shorthand/);
  assert.throws(() => engine.renderSvgSync(source, { layout: { prefer_shoal: 1 } }), TypeError);
  engine.renderSvgSync(source, { layout: { backend: "dagre", prefer_shoal: false } });
  assert.deepEqual(JSON.parse(factory.calls.at(-1).options_json), { layout: { backend: "dagre", prefer_shoal: false } });
  const id = "a".repeat(NODE_TRANSPORT_FIELD_LIMITS.options_json_utf8_bytes - '{"svg":{"diagram_id":""}}'.length);
  assert.throws(() => engine.renderSvgSync(source, { options: { version: 4, svg: { diagram_id: id } } }), /wire limit/);
});

test("generic transport validates raw JSON but does not reparse SDK-encoded object options", async context => {
  const factory = transportFactory();
  const engine = await createNodeEngine({}, { loadTransport: factory.loadTransport });
  context.after(() => engine.dispose());
  const source = "sequenceDiagram\nA->>B: hi";
  const options = { background: "#abcdef", layout: { prefer_shoal: false } };
  const optionsJson = JSON.stringify(options);
  const parse = JSON.parse;
  let count = 0;
  context.mock.method(JSON, "parse", (text, reviver) => {
    if (text === optionsJson) count++;
    return parse(text, reviver);
  });
  engine.renderSvgSync(source, { options });
  await engine.renderSvg(source, { options });
  assert.equal(count, 0);
  engine.renderSvgSync(source, { optionsJson });
  assert.equal(count, 1);
  assert.throws(() => engine.renderSvgSync(source, { optionsJson: '{"invalid":}' }), MermanInvalidTransportError);
});
