# merman-krilla-svg 0.9.0

Vendored from [Krilla `8b288fdbc79a672290dbe133789a09bb86d6a87e`](https://github.com/LaurenzV/krilla/tree/8b288fdbc79a672290dbe133789a09bb86d6a87e/crates/krilla-svg)
(pre-0.9 `main`). The license files come from upstream Krilla's repository root.

The Cargo manifest uses `merman-usvg`, `merman-resvg`, and `merman-krilla` in place of their
upstream counterparts. This keeps SVG, raster filter, and PDF font types consistent without
enabling `usvg/system-fonts` or `usvg/memmap-fonts`.

Version `0.9.0` adopts upstream `krilla-svg` support for `usvg 0.51` (`Tree::font`, `FontKey`,
`FontData`), glyph run batching, single-path native clip admission, `FilterSettings`, and
radial gradient focal radius (`fr`). Merman retains three fork adjustments:

- `src/util.rs`: for vector PDF groups, the SVG `plus-lighter` blend mode is approximated with
  PDF `Screen` rather than `Normal`.
- `src/filter.rs`: filter rasterization composes `surface.ctm().to_usvg().pre_concat(group.transform())`
  before transforming the layer bounding box (preventing double-AABB inflation on cancelling
  rotations), propagates `resvg::render_node` failure, and consumes `pixmap.take_demultiplied()`.
- `src/text.rs`: glyph run continuation checks `prev.font_size().to_bits() == glyph.font_size().to_bits()`
  and draws each run with `first.font_size()` rather than `span.font_size.get()`, preserving
  per-glyph relative scaling from native font instances (`#515` guard). Unit coverage also
  verifies zero-copy `Arc` sharing from `usvg::FontData` into `krilla::Data`.
