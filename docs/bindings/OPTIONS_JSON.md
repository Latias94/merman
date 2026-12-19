# Binding Options JSON

Status: experimental shared binding contract.

This guide owns the shared JSON input reference. Parsing and request overlays are implemented by
[`merman-bindings-core`](../../crates/merman-bindings-core/src/common.rs);
[resource contracts](../../crates/merman-bindings-core/src/resource_contract.rs) own limit metadata
and generated builders. Transport guides own language-specific invocation and error types.

All public binding surfaces accept an optional `options_json` string. Passing null, `None`, `nil`,
or an empty string uses defaults. The same JSON contract is shared by the C ABI, Android JNI, Apple
Swift, Flutter/Dart FFI, and Python UniFFI package.

Reusable engines keep construction options as an immutable baseline. Each operation may supply
request options that deeply merge over that baseline: nested objects merge recursively, while
arrays and scalar leaves replace the baseline value. Request-local overrides do not mutate later
operations. The `theme` field is an exception: it replaces the complete selection, rather than
merging its document or appearance with the baseline. Runtime policy is engine-owned, so reusable
requests cannot set it; one-shot operations may select it while constructing their temporary engine.
Resource options are deliberately
stricter: a request may only tighten the constructor's artifact-wide resource ceiling, and an
explicit limit must belong to the selected operation.

Schema `4` rejects unknown top-level fields and unknown fields in compiled option objects so a typo
or removed path cannot be silently ignored. Invalid JSON, invalid UTF-8,
unsupported enum values, or non-finite numeric values return binding errors instead of panicking.
Omitting `version` selects schema `4`. Update explicit version `3` requests to version `4` and
replace any `theme.recipe` or `theme.spec` selection with a Theme v2 preset or document.

## Full Shape

This is a cross-operation field reference, not a request to copy in full. Omit `resources.limits`
to inherit the selected profile; supply only intentional overrides supported by the operation.
Query the loaded resource catalog instead of copying numerical profile defaults into host code.

```json
{
  "version": 4,
  "compatibility": "mermaid-13",
  "runtime_policy": "deterministic",
  "fixed_today": "2026-02-15",
  "fixed_local_offset_minutes": 0,
  "site_config": {
    "theme": "base",
    "themeVariables": {
      "mainBkg": "#111827",
      "nodeTextColor": "#f8fafc"
    }
  },
  "parse": {
    "suppress_errors": false
  },
  "ascii": {
    "charset": "unicode",
    "graphPresentation": "strict",
    "defaultDirection": "leftRight",
    "colorMode": "plain",
    "sequenceMirrorActors": false,
    "xychartVerticalPlotHeight": 5,
    "xychartCategoryBandWidth": 3,
    "xychartHorizontalPlotWidth": 10,
    "relationSummaryDiagnostics": false,
    "theme": {
      "foreground": "#e5e7eb",
      "background": "#111827",
      "line": "#94a3b8",
      "accent": "#60a5fa",
      "muted": "#9ca3af",
      "surface": "#1f2937",
      "border": "#475569"
    }
  },
  "layout": {
    "container_width": 1024,
    "container_height": 768,
    "screen_available_width": 1440
  },
  "environment": {
    "text_measurement": "deterministic",
    "math_renderer": "none"
  },
  "resources": {
    "profile": "interactive",
    "limits": {
      "max_source_bytes": 2097152,
      "max_model_items": 32000,
      "max_model_text_bytes": 2097152,
      "max_model_nesting_depth": 256,
      "max_layout_work_units": 14100000,
      "max_svg_elements": 250000,
      "max_svg_bytes": 25165824,
      "max_document_diagrams": 256,
      "max_ascii_grid_cells": 250000,
      "max_ascii_layout_work_units": 2000000,
      "max_ascii_document_cells": 250000,
      "max_ascii_output_bytes": 16777216,
      "max_ascii_grapheme_bytes": 4096,
      "max_ascii_nesting_depth": 256,
      "max_raster_width": 4096,
      "max_raster_height": 4096,
      "max_raster_pixels": 16777216,
      "max_embedded_image_bytes": 16777216,
      "max_total_embedded_image_bytes": 33554432,
      "max_embedded_image_pixels": 16777216,
      "max_total_embedded_image_pixels": 33554432,
      "max_pdf_filter_image_pixels": 33554432
    }
  },
  "lint": {
    "profile": "recommended",
    "enable_rules": [
      "merman.authoring.flowchart.explicit_direction"
    ],
    "disable_rules": [
      "merman.authoring.config.prefer_init_directive",
      "merman.git_graph.duplicate_commit_id"
    ],
    "rule_severities": [
      {
        "rule_id": "merman.block.width_exceeds_columns",
        "severity": "hint"
      }
    ]
  },
  "svg": {
    "diagram_id": "my-diagram",
    "pipeline": "parity",
    "root_background_color": "#0f172a",
    "drop_native_duplicate_fallbacks": false
  },
  "raster": {
    "scale": 2,
    "matte": "#ffffff",
    "fit_to": {
      "width": 1200
    }
  },
  "jpeg": {
    "quality": 85
  },
  "pdf": {
    "page_paint": "transparent",
    "page_policy": {
      "kind": "fit-css-width",
      "max_width_px": 1200
    }
  },
  "theme": "studio",
  "background": "transparent"
}
```

Every field is optional.

## Top-Level Fields

| Field | Type | Default | Notes |
| --- | --- | --- | --- |
| `version` | integer | `4` | Current options-schema version. Earlier versions are rejected. Omitting the field selects the current grammar; durable integrations should send `4` explicitly and use a matching runtime artifact. |
| `compatibility` | string | `mermaid-13` | `mermaid-13` or `mermaid-12` (aliases `mermaid13`/`mermaid12`/`v13`/`v12`). Selects the input compatibility policy across parse, analysis, ASCII, and render. Setting `mermaid-12` disables implicit Shoal when `layout.prefer_shoal` is omitted, rejects `svg.profile: "compact"`, and routes lean/slim compact renderers to the complete SVG renderer. Fixed during `prepare_source`. |
| `runtime_policy` | string | `deterministic` | `deterministic` or `native`. The native policy is an explicit opt-in and fails with a typed missing-capability error unless the artifact contains the required system clock, time-zone, and random adapters. |
| `fixed_today` | string | selected policy date | Overrides the selected policy's local "today" date with a canonical signed-32-bit civil date. Years `0000` through `9999` use `YYYY-MM-DD`; later years use `+YEAR-MM-DD`, and negative years use `-YEAR-MM-DD`. The deterministic policy otherwise uses `1970-01-01`; the native policy reads the system date. |
| `fixed_unix_millis` | integer or null | selected policy instant | Exact Unix milliseconds in JavaScript Date's inclusive range `[-8640000000000000, 8640000000000000]`. Derives the local date through the selected time zone and preserves time of day. Cannot be combined with a non-null `fixed_today`. |
| `fixed_local_offset_minutes` | integer | selected policy time zone | Replaces the selected policy's time-zone rules with one fixed offset in minutes. The deterministic policy otherwise uses UTC; the native policy uses discovered system time-zone rules. |
| `theme` | string, object, or null | none | Native preset ID, Theme v2 document, or a selection object. `none` or null clears it. |
| `background` | string or null | none | Solid CSS color for the graphical canvas base. |
| `export_matte` | string or null | target default | Opaque matte for PNG, JPEG, or PDF. |
| `site_config` | object | defaults | Mermaid site configuration merged onto the pinned Mermaid defaults before diagram directives are applied. |
| `parse` | object | defaults | Parse behavior. |
| `ascii` | object | defaults | ASCII/Unicode text rendering behavior. |
| `layout` | object | defaults | Per-request layout container dimensions. |
| `environment` | object | defaults | Public selection of operation-owned text measurement and optional math rendering. |
| `resources` | object | `interactive` | Operation-specific source, model, layout, text, SVG, geometry and native-export budgets. |
| `lint` | object | none | Lint rule enable/disable and severity overrides shared across analysis consumers. |
| `svg` | object | defaults | SVG postprocessing behavior. |
| `raster` | object | defaults | Shared PNG/JPEG scale, matte, and fit-box behavior. Requires a compiled PNG or JPEG output. |
| `jpeg` | object | defaults | JPEG-specific encoding behavior. Requires the compiled JPEG output. |
| `pdf` | object | defaults | PDF page-paint and sizing behavior. Requires the compiled PDF output. |

## Runtime Policy

Omitting `runtime_policy` always selects `deterministic`, regardless of which system adapters were
compiled into the artifact. That policy uses Unix epoch time, UTC, a fixed operation seed, and no
timing instrumentation. This makes identical options reproducible across native artifacts, WASM,
and hosts with different local settings.

Set `"runtime_policy": "native"` only when the operation should consult the host clock, complete
system time-zone rules, and random source. Compiling system adapters makes the policy available; it
does not select it. An artifact missing any required adapter rejects the native policy at engine
creation with a typed missing-capability error instead of silently falling back to deterministic
state. Native timing instrumentation remains a separate explicit capability and is not enabled by
the native policy.

Generic binding operation metadata records the selected policy as
`"runtime_policy": "deterministic"` or `"runtime_policy": "native"`. Hosts should retain that
metadata with rendered or analyzed output when reproducibility matters.

Data-only helpers request bytes before execution and do not build or serialize operation metadata.
Web `renderSvg` and its host-text-measurer variant use that route; `renderSvgResult` retains the
complete result. Node `renderSvg`/`renderSvgSync` and SVG-plan string helpers use the same route.
The Node wire request's optional `include_metadata: false` selects a success result containing
`operation_id`, `media_type` and `data`, with no `metadata_json`; omission retains the full
`executeOperation` result. Both routes share option admission, strict errors, cancellation and
timeout handling. There is no metadata fallback on the string route, so SDK and runtime artifacts
must match.

Explicit fit-width results also include `layout_adaptation` metadata with `mode`,
`requested_width`, `actual_width`, and `overflowed`. Layout JSON places this observation under
`meta.layout_adaptation`. For SVG results, supported Shoal families report the emitted `viewBox`
width in SVG units. Terminal `output_plan` and theme evidence are reported independently.
Absent/default adaptation omits the observation. Native wrappers retain it in their existing
complete metadata JSON.
[Headless layout](../rendering/HEADLESS_LAYOUT.md#explicit-kanban-width-adaptation)

Successful SVG results from supported Shoal families can carry `shoal_layout_frame` metadata.
Pass that object back as `layout.previous_shoal_frame` for the next edit of the same diagram.
In per-request options, this field replaces the entire inherited frame. Pass `null` to clear it.
`layout.capture_shoal_frame: false` applies the previous hints without returning a new frame.
Treat frames as experimental placement state scoped to the preview session. Capture omits frames
that would leave less than 4 KiB for the enclosing options JSON and its other fields.

PNG and JPEG operations also include an `output_plan` object with requested and effective pixel
dimensions and scale. PDF operations include requested and effective filter-image scale and pixel
counts. ASCII operations include the selected projection and encoding, primary and emitted
dimensions, width/layout profiles, and viewport fallback outcome. A true `limited` flag means the
selected resource ceiling reduced a raster or filter-image plan; hosts should report the effective
values rather than assuming the request was applied unchanged.

## Fixed Time Options

`fixed_today`, `fixed_unix_millis`, and `fixed_local_offset_minutes` are host-level deterministic
controls for diagrams whose semantics depend on local time. Gantt uses them for date parsing,
relative fallback dates, and the today marker. They apply to parse JSON, layout JSON, SVG rendering,
validation, and ASCII entry points that parse Mermaid source through the shared engine. These
values override the selected runtime policy; they do not switch a deterministic engine to the
native policy.

Use `fixed_today` for a date-only override: it freezes the clock at that date's local midnight.
Use `fixed_unix_millis` for an exact host-captured instant, including its time of day. Only one
selector may be non-null. In reusable engines, switching selectors requires clearing the inherited
one with null in the same request. Prepared sources retain the captured instant; changing it
requires preparing a new source.

A browser host can capture its instant and current UTC offset once for a render operation:

```ts
const instant = new Date();
const options = {
  version: 4,
  fixed_unix_millis: instant.getTime(),
  fixed_local_offset_minutes: -instant.getTimezoneOffset(),
};
```

Retain these options for related parse/layout diagnostics and later exports. The offset is a fixed
snapshot, not a complete time-zone rule set for task dates across daylight-saving transitions.
Native hosts that need those rules can select the native runtime policy. Omitting both selectors
preserves the deterministic Unix epoch default.

## Lint Options

`lint` controls shared analysis rule configuration for diagnostics-first consumers. It uses stable
rule ids from `merman-analysis`.

| Field | Type | Default | Notes |
| --- | --- | --- | --- |
| `lint.profile` | string | `core` | Built-in rule profile: `core`, `recommended`, or `strict`. `core` is conservative and does not enable Merman authoring recommendations. |
| `lint.enable_rules` | array of strings | none | Rule ids to enable even when their profile is not active. Entries must name configurable analysis rules. |
| `lint.disable_rules` | array of strings | none | Rule ids to disable. Entries must name configurable analysis rules. Unknown or internal ids return `MERMAN_INVALID_ARGUMENT`. |
| `lint.rule_severities` | array of objects | none | Per-rule severity overrides as `{ "rule_id": "...", "severity": "error|warning|info|hint" }`. `rule_id` must name a configurable analysis rule. |

`profile`, `enable_rules`, `disable_rules`, and `rule_severities` apply to source lint rules and
semantic warnings alike. They are validated against the public analysis rule registry and can be
used by FFI, UniFFI, WASM, CLI lint, and future editor adapters. `disable_rules` has the highest
precedence. Severity overrides do not enable a rule whose profile is inactive; use
`lint.profile = "recommended"` or `enable_rules` for Merman authoring recommendations.
Bindings expose the same rule registry through their lint-rule catalog metadata surfaces; hosts
should read that catalog when building settings UI instead of duplicating rule ids, evidence
references, origins, or diagnostic tags. Catalog schema `1` treats a missing `tags` field as an
empty list; current deprecation metadata is emitted explicitly as `"tags": ["deprecated"]` rather
than inferred from rule ids or human-readable descriptions.

Only Merman rule ids from the lint-rule catalog are accepted here. External linter ids such as
markdownlint, remark, textlint, or `mermaid-lint` rules must stay in the host tool's own
configuration. For example, `mermaid-lint` rules such as `require-direction`, `duplicate-ids`, or
`no-empty-labels` should not be passed through `lint.enable_rules`, `lint.disable_rules`, or
`lint.rule_severities`. Adapters can convert Merman diagnostics outward into an external report
format, but they should not translate external rule ids into `lint.*` options unless Merman exposes
a distinct source-backed `merman.*` rule.

`analyzeDocument(source, uri, options)` uses this same options contract. The URI determines whether
the payload source is a standalone Mermaid diagram, Markdown, or MDX document; Markdown and MDX
diagnostics, related locations, and fixes are remapped to host-document coordinates. Use
`analyze()` for a single Mermaid diagram body and `analyzeDocument()` for lint integrations that
scan files or Markdown fences.

Rule governance is intentionally conservative because Merman is not the Mermaid project:

| Origin | Meaning | Default profile |
| --- | --- | --- |
| `mermaid_syntax` | Syntax or config behavior backed by Mermaid source/docs/fixtures. | `core` |
| `mermaid_compatibility` | Compatibility warnings backed by Mermaid source/docs/fixtures. | `core` |
| `merman_authoring` | Merman recommendations and safe editor assists, not official Mermaid standards. | `recommended` |
| `merman_resource_policy` | Host/runtime budget diagnostics. | `core` |
| `merman_internal` | Contract gaps and internal safety diagnostics. | not configurable |

Current authoring rule ids are `merman.authoring.config.prefer_init_directive`,
`merman.authoring.config.prefer_frontmatter_config`, and
`merman.authoring.flowchart.explicit_direction`.

`fixed_today` must use Merman's canonical civil-date spelling. Years `0000` through `9999` use
exactly four unsigned digits. Later years use a leading `+`; negative years use `-` and at least
four digits. Signed years do not admit unnecessary leading zeroes, and the year must fit an `i32`.
Examples include `2026-02-15`, `+10000-01-01`, and `-10000-01-01`.
`fixed_local_offset_minutes` must be an integer offset accepted by the fixed-offset timezone model,
currently `-1439` through `1439`. Invalid values return `MERMAN_INVALID_ARGUMENT`.

## Site Config

`site_config` accepts a bounded Mermaid configuration object applied through
`MermaidEngine::with_site_config(...)` before constructing a `Renderer` with
`with_presentation_engine(...)`. The binding owner converts the admitted object to
`PresentationConfig`. It is intended for host-level defaults such as theme selection and
`themeVariables`:

```json
{
  "site_config": {
    "theme": "base",
    "themeVariables": {
      "mainBkg": "#111827",
      "nodeTextColor": "#f8fafc",
      "nodeBorder": "#38bdf8"
    }
  }
}
```

`site_config` must be a JSON object. Non-object values return `MERMAN_INVALID_ARGUMENT`.
General bindings reject `themeCSS`, `secure`, `securityLevel`, `dompurifyConfig`, `maxEdges`, and
`maxTextSize` inside `site_config`, including their snake-case spellings. These settings belong
to the host and cannot be supplied through one-shot options, reusable constructors, or request
overlays. CSS-bearing fields such as `themeVariables` and font options accept individual values,
not declarations or stylesheets. Use the typed `theme` schema for diagram styling and top-level
`background` for a canvas override. Trusted native hosts can use the Rust API or native CLI
host configuration.

Official layout selection is independent of the typed theme. Under Mermaid 12's registered-loader
resolution, an absent ELK loader falls back to Dagre for Flowchart, Class, and ER. A compiled
backend denied by host policy remains an admission error; backend failures and missing math
support do not trigger fallback.

## Diagram Theme

The `theme` option selects a Merman preset or an editable [Theme v2 document](../../schemas/theme-v2.schema.json). Use `site_config.theme` to select a classic Mermaid theme. Use `theme: null` or `theme: "none"` to clear an engine's native selection for one request.

```json
{
  "version": 4,
  "theme": {"preset": "studio", "appearance": "dark", "precedence": "source"},
  "background": "transparent"
}
```

The short form `"theme": "studio"` uses the preset's default appearance. You can also pass the document object directly, or pass `{"document": DOCUMENT, "appearance": "dark"}` to select a concrete appearance. `DOCUMENT` stands for a JSON object. An explicit appearance must exist in the document or preset. The host can choose an appearance based on its application settings.

Preset IDs in `theme`, `theme.preset`, and a theme document's `extends` must be 1–128 UTF-8 bytes and contain no control characters. Unknown-ID diagnostics repeat an ID only if it meets those bounds and consists entirely of ASCII letters, digits, or hyphens.

Native themes supply global visual defaults. With `precedence: "source"`, an explicitly selected Mermaid theme in frontmatter or a directive selects the classic rendering path. Local diagram styles can override native defaults on the elements they style. Graphical results report `metadata.theme_outcome` with `mode`, the optional `preset_id` and `appearance`, and `notices`.

Each prepared-source output can select a theme without reparsing. Omit `theme` to inherit the
selection supplied at preparation, pass a new selection to replace it for one output, or pass
`"none"` or `null` to clear it. Redraws reuse the frozen parse configuration and runtime policy and
stay within the original resource ceiling.

The top-level `background` replaces the graphical canvas base. It accepts solid CSS colors in hex, RGB(A), HSL(A), and keyword forms, including `transparent`. Theme textures remain visible over paint with nonzero opacity. A fully transparent background suppresses them. The top-level `export_matte` accepts the same solid color forms with full opacity and selects the raster matte or PDF page paint. For terminal output, `ascii.theme` takes precedence over colors projected from the native theme. Color projection takes effect in `truecolor` and `ansi256` modes.

### Theme authoring operations

| Operation | Source payload | Result |
| --- | --- | --- |
| `export-theme-preset` | UTF-8 preset ID, such as `studio` | Editable schema-2 document, including its declared appearances |
| `resolve-theme` | JSON object with `document` and optional `appearance`, `auto_fix_contrast`, and `expand` | Resolved settings, notices, and contrast grade and rows, or a document diagnostic |

`export-theme-preset` applies the same preset ID rules as theme selection. The ID must be 1–128 UTF-8 bytes without control characters. Unknown-ID diagnostics repeat only IDs made up of ASCII letters, digits, or hyphens within that limit.

Read the `theme-catalog` metadata document for the current presets, classic Mermaid names, and native capability flags by family. SDKs may expose the metadata and operations as `themeCatalog`, `exportThemePreset`, and `resolveTheme`.

The `resolve-theme` request accepts the document either as a JSON object or as a string containing the original JSON text. Use the string form in an editor to preserve line and column locations, including malformed JSON and duplicate keys. Compilation returns `{"ok":true,"resolved":...,"notices":[...]}` or `{"ok":false,"line":3,"column":5,"path":"seed.accent","message":"..."}`. Set `auto_fix_contrast` to `true` to preview foreground adjustments.

## Parse Options

| Field | Type | Default | Notes |
| --- | --- | --- | --- |
| `parse.suppress_errors` | boolean | `false` | Enables lenient parse, render, and ASCII operations when true. It is not an analysis option. |

## Analysis Consumers

Diagnostics-first analysis, validation projection, CLI linting, Markdown/MDX scanning, and future
LSP adapters use the same `options_json` envelope. Analysis consumers honor options that affect
deterministic time, Mermaid site config, and resource limits while retaining family parse failures
in the closed analysis snapshot:

- `fixed_today` or `fixed_unix_millis`, together with `fixed_local_offset_minutes`, for time-dependent diagram semantics;
- `site_config` and diagram directives for Mermaid-compatible parse/config behavior;
- `resources.*` for source and model budgets.

`parse.suppress_errors` is deliberately excluded from analysis. It remains a top-level shared
binding option for parse, render, and ASCII operations, and is rejected inside `analysis` or
`merman` analysis wrappers.

Render-only options such as `layout.*`, `svg.*`, and host text-measurement settings should not be
required for the default analyzer. Layout-backed or render-backed diagnostics may opt into those
fields later, but they must be profile-controlled and reported through the same diagnostic payload
defined by ADR 0070.

## ASCII Options

`ascii` applies to `render_ascii` and reusable engines that call ASCII rendering. These options do
not affect SVG, parse JSON, layout JSON, or validation output. Availability depends on the compiled
transport/package as well as family capabilities; shared option parsing does not imply that every
package ships an ASCII operation. The host supplies resolved environment facts. See the
[host integration recipes](../../crates/merman/examples/README.md#host-integration-recipes) for
explicit terminal, machine-channel, SVG, and raster request composition.

| Field | Type | Default | Notes |
| --- | --- | --- | --- |
| `ascii.charset` | string | `unicode` | `unicode` or `ascii`. |
| `ascii.width_profile` / `ascii.widthProfile` | string | `unicode` | `unicode` follows the pinned non-CJK width table; `cjk` treats East Asian ambiguous authored characters as wide and uses single-cell ASCII structural glyphs because Unicode box drawing is East Asian Ambiguous. Select the profile that matches the target terminal. |
| `ascii.layout_profile` / `ascii.layoutProfile` | string | `canonical` | `canonical` selects the family's default layout. `compact` uses a 24-cell Flowchart/Swimlane node wrap and a 3-cell horizontal rank gap, or 3-cell Sequence participant spacing, unless explicitly overridden. `auto` requires `max_width`; it tries Compact once after a wide Canonical primary, or an admitted Canonical planning miss in Adaptive mode. Compact/Auto are admitted only for Flowchart, Swimlane, and Sequence; State is Canonical-only. |
| `ascii.graph_presentation` / `ascii.graphPresentation` | string | `strict` | `strict` preserves required graph-planning errors. `adaptive` permits complete graph-document recovery for Flowchart, Swimlane, State, Agentflow, and Requirement with Plain encoding. It is independent of `layout_profile` and `overflow`; unsupported families or styled Adaptive requests are rejected before routing. |
| `ascii.graph_routing_space` / `ascii.graphRoutingSpace` | string | `expand` | `expand` reserves routing capacity and permits bounded layout rebuilds. `fixed` uses resolved spacing and the shape and stroke minima. It requires a Flowchart without subgraphs and `strict` graph presentation. On a routing or port-capacity miss, the binding returns the typed diagnostic. |
| `ascii.default_direction` / `ascii.defaultDirection` | string | `leftRight` | `leftRight`/`left_right` or `topDown`/`top_down` for families that need a default terminal direction. |
| `ascii.color_mode` / `ascii.colorMode` | string | `plain` | `plain`/`none`, `ansi16`/`ansi-16`/`ansi_16`, `ansi256`/`ansi-256`/`ansi_256`, `truecolor`/`true-color`/`true_color`, or `html`. Bindings reject host-dependent `auto`; the host must resolve it before constructing environment-independent options. |
| `ascii.theme` | object | none | Terminal color palette with required `foreground` and `background` plus optional `line`, `accent`, `muted`, `surface`, and `border`. |
| `ascii.box_border_padding` / `ascii.boxBorderPadding` | non-negative integer | `1` | Horizontal padding inside terminal node boxes. |
| `ascii.graph_padding_x` / `ascii.graphPaddingX` | non-negative integer | `5` | Horizontal padding around terminal graph layouts. |
| `ascii.graph_padding_y` / `ascii.graphPaddingY` | non-negative integer | `5` | Vertical padding around terminal graph layouts. |
| `ascii.flowchart_node_label_wrap_width` / `ascii.flowchartNodeLabelWrapWidth` | positive integer | `40` | Maximum display-cell width of an ordinary Flowchart node label before grapheme-safe wrapping and node sizing. This is a terminal-column policy, not Mermaid's SVG `wrappingWidth` in CSS pixels. |
| `ascii.sequence_participant_spacing` / `ascii.sequenceParticipantSpacing` | non-negative integer | `5` | Minimum spacing between sequence participants. |
| `ascii.sequence_message_spacing` / `ascii.sequenceMessageSpacing` | non-negative integer | `1` | Vertical spacing between sequence messages. |
| `ascii.sequence_self_message_width` / `ascii.sequenceSelfMessageWidth` | integer at least `2` | `4` | Width reserved for sequence self-message loops. |
| `ascii.sequence_mirror_actors` / `ascii.sequenceMirrorActors` | boolean | `false` | Renders mirrored bottom participant boxes for sequence diagrams. |
| `ascii.xychart_vertical_plot_height` / `ascii.xychartVerticalPlotHeight` | positive integer | `5` | Compact vertical XYChart plot height. |
| `ascii.xychart_category_band_width` / `ascii.xychartCategoryBandWidth` | positive integer | `3` | Compact vertical XYChart category width. |
| `ascii.xychart_horizontal_plot_width` / `ascii.xychartHorizontalPlotWidth` | positive integer | `10` | Compact horizontal XYChart value axis width. |
| `ascii.relation_summary_diagnostics` / `ascii.relationSummaryDiagnostics` | boolean | `false` | When true, Class/ER `relations:` readability fallbacks include a `reason:` row such as `crossing`, `route_collision`, or `overlay_collision`. Resource limits return structured errors instead. |
| `ascii.max_width` / `ascii.maxWidth` | positive integer | none | Optional terminal display-cell bound used for planned-extent admission and Auto selection. It is independent from ASCII resource limits and must not exceed `9007199254740991`, the portable JSON integer limit shared by generated bindings. |
| `ascii.overflow` | string | `allow` | Width policy over valid candidates: `allow` emits complete output even when wide, `error` rejects an over-width candidate, and Plain `fallback` selects/reflows a complete structured projection or returns `FallbackUnavailable`. Adaptive recovery also applies this policy to its graph document. |
| `ascii.trim_trailing_spaces` / `ascii.trimTrailingSpaces` | boolean | `false` | Explicitly removes only trailing spaces/tabs from emitted rows; the primary width gate remains based on the untrimmed projection. |

`ascii.theme` is independent of SVG `theme`. TrueColor resolves terminal roles through
the supplied RGB palette; ANSI256 approximates those colors. ANSI16 instead uses terminal Reset and
named ANSI colors for semantic roles, so it does not apply that RGB palette to those roles. The host
owns any mapping of its application theme into both output-specific inputs. See
[terminal theme API](../../crates/merman-ascii/README.md#terminal-theme-api).

`relationSummaryDiagnostics` is intentionally opt-in. Default text output stays stable and omits
internal fallback reasons; hosts can enable the field for support logs, diagnostics panels, or tests
that need to classify why a dense Class/ER relation layout used a summary.

ASCII capability records expose `layout_profiles`, `graph_presentations`, `width_profiles`,
`encodings`, and `fallback_encodings` (camelCase in generated host DTOs where applicable). Preflight
those arrays and their combination rules for the detected diagram family before rendering. Every
supported family currently admits `unicode` and `cjk` width profiles plus Plain, ANSI16, ANSI256,
TrueColor, and HTML primary encodings with Strict graph presentation. Flowchart, Swimlane, and
Sequence admit `compact` and `auto`; all other supported families are Canonical-only.

Strict is the default for every supported family. Only Agentflow, Flowchart, Requirement, Swimlane, and State admit
Adaptive, and Adaptive requires `color_mode: "plain"`, including with `overflow: "allow"` or
`"error"`. Viewport `fallback` is also Plain-only. Both styled combinations are rejected before
routing, even when the input would fit. Strict `allow` and `error` retain every admitted primary
encoding. CLI `--ascii-report` is a separate machine-safe Plain channel: host `auto` resolves to
Plain there and an explicit styled report request is rejected.

Auto retains a fitting Canonical primary. If it is wide, Auto tries Compact once, selects the
narrower valid candidate, and prefers Canonical on equal width. Strict preserves an initial
planning error. Adaptive Auto for Flowchart and Swimlane may additionally try Compact once after
a Canonical planning miss, before graph-document recovery. Explicit Canonical and Compact never
switch profiles; State remains Canonical-only. An optional Compact search/capacity miss retains a
valid Canonical primary; resource, allocation, cancellation, and deadline errors still propagate.
Strict also retains its existing optional-Compact `UnsupportedFeature` handling; Adaptive propagates
that error.
Auto does not change direction or truncate labels, and a narrower result may be taller. With
`allow`, retaining the first candidate while trying Compact consumes additional bounded storage.

Adaptive catches only `RoutingSearchExhausted` and `PortCapacityExceeded` after semantic construction
succeeds. Successful graph-document recovery reports reason `routing_search_exhausted` or
`port_capacity_exceeded`, `projection: "structured_text"`, `outcome: "fallback"`, and
`lossiness: "presentation_only"`. It preserves complete keyed nodes/groups, individual relationships,
markers, strokes, conditions, and authored details within the family's existing contract. Arbitrary
`UnsupportedFeature`, parse/model, resource/allocation, cancellation, and deadline failures remain
errors with no partial output. All attempts share cumulative operation work and deadline state.

Graph presentation and width overflow are independent. Without a bound, any width policy permits
the complete natural recovery document. With a bound, `allow` may emit wide records, `error` returns
`WidthOverflow` for over-width natural records, and `fallback` reflows complete records or returns
`FallbackUnavailable` if they cannot fit. Successful recovery retains its planning reason through
width reflow. Width fallback from a valid primary instead reports `primary_overflow` and retains
that primary's measured dimensions.

For an adaptive 80-column Flowchart or Swimlane request in an ASCII-capable artifact, use:

```json
{
  "version": 4,
  "ascii": {
    "graph_presentation": "adaptive",
    "layout_profile": "auto",
    "max_width": 80,
    "overflow": "fallback",
    "color_mode": "plain"
  }
}
```

For Sequence, use the same width request with `graph_presentation` omitted or set to `strict`.
For adaptive State output, select `layout_profile: "canonical"`. Both snake_case and camelCase
option spellings reach the same binding owner.

### ASCII output schema 4

`AsciiOutput::metadata()` owns the canonical ASCII output plan. Binding operations embed it as
`output_plan` with `kind: "ascii"`; CLI report JSON adds the exact `text`. Current writers emit
ASCII schema `4` and outer operation metadata schema `1`. The current Options JSON schema is `4`.
Refresh SDKs, generated wrappers, and runtime
artifacts together using the [current migration guide](../migrations/render-reuse-host-integration.md).

| Fields | Meaning |
| --- | --- |
| `primary_width`, `primary_height`, `layout_profile`, `primary_overflowed` | Required nullable group. All four are present and non-null for a valid measured primary, including width fallback, or explicitly null together when graph planning produced no valid primary scene. |
| Real empty primary | Dimensions remain numeric `0`/`0`, `layout_profile` identifies the measured primary, and `primary_overflowed` is `false`; `outcome` is `empty`. |
| `emitted_width`, `emitted_height`, `emitted_overflowed` | Actual complete output dimensions and width comparison after permitted trimming. Height excludes a final line terminator. Emitted overflow is false without an explicit width bound. |
| `requested_layout_profile`, `compact_attempted` | Requested profile and actual Compact attempt, retained even when the effective `layout_profile` is null. `compact_attempted` is independent of `fallback_attempted`. |
| `requested_graph_presentation`, `projection`, `encoding` | Requested policy, effective presentation, and exact output encoding. |

Schema 4 replaces schema 3's `overflowed` with nullable `primary_overflowed` and measured
`emitted_overflowed`. A valid primary without a width bound has `primary_overflowed: false`;
an unavailable primary has null. `outcome: "fallback"` alone does not imply width overflow:
an adaptive recovery document can fit, or can be wide under Allow. Archived schema-3 reports retain
their original meanings and need an explicitly versioned decoder; do not reinterpret them as
schema 4 or manufacture zero-sized primary diagrams.

The terminal-grid budget is resource policy, not an ASCII presentation option. Set `resources.limits.max_ascii_grid_cells`; the removed `ascii.max_grid_cells` and `ascii.maxGridCells` fields are rejected with a migration error.

## Layout Options

| Field | Type | Default | Notes |
| --- | --- | --- | --- |
| `layout.backend` | string | family default | Site layout backend default: `"dagre"`, `"elk"`, `"cytoscape"` / `"cose-bilkent"`, `"shoal"`, `"grid"`, or `"layered"`. Root `layout.backend` overrides root `site_config.layout`. Family-scoped site settings such as `site_config.flowchart.layout` and allowed source frontmatter or directives still take precedence. |
| `layout.prefer_shoal` | boolean or `null` | `true` under `mermaid-13` when `layout-shoal` is available; `false` under `mermaid-12` | Controls implicit Shoal selection for Shoal-eligible families without setting an explicit site backend. Omitting the field inherits the engine baseline; explicit `null` clears an inherited preference and restores the active `compatibility` default (`true` under `mermaid-13` if compiled, `false` under `mermaid-12`). Explicit `true` requires `layout-shoal` and applies even under `mermaid-12`; explicit `false` disables implicit Shoal while still honoring source-authored `layout: shoal`. An explicit `layout.backend` takes precedence over `layout.prefer_shoal`. |
| `layout.adaptation` | `"none"` or `"fit-width"` | `"none"` | Explicit placement adaptation for Kanban and Shoal diagrams that support responsive placement. Query `supported_layout_adaptation_ids` on the SVG plan for the selected family and backend. |
| `layout.container_width` | positive finite number | renderer default | Available width of the host layout container in CSS pixels. |
| `layout.container_height` | positive finite number | renderer default | Available height of the host layout container in CSS pixels. |
| `layout.screen_available_width` | positive finite number | `layout.container_width` | Browser `screen.availWidth` in CSS pixels. This is distinct because Mermaid's C4 renderer uses the available screen width rather than the owning container width. |
| `layout.fold_wide_ranks` | boolean | `false` | Allow Shoal fit-width layout to fold eligible leaf fans into multiple rows. |
| `layout.capture_shoal_frame` | boolean | `true` with a previous frame, otherwise `false` | Return experimental placement hints in the complete SVG result. |
| `layout.previous_shoal_frame` | object or `null` | omitted | Replay the last successful Shoal frame for the same diagram. |

Container dimensions describe the element that owns diagram layout, not the browser page viewport
or the final SVG viewBox. Browser hosts that need C4 parity should also pass
`layout.screen_available_width`; headless hosts can omit it for deterministic container-width
behavior. The removed `layout.viewport_width` and `layout.viewport_height` names are rejected;
update requests rather than relying on an alias.

## Render Environment Options

| Field | Type | Default | Notes |
| --- | --- | --- | --- |
| `environment.text_measurement` | string | `deterministic` | The only built-in value is `deterministic`; install a host callback through the engine service API when the final display stack should own geometry. |
| `environment.math_renderer` | string | `ratex` when the artifact selects `math`; otherwise `none` | `none` explicitly disables math. `ratex` requires the artifact's `math` capability. |

This is a breaking schema change: `layout.text_measurer` and `layout.math_renderer` are rejected.
Move them to `environment.text_measurement` and `environment.math_renderer`, respectively.

Root Viewport is an operation-owned rendering protocol, not a binding option. Diagram families
provide source-backed content bounds and family-specific root semantics; the shared protocol
normalizes dimensions, computes sizing and `viewBox`, emits root attributes and accessibility
chrome, and finalizes deferred roots. The public `environment` object configures only text
measurement and optional math rendering. Container dimensions belong under `layout.*`; SVG identity
and host-owned output postprocessing belong under `svg.*`. Unknown `environment` fields are rejected.

## Resource Options

`resources` controls artifact-wide deterministic budgets. Cargo features decide which capabilities
are compiled; the resource profile bounds work inside the selected semantic, SVG, or native export
operation. Native PNG, JPEG, and PDF export also scans the host system font database on first use
and caches it for the process lifetime. That host-dependent scan is not caller-configurable and is
not bounded by `resources.*`; multi-tenant or hard-limit hosts must isolate the process accordingly.

Native PNG, JPEG, and PDF embedded images accept only `data:` URLs. The exporters do not resolve
filesystem paths or network URLs. Their default decode budgets allow 16,777,216 bytes and
16,777,216 intrinsic pixels per image, and 33,554,432 bytes and 33,554,432 intrinsic pixels in
aggregate. These four budgets are part of `resources.limits` so constructor ceilings and
per-request tightening use the same contract as semantic and SVG limits.

| Field | Type | Default | Notes |
| --- | --- | --- | --- |
| `resources.profile` | string | `interactive` | `interactive`, `constrained`, `trusted-native`, or `unbounded-for-trusted-input`. |
| `resources.limits.max_source_bytes` | positive integer | profile value | Source bytes checked before parse/render work. |
| `resources.limits.max_document_diagrams` | non-negative integer | profile value | Host-document analysis Mermaid fence count for Markdown and MDX; `0` rejects the first Mermaid fence. |
| `resources.limits.max_model_items` | positive integer | profile value | Aggregate semantic entities and relationships across every diagram family. |
| `resources.limits.max_model_text_bytes` | positive integer | profile value | Aggregate UTF-8 text retained by the typed semantic model. |
| `resources.limits.max_model_nesting_depth` | positive integer | profile value | Maximum semantic nesting depth before layout. |
| `resources.limits.max_layout_work_units` | positive integer | profile value | Deterministic family-accounted derived geometry and layout candidate work. |
| `resources.limits.max_layout_json_bytes` | positive integer | profile value | Encoded JSON bytes for `layout-json` and `draw-list-json`. |
| `resources.limits.max_prepared_text_retained_bytes` | positive integer | profile value | Text retained by prepared graphical labels during the operation. |
| `resources.limits.max_geometry_json_bytes` | positive integer | profile value | Exact encoded edge-geometry JSON bytes; valid only for `edge-geometry-json`. |
| `resources.limits.max_svg_bytes` | positive integer | profile value | SVG bytes checked after emission and after postprocessing. |
| `resources.limits.max_svg_elements` | positive integer | profile value | Admitted SVG cardinality and reference-expanded work at SVG input, postprocessing and native-conversion boundaries; not ordinary producer output cardinality. |
| `resources.limits.max_ascii_grid_cells` | positive integer | profile value | Checked logical extent for grid-backed terminal renderers. |
| `resources.limits.max_ascii_layout_work_units` | positive integer | profile value | Deterministic ASCII planning, traversal, routing, and paint work. |
| `resources.limits.max_ascii_document_cells` | positive integer | profile value | Aggregate display cells across logical terminal document rows. |
| `resources.limits.max_ascii_output_bytes` | positive integer | profile value | Actual bytes emitted by the selected Plain, ANSI, TrueColor, or HTML encoder. |
| `resources.limits.max_ascii_grapheme_bytes` | positive integer | profile value | UTF-8 bytes allowed in one terminal grapheme cluster. |
| `resources.limits.max_ascii_nesting_depth` | positive integer | profile value | Semantic nesting depth traversed by terminal renderers. |
| `resources.limits.max_raster_width` | positive integer | profile value | Maximum final PNG or JPEG width in pixels. |
| `resources.limits.max_raster_height` | positive integer | profile value | Maximum final PNG or JPEG height in pixels. |
| `resources.limits.max_raster_pixels` | positive integer | profile value | Maximum final PNG or JPEG pixel count. |
| `resources.limits.max_embedded_image_bytes` | positive integer | profile value | Maximum decoded data-URL bytes for one embedded image in PNG, JPEG, or PDF export. |
| `resources.limits.max_total_embedded_image_bytes` | positive integer | profile value | Maximum aggregate decoded data-URL bytes across embedded images. |
| `resources.limits.max_embedded_image_pixels` | positive integer | profile value | Maximum intrinsic pixels for one embedded raster image. |
| `resources.limits.max_total_embedded_image_pixels` | positive integer | profile value | Maximum aggregate intrinsic pixels across embedded raster images. |
| `resources.limits.max_pdf_filter_image_pixels` | positive integer | profile value | Maximum retained pixel area for PDF filter-image rasterization after deterministic downsampling. |

The render/model limits are intentionally family-neutral. Each family performs source-backed,
deterministic accounting for its own nodes, relationships, nesting, synthesized geometry, and
candidate scans, then charges those values to the shared model and layout budgets. Hosts therefore
choose a workload profile instead of maintaining diagram-specific threshold tables.

`max_document_diagrams` belongs to host-document analysis, not to a single Mermaid diagram or render policy. Document-analysis operations accept and preserve it, while standalone analysis, model, layout, ASCII, SVG, and export operations reject it as out of scope. Profiles define this dimension consistently with every other binding resource: `interactive` allows 256 diagrams, `constrained` 128, `trusted-native` 1,024, and `unbounded-for-trusted-input` leaves it unbounded.

The six `max_ascii_*` limits belong to ASCII rendering. `max_ascii_grid_cells` replaces the removed `ascii.max_grid_cells` option; the other limits independently bound work before layout amplification, logical document materialization, mode-specific encoded bytes, individual grapheme storage, and nested traversal. Resource excess always returns structured resource details and never silently changes a Diagrammatic projection into StructuredText.

`max_pdf_filter_image_pixels` belongs only to PDF export. It bounds the retained raster area created when SVG filters require an intermediate image; a request may tighten the constructor ceiling, while the exporter deterministically downsamples within that ceiling or returns a structured resource error when no valid plan exists.

The runtime catalog also reports fixed backend hard caps. SVG rendering owns `svg_backend_tree_nodes` and `svg_backend_tree_depth` in the `svg_postprocess` phase, so they apply to SVG output and to every native export derived from that SVG. Native export additionally owns `max_svg_conversion_isolation_depth`, `max_svg_conversion_filter_primitives_per_filter`, `max_total_svg_conversion_filter_primitives`, `max_svg_conversion_subroots`, and `max_nested_svg_images` in the `svg_conversion` phase. All seven remain finite under `unbounded-for-trusted-input` and cannot be supplied in `resources.limits`; generated builders reject attempts to override them.

A reusable engine constructor accepts the union of resource limits enforced by its compiled operations. Per-request overlays are operation-specific: standalone analysis accepts the source budget and host-document analysis additionally accepts the document fence budget; semantic JSON and SVG planning accept source/model budgets; ASCII additionally accepts all six terminal resource budgets; layout JSON additionally accepts layout work and layout JSON bytes; edge geometry additionally accepts layout work, prepared-text retention and edge-geometry JSON bytes; draw list JSON additionally accepts layout work, prepared-text retention, compact scene element count (`max_svg_elements`), and layout JSON bytes; SVG accepts the render budget except JSON output bytes; PNG and JPEG additionally accept raster and embedded-image budgets; PDF accepts embedded-image and filter-image budgets. An overlay may
select a stricter effective profile or lower a limit, but it cannot raise a constructor limit,
replace a finite ceiling with an unbounded value, clear `resources`, or set an unrelated limit.
One-shot operations may choose any valid profile, but their explicit limits follow the same
operation ownership.

Geometry queries do not emit SVG. Replace a geometry request's `max_svg_bytes` override with
`max_geometry_json_bytes`; unrelated SVG/backend overrides now fail option admission. The payload
retains schema `1`, ordered edge occurrences, clipped `data-points` and painted label positions.
Typed Rust geometry construction has no encoded-byte charge; the maintained controlled writer
enforces the exact ceiling during encoding. See the
[development migration](../migrations/render-reuse-host-integration.md#migrate-edge-geometry-budgets).

`interactive` is the default for binding surfaces. For SVG rendering, Typst uses `constrained` as
its base profile and takes the default layout-work allowance from the shared `interactive`
contract, currently 14,100,000 units. An omitted or null `resources.profile` inherits this Typst
host default. An explicitly selected profile keeps its own shared capacities: selecting
`resources.profile` as `"constrained"` without a numeric layout override keeps 125,000 units.
An explicit finite positive integer in `resources.limits.max_layout_work_units` takes precedence
in either case and can tighten or raise the allowance.
Analysis and theme operations retain their ordinary constrained defaults.

Null, nonpositive, fractional, and overflowing layout limit values are rejected. Resources may be
direct or inside one `analysis` or `merman` object wrapper. Other limits may only be tightened;
looser profiles, unknown IDs, and hard-cap overrides remain rejected. Options byte admission and
constrained theme preflight still apply. These defaults and overrides require a wrapper/plugin
pair built from development source; published Typst package 0.5.0 is unchanged and does not support
raising the limit. The shared strict ceiling and typed analysis helpers retain their existing
restrictions for other transports. See the [Typst guide](../../distribution/typst/merman/README.md)
for direct options and profile examples.

Layout work is cumulative accounting, so iterative Mindmap layouts can exceed the allowance even
for a small input. A rejected charge's `actual` value is not the final cost of completing the
diagram. `trusted-native` is intended for CLI or controlled batch rendering.
`unbounded-for-trusted-input` is an explicit opt-out for trusted inputs, not a browser or server
default.

The profile is a resource-policy choice, not a promise of isolation. `interactive` assumes a
cooperative author and is suitable for an editor or local preview; it does not stop a hostile or
multi-tenant caller from consuming CPU after admission. A public service should select
`constrained` and additionally enforce a wall-clock timeout, memory limit, concurrency quota, and
preemption or process isolation at the host boundary. `trusted-native` is for a controlled CLI or
batch job. `unbounded-for-trusted-input` must only be used inside an outer trusted sandbox.

### Profile Decision Table

| Workload | Profile | Required host controls | Output guidance |
| --- | --- | --- | --- |
| Native or browser editor preview | `interactive` | Render off the UI thread; cancel stale operations; cap concurrency and retained images | Choose SVG policy for the host consumer |
| Public upload or multi-tenant API | `constrained` | Timeout, memory, concurrency, and preemption/isolation | `resvg-safe` before raster/PDF conversion |
| Local `merman-cli` export | `trusted-native` | Process-level cancellation for batch automation | Choose `parity` or `resvg-safe` per consumer |
| Typst package transport | `constrained` + `interactive` layout allowance for an omitted/null profile | Typst host remains responsible for process limits | Package-owned SVG contract |
| Library-based documentation/static export | `trusted-native` | Finite per-diagram policy; bound concurrent jobs | Choose SVG policy for the downstream consumer |
| Exceptional fully trusted diagram | Finite override of the reported limit; unbounded only if deliberately required | Host owns deadlines, concurrency and outer process limits | Caller owns final output limits |

Read exact shared profile capacities from the loaded runtime catalog. Typst's effective host
default adds the layout override described above; the catalog still reports the shared profile
values, including 125,000 layout work units for `constrained`. The two general-purpose profiles
retain different source/model/output capacities. `constrained` deliberately accepts
a smaller workload; it is not a claim that every ordinary document fits that profile. Work units
are not milliseconds, nodes, or bytes. Adding a deadline does not silently raise a work ceiling.
See the [host integration guide](../integrations/RESOURCE_POLICY.md) for complete Rust recipes and
observed editor, document, SDK, and service use cases.

These defaults are engineering admission baselines, not latency or memory SLOs. Hosts should
measure their own diagrams and set explicit overrides only after observing peak memory and timeout
behavior. The SVG backend also enforces an internal tree-depth capability; it is not a public
override because increasing it would not make the backend stack-safe.

### Calibration Evidence

Resource-policy changes require a reproducible stress run and a record of the observed boundary:

```sh
MERMAN_BENCH_PIPELINE_LANE=flowchart-stress cargo bench -p merman --bench pipeline
MERMAN_BENCH_PIPELINE_LANE=mindmap-layout-stress cargo bench -p merman --features layout-cytoscape --bench pipeline
cargo nextest run -p merman-render -p merman-bindings-core
```

Layout-work ceiling changes must additionally run the fail-closed release calibration probe against
the closed public fixture manifest and an adjacent typed rejection boundary:

```sh
CARGO_BUILD_JOBS=1 cargo build --locked --release -p merman \
  --example layout_work_calibration --features svg,compat-json,layout-cytoscape,layout-dagre,layout-elk,math

python3 tools/bench/bench.py calibrate-layout \
  --authoritative-date YYYY-MM-DD \
  --out-dir target/bench/layout-work-calibration-YYYY-MM-DD \
  --timeout-seconds 300 \
  --full-repeats 5
```

The wrapper runs the closed corpus five times in fresh processes, verifies byte-identical reports,
and establishes the first rejected node/edge cardinality by scanning the complete accepted prefix
without assuming monotonicity. It then launches isolated semantic, layout, SVG, end-to-end, exact
`W-1`, and boundary probes. Each timing command owns a managed process group so a timeout terminates
descendants independently of leader exit or pipe closure. The unconditional performance-contract
CI lane runs the same timeout regression suite. The wrapper requires an empty output directory and
records the executable, source, manifest, runner, host, timeout, exit status, timing-file byte
lengths, peak RSS, output, and raw report hashes in one summary. Darwin uses `/usr/bin/time -l`;
Linux uses GNU `time -v`.
Unsupported timing formats fail closed rather than silently omitting RSS.

The current interactive decision is recorded in the
[2026-10-01 interactive calibration](../performance/interactive_layout_work_calibration_2026-10-01.md)
(superseding the earlier `2026-08-07` calibration retained in Git history at `v0.11.0`);
the [native calibration](../performance/native_layout_work_calibration_2026-10-01.md) records the
separate CLI/rustdoc decision. Neither receipt creates a latency or memory SLO.

For each changed budget, record the fixture/source hash, profile, explicit overrides, host target,
peak RSS (or WASM linear memory), timeout, successful output size, and the first rejected cardinality.
Do not infer a safe limit from a single warm render: compare cold parse, layout, SVG postprocess, and
failure paths separately. The benchmark methodology documents the phase boundaries and evidence
format used by the Playground and comparison tools.

Limit ids are closed under Options JSON schema `4`: an unknown id, a value below the
descriptor's minimum, a non-overridable hard cap, or a removed flat or family-specific field is
rejected.
The runtime contract publishes every accepted id, its phase, whether it is overridable, and the
exact value or `null` for every profile. This avoids copying profile values into host libraries.

## Runtime Contract Discovery

Query the loaded artifact rather than inferring capabilities or resource values from a package
name. Runtime-contract schema `1` includes the transport API version, package identity,
`options_schema_versions`, binding-owned `payload_schemas`, `metadata_ids`, transport-callable
capability/output/operation IDs, and the resource descriptor. Each resource limit records its
`operation_ids`, so a generic SDK can show only limits accepted by the selected operation. The
system adapter IDs contain clock, time-zone, and randomness only when the all-or-nothing `native`
policy is selectable; incomplete native sets and timing instrumentation unified by another Cargo
user are omitted. Every artifact exposes the input limits enforced by the invariant
`semantic-json` operation. SVG artifacts expose the complete render limit set; narrower analysis
and ASCII artifacts publish only the additional limits their callable operations enforce.

The same catalog's `output_contracts` array has exactly one entry for every
`capabilities.output_ids` value. Each entry publishes its media type and nullable system-font and
embedded-image environment contracts. Hosts should validate the complete nested shape before using
those facts while tolerating additive object fields within schema `1`. Native PNG, JPEG, and PDF
entries disclose first-use, process-global, host-dependent system-font discovery and an
embedded-image policy limited to data URLs with default decode budgets; SVG and ASCII report both
environment contracts as `null`.

| Surface | API |
| --- | --- |
| C | `MermanNativeApi.runtime_catalog()` after `merman_get_native_api()` |
| Android/Kotlin | `Merman.runtimeCatalogJson()` |
| Apple/Swift | `Merman().runtimeCatalogJson()` |
| Flutter/Dart | `Merman.open().runtimeCatalog` |
| UniFFI/Python | `Merman.runtime_catalog_json()` / `merman.get_runtime_catalog(api)` |
| Web/TypeScript | `runtimeCatalog()` |

The runtime-contract schema is independent of native ABI `4`, UniFFI binding API `8`, and payload
schema numbers. Reject a contract schema newer than the host understands before interpreting its
nested fields. Detailed language catalogs are not embedded in this flat object: use the
transport's named metadata API (`metadata_collect` for the C ABI) for
`supported-diagrams`, `diagram-family-capabilities`, lint rules, themes, and ASCII capabilities.
Schema-1 consumers must tolerate additive fields. Bundled SDK wrappers require the complete current
shape for every field they decode; they do not silently emulate older producers. A generic C host
may accept an older compatible producer only when it feature-detects omitted discovery fields and
does not depend on them.

## Draw List Options

The `draw-list-json` operation requires the `draw-list` capability. It returns DrawList JSON
with `schemaVersion: 1` for supported Flowchart, Sequence, Class, State, and ER diagrams.
A request on an artifact without the capability returns `missing-capability: draw-list`
before DrawList options are parsed.
DrawList uses the native compact renderer. A Dagre flowchart needs the classic look, SVG labels,
and `flowchart.curve: linear`. For Sequence diagrams, set `look: classic` and `theme: default`
to select the classic look with the actor palette disabled.

| Field | Type | Default | Notes |
| --- | --- | --- | --- |
| `draw_list.expand_markers` | boolean | `false` | Bake endpoint markers and edge overlays into ordinary paths and emit an empty `markers` array. Applies only to `draw-list-json`. |

`resources.limits.max_layout_json_bytes` bounds the encoded DrawList, including marker expansion.
If the operation exceeds the limit, it returns a structured resource error without a partial payload.

## SVG Options

| Field | Type | Default | Notes |
| --- | --- | --- | --- |
| `svg.diagram_id` | string | renderer default | Overrides the root SVG diagram id. |
| `svg.profile` | `"parity"`, `"compact"`, or `"auto"` | Parity where available, Auto on Compact-only builds | `"parity"` requires `parity-svg` and selects v12 markup. `"compact"` requires an admitted native scene. `"auto"` projects inherited defaults and can fall back to compiled Parity. Missing required capabilities fail explicitly. Read `metadata.svg_profile` for the executed producer. [Choosing modes](../integrations/CHOOSING_MODES.md) |
| `svg.viewbox_padding` / `svg.viewBoxPadding` | non-negative finite number | `8` | Extra CSS-pixel padding around the computed SVG viewBox. |
| `svg.pipeline` | string | `parity` | `parity`, `static`, `readable`, or `resvg-safe`. |
| `svg.outlines` | boolean | `false` | Convert SVG text to font-independent outlines. Requires the `outlined-svg` capability and selects `resvg-safe` when no pipeline is given. |
| `svg.root_background_color` | string | none | Host-owned root `<svg>` inline `background-color` replacement when top-level `background` is omitted. |
| `svg.drop_native_duplicate_fallbacks` | boolean | `false` | Adds generic duplicate fallback cleanup after readable or `resvg-safe` fallback generation. `resvg-safe` already removes generated fallback groups for native SVG `<switch>` text fallbacks, and this option covers additional native/fallback duplicate surfaces. |
| `svg.native_math_fallback` | string | `strict` | `strict`, `source-text`, or `drop`. Native output (DrawList, `resvg-safe`, static inline SVG, and binary export) rejects unavailable math in `strict`, substitutes readable text in `source-text`, or removes unavailable formulas in `drop`. Both fallback policies retain the native projection of available formulas. |

For SVG, PNG, JPEG, and PDF, operation metadata includes `native_math_fallback` when fallback
occurs. It contains `policy` (`"source-text"` or `"drop"`) and `fallback_count`, the number of
rendered math occurrences handled by the fallback. A label emitted in two places contributes two.

Choose the pipeline for the consumer that will display the SVG:

| Consumer | Pipeline | Behavior |
| --- | --- | --- |
| Browser or Webview | `parity` (default) | Preserves Mermaid HTML labels and styles without adding text overlays. |
| Fixed illustration | `static` | Preserves Mermaid label markup and emits generated palette rules for the slots used by the diagram. Use `parity` for dynamic recoloring. |
| resvg/usvg, including native PNG/JPEG/PDF export | `resvg-safe` | Converts HTML labels, applies compatibility cleanup, and validates the result. Native binary exports select this contract automatically. |
| Custom consumer that ignores HTML labels but needs the remaining SVG preserved | `readable` (advanced) | Keeps HTML and appends best-effort SVG text. Browsers can display both copies and show overlapping text. |

`readable` is a text-fallback overlay, not pretty-printing or a higher-quality browser mode. Use
`parity` for browser previews. `resvg-safe` also removes unsupported styles and active content,
so it is not a lossless replacement for `readable`. Neither option substitutes for the host's
browser DOM-admission policy. The same admission policy applies when embedding a `static` SVG.

`resvg-safe` includes structural cleanup for labels that already include native SVG `<switch>`
text fallbacks. `drop_native_duplicate_fallbacks` remains an explicit host choice for
additional native/fallback duplicate surfaces, including hosts that already request `resvg-safe`.
Its generic text matching should be treated as an opt-in postprocessing policy. HTML label fallback
text inherits Mermaid label/root fill colors when
available, so dark host profiles do not fall back to unreadable legacy text colors.

`svg.pipeline` also selects the output contract. The default `parity` value intentionally preserves
Mermaid-compatible SVG and can include `<foreignObject>` HTML labels. Hosts that need to feed SVG
bytes into strict SVG renderers, rasterizers, or PDF converters should request `resvg-safe`
explicitly instead of treating the default SVG as export-safe input.

Use `{"svg":{"outlines":true}}` on the `svg` operation to embed an SVG as an image without
requiring fonts in the viewer. Outlined text is no longer selectable. Layout and outlining
share the engine's native font context. Supply font bytes through the native font constructor
service, or use an artifact that permits system font discovery and has access to an installed font. Omit
`environment.text_measurement` and any host text measurer for this operation.

If you specify `svg.pipeline`, select `resvg-safe`. Other pipelines and operations return
`invalid_argument` when outlining is enabled. SVG-capable artifacts that omit `outlined-svg`,
including lightweight WASM builds, return `missing_capability` with ID `outlined-svg`.
The operation remains `svg` and returns SVG viewport and render metadata as usual. Outlined SVG
accepts the same `resources.limits` overrides for embedded image bytes and pixels as PNG and PDF.

General bindings reject `svg.scoped_css`, `svg.scopedCss`, `svg.css_override_policy`, and
`svg.cssOverridePolicy`. CSS acceptance and changes to existing cascade priority are host trust
decisions and therefore remain limited to trusted Rust and native CLI integrations. This rejection
applies to one-shot options, reusable-engine constructors, and request-local overlays.

With top-level `background` omitted, `svg.root_background_color` can set the root SVG's inline
CSS background using a single declaration value. Native canvas paint is drawn over that CSS
background. Outlined SVG requires a solid CSS color here and writes it as a background rectangle.
[Diagram theme options](#diagram-theme)

## Native Export Options

`raster` applies to PNG and JPEG, `jpeg` applies only to JPEG, and `pdf` applies only to PDF. A reusable engine constructor accepts the option groups compiled into its artifact, while a one-shot call or request overlay rejects groups unrelated to that operation. An artifact without the corresponding output rejects the known group instead of silently ignoring it.

| Field | Type | Default | Notes |
| --- | --- | --- | --- |
| `raster.scale` | positive finite number | `1` | Device-pixel scaling applied before the output resource ceiling. |
| `raster.matte` | supported color string | PNG: transparent; JPEG: white | Optional export matte: `transparent`, `white`, `black`, or 3/4/6/8-digit hex. JPEG requires an opaque result. |
| `raster.fit_to.width` | positive integer | none | Optional target width in pixels. At least one fit dimension is required. |
| `raster.fit_to.height` | positive integer | none | Optional target height in pixels. At least one fit dimension is required. |
| `jpeg.quality` | integer from `1` to `100` | exporter default | JPEG encoder quality. |
| `pdf.page_paint` | supported color string | transparent | Optional PDF page background using the same supported color vocabulary. |
| `pdf.filter_scale` / `pdf.filterScale` | positive finite number | `4` | Requested sampling scale for localized SVG filter images. The exporter may reduce it to satisfy `max_pdf_filter_image_pixels`. |
| `pdf.page_policy.kind` | string | `fit-svg` | `fit-svg`, `fixed`, or `fit-css-width`. |
| `pdf.page_policy.width_pt` / `height_pt` | positive finite number | required by `fixed` | Fixed PDF page dimensions in points. |
| `pdf.page_policy.max_width_px` | positive finite number | required by `fit-css-width` | Maximum responsive SVG width in CSS pixels before conversion to PDF points. |

PDF filter sampling is explicit, while its localized-image ceiling remains part of `resources.limits`. Generic operation metadata reports the requested and effective scale when the exporter reduces sampling to satisfy `max_pdf_filter_image_pixels`.

## Examples

Default browser SVG with a stable id:

```json
{
  "svg": {
    "diagram_id": "docs-flow",
    "pipeline": "parity"
  }
}
```

External Mermaid theme defaults for plain source:

```json
{
  "site_config": {
    "theme": "base",
    "themeVariables": {
      "mainBkg": "#111827",
      "nodeTextColor": "#f8fafc"
    }
  },
  "svg": {
    "diagram_id": "host-preview"
  }
}
```

Advanced text-fallback SVG for a custom consumer that ignores HTML labels, with generic
native/fallback duplicate cleanup. This cleanup does not prevent HTML/fallback overlap in browsers:

```json
{
  "svg": {
    "pipeline": "readable",
    "drop_native_duplicate_fallbacks": true
  }
}
```

Resvg-safe SVG with a host-owned canvas color:

```json
{
  "background": "#0f172a",
  "svg": {
    "pipeline": "resvg-safe",
    "diagram_id": "host-preview"
  }
}
```

Deterministic layout for tests:

```json
{
  "runtime_policy": "deterministic",
  "fixed_today": "2026-02-15",
  "fixed_local_offset_minutes": 0,
  "environment": {
    "text_measurement": "deterministic"
  },
  "layout": {
    "container_width": 1024,
    "container_height": 768
  }
}
```

Lenient parsing:

```json
{
  "parse": {
    "suppress_errors": true
  }
}
```

Strict resource profile override:

```json
{
  "resources": {
    "profile": "constrained",
    "limits": {
      "max_model_items": 500
    }
  }
}
```

## Error Behavior

Invalid options produce binding errors:

| Error | Native ABI 4 status |
| --- | --- |
| Invalid UTF-8 | `MERMAN_NATIVE_STATUS_UTF8_ERROR` |
| Invalid JSON | `MERMAN_NATIVE_STATUS_OPTIONS_JSON_ERROR` |
| Unsupported option value | `MERMAN_NATIVE_STATUS_INVALID_ARGUMENT` |
| Feature-gated operation disabled | `MERMAN_NATIVE_STATUS_UNSUPPORTED_OPERATION` |
| Resource budget exceeded | `MERMAN_NATIVE_STATUS_RESOURCE_LIMIT_EXCEEDED` |

Resource failures add an optional `details.resource` object to the existing error JSON. It contains `cause`, `limit_id`, `phase`, `actual`, `max`, and `profile`. The stable `cause` is `ceiling` when an effective maximum was exceeded and `arithmetic_overflow` when safe work accounting could not represent the required amount. Node, Web/WASM, Android JNI, and native ABI error JSON project `actual` and `max` into a lossless representation: values through `9007199254740991` (`Number.MAX_SAFE_INTEGER`) are numbers, while larger `u64` values are canonical unsigned decimal strings without leading zeroes, up to `18446744073709551615`. Consumers must accept both forms and must not coerce the string form through a floating-point number; typed non-JSON binding payloads retain their unsigned-integer fields. Parser and ASCII renderer failures may additionally expose a bounded `details.diagnostic` object with stable `code`, optional byte `span` (`start`, `end`, `kind`), and safe `field`/`diagram_type` context. ASCII width diagnostics may add `requested_max_width`, `actual_width`, `width_profile`, and `fallback_reason`. These fields are machine-readable and must not be recovered by parsing the human-facing `message`; complete source text is never embedded by default. Consumers that understand payload schema `1` should tolerate these additive objects; errors without structured details omit `details`, preserving the previous shape.

Platform wrappers surface those errors through their native exception type:

- C ABI: non-zero `MermanNativeStatus`, mirrored in `MermanNativeResult.status`, with the structured
  JSON error payload in `MermanNativeResult.metadata_or_error_json`.
- Android: `MermanException.exactResourceDetails`, plus `resourceDetails` when both counts fit `Long`.
- Apple: the optional `resource` field on `MermanError.binding`.
- Flutter/Dart: `MermanException.exactResourceDetails`, plus `resourceDetails` when both counts fit a signed 64-bit `int`.
- Python UniFFI: the optional `resource` field on `MermanError.Binding`.

## Typed Wrapper Follow-On

The stable low-level contract remains JSON so the C ABI does not grow for every option. Generated
typed builders now sit above that contract and are produced from the Rust resource descriptor:

| Platform | Generated API |
| --- | --- |
| C | include `merman_resource_contract.h`; `MERMAN_BINDING_OPTIONS_SCHEMA_VERSION`, stable profile/limit string macros, and `*_MINIMUM` / `*_OVERRIDABLE` describe the JSON document the host serializes |
| Android/Kotlin | `MermanResourceOptionsBuilder` / `MermanResourceOptions` with an optional profile and `MermanResourceOverrideId` |
| Apple/Swift | generated `resourceOptionsJson(profile:overrides:)` |
| Flutter/Dart | `MermanResourceOptionsBuilder` / `MermanResourceOptions` with optional profile and `MermanResourceOverrideId` |
| Python/UniFFI | `ResourceOptionsBuilder` / `ResourceOptions` with optional profile and `ResourceOverrideId` / `MermanResourceOverrideId` |
| Web/TypeScript | closed `ResourceProfile`/`ResourceOverrideId` unions and `resourceOptions()`; use `rawResourceOptionsJson()` only for an explicitly external contract |

Builders validate profile IDs, overridable limit IDs, and each descriptor-owned minimum before serialization. Leaving profile unset emits no `resources.profile`, so a reusable request inherits its constructor ceiling instead of silently selecting `interactive`. They do not duplicate the profile budget table; hosts should query the runtime contract when presenting values or settings UI.
