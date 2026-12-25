import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type PointerEvent,
  type ReactNode,
} from "react";
import { openDrawList, type DrawListView } from "@mermanjs/web";

import {
  computePayloadComparison,
  formatByteSize,
  paintDrawListToCanvas,
  type PaintDrawListResult,
} from "@/src/lib/draw-list-canvas";
import type { MermaidCanvasTone } from "@/src/lib/mermaid-canvas-tone";
import {
  positionAfterZoom,
  wheelDeltaPixels,
  type Point,
} from "@/src/lib/svg-viewport-transform";
import {
  connectViewportController,
  publishViewportZoom,
  type SvgViewportController,
} from "@/src/components/SvgViewport";

const MIN_ZOOM = 0.1;
const MAX_ZOOM = 8;
const CANVAS_PADDING_PX = 16;
const MAX_CANVAS_EDGE_PX = 4096;
const MAX_CANVAS_AREA_PX = 16_777_216;

interface CanvasViewportProps {
  bytes: Uint8Array | null;
  renderMs: number | null;
  svgBytes: number | null;
  canvasTone: MermaidCanvasTone;
  documentRevision?: number;
  label?: string;
  controller: SvgViewportController;
  t: (key: string, options?: Record<string, unknown>) => string;
  renderError?: (error: Error) => ReactNode;
}

interface ParsedDrawList {
  readonly view: DrawListView | null;
  readonly logicalWidth: number;
  readonly logicalHeight: number;
  readonly family: string;
  readonly error: Error | null;
}

type Gesture =
  | { readonly kind: "idle" }
  | {
      readonly kind: "pan";
      readonly pointerId: number;
      readonly startPointer: Point;
      readonly startPosition: Point;
    }
  | {
      readonly kind: "pinch";
      readonly pointerIds: readonly [number, number];
      readonly startDistance: number;
      readonly startMidpoint: Point;
      readonly startPosition: Point;
      readonly startZoom: number;
      readonly containerCenter: Point;
    };

export function CanvasViewport({
  bytes,
  renderMs,
  svgBytes,
  canvasTone,
  documentRevision,
  label,
  controller,
  t,
  renderError,
}: CanvasViewportProps) {
  const parsed = useMemo<ParsedDrawList>(() => {
    if (!bytes) {
      return { view: null, logicalWidth: 0, logicalHeight: 0, family: "", error: null };
    }
    try {
      const view = openDrawList(bytes);
      const header = view.readDrawing();
      return {
        view,
        logicalWidth: Math.max(1, header.viewport.width + CANVAS_PADDING_PX * 2),
        logicalHeight: Math.max(1, header.viewport.height + CANVAS_PADDING_PX * 2),
        family: header.family,
        error: null,
      };
    } catch (error) {
      return {
        view: null,
        logicalWidth: 0,
        logicalHeight: 0,
        family: "",
        error: error instanceof Error ? error : new Error(String(error)),
      };
    }
  }, [bytes]);

  const containerRef = useRef<HTMLDivElement>(null);
  const positionLayerRef = useRef<HTMLDivElement>(null);
  const scaleLayerRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const [paintError, setPaintError] = useState<Error | null>(null);
  const [paintSummary, setPaintSummary] = useState<PaintDrawListResult | null>(null);

  const stateRef = useRef<{
    autoFit: boolean;
    fitZoom: number;
    zoom: number;
    paintedScale: number;
    position: Point;
    pointers: Map<number, Point>;
    gesture: Gesture;
    lastRevision: number | undefined;
  }>({
    autoFit: true,
    fitZoom: 1,
    zoom: 1,
    paintedScale: 1,
    position: { x: 0, y: 0 },
    pointers: new Map(),
    gesture: { kind: "idle" },
    lastRevision: documentRevision,
  });

  const paintFrameRef = useRef(0);
  const parsedRef = useRef(parsed);
  parsedRef.current = parsed;

  const applyTransform = useCallback(() => {
    const state = stateRef.current;
    const positionLayer = positionLayerRef.current;
    const scaleLayer = scaleLayerRef.current;
    const container = containerRef.current;
    const visualScale = state.paintedScale > 0 ? state.zoom / state.paintedScale : state.zoom;

    if (positionLayer) {
      positionLayer.style.transform = `translate(${Math.round(state.position.x)}px, ${Math.round(state.position.y)}px)`;
    }
    if (scaleLayer) {
      scaleLayer.style.transform = `translate(-50%, -50%) scale(${visualScale})`;
    }
    if (container) {
      container.dataset.autoFit = String(state.autoFit);
      container.dataset.zoom = String(state.zoom);
    }
    publishViewportZoom(controller, state.zoom);
  }, [controller]);

  const paintCanvas = useCallback(() => {
    paintFrameRef.current = 0;
    const canvas = canvasRef.current;
    const current = parsedRef.current;
    if (!canvas || !current.view) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) {
      setPaintError(new Error("Canvas 2D context is unavailable."));
      return;
    }

    const dpr = typeof window !== "undefined" && Number.isFinite(window.devicePixelRatio) && window.devicePixelRatio > 0
      ? window.devicePixelRatio
      : 1;
    const targetZoom = stateRef.current.zoom;
    const maxScaleByEdge = Math.min(
      MAX_CANVAS_EDGE_PX / Math.max(1, current.logicalWidth),
      MAX_CANVAS_EDGE_PX / Math.max(1, current.logicalHeight),
    );
    const maxScaleByArea = Math.sqrt(
      MAX_CANVAS_AREA_PX / Math.max(1, current.logicalWidth * current.logicalHeight),
    );
    const maxPixelScale = Math.max(0.5, Math.min(maxScaleByEdge, maxScaleByArea));
    const pixelScale = Math.min(Math.max(0.5, targetZoom * dpr), maxPixelScale);
    const cssScale = pixelScale / dpr;

    try {
      const result = paintDrawListToCanvas(ctx, current.view, {
        scale: pixelScale,
        padding: CANVAS_PADDING_PX,
        resizeCanvas: true,
        clear: true,
      });
      canvas.style.width = `${current.logicalWidth * cssScale}px`;
      canvas.style.height = `${current.logicalHeight * cssScale}px`;
      stateRef.current.paintedScale = cssScale;
      setPaintError(null);
      setPaintSummary(result);
      applyTransform();
    } catch (error) {
      setPaintError(error instanceof Error ? error : new Error(String(error)));
    }
  }, [applyTransform]);

  const schedulePaint = useCallback(() => {
    if (paintFrameRef.current) cancelAnimationFrame(paintFrameRef.current);
    paintFrameRef.current = requestAnimationFrame(paintCanvas);
  }, [paintCanvas]);

  const fitToView = useCallback(() => {
    const container = containerRef.current;
    const current = parsedRef.current;
    if (!container || !current.view || container.clientWidth <= 0 || container.clientHeight <= 0) {
      return;
    }
    const availableWidth = Math.max(container.clientWidth - 48, 1);
    const availableHeight = Math.max(container.clientHeight - 48, 1);
    const fitZoom = clampZoom(
      Math.min(availableWidth / current.logicalWidth, availableHeight / current.logicalHeight, 1),
    );
    stateRef.current.autoFit = true;
    stateRef.current.fitZoom = fitZoom;
    stateRef.current.zoom = fitZoom;
    stateRef.current.position = { x: 0, y: 0 };
    applyTransform();
    schedulePaint();
  }, [applyTransform, schedulePaint]);

  const zoomTo = useCallback(
    (nextZoom: number, anchor?: Point) => {
      const state = stateRef.current;
      const clamped = clampZoom(nextZoom);
      if (Object.is(clamped, state.zoom)) return;
      state.autoFit = false;
      if (anchor && containerRef.current) {
        const bounds = containerRef.current.getBoundingClientRect();
        const offset = {
          x: anchor.x - (bounds.left + bounds.width / 2),
          y: anchor.y - (bounds.top + bounds.height / 2),
        };
        state.position = positionAfterZoom(
          state.position,
          offset,
          offset,
          clamped / state.zoom,
        );
      }
      state.zoom = clamped;
      applyTransform();
      schedulePaint();
    },
    [applyTransform, schedulePaint],
  );

  const reset = useCallback(() => {
    stateRef.current.autoFit = false;
    stateRef.current.zoom = 1;
    stateRef.current.position = { x: 0, y: 0 };
    applyTransform();
    schedulePaint();
  }, [applyTransform, schedulePaint]);

  const zoomIn = useCallback(() => {
    zoomTo(stateRef.current.zoom * 1.25);
  }, [zoomTo]);

  const zoomOut = useCallback(() => {
    zoomTo(stateRef.current.zoom / 1.25);
  }, [zoomTo]);

  useEffect(() => {
    return connectViewportController(controller, {
      fitToView,
      reset,
      zoomIn,
      zoomOut,
    });
  }, [controller, fitToView, reset, zoomIn, zoomOut]);

  useLayoutEffect(() => {
    const state = stateRef.current;
    if (documentRevision !== state.lastRevision) {
      state.lastRevision = documentRevision;
      state.autoFit = true;
      state.position = { x: 0, y: 0 };
    }
    if (!parsed.view) {
      setPaintSummary(null);
      return;
    }
    if (state.autoFit) {
      fitToView();
    } else {
      paintCanvas();
    }
  }, [documentRevision, fitToView, paintCanvas, parsed]);

  useEffect(() => {
    const container = containerRef.current;
    if (!container || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => {
      if (stateRef.current.autoFit) {
        fitToView();
      }
    });
    observer.observe(container);
    return () => observer.disconnect();
  }, [fitToView]);

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    const onWheel = (event: WheelEvent) => {
      event.preventDefault();
      const delta = wheelDeltaPixels(event.deltaMode, event.deltaY, container.clientHeight);
      const factor = Math.exp(-delta * 0.0015);
      zoomTo(stateRef.current.zoom * factor, { x: event.clientX, y: event.clientY });
    };
    container.addEventListener("wheel", onWheel, { passive: false });
    return () => container.removeEventListener("wheel", onWheel);
  }, [zoomTo]);

  useEffect(() => {
    return () => {
      if (paintFrameRef.current) cancelAnimationFrame(paintFrameRef.current);
    };
  }, []);

  const handlePointerDown = useCallback((event: PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0 && event.pointerType === "mouse") return;
    const container = containerRef.current;
    if (!container) return;
    const point = { x: event.clientX, y: event.clientY };
    const state = stateRef.current;
    state.pointers.set(event.pointerId, point);
    try {
      container.setPointerCapture(event.pointerId);
    } catch {
      // Ignore synthetic pointer capture failures.
    }
    if (state.pointers.size === 1) {
      state.autoFit = false;
      state.gesture = {
        kind: "pan",
        pointerId: event.pointerId,
        startPointer: point,
        startPosition: { ...state.position },
      };
      container.style.cursor = "grabbing";
    } else if (state.pointers.size === 2) {
      const entries = [...state.pointers.entries()];
      const [idA, pA] = entries[0]!;
      const [idB, pB] = entries[1]!;
      const bounds = container.getBoundingClientRect();
      state.autoFit = false;
      state.gesture = {
        kind: "pinch",
        pointerIds: [idA, idB],
        startDistance: Math.max(1, Math.hypot(pB.x - pA.x, pB.y - pA.y)),
        startMidpoint: { x: (pA.x + pB.x) / 2, y: (pA.y + pB.y) / 2 },
        startPosition: { ...state.position },
        startZoom: state.zoom,
        containerCenter: { x: bounds.left + bounds.width / 2, y: bounds.top + bounds.height / 2 },
      };
    }
  }, []);

  const handlePointerMove = useCallback(
    (event: PointerEvent<HTMLDivElement>) => {
      const state = stateRef.current;
      if (!state.pointers.has(event.pointerId)) return;
      const point = { x: event.clientX, y: event.clientY };
      state.pointers.set(event.pointerId, point);

      if (state.gesture.kind === "pan" && state.gesture.pointerId === event.pointerId) {
        state.position = {
          x: state.gesture.startPosition.x + (point.x - state.gesture.startPointer.x),
          y: state.gesture.startPosition.y + (point.y - state.gesture.startPointer.y),
        };
        applyTransform();
      } else if (state.gesture.kind === "pinch") {
        const pA = state.pointers.get(state.gesture.pointerIds[0]);
        const pB = state.pointers.get(state.gesture.pointerIds[1]);
        if (!pA || !pB) return;
        const distance = Math.max(1, Math.hypot(pB.x - pA.x, pB.y - pA.y));
        const midpoint = { x: (pA.x + pB.x) / 2, y: (pA.y + pB.y) / 2 };
        const nextZoom = clampZoom(state.gesture.startZoom * (distance / state.gesture.startDistance));
        const startOffset = {
          x: state.gesture.startMidpoint.x - state.gesture.containerCenter.x,
          y: state.gesture.startMidpoint.y - state.gesture.containerCenter.y,
        };
        const nextOffset = {
          x: midpoint.x - state.gesture.containerCenter.x,
          y: midpoint.y - state.gesture.containerCenter.y,
        };
        state.zoom = nextZoom;
        state.position = positionAfterZoom(
          state.gesture.startPosition,
          startOffset,
          nextOffset,
          nextZoom / state.gesture.startZoom,
        );
        applyTransform();
        schedulePaint();
      }
    },
    [applyTransform, schedulePaint],
  );

  const handlePointerUpOrCancel = useCallback((event: PointerEvent<HTMLDivElement>) => {
    const state = stateRef.current;
    state.pointers.delete(event.pointerId);
    const container = containerRef.current;
    if (container) {
      if (container.hasPointerCapture(event.pointerId)) {
        try {
          container.releasePointerCapture(event.pointerId);
        } catch {
          // Ignore release failures.
        }
      }
      if (state.pointers.size === 0) {
        state.gesture = { kind: "idle" };
        container.style.cursor = "";
      }
    }
  }, []);

  const handleKeyDown = useCallback(
    (event: KeyboardEvent<HTMLDivElement>) => {
      if (event.key === "+" || event.key === "=") {
        event.preventDefault();
        zoomIn();
      } else if (event.key === "-") {
        event.preventDefault();
        zoomOut();
      } else if (event.key === "0") {
        event.preventDefault();
        fitToView();
      }
    },
    [fitToView, zoomIn, zoomOut],
  );

  const activeError = parsed.error ?? paintError;
  const payload = bytes ? computePayloadComparison(bytes.byteLength, svgBytes) : null;

  if (activeError && renderError) {
    return <>{renderError(activeError)}</>;
  }

  const deltaLabel =
    payload?.deltaPercent !== null && payload?.deltaPercent !== undefined
      ? `${payload.deltaPercent > 0 ? "+" : ""}${payload.deltaPercent}%`
      : null;

  return (
    <div
      ref={containerRef}
      tabIndex={0}
      role="region"
      aria-label={label ?? t("preview.canvasViewport")}
      data-testid="canvas-viewport"
      data-canvas-tone={canvasTone}
      className="relative size-full cursor-grab select-none overflow-hidden touch-none outline-none focus-visible:ring-2 focus-visible:ring-ring"
      onPointerDown={handlePointerDown}
      onPointerMove={handlePointerMove}
      onPointerUp={handlePointerUpOrCancel}
      onPointerCancel={handlePointerUpOrCancel}
      onKeyDown={handleKeyDown}
    >
      <div
        ref={positionLayerRef}
        className="pointer-events-none absolute inset-0"
      >
        <div
          ref={scaleLayerRef}
          className="absolute left-1/2 top-1/2 origin-center"
        >
          <canvas
            ref={canvasRef}
            data-testid="drawlist-canvas"
            className="block"
          />
        </div>
      </div>

      {payload && (
        <div
          data-testid="canvas-payload-badge"
          title={
            paintSummary
              ? t("preview.canvasSummary", {
                  family: paintSummary.family,
                  groups: paintSummary.groupCount,
                  items: paintSummary.itemCount,
                  time: renderMs !== null ? renderMs.toFixed(1) : "-",
                })
              : undefined
          }
          className="pointer-events-auto absolute bottom-3 left-3 flex items-center gap-2 rounded-md border bg-background/90 px-2.5 py-1 text-xs font-medium text-foreground shadow-sm backdrop-blur-sm"
        >
          <span className="font-mono">
            {payload.svgBytes !== null && deltaLabel !== null
              ? t("preview.canvasPayloadComparison", {
                  mdlb: formatByteSize(payload.mdlbBytes),
                  svg: formatByteSize(payload.svgBytes),
                  delta: deltaLabel,
                })
              : t("preview.canvasPayloadOnly", {
                  mdlb: formatByteSize(payload.mdlbBytes),
                })}
          </span>
          {renderMs !== null && (
            <span className="border-l pl-2 font-mono text-muted-foreground">
              {renderMs.toFixed(1)} ms
            </span>
          )}
        </div>
      )}
    </div>
  );
}

function clampZoom(zoom: number): number {
  return Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, Number.isFinite(zoom) ? zoom : 1));
}
