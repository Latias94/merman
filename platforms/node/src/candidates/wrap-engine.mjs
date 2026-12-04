import { MermanDisposedError, MermanInvalidTransportError } from "../errors.mjs";

export function wrapCandidateEngine(
  engine,
  label,
  { forwardsAbortSignal = false, directSvgAddon = false, directSvgResponse = false } = {},
) {
  if (
    typeof engine?.execute !== "function" ||
    typeof engine?.executeSync !== "function" ||
    typeof engine?.runtimeCatalogJson !== "function" ||
    typeof engine?.metadataJson !== "function"
  ) {
    throw new MermanInvalidTransportError(`${label} does not implement the operation contract.`);
  }
  let ownedEngine = engine;
  const currentEngine = () => {
    if (!ownedEngine) throw new MermanDisposedError();
    return ownedEngine;
  };
  const executeSvg = directSvgAddon ? engine.executeSvg : undefined;
  const executeSvgSync = directSvgAddon ? engine.executeSvgSync : undefined;
  if (directSvgAddon && (typeof executeSvg !== "function" || typeof executeSvgSync !== "function")) {
    throw new MermanInvalidTransportError(`${label} does not implement the direct SVG contract.`);
  }
  const transport = {
    __proto__: null,
    execute: (requestJson, signal, timeoutMs) =>
      forwardsAbortSignal
        ? currentEngine().execute(requestJson, signal, timeoutMs)
        : currentEngine().execute(requestJson, timeoutMs),
    executeSync: (requestJson, timeoutMs) =>
      currentEngine().executeSync(requestJson, timeoutMs),
    runtimeCatalogJson: () => currentEngine().runtimeCatalogJson(),
    metadataJson: (id) => currentEngine().metadataJson(id),
    dispose: () => {
      const disposing = ownedEngine;
      ownedEngine = null;
      try {
        return disposing?.dispose?.();
      } finally {
        disposing?.free?.();
      }
    },
  };
  // wasm-bindgen installs the optional method directly on the engine's prototype.
  const wasmPrototype = directSvgResponse ? Object.getPrototypeOf(engine) : null;
  const responseMethod = wasmPrototype && wasmPrototype !== Object.prototype
    ? Object.getOwnPropertyDescriptor(wasmPrototype, "executeSvgResponseSync")
    : undefined;
  if (responseMethod && Object.hasOwn(responseMethod, "value") && typeof responseMethod.value === "function") {
    const executeSvgResponseSync = responseMethod.value;
    transport.executeSvgResponseSync = (requestJson, timeoutMs) => {
      const engine = currentEngine();
      try {
        return executeSvgResponseSync.call(engine, requestJson, timeoutMs);
      } catch (cause) {
        // wasm-bindgen throws the Rust operation error envelope as a string.
        if (typeof cause === "string") return { errorJson: cause };
        throw cause;
      }
    };
  }
  if (directSvgAddon) {
    transport.executeSvg = (source, optionsJson, signal, timeoutMs) =>
      executeSvg.call(currentEngine(), source, optionsJson, signal, timeoutMs);
    transport.executeSvgSync = (source, optionsJson, timeoutMs) =>
      executeSvgSync.call(currentEngine(), source, optionsJson, timeoutMs);
    const { executeSvgWithId, executeSvgWithIdSync, executeDrawList, executeDrawListSync } = engine;
    if (typeof executeSvgWithId === "function" && typeof executeSvgWithIdSync === "function") {
      transport.executeSvgWithId = (source, diagramId, signal, timeoutMs) =>
        executeSvgWithId.call(currentEngine(), source, diagramId, signal, timeoutMs);
      transport.executeSvgWithIdSync = (source, diagramId, timeoutMs) =>
        executeSvgWithIdSync.call(currentEngine(), source, diagramId, timeoutMs);
    }
    if (typeof executeDrawList === "function" && typeof executeDrawListSync === "function") {
      transport.executeDrawList = (source, optionsJson, signal, timeoutMs) =>
        executeDrawList.call(currentEngine(), source, optionsJson, signal, timeoutMs);
      transport.executeDrawListSync = (source, optionsJson, timeoutMs) =>
        executeDrawListSync.call(currentEngine(), source, optionsJson, timeoutMs);
    }
  }
  return transport;
}
