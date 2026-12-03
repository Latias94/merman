import * as assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import Module from "node:module";
import * as path from "node:path";
import { describe, it } from "node:test";
import { transformSync } from "esbuild";
import type * as vscode from "vscode";

import { BUNDLED_ANALYSIS_CONFIG_PROJECTION } from "../generated/analysis-config-baseline.js";

const states = { Stopped: 1, Starting: 2, Running: 3, StartFailed: 4 };

class FakeLanguageClient {
  state = states.Stopped;
  stopped = false;
  stopCalls = 0;
  disposedStateListeners = 0;
  readonly notifications: unknown[] = [];
  readonly traces: number[] = [];
  readonly initializeResult = {
    capabilities: {
      experimental: { merman: { requests: { configSchema: "merman/configSchema" } } },
    },
  };
  private readonly stateListeners = new Set<(event: { newState: number; oldState: number }) => void>();

  constructor(
    private readonly host: FakeExtensionHost,
    readonly serverOptions: { run: { command: string; args: string[] } },
    readonly outputChannel: { appendLine(): void; warn(): void },
  ) {}

  get activeStateListenerCount(): number {
    return this.stateListeners.size;
  }

  async setTrace(trace: number): Promise<void> {
    this.traces.push(trace);
  }

  onDidChangeState(listener: (event: { newState: number; oldState: number }) => void): vscode.Disposable {
    this.stateListeners.add(listener);
    let disposed = false;
    return {
      dispose: () => {
        if (disposed) {
          return;
        }
        disposed = true;
        this.stateListeners.delete(listener);
        this.disposedStateListeners += 1;
      },
    };
  }

  async start(): Promise<void> {
    const startFailure = this.host.nextStartFailure;
    this.host.nextStartFailure = undefined;
    if (startFailure) {
      if (startFailure.emitStartFailed) {
        this.changeState(states.StartFailed);
      }
      throw startFailure.error;
    }
    this.changeState(states.Running);
  }

  async stop(): Promise<void> {
    this.stopCalls += 1;
    if (this.state === states.StartFailed) {
      throw new Error("Client is not running and can't be stopped.");
    }
    const failure = this.host.nextStopFailure;
    this.host.nextStopFailure = undefined;
    const gate = this.host.stopGate;
    this.host.stopGate = undefined;
    if (gate) {
      gate.entered.resolve();
      await gate.release.promise;
    }
    if (failure) {
      throw failure;
    }
    this.stopped = true;
    this.changeState(states.Stopped);
  }

  emitState(newState: number): void {
    this.changeState(newState);
  }

  async sendRequest(): Promise<unknown> {
    return {
      ...BUNDLED_ANALYSIS_CONFIG_PROJECTION,
      version: 2,
      rule_catalog_method: "merman/ruleCatalog",
    };
  }

  async sendNotification(_method: string, payload: unknown): Promise<void> {
    this.notifications.push(payload);
    const gate = this.host.configurationGate;
    this.host.configurationGate = undefined;
    if (gate) {
      gate.entered.resolve();
      await gate.release.promise;
    }
  }

  private changeState(newState: number): void {
    const oldState = this.state;
    this.state = newState;
    for (const listener of this.stateListeners) {
      listener({ newState, oldState });
    }
  }
}

class FakeExtensionHost {
  readonly clients: FakeLanguageClient[] = [];
  readonly errors: string[] = [];
  readonly statusItems: Array<{
    text: string;
    tooltip: string;
    command?: string;
    showCalls: number;
    disposeCalls: number;
    disposed: boolean;
    show(): void;
    dispose(): void;
  }> = [];
  status = this.createStatusBarItemRecord();
  readonly settings = new Map<string, unknown>([
    ["merman.server.path", `${path.dirname(process.execPath)}/./${path.basename(process.execPath)}`],
  ]);
  readonly context = {
    extensionUri: { fsPath: process.cwd() },
    subscriptions: [],
  } as unknown as vscode.ExtensionContext;
  nextStartFailure: { error: Error; emitStartFailed?: boolean } | undefined;
  nextStopFailure: Error | undefined;
  configurationGate: {
    entered: ReturnType<typeof deferred>;
    release: ReturnType<typeof deferred>;
  } | undefined;
  stopGate: {
    entered: ReturnType<typeof deferred>;
    release: ReturnType<typeof deferred>;
  } | undefined;
  private configurationListener: ((event: vscode.ConfigurationChangeEvent) => Promise<void>) | undefined;

  readonly vscode = {
    StatusBarAlignment: { Left: 1 },
    env: {},
    commands: {
      executeCommand: async () => {},
      registerCommand: () => ({ dispose() {} }),
    },
    window: {
      createStatusBarItem: () => {
        const item = this.createStatusBarItemRecord();
        this.statusItems.push(item);
        this.status = item;
        return item;
      },
      createOutputChannel: () => ({ appendLine() {}, warn() {}, dispose() {} }),
      showErrorMessage: (message: string) => this.errors.push(message),
    },
    workspace: {
      isTrusted: true,
      getConfiguration: (section: string) => ({
        get: (setting: string, fallback?: unknown) =>
          this.settings.get(`${section}.${setting}`) ?? fallback,
      }),
      onDidChangeConfiguration: (listener: (event: vscode.ConfigurationChangeEvent) => Promise<void>) => {
        this.configurationListener = listener;
        return { dispose() {} };
      },
      onDidGrantWorkspaceTrust: () => ({ dispose() {} }),
    },
  };

  private createStatusBarItemRecord() {
    const item = {
      text: "",
      tooltip: "",
      command: undefined as string | undefined,
      showCalls: 0,
      disposeCalls: 0,
      disposed: false,
      show() {
        item.showCalls += 1;
      },
      dispose() {
        item.disposeCalls += 1;
        item.disposed = true;
      },
    };
    return item;
  }

  createContext(): vscode.ExtensionContext {
    return {
      extensionUri: { fsPath: process.cwd() },
      subscriptions: [],
    } as unknown as vscode.ExtensionContext;
  }

  changeSetting(setting: string, value: unknown): Promise<void> {
    this.settings.set(setting, value);
    assert.ok(this.configurationListener);
    return this.configurationListener({
      affectsConfiguration: (section: string) =>
        setting === section || setting.startsWith(`${section}.`),
    });
  }

  blockNextConfiguration() {
    const gate = {
      entered: deferred(),
      release: deferred(),
    };
    this.configurationGate = gate;
    return gate;
  }

  blockNextStop() {
    const gate = { entered: deferred(), release: deferred() };
    this.stopGate = gate;
    return gate;
  }
}

if (process.env.MERMAN_LIFECYCLE_EXTENSION_HOST !== "1") {
  describe("extension configuration lifecycle", () => {
    it("updates trace messages and verbose logging without restarting the active client", async () => {
      const host = new FakeExtensionHost();
      const extension = loadExtension(host);
      try {
        await extension.activate(host.context);
        const client = host.clients[0]!;
        const notifications = client.notifications.length;
        for (const trace of ["messages", "verbose", "off"]) {
          await host.changeSetting("merman.trace.server", trace);
        }
        assert.deepEqual(client.traces, [0, 1, 2, 0]);
        assert.equal(host.clients.length, 1);
        assert.equal(client.stopped, false);
        assert.equal(client.notifications.length, notifications);
      } finally {
        await extension.deactivate();
      }
    });

    it("starts with the latest arguments after configuration changes during a blocked stop", async () => {
      const host = new FakeExtensionHost();
      const extension = loadExtension(host);
      await extension.activate(host.context);
      const originalClient = host.clients[0];
      assert.ok(originalClient);
      const gate = host.blockNextStop();
      const restart = host.changeSetting("merman.server.path", process.execPath);
      await gate.entered.promise;
      try {
        const argumentsChange = host.changeSetting("merman.server.args", ["--latest"]);
        const preview = host.changeSetting("merman.preview.background", "dark");
        gate.release.resolve();
        await Promise.all([restart, argumentsChange, preview]);
        assert.equal(originalClient.stopped, true);
        assert.equal(host.clients.length, 2);
        assert.equal(host.clients[1]?.stopped, false);
        assert.deepEqual(host.clients[1]?.serverOptions.run.args, ["--latest"]);
        assert.match(host.status.text, /Running$/);
        assert.deepEqual(host.errors, []);
      } finally {
        gate.release.resolve();
        await extension.deactivate();
      }
    });

    it("restarts after language intelligence is reenabled during a blocked stop", async () => {
      const host = new FakeExtensionHost();
      const extension = loadExtension(host);
      await extension.activate(host.context);
      const originalClient = host.clients[0];
      assert.ok(originalClient);
      const gate = host.blockNextStop();
      const disable = host.changeSetting("merman.languageIntelligence.enabled", false);
      await gate.entered.promise;
      try {
        const enable = host.changeSetting("merman.languageIntelligence.enabled", true);
        const preview = host.changeSetting("merman.preview.background", "dark");
        gate.release.resolve();
        await Promise.all([disable, enable, preview]);
        assert.equal(originalClient.stopped, true);
        assert.equal(host.clients.length, 2);
        assert.equal(host.clients[1]?.stopped, false);
        assert.match(host.status.text, /Running$/);
        assert.deepEqual(host.errors, []);
      } finally {
        gate.release.resolve();
        await extension.deactivate();
      }
    });

    it("keeps a required restart when a preview setting changes behind a blocked notification", async () => {
      const host = new FakeExtensionHost();
      const extension = loadExtension(host);
      await extension.activate(host.context);
      const originalClient = host.clients[0];
      assert.ok(originalClient);
      const gate = host.blockNextConfiguration();
      const blocked = host.changeSetting("merman.analysis.lint.profile", "strict");
      await gate.entered.promise;

      try {
        const restart = host.changeSetting("merman.server.path", process.execPath);
        const preview = host.changeSetting("merman.preview.background", "dark");
        gate.release.resolve();
        await Promise.all([blocked, restart, preview]);

        assert.equal(originalClient.stopped, true);
        assert.equal(host.clients.length, 2);
        assert.equal(host.clients[1]?.serverOptions.run.command, process.execPath);
        assert.deepEqual(host.clients[1]?.notifications.at(-1), {
          settings: { analysis: { lint: { profile: "strict" } } },
        });
        assert.match(host.status.text, /Running$/);
        assert.deepEqual(host.errors, []);
      } finally {
        gate.release.resolve();
        await extension.deactivate();
      }
    });

    it("stops the client before showing disabled status after a later preview setting event", async () => {
      const host = new FakeExtensionHost();
      const extension = loadExtension(host);
      await extension.activate(host.context);
      const originalClient = host.clients[0];
      assert.ok(originalClient);
      const gate = host.blockNextConfiguration();
      const blocked = host.changeSetting("merman.analysis.lint.profile", "strict");
      await gate.entered.promise;

      try {
        const disable = host.changeSetting("merman.languageIntelligence.enabled", false);
        const preview = host.changeSetting("merman.preview.background", "dark");
        gate.release.resolve();
        await Promise.all([blocked, disable, preview]);

        assert.equal(originalClient.stopped, true);
        assert.equal(host.clients.length, 1);
        assert.match(host.status.text, /Disabled$/);
        assert.deepEqual(host.errors, []);
      } finally {
        gate.release.resolve();
        await extension.deactivate();
      }
    });

    it("pushes the latest analysis configuration after an unrelated queued setting event", async () => {
      const host = new FakeExtensionHost();
      const extension = loadExtension(host);
      await extension.activate(host.context);
      const activeClient = host.clients[0];
      assert.ok(activeClient);
      const gate = host.blockNextConfiguration();
      const blocked = host.changeSetting("merman.analysis.lint.profile", "core");
      await gate.entered.promise;

      try {
        const analysis = host.changeSetting("merman.analysis.lint.profile", "strict");
        const preview = host.changeSetting("merman.preview.background", "dark");
        gate.release.resolve();
        await Promise.all([blocked, analysis, preview]);

        assert.equal(host.clients.length, 1);
        assert.equal(activeClient.stopped, false);
        assert.deepEqual(activeClient.notifications.at(-1), {
          settings: { analysis: { lint: { profile: "strict" } } },
        });
        assert.match(host.status.text, /Running$/);
      } finally {
        gate.release.resolve();
        await extension.deactivate();
      }
    });

    it("cleans up stale startup and starts with the latest settings after a configuration event", async () => {
      const host = new FakeExtensionHost();
      const extension = loadExtension(host);
      const gate = host.blockNextConfiguration();
      const activating = extension.activate(host.context);
      await gate.entered.promise;

      try {
        const analysis = host.changeSetting("merman.analysis.lint.profile", "strict");
        const preview = host.changeSetting("merman.preview.background", "dark");
        gate.release.resolve();
        await Promise.all([activating, analysis, preview]);

        assert.equal(host.clients.length, 2);
        assert.equal(host.clients[0]?.stopped, true);
        assert.equal(host.clients[1]?.stopped, false);
        assert.deepEqual(host.clients[1]?.notifications.at(-1), {
          settings: { analysis: { lint: { profile: "strict" } } },
        });
        assert.match(host.status.text, /Running$/);
        assert.deepEqual(host.errors, []);
      } finally {
        gate.release.resolve();
        await extension.deactivate();
      }
    });

    it("disposes state listeners on restart and deactivation so stopped clients cannot mutate status", async () => {
      const host = new FakeExtensionHost();
      const extension = loadExtension(host);
      try {
        await extension.activate(host.context);
        const firstClient = host.clients[0]!;
        const initialListeners = firstClient.activeStateListenerCount;
        assert.equal(firstClient.disposedStateListeners, 0);

        await host.changeSetting("merman.server.path", process.execPath);
        const secondClient = host.clients[1]!;
        assert.equal(initialListeners, 2);
        assert.equal(firstClient.disposedStateListeners, initialListeners);
        assert.equal(firstClient.activeStateListenerCount, 0);
        assert.equal(secondClient.disposedStateListeners, 0);

        firstClient.emitState(states.StartFailed);
        assert.match(host.status.text, /Running$/);
        assert.deepEqual(host.errors, []);

        await extension.deactivate();
        assert.equal(secondClient.disposedStateListeners, initialListeners);
        assert.equal(secondClient.activeStateListenerCount, 0);
      } finally {
        await extension.deactivate();
      }
    });

    it("cleans up StartFailed clients that reject stop and starts replacements on configuration changes", async () => {
      const host = new FakeExtensionHost();
      const extension = loadExtension(host);
      try {
        host.nextStartFailure = {
          error: new Error("spawn ENOENT"),
          emitStartFailed: true,
        };
        await extension.activate(host.context);

        const failedClient = host.clients[0]!;
        assert.equal(failedClient.state, states.StartFailed);
        assert.equal(failedClient.disposedStateListeners, 2);
        assert.equal(failedClient.activeStateListenerCount, 0);
        assert.deepEqual(host.errors, [
          "Merman language server failed to start: spawn ENOENT",
        ]);
        assert.match(host.status.text, /Failed$/);

        await host.changeSetting("merman.server.path", process.execPath);
        assert.equal(host.clients.length, 2);
        const runningClient = host.clients[1]!;
        assert.equal(runningClient.state, states.Running);
        assert.match(host.status.text, /Running$/);

        runningClient.emitState(states.StartFailed);
        runningClient.emitState(states.StartFailed);
        assert.deepEqual(host.errors, [
          "Merman language server failed to start: spawn ENOENT",
          "Merman language server failed to start.",
        ]);

        runningClient.emitState(states.Running);
        runningClient.emitState(states.StartFailed);
        assert.equal(host.errors.length, 3);

        await host.changeSetting("merman.preview.background", "dark");
        assert.equal(runningClient.activeStateListenerCount, 0);
        assert.equal(host.clients.length, 3);
        assert.equal(host.clients[2]?.state, states.Running);
      } finally {
        await extension.deactivate();
      }
    });

    it("replaces a client that reaches Stopped before its stop rejects", async () => {
      const host = new FakeExtensionHost();
      const extension = loadExtension(host);
      await extension.activate(host.context);
      const client = host.clients[0]!;
      const gate = host.blockNextStop();
      host.nextStopFailure = new Error("shutdown request failed");
      const restart = host.changeSetting("merman.server.path", process.execPath);
      try {
        await gate.entered.promise;
        client.emitState(states.Stopped);
        gate.release.resolve();
        await restart;

        assert.equal(client.activeStateListenerCount, 0);
        assert.equal(host.clients.length, 2);
        assert.equal(host.clients[1]?.state, states.Running);
      } finally {
        gate.release.resolve();
        await extension.deactivate();
      }
    });

    it("retries a rejected restart stop on the same client before starting a replacement", async () => {
      const host = new FakeExtensionHost();
      const extension = loadExtension(host);
      try {
        await extension.activate(host.context);
        const firstClient = host.clients[0]!;
        const listeners = firstClient.activeStateListenerCount;
        host.nextStopFailure = new Error("stop failed");

        await host.changeSetting("merman.server.path", process.execPath);
        assert.equal(host.clients.length, 1);
        assert.equal(firstClient.stopCalls, 1);
        assert.equal(firstClient.stopped, false);
        assert.equal(firstClient.activeStateListenerCount, listeners);

        await host.changeSetting("merman.preview.background", "dark");
        assert.equal(firstClient.stopCalls, 2);
        assert.equal(firstClient.stopped, true);
        assert.equal(firstClient.activeStateListenerCount, 0);
        assert.equal(host.clients.length, 2);
        assert.equal(host.clients[1]?.stopped, false);
      } finally {
        await extension.deactivate();
      }
    });

    it("shares deactivation and disposes the status item even when stop rejects", async () => {
      const host = new FakeExtensionHost();
      const extension = loadExtension(host);
      try {
        await extension.activate(host.context);
        const client = host.clients[0]!;
        const listeners = client.activeStateListenerCount;
        host.nextStopFailure = new Error("stop failed");

        const stopping = extension.deactivate();
        const concurrent = extension.deactivate();
        await Promise.all([
          assert.rejects(stopping, /stop failed/),
          assert.rejects(concurrent, /stop failed/),
        ]);
        assert.equal(stopping, concurrent);
        assert.equal(host.status.disposeCalls, 1);
        assert.equal(client.stopCalls, 1);
        assert.equal(client.activeStateListenerCount, listeners);

        await extension.deactivate();
        assert.equal(client.stopCalls, 2);
        assert.equal(client.activeStateListenerCount, 0);
        assert.equal(host.status.disposeCalls, 1);
      } finally {
        await extension.deactivate();
      }
    });

    it("handles stop rejection from subscription disposal", async () => {
      const host = new FakeExtensionHost();
      const extension = loadExtension(host);
      await extension.activate(host.context);
      const gate = host.blockNextStop();
      host.nextStopFailure = new Error("stop failed during disposal");
      try {
        for (const subscription of host.context.subscriptions) subscription.dispose();
        await gate.entered.promise;
        gate.release.resolve();
        await new Promise<void>((resolve) => setImmediate(resolve));
        assert.equal(host.status.disposeCalls, 1);
        assert.equal(host.clients[0]?.stopCalls, 1);
      } finally {
        gate.release.resolve();
        await extension.deactivate();
      }
    });

    it("handles StartFailed during the initial configuration push", async () => {
      const host = new FakeExtensionHost();
      const extension = loadExtension(host);
      const gate = host.blockNextConfiguration();
      const activating = extension.activate(host.context);
      try {
        await gate.entered.promise;
        const client = host.clients[0]!;
        client.emitState(states.StartFailed);
        client.emitState(states.Stopped);
        gate.release.resolve();
        await activating;

        assert.equal(client.stopped, true);
        assert.equal(client.activeStateListenerCount, 0);
        assert.match(host.status.text, /Failed$/);
        assert.equal(host.errors.length, 1);
        assert.match(host.errors[0]!, /Merman language server failed to start/);
      } finally {
        gate.release.resolve();
        await extension.deactivate();
      }
    });

    it("resets the status item and ignores subscription disposal from an older activation", async () => {
      const host = new FakeExtensionHost();
      const extension = loadExtension(host);
      try {
        const firstContext = host.createContext();
        await extension.activate(firstContext);
        assert.equal(host.statusItems.length, 1);
        const firstItem = host.statusItems[0]!;
        assert.equal(firstItem.disposed, false);
        assert.match(firstItem.text, /Running$/);

        await extension.deactivate();
        assert.equal(firstItem.disposed, true);
        assert.equal(firstItem.disposeCalls, 1);

        const secondContext = host.createContext();
        await extension.activate(secondContext);
        assert.equal(host.statusItems.length, 2);
        const secondItem = host.statusItems[1]!;
        assert.notEqual(secondItem, firstItem);
        assert.equal(secondItem.disposed, false);
        assert.match(secondItem.text, /Running$/);

        for (const subscription of firstContext.subscriptions) subscription.dispose();
        await new Promise<void>((resolve) => setImmediate(resolve));
        assert.equal(host.clients[1]?.stopCalls, 0);
        assert.equal(secondItem.disposed, false);

        for (const subscription of secondContext.subscriptions) {
          subscription.dispose();
        }
        await extension.deactivate();
        assert.equal(secondItem.disposed, true);
        assert.equal(secondItem.disposeCalls, 1);

        const thirdContext = host.createContext();
        await extension.activate(thirdContext);
        assert.equal(host.statusItems.length, 3);
        const thirdItem = host.statusItems[2]!;
        assert.equal(thirdItem.disposed, false);
        assert.match(thirdItem.text, /Running$/);
      } finally {
        await extension.deactivate();
      }
    });
  });
}

export async function run(): Promise<void> {
  assert.equal(process.env.MERMAN_LIFECYCLE_EXTENSION_HOST, "1");
  const vscodeHost = require("vscode") as typeof vscode;
  const failures: unknown[] = [];
  for (const scenario of ["restart", "disable"] as const) {
    const host = new FakeExtensionHost();
    const configuration = vscodeHost.workspace.getConfiguration("merman");
    await configuration.update("server.path", host.settings.get("merman.server.path"), 1);
    await configuration.update("languageIntelligence.enabled", true, 1);
    await configuration.update("analysis.lint.profile", "core", 1);
    await configuration.update("preview.background", "paper", 1);
    const completions: Promise<void>[] = [];
    let received: ReturnType<typeof deferred> | undefined;
    host.vscode.workspace.getConfiguration = (section) => vscodeHost.workspace.getConfiguration(section);
    host.vscode.workspace.onDidChangeConfiguration = (listener) =>
      vscodeHost.workspace.onDidChangeConfiguration((event) => {
        if (event.affectsConfiguration("merman")) {
          completions.push(listener(event));
          received?.resolve();
        }
      });
    const extension = loadExtension(host);
    await extension.activate(host.context);
    const originalClient = host.clients[0];
    assert.ok(originalClient);
    const gate = host.blockNextConfiguration();
    const changeSetting = async (setting: string, value: unknown): Promise<void> => {
      received = deferred();
      let timeout: NodeJS.Timeout | undefined;
      try {
        await configuration.update(setting, value, 1);
        await Promise.race([
          received.promise,
          new Promise<never>((_resolve, reject) => {
            timeout = setTimeout(() => reject(new Error(`No VS Code setting event for ${setting}`)), 10000);
          }),
        ]);
      } finally {
        clearTimeout(timeout);
      }
    };

    try {
      await changeSetting("analysis.lint.profile", "strict");
      await gate.entered.promise;
      if (scenario === "restart") {
        await changeSetting("server.path", process.execPath);
      } else {
        await changeSetting("languageIntelligence.enabled", false);
      }
      await changeSetting("preview.background", "dark");
      gate.release.resolve();
      await Promise.all(completions);

      assert.equal(originalClient.stopped, true, `${scenario} must stop the original client`);
      assert.deepEqual(host.errors, []);
      if (scenario === "restart") {
        assert.equal(host.clients.length, 2);
        assert.equal(host.clients[1]?.serverOptions.run.command, process.execPath);
        const notification = host.clients[1]?.notifications.at(-1) as {
          settings: { analysis: { lint: { profile: string } } };
        };
        assert.equal(notification.settings.analysis.lint.profile, "strict");
        assert.match(host.status.text, /Running$/);
      } else {
        assert.equal(host.clients.length, 1);
        assert.match(host.status.text, /Disabled$/);
      }
      console.log(`Passed real VS Code setting events: ${scenario} -> preview.background`);
    } catch (error) {
      console.error(error);
      failures.push(error);
    } finally {
      gate.release.resolve();
      await extension.deactivate();
      for (const subscription of host.context.subscriptions) {
        subscription.dispose();
      }
    }
  }
  assert.equal(failures.length, 0, "real VS Code setting lifecycle scenarios must pass");
}

function deferred(): { promise: Promise<void>; resolve(): void } {
  let resolve!: () => void;
  const promise = new Promise<void>((complete) => {
    resolve = complete;
  });
  return { promise, resolve };
}

function loadExtension(host: FakeExtensionHost): typeof import("../extension.js") {
  const extensionPath = require.resolve("../extension.js");
  const extensionModule = new Module(extensionPath, module) as Module & {
    _compile(source: string, filename: string): void;
  };
  extensionModule.filename = extensionPath;
  extensionModule.paths = module.paths;
  const { code } = transformSync(
    readFileSync(path.resolve(__dirname, "../../src/extension.ts"), "utf8"),
    { loader: "ts", format: "cjs", target: "node22" },
  );
  type LoadModule = (this: unknown, request: string, parent: unknown, isMain: boolean) => unknown;
  const moduleWithLoad = Module as typeof Module & { _load: LoadModule };
  const originalLoad = moduleWithLoad._load;
  moduleWithLoad._load = function patchedLoad(
    this: unknown,
    request: string,
    parent: unknown,
    isMain: boolean,
  ): unknown {
    if (request === "vscode") {
      return host.vscode;
    }
    if (request === "vscode-languageclient/node") {
      return {
        State: states,
        Trace: { Off: 0, Messages: 1, Verbose: 2 },
        TransportKind: { stdio: 0 },
        RevealOutputChannelOn: { Never: 0 },
        LanguageClient: class extends FakeLanguageClient {
          constructor(
            _id: string,
            _name: string,
            serverOptions: ConstructorParameters<typeof FakeLanguageClient>[1],
            options: { outputChannel: FakeLanguageClient["outputChannel"] },
          ) {
            super(host, serverOptions, options.outputChannel);
            host.clients.push(this);
          }
        },
      };
    }
    if (request === "./preview.js") {
      return { registerPreview() {} };
    }
    if (request === "./export.js") {
      return { registerExport() {} };
    }
    if (request === "./codelens.js") {
      return { registerSourceCodeLens() {} };
    }
    return originalLoad.call(this, request, parent, isMain);
  };
  try {
    for (const name of ["server", "config", "workspace", "language-server-output"]) {
      delete require.cache[require.resolve(`../${name}.js`)];
    }
    extensionModule._compile(code, extensionPath);
    return extensionModule.exports as typeof import("../extension.js");
  } finally {
    moduleWithLoad._load = originalLoad;
  }
}
