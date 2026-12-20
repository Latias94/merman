import { webPackageDescriptors } from "./wasm-build/web-surface-descriptor.mjs";

const lifecycleRuntimeExportNames = [
  "initMerman",
  "getMerman",
  "isMermanInitialized",
];

const lifecycleWasmExportNames = ["default"];

const analysisRuntimeExportNames = [
  "analyze",
  "analyzeJson",
  "analysisFacts",
  "detectDiagramFacts",
  "analyzeDocument",
  "analyzeDocumentFacts",
  "validate",
];

const analysisWasmExportNames = [
  "analyze",
  "analyzeJson",
  "analysisFacts",
  "analyzeDocument",
  "analyzeDocumentFacts",
  "validate",
];

const metadataRuntimeExportNames = [
  "runtimeCatalog",
  "themeCatalog",
  "supportedDiagrams",
  "diagramFamilyCapabilities",
  "supportedThemes",
  "transportApiVersion",
  "packageVersion",
];

const metadataValueExportNames = ["WEB_TRANSPORT_API_VERSION"];

const metadataWasmExportNames = [
  "runtimeCatalog",
  "themeCatalog",
  "supportedDiagrams",
  "diagramFamilyCapabilities",
  "supportedThemes",
  "transportApiVersion",
  "packageVersion",
];

const analysisMetadataRuntimeExportNames = ["lintRuleCatalog"];
const analysisMetadataWasmExportNames = ["lintRuleCatalog"];

const mountRuntimeExportNames = ["mountDiagram"];

const optionalRenderWasmExportNames = ["drawListBinary", "drawListBinaryWithTextMeasurer"];
const drawListValueExportNames = ["openDrawList", "DrawListView", "DEFAULT_MATERIALIZATION_BYTES"];

const renderRuntimeExportNames = [
  ...optionalRenderWasmExportNames,
  "createRenderSession",
  "prepareSource",
  "exportThemePreset",
  "resolveTheme",
  "renderSvg",
  "renderSvgResult",
  "renderSvgResultWithTextMeasurer",
  "svgPlanJson",
  "drawListJson",
  "drawListJsonWithTextMeasurer",
  "edgeGeometryJson",
  "edgeGeometryJsonWithTextMeasurer",
  "renderSvgWithTextMeasurer",
  "layoutJsonWithTextMeasurer",
  "renderSvgElement",
  "renderSvgToElement",
  "parseJson",
  "parseObject",
  "layoutJson",
  "layoutObject",
  "edgeGeometryObject",
];

const renderWasmExportNames = [
  "RenderSession",
  "PreparedSource",
  "exportThemePreset",
  "resolveTheme",
  "renderSvg",
  "renderSvgResult",
  "renderSvgResultWithTextMeasurer",
  "svgPlanJson",
  "drawListJson",
  "drawListJsonWithTextMeasurer",
  "edgeGeometryJson",
  "edgeGeometryJsonWithTextMeasurer",
  "renderSvgWithTextMeasurer",
  "layoutJsonWithTextMeasurer",
  "parseJson",
  "layoutJson",
];

const asciiRuntimeExportNames = [
  "renderAscii",
  "renderAsciiResult",
  "asciiSupportedDiagrams",
  "asciiCapabilities",
  "asciiDiagrammaticDiagrams",
];

const asciiWasmExportNames = [
  "renderAscii",
  "renderAsciiResult",
  "asciiSupportedDiagrams",
  "asciiCapabilities",
];

const editorRuntimeExportNames = [
  "createEditorSession",
  "editorDiagnostics",
  "editorDiagramDetection",
  "editorCodeActions",
  "editorCompletions",
  "editorHover",
  "editorDocumentSymbols",
  "editorSearchDocumentSymbols",
  "editorDefinition",
  "editorReferences",
  "editorPrepareRename",
  "editorRename",
  "editorCompletionTriggerCharacters",
];

const editorWasmExportNames = [
  "EditorSession",
  "editorDiagnostics",
  "editorDiagramDetection",
  "editorCodeActions",
  "editorCompletions",
  "editorHover",
  "editorDocumentSymbols",
  "editorSearchDocumentSymbols",
  "editorDefinition",
  "editorReferences",
  "editorPrepareRename",
  "editorRename",
  "editorCompletionTriggerCharacters",
];

export const resourceContractValueExportNames = [
  "BINDING_OPTIONS_SCHEMA_VERSION",
  "RESOURCE_LIMIT_IDS",
  "RESOURCE_LIMIT_METADATA",
  "RESOURCE_OVERRIDE_IDS",
  "RESOURCE_PROFILES",
  "isKnownResourceLimitId",
  "rawResourceOptionsJson",
  "resourceLimitMetadata",
  "resourceOptions",
  "resourceOptionsJson",
];

export const packageStableValueExportNames = [
  "MermanBindingError",
  "MERMAN_TEXT_MEASUREMENT_PROTOCOL_VERSION",
  "UNAVAILABLE_DIAGRAM_DETECTION",
  "SUPPORTED_THEMES",
  "SUPPORTED_DIAGRAMS",
  "SUPPORTED_ASCII_DIAGRAMS",
  "DIAGRAMMATIC_ASCII_DIAGRAMS",
  "BINDING_STATUS_CODE_NAMES",
  "isThemeName",
  "isDiagramType",
  "isAsciiDiagramType",
  "isBindingStatusCodeName",
  "isBindingErrorPayload",
  "normalizeThemeName",
  "tryAsKnownDiagramType",
  "encodeOptions",
  ...resourceContractValueExportNames,
];

export const packageRenderValueExportNames = [
  ...drawListValueExportNames,
  "assertNavigableSvgForDom",
  "assertSelfContainedSvgForDom",
  "prepareNavigableSvgForDomMount",
  "prepareSelfContainedSvgForDomMount",
  "createBrowserTextMeasurementSession",
];

export const surfaceModules = defineSurfaceModules([
  {
    id: "core",
    specifier: "../runtime-core.js",
    owner: "shared",
    runtimeExportNames: [
      ...lifecycleRuntimeExportNames,
      ...metadataRuntimeExportNames,
    ],
    valueExportNames: [
      "UNAVAILABLE_DIAGRAM_DETECTION",
      "WEB_TRANSPORT_API_VERSION",
      "encodeOptions",
    ],
    internalValueExportNames: ["currentRuntimeState", "withResourceOptions"],
    exactValueExports: true,
  },
  {
    id: "analysis",
    specifier: "../runtime-analysis.js",
    owner: "analysis",
    runtimeExportNames: [
      ...analysisRuntimeExportNames,
      ...analysisMetadataRuntimeExportNames,
    ],
  },
  {
    id: "ascii",
    specifier: "../runtime-ascii.js",
    owner: "ascii",
    runtimeExportNames: asciiRuntimeExportNames,
  },
  {
    specifier: "../draw-list-binary.js",
    owner: "render",
    valueExportNames: drawListValueExportNames,
  },
  {
    id: "render",
    specifier: "../runtime-render.js",
    owner: "render",
    runtimeExportNames: renderRuntimeExportNames.filter(name => name !== "createRenderSession"),
    valueExportNames: ["createBrowserTextMeasurementSession"],
    internalValueExportNames: ["encodeDrawListOptions", "requireDrawListBinary"],
  },
  {
    id: "render-session",
    specifier: "../runtime-render-session.js",
    owner: "render",
    runtimeExportNames: ["createRenderSession"],
    exactValueExports: true,
  },
  {
    id: "mount",
    specifier: "../runtime-mount.js",
    owner: "render",
    runtimeExportNames: mountRuntimeExportNames,
  },
  {
    specifier: "../svg-dom.js",
    owner: "render",
    internalValueExportNames: ["prepareSvgDomCandidate", "publishSvgDomCandidate"],
    exactValueExports: true,
  },
  {
    id: "editor",
    specifier: "../runtime-editor.js",
    owner: "editor",
    runtimeExportNames: editorRuntimeExportNames,
  },
  {
    specifier: "../public-catalog.js",
    owner: "shared",
    valueExportNames: packageStableValueExportNames.filter(
      (name) =>
        name !== "MermanBindingError" &&
        name !== "MERMAN_TEXT_MEASUREMENT_PROTOCOL_VERSION" &&
        name !== "UNAVAILABLE_DIAGRAM_DETECTION" &&
        name !== "encodeOptions" &&
        !resourceContractValueExportNames.includes(name),
    ),
  },
  {
    specifier: "../binding-error.js",
    owner: "shared",
    valueExportNames: ["MermanBindingError"],
    internalValueExportNames: ["callWasm", "normalizeBindingError"],
    exactValueExports: true,
  },
  {
    specifier: "../generated/text-measurement-abi.js",
    owner: "shared",
    valueExportNames: ["MERMAN_TEXT_MEASUREMENT_PROTOCOL_VERSION"],
  },
  {
    specifier: "../svg-safety.js",
    owner: "render",
    valueExportNames: [
      "assertNavigableSvgForDom",
      "assertSelfContainedSvgForDom",
      "prepareNavigableSvgForDomMount",
      "prepareSelfContainedSvgForDomMount",
    ],
  },
  {
    specifier: "../runtime-state.js",
    owner: "shared",
    internalValueExportNames: [
      "createMermanRuntimeState",
      "currentMermanRuntimeState",
      "withMermanRuntimeState",
    ],
    exactValueExports: true,
  },
  {
    specifier: "../surface-runtime.js",
    owner: "shared",
    internalValueExportNames: ["assertBrowserRuntime", "bindSurfaceRuntime"],
    exactValueExports: true,
  },
  {
    specifier: "../json-input.js",
    owner: "shared",
    internalValueExportNames: ["encodeJsonInput"],
    exactValueExports: true,
  },
  { specifier: "../generated/binding-contract.js", owner: "shared" },
  { specifier: "../generated/capability-surface.js", owner: "shared" },
  { specifier: "../generated/diagram-catalog.js", owner: "shared" },
  {
    specifier: "../generated/resource-contract.js",
    owner: "shared",
    valueExportNames: resourceContractValueExportNames,
  },
  { specifier: "../svg-safety-policy.js", owner: "render" },
]);

export const surfaceModuleOwners = Object.freeze(
  Object.fromEntries(
    surfaceModules.map(({ specifier, owner }) => [specifier, owner]),
  ),
);

const runtimeExportModuleByName = exportOwnershipMap(
  surfaceModules,
  "runtimeExportNames",
);
const valueExportModuleByName = exportOwnershipMap(
  surfaceModules,
  "valueExportNames",
);

const analysisProfile = {
  runtimeExportNames: [
    ...lifecycleRuntimeExportNames,
    ...analysisRuntimeExportNames,
    ...metadataRuntimeExportNames,
    ...analysisMetadataRuntimeExportNames,
  ],
  valueExportNames: [
    ...packageStableValueExportNames,
    ...metadataValueExportNames,
  ],
  wasmExportNames: [
    ...lifecycleWasmExportNames,
    ...analysisWasmExportNames,
    ...metadataWasmExportNames,
    ...analysisMetadataWasmExportNames,
  ],
};

const renderProfile = {
  optionalWasmExportNames: optionalRenderWasmExportNames,
  runtimeExportNames: [
    ...lifecycleRuntimeExportNames,
    ...metadataRuntimeExportNames,
    ...renderRuntimeExportNames,
    ...mountRuntimeExportNames,
  ],
  valueExportNames: [
    ...packageStableValueExportNames,
    ...metadataValueExportNames,
    ...packageRenderValueExportNames,
  ],
  wasmExportNames: [
    ...lifecycleWasmExportNames,
    ...metadataWasmExportNames,
    ...renderWasmExportNames,
  ],
};

const runtimeProfiles = Object.freeze({
  analysis: analysisProfile,
  render: renderProfile,
  ascii: {
    runtimeExportNames: [
      ...lifecycleRuntimeExportNames,
      ...metadataRuntimeExportNames,
      ...asciiRuntimeExportNames,
    ],
    valueExportNames: [
      ...packageStableValueExportNames,
      ...metadataValueExportNames,
    ],
    wasmExportNames: [
      ...lifecycleWasmExportNames,
      ...metadataWasmExportNames,
      ...asciiWasmExportNames,
    ],
  },
  editor: {
    runtimeExportNames: [
      ...analysisProfile.runtimeExportNames,
      ...editorRuntimeExportNames,
    ],
    valueExportNames: [
      ...packageStableValueExportNames,
      ...metadataValueExportNames,
    ],
    wasmExportNames: [
      ...analysisProfile.wasmExportNames,
      ...editorWasmExportNames,
    ],
  },
  full: {
    optionalWasmExportNames: optionalRenderWasmExportNames,
    runtimeExportNames: [
      ...analysisProfile.runtimeExportNames,
      ...renderRuntimeExportNames,
    ...mountRuntimeExportNames,
      ...asciiRuntimeExportNames,
      ...editorRuntimeExportNames,
    ],
    valueExportNames: [
      ...packageStableValueExportNames,
      ...metadataValueExportNames,
      ...packageRenderValueExportNames,
    ],
    wasmExportNames: [
      ...analysisProfile.wasmExportNames,
      ...renderWasmExportNames,
      ...asciiWasmExportNames,
      ...editorWasmExportNames,
    ],
  },
});

export const webPackages = webPackageDescriptors.map((descriptor) => {
  const profile = runtimeProfiles[descriptor.runtime_profile];
  if (!profile) {
    throw new Error(`Missing wrapper profile ${descriptor.runtime_profile}.`);
  }
  return Object.freeze({
    ...descriptor,
    runtimeExportNames: profile.runtimeExportNames,
    runtimeExportModules: exportGroups(
      profile.runtimeExportNames,
      runtimeExportModuleByName,
      `${descriptor.id} runtime export`,
    ),
    valueExportNames: profile.valueExportNames,
    valueExportModules: exportGroups(
      profile.valueExportNames,
      valueExportModuleByName,
      `${descriptor.id} value export`,
    ),
    wasmExportNames: unique(profile.wasmExportNames),
    optionalWasmExportNames: unique(profile.optionalWasmExportNames ?? []),
  });
});

export const publicWebPackages = webPackages.filter(
  (item) => item.visibility === "public",
);

export const allPackageRuntimeExportNames = unique(
  webPackages.flatMap((item) => item.runtimeExportNames),
);

export const allPackageValueExportNames = unique(
  webPackages.flatMap((item) => item.valueExportNames),
);

export const allPackageWasmExportNames = unique(
  webPackages.flatMap((item) => [...item.wasmExportNames, ...item.optionalWasmExportNames]),
);

function unique(names) {
  return [...new Set(names)];
}

function defineSurfaceModules(modules) {
  const specifiers = new Set();
  const ids = new Set();
  return Object.freeze(
    modules.map(
      ({
        id,
        specifier,
        owner,
        runtimeExportNames = [],
        valueExportNames = [],
        internalValueExportNames = [],
        exactValueExports = false,
      }) => {
        if (specifiers.has(specifier)) {
          throw new Error(`Duplicate Web surface module ${specifier}.`);
        }
        specifiers.add(specifier);
        if (id !== undefined) {
          if (ids.has(id)) {
            throw new Error(`Duplicate Web surface module id ${id}.`);
          }
          ids.add(id);
        }
        return Object.freeze({
          ...(id === undefined ? {} : { id }),
          specifier,
          owner,
          runtimeExportNames: Object.freeze([...runtimeExportNames]),
          valueExportNames: Object.freeze([...valueExportNames]),
          internalValueExportNames: Object.freeze([...internalValueExportNames]),
          exactValueExports,
        });
      },
    ),
  );
}

function exportOwnershipMap(modules, exportField) {
  const result = new Map();
  for (const module of modules) {
    for (const name of module[exportField]) {
      if (result.has(name)) {
        throw new Error(`Duplicate Web surface owner for ${name}.`);
      }
      result.set(name, module.specifier);
    }
  }
  return result;
}

function exportGroups(names, ownership, label) {
  const groups = new Map();
  for (const name of names) {
    const specifier = ownership.get(name);
    if (!specifier) {
      throw new Error(`Missing module owner for ${label} ${name}.`);
    }
    const group = groups.get(specifier) ?? [];
    group.push(name);
    groups.set(specifier, group);
  }
  return Object.freeze(
    [...groups].map(([specifier, exportNames]) =>
      Object.freeze({
        specifier,
        exportNames: Object.freeze(exportNames),
      }),
    ),
  );
}
