import type {
  MermanAsciiResult,
  MermanDomainFacade,
  MermanDrawListBinaryResult,
  MermanDrawListJsonResult,
  MermanRuntimeState,
  PlaygroundAsciiRenderOptions,
} from "./merman-core.ts";
import type { ThemeAppearance } from "@mermanjs/web";
import { projectError, type ErrorProjection } from "./error-projection.ts";
import {
  renderOperationWithSvgPipeline,
  matchesWorkspaceRender,
  type FrozenRenderOperation,
} from "./merman-operation-input.ts";
import {
  isCompletedRenderState,
  type CompletedRenderBatch,
  type MermaidRenderSuccess,
  type MermanRenderSuccess,
  type RenderCoordinatorState,
  type RenderPublicationId,
} from "./render-coordinator.ts";
import {
  assertNavigableInlineSvgArtifact,
  type NavigableInlineSvg,
} from "./render-artifact.ts";
import type { WorkspaceSnapshot } from "../lib/workspace-snapshot.ts";

export type ArtifactEngine = "merman" | "mermaid";

const FROZEN_EXPORT_TARGET: unique symbol = Symbol("FrozenExportTarget");

export interface FrozenExportTarget {
  readonly [FROZEN_EXPORT_TARGET]: true;
  readonly engine: ArtifactEngine;
  readonly filename: string;
  readonly publicationId: RenderPublicationId;
  readonly svgArtifact: NavigableInlineSvg;
  readonly unavailableThemePresetId: string | null;
  readonly svgPipeline: FrozenRenderOperation["svgPipeline"] | null;
  readonly appearance: ThemeAppearance | null;
}

export interface FreezeExportTargetCommand {
  readonly engine: ArtifactEngine;
  readonly publicationId: RenderPublicationId;
}

export interface ExportTargetOwner {
  freeze(command: FreezeExportTargetCommand): FrozenExportTarget;
  rasterArtifact(target: FrozenExportTarget): NavigableInlineSvg;
}

interface MermaidRasterAuthority {
  readonly kind: "artifact";
  readonly artifact: NavigableInlineSvg;
}

interface MermanRasterAuthority {
  readonly kind: "merman-operation";
  readonly operation: FrozenRenderOperation;
  readonly runtimeState: MermanRuntimeState;
  artifact?: NavigableInlineSvg;
}

type RasterAuthority = MermaidRasterAuthority | MermanRasterAuthority;

interface ArtifactActionBase {
  readonly publicationId: RenderPublicationId;
}

export type ArtifactActionCommand =
  | (ArtifactActionBase & {
      readonly action: "copy-ascii" | "download-ascii";
      readonly asciiOptions?: PlaygroundAsciiRenderOptions;
    })
  | (ArtifactActionBase & {
      readonly action: "download-drawlist-json" | "download-drawlist-binary";
      readonly expandMarkers?: boolean;
    })
  | (ArtifactActionBase & {
      readonly action: "copy-svg";
      readonly engine: ArtifactEngine;
    });

export interface ArtifactActionOwner {
  (command: ArtifactActionCommand): Promise<void>;
}

export interface ArtifactActionIo {
  copyAscii(ascii: string): Promise<void>;
  copySvg(artifact: NavigableInlineSvg): Promise<void>;
  downloadAscii(ascii: string, filename: string): void;
  downloadDrawListJson?(json: string, filename: string): void;
  downloadDrawListBinary?(bytes: Uint8Array, filename: string): void;
}

export interface ArtifactActionDependencies {
  readonly getRenderState: () => RenderCoordinatorState;
  readonly getRuntimeState: () => MermanRuntimeState;
  readonly getWorkspace?: () => WorkspaceSnapshot;
  readonly getHostAppearance?: () => ThemeAppearance;
  readonly io: ArtifactActionIo;
}

export interface ExportTargetDependencies {
  readonly getRenderState: () => RenderCoordinatorState;
  readonly getRuntimeState: () => MermanRuntimeState;
  readonly getWorkspace?: () => WorkspaceSnapshot;
  readonly getHostAppearance?: () => ThemeAppearance;
}

export function createExportTargetOwner({
  getRenderState,
  getRuntimeState,
  getWorkspace,
  getHostAppearance,
}: ExportTargetDependencies): ExportTargetOwner {
  const authorities = new WeakMap<object, RasterAuthority>();

  return Object.freeze({
    freeze(command: FreezeExportTargetCommand): FrozenExportTarget {
      const publication = currentPublication(
        getRenderState(),
        command.publicationId,
      );
      assertCurrentWorkspacePublication(publication, getWorkspace?.(), getHostAppearance?.());
      const svgArtifact = currentSvg(publication, command.engine);
      const target = Object.freeze({
        [FROZEN_EXPORT_TARGET]: true as const,
        engine: command.engine,
        filename: `${command.engine}-diagram`,
        publicationId: command.publicationId,
        svgArtifact,
        unavailableThemePresetId: command.engine === "merman" ? publication.snapshot.operation.unavailableThemePresetId : null,
        svgPipeline: command.engine === "merman" ? publication.snapshot.operation.svgPipeline : null,
        appearance: command.engine === "merman" ? successfulMermanArtifact(publication).metadata?.theme_outcome?.appearance ?? null : null,
      });
      authorities.set(
        target,
        command.engine === "mermaid"
          ? { kind: "artifact", artifact: svgArtifact }
          : {
              kind: "merman-operation",
              operation: publication.snapshot.operation,
              runtimeState: getRuntimeState(),
            },
      );
      return target;
    },

    rasterArtifact(target: FrozenExportTarget): NavigableInlineSvg {
      const authority = authorities.get(target);
      if (!authority) {
        throw actionError(
          "invalid-command",
          "The export target does not belong to this owner.",
        );
      }
      if (authority.kind === "artifact") return authority.artifact;
      if (authority.artifact) return authority.artifact;

      const runtimeState = authority.runtimeState;
      if (runtimeState.status !== "ready") {
        throw actionError(
          "runtime-unavailable",
          "Merman runtime was unavailable when this export target was opened.",
        );
      }
      if (
        runtimeState.facade.packageVersion !==
        authority.operation.versions.merman
      ) {
        throw actionError(
          "runtime-version-mismatch",
          "The Merman runtime did not match this export target.",
        );
      }
      authority.artifact = renderMermanRasterArtifact(
        runtimeState.facade,
        authority.operation,
      );
      return authority.artifact;
    },
  });
}

export type ArtifactActionErrorCode =
  | "ascii-render-failed"
  | "artifact-unavailable"
  | "drawlist-render-failed"
  | "invalid-command"
  | "publication-not-current"
  | "runtime-unavailable"
  | "runtime-version-mismatch"
  | "svg-render-failed";

export class ArtifactActionError extends Error {
  readonly code: ArtifactActionErrorCode;
  readonly detail: string | null;
  readonly projection: ErrorProjection;
  readonly stage: string | null;

  constructor(
    code: ArtifactActionErrorCode,
    projection: ErrorProjection,
    stage: string | null = null
  ) {
    super(projection.summary);
    this.name = "ArtifactActionError";
    this.code = code;
    this.detail = projection.detail;
    this.projection = projection;
    this.stage = stage;
  }
}

type FrozenActionPlan =
  | { readonly action: "copy-ascii"; readonly ascii: string }
  | {
      readonly action: "download-ascii";
      readonly ascii: string;
      readonly filename: string;
    }
  | {
      readonly action: "download-drawlist-json";
      readonly json: string;
      readonly filename: string;
    }
  | {
      readonly action: "download-drawlist-binary";
      readonly bytes: Uint8Array;
      readonly filename: string;
    }
  | { readonly action: "copy-svg"; readonly artifact: NavigableInlineSvg };

export function createArtifactActionOwner({
  getRenderState,
  getRuntimeState,
  getWorkspace,
  getHostAppearance,
  io,
}: ArtifactActionDependencies): ArtifactActionOwner {
  return async (command: ArtifactActionCommand): Promise<void> => {
    const publication = currentPublication(getRenderState(), command.publicationId);
    assertCurrentWorkspacePublication(publication, getWorkspace?.(), getHostAppearance?.());
    const plan = freezeActionPlan(command, publication, getRuntimeState);
    switch (plan.action) {
      case "copy-ascii":
        await io.copyAscii(plan.ascii);
        return;
      case "copy-svg":
        await io.copySvg(plan.artifact);
        return;
      case "download-ascii":
        io.downloadAscii(plan.ascii, plan.filename);
        return;
      case "download-drawlist-json":
        if (!io.downloadDrawListJson) {
          throw actionError("artifact-unavailable", "DrawList JSON download is unavailable.");
        }
        io.downloadDrawListJson(plan.json, plan.filename);
        return;
      case "download-drawlist-binary":
        if (!io.downloadDrawListBinary) {
          throw actionError("artifact-unavailable", "DrawList binary download is unavailable.");
        }
        io.downloadDrawListBinary(plan.bytes, plan.filename);
        return;
    }
  };
}

function freezeActionPlan(
  command: ArtifactActionCommand,
  publication: CompletedRenderBatch,
  getRuntimeState: () => MermanRuntimeState,
): FrozenActionPlan {
  if (command.action === "copy-ascii") {
    return Object.freeze({
      action: command.action,
      ascii: currentAscii(publication, command.asciiOptions, getRuntimeState),
    });
  }
  if (command.action === "download-ascii") {
    return Object.freeze({
      action: command.action,
      ascii: currentAscii(publication, command.asciiOptions, getRuntimeState),
      filename: "merman-diagram",
    });
  }
  if (command.action === "download-drawlist-json") {
    return Object.freeze({
      action: command.action,
      json: currentDrawListJson(publication, command.expandMarkers ?? false, getRuntimeState),
      filename: "merman-diagram",
    });
  }
  if (command.action === "download-drawlist-binary") {
    return Object.freeze({
      action: command.action,
      bytes: currentDrawListBinary(publication, command.expandMarkers ?? true, getRuntimeState),
      filename: "merman-diagram",
    });
  }
  if (command.action === "copy-svg") {
    return Object.freeze({
      action: command.action,
      artifact: currentSvg(publication, command.engine),
    });
  }
  throw actionError("invalid-command", "Unsupported artifact action.");
}

function currentPublication(
  state: RenderCoordinatorState,
  publicationId: RenderPublicationId
): CompletedRenderBatch {
  if (
    !isCompletedRenderState(state) ||
    state.snapshot.publicationId !== publicationId
  ) {
    throw actionError(
      "publication-not-current",
      "The selected render publication is no longer current."
    );
  }
  return state;
}

function currentAscii(
  publication: CompletedRenderBatch,
  options: PlaygroundAsciiRenderOptions | undefined,
  getRuntimeState: () => MermanRuntimeState,
): string {
  const ascii = publication.ascii;
  if (ascii?.status === "unsupported" || ascii?.status === "unavailable") {
    throw actionError("artifact-unavailable", "ASCII artifact is unavailable.");
  }
  if (!options && ascii) {
    if (ascii.status === "success") return ascii.artifact;
    throw new ArtifactActionError("ascii-render-failed", ascii.error, "render");
  }

  const runtimeState = getRuntimeState();
  if (runtimeState.status !== "ready") {
    throw actionError(
      "runtime-unavailable",
      "Merman runtime is unavailable for ASCII rendering.",
    );
  }
  if (
    runtimeState.facade.packageVersion !==
    publication.snapshot.operation.versions.merman
  ) {
    throw actionError(
      "runtime-version-mismatch",
      "The Merman runtime does not match this publication.",
    );
  }

  const result = renderAsciiArtifact(runtimeState.facade, publication.snapshot.operation, options);
  if (result.status === "failure") {
    throw new ArtifactActionError("ascii-render-failed", result.error, "render");
  }
  return result.ascii;
}

const renderedAscii = new WeakMap<FrozenRenderOperation, {
  readonly packageVersion: string;
  readonly optionsKey: string;
  readonly result: MermanAsciiResult;
}>();

export function renderAsciiArtifact(
  facade: MermanDomainFacade,
  operation: FrozenRenderOperation,
  options?: PlaygroundAsciiRenderOptions,
): MermanAsciiResult {
  const optionsKey = JSON.stringify(options ?? {});
  const cached = renderedAscii.get(operation);
  if (cached?.packageVersion === facade.packageVersion && cached.optionsKey === optionsKey) {
    return cached.result;
  }
  try {
    const result = facade.renderAscii(operation, options);
    if (result.status === "success") {
      renderedAscii.set(operation, { packageVersion: facade.packageVersion, optionsKey, result });
    }
    return result;
  } catch (error) {
    return { status: "failure", ascii: null, error: projectError(error) };
  }
}

const renderedDrawListBinary = new WeakMap<FrozenRenderOperation, {
  readonly packageVersion: string;
  readonly expandMarkers: boolean;
  readonly result: MermanDrawListBinaryResult;
}>();

const renderedDrawListJson = new WeakMap<FrozenRenderOperation, {
  readonly packageVersion: string;
  readonly expandMarkers: boolean;
  readonly result: MermanDrawListJsonResult;
}>();

function requireMatchingFacade(
  publication: CompletedRenderBatch,
  getRuntimeState: () => MermanRuntimeState,
  purpose: string,
): MermanDomainFacade {
  const runtimeState = getRuntimeState();
  if (runtimeState.status !== "ready") {
    throw actionError(
      "runtime-unavailable",
      `Merman runtime is unavailable for ${purpose}.`,
    );
  }
  if (
    runtimeState.facade.packageVersion !==
    publication.snapshot.operation.versions.merman
  ) {
    throw actionError(
      "runtime-version-mismatch",
      "The Merman runtime does not match this publication.",
    );
  }
  return runtimeState.facade;
}

function currentDrawListBinary(
  publication: CompletedRenderBatch,
  expandMarkers: boolean,
  getRuntimeState: () => MermanRuntimeState,
): Uint8Array {
  const facade = requireMatchingFacade(publication, getRuntimeState, "DrawList binary rendering");
  const result = renderDrawListBinaryArtifact(facade, publication.snapshot.operation, expandMarkers);
  if (result.status === "failure") {
    throw new ArtifactActionError("drawlist-render-failed", result.error, "render");
  }
  return result.bytes;
}

function currentDrawListJson(
  publication: CompletedRenderBatch,
  expandMarkers: boolean,
  getRuntimeState: () => MermanRuntimeState,
): string {
  const facade = requireMatchingFacade(publication, getRuntimeState, "DrawList JSON rendering");
  const result = renderDrawListJsonArtifact(facade, publication.snapshot.operation, expandMarkers);
  if (result.status === "failure") {
    throw new ArtifactActionError("drawlist-render-failed", result.error, "render");
  }
  return result.json;
}

export function renderDrawListBinaryArtifact(
  facade: MermanDomainFacade,
  operation: FrozenRenderOperation,
  expandMarkers = true,
): MermanDrawListBinaryResult {
  const cached = renderedDrawListBinary.get(operation);
  if (cached?.packageVersion === facade.packageVersion && cached.expandMarkers === expandMarkers) {
    return cached.result;
  }
  if (!facade.renderDrawListBinary) {
    return {
      status: "failure",
      bytes: null,
      error: projectError(new Error("This Merman runtime does not support DrawListBin output.")),
    };
  }
  try {
    const result = facade.renderDrawListBinary(operation, { expandMarkers });
    if (result.status === "success") {
      renderedDrawListBinary.set(operation, {
        packageVersion: facade.packageVersion,
        expandMarkers,
        result,
      });
    }
    return result;
  } catch (error) {
    return { status: "failure", bytes: null, error: projectError(error) };
  }
}

export function renderDrawListJsonArtifact(
  facade: MermanDomainFacade,
  operation: FrozenRenderOperation,
  expandMarkers = false,
): MermanDrawListJsonResult {
  const cached = renderedDrawListJson.get(operation);
  if (cached?.packageVersion === facade.packageVersion && cached.expandMarkers === expandMarkers) {
    return cached.result;
  }
  if (!facade.renderDrawListJson) {
    return {
      status: "failure",
      json: null,
      error: projectError(new Error("This Merman runtime does not support DrawList JSON output.")),
    };
  }
  try {
    const result = facade.renderDrawListJson(operation, { expandMarkers });
    if (result.status === "success") {
      renderedDrawListJson.set(operation, {
        packageVersion: facade.packageVersion,
        expandMarkers,
        result,
      });
    }
    return result;
  } catch (error) {
    return { status: "failure", json: null, error: projectError(error) };
  }
}

function currentSvg(
  publication: CompletedRenderBatch,
  engine: ArtifactEngine
): NavigableInlineSvg {
  return engine === "merman"
    ? successfulMermanArtifact(publication).artifact
    : successfulMermaidArtifact(publication).artifact;
}

function renderMermanRasterArtifact(
  facade: MermanDomainFacade,
  operation: FrozenRenderOperation,
): NavigableInlineSvg {
  let result;
  try {
    result = facade.render(
      renderOperationWithSvgPipeline(operation, "resvg-safe"),
    );
  } catch (error) {
    throw new ArtifactActionError(
      "svg-render-failed",
      projectError(error),
      "render"
    );
  }
  if (result.status === "failure") {
    throw new ArtifactActionError(
      "svg-render-failed",
      projectError(result.error),
      result.stage
    );
  }
  try {
    assertNavigableInlineSvgArtifact(result.artifact);
  } catch (error) {
    throw new ArtifactActionError(
      "svg-render-failed",
      projectError(error),
      "svg-validation"
    );
  }
  return result.artifact;
}

function successfulMermanArtifact(
  publication: CompletedRenderBatch
): MermanRenderSuccess {
  if (publication.merman.status !== "success") {
    throw actionError("artifact-unavailable", "Merman artifact is unavailable.");
  }
  return publication.merman;
}

function successfulMermaidArtifact(
  publication: CompletedRenderBatch
): MermaidRenderSuccess {
  if (!publication.mermaid || publication.mermaid.status !== "success") {
    throw actionError("artifact-unavailable", "Mermaid artifact is unavailable.");
  }
  return publication.mermaid;
}

function actionError(
  code: ArtifactActionErrorCode,
  message: string
): ArtifactActionError {
  return new ArtifactActionError(code, projectError(message));
}

function assertCurrentWorkspacePublication(publication: CompletedRenderBatch, workspace: WorkspaceSnapshot | undefined, hostAppearance?: ThemeAppearance): void {
  if (!workspace) return;
  if (!matchesWorkspaceRender(publication.snapshot.operation, workspace, hostAppearance)) {
    throw actionError("publication-not-current", "Wait for the current workspace preview before exporting.");
  }
}
