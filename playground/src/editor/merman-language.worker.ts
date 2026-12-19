/// <reference lib="webworker" />

import {
  createEditorSession,
  editorCompletionTriggerCharacters,
  initMerman,
  MERMAN_WASM_URL,
  runtimeCatalog,
  transportApiVersion,
} from "@mermanjs/web";
import {
  createEditorWorkerRuntime,
  initializeWorkerMerman,
  type EditorWorkerRuntimePort,
} from "./worker-runtime.ts";

const scope = self as unknown as {
  readonly location: { readonly href: string };
  addEventListener(
    type: "message",
    listener: (event: MessageEvent<unknown>) => void,
  ): void;
  addEventListener(type: "messageerror", listener: () => void): void;
  close(): void;
  postMessage(message: unknown, transfer: ArrayBuffer[]): void;
};
const port: EditorWorkerRuntimePort = {
  close: () => scope.close(),
  postMessage: (message, transfer) =>
    scope.postMessage(message, transfer ?? []),
};
const runtime = createEditorWorkerRuntime(port, {
  createEditorSession,
  editorCompletionTriggerCharacters,
  initMerman: () =>
    initializeWorkerMerman({
      initMerman,
      fetchWasmNoStore: () =>
        fetch(new URL(MERMAN_WASM_URL, scope.location.href), {
          cache: "no-store",
        }),
    }),
  runtimeCatalog,
  transportApiVersion,
});

scope.addEventListener("message", (event: MessageEvent<unknown>) => {
  void runtime.receive(event.data);
});

scope.addEventListener("messageerror", () => {
  runtime.receiveMessageError();
});
