import assert from "node:assert/strict";
import test from "node:test";

import {
  DRAW_LIST_SCHEMA_VERSION,
  createCanvasTextMeasurer,
  formatDrawColor,
  formatDrawFont,
  paintDrawListToCanvas,
} from "../examples/draw-list-canvas.mjs";

function createMockCanvasContext() {
  const ops = [];
  const state = {
    fillStyle: "",
    strokeStyle: "",
    lineWidth: 1,
    lineCap: "butt",
    lineJoin: "miter",
    font: "",
    textAlign: "start",
    textBaseline: "alphabetic",
    globalAlpha: 1,
    lineDash: [],
  };
  const stack = [];
  const canvas = { width: 0, height: 0, style: {} };

  const ctx = {
    canvas,
    get fillStyle() { return state.fillStyle; },
    set fillStyle(v) { state.fillStyle = v; },
    get strokeStyle() { return state.strokeStyle; },
    set strokeStyle(v) { state.strokeStyle = v; },
    get lineWidth() { return state.lineWidth; },
    set lineWidth(v) { state.lineWidth = v; },
    get lineCap() { return state.lineCap; },
    set lineCap(v) { state.lineCap = v; },
    get lineJoin() { return state.lineJoin; },
    set lineJoin(v) { state.lineJoin = v; },
    get font() { return state.font; },
    set font(v) { state.font = v; },
    get textAlign() { return state.textAlign; },
    set textAlign(v) { state.textAlign = v; },
    get textBaseline() { return state.textBaseline; },
    set textBaseline(v) { state.textBaseline = v; },
    get globalAlpha() { return state.globalAlpha; },
    set globalAlpha(v) { state.globalAlpha = v; },
    save() {
      stack.push({ ...state });
      ops.push(["save"]);
    },
    restore() {
      Object.assign(state, stack.pop() ?? {});
      ops.push(["restore"]);
    },
    setTransform(...args) { ops.push(["setTransform", ...args]); },
    transform(...args) { ops.push(["transform", ...args]); },
    clearRect(...args) { ops.push(["clearRect", ...args]); },
    fillRect(...args) { ops.push(["fillRect", state.fillStyle, ...args]); },
    beginPath() { ops.push(["beginPath"]); },
    closePath() { ops.push(["closePath"]); },
    moveTo(...args) { ops.push(["moveTo", ...args]); },
    lineTo(...args) { ops.push(["lineTo", ...args]); },
    quadraticCurveTo(...args) { ops.push(["quadraticCurveTo", ...args]); },
    bezierCurveTo(...args) { ops.push(["bezierCurveTo", ...args]); },
    rect(...args) { ops.push(["rect", ...args]); },
    arc(...args) { ops.push(["arc", ...args]); },
    ellipse(...args) { ops.push(["ellipse", ...args]); },
    clip(rule) { ops.push(["clip", rule ?? "nonzero"]); },
    setLineDash(dash) { state.lineDash = [...dash]; ops.push(["setLineDash", [...dash]]); },
    fill() { ops.push(["fill", state.fillStyle, state.globalAlpha]); },
    stroke() {
      ops.push(["stroke", state.strokeStyle, state.lineWidth, state.lineCap, state.lineJoin, [...state.lineDash]]);
    },
    fillText(text, x, y, maxWidth) {
      ops.push(["fillText", text, x, y, maxWidth ?? null, state.font, state.textAlign, state.textBaseline]);
    },
    drawImage(source, dx, dy) {
      ops.push(["drawImage", source, dx, dy, state.globalAlpha]);
    },
    measureText(text) {
      return {
        width: text.length * 8,
        actualBoundingBoxAscent: 11,
        actualBoundingBoxDescent: 3,
      };
    },
  };

  return { ctx, ops, canvas };
}

test("formatDrawColor and formatDrawFont normalize Canvas 2D CSS strings", () => {
  assert.equal(formatDrawColor({ red: 15, green: 23, blue: 42, alpha: 1 }), "rgb(15, 23, 42)");
  assert.equal(formatDrawColor({ red: 15, green: 23, blue: 42, alpha: 0.5 }), "rgba(15, 23, 42, 0.5)");
  assert.equal(
    formatDrawFont({
      families: [
        { kind: "named", name: "Trebuchet MS" },
        { kind: "generic", name: "sans-serif" },
      ],
      size: 16,
      weight: 700,
      style: "italic",
      fill: { red: 0, green: 0, blue: 0, alpha: 1 },
    }),
    'italic 700 16px "Trebuchet MS", sans-serif'
  );
});

test("paintDrawListToCanvas replays all DrawItem variants, arcs, cutouts, clips, and edgeLayers", () => {
  const { ctx, ops, canvas } = createMockCanvasContext();
  const sample = {
    schemaVersion: DRAW_LIST_SCHEMA_VERSION,
    family: "flowchart",
    viewport: {
      viewBox: { x: -10, y: -5, width: 200, height: 100 },
      width: 200,
      height: 100,
      canvas: { red: 255, green: 255, blue: 255, alpha: 1 },
    },
    metadata: { title: null, description: null },
    markers: [],
    groups: [
      {
        id: "node-1",
        role: "node",
        effects: {
          transform: { columns: [[1, 0], [0, 1]], translation: [4, 6] },
          opacity: 0.8,
          clip: { x: 0, y: 0, width: 120, height: 80 },
        },
        interaction: null,
        items: [
          {
            kind: "rect",
            bounds: { x: 0, y: 0, width: 80, height: 40 },
            radius: 6,
            paint: {
              fill: { red: 240, green: 244, blue: 255, alpha: 1 },
              stroke: { color: { red: 30, green: 41, blue: 59, alpha: 1 }, width: 2, dash: [4, 2], lineCap: "round", lineJoin: "bevel" },
            },
          },
          {
            kind: "circle",
            center: [20, 20],
            radius: 8,
            paint: { fill: { red: 255, green: 0, blue: 0, alpha: 1 }, stroke: null },
          },
          {
            kind: "ellipse",
            center: [40, 20],
            radii: [12, 6],
            paint: { fill: null, stroke: { color: { red: 0, green: 0, blue: 0, alpha: 1 }, width: 1, dash: null } },
          },
          {
            kind: "polygon",
            points: [[0, 0], [10, 0], [5, 10]],
            paint: { fill: { red: 0, green: 128, blue: 0, alpha: 1 }, stroke: null },
          },
          {
            kind: "path",
            commands: [
              { op: "moveTo", end: [0, 0] },
              { op: "lineTo", end: [20, 0] },
              { op: "quadTo", control: [30, 0], end: [30, 10] },
              { op: "cubicTo", control1: [30, 20], control2: [20, 30], end: [10, 30] },
              { op: "arcTo", radii: [10, 10], xAxisRotationDeg: 0, largeArc: false, clockwise: true, end: [0, 20] },
              { op: "close" },
            ],
            paint: { fill: { red: 10, green: 20, blue: 30, alpha: 1 }, stroke: null },
            startMarker: null,
            endMarker: null,
            clips: [
              { kind: "rect", bounds: { x: 0, y: 0, width: 50, height: 50 }, radius: 0 },
              {
                kind: "transformedRect",
                bounds: { x: 0, y: 0, width: 20, height: 10 },
                transform: { columns: [[1, 0], [0, 1]], translation: [2, 3] },
              },
            ],
          },
          {
            kind: "text",
            text: "Alpha",
            position: [40, 20],
            dy: 2,
            anchor: "middle",
            baseline: "central",
            style: {
              families: [{ kind: "generic", name: "sans-serif" }],
              size: 14,
              weight: 600,
              style: "normal",
              fill: { red: 15, green: 23, blue: 42, alpha: 1 },
            },
            reservedBounds: null,
          },
          {
            kind: "textRuns",
            runs: [{ text: "Line 1", position: [40, 34], dy: 0 }],
            anchor: "end",
            baseline: "alphabetic",
            style: {
              families: [{ kind: "generic", name: "monospace" }],
              size: 12,
              weight: null,
              style: "normal",
              fill: { red: 51, green: 65, blue: 85, alpha: 1 },
            },
            textLength: 48,
            reservedBounds: null,
          },
        ],
      },
      {
        id: "edge-1",
        role: "edge",
        effects: null,
        interaction: null,
        items: [
          {
            kind: "windowedPath",
            path: {
              commands: [
                { op: "moveTo", end: [10, 50] },
                { op: "lineTo", end: [180, 50] },
              ],
              paint: {
                fill: null,
                stroke: { color: { red: 0, green: 0, blue: 0, alpha: 1 }, width: 1.5, dash: null },
              },
              startMarker: null,
              endMarker: null,
              clips: [],
            },
            window: {
              frame: { min: [-10, -5], max: [190, 95] },
              cutouts: [{ min: [70, 40], max: [110, 60] }],
              separateMarkers: false,
              circleCutouts: [{ center: [20, 50], radius: 5 }],
            },
          },
        ],
      },
    ],
    edgeLayers: {
      clips: [{ bounds: { x: 100, y: 0, width: 90, height: 95 }, radius: 4 }],
      paths: [[{ clip: 0, color: { red: 255, green: 255, blue: 255, alpha: 1 }, startMarker: null, endMarker: null }]],
    },
  };

  const summary = paintDrawListToCanvas(ctx, JSON.stringify(sample), { scale: 2, padding: 10 });
  assert.equal(summary.family, "flowchart");
  assert.equal(summary.groupCount, 2);
  assert.equal(summary.itemCount, 8);
  assert.equal(canvas.width, 440);
  assert.equal(canvas.height, 240);

  assert.ok(ops.some((op) => op[0] === "transform" && op[5] === 4 && op[6] === 6));
  assert.ok(ops.some((op) => op[0] === "clip" && op[1] === "evenodd"));
  assert.ok(ops.some((op) => op[0] === "ellipse"));
  assert.ok(ops.some((op) => op[0] === "fillText" && op[1] === "Alpha" && op[3] === 22 && op[6] === "center" && op[7] === "middle"));
  assert.ok(ops.some((op) => op[0] === "transform" && op[1] === 1 && op[4] === 1 && op[5] === 40 && op[6] === 34));
  assert.ok(ops.some((op) => op[0] === "fillText" && op[1] === "Line 1" && op[2] === 0 && op[3] === 0 && op[6] === "right" && op[7] === "alphabetic"));
  assert.ok(ops.some((op) => op[0] === "stroke" && op[1] === "rgb(255, 255, 255)"));
});

test("paintDrawListToCanvas composites translucent groups through an isolated layer once", () => {
  const { ctx, ops } = createMockCanvasContext();
  const layers = [];
  const sample = {
    schemaVersion: DRAW_LIST_SCHEMA_VERSION,
    family: "pie",
    viewport: {
      viewBox: { x: 0, y: 0, width: 100, height: 100 },
      width: 100,
      height: 100,
      canvas: null,
    },
    metadata: { title: null, description: null },
    markers: [],
    groups: [
      {
        id: "translucent",
        role: "node",
        effects: { transform: null, opacity: 0.5, clip: null },
        interaction: null,
        items: [
          {
            kind: "rect",
            bounds: { x: 10, y: 10, width: 40, height: 40 },
            radius: 0,
            paint: { fill: { red: 255, green: 0, blue: 0, alpha: 1 }, stroke: null },
          },
          {
            kind: "rect",
            bounds: { x: 20, y: 20, width: 40, height: 40 },
            radius: 0,
            paint: { fill: { red: 255, green: 0, blue: 0, alpha: 1 }, stroke: null },
          },
        ],
      },
    ],
    edgeLayers: { clips: [], paths: [] },
  };

  paintDrawListToCanvas(ctx, sample, {
    createLayerCanvas(width, height) {
      const layer = createMockCanvasContext();
      layer.canvas.width = width;
      layer.canvas.height = height;
      layer.canvas.getContext = (kind) => (kind === "2d" ? layer.ctx : null);
      layers.push(layer);
      return layer.canvas;
    },
  });

  assert.equal(layers.length, 1);
  const layerFills = layers[0].ops.filter((op) => op[0] === "fill");
  assert.equal(layerFills.length, 2);
  // Both overlapping shapes draw at full opacity into the isolated layer, not 0.5 each.
  assert.deepEqual(
    layerFills.map((op) => op[2]),
    [1, 1]
  );
  // The isolated layer is composited once onto the main canvas at group opacity 0.5.
  const draws = ops.filter((op) => op[0] === "drawImage");
  assert.equal(draws.length, 1);
  assert.equal(draws[0][4], 0.5);
});

test("paintDrawListToCanvas scales textLength about the run anchor for both stretch and shrink", () => {
  const { ctx, ops } = createMockCanvasContext();
  const sample = {
    schemaVersion: DRAW_LIST_SCHEMA_VERSION,
    family: "c4",
    viewport: {
      viewBox: { x: 0, y: 0, width: 200, height: 100 },
      width: 200,
      height: 100,
      canvas: null,
    },
    metadata: { title: null, description: null },
    markers: [],
    groups: [
      {
        id: "labels",
        role: "label",
        effects: null,
        interaction: null,
        items: [
          {
            kind: "textRuns",
            // "ABCD" measures 4 * 8 = 32 -> stretch to 48 => scaleX = 1.5 around x=100
            runs: [{ text: "ABCD", position: [100, 30], dy: 0 }],
            anchor: "middle",
            baseline: "alphabetic",
            style: {
              families: [{ kind: "generic", name: "sans-serif" }],
              size: 14,
              weight: null,
              style: "normal",
              fill: { red: 0, green: 0, blue: 0, alpha: 1 },
            },
            textLength: 48,
            reservedBounds: null,
          },
          {
            kind: "textRuns",
            // "ABCDEFGH" measures 8 * 8 = 64 -> shrink to 32 => scaleX = 0.5 around x=50
            runs: [{ text: "ABCDEFGH", position: [50, 60], dy: 2 }],
            anchor: "start",
            baseline: "alphabetic",
            style: {
              families: [{ kind: "generic", name: "sans-serif" }],
              size: 14,
              weight: null,
              style: "normal",
              fill: { red: 0, green: 0, blue: 0, alpha: 1 },
            },
            textLength: 32,
            reservedBounds: null,
          },
        ],
      },
    ],
    edgeLayers: { clips: [], paths: [] },
  };

  paintDrawListToCanvas(ctx, sample);
  assert.ok(
    ops.some((op) => op[0] === "transform" && op[1] === 1.5 && op[4] === 1 && op[5] === 100 && op[6] === 30),
    "expected exact horizontal stretch around middle anchor"
  );
  assert.ok(
    ops.some((op) => op[0] === "transform" && op[1] === 0.5 && op[4] === 1 && op[5] === 50 && op[6] === 62),
    "expected exact horizontal shrink around start anchor"
  );
  assert.ok(ops.some((op) => op[0] === "fillText" && op[1] === "ABCD" && op[2] === 0 && op[3] === 0 && op[4] === null));
  assert.ok(ops.some((op) => op[0] === "fillText" && op[1] === "ABCDEFGH" && op[2] === 0 && op[3] === 0 && op[4] === null));
});

test("paintDrawListToCanvas clears reused layers, respects resizeCanvas=false backing store, and scales multi-run textLength by total width", () => {
  const { ctx, ops, canvas } = createMockCanvasContext();
  canvas.width = 400;
  canvas.height = 300;
  const reused = createMockCanvasContext();
  reused.canvas.getContext = (kind) => (kind === "2d" ? reused.ctx : null);
  const requestedSizes = [];

  const sample = {
    schemaVersion: DRAW_LIST_SCHEMA_VERSION,
    family: "flowchart",
    viewport: {
      viewBox: { x: 0, y: 0, width: 100, height: 100 },
      width: 100,
      height: 100,
      canvas: null,
    },
    metadata: { title: null, description: null },
    markers: [],
    groups: [
      {
        id: "g1",
        role: "node",
        effects: {
          transform: { columns: [[1, 0], [0, 1]], translation: [5, 7] },
          opacity: 0.5,
          clip: { x: 0, y: 0, width: 80, height: 80 },
        },
        interaction: null,
        items: [
          {
            kind: "rect",
            bounds: { x: 0, y: 0, width: 40, height: 40 },
            radius: 0,
            paint: { fill: { red: 10, green: 20, blue: 30, alpha: 1 }, stroke: null },
          },
        ],
      },
      {
        id: "g2",
        role: "edge",
        effects: { transform: null, opacity: 0.4, clip: null },
        interaction: null,
        items: [
          {
            kind: "path",
            commands: [
              { op: "moveTo", end: [0, 10] },
              { op: "lineTo", end: [60, 10] },
            ],
            paint: { fill: null, stroke: { color: { red: 0, green: 0, blue: 0, alpha: 1 }, width: 2, dash: null } },
            startMarker: null,
            endMarker: null,
            clips: [],
          },
        ],
      },
      {
        id: "multi-run",
        role: "annotation",
        effects: null,
        interaction: null,
        items: [
          {
            kind: "textRuns",
            // "AB" (16) + "CDEF" (32) = 48 -> target 72 => shared scaleX = 1.5
            runs: [
              { text: "AB", position: [10, 20], dy: 0 },
              { text: "CDEF", position: [30, 20], dy: 0 },
            ],
            anchor: "start",
            baseline: "alphabetic",
            style: {
              families: [{ kind: "generic", name: "sans-serif" }],
              size: 12,
              weight: null,
              style: "normal",
              fill: { red: 0, green: 0, blue: 0, alpha: 1 },
            },
            textLength: 72,
            reservedBounds: null,
          },
        ],
      },
    ],
    edgeLayers: {
      clips: [{ bounds: { x: 0, y: 0, width: 60, height: 20 }, radius: 0 }],
      paths: [[{ clip: 0, color: { red: 255, green: 255, blue: 255, alpha: 1 }, startMarker: null, endMarker: null }]],
    },
  };

  paintDrawListToCanvas(ctx, sample, {
    resizeCanvas: false,
    createLayerCanvas(width, height) {
      requestedSizes.push([width, height]);
      reused.canvas.width = width;
      reused.canvas.height = height;
      return reused.canvas;
    },
  });

  // resizeCanvas=false uses target canvas backing store (400x300), not viewport (100x100).
  assert.deepEqual(requestedSizes, [[400, 300], [400, 300]]);
  // Reused layer is cleared at identity transform before each translucent group.
  const clears = reused.ops.filter((op) => op[0] === "clearRect" && op[3] === 400 && op[4] === 300);
  assert.equal(clears.length, 2);
  // Group transform, clip, and edge overlay all executed inside the isolated layer.
  assert.ok(reused.ops.some((op) => op[0] === "transform" && op[5] === 5 && op[6] === 7));
  assert.ok(reused.ops.some((op) => op[0] === "clip"));
  assert.ok(reused.ops.some((op) => op[0] === "stroke" && op[1] === "rgb(255, 255, 255)"));
  // Multi-run textLength scales both runs by shared factor 72 / (16 + 32) = 1.5, not 72 / 16 and 72 / 32.
  assert.ok(ops.some((op) => op[0] === "transform" && op[1] === 1.5 && op[5] === 10 && op[6] === 20));
  assert.ok(ops.some((op) => op[0] === "transform" && op[1] === 1.5 && op[5] === 30 && op[6] === 20));

  // Explicit layer factory returning null fails loudly instead of silently degrading to per-item alpha.
  assert.throws(
    () => paintDrawListToCanvas(ctx, sample, { createLayerCanvas: () => null }),
    /isolated offscreen canvas/
  );
});

test("paintDrawListToCanvas rejects unsupported schema versions and unexpanded markers by default", () => {
  const { ctx } = createMockCanvasContext();
  assert.throws(
    () => paintDrawListToCanvas(ctx, { schemaVersion: 99 }),
    /Unsupported DrawList schemaVersion 99/
  );
  assert.throws(
    () =>
      paintDrawListToCanvas(ctx, {
        schemaVersion: 1,
        family: "flowchart",
        viewport: { viewBox: { x: 0, y: 0, width: 10, height: 10 }, width: 10, height: 10, canvas: null },
        metadata: { title: null, description: null },
        markers: [{ width: 10, height: 10 }],
        groups: [],
        edgeLayers: { clips: [], paths: [] },
      }),
    /expand_markers/
  );
});

test("createCanvasTextMeasurer measures wrapped text and horizontal extents without DOM probes", () => {
  const { ctx } = createMockCanvasContext();
  const measure = createCanvasTextMeasurer(ctx);

  const wrapped = measure({
    operation: "measure",
    phase: "layout",
    text: "alpha beta gamma",
    font_family: "sans-serif",
    font_size: 16,
    font_weight: "400",
    font_style: "normal",
    max_width: 90,
    has_max_width: true,
    line_height: 20,
    letter_spacing: 0,
    word_spacing: 0,
    wrap_mode: "normal",
    direction: "ltr",
    white_space: "normal",
  });
  assert.deepEqual(wrapped, { kind: "metrics", width: 80, height: 40, line_count: 2 });

  const extents = measure({
    operation: "bbox-x",
    phase: "layout",
    text: "abcd",
    font_family: "sans-serif",
    font_size: 16,
    font_style: "normal",
    has_max_width: false,
    line_height: 20,
    letter_spacing: 0,
    word_spacing: 0,
    wrap_mode: "normal",
    direction: "ltr",
    white_space: "nowrap",
  });
  assert.deepEqual(extents, { kind: "horizontal-extents", bbox_left: 16, bbox_right: 16 });
  assert.deepEqual(
    measure({
      operation: "tspan-bbox-width",
      text: "PaintScene",
      font_family: '"Georgia", serif',
      font_size: 14,
      font_weight: "600",
      font_style: "normal",
    }),
    { kind: "length", length: 80 }
  );
  assert.deepEqual(
    measure({
      operation: "wrapped-with-raw-width",
      text: "alpha beta gamma",
      font_family: "sans-serif",
      font_size: 16,
      max_width: 90,
      has_max_width: true,
      line_height: 20,
    }),
    { kind: "wrapped-with-raw-width", width: 80, height: 40, line_count: 2, raw_width: 128 }
  );
  assert.deepEqual(
    measure({
      operation: "create-text-bbox-y-offset",
      text: "Parse",
      font_family: "serif",
      font_size: 14,
    }),
    { kind: "length", length: 3 }
  );
  assert.deepEqual(
    measure({
      operation: "create-text-middle-bbox-y-offset",
      text: "Parse",
      font_family: "serif",
      font_size: 14,
    }),
    { kind: "length", length: 7 }
  );
  assert.deepEqual(
    measure({
      operation: "raw-bbox-y-offset",
      text: "Parse",
      font_family: "serif",
      font_size: 14,
    }),
    { kind: "length", length: -11 }
  );
  assert.deepEqual(measure({ operation: "unknown-future-op", text: "hi" }), { handled: false });
});
