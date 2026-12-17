import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import test from 'node:test';
import { collectCase, loadMermaid, parseCli, validateCorpus } from './collect.mjs';

const corpus = JSON.parse(await readFile(new URL('./corpus.json', import.meta.url), 'utf8'));

test('CLI accepts either entry flag and defaults to summary-only SVG', () => {
  const args = ['--out', 'result.json', '--corpus', 'sample.json'];
  assert.deepEqual(parseCli([...args, '--mermaid', 'mermaid']), {
    module: 'mermaid', corpus: 'sample.json', out: 'result.json', includeSvg: false,
  });
  const explicit = parseCli([...args, '--mermaid-module', './dist/index.js', '--include-svg']);
  assert.equal(explicit.module, './dist/index.js');
  assert.equal(explicit.includeSvg, true);
  assert.throws(() => parseCli([]), /--out/);
  assert.throws(() => parseCli([...args, '--mermaid']), /argument/);
  assert.throws(() => parseCli([...args, '--unknown']), /unknown/i);
  assert.throws(() => parseCli([...args, '--mermaid', 'a', '--mermaid-module', 'b']), /Choose/);
});

test('corpus contains unique SVG-safe IDs, diagram source and optional site config', () => {
  validateCorpus(corpus);
  const item = { id: 'a', source: 'flowchart LR\nA' };
  assert.throws(() => validateCorpus([]), /non-empty/);
  assert.throws(() => validateCorpus([item, item]), /Duplicate/);
  for (const invalid of [null, { id: 'a' }, { ...item, id: 'a b' }, { ...item, source: 3 },
    { ...item, config: [] }, { ...item, config: null }, { ...item, extra: true }]) {
    assert.throws(() => validateCorpus([invalid]));
  }
});

const svg = '<svg viewBox="0 0 10 20"><style>g{fill:var(--mermaid-fill)}</style>' +
  '<marker id="a"/><path class="arrow marker" data-id="é" data-ast="n"/></svg>';

test('isolates cases and keeps author config, prepared model and SVG evidence distinct', async () => {
  const sites = [];
  function createMermaid() {
    return {
      initialize(config) { sites.push(config); },
      detectType: () => 'flowchart-v2',
      parse: async () => ({ config: { theme: 'classic' }, warnings: [{ code: 'AUTHOR' }] }),
      prepare: async (source, options) => ({
        config: { maxEdges: 5000 }, parse: { model: { source }, ast: {}, diagnostics: [] }, options,
      }),
      render: async (id, source, options) => ({ svg, warnings: [{ id, source, options }] }),
    };
  }
  const item = { id: 'demo', source: 'flowchart LR\nA', config: { securityLevel: 'stricter' } };
  const result = await collectCase(createMermaid, item);
  const full = await collectCase(createMermaid, { id: 'other', source: 'x' }, true);
  assert.deepEqual(sites, [{ securityLevel: 'stricter', deterministic: true }, { deterministic: true }]);
  assert.equal(result.detectType.value, 'flowchart-v2');
  assert.deepEqual(result.parse.value.config, { theme: 'classic' });
  assert.deepEqual(result.parse.warnings, [{ code: 'AUTHOR' }]);
  assert.deepEqual(result.prepare.value.config, { maxEdges: 5000 });
  assert.equal(result.prepare.value.parse.model.source, item.source);
  assert.deepEqual(result.prepare.value.options, { now: 0 });
  assert.deepEqual(result.render.warnings, [{ id: 'oracle-demo', source: item.source, options: { now: 0 } }]);
  const summary = result.render.value;
  assert.equal(summary.bytes, Buffer.byteLength(svg));
  assert.equal(summary.sha256, createHash('sha256').update(svg).digest('hex'));
  assert.equal(summary.viewBox, '0 0 10 20');
  for (const flag of ['hasStyle', 'hasMarkerTag', 'hasMarkerClass', 'hasDataId', 'hasDataAst', 'hasCssVars']) {
    assert.equal(summary[flag], true, flag);
  }
  assert.equal('svg' in summary, false);
  assert.equal(full.render.value.svg, svg);
});

test('sync and async errors retain coordinates and allow later stages to run', async () => {
  const error = Object.assign(new Error('missing target'), { code: 'SYNTAX', line: 2, column: 6 });
  const result = await collectCase(() => ({
    initialize() {},
    detectType() { throw new Error('unknown'); },
    async parse() { throw error; },
    async prepare() { return { config: {} }; },
    async render() { return { svg: '<svg style="fill:red"><g class="marker-end"/></svg>' }; },
  }), corpus[0]);
  assert.equal(result.detectType.error.line, null);
  assert.deepEqual(result.parse, {
    ok: false, value: null, warnings: [],
    error: { name: 'Error', code: 'SYNTAX', message: 'missing target', line: 2, column: 6 },
  });
  assert.equal(result.prepare.ok, true);
  assert.equal(result.render.value.hasStyle, false);
  assert.equal(result.render.value.hasMarkerClass, false);
  assert.equal(result.render.value.viewBox, null);
});

const live = process.env.MERMAID_V13_MODULE;
test('GA renders relative Gantt dates at the epoch', { skip: !live }, async () => {
  const { createMermaid, version } = await loadMermaid(live);
  assert.equal(version, '13.0.0');
  const gantt = corpus.find(item => item.id === 'gantt-relative');
  const result = await collectCase(createMermaid, gantt, true);
  assert.equal(result.render.ok, true, result.render.error?.message);
  assert.match(result.render.value.svg, /1970-01-0[12]/);
});
