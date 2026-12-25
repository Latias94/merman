import * as path from "node:path";

import type { RenderFormat } from "./renderer.js";

export type ExportFormat = Extract<RenderFormat, "svg" | "png" | "pdf">;

export interface ExportPreset {
  label: string;
  description: string;
  format: ExportFormat;
  openAfterExport: boolean;
  svgOutlines?: boolean;
}

export const EXPORT_PRESETS: readonly ExportPreset[] = [
  {
    label: "SVG",
    description: "Vector image",
    format: "svg",
    openAfterExport: false,
  },
  {
    label: "Outlined SVG",
    description: "Font-independent vector image (--svg-outlines)",
    format: "svg",
    openAfterExport: false,
    svgOutlines: true,
  },
  {
    label: "PNG",
    description: "Bitmap image",
    format: "png",
    openAfterExport: false,
  },
  {
    label: "PDF",
    description: "Vector document",
    format: "pdf",
    openAfterExport: false,
  },
  {
    label: "SVG and Open",
    description: "Export, then open the file",
    format: "svg",
    openAfterExport: true,
  },
  {
    label: "Outlined SVG and Open",
    description: "Export outlined SVG, then open the file",
    format: "svg",
    openAfterExport: true,
    svgOutlines: true,
  },
  {
    label: "PNG and Open",
    description: "Export, then open the file",
    format: "png",
    openAfterExport: true,
  },
  {
    label: "PDF and Open",
    description: "Export, then open the file",
    format: "pdf",
    openAfterExport: true,
  },
];

export function defaultExportPath(
  sourceFilePath: string,
  exportBaseName: string,
  format: ExportFormat,
): string {
  return path.join(path.dirname(sourceFilePath), `${exportBaseName}.${format}`);
}

export function exportFilters(format: ExportFormat): Record<string, string[]> {
  switch (format) {
    case "png":
      return { "PNG image": ["png"] };
    case "pdf":
      return { "PDF document": ["pdf"] };
    case "svg":
    default:
      return { "SVG image": ["svg"] };
  }
}

export function exportPresetForFormat(
  format: ExportFormat,
  options: { svgOutlines?: boolean } = {},
): ExportPreset {
  const wantOutlines = format === "svg" && options.svgOutlines === true;
  return EXPORT_PRESETS.find(
    (preset) =>
      preset.format === format &&
      !preset.openAfterExport &&
      Boolean(preset.svgOutlines) === wantOutlines,
  ) ?? {
    label: wantOutlines ? "Outlined SVG" : format.toUpperCase(),
    description: "Export diagram",
    format,
    openAfterExport: false,
    ...(wantOutlines ? { svgOutlines: true } : {}),
  };
}

export function displayExportBasename(uri: vscodeUriLike): string {
  if (uri.path) {
    return path.posix.basename(uri.path);
  }
  return path.basename(path.win32.basename(uri.fsPath));
}

export function pngClipboardCommand(platform: NodeJS.Platform): string | undefined {
  switch (platform) {
    case "darwin":
      return "osascript";
    case "win32":
      return "powershell.exe";
    case "linux":
      return "wl-copy";
    default:
      return undefined;
  }
}

export const PNG_CLIPBOARD_AVAILABLE_CONTEXT = "merman.pngClipboardAvailable";

export function pngClipboardAvailable(
  platform: NodeJS.Platform,
  remoteName: string | undefined,
): boolean {
  return remoteName === undefined && pngClipboardCommand(platform) !== undefined;
}

const MACOS_PNG_CLIPBOARD_SCRIPT = [
  "on run argv",
  "  set imagePath to item 1 of argv",
  "  set the clipboard to (read (POSIX file imagePath) as «class PNGf»)",
  "end run",
].join("\n");

const WINDOWS_PNG_CLIPBOARD_SCRIPT = [
  "$ErrorActionPreference = 'Stop';",
  "Add-Type -AssemblyName System.Windows.Forms;",
  "Add-Type -AssemblyName System.Drawing;",
  "$img = [Drawing.Image]::FromFile($env:MERMAN_PNG_CLIPBOARD_PATH);",
  "try { [Windows.Forms.Clipboard]::SetImage($img) } finally { $img.Dispose() }",
].join(" ");

interface PngClipboardLaunch {
  args: string[];
  env?: NodeJS.ProcessEnv;
}

export function pngClipboardLaunch(platform: NodeJS.Platform, imagePath: string): PngClipboardLaunch {
  switch (platform) {
    case "darwin":
      return { args: ["-e", MACOS_PNG_CLIPBOARD_SCRIPT, "--", imagePath] };
    case "win32":
      return {
        args: ["-NoProfile", "-NonInteractive", "-STA", "-Command", WINDOWS_PNG_CLIPBOARD_SCRIPT],
        env: { ...process.env, MERMAN_PNG_CLIPBOARD_PATH: imagePath },
      };
    case "linux":
      return { args: ["--type", "image/png"] };
    default:
      return { args: [] };
  }
}

interface vscodeUriLike {
  readonly fsPath: string;
  readonly path?: string;
}
