import { existsSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { spawnNpmSync } from "../../../scripts/npm-command.mjs";

const extensionRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const bundlePath = path.join(extensionRoot, "dist", "extension.js");

if (process.env.MERMAN_VSCODE_SKIP_BUILD === "1" && existsSync(bundlePath)) {
  process.exit(0);
}

const result = spawnNpmSync(["run", "build"], {
  cwd: extensionRoot,
  stdio: "inherit",
});
if (result.error) {
  throw result.error;
}
process.exit(result.status ?? 1);
