import * as assert from "node:assert/strict";
import { describe, it } from "node:test";

import {
  isPreviewDiagramTheme,
  isPreviewFromWebviewMessage,
} from "../preview-messages.js";

describe("preview message validation", () => {
  const sourceKey = {
    documentUri: "file:///workspace/example.mmd",
    sourceId: "document",
    sourceHash: "hash",
    diagramTheme: "source",
    displayMode: "svg",
    background: "paper",
  };

  it("accepts theme IDs and excludes paths from the webview protocol", () => {
    assert.equal(isPreviewDiagramTheme("forest"), true);
    assert.equal(isPreviewDiagramTheme("source"), true);
    assert.equal(isPreviewDiagramTheme("studio"), true);
    assert.equal(isPreviewDiagramTheme("/private/theme.json"), false);
    assert.equal(isPreviewDiagramTheme(undefined), false);
  });

  it("accepts valid webview command payloads", () => {
    assert.equal(isPreviewFromWebviewMessage({ type: "ready" }), true);
    assert.equal(isPreviewFromWebviewMessage({ type: "refresh" }), true);
    assert.equal(isPreviewFromWebviewMessage({ type: "showSource" }), true);
    assert.equal(isPreviewFromWebviewMessage({ type: "copySvg", svg: "<svg></svg>", sourceKey }), true);
    assert.equal(isPreviewFromWebviewMessage({ type: "exportRendered", format: "svg", sourceKey }), true);
    assert.equal(isPreviewFromWebviewMessage({ type: "exportRendered", format: "svg", svgOutlines: true, sourceKey }), true);
    assert.equal(isPreviewFromWebviewMessage({ type: "exportRendered", format: "png", sourceKey }), true);
    assert.equal(isPreviewFromWebviewMessage({ type: "exportRendered", format: "pdf", sourceKey }), true);
    assert.equal(isPreviewFromWebviewMessage({ type: "revealDiagnostic" }), true);
    assert.equal(isPreviewFromWebviewMessage({ type: "selectSource", sourceId: "fence-2" }), true);
    assert.equal(isPreviewFromWebviewMessage({ type: "setDiagramTheme", theme: "studio" }), true);
    assert.equal(isPreviewFromWebviewMessage({ type: "setDisplayMode", mode: "ascii" }), true);
    assert.equal(isPreviewFromWebviewMessage({ type: "setDisplayMode", mode: "unicode" }), true);
    assert.equal(isPreviewFromWebviewMessage({ type: "setBackground", background: "paper" }), true);
    assert.equal(isPreviewFromWebviewMessage({ type: "setLocked", locked: true }), true);
    assert.equal(isPreviewFromWebviewMessage({ type: "setAppearance", appearance: "follow-editor" }), true);
    assert.equal(isPreviewFromWebviewMessage({ type: "setViewerBackground", background: "auto" }), true);
    assert.equal(isPreviewFromWebviewMessage({ type: "importTheme" }), true);
  });

  it("rejects malformed or unknown webview command payloads", () => {
    assert.equal(isPreviewFromWebviewMessage(null), false);
    assert.equal(isPreviewFromWebviewMessage({ type: "copySvg", svg: 1, sourceKey }), false);
    assert.equal(isPreviewFromWebviewMessage({ type: "copySvg", svg: "<svg></svg>" }), false);
    assert.equal(isPreviewFromWebviewMessage({ type: "exportRendered", format: "svg" }), false);
    assert.equal(isPreviewFromWebviewMessage({ type: "exportRendered", format: "jpeg", sourceKey }), false);
    assert.equal(isPreviewFromWebviewMessage({ type: "exportRendered", format: "pdf", svgOutlines: true, sourceKey }), false);
    assert.equal(isPreviewFromWebviewMessage({ type: "exportRendered", format: "svg", svgOutlines: "yes", sourceKey }), false);
    assert.equal(isPreviewFromWebviewMessage({ type: "revealDiagnostic", target: "{}" }), false);
    assert.equal(isPreviewFromWebviewMessage({ type: "selectSource" }), false);
    assert.equal(isPreviewFromWebviewMessage({ type: "setDisplayMode", mode: "png" }), false);
    assert.equal(isPreviewFromWebviewMessage({ type: "setBackground", background: "blue" }), false);
    assert.equal(isPreviewFromWebviewMessage({ type: "setLocked", locked: "true" }), false);
    assert.equal(isPreviewFromWebviewMessage({ type: "unknownPreviewCommand" }), false);
    assert.equal(isPreviewFromWebviewMessage({ type: "deleteEverything" }), false);
    assert.equal(isPreviewFromWebviewMessage({ type: "importTheme", path: "/private/theme.json" }), false);
    assert.equal(isPreviewFromWebviewMessage({ type: "setDiagramTheme", theme: "../../secret" }), false);
    assert.equal(isPreviewFromWebviewMessage({ type: "setAppearance", appearance: "auto" }), false);
  });
});
