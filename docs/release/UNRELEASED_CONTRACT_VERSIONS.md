# Unreleased contract version audit

The baseline is published [v0.12.5](../../CHANGELOG.md#0125---2026-12-16) (2026-12-16).
The 0.12 patch releases preserve the wire contracts introduced in 0.12.0. Deploy generated
wrappers and native or WASM artifacts from the same revision.

## Published v0.12.5 baseline

| Surface | Version |
| --- | --- |
| Mermaid reference / parser | `12.4.1` / `@mermaid-js/parser@2.0.1` |
| Theme v2 documents and catalog | Schema `2` |
| Binding Options JSON | Schema `4` |
| CLI discovery and commands | Contract `9` |
| Web / Node.js transports | API `12` / API `3` |
| Native C / Flutter | ABI `4` |
| UniFFI (Python / Swift) | API `8` |
| Android JNI | Transport `2` |
| WASI | ABI `1` |
| Typst plugin | ABI `4` (wrapper `0.7.0` follows its own release track) |
| Analysis facts / diagnostics | Schema `3` / schema `1` |
| ASCII output / DrawList | Schema `4` / schema `1` |

The [mmdc compatibility contract](../alignment/CLI_COMPATIBILITY.md) follows `mmdc@11.16.0`.
The [reference bundle](../../tools/upstreams/MERMAID_REFERENCE_BUNDLE.json) selects CLI
`12.2.0` for upstream verification. See [publish order](PUBLISH_ORDER.md) for independent
channels, including Typst.

## Unreleased v0.13.0 changes

[ADR-0107](../adr/0107-mermaid-13-alignment-and-shoal-default.md) defines the planned input,
feature, layout and SVG defaults. The [Mermaid 13 oracle](../../tools/upstreams/mermaid-v13-oracle/)
uses the JavaScript API of `mermaid@13.0.0`, which also ships its own `mermaid` CLI.

Version assignments are pending. Record each public contract change here with its published
version, new version, reason and migration action when the implementation lands.

## Theme v2 follow-up

The [0.11.0 to 0.12.0 upgrade guide](V0110_TO_V0120_UPGRADE_GUIDE.md) covers the shipped
Theme v2, binding, CLI and Rust `ExportError` migrations. See the
[Theme v2 guide](../rendering/custom-diagram-themes.md) and
[Binding Options JSON](../bindings/OPTIONS_JSON.md#diagram-theme) for authoring and selection.

## Source appearance and render-evidence follow-up

This `0.10.0-alpha.2` migration (analysis facts schema `3` with required per-diagram `appearance`
evidence, `theme_execution_evidence.version: 2`, and Web transport API `9`) shipped in stable
`0.10.0`. See the [0.9.3 to 0.10.0 upgrade guide](V093_TO_V0100_UPGRADE_GUIDE.md) and the
[archived v0.10.0 contract audit](https://github.com/Latias94/merman/blob/v0.10.0/docs/release/UNRELEASED_CONTRACT_VERSIONS.md#source-appearance-and-render-evidence-follow-up)
for the historical transition record.
