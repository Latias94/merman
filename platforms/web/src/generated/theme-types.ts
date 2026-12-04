// @generated from crates/xtask/src/cmd/theme_contract/types.ts by `cargo run --locked -p xtask -- gen-theme-contract`.

import type { ThemeName } from "../public-catalog.js";

/** A concrete appearance selected by the host. */
export type ThemeAppearance = "light" | "dark";
/** High-level grouping category used by theme pickers and catalogs. */
export type ThemeCategory = "reading" | "editor" | "art" | "custom";
/** Precedence policy when both the host and Mermaid source declare a theme. */
export type ThemePrecedence = "host" | "source";

/** Complete built-in theme catalog and per-family native capability bitmasks. */
export interface ThemeCatalog {
  readonly schema_version: 2;
  readonly presets: readonly ThemePresetCatalogEntry[];
  readonly mermaid_themes: readonly ThemeName[];
  /** Native theme capability bit masks by logical diagram family. */
  readonly families: readonly { id: string; capabilities: number }[];
}

/** Metadata, supported appearances, and preview swatch for one built-in Theme v2 preset. */
export interface ThemePresetCatalogEntry {
  readonly id: string;
  readonly name: string;
  readonly description: string;
  readonly category: ThemeCategory;
  readonly appearances: readonly ThemeAppearance[];
  readonly default_appearance: ThemeAppearance;
  /** Semantic colors for the preset's default appearance. */
  readonly swatches: readonly [
    canvas: string, node: string, container: string,
    title: string, primaryText: string, firstDataFill: string,
  ];
}

/** Authorable Theme v2 document (schema version `2`) supporting `extends`, seeds, roles, typography, form, appearances, and per-family overrides. */
export interface ThemeDocument {
  readonly $schema?: string;
  readonly schema_version: 2;
  readonly id?: string;
  readonly name?: string;
  readonly description?: string;
  readonly category?: ThemeCategory;
  readonly extends?: string;
  readonly default_appearance?: ThemeAppearance;
  readonly seed?: ThemeSeed;
  readonly roles?: Partial<ThemeRoles>;
  readonly typography?: Partial<ThemeTypography>;
  readonly form?: ThemeFormPatch;
  readonly appearances?: Readonly<Partial<Record<ThemeAppearance, ThemeAppearanceLayer>>>;
  readonly overrides?: readonly ThemeFamilyOverride[];
}

/** A preset ID, `none` to clear the selection, or an editable v2 document. */
export type DiagramThemeSelection =
  | string
  | (ThemeDocument & {
      readonly preset?: never;
      readonly document?: never;
      readonly appearance?: never;
      readonly precedence?: never;
    })
  | ({
      readonly schema_version?: never;
      readonly appearance?: ThemeAppearance;
      readonly precedence?: ThemePrecedence;
    } & (
      | { readonly preset: string; readonly document?: never }
      | { readonly document: ThemeDocument; readonly preset?: never }
    ));

export type ThemeSeed = Readonly<Partial<Record<
  "canvas" | "ink" | "accent" | "surface" | "callout" | "info" | "success" | "warn" | "danger",
  string
>>>;

export type ThemePaint = string | {
  readonly kind: "linear_gradient";
  readonly angle_deg?: number;
  readonly stops: readonly { offset: number; color: string; opacity?: number }[];
};

export interface ThemeRoles {
  readonly canvas: ThemePaint;
  readonly "surface.node": string;
  readonly "surface.container": string;
  readonly "surface.callout": string;
  readonly "surface.emphasis": string;
  readonly "stroke.border": string;
  readonly "stroke.connector": string;
  readonly "stroke.guide": string;
  readonly "text.primary": string;
  readonly "text.muted": string;
  readonly "text.title": string;
  readonly "text.callout": string;
  readonly "text.on_emphasis": string;
  readonly "status.info": string;
  readonly "status.success": string;
  readonly "status.warn": string;
  readonly "status.danger": string;
}

type ThemeTextureColor = { readonly color?: string; readonly opacity?: number };

export type ThemeTexture =
  | { readonly kind: "none" }
  | (ThemeTextureColor & {
      readonly kind: "grid";
      readonly step_px: number;
      readonly major_every?: number;
      readonly major_opacity?: number;
    })
  | (ThemeTextureColor & { readonly kind: "dots"; readonly step_px: number; readonly radius_px?: number })
  | (ThemeTextureColor & {
      readonly kind: "ruled";
      readonly line_height_px: number;
      readonly margin_rule_color?: string;
      readonly margin_rule_x_px?: number;
    })
  | (ThemeTextureColor & { readonly kind: "fibers"; readonly angle_deg?: number; readonly cross?: boolean })
  | (ThemeTextureColor & { readonly kind: "scanlines"; readonly step_px: number })
  | {
      readonly kind: "radial_wash";
      readonly color: string;
      readonly opacity?: number;
      readonly cx?: number;
      readonly cy?: number;
      readonly radius?: number;
    };

interface ThemeShadowLayer {
  readonly dx: number;
  readonly dy: number;
  readonly blur?: number;
  readonly color: string;
  readonly opacity?: number;
}

interface ThemeGlow {
  readonly kind: "glow";
  readonly color: string;
  readonly blur: number;
  readonly opacity?: number;
}

export type ThemeElevationSpec =
  | "flat" | "soft" | "crisp"
  | { readonly kind: "layered_stack"; readonly layers: readonly ThemeShadowLayer[] }
  | ThemeGlow;

export type ThemeElevation =
  | { readonly kind: "flat" }
  | { readonly kind: "shadows"; readonly layers: readonly Required<ThemeShadowLayer>[] }
  | Required<ThemeGlow>;

type ThemeFontRole = "sans" | "serif" | "mono";

export interface ThemeTypography {
  readonly sans: readonly string[];
  readonly mono: readonly string[];
  readonly serif: readonly string[];
  readonly body_family: ThemeFontRole;
  readonly title_family: ThemeFontRole;
  readonly code_family: "mono" | "sans";
  readonly base_size_px: number;
  readonly title_weight: number;
  readonly label_weight: number;
}

export interface ThemeForm {
  readonly density: "compact" | "balanced" | "airy";
  readonly radius: number;
  readonly container_radius: number;
  readonly stroke_width: number;
  readonly connector_width: number;
  readonly edge_style: "curved" | "orthogonal" | "straight" | "sketch";
  readonly marker_style: "stealth" | "filled" | "open" | "classic";
  readonly edge_label_bg: "auto" | "canvas" | "pill" | "transparent";
  readonly chart: {
    readonly gridlines: boolean;
    readonly bar_radius: number;
    readonly bar_wireframe: boolean;
    readonly line_markers: boolean;
    readonly pie_gap_px: number;
    readonly pie_opacity: number;
  };
}

export interface ThemeFormPatch extends Partial<Omit<ThemeForm, "chart">> {
  readonly elevation?: ThemeElevationSpec;
  readonly chart?: Partial<ThemeForm["chart"]>;
}

interface ThemeCanvas {
  readonly textures: readonly ThemeTexture[];
  readonly padding_px: number;
}

interface ThemeDataPalette {
  readonly ink: readonly string[];
  readonly fill: readonly string[];
  readonly fill_ink: readonly string[];
  readonly pattern_encoding: boolean;
}

type ThemeDataPatch = Partial<Omit<ThemeDataPalette, "fill_ink">> & { readonly fill_ink?: string };

export interface ThemeAppearanceLayer {
  readonly seed?: ThemeSeed;
  readonly roles?: Partial<ThemeRoles>;
  readonly data?: ThemeDataPatch;
  readonly canvas?: Partial<ThemeCanvas>;
  readonly elevation?: ThemeElevationSpec;
}

export interface ThemeFamilyOverride {
  readonly families: readonly string[];
  readonly appearance?: ThemeAppearance;
  readonly roles?: Partial<ThemeRoles>;
  readonly data?: ThemeDataPatch;
  readonly form?: ThemeFormPatch;
  readonly elevation?: ThemeElevationSpec;
  readonly typography?: Partial<ThemeTypography>;
  readonly node_ordinal_palette?: boolean;
}

interface ResolvedFamilyTheme {
  readonly roles: ThemeRoles;
  readonly data: ThemeDataPalette;
  readonly typography: ThemeTypography;
  readonly form: ThemeForm;
  readonly elevation: ThemeElevation;
  readonly node_ordinal_palette: boolean;
}

/** Fully compiled Theme v2 token set for one concrete appearance, including resolved family overrides. */
export interface ResolvedTheme extends ResolvedFamilyTheme {
  readonly id: string | null;
  readonly appearance: ThemeAppearance;
  readonly canvas: ThemeCanvas;
  readonly family_overrides?: Readonly<Record<string, ResolvedFamilyTheme>>;
}

/** Structured diagnostic notice emitted while compiling or contrast-checking a Theme v2 document. */
export type ThemeNotice =
  | {
      readonly kind: "low_contrast";
      readonly foreground: string;
      readonly background: string;
      readonly ratio: number;
      readonly minimum: number;
    }
  | { readonly kind: "contrast_adjusted"; readonly foreground: string; readonly color: string }
  | {
      readonly kind: "appearance_polarity_mismatch";
      readonly appearance: ThemeAppearance;
      readonly family?: string;
    };

/** Effective rendering theme mode, resolved preset/appearance, and notices recorded for a render operation. */
export interface ThemeOutcome {
  readonly mode: "mermaid_parity" | "merman_native";
  readonly preset_id?: string;
  readonly appearance?: ThemeAppearance;
  readonly notices: readonly (ThemeNotice | string)[];
}

/** Aggregate WCAG contrast grade across checked foreground/background role pairs. */
export type ThemeContrastGrade = "warning" | "AA" | "AAA";

/** Measured WCAG contrast ratio for one semantic foreground/background pair. */
export interface ThemeContrastRow {
  readonly foreground: string;
  readonly background: string;
  readonly ratio: number;
}

/** Options controlling `resolveTheme()` appearance selection, contrast auto-fix, and `extends` expansion. */
export interface ThemeResolveOptions {
  readonly appearance?: ThemeAppearance;
  /** Adjust foreground colors in the resolved preview and emit `fixed_document` when it fits. */
  readonly auto_fix_contrast?: boolean;
  /** Inline `extends` into a standalone authoring document in `expanded_document`. */
  readonly expand?: boolean;
}

/** Structured syntax or validation failure returned when `resolveTheme()` rejects a document. */
export interface ThemeResolveError {
  readonly ok: false;
  /** One-based coordinates in the input document, when known. */
  readonly line: number | null;
  readonly column: number | null;
  readonly path: string | null;
  readonly message: string;
}

/** Result of compiling and validating a Theme v2 document via `resolveTheme()`. */
export type ThemeResolution =
  | {
      readonly ok: true;
      readonly resolved: ResolvedTheme;
      readonly notices: readonly ThemeNotice[];
      readonly contrast_grade?: ThemeContrastGrade;
      readonly contrast_rows?: readonly ThemeContrastRow[];
      readonly expanded_document?: ThemeDocument;
      readonly fixed_document?: ThemeDocument;
    }
  | ThemeResolveError;
