import { createHash } from 'node:crypto';
import { existsSync } from 'node:fs';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { parseArgs } from 'node:util';

const here = dirname(fileURLToPath(import.meta.url));
const benchMermaid = join(here, '../../bench/node-reference/node_modules/mermaid');
const stages = ['detectType', 'parse', 'prepare', 'render'];

export function parseCli(args) {
  const { values } = parseArgs({
    args,
    options: {
      mermaid: { type: 'string' },
      'mermaid-module': { type: 'string' },
      corpus: { type: 'string' },
      out: { type: 'string' },
      'include-svg': { type: 'boolean', default: false },
    },
  });
  if (!values.out) throw new Error('Provide --out <json>');
  if (values.mermaid && values['mermaid-module']) {
    throw new Error('Choose one of --mermaid or --mermaid-module');
  }
  return {
    module: values.mermaid ?? values['mermaid-module'] ?? benchMermaid,
    corpus: values.corpus ?? join(here, 'corpus.json'),
    out: values.out,
    includeSvg: values['include-svg'],
  };
}

export function validateCorpus(cases) {
  if (!Array.isArray(cases) || !cases.length) throw new Error('Expected a non-empty array of cases');
  const ids = new Set();
  for (const [index, item] of cases.entries()) {
    if (typeof item?.id !== 'string' || !/^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(item.id)) {
      throw new Error('Invalid case ID at index ' + index);
    }
    if (ids.has(item.id)) throw new Error('Duplicate case ID: ' + item.id);
    ids.add(item.id);
    if (Object.keys(item).some(key => !['id', 'source', 'config'].includes(key))) {
      throw new Error('Unknown field in ' + item.id);
    }
    if (typeof item.source !== 'string' || !item.source.trim()) {
      throw new Error('Missing source in ' + item.id);
    }
    if ('config' in item && (!item.config || typeof item.config !== 'object' || Array.isArray(item.config))) {
      throw new Error('Expected a config object in ' + item.id);
    }
  }
  return cases;
}

export async function loadMermaid(specifier) {
  const require = createRequire(resolve('package.json'));
  const entry = require.resolve(existsSync(specifier) ? resolve(specifier) : specifier);
  // Resolve the package identity from the entry, even when another Mermaid is installed nearby.
  let directory = dirname(entry);
  while (!existsSync(join(directory, 'package.json'))) {
    if (directory === dirname(directory)) throw new Error('Missing Mermaid package.json');
    directory = dirname(directory);
  }
  const { name, version } = JSON.parse(await readFile(join(directory, 'package.json'), 'utf8'));
  if (name !== 'mermaid' || !version?.startsWith('13.')) {
    throw new Error(`Expected mermaid@13.x, found ${name}@${version}`);
  }
  const { createMermaid } = await import(pathToFileURL(entry).href);
  if (typeof createMermaid !== 'function') throw new Error('Missing createMermaid() export');
  return { version, createMermaid };
}

function summarizeSvg({ diagramType, width, height, svg }, includeSvg) {
  return {
    diagramType, width, height,
    bytes: Buffer.byteLength(svg),
    sha256: createHash('sha256').update(svg).digest('hex'),
    viewBox: svg.match(/<svg\b[^>]*\sviewBox=["']([^"']*)["']/)?.[1] ?? null,
    hasStyle: /<style[\s>]/.test(svg),
    hasMarkerTag: /<marker[\s>]/.test(svg),
    hasMarkerClass: /\sclass=["'](?:[^"']*\s)?marker(?:\s|["'])/.test(svg),
    hasDataId: /\sdata-id=/.test(svg),
    hasDataAst: /\sdata-ast=/.test(svg),
    hasCssVars: /--mermaid-/.test(svg),
    ...(includeSvg && { svg }),
  };
}

async function capture(run) {
  try {
    const result = await run();
    if (typeof result === 'string') return { ok: true, value: result, error: null, warnings: [] };
    const { warnings = [], ...value } = result;
    return { ok: true, value, error: null, warnings };
  } catch (cause) {
    const error = {
      name: cause?.name ?? 'Error',
      code: cause?.code ?? null,
      message: cause?.message ?? String(cause),
      line: cause?.line ?? null,
      column: cause?.column ?? null,
      ...(cause?.diagnostics && { diagnostics: cause.diagnostics }),
    };
    return { ok: false, value: null, error, warnings: cause?.warnings ?? [] };
  }
}

export async function collectCase(createMermaid, { id, source, config }, includeSvg = false) {
  const api = createMermaid();
  for (const stage of stages) {
    if (typeof api[stage] !== 'function') throw new Error('Missing Mermaid API: ' + stage);
  }
  api.initialize({ ...config, deterministic: true });
  const options = { now: 0 };
  const detectType = await capture(() => api.detectType(source));
  const parse = await capture(() => api.parse(source));
  const prepare = await capture(() => api.prepare(source, options));
  const render = await capture(() => api.render('oracle-' + id, source, options));
  if (render.ok) render.value = summarizeSvg(render.value, includeSvg);
  return { id, detectType, parse, prepare, render };
}

async function main() {
  const cli = parseCli(process.argv.slice(2));
  const corpus = validateCorpus(JSON.parse(await readFile(cli.corpus, 'utf8')));
  const { version, createMermaid } = await loadMermaid(cli.module);
  const cases = [];
  for (const item of corpus) {
    cases.push(await collectCase(createMermaid, item, cli.includeSvg));
  }
  const report = { version, deterministic: true, now: 0, timezone: 'UTC', cases };
  await mkdir(dirname(cli.out), { recursive: true });
  await writeFile(cli.out, JSON.stringify(report, null, 2) + '\n');
  const summary = stages.map(stage => {
    const successes = cases.filter(item => item[stage].ok).length;
    const warnings = cases.reduce((count, item) => count + item[stage].warnings.length, 0);
    return `${stage} ${successes}/${cases.length} ok (${warnings} warnings)`;
  });
  console.log([`mermaid@${version}`, ...summary].join(' | '));
}

if (process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url) {
  // Gantt evaluates calendar dates at local midnight.
  process.env.TZ = 'UTC';
  main().catch(error => {
    console.error(error.message);
    process.exitCode = 1;
  });
}
