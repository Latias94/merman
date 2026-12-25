# roughr-merman

[![Crates.io](https://img.shields.io/crates/v/roughr-merman.svg)](https://crates.io/crates/roughr-merman) [![Documentation](https://docs.rs/roughr-merman/badge.svg)](https://docs.rs/roughr-merman) [![License](https://img.shields.io/badge/license-MIT-59636e.svg)](https://github.com/Latias94/merman/blob/main/crates/roughr/LICENSE)

`roughr-merman` is Merman's fork of the Rust Rough.js port. It generates the rough drawing operations used by Mermaid-compatible SVG rendering.

> **Implementation dependency:** applications rendering Mermaid should depend on [`merman`](https://crates.io/crates/merman) and enable `svg`. This crate is published so the Merman release graph can resolve, not as a separately supported drawing product or a drop-in replacement for upstream `roughr`.

## Why Merman Maintains A Fork

Mermaid's normal and hand-drawn SVG paths depend on exact Rough.js behavior. Small differences in seed coercion, cloned stroke streams, or default options change generated path operations and make parity unstable across platforms.

The fork therefore treats randomness as an explicit operation-owned contract:

- `RoughJsSeed` preserves the JavaScript `Number` until Rough.js would coerce it through `Math.imul`, including the preceding `seed + 1` used by cloned curve strokes.
- `RoughMathRandom` is a cloneable, caller-owned shared stream for branches where upstream Rough.js reads global `Math.random()`.
- `RoughRandomness` combines both sources, and `OptionsBuilder::build()` rejects options that do not supply it.
- With the default features, shape generation uses only caller-supplied randomness.

This lets one Merman render operation replay Rough.js decisions deterministically without silently changing upstream numeric semantics.

## Version Compatibility

`roughr-merman` follows its own SemVer line because it is a maintained fork of rough-rs whose API and Rough.js parity work do not move in lockstep with Merman releases. Merman selects a compatible roughr minor line through an ordinary Cargo requirement. For `0.y.z` releases, patch versions preserve compatibility and breaking changes increment `y`.

Version `0.13.1` aligns `ryu-js` (`1.0.4`) and `svgtypes` (`0.16.2`) requirements, re-exports `euclid::Trig` and `num_traits::{Float, FromPrimitive}` while keeping `euclid::Point2D` for `0.13.x` SemVer compatibility, and cherry-picks regression coverage and cleanups through upstream `rough-rs@0e66e76` (`0.14.0` + post-0.14 `ops_to_path` fix) while retaining Merman's inlined RoughJS 4.6.6 path/curve geometry and bounded work controls.

Version `0.13.0` has no default features. Pass `svgtypes` 0.16 segments to path helpers, or use the re-exported `roughr::PathParser` and `roughr::PathSegment`. Callers that still require `svgtypes` 0.11 can stay on the `0.12` line.

Use `OptionsBuilder::randomness` for explicit control of both streams. The `OptionsBuilder::seed` convenience method now seeds the fallback stream deterministically by default. Enable `host-random` to use host randomness for that fallback.

### Earlier releases

Version `0.12.3` restores the `OptionsBuilder::seed` and `svgtypes` 0.11 call surface required by Merman 0.7 while retaining the explicit randomness and `svgtypes` 0.16 surface used by current Merman releases. The default `legacy-compat` feature carries the old path type and host-random fallback; current Merman disables default features and therefore keeps the smaller explicit-randomness dependency closure. New direct callers should use `OptionsBuilder::randomness`; the legacy entry points exist so already-published Merman versions remain buildable.

Version `0.12.4`, used by Merman `0.9.0`, upgrades private host-random dependencies to rand 0.10.3 and getrandom 0.4.3 while retaining the public legacy `svgtypes` 0.11 compatibility surface and default compatibility feature. See the [dependency policy](https://github.com/Latias94/merman/blob/main/docs/DEPENDENCY_POLICY.md).

Version `0.12.5` normalizes SVG arc angles with JavaScript-compatible decimal rounding before converting arcs to cubic curves. This keeps tiny rounded paths finite and aligns their geometry with Rough.js. Public APIs and default features remain compatible with `0.12.4`.

Version `0.12.6` adds bounded work accounting and cancellation to curve/path processing while preserving the existing public entry points and legacy defaults. It also follows Rust 1.99 static-analysis guidance without changing drawing arithmetic or randomness.

Version `0.12.7` hardens arc loops, SVG path commands, filler edge cases, and decimal rounding, and appends line, Bezier, and filler operations directly into destination operation sets to cut allocations while preserving the existing public API and legacy defaults.

Version `0.12.8` aligns slanted scanline hachures, `CrossHatch`/`Dots`/`Dashed`/`ZigZagLine` fillers, single-subpath `Solid` paths, near-360° SVG arc recovery, and JS-compatible fixed-decimal rounding with RoughJS 4.6.6, and guards ellipse sample bounds and `f64 -> F` coordinate overflows while preserving the existing public API and legacy defaults.

## Scope

The crate produces operation sets for lines, curves, arcs, polygons, ellipses, and SVG paths. It does not choose a canvas, raster backend, or UI framework, and this repository does not ship the old upstream Piet gallery adapter.

Patch releases preserve public APIs and defaults; breaking changes required by the pinned Mermaid and Rough.js behavior use a new minor line. Consumers that intentionally use the low-level generator should follow the exact `roughr-merman` version selected by the matching Merman release.

## Source And License

The implementation originated in [`orhanbalci/rough-rs`](https://github.com/orhanbalci/rough-rs), itself a Rust port of [`rough-stuff/rough`](https://github.com/rough-stuff/rough). Merman's parity changes are maintained in this repository.

Licensed under the MIT License. See [LICENSE](https://github.com/Latias94/merman/blob/main/crates/roughr/LICENSE).
