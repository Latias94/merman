import { create } from "zustand";
import { DEFAULT_ASCII_PRESENTATION, type AsciiPresentation } from "../lib/ascii-support.ts";
import type { MermaidThemeSelection } from "../lib/mermaid-theme-name.ts";
import type { DiagramFont } from "../lib/diagram-font.ts";
import type {
  ShareViewWarning,
  StartupShareHydration,
} from "../lib/share-view.ts";
import {
  DEFAULT_RENDER_PREFERENCES,
  DEFAULT_WORKSPACE_SNAPSHOT,
  type RenderPreferences,
  type WorkspaceSnapshotInput,
  type WorkspaceSnapshot,
} from "../lib/workspace-snapshot.ts";
import type {
  MermanSvgPipeline,
  MermanSvgProfile,
  MermanTextMeasurementMode,
} from "../runtime/merman-core.ts";
import { isPositiveCssWidth } from "../runtime/render-viewport.ts";
import {
  DEFAULT_SVG_PRESENTATION_MODE,
  type SvgPresentationMode,
} from "../lib/svg-presentation.ts";
import {
  appearanceChanged,
  selectDiagramAppearance,
  themeChoiceFields,
  undoAppearanceFields,
  type AppearanceChange,
  type DiagramAppearance,
  type DiagramThemeChoice,
  type ThemeDocumentLabel,
} from "../lib/diagram-appearance.ts";
import type { ThemeAppearancePreference } from "../lib/theme-appearance.ts";

export type Theme = MermaidThemeSelection;
export type UITheme = "light" | "dark" | "system";
export type ResolvedUITheme = Exclude<UITheme, "system">;
export type EditorMode = "code" | "config";
export type PreviewMode = "svg" | "canvas" | "ascii" | "compare" | "diagnostics";
export type PreviewBacking = "automatic" | "light" | "dark" | "transparency";
export type WorkspacePane = "editor" | "preview";
export type TextMeasurementMode = MermanTextMeasurementMode;
export type SvgPipeline = MermanSvgPipeline;
export type { SvgPresentationMode };
export type { DiagramFont };
export { DEFAULT_WORKSPACE_SNAPSHOT, type WorkspaceSnapshot };

export interface AppState extends RenderPreferences {
  // Editor state
  code: string;
  setCode: (code: string) => void;
  documentRevision: number;
  replaceDocument: (code: string) => void;
  mermaidConfig: string;
  setMermaidConfig: (config: string) => void;
  editorMode: EditorMode;
  setEditorMode: (mode: EditorMode) => void;

  // Diagram rendering
  diagramTheme: Theme;
  themePresetId: string | null;
  themeDocumentJson: string | null;
  themeDocumentLabel: ThemeDocumentLabel | null;
  themeAppearance: ThemeAppearancePreference;
  setThemeAppearance: (appearance: ThemeAppearancePreference) => void;
  themePanelOpen: boolean;
  openThemePanel: () => void;
  closeThemePanel: () => void;
  selectTheme: (choice: DiagramThemeChoice) => void;
  appearanceHistory: readonly AppearanceChange[];
  undoAppearance: () => boolean;
  setCompatibility: (mode: RenderPreferences["compatibility"]) => void;
  setPreferShoal: (preference: RenderPreferences["preferShoal"]) => void;
  applyComparePreset: (mode: RenderPreferences["compatibility"]) => void;
  svgPipeline: SvgPipeline;
  setSvgPipeline: (pipeline: SvgPipeline) => void;
  svgProfile: MermanSvgProfile;
  setSvgProfile: (profile: MermanSvgProfile) => void;
  textMeasurementMode: TextMeasurementMode;
  setTextMeasurementMode: (mode: TextMeasurementMode) => void;
  diagramFont: DiagramFont;
  setDiagramFont: (font: DiagramFont) => void;
  applyWorkspaceSnapshot: (snapshot: WorkspaceSnapshotInput) => void;
  shareViewWarning: Readonly<ShareViewWarning> | null;
  applyStartupShareHydration: (hydration: StartupShareHydration) => void;

  // Workbench theme
  uiTheme: UITheme;
  resolvedTheme: ResolvedUITheme;
  setUITheme: (theme: UITheme) => void;

  // Workspace navigation
  workspacePane: WorkspacePane;
  setWorkspacePane: (pane: WorkspacePane) => void;
  previewMode: PreviewMode;
  setPreviewMode: (mode: PreviewMode) => void;
  asciiPresentation: AsciiPresentation;
  setAsciiPresentation: (options: Partial<AsciiPresentation>) => void;
  shoalPreviewWidth: number | null;
  setShoalPreviewWidth: (width: number | null) => void;
  svgPresentationMode: SvgPresentationMode;
  setSvgPresentationMode: (mode: SvgPresentationMode) => void;
  showSvgBounds: boolean;
  setShowSvgBounds: (show: boolean) => void;
  previewBacking: PreviewBacking;
  setPreviewBacking: (backing: PreviewBacking) => void;
}

export function selectWorkspaceSnapshot(
  state: Pick<AppState, keyof WorkspaceSnapshot>,
): WorkspaceSnapshot {
  return {
    code: state.code,
    mermaidConfig: state.mermaidConfig,
    diagramTheme: state.diagramTheme,
    themePresetId: state.themePresetId,
    themeDocumentJson: state.themeDocumentJson,
    ...(state.themeDocumentLabel ? { themeDocumentLabel: state.themeDocumentLabel } : {}),
    ...(state.themeAppearance && state.themeAppearance !== "default" ? { themeAppearance: state.themeAppearance } : {}),
    compatibility: state.compatibility,
    preferShoal: state.preferShoal,
    svgPipeline: state.svgPipeline,
    svgProfile: state.svgProfile,
    textMeasurementMode: state.textMeasurementMode,
    diagramFont: state.diagramFont,
  };
}

function restoreWorkspace(snapshot: WorkspaceSnapshotInput, state: AppState) {
  return {
    ...snapshot,
    compatibility: snapshot.compatibility ?? DEFAULT_RENDER_PREFERENCES.compatibility,
    preferShoal: snapshot.preferShoal ?? DEFAULT_RENDER_PREFERENCES.preferShoal,
    documentRevision: state.documentRevision + 1,
    themeDocumentLabel: snapshot.themeDocumentLabel ?? null,
    themeAppearance: snapshot.themeAppearance ?? "default",
    appearanceHistory: [],
    themePanelOpen: false,
  };
}

function getInitialUITheme(): UITheme {
  if (typeof window === "undefined") return "dark";
  try {
    const stored = localStorage.getItem("merman-ui-theme");
    if (stored === "light" || stored === "dark" || stored === "system") {
      return stored;
    }
  } catch {
    // Storage can be unavailable in hardened browsing contexts.
  }
  return "dark";
}

function resolveUITheme(
  uiTheme: UITheme,
  systemDark = systemPrefersDark(),
): ResolvedUITheme {
  return uiTheme === "system" ? (systemDark ? "dark" : "light") : uiTheme;
}

function systemPrefersDark(): boolean {
  return typeof window === "undefined"
    ? true
    : window.matchMedia("(prefers-color-scheme: dark)").matches;
}

function persistUITheme(uiTheme: UITheme): void {
  try {
    localStorage.setItem("merman-ui-theme", uiTheme);
  } catch {
    // Theme selection still applies for this session when storage is unavailable.
  }
}

function applyResolvedTheme(resolvedTheme: ResolvedUITheme): void {
  if (typeof document === "undefined") return;
  const root = document.documentElement;
  root.classList.toggle("dark", resolvedTheme === "dark");
  root.classList.toggle("light", resolvedTheme === "light");
  root.dataset.theme = resolvedTheme;
  root.style.colorScheme = resolvedTheme;
  document
    .querySelector('meta[name="theme-color"]')
    ?.setAttribute("content", resolvedTheme === "dark" ? "#121816" : "#f7faf8");
}

const initialUITheme = getInitialUITheme();
const initialResolvedTheme = resolveUITheme(initialUITheme);

const COMPARE_PRESETS = {
  "mermaid-12": { compatibility: "mermaid-12", preferShoal: "auto", svgProfile: "parity" },
  "mermaid-13": { compatibility: "mermaid-13", preferShoal: "auto", svgProfile: "auto" },
} as const;

export function selectComparePresets(state: Pick<AppState, "compatibility" | "preferShoal" | "svgProfile">) {
  return Object.values(COMPARE_PRESETS).filter((preset) =>
    preset.compatibility !== state.compatibility || preset.preferShoal !== state.preferShoal || preset.svgProfile !== state.svgProfile,
  );
}

export const useAppStore = create<AppState>((set, get) => {
  function changeAppearance(fields: Partial<DiagramAppearance>): void {
    const state = get();
    const before = selectDiagramAppearance(state);
    const after = { ...before, ...fields };
    if (!appearanceChanged(before, after)) return;
    set({ ...fields, appearanceHistory: [...state.appearanceHistory.slice(-31), { before, after }] });
  }

  return {
    // Editor state
    code: DEFAULT_WORKSPACE_SNAPSHOT.code,
    setCode: (code) => set({ code }),
    documentRevision: 0,
    replaceDocument: (code) => set((state) => ({ code, documentRevision: state.documentRevision + 1 })),
    mermaidConfig: DEFAULT_WORKSPACE_SNAPSHOT.mermaidConfig,
    setMermaidConfig: (mermaidConfig) => set({ mermaidConfig }),
    editorMode: "code",
    setEditorMode: (editorMode) => set({ editorMode }),

    // Diagram rendering
    diagramTheme: DEFAULT_WORKSPACE_SNAPSHOT.diagramTheme,
    themePresetId: DEFAULT_WORKSPACE_SNAPSHOT.themePresetId,
    themeDocumentJson: DEFAULT_WORKSPACE_SNAPSHOT.themeDocumentJson,
    themeDocumentLabel: null,
    themeAppearance: "default",
    setThemeAppearance: (themeAppearance) => changeAppearance({ themeAppearance }),
    themePanelOpen: false,
    openThemePanel: () => set({ themePanelOpen: true }),
    closeThemePanel: () => set({ themePanelOpen: false }),
    selectTheme: (choice) => changeAppearance(themeChoiceFields(choice)),
    appearanceHistory: [],
    undoAppearance: () => {
      const state = get();
      const history = [...state.appearanceHistory];
      while (history.length > 0) {
        const change = history.pop()!;
        const fields = undoAppearanceFields(selectDiagramAppearance(state), change);
        if (Object.keys(fields).length > 0) {
          set({ ...fields, appearanceHistory: history });
          return true;
        }
      }
      set({ appearanceHistory: [] });
      return false;
    },
    ...DEFAULT_RENDER_PREFERENCES,
    setCompatibility: (compatibility) => set({ compatibility }),
    setPreferShoal: (preferShoal) => set({ preferShoal }),
    applyComparePreset: (compatibility) => set(COMPARE_PRESETS[compatibility]),
    svgPipeline: DEFAULT_WORKSPACE_SNAPSHOT.svgPipeline,
    setSvgPipeline: (svgPipeline) => set({ svgPipeline }),
    svgProfile: DEFAULT_WORKSPACE_SNAPSHOT.svgProfile,
    setSvgProfile: (svgProfile) => set({ svgProfile }),
    textMeasurementMode: DEFAULT_WORKSPACE_SNAPSHOT.textMeasurementMode,
    setTextMeasurementMode: (textMeasurementMode) => set({ textMeasurementMode }),
    diagramFont: DEFAULT_WORKSPACE_SNAPSHOT.diagramFont,
    setDiagramFont: (diagramFont) => changeAppearance({ diagramFont }),
    applyWorkspaceSnapshot: (snapshot) => set((state) => restoreWorkspace(snapshot, state)),
    shareViewWarning: null,
    applyStartupShareHydration: ({ workspace, view, warning }) =>
      set((state) => ({
        ...restoreWorkspace(workspace, state),
        workspacePane: view.workspacePane,
        editorMode: view.editorMode,
        previewMode: view.previewMode,
        svgPresentationMode: view.svgPresentationMode,
        showSvgBounds: view.showSvgBounds,
        shareViewWarning: warning,
      })),

    // Workbench theme
    uiTheme: initialUITheme,
    resolvedTheme: initialResolvedTheme,
    setUITheme: (uiTheme) => {
      const resolvedTheme = resolveUITheme(uiTheme);
      persistUITheme(uiTheme);
      applyResolvedTheme(resolvedTheme);
      set({ uiTheme, resolvedTheme });
    },

    // Workspace navigation
    workspacePane: "editor",
    setWorkspacePane: (workspacePane) => set({ workspacePane }),
    previewMode: "svg",
    setPreviewMode: (previewMode) => set({ previewMode }),
    asciiPresentation: DEFAULT_ASCII_PRESENTATION,
    setAsciiPresentation: (options) => set((state) => ({ asciiPresentation: { ...state.asciiPresentation, ...options } })),
    shoalPreviewWidth: null,
    setShoalPreviewWidth: (shoalPreviewWidth) => {
      if ((shoalPreviewWidth === null || isPositiveCssWidth(shoalPreviewWidth)) &&
        get().shoalPreviewWidth !== shoalPreviewWidth) {
        set({ shoalPreviewWidth });
      }
    },
    svgPresentationMode: DEFAULT_SVG_PRESENTATION_MODE,
    setSvgPresentationMode: (svgPresentationMode) =>
      set((state) =>
        state.svgPresentationMode === svgPresentationMode
          ? state
          : { svgPresentationMode },
      ),
    showSvgBounds: false,
    setShowSvgBounds: (showSvgBounds) => set({ showSvgBounds }),
    previewBacking: "automatic",
    setPreviewBacking: (previewBacking) => set({ previewBacking }),
  };
});

applyResolvedTheme(initialResolvedTheme);

let themeLifecycleOwners = 0;
let disposeThemeListener: (() => void) | null = null;

export function installUIThemeLifecycle(): () => void {
  if (typeof window === "undefined") return () => undefined;
  themeLifecycleOwners += 1;

  if (!disposeThemeListener) {
    const mediaQuery = window.matchMedia("(prefers-color-scheme: dark)");
    const synchronize = () => {
      const state = useAppStore.getState();
      if (state.uiTheme !== "system") return;
      const resolvedTheme = resolveUITheme("system", mediaQuery.matches);
      applyResolvedTheme(resolvedTheme);
      if (state.resolvedTheme !== resolvedTheme) {
        useAppStore.setState({ resolvedTheme });
      }
    };
    mediaQuery.addEventListener("change", synchronize);
    disposeThemeListener = () =>
      mediaQuery.removeEventListener("change", synchronize);
    synchronize();
  } else {
    applyResolvedTheme(useAppStore.getState().resolvedTheme);
  }

  let active = true;
  return () => {
    if (!active) return;
    active = false;
    themeLifecycleOwners = Math.max(0, themeLifecycleOwners - 1);
    if (themeLifecycleOwners === 0) {
      disposeThemeListener?.();
      disposeThemeListener = null;
    }
  };
}
