import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";

import { loadNativeTransport } from "../src/candidates/native.mjs";
import {
  loadNodeWasmTransport,
  nodeWasmModuleSpecifier,
} from "../src/candidates/wasm.mjs";
import {
  loadNativeBinding,
  nodeLoaderPackageVersion,
  nativePackageName,
  resolveNodeTarget,
  supportsDirectNativeSvg,
  wrapNativeBinding,
} from "../src/native-loader.mjs";
import {
  MermanDisposedError,
  MermanInvalidTransportError,
  MermanMissingPlatformPackageError,
  MermanNativeLoadError,
  MermanOperationError,
  MermanUnsupportedTargetError,
  NODE_TRANSPORT_LIMITS,
  NODE_WIRE_CONTRACT,
  validateTransportIdentityJson,
} from "../src/errors.mjs";
import { CAPABILITY_DESCRIPTOR_DIGEST } from "../src/generated/capability-surface.mjs";
import { nodePackageLocalLayout, nodeWireContract } from "../src/transport-contract.mjs";

const nodeRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

function transportIdentity(transportKind, overrides = {}) {
  return {
    schema_version: 1,
    package_id: NODE_WIRE_CONTRACT.package_id,
    artifact_id: NODE_WIRE_CONTRACT.artifact_id,
    package_version: nodeLoaderPackageVersion(),
    transport_kind: transportKind,
    transport_api_version: NODE_WIRE_CONTRACT.transport_api_version,
    binding_result_payload_version: NODE_WIRE_CONTRACT.binding_result_payload_version,
    capability_descriptor_digest: CAPABILITY_DESCRIPTOR_DIGEST,
    wire_contract: NODE_WIRE_CONTRACT,
    ...overrides,
  };
}

function transportIdentityJson(transportKind, overrides = {}) {
  return JSON.stringify(transportIdentity(transportKind, overrides));
}

const glibcReport = { header: { glibcVersionRuntime: "2.39" }, sharedObjects: [] };
const muslReport = {
  header: {},
  sharedObjects: ["/lib/ld-musl-x86_64.so.1"],
};

test("native handshake accepts outlined SVG while the WASM handshake rejects it", async () => {
  const wire = structuredClone(NODE_WIRE_CONTRACT);
  wire.artifact.capability_ids.push("outlined-svg");
  wire.artifact.capability_ids.sort();
  const binding = {
    transportIdentityJson: () => transportIdentityJson("napi", { wire_contract: wire }),
    NativeEngine: class {
      execute() {}
      executeSync() {}
      metadataJson() { return "{}"; }
      runtimeCatalogJson() { return JSON.stringify({ package_version: nodeLoaderPackageVersion() }); }
      dispose() {}
    },
  };
  const transport = await wrapNativeBinding(binding, "{}");
  await transport.dispose();
  assert.throws(() => validateTransportIdentityJson(
    transportIdentityJson("wasm", { wire_contract: wire }),
    { expectedTransport: "wasm", expectedPackageVersion: nodeLoaderPackageVersion() },
  ), MermanInvalidTransportError);
});

test("native loader admits only the matching private layout identity", async () => {
  for (const localLayout of ["grid", "layered"]) {
    let constructed = 0;
    const binding = {
      transportIdentityJson: () => transportIdentityJson("napi", {
        wire_contract: nodeWireContract(localLayout),
      }),
      NativeEngine: class {
        constructor() { constructed += 1; }
        execute() {}
        executeSync() {}
        metadataJson() { return "{}"; }
        runtimeCatalogJson() { return JSON.stringify({ package_version: nodeLoaderPackageVersion() }); }
        dispose() {}
      },
    };
    const other = localLayout === "grid" ? "layered" : "grid";
    for (const wrongLayout of [null, other]) {
      await assert.rejects(
        wrapNativeBinding(binding, "{}", undefined, { localLayout: wrongLayout }),
        /candidate module identity is incompatible/i,
      );
    }
    assert.equal(constructed, 0);
    const transport = await wrapNativeBinding(binding, "{}", undefined, { localLayout });
    assert.equal(constructed, 1);
    await transport.dispose();
  }
});

test("local layout markers require a private package with one recognized selection", () => {
  assert.equal(nodePackageLocalLayout({ private: true, mermanLocalShoal: true }), "shoal");
  assert.equal(nodePackageLocalLayout({ private: true, mermanLocalLayout: "grid" }), "grid");
  assert.equal(nodePackageLocalLayout({ private: true, mermanLocalLayout: "layered" }), "layered");
  assert.equal(nodePackageLocalLayout({ private: true }), null);
  for (const manifest of [
    { mermanLocalLayout: "grid" },
    { private: true, mermanLocalLayout: "elk" },
    { private: true, mermanLocalLayout: "grid", mermanLocalShoal: true },
    { private: true, mermanLocalLayout: "layered", publishConfig: { access: "public" } },
  ]) {
    assert.throws(() => nodePackageLocalLayout(manifest), /invalid private local layout marker/i);
  }
});

test("Node WASM module specifiers classify paths before generic URL schemes", () => {
  assert.equal(
    nodeWasmModuleSpecifier(String.raw`F:\repo\binding.js`),
    "file:///F:/repo/binding.js",
  );
  assert.equal(
    nodeWasmModuleSpecifier("C:/repo/binding.js"),
    "file:///C:/repo/binding.js",
  );
  assert.equal(
    nodeWasmModuleSpecifier(String.raw`C:\repo\diagram #1?.js`),
    "file:///C:/repo/diagram%20%231%3F.js",
  );
  assert.equal(
    nodeWasmModuleSpecifier("file:///opt/merman/binding.js"),
    "file:///opt/merman/binding.js",
  );
  assert.equal(
    nodeWasmModuleSpecifier("https://example.invalid/binding.js"),
    "https://example.invalid/binding.js",
  );

  const relative = nodeWasmModuleSpecifier("fixtures/binding.js", { cwd: nodeRoot });
  assert.equal(
    path.relative(nodeRoot, fileURLToPath(relative)).split(path.sep).join("/"),
    "fixtures/binding.js",
  );
  const posixPath = "/opt/merman/binding.js";
  assert.equal(
    nodeWasmModuleSpecifier(posixPath),
    pathToFileURL(path.resolve(posixPath)).href,
  );
});

test("target resolution distinguishes OS, CPU, and Linux libc", () => {
  assert.equal(
    resolveNodeTarget({ platform: "darwin", arch: "arm64" }),
    "darwin-arm64",
  );
  assert.equal(
    resolveNodeTarget({ platform: "darwin", arch: "x64" }),
    "darwin-x64",
  );
  assert.equal(
    resolveNodeTarget({ platform: "linux", arch: "x64", report: glibcReport }),
    "linux-x64-gnu",
  );
  assert.equal(
    resolveNodeTarget({ platform: "linux", arch: "x64", report: muslReport }),
    "linux-x64-musl",
  );
  assert.equal(
    resolveNodeTarget({ platform: "win32", arch: "x64" }),
    "win32-x64-msvc",
  );
  assert.equal(
    resolveNodeTarget({ platform: "linux", arch: "arm64", report: glibcReport }),
    "linux-arm64-gnu",
  );
  assert.equal(
    resolveNodeTarget({ platform: "linux", arch: "arm64", report: {
      header: {}, sharedObjects: ["/lib/ld-musl-aarch64.so.1"],
    } }),
    "linux-arm64-musl",
  );
  assert.throws(
    () => resolveNodeTarget({
      platform: "linux", arch: "x64", report: { header: {} },
      linuxFilesystem: { existsSync: () => false, readFileSync: () => "" },
    }),
    /cannot determine Linux libc/i,
  );
  assert.throws(
    () => resolveNodeTarget({ platform: "linux", arch: "riscv64", report: glibcReport }),
    (error) => error instanceof MermanUnsupportedTargetError && /node-wasm explicitly/.test(error.message),
  );
});

test("Linux libc falls back to process maps or unambiguous filesystem markers", () => {
  const detect = (arch, files, maps) => resolveNodeTarget({
    platform: "linux",
    arch,
    report: null,
    linuxFilesystem: {
      existsSync: (filename) => files.includes(filename),
      readFileSync(filename) {
        assert.equal(filename, "/proc/self/maps");
        if (!maps) throw new Error("procfs unavailable");
        return maps;
      },
    },
  });
  const muslLoader = "/lib/ld-musl-x86_64.so.1";
  const glibcLoader = "/lib64/ld-linux-x86-64.so.2";
  assert.equal(detect("x64", [muslLoader, glibcLoader], `1000-2000 r-xp 0 00:00 0 ${glibcLoader}\n`), "linux-x64-gnu");
  assert.equal(detect("x64", [muslLoader, glibcLoader], `1000-2000 r-xp 0 00:00 0 ${muslLoader}\n`), "linux-x64-musl");
  assert.equal(detect("arm64", ["/lib/ld-musl-aarch64.so.1"]), "linux-arm64-musl");
  assert.equal(detect("x64", ["/etc/alpine-release"]), "linux-x64-musl");
  assert.equal(detect("x64", [glibcLoader]), "linux-x64-gnu");
  assert.equal(detect("x64", [glibcLoader, "/etc/alpine-release"]), "linux-x64-gnu");
  assert.throws(() => detect("x64", [muslLoader, glibcLoader]), /refusing to guess/);
});

test("the loader resolves one target-specific package and no browser package", () => {
  const requested = [];
  const binding = { NativeEngine: class NativeEngine {} };
  const loaded = loadNativeBinding({
    platform: "darwin",
    arch: "arm64",
    loadPackage(packageName) {
      requested.push(packageName);
      return binding;
    },
  });

  assert.equal(loaded, binding);
  assert.deepEqual(requested, ["@mermanjs/node-darwin-arm64"]);
  assert.equal(nativePackageName("linux-x64-musl"), "@mermanjs/node-linux-x64-musl");
  for (const [report, target] of [[glibcReport, "linux-arm64-gnu"], [muslReport, "linux-arm64-musl"]]) {
    requested.length = 0;
    assert.equal(loadNativeBinding({
      platform: "linux", arch: "arm64", report,
      loadPackage(name) { requested.push(name); return binding; },
    }), binding);
    assert.deepEqual(requested, [`@mermanjs/node-${target}`]);
  }
});

test("the native loader diagnoses installed packages that fail dynamic loading", () => {
  const loaderFailure = Object.assign(
    new Error("/lib64/libm.so.6: version `GLIBC_2.35' not found"),
    { code: "ERR_DLOPEN_FAILED" },
  );
  assert.throws(
    () =>
      loadNativeBinding({
        platform: "linux",
        arch: "x64",
        report: glibcReport,
        loadPackage: () => {
          throw loaderFailure;
        },
      }),
    (error) => {
      assert.ok(error instanceof MermanNativeLoadError);
      assert.equal(error.code, "MERMAN_NATIVE_LOAD_ERROR");
      assert.equal(error.packageName, "@mermanjs/node-linux-x64-gnu");
      assert.equal(error.target, "linux-x64-gnu");
      assert.equal(error.cause, loaderFailure);
      assert.match(error.message, /ABI|shared-library/i);
      assert.match(error.message, /node-wasm/);
      return true;
    },
  );
});

test("the native loader reads its expected version from its own package manifest", () => {
  const manifest = JSON.parse(readFileSync(path.join(nodeRoot, "package.json"), "utf8"));
  assert.equal(nodeLoaderPackageVersion(), manifest.version);
});

test("the native loader accepts and caches an exact-version runtime catalog", async () => {
  let catalogReads = 0;
  class NativeEngine {
    execute() {}
    executeSync() {}
    executeSvg() { assert.fail("the injected binding must use the wire transport"); }
    executeSvgSync() { assert.fail("the injected binding must use the wire transport"); }
    executeDrawList() { assert.fail("the injected binding must use the wire transport"); }
    executeDrawListSync() { assert.fail("the injected binding must use the wire transport"); }
    metadataJson(id) {
      return JSON.stringify({ id });
    }
    runtimeCatalogJson() {
      catalogReads += 1;
      return JSON.stringify({ package_version: nodeLoaderPackageVersion() });
    }
  }

  const transport = await loadNativeTransport("{}", {
    loadPackage: () => ({
      NativeEngine,
      transportIdentityJson: () => transportIdentityJson("napi"),
    }),
  });
  assert.equal(catalogReads, 1);
  assert.equal(
    JSON.parse(transport.runtimeCatalogJson()).package_version,
    nodeLoaderPackageVersion(),
  );
  assert.equal(catalogReads, 1);
  assert.equal(transport.executeSvg, undefined);
  assert.equal(transport.executeSvgSync, undefined);
  assert.equal(transport.executeDrawList, undefined);
  assert.equal(transport.executeDrawListSync, undefined);
  assert.equal(supportsDirectNativeSvg(transport), false);
  await transport.dispose();
});

test("the native SVG transport forwards source, options, and controls separately", async () => {
  const source = 'flowchart TD\r\nA["你好 🧪"]\r\n%% "\\\t\0';
  const optionsJson = '{"svg":{"diagram_id":"unicode-🧪"}}';
  const signal = new AbortController().signal;
  class NativeEngine {
    execute() { assert.fail("expected direct SVG input"); }
    executeSync() { assert.fail("expected direct SVG input"); }
    runtimeCatalogJson() { return JSON.stringify({ package_version: nodeLoaderPackageVersion() }); }
    metadataJson() {}
    async executeSvg(...args) {
      assert.deepEqual(args, [source, optionsJson, signal, 1]);
      return "<svg />";
    }
    executeSvgSync(...args) {
      assert.deepEqual(args, [source, undefined, 0]);
      return "<svg />";
    }
  }
  const binding = { NativeEngine, transportIdentityJson: () => transportIdentityJson("napi") };
  const transport = await wrapNativeBinding(binding, "{}", undefined, { directSvgAddon: true });
  assert.equal(await transport.executeSvg(source, optionsJson, signal, 1), "<svg />");
  assert.equal(transport.executeSvgSync(source, undefined, 0), "<svg />");
  await transport.dispose();
  assert.throws(() => transport.executeSvgSync(source), MermanDisposedError);

  class IncompleteEngine extends NativeEngine {
    executeSvgSync = undefined;
  }
  await assert.rejects(
    wrapNativeBinding({ ...binding, NativeEngine: IncompleteEngine }, "{}", undefined, { directSvgAddon: true }),
    (error) => error instanceof MermanInvalidTransportError && /direct SVG contract/.test(error.message),
  );
});

test("the native DrawList transport forwards source, options, and controls separately when present", async () => {
  const source = 'flowchart TD\r\nA["你好 🧪"]\r\n%% "\\\t\0';
  const optionsJson = '{"draw_list":{"expand_markers":true}}';
  const signal = new AbortController().signal;
  class BaseNativeEngine {
    execute() { assert.fail("expected direct input"); }
    executeSync() { assert.fail("expected direct input"); }
    runtimeCatalogJson() { return JSON.stringify({ package_version: nodeLoaderPackageVersion() }); }
    metadataJson() {}
    async executeSvg() { return "<svg />"; }
    executeSvgSync() { return "<svg />"; }
  }
  class DrawListNativeEngine extends BaseNativeEngine {
    async executeDrawList(...args) {
      assert.deepEqual(args, [source, optionsJson, signal, 1]);
      return '{"schema_version":1}';
    }
    executeDrawListSync(...args) {
      assert.deepEqual(args, [source, undefined, 0]);
      return '{"schema_version":1}';
    }
  }
  const binding = {
    NativeEngine: DrawListNativeEngine,
    transportIdentityJson: () => transportIdentityJson("napi"),
  };
  const transport = await wrapNativeBinding(binding, "{}", undefined, { directSvgAddon: true });
  assert.equal(await transport.executeDrawList(source, optionsJson, signal, 1), '{"schema_version":1}');
  assert.equal(transport.executeDrawListSync(source, undefined, 0), '{"schema_version":1}');
  await transport.dispose();
  assert.throws(() => transport.executeDrawListSync(source), MermanDisposedError);

  const svgOnlyTransport = await wrapNativeBinding(
    { ...binding, NativeEngine: BaseNativeEngine },
    "{}",
    undefined,
    { directSvgAddon: true },
  );
  assert.equal(svgOnlyTransport.executeDrawList, undefined);
  assert.equal(svgOnlyTransport.executeDrawListSync, undefined);
  await svgOnlyTransport.dispose();
});

test("binary producers are probed per method independently of direct SVG", async () => {
  const signal = new AbortController().signal;
  const bytes = Buffer.from("MDLB");
  class Candidate {
    execute() { assert.fail("wire"); }
    executeSync() { assert.fail("wire"); }
    metadataJson() {}
    runtimeCatalogJson() { return JSON.stringify({ package_version: nodeLoaderPackageVersion() }); }
  }
  class NativeEngine extends Candidate {
    async executeDrawListBinary(...args) {
      assert.deepEqual(args, ["request", signal, 9]);
      return bytes;
    }
  }
  class WasmEngine extends Candidate {
    executeDrawListBinarySync(...args) {
      assert.deepEqual(args, ["request", 9]);
      return new Uint8Array(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    }
  }
  const native = await wrapNativeBinding({ NativeEngine, transportIdentityJson: () => transportIdentityJson("napi") }, "{}");
  const wasm = await loadNodeWasmTransport("{}", {
    modulePath: "candidate:node-wasm",
    loadModule: async () => ({ WasmEngine, transportIdentityJson: () => transportIdentityJson("wasm") }),
  });
  assert.equal(native.executeDrawListBinarySync, undefined);
  assert.equal(wasm.executeDrawListBinary, undefined);
  assert.equal(await native.executeDrawListBinary("request", signal, 9), bytes);
  const view = wasm.executeDrawListBinarySync("request", 9);
  assert.ok(Buffer.isBuffer(view));
  assert.equal(view.buffer, bytes.buffer);
  assert.deepEqual(view, bytes);
  await native.dispose();
  await wasm.dispose();
  await assert.rejects(native.executeDrawListBinary("request"), MermanDisposedError);
  assert.throws(() => wasm.executeDrawListBinarySync("request"), MermanDisposedError);
});

test("candidate version preflight accepts bounded catalog text only", async () => {
  const catalog = { package_version: nodeLoaderPackageVersion() };
  const text = JSON.stringify(catalog);
  const exactCatalog = text + " ".repeat(
    NODE_TRANSPORT_LIMITS.runtime_catalog.max_utf8_bytes - Buffer.byteLength(text),
  );
  for (const kind of ["napi", "wasm"]) {
    let value = exactCatalog;
    let disposeCalls = 0;
    class CandidateEngine {
      execute() {}
      executeSync() {}
      metadataJson() {}
      runtimeCatalogJson() { return value; }
      dispose() { disposeCalls += 1; }
    }
    const binding = {
      NativeEngine: CandidateEngine,
      WasmEngine: CandidateEngine,
      transportIdentityJson: () => transportIdentityJson(kind),
    };
    const load = () => kind === "napi"
      ? loadNativeTransport("{}", { loadPackage: () => binding })
      : loadNodeWasmTransport("{}", {
        modulePath: "candidate:node-wasm", loadModule: async () => binding,
      });

    const transport = await load();
    assert.equal(transport.runtimeCatalogJson(), exactCatalog);
    await transport.dispose();
    assert.equal(transport.runtimeCatalogJson(), exactCatalog);

    value = catalog;
    await assert.rejects(load, MermanInvalidTransportError);
    value = "{";
    await assert.rejects(load, /invalid runtime catalog JSON/i);
    value = `${exactCatalog} `;
    await assert.rejects(load, /wire limit/i);
    assert.equal(disposeCalls, 4);
  }
});

test("candidate identity is a strict transport and contract preflight", async () => {
  const publishedTransportVersion = {
    transport_api_version: 2,
    wire_contract: { ...NODE_WIRE_CONTRACT, transport_api_version: 2 },
  };
  const invalidIdentities = [
    transportIdentity("napi", { package_version: "0.0.0-stale" }),
    transportIdentity("wasm", {}),
    transportIdentity("napi", publishedTransportVersion),
    transportIdentity("napi", { transport_api_version: 99 }),
    transportIdentity("napi", { binding_result_payload_version: 99 }),
    transportIdentity("napi", { capability_descriptor_digest: "sha256:stale" }),
    transportIdentity("napi", {
      wire_contract: { ...NODE_WIRE_CONTRACT, artifact_id: "future-artifact" },
    }),
    { ...transportIdentity("napi"), package_id: "@mermanjs/other" },
  ];
  for (const identity of invalidIdentities) {
    let constructed = false;
    class NativeEngine {
      constructor() {
        constructed = true;
      }
    }
    await assert.rejects(
      loadNativeTransport("{}", {
        loadPackage: () => ({
          NativeEngine,
          transportIdentityJson: () => JSON.stringify(identity),
        }),
      }),
      MermanInvalidTransportError,
    );
    assert.equal(constructed, false);
  }

  for (const identityJson of [
    null,
    () => transportIdentity("wasm"),
    () => transportIdentityJson("wasm", { package_version: "0.0.0-stale" }),
    () => transportIdentityJson("wasm", publishedTransportVersion),
    () => transportIdentityJson("napi"),
  ]) {
    let constructed = false;
    class WasmEngine {
      constructor() {
        constructed = true;
      }
    }
    await assert.rejects(
      loadNodeWasmTransport("{}", {
        modulePath: "candidate:node-wasm",
        loadModule: async () => ({
          WasmEngine,
          ...(identityJson === null ? {} : { transportIdentityJson: identityJson }),
        }),
      }),
      MermanInvalidTransportError,
    );
    assert.equal(constructed, false);
  }

  const identityJson = transportIdentityJson("napi");
  const exactIdentityJson = identityJson + " ".repeat(
    NODE_TRANSPORT_LIMITS.identity.max_utf8_bytes - Buffer.byteLength(identityJson),
  );
  assert.equal(
    Buffer.byteLength(exactIdentityJson),
    NODE_TRANSPORT_LIMITS.identity.max_utf8_bytes,
  );
  let exactConstructed = false;
  class ExactNativeEngine {
    constructor() {
      exactConstructed = true;
    }
    execute() {
      return "{}";
    }
    executeSync() {
      return "{}";
    }
    metadataJson() {
      return "{}";
    }
    runtimeCatalogJson() {
      return JSON.stringify({ package_version: nodeLoaderPackageVersion() });
    }
  }
  const exactTransport = await loadNativeTransport("{}", {
    loadPackage: () => ({
      NativeEngine: ExactNativeEngine,
      transportIdentityJson: () => exactIdentityJson,
    }),
  });
  assert.equal(exactConstructed, true);
  await exactTransport.dispose();

  await assert.rejects(
    loadNativeTransport("{}", {
      loadPackage: () => ({
        NativeEngine: ExactNativeEngine,
        transportIdentityJson: () => `${exactIdentityJson} `,
      }),
    }),
    /wire limit/i,
  );
});

test("candidate identity export failures become typed invalid-transport errors", async () => {
  for (const transportKind of ["napi", "wasm"]) {
    const identityFailure = new Error(`${transportKind} identity failed`);
    const readIdentity = () => {
      throw identityFailure;
    };
    const load = transportKind === "napi"
      ? () => loadNativeTransport("{}", {
        loadPackage: () => ({
          NativeEngine: class NativeEngine {},
          transportIdentityJson: readIdentity,
        }),
      })
      : () => loadNodeWasmTransport("{}", {
        modulePath: "candidate:node-wasm",
        loadModule: async () => ({
          WasmEngine: class WasmEngine {},
          transportIdentityJson: readIdentity,
        }),
      });
    await assert.rejects(load, (error) => {
      assert.ok(error instanceof MermanInvalidTransportError);
      assert.match(error.message, /identity preflight failed/i);
      assert.equal(error.cause, identityFailure);
      return true;
    });
  }
});

test("the native loader rejects a stale binary runtime catalog", async () => {
  let disposed = false;
  class NativeEngine {
    execute() {}
    executeSync() {}
    metadataJson(id) {
      return JSON.stringify({ id });
    }
    runtimeCatalogJson() {
      return JSON.stringify({ package_version: "0.0.0-stale" });
    }
    dispose() {
      disposed = true;
    }
  }

  await assert.rejects(
    loadNativeTransport("{}", {
      loadPackage: () => ({
        NativeEngine,
        transportIdentityJson: () => transportIdentityJson("napi"),
      }),
    }),
    (error) => {
      assert.ok(error instanceof MermanInvalidTransportError);
      assert.match(error.message, /runtime package version.*loader package/i);
      assert.match(error.message, /0\.0\.0-stale/);
      assert.match(error.message, new RegExp(nodeLoaderPackageVersion().replaceAll(".", "\\.")));
      return true;
    },
  );
  assert.equal(disposed, true);
});

test("the Node WASM loader rejects and disposes a stale runtime catalog", async () => {
  let disposeCalls = 0;
  class WasmEngine {
    execute() {}
    executeSync() {}
    metadataJson(id) {
      return JSON.stringify({ id });
    }
    runtimeCatalogJson() {
      return JSON.stringify({ package_version: "0.0.0-stale" });
    }
    dispose() {
      disposeCalls += 1;
    }
  }

  await assert.rejects(
    loadNodeWasmTransport("{}", {
      modulePath: "candidate:node-wasm",
      loadModule: async () => ({
        WasmEngine,
        transportIdentityJson: () => transportIdentityJson("wasm"),
      }),
    }),
    /runtime package version.*loader package/i,
  );
  assert.equal(disposeCalls, 1);
});

test("a corrupt browser WASM package cannot become a silent fallback", () => {
  const requested = [];
  const corruptBrowserPackage = new Error("corrupt browser WASM");

  assert.throws(
    () =>
      loadNativeBinding({
        platform: "darwin",
        arch: "arm64",
        loadPackage(packageName) {
          requested.push(packageName);
          if (packageName === "@mermanjs/web") throw corruptBrowserPackage;
          const error = new Error(`Cannot find module '${packageName}'`);
          error.code = "MODULE_NOT_FOUND";
          throw error;
        },
      }),
    MermanMissingPlatformPackageError,
  );
  assert.deepEqual(requested, ["@mermanjs/node-darwin-arm64"]);
});

test("the explicit Node WASM artifact keeps its CommonJS boundary inside the ESM workspace", async (context) => {
  const artifactRoot = mkdtempSync(path.join(nodeRoot, ".wasm-loader-contract-"));
  context.after(() => rmSync(artifactRoot, { recursive: true, force: true }));
  writeFileSync(
    path.join(artifactRoot, "package.json"),
    `${JSON.stringify({ private: true, type: "commonjs" })}\n`,
  );
  const modulePath = path.join(artifactRoot, "binding.js");
  writeFileSync(
    modulePath,
    `module.exports = {
  transportIdentityJson() {
    return ${JSON.stringify(transportIdentityJson("wasm"))};
  },
  WasmEngine: class WasmEngine {
    execute(value) { return value; }
    executeSync(value) { return value; }
    metadataJson(id) { return JSON.stringify({ id }); }
    runtimeCatalogJson() {
      return JSON.stringify({ package_version: ${JSON.stringify(nodeLoaderPackageVersion())} });
    }
  },
};
`,
  );

  const transport = await loadNodeWasmTransport("{}", { modulePath });
  assert.equal(await transport.execute("async"), "async");
  assert.equal(transport.executeSync("sync"), "sync");
  await transport.dispose();
});

test("candidate wrappers dispose owned engines once and fail closed afterward", async () => {
  for (const transportKind of ["napi", "wasm"]) {
    const disposal = [];
    let executeArgs = null;
    let executeSyncArgs = null;
    class CandidateEngine {
      execute(...args) {
        executeArgs = args;
        const [value] = args;
        return value;
      }
      executeSync(...args) {
        executeSyncArgs = args;
        const [value] = args;
        return value;
      }
      metadataJson(id) {
        return JSON.stringify({ id });
      }
      runtimeCatalogJson() {
        return JSON.stringify({ package_version: nodeLoaderPackageVersion() });
      }
      dispose() {
        disposal.push("dispose");
      }
    }
    if (transportKind === "wasm") {
      CandidateEngine.prototype.free = () => { disposal.push("free"); };
    }
    const transport = transportKind === "napi"
      ? await loadNativeTransport("{}", {
        loadPackage: () => ({
          NativeEngine: CandidateEngine,
          transportIdentityJson: () => transportIdentityJson("napi"),
        }),
      })
      : await loadNodeWasmTransport("{}", {
        modulePath: "candidate:node-wasm",
        loadModule: async () => ({
          WasmEngine: CandidateEngine,
          transportIdentityJson: () => transportIdentityJson("wasm"),
        }),
      });

    const signal = new AbortController().signal;
    const dataRequest = JSON.stringify({
      operation_id: "svg", source: "flowchart TD\nA", include_metadata: false,
    });
    assert.equal(await transport.execute(dataRequest, signal, 25), dataRequest);
    assert.deepEqual(
      executeArgs,
      transportKind === "napi" ? [dataRequest, signal, 25] : [dataRequest, 25],
    );
    assert.equal(transport.executeSync(dataRequest, 12), dataRequest);
    assert.deepEqual(executeSyncArgs, [dataRequest, 12]);
    await transport.dispose();
    await transport.dispose();
    assert.deepEqual(disposal, transportKind === "wasm" ? ["dispose", "free"] : ["dispose"]);
    assert.throws(() => transport.execute("request"), MermanDisposedError);
    assert.throws(() => transport.executeSync("request"), MermanDisposedError);
    assert.throws(() => transport.metadataJson("supported-diagrams"), MermanDisposedError);
  }
});

test("Node WASM frees its wrapper even when disposal throws", async () => {
  let freeCalls = 0;
  const failure = new Error("dispose failed");
  class WasmEngine {
    execute() {}
    executeSync() {}
    metadataJson() {}
    runtimeCatalogJson() {
      return JSON.stringify({ package_version: nodeLoaderPackageVersion() });
    }
    dispose() { throw failure; }
    free() { freeCalls += 1; }
  }
  const transport = await loadNodeWasmTransport("{}", {
    modulePath: "candidate:node-wasm",
    loadModule: async () => ({
      WasmEngine,
      transportIdentityJson: () => transportIdentityJson("wasm"),
    }),
  });
  assert.throws(() => transport.dispose(), (error) => error === failure);
  await transport.dispose();
  assert.equal(freeCalls, 1);
});

test("candidate constructors preserve bindings-core typed errors", async () => {
  const envelope = {
    version: 1,
    ok: false,
    error: {
      code: 3,
      code_name: "MERMAN_OPTIONS_JSON_ERROR",
      kind: "generic",
      capability_id: null,
      message: "unsupported binding options version 99",
    },
  };
  class NativeEngine {
    constructor() {
      throw new Error(JSON.stringify(envelope));
    }
  }
  class WasmEngine {
    constructor() {
      throw new Error(JSON.stringify(envelope));
    }
  }

  for (const create of [
    () => loadNativeTransport("{}", {
      loadPackage: () => ({
        NativeEngine,
        transportIdentityJson: () => transportIdentityJson("napi"),
      }),
    }),
    () => loadNodeWasmTransport("{}", {
      modulePath: "candidate:node-wasm",
      loadModule: async () => ({
        WasmEngine,
        transportIdentityJson: () => transportIdentityJson("wasm"),
      }),
    }),
  ]) {
    await assert.rejects(create, (error) => {
      assert.ok(error instanceof MermanOperationError);
      assert.equal(error.status, 3);
      assert.equal(error.codeName, "MERMAN_OPTIONS_JSON_ERROR");
      assert.equal(error.kind, "generic");
      assert.equal(error.capabilityId, null);
      return true;
    });
  }
});

test("native and Node-WASM loaders forward the optional icon JSON constructor argument", async () => {
  const packsJson = JSON.stringify([{ json: '{"prefix":"test","icons":{}}', registrationName: "fleet" }]);
  for (const kind of ["napi", "wasm"]) {
    for (const icons of [undefined, "[]", packsJson]) {
      let constructorArgs;
      class CandidateEngine {
        constructor(...args) { constructorArgs = args; }
        execute() {}
        executeSync() {}
        metadataJson() {}
        runtimeCatalogJson() {
          return JSON.stringify({ package_version: nodeLoaderPackageVersion() });
        }
        dispose() {}
      }
      const binding = {
        NativeEngine: CandidateEngine,
        WasmEngine: CandidateEngine,
        transportIdentityJson: () => transportIdentityJson(kind),
      };
      const transport = kind === "napi"
        ? await loadNativeTransport("{}", { loadPackage: () => binding }, icons)
        : await loadNodeWasmTransport("{}", {
          modulePath: "candidate:node-wasm", loadModule: async () => binding,
        }, icons);
      assert.deepEqual(constructorArgs, icons === undefined ? ["{}"] : ["{}", icons]);
      await transport.dispose();
    }
  }
});

test("both candidate loaders retain structured icon constructor failures", async () => {
  const details = {
    resource: {
      cause: "ceiling", limit_id: "max_icon_registry_prefix_bytes",
      phase: "icon_registry_parse", actual: 65, max: 64, profile: "constructor-fixed",
    },
    icon_registry: { kind_id: "resource_limit_exceeded", pack_index: 0, registration_name: null },
  };
  const envelope = JSON.stringify({
    version: 1, ok: false,
    error: {
      code: 10, code_name: "MERMAN_RESOURCE_LIMIT_EXCEEDED", kind: "generic",
      capability_id: null, details, message: "registration name exceeds the fixed registry ceiling",
    },
  });
  class CandidateEngine {
    constructor() { throw new Error(envelope); }
  }
  for (const kind of ["napi", "wasm"]) {
    const binding = {
      NativeEngine: CandidateEngine, WasmEngine: CandidateEngine,
      transportIdentityJson: () => transportIdentityJson(kind),
    };
    const create = () => kind === "napi"
      ? loadNativeTransport("{}", { loadPackage: () => binding }, "[]")
      : loadNodeWasmTransport("{}", {
        modulePath: "candidate:node-wasm", loadModule: async () => binding,
      }, "[]");
    await assert.rejects(create, (error) => {
      assert.ok(error instanceof MermanOperationError);
      assert.equal(error.codeName, "MERMAN_RESOURCE_LIMIT_EXCEEDED");
      assert.deepEqual(error.details, details);
      assert.deepEqual(error.iconRegistryDetails, details.icon_registry);
      assert.deepEqual(error.resourceDetails, details.resource);
      return true;
    });
  }
});
