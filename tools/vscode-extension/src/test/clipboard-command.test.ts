import * as assert from "node:assert/strict";
import type { SpawnOptions } from "node:child_process";
import { EventEmitter } from "node:events";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { Writable } from "node:stream";
import { afterEach, describe, it } from "node:test";
import { setTimeout as delay } from "node:timers/promises";

import { runClipboardCommand } from "../clipboard-command.js";

const tempDirs: string[] = [];

afterEach(() => {
  for (const dir of tempDirs.splice(0)) {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

describe("clipboard command runner", () => {
  it("rejects synchronous spawn failures", async () => {
    await assert.rejects(
      runClipboardCommand("clipboard-tool", [], undefined, {
        spawnProcess: () => {
          throw new Error("spawn failed");
        },
      }),
      /spawn failed/,
    );
  });

  it("ignores stdout and stderr even when piping stdin", async () => {
    const observedStdio: Array<SpawnOptions["stdio"]> = [];
    for (const stdin of [Buffer.from("png"), Buffer.alloc(0), undefined]) {
      const child = Object.assign(new EventEmitter(), {
        stdin: stdin !== undefined
          ? new Writable({
            write(_chunk, _encoding, callback) {
              callback();
            },
            final(callback) {
              queueMicrotask(() => child.emit("close", 0, null));
              callback();
            },
          })
          : null,
        exitCode: null as number | null,
        signalCode: null as NodeJS.Signals | null,
        kill: () => true,
      });
      await runClipboardCommand("wl-copy", ["--type", "image/png"], stdin, {
        spawnProcess: (_command, _args, options) => {
          observedStdio.push(options.stdio);
          if (stdin === undefined) {
            queueMicrotask(() => child.emit("close", 0, null));
          }
          return child;
        },
      });
    }

    assert.deepEqual(observedStdio, [
      ["pipe", "ignore", "ignore"],
      ["pipe", "ignore", "ignore"],
      "ignore",
    ]);
  });

  it("resolves while a clipboard helper's background daemon is still alive", { timeout: 45000 }, async () => {
    const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), "merman-vscode-clipboard-"));
    tempDirs.push(tempDir);
    const payloadPath = path.join(tempDir, "payload.bin");
    const pidPath = path.join(tempDir, "daemon.pid");
    const stopPath = path.join(tempDir, "stop");
    const exitedPath = path.join(tempDir, "daemon.exited");

    const daemonSource = [
      "const fs = require('node:fs');",
      `process.on('exit', () => fs.renameSync(${JSON.stringify(pidPath)}, ${JSON.stringify(exitedPath)}));`,
      `const deadline = Date.now() + 30000;`,
      `setInterval(() => { if (fs.existsSync(${JSON.stringify(stopPath)})) process.exit(0); if (Date.now() > deadline) process.exit(1); }, 20);`,
      `fs.writeFileSync(${JSON.stringify(`${pidPath}.tmp`)}, String(process.pid));`,
      `fs.renameSync(${JSON.stringify(`${pidPath}.tmp`)}, ${JSON.stringify(pidPath)});`,
    ].join("\n");
    const helperSource = [
      "const fs = require('node:fs');",
      "const { spawn } = require('node:child_process');",
      "const chunks = [];",
      "process.stdin.on('data', (chunk) => chunks.push(chunk));",
      "process.stdin.on('end', () => {",
      `  fs.writeFileSync(${JSON.stringify(payloadPath)}, Buffer.concat(chunks));`,
      `  const daemon = spawn(process.execPath, ['-e', ${JSON.stringify(daemonSource)}], { stdio: 'inherit', detached: true, windowsHide: true });`,
      "  daemon.unref();",
      `  setInterval(() => { if (fs.existsSync(${JSON.stringify(pidPath)})) process.exit(0); }, 20);`,
      "});",
    ].join("\n");

    const payload = Buffer.from("png-bytes-for-wayland-daemon");
    try {
      await runClipboardCommand(process.execPath, ["-e", helperSource], payload, {
        timeoutMs: 20000,
      });
      assert.deepEqual(fs.readFileSync(payloadPath), payload);
      const daemonPid = Number(fs.readFileSync(pidPath, "utf8"));
      assert.ok(Number.isSafeInteger(daemonPid) && daemonPid > 1);
      assert.equal(process.kill(daemonPid, 0), true);
    } finally {
      fs.writeFileSync(stopPath, "stop");
      if (fs.existsSync(payloadPath)) {
        const deadline = Date.now() + 15000;
        while (!fs.existsSync(exitedPath) && Date.now() < deadline) {
          await delay(20);
        }
        assert.ok(fs.existsSync(exitedPath), "Daemon did not acknowledge shutdown");
      }
    }
  });

  for (const failure of ["timeout", "stdin error", "stdin throw"] as const) {
    it(`completes termination when ${failure} leaves the child open`, async () => {
      const events: string[] = [];
      const pipeError = Object.assign(new Error("write EPIPE"), { code: "EPIPE" });
      const input = new Writable({
        autoDestroy: false,
        write(_chunk, _encoding, callback) {
          callback(failure === "stdin error" ? pipeError : undefined);
        },
        destroy(error, callback) {
          events.push("destroy stdin");
          callback(error);
        },
      });
      if (failure === "stdin throw") {
        input.end = () => { throw pipeError; };
      }
      const child = Object.assign(new EventEmitter(), {
        stdin: input,
        exitCode: null,
        signalCode: null,
        kill: (signal: NodeJS.Signals) => {
          events.push(signal);
          if (signal === "SIGTERM" && failure === "timeout") {
            queueMicrotask(() => input.emit("error", pipeError));
          }
          return true;
        },
        unref: () => { events.push("unref child"); },
      });

      await assert.rejects(
        runClipboardCommand("wl-copy", ["--type", "image/png"], Buffer.from("png"), {
          timeoutMs: failure === "timeout" ? 10 : 10000,
          killGraceMs: 10,
          killDrainMs: 10,
          spawnProcess: () => child,
        }),
        failure === "timeout" ? /wl-copy timed out\./ : pipeError,
      );

      assert.deepEqual(events, ["SIGTERM", "SIGKILL", "destroy stdin", "unref child"]);
    });
  }

  it("ignores late stdin EPIPE errors after an early non-zero close", async () => {
    const child = Object.assign(new EventEmitter(), {
      stdin: new Writable({
        write(_chunk, _encoding, callback) {
          child.emit("close", 1, null);
          queueMicrotask(() => {
            callback(Object.assign(new Error("write EPIPE"), { code: "EPIPE" }));
          });
        },
      }),
      exitCode: null as number | null,
      signalCode: null as NodeJS.Signals | null,
      kill: () => true,
    });

    await assert.rejects(
      runClipboardCommand("wl-copy", ["--type", "image/png"], Buffer.from("png"), {
        spawnProcess: () => child,
      }),
      /wl-copy exited with status 1/,
    );
    await new Promise((resolve) => setImmediate(resolve));
  });
});
