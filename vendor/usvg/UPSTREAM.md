# merman-usvg 0.51.0

Vendored from [resvg `d08bae066591076d8a77abf5b834ad19b91ea9c2`](https://github.com/linebender/resvg/tree/d08bae066591076d8a77abf5b834ad19b91ea9c2/crates/usvg)
(`usvg` 0.51.0 plus post-0.51 fixes through `#1293`, intentionally excluding `#1294`
`parley_engine`). The library and both upstream license files come from upstream `resvg`.
The Cargo package uses Merman's name and keeps `usvg` as its Rust library name. It includes
the Merman font instance regression tests and their generated fixture.

Version `0.51.0` adopts upstream's lifetime-free `Options` + `Resolvers<'a>` split, the
trait-based `FontResolver` + `FontKey` + `FontData` abstraction (with `fontdb` behind the
optional `fontdb` feature), `filtra_types 0.1.0` filter graphs, `harfrust 0.16.2`,
`skrifa 0.50.0`, `roxmltree 0.21.3`, CSS Fonts 4 fractional font weights, `font-feature-settings`,
text decoration `paint-order`, gradient/mask `color-interpolation`, and SVG 2 marker vertex
angles.

The change in `src/text/layout.rs` shapes missing text in its original direction and
surrounding context. Consecutive missing clusters with equivalent physical faces, effective
coordinates, sizes and scripts are shaped together, preserving ligatures and joining. Glyphs
already supplied by the primary face keep their original positions within their cluster.
Adjacent spans with equivalent resolved fonts, shaping options and language tags share a run
within the same script and direction. Effective letter spacing disables discretionary ligatures.
Decorations use the source ranges inside shared clusters so required ligatures retain their shape.
Shaping keeps the surrounding script context across span boundaries. Fallback uses each missing
cluster's authored font request.
`Font::selection_language` supplies the effective language to primary family matching.
Defaulted methods on `FontResolver` (`default_language`, `select_font_instance`,
`select_cluster_fallback`, `uses_cluster_fallback`) let the font host consider the authored
family stack, inherited `xml:lang`, complete cluster text, native design coordinates, and
relative size in primary and fallback selections. The fallback callback receives the original
selections in order, beginning with the primary instance. Layout deduplicates attempts by
physical face, effective coordinates and size. Nested SVGs inherit the font resolver and
default language. Existing `FontResolver` implementations without overrides continue to use
the scalar fallback path. Upstream
[resvg #1087](https://github.com/linebender/resvg/pull/1087) discusses cluster replacement.

Effective coordinates are resolved against the physical face. Explicit variation settings
override authored font properties, followed by native coordinates and face defaults.
An omitted weight uses CSS normal (400) when the native selection supplies no weight.
Automatic optical sizing uses the scaled font size, and `none` retains the native optical
coordinate. Explicit `opsz` takes precedence in either mode. The same coordinates are used
for HarfRust shaping, Skrifa face metrics and outlines. Baselines and decorations use the
effective primary instance for the styled span. SVG layout passes the resulting glyph
coordinates and size to PDF-facing spans, with default coordinates omitted. The upstream
font cache stores shape plans and outlines per instance.

`merman-export`, `merman-resvg` and `merman-krilla-svg` depend on this package. They share one
SVG tree and used-font storage across native measurement, raster, and vector PDF.

The native metric probe reuses a single text shape to obtain start- and end-anchor bounds.
It retains the normal positioning and outline-conversion checks for both bounds.
Relative positions accumulate in source order, including offsets inside ligatures. Text on a path
anchors the positioned chunk before sampling nonmonotonic distances and uses the limiting tangent
at repeated curve endpoints.
`textLength` adjusts each element once across its positioning chunks and resolves nested ranges
from the inside out. Resolved descendant ranges retain their rendered extents when the enclosing
range reserves space for following text. Length calculations include CSS letter and word spacing.
`spacingAndGlyphs` scales along the SVG inline axis, including for rotated characters.
Text preserved by the writer carries variation settings, optical sizing, and font features as
CSS declarations.

Text conversion records visible spans without a usable primary face and missing glyphs in
text nodes that are dropped during conversion. The exporter combines these omissions with
the final positioned glyphs to check strict coverage. Individual resolver misses during
speculative shaping can be recovered by later spans or fallback faces.

Clip paths, masks, patterns and markers that become empty after text conversion carry font
omissions to the element that used them. The exporter follows the retained clip and mask chains
from their visible consumers and recognizes zero-opacity groups and unpainted outline text.
Filter images that lose their text retain the omissions on their transparent image root.

Visible omission evidence also retains bounded samples of unresolved family names and
codepoints for `merman-export` diagnostics. Samples follow the same visibility and resource
rules as the omission flags. Root percentage dimensions without a viewBox resolve against
`Options::default_size`, so the export host can supply an inline `max-width` fallback.

The additive `ParseLimits` APIs bound nested SVGZ and embedded image expansion across a parse.
Outlined exports also limit cumulative font path work, including repeated cached glyphs, and
check cancellation during glyph conversion. PNG bitmap glyphs expose their IHDR dimensions
for decode budgeting while preserving the strike metrics used to place them.
`SvgRootOptions` configures an optional root ID and viewport in the bounded SVG writer.
`Options` and `WriteOptions` retain their existing fields and struct literal compatibility.

`merman_builder` adds a typed builder for constructing `usvg::Tree` directly from Merman's
`PaintScene` IR (sharing marker endpoint transform geometry with `parser::marker`), enabling
direct PNG/JPEG/PDF/outlined-SVG export without intermediate SVG XML serialization or CSS parsing.

Merman hardening retained on top of `0.51.0` includes CSS at-rule/comment parsing, `ParseLimits`
propagation through `ImageHrefResolver::default_string_resolver`, filter/geometry finite math,
linear-time iterative writer traversal on shared mask/clip DAGs, `<clipPath>` transform/text
serialization, `textPath` arc-length bounds, single-paragraph bidi, vertical `dx`, color glyph
visibility, OpenType `SVG ` cache-hit byte budgeting, and COLR `ParseBudget` enforcement.
