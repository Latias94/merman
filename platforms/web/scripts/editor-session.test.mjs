import assert from "node:assert/strict";
import test from "node:test";

import * as webApi from "../dist/index.js";
import * as coreRuntime from "../dist/runtime-core.js";
import { bindSurfaceRuntime } from "../dist/surface-runtime.js";

if (typeof globalThis.window === "undefined") globalThis.window = {};
if (typeof globalThis.document === "undefined") globalThis.document = {};

const nativeSessions = [];
const { WEB_TRANSPORT_API_VERSION } = coreRuntime;
const coreTestImplementation = {
  getMerman: coreRuntime.getMerman,
  initMerman: coreRuntime.initMerman,
  isMermanInitialized: coreRuntime.isMermanInitialized,
  packageVersion: coreRuntime.packageVersion,
  runtimeCatalog: coreRuntime.runtimeCatalog,
  transportApiVersion: coreRuntime.transportApiVersion,
};

class FakeNativeEditorSession {
  constructor(source, version, uri, optionsJson) {
    this.source = source;
    this.version = version;
    this.uri = uri ?? "file:///merman/untitled.mmd";
    this.optionsJson = optionsJson;
    this.freeCalls = 0;
    nativeSessions.push(this);
  }

  update(source, version) {
    this.source = source;
    this.version = version;
  }

  diagnostics() {
    return { version: 1, diagnostics: [] };
  }

  diagramDetection() {
    return {
      status: "available",
      validity: "valid",
      diagramType: "flowchart",
      syntaxId: "flowchart-v2",
      effectiveLayoutId: "dagre",
    };
  }

  codeActions() {
    return [];
  }

  completions(line, character) {
    return { isIncomplete: false, items: [{ label: `${line}:${character}` }] };
  }

  hover() {
    return null;
  }

  documentSymbols() {
    return [];
  }

  searchDocumentSymbols(query) {
    return [{ name: query }];
  }

  definition() {
    return null;
  }

  references() {
    return [];
  }

  prepareRename() {
    return null;
  }

  rename() {
    return null;
  }

  free() {
    this.freeCalls += 1;
    if (this.throwOnFree) {
      throw new Error("synthetic native free failure");
    }
  }
}

await webApi.initMerman({
  loader: async () => ({
    default: async () => {},
    packageVersion: () => "0.8.0-alpha.4",
    transportApiVersion: () => WEB_TRANSPORT_API_VERSION,
    runtimeCatalog: runtimeCatalogFixture,
    EditorSession: FakeNativeEditorSession,
    analyze() {
      throw parseFailure;
    },
    editorSearchDocumentSymbols(source, query, uri, optionsJson) {
      return [{ name: query, source, uri, optionsJson }];
    },
    editorCompletions(_source, line, character) {
      return { isIncomplete: false, items: [{ label: `${line}:${character}` }] };
    },
    editorHover() {
      return null;
    },
    editorDefinition() {
      return null;
    },
    editorReferences() {
      return [];
    },
    editorPrepareRename() {
      return null;
    },
    editorRename() {
      return null;
    },
  }),
});

const parseFailure = {
  version: 1,
  ok: false,
  code: 5,
  code_name: "MERMAN_PARSE_ERROR",
  kind: "generic",
  capability_id: null,
  message: "invalid diagram",
};

test("public analysis and editor sessions wrap thrown transport payloads", () => {
  const session = webApi.createEditorSession("flowchart TD", 1);
  nativeSessions.at(-1).diagnostics = () => { throw parseFailure; };
  for (const call of [() => webApi.analyze("invalid"), () => session.diagnostics()]) {
    assert.throws(call, (error) => {
      assert.ok(error instanceof webApi.MermanBindingError);
      assert.deepEqual({ ...error }, parseFailure);
      return true;
    });
  }
  session.dispose();
});

test("a native free failure still seals the browser editor session", () => {
  const session = webApi.createEditorSession("flowchart TD", 1);
  const native = nativeSessions.at(-1);
  native.throwOnFree = true;

  assert.equal(session[Symbol.dispose], session.dispose);
  assert.throws(() => session[Symbol.dispose](), /synthetic native free failure/);
  assert.equal(native.freeCalls, 1);
  assert.throws(() => session.diagnostics(), /editor session is disposed/i);
  session.dispose();
  assert.equal(native.freeCalls, 1);
});
test("browser editor session owns one native analyzed document", () => {
  const session = webApi.createEditorSession(
    "flowchart TD\nA-->B",
    1,
    "file:///workspace/example.mmd",
    { site_config: { layout: "dagre" } },
  );
  const native = nativeSessions.at(-1);

  assert.equal(native.source, "flowchart TD\nA-->B");
  assert.equal(native.version, 1);
  assert.equal(native.uri, "file:///workspace/example.mmd");
  assert.equal(native.optionsJson, JSON.stringify({ site_config: { layout: "dagre" } }));
  assert.equal(session.version, 1);
  assert.equal(session.uri, "file:///workspace/example.mmd");
  assert.deepEqual(session.diagnostics(), { version: 1, diagnostics: [] });
  assert.equal(session.diagramDetection().diagramType, "flowchart");
  assert.deepEqual(session.completions({ line: 2, character: 7 }), {
    isIncomplete: false,
    items: [{ label: "2:7" }],
  });
  assert.deepEqual(session.searchDocumentSymbols("Alpha"), [{ name: "Alpha" }]);
  assert.equal("workspaceSymbols" in session, false);
  assert.deepEqual(
    webApi.editorSearchDocumentSymbols(
      "flowchart TD\nAlpha",
      "Alpha",
      "file:///workspace/search.mmd",
      { site_config: { layout: "dagre" } },
    ),
    [{
      name: "Alpha",
      source: "flowchart TD\nAlpha",
      uri: "file:///workspace/search.mmd",
      optionsJson: JSON.stringify({ site_config: { layout: "dagre" } }),
    }],
  );
  assert.equal("editorWorkspaceSymbols" in webApi, false);

  session.update("flowchart TD\nA-->C", 2);
  assert.equal(native.source, "flowchart TD\nA-->C");
  assert.equal(session.version, 2);

  session.dispose();
  session[Symbol.dispose]();
  assert.equal(native.freeCalls, 1);
  for (const access of [
    () => session.version,
    () => session.uri,
    () => session.update("flowchart TD", 3),
    () => session.diagnostics(),
    () => session.diagramDetection(),
    () => session.codeActions(),
    () => session.completions({ line: 0, character: 0 }),
    () => session.hover({ line: 0, character: 0 }),
    () => session.documentSymbols(),
    () => session.searchDocumentSymbols(""),
    () => session.definition({ line: 0, character: 0 }),
    () => session.references({ line: 0, character: 0 }),
    () => session.prepareRename({ line: 0, character: 0 }),
    () => session.rename({ line: 0, character: 0 }, "B"),
  ]) {
    assert.throws(access, /editor session is disposed/i);
  }
});

test("browser editor session forwards resource profiles and source-limit overrides", () => {
  const session = webApi.createEditorSession(
    "flowchart TD\nA-->B",
    1,
    "file:///workspace/constrained.mmd",
    {
      resources: {
        profile: "constrained",
        limits: { max_source_bytes: 4096 },
      },
    },
  );
  const native = nativeSessions.at(-1);

  assert.deepEqual(JSON.parse(native.optionsJson), {
    resources: {
      profile: "constrained",
      limits: { max_source_bytes: 4096 },
    },
  });
  session.dispose();
});

function editorCapabilities() {
  return {
    capability_ids: ["analysis", "editor"],
    output_ids: [],
    operation_ids: ["analysis-json", "semantic-json"],
    system_adapter_ids: [],
    text_measurement: null,
  };
}

const EDITOR_METADATA_IDS = [
  "diagram-family-capabilities",
  "lint-rule-catalog",
  "supported-diagrams",
  "supported-themes",
  "theme-catalog",
];
const SVG_METADATA_IDS = [
  "diagram-family-capabilities",
  "supported-diagrams",
  "supported-themes",
  "theme-catalog",
];
const EDITOR_OPTION_GROUP_IDS = [
  "compatibility",
  "fixed_local_offset_minutes",
  "fixed_today",
  "fixed_unix_millis",
  "lint",
  "parse",
  "resources",
  "runtime_policy",
  "site_config",
  "version",
];
const SVG_OPTION_GROUP_IDS = [
  "background",
  "compatibility",
  "environment",
  "fixed_local_offset_minutes",
  "fixed_today",
  "fixed_unix_millis",
  "layout",
  "parse",
  "resources",
  "runtime_policy",
  "site_config",
  "svg",
  "theme",
  "version",
];

function runtimeCatalogFixture({
  capabilities = editorCapabilities(),
  metadataIds = EDITOR_METADATA_IDS,
  optionGroupIds = EDITOR_OPTION_GROUP_IDS,
  constructorServiceIds = [],
  constructorServiceContracts = [],
  outputContracts = capabilities.output_ids.map((id) => ({
    id,
    media_type: "application/octet-stream",
    system_fonts: null,
    embedded_images: null,
  })),
} = {}) {
  return {
    schema_version: 1,
    transport_api_version: WEB_TRANSPORT_API_VERSION,
    package_version: "0.8.0-alpha.4",
    options_schema_versions: [webApi.BINDING_OPTIONS_SCHEMA_VERSION],
    payload_schemas: [
      { id: "binding-result", version: 1 },
    ],
    metadata_ids: [...metadataIds],
    option_group_ids: [...optionGroupIds],
    constructor_service_ids: [...constructorServiceIds],
    constructor_service_contracts: structuredClone(constructorServiceContracts),
    capabilities,
    output_contracts: outputContracts,
    registry: { diagram_family_count: 0, diagram_families: [] },
    resources: {
      general_binding_default_profile: "interactive",
      cli_default_profile: "trusted-native",
      limits: [],
      profiles: [
        {
          id: "interactive",
          purpose: "Interactive use.",
          trust_assumption: "Untrusted input.",
          recommended_binding_default: true,
          limits: {},
        },
        {
          id: "trusted-native",
          purpose: "Trusted native use.",
          trust_assumption: "Trusted input.",
          recommended_binding_default: false,
          limits: {},
        },
      ],
    },
  };
}

test("runtime catalog rejects malformed shapes and invalid local relations", async () => {
  const cases = [
    ...[undefined, ["gantt", "flowchart"], ["flowchart", "flowchart"], ["error"]].map((families) => [
      () => {
        const catalog = runtimeCatalogFixture();
        catalog.registry.diagram_families = families;
        return catalog;
      },
      /runtime registry diagram families/,
    ]),
    [
      () => {
        const catalog = runtimeCatalogFixture();
        catalog.schema_version = 2;
        return catalog;
      },
      /unsupported runtime catalog schema/,
    ],
    [
      () => {
        const catalog = runtimeCatalogFixture();
        delete catalog.resources;
        return catalog;
      },
      /runtime catalog is missing required fields: resources/,
    ],
    [
      () => {
        const catalog = runtimeCatalogFixture();
        delete catalog.output_contracts;
        return catalog;
      },
      /runtime catalog is missing required fields: output_contracts/,
    ],
    [
      () => {
        const catalog = runtimeCatalogFixture();
        catalog.options_schema_versions = [1];
        return catalog;
      },
      new RegExp(
        `does not advertise options schema v${webApi.BINDING_OPTIONS_SCHEMA_VERSION}`,
      ),
    ],
    [
      () => {
        const catalog = runtimeCatalogFixture();
        catalog.payload_schemas = [];
        return catalog;
      },
      /payload schemas do not match the Web transport contract/,
    ],
    [
      () => {
        const catalog = runtimeCatalogFixture();
        catalog.payload_schemas = [{ id: "binding-result", version: 2 }];
        return catalog;
      },
      /payload schemas do not match the Web transport contract/,
    ],
    [
      () => {
        const catalog = runtimeCatalogFixture();
        catalog.metadata_ids.unshift("ascii-capabilities");
        return catalog;
      },
      /metadata ascii-capabilities requires capability ascii/,
    ],
    [
      () => {
        const catalog = runtimeCatalogFixture();
        catalog.option_group_ids = catalog.option_group_ids.filter((id) => id !== "resources");
        return catalog;
      },
      /option group IDs do not match the artifact capability closure/,
    ],
    [
      () =>
        runtimeCatalogFixture({
          capabilities: {
            capability_ids: ["editor", "analysis"],
            output_ids: [],
            operation_ids: ["analysis-json", "semantic-json"],
            system_adapter_ids: [],
            text_measurement: null,
          },
        }),
      /runtime capability IDs must be sorted and unique/,
    ],
    [
      () =>
        runtimeCatalogFixture({
          capabilities: {
            capability_ids: ["analysis", "editor"],
            output_ids: [],
            operation_ids: ["analysis-json", "analysis-json"],
            system_adapter_ids: [],
            text_measurement: null,
          },
        }),
      /runtime binding operation IDs must be sorted and unique/,
    ],
    [
      () =>
        runtimeCatalogFixture({
          capabilities: {
            capability_ids: ["layout-elk"],
            output_ids: [],
            operation_ids: ["semantic-json"],
            system_adapter_ids: [],
            text_measurement: null,
          },
        }),
      /runtime capability layout-elk is missing implied capability svg/,
    ],
    [
      () =>
        runtimeCatalogFixture({
          capabilities: {
            capability_ids: ["analysis"],
            output_ids: ["svg"],
            operation_ids: ["svg"],
            system_adapter_ids: [],
            text_measurement: null,
          },
          metadataIds: EDITOR_METADATA_IDS,
          optionGroupIds: EDITOR_OPTION_GROUP_IDS,
        }),
      /runtime operation svg is missing capability svg/,
    ],
    [
      () =>
        runtimeCatalogFixture({
          capabilities: {
            capability_ids: ["svg"],
            output_ids: [],
            operation_ids: ["svg"],
            system_adapter_ids: [],
            text_measurement: {
              protocol_version: webApi.MERMAN_TEXT_MEASUREMENT_PROTOCOL_VERSION,
              provider_ids: ["deterministic"],
            },
          },
          metadataIds: SVG_METADATA_IDS,
          optionGroupIds: SVG_OPTION_GROUP_IDS,
        }),
      /runtime operation svg is missing output svg/,
    ],
    [
      () =>
        runtimeCatalogFixture({
          capabilities: {
            capability_ids: ["analysis", "editor"],
            output_ids: [],
            operation_ids: ["analysis-json", "semantic-json"],
            system_adapter_ids: ["system-clock"],
            text_measurement: null,
          },
        }),
      /system adapter system-clock is absent from runtime capability IDs/,
    ],
    [
      () => {
        const catalog = runtimeCatalogFixture({
          capabilities: {
            capability_ids: ["svg"],
            output_ids: ["svg"],
            operation_ids: ["semantic-json", "svg"],
            system_adapter_ids: [],
            text_measurement: {
              protocol_version: webApi.MERMAN_TEXT_MEASUREMENT_PROTOCOL_VERSION,
              provider_ids: ["deterministic"],
            },
          },
          metadataIds: SVG_METADATA_IDS,
          optionGroupIds: SVG_OPTION_GROUP_IDS,
          constructorServiceIds: ["host-text-measurement"],
          constructorServiceContracts: [{
            id: "host-text-measurement",
            provided_text_measurement_provider_ids: ["host-callback"],
            resource_limits: [],
          }],
        });
        return catalog;
      },
      /provides an unavailable text measurement provider/,
    ],
    [
      () => {
        const catalog = runtimeCatalogFixture();
        delete catalog.constructor_service_contracts;
        return catalog;
      },
      /constructor service IDs and contracts must appear together/,
    ],
    [
      () => {
        const catalog = runtimeCatalogFixture();
        delete catalog.constructor_service_ids;
        return catalog;
      },
      /constructor service IDs and contracts must appear together/,
    ],
    [
      () => {
        const catalog = runtimeCatalogFixture();
        catalog.constructor_service_ids = ["future-service"];
        catalog.constructor_service_contracts = [];
        return catalog;
      },
      /must be in one-to-one correspondence/,
    ],
    [
      () => runtimeCatalogFixture({
        capabilities: {
          capability_ids: ["svg"],
          output_ids: ["svg"],
          operation_ids: ["semantic-json", "svg"],
          system_adapter_ids: [],
          text_measurement: {
            protocol_version: webApi.MERMAN_TEXT_MEASUREMENT_PROTOCOL_VERSION,
            provider_ids: ["deterministic", "host-callback"],
          },
        },
        metadataIds: SVG_METADATA_IDS,
        optionGroupIds: SVG_OPTION_GROUP_IDS,
        constructorServiceIds: ["future-service", "host-text-measurement"],
        constructorServiceContracts: [
          {
            id: "future-service",
            provided_text_measurement_provider_ids: ["host-callback"],
            resource_limits: [],
          },
          {
            id: "host-text-measurement",
            provided_text_measurement_provider_ids: [],
            resource_limits: [],
          },
        ],
      }),
      /provider host-callback has the wrong constructor service owner/,
    ],
    [
      () => runtimeCatalogFixture({
        capabilities: {
          capability_ids: ["svg"],
          output_ids: ["svg"],
          operation_ids: ["semantic-json", "svg"],
          system_adapter_ids: [],
          text_measurement: {
            protocol_version: webApi.MERMAN_TEXT_MEASUREMENT_PROTOCOL_VERSION,
            provider_ids: ["deterministic", "host-callback"],
          },
        },
        metadataIds: SVG_METADATA_IDS,
        optionGroupIds: SVG_OPTION_GROUP_IDS,
        constructorServiceIds: ["future-service", "host-text-measurement"],
        constructorServiceContracts: [
          {
            id: "future-service",
            provided_text_measurement_provider_ids: [],
            resource_limits: [{
              id: "future_limit",
              phase: "future-construction",
              unit: "items",
              description: "Future constructor resource limit.",
              value: -1,
            }],
          },
          {
            id: "host-text-measurement",
            provided_text_measurement_provider_ids: ["host-callback"],
            resource_limits: [],
          },
        ],
      }),
      /invalid runtime constructor service future-service resource limit value/,
    ],
    [
      () => runtimeCatalogFixture({
        capabilities: {
          capability_ids: ["svg"],
          output_ids: ["svg"],
          operation_ids: ["semantic-json", "svg"],
          system_adapter_ids: [],
          text_measurement: {
            protocol_version: webApi.MERMAN_TEXT_MEASUREMENT_PROTOCOL_VERSION,
            provider_ids: ["deterministic", "host-callback"],
          },
        },
        metadataIds: SVG_METADATA_IDS,
        optionGroupIds: SVG_OPTION_GROUP_IDS,
        constructorServiceIds: ["future-service", "host-text-measurement"],
        constructorServiceContracts: [
          {
            id: "future-service",
            provided_text_measurement_provider_ids: [],
            resource_limits: [{
              id: "future-limit",
              phase: "future-construction",
              unit: "items",
              description: "Future constructor resource limit.",
              value: Number.MAX_SAFE_INTEGER + 1,
            }],
          },
          {
            id: "host-text-measurement",
            provided_text_measurement_provider_ids: ["host-callback"],
            resource_limits: [],
          },
        ],
      }),
      /invalid runtime constructor service future-service resource limit value/,
    ],
    [
      () => runtimeCatalogFixture({
        capabilities: {
          capability_ids: ["svg"],
          output_ids: ["svg"],
          operation_ids: ["semantic-json", "svg"],
          system_adapter_ids: [],
          text_measurement: {
            protocol_version: webApi.MERMAN_TEXT_MEASUREMENT_PROTOCOL_VERSION,
            provider_ids: ["deterministic"],
          },
        },
        metadataIds: SVG_METADATA_IDS,
        optionGroupIds: SVG_OPTION_GROUP_IDS,
        constructorServiceIds: ["native-font-context"],
        constructorServiceContracts: [{
          id: "native-font-context",
          provided_text_measurement_provider_ids: [],
          resource_limits: [],
        }],
      }),
      /constructor service native-font-context, which this Web facade cannot provide/,
    ],
    [
      () => runtimeCatalogFixture({
        capabilities: editorCapabilities(),
        outputContracts: [{
          id: "svg",
          media_type: "image/svg+xml",
          system_fonts: null,
          embedded_images: null,
        }],
      }),
      /runtime output contracts do not match runtime output IDs/,
    ],
    [
      () => {
        const catalog = runtimeCatalogFixture();
        catalog.resources.cli_default_profile = "missing";
        return catalog;
      },
      /runtime resource defaults name unknown profiles/,
    ],
    [
      () => {
        const catalog = runtimeCatalogFixture();
        catalog.resources.general_binding_default_profile = "trusted-native";
        return catalog;
      },
      /runtime resources must recommend exactly the binding default profile/,
    ],
    [
      () => {
        const catalog = runtimeCatalogFixture();
        catalog.resources.profiles.push({ ...catalog.resources.profiles[0] });
        return catalog;
      },
      /runtime resource profile IDs must be unique/,
    ],
    [
      () => {
        const catalog = runtimeCatalogFixture();
        catalog.resources.limits = [{
          id: "Bad ID",
          phase: "source",
          description: "Maximum source bytes.",
          overridable: true,
          hard_cap: false,
          minimum_value: 1,
          operation_ids: ["analysis-json"],
        }];
        catalog.resources.profiles[0].limits = { "Bad ID": 1024 };
        catalog.resources.profiles[1].limits = { "Bad ID": null };
        return catalog;
      },
      /invalid runtime resource limit/,
    ],
    [
      () => {
        const catalog = runtimeCatalogFixture();
        catalog.resources.profiles[0].id = "Bad ID";
        catalog.resources.general_binding_default_profile = "Bad ID";
        return catalog;
      },
      /invalid runtime resource profile/,
    ],
    [
      () => {
        const catalog = runtimeCatalogFixture();
        catalog.resources.profiles[1].recommended_binding_default = true;
        return catalog;
      },
      /runtime resources must recommend exactly the binding default profile/,
    ],
    [
      () => {
        const catalog = runtimeCatalogFixture();
        catalog.resources.limits = [{
          id: "max_source_bytes",
          phase: "source",
          description: "Maximum source bytes.",
          overridable: true,
          hard_cap: true,
          minimum_value: 1,
          operation_ids: ["analysis-json"],
        }];
        catalog.resources.profiles[0].limits = { max_source_bytes: 1024 };
        catalog.resources.profiles[1].limits = { max_source_bytes: 4096 };
        return catalog;
      },
      /runtime hard resource limits cannot be overridable/,
    ],
    [
      () => {
        const catalog = runtimeCatalogFixture();
        catalog.resources.limits = [{
          id: "max_source_bytes",
          phase: "source",
          description: "Maximum source bytes.",
          overridable: false,
          hard_cap: true,
          minimum_value: 1,
          operation_ids: ["analysis-json"],
        }];
        catalog.resources.profiles[0].limits = { max_source_bytes: 1024 };
        catalog.resources.profiles[1].limits = { max_source_bytes: null };
        return catalog;
      },
      /runtime resource profile removed a finite hard cap/,
    ],
  ];

  for (const [catalog, expected] of cases) {
    const runtime = bindSurfaceRuntime(
      async () => ({
        default: async () => {},
        packageVersion: () => "0.8.0-alpha.4",
        transportApiVersion: () => WEB_TRANSPORT_API_VERSION,
        runtimeCatalog: catalog,
      }),
      coreTestImplementation,
    );
    await runtime.initMerman();
    assert.throws(() => runtime.runtimeCatalog(), expected);
  }
});

test("runtime catalog accepts unknown future IDs", async () => {
  const futureCatalog = runtimeCatalogFixture({
    capabilities: {
      capability_ids: ["analysis", "editor", "future-capability"],
      output_ids: ["future-output"],
      operation_ids: [
        "analysis-json",
        "future-operation",
        "semantic-json",
      ],
      system_adapter_ids: [],
      text_measurement: null,
      future_capability_metadata: { version: 1 },
    },
  });
  futureCatalog.metadata_ids = [...futureCatalog.metadata_ids, "future-metadata"].sort();
  futureCatalog.payload_schemas.push({ id: "future-payload", version: 9 });
  futureCatalog.payload_schemas.sort((left, right) => left.id.localeCompare(right.id));
  futureCatalog.option_group_ids = [...futureCatalog.option_group_ids, "future-option"].sort();
  futureCatalog.constructor_service_ids = ["future-service"];
  futureCatalog.constructor_service_contracts = [{
    id: "future-service",
    provided_text_measurement_provider_ids: [],
    resource_limits: [{
      id: "future-constructor-limit",
      phase: "future-construction",
      unit: "items",
      description: "Future constructor resource limit.",
      value: 0,
      future_resource_limit_metadata: true,
    }],
    future_service_metadata: { version: 1 },
  }];
  futureCatalog.future_root_metadata = true;
  futureCatalog.future_ratio = 0.5;
  futureCatalog.registry.future_registry_metadata = true;
  futureCatalog.registry.diagram_families = ["flowchart", "gitGraph"];
  futureCatalog.resources.future_resource_metadata = true;
  futureCatalog.resources.limits = [
    {
      id: "future-limit",
      phase: "future",
      description: "future limit",
      overridable: false,
      hard_cap: true,
      minimum_value: 1,
      operation_ids: ["future-operation"],
      future_limit_metadata: true,
    },
  ];
  futureCatalog.resources.profiles = [
    {
      id: "future-profile",
      purpose: "future",
      trust_assumption: "future",
      recommended_binding_default: true,
      limits: { "future-limit": 4096 },
      future_profile_metadata: true,
    },
  ];
  futureCatalog.resources.general_binding_default_profile = "future-profile";
  futureCatalog.resources.cli_default_profile = "future-profile";
  const runtime = bindSurfaceRuntime(
    async () => ({
      default: async () => {},
      packageVersion: () => "0.8.0-alpha.4",
      transportApiVersion: () => WEB_TRANSPORT_API_VERSION,
      runtimeCatalog: () => futureCatalog,
    }),
    coreTestImplementation,
  );
  await runtime.initMerman();

  const catalog = runtime.runtimeCatalog();
  assert.deepEqual(catalog.options_schema_versions, [
    webApi.BINDING_OPTIONS_SCHEMA_VERSION,
  ]);
  assert.deepEqual(catalog.payload_schemas, [
    { id: "binding-result", version: 1 },
    { id: "future-payload", version: 9 },
  ]);
  assert.deepEqual(catalog.metadata_ids, [
    "diagram-family-capabilities",
    "future-metadata",
    "lint-rule-catalog",
    "supported-diagrams",
    "supported-themes",
    "theme-catalog",
  ]);
  assert.deepEqual(catalog.option_group_ids, [
    "compatibility",
    "fixed_local_offset_minutes",
    "fixed_today",
    "fixed_unix_millis",
    "future-option",
    "lint",
    "parse",
    "resources",
    "runtime_policy",
    "site_config",
    "version",
  ]);
  assert.deepEqual(catalog.constructor_service_ids, ["future-service"]);
  assert.equal(catalog.constructor_service_contracts[0].future_service_metadata.version, 1);
  assert.equal(
    catalog.constructor_service_contracts[0].resource_limits[0]
      .future_resource_limit_metadata,
    true,
  );
  assert.equal(catalog.future_root_metadata, true);
  assert.equal(catalog.future_ratio, 0.5);
  assert.equal(catalog.capabilities.future_capability_metadata.version, 1);
  assert.equal(catalog.registry.future_registry_metadata, true);
  assert.deepEqual(catalog.registry.diagram_families, ["flowchart", "gitGraph"]);
  assert.equal(catalog.resources.future_resource_metadata, true);
  assert.equal(catalog.resources.limits[0].future_limit_metadata, true);
  assert.equal(catalog.resources.profiles[0].future_profile_metadata, true);
  assert.equal(catalog.capabilities.capability_ids.at(-1), "future-capability");
  assert.deepEqual(catalog.resources.limits[0].operation_ids, ["future-operation"]);
  assert.equal(catalog.resources.limits[0].id, "future-limit");
  assert.equal(catalog.resources.profiles[0].id, "future-profile");
});

test("runtime catalog preserves artifact-selected metadata and service subsets", async () => {
  const subsetCatalog = runtimeCatalogFixture({
    capabilities: {
      capability_ids: ["svg"],
      output_ids: ["svg"],
      operation_ids: ["semantic-json", "svg"],
      system_adapter_ids: [],
      text_measurement: {
        protocol_version: webApi.MERMAN_TEXT_MEASUREMENT_PROTOCOL_VERSION,
        provider_ids: ["deterministic"],
      },
    },
    metadataIds: ["supported-diagrams"],
    optionGroupIds: SVG_OPTION_GROUP_IDS,
    constructorServiceIds: [],
    constructorServiceContracts: [],
  });
  const runtime = bindSurfaceRuntime(
    async () => ({
      default: async () => {},
      packageVersion: () => "0.8.0-alpha.4",
      transportApiVersion: () => WEB_TRANSPORT_API_VERSION,
      runtimeCatalog: () => subsetCatalog,
    }),
    coreTestImplementation,
  );
  await runtime.initMerman();

  const catalog = runtime.runtimeCatalog();
  assert.deepEqual(catalog.metadata_ids, ["supported-diagrams"]);
  assert.deepEqual(catalog.constructor_service_ids, []);
  assert.deepEqual(catalog.constructor_service_contracts, []);
});

test("runtime catalog defaults additive discovery sections for legacy producers", async () => {
  const legacyCatalog = runtimeCatalogFixture();
  delete legacyCatalog.option_group_ids;
  delete legacyCatalog.constructor_service_ids;
  delete legacyCatalog.constructor_service_contracts;
  const runtime = bindSurfaceRuntime(
    async () => ({
      default: async () => {},
      packageVersion: () => "0.8.0-alpha.4",
      transportApiVersion: () => WEB_TRANSPORT_API_VERSION,
      runtimeCatalog: () => legacyCatalog,
    }),
    coreTestImplementation,
  );
  await runtime.initMerman();

  const catalog = runtime.runtimeCatalog();
  assert.deepEqual(catalog.option_group_ids, []);
  assert.deepEqual(catalog.constructor_service_ids, []);
  assert.deepEqual(catalog.constructor_service_contracts, []);
});

test("runtime catalog validates constructor service ownership and preserves extensions", async () => {
  const serviceCatalog = runtimeCatalogFixture({
    capabilities: {
      capability_ids: ["svg"],
      output_ids: ["svg"],
      operation_ids: ["semantic-json", "svg"],
      system_adapter_ids: [],
      text_measurement: {
        protocol_version: webApi.MERMAN_TEXT_MEASUREMENT_PROTOCOL_VERSION,
        provider_ids: ["deterministic", "host-callback"],
      },
    },
    metadataIds: SVG_METADATA_IDS,
    optionGroupIds: SVG_OPTION_GROUP_IDS,
    constructorServiceIds: ["host-text-measurement"],
    constructorServiceContracts: [{
      id: "host-text-measurement",
      provided_text_measurement_provider_ids: ["host-callback"],
      resource_limits: [],
      future_service_metadata: { version: 1 },
    }],
  });
  const runtime = bindSurfaceRuntime(
    async () => ({
      default: async () => {},
      packageVersion: () => "0.8.0-alpha.4",
      transportApiVersion: () => WEB_TRANSPORT_API_VERSION,
      runtimeCatalog: () => serviceCatalog,
    }),
    coreTestImplementation,
  );
  await runtime.initMerman();

  const catalog = runtime.runtimeCatalog();
  assert.deepEqual(catalog.constructor_service_ids, ["host-text-measurement"]);
  assert.deepEqual(
    catalog.constructor_service_contracts[0].provided_text_measurement_provider_ids,
    ["host-callback"],
  );
  assert.equal(catalog.constructor_service_contracts[0].future_service_metadata.version, 1);
});

test("runtime catalog accepts text measurement for an internal rendering pipeline", async () => {
  const pipelineCatalog = runtimeCatalogFixture({
    capabilities: {
      capability_ids: ["future-output"],
      output_ids: ["future-output"],
      operation_ids: ["future-render", "semantic-json"],
      system_adapter_ids: [],
      text_measurement: {
        protocol_version: webApi.MERMAN_TEXT_MEASUREMENT_PROTOCOL_VERSION,
        provider_ids: ["deterministic", "host-callback"],
      },
    },
    metadataIds: SVG_METADATA_IDS,
    optionGroupIds: SVG_OPTION_GROUP_IDS,
    constructorServiceIds: ["host-text-measurement"],
    constructorServiceContracts: [{
      id: "host-text-measurement",
      provided_text_measurement_provider_ids: ["host-callback"],
      resource_limits: [],
    }],
  });
  const runtime = bindSurfaceRuntime(
    async () => ({
      default: async () => {},
      packageVersion: () => "0.8.0-alpha.4",
      transportApiVersion: () => WEB_TRANSPORT_API_VERSION,
      runtimeCatalog: () => pipelineCatalog,
    }),
    coreTestImplementation,
  );
  await runtime.initMerman();

  const catalog = runtime.runtimeCatalog();
  assert.deepEqual(catalog.capabilities.capability_ids, ["future-output"]);
  assert.deepEqual(catalog.capabilities.text_measurement.provider_ids, [
    "deterministic",
    "host-callback",
  ]);
});

test("runtime catalog preserves wasm-bindgen optional and map projections", async () => {
  const catalog = runtimeCatalogFixture({
    capabilities: {
      capability_ids: ["analysis"],
      output_ids: [],
      operation_ids: ["analysis-json", "semantic-json"],
      system_adapter_ids: [],
      text_measurement: undefined,
    },
  });
  catalog.resources.limits = [
    {
      id: "max_source_bytes",
      phase: "source",
      description: "test source limit",
      overridable: true,
      hard_cap: false,
      minimum_value: 1,
      operation_ids: ["analysis-json", "semantic-json"],
    },
    {
      id: "max_svg_bytes",
      phase: "svg",
      description: "test SVG limit",
      overridable: true,
      hard_cap: false,
      minimum_value: 1,
      operation_ids: [],
    },
  ];
  catalog.resources.profiles = [
    {
      id: "interactive",
      purpose: "test",
      trust_assumption: "test",
      recommended_binding_default: true,
      limits: new Map([
        ["max_source_bytes", 1024],
        ["max_svg_bytes", undefined],
      ]),
    },
    {
      id: "trusted-native",
      purpose: "test",
      trust_assumption: "test",
      recommended_binding_default: false,
      limits: new Map([
        ["max_source_bytes", undefined],
        ["max_svg_bytes", undefined],
      ]),
    },
  ];
  const runtime = bindSurfaceRuntime(
    async () => ({
      default: async () => {},
      packageVersion: () => "0.8.0-alpha.4",
      transportApiVersion: () => WEB_TRANSPORT_API_VERSION,
      runtimeCatalog: () => catalog,
    }),
    coreTestImplementation,
  );
  await runtime.initMerman();

  const normalized = runtime.runtimeCatalog();
  assert.equal(normalized.capabilities.text_measurement, null);
  assert.deepEqual(normalized.resources.profiles[0].limits, {
    max_source_bytes: 1024,
    max_svg_bytes: null,
  });
});

test("resource options preserve wrapper placement and stricter caller limits", () => {
  const resources = { profile: "constrained" };
  assert.deepEqual(
    webApi.withResourceOptions(
      {
        analysis: {
          site_config: { theme: "dark" },
          resources: { limits: { max_source_bytes: 4096 } },
        },
      },
      resources,
    ),
    {
      analysis: {
        site_config: { theme: "dark" },
        resources: {
          profile: "constrained",
          limits: { max_source_bytes: 4096 },
        },
      },
    },
  );
  assert.deepEqual(
    webApi.withResourceOptions({ parse: { suppress_errors: true } }, resources),
    {
      parse: { suppress_errors: true },
      resources,
    },
  );
});
test("resource options preserve a caller profile stricter than the transport ceiling", () => {
  const ceiling = { profile: "interactive" };

  assert.deepEqual(
    webApi.withResourceOptions(
      { resources: { profile: "constrained" } },
      ceiling,
    ),
    { resources: { profile: "constrained" } },
  );
  assert.deepEqual(
    webApi.withResourceOptions(
      { analysis: { resources: { profile: "constrained" } } },
      ceiling,
    ),
    { analysis: { resources: { profile: "constrained" } } },
  );
});

test("resource options retain ceiling overrides while tightening another limit", () => {
  const resources = {
    profile: "constrained",
    limits: { max_source_bytes: 4096 },
  };
  assert.deepEqual(
    webApi.withResourceOptions(
      {
        resources: {
          limits: { max_model_items: 1000 },
        },
      },
      resources,
    ),
    {
      resources: {
        profile: "constrained",
        limits: {
          max_source_bytes: 4096,
          max_model_items: 1000,
        },
      },
    },
  );
  assert.throws(
    () =>
      webApi.withResourceOptions(
        {
          resources: {
            limits: { max_source_bytes: 8192 },
          },
        },
        resources,
      ),
    /loosen the transport ceiling/,
  );
});

test("resource options reject looser policy and ambiguous wrappers", () => {
  assert.throws(
    () =>
      webApi.withResourceOptions(
        { resources: { profile: "trusted-native" } },
        { profile: "constrained" },
      ),
    /loosen the transport ceiling/,
  );
  assert.throws(
    () =>
      webApi.withResourceOptions(
        {
          analysis: {},
          merman: {},
        },
        { profile: "constrained" },
      ),
    /must not contain both analysis and merman wrappers/,
  );
  assert.throws(
    () =>
      webApi.withResourceOptions(
        {
          resources: { profile: "constrained" },
          analysis: {},
        },
        { profile: "constrained" },
      ),
    /must not mix top-level resources/,
  );
  assert.throws(
    () =>
      webApi.withResourceOptions(
        { analysis: null },
        { profile: "constrained" },
      ),
    /analysis wrapper must be an object/,
  );
});

test("Web transport API version rejects invalid module reports", async () => {
  const runtime = bindSurfaceRuntime(
    async () => ({
      default: async () => {},
      transportApiVersion: () => 0,
    }),
    coreTestImplementation,
  );
  await assert.rejects(
    () => runtime.initMerman(),
    /invalid Web transport API version/
  );
  assert.equal(runtime.isMermanInitialized(), false);
});

test("older Web transport API loaders are rejected before publishing a module", async () => {
  let initialized = false;
  const runtime = bindSurfaceRuntime(
    async () => ({
      default: async () => {
        initialized = true;
      },
      transportApiVersion: () => 3,
    }),
    coreTestImplementation,
  );

  await assert.rejects(
    () => runtime.initMerman(),
    new RegExp(
      `Web transport API 3 is incompatible with ${WEB_TRANSPORT_API_VERSION}`,
    ),
  );
  assert.equal(initialized, true);
  assert.equal(runtime.isMermanInitialized(), false);
  assert.throws(() => runtime.getMerman(), /not initialized/);
});

test("Web transport API rejects published API-5 presentation-catalog modules", async () => {
  const runtime = bindSurfaceRuntime(
    async () => ({
      default: async () => {},
      transportApiVersion: () => 5,
      presentationCatalog: () => ({}),
    }),
    coreTestImplementation,
  );
  await assert.rejects(
    () => runtime.initMerman(),
    new RegExp(
      `Web transport API 5 is incompatible with ${WEB_TRANSPORT_API_VERSION}`,
    ),
  );
  assert.equal(runtime.isMermanInitialized(), false);
  assert.throws(() => runtime.getMerman(), /not initialized/);
});

test("editor API rejects non-finite, negative, fractional, and out-of-range version and position numbers", () => {
  const badVersions = [Number.NaN, -1, 0, 0.5, Number.POSITIVE_INFINITY, 2 ** 31, 2 ** 32];
  const badCoords = [Number.NaN, -1, 0.5, Number.POSITIVE_INFINITY, Number.NEGATIVE_INFINITY, 2 ** 32];
  const isInvalidArg = (error) => {
    assert.ok(error instanceof webApi.MermanBindingError);
    assert.equal(error.code_name, "MERMAN_INVALID_ARGUMENT");
    assert.equal(error.code, 1);
    return true;
  };

  for (const version of badVersions) {
    assert.throws(() => webApi.createEditorSession("flowchart TD\nA-->B", version), isInvalidArg);
  }

  const session = webApi.createEditorSession("flowchart TD\nA-->B", 1);
  try {
    for (const version of badVersions) {
      assert.throws(() => session.update("flowchart TD\nA-->C", version), isInvalidArg);
    }
    for (const bad of badCoords) {
      const positions = [
        { line: bad, character: 0 },
        { line: 0, character: bad },
      ];
      for (const pos of positions) {
        assert.throws(() => session.completions(pos), isInvalidArg);
        assert.throws(() => session.hover(pos), isInvalidArg);
        assert.throws(() => session.definition(pos), isInvalidArg);
        assert.throws(() => session.references(pos), isInvalidArg);
        assert.throws(() => session.prepareRename(pos), isInvalidArg);
        assert.throws(() => session.rename(pos, "Next"), isInvalidArg);
        assert.throws(() => webApi.editorCompletions("flowchart TD\nA-->B", pos), isInvalidArg);
        assert.throws(() => webApi.editorHover("flowchart TD\nA-->B", pos), isInvalidArg);
        assert.throws(() => webApi.editorDefinition("flowchart TD\nA-->B", pos), isInvalidArg);
        assert.throws(() => webApi.editorReferences("flowchart TD\nA-->B", pos), isInvalidArg);
        assert.throws(() => webApi.editorPrepareRename("flowchart TD\nA-->B", pos), isInvalidArg);
        assert.throws(() => webApi.editorRename("flowchart TD\nA-->B", pos, "Next"), isInvalidArg);
      }
    }
  } finally {
    session.dispose();
  }
});
