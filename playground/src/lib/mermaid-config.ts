import type { Mermaid, MermaidConfig } from "mermaid";

import { MERMAID_LAYOUT_MODULE_IDS } from "../generated/mermaid-reference.ts";
import { diagramFontStack, type DiagramFont } from "./diagram-font.ts";
import { isMermaidThemeSelection, normalizeMermaidThemeSelection, type ThemeName } from "./mermaid-theme-name.ts";

export type MermaidConfigObject = Record<string, unknown>;

export interface MermaidConfigBuildOptions {
  diagramFont?: DiagramFont;
}

const HOST_ONLY_SITE_KEYS = new Set([
  "secure", "securityLevel", "security_level", "startOnLoad", "start_on_load",
  "suppressErrorRendering", "suppress_error_rendering", "maxTextSize", "max_text_size",
  "maxEdges", "max_edges", "themeCSS", "theme_css", "dompurifyConfig", "dompurify_config",
]);

const PROTOTYPE_POLLUTION_KEYS = new Set(["__proto__", "constructor", "prototype"]);

// Map-valued config sections whose keys are user data (node IDs, filenames, extensions)
// rather than Mermaid config keywords.
const LITERAL_DICTIONARY_FIELDS = new Map<string, ReadonlySet<string>>([
  ["sankey", new Set(["nodeColors"])],
  ["treeView", new Set(["filenameIcons", "extensionIcons"])],
  ["grid", new Set(["placements"])],
]);

const REFERENCE_LAYOUTS = new Set([
  "dagre", "elk", "elk.stress", "elk.force", "elk.mrtree", "elk.sporeOverlap", "elk.box", "elk.rectpacking",
  "cose-bilkent", "grid", "layered", "swimlane", "shoal", ...MERMAID_LAYOUT_MODULE_IDS,
]);
const REFERENCE_FLOWCHART_CURVES = new Set([
  "basis", "bumpX", "bumpY", "cardinal", "catmullRom", "linear", "monotoneX", "monotoneY",
  "natural", "step", "stepAfter", "stepBefore", "rounded",
]);

type ReferenceFields = Readonly<Record<string, (value: unknown) => boolean>>;

const REFERENCE_APPEARANCE_FIELDS = {
  layout: (value: unknown) => typeof value === "string" && REFERENCE_LAYOUTS.has(value),
  look: (value: unknown) => value === "classic" || value === "neo" || value === "handDrawn",
  htmlLabels: (value: unknown) => typeof value === "boolean",
} satisfies ReferenceFields;

const REFERENCE_ROOT_FIELDS = {
  ...REFERENCE_APPEARANCE_FIELDS,
  darkMode: (value: unknown) => typeof value === "boolean",
  fontFamily: isReferenceFontStack,
} satisfies ReferenceFields;

const REFERENCE_FLOWCHART_FIELDS = {
  ...REFERENCE_APPEARANCE_FIELDS,
  theme: (value: unknown) => value === "null" || isKnownThemeName(value),
  htmlLabels: (value: unknown) => value === null || typeof value === "boolean",
  curve: (value: unknown) => typeof value === "string" && REFERENCE_FLOWCHART_CURVES.has(value),
} satisfies ReferenceFields;

const REFERENCE_THEME_VARIABLES = {
  fontFamily: isReferenceFontStack,
  primaryColor: (value: unknown) => typeof value === "string" && value.length === 7 && /^#[\da-f]{6}$/i.test(value),
} satisfies ReferenceFields;

export const DEFAULT_MERMAID_CONFIG = "{\n}\n";

export function parseMermaidConfigJson(configJson: string): MermaidConfigObject {
  const trimmed = configJson.trim();
  if (!trimmed) {
    return {};
  }

  const parsed = JSON.parse(trimmed) as unknown;
  if (!isPlainObject(parsed)) {
    throw new Error("Mermaid config must be a JSON object.");
  }
  return parsed;
}

export function formatMermaidConfigJson(configJson: string): string {
  return `${JSON.stringify(parseMermaidConfigJson(configJson), null, 2)}\n`;
}

export function buildMermaidConfig(
  configJson: string,
  theme: string,
  options: MermaidConfigBuildOptions = {}
): MermaidConfigObject {
  const config = { ...parseMermaidConfigJson(configJson) };
  const normalizedTheme = normalizeMermaidThemeSelection(theme);
  if (normalizedTheme !== "auto" && config.theme === undefined) {
    config.theme = normalizedTheme;
  }
  const fontFamily = options.diagramFont && diagramFontStack(options.diagramFont);
  if (fontFamily) {
    applyDiagramFont(config, fontFamily);
  }
  return config;
}

export function buildMermaidSiteConfig(
  configJson: string,
  theme: string,
  options: MermaidConfigBuildOptions & { nativeTheme?: boolean } = {},
): Readonly<MermaidConfigObject> {
  const config = parseMermaidConfigJson(configJson);
  if (options.nativeTheme) {
    delete config.theme;
    for (const [key, section] of Object.entries(config)) {
      if (key !== "themeVariables" && key !== "theme_variables" && isPlainObject(section)) {
        delete section.theme;
      }
    }
  } else if (config.theme !== "null" && !isKnownThemeName(config.theme)) {
    if (isKnownThemeName(theme)) config.theme = theme;
    else delete config.theme;
  }
  const fontFamily = options.diagramFont && diagramFontStack(options.diagramFont);
  if (fontFamily) applyDiagramFont(config, fontFamily);
  freezeSiteConfig(config);
  return config;
}

export function pendingMermanSitePaletteIssue(config: Readonly<MermaidConfigObject>, palette: string): string | null {
  if (config.theme !== "null" || !isKnownThemeName(palette) || palette === "default") return null;
  return `Merman cannot combine site_config.theme "null" with the "${palette}" palette. ` +
    `Use the default palette, or remove the editor's root theme and set config.theme to 'null' in the diagram's frontmatter.`;
}

export function readMermanResolvedTheme(layoutJson: string): ThemeName | "null" {
  const snapshot = JSON.parse(layoutJson) as { meta?: { effective_config?: { theme?: unknown } } } | null;
  const theme = snapshot?.meta?.effective_config?.theme;
  if (theme === "null" || isKnownThemeName(theme)) return theme;
  throw new Error("Merman layout did not report a resolved Mermaid theme.");
}

export function initializeReferenceMermaid(
  mermaid: Pick<Mermaid, "initialize" | "mermaidAPI">,
  configJson: string,
  theme: string,
  options: MermaidConfigBuildOptions = {},
): string | null {
  const { theme: requestedTheme, flowchart, themeVariables, ...root } = parseMermaidConfigJson(configJson);
  const config = projectReferenceFields(root, REFERENCE_ROOT_FIELDS, "site_config");
  if (flowchart !== undefined) {
    config.flowchart = projectReferenceFields(flowchart, REFERENCE_FLOWCHART_FIELDS, "site_config.flowchart");
  }
  if (themeVariables !== undefined) {
    config.themeVariables = projectReferenceFields(themeVariables, REFERENCE_THEME_VARIABLES, "site_config.themeVariables");
  }
  const palette = isKnownThemeName(requestedTheme) ? requestedTheme : theme;
  if (isKnownThemeName(palette)) config.theme = palette;
  const fontFamily = options.diagramFont && diagramFontStack(options.diagramFont);
  if (fontFamily) applyDiagramFont(config, fontFamily);

  const api = mermaid.mermaidAPI;
  api.reset();
  const initialization: MermaidConfig = { ...config, startOnLoad: false, securityLevel: "loose" };
  mermaid.initialize(initialization);
  if (requestedTheme === "null") api.updateSiteConfig({ theme: "null" });
  return initialization.theme ?? api.defaultConfig.theme ?? null;
}

function projectReferenceFields(value: unknown, fields: ReferenceFields, path: string): MermaidConfigObject {
  if (!isPlainObject(value)) throw new Error(`${path} must be a JSON object for the Mermaid reference renderer.`);
  const config: MermaidConfigObject = {};
  for (const [key, setting] of Object.entries(value)) {
    if (!Object.hasOwn(fields, key)) {
      throw new Error(`${path}.${key} is not available in the Mermaid reference Config Editor.`);
    }
    if (!fields[key](setting)) {
      throw new Error(`${path}.${key} is not an admitted value for the Mermaid reference renderer.`);
    }
    config[key] = setting;
  }
  return config;
}

function isReferenceFontStack(value: unknown): boolean {
  if (typeof value !== "string") return false;
  return value.split(",").every((item) => {
    const family = item.trim();
    return /^(?:[\p{L}\p{M}\p{N}_ -]+|'[\p{L}\p{M}\p{N}_ -]+'|"[\p{L}\p{M}\p{N}_ -]+")$/u.test(family);
  });
}

type SiteConfigScope =
  | { kind: "root" }
  | { kind: "section"; fields: ReadonlySet<string> }
  | { kind: "dictionary" }
  | { kind: "other" };

function nextSiteConfigScope(scope: SiteConfigScope, key: string, value: object): SiteConfigScope {
  if (!isPlainObject(value)) return { kind: "other" };
  if (scope.kind === "root") {
    const fields = LITERAL_DICTIONARY_FIELDS.get(key);
    return fields ? { kind: "section", fields } : { kind: "other" };
  }
  if (scope.kind === "section" && scope.fields.has(key)) {
    return { kind: "dictionary" };
  }
  return { kind: "other" };
}

function freezeSiteConfig(config: MermaidConfigObject): void {
  const pending: { value: object; path: string; scope: SiteConfigScope }[] = [
    { value: config, path: "site_config", scope: { kind: "root" } },
  ];
  while (pending.length > 0) {
    const current = pending.pop()!;
    const isLiteralDictionary = current.scope.kind === "dictionary";
    for (const [key, value] of Object.entries(current.value)) {
      const path = `${current.path}.${key}`;
      if (
        PROTOTYPE_POLLUTION_KEYS.has(key) ||
        (!isLiteralDictionary && (HOST_ONLY_SITE_KEYS.has(key) || key.startsWith("__")))
      ) {
        throw new Error(`${path} is not available in the Config Editor.`);
      }
      if (typeof value === "number" && !Number.isFinite(value)) {
        throw new Error(`${path} must be a finite number.`);
      }
      if (value && typeof value === "object") {
        pending.push({ value, path, scope: nextSiteConfigScope(current.scope, key, value) });
      }
    }
    Object.freeze(current.value);
  }
}

function isKnownThemeName(value: unknown): value is ThemeName {
  return typeof value === "string" && value !== "auto" && isMermaidThemeSelection(value);
}

function isPlainObject(value: unknown): value is MermaidConfigObject {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function applyDiagramFont(config: MermaidConfigObject, fontFamily: string) {
  config.fontFamily ??= fontFamily;
  const themeVariables = isPlainObject(config.themeVariables)
    ? { ...config.themeVariables }
    : {};
  themeVariables.fontFamily ??= config.fontFamily;
  config.themeVariables = themeVariables;
}
