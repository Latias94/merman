import * as assert from "node:assert/strict";
import Module from "node:module";
import type * as vscode from "vscode";
import { describe, it } from "node:test";

import type { PreviewSnapshot } from "../preview-model.js";
import type { PreviewToWebviewMessage } from "../preview-messages.js";

describe("preview webview client", () => {
  it("retries unsent ready messages on the next post without another ready", async () => {
    const { PreviewWebviewClient } = loadPreviewWebviewClient();
    const client = new PreviewWebviewClient({} as vscode.Uri);
    const posted: PreviewToWebviewMessage[] = [];
    const panel = {
      webview: {
        postMessage: async (message: PreviewToWebviewMessage) => {
          posted.push(message);
          return posted.length !== 2;
        },
      },
    } as unknown as vscode.WebviewPanel;

    await client.post(panel, message("sourceListUpdated"));
    await client.post(panel, message("renderStarted"));
    await client.post(panel, message("renderSucceeded"));

    await assert.rejects(
      client.acceptReady(panel, undefined, async () => {}, async () => {}),
      /Preview webview did not accept the message/,
    );
    assert.deepEqual(posted.map(({ type }) => type), ["sourceListUpdated", "renderStarted"]);

    await client.post(panel, message("settingsUpdated"));

    assert.deepEqual(posted.map(({ type }) => type), [
      "sourceListUpdated",
      "renderStarted",
      "settingsUpdated",
      "renderStarted",
      "renderSucceeded",
    ]);
  });

  it("coalesces pre-ready render messages to the latest lifecycle", async () => {
    const { PreviewWebviewClient } = loadPreviewWebviewClient();
    const client = new PreviewWebviewClient({} as vscode.Uri);
    const posted: PreviewToWebviewMessage[] = [];
    const panel = {
      webview: {
        postMessage: async (message: PreviewToWebviewMessage) => {
          posted.push(message);
          return true;
        },
      },
    } as unknown as vscode.WebviewPanel;

    await client.post(panel, renderMessage("renderStarted", 1));
    await client.post(panel, renderMessage("renderSucceeded", 1));
    await client.post(panel, renderMessage("renderStarted", 2));
    await client.post(panel, renderMessage("renderFailed", 2));

    await client.acceptReady(panel, undefined, async () => {}, async () => {});

    assert.deepEqual(posted.map(({ type }) => type), ["renderStarted", "renderFailed"]);
    assert.deepEqual(
      posted.map((postedMessage) =>
        "requestId" in postedMessage ? postedMessage.requestId : undefined,
      ),
      [2, 2],
    );
  });

  it("does not replay stale rendered content after invalidation", async () => {
    const { PreviewWebviewClient } = loadPreviewWebviewClient();
    const client = new PreviewWebviewClient({} as vscode.Uri);
    const posted: PreviewToWebviewMessage[] = [];
    const panel = {
      webview: {
        postMessage: async (message: PreviewToWebviewMessage) => {
          posted.push(message);
          return true;
        },
      },
    } as unknown as vscode.WebviewPanel;
    const snapshot = previewSnapshot();

    client.markRendered(snapshot, "<svg><text>old</text></svg>");
    client.invalidateRenderedOutput();

    let replayed = false;
    let rerendered = false;
    await client.acceptReady(
      panel,
      snapshot,
      async () => {
        replayed = true;
      },
      async (actualSnapshot) => {
        rerendered = actualSnapshot === snapshot;
      },
    );

    assert.equal(replayed, true);
    assert.equal(rerendered, true);
    assert.deepEqual(posted, []);
  });

  it("shares an empty-queue snapshot replay with concurrent ready callers", async () => {
    const { PreviewWebviewClient } = loadPreviewWebviewClient();
    const client = new PreviewWebviewClient({} as vscode.Uri);
    const snapshot = previewSnapshot();
    client.markRendered(snapshot, "<svg/>");
    const posted: PreviewToWebviewMessage[] = [];
    let releaseFirstPost!: () => void;
    const firstPostGate = new Promise<void>((resolve) => {
      releaseFirstPost = resolve;
    });
    let firstPostStarted!: () => void;
    const firstPostEntered = new Promise<void>((resolve) => {
      firstPostStarted = resolve;
    });
    const panel = {
      webview: {
        postMessage: async (postedMessage: PreviewToWebviewMessage) => {
          posted.push(postedMessage);
          if (posted.length === 1) {
            firstPostStarted();
            await firstPostGate;
          }
          return true;
        },
      },
    } as unknown as vscode.WebviewPanel;
    const acceptReady = () => client.acceptReady(
      panel,
      snapshot,
      () => client.post(panel, message("sourceListUpdated")),
      async () => assert.fail("Expected cached content to be replayed"),
    );

    const firstReady = acceptReady();
    await firstPostEntered;
    const secondReady = acceptReady();
    releaseFirstPost();
    await Promise.all([firstReady, secondReady]);
    assert.deepEqual(posted.map(({ type }) => type), ["sourceListUpdated", "renderSucceeded"]);
    assert.equal(secondReady, firstReady);

    await acceptReady();
    assert.deepEqual(posted.map(({ type }) => type), [
      "sourceListUpdated", "renderSucceeded", "sourceListUpdated", "renderSucceeded",
    ]);
  });

  it("orders concurrent post() calls after queued messages while acceptReady is draining", async () => {
    const { PreviewWebviewClient } = loadPreviewWebviewClient();
    const client = new PreviewWebviewClient({} as vscode.Uri);
    const posted: PreviewToWebviewMessage[] = [];
    let releaseFirstPost!: () => void;
    const firstPostGate = new Promise<void>((resolve) => {
      releaseFirstPost = resolve;
    });
    let firstPostStarted!: () => void;
    const firstPostEntered = new Promise<void>((resolve) => {
      firstPostStarted = resolve;
    });
    const panel = {
      webview: {
        postMessage: async (postedMessage: PreviewToWebviewMessage) => {
          posted.push(postedMessage);
          if (posted.length === 1) {
            firstPostStarted();
            await firstPostGate;
          }
          return true;
        },
      },
    } as unknown as vscode.WebviewPanel;

    await client.post(panel, message("sourceListUpdated"));
    await client.post(panel, renderMessage("renderStarted", 1));

    const readyPromise = client.acceptReady(panel, undefined, async () => {}, async () => {});
    await firstPostEntered;

    const concurrentPost = client.post(panel, renderMessage("renderSucceeded", 1));
    assert.deepEqual(posted.map(({ type }) => type), ["sourceListUpdated"]);

    releaseFirstPost();
    await Promise.all([readyPromise, concurrentPost]);

    assert.deepEqual(posted.map(({ type }) => type), [
      "sourceListUpdated",
      "renderStarted",
      "renderSucceeded",
    ]);
    assert.deepEqual(
      posted.map((postedMessage) =>
        "requestId" in postedMessage ? postedMessage.requestId : undefined,
      ),
      [undefined, 1, 1],
    );
  });

  it("preserves messages queued during a failed acceptReady drain for the next ready", async () => {
    const { PreviewWebviewClient } = loadPreviewWebviewClient();
    const client = new PreviewWebviewClient({} as vscode.Uri);
    const posted: PreviewToWebviewMessage[] = [];
    let failSecondPost = true;
    let releaseSecondPost!: () => void;
    const secondPostGate = new Promise<void>((resolve) => {
      releaseSecondPost = resolve;
    });
    let secondPostStarted!: () => void;
    const secondPostEntered = new Promise<void>((resolve) => {
      secondPostStarted = resolve;
    });
    const panel = {
      webview: {
        postMessage: async (postedMessage: PreviewToWebviewMessage) => {
          posted.push(postedMessage);
          if (failSecondPost && posted.length === 2) {
            secondPostStarted();
            await secondPostGate;
            return false;
          }
          return true;
        },
      },
    } as unknown as vscode.WebviewPanel;

    await client.post(panel, message("sourceListUpdated"));
    await client.post(panel, renderMessage("renderStarted", 1));

    const readyPromise = client.acceptReady(panel, undefined, async () => {}, async () => {});
    await secondPostEntered;

    const concurrentPost = client.post(panel, renderMessage("renderSucceeded", 1));
    releaseSecondPost();

    await assert.rejects(readyPromise, /Preview webview did not accept the message/);
    await concurrentPost;

    failSecondPost = false;
    await client.acceptReady(panel, undefined, async () => {}, async () => {});

    assert.deepEqual(posted.map(({ type }) => type), [
      "sourceListUpdated",
      "renderStarted",
      "renderStarted",
      "renderSucceeded",
    ]);
    assert.deepEqual(
      posted.map((postedMessage) =>
        "requestId" in postedMessage ? postedMessage.requestId : undefined,
      ),
      [undefined, 1, 1, 1],
    );
  });

  it("shares a single ready retry with concurrent ready callers and posts", async () => {
    const { PreviewWebviewClient } = loadPreviewWebviewClient();
    const client = new PreviewWebviewClient({} as vscode.Uri);
    const posted: PreviewToWebviewMessage[] = [];
    let releaseFirst!: () => void;
    const firstGate = new Promise<void>((resolve) => {
      releaseFirst = resolve;
    });
    let firstEntered!: () => void;
    const entered = new Promise<void>((resolve) => {
      firstEntered = resolve;
    });
    const panel = {
      webview: {
        postMessage: async (postedMessage: PreviewToWebviewMessage) => {
          posted.push(postedMessage);
          if (posted.length === 1) {
            return false;
          }
          if (posted.length === 2) {
            firstEntered();
            await firstGate;
          }
          return true;
        },
      },
    } as unknown as vscode.WebviewPanel;

    await client.post(panel, renderMessage("renderStarted", 1));
    await assert.rejects(
      client.acceptReady(panel, undefined, async () => {}, async () => {}),
      /Preview webview did not accept the message/,
    );
    const firstReady = client.acceptReady(panel, undefined, async () => {}, async () => {});
    await entered;
    const secondReady = client.acceptReady(panel, previewSnapshot(), async () => {
      assert.fail("A concurrent ready must not replay the snapshot");
    }, async () => {});
    const finishingPost = client.post(panel, renderMessage("renderSucceeded", 1));
    const sharedDrain = firstReady === secondReady;
    releaseFirst();
    await Promise.all([firstReady, secondReady, finishingPost]);
    assert.equal(sharedDrain, true);
    assert.deepEqual(posted.map(({ type }) => type), ["renderStarted", "renderStarted", "renderSucceeded"]);
  });

  for (const failure of ["rejection", "false"] as const) {
    for (const path of ["direct post", "ready drain"] as const) {
      it(`ignores stale ${failure} from a ${path} after reset`, async () => {
        const { PreviewWebviewClient } = loadPreviewWebviewClient();
        const client = new PreviewWebviewClient({} as vscode.Uri);
        let resolvePost!: (accepted: boolean) => void;
        let rejectPost!: (error: Error) => void;
        const result = new Promise<boolean>((resolve, reject) => {
          resolvePost = resolve;
          rejectPost = reject;
        });
        const panel = {
          webview: {
            postMessage: () => result,
          },
        } as unknown as vscode.WebviewPanel;
        const acceptReady = () => client.acceptReady(panel, undefined, async () => {}, async () => {});
        let delivery: Promise<void>;
        if (path === "direct post") {
          await acceptReady();
          delivery = client.post(panel, message("sourceListUpdated"));
        } else {
          await client.post(panel, message("sourceListUpdated"));
          delivery = acceptReady();
        }
        await Promise.resolve();
        client.reset();
        if (failure === "rejection") {
          rejectPost(new Error("webview disposed"));
        } else {
          resolvePost(false);
        }
        await delivery;
      });
    }
  }

  it("aborts an in-flight drain cleanly when reset() is called", async () => {
    const { PreviewWebviewClient } = loadPreviewWebviewClient();
    const client = new PreviewWebviewClient({} as vscode.Uri);
    const posted: PreviewToWebviewMessage[] = [];
    let releaseFirst!: () => void;
    const firstGate = new Promise<void>((resolve) => {
      releaseFirst = resolve;
    });
    let firstEntered!: () => void;
    const entered = new Promise<void>((resolve) => {
      firstEntered = resolve;
    });
    const panel = {
      webview: {
        postMessage: async (postedMessage: PreviewToWebviewMessage) => {
          posted.push(postedMessage);
          if (posted.length === 1) {
            firstEntered();
            await firstGate;
          }
          return true;
        },
      },
    } as unknown as vscode.WebviewPanel;

    await client.post(panel, message("sourceListUpdated"));
    await client.post(panel, renderMessage("renderStarted", 1));

    const readyPromise = client.acceptReady(panel, undefined, async () => {}, async () => {});
    await entered;
    client.reset();
    releaseFirst();
    await readyPromise;

    assert.deepEqual(posted.map(({ type }) => type), ["sourceListUpdated"]);
    await client.acceptReady(panel, undefined, async () => {}, async () => {});
    assert.deepEqual(posted.map(({ type }) => type), ["sourceListUpdated"]);
  });
});

function message(type: string): PreviewToWebviewMessage {
  return { type } as PreviewToWebviewMessage;
}

function renderMessage(type: string, requestId: number): PreviewToWebviewMessage {
  return { type, requestId } as PreviewToWebviewMessage;
}

function previewSnapshot(): PreviewSnapshot {
  const sourceKey = {
    documentUri: "file:///tmp/example.mmd",
    sourceId: "document",
    sourceHash: "hash",
    diagramTheme: "default" as const,
    displayMode: "svg" as const,
    background: "paper" as const,
  };
  return {
    documentUri: sourceKey.documentUri,
    documentVersion: 1,
    input: {
      sourceId: sourceKey.sourceId,
      source: "graph TD\nA-->B\n",
      title: "example.mmd",
      subtitle: "Mermaid source file",
      exportBaseName: "example",
      kind: "mermaid-file",
      sourceRange: {
        startLine: 0,
        endLine: 1,
      },
      diagnosticRange: {
        startLine: 0,
        endLine: 1,
      },
    },
    sources: [],
    selectionLine: 0,
    selected: true,
    diagramTheme: sourceKey.diagramTheme,
    displayMode: sourceKey.displayMode,
    background: sourceKey.background,
    locked: false,
    sourceKey,
    sourceLocationKey: "file:///tmp/example.mmd\u0000document",
  };
}

function loadPreviewWebviewClient(): typeof import("../preview-webview-client.js") {
  type LoadModule = (this: unknown, request: string, parent: unknown, isMain: boolean) => unknown;
  const moduleWithLoad = Module as typeof Module & { _load: LoadModule };
  const originalLoad = moduleWithLoad._load;
  moduleWithLoad._load = function patchedLoad(
    this: unknown,
    request: string,
    parent: unknown,
    isMain: boolean,
  ): unknown {
    if (request === "vscode") {
      return {};
    }
    return originalLoad.call(this, request, parent, isMain);
  };
  try {
    delete require.cache[require.resolve("../preview-webview-client.js")];
    return require("../preview-webview-client.js") as typeof import("../preview-webview-client.js");
  } finally {
    moduleWithLoad._load = originalLoad;
  }
}
