# Mermaid 13 differential oracle

Run the public JavaScript API of [`mermaid@13.0.0`](ORACLE_LOCK.json) in Node 20+ to
compare Merman's input semantics with GA. The collector uses Node built-ins and a supplied
Mermaid installation. It needs no DOM, Puppeteer or DOMPurify. The
[standing reference bundle](../MERMAID_REFERENCE_BUNDLE.json) owns Mermaid 12.4.1 SVG parity.

## Run from the repository root

Point either `--mermaid` or `--mermaid-module` at an installed entry, package directory or
resolvable package name. The default corpus lives beside the script. Explicit paths resolve
from the working directory.

```sh
node tools/upstreams/mermaid-v13-oracle/collect.mjs --mermaid-module ./node_modules/mermaid/dist/index.js --out .tmp/oracle.json
node --test tools/upstreams/mermaid-v13-oracle/collect.test.mjs
```

Alternatively, install GA locally in the benchmark reference workspace. The default module
path points there. Check the reported version against the lock, since a benchmark checkout
can pin a prerelease. The collector accepts 13.x for comparisons and reports the installed
package version. The lock records the reviewed GA source and tarball integrity.

```sh
npm install --prefix tools/bench/node-reference --no-save --package-lock=false --ignore-scripts mermaid@13.0.0
node tools/upstreams/mermaid-v13-oracle/collect.mjs --mermaid tools/bench/node-reference/node_modules/mermaid/dist/index.js --corpus tools/upstreams/mermaid-v13-oracle/corpus.json --out .tmp/oracle.json
```

Set `MERMAID_V13_MODULE` to the GA entry to include the live Gantt test. Keep reports local.
Add `--include-svg` for the full SVG strings when inspecting a specific difference.

## Read a report

[corpus.json](corpus.json) is an ordered array of unique lowercase hyphenated `id` values,
diagram `source` strings and optional site `config` objects. Each case gets a fresh
`createMermaid()` instance initialized with `deterministic: true` for table measurement.
GA takes an instant (number or Date) in RenderOptions. Both `prepare` and `render` receive
`now: 0`, the value of a fixed `now: () => 0` clock. The CLI sets UTC because Gantt uses
local calendar dates. Its time-only start and dependent task exercise that clock.

The report contains `version`, `deterministic`, `now`, `timezone` and ordered `cases`.
Each case records its `id` and four independent calls with `{ ok, value, error, warnings }`.
Each call receives the original source even if an earlier stage failed.

| Call | Successful value |
| --- | --- |
| `detectType` | Upstream detector ID, including distinct JSON and YAML spellings. |
| `parse` | `diagramType` and admitted author `config`. Its warnings explain ignored keys and malformed directives. |
| `prepare` | `diagramType`, resolved `config` with defaults and site policy, and the plugin's `parse` result including model, AST, diagnostics and symbols. |
| `render` | `diagramType`, `width`, `height`, UTF-8 `bytes`, `sha256`, `viewBox`, `hasStyle`, `hasMarkerTag`, `hasMarkerClass`, `hasDataId`, `hasDataAst`, `hasCssVars` and optionally `svg`. |

Compare `parse` with `prepare` to distinguish an authored key from an inherited default.
For example, the stricter link case sets site policy while the author config stays empty.
Render uses `oracle-<id>`. Its flags distinguish a style element from inline attributes,
a marker element from a `marker` class, and detect `--mermaid-*` variables.

Success sets `error` to null. Failure sets `value` to null and records `name`, `code`,
`message`, `line`, `column` (null when unavailable) and any upstream `diagnostics`.
The CLI counts successes and warnings per stage. Diagram errors are observations, including
the empty body at EOF, YAML anchor, RGB style and two syntax probes. Invalid arguments,
corpus, installation or report writes fail the command.
