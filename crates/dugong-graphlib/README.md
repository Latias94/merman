# dugong-graphlib

[![Crates.io](https://img.shields.io/crates/v/dugong-graphlib.svg)](https://crates.io/crates/dugong-graphlib) [![Documentation](https://docs.rs/dugong-graphlib/badge.svg)](https://docs.rs/dugong-graphlib) [![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-59636e.svg)](https://github.com/Latias94/merman/blob/main/LICENSE-MIT)

Graph container APIs used by `dugong` (port of `@dagrejs/graphlib`).

> **Implementation dependency:** applications should use [`merman`](https://crates.io/crates/merman) for Mermaid rendering. This crate is the Graphlib compatibility layer behind `dugong`, not an independently versioned general graph library.

Its scope is deliberately small: directed and undirected storage, compound parent/child graphs, named multigraph edges, and the helper algorithms exposed through `dugong_graphlib::alg`.

Enable the `json` Cargo feature for `dugong_graphlib::json` and the Serde implementations on `GraphOptions`. Graph storage and algorithms do not require Serde or `serde_json`.

Run the adapter tests with `cargo nextest run --locked -p dugong-graphlib --features json --test json_test`.

The current upstream baseline is [`@dagrejs/graphlib` v2.2.4](https://github.com/dagrejs/graphlib/tree/v2.2.4), pinned to commit `380d5efa1f4ab0904539f046bdba583d14ac2add`. Repository maintainers track the authoritative checkout in [`tools/upstreams/REPOS.lock.json`](https://github.com/Latias94/merman/blob/main/tools/upstreams/REPOS.lock.json).

Licensed under either Apache-2.0 or MIT at your option. Graphlib-derived material is recorded in [THIRD_PARTY_NOTICES.md](https://github.com/Latias94/merman/blob/main/crates/dugong-graphlib/THIRD_PARTY_NOTICES.md).
