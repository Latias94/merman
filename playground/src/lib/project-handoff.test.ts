import assert from "node:assert/strict";
import test from "node:test";

import { DEFAULT_WORKSPACE_SNAPSHOT, type WorkspaceSnapshot } from "./workspace-snapshot.ts";
import { freezeRenderOperation } from "../runtime/merman-operation-input.ts";
import type { RenderCoordinatorState } from "../runtime/render-coordinator.ts";
import { captureProjectHandoff, generateProjectHandoff, projectHandoffMatchesWorkspace, ProjectHandoffError } from "./project-handoff.ts";
import { themeCatalogFixture, themeResolutionFixture } from "./theme-appearance.test-fixture.ts";

const versions = { merman: "0.11.0", mermaid: "12.3.0" };
const catalog = themeCatalogFixture();
const raw = '{\n  "schema_version": 2, "extends": "studio",\n  "seed": { "accent": "#123456" }\n}\n';
const workspace: WorkspaceSnapshot = {
  ...DEFAULT_WORKSPACE_SNAPSHOT,
  code: '---\nconfig:\n  theme: dark\n---\n%%{init: {"theme":"neutral"}}%%\nflowchart LR\nA --> B',
  mermaidConfig: '{ "theme":"forest", "flowchart":{"htmlLabels":false}, "fontFamily":"Authored font" }',
  diagramFont: "trebuchet",
  themeDocumentJson: raw,
  themeAppearance: "dark",
  svgPipeline: "resvg-safe",
};
const targets = ["rust", "cli", "web"] as const;

function completed(value: WorkspaceSnapshot): RenderCoordinatorState {
  const operation = freezeRenderOperation({
    workspace: value, themeCatalog: catalog, versions, viewport: null,
    asciiEnabled: false, compareEnabled: false, diagnosticsEnabled: false,
    layoutEnvironment: { containerWidth: 923, containerHeight: 611, screenAvailableWidth: 1440 },
    runtimeSnapshot: { unixMillis: 1_794_633_825_678, localOffsetMinutes: 345 },
  });
  return { status: "success", merman: { status: "success" }, snapshot: { operation, publicationId: 7 } } as RenderCoordinatorState;
}

function capture(value = workspace, state = completed(value)) {
  return captureProjectHandoff({
    workspace: value, renderState: state, themeCatalog: catalog, versions, capturedAt: "2026-11-05T00:00:00.000Z",
    resolveTheme: themeResolutionFixture,
  });
}

test("diagram handoff preserves source bytes, site settings, runtime clock and the authored Theme v2 bytes", () => {
  const snapshot = capture();
  for (const target of targets) {
    const bundle = generateProjectHandoff(snapshot, { scope: "diagram", target });
    const options = JSON.parse(bundle.files["options.json"]);
    assert.equal(bundle.files["source.mmd"], workspace.code);
    assert.equal(bundle.files["playground-config.json"], workspace.mermaidConfig);
    assert.equal(bundle.files["diagram.mmd"], workspace.code);
    assert.deepEqual(JSON.parse(bundle.files["site-config.json"]), options.site_config);
    assert.deepEqual(options.site_config.flowchart, { htmlLabels: false });
    assert.equal(options.site_config.fontFamily, "Authored font");
    assert.equal(options.site_config.theme, undefined);
    assert.deepEqual(options.layout, { container_width: 923, container_height: 611, screen_available_width: 1440 });
    assert.equal(options.fixed_unix_millis, 1_794_633_825_678);
    assert.equal(options.fixed_local_offset_minutes, 345);
    assert.equal(bundle.files["theme.json"], raw);
    assert.ok(bundle.files["options.json"].includes(`"document":${raw}`));
    assert.deepEqual(options.theme, { document: JSON.parse(raw), appearance: "dark" });
    const handoff = JSON.parse(bundle.files["handoff.json"]);
    assert.equal(handoff.publication_id, 7);
    assert.equal(handoff.configuration.authored_config_location, "site_config");
    assert.equal(handoff.configuration.injected_config_span, null);
  }
  const rust = generateProjectHandoff(snapshot, { scope: "diagram", target: "rust" });
  assert.match(rust.code, /ThemeCompiler::new\(\)\.compile_json\(include_str!\("\.\.\/theme\.json"\)\.as_bytes\(\), Some\(Appearance::Dark\)\)/);
  assert.match(rust.code, /\.with_native_theme\(theme\)/);
  assert.match(rust.code, /\.with_fixed_unix_millis\(1794633825678\)/);
  assert.match(rust.files["Cargo.toml"], /features = \["math", "parity-svg", "layout-mermaid-legacy"\]/);
  const cli = generateProjectHandoff(snapshot, { scope: "diagram", target: "cli" });
  assert.match(cli.code, /--theme theme\.json --appearance dark/);
  assert.match(cli.code, /--fixed-unix-millis 1794633825678 --fixed-local-offset-minutes 345/);
  const web = generateProjectHandoff(snapshot, { scope: "diagram", target: "web" });
  assert.match(web.code, /renderSvgResultWithTextMeasurer\(source, measurement.measure, optionsJson\)/);
  assert.ok(web.code.indexOf("assertNavigableSvgForDom(result.svg)") < web.code.indexOf("shadow.replaceChildren(root)"));
});

test("diagram handoff records an admitted string sentinel in site settings", () => {
  const source = "---\r\ntitle: 雪😀\r\n---\r\nflowchart LR\r\nA --> B";
  const config = '{ "theme":"null", "layout":"dagre" }';
  const snapshot = capture({ ...workspace, diagramTheme: "default", code: source, mermaidConfig: config,
    themeDocumentJson: null, themeAppearance: "default" });
  const { files } = generateProjectHandoff(snapshot, { scope: "diagram", target: "web" });
  assert.deepEqual(Buffer.from(files["diagram.mmd"], "utf8"), Buffer.from(source, "utf8"));
  assert.equal(files["playground-config.json"], config);
  assert.equal(JSON.parse(files["options.json"]).site_config.theme, "null");
  assert.equal(JSON.parse(files["site-config.json"]).theme, "null");
});

test("theme-only handoff uses an independent source and validates the document without a diagram render", () => {
  const input = { workspace, renderState: { status: "empty" } as const, capturedAt: "2026-11-05T00:00:00.000Z" };
  const snapshot = captureProjectHandoff({ ...input, resolveTheme: (received, appearance) => {
    assert.equal(received, raw);
    assert.equal(appearance, "dark");
    return themeResolutionFixture();
  } });
  for (const target of targets) {
    const bundle = generateProjectHandoff(snapshot, { scope: "theme", target });
    const options = JSON.parse(bundle.files["options.json"]);
    assert.equal(bundle.files["diagram.mmd"], "flowchart LR\nA[Theme] --> B[Your project]");
    assert.equal(bundle.files["theme.json"], raw);
    assert.deepEqual(options.theme, { document: JSON.parse(raw), appearance: "dark" });
    assert.equal(options.fixed_unix_millis, 0);
    assert.equal(bundle.files["site-config.json"], undefined);
    assert.equal(bundle.files["source.mmd"], undefined);
  }
  const invalid = captureProjectHandoff({ ...input, resolveTheme: () => ({ ok: false, line: null, column: null, path: "seed.accent", message: "Invalid color" }) });
  assert.throws(() => generateProjectHandoff(invalid, { scope: "theme", target: "web" }),
    (error) => error instanceof ProjectHandoffError && error.code === "invalid-configuration" && error.message === "Invalid color");
});

test("preset handoff uses catalog IDs and no extra theme file", () => {
  const selected = { ...workspace, themeDocumentJson: null, themePresetId: "studio" };
  const snapshot = capture(selected);
  const rust = generateProjectHandoff(snapshot, { scope: "diagram", target: "rust" });
  assert.match(rust.code, /BuiltinPreset::from_id\("studio"\)/);
  assert.match(rust.code, /ThemeSelection::preset\(preset, Some\(Appearance::Dark\)\)/);
  assert.equal(rust.files["theme.json"], undefined);
  const cli = generateProjectHandoff(snapshot, { scope: "theme", target: "cli" });
  assert.match(cli.code, /--theme studio --appearance dark/);
  const web = generateProjectHandoff(snapshot, { scope: "diagram", target: "web" });
  assert.deepEqual(JSON.parse(web.files["options.json"]).theme, { preset: "studio", appearance: "dark" });
  const unavailable = capture({ ...selected, themePresetId: "retired-preset" });
  assert.throws(() => generateProjectHandoff(unavailable, { scope: "theme", target: "web" }),
    (error) => error instanceof ProjectHandoffError && error.code === "preset-unavailable");
});

test("diagram handoff requires the current render and freezes its capture against later workspace changes", () => {
  const current = completed(workspace);
  const snapshot = capture(workspace, current);
  const original = generateProjectHandoff(snapshot, { scope: "diagram", target: "web" });
  for (const edit of [
    { code: "flowchart LR\nC --> D" }, { mermaidConfig: "{}" }, { themeAppearance: "light" as const },
    { themeDocumentJson: `${raw}\n` }, { svgPipeline: "parity" as const },
    { compatibility: "mermaid-12" as const }, { preferShoal: "off" as const },
  ]) {
    const next = { ...workspace, ...edit };
    assert.equal(projectHandoffMatchesWorkspace(snapshot, next), false);
    const stale = capture(next, current);
    assert.throws(() => generateProjectHandoff(stale, { scope: "diagram", target: "web" }),
      (error) => error instanceof ProjectHandoffError && error.code === "render-not-current");
  }
  assert.deepEqual(generateProjectHandoff(snapshot, { scope: "diagram", target: "web" }), original);
});

test("CLI and Rust handoffs replay the compatibility, Shoal and SVG preferences", () => {
  for (const [compatibility, preferShoal, svgProfile] of [
    ["mermaid-12", "auto", "parity"],
    ["mermaid-13", "off", "auto"],
    ["mermaid-12", "on", "auto"],
    ["mermaid-13", "auto", "auto"],
    ["mermaid-13", "auto", "parity"],
  ] as const) {
    const snapshot = capture({ ...workspace, compatibility, preferShoal, svgProfile });
    const cli = generateProjectHandoff(snapshot, { scope: "diagram", target: "cli" });
    const rust = generateProjectHandoff(snapshot, { scope: "diagram", target: "rust" });
    const legacy = compatibility === "mermaid-12";
    assert.equal(cli.code.includes("--compat mermaid12"), legacy);
    assert.equal(cli.code.includes("--prefer-shoal"), preferShoal === "on");
    assert.equal(cli.code.includes("--no-prefer-shoal"), preferShoal === "off");
    assert.ok(cli.code.includes(`--svg-profile ${svgProfile}`));
    assert.equal(rust.code.includes("CompatibilityPolicy::Mermaid12"), legacy);
    assert.equal(rust.code.includes("with_prefer_shoal_layout(true)"), preferShoal === "on");
    assert.equal(rust.code.includes("with_prefer_shoal_layout(false)"), preferShoal === "off");
    assert.equal(rust.code.includes("with_auto_output_profile()"), svgProfile === "auto");
    assert.equal(rust.code.includes("SvgOutputProfile::MermaidV12Parity"), svgProfile === "parity");
    const manifest = rust.files["Cargo.toml"];
    assert.equal(manifest.includes('"parity-svg"'), legacy || svgProfile === "parity");
    assert.equal(manifest.includes('"layout-mermaid-legacy"'), legacy || svgProfile === "parity" || preferShoal === "off");
  }
});

test("diagram handoff reproduces the requested SVG profile in every consumer", () => {
  const autoWorkspace = { ...workspace, svgProfile: "auto" as const };
  const snapshot = capture(autoWorkspace);
  assert.equal(projectHandoffMatchesWorkspace(snapshot, workspace), false);
  assert.equal(capture(workspace, completed(autoWorkspace)).operation, null);

  for (const target of targets) {
    const bundle = generateProjectHandoff(snapshot, { scope: "diagram", target });
    assert.deepEqual(JSON.parse(bundle.files["options.json"]).svg, { profile: "auto", pipeline: "resvg-safe" });
    assert.equal(JSON.parse(bundle.files["handoff.json"]).environment.svg_profile, "auto");
    if (target === "rust") {
      assert.match(bundle.code, /SvgRequest::default\(\)\.with_auto_output_profile\(\)/);
      assert.match(bundle.files["Cargo.toml"], /features = \["math", "native-compact"\]/);
    }
    if (target === "cli") assert.match(bundle.code, /--svg-profile auto --svg-pipeline resvg-safe/);
  }
});

test("static SVG pipeline handoff emits SvgGeneration::Static instead of an invalid preset", () => {
  const staticWorkspace = { ...workspace, svgPipeline: "static" as const };
  const snapshot = capture(staticWorkspace);
  const rust = generateProjectHandoff(snapshot, { scope: "diagram", target: "rust" });
  assert.match(rust.code, /use merman::svg::\{SvgGeneration, SvgPipeline\};/);
  assert.match(rust.code, /SvgPipeline::parity\(\)\.with_generation\(SvgGeneration::Static\)/);
  assert.doesNotMatch(rust.code, /SvgPipelinePreset::Static/);
  const cli = generateProjectHandoff(snapshot, { scope: "diagram", target: "cli" });
  assert.match(cli.code, /--svg-pipeline static/);
});
