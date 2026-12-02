const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const test = require('node:test');

test('math probes use Mermaid dependencies and preserve standalone hosts', (t) => {
  const workspace = fs.mkdtempSync(path.join(os.tmpdir(), 'merman-katex-resolution-'));
  t.after(() => {
    assert.equal(path.dirname(workspace), path.resolve(os.tmpdir()));
    assert.match(path.basename(workspace), /^merman-katex-resolution-/);
    fs.rmSync(workspace, { recursive: true, force: true });
  });
  function put(relative, source) {
    const file = path.join(workspace, relative);
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, source);
  }
  function render() {
    return JSON.parse(execFileSync(process.execPath, [
      path.join(__dirname, '../assets/katex_flowchart_probe.cjs'), 'render',
    ], {
      cwd: workspace,
      input: JSON.stringify({ text: '$$x$$', config: {} }),
      encoding: 'utf8',
      stdio: ['pipe', 'pipe', 'pipe'],
    })).html;
  }
  put('package.json', '{}');
  put('node_modules/katex/package.json', '{"main":"index.cjs"}');
  put('node_modules/katex/index.cjs', 'exports.renderToString = () => "host-math";');
  assert.match(render(), /host-math/);

  put('node_modules/mermaid/package.json', '{"main":"dist/mermaid.core.mjs"}');
  put('node_modules/mermaid/dist/mermaid.core.mjs', 'export default {};');
  assert.match(render(), /host-math/);

  put('node_modules/mermaid/node_modules/katex/package.json', '{"main":"index.cjs"}');
  put('node_modules/mermaid/node_modules/katex/index.cjs', 'exports.renderToString = () => "mermaid-math";');
  assert.match(render(), /mermaid-math/);
  assert.doesNotMatch(render(), /host-math/);

  put('node_modules/mermaid/package.json', '{"main":"missing-entry.mjs"}');
  assert.throws(render, /missing-entry\.mjs/);
});

test('math probes do not fall back to system desktop browsers unless explicitly opted in', async (t) => {
  const workspace = fs.mkdtempSync(path.join(os.tmpdir(), 'merman-katex-browser-policy-'));
  t.after(() => {
    fs.rmSync(workspace, { recursive: true, force: true });
  });
  fs.writeFileSync(path.join(workspace, 'package.json'), '{}');
  fs.mkdirSync(path.join(workspace, 'node_modules/katex'), { recursive: true });
  fs.writeFileSync(path.join(workspace, 'node_modules/katex/package.json'), '{"main":"index.cjs"}');
  fs.writeFileSync(path.join(workspace, 'node_modules/katex/index.cjs'), 'exports.renderToString = () => "";');

  const prevCwd = process.cwd();
  const probePath = path.join(__dirname, '../assets/katex_flowchart_probe.cjs');
  delete require.cache[require.resolve(probePath)];
  process.chdir(workspace);
  let probe;
  try {
    probe = require(probePath);
  } finally {
    process.chdir(prevCwd);
  }

  // Default: never enumerate system Chrome/Edge even if present on disk.
  assert.deepEqual(
    probe.browserExecutableCandidates({
      env: {},
      platform: 'darwin',
      existsSync: () => true,
    }),
    []
  );

  // Explicit opt-in via MERMAN_ALLOW_SYSTEM_BROWSER=1 enables system browser fallback.
  assert.deepEqual(
    probe.browserExecutableCandidates({
      env: { MERMAN_ALLOW_SYSTEM_BROWSER: '1' },
      platform: 'darwin',
      existsSync: () => true,
    }),
    [
      '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
      '/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge',
    ]
  );

  // Explicit PUPPETEER_EXECUTABLE_PATH uses only the configured path.
  assert.deepEqual(
    probe.browserExecutableCandidates({
      env: {
        PUPPETEER_EXECUTABLE_PATH: '/custom/chrome-headless-shell',
        MERMAN_ALLOW_SYSTEM_BROWSER: '1',
      },
      platform: 'darwin',
      existsSync: () => true,
    }),
    ['/custom/chrome-headless-shell']
  );

  // launchBrowser without opt-in only tries Puppeteer's bundled browser and never desktop Chrome/Edge.
  const defaultAttempts = [];
  await assert.rejects(
    () =>
      probe.launchBrowser(
        {
          async launch(options) {
            defaultAttempts.push(options.executablePath || null);
            throw new Error('bundled browser missing');
          },
        },
        { headless: 'shell' },
        { env: {}, platform: 'darwin', existsSync: () => true }
      ),
    /bundled browser missing/
  );
  assert.deepEqual(defaultAttempts, [null]);

  // launchBrowser with explicit PUPPETEER_EXECUTABLE_PATH launches only that executable.
  const configuredAttempts = [];
  const launched = await probe.launchBrowser(
    {
      async launch(options) {
        configuredAttempts.push(options.executablePath || null);
        return { ok: true };
      },
    },
    { headless: 'shell' },
    {
      env: { PUPPETEER_EXECUTABLE_PATH: '/custom/chrome-headless-shell' },
      platform: 'darwin',
      existsSync: (p) => p === '/custom/chrome-headless-shell',
    }
  );
  assert.deepEqual(launched, { ok: true });
  assert.deepEqual(configuredAttempts, ['/custom/chrome-headless-shell']);
});
