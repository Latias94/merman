import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import test from "node:test";

import {
  REALM_PROTOCOL_VERSION,
  RealmProtocolError,
  type RealmBootIdentity,
  type RealmEngineArtifact,
  type RealmEngineArtifactIdentity,
} from "../../runtime/realm/channel-protocol.ts";
import {
  resolveBenchmarkParentOrigin,
  startBenchmarkRealm,
  validateBenchmarkEngineModule,
} from "./bootstrap.ts";

const adapter = Object.freeze({
  async initialize() {
    throw new Error("test adapter is never initialized");
  },
});

const ENGINE_SOURCE = "export const benchmarkEngineAdapter = {};";
const ENGINE_SHA256 = createHash("sha256").update(ENGINE_SOURCE).digest("hex");
const ENGINE_BYTES = Buffer.byteLength(ENGINE_SOURCE);

const MERMAN_ARTIFACT_IDENTITY: RealmEngineArtifactIdentity = Object.freeze({
  schemaVersion: 1,
  id: "benchmark-merman",
  bytes: ENGINE_BYTES,
  sha256: ENGINE_SHA256,
});

const MERMAID_ARTIFACT_IDENTITY: RealmEngineArtifactIdentity = Object.freeze({
  schemaVersion: 1,
  id: "mermaid",
  bytes: ENGINE_BYTES,
  sha256: ENGINE_SHA256,
});

const BOOT: RealmBootIdentity = Object.freeze({
  kind: "benchmark",
  realmId: "r".repeat(43),
  bootNonce: "b".repeat(43),
});

test("benchmark engine module contracts follow the verified artifact identity", () => {
  assert.doesNotThrow(() =>
    validateBenchmarkEngineModule(
      { benchmarkEngineAdapter: adapter },
      "benchmark-merman",
    ),
  );
  assert.doesNotThrow(() =>
    validateBenchmarkEngineModule(
      {
        benchmarkEngineAdapter: adapter,
        renderWithMermaid() {},
      },
      "mermaid",
    ),
  );

  assert.throws(
    () =>
      validateBenchmarkEngineModule(
        { benchmarkEngineAdapter: adapter },
        "mermaid",
      ),
    RealmProtocolError,
  );
  assert.throws(
    () =>
      validateBenchmarkEngineModule(
        {
          benchmarkEngineAdapter: adapter,
          renderWithMermaid() {},
        },
        "benchmark-merman",
      ),
    RealmProtocolError,
  );
});

test("resolveBenchmarkParentOrigin enforces concrete same-origin and opaque-only wildcard contracts", () => {
  assert.deepEqual(
    resolveBenchmarkParentOrigin("https://play.test", "https://play.test"),
    {
      expectedOrigin: "https://play.test",
      targetOrigin: "https://play.test",
    },
  );
  assert.deepEqual(
    resolveBenchmarkParentOrigin(
      "http://127.0.0.1:4173",
      "http://127.0.0.1:4173",
    ),
    {
      expectedOrigin: "http://127.0.0.1:4173",
      targetOrigin: "http://127.0.0.1:4173",
    },
  );
  assert.deepEqual(resolveBenchmarkParentOrigin(null, "null"), {
    expectedOrigin: null,
    targetOrigin: "*",
  });

  for (const invalidOrigin of [
    "",
    "null",
    "*",
    "https://play.test/",
    "https://play.test/benchmark.html",
    "javascript:alert(1)",
    "data:text/html,hi",
    "file:///tmp/benchmark.html",
  ]) {
    assert.throws(
      () => resolveBenchmarkParentOrigin(invalidOrigin, "https://play.test"),
      RealmProtocolError,
    );
  }

  for (const nonOpaqueSelfOrigin of [
    "https://play.test",
    "http://127.0.0.1:4173",
    "",
  ]) {
    assert.throws(
      () => resolveBenchmarkParentOrigin(null, nonOpaqueSelfOrigin),
      RealmProtocolError,
    );
  }

  for (const mismatchedSelfOrigin of [
    "null",
    "",
    "https://other.test",
    "http://play.test",
  ]) {
    assert.throws(
      () =>
        resolveBenchmarkParentOrigin("https://play.test", mismatchedSelfOrigin),
      RealmProtocolError,
    );
  }
});

test("trusted benchmark realm targets its concrete parent origin and rejects cross-origin INIT", async () => {
  const harness = installChildRealmHarness({ selfOrigin: "https://play.test" });
  try {
    await startBenchmarkRealm(BOOT, MERMAN_ARTIFACT_IDENTITY, "merman", {
      expectedParentOrigin: "https://play.test",
    });

    assert.equal(harness.postedHello.length, 1);
    assert.equal(harness.postedHello[0]?.targetOrigin, "https://play.test");
    assert.deepEqual(harness.postedHello[0]?.message, {
      type: "realm-hello",
      protocol: REALM_PROTOCOL_VERSION,
      ...BOOT,
    });
    assert.equal(harness.messageListenerCount, 1);

    // Cross-origin parent attempting to hijack the trusted realm port is rejected.
    const forgedChannel = createTrackedMessageChannel();
    harness.dispatchMessage({
      data: createInitMessage(BOOT, createMermanArtifact()),
      origin: "https://evil.example",
      source: harness.parentWindow,
      ports: [forgedChannel.port2],
    });
    await flushAsync();
    assert.equal(forgedChannel.port2Closed, true);
    assert.equal(harness.messageListenerCount, 1);
    forgedChannel.port1.close();

    // Non-parent source with matching origin is ignored.
    const wrongSourceChannel = createTrackedMessageChannel();
    harness.dispatchMessage({
      data: createInitMessage(BOOT, createMermanArtifact()),
      origin: "https://play.test",
      source: {},
      ports: [wrongSourceChannel.port2],
    });
    await flushAsync();
    assert.equal(harness.messageListenerCount, 1);
    wrongSourceChannel.port1.close();
    wrongSourceChannel.port2.close();

    // Legitimate same-origin parent completes handshake and cleans up the listener.
    const validChannel = createTrackedMessageChannel();
    const readyMessage = nextPortMessage(validChannel.port1);
    harness.dispatchMessage({
      data: createInitMessage(BOOT, createMermanArtifact()),
      origin: "https://play.test",
      source: harness.parentWindow,
      ports: [validChannel.port2],
    });
    const ready = await readyMessage;
    assert.equal(harness.messageListenerCount, 0);
    assert.deepEqual(ready, {
      type: "realm-ready",
      protocol: REALM_PROTOCOL_VERSION,
      kind: "benchmark",
      realmId: BOOT.realmId,
      realmToken: "t".repeat(43),
      sequence: 0,
      viewport: { width: 800, height: 600 },
    });
    validChannel.port1.close();
    validChannel.port2.close();
  } finally {
    harness.restore();
  }
});

test("trusted benchmark realm rejects null or wildcard expectedParentOrigin before posting hello", async () => {
  const harness = installChildRealmHarness({ selfOrigin: "null" });
  try {
    await assert.rejects(
      startBenchmarkRealm(BOOT, MERMAN_ARTIFACT_IDENTITY, "merman", {
        expectedParentOrigin: "null",
      }),
      RealmProtocolError,
    );
    await assert.rejects(
      startBenchmarkRealm(BOOT, MERMAN_ARTIFACT_IDENTITY, "merman", {
        expectedParentOrigin: "*",
      }),
      RealmProtocolError,
    );
    await assert.rejects(
      startBenchmarkRealm(BOOT, MERMAN_ARTIFACT_IDENTITY, "merman", {
        expectedParentOrigin: "https://play.test",
      }),
      RealmProtocolError,
    );
    assert.equal(harness.postedHello.length, 0);
    assert.equal(harness.messageListenerCount, 0);
  } finally {
    harness.restore();
  }
});

test("trusted benchmark realm fails closed and cleans up listeners on malformed INIT or bad digest", async () => {
  const badDigestHarness = installChildRealmHarness({
    selfOrigin: "https://play.test",
  });
  try {
    await startBenchmarkRealm(BOOT, MERMAN_ARTIFACT_IDENTITY, "merman", {
      expectedParentOrigin: "https://play.test",
    });
    const channel = createTrackedMessageChannel();
    const tamperedArtifact: RealmEngineArtifact = {
      ...createMermanArtifact(),
      source: "export const benchmarkEngineAdapter = [];",
    };
    assert.equal(
      Buffer.byteLength(tamperedArtifact.source),
      MERMAN_ARTIFACT_IDENTITY.bytes,
    );
    badDigestHarness.dispatchMessage({
      data: createInitMessage(BOOT, tamperedArtifact),
      origin: "https://play.test",
      source: badDigestHarness.parentWindow,
      ports: [channel.port2],
    });
    // Wait for async WebCrypto SHA-256 digest verification to reject and close port2.
    await channel.waitForPort2Close();
    assert.equal(channel.port2Closed, true);
    assert.equal(badDigestHarness.messageListenerCount, 0);
    channel.port1.close();
  } finally {
    badDigestHarness.restore();
  }

  const badPortHarness = installChildRealmHarness({
    selfOrigin: "https://play.test",
  });
  try {
    await startBenchmarkRealm(BOOT, MERMAN_ARTIFACT_IDENTITY, "merman", {
      expectedParentOrigin: "https://play.test",
    });
    badPortHarness.dispatchMessage({
      data: createInitMessage(BOOT, createMermanArtifact()),
      origin: "https://play.test",
      source: badPortHarness.parentWindow,
      ports: [],
    });
    await flushAsync();
    assert.equal(badPortHarness.messageListenerCount, 0);
  } finally {
    badPortHarness.restore();
  }
});

test("opaque benchmark realm requires opaque document origin and preserves srcdoc handshake", async () => {
  const nonOpaqueHarness = installChildRealmHarness({
    selfOrigin: "https://play.test",
  });
  try {
    await assert.rejects(
      startBenchmarkRealm(BOOT, MERMAID_ARTIFACT_IDENTITY, "mermaid", {
        expectedParentOrigin: null,
      }),
      RealmProtocolError,
    );
    assert.equal(nonOpaqueHarness.postedHello.length, 0);
    assert.equal(nonOpaqueHarness.messageListenerCount, 0);
  } finally {
    nonOpaqueHarness.restore();
  }

  const opaqueHarness = installChildRealmHarness({ selfOrigin: "null" });
  try {
    await startBenchmarkRealm(BOOT, MERMAID_ARTIFACT_IDENTITY, "mermaid", {
      expectedParentOrigin: null,
    });
    assert.equal(opaqueHarness.postedHello.length, 1);
    assert.equal(opaqueHarness.postedHello[0]?.targetOrigin, "*");

    const channel = createTrackedMessageChannel();
    const readyMessage = nextPortMessage(channel.port1);
    opaqueHarness.dispatchMessage({
      data: createInitMessage(BOOT, createMermaidArtifact()),
      origin: "https://play.test",
      source: opaqueHarness.parentWindow,
      ports: [channel.port2],
    });
    const ready = await readyMessage;
    assert.equal(opaqueHarness.messageListenerCount, 0);
    assert.equal((ready as { type?: unknown }).type, "realm-ready");
    channel.port1.close();
    channel.port2.close();
  } finally {
    opaqueHarness.restore();
  }
});

function createMermanArtifact(): RealmEngineArtifact {
  return {
    ...MERMAN_ARTIFACT_IDENTITY,
    resourceUrl: "https://play.test/assets/merman_wasm_bg.wasm",
    source: ENGINE_SOURCE,
  };
}

function createMermaidArtifact(): RealmEngineArtifact {
  return {
    ...MERMAID_ARTIFACT_IDENTITY,
    resourceUrl: null,
    source: ENGINE_SOURCE,
  };
}

function createInitMessage(
  boot: RealmBootIdentity,
  engineArtifact: RealmEngineArtifact,
) {
  return {
    type: "realm-init",
    protocol: REALM_PROTOCOL_VERSION,
    ...boot,
    realmToken: "t".repeat(43),
    engineArtifact,
  };
}

function createTrackedMessageChannel() {
  const channel = new MessageChannel();
  let port2Closed = false;
  let resolvePort2Closed: (() => void) | null = null;
  const port2ClosedPromise = new Promise<void>((resolve) => {
    resolvePort2Closed = resolve;
  });
  const originalClose = channel.port2.close.bind(channel.port2);
  channel.port2.close = () => {
    port2Closed = true;
    originalClose();
    resolvePort2Closed?.();
  };
  return {
    port1: channel.port1,
    port2: channel.port2,
    waitForPort2Close(timeoutMs = 2_000): Promise<void> {
      if (port2Closed) return Promise.resolve();
      return new Promise((resolve, reject) => {
        const timer = setTimeout(() => {
          reject(
            new Error("Timed out waiting for transferred MessagePort to close."),
          );
        }, timeoutMs);
        void port2ClosedPromise.then(() => {
          clearTimeout(timer);
          resolve();
        });
      });
    },
    get port2Closed() {
      return port2Closed;
    },
  };
}

function nextPortMessage(port: MessagePort): Promise<unknown> {
  return new Promise((resolve) => {
    port.onmessage = (event) => {
      port.onmessage = null;
      resolve(event.data);
    };
    port.start();
  });
}

async function flushAsync(): Promise<void> {
  for (let turn = 0; turn < 10; turn += 1) {
    await new Promise((resolve) => setImmediate(resolve));
  }
}

function installChildRealmHarness({ selfOrigin }: { selfOrigin: string }) {
  const previousWindow = Object.getOwnPropertyDescriptor(globalThis, "window");
  const previousDocument = Object.getOwnPropertyDescriptor(
    globalThis,
    "document",
  );
  const previousElement = Object.getOwnPropertyDescriptor(
    globalThis,
    "HTMLElement",
  );

  class FakeHtmlElement {
    replaceChildren() {}
  }
  const host = new FakeHtmlElement();
  const postedHello: Array<{ message: unknown; targetOrigin: string }> = [];
  const parentWindow = {
    postMessage(message: unknown, targetOrigin: string) {
      postedHello.push({ message, targetOrigin });
    },
  };

  type Listener = Parameters<EventTarget["addEventListener"]>[1];
  type AddOptions = Parameters<EventTarget["addEventListener"]>[2];
  type RemoveOptions = Parameters<EventTarget["removeEventListener"]>[2];
  const listeners = new Map<string, Set<NonNullable<Listener>>>();
  const childWindow = Object.assign(new EventTarget(), {
    innerWidth: 800,
    innerHeight: 600,
    location: { origin: selfOrigin },
    parent: parentWindow,
  });
  const originalAdd = childWindow.addEventListener.bind(childWindow);
  const originalRemove = childWindow.removeEventListener.bind(childWindow);
  childWindow.addEventListener = (
    type: string,
    listener: Listener,
    options?: AddOptions,
  ) => {
    if (listener) {
      const set = listeners.get(type) ?? new Set<NonNullable<Listener>>();
      set.add(listener);
      listeners.set(type, set);
    }
    originalAdd(type, listener, options);
  };
  childWindow.removeEventListener = (
    type: string,
    listener: Listener,
    options?: RemoveOptions,
  ) => {
    if (listener) listeners.get(type)?.delete(listener);
    originalRemove(type, listener, options);
  };

  const fakeDocument = {
    visibilityState: "visible",
    addEventListener() {},
    removeEventListener() {},
    getElementById(id: string) {
      return id === "presentation-host" ? host : null;
    },
  };

  defineGlobal("HTMLElement", FakeHtmlElement);
  defineGlobal("window", childWindow);
  defineGlobal("document", fakeDocument);

  return {
    parentWindow,
    postedHello,
    get messageListenerCount() {
      return listeners.get("message")?.size ?? 0;
    },
    dispatchMessage(init: {
      data: unknown;
      origin: string;
      ports: MessagePort[];
      source: unknown;
    }) {
      const event = new Event("message");
      Object.defineProperties(event, {
        data: { value: init.data },
        origin: { value: init.origin },
        ports: { value: init.ports },
        source: { value: init.source },
      });
      childWindow.dispatchEvent(event);
    },
    restore() {
      restoreGlobal("window", previousWindow);
      restoreGlobal("document", previousDocument);
      restoreGlobal("HTMLElement", previousElement);
    },
  };
}

function defineGlobal(name: string, value: unknown) {
  Object.defineProperty(globalThis, name, {
    configurable: true,
    writable: true,
    value,
  });
}

function restoreGlobal(name: string, descriptor?: PropertyDescriptor) {
  if (descriptor) Object.defineProperty(globalThis, name, descriptor);
  else Reflect.deleteProperty(globalThis, name);
}
