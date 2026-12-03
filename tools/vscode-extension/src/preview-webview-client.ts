import * as vscode from "vscode";

import { previewSourceKeyId, type PreviewSnapshot } from "./preview-model.js";
import {
  snapshotMessagePayload,
  type PreviewToWebviewMessage,
} from "./preview-messages.js";
import { renderPreviewHtml } from "./preview-html.js";

export class PreviewWebviewClient {
  private htmlInitialized = false;
  private readyObserved = false;
  private ready = false;
  private sessionGeneration = 0;
  private activeDrain: Promise<void> | undefined;
  private activeReplay: Promise<void> | undefined;
  private pendingMessages = new PendingPreviewMessages();
  private lastRenderedKeyId: string | undefined;
  private lastRenderedContent: string | undefined;

  constructor(private readonly extensionUri: vscode.Uri) {}

  reset(): void {
    this.sessionGeneration += 1;
    this.htmlInitialized = false;
    this.readyObserved = false;
    this.ready = false;
    this.activeDrain = undefined;
    this.activeReplay = undefined;
    this.pendingMessages.clear();
    this.lastRenderedKeyId = undefined;
    this.lastRenderedContent = undefined;
  }

  ensureHtml(panel: vscode.WebviewPanel): void {
    if (this.htmlInitialized) {
      return;
    }
    const webview = panel.webview;
    webview.html = renderPreviewHtml({
      resources: {
        cspSource: webview.cspSource,
        stylesUri: webviewResourceUri(webview, this.extensionUri, "preview.css"),
        scriptUri: webviewResourceUri(webview, this.extensionUri, "preview.js"),
      },
    });
    this.sessionGeneration += 1;
    this.htmlInitialized = true;
    this.readyObserved = false;
    this.ready = false;
    this.activeDrain = undefined;
    this.activeReplay = undefined;
    this.pendingMessages.clear();
  }

  async post(panel: vscode.WebviewPanel | undefined, message: PreviewToWebviewMessage): Promise<void> {
    if (!panel) {
      return;
    }
    if (!this.ready) {
      this.pendingMessages.enqueue(message);
      if (this.activeDrain) {
        await this.activeDrain.catch(() => undefined);
      } else if (this.readyObserved) {
        await this.startDrain(panel);
      }
      return;
    }
    await this.postDirect(panel, message, this.sessionGeneration);
  }

  markRendered(snapshot: PreviewSnapshot, content: string): void {
    this.lastRenderedKeyId = previewSourceKeyId(snapshot.sourceKey);
    this.lastRenderedContent = content;
  }

  invalidateRenderedOutput(): void {
    this.lastRenderedKeyId = undefined;
    this.lastRenderedContent = undefined;
  }

  acceptReady(
    panel: vscode.WebviewPanel | undefined,
    currentSnapshot: PreviewSnapshot | undefined,
    replaySnapshotUi: (snapshot: PreviewSnapshot) => Promise<void>,
    rerenderSnapshot: (snapshot: PreviewSnapshot) => Promise<void>,
  ): Promise<void> {
    if (!panel) {
      this.ready = true;
      this.pendingMessages.clear();
      return Promise.resolve();
    }

    this.readyObserved = true;
    if (this.activeDrain) {
      return this.activeDrain;
    }
    if (this.activeReplay) {
      return this.activeReplay;
    }
    if (this.pendingMessages.hasMessages()) {
      return this.startDrain(panel);
    }

    this.ready = true;
    if (!currentSnapshot) {
      return Promise.resolve();
    }
    const generation = this.sessionGeneration;
    this.activeReplay = Promise.resolve().then(async () => {
      if (this.sessionGeneration === generation) {
        await this.replayCurrentSnapshot(panel, currentSnapshot, replaySnapshotUi, rerenderSnapshot);
      }
    }).finally(() => {
      if (this.sessionGeneration === generation) {
        this.activeReplay = undefined;
      }
    });
    return this.activeReplay;
  }

  private async replayCurrentSnapshot(
    panel: vscode.WebviewPanel,
    currentSnapshot: PreviewSnapshot,
    replaySnapshotUi: (snapshot: PreviewSnapshot) => Promise<void>,
    rerenderSnapshot: (snapshot: PreviewSnapshot) => Promise<void>,
  ): Promise<void> {
    const generation = this.sessionGeneration;
    await replaySnapshotUi(currentSnapshot);
    if (this.sessionGeneration !== generation || !this.ready) {
      return;
    }
    if (this.lastRenderedContent && this.lastRenderedKeyId === previewSourceKeyId(currentSnapshot.sourceKey)) {
      await this.post(panel, {
        type: "renderSucceeded",
        requestId: 0,
        snapshot: snapshotMessagePayload(currentSnapshot),
        content: this.lastRenderedContent,
      });
      return;
    }
    await rerenderSnapshot(currentSnapshot);
  }

  private startDrain(panel: vscode.WebviewPanel): Promise<void> {
    const generation = this.sessionGeneration;
    this.activeDrain = Promise.resolve().then(() => this.drainPendingMessages(panel, generation));
    return this.activeDrain;
  }

  private async drainPendingMessages(
    panel: vscode.WebviewPanel,
    generation: number,
  ): Promise<void> {
    try {
      while (this.sessionGeneration === generation && this.pendingMessages.hasMessages()) {
        const pending = this.pendingMessages.drain();
        for (const [index, pendingMessage] of pending.entries()) {
          if (this.sessionGeneration !== generation) {
            return;
          }
          try {
            await this.postDirect(panel, pendingMessage, generation);
          } catch (error) {
            if (this.sessionGeneration !== generation) {
              return;
            }
            const arrivedDuringDrain = this.pendingMessages.drain();
            this.pendingMessages.replace([...pending.slice(index), ...arrivedDuringDrain]);
            throw error;
          }
        }
      }
      if (this.sessionGeneration === generation) {
        this.ready = true;
      }
    } finally {
      if (this.sessionGeneration === generation) {
        this.activeDrain = undefined;
      }
    }
  }

  private async postDirect(
    panel: vscode.WebviewPanel,
    message: PreviewToWebviewMessage,
    generation: number,
  ): Promise<void> {
    if (this.sessionGeneration !== generation) {
      return;
    }
    try {
      const accepted = await panel.webview.postMessage(message);
      if (this.sessionGeneration === generation && !accepted) {
        throw new Error("Preview webview did not accept the message.");
      }
    } catch (error) {
      if (this.sessionGeneration === generation) {
        throw error;
      }
    }
  }
}

class PendingPreviewMessages {
  private empty: PreviewToWebviewMessage | undefined;
  private sourceList: PreviewToWebviewMessage | undefined;
  private selection: PreviewToWebviewMessage | undefined;
  private diagnostics: PreviewToWebviewMessage | undefined;
  private settings: PreviewToWebviewMessage | undefined;
  private renderInvalidated: PreviewToWebviewMessage | undefined;
  private renderStarted: PreviewToWebviewMessage | undefined;
  private renderFinished: PreviewToWebviewMessage | undefined;

  clear(): void {
    this.empty = undefined;
    this.sourceList = undefined;
    this.selection = undefined;
    this.diagnostics = undefined;
    this.settings = undefined;
    this.renderInvalidated = undefined;
    this.renderStarted = undefined;
    this.renderFinished = undefined;
  }

  hasMessages(): boolean {
    return this.messages().length > 0;
  }

  enqueue(message: PreviewToWebviewMessage): void {
    switch (message.type) {
      case "showEmpty":
        this.clear();
        this.empty = message;
        return;
      case "sourceListUpdated":
        this.empty = undefined;
        this.sourceList = message;
        return;
      case "selectionChanged":
        this.empty = undefined;
        this.selection = message;
        return;
      case "diagnosticsUpdated":
        this.empty = undefined;
        this.diagnostics = message;
        return;
      case "settingsUpdated":
        this.empty = undefined;
        this.settings = message;
        return;
      case "renderInvalidated":
        this.empty = undefined;
        this.renderInvalidated = message;
        this.renderStarted = undefined;
        this.renderFinished = undefined;
        return;
      case "renderStarted":
        this.empty = undefined;
        this.renderInvalidated = undefined;
        this.renderStarted = message;
        if (
          this.renderFinished &&
          requestId(this.renderFinished) < requestId(message)
        ) {
          this.renderFinished = undefined;
        }
        return;
      case "renderSucceeded":
      case "renderFailed":
        this.empty = undefined;
        if (!this.renderStarted || requestId(message) >= requestId(this.renderStarted)) {
          this.renderFinished = message;
        }
        return;
    }
  }

  drain(): PreviewToWebviewMessage[] {
    const messages = this.messages();
    this.clear();
    return messages;
  }

  replace(messages: PreviewToWebviewMessage[]): void {
    this.clear();
    for (const message of messages) {
      this.enqueue(message);
    }
  }

  private messages(): PreviewToWebviewMessage[] {
    if (this.empty) {
      return [this.empty];
    }
    return [
      this.sourceList,
      this.selection,
      this.diagnostics,
      this.settings,
      this.renderInvalidated,
      this.renderStarted,
      this.renderFinished,
    ].filter((message): message is PreviewToWebviewMessage => Boolean(message));
  }
}

function requestId(message: PreviewToWebviewMessage): number {
  return "requestId" in message && typeof message.requestId === "number" ? message.requestId : -1;
}

function webviewResourceUri(
  webview: vscode.Webview,
  extensionUri: vscode.Uri,
  fileName: string,
): string {
  return webview.asWebviewUri(vscode.Uri.joinPath(extensionUri, "media", fileName)).toString();
}
