import { useCallback, useId, useRef, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { useShallow } from "zustand/react/shallow";
import {
  ChevronDown,
  Code,
  Copy,
  Download,
  ExternalLink,
  FileText,
  ImageIcon,
  Share2,
} from "lucide-react";
import { toast } from "sonner";

import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip";
import { useExportWorkbench } from "@/src/components/ExportDialog";
import { useAsciiSupport } from "@/src/lib/ascii-capabilities";
import {
  asciiRenderOverrides,
  effectiveAsciiPresentation,
  asciiSupportDescription,
  asciiSupportLabelKey,
} from "@/src/lib/ascii-support";
import { copyCodeToClipboard } from "@/src/lib/export";
import {
  createMarkdownImageLink,
  createMermaidLiveEditorUrl,
} from "@/src/lib/mermaid-live";
import { copyWorkspaceShareUrl, ShareUrlSizeError } from "@/src/lib/share";
import { copyIssueShareUrl } from "@/src/lib/share-view";
import { resolveThemeSelection } from "@/src/lib/theme-appearance";
import { currentWorkspaceRender } from "@/src/runtime/render-coordinator";
import { projectError } from "@/src/runtime/error-projection";
import { executeArtifactAction } from "@/src/runtime/artifact-actions-browser";
import {
  isMermanSvgPipeline,
  isMermanSvgProfile,
  MERMAN_SVG_PIPELINES,
  MERMAN_SVG_PROFILES,
} from "@/src/runtime/merman-core";
import { isAsciiExportAvailable } from "@/src/components/toolbar-artifact-availability";
import {
  selectCurrentDiagramType,
  useRenderCoordinator,
} from "@/src/runtime/use-render-coordinator";
import {
  selectWorkspaceSnapshot,
  useAppStore,
} from "@/src/store";

export function useToolbarArtifactActions() {
  const { t } = useTranslation();
  const workspace = useAppStore(useShallow(selectWorkspaceSnapshot));
  const { code, mermaidConfig, svgPipeline, svgProfile } = workspace;
  const diagramType = useRenderCoordinator(selectCurrentDiagramType);
  const renderState = useRenderCoordinator((state) => state);
  const hostAppearance = useAppStore((state) => state.resolvedTheme);
  const currentBatch = currentWorkspaceRender(renderState, workspace, hostAppearance);
  const asciiSupport = useAsciiSupport();
  const { openExport } = useExportWorkbench();
  const asciiCapability = asciiSupport.capabilityFor(diagramType);
  const asciiSupported = asciiSupport.isSupported(diagramType);
  const asciiSupportLabel = t(asciiSupportLabelKey(asciiCapability));
  const asciiSupportLimit = asciiSupportDescription(asciiCapability);
  const asciiExportDescription = asciiSupported
    ? [asciiSupportLabel, asciiSupportLimit].filter(Boolean).join(" · ")
    : t("export.asciiNotSupported");
  const currentMerman =
    currentBatch?.merman.status === "success" ? currentBatch.merman : null;
  const artifactActionsEnabled = currentMerman !== null;
  const asciiPresentation = useAppStore((state) => state.asciiPresentation);
  const asciiOptions = asciiRenderOverrides(effectiveAsciiPresentation(asciiPresentation, asciiCapability));
  const asciiAvailable = isAsciiExportAvailable(asciiSupported, currentBatch, asciiOptions !== undefined);

  const handleOpenExport = useCallback((restoreFocus?: HTMLElement | null) => {
    if (!currentBatch) return;
    openExport("merman", currentBatch.snapshot.publicationId, restoreFocus);
  }, [currentBatch, openExport]);

  const handleExportASCII = useCallback(async () => {
    try {
      if (!currentBatch) throw new Error("Current render is unavailable.");
      await executeArtifactAction({
        action: "download-ascii",
        publicationId: currentBatch.snapshot.publicationId,
        asciiOptions,
      });
      toast.success(t("export.asciiSuccess"));
    } catch (error) {
      toast.error(t("export.failed"), { description: projectError(error).summary });
    }
  }, [asciiOptions, currentBatch, t]);

  const handleExportDrawListBinary = useCallback(async () => {
    try {
      if (!currentBatch) throw new Error("Current render is unavailable.");
      await executeArtifactAction({
        action: "download-drawlist-binary",
        publicationId: currentBatch.snapshot.publicationId,
        expandMarkers: true,
      });
      toast.success(t("export.drawListBinarySuccess"));
    } catch (error) {
      toast.error(t("export.failed"), { description: projectError(error).summary });
    }
  }, [currentBatch, t]);

  const handleExportDrawListJson = useCallback(async () => {
    try {
      if (!currentBatch) throw new Error("Current render is unavailable.");
      await executeArtifactAction({
        action: "download-drawlist-json",
        publicationId: currentBatch.snapshot.publicationId,
        expandMarkers: false,
      });
      toast.success(t("export.drawListJsonSuccess"));
    } catch (error) {
      toast.error(t("export.failed"), { description: projectError(error).summary });
    }
  }, [currentBatch, t]);

  const handleCopyCode = useCallback(async () => {
    if (!code.trim()) {
      toast.error(t("share.copyFailed"));
      return;
    }
    try {
      await copyCodeToClipboard(code);
      toast.success(t("share.copied"));
    } catch {
      toast.error(t("share.copyFailed"));
    }
  }, [code, t]);

  const handleCopyMarkdown = useCallback(async () => {
    if (!code.trim()) {
      toast.error(t("share.copyFailed"));
      return;
    }
    try {
      await navigator.clipboard.writeText(
        createMarkdownImageLink(code, currentNativeTheme(), mermaidConfig),
      );
      toast.success(t("share.copied"));
    } catch {
      toast.error(t("share.copyFailed"));
    }
  }, [code, mermaidConfig, t]);

  const handleCopySVG = useCallback(async () => {
    try {
      if (!currentBatch) throw new Error("Current render is unavailable.");
      await executeArtifactAction({
        action: "copy-svg",
        engine: "merman",
        publicationId: currentBatch.snapshot.publicationId,
      });
      toast.success(t("share.copied"));
    } catch {
      toast.error(t("share.copyFailed"));
    }
  }, [currentBatch, t]);

  const handleCopyWorkspaceLink = useCallback(async () => {
    const snapshot = selectWorkspaceSnapshot(useAppStore.getState());
    if (!snapshot.code.trim()) {
      toast.error(t("share.copyFailed"));
      return;
    }
    try {
      await copyWorkspaceShareUrl(snapshot);
      toast.success(t("share.copied"));
    } catch (error) {
      toast.error(t(error instanceof ShareUrlSizeError ? "share.urlTooLarge" : "share.copyFailed"));
    }
  }, [t]);

  const handleCopyIssueLink = useCallback(async () => {
    const state = useAppStore.getState();
    const snapshot = selectWorkspaceSnapshot(state);
    if (!snapshot.code.trim()) {
      toast.error(t("share.copyFailed"));
      return;
    }
    try {
      await copyIssueShareUrl(snapshot, {
        workspacePane: state.workspacePane,
        editorMode: state.editorMode,
        previewMode: state.previewMode,
        showSvgBounds: state.showSvgBounds,
        svgPresentationMode: state.svgPresentationMode,
      });
      toast.success(t("share.copied"));
    } catch (error) {
      toast.error(t(error instanceof ShareUrlSizeError ? "share.urlTooLarge" : "share.copyFailed"));
    }
  }, [t]);

  const handleOpenMermaidLive = useCallback(() => {
    if (!code.trim()) {
      toast.error(t("share.copyFailed"));
      return;
    }
    try {
      window.open(createMermaidLiveEditorUrl(code, currentNativeTheme(), mermaidConfig), "_blank", "noopener,noreferrer");
    } catch { toast.error(t("share.copyFailed")); }
  }, [code, mermaidConfig, t]);

  return {
    svgPipeline,
    svgProfile,
    artifactActionsEnabled,
    asciiExportDescription,
    asciiAvailable,
    handleCopyCode,
    handleCopyIssueLink,
    handleCopyMarkdown,
    handleCopySVG,
    handleCopyWorkspaceLink,
    handleExportASCII,
    handleExportDrawListBinary,
    handleExportDrawListJson,
    handleOpenExport,
    handleOpenMermaidLive,
  };
}

function currentNativeTheme() {
  const state = useAppStore.getState();
  const workspace = selectWorkspaceSnapshot(state);
  return resolveThemeSelection(workspace, state.resolvedTheme).mermaidTheme;
}

type ToolbarArtifactActionsOwner = ReturnType<
  typeof useToolbarArtifactActions
>;

export function ToolbarArtifactActions({
  compact,
  owner,
  children,
}: {
  compact: boolean;
  owner: ToolbarArtifactActionsOwner;
  children?: ReactNode;
}) {
  const { t } = useTranslation();
  const exportTriggerRef = useRef<HTMLButtonElement>(null);
  const sourceDescriptionId = useId();
  const externalDescriptionId = useId();
  return (
    <>
      <DropdownMenu>
        <Tooltip>
          <TooltipTrigger asChild>
            <DropdownMenuTrigger asChild>
              <Button
                ref={exportTriggerRef}
                variant="outline"
                size={compact ? "icon-sm" : "sm"}
                className={compact ? undefined : "w-8 px-0 xl:w-auto xl:px-2.5"}
                aria-label={t("toolbar.export")}
              >
                <Download className="size-4" />
                {!compact && (
                  <>
                    <span className="hidden xl:inline">{t("toolbar.export")}</span>
                    <ChevronDown className="hidden size-3 opacity-50 xl:block" />
                  </>
                )}
              </Button>
            </DropdownMenuTrigger>
          </TooltipTrigger>
          <TooltipContent>{t("toolbar.export")}</TooltipContent>
        </Tooltip>
        <DropdownMenuContent align="end" className="w-80 max-w-[calc(100vw-1rem)]">
          <DropdownMenuLabel>{t("workbench.export.currentArtifact")}</DropdownMenuLabel>
          <DropdownMenuItem
            onClick={() => owner.handleOpenExport(exportTriggerRef.current)}
            disabled={!owner.artifactActionsEnabled}
          >
            <ImageIcon className="size-4" />
            {t("export.image")}
          </DropdownMenuItem>
          <DropdownMenuItem
            onClick={owner.handleExportASCII}
            disabled={!owner.asciiAvailable}
            aria-description={owner.asciiExportDescription}
          >
            <FileText className="size-4" />
            {t("export.ascii")}
            <span className="ml-auto max-w-40 truncate text-xs text-muted-foreground">
              {owner.asciiExportDescription}
            </span>
          </DropdownMenuItem>
          <DropdownMenuItem
            onClick={owner.handleCopySVG}
            disabled={!owner.artifactActionsEnabled}
          >
            <Copy className="size-4" />
            {t("export.copySvg")}
          </DropdownMenuItem>
          <DropdownMenuItem
            onClick={owner.handleExportDrawListBinary}
            disabled={!owner.artifactActionsEnabled}
          >
            <Download className="size-4" />
            {t("export.drawListBinary")}
            <span className="ml-auto font-mono text-xs text-muted-foreground">.mdlb</span>
          </DropdownMenuItem>
          <DropdownMenuItem
            onClick={owner.handleExportDrawListJson}
            disabled={!owner.artifactActionsEnabled}
          >
            <FileText className="size-4" />
            {t("export.drawListJson")}
            <span className="ml-auto font-mono text-xs text-muted-foreground">.drawlist.json</span>
          </DropdownMenuItem>
          {compact && (
            <>
              <DropdownMenuSeparator />
              <DropdownMenuLabel>{t("toolbar.svgProducer")}</DropdownMenuLabel>
              <DropdownMenuRadioGroup value={owner.svgProfile} aria-label={t("toolbar.svgProducer")}
                onValueChange={(value) => {
                  if (isMermanSvgProfile(value)) useAppStore.getState().setSvgProfile(value);
                }}>
                {MERMAN_SVG_PROFILES.map((profile) => <DropdownMenuRadioItem key={profile} value={profile}
                  aria-description={t(`svgProfileDescriptions.${profile}`)}>
                  {t(`svgProfiles.${profile}`)}
                </DropdownMenuRadioItem>)}
              </DropdownMenuRadioGroup>
            </>
          )}
          <DropdownMenuSeparator />
          <DropdownMenuLabel>{t("toolbar.svgOutput")}</DropdownMenuLabel>
          <DropdownMenuRadioGroup value={owner.svgPipeline} aria-label={t("toolbar.svgOutput")}
            onValueChange={(value) => {
              if (isMermanSvgPipeline(value)) useAppStore.getState().setSvgPipeline(value);
            }}>
            {MERMAN_SVG_PIPELINES.map((pipeline) => <DropdownMenuRadioItem key={pipeline} value={pipeline}
              aria-description={t(`svgPipelineDescriptions.${pipeline}`)}
              onSelect={(event) => event.preventDefault()}>
              {t(`svgPipelines.${pipeline}`)}
            </DropdownMenuRadioItem>)}
          </DropdownMenuRadioGroup>
          {owner.svgPipeline === "readable" && <p className="px-2 py-1.5 text-xs text-muted-foreground">
            {t("svgPipelineGuidance.browserWarning")}
          </p>}
          {owner.svgPipeline === "resvg-safe" && <p className="px-2 py-1.5 text-xs text-muted-foreground">
            {t("workbench.export.resvgBoundary")}
          </p>}
          <DropdownMenuSeparator />
          <DropdownMenuItem onClick={owner.handleCopyCode} className="items-start py-2"
            aria-label={t("workbench.export.copySource")} aria-describedby={sourceDescriptionId}>
            <Code className="mt-0.5 size-4" />
            <span>
              <span className="block">{t("workbench.export.copySource")}</span>
              <span id={sourceDescriptionId} className="mt-0.5 block text-xs leading-snug text-muted-foreground">{t("workbench.export.sourceDescription")}</span>
            </span>
          </DropdownMenuItem>
          <DropdownMenuSeparator />
          <DropdownMenuLabel>{t("workbench.export.externalRendering")}</DropdownMenuLabel>
          <p id={externalDescriptionId} className="px-2 pb-1.5 text-xs leading-snug text-muted-foreground">{t("workbench.export.externalDescription")}</p>
          <DropdownMenuItem onClick={owner.handleCopyMarkdown} aria-describedby={externalDescriptionId}>
            <FileText className="size-4" />
            {t("export.copyMarkdown")}
            <span className="ml-auto text-xs text-muted-foreground">Mermaid.ink</span>
          </DropdownMenuItem>
          <DropdownMenuItem onClick={owner.handleOpenMermaidLive} aria-describedby={externalDescriptionId}>
            <ExternalLink className="size-4" />
            {t("share.openMermaidLive")}
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>

      {children}
      <ShareMenu compact={compact} owner={owner} />
    </>
  );
}

function ShareMenu({
  compact,
  owner,
}: {
  compact: boolean;
  owner: ToolbarArtifactActionsOwner;
}) {
  const { t } = useTranslation();
  const workspaceDescriptionId = useId();
  const issueDescriptionId = useId();

  return (
    <DropdownMenu>
        <Tooltip>
          <TooltipTrigger asChild>
            <DropdownMenuTrigger asChild>
              <Button
                variant="outline"
                size={compact ? "icon-sm" : "sm"}
                className={
                  compact ? undefined : "w-8 px-0 xl:w-auto xl:px-2.5"
                }
                aria-label={t("toolbar.share")}
              >
                <Share2 className="size-4" />
                {!compact && (
                  <>
                    <span className="hidden xl:inline">{t("toolbar.share")}</span>
                    <ChevronDown className="hidden size-3 opacity-50 xl:block" />
                  </>
                )}
              </Button>
            </DropdownMenuTrigger>
          </TooltipTrigger>
          <TooltipContent>{t("toolbar.share")}</TooltipContent>
        </Tooltip>
        <DropdownMenuContent
          align="end"
          className="w-80 max-w-[calc(100vw-2rem)]"
        >
          <DropdownMenuLabel>{t("share.title")}</DropdownMenuLabel>
          <DropdownMenuSeparator />
          <DropdownMenuItem
            aria-label={t("share.workspaceLink")}
            aria-describedby={workspaceDescriptionId}
            className="items-start py-2"
            onClick={owner.handleCopyWorkspaceLink}
          >
            <Share2 className="mt-0.5 size-4" />
            <span className="min-w-0">
              <span className="block font-medium">
                {t("share.workspaceLink")}
              </span>
              <span
                id={workspaceDescriptionId}
                className="mt-0.5 block text-xs leading-snug text-muted-foreground"
              >
                {t("share.workspaceLinkDesc")}
              </span>
            </span>
          </DropdownMenuItem>
          <DropdownMenuItem
            aria-label={t("share.issueLink")}
            aria-describedby={issueDescriptionId}
            className="items-start py-2"
            onClick={owner.handleCopyIssueLink}
          >
            <Copy className="mt-0.5 size-4" />
            <span className="min-w-0">
              <span className="block font-medium">{t("share.issueLink")}</span>
              <span
                id={issueDescriptionId}
                className="mt-0.5 block text-xs leading-snug text-muted-foreground"
              >
                {t("share.issueLinkDesc")}
              </span>
            </span>
          </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
