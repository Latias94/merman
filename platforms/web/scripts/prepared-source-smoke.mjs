import assert from "node:assert/strict";
import * as core from "../dist/runtime-core.js";
import { bindSurfaceRuntime } from "../dist/surface-runtime.js";
import { paintDrawListToCanvas } from "../examples/draw-list-canvas.mjs";
import { createMockCanvasContext } from "./draw-list-canvas-context.mjs";

function canvasReplay(input) {
  const { ctx, ops } = createMockCanvasContext();
  const summary = paintDrawListToCanvas(ctx, input);
  assert.ok(ops.some(([name]) => name === "stroke"));
  return { summary, ops };
}

function drawListBinarySmoke(api) {
  const shoalState = "stateDiagram-v2\nstate Active {\nA --> B: inside\n}\nOutside --> A: enter\nB --> Exit: leave\nstyle Active fill:#0F172A\n";
  const theme = {
    schema_version: 2,
    extends: "monograph",
    roles: { canvas: "#EEEEEE", "stroke.connector": "#4E5E54" },
    form: { edge_label_bg: "transparent", elevation: "flat" },
  };
  for (const [source, layout] of [
    ["flowchart LR\nAlpha --> Beta", "dagre"],
    ["sequenceDiagram\nAlice->>Bob: 交付 🚀\nBob-->>Alice: 完了 ✅"],
    ["classDiagram\nAlpha --> Beta : uses", "dagre"],
    ["erDiagram\nAlpha ||--o{ Beta : owns", "dagre"],
    ['C4Context\n Person(a, "User")\n System(b, "App")\n Rel(a, b, "Uses")'],
    [shoalState, "shoal"],
  ]) {
    for (const expandMarkers of [false, true]) {
      const options = {
        site_config: { layout, look: "classic", theme: "default", htmlLabels: false, class: { htmlLabels: false }, state: { htmlLabels: false }, flowchart: { htmlLabels: false, curve: "linear" } },
        drawList: { expandMarkers },
        ...(source === shoalState && { theme }),
      };
      const expected = JSON.parse(api.drawListJson(source, options));
      const bytes = api.drawListBinary(source, options);
      assert.ok(bytes instanceof Uint8Array);
      const view = api.openDrawList(bytes);
      assert.deepStrictEqual(view.toObject(), expected, source);
      assert.equal(view.data.buffer, bytes.buffer);
      const padded = new Uint8Array(bytes.length + 7);
      padded.set(bytes, 3);
      const slice = api.openDrawList(padded.subarray(3, 3 + bytes.length));
      assert.equal(slice.data.byteOffset, 3);
      assert.equal(slice.data.buffer, padded.buffer);
      assert.deepStrictEqual(slice.toObject(), expected);
      const drawing = slice.readDrawing();
      assert.equal(drawing.markerCount, expected.markers.length);
      assert.deepStrictEqual(drawing.edgeLayers, expected.edgeLayers);
      let groupIndex = 0;
      for (const group of drawing.groups) {
        const reference = expected.groups[groupIndex++];
        assert.deepStrictEqual(group.items.map(item => item.kind), reference.items.map(item => item.kind));
        for (const item of group.items) {
          const path = item.kind === "windowedPath" ? item.path : item;
          if (path.kind === "path" || item.kind === "windowedPath") {
            assert.equal(path.commands.view, slice);
          }
        }
      }
      assert.equal(groupIndex, expected.groups.length);
      if (expandMarkers) {
        assert.deepStrictEqual(canvasReplay(slice), canvasReplay(expected), source);
      }
      if (source === shoalState && !expandMarkers) {
        assert.ok(expected.edgeLayers.paths.some(row => row.length > 0));
      }
    }
  }
}

function checkBinaryLifetime(api, source, options) {
  for (const [owner, args] of [[api.createRenderSession(), [source]], [api.prepareSource(source, options), []]]) {
    let called = false;
    const bytes = owner.drawListBinaryWithTextMeasurer(...args, () => {
      if (called) return;
      called = true;
      assert.throws(() => owner.drawListBinary(...args), error => error.kind === "reentrant-call");
      owner.dispose();
      assert.throws(() => owner.drawListBinary(...args), /disposed/);
    }, args.length ? options : undefined);
    assert.ok(called);
    owner.dispose();
    assert.throws(() => owner.drawListBinaryWithTextMeasurer(...args, () => undefined), /disposed/);
    assert.equal(api.openDrawList(bytes).toObject().schemaVersion, 1);
  }
}

/** Exercise the built class through the public runtime and the actual wasm-bindgen owner. */
export async function preparedSourceSmoke(api, raw, measurementResult) {
  const { PreparedSource: omitted, ...stale } = raw;
  void omitted;
  const wrongRuntime = bindSurfaceRuntime(async () => stale, { initMerman: core.initMerman, isMermanInitialized: core.isMermanInitialized }, undefined, ["PreparedSource"]);
  await assert.rejects(wrongRuntime.initMerman(), /missing required exports: PreparedSource/);
  assert.equal(wrongRuntime.isMermanInitialized(), false);
  assert.equal(typeof raw.PreparedSource, "function");
  const source = "flowchart LR\nA[Retained] --> B[Output]";
  const options = {
    site_config: { layout: "dagre", look: "classic", htmlLabels: false, flowchart: { htmlLabels: false, curve: "linear" } },
    svg: { diagram_id: "prepared-source" },
  };
  const expiredOptions = { timeout_ms: 0, parse: { suppress_errors: "invalid" } };
  for (const run of [() => api.renderSvg(source, expiredOptions), () => api.prepareSource(source, expiredOptions)]) {
    assert.throws(run, error => error.code_name === "MERMAN_CANCELLED");
  }
  drawListBinarySmoke(api);
  checkBinaryLifetime(api, source, options);
  const prepared = api.prepareSource(source, options);
  const first = prepared.renderSvg();
  assert.equal(first, api.renderSvg(source, options));
  assert.equal(prepared.renderSvgResult().svg, first);
  assert.deepEqual(JSON.parse(prepared.layoutJson()), JSON.parse(api.layoutJson(source, options)));
  assert.deepEqual(JSON.parse(prepared.edgeGeometryJson()), JSON.parse(api.edgeGeometryJson(source, options)));
  const drawList = JSON.parse(prepared.drawListJson());
  assert.equal(drawList.schemaVersion, 1);
  assert.ok(drawList.markers.length > 0);
  assert.deepEqual(JSON.parse(api.drawListJson(source, options)), drawList);
  const markerOptions = { drawList: { expandMarkers: true } };
  const expanded = JSON.parse(api.drawListJson(source, { ...options, ...markerOptions }));
  assert.deepEqual(expanded.markers, []);
  assert.deepEqual(JSON.parse(api.drawListJson(source, JSON.stringify({ ...options, draw_list: { expand_markers: true } }))), expanded);
  assert.deepEqual(JSON.parse(prepared.drawListJson({ draw_list: { expand_markers: true } })), expanded);
  const decode = bytes => api.openDrawList(bytes).toObject();
  assert.deepEqual(decode(prepared.drawListBinary()), drawList);
  assert.deepEqual(decode(prepared.drawListBinary('{"draw_list":{"expand_markers":true}}')), expanded);
  const session = api.createRenderSession();
  try {
    assert.deepEqual(decode(session.drawListBinary(source, { ...options, ...markerOptions })), expanded);
    assert.deepEqual(decode(session.drawListBinaryWithTextMeasurer(source, () => undefined, { ...options, ...markerOptions })), expanded);
    for (const [owner, args] of [[api, [source]], [session, [source]], [prepared, []]]) {
      for (const [invalid, code] of [
        [{ timeout_ms: 0 }, "MERMAN_CANCELLED"],
        [{ drawList: { expandMarkers: 1 } }, "MERMAN_OPTIONS_JSON_ERROR"],
        [{ resources: { limits: { max_layout_json_bytes: 1 } } }, "MERMAN_RESOURCE_LIMIT_EXCEEDED"],
      ]) {
        for (const name of ["drawListJson", "drawListBinary"]) {
          assert.throws(() => owner[name](...args, args.length ? { ...options, ...invalid } : invalid), error =>
            error instanceof api.MermanBindingError && error.code_name === code);
        }
      }
      assert.throws(() => owner.drawListBinary(...args, { drawList: {}, draw_list: {} }), /cannot be used together/);
    }
    assert.deepEqual(JSON.parse(session.drawListJson(source, { ...options, ...markerOptions })), expanded);
    assert.deepEqual(JSON.parse(session.drawListJsonWithTextMeasurer(source, () => undefined, { ...options, ...markerOptions })), expanded);
  } finally {
    session.dispose();
  }
  assert.throws(() => prepared.renderSvg({ timeout_ms: 0 }), error => error.code_name === "MERMAN_CANCELLED");
  assert.equal(prepared.renderSvg(), first);
  assert.throws(() => prepared.renderSvg({ resources: { limits: { max_source_bytes: 1 } } }), error => error.code_name === "MERMAN_RESOURCE_LIMIT_EXCEEDED");
  assert.equal(prepared.renderSvg(), first);
  for (const frozen of [{ parse: { suppress_errors: true } }, { site_config: {} }, { fixed_today: "2030-01-01" }, { fixed_local_offset_minutes: 60 }, { runtime_policy: "deterministic" }]) {
    assert.throws(() => prepared.renderSvg(frozen), error => error.code_name === "MERMAN_OPTIONS_JSON_ERROR");
  }
  let measured = 0;
  const fallback = () => { measured++; return undefined; };
  assert.match(prepared.renderSvgWithTextMeasurer(fallback), /<svg/);
  assert.match(prepared.renderSvgResultWithTextMeasurer(fallback).svg, /<svg/);
  assert.equal(typeof prepared.layoutJsonWithTextMeasurer(fallback), "string");
  assert.equal(typeof prepared.edgeGeometryJsonWithTextMeasurer(fallback), "string");
  assert.deepEqual(JSON.parse(prepared.drawListJsonWithTextMeasurer(fallback, markerOptions)), expanded);
  assert.deepEqual(JSON.parse(api.drawListJsonWithTextMeasurer(source, fallback, { ...options, ...markerOptions })), expanded);
  assert.deepEqual(decode(prepared.drawListBinaryWithTextMeasurer(fallback, markerOptions)), expanded);
  assert.deepEqual(decode(api.drawListBinaryWithTextMeasurer(source, fallback, { ...options, ...markerOptions })), expanded);
  assert.deepEqual(decode(prepared.drawListBinaryWithTextMeasurer(measurementResult)),
    JSON.parse(prepared.drawListJsonWithTextMeasurer(measurementResult)));
  assert.ok(measured > 0);
  const narrowMetrics = prepared.layoutJsonWithTextMeasurer(measurementResult);
  const wideMetrics = prepared.layoutJsonWithTextMeasurer(request => {
    const result = measurementResult(request);
    for (const field of ["width", "length", "raw_width", "bbox_left", "bbox_right"]) {
      if (typeof result[field] === "number") result[field] *= 2;
    }
    return result;
  });
  assert.notEqual(narrowMetrics, wideMetrics, "each output uses its selected host font metrics");

  let reentered = false;
  prepared.renderSvgWithTextMeasurer(() => {
    if (!reentered) {
      reentered = true;
      assert.throws(() => prepared.renderSvg(), error => error.kind === "reentrant-call");
    }
    return undefined;
  });
  assert.equal(reentered, true);
  assert.equal(prepared.renderSvg(), first);
  prepared.dispose();
  prepared.dispose();
  assert.throws(() => prepared.renderSvg(), /disposed/);
  assert.throws(() => prepared.drawListJson(), /disposed/);

  const disposable = api.prepareSource(source, options);
  let disposed = false;
  assert.match(disposable.renderSvgWithTextMeasurer(() => {
    if (!disposed) {
      disposed = true;
      disposable.dispose();
      assert.throws(() => disposable.renderSvg(), /disposed/);
    }
    return undefined;
  }), /<svg/);
  assert.equal(disposed, true);
  disposable.dispose();
  assert.throws(() => disposable.layoutJson(), /disposed/);
  assert.throws(() => api.prepareSource("flowchart LR\nA -->"), error => error.code_name === "MERMAN_PARSE_ERROR");
  if (!api.runtimeCatalog().capabilities.capability_ids.includes("math")) {
    const formula = 'flowchart LR\nA["$$x^2$$"] --> B';
    const missingMath = error => error.code_name === "MERMAN_UNSUPPORTED_OPERATION"
      && error.kind === "missing-capability" && error.capability_id === "math";
    assert.throws(() => api.renderSvg(formula, options), missingMath);
    const parsedFormula = api.prepareSource(formula, options);
    try {
      assert.throws(() => parsedFormula.renderSvg(), missingMath);
    } finally {
      parsedFormula.dispose();
    }
  }
}
