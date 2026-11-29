# ADR-0081: Release Quality Gates (Parity Contract for Publishing)

## Status

Accepted; updated 2026-10-02 for the Mermaid 12.1 transition, ADR-0050, ADR-0062, ADR-0086,
ADR-0090, and ADR-0092. The admitted 12.0 evidence remains historical until the 12.1 gates pass.

## Context

`merman` is a 1:1 re-implementation of Mermaid with the selected upstream baseline recorded in
ADR-0090; the current unreleased 12.1 transition is evaluated under ADR-0092.
For publishing a stable crate release, we need a clear, automatable definition of “good enough”
parity that:

- is robust to unavoidable browser/layout float behavior (Mermaid renders in a browser pipeline)
- still catches real regressions in parsing, semantics, and SVG structure
- remains maintainable as coverage expands across diagrams and fixtures

In practice, byte-for-byte SVG XML parity is not a realistic contract early on, because upstream
SVGs encode:

- browser-derived `getBBox()` numbers and serialization quirks
- layout engine differences (e.g. third-party layout libraries and float rounding)
- randomly generated IDs inside embedded icon SVGs (Iconify)

## Decision

### Release gates (must pass for publishing)

For a release, we require:

- Unit/integration test suite:
  - `cargo nextest run`
- DOM parity checks (stable regression gates):
  - `cargo run -p xtask --features render-parity -- compare-all-svgs --check-dom --dom-mode parity --dom-decimals 3 --diagnostic-browser-text-layout`
  - `cargo run -p xtask --features render-parity -- compare-all-svgs --check-dom --dom-mode structure --dom-decimals 3 --diagnostic-browser-text-layout`
- Root viewport invariants and descendant parity:
  - `cargo run -p xtask --features render-parity -- compare-all-svgs --check-dom --dom-mode parity-root --dom-decimals 3 --diagnostic-browser-text-layout`

Notes:

- The canonical built-in measurement mode is deterministic. Comparison commands do not expose a
  single-value text-measurement selector, and no browser font table is embedded to make the local
  run imitate one baseline machine.
- `--diagnostic-browser-text-layout` consults
  `fixtures/_verification/browser-text-layout-residuals.json`. The catalog covers reviewed cases in
  Architecture, Class, Flowchart, Gantt, Journey, Sequence, Timeline, and Treemap where browser
  font measurement controls wrapping, route topology, inside/outside classification, or adaptive
  font size. A mismatch is diagnostic only when its exact fixture input, pinned upstream SVG,
  admitted comparison mode, three-decimal policy, and canonical deterministic local SVG signature
  match the receipt. That signature requires an `<svg>` document root, rejects processing
  instructions, and preserves namespace URIs, element order, text, stylesheet content, IDs,
  classes, and all non-path attributes; only numeric `path d` operands are quantized to three
  decimals to remove verified cross-architecture last-bit drift. A new node, class, id, text,
  stylesheet, namespace, path command, path coordinate at gate precision, unregistered fixture,
  changed digest, or stale receipt remains blocking.
  Rendering, DOM parsing, semantic-label evidence, operation provenance, and root viewport policy
  also remain blocking.
- `parity-root` invokes the root viewport contract for every fixture. The contract rejects an
  invalid root SVG, malformed or non-finite viewport geometry, non-positive dimensions, changed
  width/height strategy, changed non-numeric root style, and a changed `max-width`/`viewBox`
  relationship.
- A small exact set in `fixtures/_verification/deterministic-root-contracts.json` remains bound to
  the pinned input and upstream SVG hashes. Only roots proven independent of browser text
  measurement are eligible. These fixed-geometry roots are exact release evidence, not production
  overrides or family tolerances.

### Browser diagnostics and cropping

Browser-owned exact bbox values are diagnostic rather than routine acceptance policy. Scheduled and
release evidence records the fixed browser identity plus exact root and painted-content rectangles,
so browser or font movement stays attributable without becoming a committed tolerance catalog.

Cropping remains blocking through an independent browser-mounted oracle. It mounts the final SVG,
derives painted descendant rectangles from browser layout rather than production bounds, and
requires SVG, HTML, MathML, and `foreignObject` content to remain inside the final viewport. Its
single epsilon covers coordinate quantization only; it is never fixture- or family-specific.
The oracle runs after the blocking DOM and semantic gates. It removes SVG text, font-laid-out HTML
label paint, and RoughJS paths in a second capture so browser-owned paint remains diagnostic while
shapes, markers, images, and non-label `foreignObject` content remain structural. Structural
inheritance compares only the maximum outward paint depth on each root edge: a new edge or deeper
local edge blocks. Sparse paint is measured from the root boundary, and corner paint belongs to
every crossed edge. Capture-boundary evidence and marker paint whose capture reach cannot be
bounded always block. Bounded capture-limit inheritance requires the same reason, a no-larger
capture envelope, and no deeper geometry extent on any edge.

Exact root-paint residuals are stored in `fixtures/_verification/root-viewport-residuals.json`.
Each residual binds exact local and pinned-upstream SVG hashes, a closed reason, and a versioned
fingerprint of the live Chromium facts that determine containment. The original XYChart receipt
was retired after out-of-domain bars started clipping to the plot.
The fingerprint is semantic rather than pixel-perfect: it covers root size, audit/capture state,
sorted indeterminate reasons, and per-edge structural overflow depth. Receipt drift and unused
receipts fail the gate; the catalog cannot express a numeric or family tolerance.

### Strict mode is not a release gate

`--dom-mode strict` is intentionally not a publish gate.

Rationale:

- strict mode keeps more geometry and attribute detail (e.g. path `d`, transforms, and element text),
  which makes it a useful alignment tool, but it is expected to remain noisy until our layout and
  browser-adjacent behaviors converge.
- strict mode is best treated as a “parity KPI” (trendable mismatch counts) rather than a hard gate.

### Production fixture overrides are forbidden

Root viewports are computed from family-owned or emitted-content bounds through the shared Root
Viewport module. Fixture ids and complete label strings are verification inputs, never production
lookup keys. Browser-owned exact numeric movement remains diagnostic; it cannot become a production
lookup, fixture-specific tolerance, or family acceptance envelope. Deterministic root fixtures and
root policy remain exact under ADR-0050, while ADR-0062 continues to forbid fixture-derived
production behavior.

## Consequences

- Releases are gated on deterministic semantic/layout snapshots, blocking DOM parity except for
  exact reviewed browser-text-layout receipts, blocking root invariants and
  measurement-independent exact roots, and independent browser-mounted cropping containment. Exact
  browser-text and root-paint receipts remain visible in generated reports and CI log counts.
- “Strict SVG XML equality” is not promised for early releases; it remains an explicit future
  convergence goal.
- Exact browser bbox movement remains attributable diagnostic evidence and cannot alter production
  output or weaken the blocking root contract.
