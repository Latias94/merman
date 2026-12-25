import { statSync } from "node:fs";
import { isAbsolute } from "node:path";

import type { BinaryInvocation } from "./binaries.js";
import type { DiagramRenderSettings } from "./render-options.js";
import { runRenderProcess } from "./render-process.js";

const metadataByInvocation = new Map<string, {
  identity: string | undefined;
  pending: Promise<unknown>;
}>();
const MAX_PREVIEW_FRAME_BYTES = 4 * 1024 * 1024;

export function readCliMetadata(invocation: BinaryInvocation): Promise<unknown> {
  const key = cliMetadataKey(invocation);
  const identity = cliExecutableIdentity(invocation);
  const cached = metadataByInvocation.get(key);
  if (cached && cached.identity === identity) {
    return cached.pending;
  }

  const pending = runRenderProcess({
    invocation,
    source: "",
    timeoutMs: 15000,
    maxStdoutBytes: 8 * 1024 * 1024,
  }).then((result): unknown => JSON.parse(result.stdout.toString("utf8")));
  metadataByInvocation.set(key, { identity, pending });
  void pending.then(
    () => {
      if (identity === undefined) {
        discardCliMetadata(invocation, pending);
      }
    },
    () => discardCliMetadata(invocation, pending),
  );
  return pending;
}

function cliMetadataKey(invocation: BinaryInvocation): string {
  return JSON.stringify([invocation.command, invocation.cwd, invocation.args]);
}

export function discardCliMetadata(invocation: BinaryInvocation, pending: Promise<unknown>): void {
  const key = cliMetadataKey(invocation);
  if (metadataByInvocation.get(key)?.pending === pending) {
    metadataByInvocation.delete(key);
  }
}

function cliExecutableIdentity(invocation: BinaryInvocation): string | undefined {
  if (invocation.source === "cargo" || !isAbsolute(invocation.command)) {
    return undefined;
  }
  try {
    const stat = statSync(invocation.command, { bigint: true });
    return stat.isFile()
      ? `${stat.dev}:${stat.ino}:${stat.size}:${stat.mtimeNs}:${stat.ctimeNs}`
      : undefined;
  } catch {
    return undefined;
  }
}

export function previewLayoutFrameCapability(capabilities: unknown): {
  maxBytes: number;
  privateOutput: boolean;
} | undefined {
  const frame = (capabilities as {
    preview_layout_frame?: { protocol_version?: unknown; max_bytes?: unknown; private_output?: unknown };
  } | null)?.preview_layout_frame;
  if (frame?.protocol_version !== 1 ||
    typeof frame.max_bytes !== "number" || !Number.isSafeInteger(frame.max_bytes) ||
    frame.max_bytes <= 0) {
    return undefined;
  }
  return {
    maxBytes: Math.min(frame.max_bytes, MAX_PREVIEW_FRAME_BYTES),
    privateOutput: frame.private_output === true,
  };
}

export function supportsLayoutFitWidth(capabilities: unknown): boolean {
  return (capabilities as { layout_fit_width?: unknown } | null)?.layout_fit_width === true;
}

export function cliContractVersion(capabilities: unknown): number | undefined {
  const version = (capabilities as { cli_contract_version?: unknown } | null)?.cli_contract_version;
  return typeof version === "number" && Number.isSafeInteger(version) && version > 0
    ? version
    : undefined;
}

export function supportsPdfExport(capabilities: unknown): boolean {
  const outputs = (capabilities as { outputs?: unknown } | null)?.outputs;
  return Array.isArray(outputs) && outputs.some(
    (entry) => typeof entry === "object" && entry !== null && (entry as { id?: unknown }).id === "pdf",
  );
}

export function supportsOutlinedSvg(capabilities: unknown): boolean {
  return (capabilities as { outlined_svg?: unknown } | null)?.outlined_svg === true;
}

export function supportsNativeCompact(capabilities: unknown): boolean {
  return (capabilities as { native_compact?: unknown } | null)?.native_compact === true;
}

export function supportsSvgProfileFlag(capabilities: unknown): boolean {
  return (cliContractVersion(capabilities) ?? 0) >= 9 || supportsNativeCompact(capabilities);
}

export function supportsCompatibilityFlag(capabilities: unknown): boolean {
  return (cliContractVersion(capabilities) ?? 0) >= 9;
}

export function supportsLayoutFlag(capabilities: unknown): boolean {
  return (cliContractVersion(capabilities) ?? 0) >= 9;
}

export function supportsPreferShoalFlag(capabilities: unknown): boolean {
  if ((cliContractVersion(capabilities) ?? 0) < 9) {
    return false;
  }
  const caps = (capabilities as { capabilities?: unknown } | null)?.capabilities;
  if (!Array.isArray(caps)) {
    return true;
  }
  return caps.some(
    (entry) => typeof entry === "object" && entry !== null && (entry as { id?: unknown }).id === "layout-shoal",
  );
}

export function gateRenderSettingsForCli<T extends DiagramRenderSettings>(
  settings: T,
  capabilities: unknown,
): T {
  const gated: T = { ...settings };
  if (gated.compatibility && !supportsCompatibilityFlag(capabilities)) {
    delete gated.compatibility;
  }
  if (gated.svgProfile && gated.svgProfile !== "auto") {
    if (
      !supportsSvgProfileFlag(capabilities) ||
      (gated.svgProfile === "compact" && !supportsNativeCompact(capabilities))
    ) {
      delete gated.svgProfile;
    }
  }
  if (gated.layout && gated.layout !== "auto" && !supportsLayoutFlag(capabilities)) {
    delete gated.layout;
  }
  if (gated.preferShoal && gated.preferShoal !== "auto" && !supportsPreferShoalFlag(capabilities)) {
    delete gated.preferShoal;
  }
  return gated;
}
