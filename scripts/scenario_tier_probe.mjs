// Run the exact browser WASM module in a fresh Node process or a reused RenderSession.
import { readFileSync } from 'node:fs';
import init, { RenderSession } from './merman_wasm.js';

const [, , operation, input, warmups, samples] = process.argv;
const source = readFileSync(input, 'utf8');
await init({ module_or_path: readFileSync(new URL('./merman_wasm_bg.wasm', import.meta.url)) });
const session = new RenderSession();
const diagramId = 'scenario-tier';
const options = JSON.stringify({ version: 4, svg: { profile: 'parity', diagram_id: diagramId } });
const render = operation === 'parity-svg'
  ? () => session.renderSvg(source, options)
  : () => session.renderSvgCompact(source, diagramId);

try {
  for (let i = 0; i < Number(warmups); i++) render();
  for (let i = 0; i < Number(samples); i++) {
    const start = process.hrtime.bigint();
    const svg = render();
    const elapsed = process.hrtime.bigint() - start;
    if (!svg.startsWith('<svg')) throw new Error('Expected an SVG document');
    process.stdout.write(`${elapsed} ${Buffer.byteLength(svg)}\n`);
  }
} finally {
  session.free();
}
