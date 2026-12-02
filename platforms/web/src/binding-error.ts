import { isBindingErrorPayload, type BindingErrorPayload } from "./public-catalog.js";

/**
 * A failed binding operation with the original transport payload fields.
 *
 * Structured cloning (`structuredClone()`, `MessagePort.postMessage()`) only preserves
 * standard `Error` properties across realms. Forward `{ ...error }` across Worker or
 * message boundaries to keep all structured `BindingErrorPayload` fields intact.
 */
export class MermanBindingError extends Error implements BindingErrorPayload {
  readonly ok = false as const;
  readonly version: number;
  readonly code: number;
  readonly code_name: BindingErrorPayload["code_name"];
  readonly kind: BindingErrorPayload["kind"];
  readonly capability_id: BindingErrorPayload["capability_id"];
  readonly details?: BindingErrorPayload["details"];

  constructor(payload: BindingErrorPayload) {
    super(payload.message);
    Object.defineProperty(this, "name", { value: "MermanBindingError", configurable: true });
    Object.defineProperty(this, "message", { enumerable: true });
    this.version = payload.version;
    this.code = payload.code;
    this.code_name = payload.code_name;
    this.kind = payload.kind;
    this.capability_id = payload.capability_id;
    if (payload.details !== undefined) {
      this.details = payload.details;
    }
  }
}

export function normalizeBindingError(error: unknown): unknown {
  try {
    if (!(error instanceof Error) && isBindingErrorPayload(error)) {
      return new MermanBindingError(error);
    }
  } catch {
    // Inspecting an arbitrary thrown value can itself throw.
  }
  return error;
}

export function callWasm<T>(run: () => T): T {
  try {
    return run();
  } catch (error) {
    throw normalizeBindingError(error);
  }
}
