import * as path from "node:path";
import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as vscode from "vscode";

import {
  EXPORT_PRESETS,
  exportPresetForFormat,
  pngClipboardAvailable,
  pngClipboardCommand,
  pngClipboardLaunch,
  type ExportPreset,
} from "./export-options.js";
import { exportRenderedDiagram, renderSafeRaster, renderSafeSvg } from "./export-workflow.js";
import { runClipboardCommand } from "./clipboard-command.js";
import { configuredRenderSettings } from "./render-settings.js";
import {
  getPreviewSourceSnapshot,
  selectPreviewInput,
  type PreviewInput,
} from "./preview-source.js";
import {
  mermaidSourceCommandIdentity,
  mermaidSourceCommandSourceId,
  mermaidSourceCommandUri,
  type MermaidSourceCommandArgument,
} from "./source-actions.js";

const EXPORT_SVG_COMMAND = "merman.exportSvg";
const EXPORT_OUTLINED_SVG_COMMAND = "merman.exportOutlinedSvg";
const EXPORT_PNG_COMMAND = "merman.exportPng";
const EXPORT_PDF_COMMAND = "merman.exportPdf";
const EXPORT_COMMAND = "merman.export";
const COPY_SVG_COMMAND = "merman.copySvg";
const COPY_PNG_COMMAND = "merman.copyPng";

export function registerExport(context: vscode.ExtensionContext): void {
  const outputChannel = vscode.window.createOutputChannel("Merman Export", { log: true });
  context.subscriptions.push(outputChannel);
  context.subscriptions.push(
    vscode.commands.registerCommand(
      EXPORT_SVG_COMMAND,
      async (target?: MermaidSourceCommandArgument) => {
        await exportDiagram(context, outputChannel, exportPresetForFormat("svg"), target);
      },
    ),
    vscode.commands.registerCommand(
      EXPORT_OUTLINED_SVG_COMMAND,
      async (target?: MermaidSourceCommandArgument) => {
        await exportDiagram(
          context,
          outputChannel,
          exportPresetForFormat("svg", { svgOutlines: true }),
          target,
        );
      },
    ),
    vscode.commands.registerCommand(
      EXPORT_PNG_COMMAND,
      async (target?: MermaidSourceCommandArgument) => {
        await exportDiagram(context, outputChannel, exportPresetForFormat("png"), target);
      },
    ),
    vscode.commands.registerCommand(
      EXPORT_PDF_COMMAND,
      async (target?: MermaidSourceCommandArgument) => {
        await exportDiagram(context, outputChannel, exportPresetForFormat("pdf"), target);
      },
    ),
    vscode.commands.registerCommand(EXPORT_COMMAND, async (target?: MermaidSourceCommandArgument) => {
      const preset = await pickExportPreset();
      if (!preset) {
        return;
      }
      await exportDiagram(context, outputChannel, preset, target);
    }),
    vscode.commands.registerCommand(
      COPY_SVG_COMMAND,
      async (target?: MermaidSourceCommandArgument) => {
        await copySvg(context, outputChannel, target);
      },
    ),
    vscode.commands.registerCommand(
      COPY_PNG_COMMAND,
      async (target?: MermaidSourceCommandArgument) => {
        await copyPng(context, outputChannel, target);
      },
    ),
  );
}

async function exportDiagram(
  context: vscode.ExtensionContext,
  outputChannel: vscode.LogOutputChannel,
  preset: ExportPreset,
  target?: MermaidSourceCommandArgument,
): Promise<void> {
  const source = await resolveExportSource(target);
  if (!source) {
    void vscode.window.showWarningMessage(
      "Focus a Mermaid file or a Markdown Mermaid fence before exporting.",
    );
    return;
  }

  let settings;
  try {
    settings = await configuredRenderSettings(context, source.document.uri);
  } catch (error) {
    void vscode.window.showErrorMessage(`Merman export settings failed: ${error instanceof Error ? error.message : String(error)}`);
    return;
  }
  await exportRenderedDiagram({
    ...settings,
    context,
    outputChannel,
    sourceUri: source.document.uri,
    exportBaseName: source.input.exportBaseName,
    source: source.input.source,
    format: preset.format,
    svgOutlines: preset.svgOutlines,
    openAfterExport: preset.openAfterExport,
    signalLabel: preset.svgOutlines ? "export-outlined-svg" : `export-${preset.format}`,
    progressTitle: preset.svgOutlines
      ? "Exporting Mermaid Outlined SVG"
      : `Exporting Mermaid ${preset.format.toUpperCase()}`,
    failureMessagePrefix: "Merman export failed",
  });
}

async function copySvg(
  context: vscode.ExtensionContext,
  outputChannel: vscode.LogOutputChannel,
  target?: MermaidSourceCommandArgument,
): Promise<void> {
  const source = await resolveExportSource(target);
  if (!source) {
    void vscode.window.showWarningMessage(
      "Focus a Mermaid file or a Markdown Mermaid fence before copying SVG.",
    );
    return;
  }

  try {
    const settings = await configuredRenderSettings(context, source.document.uri);
    const svg = await renderSafeSvg(context, outputChannel, source.input.source, "copy-svg", settings);
    await vscode.env.clipboard.writeText(svg);
    void vscode.window.showInformationMessage("Copied Mermaid SVG to clipboard.");
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    outputChannel.error(message);
    void vscode.window.showErrorMessage(`Merman SVG copy failed: ${message}`);
  }
}

async function copyPng(
  context: vscode.ExtensionContext,
  outputChannel: vscode.LogOutputChannel,
  target?: MermaidSourceCommandArgument,
): Promise<void> {
  const source = await resolveExportSource(target);
  if (!source) {
    void vscode.window.showWarningMessage(
      "Focus a Mermaid file or a Markdown Mermaid fence before copying PNG.",
    );
    return;
  }

  const platform = process.platform;
  if (!pngClipboardAvailable(platform, vscode.env.remoteName)) {
    const message = vscode.env.remoteName
      ? "PNG clipboard copy is not available from remote extension hosts. Choose a file to save the PNG instead."
      : "PNG clipboard copy is not available on this platform. Choose a file to save the PNG instead.";
    void vscode.window.showInformationMessage(
      message,
    );
    await exportDiagram(context, outputChannel, exportPresetForFormat("png"), target);
    return;
  }

  const command = pngClipboardCommand(platform);
  if (!command) {
    throw new Error("PNG clipboard command availability changed unexpectedly");
  }

  const tempDir = await fs.mkdtemp(path.join(os.tmpdir(), "merman-vscode-"));
  const tempPath = path.join(tempDir, "clipboard.png");
  try {
    const settings = await configuredRenderSettings(context, source.document.uri);
    await renderSafeRaster({
      ...settings,
      context,
      outputChannel,
      source: source.input.source,
      format: "png",
      outputPath: tempPath,
      signalLabel: "copy-png",
    });
    const stdin = platform === "linux" ? await fs.readFile(tempPath) : undefined;
    const { args, env } = pngClipboardLaunch(platform, tempPath);
    await runClipboardCommand(command, args, stdin, { env });
    void vscode.window.showInformationMessage("Copied Mermaid PNG to clipboard.");
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    outputChannel.error(message);
    void vscode.window.showWarningMessage(
      `Merman PNG clipboard copy failed: ${message}. Choose a file to save the PNG instead.`,
    );
    await exportDiagram(context, outputChannel, exportPresetForFormat("png"), target);
  } finally {
    await fs.rm(tempDir, { recursive: true, force: true });
  }
}

async function resolveExportSource(
  target?: MermaidSourceCommandArgument,
): Promise<{ document: vscode.TextDocument; input: PreviewInput } | undefined> {
  const activeEditor = vscode.window.activeTextEditor;
  const resource = mermaidSourceCommandUri(target);
  const document =
    resource && activeEditor?.document.uri.toString() !== resource.toString()
      ? await vscode.workspace.openTextDocument(resource)
      : activeEditor?.document;
  if (!document) {
    return undefined;
  }
  const input = selectPreviewInput(getPreviewSourceSnapshot(document).inputs, {
    activeLine: activeEditor?.document === document ? activeEditor.selection.active.line : undefined,
    sourceId: mermaidSourceCommandSourceId(target),
    sourceIdentity: mermaidSourceCommandIdentity(target),
  });
  return input ? { document, input } : undefined;
}

export async function pickExportPreset(): Promise<ExportPreset | undefined> {
  const picked = await vscode.window.showQuickPick(
    EXPORT_PRESETS.map((preset) => ({
      label: preset.label,
      description: preset.description,
      preset,
    })),
    {
      placeHolder: "Choose a Mermaid export format",
    },
  );

  return picked?.preset;
}
