# merman-core-sequence

[![Crates.io](https://img.shields.io/crates/v/merman-core-sequence.svg)](https://crates.io/crates/merman-core-sequence) [![Documentation](https://docs.rs/merman-core-sequence/badge.svg)](https://docs.rs/merman-core-sequence) [![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-59636e.svg)](https://github.com/Latias94/merman/blob/main/LICENSE-MIT)

Tokenization, grammar actions, and semantic model construction for Mermaid Sequence and ZenUML.
`diagram-sequence` is enabled by default. `diagram-zenuml` enables the companion grammar and
its participant and interaction model. The `editor-facts` feature supplies source-relative
lexical and model events for editor projection.

This crate exposes a workspace-internal service provider interface (SPI). It is published in
lockstep with Merman and expects an exact version match with the Merman crates that use it.

Use `merman-core` for detection, inline YAML policy, resource admission, source-mapped
diagnostics, and editor and compatibility projections.
