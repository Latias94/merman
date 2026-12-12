# Changelog

## 0.3.0

- **Cross-platform `ExactVariation` (`cmap` format 14 UVS/IVS) fallback and public query:** Stop short-circuiting `base + VS` (`U+FE00..=U+FE0F`, `U+E0100..=U+E01EF`) when only the base glyph exists, unify two-pass `ExactVariation -> Nominal` selection across explicit sources, `SystemScanner`, DirectWrite, Core Text, Fontconfig, and Android, and expose `VariationMatch`, `VariationCoverage`, `variation_coverage`, `variation_coverage_in_direction`, and `FontMatch.variation_match`.
- **Monotonic `generation()` and pathless `refresh_platform()`:** Add `FontRegistry::generation() -> u64` and `FontRegistry::refresh_platform(&self, control) -> Result<bool, Error>` so downstream negative and family-resolution caches invalidate cleanly when OS fonts change while preserving unchanged warm admitted bytes, fixing DirectWrite `checkForUpdates` / fallback handle refresh, Core Text non-auto-activating inventory stamps and registration cache invalidation, Android atomic snapshot refresh, handle-verified `FileStamp` TOCTOU checks, and symlink alias retargeting.
- **Language-aware generic families and non-destructive `zh-Hant`:** Resolve `Serif` / `SansSerif` / `Monospace` / `SystemUi` / `Cursive` using `FontQuery::language` on Windows, Apple, and Android, align Core Text and DirectWrite cascade bases to the requested generic family and style when no origin face is present, keep regionless `zh-Hant` configurable via `PlatformCatalog::with_traditional_chinese_region` without forcing `zh-tw` on Fontconfig, and accept `_` POSIX locale separators while stopping at BCP 47 extension/private-use singletons.
- **Built-in localized family aliasing:** Retain localized OpenType `name` ID 1 family aliases for languages absent from ID 16, add O(1) budgeted `Catalog::faces_by_family`, expose `PlatformFaceInfo.families` and `PlatformFaceInfo::matches_family`, and build lazy multi-member localized alias indexes in Core Text and DirectWrite so cross-locale queries (such as `"苹方-简"` or `"宋体"`) resolve natively.
- **Apple `PlatformFaceInfo.face_index` and streaming lazy-hashing `SystemScanner`:** Populate physical TTC `face_index` on Apple via budgeted, cancellable, deduplicated seek-probing aligned with Core Text admission rules and physical ID 6 PostScript names; add `SystemScanner::with_lazy_hashing(bool)` to seek-probe metadata and `cmap` tables without eagerly reading or hashing multi-megabyte outline tables, deferring full-file SHA-256 verification until first admission hit.
- **Breaking API notes (`0.2.x` -> `0.3.0`):** `CatalogFace::face_key(&self)` now returns `Option<FaceKey>` (returning `None` for lazily scanned faces until their first verified full-file hash, alongside `CatalogFace::face_index() -> u32` and `CatalogFace::has_full_digest() -> bool`), `FontMatch` adds `pub variation_match: Option<VariationMatch>`, and `PlatformFaceInfo` adds `pub families: Vec<LocalizedFamilyName>`.

## 0.2.1

- Fix Apple Core Text `platform-query` compilation on iOS, iPadOS, tvOS, watchOS, and visionOS (`aarch64-apple-ios`, `aarch64-apple-ios-sim`) by importing `objc2_core_foundation::CFNumber` across all Apple targets rather than gating it to `target_os = "macos"`.
- Fix Android `platform-query` compilation (`aarch64-linux-android`) by borrowing `fvar` table bytes before parsing variation axes (`fvar_bytes.as_deref().and_then(fvar::Table::parse)`) and eliminating platform-specific import and pattern warnings on non-Apple targets.
- Upgrade `libloading` on Linux, FreeBSD, and Android `platform-query` targets from `0.8.9` to `0.9.1`, avoiding duplicate lockfile versions with modern `libloading` consumers.

## 0.2.0

- Add exact PostScript name lookup (`Catalog::face_by_post_script_name`, `FontRegistry::resolve_post_script_name`, `FontRegistry::resolve_post_script_name_with_policy`) backed natively by Core Text (`kCTFontNameAttribute`), DirectWrite (`DWRITE_FONT_PROPERTY_ID_POSTSCRIPT_NAME`), Fontconfig (`FC_POSTSCRIPT_NAME`), and Android (`ASystemFontIterator`), avoiding slow directory fallback scans on misses.
- Widen the Apple Core Text backend from `target_os = "macos"` to `target_vendor = "apple"` (macOS, iOS, iPadOS, tvOS, watchOS, visionOS) and add an Android `platform-query` backend using Android API 29+ `libandroid.so` `ASystemFontIterator` alongside updated Android `SystemScanner` roots (`/data/fonts/files`, `/system/fonts`, `/product/fonts`, `/system_ext/fonts`, `/vendor/fonts`).
- Add `FontLimits::max_single_source_bytes` (default `256 MiB`) and `CatalogStats::skipped_oversized_files` so `SystemScanner` skips oversized single font files before reading them into memory.
- Expose OpenType `fvar` variation axes with design-space ranges (`VariationAxis { tag, min_value, default_value, max_value }`, `FaceMetadata::variation_axes`, `FaceMetadata::variation_axis`, `FaceMetadata::has_variation_axis`), custom-axis query ranking (`FontQuery::preferred_axes`, `FontQuery::with_preferred_axes`), and lightweight native family candidate enumeration (`PlatformCatalog::family_faces`, `FontRegistry::platform_family_faces`, `PlatformFaceInfo`) without retaining font bytes.
- Add runtime cache limit adjustment and memory-pressure eviction on `FontRegistry` (`limits`, `set_resident_byte_limit`, `set_cache_limits`, `trim_caches`, `clear_caches`) with LRU eviction of dynamically admitted font sources, selections, and miss entries while preserving `Catalog` metadata and caller-held `ResolvedFace` handles.
- Add per-path invalidation and incremental refresh (`Catalog::refresh_path`, `FontRegistry::refresh_path`, `FontRegistry::invalidate_path`) to recover from `Error::SourceChanged` without rescanning untouched directories or reloading untouched admitted faces.
- Replace the Apple `write-fonts` dependency with a bounded pure-Rust SFNT table packer, eliminating duplicate `read-fonts` / `font-types` versions from the `platform-query` dependency graph.

## 0.1.0

- Add bounded explicit font acquisition, optional system scanning, and native queries through Core Text, DirectWrite, and Fontconfig.
- Expose face metadata, immutable OpenType snapshots, scalar coverage, and optional cluster fallback preflight.
- Support cooperative cancellation, host errors, lazy admission, and forkable selection snapshots.
