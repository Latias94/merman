# merman-krilla 0.8.6

The runtime source and ICC profiles come from the crates.io `krilla` 0.8.2
archive with SHA-256 `27da593198b20eeba65caeb73c2bbeec3e53ab08fa549898312ce81c4fce5e33`.
The archive identifies [upstream `3ffdf0588cf98050aad6edba51ca70162e1fb5b5`](https://github.com/LaurenzV/krilla/tree/3ffdf0588cf98050aad6edba51ca70162e1fb5b5/crates/krilla).
The Cargo package keeps the library name `krilla` and upstream runtime features. Merman's
export integration tests own qualification, including coverage of PDF font subsetting.
The upstream examples and test assets are outside the fork's package.

`src/text/cid.rs` seeds the six-letter subset tag from the font instance and its glyph
indices. The serializer reserves the tag in a document-wide set and resolves collisions.
Each CID subset receives a unique tag even when two instances of one variable face contain
the same glyph indices.

The integration test in `crates/merman-export/tests/platform_font_context.rs` verifies the
tags, outline geometry, advances and text mappings of two instances on one page.

The fork's manifest diverges from the upstream 0.8.2 archive with one additive feature:
`png = ["dep:png"]` mirrors the optional dependency name so workspace-wide bare feature
activation cannot fail the build. `cargo auditable` reconstructs the enabled CLI features
from rustc cfgs and re-passes them to `cargo metadata` as bare names (as the
[conda-forge feedstock](https://github.com/conda-forge/merman-cli-feedstock) does), and
`cargo metadata` activates each bare name on every workspace member that owns a feature or
optional dependency of that name. Because upstream keeps `png` referenced only through
`dep:png` inside `raster-images`, the package has no implicit `png` feature and the bare
name fails activation, breaking every `cargo auditable` build of `merman-cli` that selects
the CLI's `png` feature. Enabling `merman-krilla/png` only activates the `png` dependency
(which `raster-images` enables anyway in the CLI closure) and keeps raster decoding behind
`raster-images`. `xtask verify-architecture` enforces the workspace-wide invariant.

`0.8.4` also replaces `chunks_exact` calls in `src/graphics/image.rs` with `as_chunks` to keep the vendored crate clippy-clean on Rust 1.94+.

`0.8.5` migrates the optional `simple-text` shaper (`src/text/shape.rs`) from unmaintained `rustybuzz` (`RUSTSEC-2026-0206`) to zero-copy `harfrust 0.15` backed by `Data`'s shared `Arc`.

`0.8.6` drops the unused optional `imagesize` dependency and aligns `base64` to `0.23` to eliminate duplicate runtime crates across workspace builds.
