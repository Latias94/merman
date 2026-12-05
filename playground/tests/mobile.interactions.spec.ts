import { expect, test, type Locator, type Page } from "@playwright/test";

import { createIssueShareUrl } from "../src/lib/share-view.ts";
import { DEFAULT_WORKSPACE_SNAPSHOT } from "../src/lib/workspace-snapshot.ts";

import {
  expectNoDocumentOverflow,
  monitorBrowserErrors,
  openPlayground,
  openWorkbenchTool,
  previewSvgText,
  replaceEditorSource,
  replaceMonacoText,
  waitForPreviewSvg,
} from "./helpers/playground";

for (const editorMode of ["code", "config"] as const) {
  test(`a shared mobile preview defers the ${editorMode} editor until visible and retains its model`, async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await page.addInitScript(() => {
      if (window === window.top) localStorage.setItem("merman-language", "en");
    });
    const errors = monitorBrowserErrors(page);
    const requests: string[] = [];
    const workers: string[] = [];
    page.on("request", (request) => requests.push(request.url()));
    page.on("worker", (worker) => workers.push(worker.url()));
    const source = "flowchart LR\nshared[Shared preview] --> kept[Preserved source]";
    const config = '{"htmlLabels":false}';
    const shared = new URL(createIssueShareUrl(
      { ...DEFAULT_WORKSPACE_SNAPSHOT, code: source, mermaidConfig: config },
      { workspacePane: "preview", editorMode, previewMode: "svg", showSvgBounds: false, svgPresentationMode: "infinite" },
      { origin: "https://example.test", pathname: "/" },
    ));
    await page.goto(`./${shared.search}${shared.hash}`, { waitUntil: "domcontentloaded" });
    await waitForPreviewSvg(page);
    await expect.poll(() => page.evaluate(() => performance.getEntriesByName("merman:initial-preview-presented").length)).toBe(1);
    await page.waitForLoadState("networkidle");
    await expect(page.getByTestId("editor-startup-surface")).toHaveCount(0);
    await expect(page.locator(".monaco-editor")).toHaveCount(0);
    expect(requests.filter((url) => /\/(?:EditorFeature|ConfigEditorFeature|editor\.api|monaco|editor\.worker|json\.worker|merman-language\.worker|mermaid-syntax\.worker|tree-sitter-mermaid|web-tree-sitter)-/u.test(url))).toEqual([]);
    expect(workers).toEqual([]);
    await expect.poll(() => previewSvgText(page)).toContain("Preserved source");

    await page.getByRole("tab", { name: "Editor", exact: true }).click();
    await expect(page.getByRole("tab", { name: editorMode === "code" ? "Code" : "Config", exact: true })).toHaveAttribute("aria-selected", "true");
    const label = editorMode === "code" ? "Mermaid source" : "Mermaid configuration";
    await expect(page.getByRole("textbox", { name: label, exact: true })).toBeVisible();
    const editor = page.locator(".monaco-editor:visible");
    const original = editorMode === "code" ? source : config;
    const readText = async () => (await editor.locator(".view-lines").innerText()).replace(/\s/gu, "");
    await expect.poll(readText).toBe(original.replace(/\s/gu, ""));
    const instance = await editor.elementHandle();
    await replaceMonacoText(page, label, editorMode === "code" ? "flowchart LR\nnewest[Newest editor source]" : '{"htmlLabels":false,"flowchart":{"curve":"linear"}}');
    await page.getByRole("tab", { name: "Preview", exact: true }).click();
    await waitForPreviewSvg(page);
    await page.getByRole("tab", { name: "Editor", exact: true }).click();
    expect(await editor.evaluate((node, previous) => node === previous, instance)).toBe(true);
    await page.getByRole("textbox", { name: label, exact: true }).focus();
    await page.keyboard.press("Control+z");
    await expect.poll(readText).toBe(original.replace(/\s/gu, ""));
    if (editorMode === "code") await expect(page.locator("footer")).toContainText(`${source.length} Chars`);
    expect(requests.filter((url) => /\/EditorFeature-[\w-]+\.js/u.test(url))).toHaveLength(1);
    errors.assertNone();
  });
}

test("resizing a shared mobile preview to desktop activates the newly visible editor", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.addInitScript(() => {
    if (window === window.top) localStorage.setItem("merman-language", "en");
  });
  const errors = monitorBrowserErrors(page);
  const shared = new URL(createIssueShareUrl(
    { ...DEFAULT_WORKSPACE_SNAPSHOT, code: "flowchart LR\nsmall[Small preview] --> wide[Wide editor]" },
    { workspacePane: "preview", editorMode: "code", previewMode: "svg", showSvgBounds: false, svgPresentationMode: "infinite" },
    { origin: "https://example.test", pathname: "/" },
  ));
  await page.goto(`./${shared.search}${shared.hash}`, { waitUntil: "domcontentloaded" });
  await waitForPreviewSvg(page);
  await expect(page.getByTestId("editor-startup-surface")).toHaveCount(0);
  await page.setViewportSize({ width: 1440, height: 1000 });
  await expect(page.getByRole("textbox", { name: "Mermaid source", exact: true })).toBeVisible();
  await expect.poll(() => previewSvgText(page)).toContain("Wide editor");
  errors.assertNone();
});

test("320px portrait keeps toolbar, workspace tabs, and preview controls reachable", async ({
  page,
}) => {
  await page.setViewportSize({ width: 320, height: 568 });
  const errors = monitorBrowserErrors(page);
  await openPlayground(page);

  await expectNoDocumentOverflow(page);
  await expectHeaderControlsInsideViewport(page);
  await exerciseCompactToolbarMenus(page);

  const host = page.locator(".preview-container > div").first();
  const editorTab = page.getByRole("tab", { name: "Editor", exact: true });
  const previewTab = page.getByRole("tab", { name: "Preview", exact: true });
  await editorTab.tap();
  await editorTab.focus();
  await page.keyboard.press("ArrowRight");
  await expect(previewTab).toBeFocused();
  await expect(editorTab).toHaveAttribute("aria-selected", "true");
  await page.keyboard.press("Enter");
  await expect(previewTab).toHaveAttribute("aria-selected", "true");
  await waitForPreviewSvg(page);
  const previewModes = page.getByRole("tablist", {
    name: "Preview",
    exact: true,
  });
  expect(
    await previewModes.evaluate((element) => element.clientWidth),
  ).toBeGreaterThan(240);
  for (const name of ["SVG", "ASCII", "Compare"]) {
    const tab = previewModes.getByRole("tab", { name, exact: true });
    await tab.scrollIntoViewIfNeeded();
    await expectInsideViewport(page, tab);
  }
  const compareTab = previewModes.getByRole("tab", { name: "Compare", exact: true });
  await compareTab.tap();
  await expect(compareTab).toHaveAttribute("aria-selected", "true");
  const comparePanel = page.getByRole("tabpanel", { name: "Compare", exact: true });
  await expect(comparePanel.locator('[data-merman-compare-engine="merman"] .preview-container svg')).toBeVisible();
  await expect(comparePanel.locator('[data-merman-compare-engine="mermaid"] .preview-container svg')).toBeVisible();
  await previewModes.getByRole("tab", { name: "SVG", exact: true }).tap();
  await waitForPreviewSvg(page);
  await expect
    .poll(() =>
      host.evaluate(
        (element) =>
          element.shadowRoot?.querySelector("svg")?.getBoundingClientRect().width ?? 0,
      ),
    )
    .toBeGreaterThan(0);

  const viewBoxToggle = page.getByRole("button", {
    name: "ViewBox Frame",
    exact: true,
  });
  await viewBoxToggle.scrollIntoViewIfNeeded();
  await expectInsideViewport(page, viewBoxToggle);
  await viewBoxToggle.tap();
  await expect(viewBoxToggle).toHaveAttribute("aria-pressed", "true");
  await expect(primaryViewport(page)).toHaveAttribute(
    "data-svg-presentation-mode",
    "viewbox",
  );

  const boundsToggle = page.getByTestId("svg-bounds-toggle");
  await boundsToggle.scrollIntoViewIfNeeded();
  await expect(boundsToggle).toBeVisible();
  await expect(boundsToggle).toHaveAccessibleName("Show SVG Bounds");
  await expect(boundsToggle).toHaveAttribute("aria-pressed", "false");
  await boundsToggle.tap();
  await expect(boundsToggle).toHaveAttribute("aria-pressed", "true");
  await expect(page.locator('[data-merman-svg-bounds="true"]')).toHaveCount(1);

  const viewport = primaryViewport(page);
  await waitForAnimationFrames(viewport, 2);
  const initialZoom = await viewportZoom(viewport);
  expect(initialZoom).toBeGreaterThan(0.01);
  const zoomIn = page.getByRole("button", { name: "Zoom in", exact: true });
  await expectInsideViewport(page, zoomIn);
  await zoomIn.tap();
  await expect.poll(() => viewportZoom(viewport)).toBeGreaterThan(initialZoom);
  await page.getByRole("button", { name: "Fit to view", exact: true }).tap();

  await editorTab.tap();
  await expect(
    page.getByRole("textbox", { name: "Mermaid source" }),
  ).toBeVisible();
  await expectNoDocumentOverflow(page);
  errors.assertNone();
});

test("hidden editor workspace defers Preview rendering and resumes the latest source", async ({
  page,
}) => {
  await page.setViewportSize({ width: 320, height: 568 });
  const errors = monitorBrowserErrors(page);
  await openPlayground(page);

  const host = page.locator(".preview-container > div").first();
  const editorTab = page.getByRole("tab", { name: "Editor", exact: true });
  const previewTab = page.getByRole("tab", { name: "Preview", exact: true });
  await expect(page.getByRole("textbox", { name: "Mermaid source" })).toBeVisible();
  await expect(page.locator("footer")).toContainText("WASM: Ready");
  await page.waitForTimeout(450);
  await expect(host).toHaveCount(0);
  expect(
    await page.evaluate(
      () =>
        performance.getEntriesByName("merman:initial-preview-presented").length,
    ),
  ).toBe(0);

  await replaceEditorSource(
    page,
    "flowchart LR\n  hidden[Hidden] --> latest[Latest source]",
  );
  await page.waitForTimeout(450);
  await expect(host).toHaveCount(0);

  await previewTab.tap();
  await waitForPreviewSvg(page);
  await expect.poll(() => previewSvgText(page)).toContain("Latest source");
  expect(
    await page.evaluate(
      () =>
        performance.getEntriesByName("merman:initial-preview-presented").length,
    ),
  ).toBe(1);
  const presentedSvg = await host.evaluate(
    (element) => element.shadowRoot?.querySelector("svg")?.outerHTML,
  );

  await editorTab.tap();
  await replaceEditorSource(
    page,
    "flowchart LR\n  hidden[Hidden] --> newest[Newest source]",
  );
  await page.waitForTimeout(450);
  await expect(host).toBeHidden();
  expect(await host.evaluate(
    (element) => element.shadowRoot?.querySelector("svg")?.outerHTML,
  )).toBe(presentedSvg);

  await page.getByRole("button", { name: "Export", exact: true }).tap();
  await expect(
    page.getByRole("menuitem", { name: "Export image…" }),
  ).toBeDisabled();
  await expect(
    page.getByRole("menuitem", { name: /^Export ASCII/u }),
  ).toBeDisabled();
  await expect(
    page.getByRole("menuitem", { name: "Copy SVG", exact: true }),
  ).toBeDisabled();
  await page.keyboard.press("Escape");

  await previewTab.tap();
  await expect.poll(() => previewSvgText(page)).toContain("Newest source");
  errors.assertNone();
});

test("mid-width layouts retain every toolbar action through compact controls", async ({
  page,
}) => {
  await page.setViewportSize({ width: 640, height: 720 });
  const errors = monitorBrowserErrors(page);
  await openPlayground(page);

  for (const width of [640, 768, 900, 1024]) {
    await page.setViewportSize({ width, height: 720 });
    await expectHeaderControlsInsideViewport(page);
    await expectNoDocumentOverflow(page);
  }

  errors.assertNone();
});

test("320px Export menu switches the live SVG producer", async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 568 });
  const errors = monitorBrowserErrors(page);
  await openPlayground(page);
  await replaceEditorSource(page, "flowchart LR\nA[Plan] --> B[Ship]");
  await page.getByRole("tab", { name: "Preview", exact: true }).click();
  await waitForPreviewSvg(page);
  await expect.poll(() => previewSvgText(page)).toContain("Ship");
  const pill = page.getByTestId("svg-telemetry");
  await expect(pill).toHaveText(/^Parity · /u);
  await expect(page.getByRole("group", { name: "SVG producer", exact: true })).toHaveCount(0);
  const trigger = page.getByRole("button", { name: "Export", exact: true });
  await trigger.tap();
  const producer = page.getByRole("group", { name: "SVG producer", exact: true });
  const parity = producer.getByRole("menuitemradio", { name: "Parity", exact: true });
  const auto = producer.getByRole("menuitemradio", { name: "Compact (Auto)", exact: true });
  await expect(parity).toHaveAttribute("aria-checked", "true");
  await expectInsideViewport(page, auto);
  await auto.tap();
  await expect(trigger).toBeFocused();
  await expect(pill).toHaveText(/^Compact · /u);
  await expectInsideViewport(page, pill);
  await expectNoDocumentOverflow(page);
  errors.assertNone();
});

test("landscape issue sharing keeps presentation, Bounds, and link actions reachable", async ({
  page,
}) => {
  await page.setViewportSize({ width: 844, height: 390 });
  await page.addInitScript(() => {
    if (window.top !== window) return;
    window.localStorage.setItem("merman-language", "en");
  });
  const errors = monitorBrowserErrors(page);
  const shared = new URL(
    createIssueShareUrl(
      {
        ...DEFAULT_WORKSPACE_SNAPSHOT,
        code: "flowchart TD\n  Mobile --> Shared",
      },
      {
        workspacePane: "preview",
        editorMode: "code",
        previewMode: "compare",
        showSvgBounds: true,
        svgPresentationMode: "viewbox",
      },
      { origin: "https://example.test", pathname: "/" },
    ),
  );
  await page.goto(`./${shared.search}${shared.hash}`, {
    waitUntil: "domcontentloaded",
  });
  await waitForPreviewSvg(page);

  const boundsToggle = page.getByTestId("svg-bounds-toggle");
  const viewBoxToggle = page.getByRole("button", {
    name: "ViewBox Frame",
    exact: true,
  });
  await expectInsideViewport(page, viewBoxToggle);
  await expect(viewBoxToggle).toHaveAttribute("aria-pressed", "true");
  await expectInsideViewport(page, boundsToggle);
  await expect(boundsToggle).toHaveAttribute("aria-pressed", "true");
  await expect(page.locator('[data-merman-svg-bounds="true"]')).toHaveCount(2);

  const share = page.getByRole("button", { name: "Share", exact: true });
  await expectInsideViewport(page, share);
  await share.tap();
  await expect(
    page.getByRole("menuitem", { name: "Copy workspace link", exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole("menuitem", {
      name: "Copy issue reproduction link",
      exact: true,
    }),
  ).toBeVisible();
  await page.keyboard.press("Escape");

  await expectNoDocumentOverflow(page);
  errors.assertNone();
});

test("Pixel portrait and a shortened viewport keep dialogs scrollable and dismissible", async ({
  page,
}) => {
  const errors = monitorBrowserErrors(page);
  await openPlayground(page);
  const initialViewport = page.viewportSize();
  expect(initialViewport).not.toBeNull();
  expect(initialViewport!.height).toBeGreaterThan(initialViewport!.width);
  const initialVisualViewportHeight = await visualViewportHeight(page);

  const examplesTrigger = page.getByRole("button", {
    name: "Examples",
    exact: true,
  });
  await examplesTrigger.tap();
  const examplesDialog = page.getByRole("dialog", { name: "Example Gallery" });
  const exampleSearch = examplesDialog.getByRole("searchbox", {
    name: "Search examples",
  });
  await expect(exampleSearch).toBeFocused();
  const closeExamples = examplesDialog.getByRole("button", {
    name: "Close example gallery",
  });
  await expectInsideViewport(page, closeExamples);
  await closeExamples.tap();
  await expect(examplesTrigger).toBeFocused();

  await page.setViewportSize({ width: initialViewport!.width, height: 360 });
  await expect
    .poll(() => visualViewportHeight(page))
    .toBeLessThan(initialVisualViewportHeight);
  const toolsTrigger = page.getByRole("button", { name: "Tools", exact: true });
  await openWorkbenchTool(page, "Benchmark");
  const benchDialog = page.getByRole("dialog", { name: "Browser Benchmark" });
  await expect(benchDialog).toBeVisible();
  await page.locator("html").evaluate((element) => {
    element.style.setProperty("--merman-safe-area-inset-left", "44px");
    element.style.setProperty("--merman-safe-area-inset-right", "12px");
  });
  await expect.poll(async () => (await benchDialog.boundingBox())?.x ?? -1).toBeGreaterThanOrEqual(44);
  const run = benchDialog.getByRole("button", { name: "Run", exact: true });
  await expectInsideViewport(page, run);
  const scrollOwner = benchDialog.locator('[data-slot="scroll-area-viewport"]');
  const scrollCapacity = await scrollOwner.evaluate(
    (element) => element.scrollHeight - element.clientHeight,
  );
  expect(scrollCapacity).toBeGreaterThan(0);
  const documentScrollBefore = await documentScrollTop(page);
  await scrollOwner.evaluate((element) => element.scrollTo({ top: element.scrollHeight }));
  await expect.poll(() => scrollOwner.evaluate((element) => element.scrollTop)).toBeGreaterThan(0);
  expect(await documentScrollTop(page)).toBe(documentScrollBefore);
  const closeBench = benchDialog.getByRole("button", {
    name: "Close benchmark",
  });
  await expectInsideViewport(page, closeBench);
  await expectNoDocumentOverflow(page);
  await closeBench.tap();
  await expect(toolsTrigger).toBeFocused();
  errors.assertNone();
});

test("export workbench stays reachable in portrait and safe-area landscape", async ({
  page,
}) => {
  await page.setViewportSize({ width: 320, height: 568 });
  const errors = monitorBrowserErrors(page);
  await openPlayground(page);
  await page.getByRole("tab", { name: "Preview", exact: true }).tap();
  await waitForPreviewSvg(page);

  await page.getByRole("button", { name: "Export", exact: true }).tap();
  await page.getByRole("menuitem", { name: "Export image…" }).tap();
  const dialog = page.getByRole("dialog", { name: "Export image" });
  await expect(dialog).toBeVisible();
  await dialog.evaluate((element) =>
    Promise.all(
      element.getAnimations().map((animation) => animation.finished.catch(() => {})),
    ),
  );
  const portraitBox = await dialog.boundingBox();
  expect(portraitBox).not.toBeNull();
  expect(portraitBox!.x).toBeLessThanOrEqual(1);
  expect(portraitBox!.y).toBeLessThanOrEqual(1);
  expect(portraitBox!.width).toBeGreaterThanOrEqual(319);
  expect(portraitBox!.height).toBeGreaterThanOrEqual(567);

  await dialog.getByRole("button", { name: "PNG", exact: true }).tap();
  const preview = dialog.getByRole("img", { name: "Export preview" });
  await preview.scrollIntoViewIfNeeded();
  await expect(preview).toBeVisible();
  const download = dialog.getByRole("button", {
    name: "Download",
    exact: true,
  });
  await expectInsideViewport(page, download);
  await expectNoDocumentOverflow(page);

  await page.locator("html").evaluate((element) => {
    element.style.setProperty("--merman-safe-area-inset-left", "44px");
    element.style.setProperty("--merman-safe-area-inset-right", "12px");
  });
  await page.setViewportSize({ width: 844, height: 390 });
  const formatGroup = dialog.getByRole("group", { name: "File format" });
  await formatGroup.scrollIntoViewIfNeeded();
  await expect
    .poll(async () => (await formatGroup.boundingBox())?.x ?? -1)
    .toBeGreaterThanOrEqual(44);
  await expectInsideViewport(
    page,
    dialog.getByRole("button", { name: "Close export" }),
  );
  await expectInsideViewport(page, download);
  await expectNoDocumentOverflow(page);
  errors.assertNone();
});

test("WebKit mobile smoke: landscape canvas keeps Bounds and pointer handlers operable", async ({
  page,
}) => {
  await page.setViewportSize({ width: 568, height: 320 });
  const errors = monitorBrowserErrors(page);
  await openPlayground(page);
  await page.getByRole("tab", { name: "Preview", exact: true }).tap();
  await waitForPreviewSvg(page);
  await expectNoDocumentOverflow(page);
  await expectHeaderControlsInsideViewport(page);

  const viewport = primaryViewport(page);
  await expect(viewport).toHaveAttribute("data-preview-canvas-tone", /^(light|dark)$/u);
  const boundsToggle = page.getByTestId("svg-bounds-toggle");
  await expectInsideViewport(page, boundsToggle);
  await boundsToggle.tap();
  await expect(boundsToggle).toHaveAttribute("aria-pressed", "true");
  await expect(page.locator('[data-merman-svg-bounds="true"]')).toHaveCount(1);
  const positionLayer = viewport.locator(
    '[data-merman-viewport-position-layer="true"]',
  );
  const transformBefore = await positionLayer.evaluate(
    (element) => getComputedStyle(element).transform,
  );
  const box = await viewport.boundingBox();
  expect(box).not.toBeNull();
  const startX = box!.x + box!.width / 2;
  const startY = box!.y + box!.height / 2;
  await dispatchTouch(viewport, "pointerdown", 71, startX, startY);
  await dispatchTouch(viewport, "pointermove", 71, startX + 48, startY + 24);
  await dispatchTouch(viewport, "pointerup", 71, startX + 48, startY + 24);
  await expect
    .poll(() =>
      positionLayer.evaluate((element) => getComputedStyle(element).transform),
    )
    .not.toBe(transformBefore);

  const zoomBeforePinch = await viewportZoom(viewport);
  await dispatchTouch(viewport, "pointerdown", 72, startX - 30, startY);
  await dispatchTouch(viewport, "pointerdown", 73, startX + 30, startY, false);
  await dispatchTouch(viewport, "pointermove", 72, startX - 60, startY);
  await dispatchTouch(viewport, "pointermove", 73, startX + 60, startY, false);
  await dispatchTouch(viewport, "pointerup", 72, startX - 60, startY);
  await dispatchTouch(viewport, "pointerup", 73, startX + 60, startY, false);
  await expect.poll(() => viewportZoom(viewport)).toBeGreaterThan(zoomBeforePinch);
  await expect(page.locator('[data-merman-svg-bounds="true"]')).toHaveCount(1);
  await expectNoDocumentOverflow(page);
  errors.assertNone();
});

test("unsupported ASCII remains tappable and explains itself on mobile", async ({
  page,
}) => {
  await page.setViewportSize({ width: 320, height: 568 });
  const errors = monitorBrowserErrors(page);
  await openPlayground(page);
  await replaceEditorSource(page, "pie\n  title Mobile\n  \"A\" : 1");
  await page.getByRole("tab", { name: "Preview", exact: true }).tap();

  const asciiTab = page.getByRole("tab", { name: "ASCII", exact: true });
  await expect(asciiTab).toBeEnabled();
  await asciiTab.tap();
  await expect(asciiTab).toHaveAttribute("aria-selected", "true");
  await expect(
    page.getByText("ASCII not supported for this diagram type", { exact: true }),
  ).toBeVisible();
  await expectNoDocumentOverflow(page);
  errors.assertNone();
});

test("supported ASCII renders and exposes a usable copy action on mobile", async ({
  page,
}) => {
  await page.setViewportSize({ width: 320, height: 568 });
  const errors = monitorBrowserErrors(page);
  await openPlayground(page);
  await replaceEditorSource(page, "flowchart LR\n  Alpha --> Beta");
  await page.getByRole("tab", { name: "Preview", exact: true }).tap();

  const asciiTab = page.getByRole("tab", { name: "ASCII", exact: true });
  await asciiTab.tap();
  await expect(asciiTab).toHaveAttribute("aria-selected", "true");
  const asciiEditor = page.getByTestId("ascii-artifact-editor");
  await expect(asciiEditor).toBeVisible();
  await expect
    .poll(() => asciiEditor.locator(".view-line").allTextContents())
    .toEqual(expect.arrayContaining([expect.stringContaining("Alpha")]));

  const copyAscii = page.getByTestId("copy-ascii-button");
  await expect(copyAscii).toBeEnabled();
  await expect(copyAscii).toHaveAccessibleName("Copy ASCII");
  await copyAscii.tap();
  await expect(copyAscii).toHaveAccessibleName("Copied!");
  await expectNoDocumentOverflow(page);
  errors.assertNone();
});

test("Kanban ticket links remain tappable without starting a viewport gesture", async ({
  page,
}) => {
  const errors = monitorBrowserErrors(page);
  await openPlayground(page);
  const source = [
    "---",
    "config:",
    "  kanban:",
    "    ticketBaseUrl: 'https://example.test/browse/#TICKET#'",
    "---",
    "kanban",
    "  Todo",
    "    task[Task]@{ ticket: MC-1 }",
  ].join("\n");
  await replaceEditorSource(page, source);
  await page.getByRole("tab", { name: "Preview", exact: true }).tap();

  const viewport = primaryViewport(page);
  const anchor = viewport.locator("a.kanban-ticket-link");
  await expect(anchor).toHaveCount(1);
  await anchor.evaluate((element) => {
    const root = element.getRootNode();
    if (!(root instanceof ShadowRoot)) {
      throw new Error("Expected the ticket link inside a shadow root.");
    }
    const viewport = root.host.closest<HTMLDivElement>(
      '[data-merman-svg-viewport="true"]',
    );
    if (!viewport) throw new Error("Expected the owning SVG viewport.");

    element.setAttribute("data-test-click-count", "0");
    window.addEventListener("pointerdown", (event) => {
      if (!event.composedPath().includes(element)) return;
      element.setAttribute(
        "data-test-pointerdown-default-prevented",
        String(event.defaultPrevented),
      );
      element.setAttribute(
        "data-test-pointer-captured",
        String(viewport.hasPointerCapture(event.pointerId)),
      );
    });
    element.addEventListener("click", (event) => {
      event.preventDefault();
      element.setAttribute(
        "data-test-click-count",
        String(Number(element.getAttribute("data-test-click-count")) + 1),
      );
    });
  });

  await anchor.tap();
  await expect(anchor).toHaveAttribute("data-test-click-count", "1");
  await expect(anchor).toHaveAttribute(
    "data-test-pointerdown-default-prevented",
    "false",
  );
  await expect(anchor).toHaveAttribute("data-test-pointer-captured", "false");
  await expect(viewport).toHaveAttribute("data-dragging", "false");
  errors.assertNone();
});

test("a link-originated pinch zooms without activating the link", async ({
  page,
}) => {
  const errors = monitorBrowserErrors(page);
  await openPlayground(page);
  await replaceEditorSource(
    page,
    [
      "---",
      "config:",
      "  kanban:",
      "    ticketBaseUrl: 'https://example.test/browse/#TICKET#'",
      "---",
      "kanban",
      "  Todo",
      "    task[Task]@{ ticket: MC-3 }",
    ].join("\n"),
  );
  await page.getByRole("tab", { name: "Preview", exact: true }).tap();

  const viewport = primaryViewport(page);
  const anchor = viewport.locator("a.kanban-ticket-link");
  await expect(anchor).toHaveCount(1);
  await anchor.evaluate((element) => {
    element.setAttribute("data-test-click-count", "0");
    element.addEventListener("click", (event) => {
      event.preventDefault();
      element.setAttribute(
        "data-test-click-count",
        String(Number(element.getAttribute("data-test-click-count")) + 1),
      );
    });
  });
  const box = await anchor.boundingBox();
  expect(box).not.toBeNull();
  const centerX = box!.x + box!.width / 2;
  const centerY = box!.y + box!.height / 2;
  const initialZoom = await viewportZoom(viewport);

  await dispatchTouch(anchor, "pointerdown", 81, centerX, centerY, true);
  await dispatchTouch(
    viewport,
    "pointerdown",
    82,
    centerX + 80,
    centerY,
    false,
  );
  await dispatchTouch(anchor, "pointermove", 81, centerX - 30, centerY, true);
  await dispatchTouch(
    viewport,
    "pointermove",
    82,
    centerX + 110,
    centerY,
    false,
  );
  await dispatchTouch(anchor, "pointerup", 81, centerX - 30, centerY, true);

  // Browsers may synthesize the anchor click as soon as its pointer ends,
  // while another touch participating in the promoted gesture is still down.
  await anchor.dispatchEvent("click", {
    bubbles: true,
    cancelable: true,
    composed: true,
    detail: 1,
  });
  await expect(anchor).toHaveAttribute("data-test-click-count", "0");

  await dispatchTouch(
    viewport,
    "pointerup",
    82,
    centerX + 110,
    centerY,
    false,
  );
  await expect.poll(() => viewportZoom(viewport)).toBeGreaterThan(initialZoom);
  await anchor.tap();
  await expect(anchor).toHaveAttribute("data-test-click-count", "1");
  errors.assertNone();
});

test("XHTML label links remain tappable without starting a viewport gesture", async ({
  page,
}) => {
  const errors = monitorBrowserErrors(page);
  await openPlayground(page);
  await replaceEditorSource(
    page,
    [
      "stateDiagram-v2",
      "A",
      "note right of A",
      "  <a href='https://example.test/docs' target='_self'><code>Docs</code></a>",
      "end note",
    ].join("\n"),
  );
  await page.getByRole("tab", { name: "Preview", exact: true }).tap();

  const viewport = primaryViewport(page);
  const anchor = viewport.locator("foreignObject a");
  await expect(anchor).toHaveCount(1);
  await anchor.evaluate((element) => {
    const root = element.getRootNode();
    if (!(root instanceof ShadowRoot)) {
      throw new Error("Expected the XHTML link inside a shadow root.");
    }
    const viewport = root.host.closest<HTMLDivElement>(
      '[data-merman-svg-viewport="true"]',
    );
    if (!viewport) throw new Error("Expected the owning SVG viewport.");

    element.setAttribute("data-test-click-count", "0");
    window.addEventListener("pointerdown", (event) => {
      if (!event.composedPath().includes(element)) return;
      element.setAttribute(
        "data-test-pointerdown-default-prevented",
        String(event.defaultPrevented),
      );
      element.setAttribute(
        "data-test-pointer-captured",
        String(viewport.hasPointerCapture(event.pointerId)),
      );
    });
    element.addEventListener("click", (event) => {
      event.preventDefault();
      element.setAttribute(
        "data-test-click-count",
        String(Number(element.getAttribute("data-test-click-count")) + 1),
      );
    });
  });

  await anchor.tap();
  await expect(anchor).toHaveAttribute("data-test-click-count", "1");
  await expect(anchor).toHaveAttribute(
    "data-test-pointerdown-default-prevented",
    "false",
  );
  await expect(anchor).toHaveAttribute("data-test-pointer-captured", "false");
  await expect(viewport).toHaveAttribute("data-dragging", "false");
  errors.assertNone();
});

function primaryViewport(page: Page): Locator {
  return page.locator('[data-merman-svg-viewport="true"]').first();
}

async function viewportZoom(viewport: Locator): Promise<number> {
  return Number(await viewport.getAttribute("data-zoom"));
}

async function expectInsideViewport(page: Page, locator: Locator): Promise<void> {
  await expect(locator).toBeVisible();
  await expect
    .poll(async () => {
      const box = await locator.boundingBox();
      const viewport = page.viewportSize();
      return Boolean(
        box &&
          viewport &&
          box.x >= 0 &&
          box.y >= 0 &&
          box.x + box.width <= viewport.width + 1 &&
          box.y + box.height <= viewport.height + 1,
      );
    })
    .toBe(true);
  const box = await locator.boundingBox();
  const viewport = page.viewportSize();
  expect(box).not.toBeNull();
  expect(viewport).not.toBeNull();
  expect(box!.x).toBeGreaterThanOrEqual(0);
  expect(box!.y).toBeGreaterThanOrEqual(0);
  expect(box!.x + box!.width).toBeLessThanOrEqual(viewport!.width + 1);
  expect(box!.y + box!.height).toBeLessThanOrEqual(viewport!.height + 1);
}

async function expectHeaderControlsInsideViewport(page: Page): Promise<void> {
  for (const name of [
    "Examples",
    "Appearance",
    "Export",
    "Share",
    "Tools",
    "App settings",
  ]) {
    await expectInsideViewport(
      page,
      page.getByRole("button", { name, exact: true }),
    );
  }
  await expectInsideViewport(page, page.getByTestId("project-use-launcher"));
}

async function exerciseCompactToolbarMenus(page: Page): Promise<void> {
  const theme = page.getByRole("button", { name: "Appearance", exact: true });
  await theme.tap();
  await expect(page.locator("#theme-panel")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(theme).toBeFocused();
  for (const name of ["Tools", "App settings", "Export"]) {
    const trigger = page.getByRole("button", { name, exact: true });
    await trigger.tap();
    await expect(page.getByRole("menu")).toBeVisible();
    if (name === "Tools") {
      for (const tool of ["Compare", "Diagnostics", "Benchmark"]) {
        await expectInsideViewport(page, page.getByRole("menuitem", { name: tool, exact: true }));
      }
    }
    await page.keyboard.press("Escape");
    await expect(trigger).toBeFocused();
  }
  const share = page.getByRole("button", { name: "Share", exact: true });
  await share.tap();
  await expect(
    page.getByRole("menuitem", { name: "Copy workspace link", exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole("menuitem", {
      name: "Copy issue reproduction link",
      exact: true,
    }),
  ).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(share).toBeFocused();
}

async function visualViewportHeight(page: Page): Promise<number> {
  return page.evaluate(() => window.visualViewport?.height ?? window.innerHeight);
}

async function documentScrollTop(page: Page): Promise<number> {
  return page.evaluate(() => document.scrollingElement?.scrollTop ?? 0);
}

async function waitForAnimationFrames(locator: Locator, count: number): Promise<void> {
  await locator.evaluate(
    (_, frameCount) =>
      new Promise<void>((resolve) => {
        const wait = (remaining: number) => {
          if (remaining <= 0) {
            resolve();
            return;
          }
          requestAnimationFrame(() => wait(remaining - 1));
        };
        wait(frameCount);
      }),
    count,
  );
}

async function dispatchTouch(
  target: Locator,
  type: "pointerdown" | "pointermove" | "pointerup",
  pointerId: number,
  clientX: number,
  clientY: number,
  isPrimary = true,
): Promise<void> {
  await target.dispatchEvent(type, {
    bubbles: true,
    button: 0,
    buttons: type === "pointerup" ? 0 : 1,
    clientX,
    clientY,
    composed: true,
    isPrimary,
    pointerId,
    pointerType: "touch",
  });
}
