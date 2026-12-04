# merman-core-graph

[![Crates.io](https://img.shields.io/crates/v/merman-core-graph.svg)](https://crates.io/crates/merman-core-graph) [![Documentation](https://docs.rs/merman-core-graph/badge.svg)](https://docs.rs/merman-core-graph) [![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-59636e.svg)](https://github.com/Latias94/merman/blob/main/LICENSE-MIT)

Parsing for Mermaid graph diagrams. `diagram-architecture` owns Architecture grammar, ordered
validation, and canonical model construction. `diagram-c4` owns C4 parsing and database replay.
`diagram-class` owns Class syntax and replays the source-ordered grammar actions into the canonical
model.
`diagram-er` parses entity–relationship diagrams into canonical `merman-model` values.
`diagram-git-graph` owns GitGraph syntax and semantic model construction. `diagram-state` owns
State syntax and semantic model construction, including a typed render model with `presentation`.
`diagram-mindmap` builds the canonical tree and derives the typed render model.
`diagram-requirement` resolves requirement and element declarations, styles, and relationships.
`diagram-usecase` resolves actors, use cases, declarations, and relationship endpoints.
`editor-facts` exposes lexical events for editor consumers.

This crate exposes a workspace-internal service provider interface (SPI). It is published in
lockstep with Merman and expects an exact version match with the Merman crates that use it.

Use `merman-core` to parse a complete Mermaid source and map diagnostics to the original input.
