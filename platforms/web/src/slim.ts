/// <reference lib="esnext.disposable" preserve="true" />

import type {
  DrawListBindingOptions,
  HostTextMeasurer,
  LayoutOptions,
  LoadedIconPack,
  SvgBindingOptions,
  SvgOptions,
} from "./public-types.js";

export type SlimTier = "slim-flowchart" | "slim-sequence" | "full";
export type SlimFamilyTier = Exclude<SlimTier, "full">;
export type SlimLayoutBackend = NonNullable<LayoutOptions["backend"]>;
export type SlimSvgProfile = NonNullable<SvgOptions["profile"]>;

export type SlimRenderOptions = SvgBindingOptions & {
  profile?: SlimSvgProfile;
  fitWidth?: boolean;
  themeCSS?: string;
  themeVariables?: Readonly<Record<string, unknown>>;
  iconPacks?: readonly LoadedIconPack[];
  hostTextMeasurer?: HostTextMeasurer;
};

export type SlimDrawListOptions = DrawListBindingOptions & {
  fitWidth?: boolean;
  themeCSS?: string;
  themeVariables?: Readonly<Record<string, unknown>>;
  iconPacks?: readonly LoadedIconPack[];
  hostTextMeasurer?: HostTextMeasurer;
};

export interface SlimClassification {
  tier: SlimTier;
  reason: string;
}

export interface SlimRenderResult extends SlimClassification {
  svg: string;
  upgraded: boolean;
}

export interface SlimDrawListJsonResult extends SlimClassification {
  json: string;
  upgraded: boolean;
}

export interface SlimDrawListBinaryResult extends SlimClassification {
  bytes: Uint8Array;
  upgraded: boolean;
}

export interface SlimUpgradeEvent {
  from: SlimFamilyTier | null;
  to: "full";
  reason: string;
  error?: unknown;
}

/** The SVG and DrawList subset of the raw WASM RenderSession binding. Adapters can implement the same shape. */
export interface SlimRenderSession {
  renderSvg(source: string, optionsJson?: string): string;
  renderSvgCompact?(source: string, diagramId?: string, layout?: string): string;
  renderSvgWithTextMeasurer?(source: string, optionsJson: string, measurer: HostTextMeasurer): string;
  drawListJson?(source: string, optionsJson?: string): string;
  drawListJsonWithTextMeasurer?(source: string, optionsJson: string, measurer: HostTextMeasurer): string;
  drawListBinary?(source: string, optionsJson?: string): Uint8Array;
  drawListBinaryWithTextMeasurer?(source: string, optionsJson: string, measurer: HostTextMeasurer): Uint8Array;
  warmup?(): void;
  free?(): void;
  dispose?(): void;
  [Symbol.dispose]?(): void;
}

/** An initialized WASM module with a scoped RenderSession constructor. */
export interface SlimWasmModule {
  RenderSession: new (iconPacksJson?: string) => SlimRenderSession;
}

export type SlimTierLoader = () => SlimRenderSession | SlimWasmModule | Promise<SlimRenderSession | SlimWasmModule>;

export interface SlimEngineConfig {
  loadFlowchartSlim?: SlimTierLoader;
  loadSequenceSlim?: SlimTierLoader;
  loadFull: SlimTierLoader;
  onUpgrade?(event: SlimUpgradeEvent): void;
}

export interface SlimEngine extends Disposable {
  renderSvg(source: string, options?: SlimRenderOptions): Promise<SlimRenderResult>;
  drawListJson(source: string, options?: SlimDrawListOptions): Promise<SlimDrawListJsonResult>;
  drawListBinary(source: string, options?: SlimDrawListOptions): Promise<SlimDrawListBinaryResult>;
  /** Warm one tier, or all configured slim tiers (full if neither is configured). */
  warmup(tier?: SlimTier): Promise<void>;
  dispose(): void;
}

const statement = "(?:^|;)[^\\S\\r\\n]*";
const flowchartTitle = new RegExp(`${statement}title(?=\\s|[:{]|$)`, "im");
const compound = new RegExp(`${statement}(?:subgraph[ \\t]+|end(?=\\s*(?:;|$)))`, "im");
const click = new RegExp(`${statement}click(?=\\s)`, "im");
const sequenceCommands = new RegExp(`${statement}(?:actor|box|link|links|properties|create|destroy|details)(?=\\s|:|$)`, "im");

function header(source: string): string {
  const leading = /^[\s;]*(?:%%(?!\{)[^\r\n]*\s*)*/.exec(source)![0];
  return /^[\w-]+/.exec(source.slice(leading.length))?.[0].toLowerCase() ?? "";
}

function familyTier(family: string): SlimFamilyTier | null {
  if (family === "flowchart" || family === "graph") return "slim-flowchart";
  if (family === "sequencediagram") return "slim-sequence";
  return null;
}

export function classifyDiagramForSlim(
  source: string,
  options?: SlimRenderOptions | SlimDrawListOptions,
): SlimClassification {
  const full = (reason: string): SlimClassification => ({ tier: "full", reason });
  if ((options as SlimRenderOptions | undefined)?.profile === "parity" || options?.svg?.profile === "parity" || options?.svg?.pipeline === "parity") {
    return full("parity-requested");
  }
  if (options?.compatibility != null && /^(?:mermaid-?12|v?12)$/i.test(String(options.compatibility).trim())) return full("compatibility");
  if (options?.fitWidth || options?.layout?.adaptation !== undefined) return full("layout-adaptation");
  if (options?.layout?.backend && options.layout.backend !== "shoal") return full("layout-backend");
  if (options?.theme != null || options?.themeCSS != null || options?.themeVariables != null) return full("custom-theme");
  if (options?.iconPacks != null) return full("icon-packs");
  if (options?.hostTextMeasurer) return full("host-text-measurer");
  if (options?.site_config || options?.analysis?.site_config || options?.merman?.site_config) return full("site-config");
  if (options?.svg?.outlines) return full("svg-outlines");
  if (/^[^\S\r\n]*---[^\S\r\n]*$/m.test(source)) return full("yaml-frontmatter");
  if (source.includes("%%{")) return full("config-directive");

  const family = header(source);
  const tier = familyTier(family);
  if (tier === "slim-sequence" && options?.layout?.backend === "shoal") return full("layout-backend");
  if (!tier) return full(family ? `family:${family}` : "unknown-family");
  const body = source.replace(/^[^\S\r\n]*%%[^\r\n]*/gm, "");
  if (/<\/?[a-z][\w:-]*(?:\s[^<>]*|\s*\/?)>|<!--[\s\S]*?-->/i.test(body.replace(/<\/?br\s*\/?>/gi, ""))) {
    return full("rich-html-label");
  }
  if (/&(?:#\d+|#x[\da-f]+|[a-z][\da-z]*);/i.test(body)) return full("html-entity");
  if (body.includes("`")) return full("markdown-label");
  if (body.includes("$$")) return full("math-label");
  if (body.includes("@{")) return full("shape-syntax");
  if (tier === "slim-flowchart") {
    if (options?.layout?.prefer_shoal === false && !options.layout.backend) return full("layout-preference");
    if (flowchartTitle.test(body)) return full("diagram-metadata");
    if (compound.test(body)) return full("compound-subgraph");
    if (click.test(body)) return full("flowchart-styling-or-interaction");
    if (/\bicon\s*:/i.test(body)) return full("icon-label");
    return { tier, reason: "flat-flowchart" };
  }
  return sequenceCommands.test(body) ? full("sequence-extension") : { tier, reason: "basic-sequence" };
}

const unsupported = /^(?:MERMAN_UNSUPPORTED_[A-Z0-9_]+|MERMAN_MISSING_CAPABILITY|UnsupportedSvgOutputProfile|MissingCapability|UnsupportedConfiguration|unsupported-svg-output-profile|missing-capability|unsupported-configuration|unsupported-operation)(?=$|:| \{)/;

function isUnsupported(error: unknown): boolean {
  if (typeof error === "string") return unsupported.test(error);
  if (!error || typeof error !== "object" || error instanceof SyntaxError || error instanceof RangeError) return false;
  const { code_name, kind, name, code, message } = error as Record<string, unknown>;
  const status = typeof code_name === "string" ? code_name : typeof code === "string" ? code : undefined;
  if (status?.startsWith("MERMAN_")) return unsupported.test(status);
  return [status, kind, name, typeof kind === "string" ? undefined : message]
    .some(value => typeof value === "string" && unsupported.test(value));
}

function free(session: SlimRenderSession): void {
  const release = session.dispose ?? session.free ?? session[Symbol.dispose];
  release?.call(session);
}

type AnySlimOptions = SlimRenderOptions & {
  drawList?: { expandMarkers?: boolean };
  draw_list?: { expand_markers?: boolean };
};

function encodeSlimOptions(tier: SlimTier, options: AnySlimOptions, forDrawList: boolean): string {
  const { profile, fitWidth, themeCSS, themeVariables, iconPacks, hostTextMeasurer, svg, layout, drawList, draw_list, ...wire } = options;
  let drawListWire = draw_list;
  if (drawList !== undefined) {
    if (draw_list !== undefined) throw new TypeError("drawList and draw_list cannot be used together.");
    if (drawList === null || typeof drawList !== "object" || Array.isArray(drawList)) throw new TypeError("drawList must be an object.");
    const { expandMarkers, ...rest } = drawList;
    drawListWire = expandMarkers === undefined ? rest : { ...rest, expand_markers: expandMarkers };
  }
  const backend = layout?.backend === "cytoscape" ? "cose-bilkent" : layout?.backend;
  const scope = wire.analysis ? "analysis" : wire.merman ? "merman" : undefined;
  const site = (scope && wire[scope]) || wire;
  const siteConfig = themeCSS === undefined && themeVariables === undefined ? undefined : {
    site_config: {
      ...site.site_config,
      ...(themeCSS === undefined ? {} : { themeCSS }),
      ...(themeVariables === undefined ? {} : { themeVariables }),
    },
  };
  const fullProfile =
    profile === "parity" || svg?.profile === "parity"
      ? "parity"
      : profile === "auto" || svg?.profile === "auto"
        ? "auto"
        : undefined;
  return JSON.stringify({
    ...wire,
    ...(drawListWire === undefined ? {} : { draw_list: drawListWire }),
    ...(siteConfig && (scope ? { [scope]: { ...site, ...siteConfig } } : siteConfig)),
    svg: forDrawList ? svg : { ...svg, profile: tier !== "full" ? "compact" : fullProfile },
    layout: (layout || fitWidth) ? {
      ...layout,
      backend,
      adaptation: fitWidth ? "fit-width" : layout?.adaptation,
    } : undefined,
  });
}

function render(
  session: SlimRenderSession,
  tier: SlimTier,
  source: string,
  options: SlimRenderOptions = {},
): string {
  const { profile, fitWidth, themeCSS, themeVariables, iconPacks, hostTextMeasurer, svg, layout, ...wire } = options;
  const backend = layout?.backend === "cytoscape" ? "cose-bilkent" : layout?.backend;
  if (
    tier !== "full" && session.renderSvgCompact && Object.keys(wire).length === 0 &&
    Object.keys(svg ?? {}).every(key => key === "profile" || key === "diagram_id") &&
    Object.keys(layout ?? {}).every(key => key === "backend")
  ) {
    return session.renderSvgCompact(source, svg?.diagram_id, backend);
  }
  const optionsJson = encodeSlimOptions(tier, options, false);
  if (hostTextMeasurer) {
    if (!session.renderSvgWithTextMeasurer) throw new Error("Full RenderSession must support host text measurement.");
    return session.renderSvgWithTextMeasurer(source, optionsJson, hostTextMeasurer);
  }
  return session.renderSvg(source, optionsJson);
}

function missingDrawListError(name: string): Error {
  return Object.assign(new Error(`Full RenderSession lacks ${name}().`), {
    code: 7, code_name: "MERMAN_UNSUPPORTED_OPERATION", kind: "missing-capability", capability_id: "draw-list",
  });
}

function renderDrawListJson(
  session: SlimRenderSession,
  tier: SlimTier,
  source: string,
  options: SlimDrawListOptions = {},
): string {
  const optionsJson = encodeSlimOptions(tier, options as AnySlimOptions, true);
  if (options.hostTextMeasurer) {
    if (!session.drawListJsonWithTextMeasurer) throw new Error("Full RenderSession must support host text measurement.");
    return session.drawListJsonWithTextMeasurer(source, optionsJson, options.hostTextMeasurer);
  }
  if (!session.drawListJson) throw missingDrawListError("drawListJson");
  return session.drawListJson(source, optionsJson);
}

function renderDrawListBinary(
  session: SlimRenderSession,
  tier: SlimTier,
  source: string,
  options: SlimDrawListOptions = {},
): Uint8Array {
  const optionsJson = encodeSlimOptions(tier, options as AnySlimOptions, true);
  if (options.hostTextMeasurer) {
    if (!session.drawListBinaryWithTextMeasurer) throw new Error("Full RenderSession must support host text measurement.");
    return session.drawListBinaryWithTextMeasurer(source, optionsJson, options.hostTextMeasurer);
  }
  if (!session.drawListBinary) throw missingDrawListError("drawListBinary");
  return session.drawListBinary(source, optionsJson);
}

export function createSlimEngine(config: SlimEngineConfig): SlimEngine {
  const loaders = { "slim-flowchart": config.loadFlowchartSlim, "slim-sequence": config.loadSequenceSlim, full: config.loadFull };
  const pending = new Map<SlimTier, Promise<{ session: SlimRenderSession; module?: SlimWasmModule }>>();
  const sessions = new Set<SlimRenderSession>();
  let disposed = false;
  let activeCalls = 0;

  function assertOpen() {
    if (disposed) throw new Error("Merman slim engine is disposed.");
  }

  function load(tier: SlimTier) {
    assertOpen();
    const cached = pending.get(tier);
    if (cached) return cached;
    const loader = loaders[tier];
    if (!loader) throw new Error(`No loader configured for ${tier}.`);
    const promise = Promise.resolve().then(loader).then(binding => {
      const module = "RenderSession" in binding ? binding : undefined;
      const session = "RenderSession" in binding ? new binding.RenderSession() : binding;
      if (disposed) {
        free(session);
        assertOpen();
      }
      sessions.add(session);
      return { session, module };
    }).catch(error => {
      pending.delete(tier);
      throw error;
    });
    pending.set(tier, promise);
    return promise;
  }

  function releaseSessions() {
    const failures: unknown[] = [];
    for (const session of sessions) {
      try { free(session); } catch (error) { failures.push(error); }
    }
    sessions.clear();
    if (failures.length) throw failures[0];
  }

  function withSession<T>(run: () => T): T {
    assertOpen();
    activeCalls++;
    try {
      return run();
    } finally {
      activeCalls--;
      if (disposed && activeCalls === 0) releaseSessions();
    }
  }

  function dispose() {
    if (disposed) return;
    disposed = true;
    pending.clear();
    if (activeCalls === 0) releaseSessions();
  }

  async function dispatch<T>(
    source: string,
    options: SlimRenderOptions | SlimDrawListOptions | undefined,
    run: (session: SlimRenderSession, tier: SlimTier) => T,
    canRunSlim?: (session: SlimRenderSession) => boolean,
  ): Promise<{ value: T; tier: SlimTier; upgraded: boolean; reason: string }> {
    assertOpen();
    const { tier, reason } = classifyDiagramForSlim(source, options);
    const runFull = async (event: SlimUpgradeEvent) => {
      config.onUpgrade?.(event);
      const { session, module } = await load("full");
      const value = withSession(() => {
        const packs = options?.iconPacks;
        if (!packs?.length) return run(session, "full");
        if (!module) throw new Error("Per-render icon packs require a full RenderSession constructor.");
        const scoped = new module.RenderSession(JSON.stringify(packs));
        try {
          return run(scoped, "full");
        } finally {
          free(scoped);
        }
      });
      return { value, tier: "full" as const, upgraded: true, reason: event.reason };
    };
    if (tier === "full") return runFull({ from: familyTier(header(source)), to: "full", reason });
    if (!loaders[tier]) return runFull({ from: tier, to: "full", reason: "slim-loader-unavailable" });
    const { session } = await load(tier);
    if (canRunSlim && !canRunSlim(session)) {
      return runFull({ from: tier, to: "full", reason: "draw-list-unsupported" });
    }
    try {
      const value = withSession(() => run(session, tier));
      return { value, tier, upgraded: false, reason };
    } catch (error) {
      if (!isUnsupported(error)) throw error;
      return runFull({ from: tier, to: "full", reason: "runtime-fallback", error });
    }
  }

  return {
    async renderSvg(source, options) {
      const { value: svg, ...meta } = await dispatch(source, options, (session, tier) => render(session, tier, source, options));
      return { svg, ...meta };
    },
    async drawListJson(source, options) {
      const { value: json, ...meta } = await dispatch(
        source,
        options,
        (session, tier) => renderDrawListJson(session, tier, source, options),
        session => typeof session.drawListJson === "function",
      );
      return { json, ...meta };
    },
    async drawListBinary(source, options) {
      const { value: bytes, ...meta } = await dispatch(
        source,
        options,
        (session, tier) => renderDrawListBinary(session, tier, source, options),
        session => typeof session.drawListBinary === "function",
      );
      return { bytes, ...meta };
    },
    async warmup(tier) {
      const slimTiers = (["slim-flowchart", "slim-sequence"] as const).filter(candidate => loaders[candidate]);
      await Promise.all((tier ? [tier] : slimTiers.length ? slimTiers : ["full"] as const).map(async target => {
        const { session } = await load(target);
        withSession(() => session.warmup?.());
      }));
    },
    dispose,
    ...(typeof Symbol.dispose === "symbol" ? { [Symbol.dispose]: dispose } : {} as Disposable),
  };
}
