import assert from "node:assert/strict";
import test from "node:test";

import {
  computePayloadComparison,
  formatByteSize,
  formatDrawColor,
  formatDrawFont,
  paintDrawListToCanvas,
  type DrawListDocument,
} from "./draw-list-canvas.ts";

test("formats colors, fonts, byte sizes, and MDLB vs SVG deltas", () => {
  assert.equal(formatDrawColor({ red: 16, green: 32, blue: 64, alpha: 1 }), "rgb(16, 32, 64)");
  assert.equal(formatDrawColor({ red: 16, green: 32, blue: 64, alpha: 0.5 }), "rgba(16, 32, 64, 0.5)");
  assert.equal(
    formatDrawFont({
      size: 15,
      weight: 600,
      style: "italic",
      families: [{ kind: "named", name: "Trebuchet MS" }, { kind: "generic", name: "sans-serif" }],
      fill: { red: 0, green: 0, blue: 0, alpha: 1 },
    }),
    'italic 600 15px "Trebuchet MS", sans-serif',
  );
  assert.equal(formatByteSize(512), "512 B");
  assert.equal(formatByteSize(4096), "4.0 KB");
  assert.deepEqual(computePayloadComparison(2500, 10000), {
    mdlbBytes: 2500,
    svgBytes: 10000,
    deltaPercent: -75,
  });
  assert.deepEqual(computePayloadComparison(2500, null), {
    mdlbBytes: 2500,
    svgBytes: null,
    deltaPercent: null,
  });
});

test("paints DrawList v1 vector primitives and text onto a Canvas 2D context", () => {
  const ops: string[] = [];
  const canvas = { width: 0, height: 0, style: { width: "", height: "" } };
  const ctx = {
    canvas,
    fillStyle: "",
    strokeStyle: "",
    lineWidth: 1,
    lineCap: "butt",
    lineJoin: "miter",
    font: "",
    textAlign: "left",
    textBaseline: "middle",
    globalAlpha: 1,
    save: () => ops.push("save"),
    restore: () => ops.push("restore"),
    setTransform: (...args: number[]) => ops.push(`setTransform:${args.join(",")}`),
    transform: (...args: number[]) => ops.push(`transform:${args.join(",")}`),
    clearRect: (...args: number[]) => ops.push(`clearRect:${args.join(",")}`),
    fillRect: (...args: number[]) => ops.push(`fillRect:${args.join(",")}`),
    beginPath: () => ops.push("beginPath"),
    rect: (...args: number[]) => ops.push(`rect:${args.join(",")}`),
    moveTo: (x: number, y: number) => ops.push(`moveTo:${x},${y}`),
    lineTo: (x: number, y: number) => ops.push(`lineTo:${x},${y}`),
    quadraticCurveTo: () => ops.push("quad"),
    bezierCurveTo: () => ops.push("cubic"),
    ellipse: () => ops.push("ellipse"),
    arc: () => ops.push("arc"),
    closePath: () => ops.push("closePath"),
    clip: () => ops.push("clip"),
    fill: () => ops.push(`fill:${ctx.fillStyle}`),
    stroke: () => ops.push(`stroke:${ctx.strokeStyle}`),
    setLineDash: () => {},
    fillText: (text: string, x: number, y: number) => ops.push(`text:${text}@${x},${y}`),
  } as unknown as CanvasRenderingContext2D;

  const doc: DrawListDocument = {
    schemaVersion: 1,
    family: "flowchart",
    viewport: {
      viewBox: { x: 0, y: 0, width: 120, height: 60 },
      width: 120,
      height: 60,
      canvas: { red: 255, green: 255, blue: 255, alpha: 1 },
    },
    groups: [
      {
        role: "node",
        items: [
          {
            kind: "rect",
            bounds: { x: 10, y: 10, width: 100, height: 40 },
            radius: 0,
            paint: {
              fill: { red: 230, green: 240, blue: 255, alpha: 1 },
              stroke: { color: { red: 20, green: 40, blue: 80, alpha: 1 }, width: 2 },
            },
          },
          {
            kind: "text",
            text: "Hello",
            position: [60, 30],
            anchor: "middle",
            baseline: "middle",
            style: {
              size: 14,
              families: [{ kind: "generic", name: "sans-serif" }],
              fill: { red: 10, green: 10, blue: 10, alpha: 1 },
            },
          },
        ],
      },
    ],
  };

  const result = paintDrawListToCanvas(ctx, doc, { scale: 2, padding: 8 });
  assert.equal(result.family, "flowchart");
  assert.equal(result.width, 136);
  assert.equal(result.height, 76);
  assert.equal(result.groupCount, 1);
  assert.equal(result.itemCount, 2);
  assert.equal(canvas.width, 272);
  assert.equal(canvas.height, 152);
  assert.ok(ops.includes("fill:rgb(230, 240, 255)"));
  assert.ok(ops.includes("stroke:rgb(20, 40, 80)"));
  assert.ok(ops.includes("text:Hello@60,30"));
});
