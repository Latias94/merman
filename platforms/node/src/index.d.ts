/// <reference lib="esnext.disposable" />

export * from "./draw-list-binary.mjs";

export type MermanResourceProfile =
  | "interactive"
  | "constrained"
  | "trusted-native"
  | "unbounded-for-trusted-input";

export type MermanSvgProfile = "parity" | "compact" | "auto";
export type MermanLayoutBackend = "dagre" | "elk" | "cose-bilkent" | "cytoscape" | "shoal" | "grid" | "layered";

export type MermanCompatibilityPolicy = "mermaid-12" | "mermaid-13";

export interface MermanBindingOptions {
  version?: 4;
  /** Input semantic compatibility policy. Defaults to `"mermaid-13"`. */
  compatibility?: MermanCompatibilityPolicy | null;
  runtime_policy?: "deterministic";
  fixed_today?: string | null;
  /** Exact host-supplied Unix milliseconds; mutually exclusive with a non-null fixed_today. */
  fixed_unix_millis?: number | null;
  fixed_local_offset_minutes?: number | null;
  site_config?: {
    [key: string]: unknown;
    themeCSS?: never;
    theme_css?: never;
    secure?: never;
    securityLevel?: never;
    security_level?: never;
    dompurifyConfig?: never;
    dompurify_config?: never;
    maxEdges?: never;
    max_edges?: never;
    maxTextSize?: never;
    max_text_size?: never;
  };
  parse?: { suppress_errors?: boolean };
  /** DrawList v1 projection options. */
  draw_list?: {
    /** Bake endpoint markers and surface-contrast edge overlays into plain paths. */
    expand_markers?: boolean;
  };
  /** Layout viewport, responsive adaptation, and incremental Shoal frame options. */
  layout?: {
    /** Site layout default. Mermaid source configuration can still select the effective backend. */
    backend?: MermanLayoutBackend;
    /** Prefer Shoal where available, respecting explicit site and source layout settings. */
    prefer_shoal?: boolean;
    /**
     * Explicit width-fitting adaptation for Kanban and Shoal-backed families
     * (`flowchart`, `agentflow`, `swimlane`, `class`, `state`, `er`, `requirement`,
     * `usecase`, `architecture`, and `c4`).
     */
    adaptation?: "none" | "fit-width";
    container_width?: number;
    container_height?: number;
    screen_available_width?: number;
    /** Allow Shoal fit-width to fold wide leaf ranks. Defaults to `false`. */
    fold_wide_ranks?: boolean;
    /** Include a `shoal_layout_frame` snapshot in render metadata when rendering with Shoal. */
    capture_shoal_frame?: boolean;
    /** Replay the previous successful Shoal frame for this document and capture a new one. */
    previous_shoal_frame?: Readonly<Record<string, unknown>>;
  };
  environment?: {
    text_measurement?: "deterministic" | null;
    math_renderer?: "none" | "ratex";
  };
  resources?: {
    profile?: MermanResourceProfile;
    limits?: Record<string, number>;
  };
  /** A supplied selection replaces the constructor theme. Use `null` or `"none"` to clear it. */
  theme?: DiagramThemeSelection | null;
  /** Overrides the SVG canvas base with a solid CSS color or `"transparent"`. */
  background?: string;
  svg?: {
    diagram_id?: string;
    /** Defaults to parity. Auto supplies compatible defaults and falls back to parity. */
    profile?: MermanSvgProfile;
    /** Outline SVG text for font-independent display. Requires the native outlined-svg capability. */
    outlines?: boolean;
    pipeline?: "parity" | "static" | "readable" | "resvg-safe";
    root_background_color?: string;
    drop_native_duplicate_fallbacks?: boolean;
    /**
     * Policy for math expressions when native math rendering is unavailable:
     * `"strict"` rejects the render, `"source-text"` keeps raw math text, and
     * `"drop"` omits the unavailable math payload.
     */
    native_math_fallback?: "strict" | "source-text" | "drop";
    viewbox_padding?: number;
    viewBoxPadding?: number;
  };
}

// BEGIN Theme v2 declarations
// @generated from crates/xtask/src/cmd/theme_contract/types.ts by `cargo run --locked -p xtask -- gen-theme-contract`.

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
  readonly mermaid_themes: readonly string[];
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
export interface ThemeResolveOptions extends Pick<RenderSvgOptions, "signal" | "timeoutMs"> {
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
// END Theme v2 declarations

/** One host-loaded Iconify pack, admitted once into an immutable engine-local registry. */
export interface MermanIconPack {
  json: string;
  registrationName?: string;
}

export interface CreateNodeEngineOptions {
  bindingOptions?: MermanBindingOptions;
  /** Automatic SVG producer selection with a family-aware preference for Shoal. */
  preset?: "fast";
  iconPacks?: readonly MermanIconPack[];
  concurrency?: number;
  maxQueue?: number;
  /** Initialize the renderer and available layout defaults before the factory resolves. */
  eagerInit?: boolean;
}

export interface RenderSvgOptions {
  /**
   * Cancels queued work immediately and requests cooperative cancellation after Rust work starts.
   * A queued request rejects with AbortError. On N-API, admitted work rejects with a
   * MermanOperationError if a Rust checkpoint observes cancellation. Node-WASM runs on the
   * calling thread and cannot observe a JavaScript abort while executing.
   */
  signal?: AbortSignal | null;
  /**
   * Relative monotonic deadline in milliseconds, starting when the Rust transport admits the
   * operation. Values must be integers from 0 through 4,294,967,295.
   */
  timeoutMs?: number;
  /** Request-local SVG ID. When supplying request options, set `svg.diagram_id` there. */
  diagramId?: string;
  /** SVG producer override. Use `options.svg.profile` instead when passing v4 options. */
  svg?: { profile?: MermanSvgProfile };
  /** Site layout default override. Use `options.layout.backend` instead when passing v4 options. */
  layout?: { backend?: MermanLayoutBackend; prefer_shoal?: boolean };
  /** Per-request options merged over the engine baseline. Supply either `options` or `optionsJson`. */
  options?: MermanBindingOptions;
  /** Raw per-request Options JSON. Supply either `optionsJson` or `options`. */
  optionsJson?: string;
}

type DiagramOperationOptions = Omit<RenderSvgOptions, "diagramId" | "svg" | "layout"> & { diagramId?: never };

/** A Node Buffer. Uses a structural fallback when Node ambient types are not installed. */
export type MermanBuffer = typeof globalThis extends {
  Buffer: { from(value: string): infer NodeBuffer };
} ? NodeBuffer : Uint8Array & { toString(encoding?: string, start?: number, end?: number): string };

export type MermanSvgBuffer = MermanBuffer;

/** Layout settings that can change after parsing. */
export type PreparedLayoutOptions = Omit<NonNullable<MermanBindingOptions["layout"]>, "backend"> & { backend?: never };
export type PreparedOutputOptions = Pick<MermanBindingOptions,
  "version" | "theme" | "environment" | "resources" | "background" | "svg" | "draw_list"
> & { compatibility?: never; layout?: PreparedLayoutOptions };

type PreparedSvgRequest = Omit<RenderSvgOptions, "signal" | "options" | "layout"> & {
  options?: PreparedOutputOptions;
  layout?: Pick<PreparedLayoutOptions, "prefer_shoal">;
};

export type PreparedDrawListRequest = Omit<DiagramOperationOptions, "signal" | "options"> & {
  options?: PreparedOutputOptions;
};

/**
 * Retains a parsed diagram and its output defaults independently of its parent engine.
 * Source and parse-time settings, including `compatibility` and `layout.backend`, are fixed at preparation.
 */
export interface MermanPreparedSource {
  renderSvgSync(options?: PreparedSvgRequest): string;
  renderSvgBufferSync(options?: PreparedSvgRequest): MermanSvgBuffer;
  drawListJsonSync(options?: PreparedDrawListRequest): string;
  drawListBinarySync(options?: PreparedDrawListRequest): MermanBuffer;
  // Wide overloads retained for 0.13.x source compatibility; parse-time options are rejected at runtime.
  renderSvgSync(options?: Omit<RenderSvgOptions, "signal" | "layout">): string;
  renderSvgBufferSync(options?: Omit<RenderSvgOptions, "signal" | "layout">): MermanSvgBuffer;
  dispose(): void;
  [Symbol.dispose](): void;
}

export interface MermanSvgBatchRequest {
  source: string;
  options?: Omit<RenderSvgOptions, "signal">;
}

export type MermanSvgBatchResult =
  | { ok: true; svg: string }
  | { ok: false; error: Error };

export interface MermanOperationRequest {
  operationId: string;
  source: string;
  uri?: string | null;
  /** Per-request options merged over the engine baseline. Supply either `options` or `optionsJson`. */
  options?: MermanBindingOptions;
  /** Raw per-request Options JSON. Supply either `optionsJson` or `options`. */
  optionsJson?: string;
}

export interface MermanOperationResult {
  operation_id: string;
  media_type: string;
  data: string;
  /** Canonical JSON for `MermanOperationMetadata`. */
  metadata_json: string;
}

export interface NativeMathFallbackObservation {
  readonly policy: "source-text" | "drop";
  readonly fallback_count: number;
}

export interface MermanOperationMetadata {
  readonly version: 1;
  readonly operation_id: string;
  readonly media_type: string;
  readonly runtime_policy: "deterministic";
  readonly byte_length: number;
  /** Actual producer of a completed standalone SVG. */
  readonly svg_profile?: "parity" | "compact";
  readonly native_math_fallback?: NativeMathFallbackObservation;
  readonly theme_outcome?: ThemeOutcome;
  readonly [key: string]: unknown;
}

export interface MermanTextMeasurementCatalog {
  protocol_version: number;
  provider_ids: string[];
  [key: string]: unknown;
}

export interface MermanRuntimeResourceLimit {
  id: string;
  phase: string;
  description: string;
  overridable: boolean;
  hard_cap: boolean;
  minimum_value: number;
  operation_ids: string[];
  [key: string]: unknown;
}

export interface MermanRuntimeResourceProfile {
  id: string;
  purpose: string;
  trust_assumption: string;
  recommended_binding_default: boolean;
  limits: Record<string, number | null>;
  [key: string]: unknown;
}

export interface MermanRuntimeSystemFontContract {
  source_id: string;
  discovery: string;
  cache_scope: string;
  host_dependent: boolean;
  caller_configurable: boolean;
  resource_bounded: boolean;
  [key: string]: unknown;
}

export interface MermanRuntimeEmbeddedImageLimits {
  max_bytes_per_image: number | null;
  max_total_bytes: number | null;
  max_pixels_per_image: number | null;
  max_total_pixels: number | null;
  [key: string]: unknown;
}

export interface MermanRuntimeEmbeddedImageContract {
  source_ids: string[];
  filesystem_access: boolean;
  network_access: boolean;
  caller_configurable: boolean;
  limits: MermanRuntimeEmbeddedImageLimits;
  [key: string]: unknown;
}

export interface MermanRuntimeOutputContract {
  id: string;
  media_type: string;
  system_fonts: MermanRuntimeSystemFontContract | null;
  embedded_images: MermanRuntimeEmbeddedImageContract | null;
  [key: string]: unknown;
}

export interface MermanRuntimePayloadSchema {
  id: string;
  version: number;
  [key: string]: unknown;
}

export interface MermanRuntimeConstructorResourceLimit {
  id: string;
  phase: string;
  unit: string;
  description: string;
  value: number;
  [key: string]: unknown;
}

export interface MermanRuntimeConstructorServiceContract {
  id: string;
  provided_text_measurement_provider_ids: string[];
  resource_limits: MermanRuntimeConstructorResourceLimit[];
  [key: string]: unknown;
}

export interface MermanRuntimeCatalog {
  schema_version: 1;
  transport_api_version: 3;
  package_version: string;
  options_schema_versions: number[];
  payload_schemas: MermanRuntimePayloadSchema[];
  metadata_ids: string[];
  option_group_ids: string[];
  constructor_service_ids: string[];
  constructor_service_contracts: MermanRuntimeConstructorServiceContract[];
  capabilities: {
    capability_ids: string[];
    output_ids: string[];
    operation_ids: string[];
    system_adapter_ids: string[];
    text_measurement: MermanTextMeasurementCatalog | null;
    [key: string]: unknown;
  };
  output_contracts: MermanRuntimeOutputContract[];
  registry: {
    diagram_family_count: number;
    diagram_families: string[];
    [key: string]: unknown;
  };
  resources: {
    general_binding_default_profile: string;
    cli_default_profile: string;
    limits: MermanRuntimeResourceLimit[];
    profiles: MermanRuntimeResourceProfile[];
    [key: string]: unknown;
  };
  [key: string]: unknown;
}

export interface MermanQueueState {
  readonly active: number;
  readonly pending: number;
  readonly concurrency: number;
  readonly maxQueue: number;
  readonly state: "open" | "disposing" | "disposed";
}

/** Managed Node.js rendering engine with a bounded queue. */
export declare class MermanEngine {
  private constructor();
  /** Snapshot of active, queued, and lifecycle state for this engine's worker queue. */
  readonly queueState: MermanQueueState;
  /** Immutable capability, output, registry, and resource catalog exposed by the loaded native addon. */
  readonly runtimeCatalog: MermanRuntimeCatalog;
  /** Renders Mermaid source to SVG through the engine queue. N-API uses a native worker. */
  renderSvg(source: string, options?: RenderSvgOptions): Promise<string>;
  /** Synchronous rendering is intended only for explicit SSG build paths. */
  renderSvgSync(source: string, options?: Omit<RenderSvgOptions, "signal">): string;
  /** Returns UTF-8 bytes as a Node Buffer without decoding the result to a JS string on N-API. */
  renderSvgBufferSync(source: string, options?: Omit<RenderSvgOptions, "signal">): MermanSvgBuffer;
  /** Parses once for repeated synchronous output. Dispose the returned handle when finished. */
  prepare(source: string): MermanPreparedSource;
  /** Initializes cached SVG rendering and layout. Like other synchronous methods, requires an idle engine. */
  warmup(): void;
  /** Renders up to 64 requests in input order, with a 10 MiB aggregate wire input and 16 MiB SVG output budget. */
  renderBatchSync(requests: readonly MermanSvgBatchRequest[]): MermanSvgBatchResult[];
  /**
   * Queues one batch. An abort before execution rejects with AbortError. On N-API, after
   * admission, completed items remain available and interrupted items report MERMAN_CANCELLED.
   * Node-WASM cannot observe cancellation while a synchronous WASM call is running.
   */
  renderBatch(
    requests: readonly MermanSvgBatchRequest[],
    options?: Pick<RenderSvgOptions, "signal">,
  ): Promise<MermanSvgBatchResult[]>;
  /** Computes the SVG capability plan JSON asynchronously without rendering. */
  svgPlanJson(source: string, options?: DiagramOperationOptions): Promise<string>;
  /** Computes the SVG capability plan JSON synchronously. */
  svgPlanJsonSync(
    source: string,
    options?: Omit<DiagramOperationOptions, "signal">,
  ): string;
  /** Emits DrawList v1 JSON asynchronously for admitted compact diagrams. */
  drawListJson(source: string, options?: DiagramOperationOptions): Promise<string>;
  /** Emits DrawList v1 JSON synchronously for admitted compact diagrams. */
  drawListJsonSync(source: string, options?: Omit<DiagramOperationOptions, "signal">): string;
  /** Returns DrawListBin v1 in a Node Buffer for openDrawList(). */
  drawListBinary(source: string, options?: DiagramOperationOptions): Promise<MermanBuffer>;
  drawListBinarySync(source: string, options?: Omit<DiagramOperationOptions, "signal">): MermanBuffer;
  /** Returns the compiled Theme v2 built-in preset and family capability catalog. */
  themeCatalog(): ThemeCatalog;
  /** Exports the editable v2 document, including every declared appearance. */
  exportThemePreset(
    presetId: string,
    options?: Pick<RenderSvgOptions, "signal" | "timeoutMs">,
  ): Promise<ThemeDocument>;
  /** Pass raw JSON text to preserve document-relative syntax and duplicate-key diagnostics. */
  resolveTheme(
    document: ThemeDocument | string,
    options?: ThemeResolveOptions,
  ): Promise<ThemeResolution>;
  /** Returns static JSON metadata for the requested contract metadata identifier. */
  metadataJson(id: string): string;
  /** Executes a generic binding operation asynchronously (for example `svg`, `png`, `pdf`, `ascii`, `draw-list`). */
  executeOperation(
    request: MermanOperationRequest,
    options?: Pick<RenderSvgOptions, "signal" | "timeoutMs">,
  ): Promise<MermanOperationResult>;
  /** Executes a generic binding operation synchronously. */
  executeOperationSync(
    request: MermanOperationRequest,
    options?: Pick<RenderSvgOptions, "timeoutMs">,
  ): MermanOperationResult;
  /** Drains in-flight operations and releases native resources. Idempotent. */
  dispose(): Promise<void>;
  /** Starts disposal immediately. Use async disposal to await in-flight operations and cleanup. */
  [Symbol.dispose](): void;
  /** Awaits in-flight operations and releases native resources (`await using engine = ...`). */
  [Symbol.asyncDispose](): Promise<void>;
}

/** Creates and initializes a managed native {@link MermanEngine} for Node.js. */
export declare function createNodeEngine(
  options?: CreateNodeEngineOptions,
): Promise<MermanEngine>;

export declare class MermanError extends Error {
  readonly code: string;
}

/**
 * A lossless unsigned resource count. Safe integers use `number`; wider `u64` values use a
 * canonical decimal `string`.
 */
export type MermanResourceCount = number | string;

export interface MermanResourceErrorDetails {
  readonly cause: string;
  readonly limit_id: string;
  readonly phase: string;
  readonly actual: MermanResourceCount;
  readonly max: MermanResourceCount;
  readonly profile: string;
}

export interface MermanDiagnosticSpan {
  /** Inclusive start, in UTF-8 bytes from the start of the diagnosed input. */
  readonly start: number;
  /** Exclusive end, in UTF-8 bytes from the start of the diagnosed input. */
  readonly end: number;
  readonly kind: "exact" | "insertion-point" | "fallback" | string;
}

export interface MermanDiagnosticErrorDetails {
  readonly code: string;
  readonly span: MermanDiagnosticSpan | null;
  readonly field: string | null;
  readonly diagram_type: string | null;
  readonly requested_max_width?: number | null;
  readonly actual_width?: number | null;
  readonly width_profile?: string | null;
  readonly fallback_reason?: string | null;
}

export interface MermanCancellationErrorDetails {
  readonly reason: "requested" | "deadline_exceeded";
  /** Renderer phase identifier; new Merman versions may add phases. */
  readonly phase: string;
  readonly [key: string]: unknown;
}

export interface MermanIconRegistryErrorDetails {
  readonly kind_id: string;
  readonly pack_index: number | null;
  readonly registration_name: string | null;
}

export declare class MermanOperationError extends MermanError {
  readonly status: number | null;
  readonly codeName: string | null;
  readonly kind: "generic" | "unknown-operation" | "missing-capability" | string;
  readonly capabilityId: string | null;
  /** Complete core-owned details. */
  readonly details: Readonly<Record<string, unknown>> | null;
  readonly resourceDetails: MermanResourceErrorDetails | null;
  readonly iconRegistryDetails: MermanIconRegistryErrorDetails | null;
  readonly diagnosticDetails: MermanDiagnosticErrorDetails | null;
  readonly cancellationDetails: MermanCancellationErrorDetails | null;
}

export declare class MermanQueueSaturatedError extends MermanError {
  readonly maxQueue: number;
}

export declare class MermanDisposedError extends MermanError {}
export declare class MermanInvalidTransportError extends MermanError {}
export declare class MermanLifecycleError extends MermanError {}
export declare class MermanMissingPlatformPackageError extends MermanError {
  readonly packageName: string;
  readonly target: string;
}
export declare class MermanNativeLoadError extends MermanError {
  readonly packageName: string;
  readonly target: string;
}
export declare class MermanUnsupportedTargetError extends MermanError {
  readonly platform: string;
  readonly arch: string;
  readonly libc: string | null;
}
