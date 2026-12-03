import * as assert from "node:assert/strict";
import { describe, it } from "node:test";

import { startLanguageClientWithCleanup } from "../language-client-start.js";

class FakeLanguageClient {
  startCalls = 0;
  stopCalls = 0;

  constructor(private readonly startError?: Error) {}

  async start(): Promise<void> {
    this.startCalls += 1;
    if (this.startError) {
      throw this.startError;
    }
  }

  async stop(): Promise<void> {
    this.stopCalls += 1;
  }
}

describe("language client startup cleanup", () => {
  it("assigns the client only after start and configuration push succeed", async () => {
    const client = new FakeLanguageClient();
    let assigned: FakeLanguageClient | undefined;
    let pushCalls = 0;
    const events: string[] = [];

    await startLanguageClientWithCleanup({
      client,
      generation: 1,
      startingTooltip: "Starting language server",
      failedTooltip: "Merman language server failed to start.",
      isCurrentGeneration: () => true,
      wireClient: () => {},
      validateClient: () => {
        events.push("validate");
      },
      updateStatus: () => {},
      pushConfiguration: async () => {
        events.push("push");
        pushCalls += 1;
      },
      assignClient: (activeClient) => {
        events.push("assign");
        assigned = activeClient;
      },
      stopClient: (activeClient) => activeClient.stop(),
      showStartError: () => {},
    });

    assert.equal(client.startCalls, 1);
    assert.equal(pushCalls, 1);
    assert.equal(assigned, client);
    assert.deepEqual(events, ["validate", "push", "assign"]);
  });

  it("stops a client whose start rejects without assigning it", async () => {
    const client = new FakeLanguageClient(new Error("server start exploded"));
    let assigned = false;
    const errors: string[] = [];

    await assert.rejects(
      () =>
        startLanguageClientWithCleanup({
          client,
          generation: 1,
          startingTooltip: "Starting language server",
          failedTooltip: "Merman language server failed to start.",
          isCurrentGeneration: () => true,
          wireClient: () => {},
          validateClient: () => {},
          updateStatus: () => {},
          pushConfiguration: async () => {},
          assignClient: () => {
            assigned = true;
          },
          stopClient: (activeClient) => activeClient.stop(),
          showStartError: (message) => {
            errors.push(message);
          },
        }),
      /server start exploded/,
    );

    assert.equal(client.startCalls, 1);
    assert.equal(client.stopCalls, 1);
    assert.equal(assigned, false);
    assert.deepEqual(errors, [
      "Merman language server failed to start: server start exploded",
    ]);
  });

  it("stops a client whose configuration push rejects without assigning it", async () => {
    const client = new FakeLanguageClient();
    let assigned = false;
    const errors: string[] = [];

    await assert.rejects(
      () =>
        startLanguageClientWithCleanup({
          client,
          generation: 1,
          startingTooltip: "Starting language server",
          failedTooltip: "Merman language server failed to start.",
          isCurrentGeneration: () => true,
          wireClient: () => {},
          validateClient: () => {},
          updateStatus: () => {},
          pushConfiguration: async () => {
            throw new Error("configuration push exploded");
          },
          assignClient: () => {
            assigned = true;
          },
          stopClient: (activeClient) => activeClient.stop(),
          showStartError: (message) => {
            errors.push(message);
          },
        }),
      /configuration push exploded/,
    );

    assert.equal(client.startCalls, 1);
    assert.equal(client.stopCalls, 1);
    assert.equal(assigned, false);
    assert.deepEqual(errors, [
      "Merman language server failed to start: configuration push exploded",
    ]);
  });

  it("stops before configuration when initialized capability validation fails", async () => {
    const client = new FakeLanguageClient();
    let pushCalls = 0;
    const errors: string[] = [];

    await assert.rejects(
      () =>
        startLanguageClientWithCleanup({
          client,
          generation: 1,
          startingTooltip: "Starting language server",
          failedTooltip: "Merman language server failed to start.",
          isCurrentGeneration: () => true,
          wireClient: () => {},
          validateClient: () => {
            throw new Error("incompatible analysis contract");
          },
          updateStatus: () => {},
          pushConfiguration: async () => {
            pushCalls += 1;
          },
          assignClient: () => {},
          stopClient: (activeClient) => activeClient.stop(),
          showStartError: (message) => errors.push(message),
        }),
      /incompatible analysis contract/,
    );

    assert.equal(client.startCalls, 1);
    assert.equal(client.stopCalls, 1);
    assert.equal(pushCalls, 0);
    assert.deepEqual(errors, [
      "Merman language server failed to start: incompatible analysis contract",
    ]);
  });

  it("stops without assigning when the lifecycle generation changes during startup", async () => {
    const client = new FakeLanguageClient();
    let assigned = false;

    await startLanguageClientWithCleanup({
      client,
      generation: 1,
      startingTooltip: "Starting language server",
      failedTooltip: "Merman language server failed to start.",
      isCurrentGeneration: () => false,
      wireClient: () => {},
      validateClient: () => {},
      updateStatus: () => {},
      pushConfiguration: async () => {
        throw new Error("must not push stale configuration");
      },
      assignClient: () => {
        assigned = true;
      },
      stopClient: (activeClient) => activeClient.stop(),
      showStartError: () => {},
    });

    assert.equal(client.startCalls, 1);
    assert.equal(client.stopCalls, 1);
    assert.equal(assigned, false);
  });

  it("reports stale startup after configuration push invalidates the lifecycle generation", async () => {
    const client = new FakeLanguageClient();
    let isCurrent = true;
    let assigned = false;
    let staleStartups = 0;

    await startLanguageClientWithCleanup({
      client,
      generation: 1,
      startingTooltip: "Starting language server",
      failedTooltip: "Merman language server failed to start.",
      isCurrentGeneration: () => isCurrent,
      wireClient: () => {},
      validateClient: () => {},
      updateStatus: () => {},
      pushConfiguration: async () => {
        isCurrent = false;
      },
      assignClient: () => {
        assigned = true;
      },
      stopClient: (activeClient) => activeClient.stop(),
      showStartError: () => {},
      onStaleStartup: () => {
        staleStartups += 1;
      },
    });

    assert.equal(client.startCalls, 1);
    assert.equal(client.stopCalls, 1);
    assert.equal(assigned, false);
    assert.equal(staleStartups, 1);
  });

  it("does not report a failed startup if its generation changes during cleanup", async () => {
    const client = new FakeLanguageClient();
    const failure = new Error("configuration push failed");
    let current = true;
    const statuses: string[] = [];
    const errors: string[] = [];
    await assert.rejects(startLanguageClientWithCleanup({
      client,
      generation: 1,
      startingTooltip: "Starting language server",
      failedTooltip: "Merman language server failed to start.",
      isCurrentGeneration: () => current,
      wireClient: () => {},
      validateClient: () => {},
      updateStatus: (status) => statuses.push(status),
      pushConfiguration: async () => { throw failure; },
      assignClient: () => assert.fail("Must not assign a failed client"),
      stopClient: async (activeClient) => {
        current = false;
        await activeClient.stop();
      },
      showStartError: (message) => errors.push(message),
    }), failure);
    assert.equal(client.stopCalls, 1);
    assert.deepEqual(statuses, ["Starting"]);
    assert.deepEqual(errors, []);
  });
});
