# merman-render-graph

[![Crates.io](https://img.shields.io/crates/v/merman-render-graph.svg)](https://crates.io/crates/merman-render-graph) [![Documentation](https://docs.rs/merman-render-graph/badge.svg)](https://docs.rs/merman-render-graph) [![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-59636e.svg)](https://github.com/Latias94/merman/blob/main/LICENSE-MIT)

Rendering for Mermaid graph diagrams. The `diagram-architecture` feature owns Architecture
preparation and complete SVG emission. `layout-cytoscape` adds the fCoSE adapter. The
facade selects the backend and supplies the operation context and canonical routes. Both
providers retain the same resolved theme for layout measurement and SVG emission.

The `diagram-er` feature owns ER configuration, theme binding, measured labels, layout
preparation, and complete SVG emission. The bundled Swimlane adapter uses the shared measured
kernel without enabling the Flow renderer. The facade selects and admits the backend, supplies the
operation context and any canonical Shoal geometry, and applies terminal SVG policies.

The `diagram-class` feature owns Class theme binding, label and layout preparation, and
complete SVG emission. The facade selects and admits the layout backend and supplies
measurement services, the createText image-sizing policy, and canonical Shoal routes. Class
dispatches the non-Shoal adapters and keeps a Layered-to-Dagre retry on the same operation
budget, subject to the facade's Dagre policy. Dagre carries an index into the renderer's
typed terminal-label measurements. The debug graph still exposes them through its
original metadata fields.

The `diagram-c4` feature owns C4's built-in grid, theme and text preparation, and complete
SVG emission. The facade supplies the canonical layout when the operation selects Shoal.
Both paths use the same prepared artifact to keep measured layout and terminal paint paired.

The `diagram-requirement` feature owns Requirement preparation, Dagre and ELK layout,
and complete SVG emission. `merman-render` selects the backend and supplies
canonical geometry, viewport settings, and terminal policies.

The `diagram-git-graph` feature owns GitGraph preparation, layout, theme binding, and
complete SVG emission. `merman-render` supplies routed measurement, viewport context,
and terminal SVG policies.

The `diagram-mindmap` feature owns Mindmap styles, prepared labels, TidyTree and Swimlane
layout, and complete SVG emission. Optional loader features enable Dagre, ELK, or CoSE-Bilkent
layout. `merman-render` selects the loader, supplies measurement and image-sizing policies,
and applies terminal SVG policies.

The `diagram-state` feature owns State presentation binding, label measurement, and
complete SVG emission. `merman-render` selects the layout backend, supplies its route
geometry and the operation context, and applies terminal SVG policies. `layout-dagre` and
`layout-elk` enable the respective State adapters. The Dagre adapter owns typed transition
identities, self-loop segments, and cluster endpoints. The debug graph still returns
the original edge metadata fields.

The `diagram-usecase` feature owns Usecase style binding, label preparation, Dagre and ELK
layout, and complete SVG emission. `merman-render` selects the layout backend, supplies
canonical routes when using Shoal, and applies terminal SVG policies.

This crate exposes a workspace-internal service provider interface (SPI). It is published in
lockstep with Merman and expects an exact version match with the Merman crates that use it.

Use `merman` for source-to-output rendering.
