import {
  GENERATED_ASCII_CAPABILITIES,
  type PlaygroundAsciiCapability,
} from "../generated/ascii-capabilities.ts";

import type { PlaygroundAsciiRenderOptions } from "../runtime/merman-core.ts";

export type AsciiPresentation = Required<Omit<PlaygroundAsciiRenderOptions, "max_width">> &
  Pick<PlaygroundAsciiRenderOptions, "max_width">;

export const DEFAULT_ASCII_PRESENTATION: AsciiPresentation = Object.freeze({
  charset: "unicode",
  color_mode: "plain",
  layout_profile: "canonical",
});

export function effectiveAsciiPresentation(
  presentation: AsciiPresentation,
  capability: AsciiCapability | null,
): AsciiPresentation {
  const profiles = capability?.layout_profiles ?? [];
  const layoutProfile = profiles.includes(presentation.layout_profile)
    ? presentation.layout_profile
    : profiles[0] ?? DEFAULT_ASCII_PRESENTATION.layout_profile;
  return {
    ...presentation,
    layout_profile: layoutProfile,
    max_width: layoutProfile === "auto" ? presentation.max_width ?? 80 : presentation.max_width,
  };
}

export function asciiRenderOverrides(
  presentation: AsciiPresentation,
): PlaygroundAsciiRenderOptions | undefined {
  return presentation.charset === DEFAULT_ASCII_PRESENTATION.charset &&
    presentation.color_mode === DEFAULT_ASCII_PRESENTATION.color_mode &&
    presentation.layout_profile === DEFAULT_ASCII_PRESENTATION.layout_profile &&
    presentation.max_width === undefined
    ? undefined
    : presentation;
}

export const FALLBACK_ASCII_CAPABILITIES = GENERATED_ASCII_CAPABILITIES;
export const FALLBACK_ASCII_SUPPORTED_TYPES = FALLBACK_ASCII_CAPABILITIES.filter(
  (capability) => capability.primary_projection !== "none"
).map((capability) => capability.diagram_type);

export type AsciiCapability = PlaygroundAsciiCapability;
export type { PlaygroundAsciiCapability };

export function canonicalAsciiDiagramType(diagramType: string): string {
  switch (diagramType) {
    case "gitGraph":
      return "gitgraph";
    case "railroadEbnf":
    case "railroadAbnf":
    case "railroadPeg":
      return "railroad";
    default:
      return diagramType;
  }
}

export function isAsciiSupported(
  diagramType: string,
  supportedTypes: readonly string[] = FALLBACK_ASCII_SUPPORTED_TYPES
): boolean {
  return supportedTypes.includes(canonicalAsciiDiagramType(diagramType));
}

export function asciiSupportLabelKey(
  capability: Pick<
    AsciiCapability,
    "semantic_coverage" | "primary_projection"
  > | null
): string {
  if (!capability || capability.primary_projection === "none") {
    return "asciiSupport.unsupported";
  }
  if (capability.primary_projection === "structured_text") {
    return "asciiSupport.structuredText";
  }
  return `asciiSupport.levels.${capability.semantic_coverage}`;
}

export function asciiSupportDescription(
  capability: Pick<AsciiCapability, "limits"> | null
): string {
  return capability?.limits?.find((limit) => limit.trim().length > 0) ?? "";
}
