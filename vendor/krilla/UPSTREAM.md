# merman-krilla 0.9.0

Vendored from [Krilla `8b288fdbc79a672290dbe133789a09bb86d6a87e`](https://github.com/LaurenzV/krilla/tree/8b288fdbc79a672290dbe133789a09bb86d6a87e/crates/krilla)
(pre-0.9 `main`). The Cargo package keeps the library name `krilla`, the upstream ICC profiles,
and upstream runtime features, resolved exclusively against released crates.io dependencies
(`pdf-writer 0.16.0`, `hayro-write 0.11.0`, `subsetter 0.2.6`, `xmp-writer 0.3.4`,
`skrifa 0.50.0`, `harfrust 0.16.2`). Merman's export integration tests own qualification,
including coverage of PDF font subsetting. The upstream examples and test assets are outside
the fork's package.

Because `xmp-writer 0.3.4` does not yet expose `XmpWriter::with_settings`, `src/chunk_container.rs`
uses `XmpWriter::new()` until `xmp-writer 0.3.5` is released.

`src/graphics/image/mod.rs` validates GIF first-frame dimensions and consistency against a
50 MB per-frame RGBA memory ceiling instead of using the GIF logical canvas size via
`imagesize`, ensuring PDF image metadata matches the decoded first-frame samples and dropping
the unused `imagesize` dependency.

`src/text/cid.rs` seeds the six-letter subset tag from the font instance and its glyph
indices. The serializer reserves the tag in a document-wide set (`reserve_cid_subset_tag` in
`src/serialize.rs`) and resolves collisions while trimming PostScript names on UTF-8 char
boundaries. Each CID subset receives a unique tag even when two instances of one variable
face contain the same glyph indices.

The integration test in `crates/merman-export/tests/platform_font_context.rs` verifies the
tags, outline geometry, advances and text mappings of two instances on one page.

The fork's manifest retains one additive feature: `png = ["dep:png"]` mirrors the optional
dependency name so workspace-wide bare feature activation cannot fail the build.
`cargo auditable` reconstructs the enabled CLI features from rustc cfgs and re-passes them
to `cargo metadata` as bare names (as the
[conda-forge feedstock](https://github.com/conda-forge/merman-cli-feedstock) does), and
`cargo metadata` activates each bare name on every workspace member that owns a feature or
optional dependency of that name. Because upstream keeps `png` referenced only through
`dep:png` inside `raster-images`, the package has no implicit `png` feature and the bare
name fails activation, breaking every `cargo auditable` build of `merman-cli` that selects
the CLI's `png` feature. Enabling `merman-krilla/png` only activates the `png` dependency
(which `raster-images` enables anyway in the CLI closure) and keeps raster decoding behind
`raster-images`. `xtask verify-architecture` enforces the workspace-wide invariant.
