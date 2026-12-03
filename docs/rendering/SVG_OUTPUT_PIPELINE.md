# SVG Output Pipeline

| Output | Choose it for | Label behavior |
| --- | --- | --- |
| `parity` (default) | Browsers and WebViews that render Mermaid HTML labels | Preserves `<foreignObject>` and Mermaid CSS. |
| `readable` | Consumers that skip HTML labels but can display SVG text | Adds text overlays. Browsers that paint both layers may show duplicate text. |
| `resvg-safe` / `static` | Use `resvg-safe` for resvg/usvg and `static` for fixed Mermaid markup. | `resvg-safe` converts HTML labels and validates local resources. `static` trims unused generated palette rules and retains the label markup. |
| Outlined SVG (`--svg-outlines`) | Image tags, wikis, and viewers without the source fonts | Converts glyphs to paths or embedded bitmap strikes. Fonts are needed at render time and labels are no longer selectable. |

`merman` has distinct SVG output contracts:

- A default typed `RenderTarget::Svg` request returns Mermaid-parity SVG.
- `SvgPipeline` selects which generated styles the consumer needs and applies the output contract
  for previews, native export, or host-specific cleanup.
- `ResvgCompatibleSvg` is a sealed artifact produced only after the terminal resvg finalizer. It is
  the only input accepted by the low-level raster encoders and cannot delegate non-navigation
  rendering resources to a host file or network resolver.

Default SVG output is not optimized or cleaned by default because parity output is the comparison
surface for upstream Mermaid fixtures. Consumers that need renderer compatibility should opt in to
a pipeline explicitly. Mermaid-parity SVG may contain `<foreignObject>` HTML labels; that is
expected and should not be treated as the export-safe surface.

ER, Class, State, and Usecase give HTML label viewports with positive width and height
`overflow: visible` on every layout backend. Browsers can paint fallback glyphs past the
measured label viewport without changing diagram geometry. `resvg-safe` carries the overflow
setting into the nested SVG viewports it uses for lowered labels.

Mermaid 12.3 Flowchart Step edges also emit animated parity SVG: scoped motion dots,
edge highlights, and optional numbered badges. Browser admission accepts only the fixed Step
structure, finite timing, scoped identities and matching paths. Reduced-motion preferences hide
the moving marks while retaining the badges. Static-inline and resvg-safe conversion remove the
validated animation carriers and retain the original edges and numbers; PNG/JPEG/PDF use that
static projection. Select those consumer policies when an application requires passive output.

## Outlined SVG

Use `merman-cli render er.mmd -o er.svg --svg-outlines` to publish an SVG for `<img>`,
Confluence, or wikis. `merman-cli batch guide.md --svg-outlines` and
`merman-cli mmdc -i er.mmd -o er.svg --svg-outlines` support the same mode. The CLI shares
one native font context between text measurement and glyph outlining. Install a system font
or pass `--font-file` or `--font-dir`. When using `--font-system off`, pass an explicit font
source. Custom CLI builds can enable `bundled-fonts` to fall back to bundled fonts if system
discovery finds no usable faces.

The result has a responsive `viewBox`, preserves any validated root `--svg-id`, and keeps root
title and description text. Vector glyphs are converted to `<path>` outlines, while bitmap-strike
glyphs (such as CBDT or sbix color emoji) serialize as embedded `<image>` data URLs, so viewers
can display labels without the original fonts installed. `--background` sets or overrides the
canvas background (`transparent` clears a theme canvas). If you specify `--svg-pipeline`, select
`resvg-safe`.

Native bindings that advertise `outlined-svg` accept `{"svg":{"outlines":true}}` on `svg`.
They use the engine's native font context or discover installed fonts when the artifact supports
system font discovery. [Binding options](../bindings/OPTIONS_JSON.md#svg-options)

In Rust, enable `outlined-svg`, `native-fonts`, and the diagram/layout features you need (for
example `diagram-er` and `layout-dagre`). Supply a shared `NativeFontContext` backed by explicit
or bundled font bytes for portable, reproducible output, and inspect `output.admission()` to verify
font resolution and portability evidence. Outlined labels cannot be selected as text.

```rust
use merman::svg::export::{NativeFontContext, OutlinedSvgOptions};
use merman::{LayoutBackend, OperationControl, Renderer};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let control = OperationControl::new();
    let font_bytes = std::fs::read("path/to/font.ttf")?;
    let fonts = NativeFontContext::from_font_bytes([font_bytes], Default::default(), &control)?;
    let renderer = Renderer::builder()
        .with_default_layout(LayoutBackend::Dagre)
        .with_native_font_context(fonts)?
        .build()?;
    let request = renderer.default_outlined_svg_request().with_options(OutlinedSvgOptions {
        matte: Some("white".to_owned()),
        ..Default::default()
    });
    let source = "erDiagram\n    USER ||--o{ ORDER : places\n";
    let output = renderer.render_outlined_svg_with(source, request, control)?;
    assert!(output.admission().status().is_portable());
    std::fs::write("er.svg", output.svg())?;
    Ok(())
}
```

With the builder's defaults, use `renderer.render_outlined_svg(source)`.

When reusing a single `RenderedDocument` across multiple targets, call
`document.export_outlined_svg(&options, control)` (or `prepare_outlined_svg_export`) after
attaching the shared `NativeFontContext` to `SvgEnvironment::with_native_font_context`.

## Generation and consumer admission

Use `SvgPipeline::parity().with_generation(SvgGeneration::Static)` in `SvgRequest.pipeline`,
`merman-cli render --format svg --svg-pipeline static`, or `svg.pipeline: "static"` in
binding options to request SVG for a fixed diagram. [Binding options](../bindings/OPTIONS_JSON.md#svg-options)
The Flowchart, Agentflow, and Swimlane writers retain generated container palette rules for the
slots present in the rendered document. The SVG retains its authored CSS, labels, links,
accessibility metadata, and viewBox. Hosts that change container classes or `data-color-id`
after rendering can select `SvgGeneration::Full` to keep every generated palette slot available.

Rust PNG/JPEG/PDF requests, native CLI PNG/JPEG/PDF exports, and standalone `ResvgSafe` SVG
pipelines (`SvgPipeline::resvg_safe()`, `--svg-pipeline resvg-safe`, `svg.pipeline: "resvg-safe"`,
and the Typst plugin) select `SvgGeneration::Static` by default. Rust callers can override it with
`SvgPipeline::with_generation(SvgGeneration::Full)`. Ordinary `parity` and `readable` SVG, Web,
`mmdc`, and reusable Rust `RenderedDocument` requests default to full styles. Browser-inline
publication, applicable opaque postprocessors, and Flowchart-family renders with an icon registry
retain the complete palette. Conversion from existing SVG starts with the supplied document and
applies the selected consumer pipeline.

Generation is independent of `Parity`, `Readable`, and `ResvgSafe`. Static generation with
`Parity` retains browser HTML labels and animation markup. The static-inline and resvg-safe
contracts still handle Step animation projection, and each target applies its own resource
admission.

Ordinary renderer-owned parity SVG is serialized by its writers and is not reparsed as an unknown
document solely to complete the operation. Writers escape XML and enforce finite values; source,
layout, output-byte and cooperative cancellation budgets remain attached to the work they bound.
Theme compilation and application do not require a generic output observer or artifact hashes.

Public string inputs and output from opaque `SvgPostprocessor` callbacks are separate admission
boundaries. Explicit readable/native conversion performs the parsing its consumer actually needs.
`RequirePortable` evaluates the bytes selected by the caller without silently selecting another
pipeline. Native export checks reference expansion and target allocations before its backend runs.
Browser publication retains the Web package's DOM admission and mount checks.

Native export uses the same effective SVG references for validation and resource admission.
An image contributes the bytes of its selected source for each rendered instance. An empty
higher-priority link retains precedence over its alternate attribute. PNG, JPEG and PDF prepare a
font context when usvg first needs one for converted text, after reference expansion and whitespace
trimming. The SVG finalization report counts authored text sources conservatively, including local
`<tref>` elements and whitespace. Standalone SVG uses that source-level evidence for font
self-containment without running the native parser.

Native-font typography admission inspects canonical typed declaration owners; it does not expand
compatibility JSON to discover styles. Layout JSON projects its semantic payload from the exact
family artifact owning that layout, under the active operation control.

Flowchart layout JSON adds `layout.FlowchartV2.shapeGeometries` for both materialized and Shoal
projected layouts. Each record identifies a solved node. Its `allocated` rectangle uses the
diagram-space center, while its visible boundary, decorations, `labelBounds`, and `contentBounds`
use node-local, Y-down coordinates. Local rectangles use a top-left origin. Compound boundaries
keep separate parts in painter order, and decorations distinguish strokes, fills, layers, and the
console prompt. `text` and braces have no closed boundary. Icons and images expose only known
frame and content geometry, without asset markup or URLs. Ellipses retain a layout slot only.
The `max_layout_json_bytes` limit applies to the complete encoded document, including its
semantic and geometry arrays when present. Rust writers, bindings, and CLI layout output finish
bounded serialization before publishing JSON, so cancellation or overflow cannot truncate an array.

Edge geometry is a separate output. Flowchart-family route and label decisions are shared with
SVG, but geometry queries do not serialize a document or run SVG postprocessing/admission.
Use the [geometry resource contract](../integrations/RESOURCE_POLICY.md#edge-geometry-budgets) for
encoded-byte limits; SVG portability evidence is unavailable for a geometry-only target.

`max_svg_elements` bounds admitted XML cardinality and reference-expanded work at SVG input,
postprocessing and native-conversion boundaries. It is not an emitted-element counter on ordinary
renderer-owned parity output, nor a browser-wide expansion guarantee. Backend tree hard caps remain
native-consumer constraints. This changes the old default SVG acceptance envelope deliberately.

Experimental runtime resource/document/artifact/target-evidence/target-receipt digest getters and
acceptance sidecars have been removed. Immutable owned artifacts bind bytes to their target outcome;
qualification hashes its actual output in the private runner. The old reserved prepared-text marker
protocol is retired throughout producer and consumer paths. Its former prefix conveys no authority.

## Native compact SVG

Rust callers can opt in to a separate SVG producer with the `native-compact` feature and select
`SvgOutputProfile::NativeCompact` on a standalone `SvgRequest`. That feature does not select any
diagram families or layout engines by itself.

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

- With `diagram-sequence`, the producer uses the prepared layout for classic rectangular
  participants, plain notes, activation bars, straight signals, and curved or right-angle
  self-messages. Filled, bidirectional, and headless signals are supported. Other endpoints and
  central decorations still require parity output. With the classic look, it supports `loop`,
  `alt`/`else`, `opt`, `par`/`and`, `critical`/`option`, and `break` frames with prepared bounds and
  plain headings in both Mermaid and Theme v2. `rect` blocks keep their background order and
  accept resolved color or `none` fills. Plain visible titles reuse the prepared title placement.
  `autonumber` badges share the parity counter and activation-aware anchor. When `math` is enabled,
  delimited math expressions in participant labels, notes, and messages project as native vector
  glyph paths through RaTeX (`NativeMathFallbackPolicy` controls strict rejection vs. source-text
  fallback when a formula cannot be projected as vectors).
- With `diagram-flowchart`, Stage 1 draws 58 crisp, asset-free shape variants from the prepared
  node-local geometry. This includes all nine glyphless BPMN subkinds, text-only and label-less
  nodes, open braces, and multipart shapes such as Browser, Person, and Stacked Document.
  Expanded subgraphs keep their frames, plain titles, and layout-root paint order. A collapsed
  subgraph paints as one node, with the separator and indicator dots after its label.
  Empty Dagre subgraphs, authored subgraph styles, and titles that need a route-overlap halo still
  require parity output. Use `look: classic` and set `htmlLabels` to `false`. Plain node labels may
  wrap between whole words. Literal edge labels use the prepared anchor, text rows, and background
  paint. When `math` is enabled, pure and mixed delimited math labels in nodes, subgraphs, and
  edges project as native RaTeX vector glyph paths alongside plain text runs. Hand-drawn and Neo
  looks, HTML and Markdown labels, external assets, BPMN glyphs, relative CSS corner radii, and
  the layout-only Ellipse are explicitly rejected in Compact.
  Normal, dotted, and thick shafts support no arrowhead, a point at the end, or a point at each
  end. Other endpoint styles and authored edge paint still require parity output.
  Stadiums use a smooth capsule from the family's measured dimensions rather than the parity
  writer's RoughJS path. With Shoal, the capsule uses the final solved dimensions, including room
  reserved for crowded ports.
  - With `layout-dagre`, select `layout: dagre` and set `flowchart.curve: linear` to reuse clipped
    linear routes, including cross-subgraph routes and their adjusted labels.
  - With `layout-elk`, select `layout: elk`, keep the default `rounded` curve, and set
    `elk.lineHops: false`. The producer reuses clipped, straight edges from two-point ELK sections.
  - With `layout-shoal`, select `layout: shoal` and use `linear`, `basis`, or `rounded` for the
    curve. The compact writer consumes the canonical shaft commands, including cubic segments,
    rounded corners, and marker setback. The profiles share the Shoal surface contrast plan for
    shafts and arrowheads that pass through subgraphs. Both subtract the union of intersecting
    caption boxes from each shaft and preserve arrowheads at the cutout boundary. On a translucent
    or transparent Theme v2 canvas, automatic captions use the resolved surface tone at 88% opacity
    with corner radii up to 10 px. Shoal uses resolved rectangle radii when reserving parallel contacts.
    Compact verifies that the prepared contact reaches the visible outline or open stroke and
    rejects mismatches it cannot paint without changing the route.
- With `diagram-class`, the producer reuses the prepared class-diagram geometry for class boxes
  (annotations, titles, dividers, attributes, methods, lollipops), namespaces, notes, plain titles,
  UML relation markers (extension, composition, aggregation, dependency, lollipop), and edge/terminal
  cardinality labels across Dagre, ELK, Shoal, Grid, and Layered layouts, plus click navigation and
  tooltip metadata in DrawList. Hand-drawn looks, HTML/Markdown/math labels, authored CSS, and
  non-flat blurred elevations remain explicitly rejected.
- With `diagram-state`, the producer reuses the prepared state-diagram geometry for simple and
  composite states, concurrent region dividers, start/end/fork/join/choice pseudostates, notes,
  plain titles, and transition paths/labels across Dagre, ELK, Shoal, Grid, and Layered layouts,
  including Theme v2 hard shadows. Hand-drawn looks, HTML/Markdown/math labels, authored CSS, and
  blurred/textured materials remain explicitly rejected.
- With `diagram-er`, the producer reuses the prepared ER geometry for entity boxes, 4-column
  attribute tables, swimlanes/subgraphs, relationship paths and labels, and crow's-foot cardinality
  markers (including compound markers and circular cutouts for zero-cardinality rings on transparent
  canvases) across Dagre, ELK, Shoal, Grid, and Layered layouts. Hand-drawn looks, HTML/Markdown/math
  labels, authored CSS, and gradient/textured/blurred materials remain explicitly rejected.
- Supported producers accept Theme v2 arrow styles for their admitted edges and hard shadow layers
  on rectangular or closed-silhouette nodes. Flowchart Compact uses the prepared closed silhouettes
  for hard shadows, excluding open strokes, labels, and decorative details. Its viewport includes
  all visible parts, including offset layers. A fully transparent canvas suppresses theme canvas
  textures. A visible textured canvas or a blurred elevation still requires the parity producer.
  Flowchart also rejects non-solid Theme v2 fills for subgraphs and emphasis shapes when those fills
  would be used.

The compact writer emits native SVG without Mermaid compatibility styles or `<foreignObject>`
labels. Unsupported families, constructs, or transforms return an explicit error. The profile is
not a native export or browser-embedding receipt, and is not enabled in the CLI or bindings.
Ordinary requests still use `MermaidV12Parity`, including with Theme v2.

## Native DrawList v1

Enable `native-compact` and the desired diagram and layout features. The Rust facade exports an
owned [`DrawList`](../../crates/merman-render-core/src/paint_scene/draw_list.rs) for `flowchart`,
`sequence`, `class`, `state`, and `er` using the same geometry, resolved paint, and painter order
as NativeCompact SVG. The compact profile's construct and theme admission also applies to DrawList.
Flowchart and Class click navigation and tooltips can be carried as inert metadata on the
corresponding drawing group. Hosts decide whether to display tooltips or follow links.

The `draw-list` CLI feature exposes the same JSON through single-diagram `render`.
For Flowchart with Dagre, set `look: classic`, `htmlLabels: false`, and `flowchart.curve: linear`
in diagram or site config to satisfy compact rendering admission.

```sh
merman-cli render diagram.mmd --format draw-list-json --layout dagre -o diagram.json
merman-cli render diagram.mmd --format draw-list --draw-list-expand-markers -o -
```

Select the format explicitly. For file input, the default output replaces the input suffix with
`.json`. Use `--layout` to select the default backend for graph families, `--theme` to select the
theme, and `--background` to override the canvas color. Diagram layout settings can override the
default backend. The CLI publishes only after the full JSON fits `max_layout_json_bytes`, which
you can set with `--resource-limit`.

```rust
use merman::{OperationControl, Renderer};

let renderer = Renderer::new();
let source = "---\nconfig:\n  look: classic\n  theme: default\n---\nsequenceDiagram\nAlice->>Bob: Ready";
let draw_list = renderer.render_draw_list(source)?;
let json = renderer.render_draw_list_json(source)?;
let mut bytes = Vec::new();
renderer.write_draw_list_json(
    source,
    renderer.default_draw_list_request(),
    OperationControl::new(),
    &mut bytes,
)?;
```

Use `render_draw_list_with` or `render_draw_list_json_with` with a `DrawListRequest` to select
layout options, Theme v2, a canvas override, marker expansion (`with_expand_markers(true)`), or
render limits. Use `Renderer::render` with `RenderTarget::DrawListJson`, or
`Renderer::render_prepared_draw_list_json` to reuse a `PreparedSource`. The compact family renderer
determines viewport bounds and padding. Pass the operation control to the `_with` methods or the
writer. Scene coordinates and font sizes are in diagram units. Text runs carry positions and
baseline offsets. When available,
`reservedBounds` describes the space reserved by layout and can be shared across lines of one label.
The host shapes text using its own fonts and can compare its measurements with that reservation.
When `math` is enabled, Flowchart and Sequence delimited math expressions are projected into native
vector `path` and `rect` items in the same coordinate space, with a group viewport clip when ink
overflows the formula box. `NativeMathFallbackPolicy` selects how unavailable formulas are handled
within each label. Set it through `DrawListRequest` or the pipeline on a NativeCompact `SvgRequest`.
The compact renderer reads the policy before layout and emits the native scene directly.

JSON uses `schemaVersion: 1`, canonical family names, and camel-case fields. `kind` identifies
drawing items and `op` identifies path commands. Paint the optional canvas first, then walk
`groups` and their `items` in array order. Marker references are zero-based indices into
`markers`, and compound markers may carry `extraParts` and `overflowVisible`. `DrawMarkerOrient`
accepts `"auto"`, `"auto-start-reverse"`, or `{"angle": 30.0}` with any finite angle in degrees. Stroke
styles may specify optional `lineCap` and `lineJoin` values. Hosts can request `expand_markers` (or
call `DrawList::into_expanded_markers`) to bake SVG2 endpoint marker placement
into group-local `path` items with `markers` cleared and optional `clips` preserved. Apply the
containing group's effects to expanded paths. When `edgeLayers.paths` is populated, consume one row
per item in each edge group. Replay each row immediately after its base path using the indexed
surface clip, stroke color, and marker overrides. A windowed path intersects the frame and subtracts
the union of its rectangular (`cutouts`) and circular (`circleCutouts`) cutouts. If `separateMarkers`
is set, paint the endpoint markers without the shaft window.

The JSON helpers enforce `RenderResourcePolicy::max_layout_json_bytes` and check cancellation
at Emit before publishing any bytes. Once publication starts, only a caller writer failure can
interrupt it. Marker expansion also uses that ceiling to bound allocations before copying
geometry. The schema version is independent of the crate version.

## Artifact Evidence Lanes

Output contracts and evidence contracts are related but not interchangeable:

| Lane | Proves | Required gate | Does not prove |
| --- | --- | --- | --- |
| Raw/source SVG parity | Emitted bytes or the declared SVG-DOM comparison profile agree with the pinned upstream artifact. | `xtask` raw-byte or SVG-DOM compare. | Browser computed colors, label overlap, edge contact, or raster compatibility. |
| Browser-visible | The pinned browser computes the expected styles and client geometry under the declared viewport, fonts, and runtime graph. | Build-freshness gate followed by browser computed-style/geometry tests. | Exact SVG serialization or `usvg` / `resvg` compatibility. |
| Resvg-safe | The explicit pipeline emits resource-closed consumer SVG that `usvg` / `resvg` can parse and render without resolving host files or network resources. | Pipeline tests plus raster-consumer tests. | Raw upstream serialization, browser presentation parity, or browser DOM safety. |

Theme SVG assertions, Block analytic geometry, and Gantt SVG-DOM comparisons are useful structural
evidence, but they are not browser-visible evidence. Browser-visible claims require the browser lane.

Typical choices:

- Use a default `SvgRequest` when the caller wants the closest Mermaid-compatible SVG string.
- Set `SvgRequest.pipeline = Some(SvgPipeline::readable())` only when the output deliberately needs
  both native `<foreignObject>` labels and SVG text fallbacks. A browser host must select or hide
  one representation or both may be visible.
- Set `SvgRequest.pipeline = Some(SvgPipeline::resvg_safe())`, select a typed PNG/JPEG/PDF target,
  or use `SvgPipeline::process_resvg_compatible()` before calling low-level encoders.
- Use `merman-cli render --svg-pipeline resvg-safe` when you want the CLI to write export-safe SVG
  bytes instead of the default Mermaid-parity SVG contract.
- Use `RenderRequest::png`, `RenderRequest::jpeg`, or `RenderRequest::pdf` when the input is Mermaid
  source and the caller wants the standard render-and-export path. These typed targets select the
  sealed raster-safe path within the same operation.
- Use `RenderRequest::document` when the same completed layout must project to several targets.
  `RenderedDocument::export_png`, `export_jpeg`, and `export_pdf` reuse one sealed SVG and return
  target-owned admission receipts without re-entering parsing, layout, or SVG finalization. Their
  `prepare_*_export` counterparts expose the frozen export plan before encoding for schedulers and
  batch admission.
  Document completion is target-neutral: `standalone_svg_admission()` computes the SVG target
  outcome on demand, while each native projection enforces its own admission independently.
  Native projection does not prebuild an unused standalone-SVG target report.
- Add `SvgPostprocessor` passes when a host application needs product-specific draft styling or
  metadata. The selected built-in preset always runs after these passes.
- Use `SvgPipeline::with_family_postprocessor` to run a pass only when rendered family metadata
  matches the selected diagram family. Use `with_families_postprocessor` for several families.
  Both methods skip raw SVG without family metadata.

## Presets

| Preset | Behavior |
| --- | --- |
| `SvgPipeline::parity()` | No post-processing. This preserves the exact SVG string produced by the parity renderer. |
| `SvgPipeline::readable()` | Adds best-effort SVG `<text>` overlays while retaining `<foreignObject>` labels. Consumers that render both representations may display duplicate text. |
| `SvgPipeline::resvg_safe()` | Adds readable fallbacks, strips the original `<foreignObject>` elements, and removes common `usvg` / `resvg` hazards. Structural references are limited to same-document fragments; ordinary image resources require an approved inline PNG/JPEG/GIF/WebP data URL whose encoding is syntactically decodable; `feImage` accepts either form. `<a>` navigation links remain metadata outside the raster-resource contract. |

When SVG IDs are rebased, fragment links and their CSS attribute selectors follow targets declared
in the SVG. Navigation links to anchors in the embedding document keep the original fragment.
Each output target still applies its own link admission policy.

### Prepared math in native exports

Use a typed render with the `math` capability and an active math renderer to project prepared
formulas through `resvg_safe`. The render operation retains the renderer-owned SVG geometry and
the evidence linking it to each label. The projection preserves formula paint and surrounding text.

The pipeline checks prepared-math preservation immediately after each applicable host pass that
changes the SVG. The `prepared-math-terminal-receipt` error identifies the pass and the changed
invariants. Keep stylesheets, math carriers, ancestors, and their referenced definitions intact.
Use theme configuration or `RootBackgroundPostprocessor` for styling, or scope unrelated passes
with `with_family_postprocessor`. Finalization verifies the surviving native projection fingerprints
against renderer-owned evidence.

Native output uses `NativeMathFallbackPolicy::Strict` by default. Configure
`SvgOutputPolicy::with_native_math_fallback` or `SvgPipeline::with_native_math_fallback` to opt in.
Bindings use `svg.native_math_fallback`, and CLI `render`, `batch`, and `mmdc` use
`--native-math-fallback`.

| Policy | Binding and CLI value | Unavailable math |
| --- | --- | --- |
| `Strict` | `strict` | Rejects the output. |
| `FallbackToSourceText` | `source-text` | Uses readable source text or the renderer's SVG text branch. |
| `Drop` | `drop` | Removes the unavailable formula and keeps surrounding prose. |

Both fallback policies preserve native geometry for available formulas. Finalization reports and
standalone artifacts expose `native_math_fallback_count()`, which counts emitted occurrences. A
label emitted twice contributes two. Best-effort admission reports
`TargetAdmissionReason::NativeMathFallbackResidual` when the count is positive. `RequirePortable`
rejects that output. The CLI warning reports the action and count. Binding operation metadata
includes `{ "native_math_fallback": { "policy": "drop", "fallback_count": 2 } }` when fallback
occurs.

- Class supports prepared math in class titles, annotations, members, methods, notes, namespace
  titles, interface labels, and relationship captions. Both terminal cardinalities support it
  with HTML labels enabled or when using Shoal or Theme v2. On the Mermaid compatibility path,
  `htmlLabels: false` renders cardinalities as literal SVG text. Its HTML terminals keep the
  legacy CSS width floor alongside their measured width and height.
- Mindmap supports prepared math in node labels when effective HTML labels are enabled. Pure
  formulas and mixed text-and-formula labels can both project. SVG-only labels render the source
  as literal text.

### Static marker selector compatibility

`resvg_safe` lowers Mermaid's single top-level `[id$="..."]` marker selectors to exact
`[id="..."]` matches against the final SVG IDs. It expands multiple matches, removes unmatched
branches, and retains sibling class selectors, declarations, rule order, and attribute-selector
specificity. This also applies after scoped user CSS and ID rebasing. Parity and readable output
keep the upstream selectors.

Mermaid 11.14 introduced these selectors for diagram-prefixed markers. With usvg 0.47.0 and
simplecss 0.2.2, an unsupported suffix selector can discard the entire selector list, including
supported class fallbacks. This makes open ClassDiagram diamonds appear filled and also affects
suffix-only SequenceDiagram and StateDiagram marker rules. Transparent paint is supported;
changing the paint value alone does not fix the parser failure. See
[Merman #181](https://github.com/Latias94/merman/issues/181). Typst's
[#6595](https://github.com/typst/typst/issues/6595) tracks a related parser limitation with a
different trigger.

This conversion targets Mermaid's static selector shapes. Compound suffix selectors, functional
pseudo-classes, attribute matching flags, and nested conditional rules remain unchanged; it does
not provide general CSS3 support.

### Flowchart container palettes

Flowchart keeps Mermaid's container palette stylesheet for browser output. For native exports,
`resvg_safe` projects the ordinary cluster selector onto the renderer's `data-et="cluster"` role
before ID rebasing. Swimlane emits separate roles for its outline and hachure paths so the native
CSS parser can apply the palette to each path.

### Fallback typography boundary

The fallback stage resolves supported typography against the original SVG and XHTML source context
before it removes `foreignObject`. It does not flatten stylesheet class tokens: selector ancestry,
element type, attributes, cascade priority, and inheritance are retained for the admitted subset.
The resolved font size, family, weight, style, fill, and line height are shared by text measurement,
wrapping, placement, and generated `<text>` styling. This keeps a ClassDiagram label measured at
16px from becoming a synthetic 10px label merely because an SVG-only `text` selector exists.

This is a bounded consumer adapter, not a browser CSS engine. Rich-text runs, browser font shaping,
and CSS features outside the admitted subset remain residuals. Hosts that need metric-affecting
styles must inject them before the fallback stage (through the same `SvgPipeline`); styling added
after generated text exists may change paint, but cannot make Merman remeasure wrapping or geometry.

CSS matching retains a bounded, byte-weighted work budget. Candidate lookup accounts for element,
ID, class, and attribute-name keys; attribute values contribute when an admitted selector compares
them. Unrelated inline styles, coordinates, and metadata do not count as value scans for every
selector. Oversized matching work still fails with `svg_fallback_selector_index`, independently
of the configurable SVG byte and element limits.

The adapter retains admitted inline text runs through whitespace normalization, wrapping, and SVG
`tspan` emission. It resolves static line-height and spacing values and applies supported case
transforms before wrapping. HTML emphasis and code defaults yield to explicit source styles.
Generated runs keep resolved typography and paint isolated from ordinary SVG-only selectors. Styles that cannot
be projected faithfully, including the native backend's stylesheet `!important` priority residual,
retain best-effort text output and a sealed `fallback_css_residual` diagnostic. This diagnostic
lowers fidelity admission without granting font or resource evidence. Default export still succeeds;
an explicit portable-output requirement rejects known residuals.

The adapter also retains the source `foreignObject` overflow boundary. Compatibility measurement
and consumer fonts can disagree about glyph bounds; expanding the viewport or discarding its
clipping would change source behavior. Native encoded outputs can use `--font-measurement native`
to share loaded fonts across layout and export. Source HTML `nowrap` and its width constraints
still apply.
Stable `data-merman-foreignobject` markers and fallback classes remain available to host consumers.

ER, Mindmap and Requirement native-font admission inspects the retained HTML labels, after the
applicable normalization or sanitization step. Unsupported text geometry such as `letter-spacing`,
a font shorthand, an unresolved font-size expression, or an `all` reset is rejected rather than
measured with an unrelated font style.
Malformed retained markup cannot bypass that check. SVG-only labels and declarations removed by
the sanitizer do not acquire the same HTML restriction.

Short labels can expose this mismatch too: an ER attribute such as `name` can lose part of its
first or last glyph when the painting font is wider than the deterministic estimate. Increasing
character-class estimates may move that particular boundary, but cannot establish a fit for an
unknown font, fallback face, weight, or shaping engine. Keep the source overflow semantics and
select measurement for the final consumer instead:

- Native encoded output: reuse one `NativeFontContext` for layout and export. The CLI's PNG,
  JPEG, and PDF defaults already select this route when `system-fonts` is compiled; explicit
  font files provide a reproducible closed font set. Include faces for the selected scripts;
  a missing-glyph measurement fallback remains approximate.
- For standalone SVG sent to external resvg, install `NativeFontContext` on `SvgEnvironment`
  before rendering. Name the fonts by their internal families in Mermaid's font stack and load
  the matching faces into the consumer. A browser `@font-face` alias can select a different
  fallback on a machine with system fonts. The [Rust example and recipe](RUST_EMBEDDING.md#match-standalone-svg-labels-to-resvg-fonts)
  render both the SVG and its PNG with explicit regular and bold font files.
- A host that paints the SVG or typed layout itself: supply measurements from its final font
  stack before layout, including fallback and shaping. Changing `fontFamily` alone or replacing
  CSS after fallback generation does not update the measured geometry.
- Font-agnostic SVG: retain deterministic measurement and treat final-font clipping as a
  consumer-dependent residual. See the [Rust host guide](RUST_EMBEDDING.md#review-presentation-and-host-services)
  and [CLI font controls](../../crates/merman-cli/README.md#explicit-fonts).

For Mermaid 11.16 Quadrant, parity output intentionally retains upstream's invalid
`hsl(..., NaN%)` point presentation attributes. A browser ignores them and uses the SVG initial
black fill with no stroke. The typed Quadrant resvg-safe path explicitly emits
`fill="#000000" stroke="none"`; this keeps the export visible without teaching the raw comparator
that invalid HSL and RGB are equivalent.

## Rendering With A Pipeline

```rust
use merman::svg::SvgPipeline;
use merman::{OperationControl, RenderOutput, RenderRequest, Renderer, SvgRequest};

let output = Renderer::new().render(RenderRequest::svg(
    "flowchart TD; A[Layer 7\\nHTTP]-->B;",
    OperationControl::new(),
    SvgRequest {
        pipeline: Some(SvgPipeline::resvg_safe()),
        ..Default::default()
    },
))?;
let RenderOutput::Svg(Some(svg)) = output else {
    return Err("no Mermaid diagram detected".into());
};
# let raster_safe_svg: &str = svg.svg();
# let _ = raster_safe_svg;
# Ok::<(), Box<dyn std::error::Error>>(())
```

Runnable example:

```bash
cargo run -p merman --features svg --example custom_svg_pipeline > out.svg
merman-cli render fixtures/flowchart/basic.mmd --output out.svg --svg-pipeline resvg-safe
```

The high-level source-to-output boundary is `Renderer` with a typed target request. Low-level
callers that already own SVG can use `SvgPipeline` and `finalize_resvg_svg(svg, session)`; the
latter is the explicit sealed boundary for existing SVG text.

The source-string helpers extract root SVG attributes only as descriptive metadata. They never
promote `aria-roledescription` or any other SVG text into the catalog-owned `DiagramFamilyId`
capability. Only the typed family render operation can retain that capability through
postprocessing. A diagram-type string alone does not authorize a family-specific fallback, and
`finalize_resvg_svg(svg, session)` deliberately performs only family-agnostic cleanup.
When an existing SVG contains browser math markup, use a typed render from the original Mermaid
source to supply the projection geometry and occurrence evidence.

## Host Postprocessors

Applications can append product-specific draft passes. The postprocess context includes preset,
pass ordering, diagram type, diagram title, and root SVG id:

```rust
use merman::svg::{
    RenderResult, SvgPipeline, SvgPostprocessContext, SvgPostprocessor,
};
use std::borrow::Cow;

struct AddComment;

impl SvgPostprocessor for AddComment {
    fn name(&self) -> &'static str {
        "add-comment"
    }

    fn process<'a>(
        &self,
        svg: Cow<'a, str>,
        ctx: &SvgPostprocessContext<'_>,
    ) -> RenderResult<Cow<'a, str>> {
        Ok(Cow::Owned(format!(
            "{svg}<!-- type={} id={} -->",
            ctx.diagram_type().unwrap_or("unknown"),
            ctx.svg_id().unwrap_or("unknown"),
        )))
    }
}

let pipeline = SvgPipeline::resvg_safe().with_postprocessor(AddComment);
# let _ = pipeline;
```

Custom postprocessors run in insertion order, then the selected built-in preset runs as the terminal
stage. The resource policy checks output size after every custom pass. A `resvg_safe` pipeline then
tokenizes and sanitizes CSS, strips active SVG constructs and unsafe attributes, parses the final
XML, removes external image, paint, filter, cursor, and structural references, and validates the
residual compatibility contract. The source scanner treats attribute text as serialized XML and
normalizes retained anchor navigation once; the terminal validator treats parser output as a DOM
value and does not decode entities again. The terminal checks recognized attribute namespaces and
uses the backend's `href` precedence for the resource inventory and expansion plan. An unprefixed
`href` takes precedence over XLink on ordinary resource links. Legacy `<tref>` first checks XLink
and then the first attribute with the `href` local name. Usvg decides whether character data copied
from a local `<tref>` target needs fonts, including references to targets declared later in the SVG.
The terminal validator resolves the same-document `<use>` graph before `usvg`, rejecting
cycles and expanded node/depth limits while retaining occurrence counts for inline-image export
budgets. It uses the same `svgtypes` IRI grammar as the pinned `usvg` dependency for local
fragment references. Local `feImage` and marker references contribute to that graph; local
filter, mask, and clip-path definitions are conservatively charged once per `<use>`-expanded
source element so attribute, inline-style, and stylesheet effect selection cannot bypass
embedded-image budgets.
Custom pass errors are surfaced with the pass name attached.
Finalized output is represented by `ResvgCompatibleSvg`; callers cannot construct that type from an
arbitrary string.

Do not modify the SVG string after terminal finalization and continue describing it as resvg-safe.
Any later XML, attribute, or CSS rewrite invalidates the sealed artifact's evidence. Put host
styling and structural passes inside the same `SvgPipeline`; if an external component must rewrite
an already finalized string, pass the result through `finalize_resvg_svg` again before rasterizing.

This contract targets `usvg` / `resvg`. It does not claim browser DOM safety. Browser embedding must
choose the Web package's `assertSelfContainedSvgForDom()` or `assertNavigableSvgForDom()` interface
to match the host's navigation capability, carry the returned admission through the matching
`prepareSelfContainedSvgForDomMount()` or `prepareNavigableSvgForDomMount()` helper on the actual
parsed root and owner document, and enforce the surrounding CSP/sandbox policy. This final root and
mount check prevents unchecked source/tree substitution and keeps fragment-only resource
references local when an HTML document defines a `<base>` URL.

Mermaid's `arrowMarkerAbsolute` builds marker IRIs from the browser page URL. Headless Merman
emits same-document marker fragments in every output profile. Web embedding uses the mount
check above to verify how the destination document will resolve those fragments.

Parity and readable output retain Mermaid's external-resource references. A host that intentionally
supports external images should resolve them under its own root, protocol, byte, and pixel policy,
inline the accepted bytes as an approved data URL in a custom draft postprocessor, and then let the
terminal resvg-safe preset validate the result. Do not re-enable a generic `usvg` string resolver on
untrusted output.

The sealed type proves resource location and data-URL syntax, not that the decoded bytes form the
declared image container or that decoding is cheap. Hosts that send `ResvgCompatibleSvg` directly
to a third-party rasterizer must enforce byte, container, dimension, frame, and aggregate decode
budgets for inline images. Merman's PNG/JPG/PDF APIs perform those checks before their backend
parses the SVG.

## Built-In Host Styling Blocks

Host styling should use product-neutral postprocessors rather than modifying `resvg_safe` itself:

```rust
use merman::svg::{
    CssOverridePolicy, RootBackgroundPostprocessor, ScopedCssPostprocessor, SvgPipeline,
    SvgRenderOptions,
};
use merman::{OperationControl, RenderOutput, RenderRequest, Renderer, SvgRequest};

let pipeline = SvgPipeline::resvg_safe()
    .with_postprocessor(RootBackgroundPostprocessor::new("#0f172a"))
    .with_postprocessor(
        ScopedCssPostprocessor::new(
            r#"
.node rect {
  stroke: #2563eb;
  stroke-width: 2px;
}
.merman-foreignobject-fallback-text {
  fill: #111827;
}
"#,
        )
        .with_override_policy(CssOverridePolicy::StripExistingImportant),
    );

let output = Renderer::new().render(RenderRequest::svg(
    "flowchart TD; A-->B;",
    OperationControl::new(),
    SvgRequest {
        pipeline: Some(pipeline),
        options: SvgRenderOptions {
            diagram_id: Some("host-diagram".to_string()),
            ..Default::default()
        },
        ..Default::default()
    },
))?;
let RenderOutput::Svg(Some(svg)) = output else {
    return Err("no Mermaid diagram detected".into());
};
# let _ = svg;
# Ok::<(), Box<dyn std::error::Error>>(())
```

`ScopedCssPostprocessor` injects a `<style>` element under the root `<svg>` tag and prefixes normal
selectors with the root SVG id. When the SVG already has style elements, the injected style is placed
after them so host rules follow Mermaid defaults in cascade order. `CssOverridePolicy::StripExistingImportant`
is opt-in because it changes cascade semantics. Generated `<foreignObject>` fallback output keeps stable
live marker classes (`merman-foreignobject-fallback` and `merman-foreignobject-fallback-text`) plus
inline font/fill hints so hosts can target readable fallback output without re-running Mermaid's source
selectors against the generated SVG. Source-context classes are preserved only as escaped,
inert `data-merman-source-classes` metadata for diagnostics. Hosts that previously selected `.node`,
`.edgeLabel`, `.label`, or similar source classes on generated fallback nodes must migrate to the stable
marker classes. When the same pipeline feeds raster export, keep injected CSS in the `usvg` / `resvg`
supported subset; browser-only features such as CSS custom properties are better reserved for inline-only
SVG pipelines or resolved by the host before rasterizing.

Product-specific rules still belong in host code. For example, Zed-style accent token assignment,
theme color selection, and diagram-family-specific color semantics should be implemented as custom
`SvgPostprocessor` draft passes. `RootBackgroundPostprocessor` is the
narrow exception for a common host canvas need: it rewrites only the root `<svg>` inline
`background-color`, preserving all Mermaid-owned diagram colors.

Binding consumers can pass bounded Mermaid defaults through `options_json.site_config` without
embedding an init directive into the diagram source:

```json
{
  "site_config": {
    "theme": "base",
    "themeVariables": {
      "mainBkg": "#111827",
      "nodeTextColor": "#f8fafc"
    }
  }
}
```

General bindings reject `site_config.themeCSS`, `site_config.secure`, `svg.scoped_css`,
`svg.scopedCss`, `svg.css_override_policy`, and `svg.cssOverridePolicy`. Raw CSS, the protected
Mermaid key set, and cascade-priority changes are host-capability decisions rather than portable
options data. A trusted Rust or native CLI host may still construct `ScopedCssPostprocessor` and
select `CssOverridePolicy` directly, where it owns selector scoping, sanitization, palette
semantics, and renderer compatibility. One-shot bindings, reusable constructors, and request
overlays cannot opt into those capabilities.

Use top-level `background` in binding requests to replace the base canvas paint. Theme textures
remain visible over paint with nonzero opacity. A fully transparent background suppresses the
textures so the host surface shows through. The `svg.root_background_color` option sets the root
SVG's inline CSS background and applies when top-level `background` is omitted.

Core SVG output leaves the root background unset, matching `mermaid.render`. Theme variables
such as `background` and `edgeLabelBackground` continue to control diagram-owned styling; they
do not implicitly paint the canvas. Set `SvgOutputPolicy.root_background_color` (or add a
`RootBackgroundPostprocessor`) when the host needs an explicit white, transparent, or custom
canvas. Native CLI `render` follows the same default and accepts `--background`; the
`mmdc` compatibility command keeps its explicit white default and accepts `--backgroundColor`.
[Raster export options](RASTER_OUTPUT.md#png-and-jpeg) control PNG compositing. PDF uses its own
export options for page paint.

Binding consumers can opt into generic duplicate-fallback cleanup without writing a Rust
postprocessor:

```json
{
  "svg": {
    "pipeline": "resvg-safe",
    "drop_native_duplicate_fallbacks": true
  }
}
```

`resvg-safe` includes structural cleanup for generated fallback groups tied to native SVG
`<switch>` text fallbacks. `drop_native_duplicate_fallbacks` applies that same proven source
relationship to `readable` when a host keeps the original `<foreignObject>` labels. Other generated
labels are preserved: equal text or positions do not establish equivalent background, typography,
or visibility.

Generated label references stay beside their source `<foreignObject>` under the original SVG ancestors.
That preserves transform order, nested viewport clipping, opacity, visibility, and paint order,
including rotated Swimlane headers. Resolved text and background styles are explicit so node-shape
CSS does not recolor the generated label. Label primitives live in root definitions and are painted
through local SVG references; this keeps them outside node-shape selectors even in resvg's limited
CSS cascade. Source classes are inert metadata, and source IDs are not
duplicated. A native `<switch>` fallback keeps the switch's presentation context when converted to
an unconditional group.
Generated label IDs use the source root's diagram namespace and avoid existing IDs, so separately
named diagrams can retain distinct local references when embedded together.

Fallback text stays native SVG text. The original foreignObject rectangle is represented by an
invisible geometry rectangle, and its viewport clips visible overflow by default. Native glyph
bounds may still enlarge a group's geometric bounding box, so `objectBoundingBox` clip or mask
resources can retain a font-dependent residual. This fallback does not replace the native SVG
consumer's font or bounding-box engine. Resvg-safe admission continues to reject embedded SVG
images; its raster-image and resource contracts are unchanged.
Geometry validation covers SVG transform lists and compatible CSS matrices. Unit-based CSS
transforms remain consumer-resolved instead of being interpreted by a second CSS geometry engine.
