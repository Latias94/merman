import * as assert from "node:assert/strict";
import type { SpawnOptions } from "node:child_process";
import { EventEmitter } from "node:events";
import type { RmOptions } from "node:fs";
import Module from "node:module";
import * as os from "node:os";
import * as path from "node:path";
import { PassThrough } from "node:stream";
import { describe, it } from "node:test";
import type * as vscode from "vscode";

import { pngClipboardAvailable, pngClipboardCommand, pngClipboardLaunch } from "../export-options.js";
import { listPreviewInputsFromText, previewSourceIdentity } from "../preview-source.js";
import { SOURCE_THEME, type ThemeDiscovery } from "../theme-selection.js";
import { v2ThemeDiscovery } from "./theme-fixtures.js";

type CommandHandler = (target?: unknown) => Promise<void> | void;
const localPngClipboard = pngClipboardAvailable(process.platform, undefined);

interface FakeDisposable {
  dispose(): void;
}

class FakeExportHost {
  readonly commands = new Map<string, CommandHandler>();
  readonly subscriptions: FakeDisposable[] = [];
  readonly renderCalls: Array<{
    source: string;
    format?: string;
    outputPath?: string;
    signalLabel?: string;
    theme?: string;
    themeAppearance?: string;
    background?: string;
    inputKind?: string;
    svgOutlines?: boolean;
    svgProfile?: string;
    compatibility?: string;
    layout?: string;
    preferShoal?: string;
  }> = [];
  readonly writtenFiles: Array<{ path: string; data: string; encoding?: string }> = [];
  readonly saveDialogs: vscode.SaveDialogOptions[] = [];
  readonly warnings: string[] = [];
  readonly infos: string[] = [];
  readonly errors: string[] = [];
  readonly clipboardWrites: string[] = [];
  readonly clipboardSpawns: Array<{
    command: string;
    args: readonly string[];
    imagePath?: string;
    shell: boolean | string;
    stdio: SpawnOptions["stdio"];
    windowsHide?: boolean;
  }> = [];
  readonly clipboardFileReads: string[] = [];
  readonly clipboardPngChunks: Buffer[] = [];
  readonly clipboardTempDir = path.join(os.tmpdir(), "Merman's clipboard temp");
  readonly tempDirPrefixes: string[] = [];
  readonly removedTempDirs: Array<{ path: string; options: RmOptions }> = [];
  readonly executedCommands: Array<{ command: string; args: unknown[] }> = [];
  readonly progressTitles: string[] = [];
  readonly settings = new Map<string, unknown>();
  themeDiscovery: ThemeDiscovery = { choices: [SOURCE_THEME] };
  activeColorThemeKind = 1;
  clipboardExitCode = 0;
  saveDialogDelay: Promise<void> | undefined;
  quickPickLabel: string | undefined;
  renderStdout = '<svg viewBox="0 0 10 10"><a href="#node">ok</a></svg>';
  remoteName: string | undefined;
  saveDialogResult: vscode.Uri | undefined = uri(
    "file:///workspace/out.svg",
    "C:\\workspace\\out.svg",
  );

  readonly mermaidDocument = textDocument(
    "file:///workspace/diagram.mmd",
    "C:\\workspace\\diagram.mmd",
    "flowchart TD\nA --> B\n",
  );
  readonly markdownReads = { lineAt: 0 };
  readonly markdownDocument = textDocument(
    "file:///workspace/notes.md",
    "C:\\workspace\\notes.md",
    [
      "# Notes",
      "```mermaid",
      "flowchart TD",
      "A --> B",
      "```",
      "text",
      "```mermaid",
      "sequenceDiagram",
      "A->>B: hi",
      "```",
    ].join("\n"),
    "markdown",
    this.markdownReads,
  );
  readonly plainDocument = textDocument(
    "file:///workspace/plain.txt",
    "C:\\workspace\\plain.txt",
    "plain text",
    "plaintext",
  );

  private readonly documents = new Map<string, vscode.TextDocument>();
  private activeEditor: vscode.TextEditor | undefined = textEditor(this.mermaidDocument);

  constructor() {
    for (const document of [
      this.mermaidDocument,
      this.markdownDocument,
      this.plainDocument,
    ]) {
      this.documents.set(document.uri.toString(), document);
    }
  }

  readonly vscode = (() => {
    const host = this;
    return {
      ProgressLocation: {
        Notification: 15,
      },
      Uri: {
        file: (fsPath: string) => uri(`file://${fsPath}`, fsPath),
        parse: (value: string) => uri(value),
      },
      commands: {
        registerCommand: (command: string, handler: CommandHandler) => {
          host.commands.set(command, handler);
          return host.disposable(() => {
            host.commands.delete(command);
          });
        },
        executeCommand: async (command: string, ...args: unknown[]) => {
          host.executedCommands.push({ command, args });
        },
      },
      window: {
        get activeColorTheme() { return { kind: host.activeColorThemeKind }; },
        get activeTextEditor() {
          return host.activeEditor;
        },
        createOutputChannel: () => ({
          error: (message: string) => {
            host.errors.push(message);
          },
          dispose: () => {},
        }),
        showSaveDialog: async (options: vscode.SaveDialogOptions) => {
          host.saveDialogs.push(options);
          await host.saveDialogDelay;
          return host.saveDialogResult;
        },
        showQuickPick: async (items: readonly { label: string }[]) =>
          items.find((item) => item.label === host.quickPickLabel),
        showWarningMessage: async (message: string) => {
          host.warnings.push(message);
          return undefined;
        },
        showInformationMessage: async (message: string) => {
          host.infos.push(message);
          return undefined;
        },
        showErrorMessage: async (message: string) => {
          host.errors.push(message);
          return undefined;
        },
        withProgress: async (
          options: { title?: string },
          task: () => Promise<void>,
        ) => {
          if (options.title) {
            host.progressTitles.push(options.title);
          }
          await task();
        },
      },
      workspace: {
        getConfiguration: () => ({ get: (key: string, fallback: unknown) => host.settings.get(key) ?? fallback }),
        fs: {
          writeFile: async (fileUri: vscode.Uri, data: Uint8Array) => {
            host.writtenFiles.push({
              path: fileUri.fsPath,
              data: Buffer.from(data).toString("utf8"),
            });
          },
        },
        openTextDocument: async (resource: vscode.Uri) => {
          const document = host.documents.get(resource.toString());
          assert.ok(document, `Unexpected document ${resource.toString()}`);
          return document;
        },
      },
      env: {
        get remoteName() {
          return host.remoteName;
        },
        clipboard: {
          writeText: async (value: string) => {
            host.clipboardWrites.push(value);
          },
        },
      },
    };
  })();

  setActiveDocument(document: vscode.TextDocument | undefined): void {
    this.activeEditor = document ? textEditor(document) : undefined;
  }

  replaceMarkdownDocumentText(text: string): void {
    const replacement = textDocument(
      this.markdownDocument.uri.toString(),
      this.markdownDocument.fileName,
      text,
      "markdown",
    );
    this.documents.set(replacement.uri.toString(), replacement);
  }

  private disposable(onDispose: () => void = () => {}): FakeDisposable {
    return {
      dispose: onDispose,
    };
  }
}

describe("export commands", () => {
  it("rasterizes sanitized SVG using the SVG input contract", async () => {
    const host = new FakeExportHost();
    const { registerExport } = loadExportModule(host);
    registerExport({ subscriptions: host.subscriptions } as unknown as vscode.ExtensionContext);
    await host.commands.get("merman.exportPng")?.();
    assert.equal(host.renderCalls.length, 2);
    assert.equal(host.renderCalls[0]?.format, "svg");
    assert.equal(host.renderCalls[1]?.format, "png");
    assert.equal(host.renderCalls[1]?.source, host.renderStdout);
    assert.equal(host.renderCalls[1]?.inputKind, "svg");
  });

  it("uses configured document selection and freezes Follow before a save dialog", async () => {
    const host = new FakeExportHost();
    host.themeDiscovery = v2ThemeDiscovery();
    host.settings.set("preview.diagramTheme", "studio");
    host.settings.set("preview.background", "dark");
    let releaseDialog: () => void = () => {};
    host.saveDialogDelay = new Promise<void>((resolve) => { releaseDialog = resolve; });
    const { registerExport } = loadExportModule(host);
    registerExport({ subscriptions: host.subscriptions } as unknown as vscode.ExtensionContext);
    const pending = host.commands.get("merman.exportSvg")?.();
    for (let attempt = 0; attempt < 20 && host.saveDialogs.length === 0; attempt += 1) {
      await new Promise((resolve) => setTimeout(resolve, 0));
    }
    assert.equal(host.saveDialogs.length, 1);
    host.activeColorThemeKind = 2;
    host.settings.set("preview.diagramTheme", "source");
    releaseDialog();
    await pending;
    assert.equal(host.renderCalls[0]?.theme, "studio");
    assert.equal(host.renderCalls[0]?.themeAppearance, "light");
    assert.equal(host.renderCalls[0]?.background, "#111827");
    await host.commands.get("merman.copySvg")?.();
    assert.equal(host.renderCalls.at(-1)?.theme, undefined);
  });

  it("registers command-level export and copy workflows", () => {
    const host = new FakeExportHost();
    const { registerExport } = loadExportModule(host);

    registerExport({
      subscriptions: host.subscriptions,
    } as unknown as vscode.ExtensionContext);

    assert.equal(host.commands.has("merman.export"), true);
    assert.equal(host.commands.has("merman.exportSvg"), true);
    assert.equal(host.commands.has("merman.exportOutlinedSvg"), true);
    assert.equal(host.commands.has("merman.exportPng"), true);
    assert.equal(host.commands.has("merman.exportPdf"), true);
    assert.equal(host.commands.has("merman.copySvg"), true);
    assert.equal(host.commands.has("merman.copyPng"), true);
  });

  it("exports PDF via sanitized SVG input and outlined SVG with --svg-outlines", async () => {
    const host = new FakeExportHost();
    const { registerExport } = loadExportModule(host);
    registerExport({ subscriptions: host.subscriptions } as unknown as vscode.ExtensionContext);

    host.saveDialogResult = uri("file:///workspace/out.pdf", "C:\\workspace\\out.pdf");
    await host.commands.get("merman.exportPdf")?.();
    assert.equal(host.renderCalls.length, 2);
    assert.equal(host.renderCalls[0]?.format, "svg");
    assert.equal(host.renderCalls[1]?.format, "pdf");
    assert.equal(host.renderCalls[1]?.inputKind, "svg");

    host.renderCalls.length = 0;
    host.saveDialogResult = uri("file:///workspace/out-outlined.svg", "C:\\workspace\\out-outlined.svg");
    await host.commands.get("merman.exportOutlinedSvg")?.();
    assert.equal(host.renderCalls.length, 1);
    assert.equal(host.renderCalls[0]?.format, "svg");
    assert.equal(host.renderCalls[0]?.svgOutlines, true);
  });

  it("exports active Mermaid SVG through the save dialog", async () => {
    const host = new FakeExportHost();
    const { registerExport } = loadExportModule(host);

    registerExport({
      subscriptions: host.subscriptions,
    } as unknown as vscode.ExtensionContext);

    await host.commands.get("merman.exportSvg")?.();

    assert.deepEqual(host.renderCalls.map(({ source, format, outputPath, signalLabel }) => ({
      source,
      format,
      outputPath,
      signalLabel,
    })), [
      {
        source: "flowchart TD\nA --> B\n",
        format: "svg",
        outputPath: undefined,
        signalLabel: "export-svg",
      },
    ]);
    assert.deepEqual(host.writtenFiles, [
      {
        path: "C:\\workspace\\out.svg",
        data: host.renderStdout,
      },
    ]);
    assert.equal(host.saveDialogs[0]?.saveLabel, "Export SVG");
    assert.deepEqual(host.saveDialogs[0]?.filters, { "SVG image": ["svg"] });
    assert.deepEqual(host.infos, ["Exported out.svg."]);
  });

  it("exports the requested Markdown fence without using the active editor", async () => {
    const host = new FakeExportHost();
    host.setActiveDocument(host.plainDocument);
    host.saveDialogResult = uri("file:///workspace/out.png", "C:\\workspace\\out.png");
    const { registerExport } = loadExportModule(host);

    registerExport({
      subscriptions: host.subscriptions,
    } as unknown as vscode.ExtensionContext);

    await host.commands.get("merman.exportPng")?.({
      uri: host.markdownDocument.uri,
      sourceId: "fence-2",
    });

    assert.deepEqual(host.renderCalls.map(({ source, format, outputPath, signalLabel }) => ({
      source,
      format,
      outputPath,
      signalLabel,
    })), [
      {
        source: "sequenceDiagram\nA->>B: hi",
        format: "svg",
        outputPath: undefined,
        signalLabel: "export-png",
      },
      {
        source: host.renderStdout,
        format: "png",
        outputPath: "C:\\workspace\\out.png",
        signalLabel: "export-png",
      },
    ]);
    assert.deepEqual(host.writtenFiles, []);
    assert.equal(host.saveDialogs[0]?.saveLabel, "Export PNG");
    assert.deepEqual(host.saveDialogs[0]?.filters, { "PNG image": ["png"] });
    assert.equal(host.markdownReads.lineAt, host.markdownDocument.lineCount);

    await host.commands.get("merman.copySvg")?.({
      uri: host.markdownDocument.uri,
      sourceId: "fence-1",
    });

    assert.equal(host.renderCalls.at(-1)?.source, "flowchart TD\nA --> B");
    assert.deepEqual(host.clipboardWrites, [host.renderStdout]);
    assert.equal(host.markdownReads.lineAt, host.markdownDocument.lineCount);
  });

  it("rejects unsafe SVG before rasterizing PNG exports", async () => {
    const host = new FakeExportHost();
    host.saveDialogResult = uri("file:///workspace/out.png", "C:\\workspace\\out.png");
    host.renderStdout = '<svg xmlns="http://www.w3.org/2000/svg"><image href="images/secret.png"/></svg>';
    const { registerExport } = loadExportModule(host);

    registerExport({
      subscriptions: host.subscriptions,
    } as unknown as vscode.ExtensionContext);

    await host.commands.get("merman.exportPng")?.();

    assert.deepEqual(host.renderCalls.map(({ format, outputPath }) => ({
      format,
      outputPath,
    })), [
      {
        format: "svg",
        outputPath: undefined,
      },
    ]);
    assert.deepEqual(host.writtenFiles, []);
    assert.match(host.errors.at(-1) ?? "", /Merman export failed:/);
  });

  it("exports command target identities without retargeting after Markdown ordinal drift", async () => {
    const host = new FakeExportHost();
    host.setActiveDocument(host.plainDocument);
    host.saveDialogResult = uri("file:///workspace/out.svg", "C:\\workspace\\out.svg");
    const selected = listPreviewInputsFromText({
      text: host.markdownDocument.getText(),
      languageId: host.markdownDocument.languageId,
      fileName: host.markdownDocument.fileName,
    })[1];
    assert.ok(selected);
    host.replaceMarkdownDocumentText(
      [
        "```mermaid",
        "stateDiagram-v2",
        "[*] --> Inserted",
        "```",
        "",
        host.markdownDocument.getText(),
      ].join("\n"),
    );
    const { registerExport } = loadExportModule(host);

    registerExport({
      subscriptions: host.subscriptions,
    } as unknown as vscode.ExtensionContext);

    await host.commands.get("merman.exportSvg")?.({
      uri: host.markdownDocument.uri,
      sourceId: selected.sourceId,
      sourceIdentity: previewSourceIdentity(selected),
    });

    assert.deepEqual(host.renderCalls.map(({ source, format, signalLabel }) => ({
      source,
      format,
      signalLabel,
    })), [
      {
        source: "sequenceDiagram\nA->>B: hi",
        format: "svg",
        signalLabel: "export-svg",
      },
    ]);
  });

  it("honors the generic export picker open-after-export preset", async () => {
    const host = new FakeExportHost();
    host.quickPickLabel = "SVG and Open";
    const { registerExport } = loadExportModule(host);

    registerExport({
      subscriptions: host.subscriptions,
    } as unknown as vscode.ExtensionContext);

    await host.commands.get("merman.export")?.();

    assert.deepEqual(host.executedCommands, [
      {
        command: "vscode.open",
        args: [host.saveDialogResult],
      },
    ]);
    assert.deepEqual(host.writtenFiles.map((file) => file.path), ["C:\\workspace\\out.svg"]);
  });

  it("copies rendered SVG to the VS Code clipboard", async () => {
    const host = new FakeExportHost();
    const { registerExport } = loadExportModule(host);

    registerExport({
      subscriptions: host.subscriptions,
    } as unknown as vscode.ExtensionContext);

    await host.commands.get("merman.copySvg")?.();

    assert.deepEqual(host.clipboardWrites, [host.renderStdout]);
    assert.equal(host.saveDialogs.length, 0);
    assert.deepEqual(host.infos, ["Copied Mermaid SVG to clipboard."]);
  });

  it("copies PNG from a fixed file in a fresh temporary directory", { skip: !localPngClipboard }, async () => {
    const host = new FakeExportHost();
    const { registerExport } = loadExportModule(host);
    registerExport({ subscriptions: host.subscriptions } as unknown as vscode.ExtensionContext);

    await host.commands.get("merman.copyPng")?.();

    const clipboardPath = path.join(host.clipboardTempDir, "clipboard.png");
    const { args, env } = pngClipboardLaunch(process.platform, clipboardPath);
    const usesStdin = process.platform === "linux";
    assert.deepEqual(host.tempDirPrefixes, [path.join(os.tmpdir(), "merman-vscode-")]);
    assert.deepEqual(host.renderCalls.map(({ outputPath }) => outputPath), [undefined, clipboardPath]);
    assert.deepEqual(host.clipboardSpawns, [{
      command: pngClipboardCommand(process.platform),
      args,
      imagePath: env?.MERMAN_PNG_CLIPBOARD_PATH,
      shell: false,
      stdio: usesStdin ? ["pipe", "ignore", "ignore"] : "ignore",
      windowsHide: true,
    }]);
    assert.deepEqual(host.clipboardFileReads, usesStdin ? [clipboardPath] : []);
    assert.deepEqual(host.clipboardPngChunks, usesStdin ? [Buffer.from("png")] : []);
    assert.deepEqual(host.removedTempDirs, [
      { path: host.clipboardTempDir, options: { recursive: true, force: true } },
    ]);
    assert.deepEqual(host.saveDialogs, []);
    assert.deepEqual(host.infos, ["Copied Mermaid PNG to clipboard."]);
  });

  it("cleans up a failed PNG copy when the fallback save is cancelled", { skip: !localPngClipboard }, async () => {
    const host = new FakeExportHost();
    host.clipboardExitCode = 1;
    host.saveDialogResult = undefined;
    const { registerExport } = loadExportModule(host);
    registerExport({ subscriptions: host.subscriptions } as unknown as vscode.ExtensionContext);

    await host.commands.get("merman.copyPng")?.();

    assert.match(host.warnings[0] ?? "", /Merman PNG clipboard copy failed: .* exited with status 1/);
    assert.deepEqual(host.saveDialogs.map(({ saveLabel }) => saveLabel), ["Export PNG"]);
    assert.equal(host.saveDialogs[0]?.defaultUri?.fsPath, "C:\\workspace\\diagram.png");
    assert.deepEqual(host.renderCalls.map(({ signalLabel }) => signalLabel), ["copy-png", "copy-png"]);
    assert.deepEqual(host.writtenFiles, []);
    assert.deepEqual(host.infos, []);
    assert.deepEqual(host.removedTempDirs, [
      { path: host.clipboardTempDir, options: { recursive: true, force: true } },
    ]);
  });

  it("falls back to PNG export instead of remote extension-host clipboard commands", async () => {
    const host = new FakeExportHost();
    host.remoteName = "ssh-remote";
    host.saveDialogResult = uri("file:///workspace/out.png", "C:\\workspace\\out.png");
    const { registerExport } = loadExportModule(host);

    registerExport({
      subscriptions: host.subscriptions,
    } as unknown as vscode.ExtensionContext);

    await host.commands.get("merman.copyPng")?.();

    assert.deepEqual(host.infos, [
      "PNG clipboard copy is not available from remote extension hosts. Choose a file to save the PNG instead.",
      "Exported out.png.",
    ]);
    assert.deepEqual(host.renderCalls.map(({ format, signalLabel }) => ({
      format,
      signalLabel,
    })), [
      {
        format: "svg",
        signalLabel: "export-png",
      },
      {
        format: "png",
        signalLabel: "export-png",
      },
    ]);
    assert.equal(host.saveDialogs[0]?.saveLabel, "Export PNG");
  });

  it("warns instead of rendering when no Mermaid source is focused", async () => {
    const host = new FakeExportHost();
    host.setActiveDocument(host.plainDocument);
    const { registerExport } = loadExportModule(host);

    registerExport({
      subscriptions: host.subscriptions,
    } as unknown as vscode.ExtensionContext);

    await host.commands.get("merman.exportSvg")?.();

    assert.deepEqual(host.warnings, [
      "Focus a Mermaid file or a Markdown Mermaid fence before exporting.",
    ]);
    assert.deepEqual(host.renderCalls, []);
    assert.deepEqual(host.writtenFiles, []);
  });
});

function loadExportModule(host: FakeExportHost): typeof import("../export.js") {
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
      return host.vscode;
    }
    if (request === "./theme-runtime.js") {
      return { discoverThemes: async () => host.themeDiscovery };
    }
    if (request === "node:child_process") {
      return {
        spawn: (command: string, args: readonly string[], options: SpawnOptions) => {
          host.clipboardSpawns.push({
            command,
            args,
            imagePath: options.env?.MERMAN_PNG_CLIPBOARD_PATH,
            shell: options.shell ?? false,
            stdio: options.stdio,
            windowsHide: options.windowsHide,
          });
          const child = new EventEmitter();
          const stdin =
            options.stdio === "pipe" || (Array.isArray(options.stdio) && options.stdio[0] === "pipe")
              ? new PassThrough()
              : null;
          stdin?.on("data", (chunk: Buffer) => host.clipboardPngChunks.push(chunk));
          queueMicrotask(() => child.emit("close", host.clipboardExitCode, null));
          return Object.assign(child, { stdin });
        },
      };
    }
    if (request === "node:fs/promises") {
      return {
        writeFile: async (filePath: string, data: Buffer | string, encoding?: string) => {
          host.writtenFiles.push({
            path: filePath,
            data: Buffer.isBuffer(data) ? data.toString("utf8") : data,
            encoding,
          });
        },
        mkdtemp: async (prefix: string) => {
          host.tempDirPrefixes.push(prefix);
          return host.clipboardTempDir;
        },
        readFile: async (filePath: string) => {
          host.clipboardFileReads.push(filePath);
          return Buffer.from("png");
        },
        rm: async (directory: string, options: RmOptions) => {
          host.removedTempDirs.push({ path: directory, options });
        },
      };
    }
    if (request === "./renderer.js") {
      return {
        renderMermanSource: async (renderRequest: {
          source: string;
          format?: string;
          outputPath?: string;
          signalLabel?: string;
          theme?: string;
          themeAppearance?: string;
          background?: string;
          inputKind?: string;
          svgOutlines?: boolean;
          svgProfile?: string;
          compatibility?: string;
          layout?: string;
          preferShoal?: string;
        }) => {
          host.renderCalls.push({
            source: renderRequest.source,
            format: renderRequest.format,
            outputPath: renderRequest.outputPath,
            signalLabel: renderRequest.signalLabel,
            ...(renderRequest.theme ? { theme: renderRequest.theme } : {}),
            ...(renderRequest.themeAppearance ? { themeAppearance: renderRequest.themeAppearance } : {}),
            ...(renderRequest.background ? { background: renderRequest.background } : {}),
            ...(renderRequest.inputKind ? { inputKind: renderRequest.inputKind } : {}),
            ...(renderRequest.svgOutlines ? { svgOutlines: renderRequest.svgOutlines } : {}),
            ...(renderRequest.svgProfile ? { svgProfile: renderRequest.svgProfile } : {}),
            ...(renderRequest.compatibility ? { compatibility: renderRequest.compatibility } : {}),
            ...(renderRequest.layout ? { layout: renderRequest.layout } : {}),
            ...(renderRequest.preferShoal ? { preferShoal: renderRequest.preferShoal } : {}),
          });
          return {
            stdout: Buffer.from(host.renderStdout),
            stderr: "",
            invocation: {
              command: "merman-cli",
              args: [],
              source: "test",
            },
          };
        },
      };
    }
    return originalLoad.call(this, request, parent, isMain);
  };
  try {
    delete require.cache[require.resolve("../clipboard-command.js")];
    delete require.cache[require.resolve("../export.js")];
    delete require.cache[require.resolve("../export-workflow.js")];
    delete require.cache[require.resolve("../renderer.js")];
    delete require.cache[require.resolve("../render-settings.js")];
    delete require.cache[require.resolve("../config.js")];
    return require("../export.js") as typeof import("../export.js");
  } finally {
    moduleWithLoad._load = originalLoad;
  }
}

function textEditor(document: vscode.TextDocument): vscode.TextEditor {
  return {
    document,
    selection: {
      active: {
        line: 0,
        character: 0,
      },
    },
  } as unknown as vscode.TextEditor;
}

function textDocument(
  uriValue: string,
  fsPath: string,
  text: string,
  languageId = "mermaid",
  reads?: { lineAt: number },
): vscode.TextDocument {
  const lines = text.split(/\r?\n/);
  return {
    uri: uri(uriValue, fsPath),
    fileName: fsPath,
    languageId,
    version: 1,
    lineCount: lines.length,
    getText: () => text,
    lineAt: (lineIndex: number) => {
      if (reads) {
        reads.lineAt += 1;
      }
      return { text: lines[lineIndex] ?? "" };
    },
  } as unknown as vscode.TextDocument;
}

function uri(value: string, fsPath = value): vscode.Uri {
  return {
    scheme: value.split(":", 1)[0],
    fsPath,
    path: uriPath(value, fsPath),
    toString: () => value,
  } as unknown as vscode.Uri;
}

function uriPath(value: string, fsPath: string): string {
  try {
    return new URL(value).pathname;
  } catch {
    return fsPath.replaceAll("\\", "/");
  }
}
