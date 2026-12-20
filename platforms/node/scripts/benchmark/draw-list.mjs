// Run with node scripts/benchmark/draw-list.mjs <project containing both installed packages>.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { fileURLToPath, pathToFileURL } from "node:url";
import { resolveInstalledEntrypoint } from "../smoke-installed-package.mjs";

const warmups = 30;
const samples = 100;
const retained = 32;
const options = { options: { draw_list: { expand_markers: true } } };
const opcodes = ["moveTo", "lineTo", "quadTo", "cubicTo", "arcTo", "close"];

function fixture(family, size) {
  const header = "---\nconfig:\n  theme: default\n  look: classic\n";
  if (family === "flowchart") {
    return header + "  layout: dagre\n  htmlLabels: false\n  flowchart:\n    htmlLabels: false\n    curve: linear\n---\nflowchart LR\n" +
      Array.from({ length: size }, (_, i) => "N" + i + "[Node " + i + "]").join(" --> ");
  }
  return header + "---\nsequenceDiagram\n" + Array.from({ length: size }, (_, i) =>
    (i % 2 ? "B-->>A: 回复 ✅ " : "A->>B: 请求 🚀 ") + i).join("\n");
}

// Hash every scalar, preserving array order but ignoring object property order.
const bits = new DataView(new ArrayBuffer(8));
function mix(a, b) { return Math.imul(a ^ b, 16777619); }
function numberHash(n) {
  bits.setFloat64(0, n);
  return mix(bits.getInt32(0), bits.getInt32(4));
}
function commandsHash(commands) {
  let hash = 1;
  if (Array.isArray(commands)) {
    for (const c of commands) {
      hash = mix(mix(hash, opcodes.indexOf(c.op)), Number(!!c.largeArc) + 2 * Number(!!c.clockwise));
      if (c.control) for (const n of c.control) hash = mix(hash, numberHash(n));
      if (c.control1) for (const n of c.control1) hash = mix(hash, numberHash(n));
      if (c.control2) for (const n of c.control2) hash = mix(hash, numberHash(n));
      if (c.radii) {
        for (const n of c.radii) hash = mix(hash, numberHash(n));
        hash = mix(hash, numberHash(c.xAxisRotationDeg));
      }
      if (c.end) for (const n of c.end) hash = mix(hash, numberHash(n));
    }
  } else {
    const { view, item } = commands;
    view.forEachPathCommand(item, (op, flags, offset, arity) => {
      hash = mix(mix(hash, op), flags);
      for (let i = 0; i < arity; i++) hash = mix(hash, numberHash(view.data.getFloat64(offset + 8 * i, true)));
    });
  }
  return hash;
}
function valueHash(value) {
  if (value === null) return -1;
  if (typeof value === "number") return numberHash(value);
  if (typeof value === "boolean") return Number(value);
  let hash = 1;
  if (typeof value === "string") {
    for (let i = 0; i < value.length; i++) hash = mix(hash, value.charCodeAt(i));
  } else if (Array.isArray(value)) {
    for (const entry of value) hash = mix(hash, valueHash(entry));
  } else {
    for (const key of Object.keys(value)) {
      const field = key === "commands" ? commandsHash(value[key]) : valueHash(value[key]);
      hash = (hash + mix(valueHash(key), field)) | 0;
    }
  }
  return hash;
}
function traverse(drawing) {
  let hash = valueHash([drawing.schemaVersion, drawing.family, drawing.viewport, drawing.metadata,
    drawing.edgeLayers, drawing.markerCount ?? drawing.markers.length, drawing.groupCount ?? drawing.groups.length]);
  for (const group of drawing.groups) hash = mix(hash, valueHash(group));
  return hash;
}

async function measure(entry, family, size, mode) {
  const { createNodeEngine, openDrawList } = await import(pathToFileURL(entry));
  const engine = await createNodeEngine();
  const source = fixture(family, size);
  const json = () => engine.drawListJsonSync(source, options);
  const binary = () => engine.drawListBinarySync(source, options);
  const read = [() => JSON.parse(json()), () => openDrawList(binary())];
  const visit = (i, root) => traverse(i ? root.readDrawing() : root);
  try {
    if (mode !== "timing") {
      // Isolate allocator high-water marks per representation. Keep redrawable
      // objects/views alive across GC, releasing intermediate streamed groups.
      const i = Number(mode);
      for (let n = 0; n < warmups; n++) visit(i, read[i]());
      global.gc();
      global.gc();
      const before = process.memoryUsage();
      const roots = [];
      for (let n = 0; n < retained; n++) {
        const root = read[i]();
        visit(i, root);
        roots.push(root);
      }
      global.gc();
      global.gc();
      const after = process.memoryUsage();
      assert.equal(roots.length, retained);
      return { heap: after.heapUsed - before.heapUsed, rss: after.rss - before.rss };
    }
    const text = json(), bytes = binary();
    const expected = JSON.parse(text);
    assert.deepEqual(expected.markers, []);
    assert.ok(Buffer.isBuffer(bytes));
    assert.deepStrictEqual(openDrawList(bytes).toObject(), expected);
    const checksum = traverse(expected);
    const times = [[], []];
    for (let n = -warmups; n < samples; n++) {
      for (const i of n % 2 ? [1, 0] : [0, 1]) {
        const start = performance.now();
        const actual = visit(i, read[i]());
        const elapsed = performance.now() - start;
        assert.equal(actual, checksum);
        if (n >= 0) times[i].push(elapsed);
      }
    }
    const [jsonMs, binaryMs] = times.map((values) => {
      values.sort((a, b) => a - b);
      return [0.5, 0.95].map((p) => values[Math.ceil(samples * p) - 1]);
    });
    return { jsonBytes: Buffer.byteLength(text), binaryBytes: bytes.length, jsonMs, binaryMs,
      speedup: jsonMs[0] / binaryMs[0], checksum };
  } finally {
    await engine.dispose();
  }
}

const [project, entry, family, size, mode] = process.argv.slice(2);
if (project === "--measure") {
  console.log(JSON.stringify(await measure(entry, family, Number(size), mode)));
} else {
  if (!project) throw new Error("Pass a project with both Node packages installed.");
  for (const name of ["@mermanjs/node", "@mermanjs/node-wasm"]) {
    const installed = resolveInstalledEntrypoint(project, name);
    for (const family of ["flowchart", "sequence"]) {
      for (const size of [4, 32, 128]) {
        const run = (mode) => JSON.parse(execFileSync(process.execPath, [
          "--expose-gc", fileURLToPath(import.meta.url), "--measure", installed, family, String(size), mode,
        ], { encoding: "utf8" }));
        console.log(JSON.stringify({ name, family, size, warmups, samples, retained,
          ...run("timing"), jsonMemory: run("0"), binaryMemory: run("1") }));
      }
    }
  }
}
