# merman-render-graph

Rendering for Mermaid graph diagrams. The `diagram-architecture` feature owns Architecture
presentation and complete SVG emission. `layout-cytoscape` adds the fCoSE adapter. The
facade selects the backend and supplies the operation context and canonical routes.

The `diagram-er` feature owns ER configuration, theme
binding, label preparation, and complete SVG emission. `merman-render` selects the layout backend,
supplies canonical routes and the operation context, and applies terminal SVG policies.
`layout-dagre` and `layout-elk` enable the respective ER adapters. `layout-shoal` adds marker
footprints for routing and viewport geometry.

The `diagram-class` feature owns Class style binding, label preparation, and complete SVG
emission. The facade selects the layout backend and supplies measurement services, the
createText image-sizing policy, and canonical routes. `layout-dagre` and `layout-elk` enable
the respective Class adapters. For Dagre, the renderer owns the typed terminal-label
measurements and the solver carries only their index. The debug graph still exposes
terminal measurements through its original metadata fields.

The `diagram-c4` feature owns C4 style and text preparation, grid layout, and complete SVG
emission. The facade supplies routed geometry when the operation selects Shoal.

The `diagram-requirement` feature owns Requirement preparation, Dagre and ELK layout,
and complete SVG emission. `merman-render` selects the backend and supplies
canonical geometry, viewport settings, and terminal policies.

The `diagram-git-graph` feature owns GitGraph preparation, layout, theme binding, and
complete SVG emission. `merman-render` supplies routed measurement, viewport context,
and terminal SVG policies.

The `diagram-mindmap` feature owns Mindmap styles, prepared labels, TidyTree layout, and
complete SVG emission. Optional loader features enable Dagre, ELK, or CoSE-Bilkent layout.
`merman-render` selects the loader, supplies measurement services, the createText
image-sizing policy, and the Swimlane service, and applies terminal SVG policies.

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
