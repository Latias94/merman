import { callWasm, MermanBindingError } from "./binding-error.js";
import { currentRuntimeState, encodeOptions, getMerman } from "./runtime-core.js";
import { type MermanRuntimeState, withMermanRuntimeState } from "./runtime-state.js";
import { encodeJsonInput } from "./json-input.js";
import { prepareSvgDomCandidate, publishSvgDomCandidate } from "./svg-dom.js";
import type {
  BrowserTextMeasurementSession,
  BrowserPreparedSource,
  DrawListBindingOptions,
  HostTextMeasurerDrawListBindingOptions,
  HostTextMeasurerPreparedSourceDrawListOptions,
  PreparedSourceDrawListOptions,
  PreparedSourceOutputOptions,
  HostTextMeasurerPreparedSourceOutputOptions,
  WasmPreparedSourceBinding,
  HostTextMeasureRequest,
  HostTextMeasureResult,
  HostTextMetricsResult,
  HostTextMeasurer,
  CommonBindingOptions,
  HostTextMeasurerSvgBindingOptions,
  SvgBindingOptions,
  SvgPlanResult,
  SvgRenderResult,
  ThemeDocument,
  ThemeResolution,
  ThemeResolveOptions,
} from "./public-types.js";

/** API 12 modules may predate the optional DrawListBin exports. */
export function requireDrawListBinary<
  T extends object,
  K extends keyof T & ("drawListBinary" | "drawListBinaryWithTextMeasurer"),
>(
  owner: T,
  name: K,
  prefix: "" | "rendersession_" | "preparedsource_",
): asserts owner is T & Required<Pick<T, K>> {
  const { wasmExports } = currentRuntimeState();
  if (typeof Reflect.get(owner, name) !== "function" ||
      (wasmExports !== null && typeof Reflect.get(wasmExports, prefix + name) !== "function")) {
    throw new MermanBindingError({
      version: 1,
      ok: false,
      code: 7,
      code_name: "MERMAN_UNSUPPORTED_OPERATION",
      kind: "missing-capability",
      capability_id: "draw-list",
      message: `This WASM module lacks ${name}(). Load a matching DrawListBin-enabled Web package or use drawListJson().`,
    });
  }
}

const disposeSymbol = typeof Symbol.dispose === "symbol" ? Symbol.dispose : undefined;

/** Parse once; each method starts a fresh output operation in the creating runtime. */
export function prepareSource(source: string, options?: SvgBindingOptions | string): BrowserPreparedSource {
  const state = currentRuntimeState();
  const PreparedSource = getMerman().PreparedSource;
  if (!PreparedSource) throw new Error("Merman prepareSource() is not available in this artifact.");
  const native = callWasm(() => new PreparedSource(source, encodeOptions(options)));
  return new BrowserPreparedSourceImpl(native, state);
}

class BrowserPreparedSourceImpl implements BrowserPreparedSource {
  declare [Symbol.dispose]: () => void;
  private native: WasmPreparedSourceBinding | null;
  private activeCalls = 0;
  private pendingFree: WasmPreparedSourceBinding | null = null;

  constructor(native: WasmPreparedSourceBinding, private readonly runtimeState: MermanRuntimeState) {
    this.native = native;
  }

  renderSvg(options?: PreparedSourceOutputOptions | string): string {
    return this.withNative(native => native.renderSvg(encodeOptions(options)));
  }
  renderSvgResult(options?: PreparedSourceOutputOptions | string): SvgRenderResult {
    return this.withNative(native => native.renderSvgResult(encodeOptions(options)));
  }
  layoutJson(options?: PreparedSourceOutputOptions | string): string {
    return this.withNative(native => native.layoutJson(encodeOptions(options)));
  }
  drawListJson(options?: PreparedSourceDrawListOptions | string): string {
    return this.withNative(native => native.drawListJson(encodeDrawListOptions(options)));
  }
  drawListBinary(options?: PreparedSourceDrawListOptions | string): Uint8Array {
    return this.withNative(native => {
      requireDrawListBinary(native, "drawListBinary", "preparedsource_");
      return native.drawListBinary(encodeDrawListOptions(options));
    });
  }
  edgeGeometryJson(options?: PreparedSourceOutputOptions | string): string {
    return this.withNative(native => native.edgeGeometryJson(encodeOptions(options)));
  }
  renderSvgWithTextMeasurer(measurer: HostTextMeasurer, options?: HostTextMeasurerPreparedSourceOutputOptions | string): string {
    return this.withNative(native => native.renderSvgWithTextMeasurer(encodeOptions(options), measurer));
  }
  renderSvgResultWithTextMeasurer(measurer: HostTextMeasurer, options?: HostTextMeasurerPreparedSourceOutputOptions | string): SvgRenderResult {
    return this.withNative(native => native.renderSvgResultWithTextMeasurer(encodeOptions(options), measurer));
  }
  layoutJsonWithTextMeasurer(measurer: HostTextMeasurer, options?: HostTextMeasurerPreparedSourceOutputOptions | string): string {
    return this.withNative(native => native.layoutJsonWithTextMeasurer(encodeOptions(options), measurer));
  }
  drawListJsonWithTextMeasurer(measurer: HostTextMeasurer, options?: HostTextMeasurerPreparedSourceDrawListOptions | string): string {
    return this.withNative(native => native.drawListJsonWithTextMeasurer(encodeDrawListOptions(options), measurer));
  }
  drawListBinaryWithTextMeasurer(measurer: HostTextMeasurer, options?: HostTextMeasurerPreparedSourceDrawListOptions | string): Uint8Array {
    return this.withNative(native => {
      requireDrawListBinary(native, "drawListBinaryWithTextMeasurer", "preparedsource_");
      return native.drawListBinaryWithTextMeasurer(encodeDrawListOptions(options), measurer);
    });
  }
  edgeGeometryJsonWithTextMeasurer(measurer: HostTextMeasurer, options?: HostTextMeasurerPreparedSourceOutputOptions | string): string {
    return this.withNative(native => native.edgeGeometryJsonWithTextMeasurer(encodeOptions(options), measurer));
  }

  dispose(): void {
    const native = this.native;
    if (!native) return;
    this.native = null;
    if (this.activeCalls > 0) this.pendingFree = native;
    else withMermanRuntimeState(this.runtimeState, () => callWasm(() => native.free()));
  }

  private withNative<T>(run: (native: WasmPreparedSourceBinding) => T): T {
    const native = this.native;
    if (!native) throw new Error("Merman prepared source is disposed.");
    this.activeCalls++;
    try {
      return withMermanRuntimeState(this.runtimeState, () => callWasm(() => run(native)));
    } finally {
      this.activeCalls--;
      if (this.activeCalls === 0 && this.pendingFree) {
        const retired = this.pendingFree;
        this.pendingFree = null;
        withMermanRuntimeState(this.runtimeState, () => callWasm(() => retired.free()));
      }
    }
  }
}

if (disposeSymbol !== undefined) {
  Object.defineProperty(
    BrowserPreparedSourceImpl.prototype,
    disposeSymbol,
    Object.getOwnPropertyDescriptor(BrowserPreparedSourceImpl.prototype, "dispose")!,
  );
}

export function renderSvg(source: string, options?: SvgBindingOptions | string): string {
  return callWasm(() => getMerman().renderSvg(source, encodeOptions(options)));
}

/** Render once and return the SVG and its theme outcome. */
export function renderSvgResult(source: string, options?: SvgBindingOptions | string): SvgRenderResult {
  return callWasm(() => getMerman().renderSvgResult(source, encodeOptions(options)));
}

export function renderSvgResultWithTextMeasurer(
  source: string,
  measurer: HostTextMeasurer,
  options?: HostTextMeasurerSvgBindingOptions | string
): SvgRenderResult {
  const render = getMerman().renderSvgResultWithTextMeasurer;
  if (!render) {
    throw new Error("Merman WASM does not expose renderSvgResultWithTextMeasurer(). Rebuild @mermanjs/web.");
  }
  return callWasm(() => render(source, encodeOptions(options), measurer));
}

export function svgPlanJson(
  source: string,
  options?: SvgBindingOptions | string
): SvgPlanResult {
  return callWasm(() => getMerman().svgPlanJson(source, encodeOptions(options)));
}

/** Return an editable document for a built-in Merman preset. */
export function exportThemePreset(presetId: string): ThemeDocument {
  const wasm = getMerman();
  const binding = wasm.exportThemePreset;
  if (!binding) {
    throw new Error("Merman WASM does not expose exportThemePreset().");
  }
  return callWasm(() => binding.call(wasm, presetId));
}

/** Resolve theme settings and report diagnostics against the original JSON text. */
export function resolveTheme(
  document: ThemeDocument | string,
  options?: ThemeResolveOptions,
): ThemeResolution {
  const wasm = getMerman();
  const binding = wasm.resolveTheme;
  if (!binding) {
    throw new Error("Merman WASM does not expose resolveTheme().");
  }
  const request = encodeJsonInput({ ...options, document }, "theme resolution request");
  return callWasm(() => binding.call(wasm, request));
}

export function edgeGeometryJson(source: string, options?: SvgBindingOptions | string): string {
  return callWasm(() => getMerman().edgeGeometryJson(source, encodeOptions(options)));
}

export function edgeGeometryObject<T = unknown>(
  source: string,
  options?: SvgBindingOptions | string
): T {
  return JSON.parse(edgeGeometryJson(source, options)) as T;
}

export function edgeGeometryJsonWithTextMeasurer(
  source: string,
  measurer: HostTextMeasurer,
  options?: HostTextMeasurerSvgBindingOptions | string
): string {
  const edgeGeometryWithMeasurer = getMerman().edgeGeometryJsonWithTextMeasurer;
  if (!edgeGeometryWithMeasurer) {
    throw new Error(
      "Merman WASM does not expose edgeGeometryJsonWithTextMeasurer(). Rebuild @mermanjs/web."
    );
  }
  return callWasm(() => edgeGeometryWithMeasurer(source, encodeOptions(options), measurer));
}

export function renderSvgWithTextMeasurer(
  source: string,
  measurer: HostTextMeasurer,
  options?: HostTextMeasurerSvgBindingOptions | string
): string {
  const renderWithMeasurer = getMerman().renderSvgWithTextMeasurer;
  if (!renderWithMeasurer) {
    throw new Error(
      "Merman WASM does not expose renderSvgWithTextMeasurer(). Rebuild @mermanjs/web."
    );
  }
  return callWasm(() => renderWithMeasurer(source, encodeOptions(options), measurer));
}

export function layoutJsonWithTextMeasurer(
  source: string,
  measurer: HostTextMeasurer,
  options?: HostTextMeasurerSvgBindingOptions | string
): string {
  const layoutWithMeasurer = getMerman().layoutJsonWithTextMeasurer;
  if (!layoutWithMeasurer) {
    throw new Error(
      "Merman WASM does not expose layoutJsonWithTextMeasurer(). Rebuild @mermanjs/web."
    );
  }
  return callWasm(() => layoutWithMeasurer(source, encodeOptions(options), measurer));
}

/**
 * Emits DrawList v1 JSON for an admitted compact diagram (`flowchart`, `sequence`, `class`,
 * `state`, or `er`) using a caller-supplied host text-measurement callback.
 */
export function drawListJsonWithTextMeasurer(
  source: string,
  measurer: HostTextMeasurer,
  options?: HostTextMeasurerDrawListBindingOptions | string,
): string {
  const drawListWithMeasurer = getMerman().drawListJsonWithTextMeasurer;
  if (!drawListWithMeasurer) {
    throw new Error(
      "Merman WASM does not expose drawListJsonWithTextMeasurer(). Rebuild @mermanjs/web."
    );
  }
  return callWasm(() => drawListWithMeasurer(source, encodeDrawListOptions(options), measurer));
}

export function createBrowserTextMeasurementSession(ownerDocument?: Document): BrowserTextMeasurementSession {
  let probes: BrowserTextMeasureProbes | null = null;
  let disposed = false;

  const measure: HostTextMeasurer = (request) => {
    if (disposed) {
      return undefined;
    }

    try {
      if (probes && !textMeasureProbesConnected(probes)) {
        disposeTextMeasureProbes(probes);
        probes = null;
      }
      probes ??= createTextMeasureProbes(ownerDocument);
      if (!probes || !textMeasureProbesConnected(probes)) {
        return undefined;
      }
      return measureWithBrowserProbes(probes, request);
    } catch {
      return undefined;
    }
  };

  const session = {
    measure,
    dispose() {
      if (disposed) {
        return;
      }
      disposed = true;
      if (probes) {
        disposeTextMeasureProbes(probes);
        probes = null;
      }
    },
  };
  if (disposeSymbol !== undefined) {
    Object.defineProperty(session, disposeSymbol, Object.getOwnPropertyDescriptor(session, "dispose")!);
  }
  return session as BrowserTextMeasurementSession;
}

const SVG_NAMESPACE = "http://www.w3.org/2000/svg";

interface BrowserTextMeasureProbes {
  html: HTMLDivElement;
  svg: SVGSVGElement;
  directText: SVGTextElement;
  tspanText: SVGTextElement;
  tspan: SVGTSpanElement;
  wrappedText: SVGTextElement;
  formattedTextGroup: SVGGElement;
  formattedText: SVGTextElement;
  mermaidDimensionsSvg: SVGSVGElement;
  mermaidDimensionsText: SVGTextElement;
  mermaidDimensionsTspan: SVGTSpanElement;
  canvasContext?: CanvasRenderingContext2D | null;
}

function textMeasureProbesConnected(probes: BrowserTextMeasureProbes): boolean {
  return probes.html.isConnected && probes.svg.isConnected && probes.mermaidDimensionsSvg.isConnected;
}

type SvgProbeShape = "direct" | "tspan";

function measureWithBrowserProbes(
  probes: BrowserTextMeasureProbes,
  request: HostTextMeasureRequest
): HostTextMeasureResult | undefined {
  if (!request.text) {
    return emptyMeasurement(request);
  }

  switch (request.operation) {
    case "measure":
      return svgMetrics(probes, request, "direct");
    case "computed-length": {
      prepareSvgText(probes, request, "tspan", "start");
      if (typeof probes.tspan.getComputedTextLength !== "function") {
        return undefined;
      }
      return { kind: "length", length: Math.max(0, probes.tspan.getComputedTextLength()) };
    }
    case "bbox-x":
    case "bbox-x-with-ascii-overhang":
    case "title-bbox-x": {
      const bbox = svgBBox(probes, request, "direct", "middle");
      return {
        kind: "horizontal-extents",
        bbox_left: Math.max(0, -bbox.x),
        bbox_right: Math.max(0, bbox.x + bbox.width),
      };
    }
    case "simple-bbox-width":
      return { kind: "length", length: Math.max(0, svgBBox(probes, simpleTextRequest(request), "tspan").width) };
    case "wrap-probe-bbox-width":
      return { kind: "length", length: Math.max(0, svgBBox(probes, request, "tspan").width) };
    case "raw-bbox-width":
      return { kind: "length", length: Math.max(0, svgBBox(probes, request, "direct").width) };
    case "raw-bbox-height":
      return { kind: "length", length: Math.max(0, svgBBox(probes, request, "direct").height) };
    case "html-line-height": {
      applyHtmlTextMeasureStyle(probes.html, request);
      Object.assign(probes.html.style, {
        display: "inline-block", width: "auto", maxWidth: "none", whiteSpace: "nowrap",
      });
      probes.html.textContent = request.text;
      return { kind: "length", length: Math.max(0, probes.html.getBoundingClientRect().height) };
    }
    case "raw-bbox-y-offset":
      return { kind: "length", length: svgBBox(probes, request, "direct").y };
    case "raw-middle-bbox-y-offset":
    case "raw-hanging-bbox-y-offset": {
      const text = prepareSvgText(probes, request, "direct", "start");
      text.setAttribute(
        "dominant-baseline",
        request.operation === "raw-middle-bbox-y-offset" ? "middle" : "hanging"
      );
      return { kind: "length", length: text.getBBox().y };
    }
    case "bounding-client-rect-width": {
      const text = prepareSvgText(probes, request, "direct", "start");
      return { kind: "length", length: Math.max(0, text.getBoundingClientRect().width) };
    }
    case "tspan-bbox-width":
      return { kind: "length", length: Math.max(0, svgBBox(probes, request, "tspan").width) };
    case "tspan-bbox-height":
      return { kind: "length", length: Math.max(0, svgBBox(probes, request, "tspan").height) };
    case "create-text-bbox-y-offset":
      return { kind: "length", length: svgCreateTextBBoxYOffset(probes, request, false) };
    case "create-text-middle-bbox-y-offset":
      return { kind: "length", length: svgCreateTextBBoxYOffset(probes, request, true) };
    case "mermaid-calculate-text-dimensions":
      return mermaidCalculateTextDimensions(probes, request);
    case "canvas-measure-text-width":
      return canvasTextWidth(probes, request);
    case "simple-bbox-height":
      return { kind: "length", length: Math.max(0, svgBBox(probes, simpleTextRequest(request), "tspan").height) };
    case "wrapped":
      return request.wrap_mode === "html-like"
        ? htmlWrappedMetrics(probes.html, request).metrics
        : svgWrappedMetrics(probes, request);
    case "wrapped-with-raw-width": {
      const measured = wrappedMetrics(probes, request);
      return {
        ...measured.metrics,
        kind: "wrapped-with-raw-width",
        raw_width: measured.rawWidth,
      };
    }
  }
}

function emptyMeasurement(request: HostTextMeasureRequest): HostTextMeasureResult {
  switch (request.operation) {
    case "bbox-x":
    case "bbox-x-with-ascii-overhang":
    case "title-bbox-x":
      return { kind: "horizontal-extents", bbox_left: 0, bbox_right: 0 };
    case "html-line-height":
    case "tspan-bbox-height":
    case "simple-bbox-height":
    case "raw-bbox-height":
    case "raw-bbox-y-offset":
    case "raw-middle-bbox-y-offset":
    case "raw-hanging-bbox-y-offset":
    case "create-text-bbox-y-offset":
    case "create-text-middle-bbox-y-offset":
      return { kind: "length", length: 0 };
    case "measure":
    case "wrapped":
    case "mermaid-calculate-text-dimensions":
      return { kind: "metrics", width: 0, height: 0, line_count: 1 };
    case "wrapped-with-raw-width":
      return {
        kind: "wrapped-with-raw-width",
        width: 0,
        height: 0,
        line_count: 1,
        raw_width: 0,
      };
    default:
      return { kind: "length", length: 0 };
  }
}

function simpleTextRequest(request: HostTextMeasureRequest): HostTextMeasureRequest {
  // Pinned drawSimpleText uses common.lineBreakRegex before assigning tspan text.
  // Keep raw, tspan, and incremental wrap probes on their literal request text.
  return { ...request, text: request.text.replace(/<\/?br\s*\/?>/gi, " ") };
}

function mermaidCalculateTextDimensions(
  probes: BrowserTextMeasureProbes,
  request: HostTextMeasureRequest
): HostTextMetricsResult {
  const text = probes.mermaidDimensionsText;
  const tspan = probes.mermaidDimensionsTspan;

  resetElement(text);
  resetElement(tspan);
  text.setAttribute("x", "0");
  text.setAttribute("y", "0");
  text.style.textAnchor = "start";
  setTextMeasureStyle(text.style, "fontSize", `${request.font_size}px`);
  setTextMeasureStyle(text.style, "fontWeight", request.font_weight ?? "400");
  setTextMeasureStyle(text.style, "fontFamily", request.font_family ?? "Arial");
  tspan.setAttribute("x", "0");
  tspan.textContent = simpleTextRequest(request).text;
  text.appendChild(tspan);
  const bbox = text.getBBox();
  if (bbox.width === 0 && bbox.height === 0) {
    throw new Error("svg element not in render tree");
  }
  return {
    kind: "metrics",
    width: Math.max(0, bbox.width),
    height: Math.max(0, bbox.height),
    line_count: 1,
  };
}

function resetElement(element: SVGElement): void {
  element.replaceChildren();
  element.style.cssText = "";
  for (const attributeName of element.getAttributeNames()) {
    element.removeAttribute(attributeName);
  }
}

function canvasTextWidth(
  probes: BrowserTextMeasureProbes,
  request: HostTextMeasureRequest
): HostTextMeasureResult | undefined {
  if (!Number.isFinite(request.font_size) || request.font_size < 0) {
    return undefined;
  }
  if (probes.canvasContext === undefined) {
    probes.canvasContext = probes.html.ownerDocument.createElement("canvas").getContext("2d");
  }
  const context = probes.canvasContext;
  if (!context || typeof context.measureText !== "function") {
    return undefined;
  }

  const fontStyle = request.font_style;
  const fontWeight = request.font_weight ?? "normal";
  const fontSize = request.font_size;
  const fontFamily = request.font_family ?? "sans-serif";
  const font = `${fontStyle} ${fontWeight} ${fontSize}px ${fontFamily}`;
  context.save();
  try {
    context.font = "10px sans-serif";
    const initialFont = context.font;
    context.font = font;
    if (context.font === initialFont) {
      // Rejected assignments leave the font unchanged. A second sentinel accepts
      // valid collisions without comparing CSS input to its canonicalized value.
      context.font = "12px serif";
      const alternateFont = context.font;
      context.font = font;
      if (context.font === alternateFont) {
        return undefined;
      }
    }
    const width = context.measureText(request.text).width;
    if (!Number.isFinite(width)) {
      return undefined;
    }
    return { kind: "length", length: Math.max(0, width) };
  } finally {
    context.restore();
  }
}

function wrappedMetrics(
  probes: BrowserTextMeasureProbes,
  request: HostTextMeasureRequest
): { metrics: HostTextMetricsResult; rawWidth: number } {
  if (request.wrap_mode === "html-like") {
    return htmlWrappedMetrics(probes.html, request);
  }

  const rawWidth = Math.max(0, svgBBox(probes, request, "tspan").width);
  return {
    metrics: svgWrappedMetrics(probes, request),
    rawWidth,
  };
}

function htmlWrappedMetrics(
  probe: HTMLDivElement,
  request: HostTextMeasureRequest
): { metrics: HostTextMetricsResult; rawWidth: number } {
  applyHtmlTextMeasureStyle(probe, request);
  const natural = measureHtmlProbe(probe, request.text, {
    display: "inline-block",
    width: "auto",
    maxWidth: "none",
    whiteSpace: "nowrap",
  });
  const maxWidth = normalizeMeasureMaxWidth(request);
  if (maxWidth === null || natural.width <= maxWidth) {
    return { metrics: natural, rawWidth: natural.width };
  }

  return {
    metrics: measureHtmlProbe(probe, request.text, {
      display: "table",
      width: `${maxWidth}px`,
      maxWidth: `${maxWidth}px`,
      whiteSpace: "break-spaces",
    }),
    rawWidth: natural.width,
  };
}

function svgWrappedMetrics(
  probes: BrowserTextMeasureProbes,
  request: HostTextMeasureRequest
): HostTextMetricsResult {
  if (!Number.isFinite(request.line_height) || request.line_height < 0) {
    throw new Error("Invalid SVG text measurement line height.");
  }
  const maxWidth = normalizeMeasureMaxWidth(request);
  const splitGraphemes = request.wrap_mode === "svg-like" && maxWidth !== null
    ? createGraphemeSplitter()
    : null;
  const lines = splitExplicitLines(request.text).flatMap((line) =>
    maxWidth === null
      ? [line]
      : wrapSvgLine(probes, request, line, maxWidth, splitGraphemes)
  );

  applySvgTextStyle(probes.wrappedText, request);
  probes.wrappedText.setAttribute("x", "0");
  probes.wrappedText.setAttribute("y", "0");
  probes.wrappedText.setAttribute("text-anchor", "start");
  probes.wrappedText.textContent = "";
  for (const [index, line] of lines.entries()) {
    const tspan = probes.svg.ownerDocument.createElementNS(SVG_NAMESPACE, "tspan");
    tspan.setAttribute("x", "0");
    tspan.setAttribute("dy", index === 0 ? "0" : `${request.line_height}px`);
    tspan.textContent = line || "\u200b";
    probes.wrappedText.appendChild(tspan);
  }
  const bbox = probes.wrappedText.getBBox();
  return {
    kind: "metrics",
    width: Math.max(0, bbox.width),
    height: Math.max(0, bbox.height),
    line_count: Math.max(1, lines.length),
  };
}

function svgCreateTextBBoxYOffset(
  probes: BrowserTextMeasureProbes,
  request: HostTextMeasureRequest,
  middleBaseline: boolean
): number {
  const group = probes.formattedTextGroup;
  const text = probes.formattedText;
  for (const attribute of ["dy", "alignment-baseline", "dominant-baseline", "text-anchor"]) {
    group.removeAttribute(attribute);
  }
  if (middleBaseline) {
    group.setAttribute("dy", "1em");
    group.setAttribute("alignment-baseline", "middle");
    group.setAttribute("dominant-baseline", "middle");
    group.setAttribute("text-anchor", "middle");
  }
  applySvgTextStyle(text, request);
  text.removeAttribute("x");
  text.removeAttribute("text-anchor");
  text.setAttribute("y", "-10.1");
  text.textContent = "";

  const tspan = probes.svg.ownerDocument.createElementNS(SVG_NAMESPACE, "tspan");
  tspan.setAttribute("x", "0");
  tspan.setAttribute("y", "-0.1em");
  tspan.setAttribute("dy", "1.1em");
  tspan.textContent = request.text || "\u200b";
  text.appendChild(tspan);
  return text.getBBox().y;
}

function splitExplicitLines(text: string): string[] {
  const lines = text.split(/(?:<br\s*\/?>|\r?\n)/gi);
  return lines.length === 0 ? [""] : lines;
}

function createGraphemeSplitter(): (text: string) => string[] {
  let segmenterConstructor: typeof Intl.Segmenter | undefined;
  let segmenter: Intl.Segmenter | undefined;
  return (text) => {
    const Segmenter = Intl.Segmenter;
    if (typeof Segmenter !== "function") {
      return Array.from(text);
    }
    if (!segmenter || segmenterConstructor !== Segmenter) {
      segmenter = new Segmenter();
      segmenterConstructor = Segmenter;
    }
    return [...segmenter.segment(text)].map(({ segment }) => segment);
  };
}

function wrapSvgLine(
  probes: BrowserTextMeasureProbes,
  request: HostTextMeasureRequest,
  line: string,
  maxWidth: number,
  splitGraphemes: ((text: string) => string[]) | null
): string[] {
  const words = line.trim().split(/\s+/u).filter(Boolean);
  if (words.length === 0) {
    return [""];
  }

  const lines: string[] = [];
  let current = "";
  for (const word of words) {
    const candidate = current ? `${current} ${word}` : word;
    if (svgTextWidth(probes, request, candidate) <= maxWidth) {
      current = candidate;
      continue;
    }
    if (current) {
      lines.push(current);
      current = "";
    }
    if (!splitGraphemes || svgTextWidth(probes, request, word) <= maxWidth) {
      current = word;
      continue;
    }

    let segment = "";
    for (const character of splitGraphemes(word)) {
      const candidateSegment = `${segment}${character}`;
      if (segment && svgTextWidth(probes, request, candidateSegment) > maxWidth) {
        lines.push(segment);
        segment = character;
      } else {
        segment = candidateSegment;
      }
    }
    current = segment;
  }
  if (current) {
    lines.push(current);
  }
  return lines.length === 0 ? [""] : lines;
}

function svgTextWidth(
  probes: BrowserTextMeasureProbes,
  request: HostTextMeasureRequest,
  text: string
): number {
  prepareSvgText(probes, { ...request, text }, "tspan", "start");
  return Math.max(0, probes.tspanText.getBBox().width);
}

function svgMetrics(
  probes: BrowserTextMeasureProbes,
  request: HostTextMeasureRequest,
  shape: SvgProbeShape
): HostTextMetricsResult {
  const bbox = svgBBox(probes, request, shape);
  return {
    kind: "metrics",
    width: Math.max(0, bbox.width),
    height: Math.max(0, bbox.height),
    line_count: 1,
  };
}

function svgBBox(
  probes: BrowserTextMeasureProbes,
  request: HostTextMeasureRequest,
  shape: SvgProbeShape,
  anchor: "start" | "middle" = "start"
): DOMRect {
  const element = prepareSvgText(probes, request, shape, anchor);
  return element.getBBox() as DOMRect;
}

function prepareSvgText(
  probes: BrowserTextMeasureProbes,
  request: HostTextMeasureRequest,
  shape: SvgProbeShape,
  anchor: "start" | "middle"
): SVGTextElement {
  const element = shape === "direct" ? probes.directText : probes.tspanText;
  element.removeAttribute("dominant-baseline");
  applySvgTextStyle(element, request);
  element.setAttribute("x", "0");
  element.setAttribute("y", "0");
  element.setAttribute("text-anchor", anchor);
  if (shape === "direct") {
    element.textContent = request.text;
  } else {
    probes.tspan.textContent = request.text;
  }
  return element;
}

function applyHtmlTextMeasureStyle(
  probe: HTMLDivElement,
  request: HostTextMeasureRequest
) {
  applyTextMeasureStyle(probe.style, request);
  setTextMeasureStyle(
    probe.style,
    "lineHeight",
    `${request.line_height ?? request.font_size}px`
  );
  probe.dir = request.direction;
}

function applySvgTextStyle(element: SVGTextElement, request: HostTextMeasureRequest) {
  applyTextMeasureStyle(element.style, request);
  setTextMeasureStyle(element.style, "whiteSpace", request.white_space);
}

function applyTextMeasureStyle(style: CSSStyleDeclaration, request: HostTextMeasureRequest): void {
  setTextMeasureStyle(style, "fontFamily", request.font_family ?? "sans-serif");
  setTextMeasureStyle(style, "fontSize", `${request.font_size}px`);
  setTextMeasureStyle(style, "fontWeight", request.font_weight ?? "normal");
  setTextMeasureStyle(style, "fontStyle", request.font_style);
  setTextMeasureStyle(style, "letterSpacing", `${request.letter_spacing ?? 0}px`);
  setTextMeasureStyle(style, "wordSpacing", `${request.word_spacing ?? 0}px`);
  if (request.direction === "auto") {
    style.direction = "";
  } else {
    setTextMeasureStyle(style, "direction", request.direction);
  }
}

function setTextMeasureStyle(
  style: CSSStyleDeclaration,
  property: "fontFamily" | "fontSize" | "fontWeight" | "fontStyle" |
    "lineHeight" | "letterSpacing" | "wordSpacing" | "direction" | "whiteSpace",
  value: string
): void {
  // CSSOM silently rejects invalid assignments. Clear the old value first and
  // accept the browser's canonical serialization rather than comparing input.
  style[property] = "";
  style[property] = value;
  if (!style[property]) {
    throw new Error(`Browser rejected text measurement ${property}.`);
  }
}

function measureHtmlProbe(
  probe: HTMLDivElement,
  text: string,
  styleOverride: Pick<
    CSSStyleDeclaration,
    "display" | "width" | "maxWidth" | "whiteSpace"
  >
): HostTextMetricsResult {
  probe.style.display = styleOverride.display;
  probe.style.width = styleOverride.width;
  probe.style.maxWidth = styleOverride.maxWidth;
  probe.style.whiteSpace = styleOverride.whiteSpace;
  setHtmlProbeText(probe, text);
  const rect = probe.getBoundingClientRect();
  const lineHeight = parseFloat(probe.style.lineHeight);
  // Zero line height cannot provide a reliable wrapped line count from the rect.
  if (!Number.isFinite(lineHeight) || lineHeight <= 0) {
    throw new Error("Unsupported HTML text measurement line height.");
  }
  const height = Math.max(0, rect.height);
  return {
    kind: "metrics",
    width: Math.max(0, rect.width),
    height,
    line_count: Math.max(1, Math.round(height / lineHeight)),
  };
}

function setHtmlProbeText(probe: HTMLDivElement, text: string): void {
  const lines = splitExplicitLines(text);
  if (lines.length === 1) {
    probe.textContent = lines[0];
    return;
  }

  // Upstream Mermaid measures the sanitized HTML produced by `createText.ts:addHtmlSpan`, where
  // explicit line breaks are real `<br>` elements. Assigning the normalized `\n` carrier to
  // `textContent` under `white-space: nowrap` would collapse it before the natural-size check.
  const children: Node[] = [];
  for (const [index, line] of lines.entries()) {
    if (index > 0) {
      children.push(probe.ownerDocument.createElement("br"));
    }
    children.push(probe.ownerDocument.createTextNode(line));
  }
  probe.replaceChildren(...children);
}

function normalizeMeasureMaxWidth(
  request: HostTextMeasureRequest
): number | null {
  if (
    !request.has_max_width ||
    typeof request.max_width !== "number" ||
    !Number.isFinite(request.max_width) ||
    request.max_width <= 0
  ) {
    return null;
  }
  return request.max_width;
}

function createTextMeasureProbes(ownerDocument?: Document): BrowserTextMeasureProbes | null {
  const document = ownerDocument ?? globalThis.document;
  if (
    !document ||
    !document.body ||
    typeof document.createElementNS !== "function"
  ) {
    return null;
  }

  let html: HTMLDivElement | null = null;
  let svg: SVGSVGElement | null = null;
  let mermaidDimensionsSvg: SVGSVGElement | null = null;

  try {
    html = document.createElement("div");
    html.setAttribute("aria-hidden", "true");
    html.setAttribute("data-merman-text-measure-probe", "html");
    Object.assign(html.style, {
      position: "fixed",
      left: "-10000px",
      top: "-10000px",
      visibility: "hidden",
      contain: "layout style paint",
      boxSizing: "border-box",
      padding: "0",
      margin: "0",
      border: "0",
      display: "block",
    });
    document.body.appendChild(html);

    svg = document.createElementNS(SVG_NAMESPACE, "svg") as SVGSVGElement;
    svg.setAttribute("aria-hidden", "true");
    svg.setAttribute("data-merman-text-measure-probe", "svg");
    svg.setAttribute("width", "0");
    svg.setAttribute("height", "0");
    Object.assign(svg.style, {
      position: "fixed",
      left: "-10000px",
      top: "-10000px",
      visibility: "hidden",
      overflow: "visible",
    });
    const directText = document.createElementNS(SVG_NAMESPACE, "text") as SVGTextElement;
    const tspanText = document.createElementNS(SVG_NAMESPACE, "text") as SVGTextElement;
    const tspan = document.createElementNS(SVG_NAMESPACE, "tspan") as SVGTSpanElement;
    const wrappedText = document.createElementNS(SVG_NAMESPACE, "text") as SVGTextElement;
    const formattedTextGroup = document.createElementNS(SVG_NAMESPACE, "g") as SVGGElement;
    const formattedText = document.createElementNS(SVG_NAMESPACE, "text") as SVGTextElement;
    formattedTextGroup.appendChild(formattedText);
    tspanText.appendChild(tspan);
    svg.appendChild(directText);
    svg.appendChild(tspanText);
    svg.appendChild(wrappedText);
    svg.appendChild(formattedTextGroup);
    document.body.appendChild(svg);

    mermaidDimensionsSvg = document.createElementNS(
      SVG_NAMESPACE,
      "svg"
    ) as SVGSVGElement;
    mermaidDimensionsSvg.setAttribute("aria-hidden", "true");
    mermaidDimensionsSvg.setAttribute(
      "data-merman-text-measure-probe",
      "mermaid-dimensions"
    );
    mermaidDimensionsSvg.setAttribute("width", "0");
    mermaidDimensionsSvg.setAttribute("height", "0");
    Object.assign(mermaidDimensionsSvg.style, {
      position: "fixed",
      left: "-10000px",
      top: "-10000px",
      visibility: "hidden",
      overflow: "visible",
    });
    const mermaidDimensionsText = document.createElementNS(
      SVG_NAMESPACE,
      "text"
    ) as SVGTextElement;
    const mermaidDimensionsTspan = document.createElementNS(
      SVG_NAMESPACE,
      "tspan"
    ) as SVGTSpanElement;
    mermaidDimensionsText.appendChild(mermaidDimensionsTspan);
    mermaidDimensionsSvg.appendChild(mermaidDimensionsText);
    document.body.appendChild(mermaidDimensionsSvg);

    return {
      html,
      svg,
      directText,
      tspanText,
      tspan,
      wrappedText,
      formattedTextGroup,
      formattedText,
      mermaidDimensionsSvg,
      mermaidDimensionsText,
      mermaidDimensionsTspan,
    };
  } catch (error) {
    removeTextMeasureProbe(mermaidDimensionsSvg);
    removeTextMeasureProbe(svg);
    removeTextMeasureProbe(html);
    throw error;
  }
}

function disposeTextMeasureProbes(probes: BrowserTextMeasureProbes): void {
  probes.canvasContext = null;
  removeTextMeasureProbe(probes.mermaidDimensionsSvg);
  removeTextMeasureProbe(probes.svg);
  removeTextMeasureProbe(probes.html);
}

function removeTextMeasureProbe(probe: Element | null): void {
  try {
    probe?.remove();
  } catch {
    // Disposal is best-effort for a realm that may already be tearing down.
  }
}

export function renderSvgElement(
  source: string,
  options?: SvgBindingOptions | string
): SVGSVGElement {
  if (typeof document === "undefined") {
    throw new Error("renderSvgElement() requires a browser DOM.");
  }

  return renderSvgElementInDocument(document, source, options);
}

function renderSvgElementInDocument(
  ownerDocument: Document,
  source: string,
  options?: SvgBindingOptions | string
): SVGSVGElement {
  return prepareSvgDomCandidate(ownerDocument, renderSvg(source, options)).root;
}

export function renderSvgToElement(
  target: Element,
  source: string,
  options?: SvgBindingOptions | string
): SVGSVGElement {
  const ownerDocument = target.ownerDocument;
  if (!ownerDocument) {
    throw new Error("renderSvgToElement() requires a target with an owner document.");
  }
  const candidate = prepareSvgDomCandidate(ownerDocument, renderSvg(source, options));
  publishSvgDomCandidate(target, candidate);
  return candidate.root;
}

export function parseJson(source: string, options?: CommonBindingOptions | string): string {
  return callWasm(() => getMerman().parseJson(source, encodeOptions(options)));
}

export function parseObject<T = unknown>(source: string, options?: CommonBindingOptions | string): T {
  return JSON.parse(parseJson(source, options)) as T;
}

export function layoutJson(source: string, options?: SvgBindingOptions | string): string {
  return callWasm(() => getMerman().layoutJson(source, encodeOptions(options)));
}

/**
 * Emits DrawList v1 JSON for an admitted compact diagram (`flowchart`, `sequence`, `class`,
 * `state`, or `er`).
 */
export function drawListJson(source: string, options?: DrawListBindingOptions | string): string {
  return callWasm(() => getMerman().drawListJson(source, encodeDrawListOptions(options)));
}

/** Return DrawListBin v1 bytes for openDrawList(). */
export function drawListBinary(source: string, options?: DrawListBindingOptions | string): Uint8Array {
  return callWasm(() => {
    const wasm = getMerman();
    requireDrawListBinary(wasm, "drawListBinary", "");
    return wasm.drawListBinary(source, encodeDrawListOptions(options));
  });
}

export function drawListBinaryWithTextMeasurer(
  source: string,
  measurer: HostTextMeasurer,
  options?: HostTextMeasurerDrawListBindingOptions | string,
): Uint8Array {
  return callWasm(() => {
    const wasm = getMerman();
    requireDrawListBinary(wasm, "drawListBinaryWithTextMeasurer", "");
    return wasm.drawListBinaryWithTextMeasurer(source, encodeDrawListOptions(options), measurer);
  });
}

export function encodeDrawListOptions(
  options?: DrawListBindingOptions | PreparedSourceDrawListOptions | string,
): string | undefined {
  if (typeof options === "string" || options?.drawList === undefined) {
    return encodeOptions(options);
  }
  const { drawList, ...fields } = options;
  if (fields.draw_list !== undefined) {
    throw new TypeError("drawList and draw_list cannot be used together.");
  }
  if (drawList === null || typeof drawList !== "object" || Array.isArray(drawList)) {
    throw new TypeError("drawList must be an object.");
  }
  const { expandMarkers, ...otherFields } = drawList;
  return encodeJsonInput({
    ...fields,
    draw_list: expandMarkers === undefined ? otherFields : { ...otherFields, expand_markers: expandMarkers },
  }, "options");
}

export function layoutObject<T = unknown>(source: string, options?: SvgBindingOptions | string): T {
  return JSON.parse(layoutJson(source, options)) as T;
}
