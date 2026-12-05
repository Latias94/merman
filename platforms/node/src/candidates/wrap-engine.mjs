import { MermanDisposedError, MermanInvalidTransportError } from "../errors.mjs";

const candidateTransports = new WeakSet();

export function isCandidateEngineTransport(transport) {
  return candidateTransports.has(transport);
}

export function inheritCandidateEngineTransport(wrapped, transport) {
  if (candidateTransports.has(transport)) candidateTransports.add(wrapped);
}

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
  candidateTransports.add(transport);
  if (typeof engine.warmupEngine === "function") {
    transport.warmupEngine = () => currentEngine().warmupEngine();
  }
  if (typeof engine.prepareSource === "function") {
    transport.prepareSource = (source) => {
      const prepared = currentEngine().prepareSource(source);
      if (forwardsAbortSignal) return prepared;
      return {
        renderSvgSync: (options, timeoutMs) =>
          wasmSvgResult(() => prepared.renderSvgSync(options, timeoutMs)),
        dispose: () => {
          try {
            prepared.dispose();
          } finally {
            prepared.free();
          }
        },
      };
    };
  }
  if (typeof engine.executeBatchSync === "function") {
    transport.executeBatchSync = forwardsAbortSignal
      ? (requests) => currentEngine().executeBatchSync(requests)
      : (requests) => currentEngine().executeBatchSync(requests).map((item) =>
        item.startsWith("{") ? { errorJson: item } : item,
      );
  }
  if (forwardsAbortSignal) {
    for (const method of [
      "executeSvgTypedSync", "executeSvgTyped", "executeSvgBufferTypedSync",
      "executeSvgBufferSync", "executeBatch",
    ]) {
      if (typeof engine[method] === "function") {
        transport[method] = (...args) => currentEngine()[method](...args);
      }
    }
  }
  // wasm-bindgen installs the optional method directly on the engine's prototype.
  const wasmPrototype = directSvgResponse ? Object.getPrototypeOf(engine) : null;
  const responseMethod = wasmPrototype && wasmPrototype !== Object.prototype
    ? Object.getOwnPropertyDescriptor(wasmPrototype, "executeSvgResponseSync")
    : undefined;
  if (responseMethod && Object.hasOwn(responseMethod, "value") && typeof responseMethod.value === "function") {
    const executeSvgResponseSync = responseMethod.value;
    transport.executeSvgResponseSync = (requestJson, timeoutMs) =>
      wasmSvgResult(() => executeSvgResponseSync.call(currentEngine(), requestJson, timeoutMs));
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

function wasmSvgResult(render) {
  try {
    return render();
  } catch (cause) {
    if (typeof cause === "string") return { errorJson: cause };
    throw cause;
  }
}
