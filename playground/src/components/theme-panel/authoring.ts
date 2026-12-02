import type {
  ResolvedThemeV2, ThemeAppearance, ThemeDocumentV2, ThemePresetCatalogEntry, ThemeTexture,
} from "@mermanjs/web";

import type { ThemeAppearancePreference } from "../../lib/theme-appearance.ts";
import type { WorkspaceSnapshot } from "../../lib/workspace-snapshot.ts";
import { withAppearance } from "../../themes/authoring.ts";
import { isThemeAppearance } from "../../themes/v2.ts";

type ColorControl = "accent" | "canvas" | "surface";

export function usesClassicDiagramFont(workspace: Pick<WorkspaceSnapshot, "themePresetId" | "themeDocumentJson">): boolean {
  return workspace.themePresetId === null && workspace.themeDocumentJson === null;
}

export function effectiveSeed(
  document: ThemeDocumentV2, base: ThemeDocumentV2 | undefined, appearance: ThemeAppearance,
) {
  return { ...base?.seed, ...base?.appearances?.[appearance]?.seed, ...document.seed, ...document.appearances?.[appearance]?.seed };
}

export function withThemeColor(
  document: ThemeDocumentV2, base: ThemeDocumentV2 | undefined, appearance: ThemeAppearance,
  key: ColorControl, value: string,
): ThemeDocumentV2 {
  const layer = document.appearances?.[appearance];
  const role = key === "canvas" ? "canvas" : key === "surface" ? "surface.node" : null;
  const roleOverrides = [base?.roles, base?.appearances?.[appearance]?.roles, document.roles, layer?.roles];
  if (role && roleOverrides.some((roles) => roles && Object.hasOwn(roles, role))) {
    return withAppearance(document, appearance, { roles: { ...layer?.roles, [role]: value } });
  }
  return withAppearance(document, appearance, { seed: { ...layer?.seed, [key]: value } });
}

export function withBasePreset(
  document: ThemeDocumentV2, preset: Pick<ThemePresetCatalogEntry, "id" | "appearances">,
): ThemeDocumentV2 {
  const { appearances, default_appearance: defaultAppearance, ...shared } = document;
  const retained = Object.fromEntries(preset.appearances.flatMap((appearance) => {
    const layer = appearances?.[appearance];
    return layer ? [[appearance, layer] as const] : [];
  }));
  return {
    ...shared,
    extends: preset.id,
    ...(Object.keys(retained).length ? { appearances: retained } : {}),
    ...(defaultAppearance && preset.appearances.includes(defaultAppearance) ? { default_appearance: defaultAppearance } : {}),
  };
}

export function compatibleAppearancePreference(
  preference: ThemeAppearancePreference, supported: readonly ThemeAppearance[],
): ThemeAppearancePreference {
  return isThemeAppearance(preference) && supported.length > 0 && !supported.includes(preference)
    ? "default" : preference;
}

export function withBodyFamily(
  document: ThemeDocumentV2, family: ResolvedThemeV2["typography"]["body_family"],
): ThemeDocumentV2 {
  return { ...document, typography: { ...document.typography, body_family: family } };
}

export function colorInputValue(color?: string): string {
  if (color && /^#[0-9a-f]{6}([0-9a-f]{2})?$/i.test(color)) return color.slice(0, 7);
  if (color && /^#[0-9a-f]{3,4}$/i.test(color)) {
    return `#${[...color.slice(1, 4)].map((channel) => channel.repeat(2)).join("")}`;
  }
  return "#000000";
}

export function workshopTextures(accent: string): Record<ThemeTexture["kind"], readonly ThemeTexture[]> {
  return {
    none: [],
    grid: [{ kind: "grid", step_px: 20 }],
    dots: [{ kind: "dots", step_px: 12 }],
    ruled: [{ kind: "ruled", line_height_px: 24 }],
    fibers: [{ kind: "fibers" }],
    scanlines: [{ kind: "scanlines", step_px: 4 }],
    radial_wash: [{ kind: "radial_wash", color: accent }],
  };
}
