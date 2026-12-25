import { withResourceOptions } from "../src/runtime-core.js";
import {
  analyze, analyzeJson, analysisFacts, detectDiagramFacts,
  analyzeDocument, analyzeDocumentFacts, validate,
} from "../src/runtime-analysis.js";
import { renderAscii, renderAsciiResult } from "../src/runtime-ascii.js";
import { createEditorSession, editorDiagnostics } from "../src/runtime-editor.js";
import { createRenderSession } from "../src/runtime-render-session.js";
import { classifyDiagramForSlim, createSlimEngine } from "../src/slim.js";
import {
  drawListBinary,
  drawListBinaryWithTextMeasurer,
  openDrawList,
  type DrawListView,
  type DrawListMaterializationOptions,
} from "../src/package-entries/render.js";
import {
  createBrowserTextMeasurementSession,
  drawListJson,
  drawListJsonWithTextMeasurer,
  exportThemePreset,
  layoutJsonWithTextMeasurer,
  parseJson,
  parseObject,
  prepareSource,
  resolveTheme,
  renderSvgWithTextMeasurer,
  renderSvgResult,
  svgPlanJson,
} from "../src/runtime-render.js";
import type { AsciiCapability, AsciiGraphPresentation, BindingDiagnosticErrorDetails } from "../src/public-catalog.js";
import type {
  AsciiBindingOptions,
  AsciiOutputPlan,
  AsciiRenderResult,
  BindingOperationMetadata,
  CommonBindingOptions,
  EditorBindingOptions,
  EditorResourceOptions,
  HostTextMeasurerSvgBindingOptions,
  ResourceOptions,
  SvgBindingOptions,
  ThemeAppearance,
  ThemeCatalog,
  ThemeDocument,
  ThemeOutcome,
  ThemePaint,
} from "../src/public-types.js";

const asciiDiagnostic: BindingDiagnosticErrorDetails = {
  code: "merman.ascii.width_overflow",
  span: null,
  field: null,
  diagram_type: "flowchart-v2",
  requested_max_width: 10,
  actual_width: 42,
  width_profile: "unicode",
  fallback_reason: null,
};
asciiDiagnostic.actual_width;

const resources: ResourceOptions = { profile: "interactive" };

const hostClock: SvgBindingOptions = {
  version: 4,
  fixed_unix_millis: 1_794_657_600_375,
  fixed_local_offset_minutes: 480,
};
renderSvgResult("gantt\ndateFormat x\nTask: task,0,1000ms", hostClock);
renderSvgResult("gantt\ndateFormat x\nTask: task,0,1000ms", {
  analysis: { fixed_today: null, fixed_unix_millis: 375 },
});

declare const catalog: ThemeCatalog;
const preset = catalog.presets[0];
const schema: 2 = catalog.schema_version;
const appearance: ThemeAppearance = preset.default_appearance;
const swatch: string = preset.swatches[5];
const familyFlags: number = catalog.families[0].capabilities;
const gradient: ThemePaint = {
  kind: "linear_gradient",
  angle_deg: 135,
  stops: [{ offset: 0, color: "#0F172A" }, { offset: 1, color: "#F8FAFC" }],
};
const themeDocument: ThemeDocument = {
  schema_version: 2,
  extends: preset.id,
  seed: { accent: "#0052CC" },
  roles: { canvas: gradient },
  typography: { body_family: "serif", code_family: "mono", base_size_px: 16 },
  form: { marker_style: "open", elevation: "soft" },
  appearances: { dark: { canvas: { textures: [{ kind: "grid", step_px: 16 }] } } },
  overrides: [{ families: ["flowchart"], roles: { "text.primary": "#171717" } }],
};
const exportedPreset: ThemeDocument = exportThemePreset(preset.id);
const source = "flowchart LR\nA --> B";
renderSvgResult(source, { version: 4, svg: { profile: "auto" }, layout: { backend: "shoal" } });
renderSvgResult(source, { svg: { profile: "parity" }, layout: { backend: "dagre" } });
classifyDiagramForSlim(source, { svg: { profile: "compact" }, layout: { backend: "shoal" } });
classifyDiagramForSlim(source, { profile: "auto" });
classifyDiagramForSlim(source, { drawList: { expandMarkers: true } });
{
  const slim = createSlimEngine({
    loadFull: () => ({
      renderSvg: () => "",
      drawListJson: () => "{}",
      drawListBinary: () => new Uint8Array(),
    }),
  });
  const slimJson: Promise<{ json: string; upgraded: boolean }> = slim.drawListJson(source, {
    drawList: { expandMarkers: true },
  });
  const slimBin: Promise<{ bytes: Uint8Array; upgraded: boolean }> = slim.drawListBinary(source, {
    draw_list: { expand_markers: false },
  });
  void [slimJson, slimBin];
  // @ts-expect-error Slim DrawList options share the exclusive spelling rule.
  slim.drawListBinary(source, { drawList: {}, draw_list: {} });
  slim.dispose();
}
// @ts-expect-error SVG producer IDs match Options JSON v4.
renderSvgResult(source, { svg: { profile: "native-compact" } });
// @ts-expect-error Layout backend IDs match Options JSON v4.
renderSvgResult(source, { layout: { backend: "unknown" } });
const documentUri = "file:///diagram.mmd";
for (const analyzeSource of [analyze, analyzeJson, analysisFacts, detectDiagramFacts, validate]) {
  analyzeSource(source, { site_config: { layout: "dagre" } });
  analyzeSource(source, "{}");
  // @ts-expect-error Analysis does not change visual appearance.
  analyzeSource(source, { theme: "studio" });
  // @ts-expect-error Analysis reports parsing failures.
  analyzeSource(source, { parse: { suppress_errors: true } });
}
for (const analyzeSource of [analyzeDocument, analyzeDocumentFacts]) {
  analyzeSource(source, documentUri, { fixed_today: "2026-08-12" });
  // @ts-expect-error Analysis does not accept renderer layout options.
  analyzeSource(source, documentUri, { layout: { container_width: 640 } });
}
createEditorSession(source, 1, documentUri, { site_config: { layout: "dagre" } });
editorDiagnostics(source, documentUri, "{}");
// @ts-expect-error Editor sessions do not accept renderer environment options.
createEditorSession(source, 1, documentUri, { environment: { math_renderer: "none" } });
// @ts-expect-error Editor diagnostics do not accept SVG output options.
editorDiagnostics(source, documentUri, { svg: { diagram_id: "preview" } });
parseJson(source, { parse: { suppress_errors: true } });
parseObject(source, "{}");
// @ts-expect-error Semantic parsing does not accept a canvas background.
parseObject(source, { background: "transparent" });
for (const default_direction of ["LR", "lr", "TD", "td", "TB", "tb", "TOP-DOWN", "left_right", "leftRight"] as const) {
  renderAscii(source, { ascii: { default_direction } });
}
const asciiTheme: ThemeOutcome | undefined = renderAsciiResult(source).metadata.theme_outcome;
void asciiTheme;
{
  using measurement = createBrowserTextMeasurementSession();
  using prepared = prepareSource(source);
  using session = createRenderSession();
  prepared.renderSvgWithTextMeasurer(measurement.measure);
  session.renderSvgWithTextMeasurer(source, measurement.measure);
}
renderSvgResult(source, { theme: preset.id });
renderSvgResult(source, { theme: "none", background: "transparent" });
renderSvgResult(source, { theme: exportedPreset });
renderSvgResult(source, { theme: { document: themeDocument, appearance, precedence: "host" } });
renderAsciiResult(source, { theme: { preset: preset.id, appearance }, ascii: { color_mode: "truecolor" } });
const themeOutcome: ThemeOutcome = renderSvgResult(source, { theme: themeDocument }).metadata.theme_outcome;
for (const notice of themeOutcome.notices) {
  if (typeof notice !== "string" && notice.kind === "low_contrast") {
    const ratio: number = notice.ratio;
    void ratio;
  }
}
const resolution = resolveTheme(themeDocument, { appearance, auto_fix_contrast: true });
resolveTheme(JSON.stringify(themeDocument));
if (resolution.ok) {
  const appearance: ThemeAppearance = resolution.resolved.appearance;
  const ink: string = resolution.resolved.roles["text.primary"];
  const color: string = resolution.resolved.data.fill[0];
  void [appearance, ink, color];
} else {
  const line: number | null = resolution.line;
  const path: string | null = resolution.path;
  void [line, path];
}
// @ts-expect-error The preset export takes one ID.
exportThemePreset(preset.id, {});
// @ts-expect-error A selector accepts exactly one of preset and document.
renderSvgResult(source, { theme: { preset: preset.id, document: themeDocument } });
// @ts-expect-error Host preferences must resolve to a concrete appearance.
renderSvgResult(source, { theme: { preset: preset.id, appearance: "auto" } });
// @ts-expect-error Appearance belongs in the selector around the document.
renderSvgResult(source, { theme: { ...themeDocument, appearance } });
// @ts-expect-error Theme documents use schema version 2.
resolveTheme({ schema_version: 1 });
// @ts-expect-error Text roles use solid colors.
resolveTheme({ schema_version: 2, roles: { "text.primary": gradient } });
resolveTheme({ schema_version: 2, typography: { code_family: "sans" } });
// @ts-expect-error Code typography accepts only mono or sans.
resolveTheme({ schema_version: 2, typography: { code_family: "serif" } });
// @ts-expect-error SVG output has no theme portability option.
renderSvgResult(source, { environment: { theme_portability: "require-portable" } });
// @ts-expect-error Browser SVG output does not accept raster/PDF export_matte.
renderSvgResult(source, { export_matte: "#FFFFFF" });
void [schema, swatch, familyFlags];

const editorResources: EditorResourceOptions = {
  profile: "constrained",
  limits: { max_source_bytes: 1024, max_document_diagrams: 8 },
};

const directEditorOptions: EditorBindingOptions = {
  fixed_today: "2026-08-12",
  resources: editorResources,
};
const analysisWrappedEditorOptions: EditorBindingOptions = {
  analysis: { fixed_today: "2026-08-12" },
};
const mermanWrappedEditorOptions: EditorBindingOptions = {
  merman: { fixed_local_offset_minutes: 480 },
};

const commonOptions: CommonBindingOptions = {
  analysis: { resources },
  parse: { suppress_errors: true },
};
const asciiOptions: AsciiBindingOptions = {
  ascii: {
    charset: "unicode",
    maxWidth: 80,
    overflow: "fallback",
    graph_presentation: "adaptive",
    trim_trailing_spaces: true,
  },
  merman: { resources },
  parse: { suppress_errors: true },
  timeout_ms: 250,
};
const asciiResult: AsciiRenderResult = renderAsciiResult("flowchart LR\nA --> B", asciiOptions);
const asciiMetadata: BindingOperationMetadata = asciiResult.metadata;
const asciiPlan: AsciiOutputPlan = asciiResult.metadata.output_plan;
const asciiReportVersion: 4 = asciiPlan.schema_version;
const primaryWidth: number | null = asciiPlan.primary_width;
const primaryOverflowed: boolean | null = asciiPlan.primary_overflowed;
const emittedOverflowed: boolean = asciiPlan.emitted_overflowed;
const requestedPresentation: AsciiGraphPresentation = asciiPlan.requested_graph_presentation;
renderAscii("flowchart LR\nA --> B", { ascii: { graphPresentation: "strict" } });
renderAscii("flowchart TD\nA --> B", { ascii: { graphRoutingSpace: "fixed" } });
renderAsciiResult("flowchart LR", '{"ascii":{"graph_presentation":"adaptive"}}');
const unmeasuredAsciiPlan: AsciiOutputPlan = {
  ...asciiPlan,
  primary_width: null,
  primary_height: null,
  layout_profile: null,
  primary_overflowed: null,
};
declare const asciiCapability: AsciiCapability;
const graphPresentations: AsciiGraphPresentation[] = asciiCapability.graph_presentations;
const invalidGraphPresentation: AsciiBindingOptions = {
  // @ts-expect-error unknown policies must not silently opt into adaptive recovery.
  ascii: { graph_presentation: "best_effort" },
};
const nullGraphPresentation: AsciiBindingOptions = {
  // @ts-expect-error only omission selects the default presentation policy.
  ascii: { graphPresentation: null },
};
const obsoleteAsciiPlan = {
  ...asciiPlan,
  // @ts-expect-error the current report writer emits schema 4.
  schema_version: 3,
} satisfies AsciiOutputPlan;
// @ts-expect-error schema 4 separates primary and emitted overflow.
asciiPlan.overflowed;
// @ts-expect-error the result exposes text instead of an SVG payload.
asciiResult.svg;
void [asciiMetadata, asciiReportVersion, primaryWidth, primaryOverflowed, emittedOverflowed,
  requestedPresentation, unmeasuredAsciiPlan, graphPresentations, invalidGraphPresentation,
  nullGraphPresentation, obsoleteAsciiPlan];
const svgOptions: SvgBindingOptions = {
  fixed_today: "2026-08-12",
  parse: { suppress_errors: true },
  svg: { diagram_id: "example" },
  layout: { adaptation: "fit-width", container_width: 421 },
};
const shoalSource = "---\nconfig:\n  layout: shoal\n---\nflowchart LR\nA --> B";
const capturedFrame = renderSvgResult(shoalSource, {
  layout: { capture_shoal_frame: true },
}).metadata.shoal_layout_frame;
renderSvgResult(shoalSource, {
  layout: {
    adaptation: "fit-width",
    container_width: 640,
    fold_wide_ranks: true,
    ...(capturedFrame && { previous_shoal_frame: capturedFrame }),
  },
});
renderSvgResult(shoalSource, {
  // @ts-expect-error Replay accepts an opaque frame object.
  layout: { previous_shoal_frame: [] },
});
const explicitNullTextMeasurementOptions: SvgBindingOptions = {
  environment: { text_measurement: null },
};
const hostMeasuredSvgOptions: HostTextMeasurerSvgBindingOptions = {
  environment: { math_renderer: "none" },
  svg: { diagram_id: "host-measured" },
};
const hostTextMeasurer = () => ({ handled: false as const });
renderSvgWithTextMeasurer("flowchart TD\nA --> B", hostTextMeasurer, hostMeasuredSvgOptions);
layoutJsonWithTextMeasurer("flowchart TD\nA --> B", hostTextMeasurer, hostMeasuredSvgOptions);
renderSvgWithTextMeasurer("flowchart TD\nA --> B", hostTextMeasurer, {
  // @ts-expect-error a host callback owns text measurement, so an explicit selector would conflict.
  environment: { text_measurement: "deterministic" },
});
layoutJsonWithTextMeasurer("flowchart TD\nA --> B", hostTextMeasurer, {
  // @ts-expect-error a host callback owns text measurement, so an explicit selector would conflict.
  environment: { text_measurement: "deterministic" },
});
renderSvgWithTextMeasurer("flowchart TD\nA --> B", hostTextMeasurer, {
  // @ts-expect-error a host callback also conflicts with an explicit null selector.
  environment: { text_measurement: null },
});

const tightenedSvgOptions = withResourceOptions(
  {
    analysis: { fixed_today: "2026-08-12" },
    svg: { diagram_id: "example" },
  } satisfies SvgBindingOptions,
  resources,
);
tightenedSvgOptions.svg.diagram_id;

// @ts-expect-error browser editor sessions cannot select a looser native profile.
const looserEditorProfile = { resources: { profile: "trusted-native" } } satisfies EditorBindingOptions;

// @ts-expect-error browser editor sessions expose only analysis-owned resource limits.
const rendererOnlyEditorLimit = { resources: { limits: { max_svg_bytes: 1024 } } } satisfies EditorBindingOptions;

// @ts-expect-error direct analysis options cannot be mixed with the analysis wrapper.
const mixedAnalysisRoot: EditorBindingOptions = {
  fixed_today: "2026-08-12",
  analysis: {},
};

// @ts-expect-error direct analysis options cannot be mixed with the merman wrapper.
const mixedMermanRoot: EditorBindingOptions = {
  resources: editorResources,
  merman: {},
};

// @ts-expect-error the analysis and merman wrappers are mutually exclusive.
const duplicateWrapperRoot: EditorBindingOptions = {
  analysis: {},
  merman: {},
};

// @ts-expect-error parse remains orthogonal but cannot make an invalid analysis root valid.
const mixedCommonRoot: CommonBindingOptions = {
  fixed_local_offset_minutes: 480,
  analysis: {},
  parse: { suppress_errors: true },
};

// @ts-expect-error renderer-specific fields cannot make duplicate wrappers valid.
const mixedSvgRoot: SvgBindingOptions = {
  analysis: {},
  merman: {},
  svg: { diagram_id: "example" },
};

void directEditorOptions;
void editorResources;
void analysisWrappedEditorOptions;
void mermanWrappedEditorOptions;
void commonOptions;
void asciiOptions;
void svgOptions;
void explicitNullTextMeasurementOptions;
void hostMeasuredSvgOptions;
void mixedAnalysisRoot;
void mixedMermanRoot;
void duplicateWrapperRoot;
void mixedCommonRoot;
void mixedSvgRoot;
void looserEditorProfile;
void rendererOnlyEditorLimit;
// Prepared redraws retain parse configuration and can select a theme per output.
import type { BrowserPreparedSource, PreparedSourceOutputOptions, HostTextMeasurerPreparedSourceOutputOptions } from "../src/public-types.js";
declare const preparedSource: BrowserPreparedSource;
drawListJson("flowchart LR\nA --> B", { draw_list: { expand_markers: true } });
drawListJsonWithTextMeasurer("flowchart LR\nA --> B", () => undefined, { drawList: { expandMarkers: true } });
createRenderSession().drawListJson("flowchart LR\nA --> B", { drawList: { expandMarkers: false } });
preparedSource.drawListJson({ drawList: { expandMarkers: true } });
preparedSource.drawListJsonWithTextMeasurer(() => undefined, { draw_list: { expand_markers: true } });
const bytes: Uint8Array = drawListBinary("flowchart LR\nA --> B", { drawList: { expandMarkers: true } });
const view: DrawListView = openDrawList(bytes);
const budget: DrawListMaterializationOptions = { maxMaterializedBytes: 1 << 20 };
view.toObject(budget);
for (const group of view.readDrawing(budget).groups) {
  for (const item of group.items) {
    if (item.kind === "path") {
      item.commands.view.forEachPathCommand(item.commands.item, () => {});
    } else if (item.kind === "windowedPath") {
      item.path.commands.view.forEachPathCommand(item.path.commands.item, () => {});
      item.window.cutouts.forEach(cutout => cutout.min);
    } else if (item.kind === "text") {
      item.text.toUpperCase();
    } else if (item.kind === "textRuns") {
      item.runs.forEach(run => run.text.toUpperCase());
    } else if (item.kind === "polygon") {
      item.points.forEach(point => point[0]);
    } else if (item.kind === "ellipse") {
      item.radii[0];
    } else if (item.kind === "rect") {
      item.bounds.width;
    } else {
      const circle: "circle" = item.kind;
      item.center[0];
    }
  }
}
openDrawList(drawListBinaryWithTextMeasurer("flowchart LR\nA", () => undefined, "{}"));
openDrawList(createRenderSession().drawListBinary("flowchart LR\nA"));
openDrawList(createRenderSession().drawListBinaryWithTextMeasurer("flowchart LR\nA", () => undefined));
openDrawList(preparedSource.drawListBinary({ draw_list: { expand_markers: false } }));
openDrawList(preparedSource.drawListBinaryWithTextMeasurer(() => undefined, { drawList: { expandMarkers: true } }));
// @ts-expect-error Binary and JSON share the exclusive spelling rule.
preparedSource.drawListBinary({ drawList: {}, draw_list: {} });
// @ts-expect-error Use only one spelling for the DrawList option group.
preparedSource.drawListJson({ drawList: {}, draw_list: {} });
// @ts-expect-error Marker expansion takes a boolean.
preparedSource.drawListJson({ drawList: { expandMarkers: "true" } });
preparedSource.renderSvg({ layout: { container_width: 480 }, background: "#F7F3E8", resources, timeout_ms: 100 });
preparedSource.renderSvgWithTextMeasurer(() => undefined, { svg: { diagram_id: "retained" } });
const preparedOutput: PreparedSourceOutputOptions = { layout: { container_width: 640 } };
// @ts-expect-error Parse options require a new preparation.
preparedSource.renderSvg({ parse: { suppress_errors: true } });
// @ts-expect-error Configuration requires a new preparation.
preparedSource.renderSvg({ site_config: {} });
preparedSource.renderSvg({ theme: null });
preparedSource.renderSvg({ theme: { preset: "studio", appearance: "dark" } });
// @ts-expect-error Host measurers own the output measurement selection.
const preparedHostOutput: HostTextMeasurerPreparedSourceOutputOptions = { environment: { text_measurement: "deterministic" } };
void preparedOutput;
void preparedHostOutput;

const unsupportedAdaptation: SvgBindingOptions = {
  // @ts-expect-error explicit placement modes are bounded by the Rust owner.
  layout: { adaptation: "shrink-font" },
};
void unsupportedAdaptation;

const adaptationIds: string[] = svgPlanJson("kanban").supported_layout_adaptation_ids;
const adaptation = renderSvgResult("kanban").metadata.layout_adaptation;
if (adaptation) {
  const width: number = adaptation.actual_width;
  const overflowed: boolean = adaptation.overflowed;
  void width;
  void overflowed;
}
void adaptationIds;

const mountedOptions: import("../src/public-types.js").MountDiagramOptions = {
  outputOptions: { layout: { adaptation: "fit-width" }, timeout_ms: 250 },
  textMeasurement: "browser",
};
const invalidMountedOptions: import("../src/public-types.js").MountDiagramOptions = {
  // @ts-expect-error The mount owns its SVG ID namespace.
  outputOptions: { svg: { diagram_id: "shared-id" } },
};
void [mountedOptions, invalidMountedOptions];
