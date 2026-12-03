import assert from "node:assert/strict";
import * as core from "../dist/runtime-core.js";
import { bindSurfaceRuntime } from "../dist/surface-runtime.js";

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
  const session = api.createRenderSession();
  try {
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
