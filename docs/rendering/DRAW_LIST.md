# Native Compact SVG and DrawList v1

Merman's compact paint pipeline projects admitted diagrams into a shared, renderer-neutral
intermediate scene (`PaintScene`) before emitting either **NativeCompact SVG** or an owned
**DrawList v1** (`schemaVersion: 1`). Hosts that paint diagrams with a native 2D graphics engine
(Skia, Canvas, Core Graphics, Direct2D, GPUI, Flutter `CustomPainter`, HTML5 Canvas) can consume
`DrawList` directly without parsing SVG or CSS.

Both outputs share the same solved geometry, resolved paint colors, painter order, and fail-closed
admission boundary across all **35/35** logical diagram families. Unsupported looks, HTML/Markdown
labels, or unrepresentable effects (or uncompiled family features) return an explicit error rather
than silently downgrading to partial output.

## Supported families and admission rules

| Family | Admitted constructs | Admitted layouts | Explicit rejections (use `MermaidV12Parity`) |
| --- | --- | --- | --- |
| `flowchart` | 58 crisp, asset-free shapes (including all 9 glyphless BPMN subkinds, text-only/label-less nodes, open braces, multipart shapes), expanded and collapsed subgraphs, plain wrapped labels, literal edge labels, normal/dotted/thick shafts with no/end/both point arrowheads, Theme v2 arrow styles and hard shadows, click/tooltip metadata, native RaTeX math vectors (`math` feature). | Dagre (`flowchart.curve: linear`), ELK (`rounded`, `elk.lineHops: false`), Shoal (`linear`, `basis`, `rounded`, surface contrast cutouts). | Hand-drawn/Neo looks, `htmlLabels: true` or Markdown labels, external assets, BPMN glyphs, relative CSS corner radii, layout-only Ellipse, empty Dagre subgraphs, authored subgraph styles, route-overlap title halos, blurred elevations, textured canvases, non-solid Theme v2 fills on subgraphs/emphasis shapes. |
| `sequence` | Classic rectangular participants, plain notes, activation bars, straight and curved/right-angle self-messages (filled, bidirectional, headless), `loop`/`alt`/`else`/`opt`/`par`/`and`/`critical`/`option`/`break` frames, `rect` blocks (`none` or resolved color), plain titles, `autonumber` badges, Theme v2 hard shadows, native RaTeX math vectors (`math` feature). | Sequence layout. | Hand-drawn/Neo looks, non-classic actor shapes, central signal decorations, unsupported endpoints, HTML/Markdown labels, blurred elevations, textured canvases. |
| `class` | Class boxes (annotations, titles, dividers, attributes, methods, lollipops), namespaces, notes, plain titles, UML relation markers (extension, composition, aggregation, dependency, lollipop), edge and terminal cardinality labels, Theme v2 hard shadows, click/tooltip metadata. | Dagre, ELK, Shoal, Grid, Layered. | Hand-drawn/Neo looks, HTML/Markdown/math labels, authored CSS, blurred elevations, textured canvases. |
| `state` | Simple and composite states, concurrent region dividers, start/end/fork/join/choice pseudostates, notes, plain titles, transition paths and labels, Theme v2 hard shadows. | Dagre, ELK, Shoal, Grid, Layered. | Hand-drawn/Neo looks, HTML/Markdown/math labels, authored CSS, blurred elevations, textured canvases. |
| `er` | Entity boxes, 4-column attribute tables, swimlanes/subgraphs, relationship paths and labels, crow's-foot cardinality markers (including compound markers and circular cutouts for zero-cardinality rings on transparent canvases), Theme v2 hard shadows. | Dagre, ELK, Shoal, Grid, Layered. | Hand-drawn/Neo looks, HTML/Markdown/math labels, authored CSS, gradient/textured/blurred materials. |
| `kanban` | Columns, cards, plain and wrapped labels, assignees, priority accents, ticket links, Theme v2 solid palettes. | Native board layout with optional `FitWidth` column wrapping. | Rich HTML or Markdown labels, icons, elevation effects. |
| `packet` | Bitfield cells, ascending or descending bit indices, field labels, titles, Theme v2 solid palettes. | Native packet layout with optional `FitWidth` bit-width adaptation. | Unresolved CSS paints or font sizes. |
| `quadrantChart` | Quadrants, borders, scatter points and labels, rotated axis labels, titles, Theme v2 solid palettes. | Native chart layout. | Non-finite point geometry, unresolved CSS paints. |
| `xychart` | Chart background, bars, line series, axes and ticks, gridlines, legend, titles, outside bar labels, Theme v2 solid palettes. | Native chart layout. | Pattern-encoded bars, bar elevation effects, unresolved CSS paints. |
| `pie` | Pie and donut slices, percentage labels, legend swatches and labels, titles, Theme v2 solid palettes. | Native chart layout. | Non-classic looks, authored CSS, unresolved CSS paints or host-dependent font sizes. |
| `radar` | Concentric polygon/circle graticules, radial axes, curved/linear series polygons, legends, titles, Theme v2 solid palettes. | Native chart layout. | Non-classic looks, authored CSS, unresolved CSS paints or host-dependent font sizes. |
| `railroad` | Terminals, nonterminals, sequences, choices, optional/repeat branches, comments, diagrams with native rounded strokes, Theme v2 solid palettes. | Native railroad layout. | Non-classic looks, authored CSS, unresolved CSS paints or host-dependent font sizes. |
| `treeView` | Hierarchical branches, connecting elbow edges, node labels, titles, Theme v2 solid palettes. | Native tree layout. | Non-classic looks, icons, authored CSS, unresolved CSS paints or host-dependent font sizes. |
| `treemap` | Nested section headers, proportional leaf tiles, formatted numeric values, titles, Theme v2 solid palettes. | Native treemap layout. | Non-classic looks, authored CSS, unresolved CSS paints, `rem`/root-relative font sizes. |
| `gantt` | Section bands, grid ticks (top/bottom axis), task bars (`done`, `active`, `crit`), diamonds/milestones, vertical markers, `todayMarker`, titles, Theme v2 solid palettes. | Native Gantt layout. | Non-classic looks, click links, unsupported `todayMarker` CSS declarations, authored CSS, host-dependent font sizes. |
| `timeline` | Horizontal section headers, period nodes, stacked event cards with depth shading, titles, Theme v2 solid palettes. | Native timeline layout. | Non-classic looks, translucent event fills with CSS filters, authored CSS, host-dependent font sizes. |
| `gitGraph` | `LR`/`TB`/`BT` branch lanes, commits (`NORMAL`, `HIGHLIGHT`, `REVERSE`), merges, cherry-picks, rotated commit labels, tags, parallel commits, titles, Theme v2 solid palettes. | Native GitGraph layout. | Non-classic looks, commit IDs colliding with built-in CSS classes, authored CSS, host-dependent font sizes. |
| `agentflow` | Agentflow flows, connectors, crisp asset-free shapes, expanded/collapsed containers, resolved node styles, plain wrapped labels, literal edge labels, Theme v2 arrow styles and hard shadows, click/tooltip interaction metadata in `DrawList` (requires `look: classic` / `agentflow.look: classic`, since Mermaid defaults Agentflow to `look: neo`; `Auto` projects classic defaults when unowned). | Dagre (`flowchart.curve: linear`), ELK (straight painted routes with `rounded` and `elk.lineHops: false`), Shoal (`linear`, `basis`, `rounded`, surface contrast cutouts). | Hand-drawn/Neo looks (including explicit `agentflow.look: neo`), `htmlLabels: true` or Markdown labels, click/tooltip nodes in explicit `NativeCompact` SVG, non-straight ELK routes or cluster-endpoint routes, Shoal route-overlap cluster title halos, external assets, authored subgraph styles, blurred elevations, textured canvases. |
| `journey` | Sections, task cards (including independent per-axis corner clamping), actor legend, avatar dots (with per-actor tooltip metadata in `DrawList`), satisfaction score faces, axis baseline, titles, Theme v2 solid palettes. | Native journey layout. | Non-classic looks, HTML markup labels (including tags spanning `<br>`), CSS Color 4 slash-percentage alpha `titleColor`, authored CSS, effective host-dependent font sizes. |
| `c4` | `C4Context`, `C4Container`, `C4Component`, `C4Dynamic`, `C4Deployment` shapes (persons, systems, databases, queues, framed/external shapes), nested boundaries, `Rel`/`BiRel` connectors and markers (including Shoal rounded/cubic/polyline routes, contrast outlines, cased markers, caption/struck-title cutouts via `WindowedPath`, `MeasuredTitle`, and `viewport_padding`), element/relation style overrides, titles, Theme v2 solid palettes (including `c4-beta` syntax). | Classic C4 grid layout and Shoal card grid layout. | Non-classic looks, hand-drawn Shoal routes, stroked relation labels or opaque `TransparentCanvasCaption` backplates, external sprites/images, navigation links, Theme v2 elevation/gradient canvas, authored CSS, effective host-dependent (`rem`, root `%`, viewport-relative) font sizes. |
| `swimlane` | Flowchart-backed and grid swimlane lanes, headers, nodes, crisp paths, plain wrapped labels, titles, Theme v2 solid palettes. | Native swimlane grid, Dagre, ELK, Shoal. | Hand-drawn/Neo looks, HTML/Markdown labels, authored CSS, blurred elevations, textured canvases. |
| `block` | Block grid cells, nested composite blocks, orthogonal/arrow connectors, shapes, plain labels, Theme v2 solid palettes. | Native block layout, Shoal. | Non-classic looks, HTML/Markdown labels, authored CSS, unresolved CSS paints or host-dependent font sizes. |
| `mindmap` | Root/branch nodes, crisp shapes, edge curves, plain wrapped labels, Theme v2 solid palettes. | Native mindmap layout (`tidy-tree`) and opt-in Shoal (`layout: shoal`). | Non-classic looks, `cose-bilkent`/`dagre`/`elk`/`grid`/`layered` backends, icons, HTML/Markdown labels, authored CSS, unresolved CSS paints. |
| `architecture` | Groups, services, junctions, edges, crisp container frames, plain labels, titles, Theme v2 solid palettes. | Shoal (`layout-shoal-flat`). | Non-classic looks, external icons, HTML labels, authored CSS, blurred elevations, textured canvases. |
| `requirement` | Requirement and element boxes, compartments, stereo/risk/verify tags, relationship edges and markers, Theme v2 solid palettes. | Dagre, ELK, Shoal, Grid, Layered. | Non-classic looks, HTML/Markdown labels, authored CSS, blurred elevations, textured canvases. |
| `usecase` | Actors, use-case ellipses/boxes, system boundaries, edges and markers, plain labels (requires `look: classic` / `theme: default` in strict mode; `Auto` projects both when unowned). | Dagre, ELK, Shoal, Grid, Layered. | Non-classic looks, HTML/Markdown labels, authored CSS, blurred elevations, textured canvases. |
| `json` | Layered container and scalar-row boxes for `json`, `json-beta`, `yaml`, `yaml-beta`, collapse badges, hex color swatches, validated `classDef`/`class`/`style`, connecting edges, raw literal text. | Native layered JSON/YAML layout. | Non-classic looks, authored CSS, unresolved CSS paints or non-finite geometry. |
| `info` | Version banner text and root viewport, Theme v2 solid palettes. | Native info layout. | Non-classic looks, authored CSS, unresolved CSS paints. |
| `cynefin` | Four domains plus central confusion/disorder region, borders, items, transitions and labels, titles, Theme v2 solid palettes. | Native Cynefin layout. | Non-classic looks, authored CSS, non-finite geometry or unresolved CSS paints/font sizes. |
| `eventmodeling` | Swimlane bands, slices, timeline/arrows (straight in default native layout; obstacle-avoiding orthogonal polylines with `layout: shoal`), typed cards (commands, events, views, wireframes, processors, actors), titles, Theme v2 solid palettes. | Native EventModeling layout and opt-in Shoal orthogonal routing (`layout: shoal`). | Non-classic looks, unsupported HTML entities/markup, authored CSS, unresolved CSS paints. |
| `ishikawa` | Spine, head box/shape, ribs, bones, cause labels, titles, Theme v2 solid palettes. | Native Ishikawa layout. | Non-classic looks, custom SVG head paths, authored CSS, unresolved CSS paints/font sizes. |
| `sankey` | Flow nodes, solid-colored link ribbons (`linkColor: source`, `target`, or `#hex`), node labels, Theme v2 solid palettes. Solid default-theme links approximate Parity SVG's CSS `mix-blend-mode: multiply` using `source-over` alpha because `PaintScene` has no blend-mode primitive. | Native Sankey layout. | Explicit `linkColor: "gradient"` ribbons (Auto requires `parity-svg` for these and projects inherited defaults to solid links), non-classic looks, authored CSS, unresolved CSS paints. |
| `wardley` | Evolution/value-chain axes, stage dividers, components, anchors, inertia bars, pipelines, evolution arrows, links, notes, annotations, titles, Theme v2 solid palettes. | Native Wardley layout. | Non-classic looks, authored CSS, unresolved CSS paints/font sizes. |
| `venn` | Proportional circles/areas, intersection labels, text nodes, titles, Theme v2 solid palettes (requires `look: classic` explicitly because Mermaid defaults `venn.look` to `neo`; `Auto` projects `default`/`classic` when unowned). | Native Venn layout. | Non-classic looks (including default `venn.look: "neo"` in strict `NativeCompact`), raw HTML text, `!important` CSS overrides, unsupported SVG path commands, authored CSS. |
| `zenuml` | Frame/header, participant groups, participants (including starter/actor/boundary/control/entity vector icons and emoji), lifelines, activation bars, sync/async/self/create/return messages, arrowheads, sequence numbers, all 8 fragment kinds with native vector icons, dividers, plain/multi-line Markdown comments, blur-free hard shadows. | Native ZenUML layout. | Non-classic looks, complex embedded participant SVG icons (`database`, `ec2`, `lambda`, `sqs`, `sns`, `iam`, `azurefunction`), colon-separated participant labels using `textLength`, rich Markdown comments (`Strong`/`Emphasis`/`CodeBlock`/`Html`), blurred/glow elevations, authored `text-decoration` or unresolved CSS variables/paints. |

The native board, packet, chart, structured, and C4 layouts accept host text measurement. They
require the classic look and resolved solid paints for compact output. The `FitWidth` observation
for Kanban and Packet reports the emitted viewport width, including Theme v2 canvas padding.

A fully transparent canvas suppresses Theme v2 canvas textures so the host surface shows through.
When `math` is enabled, Flowchart and Sequence delimited math expressions project into native
vector `path` and `rect` items in the same coordinate space (with a group viewport clip when ink
overflows the formula box). `NativeMathFallbackPolicy` (`strict`, `source-text`, or `drop`) selects
how unavailable formulas are handled before layout.

## Feature flags and availability

- **Rust (`merman` / `merman-render`):** use `merman` defaults, its `draw-list` alias for
  `native-compact`, or `native-compact` on `merman-render`, plus the desired `diagram-*`
  and `layout-*` features. Neither feature implicitly selects diagram families or layout engines.
- **CLI (`merman-cli`):** enabled by default (`draw-list` feature in both `default` and
  `cli-release`). Select `--format draw-list-json` (alias `draw-list`) on single-diagram `render`.
- **Web (`@mermanjs/web`, `@mermanjs/web-render`)** offers `drawListJson()`, `drawListBinary()`,
  their `WithTextMeasurer` variants and corresponding prepared-source and render-session methods.
- **Node (`@mermanjs/node`, `@mermanjs/node-wasm`)** offers `drawListJson()`, `drawListJsonSync()`,
  `drawListBinary()` and `drawListBinarySync()` on the engine. Node `MermanPreparedSource` only
  renders SVG strings and buffers.
- **Native C / WASI / Flutter / Python / Apple / Android SDKs:** bundled in ABI 4 / UniFFI API 8 /
  Android JNI API 2 artifacts through the `draw-list-json` operation (or typed wrapper helpers).

Check the installed runtime catalog (`draw-list-json` operation) rather than assuming support on
narrow custom builds.

## Lean Rust builds

```toml
merman = { version = "0.13.0", default-features = false, features = [
    "lean-flowchart", "layout-shoal", "lean-compact-svg",
] }
```

```rust
let renderer = merman::Renderer::new();
let svg = renderer.render_compact_svg("flowchart LR\nA[Review] --> B[Publish]")?;
```

For DrawList v1, select `lean-draw-list` as the output feature and call `render_draw_list` or
`render_draw_list_json`. For Sequence, select `lean-sequence` as the family feature. Sequence uses
its built-in layout. Both lean outputs use classic plain-text defaults without source frontmatter.
Applications that accept rich Mermaid sources can select the full family features and use
`render_svg_with` with `SvgOutputProfile::NativeCompact` for the supported profile in that build.

## NativeCompact SVG in Rust

Select `SvgOutputProfile::NativeCompact` on a standalone `SvgRequest` to emit compact native SVG
without Mermaid compatibility stylesheets or `<foreignObject>` labels:

```rust
use merman::svg::SvgOutputProfile;
use merman::{OperationControl, Renderer, SvgRequest};

let request = SvgRequest::default().with_output_profile(SvgOutputProfile::NativeCompact);
let svg = Renderer::new().render_svg_with(
    "sequenceDiagram\nAlice->>Bob: Ready",
    request,
    OperationControl::new(),
)?;
```

`NativeCompact` SVG is an independent output profile, not a sealed `ResvgCompatibleSvg` or browser
DOM-admission receipt. Rust and CLI default to Auto. Explicit v12 markup requires `parity-svg`.

## DrawList v1 in Rust and CLI

### Rust

```rust
use merman::{DrawListRequest, OperationControl, Renderer};

let renderer = Renderer::new();
let source = "---\nconfig:\n  look: classic\n  theme: default\n---\nsequenceDiagram\nAlice->>Bob: Ready";

// Owned Rust DrawList value
let draw_list = renderer.render_draw_list(source)?;

// Bounded JSON string or streaming writer
let json = renderer.render_draw_list_json(source)?;
let mut bytes = Vec::new();
renderer.write_draw_list_json(
    source,
    DrawListRequest::default().with_expand_markers(true),
    OperationControl::new(),
    &mut bytes,
)?;
```

Use `render_draw_list_with`, `render_draw_list_json_with`, `Renderer::render` with
`RenderTarget::DrawListJson`, or `Renderer::render_prepared_draw_list_json` to pass layout
options, a compiled Theme v2 document, a canvas override, `NativeMathFallbackPolicy`,
`with_expand_markers(true)`, or explicit resource limits. See the runnable Rust
[`export_draw_list`](../../crates/merman/examples/export_draw_list.rs) example and the zero-SVG
HTML5 Canvas 2D consumer in
[`platforms/web/examples/draw-list-canvas.mjs`](../../platforms/web/examples/draw-list-canvas.mjs)
([interactive page](../../platforms/web/examples/draw-list-canvas.html)).

### CLI

```sh
merman-cli render diagram.mmd --format draw-list-json --layout shoal -o diagram.json
merman-cli render diagram.mmd --format draw-list --draw-list-expand-markers -o -
```

For Flowchart with Dagre, set `look: classic`, `htmlLabels: false`, and `flowchart.curve: linear`
in diagram or site configuration to satisfy compact admission. For file inputs, omitting `-o`
replaces the input suffix with `.json`. `--layout`, `--theme`, `--appearance`, `--background`, and
`--native-math-fallback` work the same way as SVG rendering.

## DrawListBin v1 (MDLB)

DrawListBin encodes the same drawing as JSON schema v1. It preserves painter order, marker
slots, optional fields and double-precision coordinates. The [Rust codec](../../crates/merman-render-core/src/paint_scene/draw_list/binary.rs)
uses a 32-byte little-endian header with magic `MDLB`, binary version 1, schema version 1,
total byte length and a directory of 14 sections. Each 16-byte directory entry holds the
one-based kind, byte offset, byte length and record count as four `u32` values. Sections start
on eight-byte boundaries with zero padding. In order, they contain the root, UTF-8 strings,
colors, paints, styles, effects, clips, markers, groups, items, commands, geometry, text runs
and edge layers. Variable-length tables start with `count + 1` offsets relative to the end of
the offset table. Shared resources use zero-based indices with `0xffffffff` for absent references.

Rust callers can use `Renderer::render_draw_list_binary`, `render_draw_list_binary_with` or
`render_prepared_draw_list_binary`. For an existing drawing, `DrawList::to_binary_bounded(&meter)`
charges the entire frame against `max_layout_json_bytes`. Reload with `DrawList::from_binary` or
`from_binary_with_limit`. Binding hosts can use `merman_bindings_core::draw_list_binary`,
`BindingEngine::draw_list_binary` or `draw_list_binary_with_options`. Request overrides inherit
constructor defaults and cannot raise the constructor's resource ceiling.

On Web, `drawListBinary(source, { drawList: { expandMarkers: true } })` and
`drawListBinaryWithTextMeasurer(source, measurer, options)` return a `Uint8Array`. On Node,
`await engine.drawListBinary(source, options)` and `engine.drawListBinarySync(source, options)`
return a `Buffer`. Node-WASM wraps the returned byte range without another copy. Binary success
bypasses the JSON result envelope and retains the 16 MiB Node data limit. Transport API 3
keeps `draw-list-json` as the catalog operation and uses binding result v1 errors. Older API 3
producers without the optional methods still support their existing calls. Binary calls report
`MERMAN_UNSUPPORTED_OPERATION` with `capabilityId` set to `draw-list`.

### Streaming commands in JavaScript

Both SDKs export `openDrawList(bytes)`. It validates the supplied byte range and keeps a view
of it, so keep the backing memory immutable and attached. Use `readDrawing()` for a single pass
through groups with decoded styles and text. Expand markers for direct painting. This Node
example visits path coordinates without allocating an object per command.

```js
import { createNodeEngine, openDrawList } from "@mermanjs/node";

const engine = await createNodeEngine();
try {
  const source = "---\nconfig:\n  look: classic\n  theme: default\n---\nsequenceDiagram\nAlice->>Bob: Ready";
  const bytes = await engine.drawListBinary(source, {
    options: { draw_list: { expand_markers: true } },
  });
  const view = openDrawList(bytes);
  for (const group of view.readDrawing().groups) {
    for (const item of group.items) {
      const path = item.kind === "windowedPath" ? item.path : item;
      if (!("commands" in path)) continue;
      view.forEachPathCommand(path.commands.item, (opcode, flags, offset, arity) => {
        for (let i = 0; i < arity; i++) {
          console.log(opcode, flags, view.data.getFloat64(offset + 8 * i, true));
        }
      });
    }
  }
} finally {
  await engine.dispose();
}
```

For lower-level traversal, `forEachGroup` and `forEachItem` expose numeric handles and byte
offsets. Command opcodes 0–5 denote move, line, quadratic, cubic, arc and close. Arc flag
bits 0 and 1 indicate large arc and clockwise. Offsets are relative to `view.data`, including
when the supplied buffer is a slice. Use `view.toObject()` for a complete JSON v1 object with
marker definitions and command arrays. Both `readDrawing()` and `toObject()` default to a
**64 MiB estimated materialization limit**. Set `maxMaterializedBytes` in either call's options
to change it. The estimate counts repeated uses of shared resources and can exceed the wire size.

## Schema v1 painting model

JSON uses `schemaVersion: 1`, the canonical family names in the table above, and `camelCase`
field names (`kind` discriminates drawing items, and `op` discriminates path commands).
All coordinates and font sizes are in diagram units (Y-down).

1. **Viewport and canvas:** read `viewport.viewBox`, `viewport.width`, `viewport.height`, and
   optional `viewport.canvas` (`red`/`green`/`blue` in `0..=255`, `alpha` in `0..=1`). Paint the
   canvas over the view box first when present.
2. **Groups and items:** walk `groups` and each group's `items` in array order. Each group carries
   a semantic `role` (`depth`, `node`, `edge`, `edge-label`, `cluster`, `note`, `activation`,
   `annotation`), optional local `id`, optional `effects` (`transform`, `opacity`, local `clip`
   applied before `transform`), and optional inert `interaction` metadata (`href`, `target`,
   `tooltip` — hosts decide what links or tooltips to expose).
3. **Text runs:** `text` items carry positioned runs, baseline offsets, resolved paint, and font
   properties. When present, `reservedBounds` describes the box reserved by layout (and may be
   shared across lines of one label) so the host can compare its own shaped metrics against the
   layout reservation.
4. **Markers and marker expansion:** stroke styles support optional `lineCap` and `lineJoin`. Path
   items reference `markers` by zero-based index; compound markers may include `extraParts` and
   `overflowVisible`, and `DrawMarkerOrient` accepts `"auto"`, `"auto-start-reverse"`, or
   `{"angle": <finite degrees>}`. Requesting `expand_markers` (`DrawList::into_expanded_markers`,
   `--draw-list-expand-markers`, or `{"draw_list":{"expand_markers":true}}`) bakes SVG2 endpoint
   marker placement into group-local `path` items, clears `markers`, and preserves any marker clips.
   Apply the containing group's `effects` to expanded paths.
5. **Edge layers and shaft cutouts:** when `edgeLayers.paths` is populated, consume one row per
   item in each `edge` group and replay its overlays immediately after the base path using the
   indexed surface clip, stroke color, and marker overrides. A windowed path intersects the frame
   and subtracts the union of its rectangular (`cutouts`) and circular (`circleCutouts`) cutouts.
   When `separateMarkers` is set, paint the endpoint markers without the shaft cutout window.

## Resource budgets and cancellation

The JSON serialization helpers enforce `RenderResourcePolicy::max_layout_json_bytes` and check
cancellation at the Emit phase before publishing any bytes. Once writing to the caller's stream
begins, only a writer I/O error can interrupt it. Marker expansion also uses `max_layout_json_bytes`
to bound memory before copying path geometry.

`DRAW_LIST_SCHEMA_VERSION` (`1`) is independent of the workspace crate version. See
[ADR-0104](../adr/0104-paint-scene-ir-and-dual-output-profiles.md) for the architectural contract
and [Options JSON](../bindings/OPTIONS_JSON.md) for binding option keys.
