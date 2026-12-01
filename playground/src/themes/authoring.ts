import type { ThemeAppearance, ThemeAppearanceLayer, ThemeContrastGrade, ThemeDocumentV2, ThemeResolution } from "@mermanjs/web";

export function withAppearance(
  document: ThemeDocumentV2,
  appearance: ThemeAppearance,
  patch: ThemeAppearanceLayer,
): ThemeDocumentV2 {
  return { ...document, appearances: {
    ...document.appearances,
    [appearance]: { ...document.appearances?.[appearance], ...patch },
  } };
}

/** Read the Rust compiler's WCAG contrast grade from a successful theme resolution. */
export function contrastGrade(resolution: Extract<ThemeResolution, { ok: true }>): ThemeContrastGrade {
  if (resolution.contrast_grade) return resolution.contrast_grade;
  return resolution.notices.some((notice) => notice.kind === "low_contrast") ? "warning" : "AA";
}
