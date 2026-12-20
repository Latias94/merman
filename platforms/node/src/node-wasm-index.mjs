import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

import {
  MermanEngine,
  createNodeEngine as createEngineWithTransport,
} from "./engine.mjs";
import { loadNodeWasmTransport } from "./candidates/wasm.mjs";
import { nodeLoaderLocalLayout, rememberInstalledWasmSvgResponse } from "./native-loader.mjs";

const wasmBindingPath = fileURLToPath(
  new URL("../artifact/merman_node.cjs", import.meta.url),
);
const requireFromPackage = createRequire(import.meta.url);
const localLayout = nodeLoaderLocalLayout("@mermanjs/node-wasm");

export { MermanEngine };
export * from "./draw-list-binary.mjs";

export function createNodeEngine(options) {
  return createEngineWithTransport(options, {
    candidate: "node-wasm",
    localLayout,
    loadTransport: async (optionsJson, iconPacksJson) => {
      const transport = await loadNodeWasmTransport(optionsJson, {
        modulePath: wasmBindingPath,
        loadModule: () => Promise.resolve(requireFromPackage(wasmBindingPath)),
        localLayout,
        directSvgResponse: true,
      }, iconPacksJson);
      return rememberInstalledWasmSvgResponse(transport);
    },
  });
}

export {
  MermanDisposedError,
  MermanError,
  MermanInvalidTransportError,
  MermanLifecycleError,
  MermanMissingPlatformPackageError,
  MermanNativeLoadError,
  MermanOperationError,
  MermanQueueSaturatedError,
  MermanUnsupportedTargetError,
} from "./errors.mjs";
