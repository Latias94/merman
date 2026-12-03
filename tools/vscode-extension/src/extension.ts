/*! Merman VS Code extension: see LICENSE and THIRD_PARTY_NOTICES.md in the packaged extension. */

import * as vscode from "vscode";
import { LanguageClient, State, StateChangeEvent } from "vscode-languageclient/node";

import {
  assertAnalysisConfigCapability,
  negotiateAnalysisConfig,
  type NegotiatedAnalysisConfig,
} from "./analysis-config-contract.js";
import { getDiagnosticsSettings, getLanguageIntelligenceSettings } from "./config.js";
import {
  applyLanguageClientTrace,
  createLanguageClient,
  type LanguageClientWithLogger,
  type LspRuleCatalogEntry,
  fetchConfigSchema,
  fetchRuleCatalog,
  pushConfiguration,
  serverStateLabel,
} from "./server.js";
import { registerSourceCodeLens } from "./codelens.js";
import { registerExport } from "./export.js";
import {
  PNG_CLIPBOARD_AVAILABLE_CONTEXT,
  pngClipboardAvailable,
} from "./export-options.js";
import {
  LANGUAGE_INTELLIGENCE_SETTING,
  languageClientConfigurationAction,
  languageClientReconcileAction,
  languageClientWorkspaceTrustAction,
  languageIntelligenceDisabledMessage,
  type LanguageClientLifecycleAction,
  type LanguageIntelligenceSettings,
} from "./language-intelligence.js";
import { ensureLanguageServerOutputChannel } from "./language-server-output.js";
import { startLanguageClientWithCleanup } from "./language-client-start.js";
import { registerPreview } from "./preview.js";
import { runRestartLanguageServerCommand } from "./restart-command.js";
import { runServerBackedCommand } from "./server-backed-command.js";

interface ExtensionActivation {
  deactivating: boolean;
  deactivation?: Promise<void>;
}

interface OwnedLanguageClient extends LanguageClientWithLogger {
  statusListener?: vscode.Disposable;
  startupFailed: boolean;
}

let activation: ExtensionActivation | undefined;
let clientOwner: OwnedLanguageClient | undefined;
let client: LanguageClient | undefined;
let analysisConfigContract: NegotiatedAnalysisConfig | undefined;
let statusItem: vscode.StatusBarItem | undefined;
let statusItemDisposable: vscode.Disposable | undefined;
let lifecycleGeneration = 0;
let lifecycleQueue: Promise<void> = Promise.resolve();
let desiredLanguageIntelligenceSettings: LanguageIntelligenceSettings = { enabled: false };
let stopRequired = false;
let configurationRequired = false;
let traceRequired = false;

export async function activate(context: vscode.ExtensionContext): Promise<void> {
  while (activation) {
    await deactivateActivation(activation);
  }
  const currentActivation: ExtensionActivation = { deactivating: false };
  activation = currentActivation;
  const isActive = () => activation === currentActivation && !currentActivation.deactivating;

  context.subscriptions.push({
    dispose: () => {
      void deactivateActivation(currentActivation).catch(() => undefined);
    },
  });
  await setPngClipboardAvailabilityContext();
  if (!isActive()) {
    return;
  }
  ensureStatusItem(context);
  registerPreview(context);
  registerExport(context);
  registerSourceCodeLens(context);

  context.subscriptions.push(
    vscode.commands.registerCommand("merman.restartLanguageServer", async () => {
      if (!isActive()) {
        return;
      }
      return runRestartLanguageServerCommand({
        settings: getLanguageIntelligenceSettings(),
        updateDisabledStatus,
        runRestart: () => requestLanguageClientReconcile(context, "restart"),
        showWarningMessage: (message) => vscode.window.showWarningMessage(message),
        showInformationMessage: (message) => vscode.window.showInformationMessage(message),
      });
    }),
  );

  context.subscriptions.push(
    vscode.commands.registerCommand("merman.showRuleCatalog", async () => {
      if (!isActive()) {
        return;
      }
      await runServerBackedCommand({
        settings: getLanguageIntelligenceSettings(),
        client,
        request: fetchRuleCatalog,
        handleResponse: async (response) => showRuleCatalogPicker(response.rules),
        failureMessagePrefix: "Merman rule catalog request failed",
        showWarningMessage: (message) => vscode.window.showWarningMessage(message),
      });
    }),
  );

  context.subscriptions.push(
    vscode.commands.registerCommand("merman.showConfigSchema", async () => {
      if (!isActive()) {
        return;
      }
      await runServerBackedCommand({
        settings: getLanguageIntelligenceSettings(),
        client,
        request: fetchConfigSchema,
        handleResponse: async (response) => showJsonDocument("json", response),
        failureMessagePrefix: "Merman config schema request failed",
        showWarningMessage: (message) => vscode.window.showWarningMessage(message),
      });
    }),
  );

  context.subscriptions.push(
    vscode.workspace.onDidChangeConfiguration(async (event) => {
      if (!isActive() || !event.affectsConfiguration("merman")) {
        return;
      }

      const serverShapeChanged =
        event.affectsConfiguration("merman.server.path") ||
        event.affectsConfiguration("merman.server.args") ||
        event.affectsConfiguration("merman.server.useCargoRun") ||
        event.affectsConfiguration("merman.server.cargoArgs");

      const diagnosticsEnabledChanged = event.affectsConfiguration("merman.diagnostics.enabled");
      const diagnosticsSettings = getDiagnosticsSettings();
      if (diagnosticsEnabledChanged && !diagnosticsSettings.enabled) {
        client?.diagnostics?.clear();
      }
      traceRequired ||= event.affectsConfiguration("merman.trace.server");

      await requestLanguageClientReconcile(
        context,
        languageClientConfigurationAction({
          affectsMerman: true,
          affectsAnalysis: event.affectsConfiguration("merman.analysis"),
          affectsLanguageIntelligence: event.affectsConfiguration(LANGUAGE_INTELLIGENCE_SETTING),
          diagnosticsEnabledChanged,
          diagnosticsEnabled: diagnosticsSettings.enabled,
          serverShapeChanged,
          hasClient: Boolean(client),
          settings: getLanguageIntelligenceSettings(),
        }),
      ).catch(() => undefined);
    }),
  );

  context.subscriptions.push(
    vscode.workspace.onDidGrantWorkspaceTrust(async () => {
      if (!isActive()) {
        return;
      }
      await requestLanguageClientReconcile(
        context,
        languageClientWorkspaceTrustAction(getLanguageIntelligenceSettings(), Boolean(client)),
      ).catch(() => undefined);
    }),
  );

  await reconcileLanguageClient(context);
}

async function setPngClipboardAvailabilityContext(): Promise<void> {
  await vscode.commands.executeCommand(
    "setContext",
    PNG_CLIPBOARD_AVAILABLE_CONTEXT,
    pngClipboardAvailable(process.platform, vscode.env.remoteName),
  );
}

export function deactivate(): Promise<void> {
  return activation ? deactivateActivation(activation) : Promise.resolve();
}

function deactivateActivation(currentActivation: ExtensionActivation): Promise<void> {
  if (activation !== currentActivation) {
    return Promise.resolve();
  }
  if (currentActivation.deactivation) {
    return currentActivation.deactivation;
  }
  currentActivation.deactivating = true;
  lifecycleGeneration += 1;
  stopRequired = false;
  configurationRequired = false;
  traceRequired = false;
  const deactivation = lifecycleQueue.then(deactivateClient).finally(() => {
    disposeStatusItem();
    currentActivation.deactivation = undefined;
    if (!clientOwner) {
      activation = undefined;
    }
  });
  currentActivation.deactivation = deactivation;
  return deactivation;
}

async function deactivateClient(): Promise<void> {
  const owner = clientOwner;
  if (!owner) {
    return;
  }
  try {
    await owner.client.stop();
  } catch (error) {
    if (!isClientStopped(owner.client)) {
      throw error;
    }
  }
  clientOwner = undefined;
  client = undefined;
  analysisConfigContract = undefined;
  owner.statusListener?.dispose();
  owner.stateLogger.dispose();
}

function isClientStopped(client: LanguageClient): boolean {
  return client.state === State.Stopped || client.state === State.StartFailed;
}

function requestLanguageClientReconcile(
  context: vscode.ExtensionContext,
  action: LanguageClientLifecycleAction,
): Promise<void> {
  desiredLanguageIntelligenceSettings = getLanguageIntelligenceSettings();
  stopRequired ||= action === "restart" || action === "stopAndDisable";
  configurationRequired ||= action === "pushConfiguration";
  lifecycleGeneration += 1;
  const run = lifecycleQueue
    .catch(() => undefined)
    .then(() => applyLanguageClientConfiguration(context));
  lifecycleQueue = run.catch(() => undefined);
  return run;
}

function isCurrentLifecycleGeneration(generation: number): boolean {
  return generation === lifecycleGeneration;
}

async function reconcileLanguageClient(context: vscode.ExtensionContext): Promise<void> {
  await requestLanguageClientReconcile(
    context,
    languageClientReconcileAction(getLanguageIntelligenceSettings(), Boolean(client)),
  ).catch(() => undefined);
}

async function startClient(
  context: vscode.ExtensionContext,
  tooltip: string,
  generation: number,
): Promise<void> {
  if (!isCurrentLifecycleGeneration(generation)) {
    return;
  }
  ensureStatusItem(context);
  let createdClient: LanguageClientWithLogger;
  try {
    createdClient = await createLanguageClient(
      context,
      ensureLanguageServerOutputChannel(context),
    );
  } catch (error) {
    if (isCurrentLifecycleGeneration(generation)) {
      updateStatusBar("Failed", "Merman language server failed to start.");
      void vscode.window.showErrorMessage(formatStartupError(error));
    }
    throw error;
  }
  if (!isCurrentLifecycleGeneration(generation)) {
    createdClient.stateLogger.dispose();
    return;
  }
  const owner: OwnedLanguageClient = { ...createdClient, startupFailed: false };
  clientOwner = owner;
  let pendingAnalysisConfigContract: NegotiatedAnalysisConfig | undefined;
  await startLanguageClientWithCleanup({
    client: owner.client,
    generation,
    startingTooltip: tooltip,
    failedTooltip: "Merman language server failed to start.",
    isCurrentGeneration: isCurrentLifecycleGeneration,
    wireClient: () => wireClientStatus(owner, generation),
    validateClient: async (activeClient) => {
      assertAnalysisConfigCapability(activeClient.initializeResult);
      pendingAnalysisConfigContract = negotiateAnalysisConfig(
        await fetchConfigSchema(activeClient),
      );
    },
    updateStatus: updateStatusBar,
    pushConfiguration: async (activeClient) => {
      const contract = pendingAnalysisConfigContract;
      if (!contract) {
        throw new Error("Merman analysis config schema was not negotiated.");
      }
      await pushConfiguration(activeClient, contract);
    },
    assignClient: (activeClient) => {
      if (owner.startupFailed) {
        throw new Error("The client entered StartFailed during startup.");
      }
      const contract = pendingAnalysisConfigContract;
      if (!contract) {
        throw new Error("Merman analysis config schema was not negotiated.");
      }
      client = activeClient;
      analysisConfigContract = contract;
    },
    stopClient: deactivateClient,
    showStartError: (message) => {
      void vscode.window.showErrorMessage(message);
    },
    onStaleStartup: () => {
      if (!activation?.deactivating) {
        void reconcileLanguageClient(context).catch(() => undefined);
      }
    },
  });
}

async function applyLanguageClientConfiguration(context: vscode.ExtensionContext): Promise<void> {
  if (activation?.deactivating) {
    return;
  }
  const generation = lifecycleGeneration;
  const restarting = stopRequired;
  if (stopRequired || !desiredLanguageIntelligenceSettings.enabled || (clientOwner && (!client || isClientStopped(client)))) {
    stopRequired = false;
    try {
      await deactivateClient();
    } catch (error) {
      stopRequired = true;
      throw error;
    }
  }
  if (!isCurrentLifecycleGeneration(generation)) {
    return;
  }
  if (!desiredLanguageIntelligenceSettings.enabled) {
    configurationRequired = false;
    traceRequired = false;
    updateDisabledStatus();
    return;
  }
  if (!client) {
    configurationRequired = false;
    traceRequired = false;
    await startClient(
      context,
      restarting ? "Restarting language server" : "Starting language server",
      generation,
    );
    return;
  }
  if (traceRequired) {
    traceRequired = false;
    await applyLanguageClientTrace(client);
    if (!isCurrentLifecycleGeneration(generation)) {
      return;
    }
  }
  if (configurationRequired) {
    const contract = analysisConfigContract;
    if (!contract) {
      throw new Error("Merman analysis config schema was not negotiated.");
    }
    configurationRequired = false;
    try {
      await pushConfiguration(client, contract);
    } catch (error) {
      configurationRequired = true;
      throw error;
    }
  }
}

function updateDisabledStatus(): void {
  updateStatusBar("Disabled", languageIntelligenceDisabledMessage());
}

function wireClientStatus(owner: OwnedLanguageClient, generation: number): void {
  const activeClient = owner.client;
  updateStatusBar(serverStateLabel(activeClient.state));
  let startFailedNotified = false;
  owner.statusListener = activeClient.onDidChangeState((event: StateChangeEvent) => {
    const starting = client !== activeClient;
    if (clientOwner !== owner || activation?.deactivating || (starting && !isCurrentLifecycleGeneration(generation))) {
      return;
    }
    updateStatusBar(serverStateLabel(event.newState));
    if (event.newState === State.Running) {
      startFailedNotified = false;
      return;
    }
    if (event.newState === State.StartFailed) {
      if (starting) {
        owner.startupFailed = true;
      } else if (!startFailedNotified) {
        startFailedNotified = true;
        void vscode.window.showErrorMessage("Merman language server failed to start.");
      }
    }
  });
}

function ensureStatusItem(context: vscode.ExtensionContext): void {
  if (statusItem) {
    statusItem.show();
    return;
  }
  const item = vscode.window.createStatusBarItem(vscode.StatusBarAlignment.Left, 20);
  item.command = "merman.restartLanguageServer";
  item.show();
  statusItem = item;
  let disposed = false;
  const disposable: vscode.Disposable = {
    dispose: () => {
      if (disposed) {
        return;
      }
      disposed = true;
      if (statusItem === item) {
        statusItem = undefined;
      }
      if (statusItemDisposable === disposable) {
        statusItemDisposable = undefined;
      }
      item.dispose();
    },
  };
  statusItemDisposable = disposable;
  context.subscriptions.push(disposable);
}

function disposeStatusItem(): void {
  const disposable = statusItemDisposable;
  statusItemDisposable = undefined;
  if (disposable) {
    disposable.dispose();
    return;
  }
  const activeStatusItem = statusItem;
  statusItem = undefined;
  activeStatusItem?.dispose();
}

function updateStatusBar(stateLabel: string, tooltip?: string): void {
  if (!statusItem) {
    return;
  }
  statusItem.text = `$(symbol-event) Merman ${stateLabel}`;
  statusItem.tooltip = tooltip ?? "Click to restart the Merman language server";
}

function formatStartupError(error: unknown): string {
  const message = error instanceof Error ? error.message : String(error);
  return `Merman language server failed to start: ${message}`;
}

async function showRuleCatalogPicker(rules: LspRuleCatalogEntry[]): Promise<void> {
  const items = rules.map((rule) => ({
    label: rule.id,
    description: `${rule.default_severity} · ${rule.default_profile}`,
    detail: rule.description,
    rule,
  }));
  const picked = await vscode.window.showQuickPick(items, {
    placeHolder: "Select a Merman rule to inspect",
    matchOnDescription: true,
    matchOnDetail: true,
  });
  if (!picked) {
    return;
  }
  await showMarkdownDocument(renderRuleMarkdown(picked.rule));
}

async function showJsonDocument(language: string, payload: unknown): Promise<void> {
  const document = await vscode.workspace.openTextDocument({
    language,
    content: `${JSON.stringify(payload, null, 2)}\n`,
  });
  await vscode.window.showTextDocument(document, {
    preview: false,
  });
}

async function showMarkdownDocument(content: string): Promise<void> {
  const document = await vscode.workspace.openTextDocument({
    language: "markdown",
    content,
  });
  await vscode.window.showTextDocument(document, {
    preview: false,
  });
}

function renderRuleMarkdown(rule: LspRuleCatalogEntry): string {
  const evidence =
    rule.evidence.length > 0
      ? rule.evidence.map((entry) => `- ${entry}`).join("\n")
      : "- None";
  return [
    `# ${rule.id}`,
    "",
    rule.description,
    "",
    `- Default severity: ${rule.default_severity}`,
    `- Default profile: ${rule.default_profile}`,
    `- Category: ${rule.category}`,
    `- Origin: ${rule.origin}`,
    `- Tags: ${rule.tags?.join(", ") || "none"}`,
    `- Enabled by default: ${rule.default_enabled ? "yes" : "no"}`,
    `- Configurable: ${rule.configurable ? "yes" : "no"}`,
    `- Quickfix available: ${rule.fixable ? "yes" : "no"}`,
    "",
    "## Evidence",
    "",
    evidence,
    "",
  ].join("\n");
}
