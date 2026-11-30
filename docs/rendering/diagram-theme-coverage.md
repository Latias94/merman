# Native Theme Coverage

Run `merman-cli theme list --json` and read `families[].capabilities` for the installed build. SDKs expose the same data through the `theme-catalog` metadata operation. An SVG-enabled full build has 34 logical families and 37 syntax entry points, including the Railroad dialects. [Renderer registry](../../crates/merman-render/src/theme/mod.rs) · [Capability flags](../../crates/merman-theme-contract/src/v2/mod.rs)

Each renderer family maps semantic settings to visible objects. A connector color applies to Flowchart arrows, Sequence messages, and XY Chart axes. Categorical slots supply the colors of series, slices, or branches where a family consumes them. The root canvas is shared. Families apply typography during layout when it affects geometry.

Native SVG roots set their own letter spacing, word spacing, text transformation, and direction so surrounding page styles do not change the size of premeasured labels.

For charts, inspect the plotted series, labels, and legend together. XY Chart consumes gridlines, bar radius and wireframe, line point markers, and categorical patterns. Pie separates slices with gaps that expose the canvas and uses the series' paired text color. Sankey and Treemap draw categorical fills in their own layers. Tree View and Railroad use the code font slot for their notation.

Native Journey wraps task and section captions to their measured boxes and emits SVG text by default. An authored `journey.textPlacement: fo` also supplies the measured lines as its SVG fallback. Scores outside the plotted zero-to-five range use the nearest endpoint, and invalid scores use a neutral face.

The native capability mask describes the implemented settings for the family. Ordinary renders report theme compilation notices and an explicit source-theme selection. Custom themes also report requested treatments the family cannot apply. Built-in presets use the family's supported treatments by default. A request using `RequirePortable` enforces support for requested treatments. `form.chart` applies to chart families and the Wardley grid. Elements such as a note, title, or legend still depend on the source. Test each output format with the intended fonts, background, and export options. The ASCII palette projects the family's effective roles into a terminal's color encoding.

With Shoal, Flowchart, Agentflow, and Swimlane use native density and share the default connector style between placement and SVG. An explicit Mermaid curve or source edge default takes precedence. Canonical routes share obstacle checks for straight, curved, and stepped connectors. Sketch uses a polyline route and paints a hand-drawn shaft that preserves the marker contact and approach direction. Architecture passes native marker dimensions and shape contours to canonical routing, and ER reserves enough space on an entity face for its relationship markers before placement.

On a fully transparent Shoal canvas, automatic native captions in Flowchart, Agentflow, Swimlane, Block, Class, C4, ER, State, Requirement, and Usecase use a theme-toned backing with 0.88 fill opacity and corner radii up to 10 px. Class applies the backing to multiplicities as well as relationship captions. Caption backings use the local surface tone where the renderer samples it and the theme canvas tone elsewhere. The renderer clips intersecting shafts, including those that belong to a different caption, and keeps marker paint at its original terminals. Theme v2's `canvas`, `pill`, and `transparent` settings retain their explicit paint behavior. Flowchart and State continue to sample translucent container paint when the canvas is partly transparent or opaque.

State, Usecase, and Block apply Theme v2 connector geometry, sketch strokes, and ordinary arrowheads. Usecase honors an explicit `flowchart.curve` with Shoal and Dagre and leaves a clear window in the edge layer when the label background is transparent. Native Usecase SVG labels use the font resolved by layout, including in rasterizers without CSS custom property support. Relationship markers with a family-specific meaning, such as Usecase generalization, keep their shape.

GitGraph spaces vertical branches and routes their bypasses using the measured, rotated tag outlines. In left-to-right diagrams, incoming connections from upper branches approach beside their destination tags. In Theme v2, `gitGraph.titleTopMargin` sets the gap between the measured title and diagram, with a minimum of zero.

Kanban Theme v2 measures ticket and assignee metadata into separate card columns, reserves the complete height of multiline metadata, and emits section, title, ticket, and assignee labels as measured SVG text. The Mermaid rendering path retains its HTML label terminal for pinned DOM parity.

[Theme authoring and selection](custom-diagram-themes.md)
