import type { ResolvedTheme, ThemeAppearance } from "./theme-selection.js";

export type RenderFormat = "svg" | "ascii" | "unicode" | "png" | "pdf";
export type SvgProfileSetting = "auto" | "compact" | "parity";
export type RenderCompatibilitySetting = "mermaid-13" | "mermaid-12";
export type RenderLayoutSetting =
  | "auto"
  | "shoal"
  | "dagre"
  | "elk"
  | "cose-bilkent"
  | "grid"
  | "layered"
  | "tidy-tree";
export type PreferShoalSetting = "auto" | "on" | "off";

export interface RenderSettings {
  svgProfile: SvgProfileSetting;
  compatibility: RenderCompatibilitySetting;
  layout: RenderLayoutSetting;
  preferShoal: PreferShoalSetting;
}

export const DEFAULT_RENDER_SETTINGS: RenderSettings = {
  svgProfile: "auto",
  compatibility: "mermaid-13",
  layout: "auto",
  preferShoal: "auto",
};

export function isFitWidth(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value) && value > 0;
}

export interface DiagramRenderSettings {
  theme?: string;
  themeFileContent?: string;
  themeAppearance?: ThemeAppearance;
  background?: string;
  svgProfile?: SvgProfileSetting;
  compatibility?: RenderCompatibilitySetting;
  layout?: RenderLayoutSetting;
  preferShoal?: PreferShoalSetting;
  svgOutlines?: boolean;
}

export function hasAdvancedRenderOptions(settings: DiagramRenderSettings): boolean {
  return (
    settings.svgOutlines === true ||
    (settings.svgProfile !== undefined && settings.svgProfile !== "auto") ||
    settings.compatibility === "mermaid-12" ||
    (settings.layout !== undefined && settings.layout !== "auto") ||
    (settings.preferShoal !== undefined && settings.preferShoal !== "auto")
  );
}

export function renderSettingsSignature(settings: RenderSettings | undefined): string | undefined {
  if (!settings) {
    return undefined;
  }
  const normalized: Partial<RenderSettings> = {};
  if (settings.svgProfile !== "auto") {
    normalized.svgProfile = settings.svgProfile;
  }
  if (settings.compatibility !== "mermaid-13") {
    normalized.compatibility = settings.compatibility;
  }
  if (settings.layout !== "auto") {
    normalized.layout = settings.layout;
  }
  if (settings.preferShoal !== "auto") {
    normalized.preferShoal = settings.preferShoal;
  }
  return Object.keys(normalized).length > 0 ? JSON.stringify(normalized) : undefined;
}

export function resolvedRenderSettings(
  theme: ResolvedTheme | undefined,
  background?: string,
  render?: Partial<RenderSettings>,
): DiagramRenderSettings {
  const settings: DiagramRenderSettings = {
    theme: theme?.theme,
    themeFileContent: theme?.themeFileContent,
    themeAppearance: theme?.effectiveAppearance,
    background,
  };
  if (render?.svgProfile && render.svgProfile !== "auto") {
    settings.svgProfile = render.svgProfile;
  }
  if (render?.compatibility === "mermaid-12") {
    settings.compatibility = render.compatibility;
  }
  if (render?.layout && render.layout !== "auto") {
    settings.layout = render.layout;
  }
  if (render?.preferShoal && render.preferShoal !== "auto") {
    settings.preferShoal = render.preferShoal;
  }
  return settings;
}

export function renderMermanArgs(request: DiagramRenderSettings & {
  format: RenderFormat;
  outputPath?: string;
  themeFilePath?: string;
  inputKind?: "svg";
}): string[] {
  const args = [
    "render",
    "-",
    "--output",
    request.outputPath ?? "-",
    "--format",
    request.format,
    "--quiet",
  ];
  const theme = request.themeFilePath ?? request.theme;
  if (theme && theme !== "source") {
    args.push("--theme", theme);
    if (request.themeAppearance) {
      args.push("--appearance", request.themeAppearance, "--theme-precedence", "host");
    }
  }
  if (request.inputKind) {
    args.push("--input-kind", request.inputKind);
  }
  if (request.format === "ascii" || request.format === "unicode") {
    if (theme && theme !== "source") {
      args.push("--ascii-color", "truecolor");
    }
  } else {
    if (request.background) {
      args.push("--background", request.background);
    }
    if (request.inputKind !== "svg") {
      if (request.compatibility === "mermaid-12") {
        args.push("--compat", "mermaid-12");
      }
      if (
        (request.svgProfile === "compact" || request.svgProfile === "parity") &&
        !(request.compatibility === "mermaid-12" && request.svgProfile === "compact")
      ) {
        args.push("--svg-profile", request.svgProfile);
      }
      if (request.layout && request.layout !== "auto") {
        args.push("--layout", request.layout);
      } else if (request.preferShoal === "on") {
        args.push("--prefer-shoal");
      } else if (request.preferShoal === "off") {
        args.push("--no-prefer-shoal");
      }
      if (request.format === "svg" && request.svgOutlines === true) {
        args.push("--svg-outlines");
      }
    }
  }
  return args;
}
