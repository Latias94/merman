import assert from "node:assert/strict";
import test from "node:test";
import { registerHooks } from "node:module";

import {
  BINDING_OPTIONS_SCHEMA_VERSION,
} from "@mermanjs/web";
import { browserRenderFixture } from "./merman-browser-test-fixture.ts";
import { themeCatalogFixture } from "../lib/theme-appearance.test-fixture.ts";
import {
  createMermanRuntime,
  installMermanDocumentLifecycle,
  MermanRuntimeError,
  type MermanDomainFacade,
  type MermanDocumentLifecycleTarget,
  type MermanRequestCache,
  type MermanRuntime,
  type MermanRuntimeDependencies,
  type MermanSession,
} from "./merman-core.ts";
import {
  configuredMermanOperationInput,
  freezeRenderOperation,
  renderOperationWithSvgPipeline,
  sameRenderOperation,
  type FreezeRenderOperationInput,
} from "./merman-operation-input.ts";
import {
  DEFAULT_WORKSPACE_SNAPSHOT,
  type WorkspaceSnapshot,
} from "../lib/workspace-snapshot.ts";

interface Deferred<T> {
  promise: Promise<T>;
  reject(reason?: unknown): void;
  resolve(value: T): void;
}

function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((nextResolve, nextReject) => {
    resolve = nextResolve;
    reject = nextReject;
  });
  return { promise, reject, resolve };
}

function facade(version = "test"): MermanDomainFacade {
  return { packageVersion: version } as MermanDomainFacade;
}

function session(
  value = facade(),
  onDispose: () => void = () => undefined,
): MermanSession {
  return { dispose: onDispose, facade: value };
}

function readyResponse(): Response {
  return new Response(new Uint8Array([0, 97, 115, 109]), {
    headers: { "content-type": "application/wasm" },
    status: 200,
  });
}

function dependencies(
  overrides: Partial<MermanRuntimeDependencies> = {},
): MermanRuntimeDependencies {
  return {
    createSession: () => session(),
    fetchWasm: async () => readyResponse(),
    initialize: async () => undefined,
    isInitialized: () => false,
    isRetryableInitializationError: (error) =>
      error instanceof WebAssembly.CompileError ||
      error instanceof WebAssembly.LinkError,
    loadModule: async () => ({ module: true }),
    ...overrides,
  };
}

test("freezes one configured input for detection, parse, layout, and render", () => {
  const source = "\uFEFF---\r\ntitle: 雪😀\r\n---\r\nflowchart TD\r\n  A --> B\r\n%%{init: {\"theme\":\"dark\"}}%%\r\n";
  const input = configuredMermanOperationInput(
    source,
    "forest",
    '{"layout":"elk"}',
    {
      diagramFont: "arial",
      layoutEnvironment: {
        containerWidth: 800,
        containerHeight: 600,
        screenAvailableWidth: 1280,
      },
      themePresetId: "studio",
      svgPipeline: "resvg-safe",
    },
  );

  assert.equal(Object.isFrozen(input), true);
  assert.equal(input.source, source);
  assert.deepEqual(new TextEncoder().encode(input.source), new TextEncoder().encode(source));
  assert.deepEqual(input.bindingOptions, {
    version: BINDING_OPTIONS_SCHEMA_VERSION,
    compatibility: "mermaid-13",
    theme: "studio",
    site_config: {
      layout: "elk",
      fontFamily: "Arial, Helvetica, sans-serif",
      themeVariables: { fontFamily: "Arial, Helvetica, sans-serif" },
    },
    layout: {
      container_width: 800,
      container_height: 600,
      screen_available_width: 1280,
    },
    svg: { profile: "parity", pipeline: "resvg-safe" },
  });
  assert.deepEqual(JSON.parse(input.bindingOptionsJson).site_config, input.bindingOptions.site_config);
  assert.equal("host_theme" in (input.bindingOptions ?? {}), false);
});

test("v4 keeps implicit Shoal separate from site overrides for every version and SVG producer", () => {
  const config = { layout: "dagre", flowchart: { layout: "elk", nodeSpacing: 42 } };
  const layoutEnvironment = { containerWidth: 720, containerHeight: 480, screenAvailableWidth: 1440 };
  for (const compatibility of ["mermaid-13", "mermaid-12"] as const) {
    for (const preferShoal of ["auto", "on", "off"] as const) {
      for (const svgProfile of ["parity", "auto"] as const) {
        const settings = { compatibility, preferShoal, svgProfile };
        const input = configuredMermanOperationInput("flowchart LR;A-->B", "auto", JSON.stringify(config), {
          ...settings, layoutEnvironment,
        });
        const preference = preferShoal === "auto" ? {} : { prefer_shoal: preferShoal === "on" };
        assert.equal(input.configurationError, null);
        assert.equal(input.compatibility, compatibility);
        assert.equal(input.preferShoal, preferShoal);
        assert.deepEqual(JSON.parse(input.bindingOptionsJson), {
          version: 4, compatibility, site_config: config, svg: { profile: svgProfile },
          layout: { container_width: 720, container_height: 480, screen_available_width: 1440, ...preference },
        });
        const plain = configuredMermanOperationInput("flowchart LR;A-->B", "auto", "{}", settings);
        assert.deepEqual(JSON.parse(plain.bindingOptionsJson), {
          version: 4, compatibility, svg: { profile: svgProfile },
          ...(preferShoal === "auto" ? {} : { layout: preference }),
        });
      }
    }
  }
});

test("captures the browser instant and its local offset when freezing a render", (context) => {
  const unixMillis = Date.parse("2026-11-14T05:23:45.678Z");
  context.mock.timers.enable({ apis: ["Date"], now: unixMillis });
  const offset = context.mock.method(Date.prototype, "getTimezoneOffset", () => -345);
  const frozen = operation();

  assert.equal(frozen.bindingOptions.fixed_unix_millis, unixMillis);
  assert.equal(frozen.bindingOptions.fixed_local_offset_minutes, 345);
  assert.equal(frozen.bindingOptions.fixed_today, undefined);
  assert.equal(offset.mock.callCount(), 1);
  context.mock.timers.tick(86_400_000);
  assert.equal(frozen.bindingOptions.fixed_unix_millis, unixMillis);
});

test("generic operation inputs keep deterministic defaults and accept an explicit runtime snapshot", (context) => {
  const unixMillis = Date.parse("2026-11-14T05:23:45.678Z");
  context.mock.timers.enable({ apis: ["Date"], now: unixMillis });
  const source = "gantt\nTask: task, 2026-11-14, 1d";
  const deterministic = configuredMermanOperationInput(source, "auto", "{}", undefined);
  context.mock.timers.tick(86_400_000);
  assert.deepEqual(
    configuredMermanOperationInput(source, "auto", "{}", undefined),
    deterministic,
  );
  assert.equal(deterministic.bindingOptions.fixed_unix_millis, undefined);
  assert.equal(deterministic.bindingOptions.fixed_local_offset_minutes, undefined);

  const runtimeSnapshot = { unixMillis, localOffsetMinutes: -210 };
  const explicit = configuredMermanOperationInput(source, "auto", "{}", { runtimeSnapshot });
  assert.equal(explicit.bindingOptions.fixed_unix_millis, unixMillis);
  assert.equal(explicit.bindingOptions.fixed_local_offset_minutes, -210);
  runtimeSnapshot.unixMillis += 1;
  assert.equal(explicit.bindingOptions.fixed_unix_millis, unixMillis);
});

test("browser facade keeps each measured or headless SVG with its single execution metadata", async (context) => {
  const { calls } = browserRenderFixture;
  const browserModuleUrl = new URL("./merman-browser.ts", import.meta.url).href;
  const fixtureUrl = new URL("./merman-browser-test-fixture.ts", import.meta.url).href;
  const fixtureSource = `
    export * from ${JSON.stringify(fixtureUrl)};
    import { browserRenderFixture } from ${JSON.stringify(fixtureUrl)};
    export const forwarded = [];
    export function detectDiagramFacts(source, optionsJson) {
      forwarded.push({ method: "detect", source, optionsJson });
      return { status: "available", syntaxId: "flowchart-v2", diagramType: "flowchart", validity: "valid", effectiveLayoutId: "dagre" };
    }
    export function parseJson(source, optionsJson) { forwarded.push({ method: "parse", source, optionsJson }); }
    export function layoutJson(source, optionsJson) { forwarded.push({ method: "layout-headless", source, optionsJson }); }
    export function layoutJsonWithTextMeasurer(source, measure, optionsJson) {
      forwarded.push({ method: "layout-browser", source, optionsJson });
      return JSON.stringify({ meta: { effective_config: { theme: source.includes("theme: forest") ? "forest" : "null" } } });
    }
    export function svgPlanJson(source, optionsJson) { forwarded.push({ method: "plan", source, optionsJson }); }
    export function renderAscii(source, options) {
      browserRenderFixture.calls.push({ mode: "legacy", source, optionsJson: options });
      return "ascii";
    }
  `;
  const fixtureModuleUrl = `data:text/javascript,${encodeURIComponent(fixtureSource)}`;
  const hooks = registerHooks({
    resolve(specifier, context, nextResolve) {
      if (specifier === "@mermanjs/web" && context.parentURL === browserModuleUrl) {
        return { url: fixtureModuleUrl, shortCircuit: true };
      }
      return nextResolve(specifier, context);
    },
  });
  const { mermanBrowserDependencies } = await import("./merman-browser.ts")
    .finally(() => hooks.deregister());
  const browserSession = mermanBrowserDependencies.createSession();
  context.after(() => browserSession.dispose());

  await context.test("detection, parse, layout and plan receive the original source and site layer", async () => {
    const fixture: { forwarded: { method: string; source: string; optionsJson: string }[] } = await import(fixtureModuleUrl);
    const source = '\uFEFF---\r\nconfig: {layout: dagre}\r\n---\r\nflowchart LR\r\n%%{init: {"theme":"dark"}}%%\r\nA[雪😀]';
    const configJson = '{"layout":"grid","flowchart":{"nodeSpacing":55,"theme":"neo-dark"}}';
    const browser = configuredMermanOperationInput(source, "auto", configJson, { textMeasurementMode: "browser" });
    const headless = configuredMermanOperationInput(source, "auto", configJson, { textMeasurementMode: "headless" });
    const detection = browserSession.facade.detectDiagram(browser);
    assert.equal(detection.status, "available");
    assert.equal(detection.appearance, undefined);
    browserSession.facade.parseJson(browser);
    browserSession.facade.layoutJson(browser);
    browserSession.facade.layoutJson(headless);
    browserSession.facade.svgPlan(browser);
    assert.deepEqual(fixture.forwarded.map(({ method }) => method), ["detect", "parse", "layout-browser", "layout-headless", "plan"]);
    for (const request of fixture.forwarded) {
      assert.deepEqual(Buffer.from(request.source, "utf8"), Buffer.from(source, "utf8"));
      assert.deepEqual(JSON.parse(request.optionsJson).site_config, JSON.parse(configJson));
    }
  });

  await context.test("Merman checks the site sentinel after resolving the source theme", async () => {
    const fixture: { forwarded: { method: string; source: string; optionsJson: string }[] } = await import(fixtureModuleUrl);
    const diagram = "flowchart LR\r\nA[雪😀] --> B";
    const source = `\uFEFF---\r\nconfig: {theme: forest}\r\n---\r\n${diagram}`;
    const config = '{"theme":"null"}';
    const input = configuredMermanOperationInput(source, "dark", config, undefined);
    const detection = browserSession.facade.detectDiagram(input);
    assert.equal(detection.status, "available");
    const result = browserSession.facade.render(input, detection);
    assert.equal(result.status, "success");
    assert.equal(result.canvasTone, "light");
    assert.deepEqual(fixture.forwarded.at(-1), { method: "layout-browser", source, optionsJson: input.bindingOptionsJson });
    assert.equal(calls.at(-1)?.source, source);
    assert.equal(calls.at(-1)?.optionsJson, input.bindingOptionsJson);
    assert.equal(JSON.parse(input.bindingOptionsJson).site_config.theme, "null");

    const withoutOverride = configuredMermanOperationInput(diagram, "dark", config, undefined);
    const callCount = calls.length;
    const failure = browserSession.facade.render(withoutOverride);
    assert.equal(failure.status, "failure");
    assert.match(failure.error.summary, /site_config\.theme "null".*"dark" palette/);
    assert.equal(calls.length, callCount);
  });

  await context.test("Merman backs the SVG with the resolved root theme when the scoped source theme is invalid", async () => {
    const fixture: { forwarded: { method: string; source: string; optionsJson: string }[] } = await import(fixtureModuleUrl);
    const source = "---\nconfig: {theme: forest, flowchart: {theme: unknown}}\n---\nflowchart LR\nA --> B";
    const input = configuredMermanOperationInput(source, "dark", '{"flowchart":{"theme":"dark"}}', undefined);
    const result = browserSession.facade.render(input, {
      ...browserSession.facade.detectDiagram(input),
      appearance: {
        state: "known",
        theme: { value: "unknown", origin: { kind: "frontmatter" }, construct_span: { start: 0, end: source.indexOf("flowchart LR") } },
        font: null,
        look: null,
      },
    });
    assert.equal(result.status, "success");
    assert.equal(result.canvasTone, "light");
    assert.deepEqual(fixture.forwarded.at(-1), { method: "layout-browser", source, optionsJson: input.bindingOptionsJson });
  });

  await context.test("theme resolution forwards authored bytes and preserves diagnostic locations", () => {
    const document = '{\n  "schema_version": 2,\n  "seed": { "accent": }\n}';
    const options = { appearance: "dark", auto_fix_contrast: true } as const;
    assert.deepEqual(browserSession.facade.resolveTheme(document, options), {
      ok: false, line: 3, column: 8, path: "seed.accent", message: "A color is required.",
    });
    assert.deepEqual(browserRenderFixture.themeCalls, [{ document, options }]);
  });

  for (const mode of ["browser", "headless"] as const) {
    await context.test(`${mode} publishes exactly one result call`, () => {
      calls.length = 0;
      const recipe = '{"schema_version":2,"extends":"studio","seed":{"accent":"#abcdef","accent":"#123456"}}';
      const source = "\uFEFF---\r\ntitle: 雪😀\r\n---\r\nflowchart TD\r\nA";
      const input = configuredMermanOperationInput(source, "forest", '{"flowchart":{"curve":"linear"}}', {
        textMeasurementMode: mode,
        compatibility: "mermaid-13",
        preferShoal: "off",
        themeDocumentJson: recipe,
        svgProfile: "auto",
        runtimeSnapshot: { unixMillis: 1_794_633_825_678, localOffsetMinutes: 345 },
      });
      const svg = `<svg xmlns="http://www.w3.org/2000/svg"><text>${mode} 雪</text></svg>`;
      browserRenderFixture.result = {
        svg,
        metadata: {
          version: 1,
          operation_id: "svg",
          media_type: "image/svg+xml",
          runtime_policy: "default",
          byte_length: Buffer.byteLength(svg),
          ...(mode === "browser" ? { svg_profile: "compact" } : {}),
          theme_outcome: { mode: "merman_native", appearance: "light", notices: [] },
        },
      };
      const result = browserSession.facade.render(input);
      assert.equal(result.status, "success");
      if (result.status !== "success") return;
      assert.equal(result.artifact.svg, browserRenderFixture.result.svg);
      assert.equal(result.metadata, browserRenderFixture.result.metadata);
      assert.equal(result.telemetry.compatibility, "mermaid-13");
      assert.equal(result.telemetry.preferShoal, "off");
      assert.equal(result.telemetry.requestedSvgProfile, "auto");
      assert.equal(result.telemetry.effectiveSvgProfile, mode === "browser" ? "compact" : "parity");
      assert.equal(result.telemetry.svgBytes, Buffer.byteLength(svg));
      assert.ok(Number.isFinite(result.telemetry.renderMs) && result.telemetry.renderMs >= 0);
      assert.equal(calls.length, 1);
      assert.equal(calls[0].mode, mode);
      assert.deepEqual(Buffer.from(calls[0].source, "utf8"), Buffer.from(source, "utf8"));
      assert.equal(calls[0].optionsJson, input.bindingOptionsJson);
      assert.deepEqual(JSON.parse(calls[0].optionsJson!).svg, { profile: "auto" });
      assert.ok(calls[0].optionsJson?.includes(recipe));
      assert.deepEqual(JSON.parse(calls[0].optionsJson!).site_config, { flowchart: { curve: "linear" } });
      assert.equal(JSON.parse(calls[0].optionsJson!).fixed_unix_millis, 1_794_633_825_678);
      assert.equal(JSON.parse(calls[0].optionsJson!).fixed_local_offset_minutes, 345);
      assert.equal(typeof calls[0].measurer, mode === "browser" ? "function" : "undefined");
    });
  }

  await context.test("ASCII skips theme compilation for Plain and forwards theme/options for colored HTML", () => {
    calls.length = 0;
    const source = "gantt\nTask: task, 2026-11-14, 1d";
    const input = configuredMermanOperationInput(source, "auto", '{"gantt":{"topPadding":40}}', {
      runtimeSnapshot: { unixMillis: 1_794_633_825_678, localOffsetMinutes: 345 },
      themeDocumentJson: '{"schema_version":2,"extends":"studio"}',
      compatibility: "mermaid-12",
      preferShoal: "on",
      svgPipeline: "resvg-safe",
    });
    const plainResult = browserSession.facade.renderAscii(input);
    assert.equal(plainResult.status, "success");
    assert.equal(calls.length, 1);
    assert.equal(calls[0].source, source);
    assert.deepEqual(JSON.parse(calls[0].optionsJson!), {
      version: BINDING_OPTIONS_SCHEMA_VERSION,
      compatibility: "mermaid-12",
      site_config: { gantt: { topPadding: 40 } },
      fixed_unix_millis: 1_794_633_825_678,
      fixed_local_offset_minutes: 345,
    });

    const htmlResult = browserSession.facade.renderAscii(input, {
      charset: "ascii",
      color_mode: "html",
      layout_profile: "compact",
      max_width: 80,
    });
    assert.equal(htmlResult.status, "success");
    assert.equal(calls.length, 2);
    assert.deepEqual(JSON.parse(calls[1].optionsJson!), {
      version: BINDING_OPTIONS_SCHEMA_VERSION,
      compatibility: "mermaid-12",
      site_config: { gantt: { topPadding: 40 } },
      fixed_unix_millis: 1_794_633_825_678,
      fixed_local_offset_minutes: 345,
      theme: { schema_version: 2, extends: "studio" },
      ascii: {
        charset: "ascii",
        color_mode: "html",
        layout_profile: "compact",
        max_width: 80,
      },
    });
  });

  await context.test("configuration and recipe errors retain the render failure boundary", () => {
    calls.length = 0;
    const invalidInput = configuredMermanOperationInput("flowchart TD\nA", "auto", "{", undefined);
    const invalidResult = browserSession.facade.render(invalidInput);
    assert.equal(invalidResult.status, "failure");
    if (invalidResult.status !== "failure") return;
    assert.equal(invalidResult.stage, "render");
    assert.equal(invalidResult.error, invalidInput.configurationError);
    assert.equal(calls.length, 0);

    browserRenderFixture.failure = { message: "Theme document is invalid.", code_name: "MERMAN_INVALID_OPTIONS" };
    const result = browserSession.facade.render(configuredMermanOperationInput("flowchart TD\nA", "auto", "{}", undefined));
    browserRenderFixture.failure = null;
    assert.equal(result.status, "failure");
    if (result.status !== "failure") return;
    assert.equal(result.stage, "render");
    assert.equal(result.error.summary, "Theme document is invalid.");
    assert.match(result.error.detail ?? "", /MERMAN_INVALID_OPTIONS/);
    assert.equal(calls.length, 1);
  });

  await context.test("unsupported native appearances fail before browser or headless runtime rendering", () => {
    calls.length = 0;
    for (const textMeasurementMode of ["browser", "headless"] as const) {
      const operation = freezeRenderOperation({
        workspace: { ...DEFAULT_WORKSPACE_SNAPSHOT, diagramTheme: "forest", themeAppearance: "dark", textMeasurementMode },
        themeCatalog: themeCatalogFixture(), hostAppearance: "dark",
        asciiEnabled: false, compareEnabled: true, diagnosticsEnabled: false,
        layoutEnvironment: { containerWidth: 800, containerHeight: 600 }, viewport: { width: 800, height: 600 },
        versions: { merman: "test-runtime", mermaid: "12.3.0" },
      });
      const result = browserSession.facade.render(operation);
      assert.equal(result.status, "failure");
      if (result.status !== "failure") continue;
      assert.equal(result.stage, "render");
      assert.equal(result.error, operation.configurationError);
      assert.match(result.error.summary, /does not support the "dark" appearance/);
      assert.equal(calls.length, 0);
    }
  });

  await context.test("unsafe SVG cannot publish its successful theme evidence", () => {
    calls.length = 0;
    browserRenderFixture.result = { ...browserRenderFixture.result, svg: '<svg xmlns="http://www.w3.org/2000/svg" onload="alert(1)" />' };
    const result = browserSession.facade.render(configuredMermanOperationInput("flowchart TD\nA", "auto", "{}", undefined));
    assert.equal(result.status, "failure");
    if (result.status !== "failure") return;
    assert.equal(result.stage, "svg-validation");
    assert.equal(result.artifact, null);
    assert.equal("metadata" in result, false);
    assert.equal(calls.length, 1);
  });

});

test("custom v2 document reaches the Rust transport intact and changes render identity", (context) => {
  const unixMillis = Date.parse("2026-11-14T05:23:45.678Z");
  context.mock.timers.enable({ apis: ["Date"], now: unixMillis });
  context.mock.method(Date.prototype, "getTimezoneOffset", () => -345);
  const recipe = '{"schema_version":2,"extends":"studio","seed":{"accent":"#123456","accent":"#abcdef"}}';
  const input = configuredMermanOperationInput("flowchart TD\nA", "auto", "{}", {
    themeDocumentJson: recipe,
  });
  assert.equal(input.configurationError, null);
  // Duplicate fields must reach Rust admission instead of disappearing in JSON.parse.
  assert.ok(input.bindingOptionsJson?.includes(recipe));
  assert.deepEqual(JSON.parse(input.bindingOptionsJson!).theme, JSON.parse(recipe));
  const custom = operation({ workspace: { themeDocumentJson: recipe } });
  assert.equal(sameRenderOperation(operation(), custom), false);
  assert.equal(JSON.parse(custom.bindingOptionsJson!).fixed_unix_millis, unixMillis);
  assert.equal(JSON.parse(custom.bindingOptionsJson!).fixed_local_offset_minutes, 345);
  context.mock.timers.tick(86_400_000);
  const exported = renderOperationWithSvgPipeline(custom, "resvg-safe");
  assert.ok(exported.bindingOptionsJson?.includes(recipe));
  assert.equal(JSON.parse(exported.bindingOptionsJson!).svg.pipeline, "resvg-safe");
  assert.equal(JSON.parse(exported.bindingOptionsJson!).fixed_unix_millis, unixMillis);
  assert.equal(JSON.parse(exported.bindingOptionsJson!).fixed_local_offset_minutes, 345);
});

test("invalid documents and mixed selections are configuration errors", () => {
  for (const options of [
    { themeDocumentJson: "null" },
    { themeDocumentJson: "{}" },
    { themeDocumentJson: '{"schema_version":1,"kind":"design"},"site_config":{}' },
    { themeDocumentJson: '{"schema_version":2,"extends":"studio"}', themePresetId: "brutalist" },
  ]) {
    const input = configuredMermanOperationInput("flowchart TD\nA", "auto", "{}", options);
    assert.ok(input.configurationError);
  }
});

test("passes the editor site layer independently from authored appearance", () => {
  const source = '---\nconfig: {theme: forest}\n---\nflowchart TD\nA-->B\n%%{init: {"flowchart":{"theme":"null"}}}%%';
  const configJson = '{"layout":"dagre","flowchart":{"curve":"linear"}}';
  const input = configuredMermanOperationInput(source, "dark", configJson, { diagramFont: "arial" });
  assert.equal(input.source, source);
  assert.equal(input.bindingOptions.site_config?.theme, "dark");
  assert.equal(input.bindingOptions.site_config?.layout, "dagre");
  assert.deepEqual(input.bindingOptions.site_config?.flowchart, { curve: "linear" });
  assert.equal(Object.isFrozen(input.bindingOptions.site_config), true);
  assert.equal(Object.isFrozen(input.bindingOptions.site_config?.themeVariables), true);
});

test("normal Merman operations distinguish the site sentinel from JSON null", () => {
  const source = "flowchart TD\r\nA[雪😀]";
  const sentinel = '{"theme":"null","layout":"dagre"}';
  const plain = configuredMermanOperationInput(source, "default", sentinel, undefined);
  const native = configuredMermanOperationInput(source, "dark", sentinel, { themePresetId: "studio" });
  const absent = configuredMermanOperationInput(source, "dark", '{"theme":null}', undefined);
  for (const operation of [plain, native, absent]) {
    assert.equal(operation.configurationError, null);
    assert.equal(operation.source, source);
  }
  assert.deepEqual(plain.bindingOptions.site_config, { theme: "null", layout: "dagre" });
  assert.deepEqual(native.bindingOptions.site_config, { layout: "dagre" });
  assert.equal(native.bindingOptions.theme, "studio");
  assert.deepEqual(absent.bindingOptions.site_config, { theme: "dark" });
});

test("host-owned settings in the Config Editor fail before becoming a site override", () => {
  const source = 'flowchart TD\nA-->B\n%%{init: {"theme":"forest"}}%%';
  const input = configuredMermanOperationInput(source, "dark", '{"secure":["theme"]}', { diagramFont: "arial" });
  assert.match(input.configurationError?.summary ?? "", /site_config\.secure/);
  assert.equal(input.bindingOptions.site_config, undefined);
  assert.equal(input.source, source);
});

test("keeps headless layout distinct from an observed browser screen", () => {
  const input = configuredMermanOperationInput(
    "C4Context\nPerson(customer, Customer)",
    "default",
    "{}",
    {
      layoutEnvironment: {
        containerWidth: 800,
        containerHeight: 600,
      },
    },
  );

  assert.deepEqual(input.bindingOptions.layout, {
    container_width: 800,
    container_height: 600,
  });
});

test("sends Mermaid defaults and the UI font only as site settings", () => {
  const input = configuredMermanOperationInput(
    "flowchart TD\nA",
    "default",
    "{}",
    { diagramFont: "trebuchet" },
  );

  assert.match(String(input.bindingOptions.site_config?.fontFamily), /trebuchet ms/);
  assert.equal(input.bindingOptions.version, BINDING_OPTIONS_SCHEMA_VERSION);
  assert.equal(input.bindingOptions.site_config?.theme, "default");
  assert.equal(input.bindingOptions.theme, undefined);
  assert.deepEqual(input.bindingOptions.svg, { profile: "parity" });
});

test("default operation inputs inherit the theme font without adding site settings", () => {
  for (const options of [undefined, { diagramFont: "inherit" as const }, { themePresetId: "ghibli" }]) {
    const input = configuredMermanOperationInput("pie\n\"Tea\": 4", "auto", "{}", options);
    assert.equal(input.bindingOptions.site_config, undefined);
  }
});

test("Merman presets omit Mermaid theme selection but retain editor behavior", () => {
  const source = "stateDiagram-v2\nA\nnote right of A : Terminal note";
  const input = configuredMermanOperationInput(source, "default", '{"theme":"dark","state":{"theme":"forest","padding":12}}', {
    diagramFont: "trebuchet",
    themePresetId: "studio",
  });
  assert.equal(input.source, source);
  assert.equal(input.bindingOptions.site_config?.theme, undefined);
  assert.deepEqual(input.bindingOptions.site_config?.state, { padding: 12 });
  assert.match(String(input.bindingOptions.site_config?.fontFamily), /trebuchet ms/);
  assert.equal(input.bindingOptions.theme, "studio");
  assert.equal(input.configurationError, null);
});

test("the site font is independent from the source and Merman theme request", () => {
  const source = 'flowchart TD\nA-->B\n%%{init: {"theme":"dark","fontFamily":"Native Font"}}%%';
  const configJson = '{"theme":"forest","fontFamily":"User Font","themeVariables":{"fontFamily":"Variable Font"}}';
  const input = configuredMermanOperationInput(source, "default", configJson, {
    diagramFont: "arial",
    themePresetId: "studio",
  });
  assert.equal(input.source, source);
  assert.deepEqual(input.bindingOptions.site_config, {
    fontFamily: "User Font",
    themeVariables: { fontFamily: "Variable Font" },
  });
  assert.equal(input.bindingOptions.theme, "studio");
  assert.equal(input.configurationError, null);
});

test("preview catalog admission preserves selections and only omits unavailable presets", () => {
  const catalog = themeCatalogFixture();
  for (const [themeCatalog, id, unavailable] of [
    [undefined, "future-preset", false],
    [catalog, "future-preset", true],
    [catalog, "studio", false],
  ] as const) {
    const frozen = operation({ workspace: { themePresetId: id }, themeCatalog });
    assert.equal(frozen.themePresetId, id);
    assert.equal(frozen.unavailableThemePresetId, unavailable ? id : null);
    assert.equal(frozen.bindingOptions.theme, unavailable ? undefined : id);
    const raster = renderOperationWithSvgPipeline(frozen, "resvg-safe");
    assert.equal(raster.unavailableThemePresetId, frozen.unavailableThemePresetId);
    assert.equal(raster.bindingOptions.theme, frozen.bindingOptions.theme);
  }
  const invalid = operation({
    themeCatalog: { ...themeCatalogFixture(), presets: [] },
    workspace: {
      themePresetId: "future-preset",
      themeDocumentJson: '{"schema_version":2,"extends":"studio"}',
    },
  });
  assert.ok(invalid.configurationError);
  assert.equal(invalid.unavailableThemePresetId, null);
});

test("keeps Mermaid theme, compiled theme preset, and SVG pipeline independent", () => {
  const plain = configuredMermanOperationInput(
    "flowchart TD\nA",
    "default",
    "{}",
    undefined,
  );
  const themeOnly = configuredMermanOperationInput(
    "flowchart TD\nA",
    "dark",
    "{}",
    {
      themePresetId: "future-theme",
    },
  );
  const pipelineOnly = configuredMermanOperationInput(
    "flowchart TD\nA",
    "neutral",
    "{}",
    {
      svgPipeline: "readable",
    },
  );

  assert.equal(plain.bindingOptions.theme, undefined);
  assert.deepEqual(plain.bindingOptions.svg, { profile: "parity" });
  assert.equal(themeOnly.bindingOptions.theme, "future-theme");
  assert.deepEqual(pipelineOnly.bindingOptions.svg, { profile: "parity", pipeline: "readable" });
  for (const [input, theme] of [[plain, "default"], [themeOnly, undefined], [pipelineOnly, "neutral"]] as const) {
    assert.equal(input.bindingOptions.version, BINDING_OPTIONS_SCHEMA_VERSION);
    assert.equal(input.bindingOptions.site_config?.theme, theme);
  }
});

test("freezes invalid config as operation evidence instead of throwing", () => {
  const input = configuredMermanOperationInput(
    "flowchart TD\nA",
    "default",
    "{invalid",
    undefined,
  );

  assert.equal(input.source, "flowchart TD\nA");
  assert.equal(input.bindingOptions.site_config, undefined);
  assert.equal(Object.isFrozen(input.configurationError), true);
  assert.match(input.configurationError?.summary ?? "", /JSON/);
});

test("identity covers every render-operation axis", (context) => {
  context.mock.timers.enable({ apis: ["Date"], now: 1_794_633_825_678 });
  const base = operation();
  assert.equal(sameRenderOperation(base, operation()), true);
  assert.equal(Object.isFrozen(base.bindingOptions), true);
  assert.equal(Object.isFrozen(base.layoutEnvironment), true);
  assert.equal(Object.isFrozen(base.versions), true);
  assert.equal(Object.isFrozen(base.viewport), true);

  const variants = [
    operation({ workspace: { code: "flowchart TD\nB" } }),
    operation({ workspace: { mermaidConfig: '{"layout":"elk"}' } }),
    operation({ workspace: { diagramTheme: "dark" } }),
    operation({ workspace: { diagramFont: "arial" } }),
    operation({ workspace: { themePresetId: "preset" } }),
    operation({ workspace: { svgPipeline: "readable" } }),
    operation({ workspace: { svgProfile: "auto" } }),
    operation({ workspace: { compatibility: "mermaid-12" } }),
    operation({ workspace: { preferShoal: "off" } }),
    operation({ workspace: { textMeasurementMode: "headless" } }),
    operation({
      layoutEnvironment: { containerWidth: 801, containerHeight: 600 },
    }),
    operation({ compareEnabled: false }),
    operation({ diagnosticsEnabled: true }),
    operation({ viewport: { width: 801, height: 600 } }),
    operation({ versions: { merman: "next", mermaid: "11.16.0" } }),
    operation({ runtimeSnapshot: {
      unixMillis: 1_794_633_825_679,
      localOffsetMinutes: base.bindingOptions.fixed_local_offset_minutes!,
    } }),
    operation({ runtimeSnapshot: {
      unixMillis: 1_794_633_825_678,
      localOffsetMinutes: base.bindingOptions.fixed_local_offset_minutes! + 60,
    } }),
  ];
  for (const variant of variants) {
    assert.equal(sameRenderOperation(base, variant), false);
  }

  const resvg = renderOperationWithSvgPipeline(base, "resvg-safe");
  assert.equal(resvg.svgPipeline, "resvg-safe");
  assert.deepEqual(resvg.bindingOptions.svg, { profile: "parity", pipeline: "resvg-safe" });
  assert.equal(resvg.bindingOptions.site_config, base.bindingOptions.site_config);
  assert.equal(sameRenderOperation(base, resvg), false);
});

test("replacing the SVG pipeline preserves Auto through non-default and default pipelines", () => {
  const auto = operation({
    workspace: { svgProfile: "auto", svgPipeline: "readable", compatibility: "mermaid-12", preferShoal: "on" },
  });
  const resvg = renderOperationWithSvgPipeline(auto, "resvg-safe");
  assert.equal(JSON.parse(resvg.bindingOptionsJson).compatibility, "mermaid-12");
  assert.equal(JSON.parse(resvg.bindingOptionsJson).layout.prefer_shoal, true);
  assert.deepEqual(JSON.parse(resvg.bindingOptionsJson).svg, { profile: "auto", pipeline: "resvg-safe" });
  assert.equal(resvg.svgProfile, "auto");
  const parityPipeline = renderOperationWithSvgPipeline(resvg, "parity");
  assert.deepEqual(JSON.parse(parityPipeline.bindingOptionsJson).svg, { profile: "auto" });
  assert.deepEqual(auto.bindingOptions.svg, { profile: "auto", pipeline: "readable" });
});

test("coalesces callers and starts module import and WASM fetch together", async () => {
  const moduleResult = deferred<unknown>();
  const wasmResult = deferred<Response>();
  const calls: string[] = [];
  const value = facade("coalesced");
  const runtime = createMermanRuntime(
    dependencies({
      createSession: () => session(value),
      fetchWasm: () => {
        calls.push("fetch");
        return wasmResult.promise;
      },
      initialize: async () => {
        calls.push("initialize");
      },
      loadModule: () => {
        calls.push("import");
        return moduleResult.promise;
      },
    }),
  );

  const callers = Array.from({ length: 6 }, () => runtime.ensureReady());
  const first = callers[0];
  assert.deepEqual(calls, ["import", "fetch"]);
  assert.ok(callers.every((caller) => caller === first));
  const loading = runtime.store.getState();
  assert.equal(loading.status, "loading");
  assert.equal(loading.status === "loading" ? loading.stage : null, "acquire");

  moduleResult.resolve({ module: true });
  wasmResult.resolve(readyResponse());
  assert.equal(await first, value);
  assert.equal(runtime.store.getState().status, "ready");
  assert.deepEqual(calls, ["import", "fetch", "initialize"]);
});

function operation({
  asciiEnabled = false,
  compareEnabled = true,
  diagnosticsEnabled = false,
  layoutEnvironment = {
    containerWidth: 800,
    containerHeight: 600,
    screenAvailableWidth: 1280,
  },
  versions = { merman: "test", mermaid: "11.16.0" },
  runtimeSnapshot,
  viewport = { width: 800, height: 600 },
  themeCatalog,
  workspace: workspaceOverrides = {},
}: {
  asciiEnabled?: boolean;
  compareEnabled?: boolean;
  diagnosticsEnabled?: boolean;
  layoutEnvironment?: FreezeRenderOperationInput["layoutEnvironment"];
  versions?: FreezeRenderOperationInput["versions"];
  runtimeSnapshot?: FreezeRenderOperationInput["runtimeSnapshot"];
  viewport?: FreezeRenderOperationInput["viewport"];
  themeCatalog?: FreezeRenderOperationInput["themeCatalog"];
  workspace?: Partial<WorkspaceSnapshot>;
} = {}) {
  const workspace: WorkspaceSnapshot = {
    ...DEFAULT_WORKSPACE_SNAPSHOT,
    code: "flowchart TD\nA",
    ...workspaceOverrides,
  };
  return freezeRenderOperation({
    asciiEnabled,
    compareEnabled,
    diagnosticsEnabled,
    layoutEnvironment,
    versions,
    runtimeSnapshot,
    viewport,
    themeCatalog,
    workspace,
  });
}

test("retries a compile failure with one reload response", async () => {
  const fetchModes: MermanRequestCache[] = [];
  let initializeCalls = 0;
  const runtime = createMermanRuntime(
    dependencies({
      fetchWasm: async ({ cache }) => {
        fetchModes.push(cache);
        return readyResponse();
      },
      initialize: async () => {
        initializeCalls += 1;
        if (initializeCalls === 1) {
          throw new WebAssembly.CompileError("bad cached bytes");
        }
      },
    }),
  );

  await runtime.ensureReady();
  assert.deepEqual(fetchModes, ["default", "reload"]);
  assert.equal(initializeCalls, 2);
  assert.equal(runtime.store.getState().status, "ready");
});

test("retries a LinkError with one reload response", async () => {
  const fetchModes: MermanRequestCache[] = [];
  let initializeCalls = 0;
  const runtime = createMermanRuntime(
    dependencies({
      fetchWasm: async ({ cache }) => {
        fetchModes.push(cache);
        return readyResponse();
      },
      initialize: async () => {
        initializeCalls += 1;
        if (initializeCalls === 1) {
          throw new WebAssembly.LinkError("stale import table");
        }
      },
    }),
  );

  await runtime.ensureReady();
  assert.deepEqual(fetchModes, ["default", "reload"]);
  assert.equal(initializeCalls, 2);
  assert.equal(runtime.store.getState().status, "ready");
});

test("keeps the second compile failure as a staged error", async () => {
  const fetchModes: MermanRequestCache[] = [];
  const runtime = createMermanRuntime(
    dependencies({
      fetchWasm: async ({ cache }) => {
        fetchModes.push(cache);
        return readyResponse();
      },
      initialize: async () => {
        throw new WebAssembly.CompileError("still invalid");
      },
    }),
  );

  await assert.rejects(runtime.ensureReady(), /still invalid/);
  assert.deepEqual(fetchModes, ["default", "reload"]);
  const state = runtime.store.getState();
  assert.equal(state.status, "error");
  assert.equal(state.error.stage, "initialize");
  assert.equal(state.error.recovery, "retry");
});

test("marks dynamic import failure as reload-required", async () => {
  const runtime = createMermanRuntime(
    dependencies({
      loadModule: async () => {
        throw new Error("chunk unavailable");
      },
    }),
  );

  await assert.rejects(runtime.ensureReady(), /chunk unavailable/);
  const state = runtime.store.getState();
  assert.equal(state.status, "error");
  assert.equal(state.error.stage, "module-import");
  assert.equal(state.error.recovery, "reload");
  await assert.rejects(runtime.retry(), /chunk unavailable/);
});

test("preserves structured binding failure details", async () => {
  const runtime = createMermanRuntime(
    dependencies({
      loadModule: async () => {
        throw {
          version: 1,
          ok: false,
          code: 9,
          code_name: "MERMAN_INTERNAL_ERROR",
          message: "Runtime initialization failed.",
        };
      },
    }),
  );

  const firstFailure = await runtime.ensureReady().catch((error) => error);
  const state = runtime.store.getState();
  assert.equal(state.status, "error");
  if (state.status !== "error") return;
  assert.equal(state.error.message, "Runtime initialization failed.");
  assert.match(state.error.detail ?? "", /MERMAN_INTERNAL_ERROR/);
  assert.doesNotMatch(state.error.message, /\[object Object\]/);

  const repeatedFailure = await runtime.ensureReady().catch((error) => error);
  for (const failure of [firstFailure, repeatedFailure]) {
    assert.ok(failure instanceof MermanRuntimeError);
    assert.equal(failure.stage, "module-import");
    assert.equal(failure.recovery, "reload");
    assert.equal(failure.message, "Runtime initialization failed.");
    assert.match(failure.detail ?? "", /MERMAN_INTERNAL_ERROR/);
  }
});

test("aborts the sibling WASM fetch when module import fails", async () => {
  let fetchAborted = false;
  const runtime = createMermanRuntime(
    dependencies({
      fetchWasm: ({ signal }) =>
        new Promise<Response>((_resolve, reject) => {
          signal.addEventListener("abort", () => {
            fetchAborted = true;
            reject(new DOMException("aborted", "AbortError"));
          });
        }),
      loadModule: async () => {
        throw new Error("chunk unavailable");
      },
    }),
  );

  await assert.rejects(runtime.ensureReady(), /chunk unavailable/);
  assert.equal(fetchAborted, true);
  const state = runtime.store.getState();
  assert.equal(state.status, "error");
  assert.equal(state.error.stage, "module-import");
});

test("rejects invalid responses before initialization", async () => {
  let initializeCalls = 0;
  const runtime = createMermanRuntime(
    dependencies({
      fetchWasm: async () =>
        new Response("not wasm", {
          headers: { "content-type": "text/plain" },
          status: 200,
        }),
      initialize: async () => {
        initializeCalls += 1;
      },
    }),
  );

  await assert.rejects(runtime.ensureReady(), /application\/wasm/);
  assert.equal(initializeCalls, 0);
  const state = runtime.store.getState();
  assert.equal(state.status, "error");
  assert.equal(state.error.stage, "response-validation");
});

test("classifies an HTTP failure before initialization", async () => {
  const runtime = createMermanRuntime(
    dependencies({
      fetchWasm: async () => new Response(null, { status: 404 }),
    }),
  );

  await assert.rejects(runtime.ensureReady(), /HTTP 404/);
  const state = runtime.store.getState();
  assert.equal(state.status, "error");
  assert.equal(state.error.stage, "response-validation");
  assert.equal(state.error.recovery, "retry");
});

test("discards late completion and disposes its unpublished session", async () => {
  const initialization = deferred<void>();
  let sessionDisposals = 0;
  const runtime = createMermanRuntime(
    dependencies({
      createSession: () => session(facade(), () => (sessionDisposals += 1)),
      initialize: () => initialization.promise,
    }),
  );

  const pending = runtime.ensureReady();
  runtime.dispose();
  initialization.resolve();
  await assert.rejects(pending, /superseded/i);
  assert.equal(sessionDisposals, 1);
  assert.equal(runtime.store.getState().status, "idle");
});

test("replaces discriminated states without retaining disposed payloads", async () => {
  const runtime = createMermanRuntime(dependencies());

  await runtime.ensureReady();
  assert.deepEqual(Object.keys(runtime.store.getState()).sort(), [
    "facade",
    "status",
    "suspended",
  ]);

  runtime.dispose();
  const idle = runtime.store.getState();
  assert.deepEqual(Object.keys(idle).sort(), ["status", "suspended"]);
  assert.equal("facade" in idle, false);
  assert.equal("stage" in idle, false);
  assert.equal("error" in idle, false);
});

test("retry preserves an already ready session", async () => {
  const value = facade("healthy");
  let sessionDisposals = 0;
  const runtime = createMermanRuntime(
    dependencies({
      createSession: () => session(value, () => (sessionDisposals += 1)),
    }),
  );

  assert.equal(await runtime.ensureReady(), value);
  assert.equal(await runtime.retry(), value);
  assert.equal(runtime.store.getState().status, "ready");
  assert.equal(sessionDisposals, 0);
});

test("preserves ready session through BFCache and disposes on final exit", async () => {
  let sessionDisposals = 0;
  const runtime = createMermanRuntime(
    dependencies({
      createSession: () => session(facade(), () => (sessionDisposals += 1)),
    }),
  );
  const target = new FakeLifecycleTarget();
  const remove = installMermanDocumentLifecycle(runtime, target);

  await runtime.ensureReady();
  target.window.emit("pagehide", { persisted: true });
  assert.equal(runtime.store.getState().status, "ready");
  assert.equal(runtime.store.getState().suspended, true);
  assert.equal(sessionDisposals, 0);

  target.window.emit("pageshow", { persisted: true });
  await Promise.resolve();
  assert.equal(runtime.store.getState().status, "ready");
  assert.equal(runtime.store.getState().suspended, false);

  target.window.emit("pagehide", { persisted: false });
  assert.equal(runtime.store.getState().status, "idle");
  assert.equal(sessionDisposals, 1);
  assert.equal(target.window.registeredTypes().includes("unload"), false);

  remove();
  assert.equal(target.window.listenerCount(), 0);
  assert.equal(target.document.listenerCount(), 0);
});

test("coalesces overlapping document lifecycle signals", async () => {
  const runtime = createMermanRuntime(dependencies());
  const target = new FakeLifecycleTarget();
  let destroys = 0;
  let resumes = 0;
  let suspends = 0;
  const remove = installMermanDocumentLifecycle(runtime, target, {
    onDestroy: () => (destroys += 1),
    onResume: () => (resumes += 1),
    onSuspend: () => (suspends += 1),
  });

  await runtime.ensureReady();
  target.window.emit("pagehide", { persisted: true });
  target.document.emit("freeze");
  assert.equal(suspends, 1);

  target.window.emit("pageshow", { persisted: true });
  target.document.emit("resume");
  await Promise.resolve();
  assert.equal(resumes, 1);

  target.window.emit("pagehide", { persisted: false });
  target.window.emit("pagehide", { persisted: false });
  assert.equal(destroys, 1);
  remove();
});

test("publishes lifecycle resume only after the runtime is ready", async () => {
  const resumed = deferred<MermanDomainFacade>();
  let resumeCallbacks = 0;
  const runtime = {
    dispose() {},
    ensureReady: () => resumed.promise,
    resume: () => resumed.promise,
    retry: () => resumed.promise,
    store: {} as MermanRuntime["store"],
    suspend() {},
  } satisfies MermanRuntime;
  const target = new FakeLifecycleTarget();
  const remove = installMermanDocumentLifecycle(runtime, target, {
    onResume: () => (resumeCallbacks += 1),
  });

  target.window.emit("pagehide", { persisted: true });
  target.window.emit("pageshow", { persisted: true });
  assert.equal(resumeCallbacks, 0);
  resumed.resolve(facade());
  await Promise.resolve();
  assert.equal(resumeCallbacks, 1);
  remove();
});

class FakeEventTarget {
  private readonly listeners = new Map<string, Set<(event: Event) => void>>();

  addEventListener(type: string, listener: (event: Event) => void): void {
    const listeners = this.listeners.get(type) ?? new Set();
    listeners.add(listener);
    this.listeners.set(type, listeners);
  }

  emit(type: string, properties: Record<string, unknown> = {}): void {
    const event = Object.assign(new Event(type), properties);
    for (const listener of this.listeners.get(type) ?? []) {
      listener(event);
    }
  }

  listenerCount(): number {
    return [...this.listeners.values()].reduce((count, listeners) => {
      return count + listeners.size;
    }, 0);
  }

  registeredTypes(): string[] {
    return [...this.listeners.keys()];
  }

  removeEventListener(type: string, listener: (event: Event) => void): void {
    this.listeners.get(type)?.delete(listener);
  }
}

class FakeLifecycleTarget implements MermanDocumentLifecycleTarget {
  readonly document = Object.assign(new FakeEventTarget(), {
    visibilityState: "visible",
  });
  readonly window = new FakeEventTarget();
}
