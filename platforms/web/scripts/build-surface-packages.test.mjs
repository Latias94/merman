import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  renameSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import os from "node:os";
import { registerHooks } from "node:module";
import path from "node:path";
import { describe, it } from "node:test";
import { fileURLToPath } from "node:url";

import { initMerman as initMermanCore, WEB_TRANSPORT_API_VERSION } from "../dist/runtime-core.js";
import { bindSurfaceRuntime } from "../dist/surface-runtime.js";
import { packageRuntimeDistClosure } from "./package-dist-closure.mjs";
import { packageEntrySource, replaceDirectory } from "./build-surface-packages.mjs";
import {
  resourceContractValueExportNames,
  webPackages,
} from "./surface-manifest.mjs";
import { loadTypeScriptContract } from "./typescript-contract.mjs";

const webRoot = path.join(path.dirname(fileURLToPath(import.meta.url)), "..");

describe("browser package assembly", () => {
  it("executes its command through directory aliases", (context) => {
    const temporary = mkdtempSync(path.join(os.tmpdir(), "merman-web-entrypoint-"));
    context.after(() => rmSync(temporary, { recursive: true, force: true }));
    const alias = path.join(temporary, "scripts-alias");
    symlinkSync(path.join(webRoot, "scripts"), alias,
      process.platform === "win32" ? "junction" : "dir");
    const result = spawnSync(process.execPath,
      [path.join(alias, "build-surface-packages.mjs")], { encoding: "utf8" });
    assert.equal(result.error, undefined);
    assert.equal(result.status, 2, "invalid inputs must fail rather than skip main");
    assert.match(result.stderr, /usage: node scripts\/build-surface-packages/);
  });

  it("projects generated resource discovery values from every public package", () => {
    for (const descriptor of webPackages) {
      for (const name of resourceContractValueExportNames) {
        assert.ok(
          descriptor.valueExportNames.includes(name),
          `${descriptor.id} package omitted ${name}`,
        );
      }
      assert.match(
        packageEntrySource(descriptor),
        /from "\.\.\/generated\/resource-contract\.js"/,
      );
    }
  });

  it("keeps the root barrel synchronized with resource contract exports", () => {
    const contract = loadTypeScriptContract({
      tsconfigPath: path.join(webRoot, "tsconfig.json"),
    });
    const diagnostics = contract.diagnostics();
    assert.equal(diagnostics.length, 0, contract.formatDiagnostics(diagnostics));
    const rootExports = contract.exportedValueNames(
      path.join(webRoot, "src", "index.ts"),
    );
    assert.deepEqual(
      resourceContractValueExportNames.filter((name) => !rootExports.has(name)),
      [],
    );
  });

  it("exports Theme v2 types through the shared root and every Web package", () => {
    const contract = loadTypeScriptContract({
      tsconfigPath: path.join(webRoot, "tsconfig.json"),
    });
    const diagnostics = contract.diagnostics();
    assert.equal(diagnostics.length, 0, contract.formatDiagnostics(diagnostics));
    const entries = ["index.ts", ...webPackages.map(({ id }) => `package-entries/${id}.ts`)];
    for (const entry of entries) {
      const file = path.join(webRoot, "src", entry);
      const types = contract.exportedTypeNames(file);
      for (const name of ["ThemeCatalog", "ThemeDocument", "ThemeOutcome", "ThemeResolution"]) {
        assert.ok(types.has(name), `${entry}: ${name}`);
      }
      const preset = contract.exportedTypePropertyNames(file, "ThemePresetCatalogEntry");
      for (const property of ["id", "name", "category", "default_appearance", "appearances", "swatches"]) {
        assert.ok(preset.has(property), `${entry}: ${property}`);
      }
    }
  });

  it("restores the existing package projection when final replacement fails", () => {
    const root = mkdtempSync(path.join(os.tmpdir(), "merman-web-package-"));
    try {
      const target = path.join(root, "artifacts");
      const stage = path.join(root, ".artifacts-stage");
      const backup = path.join(root, ".artifacts-backup");
      mkdirSync(target, { recursive: true });
      mkdirSync(stage, { recursive: true });
      writeFileSync(path.join(target, "current.txt"), "current");
      writeFileSync(path.join(stage, "generated.txt"), "generated");

      const fsOps = {
        existsSync,
        rmSync,
        renameSync(source, destination) {
          if (source === stage && destination === target) {
            throw new Error("simulated final rename failure");
          }
          renameSync(source, destination);
        },
      };

      assert.throws(
        () => replaceDirectory({ target, stage, backup, fsOps }),
        /simulated final rename failure/,
      );
      assert.equal(readFileSync(path.join(target, "current.txt"), "utf8"), "current");
      assert.equal(existsSync(backup), false);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("generates a package-owned loader and no sibling package import", () => {
    const descriptor = webPackages.find(({ id }) => id === "analysis");
    assert.ok(descriptor);
    const source = packageEntrySource(descriptor);
    assert.match(source, /artifacts\/wasm\/merman_wasm\.js/);
    assert.match(source, /MERMAN_WASM_URL/);
    assert.match(source, /wasmModulePromise \?\?= loadPackageWasmModule\(\)/);
    assert.match(
      source,
      /input \?\? \{ module_or_path: MERMAN_WASM_URL \}/,
    );
    assert.match(source, /assertBrowserRuntime, bindSurfaceRuntime/);
    assert.match(
      source,
      /bindSurfaceRuntime\(loadMermanWasmModule, implementation, MERMAN_WASM_URL, \[/,
    );
    assert.match(source, /from "\.\.\/runtime-core\.js"/);
    assert.match(source, /from "\.\.\/runtime-analysis\.js"/);
    assert.doesNotMatch(source, /from "\.\.\/runtime-ascii\.js"/);
    assert.doesNotMatch(source, /from "\.\.\/runtime-render\.js"/);
    assert.doesNotMatch(source, /from "\.\.\/runtime-editor\.js"/);
    assert.doesNotMatch(source, /from "\.\.\/svg-safety\.js"/);
    assert.doesNotMatch(
      source,
      /export \{[\s\S]*?\} from "\.\.\/index\.js"/,
    );
    assert.match(source, /import type \{[\s\S]*?\} from "\.\.\/index\.js"/);
    assert.match(source, /export type \* from "\.\.\/index\.js"/);
    assert.doesNotMatch(source, /function assertBrowserRuntime/);
    assert.doesNotMatch(source, /pkg\//);
    assert.doesNotMatch(source, /@mermanjs\/web\//);
    assert.match(
      source,
      /export type MermanWasmModule = Required<Pick<SharedMermanWasmModule,[\s\S]*\| "analyze"/,
    );
    assert.doesNotMatch(source, /\| "renderSvg"/);
  });

  it("supplies the package WASM URL to a caller loader without replacing its module", async () => {
    const wasmUrl = "https://example.test/merman_wasm_bg.wasm";
    let receivedInput = null;
    const module = {
      async default(input) {
        receivedInput = input;
      },
      transportApiVersion: () => WEB_TRANSPORT_API_VERSION,
    };
    const runtime = bindSurfaceRuntime(
      async () => {
        throw new Error("default loader should not run");
      },
      { initMerman: initMermanCore },
      wasmUrl,
    );

    const loaded = await runtime.initMerman(async () => module);

    assert.equal(loaded, module);
    assert.deepEqual(receivedInput, { module_or_path: wasmUrl });
  });

  it("keeps DrawListBin out of every non-rendering JavaScript closure", () => {
    const dist = path.join(webRoot, "dist");
    for (const id of ["analysis", "editor", "ascii"]) {
      for (const file of packageRuntimeDistClosure(dist, id).javascriptModules) {
        const source = readFileSync(path.join(dist, file), "utf8");
        assert.doesNotMatch(source, /requireDrawListBinary|drawListBinary/, id + " " + file);
      }
    }
  });

  it("allows API 12 loaders without DrawListBin on both render surfaces", async (context) => {
    Object.assign(globalThis, { window: {}, document: {} });
    context.after(() => {
      delete globalThis.window;
      delete globalThis.document;
    });
    for (const descriptor of webPackages.filter(item => item.optionalWasmExportNames.length)) {
      class LegacyHandle {
        drawListJson() { return '{"schemaVersion":1}'; }
        renderSvg() { return "<svg/>"; }
        free() {}
      }
      const legacy = Object.fromEntries(descriptor.wasmExportNames.map(name => [name, () => {}]));
      Object.assign(legacy, {
        transportApiVersion: () => 12,
        RenderSession: LegacyHandle,
        PreparedSource: LegacyHandle,
        drawListJson: LegacyHandle.prototype.drawListJson,
        renderSvg: LegacyHandle.prototype.renderSvg,
      });
      for (const variant of ["legacy", "new-glue-old-wasm", "custom-void"]) {
        const api = await import(`../dist/package-entries/${descriptor.id}.js?${variant}`);
        const raw = { transportApiVersion: () => 12 };
        class Handle extends LegacyHandle {}
        const glue = { ...legacy, RenderSession: Handle, PreparedSource: Handle };
        if (variant !== "legacy") {
          // Current glue exposes methods even when the underlying API 12 exports are absent.
          glue.default = async () => variant === "custom-void" ? undefined : raw;
          for (const name of descriptor.optionalWasmExportNames) {
            glue[name] = Handle.prototype[name] = () =>
              variant === "custom-void" ? new Uint8Array([42]) : raw[name]();
          }
        }
        await api.initMerman(async () => glue);
        const handles = [api.createRenderSession(), api.prepareSource("flowchart LR\nA")];
        for (const [owner, args] of [[api, ["A"]], [handles[0], ["A"]], [handles[1], []]]) {
          assert.equal(owner.renderSvg(...args), "<svg/>");
          assert.equal(JSON.parse(owner.drawListJson(...args)).schemaVersion, 1);
          for (const name of descriptor.optionalWasmExportNames) {
            const call = () => owner[name](...args, ...(name.endsWith("Measurer") ? [() => undefined] : []));
            if (variant === "custom-void") assert.deepEqual(call(), new Uint8Array([42]));
            else assert.throws(call, error =>
              error instanceof api.MermanBindingError && api.isBindingErrorPayload(error) &&
              error.code_name === "MERMAN_UNSUPPORTED_OPERATION" &&
              error.kind === "missing-capability" && error.capability_id === "draw-list" &&
              error.message.includes(name));
          }
        }
        for (const handle of handles) handle.dispose();
      }
    }
  });

  it("retries a transient package loader rejection and shares the successful attempt", async (context) => {
    const descriptor = webPackages.find(({ id }) => id === "analysis");
    const entry = new URL("../dist/package-entries/analysis.js?retry", import.meta.url);
    const glue = [
      "export default async function init() {}",
      `export function transportApiVersion() { return ${WEB_TRANSPORT_API_VERSION}; }`,
      ...descriptor.wasmExportNames
        .filter((name) => name !== "default" && name !== "transportApiVersion")
        .map((name) => `export function ${name}() {}`),
    ].join("\n");
    let requests = 0;
    const hooks = registerHooks({
      resolve(specifier, context, nextResolve) {
        if (context.parentURL !== entry.href || specifier !== "../../artifacts/wasm/merman_wasm.js") {
          return nextResolve(specifier, context);
        }
        if (++requests === 1) throw new Error("transient glue load failure");
        return { shortCircuit: true, url: `data:text/javascript,${encodeURIComponent(glue)}` };
      },
    });
    Object.assign(globalThis, { window: {}, document: {} });
    context.after(() => {
      hooks.deregister();
      delete globalThis.window;
      delete globalThis.document;
    });
    const api = await import(entry.href);
    await assert.rejects(api.initMerman(), /transient glue load failure/);
    const retry = api.initMerman();
    assert.equal(api.initMerman(), retry);
    assert.equal(await retry, await api.loadMermanWasmModule());
    assert.equal(requests, 2);
  });
});
