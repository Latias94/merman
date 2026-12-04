# merman-resvg

[![Crates.io](https://img.shields.io/crates/v/merman-resvg.svg)](https://crates.io/crates/merman-resvg) [![Documentation](https://docs.rs/merman-resvg/badge.svg)](https://docs.rs/merman-resvg) [![License](https://img.shields.io/badge/license-(MIT%20OR%20Apache--2.0)%20AND%20BSD--2--Clause-59636e.svg)](https://github.com/Latias94/merman/blob/main/vendor/resvg/LICENSE-MIT)

Merman's rasterizer uses the resvg 0.50.0 library with `merman-usvg` as its SVG parser and
text shaper. Use `resvg::usvg` to access the exact SVG tree types accepted by `resvg::render`.

Default features enable SVGZ, text, system fonts, font memory mapping, and raster images.

See [UPSTREAM.md](https://github.com/Latias94/merman/blob/main/vendor/resvg/UPSTREAM.md) for provenance. The source is available under either the
[Apache 2.0](https://github.com/Latias94/merman/blob/main/vendor/resvg/LICENSE-APACHE) or [MIT](https://github.com/Latias94/merman/blob/main/vendor/resvg/LICENSE-MIT) license.
