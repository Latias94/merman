# merman-krilla-svg

[![Crates.io](https://img.shields.io/crates/v/merman-krilla-svg.svg)](https://crates.io/crates/merman-krilla-svg) [![Documentation](https://docs.rs/merman-krilla-svg/badge.svg)](https://docs.rs/merman-krilla-svg) [![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-59636e.svg)](https://github.com/Latias94/merman/blob/main/vendor/krilla-svg/LICENSE-MIT)

Merman's SVG-to-PDF adapter uses the krilla-svg 0.8.1 library. Its `SurfaceExt` accepts a
`merman-usvg` 0.50 tree and writes to a `merman-krilla` surface. It preserves selectable
SVG text, the effective OpenType coordinates, and Krilla's color glyph rendering.

See [UPSTREAM.md](https://github.com/Latias94/merman/blob/main/vendor/krilla-svg/UPSTREAM.md) for provenance. The source is available under either the
[Apache 2.0](https://github.com/Latias94/merman/blob/main/vendor/krilla-svg/LICENSE-APACHE) or [MIT](https://github.com/Latias94/merman/blob/main/vendor/krilla-svg/LICENSE-MIT) license.
