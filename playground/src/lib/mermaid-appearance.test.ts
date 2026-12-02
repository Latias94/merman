import assert from "node:assert/strict";
import test from "node:test";
import mermaid from "mermaid";
import { resolveMermaidCanvasTone } from "./mermaid-canvas-tone.ts";
import { initializeReferenceMermaid } from "./mermaid-config.ts";

test("canvas tone reads only the rendered materialized palette", () => {
  for (const theme of ["dark", "neo-dark", "redux-dark", "redux-dark-color"]) {
    assert.equal(resolveMermaidCanvasTone(theme), "dark");
  }
  for (const theme of ["default", "forest", null, undefined, "null", "unknown", { theme: "dark" }]) {
    assert.equal(resolveMermaidCanvasTone(theme), "light");
  }
});

test("Mermaid 12.4 initializes the literal sentinel with the default palette", () => {
  mermaid.mermaidAPI.reset();
  mermaid.initialize({ theme: "null" });
  const site = mermaid.mermaidAPI.getSiteConfig();
  assert.equal(site.theme, "null");
  assert.equal(site.themeVariables.primaryColor, "#ECECFF");
});

test("the reference sentinel separates the site theme name from its palette across resets", async () => {
  const api = mermaid.mermaidAPI;
  const source = "flowchart LR\r\nA --> B";
  const frontmatter = "---\r\nconfig: {theme: forest, suppressErrorRendering: true}\r\n---\r\n";
  const init = '\r\n%%{init: {"theme":"neutral","startOnLoad":true,"suppressErrorRendering":true}}%%';
  const palette = initializeReferenceMermaid(mermaid, '{"theme":"null","layout":"dagre"}', "dark");
  assert.equal(palette, "dark");
  assert.equal(api.getSiteConfig().theme, "null");
  assert.equal(api.getSiteConfig().themeVariables.primaryColor, "#1f2020");

  for (const [code, theme, primaryColor, authoredTheme] of [
    [source, "null", "#1f2020", undefined],
    [frontmatter + source, "forest", "#cde498", "forest"],
    [frontmatter + source + init, "neutral", "#eee", "neutral"],
    [source, "null", "#1f2020", undefined],
  ] as const) {
    const parsing = api.parse(code);
    const effective = api.getConfig();
    const parsed = await parsing;
    assert.ok(parsed);
    assert.equal(parsed.config?.theme, authoredTheme);
    assert.equal(effective.theme, theme);
    assert.equal(effective.themeVariables.primaryColor, primaryColor);
    assert.equal(effective.startOnLoad, false);
    assert.equal(effective.suppressErrorRendering, api.defaultConfig.suppressErrorRendering);
  }

  assert.equal(initializeReferenceMermaid(mermaid, '{"theme":null}', "dark"), "dark");
  assert.equal(api.getSiteConfig().theme, "dark");
  assert.equal(initializeReferenceMermaid(mermaid, '{"theme":"null"}', "auto"), "default");
  assert.equal(api.getSiteConfig().themeVariables.primaryColor, "#ECECFF");
});

test("reference family site themes retain the palette and remain below authored configuration", async () => {
  const api = mermaid.mermaidAPI;
  const source = "flowchart LR\nA --> B";
  assert.equal(initializeReferenceMermaid(mermaid, '{"flowchart":{"theme":"null"}}', "dark"), "dark");
  assert.equal(api.getSiteConfig().theme, "dark");
  const parsing = api.parse(source);
  assert.equal(api.getConfig().theme, "null");
  assert.equal(api.getConfig().themeVariables.primaryColor, "#1f2020");
  assert.ok(await parsing);
  const withSourceTheme = api.parse("---\nconfig: {theme: forest}\n---\n" + source);
  assert.equal(api.getConfig().theme, "forest");
  assert.equal(api.getConfig().themeVariables.primaryColor, "#cde498");
  assert.ok(await withSourceTheme);
});
