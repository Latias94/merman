import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { readFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";

import {
  inspectPackageManifests,
  verifyPackedFileOwnership,
} from "../scripts/package-contract.mjs";
import {
  assembleNativePackages,
  assembleWasmPackage,
} from "../scripts/assemble-packages.mjs";
import { validateNativeSizeBudgets, verifyNativePackageSize } from "../scripts/verify-packages.mjs";
import {
  assertSuccessfulNpmSpawn,
  npmPackRecord,
  spawnNpmSync,
} from "../../../scripts/npm-command.mjs";

const nodeRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

test("public alpha manifests preserve the intended napi package shape", async () => {
  const descriptor = JSON.parse(
    await readFile(path.join(nodeRoot, "package-surfaces.json"), "utf8"),
  );
  const inspected = await inspectPackageManifests(nodeRoot, descriptor);

  assert.equal(descriptor.admission_status, "public-alpha");
  assert.equal(inspected.root.manifest.name, "@mermanjs/node");
  assert.equal(inspected.root.manifest.private, undefined);
  assert.equal(inspected.root.manifest.publishConfig.access, "public");
  assert.deepEqual(inspected.root.nodeFiles, []);
  assert.deepEqual(inspected.root.wasmFiles, []);
  assert.equal(inspected.root.hasLifecycleDownload, false);
  assert.equal(inspected.root.hasBrowserFallback, false);
  assert.equal(inspected.root.manifest.engines.node, descriptor.node_engine);
  assert.equal(inspected.wasm.manifest.name, "@mermanjs/node-wasm");
  assert.equal(inspected.wasm.manifest.publishConfig.access, "public");
  assert.equal(inspected.wasm.manifest.main, "./dist/index.mjs");
  assert.equal(inspected.wasm.manifest.types, "./dist/index.d.ts");
  assert.equal(inspected.wasm.hasBrowserFallback, false);
  assert.equal(inspected.wasm.manifest.dependencies, undefined);
  assert.equal(inspected.wasm.manifest.optionalDependencies, undefined);
  assert.equal(inspected.wasm.manifest.version, descriptor.version);
  for (const { manifest } of [inspected.root, inspected.wasm]) {
    const entry = manifest.exports["."];
    assert.deepEqual(Object.keys(entry), ["types", "import", "default"]);
    assert.equal(entry.default, entry.import);
    assert.equal(manifest.sideEffects, false);
  }

  const expectedTargets = [
    "darwin-arm64",
    "darwin-x64",
    "linux-arm64-gnu",
    "linux-arm64-musl",
    "linux-x64-gnu",
    "linux-x64-musl",
    "win32-x64-msvc",
  ];
  assert.deepEqual(
    inspected.targets.map(({ target }) => target),
    expectedTargets,
  );
  for (const item of inspected.targets) {
    assert.equal(item.manifest.sideEffects, false);
    assert.equal(item.manifest.private, undefined);
    assert.equal(item.manifest.publishConfig.access, "public");
    assert.equal(item.manifest.engines.node, descriptor.node_engine);
    assert.equal(item.nodeArtifact, "merman.node");
    assert.equal(item.manifest.version, descriptor.version);
    assert.equal(item.manifest.files.includes("build-receipt.json"), false);
    assert.equal(
      inspected.root.manifest.optionalDependencies[item.manifest.name],
      descriptor.version,
    );
  }
});

test("packed ownership allows no native binary in root and exactly one in a target package", () => {
  assert.doesNotThrow(() =>
    verifyPackedFileOwnership({
      packageName: "@mermanjs/node",
      role: "loader",
      files: [
        { path: "package/dist/index.mjs" },
        { path: "package/dist/index.d.ts" },
        { path: "package/package.json" },
      ],
    }),
  );
  assert.doesNotThrow(() =>
    verifyPackedFileOwnership({
      packageName: "@mermanjs/node-wasm",
      role: "wasm",
      files: [
        { path: "package/artifact/merman_node.cjs" },
        { path: "package/artifact/merman_node_bg.wasm" },
      ],
    }),
  );
  assert.throws(
    () =>
      verifyPackedFileOwnership({
        packageName: "@mermanjs/node-wasm",
        role: "wasm",
        files: [{ path: "package/artifact/merman_node_bg.wasm" }],
      }),
    /exactly.*merman_node\.cjs/i,
  );
  assert.doesNotThrow(() =>
    verifyPackedFileOwnership({
      packageName: "@mermanjs/node-linux-x64-gnu",
      role: "platform",
      files: [
        { path: "package/merman.node" },
        { path: "package/package.json" },
      ],
    }),
  );
  assert.throws(
    () =>
      verifyPackedFileOwnership({
        packageName: "@mermanjs/node",
        role: "loader",
        files: [{ path: "package/merman.node" }],
      }),
    /must not contain native binaries/i,
  );
  assert.throws(
    () =>
      verifyPackedFileOwnership({
        packageName: "@mermanjs/node",
        role: "loader",
        files: [{ path: "package/merman_node_bg.wasm" }],
      }),
    /must not contain WASM binaries/i,
  );
  assert.throws(
    () =>
      verifyPackedFileOwnership({
        packageName: "@mermanjs/node-linux-x64-gnu",
        role: "platform",
        files: [
          { path: "package/merman.node" },
          { path: "package/other.node" },
        ],
      }),
    /exactly one \.node/i,
  );
  assert.throws(
    () =>
      verifyPackedFileOwnership({
        packageName: "@mermanjs/node-linux-x64-gnu",
        role: "platform",
        files: [
          { path: "package/merman.node" },
          { path: "package/merman_node_bg.wasm" },
        ],
      }),
    /must not contain WASM binaries/i,
  );
});

test("Node CI uses the release toolchain required by npm pack contracts", async () => {
  const repositoryRoot = path.resolve(nodeRoot, "..", "..");
  const ci = await readFile(path.join(repositoryRoot, ".github/workflows/ci.yml"), "utf8");
  const release = await readFile(path.join(repositoryRoot, ".github/workflows/release-node.yml"), "utf8");
  const nodeJob = ci.split(/\r?\n  node-contracts:\r?\n/)[1]?.split(/\r?\n  [a-z][a-z0-9-]*:\r?\n/)[0];
  assert.ok(nodeJob, "Node contract owner must exist in ordinary CI");
  const packageManager = JSON.parse(
    await readFile(path.join(repositoryRoot, "playground/package.json"), "utf8"),
  ).packageManager;
  assert.match(packageManager, /^npm@[0-9]+\.[0-9]+\.[0-9]+$/);
  assert.deepEqual([...nodeJob.matchAll(/npm@[0-9.]+/g)].map(([pin]) => pin), [packageManager]);
  assert.deepEqual(new Set([...release.matchAll(/npm@[0-9.]+/g)].map(([pin]) => pin)),
    new Set([packageManager]));
  const releaseNode = new Set([...release.matchAll(/node-version: "([^"]+)"/g)].map(([, pin]) => pin));
  const buildNode = new Set([...nodeJob.matchAll(/node-version: "([^"]+)"/g)].map(([, pin]) => pin));
  assert.equal(buildNode.size, 1);
  assert.deepEqual(releaseNode, new Set([...buildNode, "22.0.0"]));
});

test("candidate recipes pin the approved napi baseline and an explicit Node WASM target", async () => {
  const recipes = JSON.parse(
    await readFile(path.join(nodeRoot, "candidate-builds.json"), "utf8"),
  );
  assert.equal(recipes.schema_version, 3);
  assert.equal(recipes.status, "napi-selected-for-alpha");
  assert.deepEqual(recipes.capability_recipe, {
    descriptor: "capabilities/feature-surface-v1.json",
    target: "native",
    capabilities: [
      "draw-list",
      "layout-cytoscape",
      "layout-dagre",
      "layout-elk",
      "layout-shoal",
      "math",
      "parity-svg",
      "rough-svg",
      "svg",
    ],
  });
  assert.equal(recipes.cargo.default_features, false);
  assert.deepEqual(recipes.cargo.features, ["all-diagrams"]);
  assert.deepEqual(recipes.candidates.napi.versions, {
    napi: "3.16.1",
    napi_derive: "3.7.0",
    napi_build: "2.6.0",
    napi_cli: "3.10.12",
  });
  assert.equal(recipes.candidates["node-wasm"].wasm_pack_target, "nodejs");
  assert.equal(recipes.candidates["node-wasm"].profile, "wasm-size");
  assert.equal(recipes.candidates.napi.profile, "node-release");
  assert.equal(recipes.candidates["node-wasm"].browser_package_reuse, false);
  assert.equal(recipes.candidates.napi.postinstall_download, false);
  assert.equal(recipes.candidates.napi.aggregate_all_targets, false);
});

test("package verification rejects --packed-root without a directory path", () => {
  const verify = path.join(nodeRoot, "scripts", "verify-packages.mjs");
  for (const args of [[], [""], ["   "], ["--local-shoal"]]) {
    const result = spawnSync(process.execPath, [verify, "--packed-root", ...args], { encoding: "utf8" });
    assert.equal(result.status, 1, result.error?.message ?? JSON.stringify(args));
    assert.match(result.stderr, /--packed-root requires a non-empty directory path/);
  }
});

test("native size budgets cover every target and independently cap the addon and tarball", async () => {
  const { targets } = JSON.parse(await readFile(path.join(nodeRoot, "package-surfaces.json"), "utf8"));
  const budgets = JSON.parse(
    await readFile(path.resolve(nodeRoot, "../../docs/release/NODE_SIZE_BUDGETS.json"), "utf8"),
  );
  validateNativeSizeBudgets(targets, budgets);
  for (const target of targets) {
    const { max_raw_bytes: raw, max_packed_bytes: packed } = budgets.targets[target.target];
    const check = (size, binary) => verifyNativePackageSize(target, {
      size,
      files: [{ path: "README.md", size: 100 }, { path: "package/merman.node", size: binary }],
    });
    assert.equal(check(packed, raw), raw);
    assert.throws(() => check(packed, raw + 1), /raw size.*exceeds/);
    assert.throws(() => check(packed + 1, raw), /packed size.*exceeds/);
    assert.throws(() => check(packed, undefined), /invalid.*raw size/);
    assert.throws(() => check(undefined, raw), /invalid.*packed size/);
  }
  budgets.targets[targets[0].target].max_raw_bytes = 0;
  assert.throws(() => validateNativeSizeBudgets(targets, budgets), /max_raw_bytes/);
  delete budgets.targets[targets[0].target];
  assert.throws(() => validateNativeSizeBudgets(targets, budgets), /cover exactly/);
});

test("assembled native packages pass real npm pack ownership inspection", async () => {
  const temporaryRoot = await mkdtemp(path.join(os.tmpdir(), "merman-node-pack-test-"));
  try {
    const descriptor = JSON.parse(
      await readFile(path.join(nodeRoot, "package-surfaces.json"), "utf8"),
    );
    const binary = path.join(temporaryRoot, "candidate.node");
    const output = path.join(temporaryRoot, "packages");
    const preflightCalls = [];
    await writeFile(binary, "synthetic native candidate");
    assembleNativePackages("darwin-arm64", output, binary, {
      readReceipt(artifact) {
        preflightCalls.push(artifact);
        return { candidate: "napi", target: "darwin-arm64" };
      },
    });
    assert.deepEqual(preflightCalls, [binary]);

    const rootPack = npmPackDryRun(path.join(output, "node"));
    const targetPack = npmPackDryRun(path.join(output, "darwin-arm64"));
    const target = descriptor.targets.find((item) => item.target === "darwin-arm64");
    assert.equal(verifyNativePackageSize(target, targetPack), Buffer.byteLength("synthetic native candidate"));
    verifyPackedFileOwnership({
      packageName: "@mermanjs/node",
      role: "loader",
      files: rootPack.files,
    });
    verifyPackedFileOwnership({
      packageName: "@mermanjs/node-darwin-arm64",
      role: "platform",
      files: targetPack.files,
    });
    assert.equal(
      rootPack.files.some((item) => item.path === "dist/generated/capability-surface.mjs"),
      true,
    );
    assert.equal(
      rootPack.files.some((item) => item.path === "dist/generated/binding-contract.mjs"),
      true,
    );
    assert.equal(
      rootPack.files.some((item) => item.path === "dist/generated/node-wire-contract.json"),
      true,
    );
    assert.equal(
      rootPack.files.some((item) => item.path === "dist/transport-contract.mjs"),
      true,
    );
    assert.equal(targetPack.files.some((item) => item.path === "build-receipt.json"), false);

    const assembledLoader = await import(
      `${pathToFileURL(path.join(output, "node", "dist", "native-loader.mjs")).href}?assembled`
    );
    assert.equal(assembledLoader.nodeLoaderPackageVersion(), descriptor.version);
  } finally {
    await rm(temporaryRoot, { recursive: true, force: true });
  }
});

for (const layout of ["shoal", "grid", "layered"]) {
  test(`local ${layout} assembly packs a private loader and platform pair`, async (context) => {
    const temporaryRoot = await mkdtemp(path.join(os.tmpdir(), "merman-node-shoal-test-"));
    context.after(() => rm(temporaryRoot, { recursive: true, force: true }));
    const binary = path.join(temporaryRoot, "merman.node");
    const output = path.join(temporaryRoot, "packages");
    const target = "darwin-arm64";
    const packageName = `@mermanjs/node-${target}`;
    await writeFile(binary, "synthetic Shoal candidate");
    assembleNativePackages(target, output, binary, {
      localLayout: layout,
      readReceipt(artifact, { localLayout }) {
        assert.equal(artifact, binary);
        assert.equal(localLayout, layout);
        return { candidate: "napi", target };
      },
    });
    const loaderRoot = path.join(output, "node");
    const loader = JSON.parse(await readFile(path.join(loaderRoot, "package.json"), "utf8"));
    assert.deepEqual(loader.optionalDependencies, { [packageName]: loader.version });
    const assembledLoader = await import(pathToFileURL(path.join(loaderRoot, "dist", "native-loader.mjs")));
    assert.equal(assembledLoader.nodeLoaderLocalLayout(), layout);

    const verify = path.join(nodeRoot, "scripts", "verify-packages.mjs");
    const flags = [verify, "--packed-root", output];
    const release = spawnSync(process.execPath, flags, { encoding: "utf8" });
    assert.equal(release.status, 1, release.error?.message);
    assert.match(release.stderr, /private package.*release verification/i);
    const wrongLayout = layout === "grid" ? "layered" : "grid";
    const wrong = spawnSync(process.execPath, [...flags, `--local-${wrongLayout}`], { encoding: "utf8" });
    assert.equal(wrong.status, 1, wrong.error?.message);
    assert.match(wrong.stderr, /must match the .* local layout recipe/i);
    const local = spawnSync(process.execPath, [...flags, `--local-${layout}`], { encoding: "utf8" });
    assert.equal(local.status, 0, local.error?.message ?? local.stderr);
  });
}

test("assembled Node WASM package owns only its explicit Node artifacts", async () => {
  const temporaryRoot = await mkdtemp(path.join(os.tmpdir(), "merman-node-wasm-pack-test-"));
  try {
    const wasm = path.join(temporaryRoot, "merman_node_bg.wasm");
    const loader = path.join(temporaryRoot, "merman_node.js");
    const output = path.join(temporaryRoot, "packages");
    await writeFile(wasm, "synthetic wasm candidate");
    await writeFile(loader, "module.exports = {};\n");
    assembleWasmPackage(output, wasm, {
      readReceipt(artifact) {
        assert.equal(artifact, wasm);
        return { candidate: "node-wasm", target: null };
      },
    });

    const pack = npmPackDryRun(path.join(output, "node-wasm"));
    verifyPackedFileOwnership({
      packageName: "@mermanjs/node-wasm",
      role: "wasm",
      files: pack.files,
    });
    assert.equal(
      pack.files.some((item) => item.path === "artifact/merman_node.cjs"),
      true,
    );
    assert.equal(
      pack.files.some((item) => item.path === "build-receipt.json"),
      false,
    );
  } finally {
    await rm(temporaryRoot, { recursive: true, force: true });
  }
});

test("local Node WASM packages require private verification", async (context) => {
  const temporaryRoot = await mkdtemp(path.join(os.tmpdir(), "merman-node-wasm-shoal-test-"));
  context.after(() => rm(temporaryRoot, { recursive: true, force: true }));
  const wasm = path.join(temporaryRoot, "merman_node_bg.wasm");
  const output = path.join(temporaryRoot, "packages");
  await writeFile(wasm, "synthetic Shoal WASM candidate");
  await writeFile(path.join(temporaryRoot, "merman_node.js"), "module.exports = {};\n");
  assembleWasmPackage(output, wasm, {
    localLayout: "shoal",
    readReceipt(artifact, { localLayout }) {
      assert.equal(artifact, wasm);
      assert.equal(localLayout, "shoal");
      return { candidate: "node-wasm", target: null };
    },
  });

  const flags = [path.join(nodeRoot, "scripts", "verify-packages.mjs"), "--packed-root", output];
  const release = spawnSync(process.execPath, flags, { encoding: "utf8" });
  assert.equal(release.status, 1, release.error?.message);
  assert.match(release.stderr, /private package.*release verification/i);
  const local = spawnSync(process.execPath, [...flags, "--local-shoal"], { encoding: "utf8" });
  assert.equal(local.status, 0, local.error?.message ?? local.stderr);
});

test("native package assembly requires canonical candidate and target provenance", async (context) => {
  const temporaryRoot = await mkdtemp(path.join(os.tmpdir(), "merman-node-provenance-test-"));
  context.after(() => rm(temporaryRoot, { recursive: true, force: true }));
  const binary = path.join(temporaryRoot, "merman.node");
  const output = path.join(temporaryRoot, "packages");
  await writeFile(binary, "synthetic native candidate");

  assert.throws(
    () => assembleNativePackages("darwin-arm64", output, binary),
    /missing.*candidate build receipt/i,
  );

  for (const [receipt, expected] of [
    [{ candidate: "node-wasm", target: null }, /candidate.*napi/i],
    [{ candidate: "napi", target: "darwin-x64" }, /target.*darwin-arm64/i],
  ]) {
    assert.throws(
      () =>
        assembleNativePackages("darwin-arm64", output, binary, {
          readReceipt: () => receipt,
        }),
      expected,
    );
  }

  const staleSource = new Error(
    "candidate build receipt source_digest is stale for the current source tree.",
  );
  assert.throws(
    () =>
      assembleNativePackages("darwin-arm64", output, binary, {
        readReceipt() {
          throw staleSource;
        },
      }),
    (error) => error === staleSource,
  );
});

function npmPackDryRun(packageRoot) {
  const result = spawnNpmSync(["pack", "--json", "--dry-run"], {
    cwd: packageRoot,
    encoding: "utf8",
  });
  assertSuccessfulNpmSpawn(result, "npm pack for assembled native package test");
  const manifest = JSON.parse(readFileSync(path.join(packageRoot, "package.json"), "utf8"));
  return npmPackRecord(result.stdout, manifest.name, { allowNpm11: true });
}
