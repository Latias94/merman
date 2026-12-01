import { expect, test, type Locator, type Page } from "@playwright/test";
import { SUPPORTED_THEMES } from "@mermanjs/web";

import { encodeShareHash } from "../src/lib/share";
import { DEFAULT_WORKSPACE_SNAPSHOT } from "../src/lib/workspace-snapshot";
import type { MermaidThemeSelection } from "../src/lib/mermaid-theme-name";
import { monitorBrowserErrors, replaceEditorSource, waitForPreviewSvg } from "./helpers/playground";

async function openCompare(page: Page) {
  const tab = page.getByRole("tab", { name: "Compare", exact: true });
  await expect(tab).toBeVisible();
  await tab.click();
  await expect(tab).toHaveAttribute("aria-selected", "true");
  await expect(page.getByRole("tabpanel", { name: "Compare", exact: true })).toBeVisible();
}

const cases: {
  name: string;
  theme: MermaidThemeSelection;
  config?: Record<string, unknown>;
  frontmatter?: string;
  directive?: Record<string, unknown>;
  tone: "light" | "dark";
  fill?: string;
}[] = [
  { name: "scoped null preserves initialized dark palette", theme: "dark", directive: { flowchart: { theme: "null" } }, tone: "dark", fill: "rgb(31, 32, 32)" },
  { name: "global null preserves initialized dark palette", theme: "dark", directive: { theme: "null" }, tone: "dark", fill: "rgb(31, 32, 32)" },
  { name: "invalid source theme falls back to initialization", theme: "dark", directive: { theme: "unknown" }, tone: "dark", fill: "rgb(31, 32, 32)" },
  { name: "automatic appearance retains the diagram default", theme: "auto", tone: "light" },
  { name: "explicit classic default remains distinct", theme: "default", tone: "light", fill: "rgb(236, 236, 255)" },
  { name: "config theme overrides initialized dark palette", theme: "dark", config: { theme: "default" }, tone: "light", fill: "rgb(236, 236, 255)" },
  { name: "family site theme selects the palette and canvas", theme: "default", config: { flowchart: { theme: "dark" } }, tone: "dark", fill: "rgb(31, 32, 32)" },
  { name: "frontmatter theme overrides the editor site theme", theme: "default", config: { theme: "dark" }, frontmatter: "config: {theme: default}", tone: "light", fill: "rgb(236, 236, 255)" },
  { name: "authored init overrides frontmatter and the editor site theme", theme: "default", config: { theme: "forest" }, frontmatter: "config: {theme: default}", directive: { theme: "dark" }, tone: "dark", fill: "rgb(31, 32, 32)" },
  { name: "later scoped source theme overrides frontmatter and initialization", theme: "dark", frontmatter: "config: {theme: forest}", directive: { flowchart: { theme: "default" } }, tone: "light", fill: "rgb(236, 236, 255)" },
  { name: "source secure cannot protect theme as a host setting", theme: "dark", frontmatter: "config: {theme: forest}", directive: { secure: ["theme"], theme: "neutral", flowchart: { theme: "default" } }, tone: "light", fill: "rgb(236, 236, 255)" },
];

test("SVG updates retain the visible dark artifact and its backing until replacement", async ({ page }) => {
  await page.addInitScript(() => {
    if (window === window.top) localStorage.setItem("merman-language", "en");
  });
  await page.goto(`./${encodeShareHash({
    ...DEFAULT_WORKSPACE_SNAPSHOT,
    code: "flowchart LR\nA[Before] --> B",
    diagramTheme: "dark",
  })}`, { waitUntil: "domcontentloaded" });
  await waitForPreviewSvg(page);
  const panel = page.locator("#preview-mode-panel");
  const svg = panel.locator(".preview-container svg").first();
  await expect(panel).toHaveAttribute("data-preview-canvas-tone", "dark");
  const original = await svg.elementHandle();
  await page.clock.install();
  await page.clock.pauseAt(await page.evaluate(() => Date.now() + 1000));
  await replaceEditorSource(page, "flowchart LR\nA[After] --> B");
  await expect(panel).toHaveAttribute("data-preview-canvas-tone", "dark");
  await expect(svg).toContainText("Before");
  expect(await svg.evaluate((element, previous) => element === previous, original)).toBe(true);
  await page.clock.runFor(1000);
  await expect(svg).toContainText("After");
  await expect(panel).toHaveAttribute("data-preview-canvas-tone", "dark");
  await original?.dispose();
});

for (const scenario of cases) {
  test(`Compare configuration: ${scenario.name}`, async ({ page }) => {
    const errors = monitorBrowserErrors(page);
    await page.addInitScript(() => {
      if (window === window.top) localStorage.setItem("merman-language", "en");
    });
    const source = [
      ...(scenario.frontmatter ? ["---", scenario.frontmatter, "---"] : []),
      "flowchart TD",
      "A[Configuration contract] --> B[Result]",
      ...(scenario.directive ? [`%%{init: ${JSON.stringify(scenario.directive)}}%%`] : []),
    ].join("\n");
    const hash = encodeShareHash({
      ...DEFAULT_WORKSPACE_SNAPSHOT,
      code: source,
      diagramTheme: scenario.theme,
      diagramFont: "arial",
      mermaidConfig: JSON.stringify({ layout: "dagre", ...scenario.config }),
    });
    const wasmResponse = page.waitForResponse((response) =>
      /\/assets\/merman_wasm_bg-[\w-]+\.wasm(?:\?|$)/.test(response.url()),
    );
    await page.goto(`./${hash}`, { waitUntil: "domcontentloaded" });
    expect((await wasmResponse).ok()).toBe(true);
    await openCompare(page);
    const expectedFill = scenario.fill ?? "rgb(255, 255, 255)";
    await expect.poll(() => nodeFills(page)).toEqual([expectedFill, expectedFill]);
    const fills = await nodeFills(page);
    expect(fills).toEqual([expectedFill, expectedFill]);
    await expect(page.getByRole("tabpanel", { name: "Compare", exact: true }).locator("[data-preview-canvas-tone]").first()).toHaveAttribute(
      "data-preview-canvas-tone", scenario.tone,
    );

    errors.assertNone();
  });
}

async function nodeFills(page: Page): Promise<(string | null)[]> {
  return page.locator(".preview-container > div").evaluateAll((hosts) =>
    hosts.map((host) => {
      const shape = host.shadowRoot?.querySelector("g.node rect");
      return shape ? getComputedStyle(shape).fill : null;
    }),
  );
}

for (const scenario of [
  { name: "root sentinel with default palette", theme: "default", config: { theme: "null" }, fill: "rgb(236, 236, 255)", tone: "light", mermanError: false },
  { name: "root sentinel with separate dark palette", theme: "dark", config: { theme: "null" }, fill: "rgb(31, 32, 32)", tone: "dark", mermanError: true },
  { name: "scoped sentinel with dark palette", theme: "dark", config: { flowchart: { theme: "null" } }, fill: "rgb(31, 32, 32)", tone: "dark", mermanError: false },
] as const) {
  test(`Compare Config Editor sentinel: ${scenario.name}`, async ({ page }) => {
    const errors = monitorBrowserErrors(page);
    await page.addInitScript(() => {
      if (window === window.top) localStorage.setItem("merman-language", "en");
    });
    await page.goto(`./${encodeShareHash({
      ...DEFAULT_WORKSPACE_SNAPSHOT,
      code: "flowchart LR\r\nA[Site sentinel] --> B",
      diagramTheme: scenario.theme,
      mermaidConfig: JSON.stringify({ layout: "dagre", look: "neo", ...scenario.config }),
    })}`, { waitUntil: "domcontentloaded" });
    await openCompare(page);
    const merman = page.locator('[data-merman-compare-engine="merman"]');
    const mermaid = page.locator('[data-merman-compare-engine="mermaid"]');
    if (scenario.mermanError) {
      await expect(merman.locator("[data-merman-render-error]")).toContainText('site_config.theme "null"');
    } else {
      await expect(merman).toHaveAttribute("data-merman-artifact-state", "ready");
      await expect(merman.locator("g.node rect").first()).toHaveCSS("fill", scenario.fill);
      await expect(merman.locator("feDropShadow").first()).toHaveAttribute("flood-color", "#000000");
    }
    await expect(mermaid).toHaveAttribute("data-merman-artifact-state", "ready");
    await expect(mermaid.locator("g.node rect").first()).toHaveCSS("fill", scenario.fill);
    await expect(mermaid.locator("feDropShadow").first()).toHaveAttribute("flood-color", "#000000");
    await expect(page.locator("#preview-mode-panel")).toHaveAttribute("data-preview-canvas-tone", scenario.tone);
    errors.assertNone();
  });
}

for (const scenario of [
  { name: "config font overrides an explicit UI font", configFont: "Georgia", sourceFont: null, expectedFont: "Georgia" },
  { name: "source font overrides config and explicit UI font", configFont: "Georgia", sourceFont: "Courier New", expectedFont: "Courier New" },
] as const) {
  test(`Compare typography: ${scenario.name}`, async ({ page }) => {
    const errors = monitorBrowserErrors(page);
    await page.addInitScript(() => {
      if (window === window.top) localStorage.setItem("merman-language", "en");
    });
    const source = [
      "flowchart LR",
      "A[Typography precedence] --> B[Both engines]",
      ...(scenario.sourceFont ? [`%%{init: ${JSON.stringify({ fontFamily: scenario.sourceFont, themeVariables: { fontFamily: scenario.sourceFont } })}}%%`] : []),
    ].join("\n");
    await page.goto(`./${encodeShareHash({
      ...DEFAULT_WORKSPACE_SNAPSHOT,
      code: source,
      diagramFont: "arial",
      mermaidConfig: JSON.stringify({
        layout: "dagre", htmlLabels: false, fontFamily: scenario.configFont,
        themeVariables: { fontFamily: scenario.configFont },
      }),
    })}`, { waitUntil: "domcontentloaded" });
    await openCompare(page);
    const panes = page.locator("[data-merman-compare-engine]");
    await expect(panes).toHaveCount(2);
    for (const pane of await panes.all()) {
      await expect(pane).toHaveAttribute("data-merman-artifact-state", "ready");
      await expect(pane.locator("g.node text").first()).toHaveCSS("font-family", new RegExp(scenario.expectedFont));
    }
    errors.assertNone();
  });
}

for (const theme of SUPPORTED_THEMES) {
  test(`Compare native Mermaid theme: ${theme}`, async ({ page }) => {
    const errors = monitorBrowserErrors(page);
    await page.addInitScript(() => {
      if (window === window.top) localStorage.setItem("merman-language", "en");
    });
    await page.goto(`./${encodeShareHash({
      ...DEFAULT_WORKSPACE_SNAPSHOT,
      code: "flowchart LR\nA[Native theme] --> B[Same colors]",
      diagramTheme: theme,
      diagramFont: "arial",
      mermaidConfig: JSON.stringify({ layout: "dagre", htmlLabels: false }),
    })}`, { waitUntil: "domcontentloaded" });
    await openCompare(page);
    const panes = page.locator("[data-merman-compare-engine]");
    await expect(panes).toHaveCount(2);
    for (const pane of await panes.all()) {
      await expect(pane).toHaveAttribute("data-merman-artifact-state", "ready");
    }
    const paints = await page.locator(".preview-container > div").evaluateAll((hosts) =>
      hosts.map((host) => {
        const shape = host.shadowRoot?.querySelector("g.node rect");
        const edge = host.shadowRoot?.querySelector("path.flowchart-link");
        function paint(element: Element, property: "fill" | "stroke") {
          const value = getComputedStyle(element)[property];
          if (!value.startsWith("url(")) return value;
          const resourceId = value.match(/#([^"')]+)/)?.[1];
          const gradient = resourceId ? host.shadowRoot?.querySelector("#" + CSS.escape(resourceId)) : null;
          if (!(gradient instanceof SVGLinearGradientElement)) throw new Error("Missing native theme gradient");
          return {
            kind: gradient.localName,
            units: gradient.gradientUnits.baseVal,
            start: [gradient.x1.baseVal.valueAsString, gradient.y1.baseVal.valueAsString],
            end: [gradient.x2.baseVal.valueAsString, gradient.y2.baseVal.valueAsString],
            transform: gradient.getAttribute("gradientTransform"),
            spread: gradient.spreadMethod.baseVal,
            stops: Array.from(gradient.querySelectorAll("stop"), (stop) => ({
              offset: stop.offset.baseVal,
              color: getComputedStyle(stop).stopColor,
              opacity: getComputedStyle(stop).stopOpacity,
            })),
          };
        }
        return shape && edge ? {
          fill: paint(shape, "fill"),
          border: paint(shape, "stroke"),
          line: paint(edge, "stroke"),
        } : null;
      }),
    );
    expect(paints[0], theme).not.toBeNull();
    expect(paints[0], theme).toEqual(paints[1]);
    await page.getByRole("button", { name: "Appearance", exact: true }).click();
    const appearance = page.getByRole("region", { name: "Appearance", exact: true });
    await appearance.getByRole("tab", { name: "Themes", exact: true }).click();
    await appearance.getByTestId("mermaid-classic-themes").locator("summary").click();
    await expect(appearance.locator(`[data-mermaid-theme="${theme}"]`)).toHaveAttribute("aria-pressed", "true");
    errors.assertNone();
  });
}

test("Compare backing stays shared and preserves authored white canvas and exported SVG bytes", async ({ page }) => {
  test.setTimeout(90_000);
  const errors = monitorBrowserErrors(page);
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
  await page.addInitScript(() => {
    if (window === window.top) localStorage.setItem("merman-language", "en");
  });
  const document = { schema_version: 2, extends: "studio", roles: { canvas: "#FFFFFF" } };
  await page.goto(`./${encodeShareHash({
    ...DEFAULT_WORKSPACE_SNAPSHOT,
    code: "flowchart LR\nA[Authored white canvas] --> B[Shared backing]",
    diagramTheme: "dark",
    themeDocumentJson: JSON.stringify(document),
    themeAppearance: "dark",
  })}`, { waitUntil: "domcontentloaded" });
  await openCompare(page);
  const merman = page.locator('[data-merman-compare-engine="merman"]');
  const mermaid = page.locator('[data-merman-compare-engine="mermaid"]');
  await expect(merman).toHaveAttribute("data-merman-artifact-state", "ready");
  await expect(mermaid).toHaveAttribute("data-merman-artifact-state", "ready");
  const explanation = page.getByTestId("compare-input-description");
  await expect(explanation).toContainText("Merman");
  const styledExplanation = await explanation.textContent();
  const mermanSvg = merman.locator(".preview-container svg").first();
  const mermaidSvg = mermaid.locator(".preview-container svg").first();
  const authoredCanvas = mermanSvg.locator(".merman-theme-canvas > rect").first();
  await expect(authoredCanvas).toHaveCSS("fill", "rgb(255, 255, 255)");
  await expect(mermaidSvg.locator(".merman-theme-canvas")).toHaveCount(0);
  const originalMermanRoot = await mermanSvg.elementHandle();
  const originalMermaidRoot = await mermaidSvg.elementHandle();
  const originalMermanSvg = await mermanSvg.evaluate((root) => root.outerHTML);
  const originalMermaidSvg = await mermaidSvg.evaluate((root) => root.outerHTML);
  const copySvg = async (pane: Locator) => {
    await pane.getByRole("button", { name: /^(Copy SVG|Copied!)$/ }).click();
    return page.evaluate(() => navigator.clipboard.readText());
  };
  const mermanExport = await copySvg(merman);
  const mermaidExport = await copySvg(mermaid);
  expect(mermanExport).toContain('class="merman-theme-canvas"');
  expect(mermanExport).toContain(`fill="${await authoredCanvas.getAttribute("fill")}"`);
  expect(mermaidExport).not.toContain("merman-theme-canvas");
  const backing = page.getByLabel("Preview backing", { exact: true });
  const canvases = page.locator('[data-merman-compare-engine] [data-merman-svg-viewport="true"]');
  await expect(canvases).toHaveCount(2);
  const backgrounds = new Map<string, string>();

  for (const [value, tone] of [
    ["automatic", "dark"], ["light", "light"], ["dark", "dark"],
    ["transparency", "light"], ["automatic", "dark"],
  ] as const) {
    await backing.selectOption(value);
    await expect(page.locator("#preview-mode-panel")).toHaveAttribute("data-preview-backing", value);
    for (const canvas of await canvases.all()) await expect(canvas).toHaveAttribute("data-preview-canvas-tone", tone);
    const paints = await canvases.evaluateAll((elements) => elements.map((element) => ({
      color: getComputedStyle(element).backgroundColor,
      image: getComputedStyle(element).backgroundImage,
    })));
    expect(paints[0]).toEqual(paints[1]);
    backgrounds.set(value, paints[0].color);
    if (value === "transparency") expect(paints[0].image).toContain("conic-gradient");
    await expect(authoredCanvas).toHaveCSS("fill", "rgb(255, 255, 255)");
    expect(await mermanSvg.evaluate((root, original) => root === original, originalMermanRoot)).toBe(true);
    expect(await mermaidSvg.evaluate((root, original) => root === original, originalMermaidRoot)).toBe(true);
    expect(await mermanSvg.evaluate((root) => root.outerHTML)).toBe(originalMermanSvg);
    expect(await mermaidSvg.evaluate((root) => root.outerHTML)).toBe(originalMermaidSvg);
    expect(await copySvg(merman)).toBe(mermanExport);
    expect(await copySvg(mermaid)).toBe(mermaidExport);
  }
  expect(backgrounds.get("light")).not.toBe(backgrounds.get("dark"));
  expect(backgrounds.get("automatic")).toBe(backgrounds.get("dark"));
  await originalMermanRoot?.dispose();
  await originalMermaidRoot?.dispose();

  await page.getByRole("button", { name: "Appearance", exact: true }).click();
  const workbench = page.getByRole("region", { name: "Appearance", exact: true });
  await workbench.getByRole("tab", { name: "Themes", exact: true }).click();
  await workbench.getByTestId("mermaid-classic-themes").locator("summary").click();
  const dark = workbench.locator('[data-mermaid-theme="dark"]');
  await expect(dark).toHaveAttribute("aria-pressed", "false");
  await dark.click();
  await expect(dark).toHaveAttribute("aria-pressed", "true");
  await expect(merman).toHaveAttribute("data-merman-artifact-state", "ready");
  await expect(mermanSvg.locator(".merman-theme-canvas")).toHaveCount(0);
  await expect(explanation).not.toHaveText(styledExplanation!);
  await workbench.getByRole("button", { name: "Close appearance panel", exact: true }).click();
  expect(await copySvg(merman)).not.toContain("merman-theme-canvas");
  errors.assertNone();
});


test("the Config Editor cannot change host admission", async ({ page }) => {
  await page.addInitScript(() => {
    if (window === window.top) localStorage.setItem("merman-language", "en");
  });
  await page.goto(`./${encodeShareHash({
    ...DEFAULT_WORKSPACE_SNAPSHOT, code: "flowchart TD\nA --> B",
    mermaidConfig: '{"secure":["theme"]}',
  })}`, { waitUntil: "domcontentloaded" });
  await expect(page.locator("[data-merman-render-error]")).toContainText("site_config.secure");
});

test("the reference rejects settings outside its host projection without blocking Merman", async ({ page }) => {
  await page.addInitScript(() => {
    if (window === window.top) localStorage.setItem("merman-language", "en");
  });
  await page.goto(`./${encodeShareHash({
    ...DEFAULT_WORKSPACE_SNAPSHOT,
    code: "flowchart TD\nA --> B",
    mermaidConfig: '{"layout":"dagre","themeVariables":{"secondaryColor":"#123456"}}',
  })}`, { waitUntil: "domcontentloaded" });
  await openCompare(page);
  const merman = page.locator('[data-merman-compare-engine="merman"]');
  const mermaid = page.locator('[data-merman-compare-engine="mermaid"]');
  await expect(merman).toHaveAttribute("data-merman-artifact-state", "ready");
  await expect(mermaid).toHaveAttribute("data-merman-artifact-state", "rejected");
  await expect(mermaid.locator('[data-merman-error-stage="initialize"]')).toContainText("site_config.themeVariables.secondaryColor");
});

test("Merman keeps host security against frontmatter and directives with a valid site config", async ({ page }) => {
  const attack = {
    secure: ["theme"], securityLevel: "loose", startOnLoad: true,
    themeCSS: ".security-injection { fill: red; }", maxTextSize: 1, maxEdges: 1,
    fontFamily: "Arial; color:red", themeVariables: { primaryColor: "red; color:blue" },
  };
  const source = [
    "---", `config: ${JSON.stringify(attack)}`, "---", "flowchart TD",
    "A[Security contract] --> B --> C", 'click A "javascript:alert(1)"',
    `%%{init: ${JSON.stringify(attack)}}%%`,
  ].join("\n");
  const hash = encodeShareHash({
    ...DEFAULT_WORKSPACE_SNAPSHOT, code: source, diagramTheme: "dark",
    mermaidConfig: '{"layout":"dagre"}',
  });
  await page.goto(`./${hash}`, { waitUntil: "domcontentloaded" });
  const preview = page.locator(".preview-container > div").first();
  await expect.poll(() => preview.evaluate((host) =>
    host.shadowRoot?.querySelector("svg")?.textContent?.includes("Security contract") ?? false,
  )).toBe(true);
  const svg = await preview.evaluate((host) => host.shadowRoot?.querySelector("svg")?.outerHTML ?? "");
  expect(svg).not.toContain("javascript:");
  expect(svg).not.toContain("security-injection");
  expect(svg).not.toContain("color:blue");
});
