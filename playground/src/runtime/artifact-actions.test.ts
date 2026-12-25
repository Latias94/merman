import assert from "node:assert/strict";
import test from "node:test";
import type { SvgRenderMetadata } from "@mermanjs/web";

import { isAsciiExportAvailable } from "../components/toolbar-artifact-availability.ts";
import {
  DEFAULT_WORKSPACE_SNAPSHOT,
  type WorkspaceSnapshot,
} from "../lib/workspace-snapshot.ts";
import {
  ArtifactActionError,
  createArtifactActionOwner,
  createExportTargetOwner,
  type ArtifactActionIo,
} from "./artifact-actions.ts";
import type {
  MermanDomainFacade,
  MermanRuntimeState,
} from "./merman-core.ts";
import {
  freezeRenderOperation,
  type ConfiguredMermanOperationInput,
} from "./merman-operation-input.ts";
import type {
  CompletedRenderBatch,
  MermanAsciiBatchResult,
  RenderCoordinatorState,
  RenderPublicationId,
} from "./render-coordinator.ts";
import { projectNavigableInlineSvg } from "./render-artifact.ts";
import { MERMAID_JS_VERSION } from "./mermaid-requirements.ts";
import { themeCatalogFixture } from "../lib/theme-appearance.test-fixture.ts";

test("enables ASCII export only for lazy or successful artifacts", () => {
  const cases: ReadonlyArray<
    readonly [string, MermanAsciiBatchResult | null, boolean]
  > = [
    ["lazy", null, true],
    ["success", { artifact: "ascii", status: "success" }, true],
    [
      "failure",
      {
        error: { summary: "render failed", detail: null },
        status: "failure",
      },
      false,
    ],
    ["unsupported", { diagramType: "flowchart", status: "unsupported" }, false],
    [
      "unavailable",
      { reason: "diagram-detection-unavailable", status: "unavailable" },
      false,
    ],
  ];

  assert.equal(isAsciiExportAvailable(true, null), false);
  for (const [label, ascii, expected] of cases) {
    assert.equal(isAsciiExportAvailable(true, { ascii }), expected, label);
  }
  assert.equal(isAsciiExportAvailable(false, { ascii: cases[1][1] }), false);
});

test("selects copied SVG and ASCII only from the named current publication", async () => {
  const publication = completedPublication("current");
  const publicationId = publication.snapshot.publicationId;
  const calls: string[] = [];
  const owner = createArtifactActionOwner({
    getRenderState: () => publication,
    getRuntimeState: () => readyRuntime(),
    io: recordingIo(calls),
  });

  await owner({ action: "copy-svg", engine: "merman", publicationId });
  await owner({ action: "copy-svg", engine: "mermaid", publicationId });
  await owner({ action: "copy-ascii", publicationId });
  await owner({ action: "download-ascii", publicationId });
  await owner({ action: "download-drawlist-binary", publicationId });
  await owner({ action: "download-drawlist-json", publicationId });

  assert.deepEqual(calls, [
    "copy-svg:merman",
    "copy-svg:mermaid",
    "copy-ascii:ascii-current",
    "download-ascii:ascii-current:merman-diagram",
    "download-drawlist-binary:4:merman-diagram",
    'download-drawlist-json:{"schemaVersion":1}:merman-diagram',
  ]);
});

test("a stale publication cannot be exported as the current workspace", async () => {
  const publication = completedPublication("draft-render");
  const calls: string[] = [];
  const owner = createArtifactActionOwner({
    getRenderState: () => publication,
    getRuntimeState: () => readyRuntime(),
    getWorkspace: () => ({ ...DEFAULT_WORKSPACE_SNAPSHOT, code: "applied source" }),
    io: recordingIo(calls),
  });
  await assert.rejects(owner({ action: "copy-svg", engine: "merman", publicationId: publication.snapshot.publicationId }), {
    code: "publication-not-current",
  });
  assert.deepEqual(calls, []);
});

test("host Follow changes reject stale copy/new exports while an already-open export keeps its concrete appearance", async () => {
  const value = { ...workspace("same-source"), themePresetId: "studio", themeAppearance: "follow" as const };
  const operation = freezeRenderOperation({
    workspace: value, hostAppearance: "light", themeCatalog: themeCatalogFixture(),
    asciiEnabled: false, compareEnabled: false, diagnosticsEnabled: false,
    layoutEnvironment: { containerWidth: 800, containerHeight: 600 }, viewport: null,
    versions: { merman: "test-merman", mermaid: MERMAID_JS_VERSION },
  });
  const original = completedPublication("same-source");
  assert.equal(original.status, "success");
  const metadata: SvgRenderMetadata = {
    version: 1, operation_id: "svg", media_type: "image/svg+xml", runtime_policy: "default", byte_length: 0,
    theme_outcome: { mode: "merman_native", preset_id: "studio", appearance: "light", notices: [] },
  };
  const publication = { ...original, merman: { ...original.merman, metadata }, snapshot: { ...original.snapshot, operation } };
  let hostAppearance: "light" | "dark" = "light";
  const calls: string[] = [];
  const renderedOptions: unknown[] = [];
  const runtime = readyRuntime((input) => {
    renderedOptions.push(input.bindingOptions.theme);
    return renderedSvg("captured-light", input.svgProfile);
  });
  const dependencies = {
    getRenderState: () => publication, getRuntimeState: () => runtime, getWorkspace: () => value,
    getHostAppearance: () => hostAppearance,
  };
  const exports = createExportTargetOwner(dependencies);
  const target = exports.freeze({ engine: "merman", publicationId: publication.snapshot.publicationId });
  assert.equal(target.appearance, "light");
  hostAppearance = "dark";
  assert.throws(() => exports.freeze({ engine: "merman", publicationId: publication.snapshot.publicationId }), { code: "publication-not-current" });
  await assert.rejects(createArtifactActionOwner({ ...dependencies, io: recordingIo(calls) })({
    action: "copy-svg", engine: "merman", publicationId: publication.snapshot.publicationId,
  }), { code: "publication-not-current" });
  exports.rasterArtifact(target);
  assert.deepEqual(renderedOptions, [{ preset: "studio", appearance: "light" }]);
  assert.deepEqual(calls, []);
});

test("export rejects a publication whose theme alone differs from the current selection", async () => {
  const publication = completedPublication("same-source");
  const publicationId = publication.snapshot.publicationId;
  for (const theme of [
    { themePresetId: "cyberpunk", themeDocumentJson: null },
    { themePresetId: null, themeDocumentJson: '{"schema_version":2,"extends":"studio"}' },
  ]) {
    const calls: string[] = [];
    const dependencies = {
      getRenderState: () => publication,
      getRuntimeState: () => readyRuntime(),
      getWorkspace: () => ({ ...workspace("same-source"), ...theme }),
    };
    const owner = createArtifactActionOwner({ ...dependencies, io: recordingIo(calls) });
    await assert.rejects(owner({ action: "copy-svg", engine: "merman", publicationId }), {
      code: "publication-not-current",
    });
    assert.throws(() => createExportTargetOwner(dependencies).freeze({ engine: "merman", publicationId }), {
      code: "publication-not-current",
    });
    assert.deepEqual(calls, []);
  }
});

test("export freezes the unavailable preset notice with the actual base-theme raster operation", () => {
  const base = completedPublication("base-theme");
  const applied = { ...workspace("base-theme"), themePresetId: "future-preset" };
  const operation = freezeRenderOperation({
    ...base.snapshot.operation, workspace: applied, themeCatalog: { ...themeCatalogFixture(), presets: [] },
  });
  const publication: CompletedRenderBatch = { ...base, snapshot: { ...base.snapshot, operation } };
  const inputs: ConfiguredMermanOperationInput[] = [];
  const owner = createExportTargetOwner({
    getRenderState: () => publication,
    getRuntimeState: () => readyRuntime((input) => {
      inputs.push(input);
      return renderedSvg("raster-base", input.svgProfile);
    }),
    getWorkspace: () => applied,
  });
  const target = owner.freeze({ engine: "merman", publicationId: publication.snapshot.publicationId });
  assert.equal(target.unavailableThemePresetId, "future-preset");
  owner.rasterArtifact(target);
  assert.equal(inputs[0].bindingOptions.theme, undefined);
  assert.equal(owner.freeze({ engine: "mermaid", publicationId: publication.snapshot.publicationId }).unavailableThemePresetId, null);
});

test("renders and caches ASCII only after an explicit artifact action", async (t) => {
  const unixMillis = Date.parse("2026-11-14T05:23:45.678Z");
  t.mock.timers.enable({ apis: ["Date"], now: unixMillis });
  t.mock.method(Date.prototype, "getTimezoneOffset", () => -345);
  const completed = completedPublication("on-demand");
  const publication: CompletedRenderBatch = Object.freeze({
    ...completed,
    ascii: null,
  });
  const renderInputs: ConfiguredMermanOperationInput[] = [];
  const calls: string[] = [];
  const owner = createArtifactActionOwner({
    getRenderState: () => publication,
    getRuntimeState: () =>
      readyRuntime(undefined, (input) => {
        renderInputs.push(input);
        return {
          ascii: "ascii-on-demand",
          error: null,
          status: "success",
        };
      }),
    io: recordingIo(calls),
  });

  t.mock.timers.tick(86_400_000);
  await owner({
    action: "copy-ascii",
    publicationId: publication.snapshot.publicationId,
  });
  await owner({
    action: "download-ascii",
    publicationId: publication.snapshot.publicationId,
  });

  assert.equal(renderInputs.length, 1);
  assert.equal(renderInputs[0], publication.snapshot.operation);
  assert.equal(renderInputs[0].bindingOptions.fixed_unix_millis, unixMillis);
  assert.equal(renderInputs[0].bindingOptions.fixed_local_offset_minutes, 345);
  assert.deepEqual(calls, [
    "copy-ascii:ascii-on-demand",
    "download-ascii:ascii-on-demand:merman-diagram",
  ]);
});

test("on-demand ASCII failures reject before artifact I/O", async () => {
  const completed = completedPublication("on-demand-failure");
  const publication: CompletedRenderBatch = Object.freeze({
    ...completed,
    ascii: null,
  });
  const cases: ReadonlyArray<{
    readonly code: ArtifactActionError["code"];
    readonly runtime: () => MermanRuntimeState;
    readonly stage: string | null;
  }> = [
    {
      code: "runtime-unavailable",
      runtime: () => ({ status: "idle", suspended: false }),
      stage: null,
    },
    {
      code: "runtime-version-mismatch",
      runtime: () => readyRuntime(undefined, undefined, "different-version"),
      stage: null,
    },
    {
      code: "ascii-render-failed",
      runtime: () =>
        readyRuntime(undefined, () => {
          throw new Error("ASCII render threw.");
        }),
      stage: "render",
    },
    {
      code: "ascii-render-failed",
      runtime: () =>
        readyRuntime(undefined, () => ({
          ascii: null,
          error: { detail: null, summary: "ASCII render failed." },
          status: "failure",
        })),
      stage: "render",
    },
  ];

  for (const { code, runtime, stage } of cases) {
    const calls: string[] = [];
    const owner = createArtifactActionOwner({
      getRenderState: () => publication,
      getRuntimeState: runtime,
      io: recordingIo(calls),
    });

    await assert.rejects(
      owner({
        action: "copy-ascii",
        publicationId: publication.snapshot.publicationId,
      }),
      (error: unknown) => {
        assert.ok(error instanceof ArtifactActionError);
        assert.equal(error.code, code);
        assert.equal(error.stage, stage);
        return true;
      },
    );
    assert.deepEqual(calls, []);
  }
});

test("publishes ASCII actions independently from a failed Merman SVG", async () => {
  const successful = completedPublication("ascii-only");
  const publication: CompletedRenderBatch = Object.freeze({
    ...successful,
    status: "failed",
    merman: Object.freeze({
      detail: null,
      engine: "merman",
      message: "Unsafe SVG.",
      stage: "svg-validation",
      status: "failure",
    }),
    mermaid: null,
  });
  const calls: string[] = [];
  const owner = createArtifactActionOwner({
    getRenderState: () => publication,
    getRuntimeState: () => readyRuntime(),
    io: recordingIo(calls),
  });

  await owner({
    action: "copy-ascii",
    publicationId: publication.snapshot.publicationId,
  });
  await owner({
    action: "download-ascii",
    publicationId: publication.snapshot.publicationId,
  });

  assert.deepEqual(calls, [
    "copy-ascii:ascii-ascii-only",
    "download-ascii:ascii-ascii-only:merman-diagram",
  ]);
});

test("rejects stale, missing, and updating publications before I/O", async () => {
  const publication = completedPublication("current");
  const currentId = publication.snapshot.publicationId;
  const staleId = publicationId(2);
  const calls: string[] = [];
  let state: RenderCoordinatorState = publication;
  const owner = createArtifactActionOwner({
    getRenderState: () => state,
    getRuntimeState: () => readyRuntime(),
    io: recordingIo(calls),
  });

  await assert.rejects(
    owner({ action: "copy-svg", engine: "merman", publicationId: staleId }),
    (error: unknown) =>
      error instanceof ArtifactActionError &&
      error.code === "publication-not-current"
  );
  state = Object.freeze({
    status: "updating",
    previous: publication,
    snapshot: completedPublication("next", staleId).snapshot,
  });
  await assert.rejects(
    owner({ action: "copy-svg", engine: "merman", publicationId: currentId }),
    (error: unknown) =>
      error instanceof ArtifactActionError &&
      error.code === "publication-not-current"
  );
  state = Object.freeze({ status: "empty" });
  await assert.rejects(
    owner({ action: "copy-svg", engine: "merman", publicationId: currentId })
  );
  assert.deepEqual(calls, []);
});

test("freezes an export target that does not retarget after a newer publication", (t) => {
  const unixMillis = Date.parse("2026-11-14T05:23:45.678Z");
  t.mock.timers.enable({ apis: ["Date"], now: unixMillis });
  t.mock.method(Date.prototype, "getTimezoneOffset", () => -345);
  const initial = completedPublication("first", publicationId(1), "auto");
  if (initial.status !== "success" || initial.mermaid === null) throw new Error("Expected fixture SVG pair");
  const metadata: SvgRenderMetadata = {
    version: 1, operation_id: "svg", media_type: "image/svg+xml",
    runtime_policy: "default", byte_length: initial.merman.artifact.svg.length,
    theme_outcome: { mode: "merman_native", preset_id: "studio", appearance: "light", notices: [] },
  };
  const first: CompletedRenderBatch = { ...initial, merman: { ...initial.merman, metadata } };
  let state: RenderCoordinatorState = first;
  const renderInputs: ConfiguredMermanOperationInput[] = [];
  const targetOwner = createExportTargetOwner({
    getRenderState: () => state,
    getRuntimeState: () =>
      readyRuntime((input) => {
        renderInputs.push(input);
        return renderedSvg("frozen-raster", input.svgProfile);
      }),
  });
  const target = targetOwner.freeze({
    engine: "merman",
    publicationId: first.snapshot.publicationId,
  });
  const mermaidTarget = targetOwner.freeze({
    engine: "mermaid",
    publicationId: first.snapshot.publicationId,
  });

  t.mock.timers.tick(86_400_000);
  state = completedPublication("second", publicationId(2));
  assert.equal(label(target.svgArtifact.svg), "merman");
  assert.equal(label(mermaidTarget.svgArtifact.svg), "mermaid");
  assert.equal(target.publicationId, first.snapshot.publicationId);
  assert.equal(target.appearance, "light");
  assert.equal(target.svgPipeline, first.snapshot.operation.svgPipeline);
  assert.equal(mermaidTarget.appearance, null);
  assert.equal(mermaidTarget.svgPipeline, null);
  assert.equal(label(targetOwner.rasterArtifact(target).svg), "frozen-raster");
  assert.equal(label(targetOwner.rasterArtifact(target).svg), "frozen-raster");
  assert.equal(renderInputs.length, 1);
  assert.deepEqual(renderInputs[0]?.bindingOptions.svg, {
    profile: "auto",
    pipeline: "resvg-safe",
  });
  assert.equal(renderInputs[0].bindingOptions.fixed_unix_millis, unixMillis);
  assert.equal(renderInputs[0].bindingOptions.fixed_local_offset_minutes, 345);
  assert.equal(
    targetOwner.rasterArtifact(mermaidTarget),
    mermaidTarget.svgArtifact,
  );

  assert.throws(() =>
    targetOwner.freeze({
      engine: "mermaid",
      publicationId: first.snapshot.publicationId,
    }),
  );
});

test("preserves structured Resvg render failures", () => {
  const publication = completedPublication("failure");
  const owner = createExportTargetOwner({
    getRenderState: () => publication,
    getRuntimeState: () =>
      readyRuntime(() => ({
        artifact: null,
        error: Object.freeze({
          summary: "Resvg projection failed.",
          detail: '{"code":"MERMAN_RESVG"}',
        }),
        renderTime: 0,
        stage: "render",
        status: "failure",
      })),
  });
  const target = owner.freeze({
    engine: "merman",
    publicationId: publication.snapshot.publicationId,
  });

  assert.throws(
    () => owner.rasterArtifact(target),
    (error: unknown) => {
      assert.ok(error instanceof ArtifactActionError);
      assert.equal(error.code, "svg-render-failed");
      assert.equal(error.stage, "render");
      assert.match(error.detail ?? "", /MERMAN_RESVG/);
      return true;
    },
  );
});

function completedPublication(
  key: string,
  id: RenderPublicationId = publicationId(1),
  svgProfile: WorkspaceSnapshot["svgProfile"] = "parity",
): CompletedRenderBatch {
  const operation = freezeRenderOperation({
    asciiEnabled: true,
    compareEnabled: true,
    diagnosticsEnabled: false,
    layoutEnvironment: { containerWidth: 800, containerHeight: 600 },
    versions: { merman: "test-merman", mermaid: MERMAID_JS_VERSION },
    viewport: { width: 800, height: 600 },
    workspace: { ...workspace(key), svgProfile },
  });
  return Object.freeze({
    detection: Object.freeze({
      status: "available",
      validity: "valid",
      diagramType: "flowchart",
      syntaxId: "flowchart-v2",
      effectiveLayoutId: "dagre",
    }),
    diagnostics: null,
    ascii: Object.freeze({
      artifact: `ascii-${key}`,
      status: "success",
    }),
    publishedAt: 1,
    snapshot: Object.freeze({ operation, publicationId: id }),
    status: "success",
    merman: Object.freeze({
      ...renderedSvg("merman", svgProfile),
      engine: "merman",
      presentedAt: null,
    }),
    mermaid: Object.freeze({
      artifact: projectNavigableInlineSvg(svg("mermaid")),
      materializedTheme: "default",
      engine: "mermaid",
      prepareTimeMs: 1,
      presentationTimeMs: 1,
      presentedAt: null,
      renderTimeMs: 1,
      status: "success",
      version: MERMAID_JS_VERSION,
    }),
  });
}

function workspace(code: string): WorkspaceSnapshot {
  return {
    ...DEFAULT_WORKSPACE_SNAPSHOT,
    code,
    mermaidConfig: "{}",
  };
}

function renderedSvg(label: string, requestedSvgProfile: WorkspaceSnapshot["svgProfile"]) {
  const output = svg(label);
  return {
    artifact: projectNavigableInlineSvg(output),
    error: null,
    metadata: null,
    status: "success",
    telemetry: {
      compatibility: "mermaid-13", preferShoal: "auto", effectiveSvgProfile: "parity",
      requestedSvgProfile, svgBytes: Buffer.byteLength(output), renderMs: 1,
    },
  } as const;
}

function publicationId(value: number): RenderPublicationId {
  return value as RenderPublicationId;
}

function readyRuntime(
  render: MermanDomainFacade["render"] = (input) => renderedSvg(input.source, input.svgProfile),
  renderAscii: MermanDomainFacade["renderAscii"] = () => ({
    ascii: "ascii",
    error: null,
    status: "success",
  }),
  packageVersion = "test-merman",
): MermanRuntimeState {
  return {
    status: "ready",
    suspended: false,
    facade: {
      packageVersion,
      render,
      renderAscii,
      renderDrawListBinary: () => ({
        bytes: new Uint8Array([0x4d, 0x44, 0x4c, 0x42]),
        renderMs: 0.5,
        error: null,
        status: "success" as const,
      }),
      renderDrawListJson: () => ({
        json: '{"schemaVersion":1}',
        renderMs: 0.5,
        error: null,
        status: "success" as const,
      }),
    } as unknown as MermanDomainFacade,
  };
}

function recordingIo(calls: string[]): ArtifactActionIo {
  return {
    async copyAscii(ascii) {
      calls.push(`copy-ascii:${ascii}`);
    },
    async copySvg(artifact) {
      calls.push(`copy-svg:${label(artifact.svg)}`);
    },
    downloadAscii(ascii, filename) {
      calls.push(`download-ascii:${ascii}:${filename}`);
    },
    downloadDrawListBinary(bytes, filename) {
      calls.push(`download-drawlist-binary:${bytes.byteLength}:${filename}`);
    },
    downloadDrawListJson(json, filename) {
      calls.push(`download-drawlist-json:${json}:${filename}`);
    },
  };
}

function label(value: string): string {
  return /<text>([^<]+)<\/text>/.exec(value)?.[1] ?? "unknown";
}

function svg(value: string): string {
  return `<svg xmlns="http://www.w3.org/2000/svg"><text>${value}</text></svg>`;
}
