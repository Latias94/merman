import { useMemo } from "react";
import {
  FALLBACK_ASCII_CAPABILITIES,
  FALLBACK_ASCII_SUPPORTED_TYPES,
  canonicalAsciiDiagramType,
  type AsciiCapability,
} from "@/src/lib/ascii-support";
import {
  selectMermanFacade,
  useMermanRuntime,
} from "@/src/runtime/use-merman-runtime";

export function useAsciiSupport() {
  const facade = useMermanRuntime(selectMermanFacade);
  const capabilities = useMemo(
    () =>
      facade
        ? facade.getAsciiCapabilities().map(normalizeCapability)
        : FALLBACK_ASCII_CAPABILITIES.map(normalizeCapability),
    [facade]
  );

  const capabilityMap = useMemo(() => {
    const map = new Map<string, AsciiCapability>();
    for (const capability of capabilities) {
      map.set(capability.diagram_type, capability);
    }
    return map;
  }, [capabilities]);

  const supportedTypes = useMemo(() => {
    const fromCapabilities = capabilities
      .filter((capability) => capability.primary_projection !== "none")
      .map((capability) => capability.diagram_type);
    return fromCapabilities.length > 0
      ? fromCapabilities
      : (facade?.getAsciiSupportedDiagrams() ?? FALLBACK_ASCII_SUPPORTED_TYPES);
  }, [capabilities, facade]);

  const supportedTypeSet = useMemo(() => new Set(supportedTypes), [supportedTypes]);

  return useMemo(
    () => ({
      capabilities,
      capabilityMap,
      supportedTypes,
      capabilityFor: (diagramType: string) =>
        capabilityMap.get(canonicalAsciiDiagramType(diagramType)) ?? null,
      isSupported: (diagramType: string) =>
        supportedTypeSet.has(canonicalAsciiDiagramType(diagramType)),
    }),
    [capabilities, capabilityMap, supportedTypeSet, supportedTypes]
  );
}

function normalizeCapability(capability: AsciiCapability): AsciiCapability {
  return {
    diagram_type: capability.diagram_type,
    display_name: capability.display_name,
    semantic_coverage: capability.semantic_coverage,
    primary_projection: capability.primary_projection,
    structured_text_fallback: capability.structured_text_fallback,
    layout_profiles: [...capability.layout_profiles],
    graph_presentations: [...capability.graph_presentations],
    width_profiles: [...capability.width_profiles],
    encodings: [...capability.encodings],
    fallback_encodings: [...capability.fallback_encodings],
    support_level: capability.support_level,
    limits: [...capability.limits],
  };
}
