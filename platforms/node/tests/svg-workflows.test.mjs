import assert from "node:assert/strict";
import { createRequire } from "node:module";
import test from "node:test";

import { loadNodeWasmTransport } from "../src/candidates/wasm.mjs";
import { createNodeEngine } from "../src/engine.mjs";
import { MermanDisposedError, MermanOperationError } from "../src/errors.mjs";
import { rememberInstalledWasmSvgResponse, wrapNativeBinding } from "../src/native-loader.mjs";

const require = createRequire(import.meta.url);
const source = "---\nconfig:\n  look: classic\n  htmlLabels: false\n  flowchart:\n    htmlLabels: false\n    curve: linear\n---\nflowchart LR\nA[你好] -->|Notify| B[End]";
const unsupported = "gantt\ndateFormat YYYY-MM-DD\nsection Work\nFirst :a, 2026-01-01, 1d";
const compact = { diagramId: "preview", layout: { backend: "shoal" }, svg: { profile: "compact" } };
const compactV4 = { version: 4, layout: compact.layout, svg: { diagram_id: "preview", profile: "compact" } };
const verifyCancelled = (error, reason) => {
  assert.equal(error.code, "MERMAN_CANCELLED");
  assert.equal(error.cancellationDetails.reason, reason);
  return true;
};

for (const [candidate, bindingPath] of [
  ["napi", process.env.MERMAN_TEST_NAPI_BINDING],
  ["node-wasm", process.env.MERMAN_TEST_WASM_BINDING],
]) {
  test(`${candidate} SVG workflows run through the actual candidate`, { skip: !bindingPath }, async (context) => {
    const binding = require(bindingPath);
    const loadTransport = candidate === "napi"
      ? (options, packs) => wrapNativeBinding(binding, options, packs, { directSvgAddon: true })
      : async (options, packs) => rememberInstalledWasmSvgResponse(await loadNodeWasmTransport(options, {
        modulePath: bindingPath, loadModule: () => binding, directSvgResponse: true,
      }, packs));
    const engine = await createNodeEngine({ eagerInit: true }, { loadTransport, candidate });
    context.after(() => engine.dispose());
    engine.warmup();

    const parity = engine.renderSvgSync(source);
    const rendered = engine.renderSvgSync(source, compact);
    assert.match(rendered, /<svg\b[^>]*\bid="preview"/);
    assert.match(rendered, /你好/);
    assert.ok(rendered.length < parity.length);
    assert.equal(engine.renderSvgSync(source, { svg: { profile: "parity" } }), parity);
    assert.equal(engine.renderSvgSync(source, { options: compactV4 }), rendered);
    assert.equal(await engine.renderSvg(source, { optionsJson: JSON.stringify(compactV4) }), rendered);
    assert.equal(await engine.renderSvg(source, compact), rendered);
    assert.deepEqual(engine.renderSvgBufferSync(source, compact), Buffer.from(rendered));
    assert.deepEqual(engine.renderSvgBufferSync(source, { options: compactV4 }), Buffer.from(rendered));
    assert.throws(() => engine.renderSvgSync(source, { svg: { profile: "invalid" } }), TypeError);
    assert.throws(() => engine.renderSvgSync(source, { diagramId: "\ud800" }), { code: "MERMAN_INVALID_TRANSPORT" });
    assert.throws(() => engine.prepare("\ud800"), { code: "MERMAN_INVALID_TRANSPORT" });
    assert.throws(() => engine.renderSvgBufferSync(source, { timeoutMs: 0 }), (error) => verifyCancelled(error, "deadline_exceeded"));
    assert.throws(() => engine.renderSvgSync(unsupported, compact), { code: "MERMAN_UNSUPPORTED_OPERATION" });

    if (candidate === "napi") {
      const native = new binding.NativeEngine("{}");
      context.after(() => native.dispose());
      assert.throws(() => native.executeSvgTypedSync(source, "\udc00"), /isolated UTF-16 surrogate/);
      assert.throws(() => native.executeSvgTypedSync(source, undefined, -1), /timeoutMs must be an integer/);
      assert.deepEqual(native.executeSvgBufferTypedSync(source, "preview", undefined, "shoal", "compact"), Buffer.from(rendered));
    }

    const shoalSource = source.replace("config:\n", "config:\n  layout: shoal\n");
    const preparedOptions = { diagramId: compact.diagramId, svg: compact.svg };
    const prepared = engine.prepare(shoalSource);
    context.after(() => prepared.dispose());
    assert.equal(prepared.renderSvgSync(), engine.renderSvgSync(shoalSource));
    assert.deepEqual(prepared.renderSvgBufferSync(preparedOptions), Buffer.from(rendered));
    assert.equal(prepared.renderSvgSync({ options: { version: 4, svg: compactV4.svg } }), rendered);
    assert.throws(() => prepared.renderSvgSync(compact), { code: "MERMAN_OPTIONS_JSON_ERROR" });
    assert.throws(() => prepared.renderSvgSync({ timeoutMs: 0 }), (error) => verifyCancelled(error, "deadline_exceeded"));

    const batch = [
      { source, options: compact },
      { source, options: { timeoutMs: 0 } },
      { source: 42 },
      { source: unsupported, options: compact },
      { source },
    ];
    for (const results of [engine.renderBatchSync(batch), await engine.renderBatch(batch)]) {
      assert.deepEqual(results[0], { ok: true, svg: rendered });
      assert.equal(results[1].ok, false);
      assert.ok(results[1].error instanceof MermanOperationError);
      verifyCancelled(results[1].error, "deadline_exceeded");
      assert.ok(results[2].error instanceof TypeError);
      assert.equal(results[3].error.code, "MERMAN_UNSUPPORTED_OPERATION");
      assert.deepEqual(results[4], { ok: true, svg: parity });
    }
    assert.throws(() => engine.renderBatchSync(Array(65).fill({ source })), /64-item limit/);
    const oversized = "x".repeat(6 * 1024 * 1024);
    assert.throws(() => engine.renderBatchSync([{ source: oversized }, { source: oversized }]), /aggregate request/);

    const first = engine.renderBatch([{ source }]);
    const queued = new AbortController();
    const queuedBatch = engine.renderBatch([{ source }], { signal: queued.signal });
    queued.abort();
    await assert.rejects(queuedBatch, { name: "AbortError" });
    assert.deepEqual(await first, [{ ok: true, svg: parity }]);

    const active = new AbortController();
    const count = candidate === "napi" ? 64 : 1;
    const activeBatch = engine.renderBatch(Array(count).fill({ source }), { signal: active.signal });
    await Promise.resolve();
    active.abort();
    const results = await activeBatch;
    if (candidate === "napi") {
      const interrupted = results.filter((item) => !item.ok);
      assert.ok(interrupted.length > 0);
      interrupted.forEach(({ error }) => verifyCancelled(error, "requested"));
    } else {
      assert.deepEqual(results, [{ ok: true, svg: parity }]);
    }

    await engine.dispose();
    assert.equal(prepared.renderSvgSync(preparedOptions), rendered);
    prepared[Symbol.dispose]();
    prepared.dispose();
    assert.throws(() => prepared.renderSvgBufferSync(), MermanDisposedError);
    assert.throws(() => engine.warmup(), MermanDisposedError);
  });
}
