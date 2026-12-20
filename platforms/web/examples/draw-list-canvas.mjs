/**
 * Minimal, dependency-free HTML5 Canvas 2D consumer for DrawListBin v1 and DrawList JSON v1.
 *
 * Pass `openDrawList(drawListBinary(source, options))` or `drawListJson(source, options)`
 * using `{ draw_list: { expand_markers: true } }` so every arrowhead, UML/ER
 * marker, and RaTeX math expression arrives as plain vector paths with resolved
 * paints, transforms, clips, and text runs.
 */

export const DRAW_LIST_SCHEMA_VERSION = 1;

const GENERIC_FONT_FAMILIES = new Set([
  "serif",
  "sans-serif",
  "monospace",
  "cursive",
  "fantasy",
  "system-ui",
]);

/**
 * Format a DrawColor (`red`/`green`/`blue` in `0..=255`, `alpha` in `0..=1`)
 * into a CSS `rgba(...)` string for Canvas 2D fill/stroke styles.
 */
export function formatDrawColor(color) {
  const r = Math.round(clamp(color.red, 0, 255));
  const g = Math.round(clamp(color.green, 0, 255));
  const b = Math.round(clamp(color.blue, 0, 255));
  const a = clamp(color.alpha, 0, 1);
  return a >= 1 ? `rgb(${r}, ${g}, ${b})` : `rgba(${r}, ${g}, ${b}, ${a})`;
}

/**
 * Format a `DrawTextStyle` into a Canvas 2D `ctx.font` string.
 */
export function formatDrawFont(style) {
  const fontStyle = style.style && style.style !== "normal" ? `${style.style} ` : "";
  const fontWeight = style.weight != null && style.weight !== 400 ? `${style.weight} ` : "";
  const fontSize = `${Number.isFinite(style.size) && style.size > 0 ? style.size : 14}px`;
  const families = Array.isArray(style.families) && style.families.length > 0
    ? style.families.map(formatFontFamily).join(", ")
    : "sans-serif";
  return `${fontStyle}${fontWeight}${fontSize} ${families}`;
}

function formatFontFamily(family) {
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

function formatRequestFont(request) {
  const style = request.font_style && request.font_style !== "normal" ? `${request.font_style} ` : "";
  const weight = request.font_weight && request.font_weight !== "normal" && request.font_weight !== "400"
    ? `${request.font_weight} `
    : "";
  const size = `${Number.isFinite(request.font_size) && request.font_size > 0 ? request.font_size : 14}px`;
  const family = request.font_family && request.font_family.trim()
    ? request.font_family.trim()
    : "sans-serif";
  return `${style}${weight}${size} ${family}`;
}

/**
 * Create a pure Canvas 2D `HostTextMeasurer` for `drawListJsonWithTextMeasurer`
 * (no DOM or SVG probes required; also works with `OffscreenCanvas`).
 *
 * @param {CanvasRenderingContext2D | OffscreenCanvasRenderingContext2D} ctx
 */
export function createCanvasTextMeasurer(ctx) {
  return function measureCanvasText(request) {
    if (!request || typeof request.text !== "string") {
      return { handled: false };
    }

    const lineHeight = Number.isFinite(request.line_height) && request.line_height > 0
      ? request.line_height
      : (Number.isFinite(request.font_size) && request.font_size > 0 ? request.font_size * 1.2 : 16);

    if (!request.text) {
      switch (request.operation) {
        case "measure":
        case "wrapped":
        case "mermaid-calculate-text-dimensions":
          return { kind: "metrics", width: 0, height: lineHeight, line_count: 1 };
        case "wrapped-with-raw-width":
          return { kind: "wrapped-with-raw-width", width: 0, height: lineHeight, line_count: 1, raw_width: 0 };
        case "bbox-x":
        case "bbox-x-with-ascii-overhang":
        case "title-bbox-x":
          return { kind: "horizontal-extents", bbox_left: 0, bbox_right: 0 };
        case "computed-length":
        case "simple-bbox-width":
        case "raw-bbox-width":
        case "tspan-bbox-width":
        case "wrap-probe-bbox-width":
        case "bounding-client-rect-width":
        case "canvas-measure-text-width":
        case "raw-bbox-y-offset":
        case "create-text-bbox-y-offset":
        case "raw-middle-bbox-y-offset":
        case "create-text-middle-bbox-y-offset":
        case "raw-hanging-bbox-y-offset":
          return { kind: "length", length: 0 };
        case "tspan-bbox-height":
        case "simple-bbox-height":
        case "raw-bbox-height":
        case "html-line-height":
          return { kind: "length", length: lineHeight };
        default:
          return { handled: false };
      }
    }

    ctx.save();
    try {
      ctx.font = formatRequestFont(request);
      ctx.textBaseline = "alphabetic";
      ctx.textAlign = "left";

      const measureLineWidth = (line) => {
        const metrics = ctx.measureText(line);
        const advance = Number.isFinite(metrics.width) ? metrics.width : 0;
        const extraSpacing =
          (Number.isFinite(request.letter_spacing) ? request.letter_spacing * Math.max(0, line.length - 1) : 0) +
          (Number.isFinite(request.word_spacing) ? request.word_spacing * ((line.match(/ /g) || []).length) : 0);
        return Math.max(0, advance + extraSpacing);
      };

      const measureWrapped = () => {
        const lines = wrapLines(request.text, request.has_max_width ? request.max_width : null, measureLineWidth);
        let maxLineWidth = 0;
        for (const line of lines) {
          maxLineWidth = Math.max(maxLineWidth, measureLineWidth(line));
        }
        return {
          width: maxLineWidth,
          height: lines.length * lineHeight,
          line_count: lines.length,
        };
      };

      const measureBoxAscentDescent = () => {
        const metrics = ctx.measureText(request.text);
        const fontSize = Number.isFinite(request.font_size) && request.font_size > 0 ? request.font_size : 14;
        const ascent = Number.isFinite(metrics.fontBoundingBoxAscent) && metrics.fontBoundingBoxAscent > 0
          ? metrics.fontBoundingBoxAscent
          : (Number.isFinite(metrics.actualBoundingBoxAscent) && metrics.actualBoundingBoxAscent > 0
            ? metrics.actualBoundingBoxAscent
            : fontSize * 0.8);
        const descent = Number.isFinite(metrics.fontBoundingBoxDescent) && metrics.fontBoundingBoxDescent >= 0
          ? metrics.fontBoundingBoxDescent
          : (Number.isFinite(metrics.actualBoundingBoxDescent) && metrics.actualBoundingBoxDescent >= 0
            ? metrics.actualBoundingBoxDescent
            : fontSize * 0.2);
        return { fontSize, ascent, descent };
      };

      switch (request.operation) {
        case "measure":
        case "wrapped":
        case "mermaid-calculate-text-dimensions": {
          const wrapped = measureWrapped();
          return { kind: "metrics", ...wrapped };
        }
        case "wrapped-with-raw-width": {
          const wrapped = measureWrapped();
          return {
            kind: "wrapped-with-raw-width",
            ...wrapped,
            raw_width: measureLineWidth(request.text),
          };
        }
        case "computed-length":
        case "simple-bbox-width":
        case "raw-bbox-width":
        case "tspan-bbox-width":
        case "wrap-probe-bbox-width":
        case "bounding-client-rect-width":
        case "canvas-measure-text-width":
          return { kind: "length", length: measureLineWidth(request.text) };
        case "bbox-x":
        case "bbox-x-with-ascii-overhang":
        case "title-bbox-x": {
          const width = measureLineWidth(request.text);
          return {
            kind: "horizontal-extents",
            bbox_left: width / 2,
            bbox_right: width / 2,
          };
        }
        case "tspan-bbox-height":
        case "simple-bbox-height":
        case "raw-bbox-height":
        case "html-line-height": {
          const { ascent, descent } = measureBoxAscentDescent();
          return { kind: "length", length: Math.max(lineHeight, ascent + descent) };
        }
        case "raw-bbox-y-offset": {
          const { ascent } = measureBoxAscentDescent();
          return { kind: "length", length: -ascent };
        }
        case "create-text-bbox-y-offset": {
          // Matches Mermaid createText tspan baseline at y=-0.1em + dy=1.1em (= +1em).
          const { fontSize, ascent } = measureBoxAscentDescent();
          return { kind: "length", length: fontSize - ascent };
        }
        case "raw-middle-bbox-y-offset": {
          const { ascent, descent } = measureBoxAscentDescent();
          return { kind: "length", length: -(ascent + descent) / 2 };
        }
        case "create-text-middle-bbox-y-offset": {
          const { fontSize, ascent, descent } = measureBoxAscentDescent();
          return { kind: "length", length: fontSize - (ascent + descent) / 2 };
        }
        case "raw-hanging-bbox-y-offset":
          return { kind: "length", length: 0 };
        default:
          return { handled: false };
      }
    } finally {
      ctx.restore();
    }
  };
}

function wrapLines(text, maxWidth, measureLineWidth) {
  const paragraphs = text.split(/\r?\n/);
  if (!Number.isFinite(maxWidth) || maxWidth <= 0) {
    return paragraphs;
  }
  const lines = [];
  for (const paragraph of paragraphs) {
    if (!paragraph) {
      lines.push("");
      continue;
    }
    const words = paragraph.split(/\s+/).filter(Boolean);
    if (words.length <= 1) {
      lines.push(paragraph);
      continue;
    }
    let current = words[0];
    for (let i = 1; i < words.length; i += 1) {
      const candidate = `${current} ${words[i]}`;
      if (measureLineWidth(candidate) <= maxWidth) {
        current = candidate;
      } else {
        lines.push(current);
        current = words[i];
      }
    }
    lines.push(current);
  }
  return lines.length > 0 ? lines : [""];
}

/**
 * Paint a Merman DrawList v1 object (or JSON string) directly onto an HTML5
 * Canvas 2D context.
 *
 * @param {CanvasRenderingContext2D | OffscreenCanvasRenderingContext2D} ctx
 * @param {object | string} drawListOrJson
 * @param {{
 *   scale?: number,
 *   padding?: number,
 *   resizeCanvas?: boolean,
 *   clear?: boolean,
 *   fallbackBackground?: string | null,
 *   allowUnexpandedMarkers?: boolean,
 * }} [options]
 */
export function paintDrawListToCanvas(ctx, drawListOrJson, options = {}) {
  const input = typeof drawListOrJson === "string" ? JSON.parse(drawListOrJson) : drawListOrJson;
  const drawList = input?.readDrawing ? input.readDrawing() : input;

  if (!drawList || drawList.schemaVersion !== DRAW_LIST_SCHEMA_VERSION) {
    throw new Error(
      `Unsupported DrawList schemaVersion ${drawList?.schemaVersion}; expected ${DRAW_LIST_SCHEMA_VERSION}`
    );
  }
  const markerCount = drawList.markerCount ?? drawList.markers?.length ?? 0;
  if (!options.allowUnexpandedMarkers && markerCount > 0) {
    throw new Error(
      `DrawList contains ${markerCount} unexpanded marker definition(s); ` +
      `pass { draw_list: { expand_markers: true } } to expand markers into plain paths.`
    );
  }

  const viewport = drawList.viewport;
  const viewBox = viewport.viewBox;
  const scale = Number.isFinite(options.scale) && options.scale > 0 ? options.scale : 1;
  const padding = Number.isFinite(options.padding) && options.padding >= 0 ? options.padding : 0;

  const logicalWidth = Math.max(1, viewport.width + padding * 2);
  const logicalHeight = Math.max(1, viewport.height + padding * 2);
  const pixelWidth = Math.max(1, Math.ceil(logicalWidth * scale));
  const pixelHeight = Math.max(1, Math.ceil(logicalHeight * scale));

  if (options.resizeCanvas !== false && ctx.canvas) {
    ctx.canvas.width = pixelWidth;
    ctx.canvas.height = pixelHeight;
    if (ctx.canvas.style) {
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
    const baseTransform = [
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

    for (const group of drawList.groups ?? []) {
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
                    surfaceClip.radius ?? 0
                  );
                  paintCtx.clip();
                  const overlayPath = {
                    ...basePath,
                    paint: {
                      ...basePath.paint,
                      stroke: basePath.paint.stroke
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
      groupCount: drawList.groupCount ?? drawList.groups?.length ?? 0,
      itemCount,
      markerCount,
    };
  } finally {
    ctx.restore();
  }
}

function createIsolatedLayer(ctx, pixelWidth, pixelHeight, options) {
  const customFactory = options.createLayerCanvas;
  const requireLayer = Boolean(options.requireIsolatedOpacityLayers || typeof customFactory === "function");
  const layerWidth =
    options.resizeCanvas === false &&
    Number.isFinite(ctx.canvas?.width) &&
    ctx.canvas.width > 0
      ? Math.ceil(ctx.canvas.width)
      : pixelWidth;
  const layerHeight =
    options.resizeCanvas === false &&
    Number.isFinite(ctx.canvas?.height) &&
    ctx.canvas.height > 0
      ? Math.ceil(ctx.canvas.height)
      : pixelHeight;

  if (typeof ctx.drawImage !== "function") {
    if (requireLayer) {
      throw new Error("Isolated opacity layer requires ctx.drawImage support");
    }
    return null;
  }
  let canvas = null;
  if (typeof customFactory === "function") {
    canvas = customFactory(layerWidth, layerHeight);
  } else if (typeof OffscreenCanvas !== "undefined") {
    canvas = new OffscreenCanvas(layerWidth, layerHeight);
  } else if (typeof ctx.canvas?.ownerDocument?.createElement === "function") {
    canvas = ctx.canvas.ownerDocument.createElement("canvas");
    canvas.width = layerWidth;
    canvas.height = layerHeight;
  }
  if (!canvas || typeof canvas.getContext !== "function") {
    if (requireLayer) {
      throw new Error("Failed to create an isolated offscreen canvas for translucent group compositing");
    }
    return null;
  }
  const layerCtx = canvas.getContext("2d");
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

function applyGroupEffects(ctx, effects, applyOpacity = true) {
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

function paintDrawItem(ctx, item) {
  switch (item.kind) {
    case "rect": {
      ctx.beginPath();
      traceRoundedRect(
        ctx,
        item.bounds.x,
        item.bounds.y,
        item.bounds.width,
        item.bounds.height,
        item.radius ?? 0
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
        Math.PI * 2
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
      ctx.moveTo(points[0][0], points[0][1]);
      for (let i = 1; i < points.length; i += 1) {
        ctx.lineTo(points[i][0], points[i][1]);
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
    default:
      throw new Error(`Unknown DrawItem kind: ${String(item?.kind)}`);
  }
}

function paintWindowedPath(ctx, path, windowClip) {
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
      frame.max[1] - frame.min[1]
    );
    for (const cutout of cutouts) {
      ctx.rect(
        cutout.min[0],
        cutout.min[1],
        cutout.max[0] - cutout.min[0],
        cutout.max[1] - cutout.min[1]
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

function paintPath(ctx, path) {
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

function applyLocalClip(ctx, clip) {
  ctx.beginPath();
  if (clip.kind === "rect") {
    traceRoundedRect(
      ctx,
      clip.bounds.x,
      clip.bounds.y,
      clip.bounds.width,
      clip.bounds.height,
      clip.radius ?? 0
    );
  } else if (clip.kind === "transformedRect") {
    const { x, y, width, height } = clip.bounds;
    const [colX, colY] = clip.transform.columns;
    const [tx, ty] = clip.transform.translation;
    const mapPoint = (px, py) => [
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
  } else {
    throw new Error(`Unknown DrawLocalClip kind: ${String(clip?.kind)}`);
  }
  ctx.clip();
}

// Keep path geometry in the original MDLB buffer, including on edge-layer replay.
function traceBinaryCommands(ctx, { view, item }) {
  const number = offset => view.data.getFloat64(offset, true);
  let x = 0, y = 0, startX = 0, startY = 0;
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
      case 1: ctx.lineTo(endX, endY); break;
      case 2: ctx.quadraticCurveTo(number(offset), number(offset + 8), endX, endY); break;
      case 3:
        ctx.bezierCurveTo(number(offset), number(offset + 8), number(offset + 16), number(offset + 24), endX, endY);
        break;
      case 4:
        traceSvgArc(ctx, x, y, number(offset), number(offset + 8), number(offset + 16),
          Boolean(flags & 1), Boolean(flags & 2), endX, endY);
        break;
    }
    x = endX;
    y = endY;
  });
}

function traceCommands(ctx, commands) {
  if (commands.view) return traceBinaryCommands(ctx, commands);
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
          cmd.end[1]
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
          cmd.end[1]
        );
        curX = cmd.end[0];
        curY = cmd.end[1];
        break;
      case "close":
        ctx.closePath();
        curX = startX;
        curY = startY;
        break;
      default:
        throw new Error(`Unknown DrawPathCommand op: ${String(cmd?.op)}`);
    }
  }
}

/**
 * SVG2 F.6.5 / F.6.6 endpoint-to-center elliptical arc conversion for Canvas 2D.
 */
function traceSvgArc(ctx, x1, y1, rawRx, rawRy, xAxisRotationDeg, largeArc, sweep, x2, y2) {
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

function vectorAngle(ux, uy, vx, vy) {
  const dot = ux * vx + uy * vy;
  const len = Math.hypot(ux, uy) * Math.hypot(vx, vy);
  if (len === 0) {
    return 0;
  }
  const angle = Math.acos(clamp(dot / len, -1, 1));
  return ux * vy - uy * vx < 0 ? -angle : angle;
}

function traceRoundedRect(ctx, x, y, width, height, rawRadius) {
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

function applyPaint(ctx, paint) {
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

function applyTextStyle(ctx, style, anchor, baseline) {
  ctx.font = formatDrawFont(style);
  ctx.fillStyle = formatDrawColor(style.fill);
  ctx.textAlign = anchor === "middle" ? "center" : (anchor === "end" ? "right" : "left");
  ctx.textBaseline = baseline === "alphabetic" ? "alphabetic" : "middle";
}

function paintText(ctx, item) {
  ctx.save();
  try {
    applyTextStyle(ctx, item.style, item.anchor, item.baseline);
    ctx.fillText(item.text, item.position[0], item.position[1] + (item.dy ?? 0));
  } finally {
    ctx.restore();
  }
}

function paintTextRuns(ctx, item) {
  const runs = item.runs ?? [];
  if (runs.length === 0) {
    return;
  }
  ctx.save();
  try {
    applyTextStyle(ctx, item.style, item.anchor, item.baseline);
    const targetLength = Number.isFinite(item.textLength) && item.textLength > 0
      ? item.textLength
      : undefined;
    let sharedScaleX = null;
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

function clamp(value, min, max) {
  return Math.min(max, Math.max(min, Number.isFinite(value) ? value : min));
}
