import AxeBuilder from "@axe-core/playwright";
import { expect, test } from "@playwright/test";
import {
  expectNoDocumentOverflow,
  monitorBrowserErrors,
  openPlayground,
  openWorkbenchTool,
  playgroundResourceCounts,
  previewSvgText,
  replaceEditorSource,
  replaceMermaidConfig,
  waitForPreviewSvg,
} from "./helpers/playground";
import { fullWebPackageProvenance } from "./helpers/web-package.ts";
import { MERMAID_JS_VERSION } from "../src/generated/mermaid-reference";
import { CANONICAL_RENDER_VIEWPORT } from "../src/runtime/render-viewport";

test("loads the production WASM and renders a safe SVG", async ({ page }, testInfo) => {
  const errors = monitorBrowserErrors(page);
  const wasmResponse = await openPlayground(page);

  expect(wasmResponse.ok()).toBe(true);
  expect(wasmResponse.headers()["content-type"]).toContain("application/wasm");
  expect(new URL(wasmResponse.url()).origin).toBe(new URL(page.url()).origin);
  expect(new URL(wasmResponse.url()).pathname).toMatch(
    /\/assets\/merman_wasm_bg-[\w-]+\.wasm$/,
  );
  expect(wasmResponse.url()).not.toContain("/@fs/");
  await waitForPreviewSvg(page);
  const resources = await playgroundResourceCounts(page);
  expect(resources.measurementProbes).toBe(3);
  expect(resources.benchmarkRealms).toBe(0);
  expect(resources.compareRealms).toBe(0);

  const accessibility = await new AxeBuilder({ page })
    .include("#root")
    .analyze();
  await testInfo.attach("axe-baseline.json", {
    body: JSON.stringify(accessibility, null, 2),
    contentType: "application/json",
  });
  expect(accessibility.violations).toEqual([]);

  errors.assertNone();
});

test("build identity distinguishes the deployed checkout from the package version", async ({ page }) => {
  await openPlayground(page);
  const response = await page.request.get("build-info.json");
  expect(response.ok()).toBe(true);
  const build = await response.json();
  const badge = page.locator("footer [data-merman-build]");
  await expect(badge).toHaveAttribute("data-merman-build", build.channel);
  await expect(badge).toContainText("build");
  if (build.commit) await expect(badge).toContainText(build.commit.slice(0, 9));
  if (build.repository) {
    await expect(badge).toHaveAttribute("href",
      `https://github.com/${build.repository}/commit/${build.commit}`);
  }
  await expect(badge).toHaveAttribute("title", /package version may match a release/);
  await expectNoDocumentOverflow(page);
});

test("rendering status remains reachable and horizontally scrollable by keyboard", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 720 });
  await openPlayground(page);
  await waitForPreviewSvg(page);
  const status = page.getByRole("region", { name: "Rendering status" });
  await expect(status).toBeVisible();
  // Enlarged text makes overflow deterministic across Windows/Linux fonts and
  // exercises the same scrolling required by users with larger text settings.
  await page.addStyleTag({ content: "html { font-size: 200%; }" });
  await expect.poll(() => status.evaluate((element) =>
    element.scrollWidth > element.clientWidth,
  )).toBe(true);

  // The footer follows the editor and preview controls in document tab order.
  // Start from the region, leave it, and return using the keyboard to prove it
  // participates in navigation rather than only accepting programmatic focus.
  await status.focus();
  await page.keyboard.press("Shift+Tab");
  await expect(status).not.toBeFocused();
  await page.keyboard.press("Tab");
  await expect(status).toBeFocused();
  const initialScrollLeft = await status.evaluate((element) => element.scrollLeft);
  await page.keyboard.press("ArrowRight");
  await expect.poll(() => status.evaluate((element) => element.scrollLeft)).toBeGreaterThan(initialScrollLeft);
  const scrolledRight = await status.evaluate((element) => element.scrollLeft);
  await page.keyboard.press("ArrowLeft");
  await expect.poll(() => status.evaluate((element) => element.scrollLeft)).toBeLessThan(scrolledRight);
});

test("editing the source publishes the matching SVG without page overflow", async ({ page }) => {
  const errors = monitorBrowserErrors(page);
  await openPlayground(page);
  await waitForPreviewSvg(page);

  await replaceEditorSource(
    page,
    "flowchart LR\n  browser[Browser smoke] --> rendered[Rendered]",
  );
  await expect(page.locator("footer")).toContainText("2 Lines");
  await expect.poll(() => previewSvgText(page)).toContain("Browser smoke");
  await expectNoDocumentOverflow(page);
  await expect(page.locator("header")).toBeVisible();
  await expect(page.locator("footer")).toBeVisible();
  errors.assertNone();
});

test("the Playground selects Shoal from frontmatter or the workspace configuration", async ({ page }) => {
  const provenance = await fullWebPackageProvenance();
  test.skip(!provenance.runtime_capability_ids.includes("layout-shoal"), "Requires the Shoal WASM build.");
  const errors = monitorBrowserErrors(page);
  await openPlayground(page);
  await waitForPreviewSvg(page);

  const tools = page.getByRole("button", { name: "Tools", exact: true });
  const fitWidth = page.getByRole("menuitem", { name: "Fit preview width", exact: true });
  for (const example of [
    { sourceLayout: "shoal", config: null, label: "Frontmatter Shoal", fit: true },
    { sourceLayout: null, config: '{ "layout": "shoal" }', label: "Workspace Shoal", fit: true },
    { sourceLayout: "dagre", config: null, label: "Frontmatter Dagre override", fit: false },
    { sourceLayout: "shoal", config: '{ "layout": "dagre" }', label: "Frontmatter Shoal override", fit: true },
    { sourceLayout: null, config: '{ "layout": "dagre" }', label: "Workspace Dagre", fit: false },
    { sourceLayout: null, config: "{}", label: "Default Mermaid 13 Shoal", fit: true },
  ]) {
    if (example.config !== null) {
      await replaceMermaidConfig(page, example.config);
    }
    const frontmatter = example.sourceLayout
      ? `---\nconfig:\n  layout: ${example.sourceLayout}\n---\n`
      : "";
    await replaceEditorSource(page, `${frontmatter}flowchart TD\n  A[${example.label}] --> B`);
    await expect.poll(() => previewSvgText(page)).toContain(example.label);
    await tools.click();
    await expect(fitWidth).toHaveCount(example.fit ? 1 : 0);
    await page.keyboard.press("Escape");
  }
  errors.assertNone();
});

test("the Shoal fit-width dialog validates and applies a width in Chinese", async ({ page }) => {
  const provenance = await fullWebPackageProvenance();
  test.skip(!provenance.runtime_capability_ids.includes("layout-shoal"), "Requires the Shoal WASM build.");
  const errors = monitorBrowserErrors(page);
  await openPlayground(page);
  await replaceEditorSource(page, "---\nconfig:\n  layout: shoal\n---\nflowchart LR\n  A[Shoal] --> B");
  await expect.poll(() => previewSvgText(page)).toContain("Shoal");

  await page.getByRole("button", { name: "App settings", exact: true }).click();
  await page.getByRole("menuitemradio", { name: /中文/u }).click();
  const tools = page.getByRole("button", { name: "工具", exact: true });
  await tools.click();
  await page.getByRole("menuitem", { name: "适配预览宽度", exact: true }).click();

  const dialog = page.getByRole("dialog", { name: "适配预览宽度", exact: true });
  await dialog.getByRole("checkbox", { name: /启用宽度适配/u }).check();
  const width = dialog.getByRole("spinbutton", { name: "目标宽度（CSS px）", exact: true });
  const apply = dialog.getByRole("button", { name: "应用", exact: true });
  await width.fill("0");
  await expect(dialog.getByText("请输入大于 0 的宽度。", { exact: true })).toBeVisible();
  await expect(apply).toBeDisabled();
  await width.fill("480");
  await apply.click();
  await expect(dialog).toHaveCount(0);
  await expect(tools).toBeFocused();

  await tools.click();
  await expect(page.getByRole("menuitem", { name: /适配预览宽度.*480 px/u })).toBeVisible();
  errors.assertNone();
});

test("canonical detection clears invalid and stale diagram types", async ({ page }) => {
  const errors = monitorBrowserErrors(page);
  await openPlayground(page);

  await replaceEditorSource(page, "flowchart LR\n  A --> B");
  await expect(page.locator("footer")).toContainText("Flowchart");

  await replaceEditorSource(page, "unknownDiagram\n  A --> B");
  await expect(page.locator("footer")).toContainText("Unknown");

  await replaceEditorSource(page, "flowchart TD\n  stale --> result");
  await replaceEditorSource(
    page,
    'gitGraph\n  commit id:"C0"\n  branch feature',
  );
  await expect(page.locator("footer")).toContainText("Git Graph");

  errors.assertNone();
});

test("Compare owns one local Mermaid realm and publishes one coherent batch", async ({
  page,
}) => {
  const errors = monitorBrowserErrors(page);
  const opaqueArtifactRequests: string[] = [];
  page.on("request", (request) => {
    const pathname = new URL(request.url()).pathname;
    if (/\/assets\/opaque-compare-artifact-[\w-]+\.js$/u.test(pathname)) {
      opaqueArtifactRequests.push(request.url());
    }
  });

  await openPlayground(page);
  await replaceEditorSource(
    page,
    "flowchart LR\n  compare_start[Compare start] --> ready[Ready]",
  );
  await waitForPreviewSvg(page);
  expect(opaqueArtifactRequests).toEqual([]);

  await openWorkbenchTool(page, "Compare");
  await expect(page.locator('iframe[data-merman-realm="compare"]')).toHaveCount(
    1,
  );
  await expect
    .poll(() => compareSvgTexts(page))
    .toEqual([
      expect.stringContaining("Compare start"),
      expect.stringContaining("Compare start"),
    ]);
  await expect.poll(() => compareRealmUsesCanonicalViewport(page)).toBe(true);
  expect(opaqueArtifactRequests).toHaveLength(1);
  for (const requestUrl of opaqueArtifactRequests) {
    expect(new URL(requestUrl).origin).toBe(new URL(page.url()).origin);
  }

  await replaceEditorSource(
    page,
    "flowchart LR\n  superseded[Superseded] --> stale[Stale]",
  );
  await replaceEditorSource(
    page,
    "flowchart LR\n  latest_batch[Latest batch] --> coherent[Coherent]",
  );
  await expect
    .poll(() => compareSvgTexts(page))
    .toEqual([
      expect.stringContaining("Latest batch"),
      expect.stringContaining("Latest batch"),
    ]);
  const texts = await compareSvgTexts(page);
  expect(texts.join(" ")).not.toContain("Superseded");
  await expect(page.locator('iframe[data-merman-realm="compare"]')).toHaveCount(
    1,
  );

  await page.getByRole("tab", { name: "SVG", exact: true }).click();
  await expect(page.locator('iframe[data-merman-realm="compare"]')).toHaveCount(
    0,
  );
  await openWorkbenchTool(page, "Compare");
  await expect(page.locator('iframe[data-merman-realm="compare"]')).toHaveCount(
    1,
  );
  await expect
    .poll(() => compareSvgTexts(page))
    .toEqual([
      expect.stringContaining("Latest batch"),
      expect.stringContaining("Latest batch"),
    ]);
  expect(opaqueArtifactRequests).toHaveLength(1);

  await page.evaluate(() => {
    window.dispatchEvent(
      new PageTransitionEvent("pagehide", { persisted: true }),
    );
  });
  await expect(page.locator('iframe[data-merman-realm="compare"]')).toHaveCount(
    0,
  );
  await page.evaluate(() => {
    window.dispatchEvent(
      new PageTransitionEvent("pageshow", { persisted: true }),
    );
  });
  await expect(page.locator('iframe[data-merman-realm="compare"]')).toHaveCount(
    1,
  );
  await expect
    .poll(() => compareSvgTexts(page))
    .toEqual([
      expect.stringContaining("Latest batch"),
      expect.stringContaining("Latest batch"),
    ]);
  errors.assertNone();
});

test("Compare detection and rendering share built-in ELK configuration", async ({
  page,
}) => {
  const errors = monitorBrowserErrors(page);

  await openPlayground(page);
  await replaceMermaidConfig(page, '{"layout":"elk"}');
  await replaceEditorSource(
    page,
    "flowchart LR\n  configured_input[Configured input] --> elk_ready[ELK ready]",
  );
  await waitForPreviewSvg(page);
  await openWorkbenchTool(page, "Compare");

  await expect
    .poll(() => compareSvgTexts(page))
    .toEqual([
      expect.stringContaining("Configured input"),
      expect.stringContaining("Configured input"),
    ]);
  await expect(page.locator('iframe[data-merman-realm="compare"]')).toHaveCount(1);
  await expect(page.locator('[data-merman-compare-engine="mermaid"]')).toContainText(MERMAID_JS_VERSION);
  errors.assertNone();
});

test("automatic and explicit default themes remain distinct in the presentation controls", async ({ page }) => {
  const errors = monitorBrowserErrors(page);
  await openPlayground(page);
  await waitForPreviewSvg(page);

  await page.getByRole("button", { name: "Appearance", exact: true }).click();
  const panel = page.locator("#theme-panel");
  await panel.getByRole("tab", { name: "Themes", exact: true }).click();
  const classic = panel.getByTestId("mermaid-classic-themes");
  await classic.locator("summary").click();
  const automatic = classic.locator('[data-mermaid-theme="auto"]');
  const defaultTheme = classic.locator('[data-mermaid-theme="default"]');
  await expect(automatic).toHaveAttribute("aria-pressed", "true");
  await defaultTheme.click();
  await expect(page.locator("footer")).toContainText("Theme: Default");
  await automatic.click();
  await expect(page.locator("footer")).toContainText("Theme: Source / default");
  errors.assertNone();
});

test("Compare renders Mermaid 12 Agentflow and Usecase through the production WASM", async ({ page }) => {
  const errors = monitorBrowserErrors(page);
  await openPlayground(page);
  await openWorkbenchTool(page, "Compare");

  for (const [source, label] of [
    ['agentflow-beta TB\nflow support["Support"]\n  input["Question"]@{ shape: input }\n  task["Resolve"]@{ shape: task }\n  input --> task\nend', "Question"],
    ['usecase-beta\nactor Customer("Customer")\nsystemBoundary "Order system"\n  Checkout("Place order")\nend\nCustomer --> Checkout', "Place order"],
  ]) {
    await replaceEditorSource(page, source);
    await expect.poll(() => compareSvgTexts(page)).toEqual([
      expect.stringContaining(label),
      expect.stringContaining(label),
    ]);
  }
  errors.assertNone();
});

test("Compare isolates container-sensitive Gantt rendering from pane width", async ({
  page,
}) => {
  const errors = monitorBrowserErrors(page);
  await openPlayground(page);
  await replaceEditorSource(
    page,
    [
      "gantt",
      "  title A Gantt Diagram",
      "  dateFormat  YYYY-MM-DD",
      "  section A",
      "  Task1 :a1, 2024-01-01, 1d",
    ].join("\n"),
  );
  await openWorkbenchTool(page, "Compare");

  await expect.poll(() => mermaidCompareViewBoxWidth(page)).toBe(800);
  await expect.poll(() => mermaidGanttTickOverlapCount(page)).toBe(0);
  errors.assertNone();
});

test("Compare keeps both Gantt today markers inside the visible range", async ({ page }) => {
  const errors = monitorBrowserErrors(page);
  await page.clock.setFixedTime(new Date("2026-11-14T05:23:45.678Z"));
  await openPlayground(page);
  await replaceEditorSource(page, [
    "gantt",
    "  title A Gantt Diagram",
    "  dateFormat YYYY-MM-DD",
    "  section A",
    "  Task1 :a1, 2026-11-12, 6d",
  ].join("\n"));
  await openWorkbenchTool(page, "Compare");
  for (const engine of ["merman", "mermaid"] as const) {
    const host = page.locator(
      `[data-merman-compare-engine="${engine}"] .preview-container > div`,
    );
    await expect.poll(() => host.evaluate((preview) => {
      const svg = preview.shadowRoot?.querySelector<SVGSVGElement>("svg");
      const markers = svg?.querySelectorAll<SVGLineElement>("line.today");
      if (!svg || markers?.length !== 1) return false;
      const marker = markers[0];
      const x = marker.x1.baseVal.value;
      const viewBox = svg.viewBox.baseVal;
      return Number.isFinite(x) && x >= viewBox.x && x <= viewBox.x + viewBox.width &&
        marker.y2.baseVal.value > marker.y1.baseVal.value;
    }), { message: `${engine} today marker is inside its SVG viewBox` }).toBe(true);
  }
  errors.assertNone();
});

async function compareSvgTexts(
  page: import("@playwright/test").Page,
): Promise<string[]> {
  return page
    .locator(".preview-container > div")
    .evaluateAll((hosts) =>
      hosts.map(
        (host) => host.shadowRoot?.querySelector("svg")?.textContent ?? "",
      ),
    );
}

async function compareRealmUsesCanonicalViewport(
  page: import("@playwright/test").Page,
): Promise<boolean> {
  return compareRealmUsesViewport(page, CANONICAL_RENDER_VIEWPORT);
}

async function compareRealmUsesViewport(
  page: import("@playwright/test").Page,
  viewport: Readonly<{ width: number; height: number }>,
): Promise<boolean> {
  return page.evaluate((expected) => {
    const realm = document.querySelector('iframe[data-merman-realm="compare"]');
    if (!(realm instanceof HTMLIFrameElement)) {
      return false;
    }
    return (
      realm.clientWidth === expected.width &&
      realm.clientHeight === expected.height
    );
  }, viewport);
}

async function mermaidCompareViewBoxWidth(
  page: import("@playwright/test").Page,
): Promise<number | null> {
  return mermaidCompareHost(page).evaluate(
    (host) =>
      host.shadowRoot?.querySelector("svg")?.viewBox.baseVal.width ?? null,
  );
}

async function mermaidGanttTickOverlapCount(
  page: import("@playwright/test").Page,
): Promise<number | null> {
  return mermaidCompareHost(page).evaluate((host) => {
    const ticks = Array.from(
      host.shadowRoot?.querySelectorAll<SVGTextElement>(".tick text") ?? [],
    )
      .map((tick) => tick.getBoundingClientRect())
      .filter((rect) => rect.width > 0)
      .sort((left, right) => left.top - right.top || left.left - right.left);
    if (ticks.length < 2) return null;

    let overlaps = 0;
    for (let index = 1; index < ticks.length; index += 1) {
      const previous = ticks[index - 1];
      const current = ticks[index];
      if (
        Math.abs(previous.top - current.top) < 2 &&
        previous.right > current.left
      ) {
        overlaps += 1;
      }
    }
    return overlaps;
  });
}

function mermaidCompareHost(page: import("@playwright/test").Page) {
  return page.locator(
    '[data-merman-compare-engine="mermaid"] .preview-container > div',
  );
}
