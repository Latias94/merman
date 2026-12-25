import {
  BINDING_OPTIONS_SCHEMA_VERSION,
  asciiCapabilities,
  asciiSupportedDiagrams,
  createBrowserTextMeasurementSession,
  detectDiagramFacts,
  drawListBinary,
  drawListBinaryWithTextMeasurer,
  drawListJson,
  drawListJsonWithTextMeasurer,
  initMerman,
  isMermanInitialized,
  layoutJson,
  layoutJsonWithTextMeasurer,
  loadMermanWasmModule,
  MERMAN_WASM_URL,
  packageVersion,
  parseJson,
  renderAscii,
  renderSvgResult,
  renderSvgResultWithTextMeasurer,
  resolveTheme,
  runtimeCatalog,
  supportedDiagrams,
  svgPlanJson,
  themeCatalog,
  exportThemePreset,
  UNAVAILABLE_DIAGRAM_DETECTION,
  validate,
  type DiagramDetectionFacts,
  type HostTextMeasurer,
  type MermanWasmModule,
  type SvgRenderResult,
} from "@mermanjs/web";

import { resolveMermaidCanvasTone } from "../lib/mermaid-canvas-tone.ts";
import { readMermanResolvedTheme } from "../lib/mermaid-config.ts";
import { isMermaidThemeSelection } from "../lib/mermaid-theme-name.ts";
import { projectError } from "./error-projection.ts";
import { encodeMermanOptions, type ConfiguredMermanOperationInput } from "./merman-operation-input.ts";
import { projectNavigableInlineSvg } from "./render-artifact.ts";
import type {
  MermanDomainFacade,
  MermanRuntimeDependencies,
  MermanSession,
} from "./merman-core.ts";

export const mermanBrowserDependencies: MermanRuntimeDependencies = {
  createSession,
  fetchWasm: ({ cache, signal }) =>
    fetch(new URL(MERMAN_WASM_URL, window.location.href), { cache, signal }),
  async initialize({ module, wasm }) {
    await initMerman({
      // The generated shim is rebuilt independently; Web contract checks validate its full shape.
      loader: async () => module as unknown as MermanWasmModule,
      wasm,
    });
  },
  isInitialized: isMermanInitialized,
  isRetryableInitializationError: (error) =>
    error instanceof WebAssembly.CompileError ||
    error instanceof WebAssembly.LinkError,
  loadModule: loadMermanWasmModule,
};

function createSession(): MermanSession {
  const measurement = createBrowserTextMeasurementSession();

  return {
    facade: createFacade(measurement.measure),
    dispose: () => measurement.dispose(),
  };
}

function createFacade(measureText: HostTextMeasurer): MermanDomainFacade {
  function readLayout(input: ConfiguredMermanOperationInput): string {
    return input.textMeasurementMode === "browser"
      ? layoutJsonWithTextMeasurer(input.source, measureText, input.bindingOptionsJson)
      : layoutJson(input.source, input.bindingOptionsJson);
  }

  return {
    packageVersion: packageVersion(),

    runtimeCatalog,
    themeCatalog,
    exportThemePreset,
    resolveTheme,

    detectDiagram(input) {
      if (input.configurationError) return UNAVAILABLE_DIAGRAM_DETECTION;
      return detectDiagramFacts(input.source, input.bindingOptionsJson);
    },

    getAsciiCapabilities: asciiCapabilities,
    getAsciiSupportedDiagrams: asciiSupportedDiagrams,
    getSupportedDiagrams: supportedDiagrams,

    layoutJson(input) {
      assertConfiguredOperation(input);
      return readLayout(input);
    },

    parseJson(input) {
      assertConfiguredOperation(input);
      return parseJson(input.source, input.bindingOptionsJson);
    },

    svgPlan(input) {
      assertConfiguredOperation(input);
      return svgPlanJson(input.source, input.bindingOptionsJson);
    },

    render(input, detection) {
      const startedAt = performance.now();
      if (input.configurationError) {
        return {
          artifact: null,
          error: input.configurationError,
          renderTime: 0,
          stage: "render",
          status: "failure",
        };
      }
      let result: SvgRenderResult;
      let resolvedTheme: ReturnType<typeof readMermanResolvedTheme> | undefined;
      try {
        if (input.pendingSitePaletteIssue) {
          resolvedTheme = readMermanResolvedTheme(readLayout(input));
          if (resolvedTheme === "null") throw new Error(input.pendingSitePaletteIssue);
        }
        result =
          input.textMeasurementMode === "browser"
            ? renderSvgResultWithTextMeasurer(
                input.source,
                measureText,
                input.bindingOptionsJson,
              )
            : renderSvgResult(input.source, input.bindingOptionsJson);
      } catch (error) {
        return {
          artifact: null,
          error: projectError(error),
          renderTime: 0,
          stage: "render",
          status: "failure",
        };
      }
      try {
        const artifact = projectNavigableInlineSvg(result.svg);
        const renderMs = performance.now() - startedAt;
        const canvasTone = result.metadata.theme_outcome?.appearance ?? (
          resolvedTheme !== undefined ? resolveMermaidCanvasTone(resolvedTheme)
            : detection ? parityCanvasTone(input, detection, readLayout) : undefined
        );
        return {
          artifact,
          canvasTone,
          error: null,
          metadata: result.metadata,
          telemetry: {
            effectiveSvgProfile: result.metadata.svg_profile === "compact" ? "compact" : "parity",
            compatibility: input.compatibility,
            preferShoal: input.preferShoal,
            requestedSvgProfile: input.svgProfile,
            svgBytes: result.metadata.byte_length,
            renderMs,
          },
          status: "success",
        };
      } catch (error) {
        return {
          artifact: null,
          error: projectError(error),
          renderTime: 0,
          stage: "svg-validation",
          status: "failure",
        };
      }
    },

    renderAscii(input, asciiOptions) {
      if (input.configurationError) {
        return {
          ascii: null,
          error: input.configurationError,
          status: "failure",
        };
      }
      const wantsColor =
        asciiOptions?.color_mode !== undefined && asciiOptions.color_mode !== "plain";
      const asciiPayload =
        asciiOptions && Object.keys(asciiOptions).length > 0
          ? {
              ...(asciiOptions.charset ? { charset: asciiOptions.charset } : {}),
              ...(asciiOptions.color_mode ? { color_mode: asciiOptions.color_mode } : {}),
              ...(asciiOptions.layout_profile
                ? { layout_profile: asciiOptions.layout_profile }
                : {}),
              ...(asciiOptions.max_width !== undefined
                ? { max_width: asciiOptions.max_width }
                : {}),
            }
          : undefined;
      try {
        return {
          ascii: renderAscii(
            input.source,
            encodeMermanOptions(
              {
                version: BINDING_OPTIONS_SCHEMA_VERSION,
                compatibility: input.compatibility,
                site_config: input.bindingOptions.site_config,
                fixed_unix_millis: input.bindingOptions.fixed_unix_millis,
                fixed_local_offset_minutes: input.bindingOptions.fixed_local_offset_minutes,
                ...(wantsColor ? { theme: input.bindingOptions.theme } : {}),
                ...(asciiPayload && Object.keys(asciiPayload).length > 0
                  ? { ascii: asciiPayload }
                  : {}),
              },
              wantsColor ? input.themeDocumentJson : null,
            ),
          ),
          error: null,
          status: "success",
        };
      } catch (error) {
        return {
          ascii: null,
          error: projectError(error),
          status: "failure",
        };
      }
    },

    renderDrawListBinary(input, options) {
      if (input.configurationError) {
        return {
          bytes: null,
          error: input.configurationError,
          status: "failure",
        };
      }
      const startedAt = performance.now();
      try {
        const optionsJson = encodeDrawListBindingOptions(input, options?.expandMarkers ?? true);
        const bytes =
          input.textMeasurementMode === "browser"
            ? drawListBinaryWithTextMeasurer(input.source, measureText, optionsJson)
            : drawListBinary(input.source, optionsJson);
        return {
          bytes,
          renderMs: performance.now() - startedAt,
          error: null,
          status: "success",
        };
      } catch (error) {
        return {
          bytes: null,
          error: projectError(error),
          status: "failure",
        };
      }
    },

    renderDrawListJson(input, options) {
      if (input.configurationError) {
        return {
          json: null,
          error: input.configurationError,
          status: "failure",
        };
      }
      const startedAt = performance.now();
      try {
        const optionsJson = encodeDrawListBindingOptions(input, options?.expandMarkers ?? false);
        const json =
          input.textMeasurementMode === "browser"
            ? drawListJsonWithTextMeasurer(input.source, measureText, optionsJson)
            : drawListJson(input.source, optionsJson);
        return {
          json,
          renderMs: performance.now() - startedAt,
          error: null,
          status: "success",
        };
      } catch (error) {
        return {
          json: null,
          error: projectError(error),
          status: "failure",
        };
      }
    },

    validate,
  };
}

function encodeDrawListBindingOptions(
  input: ConfiguredMermanOperationInput,
  expandMarkers: boolean,
): string {
  const { svg: _svg, ...rest } = input.bindingOptions;
  return encodeMermanOptions(
    {
      ...rest,
      draw_list: { expand_markers: expandMarkers },
    },
    input.themeDocumentJson,
  );
}

function parityCanvasTone(
  input: ConfiguredMermanOperationInput,
  detection: DiagramDetectionFacts,
  readLayout: (input: ConfiguredMermanOperationInput) => string,
) {
  const appearance = detection.appearance;
  const declared = appearance?.state === "known" ? appearance.theme : undefined;
  const selection = declared?.value;
  const site = input.bindingOptions.site_config;
  if (selection === "null") return resolveMermaidCanvasTone(site?.theme);
  if (isMermaidThemeSelection(selection) && selection !== "auto") return resolveMermaidCanvasTone(selection);
  if (declared === null && !Object.values(site ?? {}).some(hasScopedTheme)) {
    return resolveMermaidCanvasTone(site?.theme);
  }
  try {
    const effective = readMermanResolvedTheme(readLayout(input));
    return resolveMermaidCanvasTone(effective === "null" ? site?.theme : effective);
  } catch {
    return undefined;
  }
}

function hasScopedTheme(section: unknown): boolean {
  return typeof section === "object" && section !== null && Object.hasOwn(section, "theme");
}

function assertConfiguredOperation(
  input: Parameters<MermanDomainFacade["render"]>[0],
): void {
  if (input.configurationError) throw input.configurationError;
}
