# merman-render-flow

[![Crates.io](https://img.shields.io/crates/v/merman-render-flow.svg)](https://crates.io/crates/merman-render-flow) [![Documentation](https://docs.rs/merman-render-flow/badge.svg)](https://docs.rs/merman-render-flow) [![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-59636e.svg)](https://github.com/Latias94/merman/blob/main/LICENSE-MIT)

The `diagram-flowchart`, `diagram-swimlane`, and `diagram-agentflow` selectors enable the shared
Flow renderer. It owns config and theme binding, shape and label geometry, source styles,
native typography admission, and complete Mermaid SVG emission. With `native-compact` and one of
`layout-dagre`, `layout-elk`, or `layout-shoal`, Flowchart can also emit standalone compact SVG for
admitted classic diagrams. See the [SVG output guide](https://github.com/Latias94/merman/blob/main/docs/rendering/SVG_OUTPUT_PIPELINE.md#native-compact-svg)
for backend, shape, label, and subgraph support. Edge geometry queries use the same prepared routes
and label positions as SVG.

The Dagre and ELK adapters prepare, solve, and project layout in this crate. The Dagre adapter
keeps typed edge identities, self-loop segments, and cluster endpoints in the renderer. The
solver carries only their index. Flow owns Swimlane source preparation and the BPMN outline
policy. The measured solver and layout projection live in `merman-render-core`, which ER and
Mindmap use directly. Flow's `layout-swimlane` feature forwards the kernel without enabling SVG
styling or curve dependencies.
`merman-render` selects and admits the backend,
supplies the host's measurement, icon, and math services, and applies final SVG output policy.
The Shoal solver and bridge retain their separate ownership and supply canonical routes for Flow
to paint.

This crate exposes a workspace-internal service provider interface (SPI). It is published in
lockstep with Merman and expects an exact version match with the Merman crates that use it.

Use `merman` for source-to-output rendering.
