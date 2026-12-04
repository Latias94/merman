# Merman Rust Examples

## Quick Start

Run the examples from the workspace root. This renders a flowchart with the default SVG pipeline.

```sh
cargo run -p merman --example render_svg > diagram.svg
```

[`render_svg.rs`](render_svg.rs) calls `Renderer::new().render_svg(source)`. To keep only Flowchart
and Dagre, run `cargo run -p merman --no-default-features --features diagram-flowchart,layout-dagre --example render_svg`.
The [Rust embedding guide](../../../docs/rendering/RUST_EMBEDDING.md) covers format selection,
shared renderer defaults, and per-operation configuration.

## SVG, Outlines, and Pipelines

| Goal | Example |
| --- | --- |
| Match a host's monospace text widths | [`render_svg_monospace.rs`](render_svg_monospace.rs) |
| Embed multiple diagrams with distinct SVG IDs | [`embed_multiple_svgs.rs`](embed_multiple_svgs.rs) |
| Render several diagrams into an output directory | [`render_many.rs`](render_many.rs) |
| Apply Mermaid configuration | [`configure_mermaid.rs`](configure_mermaid.rs) |
| Select a native preset or load a theme document | [`custom_diagram_theme.rs`](custom_diagram_theme.rs) |
| Share a resvg-safe pipeline and style Flowcharts only | [`custom_svg_pipeline.rs`](custom_svg_pipeline.rs) |
| Publish SVG whose viewers need no fonts | [`render_outlined_svg.rs`](render_outlined_svg.rs) |
| Share fonts between SVG layout and an external rasterizer | [Standalone resvg](standalone_resvg/src/main.rs) |

```sh
cargo run -p merman --example custom_svg_pipeline > consumer-safe.svg
cargo run -p merman --example custom_diagram_theme -- paper-cut > paper-cut.svg
cargo run -p merman --features outlined-svg,bundled-fonts --example render_outlined_svg > outlined.svg
```

`custom_svg_pipeline` registers a Flowchart-only CSS pass, selects source-text fallback for
unavailable native math, and changes the diagram ID on an individual request. `render_outlined_svg`
loads bundled Cousine fonts for layout and glyph outlining. See the
[SVG output guide](../../../docs/rendering/SVG_OUTPUT_PIPELINE.md) for viewer requirements and the
[standalone resvg recipe](../../../docs/rendering/RUST_EMBEDDING.md#match-standalone-svg-labels-to-resvg-fonts)
for running the separate consumer.

## Raster, PDF, DrawList, and Terminal

```sh
cargo run -p merman --features png,system-fonts --example render_png -- diagram.png
cargo run -p merman --features pdf,bundled-fonts --example render_pdf -- diagram.pdf
cargo run -p merman --features draw-list --example export_draw_list > draw-list.json
cargo run -p merman --features ascii --example render_terminal
cargo run -p merman --features ascii --example render_terminal -- --ascii
```

| Example | What to copy |
| --- | --- |
| [`render_png.rs`](render_png.rs) | Raster fit, scale, matte, and output writing |
| [`render_pdf.rs`](render_pdf.rs) | A fixed-size vector PDF page with bundled fonts |
| [`export_draw_list.rs`](export_draw_list.rs) | Bounded `DrawList` JSON for a custom painter |
| [`render_terminal.rs`](render_terminal.rs) | Unicode and ASCII output for terminals and logs |
| [`terminal_palette.rs`](terminal_palette.rs) | Explicit palette and color selection |
| [`render_agent_log.rs`](render_agent_log.rs) | Width-aware plain output and a structured report |

DrawList supports admitted Flowchart, Sequence, Class, State, and ER diagrams (including Dagre,
Shoal, and ELK layouts on Flowchart, and Dagre, Shoal, ELK, Grid, and Layered layouts on Class,
State, and ER). A custom painter shapes text using its own font stack; see the runnable zero-SVG
HTML5 Canvas 2D consumer in [`platforms/web/examples/draw-list-canvas.mjs`](../../../platforms/web/examples/draw-list-canvas.mjs)
([interactive page](../../../platforms/web/examples/draw-list-canvas.html)) and
[DrawList v1](../../../docs/rendering/SVG_OUTPUT_PIPELINE.md#native-drawlist-v1) for replay and
coordinate rules.

## Host Integration Recipes

| Goal | Example |
| --- | --- |
| Cancel a render through its operation control | [`render_cancellable.rs`](render_cancellable.rs) |
| Parse once and redraw at two layout widths | [`redraw_prepared.rs`](redraw_prepared.rs) |
| Inspect a canonical model without presentation | [`inspect_semantics.rs`](inspect_semantics.rs) |
| Project layout geometry to JSON | [`inspect_layout.rs`](inspect_layout.rs) |
| Fix the clock for repeatable Gantt output | [`deterministic_gantt.rs`](deterministic_gantt.rs) |

```sh
cargo run -p merman --example redraw_prepared
cargo run -p merman --no-default-features --features diagram-flowchart --example inspect_semantics
cargo run -p merman --features compat-json --example deterministic_gantt
cargo run -p merman --features ascii --example render_agent_log -- 80
```

See the [host resource guide](../../../docs/integrations/RESOURCE_POLICY.md) for limits and
cancellation and the [terminal guide](../../../docs/rendering/ascii/README.md) for display width
and color.

## Calibration & Profiling Tools

| Maintainer tool | Runbook |
| --- | --- |
| [`icon_registry_calibration.rs`](icon_registry_calibration.rs) | [Icon registry workloads](../../../docs/performance/ICON_REGISTRY_CALIBRATION_2026-08-04.md) |
| [`layout_work_calibration.rs`](layout_work_calibration.rs) | [Layout work calibration](../../../docs/performance/RUNBOOK.md#calibrate-a-layout-work-ceiling) |
| [`profile_render.rs`](profile_render.rs) | [Native profiling](../../../docs/performance/RUNBOOK.md#4-use-diagnostic-mode-for-triage) |
