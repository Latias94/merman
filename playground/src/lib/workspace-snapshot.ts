import type { MermaidThemeSelection } from "./mermaid-theme-name.ts";
import type { ThemeAppearancePreference } from "./theme-appearance.ts";

import type { DiagramFont } from "./diagram-font.ts";
import { DEFAULT_MERMAID_CONFIG } from "./mermaid-config.ts";
import type {
  MermanSvgPipeline,
  MermanSvgProfile,
  MermanTextMeasurementMode,
} from "../runtime/merman-core.ts";

/** Display provenance only; availability and support always come from the runtime. */
export interface ThemeDocumentLabel {
  readonly name: string;
  readonly source: "exploration" | "imported";
  readonly derivedFrom?: string;
}

export const COMPATIBILITY_MODES = ["mermaid-13", "mermaid-12"] as const;
export const SHOAL_PREFERENCES = ["auto", "on", "off"] as const;

export interface RenderPreferences {
  readonly compatibility: (typeof COMPATIBILITY_MODES)[number];
  readonly preferShoal: (typeof SHOAL_PREFERENCES)[number];
}

export function isCompatibility(value: unknown): value is RenderPreferences["compatibility"] {
  return COMPATIBILITY_MODES.some((mode) => mode === value);
}

export function isShoalPreference(value: unknown): value is RenderPreferences["preferShoal"] {
  return SHOAL_PREFERENCES.some((preference) => preference === value);
}

export interface WorkspaceSnapshot extends RenderPreferences {
  readonly code: string;
  readonly mermaidConfig: string;
  readonly diagramTheme: MermaidThemeSelection;
  readonly themePresetId: string | null;
  readonly themeDocumentJson: string | null;
  readonly themeDocumentLabel?: ThemeDocumentLabel | null;
  readonly themeAppearance?: ThemeAppearancePreference;
  readonly svgPipeline: MermanSvgPipeline;
  readonly svgProfile: MermanSvgProfile;
  readonly textMeasurementMode: MermanTextMeasurementMode;
  readonly diagramFont: DiagramFont;
}

// Snapshots saved before v0.13 omit these settings.
export type WorkspaceSnapshotInput = Omit<WorkspaceSnapshot, keyof RenderPreferences> & Partial<RenderPreferences>;

export const DEFAULT_RENDER_PREFERENCES = Object.freeze({
  compatibility: "mermaid-13",
  preferShoal: "auto",
} satisfies RenderPreferences);

export const DEFAULT_WORKSPACE_SNAPSHOT: Readonly<WorkspaceSnapshot> =
  Object.freeze({
    ...DEFAULT_RENDER_PREFERENCES,
    code: `flowchart TD
    A[Start] --> B{Condition?}
    B -->|Yes| C[Execute]
    B -->|No| D[End]
    C --> D`,
    mermaidConfig: DEFAULT_MERMAID_CONFIG,
    diagramTheme: "auto",
    themePresetId: null,
    themeDocumentJson: null,
    svgPipeline: "parity",
    svgProfile: "parity",
    textMeasurementMode: "browser",
    diagramFont: "inherit",
  });
