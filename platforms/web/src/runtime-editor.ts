import { callWasm, MermanBindingError } from "./binding-error.js";
import {
  encodeOptions,
  getMerman,
  currentRuntimeState,
  runtimeCatalog,
  UNAVAILABLE_DIAGRAM_DETECTION,
} from "./runtime-core.js";
import { isDiagramType } from "./public-catalog.js";
import {
  type MermanRuntimeState,
  withMermanRuntimeState,
} from "./runtime-state.js";
import type {
  BrowserEditorSession,
  DiagramDetectionFacts,
  EditorCodeAction,
  EditorBindingOptions,
  EditorCompletionList,
  EditorDiagnosticsResult,
  EditorDocumentSymbol,
  EditorHover,
  EditorLocation,
  EditorPosition,
  EditorPrepareRename,
  EditorSymbolInformation,
  EditorWorkspaceEdit,
  WasmEditorSessionBinding,
} from "./public-types.js";

const MAX_I32 = 2_147_483_647;
const MAX_U32 = 4_294_967_295;

function invalidEditorArgument(message: string): MermanBindingError {
  return new MermanBindingError({
    version: 1,
    ok: false,
    code: 1,
    code_name: "MERMAN_INVALID_ARGUMENT",
    kind: "generic",
    capability_id: null,
    message,
  });
}

function assertEditorVersion(version: number): number {
  if (
    typeof version !== "number" ||
    !Number.isSafeInteger(version) ||
    version <= 0 ||
    version > MAX_I32
  ) {
    throw invalidEditorArgument(
      "editor document version must be a positive 32-bit integer"
    );
  }
  return version;
}

function assertEditorPosition(position: EditorPosition): { line: number; character: number } {
  if (position === null || typeof position !== "object") {
    throw invalidEditorArgument("editor position must be an object with line and character");
  }
  const { line, character } = position;
  if (typeof line !== "number" || !Number.isSafeInteger(line) || line < 0 || line > MAX_U32) {
    throw invalidEditorArgument("editor position line must be a non-negative 32-bit integer");
  }
  if (
    typeof character !== "number" ||
    !Number.isSafeInteger(character) ||
    character < 0 ||
    character > MAX_U32
  ) {
    throw invalidEditorArgument(
      "editor position character must be a non-negative 32-bit integer"
    );
  }
  return { line, character };
}

export function createEditorSession(
  source: string,
  version: number,
  uri?: string,
  options?: EditorBindingOptions | string
): BrowserEditorSession {
  const runtimeState = currentRuntimeState();
  const EditorSession = requireEditorLanguage(
    "createEditorSession",
    getMerman().EditorSession
  );
  const validVersion = assertEditorVersion(version);
  const native = callWasm(() => new EditorSession(source, validVersion, uri, encodeOptions(options)));
  return new BrowserEditorSessionImpl(native, runtimeState);
}

class BrowserEditorSessionImpl implements BrowserEditorSession {
  declare [Symbol.dispose]: () => void;
  private native: WasmEditorSessionBinding | null;

  constructor(
    native: WasmEditorSessionBinding,
    private readonly runtimeState: MermanRuntimeState
  ) {
    this.native = native;
  }

  get version(): number {
    return this.withNative((native) => native.version);
  }

  get uri(): string {
    return this.withNative((native) => native.uri);
  }

  update(source: string, version: number): void {
    this.withNative((native) => native.update(source, assertEditorVersion(version)));
  }

  diagnostics(): EditorDiagnosticsResult {
    return this.withNative((native) => native.diagnostics());
  }

  diagramDetection(): DiagramDetectionFacts {
    return this.withNative((native) =>
      validateEditorDiagramDetection(native.diagramDetection())
    );
  }

  codeActions(): EditorCodeAction[] {
    return this.withNative((native) => native.codeActions());
  }

  completions(position: EditorPosition): EditorCompletionList {
    return this.withNative((native) => {
      const { line, character } = assertEditorPosition(position);
      return native.completions(line, character);
    });
  }

  hover(position: EditorPosition): EditorHover | null {
    return this.withNative((native) => {
      const { line, character } = assertEditorPosition(position);
      return native.hover(line, character);
    });
  }

  documentSymbols(): EditorDocumentSymbol[] {
    return this.withNative((native) => native.documentSymbols());
  }

  searchDocumentSymbols(query: string): EditorSymbolInformation[] {
    return this.withNative((native) => native.searchDocumentSymbols(query));
  }

  definition(position: EditorPosition): EditorLocation | null {
    return this.withNative((native) => {
      const { line, character } = assertEditorPosition(position);
      return native.definition(line, character);
    });
  }

  references(
    position: EditorPosition,
    includeDeclaration = true
  ): EditorLocation[] {
    return this.withNative((native) => {
      const { line, character } = assertEditorPosition(position);
      return native.references(line, character, includeDeclaration);
    });
  }

  prepareRename(position: EditorPosition): EditorPrepareRename | null {
    return this.withNative((native) => {
      const { line, character } = assertEditorPosition(position);
      return native.prepareRename(line, character);
    });
  }

  rename(
    position: EditorPosition,
    newName: string
  ): EditorWorkspaceEdit | null {
    return this.withNative((native) => {
      const { line, character } = assertEditorPosition(position);
      return native.rename(line, character, newName);
    });
  }

  dispose(): void {
    const native = this.native;
    if (!native) return;
    this.native = null;
    withMermanRuntimeState(this.runtimeState, () => callWasm(() => native.free()));
  }

  private withNative<T>(run: (native: WasmEditorSessionBinding) => T): T {
    const native = this.native;
    if (!native) {
      throw new Error("Merman editor session is disposed.");
    }
    return withMermanRuntimeState(this.runtimeState, () => callWasm(() => run(native)));
  }
}

if (typeof Symbol.dispose === "symbol") {
  Object.defineProperty(
    BrowserEditorSessionImpl.prototype,
    Symbol.dispose,
    Object.getOwnPropertyDescriptor(BrowserEditorSessionImpl.prototype, "dispose")!,
  );
}

export function editorDiagnostics(
  source: string,
  options?: EditorBindingOptions | string,
  uri?: string
): EditorDiagnosticsResult {
  const diagnostics = requireEditorLanguage("editorDiagnostics", getMerman().editorDiagnostics);
  return callWasm(() => diagnostics(source, encodeOptions(options), uri));
}

export function editorDiagramDetection(
  source: string,
  options?: EditorBindingOptions | string,
  uri?: string
): DiagramDetectionFacts {
  const detection = requireEditorLanguage(
    "editorDiagramDetection",
    getMerman().editorDiagramDetection
  );
  return validateEditorDiagramDetection(callWasm(() => detection(source, encodeOptions(options), uri)));
}

export function editorCodeActions(
  source: string,
  options?: EditorBindingOptions | string,
  uri?: string
): EditorCodeAction[] {
  const codeActions = requireEditorLanguage("editorCodeActions", getMerman().editorCodeActions);
  return callWasm(() => codeActions(source, encodeOptions(options), uri));
}

export function editorCompletions(
  source: string,
  position: EditorPosition,
  uri?: string,
  options?: EditorBindingOptions | string
): EditorCompletionList {
  const completions = requireEditorLanguage("editorCompletions", getMerman().editorCompletions);
  const { line, character } = assertEditorPosition(position);
  return callWasm(() => completions(source, line, character, uri, encodeOptions(options)));
}

export function editorHover(
  source: string,
  position: EditorPosition,
  uri?: string,
  options?: EditorBindingOptions | string
): EditorHover | null {
  const hover = requireEditorLanguage("editorHover", getMerman().editorHover);
  const { line, character } = assertEditorPosition(position);
  return callWasm(() => hover(source, line, character, uri, encodeOptions(options)));
}

export function editorDocumentSymbols(
  source: string,
  uri?: string,
  options?: EditorBindingOptions | string
): EditorDocumentSymbol[] {
  const documentSymbols = requireEditorLanguage(
    "editorDocumentSymbols",
    getMerman().editorDocumentSymbols
  );
  return callWasm(() => documentSymbols(source, uri, encodeOptions(options)));
}

export function editorSearchDocumentSymbols(
  source: string,
  query: string,
  uri?: string,
  options?: EditorBindingOptions | string
): EditorSymbolInformation[] {
  const searchDocumentSymbols = requireEditorLanguage(
    "editorSearchDocumentSymbols",
    getMerman().editorSearchDocumentSymbols
  );
  return callWasm(() => searchDocumentSymbols(source, query, uri, encodeOptions(options)));
}

export function editorDefinition(
  source: string,
  position: EditorPosition,
  uri?: string,
  options?: EditorBindingOptions | string
): EditorLocation | null {
  const definition = requireEditorLanguage("editorDefinition", getMerman().editorDefinition);
  const { line, character } = assertEditorPosition(position);
  return callWasm(() => definition(source, line, character, uri, encodeOptions(options)));
}

export function editorReferences(
  source: string,
  position: EditorPosition,
  includeDeclaration = true,
  uri?: string,
  options?: EditorBindingOptions | string
): EditorLocation[] {
  const refs = requireEditorLanguage("editorReferences", getMerman().editorReferences);
  const { line, character } = assertEditorPosition(position);
  return callWasm(() => refs(source, line, character, includeDeclaration, uri, encodeOptions(options)));
}

export function editorPrepareRename(
  source: string,
  position: EditorPosition,
  uri?: string,
  options?: EditorBindingOptions | string
): EditorPrepareRename | null {
  const prepare = requireEditorLanguage("editorPrepareRename", getMerman().editorPrepareRename);
  const { line, character } = assertEditorPosition(position);
  return callWasm(() => prepare(source, line, character, uri, encodeOptions(options)));
}

export function editorRename(
  source: string,
  position: EditorPosition,
  newName: string,
  uri?: string,
  options?: EditorBindingOptions | string
): EditorWorkspaceEdit | null {
  const rename = requireEditorLanguage("editorRename", getMerman().editorRename);
  const { line, character } = assertEditorPosition(position);
  return callWasm(() => rename(source, line, character, newName, uri, encodeOptions(options)));
}

export function editorCompletionTriggerCharacters(): string[] {
  const binding = requireEditorLanguage(
    "editorCompletionTriggerCharacters",
    getMerman().editorCompletionTriggerCharacters
  );
  const triggers = callWasm(binding);
  if (
    !Array.isArray(triggers) ||
    triggers.length === 0 ||
    triggers.some(
      (trigger) => typeof trigger !== "string" || [...trigger].length !== 1
    )
  ) {
    throw new Error("Merman editor completion trigger characters are invalid.");
  }
  return [...triggers];
}

function requireEditorLanguage<T>(
  apiName: string,
  binding: T | undefined
): T {
  if (
    !runtimeCatalog().capabilities.capability_ids.includes("editor") ||
    binding === undefined
  ) {
    throw new Error(`Merman ${apiName}() is not available in this artifact.`);
  }
  return binding;
}

function validateEditorDiagramDetection(value: unknown): DiagramDetectionFacts {
  if (!isRecord(value)) {
    throw new Error("Merman returned an invalid editor diagram detection result.");
  }
  if (
    value.status === "unavailable" &&
    value.validity === "unknown" &&
    value.diagramType === null &&
    value.syntaxId === null &&
    value.effectiveLayoutId === null
  ) {
    return UNAVAILABLE_DIAGRAM_DETECTION;
  }
  if (
    value.status !== "available" ||
    (value.validity !== "valid" && value.validity !== "recoverable-invalid") ||
    typeof value.diagramType !== "string" ||
    !isDiagramType(value.diagramType) ||
    typeof value.syntaxId !== "string" ||
    value.syntaxId.trim().length === 0 ||
    typeof value.effectiveLayoutId !== "string" ||
    value.effectiveLayoutId.trim().length === 0
  ) {
    throw new Error("Merman returned an invalid editor diagram detection result.");
  }
  return Object.freeze({
    status: value.status,
    validity: value.validity,
    diagramType: value.diagramType,
    syntaxId: value.syntaxId,
    effectiveLayoutId: value.effectiveLayoutId,
  });
}

function isRecord(value: unknown): value is Record<string, unknown> {
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    return false;
  }
  const prototype = Object.getPrototypeOf(value);
  return prototype === Object.prototype || prototype === null;
}
