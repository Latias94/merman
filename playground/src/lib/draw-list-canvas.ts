/**
 * HTML5 Canvas 2D consumer for Merman DrawListBin v1 (`openDrawList`) and DrawList JSON v1.
 *
 * Adapted from `platforms/web/examples/draw-list-canvas.mjs` for strict TypeScript
 * usage inside the Playground Canvas preview mode.
 */

import type { DrawListView } from "@mermanjs/web";

export const DRAW_LIST_SCHEMA_VERSION = 1;

const GENERIC_FONT_FAMILIES = new Set([
  "serif",
  "sans-serif",
  "monospace",
  "cursive",
  "fantasy",
  "system-ui",
]);

export interface DrawColor {
  readonly red: number;
  readonly green: number;
  readonly blue: number;
  readonly alpha: number;
}

export interface DrawBox {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

export interface DrawTransform {
  readonly columns: readonly [readonly [number, number], readonly [number, number]];
  readonly translation: readonly [number, number];
}

export interface DrawStroke {
  readonly color: DrawColor;
  readonly width: number;
  readonly lineCap?: "butt" | "round" | "square";
  readonly lineJoin?: "bevel" | "miter" | "round";
  readonly dash?: readonly number[] | null;
}

export interface DrawPaint {
  readonly fill?: DrawColor | null;
  readonly stroke?: DrawStroke | null;
}

export interface DrawFontFamily {
  readonly kind?: string;
  readonly name?: string;
}

export interface DrawTextStyle {
  readonly families?: readonly DrawFontFamily[];
  readonly size: number;
  readonly weight?: number | null;
  readonly style?: string;
  readonly fill: DrawColor;
}

export interface DrawEffects {
  readonly transform?: DrawTransform | null;
  readonly opacity?: number | null;
  readonly clip?: DrawBox | null;
}

export interface DrawClipBounds {
  readonly min: readonly [number, number];
  readonly max: readonly [number, number];
}

export interface DrawClipWindow {
  readonly frame: DrawClipBounds;
  readonly cutouts?: readonly DrawClipBounds[];
  readonly circleCutouts?: readonly {
    readonly center: readonly [number, number];
    readonly radius: number;
  }[];
}

export type DrawLocalClip =
  | { readonly kind: "rect"; readonly bounds: DrawBox; readonly radius?: number }
  | { readonly kind: "transformedRect"; readonly bounds: DrawBox; readonly transform: DrawTransform };

export interface BinaryPathCommandsRef {
  readonly view: DrawListView;
  readonly item: number;
}

export type DrawPathCommand =
  | { readonly op: "moveTo"; readonly end: readonly [number, number] }
  | { readonly op: "lineTo"; readonly end: readonly [number, number] }
  | {
      readonly op: "quadTo";
      readonly control: readonly [number, number];
      readonly end: readonly [number, number];
    }
  | {
      readonly op: "cubicTo";
      readonly control1: readonly [number, number];
      readonly control2: readonly [number, number];
      readonly end: readonly [number, number];
    }
  | {
      readonly op: "arcTo";
      readonly radii: readonly [number, number];
      readonly xAxisRotationDeg: number;
      readonly largeArc?: boolean;
      readonly clockwise?: boolean;
      readonly end: readonly [number, number];
    }
  | { readonly op: "close" };

export type DrawPathCommands = BinaryPathCommandsRef | readonly DrawPathCommand[];

export interface DrawPathItem {
  readonly kind?: "path";
  readonly commands?: DrawPathCommands;
  readonly paint?: DrawPaint | null;
  readonly clips?: readonly DrawLocalClip[];
}

export interface DrawTextRun {
  readonly text: string;
  readonly position: readonly [number, number];
  readonly dy?: number;
}

export type DrawItem =
  | { readonly kind: "rect"; readonly bounds: DrawBox; readonly radius?: number; readonly paint?: DrawPaint | null }
  | { readonly kind: "circle"; readonly center: readonly [number, number]; readonly radius: number; readonly paint?: DrawPaint | null }
  | { readonly kind: "ellipse"; readonly center: readonly [number, number]; readonly radii: readonly [number, number]; readonly paint?: DrawPaint | null }
  | { readonly kind: "polygon"; readonly points?: readonly (readonly [number, number])[]; readonly paint?: DrawPaint | null }
  | (DrawPathItem & { readonly kind: "path" })
  | { readonly kind: "windowedPath"; readonly path: DrawPathItem; readonly window: DrawClipWindow }
  | {
      readonly kind: "text";
      readonly text: string;
      readonly position: readonly [number, number];
      readonly dy?: number;
      readonly anchor?: string;
      readonly baseline?: string;
      readonly style: DrawTextStyle;
    }
  | {
      readonly kind: "textRuns";
      readonly runs?: readonly DrawTextRun[];
      readonly textLength?: number | null;
      readonly anchor?: string;
      readonly baseline?: string;
      readonly style: DrawTextStyle;
    };

export interface DrawGroup {
  readonly role?: string;
  readonly effects?: DrawEffects | null;
  readonly items?: readonly DrawItem[];
}

export interface DrawEdgeOverlay {
  readonly clip: number;
  readonly color: DrawColor;
}

export interface DrawSurfaceClip {
  readonly bounds: DrawBox;
  readonly radius?: number;
}

export interface DrawListDocument {
  readonly schemaVersion: number;
  readonly family: string;
  readonly viewport: {
    readonly viewBox: DrawBox;
    readonly width: number;
    readonly height: number;
    readonly canvas?: DrawColor | null;
  };
  readonly markerCount?: number;
  readonly markers?: readonly unknown[];
  readonly groupCount?: number;
  readonly groups?: Iterable<DrawGroup>;
  readonly edgeLayers?: {
    readonly clips?: readonly (DrawSurfaceClip | null)[];
    readonly paths?: readonly (readonly DrawEdgeOverlay[])[];
  };
}

export interface DrawListStreamSource {
  readDrawing(): DrawListDocument;
}

export interface PaintDrawListOptions {
  readonly scale?: number;
  readonly padding?: number;
  readonly resizeCanvas?: boolean;
  readonly clear?: boolean;
  readonly fallbackBackground?: string | null;
  readonly allowUnexpandedMarkers?: boolean;
  readonly createLayerCanvas?: (width: number, height: number) => HTMLCanvasElement | OffscreenCanvas;
  readonly requireIsolatedOpacityLayers?: boolean;
}

export interface PaintDrawListResult {
  readonly schemaVersion: number;
  readonly family: string;
  readonly width: number;
  readonly height: number;
  readonly viewBox: DrawBox;
  readonly groupCount: number;
  readonly itemCount: number;
  readonly markerCount: number;
}

export interface PayloadComparison {
  readonly mdlbBytes: number;
  readonly svgBytes: number | null;
  readonly deltaPercent: number | null;
}

export function computePayloadComparison(
  mdlbBytes: number,
  svgBytes: number | null,
): PayloadComparison {
  if (svgBytes === null || !Number.isFinite(svgBytes) || svgBytes <= 0) {
    return { mdlbBytes, svgBytes: null, deltaPercent: null };
  }
  const deltaPercent = Math.round(((mdlbBytes - svgBytes) / svgBytes) * 100);
  return { mdlbBytes, svgBytes, deltaPercent };
}

export function formatByteSize(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "0 B";
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  const kb = bytes / 1024;
  return `${kb >= 100 ? Math.round(kb) : kb.toFixed(1)} KB`;
}

export function formatDrawColor(color: DrawColor): string {
  const r = Math.round(clamp(color.red, 0, 255));
  const g = Math.round(clamp(color.green, 0, 255));
  const b = Math.round(clamp(color.blue, 0, 255));
  const a = clamp(color.alpha, 0, 1);
  return a >= 1 ? `rgb(${r}, ${g}, ${b})` : `rgba(${r}, ${g}, ${b}, ${a})`;
}

export function formatDrawFont(style: DrawTextStyle): string {
  const fontStyle = style.style && style.style !== "normal" ? `${style.style} ` : "";
  const fontWeight = style.weight != null && style.weight !== 400 ? `${style.weight} ` : "";
  const fontSize = `${Number.isFinite(style.size) && style.size > 0 ? style.size : 14}px`;
  const families = Array.isArray(style.families) && style.families.length > 0
    ? style.families.map(formatFontFamily).join(", ")
    : "sans-serif";
  return `${fontStyle}${fontWeight}${fontSize} ${families}`;
}

function formatFontFamily(family: DrawFontFamily | undefined): string {
  if (!family || typeof family !== "object") {
    return "sans-serif";
  }
  const name = String(family.name ?? "").trim();
  if (!name) {
    return "sans-serif";
  }
  if (family.kind === "generic" || GENERIC_FONT_FAMILIES.has(name.toLowerCase())) {
    return name;
  }
  const escaped = name.replace(/\\/g, "\\\\").replace(/"/g, '\\"');
  return `"${escaped}"`;
}

type Canvas2DContext = CanvasRenderingContext2D | OffscreenCanvasRenderingContext2D;

function isStreamSource(input: unknown): input is DrawListStreamSource {
  return typeof input === "object" && input !== null && typeof (input as DrawListStreamSource).readDrawing === "function";
}

function isBinaryCommandsRef(commands: DrawPathCommands): commands is BinaryPathCommandsRef {
  return !Array.isArray(commands) && typeof (commands as BinaryPathCommandsRef).view === "object";
}

export function paintDrawListToCanvas(
  ctx: Canvas2DContext,
  drawListOrSource: DrawListView | DrawListStreamSource | DrawListDocument | string,
  options: PaintDrawListOptions = {},
): PaintDrawListResult {
  const input: unknown = typeof drawListOrSource === "string"
    ? JSON.parse(drawListOrSource)
    : drawListOrSource;
  const drawList = (isStreamSource(input) ? input.readDrawing() : input) as DrawListDocument | null;

  if (!drawList || drawList.schemaVersion !== DRAW_LIST_SCHEMA_VERSION) {
    throw new Error(
      `Unsupported DrawList schemaVersion ${drawList?.schemaVersion}; expected ${DRAW_LIST_SCHEMA_VERSION}`,
    );
  }
  const markerCount = drawList.markerCount ?? drawList.markers?.length ?? 0;
  if (!options.allowUnexpandedMarkers && markerCount > 0) {
    throw new Error(
      `DrawList contains ${markerCount} unexpanded marker definition(s); ` +
      "pass { draw_list: { expand_markers: true } } to expand markers into plain paths.",
    );
  }

  const viewport = drawList.viewport;
  const viewBox = viewport.viewBox;
  const scale = Number.isFinite(options.scale) && (options.scale ?? 0) > 0 ? options.scale! : 1;
  const padding = Number.isFinite(options.padding) && (options.padding ?? -1) >= 0 ? options.padding! : 0;

  const logicalWidth = Math.max(1, viewport.width + padding * 2);
  const logicalHeight = Math.max(1, viewport.height + padding * 2);
  const pixelWidth = Math.max(1, Math.ceil(logicalWidth * scale));
  const pixelHeight = Math.max(1, Math.ceil(logicalHeight * scale));

  if (options.resizeCanvas !== false && ctx.canvas) {
    ctx.canvas.width = pixelWidth;
    ctx.canvas.height = pixelHeight;
    if ("style" in ctx.canvas && ctx.canvas.style) {
      ctx.canvas.style.width = `${logicalWidth}px`;
      ctx.canvas.style.height = `${logicalHeight}px`;
    }
  }

  ctx.save();
  try {
    if (options.clear !== false) {
      ctx.setTransform(1, 0, 0, 1, 0, 0);
      ctx.clearRect(0, 0, pixelWidth, pixelHeight);
    }

    if (options.fallbackBackground && !viewport.canvas) {
      ctx.setTransform(scale, 0, 0, scale, 0, 0);
      ctx.fillStyle = options.fallbackBackground;
      ctx.fillRect(0, 0, logicalWidth, logicalHeight);
    }

    const scaleX = viewBox.width > 0 ? (viewport.width / viewBox.width) * scale : scale;
    const scaleY = viewBox.height > 0 ? (viewport.height / viewBox.height) * scale : scale;
    const baseTransform: readonly [number, number, number, number, number, number] = [
      scaleX,
      0,
      0,
      scaleY,
      padding * scale - viewBox.x * scaleX,
      padding * scale - viewBox.y * scaleY,
    ];
    ctx.setTransform(...baseTransform);

    if (viewport.canvas) {
      ctx.fillStyle = formatDrawColor(viewport.canvas);
      ctx.fillRect(viewBox.x, viewBox.y, viewBox.width, viewBox.height);
    }

    const edgeLayers = drawList.edgeLayers ?? { clips: [], paths: [] };
    const edgeRows = Array.isArray(edgeLayers.paths) ? edgeLayers.paths : [];
    const edgeClips = Array.isArray(edgeLayers.clips) ? edgeLayers.clips : [];
    let edgeRowCursor = 0;
    let itemCount = 0;
    let observedGroups = 0;

    for (const group of drawList.groups ?? []) {
      observedGroups += 1;
      const groupOpacity =
        group.effects?.opacity != null && Number.isFinite(group.effects.opacity)
          ? clamp(group.effects.opacity, 0, 1)
          : 1;
      if (groupOpacity <= 0) {
        if (group.role === "edge" && edgeRows.length > 0) {
          edgeRowCursor += (group.items ?? []).length;
        }
        continue;
      }

      const layer =
        groupOpacity < 1
          ? createIsolatedLayer(ctx, pixelWidth, pixelHeight, options)
          : null;
      const paintCtx = layer ? layer.ctx : ctx;
      paintCtx.save();
      try {
        if (layer) {
          paintCtx.setTransform(1, 0, 0, 1, 0, 0);
          paintCtx.clearRect(0, 0, layer.width, layer.height);
          paintCtx.setTransform(...baseTransform);
          applyGroupEffects(paintCtx, group.effects, false);
        } else {
          applyGroupEffects(paintCtx, group.effects, true);
        }
        for (const item of group.items ?? []) {
          itemCount += 1;
          paintDrawItem(paintCtx, item);

          if (group.role === "edge" && edgeRows.length > 0 && edgeRowCursor < edgeRows.length) {
            const overlayRow = edgeRows[edgeRowCursor++];
            const basePath = item.kind === "windowedPath"
              ? item.path
              : (item.kind === "path" ? item : null);
            const windowClip = item.kind === "windowedPath" ? item.window : null;
            if (basePath && Array.isArray(overlayRow) && overlayRow.length > 0) {
              for (const edgeOverlay of overlayRow) {
                const surfaceClip = edgeClips[edgeOverlay.clip];
                if (!surfaceClip) {
                  continue;
                }
                paintCtx.save();
                try {
                  paintCtx.beginPath();
                  traceRoundedRect(
                    paintCtx,
                    surfaceClip.bounds.x,
                    surfaceClip.bounds.y,
                    surfaceClip.bounds.width,
                    surfaceClip.bounds.height,
                    surfaceClip.radius ?? 0,
                  );
                  paintCtx.clip();
                  const overlayPath: DrawPathItem = {
                    ...basePath,
                    paint: {
                      ...basePath.paint,
                      stroke: basePath.paint?.stroke
                        ? { ...basePath.paint.stroke, color: edgeOverlay.color }
                        : null,
                    },
                  };
                  if (windowClip) {
                    paintWindowedPath(paintCtx, overlayPath, windowClip);
                  } else {
                    paintPath(paintCtx, overlayPath);
                  }
                } finally {
                  paintCtx.restore();
                }
              }
            }
          }
        }
      } finally {
        paintCtx.restore();
      }

      if (layer) {
        ctx.save();
        try {
          ctx.setTransform(1, 0, 0, 1, 0, 0);
          ctx.globalAlpha *= groupOpacity;
          ctx.drawImage(layer.canvas, 0, 0);
        } finally {
          ctx.restore();
        }
      }
    }

    return {
      schemaVersion: drawList.schemaVersion,
      family: drawList.family,
      width: logicalWidth,
      height: logicalHeight,
      viewBox,
      groupCount: drawList.groupCount ?? observedGroups,
      itemCount,
      markerCount,
    };
  } finally {
    ctx.restore();
  }
}

function createIsolatedLayer(
  ctx: Canvas2DContext,
  pixelWidth: number,
  pixelHeight: number,
  options: PaintDrawListOptions,
): { canvas: HTMLCanvasElement | OffscreenCanvas; ctx: Canvas2DContext; width: number; height: number } | null {
  const customFactory = options.createLayerCanvas;
  const requireLayer = Boolean(options.requireIsolatedOpacityLayers || typeof customFactory === "function");
  const canvasWidth = ctx.canvas?.width;
  const canvasHeight = ctx.canvas?.height;
  const layerWidth =
    options.resizeCanvas === false && typeof canvasWidth === "number" && Number.isFinite(canvasWidth) && canvasWidth > 0
      ? Math.ceil(canvasWidth)
      : pixelWidth;
  const layerHeight =
    options.resizeCanvas === false && typeof canvasHeight === "number" && Number.isFinite(canvasHeight) && canvasHeight > 0
      ? Math.ceil(canvasHeight)
      : pixelHeight;

  if (typeof ctx.drawImage !== "function") {
    if (requireLayer) {
      throw new Error("Isolated opacity layer requires ctx.drawImage support");
    }
    return null;
  }
  let canvas: HTMLCanvasElement | OffscreenCanvas | null = null;
  if (typeof customFactory === "function") {
    canvas = customFactory(layerWidth, layerHeight);
  } else if (typeof OffscreenCanvas !== "undefined") {
    canvas = new OffscreenCanvas(layerWidth, layerHeight);
  } else if ("ownerDocument" in ctx.canvas && typeof ctx.canvas.ownerDocument?.createElement === "function") {
    const element = ctx.canvas.ownerDocument.createElement("canvas");
    element.width = layerWidth;
    element.height = layerHeight;
    canvas = element;
  }
  if (!canvas || typeof canvas.getContext !== "function") {
    if (requireLayer) {
      throw new Error("Failed to create an isolated offscreen canvas for translucent group compositing");
    }
    return null;
  }
  const layerCtx = canvas.getContext("2d") as Canvas2DContext | null;
  if (!layerCtx) {
    if (requireLayer) {
      throw new Error("Failed to acquire a 2D context for isolated group opacity compositing");
    }
    return null;
  }
  if (canvas.width !== layerWidth) {
    canvas.width = layerWidth;
  }
  if (canvas.height !== layerHeight) {
    canvas.height = layerHeight;
  }
  return { canvas, ctx: layerCtx, width: layerWidth, height: layerHeight };
}

function applyGroupEffects(
  ctx: Canvas2DContext,
  effects: DrawEffects | null | undefined,
  applyOpacity = true,
): void {
  if (!effects) {
    return;
  }
  if (applyOpacity && effects.opacity != null && Number.isFinite(effects.opacity)) {
    ctx.globalAlpha *= clamp(effects.opacity, 0, 1);
  }
  if (effects.transform) {
    const [colX, colY] = effects.transform.columns;
    const [tx, ty] = effects.transform.translation;
    ctx.transform(colX[0], colX[1], colY[0], colY[1], tx, ty);
  }
  if (effects.clip) {
    ctx.beginPath();
    ctx.rect(effects.clip.x, effects.clip.y, effects.clip.width, effects.clip.height);
    ctx.clip();
  }
}

function paintDrawItem(ctx: Canvas2DContext, item: DrawItem): void {
  switch (item.kind) {
    case "rect": {
      ctx.beginPath();
      traceRoundedRect(
        ctx,
        item.bounds.x,
        item.bounds.y,
        item.bounds.width,
        item.bounds.height,
        item.radius ?? 0,
      );
      applyPaint(ctx, item.paint);
      return;
    }
    case "circle": {
      ctx.beginPath();
      ctx.arc(item.center[0], item.center[1], item.radius, 0, Math.PI * 2);
      applyPaint(ctx, item.paint);
      return;
    }
    case "ellipse": {
      ctx.beginPath();
      ctx.ellipse(
        item.center[0],
        item.center[1],
        item.radii[0],
        item.radii[1],
        0,
        0,
        Math.PI * 2,
      );
      applyPaint(ctx, item.paint);
      return;
    }
    case "polygon": {
      const points = item.points ?? [];
      if (points.length === 0) {
        return;
      }
      ctx.beginPath();
      ctx.moveTo(points[0]![0], points[0]![1]);
      for (let i = 1; i < points.length; i += 1) {
        ctx.lineTo(points[i]![0], points[i]![1]);
      }
      ctx.closePath();
      applyPaint(ctx, item.paint);
      return;
    }
    case "path": {
      paintPath(ctx, item);
      return;
    }
    case "windowedPath": {
      paintWindowedPath(ctx, item.path, item.window);
      return;
    }
    case "text": {
      paintText(ctx, item);
      return;
    }
    case "textRuns": {
      paintTextRuns(ctx, item);
      return;
    }
  }
}

function paintWindowedPath(
  ctx: Canvas2DContext,
  path: DrawPathItem,
  windowClip: DrawClipWindow,
): void {
  ctx.save();
  try {
    const cutouts = windowClip.cutouts ?? [];
    const circleCutouts = windowClip.circleCutouts ?? [];
    const frame = windowClip.frame;
    ctx.beginPath();
    ctx.rect(
      frame.min[0],
      frame.min[1],
      frame.max[0] - frame.min[0],
      frame.max[1] - frame.min[1],
    );
    for (const cutout of cutouts) {
      ctx.rect(
        cutout.min[0],
        cutout.min[1],
        cutout.max[0] - cutout.min[0],
        cutout.max[1] - cutout.min[1],
      );
    }
    for (const circle of circleCutouts) {
      const cx = circle.center[0];
      const cy = circle.center[1];
      const r = circle.radius;
      if (r > 0) {
        ctx.moveTo(cx + r, cy);
        ctx.arc(cx, cy, r, 0, Math.PI * 2);
      }
    }
    ctx.clip("evenodd");
    paintPath(ctx, path);
  } finally {
    ctx.restore();
  }
}

function paintPath(ctx: Canvas2DContext, path: DrawPathItem): void {
  const clips = Array.isArray(path.clips) ? path.clips : [];
  if (clips.length === 0) {
    ctx.beginPath();
    traceCommands(ctx, path.commands ?? []);
    applyPaint(ctx, path.paint);
    return;
  }

  ctx.save();
  try {
    for (const clip of clips) {
      applyLocalClip(ctx, clip);
    }
    ctx.beginPath();
    traceCommands(ctx, path.commands ?? []);
    applyPaint(ctx, path.paint);
  } finally {
    ctx.restore();
  }
}

function applyLocalClip(ctx: Canvas2DContext, clip: DrawLocalClip): void {
  ctx.beginPath();
  if (clip.kind === "rect") {
    traceRoundedRect(
      ctx,
      clip.bounds.x,
      clip.bounds.y,
      clip.bounds.width,
      clip.bounds.height,
      clip.radius ?? 0,
    );
  } else {
    const { x, y, width, height } = clip.bounds;
    const [colX, colY] = clip.transform.columns;
    const [tx, ty] = clip.transform.translation;
    const mapPoint = (px: number, py: number): readonly [number, number] => [
      colX[0] * px + colY[0] * py + tx,
      colX[1] * px + colY[1] * py + ty,
    ];
    const p0 = mapPoint(x, y);
    const p1 = mapPoint(x + width, y);
    const p2 = mapPoint(x + width, y + height);
    const p3 = mapPoint(x, y + height);
    ctx.moveTo(p0[0], p0[1]);
    ctx.lineTo(p1[0], p1[1]);
    ctx.lineTo(p2[0], p2[1]);
    ctx.lineTo(p3[0], p3[1]);
    ctx.closePath();
  }
  ctx.clip();
}

function traceBinaryCommands(ctx: Canvas2DContext, { view, item }: BinaryPathCommandsRef): void {
  const number = (offset: number) => view.data.getFloat64(offset, true);
  let x = 0;
  let y = 0;
  let startX = 0;
  let startY = 0;
  view.forEachPathCommand(item, (op, flags, offset, arity) => {
    if (op === 5) {
      ctx.closePath();
      x = startX;
      y = startY;
      return;
    }
    const endX = number(offset + (arity - 2) * 8);
    const endY = number(offset + (arity - 1) * 8);
    switch (op) {
      case 0:
        ctx.moveTo(endX, endY);
        startX = endX;
        startY = endY;
        break;
      case 1:
        ctx.lineTo(endX, endY);
        break;
      case 2:
        ctx.quadraticCurveTo(number(offset), number(offset + 8), endX, endY);
        break;
      case 3:
        ctx.bezierCurveTo(
          number(offset),
          number(offset + 8),
          number(offset + 16),
          number(offset + 24),
          endX,
          endY,
        );
        break;
      case 4:
        traceSvgArc(
          ctx,
          x,
          y,
          number(offset),
          number(offset + 8),
          number(offset + 16),
          Boolean(flags & 1),
          Boolean(flags & 2),
          endX,
          endY,
        );
        break;
    }
    x = endX;
    y = endY;
  });
}

function traceCommands(ctx: Canvas2DContext, commands: DrawPathCommands): void {
  if (isBinaryCommandsRef(commands)) {
    traceBinaryCommands(ctx, commands);
    return;
  }
  let curX = 0;
  let curY = 0;
  let startX = 0;
  let startY = 0;

  for (const cmd of commands) {
    switch (cmd.op) {
      case "moveTo":
        curX = cmd.end[0];
        curY = cmd.end[1];
        startX = curX;
        startY = curY;
        ctx.moveTo(curX, curY);
        break;
      case "lineTo":
        curX = cmd.end[0];
        curY = cmd.end[1];
        ctx.lineTo(curX, curY);
        break;
      case "quadTo":
        ctx.quadraticCurveTo(cmd.control[0], cmd.control[1], cmd.end[0], cmd.end[1]);
        curX = cmd.end[0];
        curY = cmd.end[1];
        break;
      case "cubicTo":
        ctx.bezierCurveTo(
          cmd.control1[0],
          cmd.control1[1],
          cmd.control2[0],
          cmd.control2[1],
          cmd.end[0],
          cmd.end[1],
        );
        curX = cmd.end[0];
        curY = cmd.end[1];
        break;
      case "arcTo":
        traceSvgArc(
          ctx,
          curX,
          curY,
          cmd.radii[0],
          cmd.radii[1],
          cmd.xAxisRotationDeg,
          Boolean(cmd.largeArc),
          Boolean(cmd.clockwise),
          cmd.end[0],
          cmd.end[1],
        );
        curX = cmd.end[0];
        curY = cmd.end[1];
        break;
      case "close":
        ctx.closePath();
        curX = startX;
        curY = startY;
        break;
    }
  }
}

function traceSvgArc(
  ctx: Canvas2DContext,
  x1: number,
  y1: number,
  rawRx: number,
  rawRy: number,
  xAxisRotationDeg: number,
  largeArc: boolean,
  sweep: boolean,
  x2: number,
  y2: number,
): void {
  if (x1 === x2 && y1 === y2) {
    return;
  }
  let rx = Math.abs(rawRx);
  let ry = Math.abs(rawRy);
  if (rx === 0 || ry === 0) {
    ctx.lineTo(x2, y2);
    return;
  }

  const phi = (xAxisRotationDeg * Math.PI) / 180;
  const cosPhi = Math.cos(phi);
  const sinPhi = Math.sin(phi);

  const dx2 = (x1 - x2) / 2;
  const dy2 = (y1 - y2) / 2;
  const x1p = cosPhi * dx2 + sinPhi * dy2;
  const y1p = -sinPhi * dx2 + cosPhi * dy2;

  const rxSq = rx * rx;
  const rySq = ry * ry;
  const x1pSq = x1p * x1p;
  const y1pSq = y1p * y1p;

  const lambda = x1pSq / rxSq + y1pSq / rySq;
  if (lambda > 1) {
    const scale = Math.sqrt(lambda);
    rx *= scale;
    ry *= scale;
  }

  const rx2 = rx * rx;
  const ry2 = ry * ry;
  const num = Math.max(0, rx2 * ry2 - rx2 * y1pSq - ry2 * x1pSq);
  const den = rx2 * y1pSq + ry2 * x1pSq;
  const factor = den === 0 ? 0 : Math.sqrt(num / den) * (largeArc === sweep ? -1 : 1);

  const cxp = factor * ((rx * y1p) / ry);
  const cyp = factor * (-(ry * x1p) / rx);

  const cx = cosPhi * cxp - sinPhi * cyp + (x1 + x2) / 2;
  const cy = sinPhi * cxp + cosPhi * cyp + (y1 + y2) / 2;

  const ux = (x1p - cxp) / rx;
  const uy = (y1p - cyp) / ry;
  const vx = (-x1p - cxp) / rx;
  const vy = (-y1p - cyp) / ry;

  const theta1 = vectorAngle(1, 0, ux, uy);
  let dtheta = vectorAngle(ux, uy, vx, vy);
  if (!sweep && dtheta > 0) {
    dtheta -= Math.PI * 2;
  } else if (sweep && dtheta < 0) {
    dtheta += Math.PI * 2;
  }

  ctx.ellipse(cx, cy, rx, ry, phi, theta1, theta1 + dtheta, !sweep);
}

function vectorAngle(ux: number, uy: number, vx: number, vy: number): number {
  const dot = ux * vx + uy * vy;
  const len = Math.hypot(ux, uy) * Math.hypot(vx, vy);
  if (len === 0) {
    return 0;
  }
  const angle = Math.acos(clamp(dot / len, -1, 1));
  return ux * vy - uy * vx < 0 ? -angle : angle;
}

function traceRoundedRect(
  ctx: Canvas2DContext,
  x: number,
  y: number,
  width: number,
  height: number,
  rawRadius: number,
): void {
  const radius = Math.max(0, Math.min(rawRadius || 0, Math.abs(width) / 2, Math.abs(height) / 2));
  if (radius <= 0) {
    ctx.rect(x, y, width, height);
    return;
  }
  ctx.moveTo(x + radius, y);
  ctx.lineTo(x + width - radius, y);
  ctx.quadraticCurveTo(x + width, y, x + width, y + radius);
  ctx.lineTo(x + width, y + height - radius);
  ctx.quadraticCurveTo(x + width, y + height, x + width - radius, y + height);
  ctx.lineTo(x + radius, y + height);
  ctx.quadraticCurveTo(x, y + height, x, y + height - radius);
  ctx.lineTo(x, y + radius);
  ctx.quadraticCurveTo(x, y, x + radius, y);
  ctx.closePath();
}

function applyPaint(ctx: Canvas2DContext, paint: DrawPaint | null | undefined): void {
  if (!paint) {
    return;
  }
  if (paint.fill) {
    ctx.fillStyle = formatDrawColor(paint.fill);
    ctx.fill();
  }
  if (paint.stroke && paint.stroke.width > 0) {
    ctx.strokeStyle = formatDrawColor(paint.stroke.color);
    ctx.lineWidth = paint.stroke.width;
    ctx.lineCap = paint.stroke.lineCap ?? "butt";
    ctx.lineJoin = paint.stroke.lineJoin ?? "miter";
    ctx.setLineDash(paint.stroke.dash ? [...paint.stroke.dash] : []);
    ctx.stroke();
  }
}

function applyTextStyle(
  ctx: Canvas2DContext,
  style: DrawTextStyle,
  anchor?: string,
  baseline?: string,
): void {
  ctx.font = formatDrawFont(style);
  ctx.fillStyle = formatDrawColor(style.fill);
  ctx.textAlign = anchor === "middle" ? "center" : (anchor === "end" ? "right" : "left");
  ctx.textBaseline = baseline === "alphabetic" ? "alphabetic" : "middle";
}

function paintText(
  ctx: Canvas2DContext,
  item: Extract<DrawItem, { kind: "text" }>,
): void {
  ctx.save();
  try {
    applyTextStyle(ctx, item.style, item.anchor, item.baseline);
    ctx.fillText(item.text, item.position[0], item.position[1] + (item.dy ?? 0));
  } finally {
    ctx.restore();
  }
}

function paintTextRuns(
  ctx: Canvas2DContext,
  item: Extract<DrawItem, { kind: "textRuns" }>,
): void {
  const runs = item.runs ?? [];
  if (runs.length === 0) {
    return;
  }
  ctx.save();
  try {
    applyTextStyle(ctx, item.style, item.anchor, item.baseline);
    const targetLength = item.textLength != null && Number.isFinite(item.textLength) && item.textLength > 0
      ? item.textLength
      : undefined;
    let sharedScaleX: number | null = null;
    if (targetLength !== undefined && typeof ctx.measureText === "function") {
      let totalMeasured = 0;
      for (const run of runs) {
        const width = ctx.measureText(run.text)?.width;
        if (Number.isFinite(width) && width > 0) {
          totalMeasured += width;
        }
      }
      if (totalMeasured > 0) {
        sharedScaleX = targetLength / totalMeasured;
      }
    }
    for (const run of runs) {
      const x = run.position[0];
      const y = run.position[1] + (run.dy ?? 0);
      if (sharedScaleX !== null) {
        ctx.save();
        try {
          ctx.transform(sharedScaleX, 0, 0, 1, x, y);
          ctx.fillText(run.text, 0, 0);
        } finally {
          ctx.restore();
        }
        continue;
      }
      ctx.fillText(run.text, x, y);
    }
  } finally {
    ctx.restore();
  }
}

function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, Number.isFinite(value) ? value : min));
}
