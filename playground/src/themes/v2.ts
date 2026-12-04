import type { ThemeAppearance, ThemeDocument } from "@mermanjs/web";

export const THEME_APPEARANCES = ["light", "dark"] as const;
export const THEME_DOCUMENT_BYTE_LIMIT = 256 * 1024;

export function isThemeAppearance(value: unknown): value is ThemeAppearance {
  return value === "light" || value === "dark";
}

export function parseThemeDocument(raw: string): ThemeDocument {
  const value: unknown = JSON.parse(raw);
  if (!value || typeof value !== "object" || !("schema_version" in value) || value.schema_version !== 2) {
    throw new Error("Expected a theme document with schema_version 2.");
  }
  return value as ThemeDocument;
}

export function formatThemeDocument(document: ThemeDocument): string {
  return `${JSON.stringify(document, null, 2)}\n`;
}
