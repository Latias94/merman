# merman-core-flow

[![Crates.io](https://img.shields.io/crates/v/merman-core-flow.svg)](https://crates.io/crates/merman-core-flow) [![Documentation](https://docs.rs/merman-core-flow/badge.svg)](https://docs.rs/merman-core-flow) [![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-59636e.svg)](https://github.com/Latias94/merman/blob/main/LICENSE-MIT)

Stateful tokenization, grammar actions, and semantic model construction for Mermaid Flowchart,
Swimlane, and Agentflow. The independent `diagram-agentflow` feature parses Agentflow source
and reuses the shared presentation directive lexer. `editor-facts` enables lexical spans and
observations used by Core's editor projection. `presentation` enables construction of the
families' render context.

This crate exposes a workspace-internal service provider interface (SPI). It is published in
lockstep with Merman and expects an exact version match with the Merman crates that use it.

Use `merman-core` for source preprocessing, resource admission, and diagnostics mapped to original
source coordinates.
