# fonttide

Fonttide finds a physical OpenType face and hands consumers immutable bytes, the
face index into those bytes, and any native variation coordinates and fallback
scale. A registry admits fonts on demand, pins selections, and can fork its
snapshot so a measurement pass and a drawing pass use the same font instances.

Use `fontdb` if you need an in-process database with face IDs and CSS-style
queries. Use `fontique` if you want a general font collection with system
fallback and a shared source cache. Fonttide combines cooperative cancellation,
separate budgets for temporary discovery and resident bytes, cluster candidate
preflight, and explicit operation-local snapshots. It does not depend on either
library or on a renderer.

| Feature | Enables |
| --- | --- |
| No features | Explicit TTF, OTF, TTC, and OTC bytes, metadata, CSS-style matching, and scalar coverage |
| `fs` | Explicit files and sorted, bounded directory traversal with discovered symlinks skipped |
| `system-scan` (default) | `fs` and opt-in metadata/cmap indexing of standard or caller-provided roots |
| `cluster-fallback` | Portable HarfRust-based preflight for caller-segmented clusters, including Unicode variation sequences |
| `platform-query` | `fs`, `cluster-fallback`, and opt-in Core Text (Apple platforms: macOS/iOS/iPadOS/watchOS/tvOS/visionOS), DirectWrite (Windows), dynamically loaded Fontconfig (Linux/FreeBSD), or dynamically loaded `libandroid.so` (Android API 29+) |

Adding a feature never starts discovery. WASM consumers can supply byte sources,
including when all features are enabled. File sources, system scanning, and native
queries return an unavailable error there. Native queries are not a portable
system font inventory. Fontconfig must be available at runtime, and native
services may select different fonts on different hosts. First-time native queries
can observe host font changes. A fork retains the already admitted data and pinned
results, but cannot freeze all future host queries. Native calls may block
between checkpoints. The service's internal costs are outside the Rust budgets.

This crate does not segment text, shape full runs, measure, render, sanitize
fonts, download fonts, or decode WOFF and WOFF2. A positive cluster probe leaves
the face eligible for shaping. The surrounding text, final variation coordinates,
and shaping options can change the result. The renderer remains responsible for
features such as optical sizing at the final glyph size.

## Resolve from bytes

```rust
use fonttide::{CancellationToken, Catalog, Error, FontQuery, FontRegistry, ResolvedFace};

fn choose(bytes: Vec<u8>, family: &str) -> Result<Option<ResolvedFace>, Error> {
    let cancel = CancellationToken::new();
    let catalog = Catalog::builder().with_source(bytes).build(&cancel)?;
    let registry = FontRegistry::new(catalog);
    let picked = registry.resolve(&FontQuery::new([family]), &cancel)?;
    Ok(picked.map(|matched| matched.face))
}
```

## Filter variants before loading font bytes

For an EPUB reader, start with `locate_family_faces` to inspect the weights and
styles of a large family. Use `locate` for a ranked CSS query or
`locate_post_script_name` for an exact physical name. These operations leave
resident bytes, admissions and selection pins at their previous values.
Explicit sources already occupy their catalog budget. For on-demand disk
access use a lazy system scan or a native provider.

```rust
use fonttide::{Checkpoint, Error, FontRegistry, FontSnapshot, FontWeight, MaterializeOptions};

fn regular_for_text(
    registry: &FontRegistry,
    family: &str,
    control: &dyn Checkpoint,
) -> Result<Option<FontSnapshot>, Error> {
    for face in registry.locate_family_faces(family, control)? {
        if face.metadata().weight == FontWeight::NORMAL
            && face.covers_scalar('A', control)?
            && face.covers_cluster("e\u{301}", control)?
        {
            let options = MaterializeOptions::metrics_and_shaping_uncached();
            return registry.materialize(&face, &options, control).map(Some);
        }
    }
    Ok(None)
}
```

A `LocatedFace` shares lazy coverage with its clones. It reuses indexed cmap
data where available. Cluster checks use nominal mappings and Unicode
variation sequences, with bounded shaping probes under `cluster-fallback`.
A lazy handle can have no `face_key()` until the full file digest is known.
Keep the handle with its registry or a snapshot fork. After a source change,
refresh and locate again.

Every `FontSnapshot` is a standalone SFNT at index zero, even for a collection
member. Apply its variation coordinates and scale separately. Its SHA-256
digest identifies the rebuilt bytes. `MaterializeOptions::default()` caches a
full face. Cached snapshots count their serialized size against the resident
budget and participate in LRU eviction. Uncached snapshots check the same
single-result ceiling and leave registry statistics untouched. Caller-held
bytes remain valid after eviction.

`TableSnapshotFilter::MetricsAndShaping` retains Unicode, name, metric,
layout and variation metric tables. Use a full face for drawing, glyph
extents, bitmaps, COLR or SVG. Variable fonts that rely on `gvar` for
advances fall back to static metrics without `HVAR` or `VVAR`.
`SkipOutlines` also keeps unknown tables. `Custom` always preserves
`head`, `maxp`, `hhea`, `hmtx` and `cmap`. Selecting `glyf` also selects
`loca`. Rebuilding removes the original `DSIG` signature.

## Index specific system roots

```rust
# #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
# {
use std::path::PathBuf;
use fonttide::{Catalog, Error, FontQuery, FontRegistry, GenericFamily, NoopCheckpoint, SystemScanner};

fn snapshot_fonts(root: PathBuf) -> Result<FontRegistry, Error> {
    let catalog = Catalog::builder()
        .with_system_scanner(SystemScanner::from_roots([root]))
        .build(&NoopCheckpoint)?;
    let registry = FontRegistry::new(catalog);
    let _ = registry.resolve(&FontQuery::new([GenericFamily::SansSerif]), &NoopCheckpoint)?;
    registry.fork_snapshot()
}
# }
```

For native lookup, pass `PlatformCatalog::open(&checkpoint)?` to
`CatalogBuilder::with_platform` (and optionally call
`PlatformCatalog::with_display_density` to align Windows CJK generic-family
ordering with standard vs. high-DPI displays). Use
`FontRegistry::with_resident_eviction_policy(ResidentEvictionPolicy::EvictLru)`
for automatic LRU eviction of dynamically admitted font snapshots when
`FontLimits::max_bytes` is reached, `CjkFallbackPreset` /
`FontQuery::with_cjk_fallback` for portable OS- and DPI-aware CJK fallback
stacks, `FontRegistry::resolve_post_script_name` for exact PostScript name
lookup without triggering directory scans, `FontQuery::with_preferred_axes`
or `PlatformCatalog::family_faces` / `FontRegistry::platform_family_faces` to inspect
and prefer variable-font axes within a family, `FontLimits::max_single_source_bytes` to
skip oversized single files before reading them during scans, and `Catalog::refresh_path`
/ `FontRegistry::refresh_path` / `FontRegistry::invalidate_path` to recover cleanly when
an installed font file changes on disk. Use `CheckpointFn` to connect a host deadline or
resource ledger. A registry's `stats()` separates admitted source charges from deduplicated
blob bytes. `Catalog::faces` exposes metadata and scalar coverage without materializing
scanned fonts. A host with its own matching rules can pass a catalog face to
`FontRegistry::admit`.

Dual licensed under MIT or Apache-2.0.
