import * as vscode from "vscode";
import {
  LanguageClient,
  LanguageClientOptions,
  RevealOutputChannelOn,
  StateChangeEvent,
  ServerOptions,
  State,
  Trace,
  TransportKind,
  vsdiag,
} from "vscode-languageclient/node";

import {
  getDiagnosticsSettings,
  getDidChangeConfigurationPayload,
  getInitializationAnalysisSettings,
  getServerSettings,
  getTraceSetting,
} from "./config.js";
import {
  CONFIG_SCHEMA_METHOD,
  RULE_CATALOG_METHOD,
  type AnalysisConfigSchemaProjection,
  type NegotiatedAnalysisConfig,
} from "./analysis-config-contract.js";
import { resolveMermanBinary } from "./binaries.js";
import {
  emptyDocumentDiagnosticReport,
  projectOwnedDiagnostics,
  projectOwnedDocumentDiagnosticReport,
} from "./diagnostic-ownership.js";
import { workspaceRoots } from "./workspace.js";

export type LspRuleTag = "deprecated";

export interface LspRuleCatalogEntry {
  id: string;
  description: string;
  evidence: string[];
  default_severity: string;
  category: string;
  tags?: LspRuleTag[];
  default_enabled: boolean;
  default_profile: string;
  origin: string;
  configurable: boolean;
  fixable: boolean;
}

export interface RuleCatalogResponse {
  version: number;
  rules: LspRuleCatalogEntry[];
}

export type ConfigSchemaResponse = AnalysisConfigSchemaProjection;

export interface LanguageClientWithLogger {
  client: LanguageClient;
  stateLogger: vscode.Disposable;
}

export async function createLanguageClient(
  context: vscode.ExtensionContext,
  outputChannel: vscode.LogOutputChannel,
): Promise<LanguageClientWithLogger> {
  const serverOptions = await resolveServerOptions(context, outputChannel);
  const clientOptions: LanguageClientOptions = {
    documentSelector: [
      { scheme: "file", language: "mermaid" },
      { scheme: "untitled", language: "mermaid" },
      { scheme: "file", language: "markdown" },
      { scheme: "untitled", language: "markdown" },
      { scheme: "file", language: "mdx" },
      { scheme: "untitled", language: "mdx" },
      { scheme: "file", pattern: "**/*.mdx" },
    ],
    outputChannel,
    revealOutputChannelOn: RevealOutputChannelOn.Never,
    initializationOptions: {
      analysis: getInitializationAnalysisSettings(),
    },
    markdown: {
      isTrusted: false,
      supportHtml: false,
    },
    middleware: {
      handleDiagnostics(uri, diagnostics, next) {
        next(uri, projectOwnedDiagnostics(diagnostics, getDiagnosticsSettings()));
      },
      async provideDiagnostics(document, previousResultId, token, next) {
        const settings = getDiagnosticsSettings();
        if (!settings.enabled) {
          return emptyDocumentDiagnosticReport() as vsdiag.DocumentDiagnosticReport;
        }
        const report = await next(document, previousResultId, token);
        return report
          ? (projectOwnedDocumentDiagnosticReport(
              report,
              settings,
            ) as vsdiag.DocumentDiagnosticReport)
          : report;
      },
      async provideWorkspaceDiagnostics(resultIds, token, resultReporter, next) {
        if (!getDiagnosticsSettings().enabled) {
          resultReporter(null);
          return { items: [] };
        }
        return next(resultIds, token, resultReporter);
      },
    },
  };

  const client = new LanguageClient(
    "merman-lsp",
    "Merman Language Server",
    serverOptions,
    clientOptions,
  );
  await applyLanguageClientTrace(client);
  const stateLogger = client.onDidChangeState((event: StateChangeEvent) => {
    outputChannel.appendLine(
      `[state] ${event.oldState.toString()} -> ${event.newState.toString()}`,
    );
  });
  return { client, stateLogger };
}

export async function pushConfiguration(
  client: LanguageClient,
  contract: NegotiatedAnalysisConfig,
): Promise<void> {
  const { payload, unsupportedRuleIds } = getDidChangeConfigurationPayload(contract);
  if (unsupportedRuleIds.length > 0) {
    client.outputChannel.warn(
      `Connected Merman server does not advertise these rule IDs as configurable; ignoring them: ${unsupportedRuleIds.join(", ")}`,
    );
  }
  await client.sendNotification("workspace/didChangeConfiguration", {
    settings: payload,
  });
}

export async function fetchRuleCatalog(client: LanguageClient): Promise<RuleCatalogResponse> {
  return client.sendRequest<RuleCatalogResponse>(RULE_CATALOG_METHOD);
}

export async function fetchConfigSchema(client: LanguageClient): Promise<ConfigSchemaResponse> {
  return client.sendRequest<ConfigSchemaResponse>(CONFIG_SCHEMA_METHOD);
}

export function serverStateLabel(state: State): string {
  switch (state) {
    case State.Starting:
      return "Starting";
    case State.Running:
      return "Running";
    case State.StartFailed:
      return "Failed";
    case State.Stopped:
    default:
      return "Stopped";
  }
}

async function resolveServerOptions(
  context: vscode.ExtensionContext,
  outputChannel: vscode.OutputChannel,
): Promise<ServerOptions> {
  const settings = getServerSettings();
  const invocation = resolveMermanBinary({
    binaryName: "merman-lsp",
    packageName: "merman-lsp",
    extensionPath: context.extensionUri.fsPath,
    workspaceRoots: workspaceRoots(),
    directArgs: settings.args,
    directArgsRequireWorkspaceTrust: true,
    explicitPath: settings.path,
    useCargoRun: settings.useCargoRun,
    cargoArgs: settings.cargoArgs,
    workspaceTrusted: vscode.workspace.isTrusted,
  });
  outputChannel.appendLine(
    `[server] ${invocation.label}: ${invocation.command} ${invocation.args.join(" ")}`.trim(),
  );
  const options = invocation.cwd ? { cwd: invocation.cwd } : undefined;
  return {
    run: {
      command: invocation.command,
      args: invocation.args,
      options,
      transport: TransportKind.stdio,
    },
    debug: {
      command: invocation.command,
      args: invocation.args,
      options,
      transport: TransportKind.stdio,
    },
  };
}

export function applyLanguageClientTrace(client: LanguageClient): Promise<void> {
  return client.setTrace(toTrace(getTraceSetting()));
}

function toTrace(value: ReturnType<typeof getTraceSetting>): Trace {
  switch (value) {
    case "messages":
      return Trace.Messages;
    case "verbose":
      return Trace.Verbose;
    default:
      return Trace.Off;
  }
}
