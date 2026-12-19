import { createStore, type StoreApi } from "zustand/vanilla";
import {
  UNAVAILABLE_DIAGRAM_DETECTION,
  type DiagramDetectionFacts,
  type DiagramType,
  type ShoalLayoutFrame,
  type SvgRenderMetadata,
} from "@mermanjs/web";
import type { ThemeAppearance, ThemeCatalog } from "@mermanjs/web";

import type {
  MermanDomainFacade,
  MermanRenderFailureStage,
  MermanSvgTelemetry,
} from "./merman-core.ts";
import type { MermaidCanvasTone } from "../lib/mermaid-canvas-tone.ts";
import {
  freezeRenderOperation,
  matchesWorkspaceRender,
  previewRenderWithShoalFitWidth,
  previewRenderWithShoalFrame,
  type ConfiguredMermanOperationInput,
  type FreezeRenderOperationInput,
  type FrozenRenderOperation,
} from "./merman-operation-input.ts";
import type { WorkspaceSnapshot } from "../lib/workspace-snapshot.ts";
import { resolveThemeSelection } from "../lib/theme-appearance.ts";
import { MERMAID_JS_VERSION } from "./mermaid-requirements.ts";
import { mermaidExternalRequirementsFor } from "./mermaid-requirements.ts";
import type {
  MermaidRealmController,
  MermaidRealmRenderResult,
  MermaidRealmRenderSuccess,
} from "./mermaid-realm-controller.ts";
import type { CompareFailureStage } from "./realm/channel-protocol.ts";
import { isPositiveCssWidth, type CapturedRenderViewport } from "./render-viewport.ts";
import { projectError, type ErrorProjection } from "./error-projection.ts";
import { isAsciiSupported } from "../lib/ascii-support.ts";
import {
  assertNavigableInlineSvgArtifact,
  type NavigableInlineSvg,
} from "./render-artifact.ts";

export interface RenderCoordinatorInput {
  readonly documentRevision: number;
  readonly facade: MermanDomainFacade | null;
  readonly renderViewport: Readonly<CapturedRenderViewport>;
  readonly workspace: Readonly<WorkspaceSnapshot>;
  readonly shoalPreviewWidth?: number | null;
  readonly hostAppearance?: ThemeAppearance;
}

export interface FrozenRenderSnapshot {
  readonly operation: FrozenRenderOperation;
  readonly publicationId: RenderPublicationId;
  readonly supportsShoalFitWidth?: true;
}

export interface ScheduledRenderSnapshot {
  readonly publicationId: RenderPublicationId;
}

declare const RENDER_PUBLICATION_ID: unique symbol;
export type RenderPublicationId = number & {
  readonly [RENDER_PUBLICATION_ID]: "RenderPublicationId";
};

export interface MermanRenderSuccess {
  readonly artifact: NavigableInlineSvg;
  readonly canvasTone?: MermaidCanvasTone;
  readonly metadata: SvgRenderMetadata | null;
  readonly engine: "merman";
  readonly presentedAt: number | null;
  readonly telemetry: MermanSvgTelemetry;
  readonly status: "success";
}

export interface MermaidRenderSuccess extends MermaidRealmRenderSuccess {
  readonly engine: "mermaid";
  readonly presentedAt: number | null;
}

export interface MermanRenderFailure {
  readonly detail: string | null;
  readonly engine: "merman";
  readonly message: string;
  readonly stage: MermanRenderFailureStage;
  readonly status: "failure";
}

export interface MermaidRenderFailure {
  readonly detail: string | null;
  readonly engine: "mermaid";
  readonly message: string;
  readonly stage: CompareFailureStage;
  readonly status: "failure";
}

export type EngineRenderFailure = MermanRenderFailure | MermaidRenderFailure;

export interface DiagnosticArtifact {
  readonly elapsedMs: number | null;
  readonly error: string | null;
  readonly errorDetail: string | null;
  readonly json: string | null;
}

export interface RenderDiagnostics {
  readonly layout: DiagnosticArtifact;
  readonly parse: DiagnosticArtifact;
}

export type MermanBatchResult = MermanRenderSuccess | MermanRenderFailure;
export type MermaidBatchResult = MermaidRenderSuccess | MermaidRenderFailure;

export type MermanAsciiBatchResult =
  | {
      readonly artifact: string;
      readonly status: "success";
    }
  | {
      readonly error: ErrorProjection;
      readonly status: "failure";
    }
  | {
      readonly diagramType: DiagramType;
      readonly status: "unsupported";
    }
  | {
      readonly reason: "diagram-detection-unavailable";
      readonly status: "unavailable";
    };

interface CompletedBatchBase {
  readonly ascii: MermanAsciiBatchResult | null;
  readonly detection: DiagramDetectionFacts;
  readonly diagnostics: RenderDiagnostics | null;
  readonly publishedAt: number;
  readonly snapshot: FrozenRenderSnapshot;
}

export type RenderSuccessState = CompletedBatchBase &
  (
    | {
        readonly status: "success";
        readonly merman: MermanRenderSuccess;
        readonly mermaid: null;
      }
    | {
        readonly status: "success";
        readonly merman: MermanRenderSuccess;
        readonly mermaid: MermaidRenderSuccess;
      }
  );

export type RenderPartialState = CompletedBatchBase &
  (
    | {
        readonly status: "partial";
        readonly merman: MermanRenderSuccess;
        readonly mermaid: MermaidRenderFailure;
      }
    | {
        readonly status: "partial";
        readonly merman: MermanRenderFailure;
        readonly mermaid: MermaidRenderSuccess;
      }
  );

export type RenderFailedState = CompletedBatchBase &
  (
    | {
        readonly status: "failed";
        readonly merman: MermanRenderFailure;
        readonly mermaid: null;
      }
    | {
        readonly status: "failed";
        readonly merman: MermanRenderFailure;
        readonly mermaid: MermaidRenderFailure;
      }
  );

export type CompletedRenderBatch =
  | RenderSuccessState
  | RenderPartialState
  | RenderFailedState;

export type RenderCoordinatorState =
  | { readonly status: "empty" }
  | {
      readonly status: "pending";
      readonly snapshot: ScheduledRenderSnapshot;
    }
  | {
      readonly status: "updating";
      readonly previous: CompletedRenderBatch;
      readonly snapshot: ScheduledRenderSnapshot;
    }
  | CompletedRenderBatch;

export interface RenderCoordinator {
  readonly store: Pick<
    StoreApi<RenderCoordinatorState>,
    "getInitialState" | "getState" | "subscribe"
  >;
  dispose(): void;
  markPresented(
    publicationId: RenderPublicationId,
    engine: "merman" | "mermaid",
    at: number,
  ): void;
  pause(): Promise<() => void>;
  refresh(): void;
  resume(): void;
  setEnabled(enabled: boolean): void;
  setFeatures(features: RenderFeatures): void;
  setInput(input: RenderCoordinatorInput): void;
  suspend(): void;
}

export interface RenderFeatures {
  readonly asciiEnabled: boolean;
  readonly compareEnabled: boolean;
  readonly diagnosticsEnabled: boolean;
}

export interface RenderCoordinatorOptions {
  readonly compare: MermaidRealmController;
  readonly debounceMs?: number;
  readonly freezeOperation?: (
    input: FreezeRenderOperationInput,
  ) => FrozenRenderOperation;
  readonly now?: () => number;
}

interface ScheduledRequest {
  readonly facade: MermanDomainFacade;
  readonly operationInput: FreezeRenderOperationInput;
  readonly publicationId: RenderPublicationId;
  readonly runAt: number;
  readonly shoalPreviewWidth: number | null;
}

interface ActiveRequest {
  readonly facade: MermanDomainFacade;
  readonly shoalPreviewWidth: number | null;
  readonly snapshot: FrozenRenderSnapshot;
}

const EMPTY_STATE: RenderCoordinatorState = Object.freeze({
  status: "empty",
});
export function createRenderCoordinator({
  compare,
  debounceMs = 300,
  freezeOperation = freezeRenderOperation,
  now = () => performance.now(),
}: RenderCoordinatorOptions): RenderCoordinator {
  const store = createStore<RenderCoordinatorState>(() => EMPTY_STATE);
  let disposed = false;
  let enabled = true;
  let suspended = false;
  let pauseCount = 0;
  let asciiEnabled = false;
  let compareEnabled = false;
  let diagnosticsEnabled = false;
  let requestSequence = 0;
  let currentInput: RenderCoordinatorInput | null = null;
  let renderRequiredWhenEnabled = false;
  let latest: ScheduledRequest | null = null;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let active: Promise<void> | null = null;
  let activeRequest: ActiveRequest | null = null;
  let shoalPreview: { readonly diagramType: DiagramType; readonly frame: ShoalLayoutFrame } | null = null;
  let themeCatalogCache: {
    facade: MermanDomainFacade;
    catalog: ThemeCatalog | null;
  } | null = null;

  const replaceState = (state: RenderCoordinatorState) => {
    store.setState(state, true);
  };
  const clearTimer = () => {
    if (timer === null) return;
    clearTimeout(timer);
    timer = null;
  };
  const previousCompleted = (): CompletedRenderBatch | null => {
    const state = store.getState();
    if (isCompletedRenderState(state)) return state;
    return state.status === "updating" ? state.previous : null;
  };
  const cancelActiveCompare = (): boolean => {
    if (activeRequest?.snapshot.operation.compareEnabled) {
      activeRequest = null;
      compare.reset();
      return true;
    }
    return false;
  };

  const scheduleCurrent = (force: boolean, immediate = false) => {
    if (disposed || !enabled || !currentInput) return;
    const { facade, renderViewport, workspace, shoalPreviewWidth = null, hostAppearance } = currentInput;
    if (!facade || !workspace.code.trim()) {
      cancelActiveCompare();
      requestSequence += 1;
      latest = null;
      clearTimer();
      replaceState(EMPTY_STATE);
      return;
    }
    if ((workspace.themePresetId !== null || workspace.themeDocumentJson !== null) && themeCatalogCache?.facade !== facade) {
      let catalog: ThemeCatalog | null = null;
      try { catalog = facade.themeCatalog(); } catch { /* Mermaid parity can render without theme discovery. */ }
      themeCatalogCache = { facade, catalog };
    }
    const operationInput = freezeScheduledOperationInput({
      asciiEnabled,
      compareEnabled,
      diagnosticsEnabled,
      layoutEnvironment: renderViewport.layoutEnvironment,
      versions: {
        merman: facade.packageVersion,
        mermaid: MERMAID_JS_VERSION,
      },
      viewport: compareEnabled ? renderViewport.viewport : null,
      workspace,
      hostAppearance,
      themeCatalog: themeCatalogCache?.facade === facade ? themeCatalogCache.catalog : null,
    });
    if (
      !force &&
      latest !== null &&
      sameScheduledOperationInput(latest.operationInput, operationInput) &&
      latest.shoalPreviewWidth === shoalPreviewWidth &&
      latest.facade === facade
    ) {
      return;
    }

    cancelActiveCompare();
    requestSequence += 1;
    const publicationId = requestSequence as RenderPublicationId;
    const snapshot: ScheduledRenderSnapshot = Object.freeze({
      publicationId,
    });
    latest = {
      facade,
      operationInput,
      publicationId,
      runAt: now() + (immediate ? 0 : debounceMs),
      shoalPreviewWidth,
    };
    const previous = previousCompleted();
    replaceState(
      previous
        ? {
            status: "updating",
            previous,
            snapshot,
          }
        : { status: "pending", snapshot },
    );
    scheduleLatest();
  };

  const scheduleLatest = (immediate = false) => {
    clearTimer();
    if (immediate && latest) {
      latest = { ...latest, runAt: now() };
    }
    if (
      disposed ||
      !enabled ||
      suspended ||
      pauseCount > 0 ||
      active ||
      !latest
    ) {
      return;
    }
    const remaining = Math.max(0, latest.runAt - now());
    timer = setTimeout(() => {
      timer = null;
      const request = latest;
      if (!request || disposed || !enabled || suspended || pauseCount > 0) {
        return;
      }
      const activeRequestForExecution: ActiveRequest = Object.freeze({
        facade: request.facade,
        shoalPreviewWidth: request.shoalPreviewWidth,
        snapshot: Object.freeze({
          operation: freezeOperation({
            ...request.operationInput,
          }),
          publicationId: request.publicationId,
        }),
      });
      activeRequest = activeRequestForExecution;
      const execution = execute(activeRequestForExecution)
        .then(({ completed, frame, plannedShoal }) => {
          if (
            !disposed &&
            enabled &&
            !suspended &&
            pauseCount === 0 &&
            latest?.publicationId === request.publicationId
          ) {
            const detection = completed.detection;
            if (detection.status === "available" && detection.validity === "valid") {
              if (plannedShoal === false || shoalPreview?.diagramType !== detection.diagramType) {
                shoalPreview = null;
              }
              if (frame !== undefined) {
                shoalPreview = { diagramType: detection.diagramType, frame };
              }
            }
            replaceState(completed);
          }
        })
        .finally(() => {
          if (active === execution) {
            active = null;
            activeRequest = null;
          }
          if (
            latest &&
            latest.publicationId !== request.publicationId
          ) {
            scheduleLatest();
          }
        });
      active = execution;
    }, remaining);
  };

  const execute = async (
    request: ActiveRequest,
  ): Promise<{ completed: CompletedRenderBatch; frame?: ShoalLayoutFrame; plannedShoal?: boolean }> => {
    const { facade, shoalPreviewWidth, snapshot } = request;
    const operation = snapshot.operation;
    const detection = detectDiagram(facade, operation);
    const externalRequirements = mermaidExternalRequirementsFor(detection);
    const comparePromise = renderCompare(
      compare,
      operation,
      externalRequirements,
    );
    const standalone = !operation.compareEnabled && !operation.diagnosticsEnabled && !operation.asciiEnabled &&
      detection.status === "available" && detection.validity === "valid";
    const limit = standalone ? shoalOptionsByteLimit(facade) : undefined;
    const plan = limit === undefined ? undefined : shoalPreviewPlan(facade, operation);
    const supportsFitWidth = plan?.supported_layout_adaptation_ids?.includes("fit-width") ?? false;
    const svgOperation = supportsFitWidth && shoalPreviewWidth !== null
      ? previewRenderWithShoalFitWidth(operation, shoalPreviewWidth)
      : operation;
    const previous = shoalPreview?.diagramType === detection.diagramType ? shoalPreview.frame : undefined;
    const preview = plan && limit !== undefined
      ? previewRenderWithShoalFrame(svgOperation, previous, limit)
      : svgOperation;
    const { merman, frame } = renderMerman(facade, preview, detection, preview !== svgOperation);
    const ascii = operation.asciiEnabled
      ? renderMermanAscii(facade, operation, detection)
      : null;
    const diagnostics = operation.diagnosticsEnabled
      ? collectDiagnostics(facade, operation, now)
      : null;
    const compareResult = await comparePromise;
    const mermaid = compareResult
      ? toMermaidBatchResult(compareResult, operation)
      : null;
    const evaluatedSnapshot = supportsFitWidth
      ? Object.freeze({ ...snapshot, supportsShoalFitWidth: true as const })
      : snapshot;
    return {
      ...(standalone ? { plannedShoal: plan !== undefined } : {}),
      completed: classifyBatch(evaluatedSnapshot, detection, diagnostics, merman, ascii, mermaid, now()),
      ...(frame === undefined ? {} : { frame }),
    };
  };

  const setInput = (input: RenderCoordinatorInput) => {
    const shoalPreviewWidth = isPositiveCssWidth(input.shoalPreviewWidth) ? input.shoalPreviewWidth : null;
    const identityChanged = currentInput?.documentRevision !== input.documentRevision ||
      currentInput?.facade !== input.facade;
    const previous = currentInput?.workspace;
    const layoutChanged = previous?.compatibility !== input.workspace.compatibility ||
      previous.preferShoal !== input.workspace.preferShoal;
    if (identityChanged || layoutChanged || currentInput?.shoalPreviewWidth !== shoalPreviewWidth) shoalPreview = null;
    currentInput = { ...input, shoalPreviewWidth };
    if (!enabled) {
      markCompletedInputStale();
      renderRequiredWhenEnabled = true;
      return;
    }
    const { workspace } = input;
    const themeChanged = previous && previous.code === workspace.code && previous.mermaidConfig === workspace.mermaidConfig &&
      (previous.themePresetId !== workspace.themePresetId || previous.themeDocumentJson !== workspace.themeDocumentJson ||
        previous.diagramTheme !== workspace.diagramTheme || (previous.themeAppearance ?? "default") !== (workspace.themeAppearance ?? "default"));
    scheduleCurrent(identityChanged, Boolean(themeChanged));
  };

  const markCompletedInputStale = () => {
    const state = store.getState();
    if (!isCompletedRenderState(state)) return;

    requestSequence += 1;
    const snapshot: ScheduledRenderSnapshot = Object.freeze({
      publicationId: requestSequence as RenderPublicationId,
    });
    replaceState({ status: "updating", previous: state, snapshot });
  };

  const setEnabled = (nextEnabled: boolean) => {
    if (disposed || enabled === nextEnabled) return;
    enabled = nextEnabled;
    if (enabled) {
      if (renderRequiredWhenEnabled) scheduleCurrent(true, true);
      renderRequiredWhenEnabled = false;
      return;
    }

    clearTimer();
    latest = null;
    if (!cancelActiveCompare()) compare.reset();
    const state = store.getState();
    renderRequiredWhenEnabled =
      state.status === "pending" || state.status === "updating";
    if (state.status === "pending") replaceState(EMPTY_STATE);
  };

  const activateAsciiFromCompleted = (): boolean => {
    const state = store.getState();
    if (
      !enabled ||
      !isCompletedRenderState(state) ||
      !latest ||
      latest.publicationId !== state.snapshot.publicationId ||
      active ||
      suspended ||
      pauseCount > 0 ||
      state.snapshot.operation.asciiEnabled
    ) {
      return false;
    }

    const publicationId = ++requestSequence as RenderPublicationId;
    const operation: FrozenRenderOperation = Object.freeze({
      ...state.snapshot.operation,
      asciiEnabled: true,
    });
    const snapshot: FrozenRenderSnapshot = Object.freeze({
      ...state.snapshot,
      operation,
      publicationId,
    });
    latest = {
      ...latest,
      operationInput: Object.freeze({
        ...latest.operationInput,
        asciiEnabled: true,
      }),
      publicationId,
    };
    replaceState({
      status: "updating",
      previous: state,
      snapshot: Object.freeze({ publicationId }),
    });
    const ascii = renderMermanAscii(latest.facade, operation, state.detection);
    replaceState(
      classifyBatch(
        snapshot,
        state.detection,
        state.diagnostics,
        state.merman,
        ascii,
        state.mermaid,
        now(),
      ),
    );
    return true;
  };

  const setFeatures = (features: RenderFeatures) => {
    const leavingCompare = compareEnabled && !features.compareEnabled;
    const activatingAsciiOnly =
      !asciiEnabled &&
      features.asciiEnabled &&
      compareEnabled === features.compareEnabled &&
      diagnosticsEnabled === features.diagnosticsEnabled;
    const shouldSchedule =
      compareEnabled !== features.compareEnabled ||
      diagnosticsEnabled !== features.diagnosticsEnabled ||
      (!asciiEnabled && features.asciiEnabled);
    if (
      asciiEnabled === features.asciiEnabled &&
      compareEnabled === features.compareEnabled &&
      diagnosticsEnabled === features.diagnosticsEnabled
    ) {
      return;
    }
    if (leavingCompare && !cancelActiveCompare()) compare.reset();
    asciiEnabled = features.asciiEnabled;
    compareEnabled = features.compareEnabled;
    diagnosticsEnabled = features.diagnosticsEnabled;
    if (!shouldSchedule) return;
    if (activatingAsciiOnly && activateAsciiFromCompleted()) {
      return;
    }
    if (!enabled) {
      renderRequiredWhenEnabled = true;
      return;
    }
    scheduleCurrent(true, true);
  };
  const refresh = () => {
    if (!enabled) {
      renderRequiredWhenEnabled = true;
      return;
    }
    scheduleCurrent(true, true);
  };
  const pause = async (): Promise<() => void> => {
    pauseCount += 1;
    clearTimer();
    cancelActiveCompare();
    try {
      await active;
    } catch (error) {
      pauseCount = Math.max(0, pauseCount - 1);
      if (pauseCount === 0) scheduleLatest(true);
      throw error;
    }
    let released = false;
    return () => {
      if (released) return;
      released = true;
      pauseCount = Math.max(0, pauseCount - 1);
      if (pauseCount === 0) scheduleLatest(true);
    };
  };
  const suspend = () => {
    if (disposed || suspended) return;
    suspended = true;
    clearTimer();
    if (!cancelActiveCompare()) compare.reset();
  };
  const resume = () => {
    if (disposed || !suspended) return;
    suspended = false;
    scheduleCurrent(true, true);
  };
  const dispose = () => {
    if (disposed) return;
    disposed = true;
    clearTimer();
    latest = null;
    currentInput = null;
    shoalPreview = null;
    renderRequiredWhenEnabled = false;
    compare.dispose();
    replaceState(EMPTY_STATE);
  };
  const markPresented = (
    publicationId: RenderPublicationId,
    engine: "merman" | "mermaid",
    at: number,
  ) => {
    if (!Number.isFinite(at)) return;
    const state = store.getState();
    if (
      !isCompletedRenderState(state) ||
      state.snapshot.publicationId !== publicationId
    ) {
      return;
    }
    if (engine === "merman") {
      if (
        state.merman.status !== "success" ||
        state.merman.presentedAt !== null
      ) {
        return;
      }
      replaceState(
        classifyBatch(
          state.snapshot,
          state.detection,
          state.diagnostics,
          Object.freeze({ ...state.merman, presentedAt: at }),
          state.ascii,
          state.mermaid,
          state.publishedAt,
        ),
      );
      return;
    }
    if (
      !state.mermaid ||
      state.mermaid.status !== "success" ||
      state.mermaid.presentedAt !== null
    ) {
      return;
    }
    replaceState(
      classifyBatch(
        state.snapshot,
        state.detection,
        state.diagnostics,
        state.merman,
        state.ascii,
        Object.freeze({ ...state.mermaid, presentedAt: at }),
        state.publishedAt,
      ),
    );
  };

  return {
    store,
    dispose,
    markPresented,
    pause,
    refresh,
    resume,
    setEnabled,
    setFeatures,
    setInput,
    suspend,
  };
}

function freezeScheduledOperationInput({
  asciiEnabled,
  compareEnabled,
  diagnosticsEnabled,
  layoutEnvironment,
  versions,
  viewport,
  workspace,
  hostAppearance,
  themeCatalog,
}: FreezeRenderOperationInput): FreezeRenderOperationInput {
  return Object.freeze({
    asciiEnabled,
    compareEnabled,
    diagnosticsEnabled,
    layoutEnvironment: Object.freeze({ ...layoutEnvironment }),
    versions: Object.freeze({ ...versions }),
    viewport: viewport ? Object.freeze({ ...viewport }) : null,
    workspace: Object.freeze({ ...workspace }),
    hostAppearance,
    themeCatalog,
  });
}

function sameScheduledOperationInput(
  left: FreezeRenderOperationInput,
  right: FreezeRenderOperationInput,
): boolean {
  return (
    left.asciiEnabled === right.asciiEnabled &&
    left.compareEnabled === right.compareEnabled &&
    left.diagnosticsEnabled === right.diagnosticsEnabled &&
    left.layoutEnvironment.containerWidth ===
      right.layoutEnvironment.containerWidth &&
    left.layoutEnvironment.containerHeight ===
      right.layoutEnvironment.containerHeight &&
    (left.layoutEnvironment.screenAvailableWidth ?? null) ===
      (right.layoutEnvironment.screenAvailableWidth ?? null) &&
    left.versions.merman === right.versions.merman &&
    left.versions.mermaid === right.versions.mermaid &&
    (left.viewport?.width ?? null) === (right.viewport?.width ?? null) &&
    (left.viewport?.height ?? null) === (right.viewport?.height ?? null) &&
    left.workspace.code === right.workspace.code &&
    left.workspace.mermaidConfig === right.workspace.mermaidConfig &&
    left.workspace.diagramTheme === right.workspace.diagramTheme &&
    left.workspace.themePresetId === right.workspace.themePresetId &&
    left.workspace.themeDocumentJson === right.workspace.themeDocumentJson &&
    (left.workspace.themeAppearance ?? "default") === (right.workspace.themeAppearance ?? "default") &&
    sameScheduledAppearance(left, right) &&
    left.workspace.compatibility === right.workspace.compatibility &&
    left.workspace.preferShoal === right.workspace.preferShoal &&
    left.workspace.svgPipeline === right.workspace.svgPipeline &&
    left.workspace.svgProfile === right.workspace.svgProfile &&
    left.workspace.textMeasurementMode ===
      right.workspace.textMeasurementMode &&
    left.workspace.diagramFont === right.workspace.diagramFont
  );
}

function sameScheduledAppearance(left: FreezeRenderOperationInput, right: FreezeRenderOperationInput): boolean {
  if (left.workspace.themeAppearance !== "follow") return true;
  if (left.hostAppearance === right.hostAppearance) return true;
  const previous = resolveThemeSelection(left.workspace, left.hostAppearance ?? "light", left.themeCatalog);
  const next = resolveThemeSelection(right.workspace, right.hostAppearance ?? "light", right.themeCatalog);
  return previous.appearance === next.appearance && previous.mermaidTheme === next.mermaidTheme;
}

function detectDiagram(
  facade: MermanDomainFacade,
  operation: FrozenRenderOperation,
): DiagramDetectionFacts {
  try {
    return freezeDetection(facade.detectDiagram(operation));
  } catch {
    return UNAVAILABLE_DIAGRAM_DETECTION;
  }
}

function renderCompare(
  compare: MermaidRealmController,
  operation: FrozenRenderOperation,
  externalRequirements: ReturnType<typeof mermaidExternalRequirementsFor>,
): Promise<MermaidRealmRenderResult | null> {
  if (!operation.compareEnabled) return Promise.resolve(null);
  if (operation.themePresetId === null && operation.themeDocumentJson === null && operation.configurationError) {
    return Promise.resolve({
      status: "failure", stage: "render",
      message: operation.configurationError.summary, detail: operation.configurationError.detail,
    });
  }
  if (!operation.viewport) {
    return Promise.resolve({
      status: "failure",
      stage: "presentation",
      message: "Compare viewport is unavailable.",
      detail: null,
    });
  }
  const screenAvailableWidth =
    operation.layoutEnvironment.screenAvailableWidth;
  if (screenAvailableWidth === undefined) {
    return Promise.resolve({
      status: "failure",
      stage: "presentation",
      message: "Compare screen width is unavailable.",
      detail: null,
    });
  }
  let result: Promise<MermaidRealmRenderResult>;
  try {
    result = compare.render({
      source: operation.source,
      theme: operation.mermaidTheme,
      configJson: operation.configJson,
      diagramFont: operation.diagramFont,
      externalRequirements,
      screenAvailableWidth,
      viewport: operation.viewport,
    });
  } catch (error) {
    const projection = projectError(error);
    return Promise.resolve({
      status: "failure",
      stage: "protocol",
      message: projection.summary,
      detail: projection.detail,
    });
  }
  return result.catch((error) => {
    const projection = projectError(error);
    return {
      status: "failure" as const,
      stage: "protocol" as const,
      message: projection.summary,
      detail: projection.detail,
    };
  });
}

function renderMerman(
  facade: MermanDomainFacade,
  operation: ConfiguredMermanOperationInput,
  detection: DiagramDetectionFacts,
  capturesShoalFrame: boolean,
): { merman: MermanBatchResult; frame?: ShoalLayoutFrame } {
  let result;
  try {
    result = facade.render(operation, detection);
  } catch (error) {
    return { merman: mermanFailure("render", error) };
  }
  if (result.status === "failure") {
    return { merman: mermanFailure(result.stage, result.error) };
  }
  try {
    assertNavigableInlineSvgArtifact(result.artifact);
  } catch (error) {
    return { merman: mermanFailure("svg-validation", error) };
  }
  let metadata = result.metadata ?? null;
  let frame: ShoalLayoutFrame | undefined;
  if (metadata?.shoal_layout_frame !== undefined) {
    const { shoal_layout_frame, ...rest } = metadata;
    metadata = rest;
    if (capturesShoalFrame && shoal_layout_frame && typeof shoal_layout_frame === "object" && !Array.isArray(shoal_layout_frame)) {
      frame = shoal_layout_frame;
    }
  }
  return {
    merman: Object.freeze({
      status: "success",
      engine: "merman",
      artifact: result.artifact,
      ...(result.canvasTone === undefined ? {} : { canvasTone: result.canvasTone }),
      metadata: freezeRenderMetadata(metadata),
      telemetry: Object.freeze({ ...result.telemetry }),
      presentedAt: null,
    }),
    ...(frame === undefined ? {} : { frame }),
  };
}

function shoalOptionsByteLimit(facade: MermanDomainFacade): number | undefined {
  try {
    const { capabilities, resources } = facade.runtimeCatalog();
    if (!capabilities.capability_ids.includes("layout-shoal")) return undefined;
    const limit = resources.profiles.find(({ id }) => id === resources.general_binding_default_profile)
      ?.limits.max_options_json_bytes;
    return typeof limit === "number" && Number.isSafeInteger(limit) && limit > 0 ? limit : undefined;
  } catch {
    return undefined;
  }
}

function shoalPreviewPlan(facade: MermanDomainFacade, operation: FrozenRenderOperation) {
  if (operation.configurationError) return undefined;
  try {
    const plan = facade.svgPlan(operation);
    return plan.schema_version === 1 && plan.ready && plan.required_capability_ids.includes("layout-shoal")
      ? plan : undefined;
  } catch {
    return undefined;
  }
}

function renderMermanAscii(
  facade: MermanDomainFacade,
  operation: FrozenRenderOperation,
  detection: DiagramDetectionFacts,
): MermanAsciiBatchResult {
  if (operation.configurationError) {
    return Object.freeze({
      status: "failure",
      error: operation.configurationError,
    });
  }
  if (detection.status !== "available") {
    return Object.freeze({
      status: "unavailable",
      reason: "diagram-detection-unavailable",
    });
  }
  try {
    if (
      !isAsciiSupported(
        detection.diagramType,
        facade.getAsciiSupportedDiagrams(),
      )
    ) {
      return Object.freeze({
        status: "unsupported",
        diagramType: detection.diagramType,
      });
    }
    const result = facade.renderAscii(operation);
    if (result.status === "success") {
      return Object.freeze({ status: "success", artifact: result.ascii });
    }
    return Object.freeze({
      status: "failure",
      error: projectError(result.error),
    });
  } catch (error) {
    return Object.freeze({ status: "failure", error: projectError(error) });
  }
}

function toMermaidBatchResult(
  result: MermaidRealmRenderResult,
  operation: FrozenRenderOperation,
): MermaidBatchResult {
  if (result.status === "failure") {
    return mermaidFailure(result.stage, result.message, result.detail ?? null);
  }
  if (result.version !== operation.versions.mermaid) {
    return mermaidFailure(
      "protocol",
      `Mermaid realm version mismatch: expected ${operation.versions.mermaid}, received ${result.version}.`,
      null,
    );
  }
  return Object.freeze({
    ...result,
    engine: "mermaid",
    presentedAt: null,
  });
}

function collectDiagnostics(
  facade: MermanDomainFacade,
  operation: FrozenRenderOperation,
  now: () => number,
): RenderDiagnostics {
  return Object.freeze({
    parse: collectDiagnostic(() => facade.parseJson(operation), now),
    layout: collectDiagnostic(() => facade.layoutJson(operation), now),
  });
}

function collectDiagnostic(
  operation: () => string,
  now: () => number,
): DiagnosticArtifact {
  const startedAt = now();
  try {
    return Object.freeze({
      json: formatDiagnosticJson(operation()),
      error: null,
      errorDetail: null,
      elapsedMs: now() - startedAt,
    });
  } catch (error) {
    const projection = projectError(error);
    return Object.freeze({
      json: null,
      error: projection.summary,
      errorDetail: projection.detail,
      elapsedMs: now() - startedAt,
    });
  }
}

function formatDiagnosticJson(rawJson: string): string {
  try {
    return `${JSON.stringify(JSON.parse(rawJson), null, 2)}\n`;
  } catch {
    return rawJson;
  }
}

function classifyBatch(
  snapshot: FrozenRenderSnapshot,
  detection: DiagramDetectionFacts,
  diagnostics: RenderDiagnostics | null,
  merman: MermanBatchResult,
  ascii: MermanAsciiBatchResult | null,
  mermaid: MermaidBatchResult | null,
  publishedAt: number,
): CompletedRenderBatch {
  const base = {
    ascii,
    detection,
    diagnostics,
    publishedAt,
    snapshot,
  };
  if (!mermaid) {
    return merman.status === "success"
      ? Object.freeze({ ...base, status: "success", merman, mermaid: null })
      : Object.freeze({ ...base, status: "failed", merman, mermaid: null });
  }
  if (merman.status === "success" && mermaid.status === "success") {
    return Object.freeze({ ...base, status: "success", merman, mermaid });
  }
  if (merman.status === "failure" && mermaid.status === "failure") {
    return Object.freeze({ ...base, status: "failed", merman, mermaid });
  }
  if (merman.status === "success" && mermaid.status === "failure") {
    return Object.freeze({ ...base, status: "partial", merman, mermaid });
  }
  if (merman.status === "failure" && mermaid.status === "success") {
    return Object.freeze({ ...base, status: "partial", merman, mermaid });
  }
  throw new Error("Render batch classification is not exhaustive.");
}

function mermanFailure(
  stage: MermanRenderFailure["stage"],
  error: unknown,
): MermanRenderFailure {
  const projection = projectError(error);
  return Object.freeze({
    status: "failure",
    engine: "merman",
    stage,
    message: projection.summary,
    detail: projection.detail,
  });
}

function mermaidFailure(
  stage: MermaidRenderFailure["stage"],
  message: string,
  detail: string | null,
): MermaidRenderFailure {
  return Object.freeze({
    status: "failure",
    engine: "mermaid",
    stage,
    message,
    detail,
  });
}

function freezeDetection(
  detection: DiagramDetectionFacts,
): DiagramDetectionFacts {
  const snapshot = structuredClone(detection);
  freezeMetadataValue(snapshot);
  return snapshot;
}

function freezeRenderMetadata(metadata: SvgRenderMetadata | null): SvgRenderMetadata | null {
  if (metadata === null) return null;
  const snapshot = structuredClone(metadata);
  freezeMetadataValue(snapshot);
  return snapshot;
}

function freezeMetadataValue(value: unknown): void {
  if (value === null || typeof value !== "object" || Object.isFrozen(value)) return;
  Object.freeze(value);
  for (const child of Object.values(value)) freezeMetadataValue(child);
}

export function isCompletedRenderState(
  state: RenderCoordinatorState,
): state is CompletedRenderBatch {
  return (
    state.status === "success" ||
    state.status === "partial" ||
    state.status === "failed"
  );
}

export function currentWorkspaceRender(
  state: RenderCoordinatorState,
  workspace: Readonly<WorkspaceSnapshot>,
  hostAppearance?: ThemeAppearance,
): CompletedRenderBatch | null {
  return isCompletedRenderState(state) && matchesWorkspaceRender(state.snapshot.operation, workspace, hostAppearance) ? state : null;
}
