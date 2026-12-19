# Merman For Python

[![PyPI](https://img.shields.io/pypi/v/merman.svg)](https://pypi.org/project/merman/) [![Python](https://img.shields.io/pypi/pyversions/merman.svg)](https://pypi.org/project/merman/) [![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-59636e.svg)](https://github.com/Latias94/merman/blob/main/LICENSE-MIT)

Parse, analyze, lay out, and render Mermaid diagrams from Python without a browser or JavaScript runtime. The package ships Merman's Rust engine and exposes it through UniFFI.

The installation commands below pin Python package version `0.12.5` ([Mermaid `12.4.1` baseline](https://github.com/Latias94/merman/blob/main/docs/release/PACKAGE_SURFACES.md#release-versions)). Check the [host installation guide](https://github.com/Latias94/merman/blob/main/docs/release/PREBUILT_PRODUCTS.md#published-versions) for verified versions and channel availability. Use the [0.11.0 to 0.12.0 upgrade guide](https://github.com/Latias94/merman/blob/main/docs/release/V0110_TO_V0120_UPGRADE_GUIDE.md) when migrating from `0.11.0`.

> `0.12.5` uses UniFFI binding API `8`, Options JSON schema `4`, facts schema `3`, and ASCII output schema `4`. Published `0.11.0` wheels also use API `8` with Options JSON schema `3`. Install the matching Python wrapper and native library as one wheel.

## Install

Install the exact version documented here:

```sh
python -m pip install --only-binary=:all: 'merman==0.12.5'
```

The package supports Python `>=3.9` through the UniFFI/ctypes transport with five native wheels:

| Rust target | Wheel platform |
| --- | --- |
| `aarch64-apple-darwin` | `macosx_11_0_arm64` |
| `x86_64-apple-darwin` | `macosx_10_13_x86_64` |
| `aarch64-unknown-linux-gnu` | `manylinux_2_28_aarch64` |
| `x86_64-unknown-linux-gnu` | `manylinux_2_28_x86_64` |
| `x86_64-pc-windows-msvc` | `win_amd64` |

Linux wheels build, undergo `auditwheel` repair, and run installed consumers in pinned official manylinux_2_28 images on their native CPU. They require glibc `2.28+`; musl Linux and Windows ARM64 are outside this matrix. Normal wheel installation needs no Rust compiler. There is no qualified source distribution; use the repository's explicit source helper when building from the matching `0.12.5` source revision. Build the wrapper and native library together to preserve the binding contract.

For the previous stable `0.9.3` installation, use the [tagged guide](https://github.com/Latias94/merman/blob/v0.9.3/platforms/python/merman/README.md).
That release uses Options JSON schema `2`, omits math, and has three wheels, including a
`manylinux_2_35_x86_64` wheel. Its binaries do not provide the theme API documented here.

## Render A Diagram

```python
import merman

client = merman.Merman()

source = "flowchart TD\nA[Hello] --> B[World]"
svg = client.render_svg(source, None)
print(svg[:4])  # <svg
```

The same one-shot facade exposes `render_png`, `render_jpeg`, `render_pdf`, `render_ascii`, `draw_list_json`, `parse_json`, `layout_json`, `analyze_json`, `validate`, theme and lint metadata, ASCII support grades, and the complete diagram-family capability catalog. The ordinary wheel supports SVG including math, `DrawList v1` JSON (`draw-list`), Cytoscape and ELK layout, ASCII, semantic/layout operations, analysis, validation, and document analysis. PNG, JPEG, and PDF methods remain available for custom current-contract libraries; the ordinary wheel raises `MermanError.Binding` with `MISSING_CAPABILITY` and the exact codec capability ID. `MermanOperationRequestV4` plus `client.execute()` is the generic, descriptor-owned form of those named methods and returns binary-safe data with media type and typed operation metadata. Generic options belong in `MermanOperationRequestV4.options_json`; `execute()` has no separate options argument. The current-source binding API is `8`; `MermanOperationRequestV4` retains its record name and carries an optional `MermanOperationControl` for cooperative cancellation and relative deadlines. ASCII capability records expose layout/presentation/width/encoding/fallback admission arrays. Current ASCII output plans use schema `4` with explicit encoding, nullable primary geometry, requested/effective layouts, and Compact-attempt information.

Ordinary interactive rendering handles formulas:

```python
svg = client.render_svg('flowchart TD\nA["$$x^2$$"] --> B[Done]', None)
```

The `constrained` resource policy still excludes the native math backend. A constrained engine
can render ordinary text diagrams and rejects formula input with the typed missing `math`
capability error. Choose resource policy for the input's trust level; installing a math-capable
wheel does not relax resource admission.

## Reuse An Engine

Construct `MermanEngine` directly when calls share baseline options. A `with` block closes the
engine when it exits.

````python
with merman.MermanEngine(
    options_json='{"svg":{"pipeline":"readable"}}',
    services=None,
) as engine:
    result = engine.render_svg_result(source, '{"svg":{"diagram_id":"preview"}}')
    svg = result.data.decode("utf-8")
    facts = engine.analyze_document_facts_json(
        "```mermaid\n" + source + "\n```",
        "file:///workspace/README.md",
        None,
    )
````

Use `render_svg()` for SVG text, or `render_svg_result()` for SVG bytes and operation metadata.
For native output, set `svg.native_math_fallback` in options JSON to `"source-text"` or `"drop"` to
opt in to math fallback. `get_native_math_fallback(result.metadata)` returns the policy and
`fallback_count` when fallback occurred.

A custom UniFFI build with `outlined-svg` accepts `options_json='{"svg":{"outlines":true}}'`
on these SVG methods. It uses installed system fonts to turn labels into outlines for SVG image
viewers. Outlined labels cannot be selected as text. Check the runtime catalog for `outlined-svg`
before requesting this mode.

`options_json` is optional and follows [Options JSON schema `4`](https://github.com/Latias94/merman/blob/main/docs/bindings/OPTIONS_JSON.md). Invalid options and engine failures raise typed `MermanError` variants. Reusable request options deeply merge over the construction baseline for one operation without mutating it. They cannot change the constructor-owned `runtime_policy`. `MermanError.Binding.kind` distinguishes `UNKNOWN_OPERATION` from `MISSING_CAPABILITY`; only the latter carries a non-null, descriptor-owned `capability_id`.

Use `svg_options_json()` to set the SVG producer or request a default layout backend. Supplied
fields override their counterparts in `base_options_json` and preserve sibling options.

```python
from merman import Merman, svg_options_json

options = svg_options_json(
    profile="auto",
    base_options_json='{"svg":{"diagram_id":"preview"}}',
)
svg = Merman().render_svg("flowchart LR\nA --> B", options)
```

For mixed families, leave the backend unset. To disable the Shoal preference or request
legacy behavior, use `svg_options_json(profile="auto", prefer_shoal=False, compatibility="mermaid-12")`.
Reserve `layout_backend="shoal"` for families that support it.

The helper accepts `"parity"`, `"compact"`, and `"auto"`. Omitting `svg.profile` keeps Mermaid
12.4.1 Parity on the standard wheel. `"auto"` selects Compact for plain diagrams and falls back to
Parity for explicit HTML labels, Sankey gradients, hand-drawn looks, or `"compatibility":"mermaid-12"`.
Pass `profile="parity"` explicitly when you need fixed Mermaid 12.4.1 markup across every diagram.

Release wheels use deterministic runtime state and do not bundle native clock, time-zone, or random adapters. A custom source build may enable the atomic `native-runtime` feature and then select `{"runtime_policy":"native"}`. The default wheel raises the generated unsupported-operation error when native policy is requested, and runtime discovery reports concrete adapter IDs only when they are present.

Choose a profile from the shared [resource decision table](https://github.com/Latias94/merman/blob/main/docs/bindings/OPTIONS_JSON.md#resource-options), then use the generated builder:

```python
from merman import ResourceOptionsBuilder, ResourceOverrideId, ResourceProfile

resource_options = (
    ResourceOptionsBuilder()
    .profile(ResourceProfile.CONSTRAINED)
    .limit(ResourceOverrideId.MAX_SOURCE_BYTES, 4 * 1024 * 1024)
    .build()
    .to_options_json()
)
svg = client.render_svg(source, resource_options)
```

Use `CONSTRAINED` for untrusted, public, or multi-tenant input; `INTERACTIVE` is for cooperative local editing. Leave the profile unset when a reusable request must inherit its constructor ceiling. The native CLI's default is intentionally separate (`trusted-native`).

Call `client.runtime_catalog_json()` to inspect the loaded runtime catalog and exact resource profile values instead of duplicating limits in application code. Decode `client.theme_catalog_json()` for the theme catalog of the loaded artifact. `merman.get_runtime_catalog(client)` strictly validates its flat schema `1` artifact facts, package identity, transport API, supported options/payload schema IDs, named metadata IDs, sorted stable IDs, and local output/operation relations as one atomic response. New stable IDs remain forward compatible. The current direct binding API version is `8`, independent from native C ABI and the text-measurement protocol version.

For API 8, replace `binding_api_version_v7()` with `binding_api_version_v8()` and regenerate the
package and native library together. ASCII schema `4` replaces `overflowed` with
`primary_overflowed` and `emitted_overflowed`, and adds `requested_graph_presentation`.
`primary_width`, `primary_height`, `layout_profile`, and `primary_overflowed` become `None`
together when no valid primary layout was produced; measured `0` and `False` remain meaningful.
Use emitted dimensions and `emitted_overflowed` for the actual output without inventing primary
values. Discover admitted policies through `graph_presentations` on records returned by
`client.ascii_capabilities()`, and request `ascii.graph_presentation` (`strict` by default, or
`adaptive` for admitted families). Preserve `requested_layout_profile` and `compact_attempted` as native selection
evidence. The native renderer selects layout and fallback. The outer operation metadata
uses schema `1` independently of ASCII output plan versions.

Diagnostics use schema `1` and parser facts use schema `3`, independently of UniFFI binding API `8`. Other facts versions are rejected at the boundary; consumers of the removed TextScan shape and Flowchart-only rich graph must migrate to generic parser-backed items and explicit unavailable bodies. Every diagram now requires `appearance` with `known` or `unknown` state; known declarations carry source provenance and byte spans. See the [source appearance migration](https://github.com/Latias94/merman/blob/main/docs/release/UNRELEASED_CONTRACT_VERSIONS.md#source-appearance-and-render-evidence-follow-up).

Version `0.10.0a2` uses facts schema `3` and theme execution evidence schema `2`; `0.10.0a1` retains facts schema `2` and theme execution evidence schema `1`. UniFFI binding API `7` and Options JSON schema `3` are unchanged between these alphas, so upgrade the complete wheel and update JSON consumers together even though the transport version is unchanged.

For generic operations, construct `MermanOperationControl(timeout_ms=...)`, retain it in the host,
and put it in `MermanOperationRequestV4.control`. Calling `cancel()` from another thread requests
cooperative termination. `MermanError.Binding.cancellation` reports the reason and observed phase;
resource failures continue to use the separate `resource` field. Opaque callbacks may complete
before the next checkpoint, so hard preemption requires a worker or process boundary.

## Diagram Themes

Call `client.theme_catalog_json()` and decode schema `2` to discover built-in presets, classic Mermaid IDs, and native theme capability flags by family. Each preset lists its appearance choices, default appearance, and six swatches for the default.

```python
import json
import merman
from merman.theme import export_theme_preset, resolve_theme

client = merman.Merman()
document = export_theme_preset(client, "studio")
resolution = resolve_theme(client, document, appearance="dark", auto_fix_contrast=True, expand=True)
if resolution["ok"] is False:
    raise ValueError(resolution["message"])

print(resolution["contrast_grade"], resolution["contrast_rows"])
rendered = client.render_svg_result(
    "flowchart LR\nA[Review] --> B[Publish]",
    options_json=json.dumps({
        "theme": {"document": resolution.get("fixed_document", document), "appearance": "dark"},
        "background": "transparent",
    }),
)
print(json.loads(rendered.metadata.raw_json)["theme_outcome"])
```

Both helpers accept `Merman()` or `MermanEngine(...)`. `export_theme_preset` returns an editable dictionary with all declared appearances. `resolve_theme` accepts a mapping or original JSON text and returns either resolved settings, notices, and a contrast report or a diagnostic. Pass text directly, without `json.loads`, to retain document-relative `line`, `column`, and `path`, including duplicate-key diagnostics. `expand=True` returns `expanded_document`. `auto_fix_contrast=True` returns `fixed_document` when changes were made. Neither mutates the input or changes subsequent renders unless you use the returned document. Binding errors such as an unknown preset or unavailable capability still raise `MermanError.Binding`. [Authoring smoke](examples/theme_authoring.py)

Use a preset ID such as `"studio"`, an inline Theme v2 document, or a selector containing `preset` or `document` as the `theme` value. Select `appearance` and `precedence` in a selector. Set `site_config.theme` for classic Mermaid themes. For a reusable engine, omit `theme` to inherit its selection or use `"none"` to clear it for one request. `background` replaces the SVG canvas paint. On custom artifacts with PNG, JPEG, or PDF export, use `export_matte` for an opaque export backing color. Native themes supply palettes for truecolor and 256-color ASCII, and `ascii.theme` supplies an explicit override. [Theme v2 schema](https://github.com/Latias94/merman/blob/main/schemas/theme-v2.schema.json)

## Text Measurement

Merman owns a deterministic, font-agnostic text measurer by default. Keep it for servers, CLIs, CI, and documentation builds.

GUI, browser automation, and WebView hosts can implement `MermanTextMeasurer`, start with `MermanEngineServices()`, call `with_text_measurer(...)`, and pass the returned immutable bundle to `MermanEngine(options_json, services)`. The original bundle remains unchanged, and the callback is immutable for that engine; construct a different engine to change or remove it. Text-measurement protocol 1 exposes 23 exact operations (`0..22`), and each handled `MermanTextMeasureResult` must use the `MermanTextMeasurementResultKind` required by `request.operation`. Return `None` for operations that cannot be measured synchronously and faithfully. Invalid results and Python exceptions delivered through UniFFI's generated callback trampoline fall back for that operation; Merman does not claim to catch arbitrary foreign unwinds outside that generated boundary.

Use a real font API from the surface that displays the SVG rather than estimating width from character counts. Keep callbacks fast and do not re-enter the same reusable engine while its callback is active. Callback-free engines allow concurrent operations; callback engines serialize admission and report typed `BUSY` to a competing caller, while same-engine callback reentry reports `REENTRANT_CALL`. The [host measurement guide](https://github.com/Latias94/merman/blob/main/docs/bindings/HOST_TEXT_MEASUREMENT.md) documents every operation and fallback; the repository's [Python smoke example](https://github.com/Latias94/merman/blob/main/platforms/python/merman/examples/smoke.py) demonstrates one representative callback path while owner-local tests enforce the complete protocol.

The generated callback is `measure(self, request)`, not `measure_text`. One-shot and reusable operations accept request-local `options_json`; reusable values deeply merge over the construction baseline for that call. The linked smoke example remains the source-owner callback and theme reference. Final wheel qualification uses the standalone [installed consumer](https://github.com/Latias94/merman/blob/main/platforms/python/merman/examples/wheel_smoke.py), which can run outside the repository.

## Output And Platform Limits

- SVG may contain styles, markers, and `foreignObject` HTML labels; the final viewer must support the selected SVG pipeline.
- All APIs are synchronous. Run expensive rendering outside a GUI event loop.
- Wheels bundle a platform-specific native library and are not portable across operating systems or CPU families.
- Merman targets structural and semantic Mermaid compatibility; browser font rendering and DOM measurements can still differ unless the host provides matching metrics.

Query `diagram_family_capabilities()` and `ascii_capabilities()` at runtime instead of assuming that every build profile or output format supports every family.

Custom artifacts with binary exports expose `MermanOutputPlan` as an open record. Switch on `kind`,
inspect `raster`, `pdf_filter_images`, or `ascii` for known plans, and retain `raw_json` so a newer
native library can report a future plan without forcing Python into a closed enum. The ASCII plan
records the selected projection, encoding, emitted dimensions, and viewport fallback outcome.

## Local Development

The Python package build backend supports Python 3.9 or newer. Its isolated environment
selects `setuptools>=82.0.1,<83` on Python 3.9 and `setuptools>=84.2.1` on Python
3.10 or newer; Setuptools 83 dropped Python 3.9 support. These build-only
requirements do not change the wheel's Python `>=3.9` runtime requirement.

Build the descriptor-owned native library, regenerate bindings, assemble a wheel, install it into an isolated environment, and run the smoke test with:

```sh
python3 scripts/build-python-uniffi-wheel.py --run-smoke
```

The helper resolves the `python-uniffi-native` artifact recipe and chooses the platform library name (`.dylib`, `.so`, or `.dll`). The bundled release library excludes `binding-generation`; only source generation enables that feature. It also embeds the checked-in Rust dependency license report for the selected target rather than the union of every published wheel target. For manual binding generation, follow the [UniFFI maintainer guide](https://github.com/Latias94/merman/blob/main/crates/merman-uniffi/README.md).

`--run-smoke` installs the built wheel without dependency resolution into a temporary environment
and executes the standalone consumer with isolated imports outside the checkout. It checks
wrapper/library identity, actual formula glyph geometry, constrained-policy rejection, and absent
codecs. A local Linux helper build is a host wheel; only the release owner's pinned manylinux
build/repair/execution qualifies the advertised glibc baseline. The owner separately repeats the
installed-wheel consumer on Python `3.9` and `3.14` for each target.

## Documentation And Releases

- [Python binding guide](https://github.com/Latias94/merman/blob/main/docs/bindings/PYTHON_UNIFFI.md)
- [Package changelog](https://github.com/Latias94/merman/blob/main/platforms/python/merman/CHANGELOG.md)
- [Diagram coverage](https://github.com/Latias94/merman/blob/main/docs/alignment/STATUS.md)
- [Issue tracker](https://github.com/Latias94/merman/issues)
- [Source repository](https://github.com/Latias94/merman)

PyPI is the supported registry channel for the Python package. Use the [host installation guide](https://github.com/Latias94/merman/blob/main/docs/release/PREBUILT_PRODUCTS.md#published-versions) to select a verified PyPI version or GitHub Release wheel; this README does not imply support for platforms without a listed wheel.

## License And Notices

This package is available under MIT or Apache-2.0. The installed distribution carries the exact release license, notices, and upstream texts under its `.dist-info/licenses/` directory. Online copies live in the repository's [Python package directory](https://github.com/Latias94/merman/tree/main/platforms/python/merman).
