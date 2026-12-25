import * as vscode from "vscode";

import { getPreviewFitWidth, getPreviewSettings, getRenderSettings } from "./config.js";
import { previewCliBackground } from "./preview-background.js";
import { configuredThemeFileUri } from "./render-settings.js";
import { renderSettingsSignature, resolvedRenderSettings } from "./render-options.js";
import { checkThemeFile, discoverThemes } from "./theme-runtime.js";
import {
  editorThemeAppearance,
  isThemePreference,
  type ImportedTheme,
  type ThemeAppearancePreference,
  type ThemeDiscovery,
} from "./theme-selection.js";
import { collectMermanPreviewDiagnostics } from "./preview-diagnostics.js";
import type { ExportFormat } from "./export-options.js";
import { exportRenderedDiagram } from "./export-workflow.js";
import { errorMessage } from "./error-message.js";
import {
  type PreviewBackground,
  type PreviewDiagramTheme,
  type PreviewDiagnosticTarget,
  type PreviewDiagnostics,
  type PreviewDisplayMode,
  type PreviewSnapshot,
  type PreviewSourceKey,
  previewSourceKeyId,
  samePreviewRenderKey,
  samePreviewSourceKey,
} from "./preview-model.js";
import {
  isPreviewDiagramTheme,
  isPreviewDisplayMode,
  isPreviewFromWebviewMessage,
  snapshotMessagePayload,
  type PreviewFromWebviewMessage,
  type PreviewToWebviewMessage,
} from "./preview-messages.js";
import {
  planPreviewUpdate,
  type PreviewAction,
  type PreviewUpdateReason,
} from "./preview-policy.js";
import { PreviewRenderQueue, type PreviewRenderContent } from "./preview-render.js";
import { PreviewSession } from "./preview-session.js";
import {
  getPreviewSourceSnapshot,
  previewSourceIdentity,
  resolvePreviewInputIdentity,
} from "./preview-source.js";
import { assertSelfContainedPreviewSvg } from "./preview-svg-safety.js";
import { PreviewWebviewClient } from "./preview-webview-client.js";
import { renderMermanSource } from "./renderer.js";
import {
  mermaidSourceCommandIdentity,
  mermaidSourceCommandSourceId,
  mermaidSourceCommandUri,
  type MermaidSourceCommandArgument,
} from "./source-actions.js";

const PREVIEW_TITLE = "Merman Preview";
const RENDER_DEBOUNCE_MS = 180;
export const EMPTY_PREVIEW_LOCK_WARNING = "Open a Mermaid preview before locking it to a source.";

interface ConfiguredThemeInput {
  key: string;
  uri: vscode.Uri;
}

interface ConfiguredThemeRequest {
  key: string;
  promise: Promise<ImportedTheme>;
}

export class PreviewInstance implements vscode.Disposable {
  private panel: vscode.WebviewPanel | undefined;
  private renderTimer: NodeJS.Timeout | undefined;
  private readonly renderQueue = new PreviewRenderQueue();
  private readonly session: PreviewSession;
  private readonly webviewClient: PreviewWebviewClient;
  private readonly panelDisposables: vscode.Disposable[] = [];
  private readonly activeRenderedExports = new Set<string>();
  private disposed = false;
  private renderedOutputStale = false;
  private openGeneration = 0;
  private themeGeneration = 0;
  private discovery: ThemeDiscovery | undefined;
  private themeInitialization: Promise<void> | undefined;
  private themesReady = false;
  private configuredThemeReloadRevision = 0;
  private configuredThemeRequest: ConfiguredThemeRequest | undefined;

  constructor(
    private readonly context: vscode.ExtensionContext,
    private readonly outputChannel: vscode.LogOutputChannel,
    private readonly onDispose: (instance: PreviewInstance) => void,
    private readonly onDidChangeActiveState: (instance: PreviewInstance, active: boolean) => void,
    private readonly onDidChangeLockState: (instance: PreviewInstance) => void,
  ) {
    this.session = new PreviewSession(
      getPreviewSettings(),
      (uri) => getPreviewFitWidth(vscode.Uri.parse(uri)),
      (uri) => renderSettingsSignature(getRenderSettings(vscode.Uri.parse(uri))),
    );
    this.webviewClient = new PreviewWebviewClient(context.extensionUri);
  }

  get isLocked(): boolean {
    return this.session.isLocked;
  }

  get hasSnapshot(): boolean {
    return !!this.session.snapshot;
  }

  dispose(): void {
    if (this.disposed) {
      return;
    }
    this.disposed = true;
    this.panel?.dispose();
    this.disposePanelState();
    this.onDispose(this);
  }

  async open(target?: MermaidSourceCommandArgument): Promise<void> {
    if (this.disposed) {
      return;
    }

    const openGeneration = ++this.openGeneration;
    const shouldRetargetSource = !this.panel || !this.session.isLocked || !this.session.snapshot;
    try {
      if (shouldRetargetSource) {
        await this.openResource(target, openGeneration);
        if (!this.isCurrentOpen(openGeneration)) {
          return;
        }
      }
      let panel = this.panel;
      if (!panel) {
        panel = this.createPanel();
      } else {
        panel.reveal(panel.viewColumn, true);
      }

      this.ensureWebviewHtml(panel);
      await this.initializeThemes();
    } catch (error) {
      if (this.isCurrentOpen(openGeneration)) {
        throw error;
      }
      return;
    }
    if (this.isCurrentOpen(openGeneration)) {
      this.scheduleRefresh(shouldRetargetSource ? "manual-open" : "panel-visible", true);
    }
  }

  scheduleRefresh(reason: PreviewUpdateReason, immediate = false): void {
    if (!this.panel) {
      return;
    }
    if (this.renderTimer) {
      clearTimeout(this.renderTimer);
      this.renderTimer = undefined;
    }
    const refresh = () => {
      void this.refresh(reason).catch((error: unknown) => {
        this.handleRefreshError(error);
      });
    };
    if (immediate) {
      refresh();
      return;
    }
    this.renderTimer = setTimeout(refresh, RENDER_DEBOUNCE_MS);
  }

  invalidateRenderedOutput(reason: PreviewUpdateReason): void {
    if (!this.panel || !this.session.snapshot) {
      return;
    }
    const alreadyStale = this.renderedOutputStale;
    this.renderedOutputStale = true;
    if (!alreadyStale) {
      this.webviewClient.invalidateRenderedOutput();
    }
    const requestId = this.renderQueue.cancelPending();
    void this.postMessage({ type: "renderInvalidated", requestId, reason }).catch((error: unknown) => {
      this.handleRefreshError(error);
    });
  }

  forceRefresh(): void {
    if (this.session.usesConfiguredThemeFile) {
      this.configuredThemeReloadRevision += 1;
    }
    this.scheduleRefresh("manual-refresh", true);
  }

  handleEditorAppearanceChanged(kind: number): void {
    if (!this.themesReady || this.disposed) {
      return;
    }
    try {
      this.session.setHostAppearance(editorThemeAppearance(kind));
      this.scheduleRefresh("editor-appearance", true);
    } catch (error) {
      this.handleRefreshError(error);
    }
  }

  private async initializeThemes(): Promise<void> {
    if (!this.themeInitialization) {
      const initialization = discoverThemes(this.context).then((discovery) => {
        if (this.disposed || this.themeInitialization !== initialization) {
          return;
        }
        this.discovery = discovery;
        this.session.configureThemes(discovery, editorThemeAppearance(vscode.window.activeColorTheme.kind));
        this.themesReady = true;
      }).catch((error: unknown) => {
        if (this.themeInitialization === initialization) {
          this.themeInitialization = undefined;
        }
        throw error;
      });
      this.themeInitialization = initialization;
    }
    await this.themeInitialization;
  }

  private configurationResource(retainSource = false): vscode.Uri | undefined {
    const resourceUri = this.session.resolveConfigurationResource(
      vscode.window.activeTextEditor,
      vscode.window.visibleTextEditors,
      retainSource,
    );
    return resourceUri ? vscode.Uri.parse(resourceUri) : undefined;
  }

  private configuredThemeInput(retainSource: boolean): ConfiguredThemeInput | undefined {
    if (!this.session.usesConfiguredThemeFile) {
      return undefined;
    }
    const resource = this.configurationResource(retainSource);
    if (!resource) {
      return undefined;
    }
    const uri = configuredThemeFileUri(getPreviewSettings(resource).themeFile, resource);
    return {
      key: JSON.stringify([resource.toString(), uri.toString(), this.configuredThemeReloadRevision]),
      uri,
    };
  }

  private isCurrentConfiguredTheme(
    input: ConfiguredThemeInput,
    request: ConfiguredThemeRequest,
    retainSource: boolean,
    panel: vscode.WebviewPanel,
  ): boolean {
    if (this.disposed || this.panel !== panel || this.configuredThemeRequest !== request) {
      return false;
    }
    try {
      return this.configuredThemeInput(retainSource)?.key === input.key;
    } catch {
      return false;
    }
  }

  get trackedDocumentUri(): string | undefined {
    const source = this.session.resolveSource(
      vscode.window.activeTextEditor,
      vscode.window.visibleTextEditors,
    );
    return source?.editor.document.uri.toString() ?? this.session.snapshot?.documentUri;
  }

  setLocked(locked: boolean, notify: boolean): boolean {
    if (locked && !this.session.snapshot) {
      if (notify) {
        void vscode.window.showWarningMessage(EMPTY_PREVIEW_LOCK_WARNING);
      }
      return false;
    }
    if (!this.session.setLocked(locked)) {
      return false;
    }
    if (locked) {
      this.openGeneration += 1;
    }
    this.scheduleRefresh("lock", true);
    if (notify) {
      void vscode.window.showInformationMessage(
        locked
          ? "Merman preview is locked to the current source."
          : "Merman preview is following the active source.",
      );
    }
    this.onDidChangeLockState(this);
    return true;
  }

  trackDocumentChange(event: vscode.TextDocumentChangeEvent): void {
    this.session.trackDocumentChange(event);
  }

  async showSource(): Promise<boolean> {
    const snapshot = this.session.snapshot;
    if (!snapshot) {
      return false;
    }

    const document = await vscode.workspace.openTextDocument(vscode.Uri.parse(snapshot.documentUri));
    const currentInput = resolvePreviewInputIdentity(
      getPreviewSourceSnapshot(document).inputs,
      previewSourceIdentity(snapshot.input),
    );
    if (!currentInput) {
      void vscode.window.showWarningMessage(
        "The preview source is no longer available in the document.",
      );
      return false;
    }
    const sourceRange = currentInput.sourceRange;
    const endLine = Math.min(sourceRange.endLine, Math.max(document.lineCount - 1, 0));
    const startLine = Math.min(sourceRange.startLine, endLine);
    const endCharacter = document.lineAt(endLine).text.length;
    const range = new vscode.Range(
      new vscode.Position(startLine, 0),
      new vscode.Position(endLine, endCharacter),
    );
    await vscode.window.showTextDocument(document, {
      preview: false,
      preserveFocus: false,
      selection: range,
    });
    return true;
  }

  private createPanel(): vscode.WebviewPanel {
    const panel = vscode.window.createWebviewPanel(
      "mermanPreview",
      PREVIEW_TITLE,
      {
        viewColumn: vscode.ViewColumn.Beside,
        preserveFocus: true,
      },
      {
        enableCommandUris: false,
        enableScripts: true,
        localResourceRoots: [vscode.Uri.joinPath(this.context.extensionUri, "media")],
        retainContextWhenHidden: true,
      },
    );
    this.panel = panel;
    panel.webview.onDidReceiveMessage(
      (message: PreviewFromWebviewMessage) => {
        void this.handleWebviewMessage(message).catch((error: unknown) => {
          this.handleWebviewMessageError(error);
        });
      },
      null,
      this.panelDisposables,
    );
    panel.onDidDispose(() => {
      this.handlePanelDisposed();
    }, null, this.panelDisposables);
    panel.onDidChangeViewState(() => {
      if (this.panel?.visible) {
        this.scheduleRefresh("panel-visible");
      }
      this.onDidChangeActiveState(this, this.panel?.active === true);
    }, null, this.panelDisposables);
    this.panelDisposables.push(
      vscode.workspace.onDidChangeConfiguration((event) => this.handleConfigurationChange(event)),
    );
    return panel;
  }

  private handleConfigurationChange(event: vscode.ConfigurationChangeEvent): void {
    const resource = this.configurationResource();
    const cliChanged = event.affectsConfiguration("merman.cli");
    const renderChanged = event.affectsConfiguration("merman.render", resource);
    if (!cliChanged && !renderChanged && !event.affectsConfiguration("merman.preview", resource)) {
      return;
    }
    const affectsPreview = (setting: string) =>
      event.affectsConfiguration(`merman.preview.${setting}`, resource);
    const settings = getPreviewSettings(resource);
    const themeChanged = affectsPreview("diagramTheme") && this.session.setDiagramTheme(settings.diagramTheme);
    const appearanceChanged = affectsPreview("appearance") && this.session.setAppearancePreference(settings.appearance);
    const displayModeChanged = affectsPreview("displayMode") && this.session.setDisplayMode(settings.displayMode);
    const backgroundChanged = affectsPreview("background") && this.session.setBackground(settings.background);
    const viewerBackgroundChanged = affectsPreview("viewerBackground") && this.session.setViewerBackground(settings.viewerBackground);
    const fitWidthChanged = this.session.previewDisplayMode === "svg" && affectsPreview("fitWidth");
    const themeFileChanged = this.session.usesConfiguredThemeFile && affectsPreview("themeFile");

    if (cliChanged) {
      this.themeInitialization = undefined;
      this.themesReady = false;
    }
    if (cliChanged || themeFileChanged) {
      this.configuredThemeReloadRevision += 1;
      this.configuredThemeRequest = undefined;
    }
    if (cliChanged || themeChanged || themeFileChanged || appearanceChanged) {
      this.themeGeneration += 1;
    }
    if (cliChanged || renderChanged || themeChanged || appearanceChanged || displayModeChanged ||
      backgroundChanged || fitWidthChanged || themeFileChanged) {
      this.renderQueue.discardLayoutFrame();
      this.invalidateRenderedOutput("configuration");
      this.scheduleRefresh("configuration", true);
    } else if (viewerBackgroundChanged) {
      this.scheduleRefresh("viewer-background", true);
    }
  }

  private handlePanelDisposed(): void {
    if (this.disposed) {
      return;
    }
    this.disposed = true;
    this.disposePanelState();
    this.onDispose(this);
  }

  private disposePanelState(): void {
    this.clearPendingRender();
    this.renderQueue.reset();
    this.renderedOutputStale = false;
    this.panel = undefined;
    this.session.reset();
    this.webviewClient.reset();
    const disposables = this.panelDisposables.splice(0);
    for (const disposable of disposables) {
      disposable.dispose();
    }
  }

  private async openResource(target: MermaidSourceCommandArgument | undefined, openGeneration: number): Promise<void> {
    const resource = mermaidSourceCommandUri(target);
    const source = mermaidSourceCommandIdentity(target) ?? mermaidSourceCommandSourceId(target);
    if (!resource) {
      if (!this.isCurrentOpen(openGeneration)) {
        return;
      }
      const activeEditor = vscode.window.activeTextEditor;
      if (activeEditor && getPreviewSourceSnapshot(activeEditor.document).inputs.length > 0) {
        this.session.clearSelectedSource();
        this.session.rememberResource(activeEditor.document.uri, { preferOnce: true });
      }
      return;
    }
    this.session.rememberResource(resource, { preferOnce: true });
    let editor = vscode.window.activeTextEditor;
    if (editor?.document.uri.toString() !== resource.toString()) {
      const document = await vscode.workspace.openTextDocument(resource);
      if (!this.isCurrentOpen(openGeneration)) {
        return;
      }
      editor = await vscode.window.showTextDocument(document, {
        preview: true,
        preserveFocus: true,
      });
      if (!this.isCurrentOpen(openGeneration)) {
        return;
      }
    }
    if (source && editor) {
      this.session.selectSource(editor, vscode.window.visibleTextEditors, source);
    } else {
      this.session.clearSelectedSource();
    }
  }

  private isCurrentOpen(openGeneration: number): boolean {
    return !this.disposed && this.openGeneration === openGeneration;
  }

  private async refresh(reason: PreviewUpdateReason): Promise<void> {
    const panel = this.panel;
    if (!panel) {
      return;
    }
    if (!this.themesReady) {
      await this.initializeThemes();
    }
    if (this.disposed || this.panel !== panel || !this.themesReady) {
      return;
    }

    const retainSource = reason === "editor-appearance";
    let configured;
    try {
      configured = this.configuredThemeInput(retainSource);
    } catch (error) {
      this.invalidateRenderedOutput(reason);
      throw error;
    }
    if (configured && configured.key !== this.session.configuredThemeFileKey) {
      const selectionRevision = this.session.themeSelectionRevision;
      this.invalidateRenderedOutput(reason);
      let request = this.configuredThemeRequest;
      if (!request || request.key !== configured.key) {
        request = {
          key: configured.key,
          promise: checkThemeFile(this.context, configured.uri, this.discovery!, this.session.appearancePreference),
        };
        this.configuredThemeRequest = request;
      }
      let theme;
      try {
        theme = await request.promise;
      } catch (error) {
        const current = this.isCurrentConfiguredTheme(configured, request, retainSource, panel);
        if (current && selectionRevision !== this.session.themeSelectionRevision) {
          return;
        }
        if (this.configuredThemeRequest === request) {
          this.configuredThemeRequest = undefined;
        }
        if (current) {
          throw error;
        }
        return;
      }
      if (selectionRevision !== this.session.themeSelectionRevision ||
        !this.isCurrentConfiguredTheme(configured, request, retainSource, panel)) {
        return;
      }
      this.session.setConfiguredThemeFile(configured.key, theme);
    }

    this.ensureWebviewHtml(panel);
    const snapshot = this.createSnapshot(retainSource);
    const actions = planPreviewUpdate(
      this.session.snapshot,
      snapshot,
      reason,
      this.renderedOutputStale && !!snapshot && !this.renderQueue.hasPending(snapshot),
    );
    if (!snapshot || snapshot.lockedSourceMissing) {
      panel.title = PREVIEW_TITLE;
      if (snapshot) {
        this.session.rememberSnapshot(snapshot);
      } else {
        this.session.clearSource();
      }
      this.renderQueue.reset();
      this.webviewClient.invalidateRenderedOutput();
      await this.applyActions(actions);
      return;
    }

    panel.title = `${PREVIEW_TITLE}: ${snapshot.input.title}`;
    if (actions.some((action) => action.type === "renderRequested") && !this.renderedOutputStale) {
      this.invalidateRenderedOutput(reason);
    }
    this.session.rememberSnapshot(snapshot);
    await this.applyActions(actions);
  }

  private async applyActions(actions: readonly PreviewAction[]): Promise<void> {
    const postUpdates = async () => {
      const requestId = this.renderQueue.currentRequestId();
      for (const action of actions) {
        if (!this.panel || !this.renderQueue.isCurrentRequest(requestId)) {
          return;
        }
        if ("snapshot" in action && action.snapshot !== this.session.snapshot) {
          return;
        }
        switch (action.type) {
          case "showEmpty":
            await this.postMessage({
              type: "showEmpty",
              requestId,
              heading: action.lockedSourceMissing ? "Locked Mermaid fence is no longer available" : "No Mermaid source available",
              detail: action.lockedSourceMissing
                ? "Unlock the preview, select a valid Mermaid fence, then lock it again."
                : "Focus a .mmd, .mermaid, or Markdown document with a Mermaid fence, then run Merman: Open Preview.",
              ...(action.lockedSourceMissing ? { lockedSourceMissing: true } : {}),
            });
            break;
          case "sourceListUpdated":
          case "selectionChanged":
          case "diagnosticsUpdated":
          case "settingsUpdated":
            await this.postMessage({
              type: action.type,
              snapshot: snapshotMessagePayload(action.snapshot),
            });
            break;
        }
      }
    };
    const render = actions.find((action) => action.type === "renderRequested");
    if (render) {
      await this.renderSnapshot(render.snapshot, render.reason, postUpdates);
    } else {
      await postUpdates();
    }
  }

  private async renderSnapshot(
    snapshot: PreviewSnapshot,
    reason: PreviewUpdateReason,
    beforeRender?: () => Promise<void>,
  ): Promise<void> {
    if (
      !this.session.snapshot ||
      this.session.snapshot.lockedSourceMissing ||
      !samePreviewRenderKey(snapshot, this.session.snapshot) ||
      this.renderQueue.hasPending(snapshot)
    ) {
      return;
    }
    await this.renderQueue.render(snapshot, reason, {
      beforeRender,
      renderContent: (renderedSnapshot, signal, previousLayoutFrame) =>
        this.renderContent(renderedSnapshot, signal, previousLayoutFrame),
      postMessage: (message) => {
        const currentSnapshot = this.session.snapshot;
        return this.postMessage(
          currentSnapshot && "snapshot" in message && samePreviewRenderKey(snapshot, currentSnapshot)
            ? { ...message, snapshot: snapshotMessagePayload(currentSnapshot) }
            : message,
        );
      },
      info: (message) => this.outputChannel.info(message),
      error: (message) => this.outputChannel.error(message),
      isCurrentRequest: (requestId) =>
        !!this.panel &&
        this.renderQueue.isCurrentRequest(requestId) &&
        !!this.session.snapshot &&
        !this.session.snapshot.lockedSourceMissing &&
        samePreviewRenderKey(snapshot, this.session.snapshot),
      markRendered: (_requestId, renderedSnapshot, content) => {
        this.renderedOutputStale = false;
        this.webviewClient.markRendered(renderedSnapshot, content);
      },
    });
  }

  private createSnapshot(keepSource = false): PreviewSnapshot | undefined {
    return this.session.createSnapshot(
      keepSource ? undefined : vscode.window.activeTextEditor,
      vscode.window.visibleTextEditors,
      collectPreviewDiagnostics,
      keepSource,
      vscode.workspace.textDocuments,
    );
  }

  private async renderContent(
    snapshot: PreviewSnapshot,
    signal: AbortSignal,
    previousLayoutFrame: Buffer | undefined,
  ): Promise<PreviewRenderContent> {
    const renderSettings = getRenderSettings(vscode.Uri.parse(snapshot.documentUri));
    const result = await renderMermanSource({
      context: this.context,
      source: snapshot.input.source,
      format: snapshot.displayMode,
      ...resolvedRenderSettings(
        snapshot.resolvedTheme,
        previewCliBackground(snapshot.background),
        renderSettings,
      ),
      outputChannel: this.outputChannel,
      signalLabel: "preview",
      signal,
      previewFitWidth: snapshot.sourceKey.fitWidth,
      previewLayoutFrame: snapshot.displayMode === "svg"
        ? { previous: previousLayoutFrame }
        : undefined,
    });
    const content = result.stdout.toString("utf8");
    if (snapshot.displayMode === "svg") {
      assertSelfContainedPreviewSvg(content);
    }
    return { content, previewLayoutFrame: result.previewLayoutFrame };
  }

  private ensureWebviewHtml(panel: vscode.WebviewPanel): void {
    this.webviewClient.ensureHtml(panel);
  }

  private async postMessage(message: PreviewToWebviewMessage): Promise<void> {
    await this.webviewClient.post(this.panel, message);
  }

  private clearPendingRender(): void {
    if (this.renderTimer) {
      clearTimeout(this.renderTimer);
      this.renderTimer = undefined;
    }
  }

  private async handleWebviewMessage(message: PreviewFromWebviewMessage): Promise<void> {
    if (!isPreviewFromWebviewMessage(message)) {
      return;
    }
    switch (message.type) {
      case "ready":
        await this.webviewClient.acceptReady(
          this.panel,
          this.session.snapshot,
          (snapshot) =>
            this.applyActions(snapshot.lockedSourceMissing ? [{ type: "showEmpty", lockedSourceMissing: true }] : [
              { type: "sourceListUpdated", snapshot },
              { type: "diagnosticsUpdated", snapshot },
              { type: "settingsUpdated", snapshot },
            ]),
          (snapshot) => this.renderSnapshot(snapshot, "panel-visible"),
        );
        return;
      case "refresh":
        this.forceRefresh();
        return;
      case "showSource":
        await this.showSource();
        return;
      case "copySvg":
        await this.copySvg(message.svg, message.sourceKey);
        return;
      case "exportRendered":
        await this.exportRendered(message.format, message.sourceKey, message.svgOutlines);
        return;
      case "revealDiagnostic":
        await this.revealCurrentDiagnostic();
        return;
      case "selectSource":
        this.selectSource(message.sourceId);
        return;
      case "setLocked":
        this.setLocked(message.locked, false);
        return;
      case "setDiagramTheme":
        this.setDiagramTheme(message.theme);
        return;
      case "setDisplayMode":
        this.setDisplayMode(message.mode);
        return;
      case "setBackground":
        this.setBackground(message.background);
        return;
      case "setAppearance":
        this.setAppearance(message.appearance);
        return;
      case "setViewerBackground":
        if (this.session.setViewerBackground(message.background)) {
          this.scheduleRefresh("viewer-background", true);
        }
        return;
      case "importTheme":
        await this.importTheme();
        return;
    }
  }

  private handleWebviewMessageError(error: unknown): void {
    const message = errorMessage(error);
    this.outputChannel.error(`Preview webview message failed: ${message}`);
    void vscode.window.showErrorMessage(`Merman preview action failed: ${message}`);
  }

  private handleRefreshError(error: unknown): void {
    const message = errorMessage(error);
    this.outputChannel.error(`Preview refresh failed: ${message}`);
    void vscode.window.showErrorMessage(`Merman preview refresh failed: ${message}`);
  }

  private selectSource(sourceId: string): void {
    if (
      !this.session.selectSource(
        vscode.window.activeTextEditor,
        vscode.window.visibleTextEditors,
        sourceId,
      )
    ) {
      return;
    }
    this.scheduleRefresh("source-select", true);
  }

  private setDiagramTheme(theme: PreviewDiagramTheme): void {
    if (!isPreviewDiagramTheme(theme) || !this.discovery?.choices.some((choice) => choice.id === theme) ||
      !this.session.setDiagramTheme(theme)) {
      return;
    }
    this.themeGeneration += 1;
    this.scheduleRefresh("diagram-theme", true);
  }

  private setAppearance(preference: ThemeAppearancePreference): void {
    if (!isThemePreference(preference) || !this.session.setAppearance(preference)) {
      return;
    }
    this.themeGeneration += 1;
    this.scheduleRefresh("appearance", true);
  }

  private async importTheme(): Promise<void> {
    const discovery = this.discovery;
    if (!discovery?.choices.some((choice) => choice.id === "file")) {
      throw new Error("Importing v2 theme JSON requires a CLI with `theme check` support.");
    }
    const generation = ++this.themeGeneration;
    const files = await vscode.window.showOpenDialog({
      canSelectMany: false,
      canSelectFolders: false,
      filters: { "Theme JSON": ["json"] },
      openLabel: "Import theme",
      title: "Import a Merman theme document",
    });
    if (!files?.[0] || this.disposed || generation !== this.themeGeneration) {
      return;
    }
    let imported;
    try {
      imported = await checkThemeFile(this.context, files[0], discovery, this.session.appearancePreference);
    } catch (error) {
      if (this.disposed || generation !== this.themeGeneration) return;
      throw error;
    }
    if (this.disposed || generation !== this.themeGeneration) {
      return;
    }
    this.session.importTheme(imported);
    this.scheduleRefresh("diagram-theme", true);
  }

  private setDisplayMode(displayMode: PreviewDisplayMode): void {
    if (!isPreviewDisplayMode(displayMode) || !this.session.setDisplayMode(displayMode)) {
      return;
    }
    this.scheduleRefresh("display-mode", true);
  }

  private setBackground(background: PreviewBackground): void {
    if (!this.session.setBackground(background)) {
      return;
    }
    this.scheduleRefresh("background", true);
  }

  private async copySvg(svg: string, renderedSourceKey: PreviewSourceKey): Promise<void> {
    const snapshot = this.currentRenderedOutputSnapshot(renderedSourceKey);
    if (!snapshot) {
      return;
    }
    assertSelfContainedPreviewSvg(svg);
    await vscode.env.clipboard.writeText(svg);
    void vscode.window.showInformationMessage("Copied Mermaid SVG to clipboard.");
  }

  private async exportRendered(
    format: ExportFormat,
    renderedSourceKey: PreviewSourceKey,
    svgOutlines?: boolean,
  ): Promise<void> {
    const snapshot = this.currentRenderedOutputSnapshot(renderedSourceKey);
    if (!snapshot) {
      return;
    }
    const outlineSuffix = format === "svg" && svgOutlines ? "-outlines" : "";
    const exportKey = `${format}${outlineSuffix}\u0000${previewSourceKeyId(renderedSourceKey)}`;
    if (this.activeRenderedExports.has(exportKey)) {
      return;
    }

    const documentUri = vscode.Uri.parse(snapshot.documentUri);
    const renderSettings = getRenderSettings(documentUri);
    this.activeRenderedExports.add(exportKey);
    try {
      await exportRenderedDiagram({
        context: this.context,
        outputChannel: this.outputChannel,
        sourceUri: documentUri,
        exportBaseName: snapshot.input.exportBaseName,
        source: snapshot.input.source,
        format,
        ...resolvedRenderSettings(
          snapshot.resolvedTheme,
          previewCliBackground(snapshot.background),
          renderSettings,
        ),
        ...(format === "svg" && svgOutlines ? { svgOutlines: true } : {}),
        signalLabel: `preview-export-${format}${outlineSuffix}`,
        failureMessagePrefix: "Merman preview export failed",
      });
    } finally {
      this.activeRenderedExports.delete(exportKey);
    }
  }

  private currentRenderedOutputSnapshot(renderedSourceKey: PreviewSourceKey): PreviewSnapshot | undefined {
    const snapshot = this.session.snapshot;
    if (!snapshot) {
      void vscode.window.showWarningMessage(
        "Open a Mermaid preview before copying or exporting the rendered diagram.",
      );
      return undefined;
    }
    if (snapshot.lockedSourceMissing || this.renderedOutputStale ||
      !samePreviewSourceKey(snapshot.sourceKey, renderedSourceKey)) {
      void vscode.window.showWarningMessage(
        "Wait for the latest Mermaid preview to finish rendering before copying or exporting.",
      );
      return undefined;
    }
    return snapshot;
  }

  private async revealCurrentDiagnostic(): Promise<void> {
    const snapshot = this.session.snapshot;
    const target = snapshot?.diagnostics?.firstTarget;
    if (!snapshot || !target || target.uri !== snapshot.documentUri) {
      return;
    }
    await revealDiagnosticTarget(target);
  }
}

function collectPreviewDiagnostics(
  uri: vscode.Uri,
  diagnosticRange: { startLine: number; endLine: number },
  documentVersion: number,
): PreviewDiagnostics {
  return collectMermanPreviewDiagnostics(
    vscode.languages.getDiagnostics(uri),
    uri.toString(),
    diagnosticRange,
    documentVersion,
  );
}

async function revealDiagnosticTarget(target: PreviewDiagnosticTarget): Promise<void> {
  if (!isValidDiagnosticTarget(target)) {
    return;
  }
  const document = await vscode.workspace.openTextDocument(vscode.Uri.parse(target.uri));
  const range = new vscode.Range(
    new vscode.Position(target.startLine, target.startCharacter),
    new vscode.Position(target.endLine, target.endCharacter),
  );
  await vscode.window.showTextDocument(document, {
    preview: false,
    preserveFocus: false,
    selection: range,
  });
}

function isValidDiagnosticTarget(target: PreviewDiagnosticTarget): boolean {
  return (
    typeof target.uri === "string" &&
    isNonNegativeInteger(target.startLine) &&
    isNonNegativeInteger(target.startCharacter) &&
    isNonNegativeInteger(target.endLine) &&
    isNonNegativeInteger(target.endCharacter) &&
    (target.startLine < target.endLine ||
      (target.startLine === target.endLine && target.startCharacter <= target.endCharacter))
  );
}

function isNonNegativeInteger(value: number): boolean {
  return Number.isInteger(value) && value >= 0;
}
