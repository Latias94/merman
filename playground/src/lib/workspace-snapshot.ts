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

export interface WorkspaceSnapshot {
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

export const DEFAULT_WORKSPACE_SNAPSHOT: Readonly<WorkspaceSnapshot> =
  Object.freeze({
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
