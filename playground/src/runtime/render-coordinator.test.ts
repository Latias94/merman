import assert from "node:assert/strict";
import test, { type TestContext } from "node:test";
import type { LayoutOptions, SvgPlanResult, SvgRenderMetadata, ThemeOutcome } from "@mermanjs/web";
import { resolveMermaidCanvasTone } from "../lib/mermaid-canvas-tone.ts";
import { projectNavigableInlineSvg } from "./render-artifact.ts";

import type { MermanDomainFacade } from "./merman-core.ts";
import { captureProjectHandoff, generateProjectHandoff } from "../lib/project-handoff.ts";
import { themeCatalogFixture } from "../lib/theme-appearance.test-fixture.ts";
import { utf8ByteLength } from "../lib/utf8.ts";
import {
  freezeRenderOperation,
  previewRenderWithShoalFrame,
  type FreezeRenderOperationInput,
  type ConfiguredMermanOperationInput,
  type FrozenRenderOperation,
} from "./merman-operation-input.ts";
import {
  DEFAULT_RENDER_PREFERENCES,
  DEFAULT_WORKSPACE_SNAPSHOT,
  type WorkspaceSnapshot,
} from "../lib/workspace-snapshot.ts";
import { MERMAID_JS_VERSION } from "./mermaid-requirements.ts";
import {
  captureRenderViewport,
  type CapturedRenderViewport,
} from "./render-viewport.ts";
import {
  createRenderCoordinator,
  currentWorkspaceRender,
  type CompletedRenderBatch,
  type RenderCoordinatorInput,
} from "./render-coordinator.ts";
import {
  selectCurrentDiagramType,
  selectVisibleCanvasTone,
  selectVisibleMermanRenderMetadata,
  selectVisibleMermanRenderTelemetry,
} from "./use-render-coordinator.ts";
import type {
  MermaidRealmController,
  MermaidRealmRenderResult,
} from "./mermaid-realm-controller.ts";

test("freezes one canonical environment into Merman and Mermaid inputs", async () => {
  const compare = fakeCompare([Promise.resolve(mermaidSuccess("canonical"))]);
  const renderedOperations: FrozenRenderOperation[] = [];
  const domainFacade: MermanDomainFacade = {
    ...facade(),
    render(operation) {
      renderedOperations.push(operation as FrozenRenderOperation);
      return facade().render(operation);
    },
  };
  const coordinator = createRenderCoordinator({ compare, debounceMs: 0 });
  coordinator.setFeatures({
    asciiEnabled: false,
    compareEnabled: true,
    diagnosticsEnabled: false,
  });
  coordinator.setInput(
    input(
      "canonical",
      domainFacade,
      {},
      captureRenderViewport(),
    ),
  );

  await waitFor(() => coordinator.store.getState().status === "success");

  const renderedOperation = renderedOperations[0];
  assert.ok(renderedOperation);
  assert.equal("renderViewportMode" in renderedOperation, false);
  assert.equal("renderViewportStatus" in renderedOperation, false);
  assert.deepEqual(renderedOperation.layoutEnvironment, {
    containerWidth: 800,
    containerHeight: 600,
    screenAvailableWidth: 800,
  });
  assert.deepEqual(renderedOperation.viewport, { width: 800, height: 600 });
  assert.deepEqual(compare.calls[0]?.viewport, { width: 800, height: 600 });
  assert.equal(compare.calls[0]?.screenAvailableWidth, 800);
});

test("a Merman site palette limitation still sends the exact input to the reference realm", async (t) => {
  const compare = fakeCompare([Promise.resolve(mermaidSuccess("reference-sentinel", "dark"))]);
  const base = facade();
  const domain: MermanDomainFacade = {
    ...base,
    detectDiagram(operation) {
      const facts = base.detectDiagram(operation);
      assert.equal(facts.status, "available");
      return { ...facts, effectiveLayoutId: "tidy-tree" };
    },
    render(operation) {
      assert.equal(operation.configurationError, null);
      assert.ok(operation.pendingSitePaletteIssue);
      return rawFailureFacade(new Error(operation.pendingSitePaletteIssue)).render(operation);
    },
  };
  const coordinator = createRenderCoordinator({ compare, debounceMs: 0 });
  t.after(() => coordinator.dispose());
  coordinator.setFeatures({ asciiEnabled: false, compareEnabled: true, diagnosticsEnabled: false });
  const source = "---\r\ntitle: 雪😀\r\n---\r\nflowchart LR\r\nA --> B\r\n";
  const config = '{"theme":"null","layout":"tidy-tree"}';
  coordinator.setInput(input(source, domain, { diagramTheme: "dark", mermaidConfig: config }));
  await waitFor(() => coordinator.store.getState().status === "partial");
  const state = coordinator.store.getState();
  assert.equal(state.status, "partial");
  assert.equal(state.merman.status, "failure");
  assert.equal(state.mermaid?.status, "success");
  assert.equal(selectVisibleCanvasTone(state), "dark");
  assert.equal(compare.calls.length, 1);
  assert.deepEqual(Buffer.from(compare.calls[0].source, "utf8"), Buffer.from(source, "utf8"));
  assert.equal(compare.calls[0].configJson, config);
  assert.equal(compare.calls[0].theme, "dark");
  assert.deepEqual(compare.calls[0].externalRequirements.layoutModules, ["tidy-tree"]);
});

test("host Follow switches the native literal for both engines without changing source", async (t) => {
  const compare = fakeCompare([Promise.resolve(mermaidSuccess("native"))]);
  const operations: FrozenRenderOperation[] = [];
  const base = facade();
  const domain: MermanDomainFacade = {
    ...base, themeCatalog: themeCatalogFixture,
    render(operation) { operations.push(operation as FrozenRenderOperation); return base.render(operation); },
  };
  const coordinator = createRenderCoordinator({ compare, debounceMs: 0 });
  t.after(() => coordinator.dispose());
  coordinator.setFeatures({ asciiEnabled: false, compareEnabled: true, diagnosticsEnabled: false });
  coordinator.setInput({ ...input("same native source", domain, { diagramTheme: "neo", themeAppearance: "follow" }), hostAppearance: "dark" });
  await waitFor(() => coordinator.store.getState().status === "success");
  assert.equal(compare.calls[0].theme, "neo-dark");
  assert.equal(operations[0].bindingOptions.site_config?.theme, "neo-dark");
  assert.equal(operations[0].theme, "neo");
  assert.equal(operations[0].resolvedThemeAppearance, "dark");
  assert.equal(operations[0].source, "same native source");
});

test("unsupported native appearances reject both Compare engines and recover through Follow", async (t) => {
  const compare = fakeCompare([Promise.resolve(mermaidSuccess("forest-follow", "forest"))]);
  const operations: FrozenRenderOperation[] = [];
  const base = facade();
  const domain: MermanDomainFacade = {
    ...base, themeCatalog: themeCatalogFixture,
    render(operation) {
      operations.push(operation as FrozenRenderOperation);
      return operation.configurationError
        ? { status: "failure", stage: "render", artifact: null, renderTime: 0, error: operation.configurationError }
        : base.render(operation);
    },
  };
  const coordinator = createRenderCoordinator({ compare, debounceMs: 0 });
  t.after(() => coordinator.dispose());
  coordinator.setFeatures({ asciiEnabled: false, compareEnabled: true, diagnosticsEnabled: false });
  const request = input("flowchart LR\nA[Forest] --> B", domain, { diagramTheme: "forest", themeAppearance: "dark" });
  coordinator.setInput({ ...request, hostAppearance: "dark" });
  await waitFor(() => coordinator.store.getState().status === "failed");
  const failed = coordinator.store.getState();
  assert.equal(failed.status, "failed");
  if (failed.status !== "failed") return;
  assert.equal(failed.snapshot.operation.resolvedThemeAppearance, null);
  assert.match(failed.snapshot.operation.configurationError?.summary ?? "", /does not support the "dark" appearance/);
  assert.equal(failed.merman.status, "failure");
  assert.equal(failed.mermaid?.status, "failure");
  assert.equal(compare.calls.length, 0);
  coordinator.setInput({ ...request, workspace: { ...request.workspace, themeAppearance: "follow" }, hostAppearance: "dark" });
  await waitFor(() => coordinator.store.getState().status === "success");
  assert.equal(compare.calls.length, 1);
  assert.equal(compare.calls[0].theme, "forest");
  assert.equal(operations[1].configurationError, null);
  assert.equal(operations[1].resolvedThemeAppearance, "light");
});

test("host-only updates rerender Follow only when its effective appearance changes", async (t) => {
  const operations: FrozenRenderOperation[] = [];
  const base = facade();
  let catalogs = 0;
  const domain: MermanDomainFacade = {
    ...base, themeCatalog() { catalogs += 1; return themeCatalogFixture(); },
    render(operation) { operations.push(operation as FrozenRenderOperation); return base.render(operation); },
  };
  const coordinator = createRenderCoordinator({ compare: fakeCompare([]), debounceMs: 0 });
  t.after(() => coordinator.dispose());
  const request = input("same document source", domain, {
    themeDocumentJson: '{"schema_version":2,"extends":"studio"}', themeAppearance: "follow",
  });
  coordinator.setInput({ ...request, hostAppearance: "light" });
  await waitFor(() => operations.length === 1 && coordinator.store.getState().status === "success");
  coordinator.setInput({ ...request, hostAppearance: "dark" });
  await waitFor(() => operations.length === 2 && coordinator.store.getState().status === "success");
  assert.deepEqual(operations.map((operation) => operation.resolvedThemeAppearance), ["light", "dark"]);
  assert.equal(catalogs, 1);
  coordinator.setInput({ ...request, workspace: { ...request.workspace, themeAppearance: "light" }, hostAppearance: "dark" });
  await waitFor(() => operations.length === 3 && coordinator.store.getState().status === "success");
  coordinator.setInput({ ...request, workspace: { ...request.workspace, themeAppearance: "light" }, hostAppearance: "light" });
  await new Promise((resolve) => setTimeout(resolve, 10));
  assert.equal(operations.length, 3);
});

test("Follow on a single appearance does not rerender for an unavailable host appearance", async (t) => {
  let rendered = 0;
  const base = facade();
  const domain: MermanDomainFacade = {
    ...base, themeCatalog: themeCatalogFixture,
    render(operation) { rendered += 1; return base.render(operation); },
  };
  const coordinator = createRenderCoordinator({ compare: fakeCompare([]), debounceMs: 0 });
  t.after(() => coordinator.dispose());
  const request = input("single source", domain, {
    themeDocumentJson: '{"schema_version":2,"extends":"paper-cut"}', themeAppearance: "follow",
  });
  coordinator.setInput({ ...request, hostAppearance: "light" });
  await waitFor(() => rendered === 1 && coordinator.store.getState().status === "success");
  coordinator.setInput({ ...request, hostAppearance: "dark" });
  await new Promise((resolve) => setTimeout(resolve, 10));
  assert.equal(rendered, 1);
});

test("a host switch cancels an in-flight old appearance and rejects its late publication", async (t) => {
  const first = deferred<MermaidRealmRenderResult>();
  const second = deferred<MermaidRealmRenderResult>();
  const compare = fakeCompare([first.promise, second.promise]);
  const domain = { ...facade(), themeCatalog: themeCatalogFixture };
  const coordinator = createRenderCoordinator({ compare, debounceMs: 0 });
  t.after(() => coordinator.dispose());
  coordinator.setFeatures({ asciiEnabled: false, compareEnabled: true, diagnosticsEnabled: false });
  const request = input("unchanged source", domain, { themePresetId: "studio", themeAppearance: "follow" });
  coordinator.setInput({ ...request, hostAppearance: "light" });
  await waitFor(() => compare.calls.length === 1);
  coordinator.setInput({ ...request, hostAppearance: "dark" });
  first.resolve(mermaidSuccess("stale-light"));
  await waitFor(() => compare.calls.length === 2);
  second.resolve(mermaidSuccess("current-dark"));
  await waitFor(() => coordinator.store.getState().status === "success");
  const state = coordinator.store.getState();
  assert.equal(state.status, "success");
  if (state.status !== "success") return;
  assert.equal(state.snapshot.operation.resolvedThemeAppearance, "dark");
  assert.match(state.mermaid!.artifact.svg, /current-dark/);
  assert.equal(compare.calls[0].theme, "auto");
  assert.equal(compare.calls[1].theme, "auto");
});

test("latest request publishes Merman and Mermaid as one coherent batch", async () => {
  const first = deferred<MermaidRealmRenderResult>();
  const second = deferred<MermaidRealmRenderResult>();
  const compare = fakeCompare([first.promise, second.promise]);
  const coordinator = createRenderCoordinator({
    compare,
    debounceMs: 0,
  });
  coordinator.setFeatures({
    asciiEnabled: false,
    compareEnabled: true,
    diagnosticsEnabled: false,
  });

  coordinator.setInput(input("first"));
  await waitFor(() => compare.calls.length === 1);
  coordinator.setInput(input("second"));
  assert.match(coordinator.store.getState().status, /pending|updating/);

  first.resolve(mermaidSuccess("first"));
  await waitFor(() => compare.calls.length === 2);
  second.resolve(mermaidSuccess("second"));
  await waitFor(() => coordinator.store.getState().status === "success");

  const state = coordinator.store.getState();
  assert.equal(state.status, "success");
  if (state.status !== "success") return;
  assert.match(state.merman.artifact.svg, /second/);
  assert.ok(state.mermaid);
  assert.equal(state.mermaid.artifact.kind, "navigable-inline-svg");
  if (state.mermaid.artifact.kind === "navigable-inline-svg") {
    assert.match(state.mermaid.artifact.svg, /second/);
  }
  assert.equal(state.snapshot.operation.source, "second");
  assert.equal(state.merman.metadata?.execution_label, "second");
});

test("partial batches use the successful Mermaid palette rather than the selected input theme", async (t) => {
  for (const [materializedTheme, tone] of [["dark", "dark"], ["neo-dark", "dark"], ["default", "light"], [null, "light"]] as const) {
    const compare = fakeCompare([Promise.resolve(mermaidSuccess("partial", materializedTheme))]);
    const coordinator = createRenderCoordinator({ compare, debounceMs: 0 });
    t.after(() => coordinator.dispose());
    coordinator.setFeatures({ asciiEnabled: false, compareEnabled: true, diagnosticsEnabled: false });
    coordinator.setInput(input("flowchart LR\nA --> B", rawFailureFacade("unknown theme preset `future-preset`"), {
      diagramTheme: "dark", themePresetId: "future-preset", mermaidConfig: "{}",
    }));
    await waitFor(() => coordinator.store.getState().status === "partial");
    const state = coordinator.store.getState();
    assert.equal(state.status, "partial");
    if (state.status !== "partial") continue;
    assert.equal(state.merman.status, "failure");
    assert.equal(state.mermaid.status, "success");
    assert.equal(selectVisibleCanvasTone(state), tone);
    assert.equal(Object.isFrozen(state.mermaid), true);

    coordinator.markPresented(state.snapshot.publicationId, "mermaid", 42);
    assert.equal(selectVisibleCanvasTone(coordinator.store.getState()), tone);
    coordinator.setFeatures({ asciiEnabled: true, compareEnabled: true, diagnosticsEnabled: false });
    assert.equal(compare.calls.length, 1);
    assert.equal(selectVisibleCanvasTone(coordinator.store.getState()), tone);
  }
});

test("successful Merman outcome remains authoritative when Mermaid reports a different palette", async (t) => {
  const compare = fakeCompare([Promise.resolve(mermaidSuccess("different-palette", "dark"))]);
  const coordinator = createRenderCoordinator({ compare, debounceMs: 0 });
  t.after(() => coordinator.dispose());
  coordinator.setFeatures({ asciiEnabled: false, compareEnabled: true, diagnosticsEnabled: false });
  const baseFacade = facade();
  const metadata = renderMetadata("different-palette", { mode: "merman_native", appearance: "light", notices: [] });
  coordinator.setInput(input("different-palette", {
    ...baseFacade,
    render(operation) {
      const result = baseFacade.render(operation);
      assert.equal(result.status, "success");
      return { ...result, metadata };
    },
  }));
  await waitFor(() => coordinator.store.getState().status === "success");
  assert.equal(selectVisibleCanvasTone(coordinator.store.getState()), "light");
});

test("the preview backs a family site palette until source appearance takes precedence", async (t) => {
  const base = facade();
  const coordinator = createRenderCoordinator({ compare: fakeCompare([]), debounceMs: 0 });
  t.after(() => coordinator.dispose());
  for (const [label, authoredTheme, expected] of [
    ["site", null, "dark"],
    ["source", "forest", "light"],
    ["inherit", "null", "light"],
  ] as const) {
    coordinator.setInput(input(label, {
      ...base,
      detectDiagram(operation) {
        return {
          ...base.detectDiagram(operation),
          scopedSiteTheme: "dark",
          appearance: {
            state: "known",
            theme: authoredTheme === null ? null : {
              value: authoredTheme,
              origin: { kind: "directive", directive_index: 0 },
              construct_span: { start: 0, end: 1 },
            },
            font: null,
            look: null,
          },
        };
      },
    }, { mermaidConfig: '{"theme":"default","flowchart":{"theme":"dark"}}' }));
    await waitFor(() => coordinator.store.getState().status === "success");
    assert.equal(selectVisibleCanvasTone(coordinator.store.getState()), expected, label);
  }
});

for (const [selected, materialized, selectedAppearance, actualAppearance] of [
  ["dark", "default", "dark", "light"],
  ["default", "dark", "light", "dark"],
] as const) {
  test(`native ${selected} selection retains its identity while materialized ${materialized} owns the visible backing`, async (t) => {
    const compare = fakeCompare([Promise.resolve(mermaidSuccess("source-override", materialized))]);
    const base = facade();
    const domain: MermanDomainFacade = {
      ...base, themeCatalog: themeCatalogFixture,
      render(operation) {
        const result = base.render(operation);
        return result.status === "success" ? {
          ...result, metadata: renderMetadata("source-override"),
        } : result;
      },
    };
    const coordinator = createRenderCoordinator({ compare, debounceMs: 0 });
    t.after(() => coordinator.dispose());
    coordinator.setFeatures({ asciiEnabled: false, compareEnabled: true, diagnosticsEnabled: false });
    coordinator.setInput(input("flowchart LR\nA[Source override] --> B", domain, {
      diagramTheme: selected, mermaidConfig: JSON.stringify({ theme: materialized }),
    }));
    await waitFor(() => coordinator.store.getState().status === "success");
    const state = coordinator.store.getState();
    assert.equal(state.status, "success");
    if (state.status !== "success") return;
    assert.equal(state.snapshot.operation.theme, selected);
    assert.equal(state.snapshot.operation.resolvedThemeAppearance, selectedAppearance);
    assert.equal(selectVisibleCanvasTone(state), actualAppearance);
  });
}

test("an authored paired canvas keeps its appearance when the native source palette differs", async (t) => {
  const compare = fakeCompare([Promise.resolve(mermaidSuccess("source-default", "default"))]);
  const base = facade();
  const domain: MermanDomainFacade = {
    ...base, themeCatalog: themeCatalogFixture,
    render(operation) {
      const result = base.render(operation);
      return result.status === "success" ? {
        ...result, metadata: renderMetadata("paired-canvas", { mode: "merman_native", appearance: "dark", notices: [] }),
      } : result;
    },
  };
  const coordinator = createRenderCoordinator({ compare, debounceMs: 0 });
  t.after(() => coordinator.dispose());
  coordinator.setFeatures({ asciiEnabled: false, compareEnabled: true, diagnosticsEnabled: false });
  coordinator.setInput(input("flowchart LR\nA[Authored canvas] --> B", domain, {
    themeDocumentJson: '{"schema_version":2,"extends":"studio"}',
    themeAppearance: "dark", mermaidConfig: '{"theme":"default"}',
  }));
  await waitFor(() => coordinator.store.getState().status === "success");
  const state = coordinator.store.getState();
  assert.equal(state.status, "success");
  if (state.status !== "success") return;
  assert.equal(state.snapshot.operation.resolvedThemeAppearance, "dark");
  assert.equal(selectVisibleCanvasTone(state), "dark");
});

test("rapid switches retain the visible partial palette and discard stale Mermaid theme evidence", async (t) => {
  t.mock.timers.enable({ apis: ["Date", "setTimeout"] });
  const stale = deferred<MermaidRealmRenderResult>();
  const latest = deferred<MermaidRealmRenderResult>();
  const compare = fakeCompare([Promise.resolve(mermaidSuccess("visible", "dark")), stale.promise, latest.promise]);
  const coordinator = createRenderCoordinator({ compare, now: Date.now });
  t.after(() => coordinator.dispose());
  coordinator.setFeatures({ asciiEnabled: false, compareEnabled: true, diagnosticsEnabled: false });
  const failed = rawFailureFacade("unknown theme preset `future-preset`");
  coordinator.setInput(input("visible", failed));
  await advanceClock(t, 300);
  assert.equal(coordinator.store.getState().status, "partial");
  assert.equal(selectVisibleCanvasTone(coordinator.store.getState()), "dark");

  coordinator.setInput(input("superseded", failed));
  await advanceClock(t, 300);
  coordinator.setInput(input("latest", failed));
  stale.resolve(mermaidSuccess("superseded", "default"));
  await advanceClock(t, 299);
  assert.equal(coordinator.store.getState().status, "updating");
  assert.equal(selectVisibleCanvasTone(coordinator.store.getState()), "dark");
  await advanceClock(t, 1);
  assert.equal(compare.calls.length, 3);
  latest.resolve(mermaidSuccess("latest", "forest"));
  await advanceClock(t, 0);
  const state = coordinator.store.getState();
  assert.equal(state.status, "partial");
  if (state.status !== "partial") return;
  assert.equal(state.snapshot.operation.source, "latest");
  assert.equal(selectVisibleCanvasTone(state), "light");

  coordinator.setInput(input("failed", failed));
  await advanceClock(t, 300);
  assert.equal(coordinator.store.getState().status, "failed");
  assert.equal(selectVisibleCanvasTone(coordinator.store.getState()), "light");
});

test("publishes a frozen metadata snapshot with the exact admitted SVG", async () => {
  const notice = { kind: "low_contrast" as const, foreground: "text.primary", background: "canvas", ratio: 2, minimum: 4.5 };
  const metadata = renderMetadata("current", { mode: "merman_native", appearance: "light", notices: [notice] });
  const artifact = projectNavigableInlineSvg(
    '<svg xmlns="http://www.w3.org/2000/svg"><text>current</text></svg>',
  );
  let renderCalls = 0;
  const coordinator = createRenderCoordinator({
    compare: fakeCompare([]),
    debounceMs: 0,
  });
  coordinator.setInput(input("current", {
    ...facade(),
    render() {
      renderCalls += 1;
      return { artifact, metadata, error: null, telemetry: parityTelemetry, status: "success" };
    },
  }));
  await waitFor(() => coordinator.store.getState().status === "success");

  const state = coordinator.store.getState();
  assert.equal(state.status, "success");
  if (state.status !== "success") return;
  assert.equal(renderCalls, 1);
  assert.equal(state.merman.artifact, artifact);
  assert.deepEqual(state.merman.metadata, metadata);
  assert.notEqual(state.merman.metadata, metadata);
  assert.equal(Object.isFrozen(state.merman.metadata), true);
  const outcome = state.merman.metadata?.theme_outcome;
  assert.equal(Object.isFrozen(outcome), true);
  assert.equal(Object.isFrozen(outcome?.notices), true);
  assert.equal(Object.isFrozen(outcome?.notices[0]), true);
  assert.equal(selectVisibleMermanRenderMetadata(state), state.merman.metadata);

  metadata.execution_label = "mutated";
  notice.ratio = 1;
  assert.equal(state.merman.metadata?.execution_label, "current");
  assert.deepEqual(outcome?.notices[0], { ...notice, ratio: 2 });

  coordinator.markPresented(state.snapshot.publicationId, "merman", 42);
  const presented = coordinator.store.getState();
  assert.equal(selectVisibleMermanRenderMetadata(presented), state.merman.metadata);
  coordinator.dispose();
});

test("publishes SVG telemetry together and discards superseded producer results", async (t) => {
  t.mock.timers.enable({ apis: ["Date", "setTimeout"] });
  const stale = deferred<MermaidRealmRenderResult>();
  const compare = {
    ...fakeCompare([
      Promise.resolve(mermaidSuccess("initial")),
      stale.promise,
      Promise.resolve(mermaidSuccess("latest")),
    ]),
    reset() {}, // Let the superseded batch finish so publication must reject it.
  };
  const base = facade();
  const renderCalls: string[] = [];
  const domain: MermanDomainFacade = {
    ...base,
    render(operation) {
      const result = base.render(operation);
      if (result.status !== "success") return result;
      const { source, svgProfile } = operation;
      renderCalls.push(`${svgProfile} ${source}`);
      const effectiveSvgProfile = source === "initial" && svgProfile === "auto" ? "compact" : "parity";
      const renderMs = svgProfile === "parity" ? 14.1 : effectiveSvgProfile === "compact" ? 12.3 : 19.2;
      const svgBytes = utf8ByteLength(result.artifact.svg);
      return {
        ...result,
        metadata: { ...renderMetadata(source), svg_profile: effectiveSvgProfile, byte_length: svgBytes },
        telemetry: { ...result.telemetry, requestedSvgProfile: svgProfile, effectiveSvgProfile, svgBytes, renderMs },
      };
    },
  };
  const coordinator = createRenderCoordinator({ compare, now: Date.now });
  t.after(() => coordinator.dispose());
  coordinator.setFeatures({ asciiEnabled: false, compareEnabled: true, diagnosticsEnabled: false });
  const telemetry = () => selectVisibleMermanRenderTelemetry(coordinator.store.getState());
  coordinator.setInput(input("initial", domain));
  assert.equal(telemetry(), null);
  await advanceClock(t, 300);
  const initial = coordinator.store.getState();
  assert.equal(initial.status, "success");
  const initialTelemetry = selectVisibleMermanRenderTelemetry(initial);
  assert.deepEqual(initialTelemetry, {
    ...DEFAULT_RENDER_PREFERENCES,
    requestedSvgProfile: "parity", effectiveSvgProfile: "parity",
    svgBytes: Buffer.byteLength('<svg xmlns="http://www.w3.org/2000/svg"><text>initial</text></svg>'), renderMs: 14.1,
  });
  assert.equal(Object.isFrozen(initialTelemetry), true);

  const auto = input("initial", domain, { svgProfile: "auto" });
  assert.equal(currentWorkspaceRender(initial, auto.workspace), null);
  coordinator.setInput(auto);
  assert.equal(coordinator.store.getState().status, "updating");
  assert.equal(telemetry(), initialTelemetry);
  await advanceClock(t, 300);
  assert.deepEqual(renderCalls, ["parity initial", "auto initial"]);
  assert.equal(telemetry(), initialTelemetry);

  coordinator.setInput(input("latest 雪", domain, { svgProfile: "auto" }));
  stale.resolve(mermaidSuccess("superseded"));
  await advanceClock(t, 299);
  assert.equal(coordinator.store.getState().status, "updating");
  assert.equal(telemetry(), initialTelemetry);
  await advanceClock(t, 1);

  const latest = coordinator.store.getState();
  assert.equal(latest.status, "success");
  assert.match(latest.merman.artifact.svg, /latest 雪/u);
  assert.deepEqual(telemetry(), {
    ...DEFAULT_RENDER_PREFERENCES,
    requestedSvgProfile: "auto", effectiveSvgProfile: "parity",
    svgBytes: Buffer.byteLength(latest.merman.artifact.svg), renderMs: 19.2,
  });
  coordinator.markPresented(latest.snapshot.publicationId, "merman", 42);
  assert.equal(telemetry(), selectVisibleMermanRenderTelemetry(latest));
});

test("request identity includes the theme selection and SVG pipeline", async (t) => {
  const renderedOperations: FrozenRenderOperation[] = [];
  const domainFacade: MermanDomainFacade = {
    ...facade(),
    render(operation) {
      renderedOperations.push(operation as FrozenRenderOperation);
      return facade().render(operation);
    },
  };
  const workspaceCases: Array<Partial<WorkspaceSnapshot>> = [
    {
      diagramFont: "trebuchet",
      themePresetId: null,
      svgPipeline: "parity",
      textMeasurementMode: "browser",
    },
    {
      diagramFont: "trebuchet",
      themePresetId: "future-theme",
      svgPipeline: "parity",
      textMeasurementMode: "browser",
    },
    {
      diagramFont: "trebuchet",
      themePresetId: "future-theme",
      svgPipeline: "readable",
      textMeasurementMode: "browser",
    },
    {
      themeDocumentJson: '{"schema_version":2,"extends":"studio"}',
    },
    {
      themeDocumentJson: '{"schema_version":2,"extends":"studio","seed":{"canvas":"#FFFFFF"}}',
    },
  ];
  const coordinator = createRenderCoordinator({
    compare: fakeCompare([]),
    debounceMs: 0,
  });
  t.after(() => coordinator.dispose());

  for (const workspace of workspaceCases) {
    const previousRenderCount = renderedOperations.length;
    coordinator.setInput(input("identity", domainFacade, workspace));
    await waitFor(() => coordinator.store.getState().status === "success");
    const state = coordinator.store.getState();
    assert.equal(state.status, "success");
    if (state.status !== "success") continue;
    assert.equal(Object.isFrozen(state.snapshot.operation), true);
    assert.equal(
      Object.isFrozen(state.snapshot.operation.bindingOptions),
      true,
    );

    assert.equal(renderedOperations.length, previousRenderCount + 1);
    assert.equal(renderedOperations.at(-1), state.snapshot.operation);
    coordinator.setInput(input("identity", domainFacade, workspace));
    assert.equal(coordinator.store.getState(), state);
  }

  assert.equal(renderedOperations.length, workspaceCases.length);
});

test("deduplicates only when both the operation and facade authority are unchanged", async () => {
  let firstRenderCalls = 0;
  const firstFacade: MermanDomainFacade = {
    ...facade("same-version"),
    render(input) {
      firstRenderCalls += 1;
      return facade("same-version").render(input);
    },
  };
  const coordinator = createRenderCoordinator({
    compare: fakeCompare([]),
    debounceMs: 0,
  });

  coordinator.setInput(input("stable", firstFacade));
  await waitFor(() => firstRenderCalls === 1);
  coordinator.setInput(input("stable", firstFacade));
  await Promise.resolve();
  assert.equal(firstRenderCalls, 1);

  let replacementRenderCalls = 0;
  const replacementFacade: MermanDomainFacade = {
    ...facade("same-version"),
    render(input) {
      replacementRenderCalls += 1;
      return facade("same-version").render(input);
    },
  };
  coordinator.setInput(input("stable", replacementFacade));
  await waitFor(() => replacementRenderCalls === 1);
  assert.equal(firstRenderCalls, 1);
});

test("freezes only the latest input after the complete debounce window", async (t) => {
  const { coordinator, domainFacade, renderedSources, frozenSources } = timedCoordinator(t);
  const startedAt = Date.now();
  const offset = t.mock.method(Date.prototype, "getTimezoneOffset", () => -345);
  coordinator.setInput(input("first", domainFacade));
  await advanceClock(t, 299);
  assert.deepEqual(frozenSources, []);
  coordinator.setInput(input("latest", domainFacade));
  await advanceClock(t, 200);
  coordinator.setInput(input("latest", domainFacade));
  await advanceClock(t, 99);
  assert.deepEqual(frozenSources, []);
  await advanceClock(t, 1);
  assert.deepEqual(frozenSources, ["latest"]);
  assert.deepEqual(renderedSources, ["latest"]);
  const completed = coordinator.store.getState();
  assert.equal(completed.status, "success");
  if (completed.status !== "success") return;
  assert.equal(completed.snapshot.operation.bindingOptions.fixed_unix_millis, startedAt + 599);
  assert.equal(completed.snapshot.operation.bindingOptions.fixed_local_offset_minutes, 345);
  assert.equal(offset.mock.callCount(), 1);

  await advanceClock(t, 86_400_000);
  coordinator.setInput(input("latest", domainFacade));
  await advanceClock(t, 300);
  assert.equal(coordinator.store.getState(), completed);
  assert.deepEqual(frozenSources, ["latest"]);
  assert.equal(offset.mock.callCount(), 1);

  coordinator.refresh();
  const refreshedAt = Date.now();
  await advanceClock(t, 0);
  const refreshed = coordinator.store.getState();
  assert.equal(refreshed.status, "success");
  if (refreshed.status !== "success") return;
  assert.equal(refreshed.snapshot.operation.bindingOptions.fixed_unix_millis, refreshedAt);
  assert.equal(offset.mock.callCount(), 2);
});

for (const change of ["refresh", "features", "resume", "reenable"] as const) {
  test(`immediate ${change} request retains its deadline while Compare settles`, async (t) => {
    const pending = deferred<MermaidRealmRenderResult>();
    let compareCalls = 0;
    const compare: MermaidRealmController = {
      dispose() {},
      reset() {},
      render() {
        compareCalls += 1;
        return compareCalls === 1
          ? pending.promise
          : Promise.resolve(mermaidSuccess("latest"));
      },
    };
    const { coordinator, domainFacade, renderedSources } = timedCoordinator(t, compare);
    coordinator.setFeatures({
      asciiEnabled: false,
      compareEnabled: true,
      diagnosticsEnabled: false,
    });
    coordinator.setInput(input("initial", domainFacade));
    await advanceClock(t, 300);
    assert.deepEqual(renderedSources, ["initial"]);
    if (change === "refresh") {
      coordinator.refresh();
    } else if (change === "resume") {
      coordinator.suspend();
      coordinator.resume();
    } else if (change === "reenable") {
      coordinator.setEnabled(false);
      coordinator.setEnabled(true);
    } else {
      coordinator.setFeatures({
        asciiEnabled: true,
        compareEnabled: true,
        diagnosticsEnabled: false,
      });
    }
    await advanceClock(t, 0);
    assert.equal(compareCalls, 1);
    assert.deepEqual(renderedSources, ["initial"]);

    pending.resolve(mermaidSuccess("stale"));
    await advanceClock(t, 0);
    assert.equal(compareCalls, 1);
    assert.equal(coordinator.store.getState().status, "pending");
    await advanceClock(t, 0);
    assert.equal(compareCalls, 2);
    assert.equal(renderedSources.length, 2);
    assert.equal(coordinator.store.getState().status, "success");
  });
}

test("a later edit replaces an immediate request queued behind Compare", async (t) => {
  const pending = deferred<MermaidRealmRenderResult>();
  const compare: MermaidRealmController = {
    dispose() {},
    reset() {},
    render: () => pending.promise,
  };
  const { coordinator, domainFacade, renderedSources } = timedCoordinator(t, compare);
  coordinator.setFeatures({
    asciiEnabled: false,
    compareEnabled: true,
    diagnosticsEnabled: false,
  });
  coordinator.setInput(input("initial", domainFacade));
  await advanceClock(t, 300);
  coordinator.refresh();
  await advanceClock(t, 100);
  coordinator.setInput(input("edited", domainFacade));
  pending.resolve(mermaidSuccess("initial"));
  await advanceClock(t, 299);
  assert.deepEqual(renderedSources, ["initial"]);
  await advanceClock(t, 1);
  assert.deepEqual(renderedSources, ["initial", "edited"]);
});

for (const gate of ["disabled", "suspended", "disposed"] as const) {
  test(`immediate requests still honor the ${gate} lifecycle gate`, async (t) => {
    const { coordinator, domainFacade, renderedSources } = timedCoordinator(t);
    coordinator.setInput(input("initial", domainFacade));
    coordinator.refresh();
    if (gate === "disabled") coordinator.setEnabled(false);
    if (gate === "suspended") coordinator.suspend();
    if (gate === "disposed") coordinator.dispose();
    await advanceClock(t, 300);
    assert.deepEqual(renderedSources, []);

    if (gate === "disabled") coordinator.setEnabled(true);
    if (gate === "suspended") coordinator.resume();
    assert.deepEqual(renderedSources, []);
    await advanceClock(t, 0);
    assert.deepEqual(renderedSources, gate === "disposed" ? [] : ["initial"]);
  });
}

test("nested pauses release only the latest edit without waiting for its debounce", async (t) => {
  const { coordinator, domainFacade, renderedSources } = timedCoordinator(t);
  const firstRelease = await coordinator.pause();
  const lastRelease = await coordinator.pause();
  coordinator.setInput(input("initial", domainFacade));
  coordinator.refresh();
  coordinator.setInput(input("edited", domainFacade));
  firstRelease();
  await advanceClock(t, 0);
  assert.deepEqual(renderedSources, []);
  lastRelease();
  await advanceClock(t, 0);
  assert.deepEqual(renderedSources, ["edited"]);
  lastRelease();
  await advanceClock(t, 300);
  assert.deepEqual(renderedSources, ["edited"]);
});

test("retains only the latest input while rendering is disabled", async () => {
  const renderedSources: string[] = [];
  const domainFacade: MermanDomainFacade = {
    ...facade(),
    render(operation) {
      renderedSources.push(operation.source);
      return facade().render(operation);
    },
  };
  const coordinator = createRenderCoordinator({
    compare: fakeCompare([]),
    debounceMs: 0,
  });

  coordinator.setEnabled(false);
  coordinator.setInput(input("hidden-first", domainFacade));
  coordinator.setInput(input("hidden-latest", domainFacade));
  await new Promise((resolve) => setTimeout(resolve, 5));
  assert.deepEqual(renderedSources, []);
  assert.equal(coordinator.store.getState().status, "empty");

  coordinator.setEnabled(true);
  await waitFor(() => renderedSources.length === 1);
  assert.deepEqual(renderedSources, ["hidden-latest"]);
  const completed = coordinator.store.getState();
  assert.equal(completed.status, "success");
  if (completed.status !== "success") return;
  assert.equal(completed.snapshot.operation.source, "hidden-latest");

  coordinator.setEnabled(false);
  coordinator.setEnabled(true);
  await new Promise((resolve) => setTimeout(resolve, 5));
  assert.deepEqual(renderedSources, ["hidden-latest"]);

  coordinator.setEnabled(false);
  coordinator.setInput(input("hidden-again", domainFacade));
  await new Promise((resolve) => setTimeout(resolve, 5));
  assert.deepEqual(renderedSources, ["hidden-latest"]);
});

test("hidden input changes stale the visible publication without reading it", async () => {
  const coordinator = createRenderCoordinator({
    compare: fakeCompare([]),
    debounceMs: 0,
  });
  coordinator.setInput(input("visible"));
  await waitFor(() => coordinator.store.getState().status === "success");
  const visible = coordinator.store.getState();
  assert.equal(visible.status, "success");
  if (visible.status !== "success") return;

  coordinator.setEnabled(false);
  let sourceReads = 0;
  const hiddenWorkspace = {
    ...DEFAULT_WORKSPACE_SNAPSHOT,
    get code() {
      sourceReads += 1;
      return "hidden-latest";
    },
  };
  coordinator.setInput({
    documentRevision: 0,
    facade: facade(),
    renderViewport: captureRenderViewport(),
    workspace: hiddenWorkspace,
  });

  const stale = coordinator.store.getState();
  assert.equal(stale.status, "updating");
  if (stale.status !== "updating") return;
  assert.equal(stale.previous, visible);
  assert.notEqual(stale.snapshot.publicationId, visible.snapshot.publicationId);
  assert.equal(sourceReads, 0);

  const newestWorkspace = {
    ...DEFAULT_WORKSPACE_SNAPSHOT,
    get code() {
      sourceReads += 1;
      return "hidden-newest";
    },
  };
  coordinator.setInput({
    documentRevision: 0,
    facade: facade(),
    renderViewport: captureRenderViewport(),
    workspace: newestWorkspace,
  });
  assert.equal(coordinator.store.getState(), stale);
  assert.equal(sourceReads, 0);

  coordinator.setEnabled(true);
  await waitFor(() => coordinator.store.getState().status === "success");
  const latest = coordinator.store.getState();
  assert.equal(latest.status, "success");
  if (latest.status !== "success") return;
  assert.equal(latest.snapshot.operation.source, "hidden-newest");
});

test("does not inspect hidden workspace source until rendering resumes", async () => {
  let sourceReads = 0;
  const workspace = {
    ...DEFAULT_WORKSPACE_SNAPSHOT,
    get code() {
      sourceReads += 1;
      return "hidden-source";
    },
  };
  const coordinator = createRenderCoordinator({
    compare: fakeCompare([]),
    debounceMs: 0,
  });

  coordinator.setEnabled(false);
  coordinator.setInput({
    documentRevision: 0,
    facade: facade(),
    renderViewport: captureRenderViewport(),
    workspace,
  });
  assert.equal(sourceReads, 0);

  coordinator.setEnabled(true);
  await waitFor(() => coordinator.store.getState().status === "success");
  assert.ok(sourceReads > 0);
});

test("passes one frozen base-theme preview to every projection while preserving an unknown preset", async (t) => {
  const unixMillis = Date.parse("2026-11-14T05:23:45.678Z");
  t.mock.timers.enable({ apis: ["Date"], now: unixMillis });
  t.mock.method(Date.prototype, "getTimezoneOffset", () => -345);
  const operations: FrozenRenderOperation[] = [];
  const capture = (input: ConfiguredMermanOperationInput) => {
    operations.push(input as FrozenRenderOperation);
    t.mock.timers.tick(1_000);
    return input as FrozenRenderOperation;
  };
  const domainFacade: MermanDomainFacade = {
    ...facade(),
    detectDiagram(input) {
      capture(input);
      return facade().detectDiagram(input);
    },
    render(input) {
      const operation = capture(input);
      return {
        artifact: projectNavigableInlineSvg(
          `<svg xmlns="http://www.w3.org/2000/svg"><text>${operation.source}</text></svg>`,
        ),
        error: null,
        metadata: null,
        telemetry: parityTelemetry,
        status: "success",
      };
    },
    renderAscii(input) {
      capture(input);
      return { ascii: "ascii", error: null, status: "success" };
    },
    parseJson(input) {
      capture(input);
      return "{}";
    },
    layoutJson(input) {
      capture(input);
      return "{}";
    },
  };
  const coordinator = createRenderCoordinator({
    compare: fakeCompare([]),
    debounceMs: 0,
  });
  coordinator.setFeatures({
    asciiEnabled: true,
    compareEnabled: false,
    diagnosticsEnabled: true,
  });
  coordinator.setInput(
    input("one-operation", domainFacade, {
      themePresetId: "future-theme",
    }),
  );
  await waitFor(() => coordinator.store.getState().status === "success");

  const state = coordinator.store.getState();
  assert.equal(state.status, "success");
  if (state.status !== "success") return;
  assert.equal(operations.length, 5);
  assert.ok(
    operations.every((operation) => operation === state.snapshot.operation),
  );
  assert.equal(state.snapshot.operation.themePresetId, "future-theme");
  assert.equal(state.snapshot.operation.unavailableThemePresetId, "future-theme");
  assert.equal(state.snapshot.operation.bindingOptions.theme, undefined);
  for (const operation of operations) {
    assert.equal(operation.bindingOptions.fixed_unix_millis, unixMillis);
    assert.equal(operation.bindingOptions.fixed_local_offset_minutes, 345);
  }
  assert.equal(Object.isFrozen(state), true);
  assert.equal(Object.isFrozen(state.detection), true);
  assert.equal(Object.isFrozen(state.diagnostics), true);
  assert.equal(Object.isFrozen(state.merman), true);
  assert.equal(Reflect.set(state, "publishedAt", 99), false);
});

test("unavailable preset previews render once with the base theme without hiding other failures", async (t) => {
  for (const failSource of [false, true]) {
    const rendered: ConfiguredMermanOperationInput[] = [];
    const base = facade();
    const domain: MermanDomainFacade = {
      ...base,
      render(operation) {
        rendered.push(operation);
        if (operation.bindingOptions.theme || failSource) {
          return {
            artifact: null, metadata: null, error: { summary: "Invalid source or theme", detail: null },
            renderTime: 0, stage: "render", status: "failure",
          };
        }
        return base.render(operation);
      },
    };
    const coordinator = createRenderCoordinator({ compare: fakeCompare([]), debounceMs: 0 });
    t.after(() => coordinator.dispose());
    coordinator.setInput(input("source", domain, { themePresetId: "future-preset" }));
    await waitFor(() => coordinator.store.getState().status === (failSource ? "failed" : "success"));
    assert.equal(rendered.length, 1);
    assert.equal(rendered[0].bindingOptions.theme, undefined);
  }
});

test("a failed preview catalog query retains the strict theme request and its error", async (t) => {
  const rendered: ConfiguredMermanOperationInput[] = [];
  const domain: MermanDomainFacade = {
    ...facade(),
    themeCatalog() { throw new Error("Catalog unavailable"); },
    render(operation) {
      rendered.push(operation);
      return {
        artifact: null, metadata: null, error: { summary: "Unknown preset", detail: null },
        renderTime: 0, stage: "render", status: "failure",
      };
    },
  };
  const coordinator = createRenderCoordinator({ compare: fakeCompare([]), debounceMs: 0 });
  t.after(() => coordinator.dispose());
  coordinator.setInput(input("source", domain, { themePresetId: "future-preset" }));
  await waitFor(() => coordinator.store.getState().status === "failed");
  assert.equal(rendered.length, 1);
  assert.equal(rendered[0].bindingOptions.theme, "future-preset");
  assert.equal((rendered[0] as FrozenRenderOperation).unavailableThemePresetId, null);
});

test("external pane geometry cannot change operation identity or enqueue another render", async () => {
  const renderOperations: FrozenRenderOperation[] = [];
  const domainFacade: MermanDomainFacade = {
    ...facade(),
    render(input) {
      const operation = input as FrozenRenderOperation;
      renderOperations.push(operation);
      return {
        artifact: projectNavigableInlineSvg(
          `<svg xmlns="http://www.w3.org/2000/svg"><text>${operation.source}</text></svg>`,
        ),
        error: null,
        metadata: null,
        telemetry: parityTelemetry,
        status: "success",
      };
    },
  };
  const coordinator = createRenderCoordinator({
    compare: fakeCompare([]),
    debounceMs: 0,
  });

  coordinator.setInput(
    input(
      "layout-environment",
      domainFacade,
      {},
      captureRenderViewport(),
    ),
  );
  await waitFor(() => renderOperations.length === 1);
  assert.deepEqual(renderOperations[0].layoutEnvironment, {
    containerWidth: 800,
    containerHeight: 600,
    screenAvailableWidth: 800,
  });
  assert.equal(Object.isFrozen(renderOperations[0].layoutEnvironment), true);

  coordinator.setInput(
    input(
      "layout-environment",
      domainFacade,
      {},
      captureRenderViewport(),
    ),
  );
  await Promise.resolve();
  assert.equal(renderOperations.length, 1);
});

test("themed previews do not request an unused SVG plan", async (t) => {
  let planReads = 0;
  const domainFacade = facade();
  Object.defineProperty(domainFacade, "svgPlan", {
    get() {
      planReads += 1;
      throw new Error("SVG plan must not be requested by previews.");
    },
  });
  const coordinator = createRenderCoordinator({
    compare: fakeCompare([]),
    debounceMs: 0,
  });
  t.after(() => coordinator.dispose());
  coordinator.setInput(
    input(
      "themed-preview",
      domainFacade,
      {
        themePresetId: "future-theme",
      },
    ),
  );
  await waitFor(() => coordinator.store.getState().status === "success");
  assert.equal(planReads, 0);
});

test("publishes the producer-owned Merman artifact without reprojecting it", async () => {
  const artifact = projectNavigableInlineSvg(
    '<svg xmlns="http://www.w3.org/2000/svg"><text>owned</text></svg>',
  );
  const coordinator = createRenderCoordinator({
    compare: fakeCompare([]),
    debounceMs: 0,
  });
  coordinator.setInput(
    input("owned", {
      ...facade(),
      render: () => ({
        artifact,
        error: null,
        metadata: null,
        telemetry: parityTelemetry,
        status: "success",
      }),
    }),
  );
  await waitFor(() => coordinator.store.getState().status === "success");

  const state = coordinator.store.getState();
  assert.equal(state.status, "success");
  if (state.status !== "success") return;
  assert.equal(state.merman.status, "success");
  if (state.merman.status !== "success") return;
  assert.equal(state.merman.artifact, artifact);
});

test("preserves producer SVG validation failures", async () => {
  const coordinator = createRenderCoordinator({
    compare: fakeCompare([]),
    debounceMs: 0,
  });
  coordinator.setInput(
    input("unsafe", {
      ...facade(),
      render: () => ({
        artifact: null,
        error: { summary: "Unsafe SVG.", detail: null },
        renderTime: 0,
        stage: "svg-validation",
        status: "failure",
      }),
    }),
  );
  await waitFor(() => coordinator.store.getState().status === "failed");

  const state = coordinator.store.getState();
  assert.equal(state.status, "failed");
  if (state.status !== "failed") return;
  assert.equal(state.merman.stage, "svg-validation");
  assert.equal(state.merman.message, "Unsafe SVG.");
});

test("renders ASCII only after the feature is activated", async () => {
  let asciiRenderCalls = 0;
  let svgRenderCalls = 0;
  const compare = fakeCompare([Promise.resolve(mermaidSuccess("svg-only"))]);
  const coordinator = createRenderCoordinator({
    compare,
    debounceMs: 0,
  });
  const domainFacade: MermanDomainFacade = {
    ...facade(),
    render(operation) {
      svgRenderCalls += 1;
      return facade().render(operation);
    },
    renderAscii(operation) {
      asciiRenderCalls += 1;
      return facade().renderAscii(operation);
    },
  };

  coordinator.setFeatures({
    asciiEnabled: false,
    compareEnabled: true,
    diagnosticsEnabled: true,
  });
  coordinator.setInput(
    input("svg-only", domainFacade, {
      themePresetId: "future-theme",
    }),
  );
  await waitFor(() => coordinator.store.getState().status === "success");
  const initial = coordinator.store.getState();
  assert.equal(initial.status, "success");
  if (initial.status !== "success") return;
  assert.equal(asciiRenderCalls, 0);
  assert.equal(svgRenderCalls, 1);

  coordinator.setFeatures({
    asciiEnabled: true,
    compareEnabled: true,
    diagnosticsEnabled: true,
  });
  await waitFor(() => asciiRenderCalls === 1);
  const state = coordinator.store.getState();
  assert.equal(state.status, "success");
  if (state.status !== "success") return;
  assert.deepEqual(state.ascii, {
    artifact: "svg-only",
    status: "success",
  });
  assert.equal(svgRenderCalls, 1);
  assert.notEqual(state.snapshot.publicationId, initial.snapshot.publicationId);
  assert.equal(state.merman, initial.merman);
  assert.equal(state.mermaid, initial.mermaid);
  assert.equal(state.diagnostics, initial.diagnostics);
  assert.equal(compare.calls.length, 1);

  coordinator.setFeatures({
    asciiEnabled: false,
    compareEnabled: true,
    diagnosticsEnabled: true,
  });
  assert.equal(coordinator.store.getState(), state);
  assert.equal(svgRenderCalls, 1);
});

test("publishes ASCII independently when SVG validation fails", async () => {
  const coordinator = createRenderCoordinator({
    compare: fakeCompare([]),
    debounceMs: 0,
  });
  coordinator.setFeatures({
    asciiEnabled: true,
    compareEnabled: false,
    diagnosticsEnabled: false,
  });
  coordinator.setInput(
    input("unsafe", {
      ...facade(),
      render: () => ({
        artifact: null,
        error: { summary: "Unsafe SVG.", detail: null },
        renderTime: 0,
        stage: "svg-validation",
        status: "failure",
      }),
      renderAscii: () => ({
        ascii: "ascii-unsafe",
        error: null,
        status: "success",
      }),
    }),
  );
  await waitFor(() => coordinator.store.getState().status === "failed");

  const state = coordinator.store.getState();
  assert.equal(state.status, "failed");
  if (state.status !== "failed") return;
  assert.deepEqual(state.ascii, {
    artifact: "ascii-unsafe",
    status: "success",
  });
});

test("publishes an explicit unsupported ASCII result without invoking the renderer", async () => {
  let asciiRenderCalls = 0;
  const coordinator = createRenderCoordinator({
    compare: fakeCompare([]),
    debounceMs: 0,
  });
  coordinator.setFeatures({
    asciiEnabled: true,
    compareEnabled: false,
    diagnosticsEnabled: false,
  });
  coordinator.setInput(
    input("pie", {
      ...facade(),
      detectDiagram: () => ({
        status: "available",
        validity: "valid",
        diagramType: "pie",
        syntaxId: "pie",
        effectiveLayoutId: "builtin",
      }),
      renderAscii: (operation) => {
        asciiRenderCalls += 1;
        return facade().renderAscii(operation);
      },
    }),
  );
  await waitFor(() => coordinator.store.getState().status === "success");

  const state = coordinator.store.getState();
  assert.equal(state.status, "success");
  if (state.status !== "success") return;
  assert.equal(asciiRenderCalls, 0);
  assert.deepEqual(state.ascii, {
    diagramType: "pie",
    status: "unsupported",
  });
});

test("contains ASCII capability failures without failing the SVG publication", async () => {
  const coordinator = createRenderCoordinator({
    compare: fakeCompare([]),
    debounceMs: 0,
  });
  coordinator.setFeatures({
    asciiEnabled: true,
    compareEnabled: false,
    diagnosticsEnabled: false,
  });
  coordinator.setInput(
    input("flowchart", {
      ...facade(),
      getAsciiSupportedDiagrams: () => {
        throw new Error("ASCII capability lookup failed.");
      },
    }),
  );
  await waitFor(() => coordinator.store.getState().status === "success");

  const state = coordinator.store.getState();
  assert.equal(state.status, "success");
  if (state.status !== "success") return;
  assert.equal(state.merman.status, "success");
  assert.ok(state.ascii);
  assert.equal(state.ascii.status, "failure");
  if (state.ascii.status !== "failure") return;
  assert.equal(state.ascii.error.summary, "ASCII capability lookup failed.");
});

test("keeps the visible diagram type while a replacement render is updating", async () => {
  const compare = fakeCompare([Promise.resolve(mermaidSuccess("visible"))]);
  const coordinator = createRenderCoordinator({
    compare,
    debounceMs: 0,
  });
  coordinator.setInput(input("visible"));
  await waitFor(() => coordinator.store.getState().status === "success");

  const previous = coordinator.store.getState();
  assert.equal(previous.status, "success");
  if (previous.status !== "success") return;
  const updating = Object.freeze({
    status: "updating" as const,
    previous,
    snapshot: Object.freeze({
      ...previous.snapshot,
      publicationId: (previous.snapshot.publicationId +
        1) as typeof previous.snapshot.publicationId,
    }),
  });

  assert.equal(selectCurrentDiagramType(updating), "flowchart");
  assert.equal(selectVisibleMermanRenderMetadata(updating), previous.merman.metadata);
});

test("rejects a facade artifact that was not created by the projector", async () => {
  const artifact = projectNavigableInlineSvg(
    '<svg xmlns="http://www.w3.org/2000/svg"><text>safe</text></svg>',
  );
  const forgedArtifact = {
    ...artifact,
    svg: '<svg xmlns="http://www.w3.org/2000/svg" onload="alert(1)" />',
  };
  const coordinator = createRenderCoordinator({
    compare: fakeCompare([]),
    debounceMs: 0,
  });
  coordinator.setInput(
    input("forged", {
      ...facade(),
      render: () => ({
        artifact: forgedArtifact,
        error: null,
        metadata: renderMetadata("forged"),
        telemetry: parityTelemetry,
        status: "success",
      }),
    }),
  );
  await waitFor(() => coordinator.store.getState().status === "failed");

  const state = coordinator.store.getState();
  assert.equal(state.status, "failed");
  if (state.status !== "failed") return;
  assert.equal(state.merman.stage, "svg-validation");
  assert.equal(selectVisibleMermanRenderMetadata(state), null);
});

test("updating disables old pair and partial replaces the failed pane", async () => {
  const first = deferred<MermaidRealmRenderResult>();
  const second = deferred<MermaidRealmRenderResult>();
  const compare = fakeCompare([first.promise, second.promise]);
  const coordinator = createRenderCoordinator({
    compare,
    debounceMs: 0,
  });
  coordinator.setFeatures({
    asciiEnabled: false,
    compareEnabled: true,
    diagnosticsEnabled: false,
  });

  coordinator.setInput(input("stable"));
  await waitFor(() => compare.calls.length === 1);
  first.resolve(mermaidSuccess("stable"));
  await waitFor(() => coordinator.store.getState().status === "success");

  coordinator.setInput(input("partial"));
  await waitFor(() => compare.calls.length === 2);
  const updating = coordinator.store.getState();
  assert.equal(updating.status, "updating");
  if (updating.status === "updating") {
    const previousMermaid = updating.previous.mermaid;
    assert.equal(previousMermaid?.status, "success");
    assert.match(
      previousMermaid?.status === "success" &&
        previousMermaid.artifact.kind === "navigable-inline-svg"
        ? previousMermaid.artifact.svg
        : "",
      /stable/,
    );
  }

  second.resolve({
    status: "failure",
    stage: "render",
    message: "Mermaid parse failed",
    detail: '{"token":"INVALID"}',
  });
  await waitFor(() => coordinator.store.getState().status === "partial");
  const partial = coordinator.store.getState();
  assert.equal(partial.status, "partial");
  if (partial.status !== "partial") return;
  assert.equal(partial.merman.status, "success");
  assert.match(
    partial.merman.status === "success" ? partial.merman.artifact.svg : "",
    /partial/,
  );
  assert.equal(partial.mermaid.status, "failure");
  assert.equal(partial.mermaid.message, "Mermaid parse failed");
  assert.equal(partial.mermaid.detail, '{"token":"INVALID"}');
  assert.notEqual(partial.mermaid.message, partial.merman.status);
  assert.equal("svg" in partial.mermaid, false);
});

test("treats a Mermaid realm version mismatch as a protocol failure", async () => {
  const realmResult = deferred<MermaidRealmRenderResult>();
  const compare = fakeCompare([realmResult.promise]);
  const coordinator = createRenderCoordinator({
    compare,
    debounceMs: 0,
  });
  coordinator.setFeatures({
    asciiEnabled: false,
    compareEnabled: true,
    diagnosticsEnabled: false,
  });
  coordinator.setInput(input("version-mismatch"));
  await waitFor(() => compare.calls.length === 1);
  realmResult.resolve({
    ...mermaidSuccess("version-mismatch"),
    version: "0.0.0",
  });
  await waitFor(() => coordinator.store.getState().status === "partial");

  const state = coordinator.store.getState();
  assert.equal(state.status, "partial");
  if (state.status !== "partial" || state.mermaid.status !== "failure") return;
  assert.equal(state.mermaid.stage, "protocol");
  assert.match(state.mermaid.message, new RegExp(MERMAID_JS_VERSION));
  assert.match(state.mermaid.message, /0\.0\.0/);
});

test("marks each presented engine by rebuilding an immutable completed publication", async () => {
  const realmResult = deferred<MermaidRealmRenderResult>();
  const compare = fakeCompare([realmResult.promise]);
  const coordinator = createRenderCoordinator({
    compare,
    debounceMs: 0,
  });
  coordinator.setFeatures({
    asciiEnabled: false,
    compareEnabled: true,
    diagnosticsEnabled: false,
  });
  coordinator.setInput(input("presentation"));
  await waitFor(() => compare.calls.length === 1);
  realmResult.resolve(mermaidSuccess("presentation"));
  await waitFor(() => coordinator.store.getState().status === "success");

  const initial = coordinator.store.getState();
  assert.equal(initial.status, "success");
  if (initial.status !== "success" || !initial.mermaid) return;
  const publicationId = initial.snapshot.publicationId;

  coordinator.markPresented(publicationId, "merman", 10);
  const afterMerman = coordinator.store.getState();
  assert.notEqual(afterMerman, initial);
  assert.equal(initial.merman.presentedAt, null);
  assert.equal(afterMerman.status, "success");
  if (afterMerman.status !== "success" || !afterMerman.mermaid) return;
  assert.equal(afterMerman.merman.presentedAt, 10);
  assert.equal(afterMerman.ascii, initial.ascii);
  assert.equal(Object.isFrozen(afterMerman), true);
  assert.equal(Object.isFrozen(afterMerman.merman), true);

  coordinator.markPresented(publicationId, "mermaid", 20);
  const afterMermaid = coordinator.store.getState();
  assert.notEqual(afterMermaid, afterMerman);
  assert.equal(afterMerman.mermaid.presentedAt, null);
  assert.equal(afterMermaid.status, "success");
  if (afterMermaid.status !== "success" || !afterMermaid.mermaid) return;
  assert.equal(afterMermaid.mermaid.presentedAt, 20);
  assert.equal(afterMermaid.ascii, initial.ascii);
  assert.equal(Object.isFrozen(afterMermaid.mermaid), true);
});

test("a completed Mermaid failure replaces stale success without borrowing Merman error", async () => {
  const first = deferred<MermaidRealmRenderResult>();
  const second = deferred<MermaidRealmRenderResult>();
  const compare = fakeCompare([first.promise, second.promise]);
  const coordinator = createRenderCoordinator({
    compare,
    debounceMs: 0,
  });
  coordinator.setFeatures({
    asciiEnabled: false,
    compareEnabled: true,
    diagnosticsEnabled: false,
  });

  coordinator.setInput(input("stable"));
  await waitFor(() => compare.calls.length === 1);
  first.resolve(mermaidSuccess("stable"));
  await waitFor(() => coordinator.store.getState().status === "success");

  coordinator.setInput(input("invalid", bindingFailureFacade()));
  await waitFor(() => compare.calls.length === 2);
  assert.equal(coordinator.store.getState().status, "updating");
  second.resolve({
    status: "failure",
    stage: "render",
    message: "Parse error on line 1",
    detail: '{"engine":"mermaid","token":"INVALID"}',
  });
  await waitFor(() => coordinator.store.getState().status === "failed");

  const completed = coordinator.store.getState();
  assert.equal(completed.status, "failed");
  if (completed.status !== "failed" || !completed.mermaid) return;
  assert.equal(completed.snapshot.operation.source, "invalid");
  assert.equal(completed.merman.message, "Source is invalid.");
  assert.match(completed.merman.detail ?? "", /MERMAN_PARSE_ERROR/);
  assert.equal(completed.mermaid.message, "Parse error on line 1");
  assert.match(completed.mermaid.detail ?? "", /"engine":"mermaid"/);
  assert.doesNotMatch(completed.mermaid.detail ?? "", /MERMAN_PARSE_ERROR/);
});

test("pause waits for active work and resumes only the latest snapshot", async () => {
  const active = deferred<MermaidRealmRenderResult>();
  const resumed = deferred<MermaidRealmRenderResult>();
  const compare = fakeCompare([active.promise, resumed.promise]);
  const coordinator = createRenderCoordinator({
    compare,
    debounceMs: 0,
  });
  coordinator.setFeatures({
    asciiEnabled: false,
    compareEnabled: true,
    diagnosticsEnabled: false,
  });
  coordinator.setInput(input("active"));
  await waitFor(() => compare.calls.length === 1);

  const leasePromise = coordinator.pause();
  coordinator.setInput(input("ignored"));
  coordinator.setInput(input("latest"));
  active.resolve(mermaidSuccess("active"));
  const release = await leasePromise;
  assert.equal(compare.calls.length, 1);
  release();
  release();

  await waitFor(() => compare.calls.length === 2);
  assert.equal(compare.calls[1].source, "latest");
  resumed.resolve(mermaidSuccess("latest"));
  await waitFor(() => coordinator.store.getState().status === "success");
});

test("blank source and suspend reject every late completion", async () => {
  const active = deferred<MermaidRealmRenderResult>();
  const compare = fakeCompare([active.promise]);
  const coordinator = createRenderCoordinator({
    compare,
    debounceMs: 0,
  });
  coordinator.setFeatures({
    asciiEnabled: false,
    compareEnabled: true,
    diagnosticsEnabled: false,
  });
  coordinator.setInput(input("active"));
  await waitFor(() => compare.calls.length === 1);

  coordinator.suspend();
  coordinator.setInput(input(""));
  active.resolve(mermaidSuccess("late"));
  await Promise.resolve();
  await Promise.resolve();
  assert.equal(coordinator.store.getState().status, "empty");
  assert.equal(compare.resetCalls, 1);
});

test("request exceptions become typed failures and later work still runs", async () => {
  const rejected = deferred<MermaidRealmRenderResult>();
  const recovered = deferred<MermaidRealmRenderResult>();
  const compare = fakeCompare([rejected.promise, recovered.promise]);
  const coordinator = createRenderCoordinator({
    compare,
    debounceMs: 0,
  });
  coordinator.setFeatures({
    asciiEnabled: false,
    compareEnabled: true,
    diagnosticsEnabled: false,
  });
  coordinator.setInput(input("throws", throwingFacade()));
  await waitFor(() => compare.calls.length === 1);
  rejected.reject(new Error("channel failed"));
  await waitFor(() => coordinator.store.getState().status === "failed");

  const failed = coordinator.store.getState();
  assert.equal(failed.status, "failed");
  if (failed.status === "failed") {
    assert.equal(failed.detection.status, "unavailable");
    assert.equal(failed.merman.stage, "render");
    assert.equal(failed.mermaid?.stage, "protocol");
  }

  coordinator.setInput(input("recovered"));
  await waitFor(() => compare.calls.length === 2);
  recovered.resolve(mermaidSuccess("recovered"));
  await waitFor(() => coordinator.store.getState().status === "success");
});

test("synchronous compare exceptions become protocol failures and later work still runs", async () => {
  let renderCalls = 0;
  const compare: MermaidRealmController = {
    dispose() {},
    reset() {},
    render(operation) {
      renderCalls += 1;
      if (renderCalls === 1) {
        throw new Error("synchronous compare failure");
      }
      return Promise.resolve(mermaidSuccess(operation.source));
    },
  };
  const coordinator = createRenderCoordinator({
    compare,
    debounceMs: 0,
  });
  coordinator.setFeatures({
    asciiEnabled: false,
    compareEnabled: true,
    diagnosticsEnabled: false,
  });

  coordinator.setInput(input("throws"));
  await waitFor(() => coordinator.store.getState().status === "partial");
  const failed = coordinator.store.getState();
  assert.equal(failed.status, "partial");
  if (failed.status === "partial") {
    assert.equal(failed.mermaid.status, "failure");
    assert.equal(failed.mermaid.stage, "protocol");
    assert.equal(failed.mermaid.message, "synchronous compare failure");
  }

  coordinator.setInput(input("recovered"));
  await waitFor(() => coordinator.store.getState().status === "success");
  assert.equal(renderCalls, 2);
});

test("leaving a completed Compare publication resets its retained realm", async () => {
  const compare = fakeCompare([Promise.resolve(mermaidSuccess("complete"))]);
  const coordinator = createRenderCoordinator({
    compare,
    debounceMs: 0,
  });
  coordinator.setFeatures({
    asciiEnabled: false,
    compareEnabled: true,
    diagnosticsEnabled: false,
  });
  coordinator.setInput(input("complete"));
  await waitFor(() => coordinator.store.getState().status === "success");
  assert.equal(compare.resetCalls, 0);

  coordinator.setFeatures({
    asciiEnabled: false,
    compareEnabled: false,
    diagnosticsEnabled: false,
  });
  assert.equal(compare.resetCalls, 1);
  await waitFor(() => coordinator.store.getState().status === "success");
});

test("standalone Shoal edits reuse only the last successful frame for that document and backend", async (t) => {
  const base = facade();
  const requests: (LayoutOptions | undefined)[] = [];
  const domain = shoalFacade({
    detectDiagram(operation) {
      const facts = base.detectDiagram(operation);
      assert.equal(facts.status, "available");
      return {
        ...facts,
        effectiveLayoutId: operation.source === "dagre" ? "dagre" : "shoal",
        validity: operation.source === "broken" ? "recoverable-invalid" : "valid",
      };
    },
    svgPlan: ({ source }) => source === "dagre"
      ? { ...shoalSvgPlan(), required_capability_ids: ["layout-dagre"] } : shoalSvgPlan(),
    render(operation) {
      requests.push(operation.bindingOptions.layout);
      if (operation.source === "broken") throw new Error("source is invalid");
      const result = base.render(operation);
      assert.equal(result.status, "success");
      return {
        ...result,
        metadata: {
          ...renderMetadata(operation.source),
          shoal_layout_frame: { revision: operation.source },
        },
      };
    },
  });
  const coordinator = createRenderCoordinator({ compare: fakeCompare([]), debounceMs: 0 });
  t.after(() => coordinator.dispose());
  const render = async (source: string, documentRevision = 0, status = "success") => {
    coordinator.setInput({ ...input(source, domain), documentRevision });
    await waitFor(() => coordinator.store.getState().status === status);
  };

  await render("first");
  assert.equal(requests[0]?.capture_shoal_frame, true);
  assert.equal(requests[0]?.previous_shoal_frame, undefined);
  await render("relabel");
  assert.deepEqual(requests[1]?.previous_shoal_frame, { revision: "first" });
  await render("broken", 0, "failed");
  assert.equal(requests[2]?.capture_shoal_frame, undefined);
  await render("recovered");
  assert.deepEqual(requests[3]?.previous_shoal_frame, { revision: "relabel" });
  const result = coordinator.store.getState();
  assert.equal(result.status, "success");
  assert.equal(result.merman.metadata?.shoal_layout_frame, undefined);
  assert.equal(result.snapshot.operation.bindingOptions.layout?.capture_shoal_frame, undefined);
  assert.equal(result.snapshot.operation.bindingOptions.layout?.previous_shoal_frame, undefined);

  await render("recovered", 1);
  assert.equal(requests[4]?.previous_shoal_frame, undefined);
  await render("dagre", 1);
  assert.equal(requests[5]?.capture_shoal_frame, undefined);
  await render("back to Shoal", 1);
  assert.equal(requests[6]?.previous_shoal_frame, undefined);
});

test("compatibility and Shoal changes invalidate the publication and previous frame exactly once", async (t) => {
  const requests: ConfiguredMermanOperationInput[] = [];
  const base = facade();
  const domain = shoalFacade({
    render(operation) {
      requests.push(operation);
      const result = base.render(operation);
      assert.equal(result.status, "success");
      return { ...result, metadata: { ...renderMetadata(operation.source), shoal_layout_frame: { revision: requests.length } } };
    },
  });
  const coordinator = createRenderCoordinator({ compare: fakeCompare([]), debounceMs: 0 });
  t.after(() => coordinator.dispose());
  const settings = [
    DEFAULT_RENDER_PREFERENCES,
    { compatibility: "mermaid-12", preferShoal: "auto" },
    { compatibility: "mermaid-12", preferShoal: "on" },
    { compatibility: "mermaid-12", preferShoal: "off" },
    { compatibility: "mermaid-13", preferShoal: "off" },
  ] as const;
  for (const [index, preferences] of settings.entries()) {
    const next = input("same source", domain, preferences);
    assert.equal(currentWorkspaceRender(coordinator.store.getState(), next.workspace), null);
    coordinator.setInput(next);
    await waitFor(() => coordinator.store.getState().status === "success");
    const published = coordinator.store.getState();
    const telemetry = selectVisibleMermanRenderTelemetry(published);
    assert.equal(telemetry?.compatibility, preferences.compatibility);
    assert.equal(telemetry?.preferShoal, preferences.preferShoal);
    assert.equal(requests.length, index + 1);
    assert.equal(requests[index].bindingOptions.layout?.previous_shoal_frame, undefined);
    assert.equal(requests[index].bindingOptions.layout?.capture_shoal_frame, true);
    coordinator.setInput(next);
    assert.equal(coordinator.store.getState(), published);
  }
});

test("Shoal FitWidth supersedes pending widths and keeps the project operation and document frames independent", async (t) => {
  const base = facade();
  const coordinator = createRenderCoordinator({ compare: fakeCompare([]), debounceMs: 0 });
  t.after(() => coordinator.dispose());
  const themeDocumentJson = '{ "schema_version": 2, "extends": "studio", "name": "布局" }';
  const themeWorkspace = { themeDocumentJson, themeAppearance: "dark" as const };
  const themeOptions = { document: JSON.parse(themeDocumentJson), appearance: "dark" };
  const plans: ConfiguredMermanOperationInput[] = [];
  const renders: ConfiguredMermanOperationInput[] = [];
  const requests: LayoutOptions[] = [];
  const domain = shoalFacade({
    themeCatalog: themeCatalogFixture,
    svgPlan(operation) {
      plans.push(operation);
      return shoalSvgPlan();
    },
    render(operation) {
      renders.push(operation);
      const layout = operation.bindingOptions.layout!;
      requests.push(layout);
      if (layout.container_width === 320) submit(480);
      const result = base.render(operation);
      assert.equal(result.status, "success");
      return {
        ...result,
        metadata: { ...renderMetadata(operation.source), shoal_layout_frame: { revision: requests.length } },
      };
    },
  });
  const submit = (shoalPreviewWidth: number | null, documentRevision = 0, source = "initial") =>
    coordinator.setInput({ ...input(source, domain, themeWorkspace), documentRevision, shoalPreviewWidth });

  submit(null);
  await waitFor(() => coordinator.store.getState().status === "success");
  assert.equal(requests[0].adaptation, undefined);

  const publications: CompletedRenderBatch[] = [];
  t.after(coordinator.store.subscribe((state) => {
    if (state.status === "success") publications.push(state);
  }));
  submit(320);
  await waitFor(() => requests.length === 3 && coordinator.store.getState().status === "success");
  assert.equal(publications.length, 1);
  assert.deepEqual(requests[2], {
    adaptation: "fit-width", container_width: 480, container_height: 600,
    screen_available_width: 800, fold_wide_ranks: true, capture_shoal_frame: true,
  });
  assert.ok(plans[2].bindingOptionsJson.includes(themeDocumentJson));
  assert.deepEqual(JSON.parse(plans[2].bindingOptionsJson).theme, themeOptions);
  assert.ok(renders[2].bindingOptionsJson.includes(themeDocumentJson));
  assert.deepEqual(JSON.parse(renders[2].bindingOptionsJson).theme, themeOptions);
  assert.deepEqual(JSON.parse(renders[2].bindingOptionsJson).layout, requests[2]);
  assert.equal(publications[0].snapshot.supportsShoalFitWidth, true);
  const handoff = captureProjectHandoff({
    workspace: input("initial", domain, themeWorkspace).workspace,
    renderState: publications[0],
    capturedAt: "2026-11-24T00:00:00Z",
  });
  const bundle = generateProjectHandoff(handoff, { target: "web", scope: "diagram" });
  assert.deepEqual(JSON.parse(bundle.files["options.json"]).layout, {
    container_width: 800, container_height: 600, screen_available_width: 800,
  });
  assert.deepEqual(JSON.parse(bundle.files["options.json"]).theme, themeOptions);
  assert.equal(bundle.files["theme.json"], themeDocumentJson);

  submit(480, 0, "edit");
  await waitFor(() => publications.length === 2);
  assert.deepEqual(requests[3].previous_shoal_frame, { revision: 3 });
  submit(480, 1, "edit");
  await waitFor(() => publications.length === 3);
  assert.equal(requests[4].previous_shoal_frame, undefined);
  submit(null, 1, "edit");
  await waitFor(() => publications.length === 4);
  assert.equal(requests[5].adaptation, undefined);
  assert.equal(requests[5].previous_shoal_frame, undefined);
});

test("Mermaid 12 with Shoal On uses a single SVG plan per edit even when analysis reports ELK", async (t) => {
  const base = facade();
  const requests: LayoutOptions[] = [];
  let plans = 0;
  const domain = shoalFacade({
    detectDiagram: () => ({ status: "available", diagramType: "class", syntaxId: "classDiagram", effectiveLayoutId: "elk", validity: "valid" }),
    svgPlan(operation) {
      plans++;
      assert.equal(operation.compatibility, "mermaid-12");
      assert.equal(operation.bindingOptions.layout?.prefer_shoal, true);
      return shoalSvgPlan();
    },
    render(operation) {
      requests.push(operation.bindingOptions.layout!);
      const result = base.render(operation);
      assert.equal(result.status, "success");
      return { ...result, metadata: { ...renderMetadata(operation.source), shoal_layout_frame: { revision: requests.length } } };
    },
  });
  const coordinator = createRenderCoordinator({ compare: fakeCompare([]), debounceMs: 0 });
  t.after(() => coordinator.dispose());
  for (const source of ["first", "edit"]) {
    coordinator.setInput({ ...input(source, domain, { compatibility: "mermaid-12", preferShoal: "on" }), shoalPreviewWidth: 440 });
    await waitFor(() => coordinator.store.getState().status === "success");
  }
  assert.equal(plans, 2);
  assert.equal(requests[0].adaptation, "fit-width");
  assert.equal(requests[0].capture_shoal_frame, true);
  assert.deepEqual(requests[1].previous_shoal_frame, { revision: 1 });
});

test("Shoal preview FitWidth requires effective Shoal and advertised adaptation support", async (t) => {
  const base = facade();
  let planReads = 0;
  const requests: LayoutOptions[] = [];
  const domain = shoalFacade({
    detectDiagram: ({ source }) => source === "kanban"
      ? { status: "available", diagramType: "kanban", syntaxId: "kanban", effectiveLayoutId: "builtin", validity: "valid" }
      : { status: "available", diagramType: "class", syntaxId: "classDiagram", effectiveLayoutId: "shoal", validity: "valid" },
    svgPlan({ source }) {
      planReads += 1;
      return {
        ...shoalSvgPlan(),
        required_capability_ids: source === "kanban" ? [] : ["layout-shoal"],
        supported_layout_adaptation_ids: source === "old-shoal" ? ["none"] : ["none", "fit-width"],
      };
    },
    render(operation) {
      requests.push(operation.bindingOptions.layout!);
      return base.render(operation);
    },
  });
  const coordinator = createRenderCoordinator({ compare: fakeCompare([]), debounceMs: 0 });
  t.after(() => coordinator.dispose());
  for (const [index, source] of ["kanban", "old-shoal", "new-shoal"].entries()) {
    coordinator.setInput({ ...input(source, domain), shoalPreviewWidth: 440 });
    await waitFor(() => requests.length === index + 1 && coordinator.store.getState().status === "success");
  }
  assert.equal(planReads, 3);
  assert.equal(requests[0].capture_shoal_frame, undefined);
  assert.equal(requests[0].adaptation, undefined);
  assert.equal(requests[1].adaptation, undefined);
  assert.equal(requests[2].adaptation, "fit-width");
});

test("two Shoal edits keep rendering when the previous frame would exceed the UTF-8 options budget", async (t) => {
  const frame = { group: "界".repeat(Math.floor((OPTIONS_JSON_LIMIT_BYTES - 24) / 3)) };
  assert.ok(utf8ByteLength(JSON.stringify(frame)) < OPTIONS_JSON_LIMIT_BYTES);

  const base = facade();
  const requests: ConfiguredMermanOperationInput[] = [];
  const domain = shoalFacade({
    render(operation) {
      requests.push(operation);
      const result = base.render(operation);
      assert.equal(result.status, "success");
      return {
        ...result,
        metadata: { ...renderMetadata(operation.source), shoal_layout_frame: frame },
      };
    },
  });
  const coordinator = createRenderCoordinator({ compare: fakeCompare([]), debounceMs: 0 });
  t.after(() => coordinator.dispose());
  for (const source of ["initial", "first edit", "second edit"]) {
    coordinator.setInput(input(source, domain));
    await waitFor(() => coordinator.store.getState().status === "success");
  }

  assert.equal(requests.length, 3);
  for (const request of requests) {
    assert.ok(request.bindingOptionsJson);
    assert.ok(utf8ByteLength(request.bindingOptionsJson) <= OPTIONS_JSON_LIMIT_BYTES);
    assert.equal(request.bindingOptions.layout?.capture_shoal_frame, true);
    assert.equal(request.bindingOptions.layout?.previous_shoal_frame, undefined);
  }
  const edit = requests[1];
  assert.ok(edit);
  const oversizedReplay = JSON.stringify({
    ...edit.bindingOptions,
    layout: { ...edit.bindingOptions.layout, previous_shoal_frame: frame },
  });
  assert.ok(oversizedReplay.length < OPTIONS_JSON_LIMIT_BYTES);
  assert.ok(utf8ByteLength(oversizedReplay) > OPTIONS_JSON_LIMIT_BYTES);
});

test("Shoal preview budgets the exact raw theme request and falls back to the original options", () => {
  const recipe = '{ "schema_version": 2, "extends": "studio", "name": "布局" }';
  const operation = freezeRenderOperation({
    asciiEnabled: false,
    compareEnabled: false,
    diagnosticsEnabled: false,
    layoutEnvironment: captureRenderViewport().layoutEnvironment,
    versions: { merman: "test", mermaid: "test" },
    viewport: null,
    workspace: {
      ...DEFAULT_WORKSPACE_SNAPSHOT,
      code: "flowchart TD\nA --> B",
      themePresetId: null,
      themeDocumentJson: recipe,
    },
  });
  const frame = { revision: "一" };
  const replay = previewRenderWithShoalFrame(operation, frame, OPTIONS_JSON_LIMIT_BYTES);
  assert.ok(replay.bindingOptionsJson);
  assert.ok(replay.bindingOptionsJson.includes(recipe));
  assert.deepEqual(replay.bindingOptions.layout?.previous_shoal_frame, frame);
  const exactReplayBytes = utf8ByteLength(replay.bindingOptionsJson);
  assert.equal(previewRenderWithShoalFrame(operation, frame, exactReplayBytes).bindingOptionsJson, replay.bindingOptionsJson);

  const capture = previewRenderWithShoalFrame(operation, frame, exactReplayBytes - 1);
  assert.ok(capture.bindingOptionsJson);
  assert.ok(capture.bindingOptionsJson.includes(recipe));
  assert.equal(capture.bindingOptions.layout?.capture_shoal_frame, true);
  assert.equal(capture.bindingOptions.layout?.previous_shoal_frame, undefined);
  const baselineLimit = utf8ByteLength(capture.bindingOptionsJson) - 1;
  assert.ok(operation.bindingOptionsJson);
  assert.ok(utf8ByteLength(operation.bindingOptionsJson) <= baselineLimit);
  const baseline = previewRenderWithShoalFrame(operation, frame, baselineLimit);
  assert.equal(baseline, operation);
});

test("Compare and superseded SVG renders cannot replace the standalone Shoal frame", async (t) => {
  const compare = fakeCompare([Promise.resolve(mermaidSuccess("comparison"))]);
  const coordinator = createRenderCoordinator({ compare, debounceMs: 0 });
  t.after(() => coordinator.dispose());
  const base = facade();
  const requests: (LayoutOptions | undefined)[] = [];
  const domain = shoalFacade({
    render(operation) {
      requests.push(operation.bindingOptions.layout);
      if (operation.source === "superseded") coordinator.setInput(input("latest", domain));
      const result = base.render(operation);
      assert.equal(result.status, "success");
      return {
        ...result,
        metadata: {
          ...renderMetadata(operation.source),
          shoal_layout_frame: { revision: requests.length },
        },
      };
    },
  });
  coordinator.setInput(input("first", domain));
  await waitFor(() => coordinator.store.getState().status === "success");
  coordinator.setFeatures({ asciiEnabled: false, compareEnabled: true, diagnosticsEnabled: false });
  await waitFor(() => requests.length === 2 && coordinator.store.getState().status === "success");
  assert.equal(requests[1]?.capture_shoal_frame, undefined);

  coordinator.setFeatures({ asciiEnabled: false, compareEnabled: false, diagnosticsEnabled: false });
  coordinator.setInput(input("superseded", domain));
  await waitFor(() => requests.length === 4 && coordinator.store.getState().status === "success");
  assert.deepEqual(requests[2]?.previous_shoal_frame, { revision: 1 });
  assert.deepEqual(requests[3]?.previous_shoal_frame, { revision: 1 });
  const result = coordinator.store.getState();
  assert.equal(result.status, "success");
  assert.equal(result.snapshot.operation.source, "latest");
});

test("superseding Compare work is cancelled before publishing the latest SVG batch", async () => {
  const pending = deferred<MermaidRealmRenderResult>();
  const compare = fakeCompare([pending.promise]);
  const coordinator = createRenderCoordinator({
    compare,
    debounceMs: 0,
  });
  coordinator.setFeatures({
    asciiEnabled: false,
    compareEnabled: true,
    diagnosticsEnabled: false,
  });
  coordinator.setInput(input("compare"));
  await waitFor(() => compare.calls.length === 1);

  coordinator.setFeatures({
    asciiEnabled: false,
    compareEnabled: false,
    diagnosticsEnabled: false,
  });
  await waitFor(() => coordinator.store.getState().status === "success");

  const state = coordinator.store.getState();
  assert.equal(state.status, "success");
  assert.equal(compare.resetCalls, 1);
  assert.equal(state.snapshot.operation.compareEnabled, false);
});

test("render failures retain binding details in the completed batch", async () => {
  const coordinator = createRenderCoordinator({
    compare: fakeCompare([]),
    debounceMs: 0,
  });
  coordinator.setInput(input("broken", bindingFailureFacade()));
  await waitFor(() => coordinator.store.getState().status === "failed");

  const state = coordinator.store.getState();
  assert.equal(state.status, "failed");
  if (state.status !== "failed") return;
  assert.equal(state.merman.message, "Source is invalid.");
  assert.match(state.merman.detail ?? "", /MERMAN_PARSE_ERROR/);
  assert.doesNotMatch(state.merman.message, /\[object Object\]/);
});

test("normalizes raw Merman Error and object payloads before publication", async () => {
  const nativeFailure = Object.assign(
    new Error("Native Merman render failure."),
    { code: "MERMAN_RENDER_ERROR" },
  );
  const structuredFailure = {
    message: "Structured Merman render failure.",
    reason: { code: "MERMAN_PARSE_ERROR" },
  };

  for (const [failure, message, detail] of [
    [nativeFailure, "Native Merman render failure.", "MERMAN_RENDER_ERROR"],
    [
      structuredFailure,
      "Structured Merman render failure.",
      "MERMAN_PARSE_ERROR",
    ],
  ] as const) {
    const coordinator = createRenderCoordinator({
      compare: fakeCompare([]),
      debounceMs: 0,
    });
    coordinator.setInput(input("broken", rawFailureFacade(failure)));
    await waitFor(() => coordinator.store.getState().status === "failed");

    const state = coordinator.store.getState();
    assert.equal(state.status, "failed");
    if (state.status !== "failed") continue;
    assert.equal(state.merman.message, message);
    assert.match(state.merman.detail ?? "", new RegExp(detail));
    assert.doesNotMatch(state.merman.message, /\[object Object\]/);
    assert.doesNotMatch(state.merman.detail ?? "", /\[object Object\]/);
    coordinator.dispose();
  }
});

test("normalizes an unprojected ASCII failure without failing the SVG result", async () => {
  const coordinator = createRenderCoordinator({
    compare: fakeCompare([]),
    debounceMs: 0,
  });
  coordinator.setFeatures({
    asciiEnabled: true,
    compareEnabled: false,
    diagnosticsEnabled: false,
  });
  coordinator.setInput(
    input("ascii", {
      ...facade(),
      renderAscii() {
        return {
          ascii: null,
          error: {
            message: "Structured Merman ASCII failure.",
            reason: { code: "MERMAN_ASCII_ERROR" },
          },
          status: "failure",
        } as unknown as ReturnType<MermanDomainFacade["renderAscii"]>;
      },
    }),
  );
  await waitFor(() => coordinator.store.getState().status === "success");

  const state = coordinator.store.getState();
  assert.equal(state.status, "success");
  if (state.status !== "success") return;
  assert.ok(state.ascii);
  assert.equal(state.ascii.status, "failure");
  if (state.ascii.status !== "failure") return;
  assert.equal(state.ascii.error.summary, "Structured Merman ASCII failure.");
  assert.match(state.ascii.error.detail ?? "", /MERMAN_ASCII_ERROR/);
  assert.doesNotMatch(state.ascii.error.detail ?? "", /\[object Object\]/);
});

test("publishes invalid configuration as an ASCII failure before detection", async () => {
  let asciiCalls = 0;
  const coordinator = createRenderCoordinator({
    compare: fakeCompare([]),
    debounceMs: 0,
  });
  coordinator.setFeatures({
    asciiEnabled: true,
    compareEnabled: false,
    diagnosticsEnabled: false,
  });
  coordinator.setInput(
    input(
      "flowchart TD\nA --> B",
      {
        ...facade(),
        detectDiagram: () => ({
          status: "unavailable",
          validity: "unknown",
          diagramType: null,
          syntaxId: null,
          effectiveLayoutId: null,
        }),
        renderAscii(operation) {
          asciiCalls += 1;
          return facade().renderAscii(operation);
        },
      },
      { mermaidConfig: "{" },
    ),
  );
  await waitFor(
    () => !/pending|updating/.test(coordinator.store.getState().status),
  );

  const state = coordinator.store.getState();
  if (
    state.status === "empty" ||
    state.status === "pending" ||
    state.status === "updating"
  ) {
    assert.fail(`Expected a completed render, received ${state.status}.`);
  }
  assert.ok(state.ascii);
  assert.equal(state.ascii.status, "failure");
  if (state.ascii.status !== "failure") return;
  assert.match(state.ascii.error.summary, /JSON|configuration/i);
  assert.equal(asciiCalls, 0);
});

function timedCoordinator(
  t: TestContext,
  compare: MermaidRealmController = fakeCompare([]),
) {
  t.mock.timers.enable({ apis: ["Date", "setTimeout"] });
  const renderedSources: string[] = [];
  const frozenSources: string[] = [];
  const baseFacade = facade();
  const domainFacade: MermanDomainFacade = {
    ...baseFacade,
    render(operation) {
      renderedSources.push(operation.source);
      return baseFacade.render(operation);
    },
  };
  const coordinator = createRenderCoordinator({
    compare,
    now: Date.now,
    freezeOperation(input: FreezeRenderOperationInput) {
      frozenSources.push(input.workspace.code);
      return freezeRenderOperation(input);
    },
  });
  t.after(() => coordinator.dispose());
  return { coordinator, domainFacade, renderedSources, frozenSources };
}

async function advanceClock(t: TestContext, elapsedMs: number): Promise<void> {
  t.mock.timers.tick(elapsedMs);
  await new Promise<void>((resolve) => setImmediate(resolve));
}

function input(
  source: string,
  domainFacade: MermanDomainFacade = facade(),
  workspace: Partial<WorkspaceSnapshot> = {},
  renderViewport: CapturedRenderViewport = captureRenderViewport(),
): RenderCoordinatorInput {
  return {
    documentRevision: 0,
    facade: domainFacade,
    renderViewport,
    workspace: {
      ...DEFAULT_WORKSPACE_SNAPSHOT,
      code: source,
      ...workspace,
    },
  };
}

function throwingFacade(): MermanDomainFacade {
  return {
    ...facade(),
    detectDiagram() {
      throw new Error("detection failed");
    },
    render() {
      throw new Error("render failed");
    },
  };
}

function bindingFailureFacade(): MermanDomainFacade {
  return {
    ...facade(),
    render() {
      throw {
        version: 1,
        ok: false,
        code: 5,
        code_name: "MERMAN_PARSE_ERROR",
        message: "Source is invalid.",
      };
    },
  };
}

function rawFailureFacade(error: unknown): MermanDomainFacade {
  return {
    ...facade(),
    render() {
      return {
        artifact: null,
        error,
        renderTime: 0,
        stage: "render",
        status: "failure",
      } as unknown as ReturnType<MermanDomainFacade["render"]>;
    },
  };
}

const parityTelemetry = {
  ...DEFAULT_RENDER_PREFERENCES,
  requestedSvgProfile: "parity", effectiveSvgProfile: "parity", renderMs: 2, svgBytes: 0,
} as const;

function facade(packageVersion = "test-merman"): MermanDomainFacade {
  function unavailable(): never {
    throw new Error("This operation is unavailable in the render fixture.");
  }
  return {
    packageVersion,
    exportThemePreset: unavailable,
    resolveTheme: unavailable,
    runtimeCatalog: unavailable,
    themeCatalog: () => ({ ...themeCatalogFixture(), presets: [] }),
    detectDiagram: () => ({
      status: "available",
      validity: "valid",
      diagramType: "flowchart",
      syntaxId: "flowchart-v2",
      effectiveLayoutId: "dagre",
    }),
    getAsciiCapabilities: unavailable,
    getAsciiSupportedDiagrams: () => ["flowchart"],
    getSupportedDiagrams: () => ["flowchart"],
    layoutJson: unavailable,
    parseJson: unavailable,
    svgPlan: unavailable,
    render: (input, detection) => {
      const declared = detection?.appearance?.state === "known" ? detection.appearance.theme?.value : undefined;
      const site = input.bindingOptions.site_config as Record<string, unknown> | undefined;
      const scopedTheme =
        detection?.diagramType && typeof site?.[detection.diagramType] === "object" && site[detection.diagramType] !== null
          ? (site[detection.diagramType] as { theme?: unknown }).theme
          : undefined;
      const effective =
        declared === "null"
          ? site?.theme
          : declared ?? scopedTheme ?? site?.theme;
      return {
        artifact: projectNavigableInlineSvg(
          `<svg xmlns="http://www.w3.org/2000/svg"><text>${input.source}</text></svg>`,
        ),
        canvasTone: resolveMermaidCanvasTone(effective),
        error: null,
        metadata: renderMetadata(input.source),
        telemetry: {
          ...parityTelemetry, requestedSvgProfile: input.svgProfile,
          compatibility: input.compatibility, preferShoal: input.preferShoal,
        },
        status: "success",
      };
    },
    renderAscii: (input: ConfiguredMermanOperationInput) => ({
      ascii: input.source,
      error: null,
      status: "success",
    }),
    validate: unavailable,
  };
}

const OPTIONS_JSON_LIMIT_BYTES = 4 * 1024 * 1024;

function shoalSvgPlan(): SvgPlanResult {
  return {
    schema_version: 1,
    planned_operation_id: "svg",
    diagram_type: "classDiagram",
    required_capability_ids: ["layout-shoal"],
    missing_capability_ids: [],
    ready: true,
    supported_layout_adaptation_ids: ["none", "fit-width"],
  };
}

function shoalFacade(overrides: Partial<MermanDomainFacade>): MermanDomainFacade {
  const base = facade();
  return {
    ...base,
    runtimeCatalog: () => ({
      capabilities: { capability_ids: ["layout-shoal", "svg"] },
      resources: {
        general_binding_default_profile: "interactive",
        profiles: [{ id: "interactive", limits: { max_options_json_bytes: OPTIONS_JSON_LIMIT_BYTES } }],
      },
    }) as unknown as ReturnType<MermanDomainFacade["runtimeCatalog"]>,
    svgPlan: shoalSvgPlan,
    detectDiagram(operation) {
      const facts = base.detectDiagram(operation);
      assert.equal(facts.status, "available");
      return { ...facts, effectiveLayoutId: "shoal" };
    },
    ...overrides,
  };
}

function renderMetadata(
  label: string,
  outcome: ThemeOutcome = { mode: "mermaid_parity", notices: [] },
): SvgRenderMetadata {
  return {
    version: 1,
    operation_id: "svg",
    media_type: "image/svg+xml",
    runtime_policy: "default",
    byte_length: 0,
    execution_label: label,
    theme_outcome: outcome,
  };
}

function fakeCompare(
  results: Promise<MermaidRealmRenderResult>[],
): MermaidRealmController & {
  calls: Parameters<MermaidRealmController["render"]>[0][];
  resetCalls: number;
} {
  let activeCancel: ((result: MermaidRealmRenderResult) => void) | null = null;
  const controller: MermaidRealmController & {
    calls: Parameters<MermaidRealmController["render"]>[0][];
    resetCalls: number;
  } = {
    calls: [],
    resetCalls: 0,
    dispose() {},
    reset() {
      this.resetCalls += 1;
      activeCancel?.({
        status: "failure",
        stage: "disposed",
        message: "Mermaid realm operation was reset.",
        detail: null,
      });
      activeCancel = null;
    },
    render(input) {
      this.calls.push(input);
      const result = results.shift();
      if (!result) throw new Error("Unexpected Compare render.");
      const cancellation = Promise.withResolvers<MermaidRealmRenderResult>();
      activeCancel = cancellation.resolve;
      return Promise.race([result, cancellation.promise]).finally(() => {
        if (activeCancel === cancellation.resolve) activeCancel = null;
      });
    },
  };
  return controller;
}

function mermaidSuccess(
  label: string,
  materializedTheme: string | null = "default",
): Extract<MermaidRealmRenderResult, { status: "success" }> {
  const svg = `<svg xmlns="http://www.w3.org/2000/svg"><text>${label}</text></svg>`;
  return {
    status: "success",
    artifact: projectNavigableInlineSvg(svg),
    materializedTheme,
    prepareTimeMs: 1,
    renderTimeMs: 2,
    presentationTimeMs: 3,
    version: MERMAID_JS_VERSION,
  };
}

function deferred<T>() {
  return Promise.withResolvers<T>();
}

async function waitFor(predicate: () => boolean): Promise<void> {
  for (let attempt = 0; attempt < 200; attempt += 1) {
    if (predicate()) return;
    await new Promise((resolve) => setTimeout(resolve, 0));
  }
  throw new Error("Timed out waiting for test condition.");
}
