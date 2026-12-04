# merman-rustdoc

[![Crates.io](https://img.shields.io/crates/v/merman-rustdoc.svg)](https://crates.io/crates/merman-rustdoc) [![Documentation](https://docs.rs/merman-rustdoc/badge.svg)](https://docs.rs/merman-rustdoc) [![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-59636e.svg)](https://github.com/Latias94/merman/blob/main/LICENSE-MIT)

Render Mermaid diagrams as inline SVG while `cargo doc` runs. Generated rustdoc pages need no Mermaid JavaScript, browser-side rendering, CDN, or network access.

`merman-rustdoc` rewrites Mermaid fences and `include_mmd!` lines in item documentation. Diagram failures can fail CI before documentation is published, and the resulting SVG remains part of the generated HTML.

> This guide and its dependency examples cover `merman-rustdoc 0.11.0`. See the [host guide](https://github.com/Latias94/merman/blob/main/docs/release/PREBUILT_PRODUCTS.md) for available versions and installation channels.

## Quick Start

Keep the renderer out of ordinary builds by making it an optional documentation dependency:

```toml
[dependencies]
merman-rustdoc = { version = "0.11.0", optional = true }

[features]
doc-diagrams = ["dep:merman-rustdoc"]

[package.metadata.docs.rs]
features = ["doc-diagrams"]
```

Annotate an item whose docs contain a Mermaid fence:

````rust
#[cfg_attr(all(doc, feature = "doc-diagrams"), merman_rustdoc::merman)]
/// The diagram is replaced with inline SVG during `cargo doc`.
///
/// ```mermaid
/// flowchart TD
///   Source[Mermaid source] --> Macro[merman-rustdoc]
///   Macro --> Svg[Inline SVG]
///   Svg --> Docs[Rustdoc page]
/// ```
pub fn documented() {}
````

Build the documentation:

```sh
cargo doc --features doc-diagrams
```

Leave `doc-diagrams` out of your default features. `cfg_attr` controls macro expansion, not
dependency compilation: `cargo build --all-features` still compiles the selected renderer.
Optional dependencies can also remain in `Cargo.lock` while their feature is disabled; that does
not mean Cargo builds them. For no renderer dependency during `cargo doc` either, use the
CLI-generated fragments described below.

The source code still contains the original Mermaid fence. Only the rustdoc output is rewritten.

![Rendered Mermaid diagram in rustdoc light theme](https://raw.githubusercontent.com/Latias94/merman/main/crates/merman-rustdoc/resources/rustdoc-light.png)

## Re-exporting The Attribute

A renamed direct Cargo dependency is detected automatically. When an application depends only on
an intermediary crate, that facade must re-export both the attribute and its deferred helper:

```rust,ignore
// In the facade crate:
pub use merman_rustdoc::{merman, __render_doc};
```

The application selects that public path explicitly; it needs no direct `merman-rustdoc` dependency:

```rust,ignore
#[facade::merman(crate_path = "::facade")]
/// Application documentation, including Mermaid fences.
pub struct Example;
```

`crate_path` is resolved as a Rust path, without searching the facade's dependency graph. It belongs
to each attribute invocation and is not an inherited rendering option. Conditional `cfg_attr`
documentation remains in source order and is expanded by Rust, including nested conditions.

## Choose Between The Two Rustdoc Paths

This macro is the one-step path: `cargo doc` compiles the selected native renderer closure and
rewrites annotated item documentation during macro expansion. The independent
[`merman-cli rustdoc`](https://github.com/Latias94/merman/blob/main/crates/merman-cli/README.md#rustdoc-fragments) path moves rendering to an explicit
authoring/CI step so the documented crate consumes only committed files. Neither integration
depends on, executes, discovers, or falls back to the other. They share Markdown replacement
and HTML wrapping through `merman-doc`, and SVG output handling through the renderer. The shared
libraries do not add the macro or CLI to the other product's dependency graph.

The checked-generation form starts with a configuration such as:

```toml
schema = 1

[[fragments]]
id = "crate-overview"
source = "docs/rustdoc-src/crate-overview.md"
```

Generate and verify the managed bundle, then use standard Rustdoc input:

```sh
merman-cli rustdoc build --config merman-rustdoc.toml
merman-cli rustdoc check --config merman-rustdoc.toml --quiet
cargo doc --no-deps
```

In current CLI builds, `build` and `check` accept `--resource-profile` and repeatable
`--resource-limit ID=VALUE` overrides. Builds with `parallel-markdown` also accept `--jobs`.
`check` lists stale and missing fragments without changing them. Run `merman-cli rustdoc build`
to regenerate the bundle after fixing any reported chart errors.

```rust
#![doc = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/docs/generated/merman-rustdoc/crate-overview.md"
))]
```

| Concern | `merman-cli rustdoc` | `merman-rustdoc` attribute macro |
| --- | --- | --- |
| Cargo dependency closure | No Merman renderer dependency in the documented crate | Compiles this proc macro and the selected native renderer closure |
| Authoring loop | Explicit `build`; CI runs read-only `check` | One-step rendering during `cargo doc` |
| Rustdoc scope | Crate and item docs through native `include_str!` | Annotated item docs and recursive inline item trees |
| Generated ownership | Commit and review fragments plus `receipt.json` | Source comments stay unchanged; SVG exists only in generated Rustdoc output |
| docs.rs | Reads packaged fragments; it does not run the CLI | Enables the optional macro dependency through docs.rs metadata |
| Failure timing | Authoring build or CI freshness check | Macro expansion during `cargo doc` |
| Rollback | Restore or regenerate source/config/managed output as one Git change | Revert the annotated Rust source or feature selection |

Choose CLI generation for published crates, crate-level docs, reproducible package contents, or a
strict Cargo dependency budget. Choose this macro for item-level docs when one-step `cargo doc`
ergonomics outweigh the compile cost. A generated fragment must be included at most once on one
rendered page because it contains deterministic SVG DOM IDs. The CLI guide documents package
inclusion, Git rollback, and migration from this attribute form.

## Choose The Renderer Closure

Current source defaults provide all built-in families, SVG, Dagre, ELK, and Cytoscape. Add `math` when diagrams contain mathematical labels. `complete-svg` selects SVG, Dagre, and Cytoscape, and `complete-svg-elk` adds ELK. Select math and diagram families independently of these aggregates. Users of the previously math-enabled aggregates or alpha.6's math-enabled default must enable `math` explicitly when upgrading.

The default includes the EPL-2.0 ELK implementation; distributed artifacts must retain the
corresponding notices and source provenance. It does not enable host clock, time-zone, random,
or timing adapters. The separate `merman` facade now defaults to the same direct family/SVG/layout
leaves, with math explicit. To omit ELK, disable default features and select the required diagram
families plus `svg` and the layout leaves the diagrams need. Add `math` independently. Cargo features are additive.
See the repository's
[third-party notices](https://github.com/Latias94/merman/blob/main/THIRD_PARTY_NOTICES.md) for the
source provenance and artifact obligations.

The published `0.11.0` crate includes Dagre in this minimal Flowchart recipe:

```toml
[dependencies]
merman-rustdoc = { version = "0.11.0", default-features = false, features = ["diagram-flowchart", "svg"], optional = true }
```

| Feature | Adds |
| --- | --- |
| `svg` | Base deterministic SVG renderer |
| `layout-cytoscape` | Architecture and other Cytoscape-backed layouts; implies `svg` |
| `layout-dagre` | Explicit Dagre for source builds, including the ordinary graph fallback for absent ELK |
| `layout-elk` | ELK-backed layouts; implies `svg` |
| `math` | RaTeX math rendering; implies `svg` |

In the current checkout, select Dagre with `layout-dagre`:

```toml
merman-rustdoc = { path = "../merman/crates/merman-rustdoc", default-features = false, features = ["svg", "diagram-flowchart", "layout-dagre"], optional = true }
```

Use `all-diagrams` to retain the complete parser surface. Output and layout leaves do not
enable a diagram family when defaults are disabled. See the
[migration guide](https://github.com/Latias94/merman/blob/main/docs/FEATURES.md#select-diagram-families).

## Include Mermaid Files

Large diagrams can live in separate `.mmd` files:

```text
my-crate/
├── Cargo.toml
├── build.rs
├── src/lib.rs
└── docs/diagrams/architecture.mmd
```

Reference the file from an annotated item's docs:

```rust
#[cfg_attr(all(doc, feature = "doc-diagrams"), merman_rustdoc::merman)]
/// Crate architecture.
///
/// include_mmd!("docs/diagrams/architecture.mmd")
pub fn architecture() {}
```

Paths resolve from the consuming crate's `CARGO_MANIFEST_DIR`. The resolved file must be a regular
UTF-8 file inside that directory and fit the render session's source-byte policy. Write
`include_mmd!` on its own Markdown line with a JSON-compatible quoted path. Directives in comments,
inline code, or other code blocks stay as authored. Path checks assume the build controls the
crate directory and its entries remain stable while the macro reads them.

### Rebuild When Diagram Files Change

The macro reads files during expansion but cannot automatically register all those reads with
stable Cargo builds. Add this `build.rs` to the consuming crate so edits to diagram files trigger
documentation regeneration without editing Rust source:

```rust
fn main() {
    println!("cargo::rerun-if-changed=docs/diagrams");
}
```

No build dependency is required. Keep `docs/diagrams` as an existing dedicated directory and watch
the directory rather than just existing `.mmd` files. Cargo then observes file additions,
modifications, and deletions, including restoration of a missing include when using
`fail = "keep-source"`. Run `cargo doc --features doc-diagrams` as usual after changing a diagram.

If the crate already has a `build.rs`, add the `println!` to its existing `main`. Emitting the first
`rerun-if-changed` instruction narrows Cargo's default package-wide tracking, so also declare the
script's other file inputs if it previously relied on that default.

Both the watched path and `include_mmd!` resolve from the consuming crate's manifest directory.
Include the diagram directory in the crate package, especially when using a `[package] include`
allowlist. Verify it with `cargo package --list`. For sources shared across packages, copy the
required files into the consuming crate or use the CLI generation path for committed
documentation fragments.

## Configure Rendering

All attribute options use string literals. Unknown or repeated options are errors:

````rust
#[cfg_attr(
    all(doc, feature = "doc-diagrams"),
    merman_rustdoc::merman(
        scope = "item",
        pipeline = "parity",
        fail = "error",
        source = "hide",
        sanitize = "strict",
        theme = "rustdoc",
        background = "transparent"
    )
)]
/// ```mermaid
/// flowchart TD
///   A --> B
/// ```
pub fn configured() {}
````

| Option | Values | Default | Meaning |
| --- | --- | --- | --- |
| `scope` | `item`, `tree` | `item` | Rewrite only the annotated item or recurse through an inline item tree. |
| `crate_path` | A Rust path string such as `::facade` | Resolved direct dependency | Locate the deferred helper through a facade that re-exports both `merman` and `__render_doc`; this is invocation-local. |
| `inherit` | `on`, `off` | `on` | Inherit parent tree rendering options, or start from defaults before applying this attribute's options. |
| `pipeline` | `parity`, `readable`, `resvg-safe` | `parity` | Select the SVG output pipeline. |
| `fail` | `error`, `keep-source` | `error` | Fail documentation or preserve the Mermaid source after an error. |
| `source` | `hide`, `details` | `hide` | Optionally add the source in a collapsed details block. |
| `sanitize` | `strict`, `off` | `strict` | Reject scripts, event attributes, unsafe URLs, and remote resources before insertion. |
| `theme` | `rustdoc`, `mermaid`, or a supported Mermaid theme | `rustdoc` | Follow rustdoc, source-level Mermaid config, or one fixed theme. |
| `background` | A CSS background color | `transparent` | Set the root SVG background independently of Mermaid theme configuration. |
| `id_prefix` | A nonempty string of ASCII letters, digits, `-`, or `_` | Automatic namespace | Add an explicit namespace for generated documentation with overlapping source locations. |
| `resource_profile` | `interactive`, `constrained`, `trusted-native`, `unbounded-for-trusted-input` | `trusted-native` | Select the input, model, layout, and SVG resource policy. |
| `max_layout_work_units` | Positive integer literal | Selected profile's limit | Override only the layout work budget for each diagram and theme variant. |

`theme = "rustdoc"` renders light and dark SVG variants and switches between them with rustdoc's existing page theme state. No Mermaid runtime is loaded in the browser. `theme = "mermaid"` emits one SVG controlled by Mermaid source config, while a value such as `theme = "dark"` selects one fixed Merman theme. Source-level Mermaid config still takes precedence.

The root SVG background is transparent by default, so the diagram uses the rustdoc page's
background in both light and dark themes. Set `background = "white"` or another CSS color when the
canvas should have its own background. This is an SVG output policy, separate from
`themeVariables.background`; a source-level Mermaid theme does not replace the root background
selected by this option.

SVG IDs are isolated automatically for each documented occurrence and theme variant. Most callers
do not need `id_prefix`. When another macro generates items with overlapping source locations,
assign distinct prefixes to those invocations, for example `id_prefix = "request-api"`. A prefix
adds to the automatic namespace; it does not set an exact SVG ID or remove the per-diagram and
per-theme suffixes. Reusing one prefix on a tree still preserves instance isolation.

`parity` is the default browser-oriented preset. It still runs inside the macro's embedding pipeline: deterministic
rendering, a transparent canvas, strict SVG admission, and isolated IDs remain the defaults.
Changing Cargo features selects available rendering capabilities; it does not select a different
SVG pipeline.

Browsers render Mermaid's native
`<foreignObject>` labels directly. `readable` deliberately adds SVG `<text>` fallbacks alongside
those labels and can display both representations in consumers that support each one. Use it only
when the host selects one representation. `resvg-safe` removes `<foreignObject>` labels and keeps
the SVG text fallback for rasterizers and other compatible consumers.

Use `scope = "tree"` when one attribute should process children inside an inline module, trait, impl block, struct, or enum:

````rust
#[cfg_attr(
    all(doc, feature = "doc-diagrams"),
    merman_rustdoc::merman(scope = "tree")
)]
pub mod api {
    /// ```mermaid
    /// flowchart TD
    ///   Request --> Handler --> Response
    /// ```
    pub fn handler() {}
}
````

Rendering is deferred until Rust has processed conditional compilation. A child function, field,
or enum variant excluded by `cfg` does not render diagrams or read its Mermaid includes. The macro
does not evaluate `cfg` expressions itself.

A child with its own `merman` attribute inherits rendering options from the parent's
`scope = "tree"` and overrides only the options it explicitly supplies. `scope` itself is not
inherited: it defaults to `item`, so the child changes only its own docs and its descendants keep
the parent's configuration. Use `scope = "tree"` on the child to apply its effective rendering
options to its visible descendants. For example:

````rust
#[cfg_attr(all(doc, feature = "doc-diagrams"), merman_rustdoc::merman(scope = "tree", source = "details"))]
pub mod api {
    #[cfg_attr(all(doc, feature = "doc-diagrams"), merman_rustdoc::merman(theme = "dark"))]
    /// ```mermaid
    /// flowchart TD
    ///   Request --> Response
    /// ```
    pub fn request() {}
}
````

Here `request` uses the dark theme and inherits `source = "details"`. To start from defaults,
write `merman_rustdoc::merman(inherit = "off", theme = "dark")`: this uses `source = "hide"`,
the default transparent background, and no inherited `id_prefix`, then applies the local dark
theme. `inherit = "off"` changes the base configuration; any explicit local option still applies.

Inheritance also works when the attribute is imported with `use` or renamed. Attributes apply
to their selected documentation in expansion order. An item with no documentation is unchanged
by `scope = "item"`; its options are not saved for a later `scope = "tree"` attribute. Prefer one
attribute per item and select `scope = "tree"` when configuring descendant documentation.

If a child's `cfg_attr` condition is false, its local macro does not run and the parent's tree
configuration still applies. Cargo dependency renaming is supported; use the dependency's local
name in the public attribute path.

An external `mod api;` cannot be traversed by a proc macro. Annotate items in that module directly
instead. Fields and enum variants are processed through an enclosing `scope = "tree"`; the public
attribute is intended for items.

### Generated Items and Diagram Identity

Ordinary attributes and separate `macro_rules!` invocations receive automatic namespaces.
If one declarative-macro invocation generates identical annotated methods in different impls,
annotate each complete impl with `scope = "tree"` so its trait/type identity is available, or
supply distinct `id_prefix` values in the generated branches. The same explicit prefix rule
applies to identical generated methods whose outer calls have the same line and column in
different files. Stable procedural macros do not expose every outer expansion context; no
process-global counter is used to disguise this boundary.

## Resource Budgets

Rustdoc uses the `trusted-native` profile for offline documentation builds, matching the CLI's
local-file workflow. It allows 15,000,000 layout work units per diagram and theme variant while
retaining finite source, model, nesting, and SVG limits. Ordinary documentation needs no budget
configuration. The general library and Web defaults remain `interactive` (14,100,000 units).

Work units measure deterministic admission work, not milliseconds, bytes, or a Mermaid syntax
limit. Alpha.7 selects ELK for Class and other supported families when compiled in; nested
namespaces can require more work than the former Dagre default. The native budget is calibrated
against the registered corpus and nested-Class controls, rather than source lines or node count.

For an exceptional trusted diagram, increase only the budget named by the diagnostic:

```rust
#[cfg_attr(
    all(doc, feature = "doc-diagrams"),
    merman_rustdoc::merman(max_layout_work_units = 20_000_000)
)]
/// include_mmd!("docs/diagrams/architecture.mmd")
pub fn architecture() {}
```

The integer must be positive and fit the build host's `usize`; quoted numbers, expressions,
and zero are rejected. The example value is not a guarantee for every diagram. A resource
error's `actual` value identifies the charge that was rejected, not the total budget a successful
render would need. Each diagram and each light/dark variant receives its own budget.

A doc expansion can embed at most 32 MiB of generated diagram HTML in total, including both
light/dark SVGs, wrappers, optional source details, and Markdown container prefixes. Ordinary
doc text does not count. The macro reports the first diagram that would exceed the limit,
even with `fail = "keep-source"` or an unbounded resource profile. Split large sets of diagrams
across documented items.

Use `resource_profile = "interactive"` or `"constrained"` when intentionally tightening the broader
input/model/output policy for a restricted build environment. `unbounded-for-trusted-input`
explicitly removes policy ceilings for trusted documentation; hard implementation guards remain.
An explicit `max_layout_work_units` applies after the selected profile, including the unbounded
profile. Choose a finite override when only one budget needs to change.

Both options follow `scope = "tree"` inheritance. A child overrides only the fields it supplies;
changing its profile preserves an inherited explicit layout limit. `inherit = "off"` resets both
to defaults before applying local options. Mermaid frontmatter and init directives cannot override
these host limits, and the attribute macro does not read `merman-rustdoc.toml`.

## Supported Inputs

- Backtick or tilde Mermaid fences, including in lists, blockquotes, and footnotes.
- Multiple diagrams on one item, with isolated SVG IDs.
- `include_mmd!("path/to/file.mmd")`.
- Item docs on functions, modules, structs, traits, and impl blocks.
- Field and variant docs visible to an enclosing `scope = "tree"`.
- Line comments, block doc comments, and literal multiline `#[doc = "..."]` attributes.
- Recursive inline items with `scope = "tree"`.
- Re-exported docs when the upstream item was rendered first.
- Normal Markdown, prose, and footnotes around diagrams.

Literal doc attributes on the same item are combined across ordinary attributes, preserving
Markdown structure and indentation. Dynamic doc expressions, such as `#[doc = include_str!(...)]`,
remain unchanged and form boundaries between rewritten groups; do not split one Mermaid block
across such a boundary. Code examples and HTML comments are preserved.

Diagram fences and standalone include directives can appear in ordered or unordered lists,
blockquotes, footnotes, and nested combinations of these containers. Keep the container's explicit
indentation and every blockquote marker on the diagram or directive lines. The generated SVG stays
inside that container, with neighboring Markdown preserved. For example:

````markdown
- Request flow:

  ```mermaid
  flowchart TD
    Request --> Response
  ```

> include_mmd!("docs/diagrams/architecture.mmd")

See the architecture note.[^architecture]

[^architecture]:
    include_mmd!("docs/diagrams/architecture.mmd")
````

A standalone include on a Markdown lazy continuation line, with its list indentation or blockquote
markers omitted, reports an error explaining the missing prefix. Add that indentation or marker,
or use `fail = "keep-source"` to retain the directive. The CLI rustdoc Markdown path uses the same
container rules.

The macro deliberately does not:

- rewrite crate-level inner docs written with `//!`;
- evaluate Markdown from `#[doc = include_str!("...")]`;
- traverse external `mod name;` files;
- resolve rustdoc symbol links inside SVG text;
- fetch Mermaid source or assets from remote URLs;
- inject Mermaid JavaScript into generated pages.

For a crate-level architecture diagram, place the docs on a public module or another public item.

## Failure And Security Policy

The default `fail = "error"` stops `cargo doc` when source loading, parsing, rendering, or sanitization fails. This is the recommended CI behavior. Use `fail = "keep-source"` when documentation should remain buildable while preserving the unresolved Mermaid fence.

The default `sanitize = "strict"` uses the renderer's SVG validation before inserting diagrams into
rustdoc. It checks SVG and embedded HTML resource attributes, scripts, event attributes, and CSS
URLs, including escaped forms. Safe `<foreignObject>` labels remain available in browser output.
Disable validation only for deliberate renderer debugging; `sanitize = "off"` trusts the generated
SVG as raw HTML but still applies SVG ID isolation.

The refactored output changes two observable defaults: root backgrounds are transparent, and SVG
IDs use occurrence namespaces. Do not depend on historical SVG IDs. Stricter resource validation
also rejects unsafe SVG that older versions could accept; use supported local diagram content or
fix the resource reference instead of disabling validation.

## Troubleshooting

**The page still shows a Mermaid fence.** Confirm the item has the attribute, the dependency feature is enabled, and the `cfg_attr` uses the same `doc-diagrams` gate:

```sh
cargo doc --features doc-diagrams
```

**`include_mmd!` cannot find a file.** Resolve the path from the crate containing `Cargo.toml`, not from the Rust source file.

**docs.rs does not render diagrams.** When the dependency is optional, include `features = ["doc-diagrams"]` under `[package.metadata.docs.rs]`.

**A build reports a missing capability.** Math is opt-in in this checkout; add `math` to the
dependency's features for math labels. With `default-features = false`, add `layout-dagre` (or
`layout-shoal`) for graph families, `layout-cytoscape` for Architecture/Mindmap, and `layout-elk`
when the selected layout requires ELK.

**A re-export has no rendered diagram.** The upstream item's macro must expand while the upstream docs are built; a downstream re-export cannot render source that was never expanded.

## License And Notices

Merman's own code is licensed under either Apache-2.0 or MIT at your option. This checkout's
default includes `layout-elk` and carries the EPL-2.0 ELK source closure. Disable default features
and select the required diagram families plus `svg`, `layout-dagre`, and `layout-cytoscape` to omit it. Distribute the matching notices and
source provenance from [`THIRD_PARTY_NOTICES.md`](https://github.com/Latias94/merman/blob/main/THIRD_PARTY_NOTICES.md)
with that artifact. Math-enabled builds may also include the OFL-1.1 RaTeX font closure.

The user-facing attribute pattern is inspired by [`aquamarine`](https://github.com/mersinvald/aquamarine). Merman differs by rendering SVG during documentation builds instead of loading Mermaid in the browser.
