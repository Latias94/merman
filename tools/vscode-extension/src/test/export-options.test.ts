import * as assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import * as path from "node:path";
import { describe, it } from "node:test";

import {
  EXPORT_PRESETS,
  defaultExportPath,
  displayExportBasename,
  exportFilters,
  exportPresetForFormat,
  pngClipboardAvailable,
  pngClipboardCommand,
  pngClipboardLaunch,
} from "../export-options.js";

describe("export options", () => {
  it("builds predictable export paths beside the source file", () => {
    assert.equal(
      defaultExportPath("/workspace/docs/notes.md", "notes-mermaid-2", "svg"),
      path.join("/workspace/docs", "notes-mermaid-2.svg"),
    );
  });

  it("routes supported export formats to save dialog filters", () => {
    assert.deepEqual(exportFilters("svg"), { "SVG image": ["svg"] });
    assert.deepEqual(exportFilters("png"), { "PNG image": ["png"] });
    assert.deepEqual(exportFilters("pdf"), { "PDF document": ["pdf"] });
  });

  it("displays only the saved file basename across URI shapes", () => {
    assert.equal(
      displayExportBasename({
        fsPath: "C:\\Users\\frank\\diagram.svg",
        path: "/c%3A/Users/frank/diagram.svg",
      }),
      "diagram.svg",
    );
    assert.equal(
      displayExportBasename({
        fsPath: "C:\\Users\\frank\\diagram.png",
      }),
      "diagram.png",
    );
  });

  it("exposes export presets for quick-pick flows", () => {
    assert.deepEqual(
      EXPORT_PRESETS.map((preset) =>
        `${preset.label}:${preset.format}:${preset.openAfterExport}:${Boolean(preset.svgOutlines)}`
      ),
      [
        "SVG:svg:false:false",
        "Outlined SVG:svg:false:true",
        "PNG:png:false:false",
        "PDF:pdf:false:false",
        "SVG and Open:svg:true:false",
        "Outlined SVG and Open:svg:true:true",
        "PNG and Open:png:true:false",
        "PDF and Open:pdf:true:false",
      ],
    );
    assert.equal(exportPresetForFormat("svg").label, "SVG");
    assert.equal(exportPresetForFormat("svg", { svgOutlines: true }).label, "Outlined SVG");
    assert.equal(exportPresetForFormat("svg", { svgOutlines: true }).svgOutlines, true);
    assert.equal(exportPresetForFormat("png").label, "PNG");
    assert.equal(exportPresetForFormat("pdf").label, "PDF");
  });

  it("selects platform clipboard commands for PNG copy", () => {
    assert.equal(pngClipboardCommand("darwin"), "osascript");
    assert.equal(pngClipboardCommand("win32"), "powershell.exe");
    assert.equal(pngClipboardCommand("linux"), "wl-copy");
    assert.equal(pngClipboardCommand("freebsd"), undefined);
  });

  it("disables PNG clipboard copy for remote extension hosts", () => {
    assert.equal(pngClipboardAvailable("win32", undefined), true);
    assert.equal(pngClipboardAvailable("linux", "ssh-remote"), false);
    assert.equal(pngClipboardAvailable("freebsd", undefined), false);
  });

  it("uses PNG stdin arguments for the Linux clipboard", () => {
    assert.deepEqual(pngClipboardLaunch("linux", "/tmp/clipboard.png"), {
      args: ["--type", "image/png"],
    });
  });

  it("passes the macOS clipboard path through AppleScript argv", () => {
    const imagePath = "/private/tmp/Merman's chart (draft)/clipboard.png";
    const otherPath = "/private/tmp/Team Notes/clipboard.png";
    const { args, env } = pngClipboardLaunch("darwin", imagePath);
    const script = args[1] ?? "";

    assert.deepEqual(args, ["-e", script, "--", imagePath]);
    assert.match(script, /^on run argv\b/);
    assert.match(script, /item 1 of argv/);
    assert.match(script, /«class PNGf»/);
    assert.ok(!script.includes(imagePath));
    assert.deepEqual(pngClipboardLaunch("darwin", otherPath).args, ["-e", script, "--", otherPath]);
    assert.equal(env, undefined);
  });

  it("passes the Windows clipboard path through a child environment in STA mode", () => {
    const imagePath = "C:\\Temp\\Merman's chart (draft)\\clipboard.png";
    const otherPath = "C:\\Temp\\Team Notes\\clipboard.png";
    const parentPath = process.env.MERMAN_PNG_CLIPBOARD_PATH;
    const { args, env } = pngClipboardLaunch("win32", imagePath);
    const otherLaunch = pngClipboardLaunch("win32", otherPath);
    const script = args.at(-1) ?? "";

    assert.deepEqual(args, ["-NoProfile", "-NonInteractive", "-STA", "-Command", script]);
    assert.deepEqual(otherLaunch.args, args);
    assert.match(script, /FromFile\(\$env:MERMAN_PNG_CLIPBOARD_PATH\)/);
    assert.match(script, /\[Windows\.Forms\.Clipboard\]::SetImage\(\$img\)/);
    assert.ok(args.every((arg) => !arg.includes(imagePath)));
    assert.equal(env?.MERMAN_PNG_CLIPBOARD_PATH, imagePath);
    assert.equal(otherLaunch.env?.MERMAN_PNG_CLIPBOARD_PATH, otherPath);
    assert.ok(process.env.MERMAN_PNG_CLIPBOARD_PATH === parentPath);
  });

  it("registers analysis and theme file settings as restricted workspace overrides", () => {
    const manifestPath = path.resolve(__dirname, "../../package.json");
    const manifest = JSON.parse(readFileSync(manifestPath, "utf8")) as {
      capabilities: {
        untrustedWorkspaces: { supported: string; restrictedConfigurations: string[] };
      };
      contributes: {
        configuration: Array<{
          properties: Record<string, { scope: string; restricted?: boolean }>;
        }>;
      };
    };
    const { supported, restrictedConfigurations } = manifest.capabilities.untrustedWorkspaces;

    assert.equal(supported, "limited");
    for (const key of [
      "merman.analysis.resources.limits.max_document_diagrams",
      "merman.analysis.resources.limits.max_source_bytes",
      "merman.analysis.site_config",
      "merman.preview.themeFile",
    ]) {
      assert.ok(restrictedConfigurations.includes(key), key);
      const group = manifest.contributes.configuration.find(({ properties }) => key in properties);
      const setting = group?.properties[key];
      assert.equal(setting?.scope, "window", key);
      assert.equal(setting?.restricted, true, key);
    }
  });
});
