# merman-resvg 0.51.0

The library source and the Apache-2.0 and MIT license files come from
[resvg `d08bae066591076d8a77abf5b834ad19b91ea9c2`](https://github.com/linebender/resvg/tree/d08bae066591076d8a77abf5b834ad19b91ea9c2/crates/resvg)
(upstream `0.51.0` plus post-0.51 fixes through `#1293`, excluding `#1294`).

The Cargo manifest uses `merman-usvg` to share the SVG tree with Merman's font resolver and
PDF adapter. Filter execution now delegates to `filtra 0.1.0` (`MIT OR Apache-2.0`), removing
the legacy `src/filter/` implementation and its `BSD-2-Clause` `iir_blur.rs` dependency.

Merman preserves the 50 MB per-frame RGBA memory ceiling and frame consistency check on GIF
decoding in `src/image.rs`, along with the clipped-layer and translated-viewport pixel test in
`src/render.rs`.
