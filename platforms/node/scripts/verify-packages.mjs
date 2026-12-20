import { readFile } from "node:fs/promises";
import { readFileSync, realpathSync, statSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { nodePackageLocalLayout } from "../src/transport-contract.mjs";
import { drawListDecoderFiles } from "./assemble-packages.mjs";
import { readLocalLayoutFlag } from "./local-layout.mjs";
import {
  inspectPackageManifests,
  verifyPackedFileOwnership,
} from "./package-contract.mjs";
import {
  assertSuccessfulNpmSpawn,
  npmPackRecord,
  spawnNpmSync,
} from "../../../scripts/npm-command.mjs";

const nodeRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const sizeBudgets = JSON.parse(
  readFileSync(path.resolve(nodeRoot, "../../docs/release/NODE_SIZE_BUDGETS.json"), "utf8"),
);

if (isMainModule()) {
  await main();
}

async function main() {
  try {
    const descriptor = JSON.parse(
      await readFile(path.join(nodeRoot, "package-surfaces.json"), "utf8"),
    );
    await inspectPackageManifests(nodeRoot, descriptor);
    validateNativeSizeBudgets(descriptor.targets, sizeBudgets);
    const args = process.argv.slice(2);
    const packedRoot = readPackedRoot(args);
    const localLayout = readLocalLayoutFlag(args);
    if (localLayout !== null && !packedRoot) throw new Error("A local layout requires --packed-root.");
    if (packedRoot) verifyPackedRoot(path.resolve(packedRoot), descriptor, localLayout);
    console.log("[merman-node] candidate package contracts verified");
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}

function verifyPackedRoot(root, descriptor, localLayout) {
  const hasLoader = existsForTarget(root, "node");
  const targets = descriptor.targets.filter((target) => existsForTarget(root, target.target));
  const wasmDirectory = descriptor.wasm?.directory?.split("/").at(-1);
  const hasWasm = Boolean(wasmDirectory && existsForTarget(root, wasmDirectory));
  if (localLayout !== null) {
    const nativePair = hasLoader && targets.length === 1 && !hasWasm;
    const wasmOnly = hasWasm && !hasLoader && targets.length === 0;
    if (!nativePair && !wasmOnly) {
      throw new Error("The local layout package root must contain a native pair or one Node WASM package.");
    }
  }
  if (!hasLoader && targets.length === 0 && !hasWasm) {
    throw new Error("packed Node package root contains no recognized package.");
  }
  if (hasLoader) verifyPackage(path.join(root, "node"), descriptor.root.name, "loader", localLayout);
  for (const target of targets) {
    const packed = verifyPackage(path.join(root, target.target), target.name, "platform", localLayout);
    if (localLayout === null) {
      const raw = verifyNativePackageSize(target, packed);
      console.log(`[merman-node] ${target.target}: ${raw} bytes raw, ${packed.size} bytes packed`);
    }
  }
  if (hasWasm) verifyPackage(path.join(root, wasmDirectory), descriptor.wasm.name, "wasm", localLayout);
}

function verifyPackage(packageRoot, packageName, role, localLayout) {
  const manifest = JSON.parse(readFileSync(path.join(packageRoot, "package.json"), "utf8"));
  if (localLayout === null && manifest.private === true) {
    throw new Error(`${packageName} is a private package and cannot be used for release verification.`);
  }
  if (nodePackageLocalLayout(manifest) !== localLayout) {
    throw new Error(`${packageName} must match the ${localLayout} local layout recipe.`);
  }
  const result = spawnNpmSync(["pack", "--json", "--dry-run"], {
    cwd: packageRoot,
    encoding: "utf8",
  });
  assertSuccessfulNpmSpawn(result, `npm pack for ${packageName}`);
  const output = npmPackRecord(result.stdout, packageName, { allowNpm11: true });
  verifyPackedFileOwnership({ packageName, role, files: output.files ?? [] });
  if (role !== "platform") {
    for (const [name, text] of drawListDecoderFiles()) {
      const file = `dist/${name}`;
      if (!output.files.some((item) => item.path === file || item.path === "package/" + file) ||
          readFileSync(path.join(packageRoot, file), "utf8") !== text) {
        throw new Error(`${packageName} has a missing or stale ${file}`);
      }
    }
  }
  return output;
}

export function validateNativeSizeBudgets(targets, budgets) {
  if (budgets.schema_version !== 1 || Object.keys(budgets.targets ?? {}).length !== targets.length) {
    throw new Error("Node size budgets must cover exactly the native package targets.");
  }
  for (const { target } of targets) {
    const budget = budgets.targets[target];
    for (const key of ["max_raw_bytes", "max_packed_bytes"]) {
      if (!Number.isSafeInteger(budget?.[key]) || budget[key] <= 0) {
        throw new Error(`Invalid Node size budget for ${target}: ${key}.`);
      }
    }
  }
}

export function verifyNativePackageSize({ target, node_artifact }, packed) {
  const budget = sizeBudgets.targets[target];
  const raw = packed.files.find((file) => file.path.replace(/^package\//, "") === node_artifact)?.size;
  for (const [label, bytes, limit] of [
    ["raw", raw, budget.max_raw_bytes],
    ["packed", packed.size, budget.max_packed_bytes],
  ]) {
    if (!Number.isSafeInteger(bytes) || bytes <= 0) {
      throw new Error(`Missing or invalid ${target} ${label} size from npm pack.`);
    }
    if (bytes > limit) {
      throw new Error(`${target} ${label} size ${bytes} bytes exceeds the ${limit} byte budget.`);
    }
  }
  return raw;
}

function existsForTarget(root, target) {
  try {
    return statSync(path.join(root, target)).isDirectory();
  } catch {
    return false;
  }
}

function readPackedRoot(args) {
  const index = args.indexOf("--packed-root");
  if (index === -1) return null;
  const value = args[index + 1];
  if (!value?.trim() || value.startsWith("--")) {
    throw new Error("--packed-root requires a non-empty directory path.");
  }
  return value;
}

function isMainModule() {
  return process.argv[1] && realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url));
}
