import assert from "node:assert/strict";
import test from "node:test";

import { assertBrowserRuntime } from "../dist/surface-runtime.js";

test("browser package access follows the realm rather than the presence of Node", (context) => {
  const globals = ["window", "document", "Deno", "Bun", "WorkerGlobalScope"];
  context.after(() => {
    for (const name of globals) delete globalThis[name];
    delete process.type;
  });

  assert.throws(assertBrowserRuntime, /require a browser/);
  for (const server of ["Bun", "Deno"]) {
    globalThis[server] = {};
    assert.throws(assertBrowserRuntime, /require a browser/);
    delete globalThis[server];
  }

  Object.assign(globalThis, { window: {}, document: {} });
  assert.doesNotThrow(assertBrowserRuntime);
  delete globalThis.window;
  delete globalThis.document;

  process.type = "browser";
  assert.throws(assertBrowserRuntime, /require a browser/);
  process.type = "renderer";
  assert.doesNotThrow(assertBrowserRuntime);
  delete process.type;

  globalThis.WorkerGlobalScope = class {
    static [Symbol.hasInstance](candidate) {
      return candidate === globalThis;
    }
  };
  assert.doesNotThrow(assertBrowserRuntime);
});
