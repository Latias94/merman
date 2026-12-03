import * as cp from "node:child_process";
import type { Writable } from "node:stream";

interface ClipboardChildProcess {
  stdin: Writable | null;
  exitCode: number | null;
  signalCode: NodeJS.Signals | null;
  kill(signal?: NodeJS.Signals): boolean;
  unref?(): void;
  on(event: "error", listener: (error: Error) => void): this;
  on(event: "close", listener: (code: number | null, signal: NodeJS.Signals | null) => void): this;
}

type ClipboardCommandSpawner = (
  command: string,
  args: readonly string[],
  options: cp.SpawnOptions,
) => ClipboardChildProcess;

export interface ClipboardCommandOptions {
  env?: NodeJS.ProcessEnv;
  timeoutMs?: number;
  killGraceMs?: number;
  killDrainMs?: number;
  spawnProcess?: ClipboardCommandSpawner;
}

export function runClipboardCommand(
  command: string,
  args: readonly string[],
  stdin?: Buffer,
  options: ClipboardCommandOptions = {},
): Promise<void> {
  return new Promise((resolve, reject) => {
    let settled = false;
    let failure: Error | undefined;
    let timeoutTimer: NodeJS.Timeout | undefined;
    let killTimer: NodeJS.Timeout | undefined;
    let drainTimer: NodeJS.Timeout | undefined;
    const finish = (error?: Error): void => {
      if (settled) {
        return;
      }
      settled = true;
      clearTimeout(timeoutTimer);
      clearTimeout(killTimer);
      clearTimeout(drainTimer);
      if (error) {
        reject(error);
      } else {
        resolve();
      }
    };
    let child: ClipboardChildProcess;
    try {
      child = (options.spawnProcess ?? spawnClipboardProcess)(command, args, {
        env: options.env,
        stdio: stdin !== undefined ? ["pipe", "ignore", "ignore"] : "ignore",
        windowsHide: true,
      });
    } catch (error) {
      finish(error instanceof Error ? error : new Error(String(error)));
      return;
    }
    const signalIfRunning = (signal: NodeJS.Signals): void => {
      if (child.exitCode === null && child.signalCode === null) {
        child.kill(signal);
      }
    };
    const terminate = (error: Error): void => {
      if (settled || failure) {
        return;
      }
      failure = error;
      clearTimeout(timeoutTimer);
      killTimer = setTimeout(() => {
        drainTimer = setTimeout(() => {
          child.stdin?.destroy();
          child.unref?.();
          finish(error);
        }, options.killDrainMs ?? 1000);
        signalIfRunning("SIGKILL");
      }, options.killGraceMs ?? 1000);
      signalIfRunning("SIGTERM");
    };
    timeoutTimer = setTimeout(
      () => terminate(new Error(`${command} timed out.`)),
      options.timeoutMs ?? 30000,
    );
    child.on("error", terminate);
    child.on("close", (code) => {
      finish(failure ?? (code === 0 ? undefined : new Error(`${command} exited with status ${code ?? "unknown"}`)));
    });
    child.stdin?.on("error", terminate);
    if (stdin !== undefined) {
      try {
        child.stdin?.end(stdin);
      } catch (error) {
        terminate(error instanceof Error ? error : new Error(String(error)));
      }
    }
  });
}

function spawnClipboardProcess(
  command: string,
  args: readonly string[],
  options: cp.SpawnOptions,
): ClipboardChildProcess {
  return cp.spawn(command, [...args], options);
}
