# Debug SVG Generation

Developer utilities for inspecting headless layout output and root `<svg>` viewport bounds during
parity and geometry debugging (current baseline: Mermaid `12.4.1`).

## Family debug SVGs (`xtask`)

Generate one or more debug SVGs under `target/debug-svgs/<diagram>/` using the parity-enabled
`xtask` runner:

```sh
# Single fixture
cargo run -p xtask --features render-parity -- gen-debug-svgs --diagram sequence --filter basic
cargo run -p xtask --features render-parity -- gen-debug-svgs --diagram state --filter <fixture_stem>

# All fixtures for a family
cargo run -p xtask --features render-parity -- gen-debug-svgs --diagram sequence
```

For direct headless layout examples (not Mermaid-parity Stage B SVG), run the matching example with
the diagram and layout features enabled:

```sh
cargo run -p merman-render --no-default-features --features diagram-flowchart,layout-dagre --example flowchart_debug_svg < fixtures/flowchart/basic.mmd > out.svg
cargo run -p merman-render --no-default-features --features diagram-class,layout-dagre --example class_debug_svg < fixtures/class/basic.mmd > out.svg
cargo run -p merman-render --no-default-features --features diagram-er,layout-dagre --example er_debug_svg < fixtures/er/basic.mmd > out.svg
```

### Visual conventions

- **Flowchart:** cluster boxes/titles (`data-diff`, `data-offset-y` metadata), node bounding boxes
  and IDs, edge polylines, and optional `clusterNode` origin markers.
- **Class:** dashed namespace boxes, entity boxes with header/field/method dividers, relationship
  polylines with cardinalities, and label boxes.
- **ER:** entity boxes with attribute row geometry, solid identifying and dashed non-identifying
  relationship polylines, and yellow relationship-label bounding boxes.
- **Sequence:** blue actor/helper node boxes and black message/lifeline polylines.
- **State:** runs the standing SVG render path rather than a separate debug renderer.

## Parity-root viewport debugging

When `compare-*-svgs --dom-mode parity-root` reports a root `<svg>` viewport delta (`viewBox` or
`style="max-width: ...px"`), inspect the contributing bounds with:

```sh
cargo run -p xtask --features render-parity -- compare-state-svgs --filter <fixture_stem> --check-dom --dom-mode parity-root
cargo run -p xtask --features render-parity -- debug-svg-bbox --svg <path-to-svg>
```
