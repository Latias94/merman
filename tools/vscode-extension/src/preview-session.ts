import type * as vscode from "vscode";

import {
  createPreviewSnapshot,
  type PreviewBackground,
  type PreviewDiagramTheme,
  type PreviewDisplayMode,
  type PreviewDiagnostics,
  type PreviewSnapshot,
  type PreviewViewerBackground,
} from "./preview-model.js";
import {
  resolveThemeSelection,
  SOURCE_THEME,
  type ImportedTheme,
  type ThemeAppearance,
  type ThemeAppearancePreference,
  type ThemeDiscovery,
} from "./theme-selection.js";
import {
  getPreviewSourceSnapshot,
  type PreviewInput,
  previewSourceIdentity,
  resolvePreviewInputIdentity,
  selectPreviewInput,
  type PreviewSourceIdentity,
} from "./preview-source.js";

export type PreviewDiagnosticsProvider = (
  uri: vscode.Uri,
  diagnosticRange: { startLine: number; endLine: number },
  documentVersion: number,
) => PreviewDiagnostics;

export interface PreviewSessionDefaults {
  diagramTheme: PreviewDiagramTheme;
  displayMode: PreviewDisplayMode;
  background: PreviewBackground;
  appearance?: ThemeAppearancePreference;
  viewerBackground?: PreviewViewerBackground;
}

export interface PreviewSourceResolution {
  editor: vscode.TextEditor;
  inputs: readonly PreviewInput[];
  input: PreviewInput;
  selected: boolean;
}

type PreviewFileTheme =
  | { owner: "configuration"; key: string; theme: ImportedTheme }
  | { owner: "panel"; theme: ImportedTheme };

const DEFAULT_PREVIEW_SESSION_DEFAULTS: PreviewSessionDefaults = {
  diagramTheme: "source",
  displayMode: "svg",
  background: "theme",
  appearance: "follow-editor",
  viewerBackground: "auto",
};

export class PreviewSession {
  private readonly defaults: PreviewSessionDefaults;
  private currentSnapshot: PreviewSnapshot | undefined;
  private lastPreviewEditorUri: string | undefined;
  private preferredEditorUri: string | undefined;
  private selectedSource: PreviewSourceSelection | undefined;
  private lockedSourceSelection: PreviewSourceSelection | undefined;
  private trackedLockedMarkdownSource: TrackedMarkdownSource | undefined;
  private theme: PreviewDiagramTheme;
  private displayMode: PreviewDisplayMode;
  private background: PreviewBackground;
  private locked = false;
  private discovery: ThemeDiscovery = { choices: [SOURCE_THEME] };
  private hostAppearance: ThemeAppearance = "light";
  private fileTheme: PreviewFileTheme | undefined;
  private appearance: ThemeAppearancePreference;
  private viewerBackground: PreviewViewerBackground;
  private themeRevision = 0;
  private sourceLocationRevision = 0;

  constructor(
    defaults: Partial<PreviewSessionDefaults> = {},
    private readonly fitWidthForDocument?: (documentUri: string) => number | undefined,
    private readonly renderSettingsKeyForDocument?: (documentUri: string) => string | undefined,
  ) {
    this.defaults = {
      ...DEFAULT_PREVIEW_SESSION_DEFAULTS,
      ...defaults,
    };
    this.theme = this.defaults.diagramTheme;
    this.displayMode = this.defaults.displayMode;
    this.background = this.defaults.background;
    this.appearance = this.defaults.appearance ?? "follow-editor";
    this.viewerBackground = this.defaults.viewerBackground ?? "auto";
  }

  get snapshot(): PreviewSnapshot | undefined {
    return this.currentSnapshot;
  }

  get diagramTheme(): PreviewDiagramTheme {
    return this.theme;
  }

  get appearancePreference(): ThemeAppearancePreference {
    return this.appearance;
  }

  get previewDisplayMode(): PreviewDisplayMode {
    return this.displayMode;
  }

  get previewBackground(): PreviewBackground {
    return this.background;
  }

  get usesConfiguredThemeFile(): boolean {
    return this.theme === "file" && this.fileTheme?.owner !== "panel";
  }

  get configuredThemeFileKey(): string | undefined {
    return this.fileTheme?.owner === "configuration" ? this.fileTheme.key : undefined;
  }

  get themeSelectionRevision(): number {
    return this.themeRevision;
  }

  get isLocked(): boolean {
    return this.locked;
  }

  reset(): void {
    this.currentSnapshot = undefined;
    this.lastPreviewEditorUri = undefined;
    this.preferredEditorUri = undefined;
    this.selectedSource = undefined;
    this.lockedSourceSelection = undefined;
    this.trackedLockedMarkdownSource = undefined;
    this.theme = this.defaults.diagramTheme;
    this.displayMode = this.defaults.displayMode;
    this.background = this.defaults.background;
    this.locked = false;
    this.appearance = this.defaults.appearance ?? "follow-editor";
    this.viewerBackground = this.defaults.viewerBackground ?? "auto";
    this.fileTheme = undefined;
  }

  clearSource(): void {
    this.currentSnapshot = undefined;
    this.preferredEditorUri = undefined;
    this.selectedSource = undefined;
    this.lockedSourceSelection = undefined;
    this.trackedLockedMarkdownSource = undefined;
  }

  rememberResource(uri: vscode.Uri, options: { preferOnce?: boolean } = {}): void {
    this.lastPreviewEditorUri = uri.toString();
    if (options.preferOnce) {
      this.preferredEditorUri = this.lastPreviewEditorUri;
    }
  }

  clearSelectedSource(): void {
    this.selectedSource = undefined;
    this.lockedSourceSelection = undefined;
    this.trackedLockedMarkdownSource = undefined;
  }

  setLocked(locked: boolean): boolean {
    if (this.locked === locked) {
      return false;
    }
    this.locked = locked;
    if (locked) {
      this.preferredEditorUri = undefined;
      this.lockCurrentSnapshotSource();
    } else if (this.lockedSourceSelection && sameSelection(this.selectedSource, this.lockedSourceSelection)) {
      this.selectedSource = undefined;
      this.lockedSourceSelection = undefined;
      this.trackedLockedMarkdownSource = undefined;
    } else if (!locked) {
      this.trackedLockedMarkdownSource = undefined;
    }
    return true;
  }

  rememberSnapshot(snapshot: PreviewSnapshot): void {
    this.lastPreviewEditorUri = snapshot.documentUri;
    this.currentSnapshot = snapshot;
  }

  trackDocumentChange(
    event: Pick<vscode.TextDocumentChangeEvent, "document"> &
      Partial<Pick<vscode.TextDocumentChangeEvent, "contentChanges">>,
  ): void {
    if (
      !this.locked ||
      !this.trackedLockedMarkdownSource ||
      this.trackedLockedMarkdownSource.uri !== event.document.uri.toString()
    ) {
      return;
    }
    if (event.document.version < this.trackedLockedMarkdownSource.documentVersion) {
      return;
    }

    const contentChanges = event.contentChanges ?? [];
    if (contentChanges.length === 0) {
      return;
    }
    if (event.document.version !== this.trackedLockedMarkdownSource.documentVersion + 1) {
      this.trackedLockedMarkdownSource = invalidateTrackedMarkdownSource(
        this.trackedLockedMarkdownSource,
        event.document.version,
      );
      return;
    }
    const tracked = trackMarkdownSourceChanges(
      this.trackedLockedMarkdownSource,
      contentChanges,
      event.document.version,
    );
    this.trackedLockedMarkdownSource =
      tracked ?? invalidateTrackedMarkdownSource(this.trackedLockedMarkdownSource, event.document.version);
  }

  createSnapshot(
    activeEditor: vscode.TextEditor | undefined,
    visibleEditors: readonly vscode.TextEditor[],
    diagnosticsProvider: PreviewDiagnosticsProvider,
    retainSource = false,
    openDocuments: readonly vscode.TextDocument[] = [],
  ): PreviewSnapshot | undefined {
    const preferred = this.resolvePreferredSource(visibleEditors, { commit: true });
    if (!this.locked) {
      this.preferredEditorUri = undefined;
    }
    const source = preferred ?? this.resolveSource(activeEditor, visibleEditors, { commit: true });
    if (!source) {
      return this.locked || retainSource
        ? this.createSnapshotFromCurrentState(openDocuments, diagnosticsProvider)
        : undefined;
    }

    const { editor, input, inputs, selected } = source;
    const documentUri = editor.document.uri.toString();
    const diagnostics = diagnosticsProvider(
      editor.document.uri,
      input.diagnosticRange,
      editor.document.version,
    );
    return createPreviewSnapshot({
      documentUri,
      documentVersion: editor.document.version,
      input,
      sources: inputs,
      sourceLocationKey: this.trackedLockedMarkdownSource?.locationKey ?? this.locationKey(documentUri, input),
      diagnostics,
      selectionLine: editor.selection.active.line,
      selected,
      diagramTheme: this.theme,
      displayMode: this.displayMode,
      background: this.background,
      locked: this.locked,
      fitWidth: this.fitWidthForDocument?.(documentUri),
      renderSettingsKey: this.renderSettingsKeyForDocument?.(documentUri),
      ...this.themeSnapshotSettings(),
    });
  }

  resolveConfigurationResource(
    activeEditor: vscode.TextEditor | undefined,
    visibleEditors: readonly vscode.TextEditor[],
    retainSource = false,
  ): string | undefined {
    const source = this.resolvePreferredSource(visibleEditors) ??
      this.resolveSource(retainSource ? undefined : activeEditor, visibleEditors);
    return source?.editor.document.uri.toString() ??
      (this.locked || retainSource ? this.currentSnapshot?.documentUri : undefined);
  }

  resolveSource(
    activeEditor: vscode.TextEditor | undefined,
    visibleEditors: readonly vscode.TextEditor[],
    options: { commit?: boolean } = {},
  ): PreviewSourceResolution | undefined {
    if (!this.locked && activeEditor) {
      const source = this.resolveEditorSource(activeEditor, options);
      if (source) {
        return source;
      }
    }

    if (!this.lastPreviewEditorUri) {
      return undefined;
    }

    for (const editor of visibleEditors) {
      if (editor.document.uri.toString() === this.lastPreviewEditorUri) {
        const source = this.resolveEditorSource(editor, options);
        if (source) {
          return source;
        }
      }
    }
    return undefined;
  }

  selectSource(
    activeEditor: vscode.TextEditor | undefined,
    visibleEditors: readonly vscode.TextEditor[],
    source: string | PreviewSourceIdentity,
  ): boolean {
    if (typeof source === "string" && source.length === 0) {
      return false;
    }
    const resolved = this.resolveSource(activeEditor, visibleEditors);
    if (!resolved) {
      return false;
    }
    const { editor, inputs } = resolved;
    const input = selectPreviewInput(
      inputs,
      typeof source === "string" ? { sourceId: source } : { sourceIdentity: source },
    );
    if (!input) {
      return false;
    }
    this.selectedSource = {
      uri: editor.document.uri.toString(),
      identity: previewSourceIdentity(input),
    };
    this.lockedSourceSelection = undefined;
    this.trackedLockedMarkdownSource = this.locked
      ? trackedMarkdownSourceForInput(
        this.selectedSource.uri, input, editor.document.version, this.locationKey(this.selectedSource.uri, input),
      )
      : undefined;
    return true;
  }

  setDiagramTheme(theme: PreviewDiagramTheme): boolean {
    if (this.theme === theme) {
      return false;
    }
    this.theme = theme;
    this.themeRevision += 1;
    return true;
  }

  configureThemes(discovery: ThemeDiscovery, host: ThemeAppearance): void {
    this.discovery = discovery;
    this.hostAppearance = host;
  }

  setConfiguredThemeFile(key: string, theme: ImportedTheme): boolean {
    if (!this.usesConfiguredThemeFile) {
      return false;
    }
    this.fileTheme = { owner: "configuration", key, theme };
    return true;
  }

  importTheme(imported: ImportedTheme): void {
    this.fileTheme = { owner: "panel", theme: imported };
    this.theme = "file";
    this.themeRevision += 1;
  }

  setAppearance(preference: ThemeAppearancePreference): boolean {
    const appearances = this.theme === "file"
      ? this.fileTheme?.theme
      : this.discovery.choices.find((entry) => entry.id === this.theme)?.appearances;
    return appearances?.supportedAppearances.length === 2 && this.setAppearancePreference(preference);
  }

  setAppearancePreference(preference: ThemeAppearancePreference): boolean {
    if (this.appearance === preference) {
      return false;
    }
    this.appearance = preference;
    this.themeRevision += 1;
    return true;
  }

  setHostAppearance(host: ThemeAppearance): void {
    this.hostAppearance = host;
  }

  setViewerBackground(background: PreviewViewerBackground): boolean {
    if (this.viewerBackground === background) {
      return false;
    }
    this.viewerBackground = background;
    return true;
  }

  private themeSnapshotSettings() {
    const resolvedTheme = resolveThemeSelection(this.discovery, this.theme, this.appearance, this.hostAppearance, this.fileTheme?.theme);
    return {
      appearancePreference: this.appearance,
      hostAppearance: this.hostAppearance,
      resolvedTheme,
      themeChoices: this.discovery.choices,
      themeNotice: resolvedTheme.notice ?? this.discovery.notice,
      viewerBackground: this.viewerBackground,
    };
  }

  setDisplayMode(displayMode: PreviewDisplayMode): boolean {
    if (this.displayMode === displayMode) {
      return false;
    }
    this.displayMode = displayMode;
    return true;
  }

  setBackground(background: PreviewBackground): boolean {
    if (this.background === background) {
      return false;
    }
    this.background = background;
    return true;
  }

  private resolveEditorSource(
    editor: vscode.TextEditor,
    options: { commit?: boolean } = {},
  ): PreviewSourceResolution | undefined {
    const { inputs } = getPreviewSourceSnapshot(editor.document);
    const editorUri = editor.document.uri.toString();
    if (this.selectedSource?.uri === editorUri) {
      const selected = this.resolveSelectedInput(
        editor.document,
        inputs,
        this.selectedSource.identity,
        options,
      );
      if (selected) {
        if (options.commit) {
          this.rememberResolvedSelectedInput(selected, editor.document.version);
        }
        return {
          editor,
          inputs,
          input: selected,
          selected: this.lastPreviewEditorUri === editorUri,
        };
      }
      if (this.locked) {
        return undefined;
      }
      if (options.commit) {
        this.selectedSource = undefined;
      }
    }
    const input = selectPreviewInput(inputs, { activeLine: editor.selection.active.line });
    return input ? { editor, inputs, input, selected: false } : undefined;
  }

  private resolvePreferredSource(
    visibleEditors: readonly vscode.TextEditor[],
    options: { commit?: boolean } = {},
  ): PreviewSourceResolution | undefined {
    if (this.locked || !this.preferredEditorUri) {
      return undefined;
    }

    for (const editor of visibleEditors) {
      if (editor.document.uri.toString() === this.preferredEditorUri) {
        const source = this.resolveEditorSource(editor, options);
        if (source) {
          return source;
        }
      }
    }
    return undefined;
  }

  private createSnapshotFromCurrentState(
    openDocuments: readonly vscode.TextDocument[],
    diagnosticsProvider: PreviewDiagnosticsProvider,
  ): PreviewSnapshot | undefined {
    if (!this.currentSnapshot) {
      return undefined;
    }

    const document = openDocuments.find((candidate) => candidate.uri.toString() === this.currentSnapshot!.documentUri);
    const inputs = document ? getPreviewSourceSnapshot(document).inputs : undefined;
    const identity = this.selectedSource?.uri === this.currentSnapshot.documentUri
      ? this.selectedSource.identity
      : previewSourceIdentity(this.currentSnapshot.input);
    const updated = document && inputs
      ? this.resolveSelectedInput(document, inputs, identity, { commit: true })
      : null;
    const lockedSourceMissing = this.locked && this.currentSnapshot.input.kind === "markdown-fence" &&
      !updated && (!!document || this.currentSnapshot.lockedSourceMissing === true ||
        this.trackedLockedMarkdownSource?.invalid === true);
    if (updated && document) {
      this.rememberResolvedSelectedInput(updated, document.version);
    }
    return createPreviewSnapshot({
      documentUri: this.currentSnapshot.documentUri,
      documentVersion: updated && document ? document.version : this.currentSnapshot.documentVersion,
      input: updated ?? this.currentSnapshot.input,
      sources: updated && inputs ? inputs : this.currentSnapshot.sources,
      sourceLocationKey: this.trackedLockedMarkdownSource?.locationKey ?? this.currentSnapshot.sourceLocationKey,
      diagnostics: updated && document
        ? diagnosticsProvider(document.uri, updated.diagnosticRange, document.version)
        : this.currentSnapshot.diagnostics,
      selectionLine: this.currentSnapshot.selectionLine,
      selected: this.currentSnapshot.selected,
      diagramTheme: this.theme,
      displayMode: this.displayMode,
      background: this.background,
      locked: this.locked,
      ...(lockedSourceMissing ? { lockedSourceMissing: true } : {}),
      fitWidth: this.fitWidthForDocument?.(this.currentSnapshot.documentUri),
      renderSettingsKey: this.renderSettingsKeyForDocument?.(this.currentSnapshot.documentUri),
      ...this.themeSnapshotSettings(),
    });
  }

  private lockCurrentSnapshotSource(): void {
    if (!this.currentSnapshot) {
      return;
    }

    const selection = {
      uri: this.currentSnapshot.documentUri,
      identity: previewSourceIdentity(this.currentSnapshot.input),
    };
    if (!this.selectedSource) {
      this.selectedSource = selection;
      this.lockedSourceSelection = selection;
    }
    this.trackedLockedMarkdownSource = trackedMarkdownSourceForInput(
      selection.uri,
      this.currentSnapshot.input,
      this.currentSnapshot.documentVersion,
      this.currentSnapshot.sourceLocationKey,
    );
    this.lastPreviewEditorUri = selection.uri;
  }

  private rememberResolvedSelectedInput(input: PreviewInput, documentVersion: number): void {
    if (!this.selectedSource) {
      return;
    }
    const previousSelection = this.selectedSource;
    const nextSelection = {
      uri: previousSelection.uri,
      identity: previewSourceIdentity(input),
    };
    this.selectedSource = nextSelection;
    if (sameSelection(this.lockedSourceSelection, previousSelection)) {
      this.lockedSourceSelection = nextSelection;
    }
    if (this.locked) {
      this.trackedLockedMarkdownSource = trackedMarkdownSourceForInput(
        nextSelection.uri,
        input,
        documentVersion,
        this.trackedLockedMarkdownSource?.locationKey ?? this.locationKey(nextSelection.uri, input),
      );
    }
  }

  private locationKey(uri: string, input: PreviewInput): string {
    const current = this.currentSnapshot;
    if (current?.documentUri === uri && current.input.sourceId === input.sourceId && !current.lockedSourceMissing) {
      return current.sourceLocationKey;
    }
    return [uri, input.sourceId, ++this.sourceLocationRevision].join("\u0000");
  }

  private resolveSelectedInput(
    document: vscode.TextDocument,
    inputs: readonly PreviewInput[],
    identity: PreviewSourceIdentity,
    options: { commit?: boolean } = {},
  ): PreviewInput | null {
    const tracked = this.trackedLockedMarkdownSource;
    if (
      !tracked ||
      tracked.uri !== document.uri.toString()
    ) {
      return resolvePreviewInputIdentity(inputs, identity);
    }
    if (tracked.invalid) {
      return null;
    }

    const input = tracked.edited && tracked.documentVersion === document.version
      ? inputs.find(
        (candidate) =>
          candidate.kind === "markdown-fence" &&
          candidate.sourceRange.startLine === tracked.sourceRange.startLine &&
          candidate.sourceRange.endLine === tracked.sourceRange.endLine,
      ) ?? null
      : resolvePreviewInputIdentity(inputs, identity);
    if (!input && options.commit) {
      this.trackedLockedMarkdownSource = invalidateTrackedMarkdownSource(tracked, document.version);
    }
    return input;
  }
}

interface PreviewSourceSelection {
  uri: string;
  identity: PreviewSourceIdentity;
}

interface LineRange {
  startLine: number;
  endLine: number;
}

interface TrackedMarkdownSource {
  uri: string;
  locationKey: string;
  sourceRange: LineRange;
  contentRange: LineRange;
  documentVersion: number;
  edited?: boolean;
  invalid?: boolean;
}

function sameSelection(
  first: PreviewSourceSelection | undefined,
  second: PreviewSourceSelection | undefined,
): boolean {
  return (
    !!first &&
    !!second &&
    first.uri === second.uri &&
    first.identity.sourceId === second.identity.sourceId &&
    first.identity.sourceHash === second.identity.sourceHash &&
    first.identity.kind === second.identity.kind &&
    first.identity.sourceRange.startLine === second.identity.sourceRange.startLine &&
    first.identity.sourceRange.endLine === second.identity.sourceRange.endLine
  );
}

function trackedMarkdownSourceForInput(
  uri: string,
  input: PreviewInput,
  documentVersion: number,
  locationKey: string,
): TrackedMarkdownSource | undefined {
  if (input.kind !== "markdown-fence") {
    return undefined;
  }

  return {
    uri,
    locationKey,
    sourceRange: {
      startLine: input.sourceRange.startLine,
      endLine: input.sourceRange.endLine,
    },
    contentRange: {
      startLine: input.diagnosticRange.startLine,
      endLine: input.diagnosticRange.endLine,
    },
    documentVersion,
  };
}

function invalidateTrackedMarkdownSource(
  tracked: TrackedMarkdownSource,
  documentVersion: number,
): TrackedMarkdownSource {
  return {
    ...tracked,
    documentVersion,
    invalid: true,
  };
}

function trackMarkdownSourceChanges(
  tracked: TrackedMarkdownSource,
  changes: readonly vscode.TextDocumentContentChangeEvent[],
  documentVersion: number,
): TrackedMarkdownSource | undefined {
  let next: TrackedMarkdownSource = { ...tracked, documentVersion, edited: true };
  for (const change of changes) {
    const trackedAfterChange = trackMarkdownSourceChange(next, change);
    if (!trackedAfterChange) {
      return undefined;
    }
    next = trackedAfterChange;
  }
  return next;
}

function trackMarkdownSourceChange(
  tracked: TrackedMarkdownSource,
  change: vscode.TextDocumentContentChangeEvent,
): TrackedMarkdownSource | undefined {
  const lineDelta = insertedLineCount(change.text) - removedLineCount(change.range);

  if (isChangeBeforeRange(change, tracked.sourceRange)) {
    return shiftTrackedMarkdownSource(tracked, lineDelta);
  }
  if (isChangeAfterRange(change, tracked.sourceRange)) {
    return tracked;
  }
  if (!isSafeMarkdownFenceBodyChange(change, tracked.sourceRange, tracked.contentRange)) {
    return undefined;
  }

  return {
    ...tracked,
    sourceRange: {
      startLine: tracked.sourceRange.startLine,
      endLine: tracked.sourceRange.endLine + lineDelta,
    },
    contentRange: {
      startLine: tracked.contentRange.startLine,
      endLine: tracked.contentRange.endLine + lineDelta,
    },
  };
}

function shiftTrackedMarkdownSource(
  tracked: TrackedMarkdownSource,
  lineDelta: number,
): TrackedMarkdownSource {
  if (lineDelta === 0) {
    return tracked;
  }

  return {
    ...tracked,
    sourceRange: shiftRange(tracked.sourceRange, lineDelta),
    contentRange: shiftRange(tracked.contentRange, lineDelta),
  };
}

function shiftRange(range: LineRange, lineDelta: number): LineRange {
  return {
    startLine: range.startLine + lineDelta,
    endLine: range.endLine + lineDelta,
  };
}

function isChangeBeforeRange(
  change: vscode.TextDocumentContentChangeEvent,
  range: LineRange,
): boolean {
  if (change.range.end.line < range.startLine) {
    return true;
  }
  return (
    isZeroLengthChange(change) &&
    insertedLineCount(change.text) > 0 &&
    change.range.start.line === range.startLine &&
    change.range.start.character === 0
  );
}

function isChangeAfterRange(
  change: vscode.TextDocumentContentChangeEvent,
  range: LineRange,
): boolean {
  return change.range.start.line > range.endLine;
}

function isSafeMarkdownFenceBodyChange(
  change: vscode.TextDocumentContentChangeEvent,
  sourceRange: LineRange,
  contentRange: LineRange,
): boolean {
  if (change.range.start.line < contentRange.startLine) {
    return false;
  }
  if (change.range.end.line < sourceRange.endLine) {
    return true;
  }

  return (
    change.range.end.line === sourceRange.endLine &&
    change.range.end.character === 0
  );
}

function isZeroLengthChange(change: vscode.TextDocumentContentChangeEvent): boolean {
  return (
    change.range.start.line === change.range.end.line &&
    change.range.start.character === change.range.end.character
  );
}

function insertedLineCount(text: string): number {
  let count = 0;
  for (let index = 0; index < text.length; index += 1) {
    const char = text[index];
    if (char === "\n") {
      count += 1;
    }
  }
  return count;
}

function removedLineCount(range: vscode.Range): number {
  return range.end.line - range.start.line;
}
