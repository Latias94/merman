import type {
  BrowserEditorSession,
  RuntimeCatalog,
} from "@mermanjs/web";
import {
  EDITOR_SCHEMA_VERSION,
  EDITOR_WORKER_PROTOCOL,
  MERMAN_WEB_TRANSPORT_API_VERSION,
  EditorWorkerProtocolProjectionError,
  projectEditorWorkerQueryResult,
  projectEditorWorkerRequest,
  projectEditorWorkerResponse,
  requestIdFromEditorWorkerMessage,
  type EditorDocumentIdentity,
  type EditorDocumentSnapshot,
  type EditorWorkerErrorCode,
  type EditorWorkerQuery,
  type EditorWorkerRequest,
  type EditorWorkerResponse,
} from "./protocol.ts";
import {
  isBindingErrorPayload,
  projectError,
} from "../runtime/error-projection.ts";

export interface EditorWorkerRuntimeBindings {
  readonly createEditorSession: (
    source: string,
    version: number,
    uri: string,
  ) => BrowserEditorSession;
  readonly editorCompletionTriggerCharacters: () => string[];
  readonly initMerman: () => Promise<unknown>;
  readonly runtimeCatalog: () => RuntimeCatalog;
  readonly transportApiVersion: () => number;
}

export interface EditorWorkerRuntimePort {
  close(): void;
  postMessage(message: EditorWorkerResponse, transfer?: ArrayBuffer[]): void;
}

export interface EditorWorkerRuntime {
  receive(value: unknown): Promise<void>;
  receiveMessageError(): void;
}

interface InitializedContract {
  readonly completionTriggerCharacters: readonly string[];
  readonly transportApiVersion: number;
}

export function createEditorWorkerRuntime(
  port: EditorWorkerRuntimePort,
  bindings: EditorWorkerRuntimeBindings,
): EditorWorkerRuntime {
  let document: EditorDocumentIdentity | null = null;
  let editorSession: BrowserEditorSession | null = null;
  let initializedContract: InitializedContract | null = null;
  let disposed = false;

  const disposeQuietly = (session: BrowserEditorSession | null): void => {
    try {
      session?.dispose();
    } catch {
      // Realm teardown remains final even if the native session is already invalid.
    }
  };

  const abandonEditorSession = (): void => {
    const session = editorSession;
    editorSession = null;
    document = null;
    disposeQuietly(session);
  };

  const close = (): void => {
    if (disposed) return;
    disposed = true;
    abandonEditorSession();
    port.close();
  };

  const post = (
    message: EditorWorkerResponse,
    transfer?: ArrayBuffer[],
  ): void => {
    port.postMessage(projectEditorWorkerResponse(message), transfer);
  };

  const respondError = (
    requestId: number,
    code: EditorWorkerErrorCode,
    error: unknown,
  ): void => {
    const projection = projectError(error);
    post({
      protocol: EDITOR_WORKER_PROTOCOL,
      type: "error",
      requestId,
      code,
      message: projection.summary,
      detail: projection.detail,
      nativeCode: isBindingErrorPayload(error) ? error.code_name : null,
    });
  };

  const requireInitialized = (): InitializedContract => {
    if (!initializedContract) {
      throw new WorkerStateError(
        "INVALID_STATE",
        "Editor worker is not initialized.",
      );
    }
    return initializedContract;
  };

  const initialize = async (requestId: number): Promise<void> => {
    if (!initializedContract) {
      await bindings.initMerman();
      const transportVersion = bindings.transportApiVersion();
      if (transportVersion !== MERMAN_WEB_TRANSPORT_API_VERSION) {
        throw new WorkerStateError(
          "PROTOCOL_MISMATCH",
          `Merman Web transport API ${transportVersion} is incompatible with ${MERMAN_WEB_TRANSPORT_API_VERSION}.`,
        );
      }
      const catalog = bindings.runtimeCatalog();
      if (catalog.transport_api_version !== transportVersion) {
        throw new WorkerStateError(
          "PROTOCOL_MISMATCH",
          "Merman Web runtime transport API does not match its runtime catalog.",
        );
      }
      if (!catalog.capabilities.capability_ids.includes("editor")) {
        throw new WorkerStateError(
          "PROTOCOL_MISMATCH",
          "Merman editor worker was loaded without the editor capability.",
        );
      }
      initializedContract = Object.freeze({
        completionTriggerCharacters: Object.freeze([
          ...bindings.editorCompletionTriggerCharacters(),
        ]),
        transportApiVersion: transportVersion,
      });
    }
    const contract = requireInitialized();
    post({
      protocol: EDITOR_WORKER_PROTOCOL,
      type: "ready",
      requestId,
      transportApiVersion: contract.transportApiVersion,
      editorSchema: EDITOR_SCHEMA_VERSION,
      completionTriggerCharacters: [
        ...contract.completionTriggerCharacters,
      ],
    });
  };

  const openDocument = (next: EditorDocumentSnapshot): void => {
    if (document || editorSession) {
      throw new WorkerStateError(
        "INVALID_STATE",
        "Editor worker already owns a document.",
      );
    }
    const session = bindings.createEditorSession(
      next.source,
      next.version,
      next.uri,
    );
    let identityMatches: boolean;
    try {
      identityMatches =
        session.uri === next.uri && session.version === next.version;
    } catch (error) {
      disposeQuietly(session);
      throw error;
    }
    if (!identityMatches) {
      disposeQuietly(session);
      throw new WorkerStateError(
        "PROTOCOL_MISMATCH",
        "Merman editor session identity does not match the opened document.",
      );
    }
    editorSession = session;
    document = { uri: next.uri, version: next.version };
  };

  const changeDocument = (next: EditorDocumentSnapshot): void => {
    if (!document || !editorSession || document.uri !== next.uri) {
      throw new WorkerStateError(
        "INVALID_STATE",
        "Editor worker does not own this URI.",
      );
    }
    if (next.version <= document.version) {
      throw new WorkerStateError(
        "STALE_DOCUMENT",
        `Document version ${next.version} is not newer than ${document.version}.`,
      );
    }
    editorSession.update(next.source, next.version);
    let identityMatches: boolean;
    try {
      identityMatches =
        editorSession.uri === next.uri &&
        editorSession.version === next.version;
    } catch (error) {
      abandonEditorSession();
      throw error;
    }
    if (!identityMatches) {
      abandonEditorSession();
      throw new WorkerStateError(
        "PROTOCOL_MISMATCH",
        "Merman editor session identity drifted after an update.",
      );
    }
    document = { uri: next.uri, version: next.version };
  };

  const requireDocument = (
    uri: string,
    version: number,
  ): BrowserEditorSession => {
    requireInitialized();
    if (
      !document ||
      !editorSession ||
      document.uri !== uri ||
      document.version !== version ||
      editorSession.uri !== uri ||
      editorSession.version !== version
    ) {
      throw new WorkerStateError(
        "STALE_DOCUMENT",
        "Editor query does not match the current document URI and version.",
      );
    }
    return editorSession;
  };

  const executeQuery = (
    current: BrowserEditorSession,
    query: EditorWorkerQuery,
  ): unknown => {
    switch (query.kind) {
      case "diagramDetection":
        return current.diagramDetection();
      case "diagnostics":
        return current.diagnostics();
      case "codeActions":
        return current.codeActions();
      case "completions":
        return current.completions(query.position);
      case "hover":
        return current.hover(query.position);
      case "documentSymbols":
        return current.documentSymbols();
      case "definition":
        return current.definition(query.position);
      case "references":
        return current.references(query.position, query.includeDeclaration);
      case "prepareRename":
        return current.prepareRename(query.position);
      case "rename":
        return current.rename(query.position, query.newName);
    }
  };

  const respondQuery = (
    request: Extract<EditorWorkerRequest, { type: "query" }>,
  ): void => {
    const projected = projectEditorWorkerQueryResult(
      request.query,
      executeQuery(
        requireDocument(request.uri, request.version),
        request.query,
      ),
    );
    const message: EditorWorkerResponse = {
      protocol: EDITOR_WORKER_PROTOCOL,
      type: "queryResult",
      requestId: request.requestId,
      uri: request.uri,
      version: request.version,
      result: projected,
    };
    post(message);
  };

  const workerErrorCode = (
    request: Exclude<EditorWorkerRequest, { type: "dispose" }>,
    error: unknown,
  ): EditorWorkerErrorCode => {
    if (error instanceof WorkerStateError) return error.code;
    if (error instanceof EditorWorkerProtocolProjectionError) {
      return "PROTOCOL_MISMATCH";
    }
    if (request.type === "initialize") return "INITIALIZATION_FAILED";
    if (
      request.type === "query" &&
      request.query.kind === "rename" &&
      isBindingErrorPayload(error) &&
      error.code_name === "MERMAN_INVALID_ARGUMENT"
    ) {
      return "OPERATION_REJECTED";
    }
    return "QUERY_FAILED";
  };

  const dispatch = async (request: EditorWorkerRequest): Promise<void> => {
    if (request.type === "dispose") {
      close();
      return;
    }
    if (disposed) return;
    try {
      switch (request.type) {
        case "initialize":
          await initialize(request.requestId);
          return;
        case "didOpen":
          requireInitialized();
          openDocument(request.document);
          post({
            protocol: EDITOR_WORKER_PROTOCOL,
            type: "result",
            requestId: request.requestId,
            result: null,
          });
          return;
        case "didChange":
          requireInitialized();
          changeDocument(request.document);
          post({
            protocol: EDITOR_WORKER_PROTOCOL,
            type: "result",
            requestId: request.requestId,
            result: null,
          });
          return;
        case "query":
          requireInitialized();
          respondQuery(request);
          return;
      }
    } catch (error) {
      respondError(request.requestId, workerErrorCode(request, error), error);
    }
  };

  return Object.freeze({
    async receive(value: unknown): Promise<void> {
      if (disposed) return;
      let request: EditorWorkerRequest;
      try {
        request = projectEditorWorkerRequest(value);
      } catch (error) {
        const requestId = requestIdFromEditorWorkerMessage(value);
        if (requestId !== null) {
          respondError(requestId, "PROTOCOL_MISMATCH", error);
        }
        close();
        return;
      }
      await dispatch(request);
    },
    receiveMessageError(): void {
      close();
    },
  });
}

class WorkerStateError extends Error {
  readonly code: EditorWorkerErrorCode;

  constructor(code: EditorWorkerErrorCode, message: string) {
    super(message);
    this.name = "WorkerStateError";
    this.code = code;
  }
}

export interface WorkerMermanInitDependencies {
  readonly initMerman: (input?: { readonly wasm?: Response }) => Promise<unknown>;
  readonly fetchWasmNoStore: () => Promise<Response>;
  readonly isRetryableError?: (error: unknown) => boolean;
}

function isRetryableWorkerWasmInitError(error: unknown): boolean {
  return (
    error instanceof WebAssembly.CompileError ||
    error instanceof WebAssembly.LinkError ||
    error instanceof TypeError
  );
}

export async function initializeWorkerMerman(
  dependencies: WorkerMermanInitDependencies,
): Promise<unknown> {
  const isRetryable =
    dependencies.isRetryableError ?? isRetryableWorkerWasmInitError;
  try {
    return await dependencies.initMerman();
  } catch (error) {
    if (!isRetryable(error)) {
      throw error;
    }
    // Chromium can abort a worker's streaming WASM fetch with
    // net::ERR_CACHE_WRITE_FAILURE when the main thread is writing the same
    // uncached WASM asset into the HTTP disk cache concurrently. Retry once
    // bypassing the disk cache entirely.
    const response = await dependencies.fetchWasmNoStore();
    if (!response.ok) {
      throw new Error(`WASM request failed with HTTP ${response.status}.`, {
        cause: error,
      });
    }
    const contentType = response.headers.get("content-type") ?? "";
    if (!/^application\/wasm(?:\s*;|$)/i.test(contentType)) {
      throw new Error(
        `WASM response must use application/wasm, received ${contentType || "none"}.`,
        { cause: error },
      );
    }
    return await dependencies.initMerman({ wasm: response });
  }
}
