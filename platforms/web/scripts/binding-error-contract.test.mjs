import assert from "node:assert/strict";
import test from "node:test";
import { MessageChannel } from "node:worker_threads";

import { callWasm } from "../dist/binding-error.js";
import { MermanBindingError } from "../dist/index.js";
import {
  isBindingErrorPayload,
  isBindingStatusCodeName,
} from "../dist/public-catalog.js";

test("WASM binding failures are Errors with every payload field still enumerable", () => {
  const payload = {
    version: 1,
    ok: false,
    code: 5,
    code_name: "MERMAN_PARSE_ERROR",
    kind: "generic",
    capability_id: null,
    details: { diagnostic: { code: "parse", span: null, field: null, diagram_type: null } },
    message: "invalid diagram",
  };
  assert.throws(() => callWasm(() => { throw payload; }), (error) => {
    assert.ok(error instanceof Error);
    assert.ok(error instanceof MermanBindingError);
    assert.equal(String(error), "MermanBindingError: invalid diagram");
    assert.match(error.stack, /MermanBindingError: invalid diagram/);
    assert.deepEqual({ ...error }, payload);
    assert.deepEqual(JSON.parse(JSON.stringify(error)), payload);
    assert.equal(isBindingErrorPayload(error), true);
    assert.throws(() => callWasm(() => { throw error; }), (rethrown) => rethrown === error);
    return true;
  });
});

test("spreading a MermanBindingError preserves structured payload fields across MessageChannel", async () => {
  const payload = {
    version: 1,
    ok: false,
    code: 1,
    code_name: "MERMAN_INVALID_ARGUMENT",
    kind: "generic",
    capability_id: null,
    details: { diagnostic: { code: "svg.pipeline", span: null, field: "svg.pipeline", diagram_type: null } },
    message: "unsupported SVG pipeline",
  };
  let caught;
  try {
    callWasm(() => { throw payload; });
  } catch (error) {
    caught = error;
  }
  assert.ok(caught instanceof MermanBindingError);

  const { port1, port2 } = new MessageChannel();
  try {
    const received = await new Promise((resolve) => {
      port2.once("message", resolve);
      port1.postMessage({ ...caught });
    });
    assert.equal(isBindingErrorPayload(received), true);
    assert.deepEqual(received, payload);
  } finally {
    port1.close();
    port2.close();
  }
});

test("WASM boundaries do not replace unrelated failures", () => {
  for (const failure of [new TypeError("bad input"), { message: "other failure" }, "failure"]) {
    assert.throws(() => callWasm(() => { throw failure; }), (error) => error === failure);
  }
});

test("binding error contract accepts operation statuses and cancellation-only details", () => {
  assert.equal(isBindingStatusCodeName("MERMAN_BUSY"), true);
  assert.equal(isBindingStatusCodeName("MERMAN_CANCELLED"), true);

  const cancellationError = {
    version: 1,
    ok: false,
    code: 12,
    code_name: "MERMAN_CANCELLED",
    kind: "generic",
    capability_id: null,
    details: {
      cancellation: {
        reason: "deadline_exceeded",
        phase: "admission",
      },
    },
    message: "operation cancelled during admission: deadline exceeded",
  };

  assert.equal(isBindingErrorPayload(cancellationError), true);
  assert.equal(
    isBindingErrorPayload({
      ...cancellationError,
      details: {
        cancellation: {
          ...cancellationError.details.cancellation,
          phase: undefined,
        },
      },
    }),
    false,
  );

  assert.equal(
    isBindingErrorPayload({
      ...cancellationError,
      details: {
        diagnostic: {
          code: "parse",
          span: { start: -1, end: 0, kind: "exact" },
          field: null,
          diagram_type: null,
        },
      },
      code_name: "MERMAN_PARSE_ERROR",
    }),
    false,
  );
  assert.equal(
    isBindingErrorPayload({
      ...cancellationError,
      details: {
        cancellation: {
          reason: "requested",
          phase: "admission",
        },
      },
      code_name: "MERMAN_PARSE_ERROR",
    }),
    false,
  );
  assert.equal(
    isBindingErrorPayload({
      ...cancellationError,
      details: {
        cancellation: {
          reason: "not-a-reason",
          phase: "admission",
        },
      },
    }),
    false,
  );
  assert.equal(
    isBindingErrorPayload({
      ...cancellationError,
      code: 5,
    }),
    false,
  );
  assert.equal(
    isBindingErrorPayload({
      ...cancellationError,
      kind: "missing-capability",
      capability_id: "svg-png",
    }),
    false,
  );
  assert.equal(
    isBindingErrorPayload({
      ...cancellationError,
      capability_id: "svg-png",
    }),
    false,
  );
  assert.equal(
    isBindingErrorPayload({
      ...cancellationError,
      details: {
        ...cancellationError.details,
        resource: {
          cause: "ceiling",
          limit_id: "max_svg_bytes",
          phase: "render",
          actual: 2,
          max: 1,
          profile: "constrained",
        },
      },
    }),
    false,
  );

  assert.equal(
    isBindingErrorPayload({
      version: 1,
      ok: false,
      code: 5,
      code_name: "MERMAN_PARSE_ERROR",
      kind: "generic",
      capability_id: null,
      details: {
        future_context: {
          source: "future-schema",
        },
      },
      message: "future additive details remain forward compatible",
    }),
    true,
  );
});

test("binding error contract preserves optional ASCII diagnostic context", () => {
  const diagnostic = {
    code: "merman.ascii.width_overflow",
    span: null,
    field: null,
    diagram_type: "flowchart-v2",
    requested_max_width: 10,
    actual_width: 42,
    width_profile: "unicode",
    fallback_reason: null,
  };
  const error = {
    version: 1,
    ok: false,
    code: 6,
    code_name: "MERMAN_RENDER_ERROR",
    kind: "generic",
    capability_id: null,
    details: { diagnostic },
    message: "ASCII output exceeds the requested width",
  };

  assert.equal(isBindingErrorPayload(error), true);
  assert.equal(
    isBindingErrorPayload({
      ...error,
      details: {
        diagnostic: {
          code: diagnostic.code,
          span: diagnostic.span,
          field: diagnostic.field,
          diagram_type: diagnostic.diagram_type,
        },
      },
    }),
    true,
  );
  for (const invalidDiagnostic of [
    { ...diagnostic, requested_max_width: -1 },
    { ...diagnostic, actual_width: 42.5 },
    { ...diagnostic, width_profile: 7 },
    { ...diagnostic, fallback_reason: false },
  ]) {
    assert.equal(
      isBindingErrorPayload({
        ...error,
        details: { diagnostic: invalidDiagnostic },
      }),
      false,
    );
  }
});
