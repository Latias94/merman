import assert from "node:assert/strict";
import { performance } from "node:perf_hooks";
import test from "node:test";

import { SUPPORTED_THEMES } from "@mermanjs/web";
import mermaid from "mermaid";
import { locateMermaidFrontmatter } from "./mermaid-frontmatter.ts";
import {
  buildMermaidConfig,
  buildMermaidSiteConfig,
  initializeReferenceMermaid,
  pendingMermanSitePaletteIssue,
} from "./mermaid-config.ts";
import { createMarkdownImageLink, createMermaidLiveEditorUrl } from "./mermaid-live.ts";

test("Mermaid config accepts every canonical target theme", () => {
  for (const theme of SUPPORTED_THEMES) {
    assert.equal(buildMermaidConfig("{}", theme).theme, theme);
    assert.equal(buildMermaidSiteConfig("{}", theme).theme, theme);
  }
});

test("automatic appearance omits theme while explicit default is preserved", () => {
  for (const build of [buildMermaidConfig, buildMermaidSiteConfig]) {
    assert.deepEqual(build("{}", "auto"), {});
    assert.deepEqual(build("{}", "default"), { theme: "default" });
    assert.deepEqual(build('{"theme":"forest"}', "auto"), { theme: "forest" });
    assert.equal(build('{"theme":"dark"}', "redux-color").theme, "dark");
  }
});

test("site config keeps editor behavior and applies the UI font as a fallback", () => {
  const config = buildMermaidSiteConfig(JSON.stringify({
    fontFamily: "Authored Font", themeVariables: { primaryColor: "#123456" },
    layout: "dagre", flowchart: { htmlLabels: false, curve: "linear" },
  }), "dark", { diagramFont: "arial" });
  assert.deepEqual(config, {
    theme: "dark", fontFamily: "Authored Font",
    themeVariables: { primaryColor: "#123456", fontFamily: "Authored Font" },
    layout: "dagre", flowchart: { htmlLabels: false, curve: "linear" },
  });
  assert.equal(Object.isFrozen(config), true);
  assert.equal(Object.isFrozen(config.flowchart), true);
  assert.equal(Object.isFrozen(config.themeVariables), true);
  assert.deepEqual(buildMermaidSiteConfig("{}", "auto", { diagramFont: "inherit" }), {});
});

test("invalid editor themes and JSON null fall back to the selected Mermaid theme", () => {
  for (const theme of ["unknown", null, false, 0, "constructor", "auto"]) {
    const configJson = JSON.stringify({ theme });
    assert.deepEqual(buildMermaidSiteConfig(configJson, "dark"), { theme: "dark" });
    assert.deepEqual(buildMermaidSiteConfig(configJson, "auto"), {});
  }
});

test("the string sentinel survives as a site theme with the default palette", () => {
  for (const theme of ["auto", "default", "dark"]) {
    const config = buildMermaidSiteConfig('{"theme":"null"}', theme);
    assert.deepEqual(config, { theme: "null" });
    const issue = pendingMermanSitePaletteIssue(config, theme);
    if (theme === "dark") assert.match(issue ?? "", /site_config\.theme "null".*"dark" palette/);
    else assert.equal(issue, null);
  }
  const scoped = buildMermaidSiteConfig('{"flowchart":{"theme":"null"}}', "dark");
  assert.deepEqual(scoped, { theme: "dark", flowchart: { theme: "null" } });
  assert.equal(pendingMermanSitePaletteIssue(scoped, "dark"), null);
});

test("operation builders reject editor values that would change host processing", () => {
  for (const build of [buildMermaidSiteConfig, (json: string, theme: string) => initializeReferenceMermaid(mermaid, json, theme)]) {
    assert.throws(() => build('{"secure":[]}', "auto"), /site_config\.secure/);
    assert.throws(() => build('{"startOnLoad":true}', "auto"), /site_config\.startOnLoad/);
    assert.throws(() => build('{"max_text_size":1}', "auto"), /site_config\.max_text_size/);
    assert.throws(() => build('{"flowchart":{"themeCSS":".node {}"}}', "auto"), /site_config\.flowchart\.themeCSS/);
    assert.throws(() => build('{"flowchart":{"__proto__":{}}}', "auto"), /site_config\.flowchart\.__proto__/);
  }
  assert.throws(() => buildMermaidSiteConfig('{"fontSize":1e400}', "auto"), /finite number/);
});

test("site config admits literal dictionary keys while still rejecting prototype pollution and non-dictionary host keys", () => {
  const config = buildMermaidSiteConfig(JSON.stringify({
    treeView: {
      filenameIcons: { "__init__.py": "mdi:language-python", secure: "mdi:lock" },
      extensionIcons: { __py: "mdi:language-python", themeCSS: "mdi:code-braces" },
    },
    sankey: {
      nodeColors: { secure: "#112233", __total__: "#445566" },
    },
    grid: {
      placements: {
        secure: { row: 1, column: 2 },
        __node: { row: 2, column: 1 },
      },
    },
  }), "auto");

  assert.deepEqual(config, {
    treeView: {
      filenameIcons: { "__init__.py": "mdi:language-python", secure: "mdi:lock" },
      extensionIcons: { __py: "mdi:language-python", themeCSS: "mdi:code-braces" },
    },
    sankey: {
      nodeColors: { secure: "#112233", __total__: "#445566" },
    },
    grid: {
      placements: {
        secure: { row: 1, column: 2 },
        __node: { row: 2, column: 1 },
      },
    },
  });

  const treeView = config.treeView as Record<string, unknown>;
  const sankey = config.sankey as Record<string, unknown>;
  const grid = config.grid as Record<string, Record<string, unknown>>;
  assert.equal(Object.isFrozen(config), true);
  assert.equal(Object.isFrozen(treeView), true);
  assert.equal(Object.isFrozen(treeView.filenameIcons), true);
  assert.equal(Object.isFrozen(treeView.extensionIcons), true);
  assert.equal(Object.isFrozen(sankey), true);
  assert.equal(Object.isFrozen(sankey.nodeColors), true);
  assert.equal(Object.isFrozen(grid), true);
  assert.equal(Object.isFrozen(grid.placements), true);
  assert.equal(Object.isFrozen(grid.placements.secure), true);

  for (const key of ["__proto__", "constructor", "prototype"]) {
    assert.throws(
      () => buildMermaidSiteConfig(`{"treeView":{"filenameIcons":{${JSON.stringify(key)}:"mdi:bug"}}}`, "auto"),
      new RegExp(`site_config\\.treeView\\.filenameIcons\\.${key}`),
    );
    assert.throws(
      () => buildMermaidSiteConfig(`{"sankey":{"nodeColors":{${JSON.stringify(key)}:"#112233"}}}`, "auto"),
      new RegExp(`site_config\\.sankey\\.nodeColors\\.${key}`),
    );
    assert.throws(
      () => buildMermaidSiteConfig(`{"grid":{"placements":{"A":{${JSON.stringify(key)}:{}}}}}`, "auto"),
      new RegExp(`site_config\\.grid\\.placements\\.A\\.${key}`),
    );
  }

  assert.throws(
    () => buildMermaidSiteConfig('{"sankey":{"nodeColors":{"secure":1e400}}}', "auto"),
    /finite number/,
  );
  assert.throws(
    () => buildMermaidSiteConfig('{"treeView":{"themeCSS":".node {}"}}', "auto"),
    /site_config\.treeView\.themeCSS/,
  );
  assert.throws(
    () => buildMermaidSiteConfig('{"grid":{"placements":{"secure":{"themeCSS":".node {}"}}}}', "auto"),
    /site_config\.grid\.placements\.secure\.themeCSS/,
  );
  assert.throws(
    () => buildMermaidSiteConfig('{"sankey.nodeColors":{"secure":"#112233"}}', "auto"),
    /site_config\.sankey\.nodeColors\.secure/,
  );
});

test("reference host admission rejects unsupported values before changing the Mermaid instance", () => {
  initializeReferenceMermaid(mermaid, '{"theme":"dark"}', "auto");
  const before = mermaid.mermaidAPI.getSiteConfig();
  for (const [json, path] of [
    ['"securityLevel":"sandbox"', "securityLevel"],
    ['"dompurifyConfig":{}', "dompurifyConfig"],
    ['"suppressErrorRendering":true', "suppressErrorRendering"],
    ['"themeCSS":".a { color: red; }"', "themeCSS"],
    ['"sankey":{"linkColor":"source"}', "sankey"],
    ['"flowchart":{"constructor":{"prototype":{}}}', "flowchart.constructor"],
    ['"flowchart":{"htmlLabels":{}}', "flowchart.htmlLabels"],
    ['"layout":"unregistered"', "layout"],
    ['"fontFamily":"Arial; color: red"', "fontFamily"],
    ['"fontFamily":"var(--font)"', "fontFamily"],
    ['"themeVariables":{"fontFamily":["Arial"]}', "themeVariables.fontFamily"],
    ['"themeVariables":{"primaryColor":"var(--color)"}', "themeVariables.primaryColor"],
    ['"themeVariables":{"extraOption":false}', "themeVariables.extraOption"],
  ]) {
    assert.throws(() => initializeReferenceMermaid(mermaid, `{"theme":"forest",${json}}`, "auto"),
      (error) => error instanceof Error && error.message.startsWith(`site_config.${path} `));
    assert.deepEqual(mermaid.mermaidAPI.getSiteConfig(), before);
  }
});

test("Mermaid reference initializes editor settings below frontmatter and the authored init", async () => {
  const diagram = "flowchart LR";
  const frontmatter = "---\r\nconfig: {theme: forest, fontFamily: Cambria}\r\n---\r\n";
  const directive = '\r\n%%{init: {"theme":"neutral","fontFamily":"Courier New"}}%%';
  const configJson = '{"theme":"dark","fontFamily":"Georgia","layout":"dagre","htmlLabels":false,"themeVariables":{"primaryColor":"#123456"},"flowchart":{"curve":"linear"}}';
  for (const [source, theme, font, authoredTheme] of [
    [diagram, "dark", "Georgia", undefined],
    [frontmatter + diagram, "forest", "Cambria", "forest"],
    [frontmatter + diagram + directive, "neutral", "Courier New", "neutral"],
  ] as const) {
    assert.equal(initializeReferenceMermaid(mermaid, configJson, "default", { diagramFont: "arial" }), "dark");
    const site = mermaid.mermaidAPI.getSiteConfig();
    assert.equal(site.theme, "dark");
    assert.equal(site.startOnLoad, false);
    assert.equal(site.securityLevel, "loose");
    const parsing = mermaid.mermaidAPI.parse(source);
    const effective = mermaid.mermaidAPI.getConfig();
    const parsed = await parsing;
    assert.ok(parsed);
    assert.equal(effective.theme, theme);
    assert.equal(effective.fontFamily, font);
    assert.equal(effective.layout, "dagre");
    assert.equal(effective.htmlLabels, false);
    assert.equal(effective.flowchart?.curve, "linear");
    assert.equal(effective.themeVariables.primaryColor, "#123456");
    assert.equal(parsed.config?.theme, authoredTheme);
  }
});

test("Mermaid Live and Mermaid.ink export the original source and a separate config", () => {
  const source = '\uFEFF---\r\ntitle: 雪😀\r\n---\r\nflowchart LR\r\n%%{init: {"theme":"dark"}}%%';
  const configJson = '{"theme":"null","flowchart":{"htmlLabels":false}}';
  const liveUrl = createMermaidLiveEditorUrl(source, "dark", configJson);
  const serialized = new URL(liveUrl).hash.slice(1);
  assert.match(serialized, /^base64:/);
  const state = JSON.parse(Buffer.from(serialized.slice("base64:".length), "base64url").toString("utf8"));
  assert.deepEqual(Buffer.from(state.code, "utf8"), Buffer.from(source, "utf8"));
  assert.deepEqual(JSON.parse(state.mermaid), JSON.parse(configJson));
  assert.equal(createMarkdownImageLink(source, "dark", configJson),
    `[![](https://mermaid.ink/img/${serialized}?type=png)](${liveUrl})`);
});

// Mermaid's published regex is a bounded oracle after normalizing CRLF.
const publishedFrontmatter = new RegExp(String.raw`^([^\S\n\r]*)-{3}\s*[\n\r](.*?)[\n\r]\1-{3}\s*[\n\r]+`, "ds");

function assertFrontmatterMatchesPublished(source: string): void {
  const rawOffsets = [0];
  const normalized = source.replace(/\r\n|[\s\S]/g, (unit, offset: number) => {
    rawOffsets.push(offset + unit.length);
    return unit === "\r\n" ? "\n" : unit;
  });
  const expected = publishedFrontmatter.exec(normalized);
  const actual = locateMermaidFrontmatter(source);
  if (!expected) {
    assert.equal(actual, undefined, JSON.stringify(source));
    return;
  }
  const bodyIndices = expected.indices?.[2];
  assert.ok(bodyIndices);
  const [bodyStart, bodyEnd] = bodyIndices;
  assert.deepEqual(actual, {
    indent: expected[1],
    bodyStart: rawOffsets[bodyStart],
    bodyEnd: rawOffsets[bodyEnd],
    end: rawOffsets[expected[0].length],
  }, JSON.stringify(source));
}

test("frontmatter boundaries retain Mermaid 12.1 greedy whitespace and UTF-16 semantics", () => {
  for (const source of [
    "---\ntitle: Hello\n---\nflowchart TD\nA-->B",
    "---\n\n---\ntitle: Hello\n---\nflowchart TD\nA-->B",
    "---\n\n---\n\nMORE\n---\n",
    "---\r\n\r\n---\n\r\nMORE\r\n---\r\n",
    "---\r\r\ntitle: Demo\r\n---\r\r\nflowchart TD",
    "---\n\n\n---\nflowchart TD\n",
    "---   \ntitle: 😀\n---   \n\n \nflowchart TD\n",
    "---\rtitle: Bare CR\r---\rflowchart TD\rA-->B",
    "\t---\r\n\ttitle: Tab\r\n\t---\r\nflowchart TD\n",
    "\u00a0\u2003---\n\u00a0\u2003title: Unicode\n\u00a0\u2003---\nflowchart TD",
    "\ufeff---\ntitle: BOM indent\n\ufeff---\nflowchart TD",
    "---\u2028\ntitle: Separator\n---\u2029\nflowchart TD",
    "---\ntitle: |\n  ---\n  a scalar\n---\nflowchart TD",
    "---\ntitle: no newline after close\n---",
    "---\ntitle: unterminated\nflowchart TD",
    "  ---\ntitle: different indent\n---\nflowchart TD",
    "----\ntitle: four dashes\n----\nflowchart TD",
    "\u0085---\ntitle: non-JavaScript whitespace\n\u0085---\nflowchart TD",
    "---", "---\n", "", "\n\n\n", "flowchart TD\nA-->B",
  ]) {
    assertFrontmatterMatchesPublished(source);
  }
});

test("frontmatter distinguishes adjacent fences from a blank body", () => {
  for (const newline of ["\n", "\r\n", "\r"]) {
    const adjacent = `---${newline}---${newline}`;
    assert.equal(locateMermaidFrontmatter(adjacent), undefined, JSON.stringify(adjacent));

    const blank = `---${newline}${newline}---${newline}`;
    const bodyStart = 3 + newline.length;
    assert.deepEqual(locateMermaidFrontmatter(blank), {
      indent: "",
      bodyStart,
      bodyEnd: bodyStart,
      end: blank.length,
    }, JSON.stringify(blank));
  }
});

test("frontmatter returns original UTF-16 boundaries before a full closing line break", () => {
  for (const newline of ["\n", "\r\n"]) {
    const opening = ` \t---${newline}`;
    const body = ` \ttitle: 雪😀${newline} \tconfig: {}`;
    const closing = `${newline} \t---${newline} \t${newline}`;
    const source = `${opening}${body}${closing}  flowchart TD`;
    const bodyEnd = opening.length + body.length;
    assert.deepEqual(locateMermaidFrontmatter(source), {
      indent: " \t",
      bodyStart: opening.length,
      bodyEnd,
      end: bodyEnd + closing.length,
    });
  }
});

test("frontmatter boundaries agree with the published contract on mixed fences and whitespace", () => {
  let seed = 0x2f6e2b1;
  const pieces = ["---", "----", "\n", "\r\n", "\r", " ", "\t", "\u00a0", "\u2003", "\u2028", "a", "😀", "title: x", ""];
  for (let sample = 0; sample < 3_000; sample++) {
    let source = "";
    for (let part = 0; part < 12; part++) {
      seed = (Math.imul(seed, 1103515245) + 12345) & 0x7fffffff;
      source += pieces[seed % pieces.length];
    }
    assertFrontmatterMatchesPublished(source);
  }
});

test("frontmatter locator scans a whitespace-heavy unterminated block without backtracking", () => {
  const source = "---\n" + " \n".repeat(16_000);
  const startedAt = performance.now();
  assert.equal(locateMermaidFrontmatter(source), undefined);
  assert.ok(performance.now() - startedAt < 500, "frontmatter location must not rescan unmatched suffixes");
});
