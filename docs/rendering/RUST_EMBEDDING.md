# Embedding Merman in a Rust application

For 0.13.0 use `merman = "0.13.0"`. Before publication, point at a sibling checkout.

```toml
[dependencies]
merman = { path = "../merman/crates/merman" }
```

`Renderer::new()` and `SvgRequest::default()` use Auto. All 35 bare families produce
`NativeCompact`. Shoal handles 11 by default, Mindmap uses TidyTree and the remaining
families use their own layouts. Auto uses SVG text and solid Sankey links when neither the
host nor the author explicitly selected HTML or a link color.

Run the snippets in a function returning `Result<(), Box<dyn std::error::Error>>`.

```rust
use merman::{Renderer, svg::SvgOutputProfile, theme::BuiltinPreset};

let source = "flowchart LR\nReview -->|approve| Publish";
let output = Renderer::new().render_svg(source)?;
assert_eq!(output.output_profile(), SvgOutputProfile::NativeCompact);
let studio = Renderer::builder()
    .with_theme_preset(BuiltinPreset::Studio, None)
    .build()?;
let illustration = studio.render_svg(source)?;
println!("{}", illustration.svg());
```

Native presets such as Studio and Monograph automatically cut edge shafts around labels.
[Theme v2](custom-diagram-themes.md) · [Upgrade from 0.12.x](../release/V012X_TO_V0130_UPGRADE_GUIDE.md)

## Choosing an Input and Output

| Where the diagram goes | Mermaid source to output | Features and prerequisites |
| --- | --- | --- |
| Browser or WebView with HTML-rich labels | `render_svg` with Auto fallback | Add `parity-svg` |
| SVG viewed without the original fonts | `render_outlined_svg` | `outlined-svg` and [native fonts](#native-export-fonts) |
| Fixed markup or SVG for resvg/usvg | `render_svg_with` using static generation for fixed markup or `SvgPipeline::resvg_safe()` for resvg | Add `parity-svg` for the Parity emitter |
| Image file or vector PDF | `render_png`, `render_jpeg`, or `render_pdf` | `png`, `jpeg`, or `pdf` and [native fonts](#native-export-fonts) |
| Canvas or GPU painter | `render_draw_list` or `render_draw_list_json` for admitted scenes across all 35 families ([DrawList v1 guide](DRAW_LIST.md)) | `native-compact` |
| Terminal or plain-text log | `render_ascii` with ASCII or Unicode options | `ascii` |

The facade takes Mermaid source as `&str`. To reuse parsed source, see
[prepared rendering](#redraw-unchanged-source-in-development-builds). For an existing SVG file,
see [CLI conversion](../../crates/merman-cli/README.md#existing-svg-input). See the
[SVG output pipeline](SVG_OUTPUT_PIPELINE.md) for viewer requirements and the
[runnable examples](../../crates/merman/examples/README.md) for each Rust entry point.

### Native export fonts

Outlined SVG, PNG, JPEG, and PDF rendering from Mermaid source need fonts at render time. Enable
`system-fonts` on a host with usable installed fonts, or enable `native-fonts` and supply a
`NativeFontContext` from explicit font bytes. The `bundled-fonts` feature provides bytes you can
use to build that context.

## Choose a Renderer entry point

1. **One-shot defaults.** Call `Renderer::new().render_svg(source)?` or choose the typed output
   method in the table. The one-argument methods use bounded defaults and expect a diagram.
2. **Shared defaults.** Keep one renderer around when several calls share a theme, pipeline,
   fonts, or background. Configure it with
   `Renderer::builder().with_native_theme(theme).with_svg_pipeline(pipeline).build()?`.
   With `native-fonts`, use `with_native_font_context(fonts)?` to share the fonts used for layout
   and native export. Call it after `with_svg_environment` if you supply your own environment.
3. **Per-request overrides.** Copy `renderer.default_svg_request()` and set `with_pipeline`,
   `with_environment`, `with_layout`, or `with_options` before calling `render_svg_with` with an
   `OperationControl`. For PNG, JPEG, and PDF, the target request's `with_svg` and `with_options`
   set the graphical and export options. Use `renderer.render(RenderRequest::new(source, target,
   control))` to set the input policy for one operation. Parsing is strict by default. To handle
   undetected graphical input as `Ok(RenderOutput::Svg(None))`, set `ParseOptions::lenient()` on
   the request. ASCII rendering returns `RenderError::NoDiagram` when no diagram is present.

The typed `*_with` methods use the target settings you pass. Copy the renderer's default request
to retain shared settings, or start with a fresh request for independent settings. All typed
helpers apply the builder's input policy together with any stricter ceilings from
`Renderer::with_resource_policy`. Graphical `*_with` methods also apply the supplied environment's
input ceilings. Use `RenderRequest::with_resource_policy` for an explicit input policy on
`Renderer::render`.

## Select languages, outputs, and layout backends

Select `diagram-*` families, one or more producers, and the layouts your documents need.
`layout-shoal` and `layout-shoal-flat` are independent of `svg`. For a lean preview, disable
defaults and select `lean-flowchart,layout-shoal,lean-compact-svg`. Call
`Renderer::new().render_compact_svg(source)?`. [Feature catalog](../FEATURES.md)

### Choose Parity or hand-drawn SVG

```toml
merman = { version = "0.13.0", features = ["parity-svg", "layout-mermaid-legacy", "rough-svg"] }
```

```rust
use merman::{Renderer, svg::SvgOutputProfile};

let source = "flowchart LR\nA --> B";
let legacy = Renderer::parity_v12().render_svg(source)?;
let current = Renderer::builder()
    .with_output_profile(SvgOutputProfile::MermaidV12Parity)
    .build()?;
let markup = current.render_svg(source)?;
let sketch = Renderer::new().render_svg("---\nconfig:\n  look: handDrawn\n---\nflowchart LR\nA --> B")?;
```

`parity_v12()` selects `CompatibilityPolicy::Mermaid12`, disables implicit Shoal and requests
Parity. The builder example keeps Mermaid 13 semantics. `layout-mermaid-legacy` supplies Dagre,
Cytoscape and EPL-2.0 ELK. Select only required engines for a narrower build. `rough-svg` adds
hand-drawn and sketch geometry independently. Both optional SVG features leave bare Auto requests
on Compact.

### Export directly from the scene

```toml
merman = { version = "0.13.0", features = ["png", "pdf", "bundled-fonts"] }
```

```rust
use merman::svg::export::{NativeFontContext, bundled_font_data};
use merman::{OperationControl, Renderer};

let fonts = NativeFontContext::from_font_bytes(
    bundled_font_data(),
    Default::default(),
    &OperationControl::new(),
)?;
let renderer = Renderer::builder()
    .with_native_font_context(fonts)?
    .build()?;
let png = renderer.render_png("flowchart LR\nA --> B")?;
let pdf = renderer.render_pdf("flowchart LR\nA --> B")?;
```


DirectPaint uses the scene and font context directly. This recipe works without `parity-svg`.
Add that feature for `SealedSvg` fallback or retained `RenderedDocument` exports. Check
`pdf.export_report().tree_source` to see which path ran. [Export guide](RASTER_OUTPUT.md)

## Set an application layout default

For mixed documents, keep `Renderer::new()` or set the preference on a builder.
With default features, this uses Shoal for Flowchart and the native layout for Pie.

```rust
use merman::{Renderer, svg::SvgProfilePreference};

let renderer = Renderer::builder().prefer_shoal_layout().build()?;
let request = renderer.default_svg_request();
assert!(request.prefers_shoal_layout());
assert_eq!(request.profile_preference(), SvgProfilePreference::Auto);
let flow = renderer.render_svg("flowchart LR\nA --> B")?;
let pie = renderer.render_svg("pie\n  \"Ready\" : 3")?;
```

`request.with_environment(services)` preserves the request's profile and layout preferences.
`SvgRequest::from_environment(services)` starts a new request with the supplied preferences.
Installing a custom engine with `with_presentation_engine` replaces inherited presentation
settings. Apply the desired site config and compatibility policy to that engine.
Use `fast_defaults()` before individual overrides. For Mermaid 12 replay, start with
`parity_v12_defaults()` and enable `parity-svg,layout-mermaid-legacy`.

### Require Shoal for a Flowchart-only renderer

This development build selects Shoal as the only graph engine for Flowchart SVG.

```toml
[dependencies]
merman = { path = "../merman/crates/merman", default-features = false, features = ["native-compact", "diagram-flowchart", "layout-shoal"] }
```

```rust
use merman::{LayoutBackend, Renderer};

let renderer = Renderer::builder()
    .with_site_layout(LayoutBackend::Shoal)
    .build()?;
let svg = renderer.render_svg("flowchart TD\nA[Start] --> B[Done]")?;
println!("{}", svg.svg());
```

`with_site_layout` and `with_default_layout` both set an explicit root layout for every
diagram. Mermaid 13 rejects unsupported combinations such as Pie with Shoal. Use
`with_site_config` with a `MermaidConfig` to set a family-specific default such as
`flowchart.layout`. Document frontmatter and directives still follow Mermaid's configuration
precedence. A document override can request a different engine and will need that engine's feature.
Mindmap defaults to `tidy-tree`. Set `layout: shoal` for layered Mindmap or obstacle-aware EventModeling routing.

Mindmap displays a frontmatter `title` above the tree and uses it as the SVG accessible name.
To draw a Mindmap node icon such as `::icon(lucide:star)`, register the corresponding Iconify
pack on the render environment with `with_icon_registry`. Matching icons reserve space alongside
the measured label and render as self-contained SVG.

`with_output_profile(SvgOutputProfile::NativeCompact)` selects compact standalone SVG where the
`native-compact` feature and diagram support it. Use `renderer.default_svg_request()` to preserve that choice on a low-level call.
For standard PNG, JPEG and PDF exports, keep Auto to admit DirectPaint.

For canvas rendering, `DrawListRequest::with_expand_markers(true)` replaces endpoint marker
references and edge layer tables with paths in painter order. Replay each path's local clips
in group coordinates and intersect them with the group clip and any shaft window. A shaft
window subtracts the union of its rectangular and circular cutouts. The default retains the
marker table and edge layer references in DrawList v1.

Use `Renderer::render_draw_list_json_with` for a source string or
`Renderer::render_prepared_draw_list_json` for a `PreparedSource`. Both use the request's
`max_layout_json_bytes` limit. The typed render API also accepts `RenderTarget::DrawListJson`.

For a defaults-off build that previously depended on Dagre, add `layout-dagre`. With a host allowlist,
include `RenderCapabilityPolicy::deny_all().with_allowed(RenderCapability::LayoutDagre)` in the
policy installed through `SvgEnvironment::with_capability_policy`, along with any other capabilities
your application needs. [Feature recipes](../FEATURES.md#svg-without-general-purpose-layout-engines)

## Embed canonical semantics without presentation

For a host that only inspects Flowchart, Sequence and State, disable defaults and select exactly
those three families:

```toml
[dependencies]
merman = { path = "../merman/crates/merman", default-features = false, features = [
    "diagram-flowchart", "diagram-sequence", "diagram-state",
] }
```

```rust
use merman::model::SemanticDiagramModel;
use merman::{OperationControl, Renderer, SemanticParser};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let renderer = Renderer::new().with_semantic_parser(SemanticParser::new());
    for source in [
        "flowchart TD\nA --> B",
        "sequenceDiagram\nAlice->>Bob: Hello",
        "stateDiagram-v2\n[*] --> Ready",
    ] {
        let artifact = renderer
            .parse_semantic(source, OperationControl::new())?
            .ok_or("no Mermaid diagram detected")?;
        match artifact.model() {
            SemanticDiagramModel::Flowchart(_) => println!("Flowchart"),
            SemanticDiagramModel::Sequence(_) => println!("Sequence"),
            SemanticDiagramModel::State(_) => println!("State"),
            _ => return Err("unexpected semantic family".into()),
        }
        println!("diagram type: {}", artifact.metadata().diagram_type);
    }
    Ok(())
}
```

`Renderer::parse_semantic()` and `RenderRequest::semantic()` yield a lean `SemanticArtifact`
with `SemanticMetadata` and a canonical `SemanticDiagramModel`. `SemanticParser` is also available
directly through `merman-core` with the same family selectors. Configure semantic and ordinary
ASCII requests with `with_semantic_parser(SemanticParser::new().with_site_config(config))`, where
`config` is a `MermaidConfig`.

Full Mermaid processing is a separate capability. `presentation` exposes `MermaidEngine`,
`PresentationMetadata` and `PresentationArtifact`; `svg` enables it automatically. Use
`Renderer::prepare_presentation()` or `RenderRequest::presentation()` when an operation needs
effective presentation configuration or a later graphical target. A lean semantic artifact has
no compatibility JSON or promotion to a graphical artifact; request a separate full parse from
the source for graphical output. `PresentationArtifact::into_prepared_source()` retains a full
parse for independently controlled redraws.

Select `compat-json` explicitly for `MermaidEngine`'s Mermaid-compatible JSON APIs or
`PresentationArtifact::compatibility_json()`. It implies `presentation`; `svg` alone does not
expose the facade's compatibility JSON projection. The old `Engine` and `ParseMetadata` aliases
are removed; use `MermaidEngine` and `PresentationMetadata` for their full counterparts.

Semantic and ordinary ASCII operations do not evaluate visual theme programs, even when
presentation is compiled. Source-config admission, semantic configuration and sanitization still
apply. An admitted color that fails visual theme evaluation can therefore succeed for semantic
inspection or ASCII while full presentation returns the theme error.

## Replace the previous renderer

Enable `parity-svg` for this CSS postprocessing example.

The former `HeadlessRenderer` and its source-to-SVG methods are replaced by `Renderer::render`. Keep reusable engine configuration on the renderer and per-output settings on `SvgRequest`:

```rust
use merman::SourcePresentationConfig;
use merman::svg::{CssOverridePostprocessor, SvgPipeline};
use merman::{
    MermaidEngine, OperationControl, ParseOptions, RenderOutput, RenderRequest, Renderer,
    SvgRequest,
};

fn render_for_host(
    source: &str,
    config: SourcePresentationConfig,
    diagram_id: String,
) -> Result<Option<String>, Box<dyn std::error::Error>> {
    let renderer = Renderer::new()
        .with_presentation_engine(MermaidEngine::new().with_site_config(config));
    let mut request = SvgRequest::default();
    request.options.diagram_id = Some(diagram_id);
    request.pipeline = Some(
        SvgPipeline::resvg_safe()
            .with_postprocessor(CssOverridePostprocessor::strip_existing_important()),
    );
    let output = renderer.render(
        RenderRequest::svg(source, OperationControl::new(), request)
            .with_parse_options(ParseOptions::lenient()),
    )?;
    let RenderOutput::Svg(svg) = output else {
        unreachable!("SVG requests return SVG output");
    };
    Ok(svg.map(|svg| svg.svg().to_owned()))
}
```

`MermaidEngine::with_site_config` requires `merman::SourcePresentationConfig`. Wrap an
existing `MermaidConfig` with `SourcePresentationConfig::from_config(config)`, or construct the full
config with `SourcePresentationConfig::from_value(value)`. `with_presentation_engine` installs full
configuration, detectors and custom adapters independently of `with_semantic_parser`; it does
not replace the parser used by semantic or ordinary ASCII requests.

`MermaidConfig::as_value` and the config views available to custom detectors use the host's
`serde_json::Value` object order. Merman keeps authored order in the typed fields that use it for
rendering. For a programmatically built Usecase table, populate `UsecaseJsonNode::property_order`
to control the order of object rows.

Reuse the configured `Renderer` across calls when site configuration and defaults are shared; construct a fresh request and operation control for each operation. Clone the operation control for the task that cancels it. Return or classify parse errors, cancellation, resource exhaustion, and missing capabilities separately. A successful `None` means no diagram was detected, not that a failed operation was ignored.

`SvgPipeline::resvg_safe()` prepares SVG for the supported resvg/usvg path, including conversion of HTML labels. The CSS override postprocessor is useful when the host deliberately supplies final styles; omit it when those overrides are not part of the integration. Give co-located SVGs IDs that remain unique after `sanitize_svg_id()` normalization. A resvg-compatible artifact does not authorize arbitrary browser navigation or host DOM insertion; browser hosts should use the owning browser admission APIs.

Sequence scopes its generated actor IDs to the diagram, with distinct glyph and control marker IDs
for the top and mirrored rows. Within a Sequence diagram, `data-id` identifies the participant and
`data-et` distinguishes the participant from its lifeline. ZenUML participant groups use
`data-participant` for the source name, and each cloud icon occurrence owns its SVG definitions and
fragment references.

## Redraw unchanged source in development builds

Use `Renderer::prepare_source(PrepareSourceRequest::new(source, control))` once and
`Renderer::render_prepared(&prepared, target, fresh_control)` for each output. The
[complete example](../../crates/merman/examples/redraw_prepared.rs) changes layout width without
reparsing. Preparation freezes semantics, effective configuration and parse-time dates/IDs; prepare
again when those inputs must change. Each output has fresh cancellation, input admission, layout
work and output runtime state. A failed redraw does not poison another redraw.

`prepare_source` uses the full presentation path and requires `presentation`. To retain an
already prepared full artifact, call `PresentationArtifact::into_prepared_source()`.

Changing `SvgRequest.layout` or measurement services starts another layout; a prepared source is
not a layout cache. Completed results own their public data after the snapshot is dropped.
Use `RenderedDocument` instead when reusing one completed SVG across graphical exports.
The [migration reference](../migrations/render-reuse-host-integration.md#reuse-parsed-source-in-rust)
also covers `prepare(&parsed, ...)`, artifact lifetimes and the removed arbitrary-JSON layout handoff.

## Consume Sequence drawing geometry in development builds

`RenderRequest::layout_json(...)` and a prepared source's `RenderTarget::LayoutJson` expose the
same owned layout projection. Current development builds extend `layout.SequenceDiagram` with
the geometry a native painter needs in addition to participant nodes, message edges, and lifelines:

| Field | Geometry |
| --- | --- |
| `frames` | Control-frame rectangles, control kinds and labels, and ordered section dividers for `else`, `and`, and `option`. |
| `activations` | Activation rectangles associated with participant IDs and nesting depth. |
| `boxes` | Participant-group rectangles and positioned group titles. |
| `title` | The positioned diagram title, when present. |

These positions come from the same layout preparation consumed by the SVG renderer. A host can
paint them directly without replaying the semantic message stream to reconstruct placement.
Coordinates use the existing participant/message layout space; retain negative coordinates and
apply the enclosing output viewport consistently. Text positions retain their documented anchor
conventions rather than representing glyph bounding boxes: box titles use a centered anchor,
while the diagram title uses a start anchor and alphabetic baseline. Rectangle coordinates are
top-left positions; section `y` values identify the divider strokes.

The added fields are omitted when empty or absent. Existing `nodes`, `edges`, `clusters`, and
`bounds` retain their meaning. Native hosts still own paint and must measure using the font stack
they will draw; geometric export does not embed fonts or reproduce a host's text shaping.
Rust consumers of the former `SequenceBlockLayout` and `block_layouts_by_id` should use
`SequenceDiagramLayout.frames` and each frame's `sections`. The cursor-replay intermediate type
is now private; the exported frame geometry includes its final keyword-width and critical-section
adjustments. Direct `SequenceDiagramLayout` literals must also initialize the new drawing fields.
See [`inspect_layout.rs`](../../crates/merman/examples/inspect_layout.rs) for the public request and
managed JSON writer, and the [prepared-source migration](../migrations/render-reuse-host-integration.md)
for source reuse and independent operation control.

## Example: an editor with a family allowlist

Applications that want to embed a bounded subset of diagram families without pulling in ELK or
math can disable default features and list only the allowed `diagram-*` selectors alongside `svg`
and the required layout engines:

```toml
merman = { path = "../merman/crates/merman", default-features = false, features = [
    "native-compact", "layout-shoal", "editor",
    "diagram-flowchart", "diagram-sequence", "diagram-class", "diagram-state",
    "diagram-er", "diagram-gantt", "diagram-pie", "diagram-git-graph",
    "diagram-mindmap", "diagram-timeline", "diagram-quadrant-chart",
    "diagram-xychart", "diagram-journey",
] }
```

These 13 logical families cover a typical documentation/editor allowlist (`graph`, State header
variants, and `xychart-beta` use the selector of their owning family). Replacing the explicit list
with `all-diagrams` retains every built-in parser; keeping a subset deliberately rejects other
languages with a structured unsupported-diagram error. Neither declaration adds ELK or math.

Parser-backed editor and analysis defaults use `SemanticParser` and do not evaluate visual
themes. They do not report visual theme color or theme-evaluation-limit diagnostics by default,
even when presentation or compatibility JSON is compiled. Hosts that need visual-theme validation
must request full presentation explicitly; a successful editor snapshot does not establish that a
graphical preview will succeed.

## Handle unavailable languages and backends

`RenderOutput::SvgPlan(Some(plan))` can report missing capabilities. Check `plan.is_ready()`
and inspect `plan.missing_capabilities()` before rendering. A ready plan still requires a valid
model, a compatible SVG producer and enough work budget. CoSE-Bilkent needs a root
and rejects a rootless Class model even when `layout-cytoscape` is available.

Known identities remain in `diagram_family_capabilities()` even when their parsers are not compiled. Use its implementation flags and `supported_diagrams()` for actual parser availability, not detection or header recognition alone. Strict parsing rejects an unavailable language; lenient parsing can produce an Error model and must not be used as proof that the language is supported. The facade diagnostic suggests `diagram-*` or `all-diagrams` only when its catalog confirms a known built-in parser is absent; the structured code remains `merman.parse.unsupported_diagram`.

A widened core dependency can have more parsers than a locally selected SVG or ASCII renderer. Check output planning and output-local capabilities too; enabling a parser elsewhere is not proof that this output has its family handler. Unknown or custom registry failures retain their original unsupported diagnostic.

Under Mermaid 13, an unavailable explicit layout fails before painting. Use
`UnsupportedLayoutBackend` for an unsupported engine and inspect `MissingCapability` for
missing or denied capabilities. Legacy registration fallback belongs to Mermaid 12 mode.

```rust
use merman::{RenderError, Renderer, svg::RenderError as SvgError};

fn render(source: &str) -> Result<String, RenderError> {
    match Renderer::new().render_svg(source) {
        Ok(output) => Ok(output.svg().to_owned()),
        Err(error @ RenderError::Svg(SvgError::MissingCapability { .. })) => {
            eprintln!("Cannot render this diagram with the current capabilities: {error}");
            Err(error)
        }
        Err(error) => Err(error),
    }
}
```

Explicit HTML labels, trusted `themeCSS` and `sankey.linkColor: gradient` need
`RenderCapability::ParitySvg`. `handDrawn` and `sketch` also need `RenderCapability::RoughSvg`.
Check the host allowlist as well as Cargo features.

Enable `layout-grid` alongside the Flowchart, Swimlane, Agentflow, Class, ER, Mindmap,
Requirement, State, or Usecase diagram feature.
Select Grid with `layout: grid` in Mermaid config or `LayoutBackend::Grid` in the Rust builder.
Grid uses the selected family's authored placements and preserves its diagram identity. An
explicit Grid request without a compiled adapter returns `UnsupportedLayoutBackend`. A host
that denies an available adapter gets `MissingCapability` for `layout-grid`.

Enable `layout-layered` alongside the Flowchart, Swimlane, Agentflow, Class, ER, Mindmap,
Requirement, State, or Usecase diagram feature.
Select Layered with `layout: layered` in Mermaid config or `LayoutBackend::Layered` in the Rust
builder. A recoverable Layered failure retries with Dagre when the operation can use
`layout-dagre`, and the SVG root reports `data-layout-fallback="dagre"`. Both attempts count
toward the operation's layout work limit.

Shoal can turn horizontal ER, Requirement, and Use Case layouts when a narrow `FitWidth`
request benefits from a vertical flow. The operation reports the resulting width and whether
it still overflows the requested container.

With `layout-shoal`, a Rust host that repeatedly lays out flat or compound layered graphs can
clone an environment created with `SvgEnvironment::with_shoal_scratch_reuse`. This applies to
natural-width and `FitWidth` layouts. The environment and its clones share one idle slot for up
to 64 KiB of empty row storage. Output geometry, cancellation, and resource accounting belong to
each operation. Preview frames keep their own storage. Scratch reuse is off by default.

## Review presentation and host services

Core SVG leaves the background unset. Set `SvgOutputPolicy.root_background_color` for opaque artwork.

With `native-fonts`, install a reusable `NativeFontContext` through
`SvgEnvironment::with_native_font_context`. `Renderer` creates a font context for each layout.
In development builds, that context retains the system faces selected during the operation.
For a retained document, enable `parity-svg`, use `RenderRequest::document` and call `export_png`, `export_jpeg`,
or `export_pdf` on the resulting `RenderedDocument` with the corresponding codec feature enabled.

An external painter that calls `apply_to_usvg_options` on the original context can query system
fonts again, even with the same `usvg` version. For independent SVG parsing, give layout and
painting the same explicit font bytes and family stack, as in the example below.
[Font selection and fallback](../../crates/merman-export/README.md#selection-and-fallback-order)

For Mermaid-compatible semantic JSON, enable `compat-json` and retain the returned
`ManagedSemanticJson` owner. Retain managed layout results too, using their maintained JSON
writers rather than raw recursive serde. Canonical semantic inspection exposes typed models.

Review geometry snapshots and DOM selectors when changing profiles. Compiled ELK dependencies
carry their distribution notices even if the application uses Shoal at runtime.

Default SVG measurement is deterministic and font-agnostic. For applications that measure in their display toolkit, `DeterministicTextMeasurer::with_width_callback(...)` accepts widths of complete candidate strings and lets Merman own wrapping. Use a host provider when measurement can fail. Test titles, multiline labels, Unicode and zoom in the final display stack. See the [monospace callback example](../../crates/merman/examples/render_svg_monospace.rs).

The default runtime is deterministic. Enable and select native clock, time-zone, or random adapters only when the host needs them. In particular, date-dependent Gantt output should be tested with an explicit deterministic or native policy. Apply resource limits at the operation boundary and keep host scheduling, document versions, and retained caches in the host. See the [resource-policy host guide](../integrations/RESOURCE_POLICY.md) and [host integration recipes](../../crates/merman/examples/README.md#host-integration-recipes).

### Match standalone SVG labels to resvg fonts

`SvgPipeline::resvg_safe()` preserves the source label viewport when converting HTML to SVG text.
The default estimate for the 14 px bold Class title `Animal` in issue #331 was 39.2 px, while
native measurement with Arial Bold gave 46.68 px. A downstream painter that chooses the wider
face can clip the last letter. State transition labels and ER entity, attribute and relationship
labels use the same viewport mechanism. [Issue #331](https://github.com/Latias94/merman/issues/331)

When your application controls both stages, pass the font files to Merman **before layout** and
register the same faces in the external painter. Set Mermaid's `fontFamily` using the family
names stored in those files. If your theme sets `themeVariables.fontFamily`, use the same stack
there. Class and ER use the top-level setting for some width probes and the theme setting for
displayed labels. The example sets both explicitly.
For example, a Fontsource stylesheet can use `Recursive Variable`, while different Recursive files
register as `Recursive` or `Recursive Sans Linear Light`. A resvg process with system fonts can then
continue down the stack to Arial. Check the family in `fontdb::FaceInfo::families`
and include the weights, styles and glyph coverage the diagram uses. For WOFF or WOFF2 web
assets, obtain the corresponding native TTF or OTF files.

Run the example from the `0.11.0` checkout with the included Cousine regular and bold faces.
[Standalone resvg 0.50.0 example](../../crates/merman/examples/standalone_resvg/src/main.rs)

```sh
cargo run --manifest-path crates/merman/examples/standalone_resvg/Cargo.toml --target-dir target -- target/native-labels crates/merman-export/tests/fonts/Cousine-Regular.ttf crates/merman-export/tests/fonts/Cousine-Bold.ttf
```

The example writes `class.svg` and `class.png`. It reads each file once, passes identical bytes to
`NativeFontContext::from_font_bytes` and resvg, and takes the family names from resvg's font database.
Put a text family that covers the labels first. The example reports missing coverage or a glyph
that would require independent fallback. When a subset and a full face share the same family,
style and weight, supply the full face once. A TTC can already contain a face supplied as a TTF.
For path-based loading, `NativeFontOptions::with_font_file` also accepts font collections.
An independent resvg consumer parses the standalone SVG and registers the font bytes in its own
database. SVG references fonts by name.

In development builds after `0.11.0`, hosts that use Merman's parser can import `usvg` from
`merman_export::usvg` or `merman::svg::export::usvg`. Call
`let font_resolver = fonts.apply_to_usvg_options(&mut options);` and pass
`usvg::Resolvers { font: font_resolver.as_ref(), ..Default::default() }` alongside `&options` to
`usvg::Tree::from_str`. The re-export shares the `merman-usvg` package identity with the context
and exporters. With published `0.11.0`, the equivalent in-process API uses the upstream `usvg`
`0.47` dependency.

When `svg.evidence().native_font_diagnostics()` returns `Some(diagnostics)`, compare the PostScript
names in `diagnostics.selected_faces()` with the faces of the positioned glyphs in the consumer's
`usvg::Tree`. In development builds, `PostScriptName#N` gives the face index `N` in the font bytes
used for measurement. For example, a standalone snapshot can report `PingFangSC-Regular#0` for a
face at index 3 in the installed TTC. Compare indices only when both stages use identical font bytes.

For the bold Class title, the `0.11.0` example and resvg 0.50 request `wght=700`. For CSS normal,
the `0.11.0` example's upstream usvg 0.47 uses the font's default axis position, while resvg 0.50
and Merman's development renderer request `wght=400` when no native instance supplies a weight.
Separate consumers can select different fonts, fallbacks, or OpenType coordinates. Supply the same
explicit static Regular and Bold faces to keep those choices fixed across applications. With the
weight-only Recursive file, FontTools can produce both instances from the same source.
[Merman font instance handling](../../vendor/usvg/UPSTREAM.md)

```sh
fonttools varLib.instancer Recursive.ttf wght=400 -o Regular.ttf
fonttools varLib.instancer Recursive.ttf wght=700 -o Bold.ttf
```

Even with a matching face, italic or overhanging glyphs can extend past their text advance.
ER, Class, State, and Usecase emit `overflow: visible` on positive-size HTML label viewports (and
preserve that rule in `resvg-safe` nested SVG viewports) so fallback glyphs are not hard-clipped;
other families clip ink that crosses their source viewport boundary.
