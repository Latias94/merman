import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { gzipSync } from "node:zlib";

import { classifyDiagramForSlim, createSlimEngine } from "../dist/slim.js";
import { packageDistClosure } from "../scripts/package-dist-closure.mjs";
import { assertPackageManifest } from "../scripts/prepack-check.mjs";
import { webPackages } from "../scripts/surface-manifest.mjs";
import { collectStaticModuleGraph, relativeModuleFiles } from "../scripts/static-module-graph.mjs";

const flow = "flowchart TD\n  A[Start] --> B[Done]";
const sequence = "sequenceDiagram\n  Alice->>Bob: Hello\n  Bob-->>Alice: OK";
const svg = '<svg xmlns="http://www.w3.org/2000/svg"><text>OK</text></svg>';

const classifications = [
  ["flat flowchart", flow, "slim-flowchart", "flat-flowchart"],
  ["graph alias and BOM", "\uFEFFgraph LR; A --> B", "slim-flowchart", "flat-flowchart"],
  ["comment before header", "  %% comment\r\nflowchart TD\r\nA-->B", "slim-flowchart", "flat-flowchart"],
  ["commented subgraph", `${flow}\n  %% subgraph hidden`, "slim-flowchart", "flat-flowchart"],
  ["500-node chain", `graph LR\n${Array.from({ length: 499 }, (_, i) => `N${i}-->N${i + 1}`).join("\n")}`, "slim-flowchart", "flat-flowchart"],
  ["500-node fan-out", `graph LR\n${Array.from({ length: 499 }, (_, i) => `Root-->N${i}`).join("\n")}`, "slim-flowchart", "flat-flowchart"],
  ["nested subgraph", "flowchart TD\nsubgraph outer\n subgraph inner\n A-->B\n end\nend", "full", "compound-subgraph"],
  ["inline subgraph", "flowchart TD;subgraph group; A-->B; end", "full", "compound-subgraph"],
  ["plain Flowchart breaks", 'graph TD; A["x<BR /><br>y</br>z"]', "slim-flowchart", "flat-flowchart"],
  ["attributed Flowchart break", `graph TD; A["x<br class='x'>y"]`, "full", "rich-html-label"],
  ["HTML emphasis", 'graph TD; A["<b>x</b>"]', "full", "rich-html-label"],
  ["HTML entity", 'graph TD; A["x &amp; y"]', "full", "html-entity"],
  ["markdown", 'graph TD; A["`bold`"]', "full", "markdown-label"],
  ["math", 'graph TD; A["$$x^2$$"]', "full", "math-label"],
  ["classDef", `${flow}; classDef foo fill:red`, "slim-flowchart", "flat-flowchart"],
  ["class", `${flow}\nclass A foo`, "slim-flowchart", "flat-flowchart"],
  ["style", `${flow}; style A fill:red`, "slim-flowchart", "flat-flowchart"],
  ["linkStyle", `${flow}\nlinkStyle 0 stroke:red`, "slim-flowchart", "flat-flowchart"],
  ["click", `${flow}\nclick A "https://example.test"`, "full", "flowchart-styling-or-interaction"],
  ["shape", 'flowchart TD\nA@{ shape: rect }', "full", "shape-syntax"],
  ["icon", 'flowchart TD\nA["icon:check"]', "full", "icon-label"],
  ["Flowchart title", `${flow}\ntitle Test`, "full", "diagram-metadata"],
  ["Flowchart accessible title", `${flow}\naccTitle: Test`, "slim-flowchart", "flat-flowchart"],
  ["Flowchart accessible description", `${flow}\naccDescr {Test}`, "slim-flowchart", "flat-flowchart"],
  ["YAML", `\uFEFF---\r\ntitle: Test\r\n---\r\n${flow}`, "full", "yaml-frontmatter"],
  ["classic init", `%%{init: {"look":"classic","htmlLabels":false}}%%\n${flow}`, "full", "config-directive"],
  ["basic sequence", sequence, "slim-sequence", "basic-sequence"],
  ["sequence control block", "sequenceDiagram; Alice ->> Bob: hi; loop Wait; Bob -->> Alice: OK; end", "slim-sequence", "basic-sequence"],
  ["sequence bidirectional arrow", "sequenceDiagram\nAlice<<->>Bob: Hello", "slim-sequence", "basic-sequence"],
  ["sequence box", `${sequence}\nbox Red Team\nparticipant Bob\nend`, "full", "sequence-extension"],
  ["sequence actor", "sequenceDiagram\nactor Alice\nAlice->>Bob: Hello", "full", "sequence-extension"],
  ["sequence participant shape", "sequenceDiagram\nparticipant Alice@{ type: database }", "full", "shape-syntax"],
  ["sequence title", `${sequence}\ntitle Status`, "slim-sequence", "basic-sequence"],
  ["sequence plain break", `${sequence}\nBob->>Alice: Hello<br/>World`, "slim-sequence", "basic-sequence"],
  ["sequence attributed break", `${sequence}\nBob->>Alice: Hello<br class="x">World`, "full", "rich-html-label"],
  ["sequence rich HTML", `${sequence}\nBob->>Alice: <span>Hello</span>`, "full", "rich-html-label"],
  ["sequence link", `${sequence}\nlink Alice: Docs @ https://example.test`, "full", "sequence-extension"],
  ["sequence links", `${sequence}\nlinks Alice: {}`, "full", "sequence-extension"],
  ["sequence properties", `${sequence}\nproperties Alice: {}`, "full", "sequence-extension"],
  ["sequence create", `${sequence}\ncreate participant Charlie`, "full", "sequence-extension"],
  ["sequence destroy", `${sequence}\ndestroy Bob`, "full", "sequence-extension"],
  ["sequence details", `${sequence}\ndetails Alice: example`, "full", "sequence-extension"],
  ["gantt", "gantt\n title Plan\n task :a1, 2026-12-05, 1d", "full", "family:gantt"],
  ["class diagram", "classDiagram\n class BankAccount", "full", "family:classdiagram"],
  ["state", "stateDiagram-v2\n [*] --> Open", "full", "family:statediagram-v2"],
  ["ER", "erDiagram\n A ||--o{ B : owns", "full", "family:erdiagram"],
  ["mindmap", "mindmap\n  root((Idea))", "full", "family:mindmap"],
  ["empty", "", "full", "unknown-family"],
  ["comment only", "%% no diagram", "full", "unknown-family"],
  ["malformed header", ":?", "full", "unknown-family"],
];
for (const [name, source, tier, reason] of classifications) {
  test(`classifies ${name}`, () => {
    assert.deepEqual(classifyDiagramForSlim(source), { tier, reason });
  });
}

const optionClassifications = [
  [{ profile: "parity" }, "parity-requested"],
  [{ svg: { profile: "parity" } }, "parity-requested"],
  [{ fitWidth: true }, "layout-adaptation"],
  [{ layout: { adaptation: "fit-width" } }, "layout-adaptation"],
  ...["dagre", "elk", "cytoscape"].map(backend => [{ layout: { backend } }, "layout-backend"]),
  [{ theme: "forest" }, "custom-theme"],
  [{ themeCSS: ".node{}" }, "custom-theme"],
  [{ themeVariables: { background: "white" } }, "custom-theme"],
  [{ iconPacks: [{ json: "{}" }] }, "icon-packs"],
  [{ hostTextMeasurer: () => {} }, "host-text-measurer"],
  [{ analysis: { site_config: { look: "handDrawn" } } }, "site-config"],
];
for (const [options, reason] of optionClassifications) {
  test(`classifies both families with ${JSON.stringify(Object.keys(options))} as ${reason}`, () => {
    for (const source of [flow, sequence]) {
      assert.deepEqual(classifyDiagramForSlim(source, options), { tier: "full", reason });
    }
  });
}

test("the standard SVG path sends the original flowchart and preserves wire options", async () => {
  const engine = createSlimEngine({
    loadFlowchartSlim: () => ({
      renderSvg(source, json) {
        assert.equal(source, flow);
        assert.deepEqual(JSON.parse(json), {
          timeout_ms: 200,
          svg: { profile: "compact", diagram_id: "sample" },
        });
        return svg;
      },
    }),
    loadSequenceSlim: assert.fail,
    loadFull: assert.fail,
  });
  assert.deepEqual(await engine.renderSvg(flow, { timeout_ms: 200, svg: { diagram_id: "sample" } }), {
    svg, tier: "slim-flowchart", upgraded: false, reason: "flat-flowchart",
  });
  engine.dispose();
});

test("the typed shortcut preserves an explicit Shoal backend and otherwise uses artifact defaults", async () => {
  const calls = [];
  const makeSession = () => ({
    renderSvg: assert.fail,
    renderSvgCompact(...args) { calls.push(args); return svg; },
  });
  const engine = createSlimEngine({ loadFlowchartSlim: makeSession, loadSequenceSlim: makeSession, loadFull: assert.fail });
  await engine.renderSvg(flow, { svg: { diagram_id: "sample" }, layout: { backend: "shoal" } });
  assert.deepEqual(calls[0], [flow, "sample", "shoal"]);
  await engine.renderSvg(flow);
  assert.deepEqual(calls[1], [flow, undefined, undefined]);
  assert.deepEqual(await engine.renderSvg(sequence), {
    svg, tier: "slim-sequence", upgraded: false, reason: "basic-sequence",
  });
  assert.deepEqual(calls[2], [sequence, undefined, undefined]);
  engine.dispose();
});

test("opting out of Shoal routes to the full renderer without rewriting the request", async () => {
  const layout = { prefer_shoal: false };
  using engine = createSlimEngine({
    loadFlowchartSlim: assert.fail,
    loadFull: () => ({
      renderSvg(source, json) {
        assert.equal(source, flow);
        assert.deepEqual(JSON.parse(json), { svg: {}, layout });
        return svg;
      },
    }),
  });
  const result = await engine.renderSvg(flow, { layout });
  assert.equal(result.reason, "layout-preference");
});

test("basic sequence loads only the sequence tier and passes unmodified source", async () => {
  const engine = createSlimEngine({
    loadFlowchartSlim: assert.fail,
    loadSequenceSlim: () => ({
      renderSvg(source, json) {
        assert.equal(source, sequence);
        assert.deepEqual(JSON.parse(json), { svg: { profile: "compact" } });
        return svg;
      },
    }),
    loadFull: assert.fail,
  });
  assert.equal((await engine.renderSvg(sequence)).tier, "slim-sequence");
  engine.dispose();
});

test("styled Flowchart and titled Sequence render without frontmatter or Full loads", async () => {
  const sources = [
    `flowchart LR
accTitle: Build status
accDescr {A build pipeline}
A["雪<br/>café"]:::hot -->|next| B[Done]
classDef hot fill:#f00,stroke-width:2px
style A stroke:navy
linkStyle 0 stroke:#169,stroke-dasharray:5 3`,
    `sequenceDiagram
title Build status
accTitle: Build messages
accDescr {A build notification}
Alice->>Bob: Hello<br/>雪`,
  ];
  const makeSession = (expected, backend) => () => ({
    renderSvg: assert.fail,
    renderSvgCompact(source, id, layout) {
      assert.deepEqual([source, id, layout], [expected, undefined, backend]);
      return svg;
    },
  });
  using engine = createSlimEngine({
    loadFlowchartSlim: makeSession(sources[0], undefined),
    loadSequenceSlim: makeSession(sources[1], undefined),
    loadFull: assert.fail,
    onUpgrade: assert.fail,
  });
  for (const [index, tier] of ["slim-flowchart", "slim-sequence"].entries()) {
    const result = await engine.renderSvg(sources[index], { svg: { profile: "auto" } });
    assert.equal(result.tier, tier);
    assert.equal(result.upgraded, false);
  }
});

test("direct full routes report their classification reason without loading a slim tier", async () => {
  const events = [];
  const sources = [];
  const engine = createSlimEngine({
    loadFlowchartSlim: assert.fail,
    loadSequenceSlim: assert.fail,
    loadFull: () => ({ renderSvg(source, json) {
      sources.push(source);
      assert.equal(JSON.parse(json).svg.profile, source === flow ? "parity" : undefined);
      return svg;
    } }),
    onUpgrade: event => events.push(event),
  });
  const subgraph = `${flow}\nsubgraph group\nA\nend`;
  const gantt = "gantt\ntitle Schedule";
  const click = `${flow}\nclick A "https://example.test"`;
  const rich = 'graph TD; A["<b>x</b>"]';
  const attributedBreak = `graph TD; A["x<br class='x'>y"]`;
  for (const [source, options, reason] of [
    [subgraph, undefined, "compound-subgraph"],
    [click, undefined, "flowchart-styling-or-interaction"],
    [rich, undefined, "rich-html-label"],
    [attributedBreak, undefined, "rich-html-label"],
    [flow, { profile: "parity" }, "parity-requested"],
    [gantt, undefined, "family:gantt"],
  ]) {
    assert.deepEqual(await engine.renderSvg(source, options), { svg, tier: "full", upgraded: true, reason });
  }
  assert.deepEqual(sources, [subgraph, click, rich, attributedBreak, flow, gantt]);
  assert.deepEqual(events, [
    { from: "slim-flowchart", to: "full", reason: "compound-subgraph" },
    { from: "slim-flowchart", to: "full", reason: "flowchart-styling-or-interaction" },
    { from: "slim-flowchart", to: "full", reason: "rich-html-label" },
    { from: "slim-flowchart", to: "full", reason: "rich-html-label" },
    { from: "slim-flowchart", to: "full", reason: "parity-requested" },
    { from: null, to: "full", reason: "family:gantt" },
  ]);
  engine.dispose();
});

const unsupportedErrors = [
  { code_name: "MERMAN_UNSUPPORTED_OPERATION", kind: "missing-capability", capability_id: "rich-html" },
  Object.assign(new Error("compact SVG is unavailable"), { name: "UnsupportedSvgOutputProfile" }),
  { kind: "UnsupportedConfiguration" },
  { code: "MERMAN_UNSUPPORTED_LAYOUT" },
  new Error("MissingCapability: compact SVG"),
];
for (const error of unsupportedErrors) {
  test(`upgrades on ${error.code_name ?? error.kind ?? error.code ?? error.message}`, async () => {
    const events = [];
    const engine = createSlimEngine({
      loadFlowchartSlim: () => ({ renderSvg() { throw error; } }),
      loadSequenceSlim: assert.fail,
      loadFull: () => ({ renderSvg(source, json) {
        assert.equal(source, flow);
        assert.deepEqual(JSON.parse(json), { svg: {} });
        assert.equal(events.length, 1);
        return svg;
      } }),
      onUpgrade: event => events.push(event),
    });
    assert.deepEqual(await engine.renderSvg(flow, { svg: { profile: "compact" } }), {
      svg, tier: "full", upgraded: true, reason: "runtime-fallback",
    });
    assert.deepEqual(events, [{ from: "slim-flowchart", to: "full", reason: "runtime-fallback", error }]);
    engine.dispose();
  });
}

for (const error of [
  new SyntaxError("Unexpected token UnsupportedSvgOutputProfile"),
  { code_name: "MERMAN_PARSE_ERROR", message: "UnsupportedConfiguration: syntax error" },
  { code_name: "MERMAN_CANCELLED", kind: "cancelled" },
  { code_name: "MERMAN_RESOURCE_LIMIT_EXCEEDED", kind: "resource-limit-exceeded" },
  { code: "MERMAN_RESOURCE_LIMIT_EXCEEDED", name: "UnsupportedConfiguration" },
  new Error("network connection was lost"),
]) {
  test(`propagates ${error.code_name ?? error.code ?? error.message} without upgrading`, async () => {
    const engine = createSlimEngine({
      loadFlowchartSlim: () => ({ renderSvg() { throw error; } }),
      loadFull: assert.fail,
      onUpgrade: assert.fail,
    });
    await assert.rejects(engine.renderSvg(flow), failure => failure === error);
    engine.dispose();
  });
}

test("typed compact capability errors retry the original source, including its BOM", async () => {
  const source = `\uFEFF${flow}\nstyle A fill:red,filter:drop-shadow(1px 2px 3px black)`;
  const error = {
    code_name: "MERMAN_UNSUPPORTED_OPERATION",
    details: { diagnostic: { code: "merman.render.unsupported_svg_output_profile", field: "svg.profile" } },
  };
  const events = [];
  const engine = createSlimEngine({
    loadFlowchartSlim: () => ({
      renderSvg: assert.fail,
      renderSvgCompact(input, id, layout) {
        assert.deepEqual([input, id, layout], [source, "diagram-id", undefined]);
        throw error;
      },
    }),
    loadFull: () => ({
      renderSvg(input, json) {
        assert.equal(input, source);
        assert.deepEqual(JSON.parse(json), { svg: { diagram_id: "diagram-id" } });
        return svg;
      },
    }),
    onUpgrade: event => events.push(event),
  });
  assert.deepEqual(await engine.renderSvg(source, { svg: { diagram_id: "diagram-id" } }), {
    svg, tier: "full", upgraded: true, reason: "runtime-fallback",
  });
  assert.deepEqual(events, [{ from: "slim-flowchart", to: "full", reason: "runtime-fallback", error }]);
  engine.dispose();
});

test("host-disallowed themeCSS propagates the Full renderer's structured error", async () => {
  const error = { code_name: "MERMAN_RENDER_ERROR", message: "Untrusted theme CSS" };
  using engine = createSlimEngine({
    loadFlowchartSlim: assert.fail,
    loadFull: () => ({ renderSvg(source, json) {
      assert.equal(source, flow);
      assert.equal(JSON.parse(json).site_config.themeCSS, ".node {} ");
      throw error;
    } }),
  });
  await assert.rejects(engine.renderSvg(flow, { themeCSS: ".node {} " }), failure => failure === error);
});

test("a missing slim loader upgrades directly and a full binding error propagates", async () => {
  const error = Object.assign(new Error("UnsupportedConfiguration"), { code: "MERMAN_UNSUPPORTED_OPTION" });
  const events = [];
  const engine = createSlimEngine({
    loadFull: () => ({ renderSvg() { throw error; } }),
    onUpgrade: event => events.push(event),
  });
  await assert.rejects(engine.renderSvg(sequence), failure => failure === error);
  assert.deepEqual(events, [{ from: "slim-sequence", to: "full", reason: "slim-loader-unavailable" }]);
  engine.dispose();
});

test("concurrent direct, fallback and warmup requests share one full WASM load and session", async () => {
  let loads = 0;
  let instances = 0;
  let renders = 0;
  let warmups = 0;
  let frees = 0;
  const { promise, resolve } = Promise.withResolvers();
  const engine = createSlimEngine({
    loadFlowchartSlim: () => ({ renderSvg() { throw { kind: "missing-capability" }; } }),
    loadFull: () => { loads++; return promise; },
  });
  const requests = [engine.renderSvg(flow), engine.renderSvg("gantt"), engine.warmup("full"), engine.renderSvg("classDiagram")];
  resolve({ RenderSession: class {
    constructor() { instances++; }
    renderSvg() { renders++; return svg; }
    warmup() { warmups++; }
    free() { frees++; }
  } });
  await Promise.all(requests);
  await engine.renderSvg("gantt");
  assert.deepEqual({ loads, instances, renders, warmups, frees }, { loads: 1, instances: 1, renders: 4, warmups: 1, frees: 0 });
  engine[Symbol.dispose]();
  engine.dispose();
  assert.equal(frees, 1);
  await assert.rejects(engine.renderSvg(flow), /disposed/);
  await assert.rejects(engine.warmup(), /disposed/);
});

test("default warmup shares the in-flight slim session and rejected loads can be retried", async () => {
  let loads = 0;
  let warmups = 0;
  const engine = createSlimEngine({
    loadFlowchartSlim() {
      if (++loads === 1) throw new Error("temporary failure");
      return { renderSvg: () => svg, warmup() { warmups++; } };
    },
    loadFull: assert.fail,
  });
  await assert.rejects(engine.warmup(), /temporary failure/);
  await Promise.all([engine.renderSvg(flow), engine.warmup(), engine.renderSvg(flow)]);
  assert.deepEqual({ loads, warmups }, { loads: 2, warmups: 1 });
  engine.dispose();
});

test("dispose during a lazy load cleans up the arriving session without rendering", async () => {
  let frees = 0;
  const { promise, resolve } = Promise.withResolvers();
  const engine = createSlimEngine({ loadFull: () => promise });
  const render = engine.renderSvg("gantt");
  engine.dispose();
  resolve({ renderSvg: assert.fail, dispose() { frees++; } });
  await assert.rejects(render, /disposed/);
  assert.equal(frees, 1);
});

test("full receives host services and binding options, including scoped packs and width adaptation", async () => {
  const pack = { json: "{}", registrationName: "brand" };
  const measure = () => {};
  const freed = [];
  const engine = createSlimEngine({ loadFull: () => ({ RenderSession: class {
    constructor(packs) { this.packs = packs; }
    renderSvg = assert.fail;
    renderSvgWithTextMeasurer(source, json, callback) {
      assert.equal(source, flow);
      assert.equal(callback, measure);
      assert.equal(this.packs, JSON.stringify([pack]));
      assert.deepEqual(JSON.parse(json), {
        analysis: { site_config: { look: "classic", themeVariables: { background: "white" } } },
        svg: {},
        layout: { backend: "cose-bilkent", adaptation: "fit-width", container_width: 500 },
      });
      engine.dispose();
      assert.deepEqual(freed, [], "sessions stay alive until the binding call returns");
      return svg;
    }
    free() { freed.push(this.packs); }
  } }) });
  await engine.renderSvg(flow, {
    fitWidth: true,
    layout: { backend: "cytoscape", container_width: 500 },
    analysis: { site_config: { look: "classic" } },
    themeVariables: { background: "white" },
    hostTextMeasurer: measure,
    iconPacks: [pack],
  });
  assert.deepEqual(freed, [JSON.stringify([pack]), undefined]);
});

test("explicit auto profile is preserved when routing to Full", async () => {
  const seen = [];
  const engine = createSlimEngine({
    loadFull: () => ({
      renderSvg(source, json) {
        seen.push({ source, options: JSON.parse(json) });
        return svg;
      },
    }),
  });
  await engine.renderSvg(flow, { svg: { profile: "auto" } });
  await engine.renderSvg("gantt\n  title T\n  A :a1, 2024-01-01, 1d", { svg: { profile: "auto" } });
  assert.deepEqual(seen.map(entry => entry.options.svg.profile), ["auto", "auto"]);
});

const dist = fileURLToPath(new URL("../dist/", import.meta.url));

test("compiled slim runtime fits the 5 KB gzip -9 budget", t => {
  const graph = collectStaticModuleGraph({ root: dist, entry: path.join(dist, "slim.js") });
  assert.deepEqual(graph.dynamicImports, []);
  assert.deepEqual(graph.externalImports, []);
  const modules = relativeModuleFiles(graph);
  assert.deepEqual(modules, ["slim.js"]);
  const bytes = Buffer.concat(graph.files.map(file => readFileSync(file)));
  const compressed = gzipSync(bytes, { level: 9 });
  t.diagnostic(`${modules.join(" + ")}: ${bytes.length} bytes raw, ${compressed.length} bytes gzip -9`);
  assert.ok(compressed.length < 5000);
});

test("full package assembly exposes slim through its npm name and a browser npm alias", t => {
  const descriptor = webPackages.find(({ id }) => id === "full");
  const manifestFile = new URL("../packages/full/package.json", import.meta.url);
  assertPackageManifest(descriptor, JSON.parse(readFileSync(manifestFile, "utf8")));
  const closure = packageDistClosure(dist, descriptor.id);
  assert.ok(closure.files.includes("slim.js"));
  assert.ok(closure.files.includes("slim.d.ts"));
  const consumer = mkdtempSync(path.join(dist, "slim-consumer-"));
  t.after(() => rmSync(consumer, { recursive: true, force: true }));
  for (const name of ["web", "browser"]) {
    const pkg = path.join(consumer, "node_modules", "@mermanjs", name);
    mkdirSync(path.join(pkg, "dist"), { recursive: true });
    copyFileSync(manifestFile, path.join(pkg, "package.json"));
    copyFileSync(path.join(dist, "slim.js"), path.join(pkg, "dist", "slim.js"));
  }
  execFileSync(process.execPath, ["--input-type=module", "--eval", `
    import { createSlimEngine } from "@mermanjs/web/slim";
    import { classifyDiagramForSlim } from "@mermanjs/browser/slim";
    if (typeof createSlimEngine !== "function" || classifyDiagramForSlim("gantt").tier !== "full") process.exit(1);
  `], { cwd: consumer });
});

test("explicit Shoal on Sequence preserves full renderer rejection", async () => {
  const failure = new Error("unsupported layout backend");
  using engine = createSlimEngine({
    loadSequenceSlim: assert.fail,
    loadFull: () => ({
      renderSvg(source, json) {
        assert.equal(source, sequence);
        assert.deepEqual(JSON.parse(json), { svg: {}, layout: { backend: "shoal" } });
        throw failure;
      },
    }),
  });
  await assert.rejects(engine.renderSvg(sequence, { layout: { backend: "shoal" } }), failure);
});

test("slim engine routes drawListJson and drawListBinary on slim sessions when supported", async () => {
  const mdlb = new Uint8Array([0x4d, 0x44, 0x4c, 0x42, 0x01]);
  const calls = [];
  using engine = createSlimEngine({
    loadFlowchartSlim: () => ({
      renderSvg: assert.fail,
      drawListJson(source, json) {
        calls.push(["json", source, JSON.parse(json)]);
        return '{"schemaVersion":1,"markers":[]}';
      },
      drawListBinary(source, json) {
        calls.push(["bin", source, JSON.parse(json)]);
        return mdlb;
      },
    }),
    loadSequenceSlim: assert.fail,
    loadFull: assert.fail,
    onUpgrade: assert.fail,
  });
  assert.deepEqual(await engine.drawListJson(flow, { drawList: { expandMarkers: true } }), {
    json: '{"schemaVersion":1,"markers":[]}',
    tier: "slim-flowchart",
    upgraded: false,
    reason: "flat-flowchart",
  });
  assert.deepEqual(await engine.drawListBinary(flow, { draw_list: { expand_markers: false } }), {
    bytes: mdlb,
    tier: "slim-flowchart",
    upgraded: false,
    reason: "flat-flowchart",
  });
  assert.deepEqual(calls, [
    ["json", flow, { draw_list: { expand_markers: true } }],
    ["bin", flow, { draw_list: { expand_markers: false } }],
  ]);
  await assert.rejects(
    engine.drawListJson(flow, { drawList: { expandMarkers: true }, draw_list: { expand_markers: true } }),
    TypeError,
  );
});

test("slim engine lazily upgrades to full when slim sessions lack DrawList or reject at runtime", async () => {
  const mdlb = new Uint8Array([0x4d, 0x44, 0x4c, 0x42]);
  const events = [];
  const runtimeError = { code_name: "MERMAN_UNSUPPORTED_OPERATION", kind: "missing-capability", capability_id: "draw-list" };
  using engine = createSlimEngine({
    loadFlowchartSlim: () => ({
      renderSvg: () => svg,
      drawListJson() { throw runtimeError; },
    }),
    loadFull: () => ({
      renderSvg: assert.fail,
      drawListJson(source, json) {
        assert.equal(source, flow);
        assert.deepEqual(JSON.parse(json), { draw_list: { expand_markers: true } });
        return '{"schemaVersion":1}';
      },
      drawListBinary(source, json) {
        assert.equal(source, flow);
        assert.deepEqual(JSON.parse(json), {});
        return mdlb;
      },
    }),
    onUpgrade: event => events.push(event),
  });
  assert.deepEqual(await engine.drawListJson(flow, { drawList: { expandMarkers: true } }), {
    json: '{"schemaVersion":1}',
    tier: "full",
    upgraded: true,
    reason: "runtime-fallback",
  });
  assert.deepEqual(await engine.drawListBinary(flow), {
    bytes: mdlb,
    tier: "full",
    upgraded: true,
    reason: "draw-list-unsupported",
  });
  assert.deepEqual(events, [
    { from: "slim-flowchart", to: "full", reason: "runtime-fallback", error: runtimeError },
    { from: "slim-flowchart", to: "full", reason: "draw-list-unsupported" },
  ]);
});

test("slim drawListBinary routes host services and propagates missing full capability cleanly", async () => {
  const mdlb = new Uint8Array([0x4d, 0x44, 0x4c, 0x42]);
  const pack = { json: "{}", registrationName: "brand" };
  const measure = () => undefined;
  const freed = [];
  using fullWithServices = createSlimEngine({
    loadFull: () => ({
      RenderSession: class {
        constructor(packs) { this.packs = packs; }
        renderSvg = assert.fail;
        drawListBinaryWithTextMeasurer(source, json, callback) {
          assert.equal(source, flow);
          assert.equal(callback, measure);
          assert.equal(this.packs, JSON.stringify([pack]));
          assert.deepEqual(JSON.parse(json), { draw_list: { expand_markers: true } });
          return mdlb;
        }
        free() { freed.push(this.packs); }
      },
    }),
  });
  assert.deepEqual(await fullWithServices.drawListBinary(flow, {
    drawList: { expandMarkers: true },
    hostTextMeasurer: measure,
    iconPacks: [pack],
  }), {
    bytes: mdlb,
    tier: "full",
    upgraded: true,
    reason: "icon-packs",
  });
  assert.deepEqual(freed, [JSON.stringify([pack])]);

  const upgradeEvents = [];
  using fullMissingBinary = createSlimEngine({
    loadFlowchartSlim: () => ({ renderSvg: () => svg }),
    loadFull: () => ({ renderSvg: () => svg }),
    onUpgrade: event => upgradeEvents.push(event),
  });
  await assert.rejects(
    fullMissingBinary.drawListBinary(flow),
    error => error instanceof Error && error.code_name === "MERMAN_UNSUPPORTED_OPERATION" && error.capability_id === "draw-list",
  );
  assert.deepEqual(upgradeEvents, [{ from: "slim-flowchart", to: "full", reason: "draw-list-unsupported" }]);
});
