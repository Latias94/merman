# merman-core-structured

[![Crates.io](https://img.shields.io/crates/v/merman-core-structured.svg)](https://crates.io/crates/merman-core-structured) [![Documentation](https://docs.rs/merman-core-structured/badge.svg)](https://docs.rs/merman-core-structured) [![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-59636e.svg)](https://github.com/Latias94/merman/blob/main/LICENSE-MIT)

Source parsing and semantic construction for structured Mermaid diagrams. `diagram-block`
parses grid declarations, expands bounded spaces, and builds the ordered block model.
`diagram-cynefin` parses domain items and transitions. `diagram-event-modeling` parses events,
data and scenario blocks. `diagram-gantt` scans Gantt statements, resolves dates with the supplied
operation context, and builds typed task models. `diagram-info` scans Info
headers and statements and builds the typed model.
`diagram-ishikawa` scans effects and causes and builds the flat cause tree. `diagram-journey`
parses Journey statements and builds the typed task and section model. `diagram-kanban` parses
sections, cards, and metadata and builds the board model. `diagram-packet` scans Packet headers
and fields and expands them into bounded rows. `diagram-pie` parses chart
statements and builds the ordered slice model. `diagram-quadrant-chart` builds axes, points,
and their styles. `diagram-radar` resolves axes, curves, and options. `diagram-railroad`
parses Railroad IR, EBNF, ABNF, and PEG into `merman-model` values. `diagram-sankey` parses
CSV and builds the canonical graph. `diagram-tree-view` parses indented and box-drawing trees.
`diagram-treemap` parses rows and builds the Treemap hierarchy. `diagram-venn` parses Venn
statements and builds the typed set model. `diagram-wardley` resolves map statements and
components. `diagram-xychart` parses chart statements and builds typed axes and series.
`editor-facts` enables syntax spans for editor consumers.

This crate exposes a workspace-internal service provider interface (SPI). It is published in
lockstep with Merman and expects an exact version match with the Merman crates that use it.

Use `merman-core` to parse a complete Mermaid source with frontmatter, configuration, diagnostic
mapping, and editor facts.
