import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { useShallow } from "zustand/react/shallow";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { BuildIdentity } from "@/src/components/BuildIdentity";
import { useAppStore } from "@/src/store";
import {
  selectCurrentDetectionValidity,
  selectCurrentDiagramType,
  selectCurrentMermanRenderFailure,
  selectCurrentMermaidRenderFailure,
  selectVisibleMermanRenderTelemetry,
  useRenderCoordinator,
} from "@/src/runtime/use-render-coordinator";
import { cn } from "@/lib/utils";
import type { MermanSvgTelemetry } from "@/src/runtime/merman-core";
import {
  selectMermanFacade,
  selectMermanFailure,
  selectMermanStatus,
  useMermanRuntime,
} from "@/src/runtime/use-merman-runtime";

export function StatusBar() {
  const { t } = useTranslation();
  const {
    code,
    diagramTheme,
    svgPipeline,
    textMeasurementMode,
    diagramFont,
    themePresetId,
    themeDocumentJson,
    themeDocumentLabel,
    themeAppearance,
  } = useAppStore(
    useShallow((state) => ({
      code: state.code,
      diagramFont: state.diagramFont,
      diagramTheme: state.diagramTheme,
      svgPipeline: state.svgPipeline,
      textMeasurementMode: state.textMeasurementMode,
      themePresetId: state.themePresetId,
      themeDocumentJson: state.themeDocumentJson,
      themeDocumentLabel: state.themeDocumentLabel,
      themeAppearance: state.themeAppearance,
    })),
  );
  const diagramType = useRenderCoordinator(selectCurrentDiagramType);
  const detectionValidity = useRenderCoordinator(
    selectCurrentDetectionValidity,
  );
  const telemetry = useRenderCoordinator(selectVisibleMermanRenderTelemetry);
  const mermanRenderFailure = useRenderCoordinator(
    selectCurrentMermanRenderFailure,
  );
  const mermaidRenderFailure = useRenderCoordinator(
    selectCurrentMermaidRenderFailure,
  );
  const runtimeStatus = useMermanRuntime(selectMermanStatus);
  const facade = useMermanRuntime(selectMermanFacade);
  const runtimeFailure = useMermanRuntime(selectMermanFailure);
  const runtimeMetadata = useMemo(
    () => ({
      capabilities: facade?.runtimeCatalog().capabilities ?? null,
    }),
    [facade],
  );
  const { capabilities } = runtimeMetadata;
  const runtimeLabel = facade
    ? `${t("status.ready")} ${facade.packageVersion}`
    : t(runtimeStatus === "error" ? "status.error" : "status.loading");

  const lineCount = code.split("\n").length;
  const charCount = code.length;

  const getDiagramTypeLabel = () => {
    const typeKey = `diagramTypes.${diagramType}`;
    return t(typeKey, { defaultValue: diagramType });
  };

  return (
    <footer className="flex h-8 shrink-0 items-center justify-between gap-3 overflow-hidden border-t bg-card px-3 text-xs text-muted-foreground sm:px-4">
      <div className="flex min-w-0 shrink items-center gap-3 sm:gap-4">
        <span className="flex min-w-0 items-center gap-1.5">
          <span
            aria-hidden="true"
            className={cn(
              "size-2 rounded-full",
              detectionValidity === "valid"
                ? "bg-green-500"
                : detectionValidity === "recoverable-invalid"
                  ? "bg-yellow-500"
                  : "bg-muted-foreground",
            )}
          />
          <span className="truncate">
            {getDiagramTypeLabel()}
            {detectionValidity === "recoverable-invalid" &&
              ` · ${t("status.syntaxIssues")}`}
          </span>
        </span>
        <span className="shrink-0">
          {lineCount} {t("status.lines")}
        </span>
        <span className="hidden shrink-0 sm:inline">
          {charCount} {t("status.chars")}
        </span>
      </div>
      <div
        role="region"
        aria-label={t("status.renderingStatus")}
        tabIndex={0}
        className="scrollbar-thin flex min-w-0 items-center gap-3 overflow-x-auto rounded-sm focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring sm:gap-4"
      >
        {telemetry && <SvgTelemetryPill telemetry={telemetry} />}
        <span className="shrink-0 whitespace-nowrap" aria-live="polite">
          {t("status.wasm")}: {runtimeLabel}
        </span>
        <BuildIdentity />
        {runtimeFailure && (
          <span
            className="hidden max-w-52 truncate text-destructive sm:inline"
            title={runtimeFailure.message}
          >
            {runtimeFailure.stage}: {runtimeFailure.message}
          </span>
        )}
        {[mermanRenderFailure, mermaidRenderFailure].map((failure) => {
          if (!failure) return null;
          const engine = failure.engine === "merman" ? "Merman" : "Mermaid JS";
          const label = `${engine} · ${failure.stage}: ${failure.message}`;
          return (
            <span
              key={failure.engine}
              className="hidden max-w-64 truncate text-destructive md:inline"
              data-merman-status-error-engine={failure.engine}
              title={label}
            >
              {label}
            </span>
          );
        })}
        {capabilities && (
          <span className="hidden shrink-0 md:inline">
            {t("status.editorLanguage")}:{" "}
            {capabilities.capability_ids.includes("editor")
              ? t("status.enabled")
              : t("status.disabled")}
          </span>
        )}
        <span className="hidden shrink-0 lg:inline" data-testid="status-appearance">
          {t("status.theme")}: {themeDocumentJson
            ? themeDocumentLabel?.name ?? t("themeWorkshop.custom")
            : themePresetId
              ? themePresetId
              : t(`themes.${diagramTheme}`, { defaultValue: diagramTheme })}
          {themeAppearance !== "default" && ` · ${t(`appearanceMode.${themeAppearance}`)}`}
        </span>
        <span className="hidden shrink-0 xl:inline">
          {t("status.svgOutput")}: {t(`svgPipelines.${svgPipeline}`)}
        </span>
        <span className="hidden 2xl:inline">
          {t("status.measurement")}:{" "}
          {t(`textMeasurement.${textMeasurementMode}`)}
        </span>
        <span className="hidden 2xl:inline">
          {t("status.font")}: {t(`diagramFonts.${diagramFont}`)}
        </span>
      </div>
    </footer>
  );
}

function SvgTelemetryPill({ telemetry }: { telemetry: MermanSvgTelemetry }) {
  const { t } = useTranslation();
  const { effectiveSvgProfile, requestedSvgProfile, svgBytes, renderMs } = telemetry;
  const fellBack = requestedSvgProfile === "auto" && effectiveSvgProfile === "parity";
  const pill = (
    <span data-testid="svg-telemetry" data-compatibility={telemetry.compatibility}
      data-prefer-shoal={telemetry.preferShoal} tabIndex={fellBack ? 0 : undefined}
      className="shrink-0 whitespace-nowrap rounded-full border bg-muted px-2 py-0.5 font-medium text-foreground tabular-nums focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring">
      {t("status.svgTelemetry", {
        profile: t(`svgProfiles.${effectiveSvgProfile}`),
        size: (svgBytes / 1000).toFixed(1),
        time: renderMs.toFixed(1),
      })}
    </span>
  );
  return fellBack ? (
    <Tooltip>
      <TooltipTrigger asChild>{pill}</TooltipTrigger>
      <TooltipContent side="top" sideOffset={6} className="max-w-64">
        {t("status.svgProfileFallback")}
      </TooltipContent>
    </Tooltip>
  ) : pill;
}
