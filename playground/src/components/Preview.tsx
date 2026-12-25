import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent,
  type ReactNode,
} from "react";
import { useTranslation } from "react-i18next";
import { useShallow } from "zustand/react/shallow";
import { toast } from "sonner";
import {
  selectMermanFacade,
  selectMermanFailure,
  selectMermanLoadStage,
  selectMermanStatus,
  useMermanRuntime,
} from "@/src/runtime/use-merman-runtime";
import { retryMermanRuntime } from "@/src/runtime/merman";
import type {
  MermanDrawListBinaryResult,
  MermanRuntimeFailure,
} from "@/src/runtime/merman-core";
import { useAsciiSupport } from "@/src/lib/ascii-capabilities";
import {
  SVG_PRESENTATION_MODES,
  type SvgPresentationMode,
} from "@/src/lib/svg-presentation";
import {
  asciiRenderOverrides,
  asciiSupportDescription,
  effectiveAsciiPresentation,
  type AsciiPresentation,
  asciiSupportLabelKey,
  type AsciiCapability,
} from "@/src/lib/ascii-support";
import { selectComparePresets, useAppStore, type PreviewBacking, type PreviewMode } from "@/src/store";
import { currentWorkspaceRender } from "@/src/runtime/render-coordinator";
import { ThemeRenderStatus } from "./ThemeRenderStatus";
import { MERMAID_JS_VERSION } from "@/src/runtime/mermaid-requirements";
import {
  markRenderCoordinatorPresented,
  refreshRenderCoordinator,
  setRenderCoordinatorEnabled,
  setRenderFeatures,
} from "@/src/runtime/render-coordinator-browser";
import {
  selectCompletedRenderBatch,
  selectCurrentDiagramType,
  selectRenderPending,
  selectVisibleCanvasTone,
  selectVisibleRenderBatch,
  useRenderCoordinator,
} from "@/src/runtime/use-render-coordinator";
import type {
  DiagnosticArtifact,
  EngineRenderFailure,
  MermanAsciiBatchResult,
  MermanRenderSuccess,
  MermaidRenderSuccess,
  RenderPublicationId,
} from "@/src/runtime/render-coordinator";
import {
  renderAsciiArtifact,
  renderDrawListBinaryArtifact,
} from "@/src/runtime/artifact-actions";
import { projectError } from "@/src/runtime/error-projection";
import { executeArtifactAction } from "@/src/runtime/artifact-actions-browser";
import { useExportWorkbench } from "@/src/components/ExportDialog";
import { CanvasViewport } from "@/src/components/CanvasViewport";
import {
  SvgViewport,
  useSvgViewportController,
} from "@/src/components/SvgViewport";
import {
  CompareView,
  type CompareArtifact,
  type CompareEngineKey,
} from "@/src/components/CompareView";
import {
  SvgSourceEditor,
  ViewportControls,
} from "@/src/components/PreviewArtifactViews";
import { WORKBENCH_EDITOR_THEMES } from "@/src/editor/workbench-editor-theme";
import type { WorkbenchEditorThemeName } from "@/src/editor/workbench-editor-theme";
import { cn } from "@/lib/utils";
import {
  Loader2,
  AlertCircle,
  Copy,
  Check,
  Code2,
  FileCode,
  ImageIcon,
  RefreshCw,
  SquareDashed,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip";
import { ReadOnlyEditor } from "@/src/components/ReadOnlyEditor";

interface PreviewProps {
  active?: boolean;
  className?: string;
}

type SvgDisplayMode = "visual" | "source";
type EngineKey = CompareEngineKey;
type DiagnosticKey = "parse" | "layout";
type CopiedSvgTarget = {
  readonly engine: EngineKey;
  readonly publicationId: RenderPublicationId;
};

const EMPTY_DIAGNOSTICS: Record<DiagnosticKey, DiagnosticArtifact> = {
  parse: { json: null, error: null, errorDetail: null, elapsedMs: null },
  layout: { json: null, error: null, errorDetail: null, elapsedMs: null },
};

function CompareSettings({ styled }: { styled: boolean }) {
  const { t } = useTranslation();
  const compatibility = useAppStore((state) => state.compatibility);
  const preferShoal = useAppStore((state) => state.preferShoal);
  const presets = useAppStore(useShallow(selectComparePresets));
  const applyComparePreset = useAppStore((state) => state.applyComparePreset);
  const isMermaid13 = compatibility === "mermaid-13";
  const shoalLabel = preferShoal === "auto" ? compatibility : preferShoal;
  return (
    <div className="shrink-0 space-y-1 border-b bg-muted/20 px-3 py-2 text-xs text-muted-foreground">
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
        <span className={cn("font-medium", isMermaid13 && "text-foreground")}>
          {t("preview.compareEngines", {
            mode: t(`compatibility.${compatibility}`),
            shoal: t(`preview.shoal.${shoalLabel}`),
            version: MERMAID_JS_VERSION,
          })}
        </span>
        {presets.map((preset) => (
          <Button key={preset.compatibility} type="button" size="sm" variant="link" className="h-auto min-h-6 px-0 py-0.5 text-xs"
            onClick={() => applyComparePreset(preset.compatibility)}>
            {t(preset.compatibility === "mermaid-12" ? "preview.useParity" : "preview.restoreDefaults")}
          </Button>
        ))}
      </div>
      <p data-testid="compare-input-description">
        {t(styled ? "workbench.tools.compareStyled" : "workbench.tools.compareInput")}
      </p>
    </div>
  );
}

export function Preview({ active = true, className }: PreviewProps) {
  const { t } = useTranslation();
  const resolvedTheme = useAppStore((state) => state.resolvedTheme);
  const editorTheme = WORKBENCH_EDITOR_THEMES[resolvedTheme].name;
  const previewMode = useAppStore((state) => state.previewMode);
  const documentRevision = useAppStore((state) => state.documentRevision);
  const asciiPreference = useAppStore((state) => state.asciiPresentation);
  const setAsciiPresentation = useAppStore((state) => state.setAsciiPresentation);
  const setPreviewMode = useAppStore((state) => state.setPreviewMode);
  const previewBacking = useAppStore((state) => state.previewBacking);
  const setPreviewBacking = useAppStore((state) => state.setPreviewBacking);
  const svgPresentationMode = useAppStore(
    (state) => state.svgPresentationMode,
  );
  const setSvgPresentationMode = useAppStore(
    (state) => state.setSvgPresentationMode,
  );
  const showSvgBounds = useAppStore((state) => state.showSvgBounds);
  const setShowSvgBounds = useAppStore((state) => state.setShowSvgBounds);
  const { openExport } = useExportWorkbench();
  const { currentBatch, visibleBatch, detectedDiagramType, renderPending, automaticCanvasTone } = useRenderCoordinator(
    useShallow((state) => ({
      currentBatch: selectCompletedRenderBatch(state),
      visibleBatch: selectVisibleRenderBatch(state),
      detectedDiagramType: selectCurrentDiagramType(state),
      renderPending: selectRenderPending(state),
      automaticCanvasTone: selectVisibleCanvasTone(state),
    })),
  );
  const { hasCode, currentRenderFresh } = useAppStore(useShallow((state) => ({
    hasCode: Boolean(state.code.trim()),
    currentRenderFresh: currentBatch !== null && currentWorkspaceRender(currentBatch, state, state.resolvedTheme) !== null,
  })));
  const runtimeStatus = useMermanRuntime(selectMermanStatus);
  const runtimeFailure = useMermanRuntime(selectMermanFailure);
  const runtimeLoadStage = useMermanRuntime(selectMermanLoadStage);
  const ready = runtimeStatus === "ready";
  const loading = runtimeStatus === "idle" || runtimeStatus === "loading";
  const asciiSupport = useAsciiSupport();
  const facade = useMermanRuntime(selectMermanFacade);
  const [svgDisplayMode, setSvgDisplayMode] =
    useState<SvgDisplayMode>("visual");
  const [copiedAsciiTarget, setCopiedAsciiTarget] = useState<{
    publicationId: RenderPublicationId;
    presentation: AsciiPresentation;
  } | null>(null);
  const [copiedDiagnostic, setCopiedDiagnostic] =
    useState<DiagnosticKey | null>(null);
  const [copiedSvgTarget, setCopiedSvgTarget] =
    useState<CopiedSvgTarget | null>(null);
  const [diagnosticTab, setDiagnosticTab] = useState<DiagnosticKey>("parse");
  const asciiCopyTimeoutRef = useRef<ReturnType<typeof setTimeout> | null>(
    null,
  );
  const copyTimeoutRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const diagnosticCopyTimeoutRef = useRef<ReturnType<typeof setTimeout> | null>(
    null,
  );

  const currentPublicationId = currentBatch?.snapshot.publicationId ?? null;
  const visibleMerman = successfulMerman(visibleBatch?.merman ?? null);
  const svgArtifact = visibleMerman?.artifact ?? null;
  const svg = svgArtifact?.svg ?? null;

  const error = failedMessage(currentBatch?.merman ?? null);
  const errorDetail = failedDetail(currentBatch?.merman ?? null);
  const errorStage = failedStage(currentBatch?.merman ?? null);
  const visibleMermaid = successfulMermaid(visibleBatch?.mermaid ?? null);
  const mermaidSvgArtifact = visibleMermaid?.artifact ?? null;
  const mermaidError = failedMessage(visibleBatch?.mermaid ?? null);
  const mermaidErrorDetail = failedDetail(visibleBatch?.mermaid ?? null);
  const mermaidRenderTime = visibleMermaid?.renderTimeMs ?? null;
  const renderingCurrent = hasCode && ready && renderPending;
  const actionsEnabled = currentRenderFresh;
  const compareStale = !currentRenderFresh;
  const diagnostics = currentBatch?.diagnostics ?? EMPTY_DIAGNOSTICS;
  const diagnosticsLoading = previewMode === "diagnostics" && renderPending;
  const isAsciiSupported = asciiSupport.isSupported(detectedDiagramType);
  const asciiCapability = asciiSupport.capabilityFor(detectedDiagramType);
  const asciiSupportLabel = t(asciiSupportLabelKey(asciiCapability));
  const asciiSupportLimit = asciiSupportDescription(asciiCapability);
  const asciiPresentation = useMemo(() =>
    effectiveAsciiPresentation(asciiPreference, asciiCapability), [asciiPreference, asciiCapability]);
  const asciiOptions = asciiRenderOverrides(asciiPresentation);
  const asciiResult = useMemo<MermanAsciiBatchResult | null>(() => {
    const published = currentBatch?.ascii ?? null;
    if (previewMode !== "ascii" || !currentBatch || !facade || !asciiOptions ||
      (published?.status !== "success" && published?.status !== "failure")) return published;
    const rendered = renderAsciiArtifact(facade, currentBatch.snapshot.operation, asciiOptions);
    return rendered.status === "success"
      ? { status: "success", artifact: rendered.ascii }
      : { status: "failure", error: rendered.error };
  }, [asciiOptions, currentBatch, facade, previewMode]);
  const svgViewport = useSvgViewportController();
  const canvasViewport = useSvgViewportController();
  const drawListResult = useMemo<MermanDrawListBinaryResult | null>(() => {
    if (previewMode !== "canvas" || !visibleBatch || !facade) return null;
    return renderDrawListBinaryArtifact(facade, visibleBatch.snapshot.operation, true);
  }, [facade, previewMode, visibleBatch]);
  const canvasTone = previewBacking === "dark" ? "dark" : previewBacking === "light" || previewBacking === "transparency" ? "light" : automaticCanvasTone;
  const canvasMode = previewMode === "svg" || previewMode === "canvas" || previewMode === "compare";
  const svgLayoutControls = previewMode === "svg" || previewMode === "compare";

  useEffect(() => {
    setRenderCoordinatorEnabled(active);
  }, [active]);

  useEffect(() => {
    setRenderFeatures({
      asciiEnabled: previewMode === "ascii",
      compareEnabled: previewMode === "compare",
      diagnosticsEnabled: previewMode === "diagnostics",
    });
    return () =>
      setRenderFeatures({
        asciiEnabled: false,
        compareEnabled: false,
        diagnosticsEnabled: false,
      });
  }, [previewMode]);

  useEffect(() => {
    return () => {
      if (copyTimeoutRef.current) {
        clearTimeout(copyTimeoutRef.current);
      }
      if (diagnosticCopyTimeoutRef.current) {
        clearTimeout(diagnosticCopyTimeoutRef.current);
      }
      if (asciiCopyTimeoutRef.current) {
        clearTimeout(asciiCopyTimeoutRef.current);
      }
    };
  }, []);

  const handleCopyAscii = useCallback(async () => {
    try {
      const publicationId = requirePublicationId(currentPublicationId);
      await executeArtifactAction({ action: "copy-ascii", publicationId, asciiOptions });
      setCopiedAsciiTarget({ publicationId, presentation: asciiPresentation });
      if (asciiCopyTimeoutRef.current) {
        clearTimeout(asciiCopyTimeoutRef.current);
      }
      asciiCopyTimeoutRef.current = setTimeout(
        () => setCopiedAsciiTarget(null),
        2000,
      );
      toast.success(t("share.copied"));
    } catch (error) {
      toast.error(t("share.copyFailed"), { description: projectError(error).summary });
    }
  }, [asciiOptions, asciiPresentation, currentPublicationId, t]);

  const handleCopySvg = useCallback(
    async (engine: EngineKey, publicationId: RenderPublicationId) => {
      try {
        await executeArtifactAction({
          action: "copy-svg",
          engine,
          publicationId,
        });
        setCopiedSvgTarget({ engine, publicationId });
        if (copyTimeoutRef.current) {
          clearTimeout(copyTimeoutRef.current);
        }
        copyTimeoutRef.current = setTimeout(
          () => setCopiedSvgTarget(null),
          2000,
        );
        toast.success(t("share.copied"));
      } catch {
        toast.error(t("share.copyFailed"));
      }
    },
    [t],
  );

  const handleCopyDiagnosticJson = useCallback(async () => {
    const json = diagnostics[diagnosticTab].json;
    if (!json) return;

    try {
      await navigator.clipboard.writeText(json);
      setCopiedDiagnostic(diagnosticTab);
      if (diagnosticCopyTimeoutRef.current) {
        clearTimeout(diagnosticCopyTimeoutRef.current);
      }
      diagnosticCopyTimeoutRef.current = setTimeout(
        () => setCopiedDiagnostic(null),
        2000,
      );
      toast.success(t("share.copied"));
    } catch (error) {
      toast.error(t("share.copyFailed"), { description: projectError(error).summary });
    }
  }, [diagnosticTab, diagnostics, t]);

  const handleRefreshCompare = useCallback(() => {
    refreshRenderCoordinator();
  }, []);

  const copiedAscii =
    copiedAsciiTarget?.publicationId === currentPublicationId &&
    copiedAsciiTarget.presentation === asciiPresentation;
  const mermanSvgUnavailableLabel = artifactUnavailableLabel({
    available: Boolean(svg),
    error,
    loading: renderingCurrent,
    t,
  });
  const mermaidRendering = Boolean(
    previewMode === "compare" && hasCode && renderPending,
  );
  const mermaidLoadingLabel = mermaidRendering
    ? t("preview.renderingCurrent")
    : null;
  const mermaidSvgUnavailableLabel = artifactUnavailableLabel({
    available: Boolean(mermaidSvgArtifact),
    error: mermaidError,
    loading: mermaidRendering,
    t,
  });

  const renderTabBar = (rightContent?: ReactNode) => (
    <TabBar
      mode={previewMode}
      onModeChange={setPreviewMode}
      runtimeReady={ready}
      isAsciiSupported={isAsciiSupported}
      asciiCapability={asciiCapability}
      asciiSupportLabel={asciiSupportLabel}
      asciiSupportLimit={asciiSupportLimit}
      t={t}
      rightContent={rightContent}
    />
  );

  const mermanArtifact: CompareArtifact = {
    key: "merman",
    publicationId: visibleBatch?.snapshot.publicationId ?? null,
    title: t("preview.mermanEngine"),
    version: visibleBatch?.snapshot.operation.versions.merman ?? "-",
    svgArtifact: visibleMerman?.artifact ?? null,
    error: failedMessage(visibleBatch?.merman ?? null),
    errorDetail: failedDetail(visibleBatch?.merman ?? null),
    errorStage: failedStage(visibleBatch?.merman ?? null),
    renderTime: visibleMerman?.telemetry.renderMs ?? null,
    loading: renderingCurrent,
    loadingLabel: renderingCurrent ? t("preview.renderingCurrent") : null,
    unavailableLabel: mermanSvgUnavailableLabel,
    stale: compareStale,
  };
  const mermaidArtifact: CompareArtifact = {
    key: "mermaid",
    publicationId: visibleBatch?.snapshot.publicationId ?? null,
    title: t("preview.mermaidEngine"),
    version: visibleMermaid?.version ?? MERMAID_JS_VERSION,
    svgArtifact: mermaidSvgArtifact,
    error: mermaidError,
    errorDetail: mermaidErrorDetail,
    errorStage: failedStage(visibleBatch?.mermaid ?? null),
    renderTime: mermaidRenderTime,
    loading: mermaidRendering,
    loadingLabel: mermaidLoadingLabel,
    unavailableLabel: mermaidSvgUnavailableLabel,
    stale: compareStale,
  };
  const showToolbarActions =
    !loading &&
    !runtimeFailure &&
    hasCode &&
    !(error && previewMode === "svg");
  const toolbarActions =
    canvasMode || showToolbarActions ? (
      <>
        {canvasMode && (
          <>
            {svgLayoutControls && (
              <>
                <SvgPresentationModeToggle
                  value={svgPresentationMode}
                  groupLabel={t("preview.presentationMode")}
                  infiniteLabel={t("preview.infiniteCanvas")}
                  infiniteShortLabel={t("preview.infiniteCanvasShort")}
                  viewBoxLabel={t("preview.viewBoxFrame")}
                  viewBoxShortLabel={t("preview.viewBoxFrameShort")}
                  onValueChange={setSvgPresentationMode}
                />
                <SvgBoundsToggle
                  pressed={showSvgBounds}
                  label={t("preview.svgBounds")}
                  onPressedChange={setShowSvgBounds}
                />
              </>
            )}
            <select className="h-7 max-w-28 rounded border bg-background px-1 text-xs" aria-label={t("themePanel.previewBacking")}
              title={t("themePanel.previewBackingHint")}
              value={previewBacking} onChange={(event) => setPreviewBacking(event.target.value as PreviewBacking)}>
              {(["automatic", "light", "dark", "transparency"] as const).map((backing) => <option key={backing} value={backing}>{t(`themePanel.backing.${backing}`)}</option>)}
            </select>
          </>
        )}
        {showToolbarActions && (
          <>
            {previewMode === "canvas" && drawListResult?.status === "success" && (
              <ViewportControls controller={canvasViewport} t={t} />
            )}
            {previewMode === "svg" && (
              <>
                {svgDisplayMode === "visual" && (
                  <ViewportControls controller={svgViewport} t={t} />
                )}
                <IconButton
                  label={
                    copiedSvgTarget?.engine === "merman" &&
                    copiedSvgTarget.publicationId === currentPublicationId
                      ? t("preview.copied")
                      : (mermanSvgUnavailableLabel ?? t("preview.copySvg"))
                  }
                  onClick={() =>
                    currentPublicationId &&
                    handleCopySvg("merman", currentPublicationId)
                  }
                  disabled={
                    !actionsEnabled || Boolean(mermanSvgUnavailableLabel)
                  }
                >
                  {copiedSvgTarget?.engine === "merman" &&
                  copiedSvgTarget.publicationId === currentPublicationId ? (
                    <Check className="size-4 text-green-500" />
                  ) : (
                    <Copy className="size-4" />
                  )}
                </IconButton>
                <IconButton
                  label={
                    svgDisplayMode === "visual"
                      ? t("preview.viewSvgSource")
                      : t("preview.viewSvgPreview")
                  }
                  onClick={() =>
                    setSvgDisplayMode((value) =>
                      value === "visual" ? "source" : "visual",
                    )
                  }
                  disabled={!svg}
                >
                  {svgDisplayMode === "visual" ? (
                    <Code2 className="size-4" />
                  ) : (
                    <ImageIcon className="size-4" />
                  )}
                </IconButton>
              </>
            )}
            {previewMode === "ascii" &&
              asciiResult?.status === "success" && (
                <Tooltip>
                  <TooltipTrigger asChild>
                    <Button
                      data-testid="copy-ascii-button"
                      variant="ghost"
                      size="icon-sm"
                      onClick={handleCopyAscii}
                      disabled={!actionsEnabled}
                      aria-label={
                        copiedAscii
                          ? t("preview.copied")
                          : t("preview.copyAscii")
                      }
                    >
                      {copiedAscii ? (
                        <Check className="size-4 text-green-500" />
                      ) : (
                        <Copy className="size-4" />
                      )}
                    </Button>
                  </TooltipTrigger>
                  <TooltipContent>
                    {copiedAscii
                      ? t("preview.copied")
                      : t("preview.copyAscii")}
                  </TooltipContent>
                </Tooltip>
              )}
            {previewMode === "diagnostics" && (
              <IconButton
                label={
                  copiedDiagnostic === diagnosticTab
                    ? t("preview.copied")
                    : t("preview.copyJson")
                }
                onClick={handleCopyDiagnosticJson}
                disabled={
                  !actionsEnabled || diagnosticsLoading || !diagnostics[diagnosticTab].json
                }
              >
                {copiedDiagnostic === diagnosticTab ? (
                  <Check className="size-4 text-green-500" />
                ) : diagnosticsLoading ? (
                  <Loader2 className="size-4 animate-spin" />
                ) : (
                  <Copy className="size-4" />
                )}
              </IconButton>
            )}
            {previewMode === "canvas" &&
              (renderingCurrent && !drawListResult ? (
                <CenteredMessage icon={<Loader2 className="size-8 animate-spin" />}>
                  {t("preview.renderingCurrent")}
                </CenteredMessage>
              ) : !drawListResult ? (
                <CenteredMessage icon={<AlertCircle className="size-8" />}>
                  {t("preview.canvasNotAvailable")}
                </CenteredMessage>
              ) : drawListResult.status === "failure" ? (
                <RenderError
                  engine={t("preview.mermanEngine")}
                  stage="canvas-drawlist"
                  message={drawListResult.error.summary}
                  detail={drawListResult.error.detail}
                  t={t}
                />
              ) : (
                <CanvasViewport
                  bytes={drawListResult.bytes}
                  renderMs={drawListResult.renderMs}
                  svgBytes={visibleMerman?.telemetry.svgBytes ?? null}
                  canvasTone={canvasTone}
                  documentRevision={documentRevision}
                  label={t("preview.canvasViewport")}
                  controller={canvasViewport}
                  t={t}
                  renderError={(canvasError) => (
                    <RenderError
                      engine={t("preview.mermanEngine")}
                      stage="canvas-paint"
                      message={canvasError.message}
                      detail={canvasError.stack}
                      t={t}
                    />
                  )}
                />
              ))}

            {previewMode === "compare" && (
              <IconButton
                label={t("preview.refreshCompare")}
                onClick={handleRefreshCompare}
              >
                <RefreshCw className="size-4" />
              </IconButton>
            )}
          </>
        )}
      </>
    ) : undefined;

  return (
    <div className={cn("flex flex-col h-full", className)}>
      {renderTabBar(toolbarActions)}
      {canvasMode && <ThemeRenderStatus />}
      {previewMode === "compare" && <CompareSettings styled={
        visibleBatch?.merman.status === "success" && visibleBatch.merman.metadata?.theme_outcome?.mode === "merman_native"
      } />}

      <div
        id="preview-mode-panel"
        role={previewMode === "diagnostics" ? "region" : "tabpanel"}
        aria-labelledby={previewMode === "diagnostics" ? "preview-active-tool" : `preview-${previewMode}-tab`}
        className={cn(
          "relative min-h-0 flex-1 overflow-hidden",
          canvasMode && "preview-canvas",
        )}
        data-preview-canvas-tone={canvasMode ? canvasTone : undefined}
        data-preview-backing={previewBacking}
        data-svg-presentation-mode={
          canvasMode ? svgPresentationMode : undefined
        }
      >
        {loading ? (
          <CenteredMessage icon={<Loader2 className="size-8 animate-spin" />}>
            {runtimeLoadStage
              ? `${t("preview.loading")} (${runtimeLoadStage})`
              : t("preview.loading")}
          </CenteredMessage>
        ) : runtimeFailure ? (
          <RuntimeFailureView failure={runtimeFailure} t={t} />
        ) : !hasCode ? (
          <CenteredMessage>{t("preview.empty")}</CenteredMessage>
        ) : error && previewMode === "svg" ? (
          <RenderError
            engine={t("preview.mermanEngine")}
            stage={errorStage}
            message={error}
            detail={errorDetail}
            t={t}
          />
        ) : (
          <>
            {previewMode === "svg" &&
              (svgDisplayMode === "source" ? (
                <SvgSourceEditor
                  svg={svg}
                  editorTheme={editorTheme}
                  feature={t("preview.viewSvgSource")}
                />
              ) : (
                <SvgViewport
                  artifact={svgArtifact}
                  canvasTone={canvasTone}
                  presentationKey={visibleBatch?.snapshot.publicationId ?? null}
                  documentRevision={documentRevision}
                  label={t("preview.svgViewport")}
                  controller={svgViewport}
                  showSvgBounds={showSvgBounds}
                  presentationMode={svgPresentationMode}
                  renderMountError={(mountError) => (
                    <RenderError
                      engine={t("preview.mermanEngine")}
                      stage="svg-mount"
                      message={mountError.message}
                      detail={mountError.stack}
                      t={t}
                    />
                  )}
                  onPresentationReady={(at) => {
                    if (visibleBatch) {
                      markRenderCoordinatorPresented(
                        visibleBatch.snapshot.publicationId,
                        "merman",
                        at,
                      );
                    }
                  }}
                />
              ))}

            {previewMode === "canvas" &&
              (renderingCurrent && !drawListResult ? (
                <CenteredMessage icon={<Loader2 className="size-8 animate-spin" />}>
                  {t("preview.renderingCurrent")}
                </CenteredMessage>
              ) : !drawListResult ? (
                <CenteredMessage icon={<AlertCircle className="size-8" />}>
                  {t("preview.canvasNotAvailable")}
                </CenteredMessage>
              ) : drawListResult.status === "failure" ? (
                <RenderError
                  engine={t("preview.mermanEngine")}
                  stage="canvas-drawlist"
                  message={drawListResult.error.summary}
                  detail={drawListResult.error.detail}
                  t={t}
                />
              ) : (
                <CanvasViewport
                  bytes={drawListResult.bytes}
                  renderMs={drawListResult.renderMs}
                  svgBytes={visibleMerman?.telemetry.svgBytes ?? null}
                  canvasTone={canvasTone}
                  documentRevision={documentRevision}
                  label={t("preview.canvasViewport")}
                  controller={canvasViewport}
                  t={t}
                  renderError={(canvasError) => (
                    <RenderError
                      engine={t("preview.mermanEngine")}
                      stage="canvas-paint"
                      message={canvasError.message}
                      detail={canvasError.stack}
                      t={t}
                    />
                  )}
                />
              ))}

            {previewMode === "compare" && (
              <CompareView
                documentRevision={documentRevision}
                merman={{
                  artifact: mermanArtifact,
                }}
                mermaid={{
                  artifact: mermaidArtifact,
                }}
                actions={{
                  copiedSvgTarget,
                  onCopySvg: handleCopySvg,
                  onExport: openExport,
                  onRetry: handleRefreshCompare,
                  onPresentationReady: (engine, at) => {
                    if (visibleBatch) {
                      markRenderCoordinatorPresented(
                        visibleBatch.snapshot.publicationId,
                        engine,
                        at,
                      );
                    }
                  },
                }}
                canvasTone={canvasTone}
                editorTheme={editorTheme}
                showSvgBounds={showSvgBounds}
                presentationMode={svgPresentationMode}
                t={t}
              />
            )}

            {previewMode === "diagnostics" && (
              <DiagnosticsView
                activeTab={diagnosticTab}
                diagnostics={diagnostics}
                loading={diagnosticsLoading}
                editorTheme={editorTheme}
                onActiveTabChange={setDiagnosticTab}
                t={t}
              />
            )}

            {previewMode === "ascii" && (
              <AsciiArtifactView
                result={asciiResult}
                presentation={asciiPresentation}
                onPresentationChange={setAsciiPresentation}
                rendering={renderingCurrent}
                capability={asciiCapability}
                supportLabel={asciiSupportLabel}
                supportLimit={asciiSupportLimit}
                canvasTone={automaticCanvasTone}
                editorTheme={editorTheme}
                t={t}
              />
            )}
          </>
        )}
      </div>
    </div>
  );
}

interface TabBarProps {
  mode: PreviewMode;
  onModeChange: (mode: PreviewMode) => void;
  runtimeReady: boolean;
  isAsciiSupported: boolean;
  asciiCapability: AsciiCapability | null;
  asciiSupportLabel: string;
  asciiSupportLimit: string;
  t: (key: string) => string;
  rightContent?: ReactNode;
}

function TabBar({
  mode,
  onModeChange,
  runtimeReady,
  isAsciiSupported,
  asciiCapability,
  asciiSupportLabel,
  asciiSupportLimit,
  t,
  rightContent,
}: TabBarProps) {
  const tabListRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    tabListRef.current
      ?.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]')
      ?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [mode]);

  return (
    <div className="flex shrink-0 flex-col overflow-hidden border-b bg-muted/30">
      <div className="flex min-w-0 items-center">
        <div
          ref={tabListRef}
          role="tablist"
          aria-label={t("preview.title")}
          aria-orientation="horizontal"
          className="scrollbar-thin flex min-h-10 min-w-0 flex-1 items-center gap-1 overflow-x-auto px-2"
          onKeyDown={handleTabListKeyDown}
        >
          <TabButton
            value="svg"
            active={mode === "svg"}
            tabStop={mode === "diagnostics"}
            onClick={() => onModeChange("svg")}
          >
            SVG
          </TabButton>
          <TabButton
            value="canvas"
            active={mode === "canvas"}
            onClick={() => onModeChange("canvas")}
          >
            {t("preview.canvasMode")}
          </TabButton>
          <TabButton
            value="ascii"
            active={mode === "ascii"}
            onClick={() => onModeChange("ascii")}
            tooltip={
              !runtimeReady
                ? t("preview.loading")
                : isAsciiSupported
                  ? asciiSupportTooltip(
                      asciiCapability,
                      asciiSupportLabel,
                      asciiSupportLimit,
                    )
                  : t("preview.asciiNotSupported")
            }
          >
            ASCII
          </TabButton>
          <TabButton
            value="compare"
            active={mode === "compare"}
            onClick={() => onModeChange("compare")}
          >
            {t("preview.compareMode")}
          </TabButton>
          {isAsciiSupported && (
            <span className="hidden shrink-0 rounded bg-muted px-2 py-1 text-xs text-muted-foreground sm:inline">
              {asciiSupportLabel}
            </span>
          )}
        </div>
        {mode === "diagnostics" && <h2 id="preview-active-tool"
          className="shrink-0 px-3 text-xs font-medium text-muted-foreground">
          {t("preview.diagnosticsMode")}
        </h2>}
      </div>

      {rightContent && (
        <div
          data-testid="preview-toolbar-actions"
          className="scrollbar-thin flex min-h-10 w-full shrink-0 flex-wrap items-center justify-start gap-1 overflow-x-visible border-t px-2 sm:flex-nowrap sm:overflow-x-auto"
        >
          {rightContent}
        </div>
      )}
    </div>
  );
}

const SAFE_ASCII_CSS_COLOR =
  /^(?:#[0-9a-fA-F]{3,8}|rgb\(\s*\d{1,3}\s*,\s*\d{1,3}\s*,\s*\d{1,3}\s*\))$/;
const ASCII_HTML_SPAN_PATTERN = /<span\s+style="([^"]*)">([\s\S]*?)<\/span>/g;

function decodeAsciiHtmlEntities(text: string): string {
  return text
    .replaceAll("&lt;", "<")
    .replaceAll("&gt;", ">")
    .replaceAll("&quot;", "\"")
    .replaceAll("&#39;", "'")
    .replaceAll("&amp;", "&");
}

function parseSafeAsciiSpanStyle(rawStyle: string): CSSProperties | undefined {
  const style: CSSProperties = {};
  for (const decl of rawStyle.split(";")) {
    const colon = decl.indexOf(":");
    if (colon <= 0) continue;
    const prop = decl.slice(0, colon).trim().toLowerCase();
    const val = decl.slice(colon + 1).trim();
    if (!SAFE_ASCII_CSS_COLOR.test(val)) continue;
    if (prop === "color") {
      style.color = val;
    } else if (prop === "background-color" || prop === "background") {
      style.backgroundColor = val;
    }
  }
  return style.color || style.backgroundColor ? style : undefined;
}

function renderColoredAsciiHtml(html: string): ReactNode[] {
  const nodes: ReactNode[] = [];
  let cursor = 0;
  let key = 0;
  ASCII_HTML_SPAN_PATTERN.lastIndex = 0;
  for (const match of html.matchAll(ASCII_HTML_SPAN_PATTERN)) {
    const index = match.index ?? 0;
    if (index > cursor) {
      nodes.push(decodeAsciiHtmlEntities(html.slice(cursor, index)));
    }
    const style = parseSafeAsciiSpanStyle(match[1] ?? "");
    const content = decodeAsciiHtmlEntities(match[2] ?? "");
    nodes.push(
      <span key={key++} style={style}>
        {content}
      </span>,
    );
    cursor = index + match[0].length;
  }
  if (cursor < html.length) {
    nodes.push(decodeAsciiHtmlEntities(html.slice(cursor)));
  }
  return nodes;
}

function AsciiArtifactView({
  result,
  presentation,
  onPresentationChange,
  rendering,
  capability,
  supportLabel,
  supportLimit,
  canvasTone,
  editorTheme,
  t,
}: {
  result: MermanAsciiBatchResult | null;
  presentation: AsciiPresentation;
  onPresentationChange: (options: Partial<AsciiPresentation>) => void;
  rendering: boolean;
  capability: AsciiCapability | null;
  supportLabel: string;
  supportLimit: string;
  canvasTone?: "light" | "dark";
  editorTheme: WorkbenchEditorThemeName;
  t: (key: string) => string;
}) {
  if (rendering) {
    return (
      <CenteredMessage icon={<Loader2 className="size-8 animate-spin" />}>
        {t("preview.renderingCurrent")}
      </CenteredMessage>
    );
  }
  if (!result) {
    return (
      <CenteredMessage icon={<AlertCircle className="size-8" />}>
        {t("preview.asciiNotAvailable")}
      </CenteredMessage>
    );
  }
  if (result.status === "unsupported") {
    return (
      <div className="flex h-full items-center justify-center px-4 text-muted-foreground">
        <div className="max-w-sm text-center">
          <AlertCircle className="mx-auto mb-3 size-8" />
          <p>{t("preview.asciiNotSupported")}</p>
          <p className="mt-1 font-mono text-xs">{result.diagramType}</p>
          {supportLimit && <p className="mt-2 text-xs">{supportLimit}</p>}
        </div>
      </div>
    );
  }
  if (result.status === "unavailable") {
    return (
      <CenteredMessage icon={<AlertCircle className="size-8" />}>
        {t("preview.asciiDetectionUnavailable")}
      </CenteredMessage>
    );
  }
  return (
    <div className="flex h-full flex-col">
      <AsciiSupportBanner
        capability={capability}
        label={supportLabel}
        limit={supportLimit}
        presentation={presentation}
        onPresentationChange={onPresentationChange}
        t={t}
      />
      {result.status === "failure" ? (
        <RenderError
          engine={t("preview.mermanEngine")}
          stage="ascii-render"
          message={result.error.summary}
          detail={result.error.detail}
          t={t}
          compact
        />
      ) : presentation.color_mode === "html" ? (
        <div
          data-testid="ascii-artifact-colored"
          className={`min-h-0 flex-1 overflow-auto p-4 font-mono text-[13px] leading-snug ${
            canvasTone === "dark"
              ? "bg-zinc-950 text-zinc-100"
              : "bg-white text-zinc-900"
          }`}
        >
          <pre className="m-0 whitespace-pre font-mono">
            {renderColoredAsciiHtml(result.artifact)}
          </pre>
        </div>
      ) : (
        <div
          data-testid="ascii-artifact-editor"
          className="min-h-0 flex-1"
        >
          <ReadOnlyEditor
            feature={t("preview.asciiMode")}
            height="100%"
            language="plaintext"
            value={result.artifact}
            theme={editorTheme}
            options={{
              minimap: { enabled: false },
              fontSize: 13,
              fontFamily: "'JetBrains Mono', 'Fira Code', 'Consolas', monospace",
              lineNumbers: "off",
              scrollBeyondLastLine: false,
              wordWrap: "off",
              renderLineHighlight: "none",
              selectionHighlight: false,
              folding: false,
              padding: { top: 16, bottom: 16 },
            }}
          />
        </div>
      )}
    </div>
  );
}

function AsciiSupportBanner({
  capability,
  label,
  limit,
  presentation,
  onPresentationChange,
  t,
}: {
  capability: AsciiCapability | null;
  label: string;
  limit: string;
  presentation: AsciiPresentation;
  onPresentationChange: (options: Partial<AsciiPresentation>) => void;
  t: (key: string) => string;
}) {
  if (!capability) return null;
  const { charset, color_mode: colorMode, layout_profile: layoutProfile, max_width: maxWidth } = presentation;

  return (
    <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b bg-muted/30 px-3 py-2 text-xs text-muted-foreground">
      <div className="flex min-w-0 items-center gap-2">
        <span className="rounded bg-background px-2 py-0.5 text-foreground">
          {label}
        </span>
        {capability.structured_text_fallback && (
          <span>{t("asciiSupport.summaryFallback")}</span>
        )}
        {limit && <span className="truncate">{limit}</span>}
      </div>
      <div
        data-testid="ascii-options-toolbar"
        className="flex shrink-0 items-center gap-1.5"
      >
        <select
          aria-label={t("asciiOptions.charset.label")}
          value={charset}
          onChange={(event) =>
            onPresentationChange({ charset: event.target.value as AsciiPresentation["charset"] })
          }
          className="h-6 rounded border bg-background px-1.5 text-xs text-foreground"
        >
          <option value="unicode">{t("asciiOptions.charset.unicode")}</option>
          <option value="ascii">{t("asciiOptions.charset.ascii")}</option>
        </select>
        <select
          aria-label={t("asciiOptions.colorMode.label")}
          value={colorMode}
          onChange={(event) =>
            onPresentationChange({ color_mode: event.target.value as AsciiPresentation["color_mode"] })
          }
          className="h-6 rounded border bg-background px-1.5 text-xs text-foreground"
        >
          <option value="plain">{t("asciiOptions.colorMode.plain")}</option>
          <option value="html">{t("asciiOptions.colorMode.html")}</option>
        </select>
        {capability.layout_profiles.length > 1 && (
          <select
            aria-label={t("asciiOptions.layoutProfile.label")}
            value={layoutProfile}
            onChange={(event) =>
              onPresentationChange({ layout_profile: event.target.value as AsciiPresentation["layout_profile"] })
            }
            className="h-6 rounded border bg-background px-1.5 text-xs text-foreground"
          >
            {capability.layout_profiles.map((profile) => (
              <option key={profile} value={profile}>{t(`asciiOptions.layoutProfile.${profile}`)}</option>
            ))}
          </select>
        )}
        <select
          aria-label={t("asciiOptions.width.label")}
          value={maxWidth === undefined ? "" : String(maxWidth)}
          onChange={(event) => {
            const raw = event.target.value;
            onPresentationChange({ max_width: raw ? Number(raw) : undefined });
          }}
          className="h-6 rounded border bg-background px-1.5 text-xs text-foreground"
        >
          {layoutProfile !== "auto" && <option value="">{t("asciiOptions.width.auto")}</option>}
          <option value="80">{t("asciiOptions.width.columns80")}</option>
          <option value="120">{t("asciiOptions.width.columns120")}</option>
        </select>
      </div>
    </div>
  );
}

function asciiSupportTooltip(
  capability: AsciiCapability | null,
  label: string,
  limit: string,
): string {
  if (!capability) {
    return label;
  }
  const parts = [capability.display_name, label, limit].filter(Boolean);
  return parts.join(" · ");
}

interface TabButtonProps {
  value: PreviewMode;
  active: boolean;
  tabStop?: boolean;
  onClick(): void;
  disabled?: boolean;
  tooltip?: ReactNode;
  children: ReactNode;
}

function TabButton({
  value,
  active,
  tabStop = false,
  onClick,
  disabled = false,
  tooltip,
  children,
}: TabButtonProps) {
  const button = (
    <button
      id={`preview-${value}-tab`}
      type="button"
      role="tab"
      tabIndex={active || tabStop ? 0 : -1}
      aria-selected={active}
      aria-controls="preview-mode-panel"
      onClick={onClick}
      disabled={disabled}
      className={cn(
        "shrink-0 px-3 py-1.5 text-sm rounded-md transition-colors",
        active
          ? "bg-background text-foreground shadow-sm font-medium"
          : "text-muted-foreground hover:text-foreground hover:bg-background/50",
        disabled && "cursor-not-allowed opacity-50 hover:bg-transparent",
      )}
    >
      {children}
    </button>
  );

  if (tooltip === undefined) {
    return button;
  }

  return (
    <Tooltip>
      <TooltipTrigger asChild>{button}</TooltipTrigger>
      <TooltipContent>{tooltip}</TooltipContent>
    </Tooltip>
  );
}

function handleTabListKeyDown(event: KeyboardEvent<HTMLDivElement>): void {
  if (!(event.target instanceof HTMLButtonElement)) return;
  const tabs = Array.from(
    event.currentTarget.querySelectorAll<HTMLButtonElement>(
      '[role="tab"]:not(:disabled)',
    ),
  );
  const currentIndex = tabs.indexOf(event.target);
  if (currentIndex < 0) return;

  let nextIndex: number | null = null;
  if (event.key === "ArrowRight") nextIndex = (currentIndex + 1) % tabs.length;
  if (event.key === "ArrowLeft") {
    nextIndex = (currentIndex - 1 + tabs.length) % tabs.length;
  }
  if (event.key === "Home") nextIndex = 0;
  if (event.key === "End") nextIndex = tabs.length - 1;
  if (nextIndex === null) return;
  event.preventDefault();
  tabs[nextIndex]?.focus();
}

function DiagnosticsView({
  activeTab,
  diagnostics,
  loading,
  editorTheme,
  onActiveTabChange,
  t,
}: {
  activeTab: DiagnosticKey;
  diagnostics: Record<DiagnosticKey, DiagnosticArtifact>;
  loading: boolean;
  editorTheme: WorkbenchEditorThemeName;
  onActiveTabChange(tab: DiagnosticKey): void;
  t: (key: string) => string;
}) {
  const current = diagnostics[activeTab];

  return (
    <Tabs
      value={activeTab}
      onValueChange={(value) => onActiveTabChange(value as DiagnosticKey)}
      activationMode="manual"
      className="h-full gap-0 bg-background"
    >
      <div className="flex min-h-10 items-center justify-between gap-2 border-b bg-muted/20 px-3 py-2">
        <TabsList
          aria-label={t("preview.diagnosticsMode")}
          className="h-8 bg-muted/70 p-0.5"
        >
          <TabsTrigger value="parse" className="px-2.5 text-xs">
            {t("preview.parseJson")}
          </TabsTrigger>
          <TabsTrigger value="layout" className="px-2.5 text-xs">
            {t("preview.layoutJson")}
          </TabsTrigger>
        </TabsList>
        <p className="shrink-0 text-xs tabular-nums text-muted-foreground">
          {loading
            ? t("preview.runningDiagnostics")
            : current.elapsedMs !== null
              ? `${current.elapsedMs.toFixed(1)}ms`
              : "-"}
        </p>
      </div>

      {(["parse", "layout"] as const).map((tab) => (
        <TabsContent
          key={tab}
          value={tab}
          className="mt-0 min-h-0 data-[state=inactive]:hidden"
        >
          <DiagnosticArtifactView
            artifact={diagnostics[tab]}
            stage={tab}
            loading={loading}
            editorTheme={editorTheme}
            t={t}
          />
        </TabsContent>
      ))}
    </Tabs>
  );
}

function DiagnosticArtifactView({
  artifact,
  stage,
  loading,
  editorTheme,
  t,
}: {
  artifact: DiagnosticArtifact;
  stage: DiagnosticKey;
  loading: boolean;
  editorTheme: WorkbenchEditorThemeName;
  t: (key: string) => string;
}) {
  if (loading) {
    return (
      <CenteredMessage icon={<Loader2 className="size-6 animate-spin" />}>
        {t("preview.runningDiagnostics")}
      </CenteredMessage>
    );
  }
  if (artifact.error) {
    return (
      <RenderError
        engine="Merman"
        stage={stage}
        message={artifact.error}
        detail={artifact.errorDetail}
        t={t}
        compact
      />
    );
  }
  if (!artifact.json) {
    return (
      <CenteredMessage icon={<FileCode className="size-8" />}>
        {t("preview.diagnosticsEmpty")}
      </CenteredMessage>
    );
  }
  return (
    <ReadOnlyEditor
      feature={t("preview.diagnosticsMode")}
      height="100%"
      language="json"
      value={artifact.json}
      theme={editorTheme}
      options={{
        minimap: { enabled: false },
        fontSize: 13,
        fontFamily: "'JetBrains Mono', 'Fira Code', 'Consolas', monospace",
        scrollBeyondLastLine: false,
        wordWrap: "on",
        renderLineHighlight: "none",
        selectionHighlight: false,
        folding: true,
        automaticLayout: true,
        padding: { top: 16, bottom: 16 },
      }}
    />
  );
}

function artifactUnavailableLabel({
  available,
  error,
  loading,
  t,
}: {
  available: boolean;
  error: string | null;
  loading: boolean;
  t: (key: string) => string;
}): string | null {
  if (available) {
    return null;
  }
  if (loading) {
    return t("preview.renderingCurrent");
  }
  if (error) {
    return t("preview.currentRenderFailed");
  }
  return t("preview.noCurrentArtifact");
}

function requirePublicationId(
  publicationId: RenderPublicationId | null,
): RenderPublicationId {
  if (publicationId === null) {
    throw new Error("Current render publication is unavailable.");
  }
  return publicationId;
}

function IconButton({
  label,
  onClick,
  disabled,
  children,
}: {
  label: string;
  onClick(): void;
  disabled?: boolean;
  children: ReactNode;
}) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <Button
          variant="ghost"
          size="icon-sm"
          onClick={onClick}
          disabled={disabled}
          aria-label={label}
        >
          {children}
        </Button>
      </TooltipTrigger>
      <TooltipContent>{label}</TooltipContent>
    </Tooltip>
  );
}

function SvgBoundsToggle({
  pressed,
  label,
  onPressedChange,
}: {
  pressed: boolean;
  label: string;
  onPressedChange(pressed: boolean): void;
}) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <Button
          type="button"
          data-testid="svg-bounds-toggle"
          variant={pressed ? "secondary" : "ghost"}
          size="icon-sm"
          aria-label={label}
          aria-pressed={pressed}
          className={cn(pressed && "ring-1 ring-ring")}
          onClick={() => onPressedChange(!pressed)}
        >
          <SquareDashed className="size-4" />
        </Button>
      </TooltipTrigger>
      <TooltipContent>{label}</TooltipContent>
    </Tooltip>
  );
}

function SvgPresentationModeToggle({
  value,
  groupLabel,
  infiniteLabel,
  infiniteShortLabel,
  viewBoxLabel,
  viewBoxShortLabel,
  onValueChange,
}: {
  value: SvgPresentationMode;
  groupLabel: string;
  infiniteLabel: string;
  infiniteShortLabel: string;
  viewBoxLabel: string;
  viewBoxShortLabel: string;
  onValueChange(value: SvgPresentationMode): void;
}) {
  const labels = {
    infinite: {
      label: infiniteLabel,
      shortLabel: infiniteShortLabel,
    },
    viewbox: {
      label: viewBoxLabel,
      shortLabel: viewBoxShortLabel,
    },
  } satisfies Record<
    SvgPresentationMode,
    { readonly label: string; readonly shortLabel: string }
  >;

  return (
    <div
      role="group"
      aria-label={groupLabel}
      data-testid="svg-presentation-mode-toggle"
      className="flex shrink-0 items-center rounded-md border bg-background/70 p-0.5"
    >
      {SVG_PRESENTATION_MODES.map((choice) => {
        const pressed = value === choice;
        return (
          <Button
            key={choice}
            type="button"
            variant={pressed ? "secondary" : "ghost"}
            size="sm"
            aria-label={labels[choice].label}
            aria-pressed={pressed}
            className={cn(
              "h-7 px-2 text-xs",
              pressed && "ring-1 ring-ring",
            )}
            onClick={() => onValueChange(choice)}
          >
            <span className="sm:hidden">{labels[choice].shortLabel}</span>
            <span className="hidden sm:inline">{labels[choice].label}</span>
          </Button>
        );
      })}
    </div>
  );
}

function CenteredMessage({
  icon,
  children,
}: {
  icon?: ReactNode;
  children: ReactNode;
}) {
  return (
    <div className="preview-canvas-status flex h-full flex-1 items-center justify-center">
      <div className="preview-canvas-status-muted flex flex-col items-center gap-3">
        {icon}
        <span className="text-sm">{children}</span>
      </div>
    </div>
  );
}

function RenderError({
  engine,
  stage,
  message,
  detail,
  t,
  compact = false,
}: {
  engine?: string;
  stage?: string | null;
  message: string;
  detail?: string | null;
  t: (key: string) => string;
  compact?: boolean;
}) {
  return (
    <div
      className="preview-canvas-status flex h-full flex-1 items-center justify-center p-6"
      data-merman-render-error="true"
      data-merman-error-engine={engine}
      data-merman-error-stage={stage ?? undefined}
      role="alert"
    >
      <div className={cn("text-center", compact ? "max-w-sm" : "max-w-md")}>
        <div className="mx-auto mb-4 flex size-12 items-center justify-center rounded-full bg-destructive/10">
          <AlertCircle className="size-6 text-destructive" />
        </div>
        <h3 className="mb-1 font-medium">
          {engine ? `${engine} · ${t("preview.error")}` : t("preview.error")}
        </h3>
        {stage && (
          <p className="preview-canvas-status-muted mb-2 font-mono text-xs">
            {stage}
          </p>
        )}
        <p className="preview-canvas-status-muted rounded-md bg-black/5 p-3 font-mono text-sm dark:bg-white/5">
          {message}
        </p>
        {detail && (
          <details className="preview-canvas-status-muted mt-3 text-left text-xs">
            <summary className="cursor-pointer select-none text-center">
              {t("preview.errorDetails")}
            </summary>
            <pre className="mt-2 max-h-48 overflow-auto whitespace-pre-wrap break-words rounded-md bg-muted/50 p-3 font-mono">
              {detail}
            </pre>
          </details>
        )}
      </div>
    </div>
  );
}

function RuntimeFailureView({
  failure,
  t,
}: {
  failure: MermanRuntimeFailure;
  t: (key: string) => string;
}) {
  const handleRecovery = () => {
    if (failure.recovery === "reload") {
      window.location.reload();
      return;
    }
    void retryMermanRuntime().catch(() => undefined);
  };

  return (
    <div
      className="preview-canvas-status flex h-full flex-1 items-center justify-center p-6"
      role="alert"
    >
      <div className="max-w-md text-center">
        <div className="mx-auto mb-4 flex size-12 items-center justify-center rounded-full bg-destructive/10">
          <AlertCircle className="size-6 text-destructive" />
        </div>
        <h3 className="mb-2 font-medium">
          {t("preview.error")}
        </h3>
        <p className="preview-canvas-status-muted mb-4 text-xs">{failure.stage}</p>
        <p className="preview-canvas-status-muted mb-4 rounded-md bg-black/5 p-3 font-mono text-sm dark:bg-white/5">
          {failure.message}
        </p>
        {failure.detail && (
          <details className="preview-canvas-status-muted mb-4 text-left text-xs">
            <summary className="cursor-pointer select-none text-center">
              {t("preview.errorDetails")}
            </summary>
            <pre className="mt-2 max-h-48 overflow-auto whitespace-pre-wrap break-words rounded-md bg-muted/50 p-3 font-mono">
              {failure.detail}
            </pre>
          </details>
        )}
        <Button onClick={handleRecovery}>
          {t(failure.recovery === "reload" ? "wasm.reload" : "wasm.retry")}
        </Button>
      </div>
    </div>
  );
}

function successfulMerman(
  artifact: MermanRenderSuccess | EngineRenderFailure | null,
): MermanRenderSuccess | null {
  return artifact?.status === "success" ? artifact : null;
}

function successfulMermaid(
  artifact: MermaidRenderSuccess | EngineRenderFailure | null,
): MermaidRenderSuccess | null {
  return artifact?.status === "success" ? artifact : null;
}

function failedMessage(
  artifact:
    MermanRenderSuccess | MermaidRenderSuccess | EngineRenderFailure | null,
): string | null {
  return artifact?.status === "failure" ? artifact.message : null;
}

function failedDetail(
  artifact:
    MermanRenderSuccess | MermaidRenderSuccess | EngineRenderFailure | null,
): string | null {
  return artifact?.status === "failure" ? artifact.detail : null;
}

function failedStage(
  artifact:
    MermanRenderSuccess | MermaidRenderSuccess | EngineRenderFailure | null,
): string | null {
  return artifact?.status === "failure" ? artifact.stage : null;
}
