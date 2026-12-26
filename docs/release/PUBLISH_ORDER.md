# Publish Order

Status: maintained workspace publish order, with explicitly dated historical channel snapshots.
Last updated: 2026-12-26 (Asia/Shanghai)

Use the [versioned upgrade index](README.md#workspace-upgrades) for consumer migrations and [Releasing](RELEASING.md) for current publication and recovery procedures. Snapshot sections below preserve the versions and observations from their stated dates; they are not instructions to repeat those uploads.

## Version Decision

The latest published main-line workspace release is `0.14.0` (published `2026-12-26`, Asia/Shanghai; tag `v0.14.0`). See the [host guide](PREBUILT_PRODUCTS.md#published-versions) for verified published versions by channel and the dated records below for publication evidence and earlier snapshots.

## 0.14.0 publication

On 2026-12-25–2026-12-26 (Asia/Shanghai), [PR #626](https://github.com/Latias94/merman/pull/626), [PR #627](https://github.com/Latias94/merman/pull/627), [PR #628](https://github.com/Latias94/merman/pull/628), [PR #629](https://github.com/Latias94/merman/pull/629), [PR #630](https://github.com/Latias94/merman/pull/630), [PR #631](https://github.com/Latias94/merman/pull/631), [PR #632](https://github.com/Latias94/merman/pull/632), [PR #633](https://github.com/Latias94/merman/pull/633), [PR #634](https://github.com/Latias94/merman/pull/634), [PR #635](https://github.com/Latias94/merman/pull/635), [PR #636](https://github.com/Latias94/merman/pull/636), [PR #637](https://github.com/Latias94/merman/pull/637), [PR #638](https://github.com/Latias94/merman/pull/638), and [PR #639](https://github.com/Latias94/merman/pull/639) merged into `main` at `79b822aac72c607bf9679bc25b01c6142ce6eb99`, tree `97c45489c135daed06c9d3abc3dcd4dfc54367c9`. The [workspace tag](https://github.com/Latias94/merman/tree/v0.14.0) identifies that source. [GitHub Pages](https://github.com/Latias94/merman/actions/runs/51834784823) deployed the `0.14.0` Playground on that commit. The immutable [release preflight](https://github.com/Latias94/merman/actions/runs/51834829202), attempt 2, passed all 51 jobs (attempt 1 passed 50/51 jobs and hit a transient Ubuntu apt mirror timeout on `versions-and-packages`; same-run attempt 2 reused the 50 passing jobs and completed cleanly). Its evidence artifact `17875540794` (`release-preflight-79b822aac72c607bf9679bc25b01c6142ce6eb99-attempt-2`) has ZIP SHA-256 `e8ca5cb7d5a852d5af1286e2e37336ff575e2118e61b4c478c097d2fc053e599`. All public wire, schema, and ABI contracts carry forward unchanged from `0.13.x` (Mermaid `13.0.0` input semantics with Mermaid `12.4.1` SVG Parity reference, Theme v2 schema `2`, Options JSON schema `4`, CLI contract `9`, Web transport `12`, Node transport `3`, Native C / Flutter ABI `4`, UniFFI API `8`, Android JNI `2`, and ASCII output schema `4`), adding `DrawListBin v1` (`MDLB`) across every language and CLI surface and eliminating `ttf-parser` (`RUSTSEC-2026-0192`) workspace-wide. [Upgrade guide](V013X_TO_V0140_UPGRADE_GUIDE.md) · [Scenario tiers](../integrations/SCENARIO_TIERS.md)

| Channel | Scope and observed delivery | Publication run |
| --- | --- | --- |
| Independent `fonttide 0.5.0` | Selected prerequisite for `merman-export 0.14.0` (mobile streaming, 32-FD `ExternalGlyphReader`, streaming `BitmapStrikeFilter`, Android OEM XML, HarmonyOS NEXT, iOS CoreText disk-first & downloadable assets, `FTIC` v1 cache, and `trim_caches`). Published via Trusted Publishing; crates.io sparse index confirms `e63cf58bd6901789...`. | [51827462357](https://github.com/Latias94/merman/actions/runs/51827462357), attempt 1 |
| Independent `roughr-merman 0.13.1` | Selected prerequisite for `merman-render 0.14.0` (updated fork baseline). Published via Trusted Publishing; crates.io sparse index confirms `2bd61c9d7d716169...`. | [51827466424](https://github.com/Latias94/merman/actions/runs/51827466424), attempt 1 |
| Independent `merman-usvg 0.51.0` | Selected prerequisite for `merman-resvg 0.51.0`, `merman-krilla-svg 0.9.0`, and `merman-export 0.14.0` (`usvg 0.51` / `roxmltree 0.21.3` / `skrifa 0.50.0` upgrade). Published via Trusted Publishing; crates.io sparse index confirms `a967190cdb078a61...`. | [51828450878](https://github.com/Latias94/merman/actions/runs/51828450878), attempt 1 |
| Independent `merman-resvg 0.51.0` | Selected prerequisite for `merman-krilla-svg 0.9.0` and `merman-export 0.14.0` (`resvg 0.51` upgrade dropping `BSD-2-Clause` `iir_blur.rs`). Published via Trusted Publishing after `merman-usvg 0.51.0` propagated; crates.io sparse index confirms `71618d303eaef878...`. | [51829108299](https://github.com/Latias94/merman/actions/runs/51829108299), attempt 1 |
| Independent `merman-krilla 0.9.0` | Selected prerequisite for `merman-krilla-svg 0.9.0` and `merman-export 0.14.0` (`krilla 0.9` / `skrifa 0.50.0` / `harfrust 0.16.2` upgrade). Published via Trusted Publishing; crates.io sparse index confirms `b7cd61fdf0796c18...`. | [51829670064](https://github.com/Latias94/merman/actions/runs/51829670064), attempt 1 |
| Independent `merman-krilla-svg 0.9.0` | Selected prerequisite for `merman-export 0.14.0` (`krilla-svg 0.9` upgrade; verified pure crates.io resolution across all four renderer forks). Published via Trusted Publishing; crates.io sparse index confirms `daf07fa111996fae...`. `tree-sitter-mermaid 0.3.7` is reused unchanged from crates.io and npm. | [51830250172](https://github.com/Latias94/merman/actions/runs/51830250172), attempt 1 |
| Cargo workspace (44 crates at `0.14.0`) | Selected. Reused immutable preflight `51834829202` and published all 44 coupled workspace crates via Trusted Publishing on attempt 1. Receipt artifact `17876196695` (`crates-io-receipts-79b822aac72c607bf9679bc25b01c6142ce6eb99-attempt-1`) has ZIP SHA-256 `b816ce4670530a3df6400459de8fba4ab75d51e4119fe25118b9641916bb1059`. Sparse index confirms all 44 workspace crates (`merman 0.14.0`: `9aa732b9dcc34627...`, `merman-export 0.14.0`: `c92c9b80a17d6802...`, `merman-cli 0.14.0`: `56e3d31fcdf2b2e8...`). | [51854051677](https://github.com/Latias94/merman/actions/runs/51854051677), attempt 1 |
| CLI / standalone LSP | Selected. Created the public [v0.14.0](https://github.com/Latias94/merman/releases/tag/v0.14.0) GitHub Release (`0.14.0 - 2026-12-26`) with 26 release assets (five-target CLI and LSP archives, checksums, shell/PowerShell installers, `sha256.sum`, and `release-verification.json`); total Release count is 89 assets with downstream binding attachments. | [51854051763](https://github.com/Latias94/merman/actions/runs/51854051763), attempt 1 |
| Native C / WASI SDK | Selected. All 18 archives and 18 checksum sidecars (36 assets) were reused from immutable preflight `51834829202`, attested, and published to `v0.14.0`. | [51859579205](https://github.com/Latias94/merman/actions/runs/51859579205), attempt 1 |
| Web npm (5 packages) | Selected. All five packages (`@mermanjs/web`, `@mermanjs/web-analysis`, `@mermanjs/web-ascii`, `@mermanjs/web-editor`, `@mermanjs/web-render`) serve `0.14.0` under `latest` on attempt 1 (package-group artifact `17876201338`, SHA-256 `e3cb0234448a250bee3ccd70c752bfcf44d1f7f68f771c93fd49eef807720f22`; reconciliation report `17875928717`, SHA-256 `a6a94d8a199b79e27df8474d738ec1a2033ea1e7d40eb1849fb73b638c4aff05`). | [51854057145](https://github.com/Latias94/merman/actions/runs/51854057145), attempt 1 |
| Node npm (9 packages) | Selected. All nine packages (`@mermanjs/node`, `@mermanjs/node-wasm`, and seven native platform packages) serve `0.14.0` under `latest` on attempt 1 (package-group artifact `17876461675`, SHA-256 `84bd1ea086259d758e9a4850b98b854ec59525b62c1ca4fd6675e807082d4cd7`; reconciliation report `17877247758`, SHA-256 `ab767e91fad70cbabbed1f02500859ff580eb22de8a1b892eeed6f85802722a5`). | [51854060590](https://github.com/Latias94/merman/actions/runs/51854060590), attempt 1 |
| Python | Selected. [PyPI](https://pypi.org/project/merman/0.14.0/) and GitHub Release `v0.14.0` each serve all five platform wheels (`manylinux_2_28` x86_64/aarch64, macOS arm64/x86_64, Windows amd64). | [51859582915](https://github.com/Latias94/merman/actions/runs/51859582915), attempt 1 |
| Android | Selected. The AAR, complete local Maven repository for `io.merman:merman-android:0.14.0`, and two `.sha256` sidecars (4 assets) are attached to `v0.14.0`. | [51859586701](https://github.com/Latias94/merman/actions/runs/51859586701), attempt 1 |
| Swift / Apple | Selected. All seven assets (XCFramework, complete local SwiftPM ZIP, thin remote tree ZIP, `Package.swift`, and three `.checksum` files) are attached to `v0.14.0`. Attempt 1 hit the macOS runner timeout during simulator qualification; same-run attempt 2 completed build, qualification, upload, and published-byte verification. | [51859590161](https://github.com/Latias94/merman/actions/runs/51859590161), attempt 2 |
| Flutter | Selected. All eleven native archives are attached to `v0.14.0`, and [pub.dev](https://pub.dev/packages/merman/versions/0.14.0) serves the `0.14.0` facade from immutable authentication tag `flutter-v0.14.0`. | [51859599325](https://github.com/Latias94/merman/actions/runs/51859599325), attempt 1 |
| Typst (`0.8.0` bundling Merman `0.14.0`) | Prepared & smoke-verified (`typst 0.15.0`, `wasm-opt version 133`, `wasm-tools 1.252.0`; `compiled=24`, `expected_failures=18`). Shoal-only WASM `14,534,586 B` (`13.86 MiB`, gzip `5,699,239 B`, Brotli `4,213,026 B`, SHA-256 `54651f85d309f9238ee42878ffbc8a104306d994cabe1f9eff2af0f84086cf1c`), runtime download `14,677,651 B` (`14.00 MiB`), complete submission `14,770,469 B` (`14.09 MiB` < 15 MiB ceiling). Ready for manual Typst Universe submission (`typst/packages`). | Manual registry submission |
| VSIX, CLI container, external package managers | Deferred / separately scoped. | Existing verified references remain active until updated. |

## 0.13.1 publication

On 2026-12-19 (Asia/Shanghai), [PR #610](https://github.com/Latias94/merman/pull/610), [PR #611](https://github.com/Latias94/merman/pull/611), [PR #612](https://github.com/Latias94/merman/pull/612), [PR #613](https://github.com/Latias94/merman/pull/613), and [PR #614](https://github.com/Latias94/merman/pull/614) merged into `main` at `2fc50b4191fc87a45d56618c74c0c43ff28d1b1a`, tree `b08b310e07965a4f6601e63e7bdc0493eae9a053`. The [workspace tag](https://github.com/Latias94/merman/tree/v0.13.1) identifies that source. [Main CI](https://github.com/Latias94/merman/actions/runs/50522915375) and [GitHub Pages](https://github.com/Latias94/merman/actions/runs/50522915389) completed successfully on that commit. The immutable [release preflight](https://github.com/Latias94/merman/actions/runs/50523017654), attempt 1, passed all 51 jobs on the first attempt. Its evidence artifact `17329552411` (`release-preflight-2fc50b4191fc87a45d56618c74c0c43ff28d1b1a-attempt-1`) has ZIP SHA-256 `6b3054a507be983cb3feff84c1c19430eeeea619b15bd93fa75d9c3fd385e09f`. All public wire, schema, and ABI contracts carry forward unchanged from `0.13.0` (Mermaid `13.0.0` input semantics with Mermaid `12.4.1` SVG Parity reference, Theme v2 schema `2`, Options JSON schema `4`, CLI contract `9`, Web transport `12`, Node transport `3`, Native C / Flutter ABI `4`, UniFFI API `8`, Android JNI `2`, and ASCII output schema `4`). [Upgrade guide](V012X_TO_V0130_UPGRADE_GUIDE.md) · [Scenario tiers](../integrations/SCENARIO_TIERS.md)

| Channel | Scope and observed delivery | Publication run |
| --- | --- | --- |
| Independent `fonttide 0.4.0` | Selected prerequisite for `merman-export 0.13.1` (`read-fonts` migration dropping `ttf-parser`, plus lazy `LocatedFace` discovery and table-filtered outline-free SFNT materialization). Published via Trusted Publishing; crates.io sparse index confirms `98c933ee74c8cb39...`. | [50496016383](https://github.com/Latias94/merman/actions/runs/50496016383), attempt 1 |
| Independent `merman-krilla 0.8.5` | Selected prerequisite for `merman-export 0.13.1` and `merman-krilla-svg 0.8.2` (`harfrust` migration removing `rustybuzz`). Published via Trusted Publishing; crates.io sparse index confirms `bd37c1bb547f4951...`. | [50496027268](https://github.com/Latias94/merman/actions/runs/50496027268), attempt 1 |
| Independent `merman-krilla-svg 0.8.2` | Selected prerequisite for `merman-export 0.13.1` (drops unused `simple-text` feature forwarding to `merman-krilla`). Published via Trusted Publishing after `merman-krilla 0.8.5` propagated; crates.io sparse index confirms `cfbc72cc01cfa065...`. | [50498877282](https://github.com/Latias94/merman/actions/runs/50498877282), attempt 1 |
| Independent `roughr-merman 0.13.0` | Selected prerequisite for `merman-render 0.13.1` (`default = []`, removing `legacy-compat`, `svgtypes 0.11`, and `kurbo 0.9.5`). Published via Trusted Publishing; crates.io sparse index confirms `6f104bf8aaab1c8d...`. `merman-usvg 0.50.4`, `merman-resvg 0.50.1`, and `tree-sitter-mermaid 0.3.7` are reused unchanged from crates.io. | [50500322795](https://github.com/Latias94/merman/actions/runs/50500322795), attempt 1 |
| Cargo workspace (44 crates at `0.13.1`) | Selected. Reused immutable preflight `50523017654` and published all 44 coupled workspace crates via Trusted Publishing on attempt 1. Receipt artifact `17330940059` (`crates-io-receipts-2fc50b4191fc87a45d56618c74c0c43ff28d1b1a-attempt-1`) has ZIP SHA-256 `6a621229555fcd37bcae7749e97cad6d5389b9e07c3c2c7e19ed05443f134708`. Sparse index confirms all 44 workspace crates (`merman 0.13.1`: `e2cbc6c284f89c16...`, `merman-export 0.13.1`: `beb5f93d662c4b2a...`, `merman-cli 0.13.1`: `26bcf55a44df206a...`). | [50537454831](https://github.com/Latias94/merman/actions/runs/50537454831), attempt 1 |
| CLI / standalone LSP | Selected. Created the public [v0.13.1](https://github.com/Latias94/merman/releases/tag/v0.13.1) GitHub Release (`0.13.1 - 2026-12-19`) with 26 release assets (five-target CLI and LSP archives, checksums, shell/PowerShell installers, `sha256.sum`, and `release-verification.json`); total Release count is 89 assets with downstream binding attachments. | [50537454915](https://github.com/Latias94/merman/actions/runs/50537454915), attempt 1 |
| Native C / WASI SDK | Selected. All 18 archives and 18 checksum sidecars (36 assets) were reused from immutable preflight `50523017654`, attested, and published to `v0.13.1`. | [50540606135](https://github.com/Latias94/merman/actions/runs/50540606135), attempt 1 |
| Web npm (5 packages) | Selected. All five packages (`@mermanjs/web`, `@mermanjs/web-analysis`, `@mermanjs/web-ascii`, `@mermanjs/web-editor`, `@mermanjs/web-render`) serve `0.13.1` under `latest` on attempt 1 (package-group artifact `17329954158`, SHA-256 `09aa375a2c4273c5a3b5b4dafb679d5b14c51a4a6cab4de1a68d4f67b7ff4761`; reconciliation report `17331166003`, SHA-256 `5c228eeffbf9cbfe6fb42ec21acd7d75d270e02ecd59255fd815b77fe410a144`). | [50537463624](https://github.com/Latias94/merman/actions/runs/50537463624), attempt 1 |
| Node npm (9 packages) | Selected. All nine packages (`@mermanjs/node`, `@mermanjs/node-wasm`, and seven native platform packages) serve `0.13.1` under `latest` on attempt 1 (package-group artifact `17329209615`, SHA-256 `889c9558b0edd665426b7eebf1e51bdf0eaf63ffa0d428c3d4ed7409d6b41a17`; reconciliation report `17330584426`, SHA-256 `03f527e6fc8238b57bd966be4a906f472b530949ce34e678d1d34931cabf6f54`). | [50537467243](https://github.com/Latias94/merman/actions/runs/50537467243), attempt 1 |
| Python | Selected. [PyPI](https://pypi.org/project/merman/0.13.1/) and GitHub Release `v0.13.1` each serve all five platform wheels (`manylinux_2_28` x86_64/aarch64, macOS arm64/x86_64, Windows amd64). | [50540610831](https://github.com/Latias94/merman/actions/runs/50540610831), attempt 1 |
| Android | Selected. The AAR, complete local Maven repository for `io.merman:merman-android:0.13.1`, and two `.sha256` sidecars (4 assets) are attached to `v0.13.1`. | [50540616079](https://github.com/Latias94/merman/actions/runs/50540616079), attempt 1 |
| Swift / Apple | Selected. All seven assets (XCFramework, complete local SwiftPM ZIP, thin remote tree ZIP, `Package.swift`, and three `.checksum` files) are attached to `v0.13.1`. | [50540621313](https://github.com/Latias94/merman/actions/runs/50540621313), attempt 1 |
| Flutter | Selected. All eleven native archives are attached to `v0.13.1`, and [pub.dev](https://pub.dev/packages/merman/versions/0.13.1) serves the `0.13.1` facade from immutable authentication tag `flutter-v0.13.1`. | [50540630061](https://github.com/Latias94/merman/actions/runs/50540630061), attempt 1 |
| Typst (`0.7.0` / Shoal-only WASM < 15 MiB), VSIX, CLI container, external package managers | Deferred / separately scoped. | Existing verified references remain active until updated. |

## 0.13.0 publication

On 2026-12-18–2026-12-19 (Asia/Shanghai), [PR #603](https://github.com/Latias94/merman/pull/603), [PR #605](https://github.com/Latias94/merman/pull/605), [PR #606](https://github.com/Latias94/merman/pull/606), [PR #607](https://github.com/Latias94/merman/pull/607), and [PR #608](https://github.com/Latias94/merman/pull/608) merged into `main` at `52bc8e1501f2b4fe39ff871ba68153c4a32c8c5f`, tree `340f36470ae500c92ad0034f60c04e47a28a7cc4`. The [workspace tag](https://github.com/Latias94/merman/tree/v0.13.0) identifies that source. [Main CI](https://github.com/Latias94/merman/actions/runs/50417746648) completed successfully on that commit. The immutable [release preflight](https://github.com/Latias94/merman/actions/runs/50417763051), attempt 3, passed all 51 jobs (attempt 1 hung 45 min in `Rust cache` on `node-platform-package (darwin-x64)` while passing 48/51 jobs; attempt 2 passed build/pack/smoke on `darwin-x64` and hit a transient runner `ENOTFOUND` during `actions/upload-artifact`; same-run attempt 3 reused the 48 passing jobs and completed cleanly). Its evidence artifact `17288988785` (`release-preflight-52bc8e1501f2b4fe39ff871ba68153c4a32c8c5f-attempt-3`) has ZIP SHA-256 `e80685722b3ee5c22c9e268e07b43928113be0e58f339c8ce3b1a417ac532c1a`. Merman `0.13.0` adopts Mermaid `13.0.0` input semantics while retaining Mermaid `12.4.1` as the SVG Parity reference; all public wire, schema, and ABI contracts carry forward unchanged from `0.12.x` (Theme v2 schema `2`, Options JSON schema `4`, CLI contract `9`, Web transport `12`, Node transport `3`, Native C / Flutter ABI `4`, UniFFI API `8`, Android JNI `2`, and ASCII output schema `4`). [Upgrade guide](V012X_TO_V0130_UPGRADE_GUIDE.md) · [ADR-0107](../adr/0107-mermaid-13-alignment-and-shoal-default.md) · [Scenario tiers](../integrations/SCENARIO_TIERS.md)

| Channel | Scope and observed delivery | Publication run |
| --- | --- | --- |
| Independent `merman-krilla 0.8.4` | Selected prerequisite for `merman-export 0.13.0` (`as_chunks` clippy cleanliness in `vendor/krilla/src/graphics/image.rs`). Published via Trusted Publishing; crates.io sparse index confirms `c3004f63f8f35071...`. `fonttide 0.3.3`, `merman-usvg 0.50.4`, `merman-resvg 0.50.1`, `merman-krilla-svg 0.8.1`, and `roughr-merman 0.12.8` are reused unchanged from crates.io. | [50306211329](https://github.com/Latias94/merman/actions/runs/50306211329), attempt 1 |
| Independent `tree-sitter-mermaid 0.3.7` | Selected prerequisite for `merman-lsp 0.13.0` (`json` / `yaml` family grammar and editor queries, ABI 15). Published via Trusted Publishing from tag `tree-sitter-mermaid-v0.3.7`; crates.io sparse index confirms `bec4a5ad1cde76da...` and npm serves `@mermanjs/tree-sitter-mermaid@0.3.7` under `latest`. Attempt 1 paused after npm CDN propagation exceeded 12 polls; same-run attempt 2 observed `@mermanjs/tree-sitter-mermaid@0.3.7` and completed cleanly. | [50306220397](https://github.com/Latias94/merman/actions/runs/50306220397), attempt 2 |
| Cargo workspace (44 crates at `0.13.0`) | Selected. Reused immutable preflight `50417763051` and published all 44 coupled workspace crates via Trusted Publishing on attempt 1. Receipt artifact `17290885994` (`crates-io-receipts-52bc8e1501f2b4fe39ff871ba68153c4a32c8c5f-attempt-1`) has ZIP SHA-256 `44a822bdb9bd77baa03c1a875095403ae53061515ccf66093054abedf1607494`. Sparse index confirms all 44 workspace crates (`merman 0.13.0`: `3e00c7274d8a3750...`, `merman-export 0.13.0`: `7878560e06a905bd...`, `merman-cli 0.13.0`: `f56a510e08fd1988...`). | [50438000888](https://github.com/Latias94/merman/actions/runs/50438000888), attempt 1 |
| CLI / standalone LSP | Selected. Created the public [v0.13.0](https://github.com/Latias94/merman/releases/tag/v0.13.0) GitHub Release (`0.13.0 - 2026-12-18`) with 26 release assets (five-target CLI and LSP archives, checksums, shell/PowerShell installers, `sha256.sum`, and `release-verification.json`); total Release count is 89 assets with downstream binding attachments. | [50438000891](https://github.com/Latias94/merman/actions/runs/50438000891), attempt 1 |
| Native C / WASI SDK | Selected. All 18 archives and 18 checksum sidecars (36 assets) were reused from immutable preflight `50417763051`, attested, and published to `v0.13.0` (Windows `sdk-native-*` archives strip embedded `.llvmbc` / `.llvmcmd` bitcode via `rust-objcopy` + `rust-lld -flavor link /lib`). | [50443092816](https://github.com/Latias94/merman/actions/runs/50443092816), attempt 1 |
| Web npm (5 packages) | Selected. All five packages (`@mermanjs/web`, `@mermanjs/web-analysis`, `@mermanjs/web-ascii`, `@mermanjs/web-editor`, `@mermanjs/web-render`) serve `0.13.0` under `latest` on attempt 1 (package-group artifact `17290856076`, SHA-256 `480cb8f7b3fd0c8a484be8ec14bbe8e27ce379ad3bbdda60c0c2a2a604fbac2b`; reconciliation report `17290957270`, SHA-256 `efad1b0539da8c5f2ae5e25cec07a3c478432b9487e2555d823a6a8c4402fa11`). | [50438011065](https://github.com/Latias94/merman/actions/runs/50438011065), attempt 1 |
| Node npm (9 packages) | Selected. All nine packages (`@mermanjs/node`, `@mermanjs/node-wasm`, and seven native platform packages) serve `0.13.0` under `latest`. Attempt 1 paused safely after npm CDN propagation exceeded 12 polls for `@mermanjs/node-win32-x64-msvc@0.13.0` (report `17291049734`, SHA-256 `4bfd6af1231ec7849f88d5073b3ad8a171051e0633d4fe0be0ab539ac060cbdb`). Same-run attempt 2 consumed preserved package-group artifact `17290917089` (SHA-256 `b791249c1ee892de1520b7629c41d093f2da8deb75debdc3b70c09fcd0ef361d`), observed `@mermanjs/node-win32-x64-msvc@0.13.0`, and published `@mermanjs/node-wasm@0.13.0` and `@mermanjs/node@0.13.0` (reconciliation report `17291539540`, SHA-256 `ae37aa482076592e1326f6efeb1cdef6ccadda4e162e0e5911006cb19261ff10`). | [50438015399](https://github.com/Latias94/merman/actions/runs/50438015399), attempt 2 |
| Python | Selected. [PyPI](https://pypi.org/project/merman/0.13.0/) and GitHub Release `v0.13.0` each serve all five platform wheels (`manylinux_2_28` x86_64/aarch64, macOS arm64/x86_64, Windows amd64). | [50443098396](https://github.com/Latias94/merman/actions/runs/50443098396), attempt 1 |
| Android | Selected. The AAR, complete local Maven repository for `io.merman:merman-android:0.13.0`, and two `.sha256` sidecars (4 assets) are attached to `v0.13.0`. | [50443103436](https://github.com/Latias94/merman/actions/runs/50443103436), attempt 1 |
| Swift / Apple | Selected. All seven assets (XCFramework, complete local SwiftPM ZIP, thin remote tree ZIP, `Package.swift`, and three `.checksum` files) are attached to `v0.13.0`. | [50443109285](https://github.com/Latias94/merman/actions/runs/50443109285), attempt 1 |
| Flutter | Selected. All eleven native archives are attached to `v0.13.0`, and [pub.dev](https://pub.dev/packages/merman/versions/0.13.0) serves the `0.13.0` facade from immutable authentication tag `flutter-v0.13.0`. | [50443120521](https://github.com/Latias94/merman/actions/runs/50443120521), attempt 1 |
| Typst (`0.7.0` / Shoal-only WASM < 15 MiB), VSIX, CLI container, external package managers | Deferred / separately scoped. | Existing verified references remain active until updated. |

## 0.12.5 publication

On 2026-12-16 (Asia/Shanghai), [PR #597](https://github.com/Latias94/merman/pull/597), [PR #599](https://github.com/Latias94/merman/pull/599), [PR #600](https://github.com/Latias94/merman/pull/600), and [PR #601](https://github.com/Latias94/merman/pull/601) merged into `main` at `dad9215ab74fde887056c500975865d46d39bc6a`, tree `2490821c95907cb5060ad668dff1d2823bef44a9`. The [workspace tag](https://github.com/Latias94/merman/tree/v0.12.5) identifies that source. [Main CI](https://github.com/Latias94/merman/actions/runs/49784309623) completed successfully on that commit. The immutable [release preflight](https://github.com/Latias94/merman/actions/runs/49784373988), attempt 1, passed all 51 jobs on the first attempt. Its evidence artifact `17003785311` (`release-preflight-dad9215ab74fde887056c500975865d46d39bc6a-attempt-1`) has ZIP SHA-256 `541fe444ddffdd72539d4cd609a877e3658f0bc1c8878c7e6d73a3e9ffa60b6a`. All public wire, schema, and ABI contracts remain unchanged from `0.12.0`–`0.12.4` (Mermaid `12.4.1`, Theme v2 schema `2`, Options JSON schema `4`, CLI contract `9`, Web transport `12`, Node transport `3`, Native C / Flutter ABI `4`, UniFFI API `8`, Android JNI `2`, and ASCII output schema `4`). [DrawList v1](../rendering/DRAW_LIST.md) · [Scenario tiers](../integrations/SCENARIO_TIERS.md) · [Choosing modes](../integrations/CHOOSING_MODES.md)

| Channel | Scope and observed delivery | Publication run |
| --- | --- | --- |
| Independent `fonttide 0.3.3` | Selected prerequisite for `merman-export 0.12.5` (building on `0.3.1`'s cross-platform discovery cache refactor and `0.3.2`'s opt-in `ResidentBytes` auto-LRU eviction plus OS/DPI-aware CJK presets, and removing single-threaded WASI `poll_oneoff` imports). Published via Trusted Publishing; crates.io sparse index confirms `2a3843d62a41c396...` (`fonttide 0.3.2` was also published earlier in [49756300948](https://github.com/Latias94/merman/actions/runs/49756300948) prior to the WASI fix). `merman-usvg 0.50.4`, `merman-resvg 0.50.1`, `merman-krilla 0.8.3`, `merman-krilla-svg 0.8.1`, `roughr-merman 0.12.8`, and `tree-sitter-mermaid 0.3.6` are reused unchanged from crates.io. | [49780272251](https://github.com/Latias94/merman/actions/runs/49780272251), attempt 1 |
| Cargo workspace (44 crates at `0.12.5`) | Selected. Reused immutable preflight `49784373988` and published all 44 coupled workspace crates via Trusted Publishing on attempt 1. Receipt artifact `17002169793` (`crates-io-receipts-dad9215ab74fde887056c500975865d46d39bc6a-attempt-1`) has ZIP SHA-256 `7d30ffc3e2c0c5f7a23cfbf3e2dae4f48c3e8c692543cb67b3762a67be6a2f16`. Sparse index confirms workspace crates (`merman 0.12.5`: `51805ad485d74188...`, `merman-export 0.12.5`: `e83de7c59aca1987...`, `merman-cli 0.12.5`: `c1e5315de3ae75bd...`). | [49803150574](https://github.com/Latias94/merman/actions/runs/49803150574), attempt 1 |
| CLI / standalone LSP | Selected. Created the public [v0.12.5](https://github.com/Latias94/merman/releases/tag/v0.12.5) GitHub Release (`0.12.5 - 2026-12-16`) with 26 release assets (five-target CLI and LSP archives, checksums, shell/PowerShell installers, `sha256.sum`, and `release-verification.json`); total Release count is 89 assets with downstream binding attachments. Attempts 1–2 hit GitHub `macos-26` runner acquisition queue timeouts on the `aarch64-apple-darwin` archive smoke verifiers; same-run attempt 3 reused the built archives and completed attestation and publication. | [49803150592](https://github.com/Latias94/merman/actions/runs/49803150592), attempt 3 |
| Native C / WASI SDK | Selected. All 18 archives and 18 checksum sidecars (36 assets) were reused from immutable preflight `49784373988`, attested, and published to `v0.12.5`. | [49818855127](https://github.com/Latias94/merman/actions/runs/49818855127), attempt 1 |
| Web npm (5 packages) | Selected. All five packages (`@mermanjs/web`, `@mermanjs/web-analysis`, `@mermanjs/web-ascii`, `@mermanjs/web-editor`, `@mermanjs/web-render`) serve `0.12.5` under `latest` on attempt 1 (package-group artifact `17003804579`, SHA-256 `63c4d31481dcdbdfc713526c992d2a1dd76b452ed6ad6b3c2c92832f3d3e2924`; reconciliation report `17005861381`, SHA-256 `1c415b19d701c796cb89d1cd9b4236778f39e07005137cee89a2e60e483a097d`). | [49803156689](https://github.com/Latias94/merman/actions/runs/49803156689), attempt 1 |
| Node npm (9 packages) | Selected. All nine packages (`@mermanjs/node`, `@mermanjs/node-wasm`, and seven native platform packages) serve `0.12.5` under `latest` on attempt 1 (package-group artifact `17003179406`, SHA-256 `002c19799706852f265c94c4f39273cc406528409a86abbac6756cb311024f84`; reconciliation report `17006229529`, SHA-256 `25380655fc04907d84f78c339395f8041951b409a09e03913723e6b547da261f`). | [49803166694](https://github.com/Latias94/merman/actions/runs/49803166694), attempt 1 |
| Python | Selected. [PyPI](https://pypi.org/project/merman/0.12.5/) and GitHub Release `v0.12.5` each serve all five platform wheels (`manylinux_2_28` x86_64/aarch64, macOS arm64/x86_64, Windows amd64). Attempt 1 hit a GitHub `macos-26` queue timeout on `aarch64-apple-darwin`; same-run attempt 2 built the macOS ARM64 wheel and completed GitHub Release and PyPI publication. | [49818866321](https://github.com/Latias94/merman/actions/runs/49818866321), attempt 2 |
| Android | Selected. The AAR, complete local Maven repository for `io.merman:merman-android:0.12.5`, and two `.sha256` sidecars (4 assets) are attached to `v0.12.5`. | [49818878406](https://github.com/Latias94/merman/actions/runs/49818878406), attempt 1 |
| Swift / Apple | Selected. All seven assets (XCFramework, complete local SwiftPM ZIP, thin remote tree ZIP, `Package.swift`, and three `.checksum` files) are attached to `v0.12.5`. | [49818887400](https://github.com/Latias94/merman/actions/runs/49818887400), attempt 1 |
| Flutter | Selected. All eleven native archives are attached to `v0.12.5`, and [pub.dev](https://pub.dev/packages/merman/versions/0.12.5) serves the `0.12.5` facade from immutable authentication tag `flutter-v0.12.5`. Attempt 1 hit a GitHub `macos-26` queue timeout on `build-apple`; same-run attempt 2 reused desktop/Android assets and completed GitHub Release and pub.dev publication. | [49818928355](https://github.com/Latias94/merman/actions/runs/49818928355), attempt 2 |
| Typst (`0.7.0`), VSIX, CLI container, external package managers | Deferred / separately scoped. | Existing verified references remain active until updated. |

## 0.12.4 publication

On 2026-12-12–2026-12-13 (Asia/Shanghai), [PR #589](https://github.com/Latias94/merman/pull/589) and [PR #590](https://github.com/Latias94/merman/pull/590) merged into `main` at `9e9639507f18958b6155eea9548a4b1d66b41148`, tree `a2eac66bd42a1c3f6b2ca21a1de6aeadde32b80c`. The [workspace tag](https://github.com/Latias94/merman/tree/v0.12.4) identifies that source. [Main CI](https://github.com/Latias94/merman/actions/runs/48986723857) completed successfully on that commit, and [GitHub Pages](https://github.com/Latias94/merman/actions/runs/48978907255) completed successfully on PR #589 (`34bb5c026e`). The immutable [release preflight](https://github.com/Latias94/merman/actions/runs/48986763260), attempt 2, passed 51 jobs (attempt 1 hit a transient macOS runner `xcrun simctl list` timeout in `apple-xcframework`). Its evidence artifact `16628594147` (`release-preflight-9e9639507f18958b6155eea9548a4b1d66b41148-attempt-2`) has ZIP SHA-256 `49e8e29d3d8cbca997f0a916d0680d49feb24bea8e2a8538e32de3420cae9f1b`. All public wire, schema, and ABI contracts remain unchanged from `0.12.0`–`0.12.3` (Mermaid `12.4.1`, Theme v2 schema `2`, Options JSON schema `4`, CLI contract `9`, Web transport `12`, Node transport `3`, Native C / Flutter ABI `4`, UniFFI API `8`, Android JNI `2`, and ASCII output schema `4`). [DrawList v1](../rendering/DRAW_LIST.md) · [Scenario tiers](../integrations/SCENARIO_TIERS.md) · [Choosing modes](../integrations/CHOOSING_MODES.md)

| Channel | Scope and observed delivery | Publication run |
| --- | --- | --- |
| Independent `fonttide 0.3.0` | Selected as prerequisite for `merman-export 0.12.4` (cross-platform `ExactVariation` UVS/IVS fallback, monotonic `generation()` and `refresh_platform()`, language-aware generic families, built-in localized family aliasing, Apple TTC `face_index`, and streaming lazy-hashing `SystemScanner`). Published via Trusted Publishing; crates.io sparse index confirms `155d96ec79670c03...`. `merman-usvg 0.50.4`, `merman-resvg 0.50.1`, `merman-krilla 0.8.3`, `merman-krilla-svg 0.8.1`, `roughr-merman 0.12.8`, and `tree-sitter-mermaid 0.3.6` are reused unchanged from crates.io. | [48978912484](https://github.com/Latias94/merman/actions/runs/48978912484), attempt 1 |
| Cargo workspace (44 crates at `0.12.4`) | Selected. Reused immutable preflight `48986763260` and published all 44 coupled workspace crates via Trusted Publishing on attempt 1. Receipt artifact `16629449759` (`crates-io-receipts-9e9639507f18958b6155eea9548a4b1d66b41148-attempt-1`) has ZIP SHA-256 `6ee310a798b7f118b82d8ab52626f20bd702e3f5b4e5181df362a57679966457`. Sparse index confirms workspace crates (`merman 0.12.4`: `7c49fb5432d494e9...`, `merman-export 0.12.4`: `d03f27a55b5af401...`, `merman-cli 0.12.4`: `9ce9e5407a062578...`). | [49003493706](https://github.com/Latias94/merman/actions/runs/49003493706), attempt 1 |
| CLI / standalone LSP | Selected. Created the public [v0.12.4](https://github.com/Latias94/merman/releases/tag/v0.12.4) GitHub Release (`0.12.4 - 2026-12-12`) with 26 release assets (five-target CLI and LSP archives, checksums, shell/PowerShell installers, `sha256.sum`, and `release-verification.json`); total Release count is 89 assets with downstream binding attachments. | [49003493704](https://github.com/Latias94/merman/actions/runs/49003493704), attempt 1 |
| Native C / WASI SDK | Selected. All 18 archives and 18 checksum sidecars (36 assets) were reused from immutable preflight `48986763260` and published to `v0.12.4`. | [49007284132](https://github.com/Latias94/merman/actions/runs/49007284132), attempt 1 |
| Web npm (5 packages) | Selected. All five packages (`@mermanjs/web`, `@mermanjs/web-analysis`, `@mermanjs/web-ascii`, `@mermanjs/web-editor`, `@mermanjs/web-render`) serve `0.12.4` under `latest`. Attempt 1 paused safely after npm CDN propagation exceeded 12 polls for `@mermanjs/web-analysis@0.12.4` (report `16630562272`, SHA-256 `4b28b3738bc6ee2fc01b0b3efbd11263be41a5f2aeee9d0c48b96ac28be8042e`). Same-run attempt 2 consumed package-group artifact `16630835308` (`7c85a87988186d9fcffd30ac61c955a0145833e2f02e3bb26c5c32fa18aea3cd`) and completed publication (`reconciliation report 16631351604`, SHA-256 `8c88ab17a70cd6bc8bdd54e2d7f038fbb6d4fbe167d9a0ffe06fc50e5f15b1fd`). | [49003496757](https://github.com/Latias94/merman/actions/runs/49003496757), attempt 2 |
| Node npm (9 packages) | Selected. All nine packages (`@mermanjs/node`, `@mermanjs/node-wasm`, and seven native platform packages) serve `0.12.4` under `latest`. Attempts 1–3 paused safely after npm CDN propagation exceeded 12 polls for `@mermanjs/node-linux-arm64-gnu@0.12.4` (report `16629664070`, SHA-256 `dbcdde99520bb3430fcb3db200e860b5608fd953ab130a37f901d3ac2139d208`), `@mermanjs/node-linux-arm64-musl@0.12.4` (report `16630882317`, SHA-256 `a61fcf3f60724f0d4ca47114f4d075f152c0a954e406d378dbaad595999f3cba`), and `@mermanjs/node-win32-x64-msvc@0.12.4` (report `16630754725`, SHA-256 `115fac18faa5e1a7bfd7b9ae7bb4f0116855ceaeed95ea66c3e0612c229ef7ff`). Same-run attempt 4 consumed preserved package-group artifact `16629689267` (`229fe0791687a1cb5da94b44b891e10a5f872257fb8a6b20ce4609e75396bbd2`), observed `@mermanjs/node-win32-x64-msvc@0.12.4`, and published `@mermanjs/node-wasm@0.12.4` and `@mermanjs/node@0.12.4` (`reconciliation report 16632172298`, SHA-256 `83bea79f173d2bc08ba2070872fdac733617a926724d8e1fd7756a2fc667c0ce`). | [49003501261](https://github.com/Latias94/merman/actions/runs/49003501261), attempt 4 |
| Python | Selected. [PyPI](https://pypi.org/project/merman/0.12.4/) and GitHub Release `v0.12.4` each serve all five platform wheels (`manylinux_2_28` x86_64/aarch64, macOS arm64/x86_64, Windows amd64). | [49007289751](https://github.com/Latias94/merman/actions/runs/49007289751), attempt 1 |
| Android | Selected. The AAR, complete local Maven repository for `io.merman:merman-android:0.12.4`, and two `.sha256` sidecars (4 assets) are attached to `v0.12.4`. | [49007295530](https://github.com/Latias94/merman/actions/runs/49007295530), attempt 1 |
| Swift / Apple | Selected. All seven assets (XCFramework, complete local SwiftPM ZIP, thin remote tree ZIP, `Package.swift`, and three `.checksum` files) are attached to `v0.12.4`. | [49007303205](https://github.com/Latias94/merman/actions/runs/49007303205), attempt 1 |
| Flutter | Selected. All eleven native archives are attached to `v0.12.4`, and [pub.dev](https://pub.dev/packages/merman/versions/0.12.4) serves the `0.12.4` facade from immutable authentication tag `flutter-v0.12.4`. | [49007312527](https://github.com/Latias94/merman/actions/runs/49007312527), attempt 1 |
| Typst (`0.7.0`), VSIX, CLI container, external package managers | Deferred / separately scoped. | Existing verified references remain active until updated. |

## 0.12.3 publication

On 2026-12-09 (Asia/Shanghai), [PR #586](https://github.com/Latias94/merman/pull/586) and [PR #587](https://github.com/Latias94/merman/pull/587) merged into `main` at `2f722c581f3cd29439113f2546e0d2130d73d4f8`, tree `651c9d7d7703c42a7f369bd28693c736b219dbd2`. The [workspace tag](https://github.com/Latias94/merman/tree/v0.12.3) identifies that source. [Main CI](https://github.com/Latias94/merman/actions/runs/48244210691) and [GitHub Pages](https://github.com/Latias94/merman/actions/runs/48244210871) completed successfully on that commit. The immutable [release preflight](https://github.com/Latias94/merman/actions/runs/48244336100), attempt 1, passed 51 jobs. Its evidence artifact `16263039670` (`release-preflight-2f722c581f3cd29439113f2546e0d2130d73d4f8-attempt-1`) has ZIP SHA-256 `cb6e7facbb00281d8cc92a7696c9ec61830bb8aa76faaeddd2f356b165ee6043`.

| Channel | Scope and observed delivery | Publication run |
| --- | --- | --- |
| Independent `fonttide 0.2.1` | Selected as prerequisite for `merman-export 0.12.3` (iOS and Android `platform-query` build fixes and `libloading 0.9.1`). Published via Trusted Publishing; crates.io sparse index confirms `9d94988f6e32cedc...`. `merman-usvg 0.50.4`, `merman-resvg 0.50.1`, `merman-krilla 0.8.3`, `merman-krilla-svg 0.8.1`, `roughr-merman 0.12.8`, and `tree-sitter-mermaid 0.3.6` are reused unchanged from crates.io. | [48222938980](https://github.com/Latias94/merman/actions/runs/48222938980), attempt 1 |
| Cargo workspace (44 crates at `0.12.3`) | Selected. Reused immutable preflight `48244336100` and published all 44 coupled workspace crates via Trusted Publishing on attempt 1. Receipt artifact `16264728240` (`crates-io-receipts-2f722c581f3cd29439113f2546e0d2130d73d4f8-attempt-1`) has ZIP SHA-256 `35588a55dd66f79aca64076d3575220cce528362001410712e50cfeffbe923ba`. Sparse index confirms workspace crates (`merman 0.12.3`: `78ed48e6067166a3...`, `merman-export 0.12.3`: `322872912fda32ed...`, `merman-cli 0.12.3`: `59781ead34a68d4a...`). | [48262105918](https://github.com/Latias94/merman/actions/runs/48262105918), attempt 1 |
| CLI / standalone LSP | Selected. Created the public [v0.12.3](https://github.com/Latias94/merman/releases/tag/v0.12.3) GitHub Release (`0.12.3 - 2026-12-09`) with 26 release assets (five-target CLI and LSP archives, checksums, shell/PowerShell installers, `sha256.sum`, and `release-verification.json`); total Release count is 89 assets with downstream binding attachments. | [48262105930](https://github.com/Latias94/merman/actions/runs/48262105930), attempt 1 |
| Native C / WASI SDK | Selected. All 18 archives and 18 checksum sidecars (36 assets) were reused from immutable preflight `48244336100` and published to `v0.12.3`. | [48269900614](https://github.com/Latias94/merman/actions/runs/48269900614), attempt 1 |
| Web npm (5 packages) | Selected. All five packages (`@mermanjs/web`, `@mermanjs/web-analysis`, `@mermanjs/web-ascii`, `@mermanjs/web-editor`, `@mermanjs/web-render`) serve `0.12.3` under `latest`. Package-group artifact `16265572094` (`889564ee68b723e0bdf6166d983f24eb86123324df0b59165cb112e2976f5ba5`) and reconciliation report `16266906209` (`3a28f398f22b34ed6efeb3f06c06668427b4aadb6d166e6e5285a2ec9e2bb945`) passed. | [48262148681](https://github.com/Latias94/merman/actions/runs/48262148681), attempt 1 |
| Node npm (9 packages) | Selected. All nine packages (`@mermanjs/node`, `@mermanjs/node-wasm`, and seven native platform packages) serve `0.12.3` under `latest`. Attempts 1–4 paused safely after npm CDN propagation exceeded 12 polls for `@mermanjs/node-linux-arm64-musl@0.12.3` (report `16266516243`, SHA-256 `31e2aab70c56d423618fb6a52bf06122cb3f606820d8c358f6c947d319621dae`), `@mermanjs/node-linux-x64-musl@0.12.3` (report `16267376651`, SHA-256 `1a4e9fd9101c0769cae001b163455684e46bd185e1b934cbf109b8e0d3f6c2fa`), `@mermanjs/node-win32-x64-msvc@0.12.3` (report `16266648262`, SHA-256 `f1f1e2cfa2b5b8ab2ac1c167f53bad03f011a9881fc69213bf2fdf722c430031`), and `@mermanjs/node-wasm@0.12.3` (report `16268848023`, SHA-256 `99dc8b3179f953d1b1555385369097c2b8625e7a41b40584cbe9c4740616a31d`). Same-run attempt 5 consumed the preserved package-group artifact `16265570912` (`cf88bbf10cd81529a5d122c20d7d8f6eb69f006651125f5f8d83680cd0a6ce73`), observed `@mermanjs/node-wasm@0.12.3`, and published `@mermanjs/node@0.12.3` (`reconciliation report 16268912583`, SHA-256 `04e325ceef9e35ff07dc7d69510a98ec650f16c987aa3dff3dc0dbe53f3e70b0`). | [48262153032](https://github.com/Latias94/merman/actions/runs/48262153032), attempt 5 |
| Python | Selected. [PyPI](https://pypi.org/project/merman/0.12.3/) and GitHub Release `v0.12.3` each serve all five platform wheels (`manylinux_2_28` x86_64/aarch64, macOS arm64/x86_64, Windows amd64). | [48269934512](https://github.com/Latias94/merman/actions/runs/48269934512), attempt 1 |
| Android | Selected. The AAR, complete local Maven repository for `io.merman:merman-android:0.12.3`, and two `.sha256` sidecars (4 assets) are attached to `v0.12.3`. | [48269939656](https://github.com/Latias94/merman/actions/runs/48269939656), attempt 1 |
| Swift / Apple | Selected. All seven assets (XCFramework, complete local SwiftPM ZIP, thin remote tree ZIP, `Package.swift`, and three `.checksum` files) are attached to `v0.12.3`. | [48269943774](https://github.com/Latias94/merman/actions/runs/48269943774), attempt 1 |
| Flutter | Selected. All eleven native archives are attached to `v0.12.3`, and [pub.dev](https://pub.dev/packages/merman/versions/0.12.3) serves the `0.12.3` facade from immutable authentication tag `flutter-v0.12.3`. | [48269979177](https://github.com/Latias94/merman/actions/runs/48269979177), attempt 1 |
| Standalone grammar GitHub archives | Deferred. [0.3.4](https://github.com/Latias94/merman/releases/tag/tree-sitter-mermaid-v0.3.4) serves the standalone source and WASM archives; Cargo and npm serve `0.3.6`. | |
| Typst (`0.7.0`), VSIX, CLI container, and external package managers | Deferred. Separately scoped from this publication; existing channels remain the published references until updated. | |

## 0.12.3 preparation

On 2026-12-09 (Asia/Shanghai), stable `0.12.3` is prepared with intended tag date `2026-12-09`. Workspace manifests and locks are projected through `scripts/release-version.py` from `[workspace.package].version = "0.12.3"` with pinned `npm@12.2.2`, and the root changelog and five governed SDK changelogs are stamped `0.12.3 - 2026-12-09`. All public wire/ABI contracts remain unchanged from `0.12.0`–`0.12.2` (Mermaid `12.4.1`, Theme v2 schema `2`, Options JSON schema `4`, CLI contract `9`, Web transport `12`, Node transport `3`, Native C / Flutter ABI `4`, UniFFI API `8`, Android JNI `2`, and ASCII output schema `4`). [DrawList v1](../rendering/DRAW_LIST.md) · [Scenario tiers](../integrations/SCENARIO_TIERS.md) · [Choosing modes](../integrations/CHOOSING_MODES.md)

The sole changed independent crate prerequisite (`fonttide 0.2.1`, containing the iOS and Android `platform-query` build fixes and `libloading 0.9.1` upgrade from [PR #585](https://github.com/Latias94/merman/pull/585)) was bumped in [PR #586](https://github.com/Latias94/merman/pull/586) (`3e5774ed63`) and published to crates.io via `release-independent-crate.yml` Trusted Publishing ahead of workspace freeze:

| Delivery surface | Planned `0.12.3` scope | Prerequisite / observed status (2026-12-09) |
| --- | --- | --- |
| Independent `fonttide 0.2.1` | Selected prerequisite for `merman-export 0.12.3` | **Published & verified on crates.io** via Trusted Publishing ([48222938980](https://github.com/Latias94/merman/actions/runs/48222938980), attempt 1; sparse index SHA-256 `9d94988f6e32cedc...`). `merman-usvg 0.50.4`, `merman-resvg 0.50.1`, `merman-krilla 0.8.3`, `merman-krilla-svg 0.8.1`, `roughr-merman 0.12.8`, and `tree-sitter-mermaid 0.3.6` are unchanged and reused from crates.io. |
| Cargo workspace (44 coupled crates at `0.12.3`) | Selected | **Prepared.** All 44 crate names already exist on crates.io at `0.12.2` with Trusted Publishers on `release-crates.yml`, and `fonttide 0.2.1` is already visible on crates.io; publish after `release-preflight.yml` (`scope=release`) passes on merged `main`. |
| CLI and standalone LSP | Selected (`v0.12.3` tag -> `release.yml`) | **Prepared.** Pending immutable `release-preflight.yml` (`scope=release`) pass on final merged `main` SHA. |
| Web npm (5 packages at `0.12.3` under `latest`) | Selected (`release-web.yml`) | **Prepared.** All 5 package names already exist on npm with `0.12.2`. |
| Node npm (9 packages at `0.12.3` under `latest`) | Selected (`release-node.yml`) | **Prepared.** All 9 package names already exist on npm with `0.12.2`. |
| Native C / WASI SDK (18 archives + 18 sidecars) | Selected (`release-sdk-publish.yml` reusing source-matched `release-preflight.yml` run) | **Prepared.** Pending source-matched preflight run and primary `v0.12.3` GitHub Release. |
| Swift (`release-apple.yml`), Android (`release-android.yml`), Python / PyPI (`release-python.yml`) | Selected (manual dispatch with `publish=true` after primary Release exists) | **Prepared.** Pending primary `v0.12.3` Release. |
| Flutter / pub.dev (`flutter-v0.12.3` tag -> `release-flutter.yml`) | Selected (push authentication tag after primary Release exists) | **Prepared.** Pending primary `v0.12.3` Release. |
| Typst (`0.7.0`), VSIX, CLI container, Pages, external package managers | Separately scoped / deferred until workspace `v0.12.3` is available | Existing published channels remain the verified references until updated. |

## 0.12.2 publication

On 2026-12-07 (Asia/Shanghai), [PR #578](https://github.com/Latias94/merman/pull/578) and [PR #579](https://github.com/Latias94/merman/pull/579) merged into `main` at `b6603f54eefe8c35f3ae8ce89144cf233221503e`, tree `afb75e4ea633241f5a33457090d026d0eeedfbcc`. The [workspace tag](https://github.com/Latias94/merman/tree/v0.12.2) identifies that source. [Main CI](https://github.com/Latias94/merman/actions/runs/47730507564) and [GitHub Pages](https://github.com/Latias94/merman/actions/runs/47730507519) completed successfully on that commit. The immutable [release preflight](https://github.com/Latias94/merman/actions/runs/47730626514), attempt 1, passed 51 jobs. Its evidence artifact `16027398246` (`release-preflight-b6603f54eefe8c35f3ae8ce89144cf233221503e-attempt-1`) has ZIP SHA-256 `7be305d372c5c6623e3fb6add82fdbeba09016fea20800317343400f4ffbaf3b`.

| Channel | Scope and observed delivery | Publication run |
| --- | --- | --- |
| Independent `fonttide 0.2.0` | Selected as prerequisite for `merman-export 0.12.2`. Published via Trusted Publishing; crates.io API and sparse index agree on `339a44882e4093b7...`. | [47672535106](https://github.com/Latias94/merman/actions/runs/47672535106), attempt 1 |
| Independent `merman-usvg 0.50.4` | Selected as prerequisite for `merman-export 0.12.2` and `merman-resvg 0.50.1`. Published via Trusted Publishing; crates.io API and sparse index agree on `dcf2da7a3cb05759...`. | [47721420058](https://github.com/Latias94/merman/actions/runs/47721420058), attempt 1 |
| Independent `merman-krilla 0.8.3` | Selected as prerequisite for `merman-export 0.12.2` (`png` feature compatibility). Published via Trusted Publishing; crates.io API and sparse index agree on `52212fc2b6d7ead2...`. | [47721425661](https://github.com/Latias94/merman/actions/runs/47721425661), attempt 1 |
| Independent `roughr-merman 0.12.8` | Selected as prerequisite for `merman-render 0.12.2`. Published via Trusted Publishing; crates.io API and sparse index agree on `cc7400edc7a51064...`. | [47721431211](https://github.com/Latias94/merman/actions/runs/47721431211), attempt 1 |
| Independent `merman-resvg 0.50.1` | Selected as prerequisite for `merman-export 0.12.2`. Published via Trusted Publishing after `merman-usvg 0.50.4` propagated; crates.io API and sparse index agree on `8593e8f6f27ec0a9...`. `merman-krilla-svg 0.8.1` and `tree-sitter-mermaid 0.3.6` are reused unchanged from crates.io. | [47722269472](https://github.com/Latias94/merman/actions/runs/47722269472), attempt 1 |
| Cargo workspace (44 crates at `0.12.2`) | Selected. Reused immutable preflight `47730626514` and published all 44 coupled workspace crates via Trusted Publishing on attempt 1. Receipt artifact `16027509859` (`crates-io-receipts-b6603f54eefe8c35f3ae8ce89144cf233221503e-attempt-1`) has ZIP SHA-256 `9e5350ad013a0f010362d45b0c73ea6c20269fefd15f26ed730915db8f6843b0`. All 44 workspace crates match across crates.io API and sparse index (`merman 0.12.2`: `675580248a2d23d1...`). | [47745024644](https://github.com/Latias94/merman/actions/runs/47745024644), attempt 1 |
| CLI / standalone LSP | Selected. Created the public [v0.12.2](https://github.com/Latias94/merman/releases/tag/v0.12.2) GitHub Release (`0.12.2 - 2026-12-07`) with 26 release assets (five-target CLI and LSP archives, checksums, shell/PowerShell installers, `sha256.sum`, and `release-verification.json`); total Release count is 89 assets with downstream binding attachments. | [47745024518](https://github.com/Latias94/merman/actions/runs/47745024518), attempt 1 |
| Native C / WASI SDK | Selected. All 18 archives and 18 checksum sidecars (36 assets) were reused from immutable preflight `47730626514` and published to `v0.12.2`. | [47749091836](https://github.com/Latias94/merman/actions/runs/47749091836), attempt 1 |
| Web npm (5 packages) | Selected. All five packages (`@mermanjs/web`, `@mermanjs/web-analysis`, `@mermanjs/web-ascii`, `@mermanjs/web-editor`, `@mermanjs/web-render`) serve `0.12.2` under `latest`. Package-group artifact `16027808792` (`f6f3a35463c2bb2572ace825213fd602dcc8572a84ad4e9f2e5cb181c394029a`) and reconciliation report `16029054477` (`8c670c64c6eaccb4b4704a965414dd92bb650c65ed855c5efb90563dd1c5e654`) passed. | [47745025976](https://github.com/Latias94/merman/actions/runs/47745025976), attempt 1 |
| Node npm (9 packages) | Selected. All nine packages (`@mermanjs/node`, `@mermanjs/node-wasm`, and seven native platform packages) serve `0.12.2` under `latest`. Attempt 1 paused safely after npm CDN propagation for `@mermanjs/node-linux-arm64-musl@0.12.2` exceeded 12 polls; same-run attempt 2 consumed the preserved package-group artifact `16028109008` (`0b10b0ddd066b9973cb4837403dcf442d14f96ac786e0cb9afb1370172bdd400`) and reconciliation report `16028503738` (`7017d86cfa19d2b7ab3b4f9bcefea9acad3642aa109cdc51a213386de36190ff`), observed the accepted package, and published the remaining five packages (`reconciliation report 16029919201`, SHA-256 `339901e197d21bc21fa9452991e259b5bb05844d236512351a32a8b05fc8f82d`). | [47745030573](https://github.com/Latias94/merman/actions/runs/47745030573), attempt 2 |
| Python | Selected. [PyPI](https://pypi.org/project/merman/0.12.2/) and GitHub Release `v0.12.2` each serve all five platform wheels (`manylinux_2_28` x86_64/aarch64, macOS arm64/x86_64, Windows amd64). | [47749095375](https://github.com/Latias94/merman/actions/runs/47749095375), attempt 1 |
| Android | Selected. The AAR, complete local Maven repository for `io.merman:merman-android:0.12.2`, and two `.sha256` sidecars (4 assets) are attached to `v0.12.2`. | [47749099514](https://github.com/Latias94/merman/actions/runs/47749099514), attempt 1 |
| Swift / Apple | Selected. All seven assets (XCFramework, complete local SwiftPM ZIP, thin remote tree ZIP, `Package.swift`, and three `.checksum` files) are attached to `v0.12.2`. | [47749103215](https://github.com/Latias94/merman/actions/runs/47749103215), attempt 1 |
| Flutter | Selected. All eleven native archives are attached to `v0.12.2`, and [pub.dev](https://pub.dev/packages/merman/versions/0.12.2) serves the `0.12.2` facade from immutable authentication tag `flutter-v0.12.2`. | [47749111144](https://github.com/Latias94/merman/actions/runs/47749111144), attempt 1 |
| Standalone grammar GitHub archives | Deferred. [0.3.4](https://github.com/Latias94/merman/releases/tag/tree-sitter-mermaid-v0.3.4) serves the standalone source and WASM archives; Cargo and npm serve `0.3.6`. | |
| Typst (`0.7.0`), VSIX, CLI container, and external package managers | Deferred. Separately scoped from this publication; existing channels remain the published references until updated. | |

## 0.12.2 preparation

On 2026-12-07 (Asia/Shanghai), stable `0.12.2` is prepared with intended tag date `2026-12-07`. Workspace manifests and locks are projected through `scripts/release-version.py` from `[workspace.package].version = "0.12.2"` with pinned `npm@12.2.2`, and the root changelog and five governed SDK changelogs are stamped `0.12.2 - 2026-12-07`. All public wire/ABI contracts remain unchanged from `0.12.0`/`0.12.1` (Mermaid `12.4.1`, Theme v2 schema `2`, Options JSON schema `4`, CLI contract `9`, Web transport `12`, Node transport `3`, Native C / Flutter ABI `4`, UniFFI API `8`, Android JNI `2`, and ASCII output schema `4`). [DrawList v1](../rendering/DRAW_LIST.md) · [Scenario tiers](../integrations/SCENARIO_TIERS.md) · [Choosing modes](../integrations/CHOOSING_MODES.md)

All five changed independent crate prerequisites were bumped in [PR #578](https://github.com/Latias94/merman/pull/578) (`e85d06f4e2`, plus `fonttide 0.2.0` from `#571`/`#575`) and published to crates.io via `release-independent-crate.yml` Trusted Publishing in dependency order ahead of workspace freeze:

| Delivery surface | Planned `0.12.2` scope | Prerequisite / observed status (2026-12-07) |
| --- | --- | --- |
| Independent `fonttide 0.2.0` | Selected prerequisite for `merman-export 0.12.2` | **Published & verified on crates.io** via Trusted Publishing ([47672535106](https://github.com/Latias94/merman/actions/runs/47672535106), attempt 1). |
| Independent `merman-usvg 0.50.4` | Selected prerequisite for `merman-export 0.12.2` and `merman-resvg 0.50.1` | **Published & verified on crates.io** via Trusted Publishing ([47721420058](https://github.com/Latias94/merman/actions/runs/47721420058), attempt 1). |
| Independent `merman-krilla 0.8.3` | Selected prerequisite for `merman-export 0.12.2` (`png` feature compatibility) | **Published & verified on crates.io** via Trusted Publishing ([47721425661](https://github.com/Latias94/merman/actions/runs/47721425661), attempt 1). |
| Independent `roughr-merman 0.12.8` | Selected prerequisite for `merman-render 0.12.2` | **Published & verified on crates.io** via Trusted Publishing ([47721431211](https://github.com/Latias94/merman/actions/runs/47721431211), attempt 1). |
| Independent `merman-resvg 0.50.1` | Selected prerequisite for `merman-export 0.12.2` | **Published & verified on crates.io** via Trusted Publishing ([47722269472](https://github.com/Latias94/merman/actions/runs/47722269472), attempt 1). `merman-krilla-svg 0.8.1` and `tree-sitter-mermaid 0.3.6` are unchanged and reused from crates.io. |
| Cargo workspace (44 coupled crates at `0.12.2`) | Selected | **Prepared.** All 44 crate names already exist on crates.io at `0.12.1` with Trusted Publishers on `release-crates.yml`, and all 5 updated independent prerequisites are already visible on crates.io; publish after `release-preflight.yml` (`scope=release`) passes on merged `main`. |
| CLI and standalone LSP | Selected (`v0.12.2` tag -> `release.yml`) | **Prepared.** Pending immutable `release-preflight.yml` (`scope=release`) pass on final merged `main` SHA. |
| Web npm (5 packages at `0.12.2` under `latest`) | Selected (`release-web.yml`) | **Prepared.** All 5 package names already exist on npm with `0.12.1`. |
| Node npm (9 packages at `0.12.2` under `latest`) | Selected (`release-node.yml`) | **Prepared.** All 9 package names already exist on npm with `0.12.1`. |
| Native C / WASI SDK (18 archives + 18 sidecars) | Selected (`release-sdk-publish.yml` reusing source-matched `release-preflight.yml` run) | **Prepared.** Pending source-matched preflight run and primary `v0.12.2` GitHub Release. |
| Swift (`release-apple.yml`), Android (`release-android.yml`), Python / PyPI (`release-python.yml`) | Selected (manual dispatch with `publish=true` after primary Release exists) | **Prepared.** Pending primary `v0.12.2` Release. |
| Flutter / pub.dev (`flutter-v0.12.2` tag -> `release-flutter.yml`) | Selected (push authentication tag after primary Release exists) | **Prepared.** Pending primary `v0.12.2` Release. |
| Typst (`0.7.0`), VSIX, CLI container, Pages, external package managers | Separately scoped / deferred until workspace `v0.12.2` is available | Existing published channels remain the verified references until updated. |

## 0.12.1 publication

On 2026-12-06 (Asia/Shanghai), [PR #563](https://github.com/Latias94/merman/pull/563) and [PR #564](https://github.com/Latias94/merman/pull/564) merged into `main` at `681c45ad7401dd9f8231cd04972dd1a1ed4fc8f1`, tree `b6334519eb6f6ddfa857aba7372b924039a38dbb`. The [workspace tag](https://github.com/Latias94/merman/tree/v0.12.1) identifies that source. [Main CI](https://github.com/Latias94/merman/actions/runs/47586487035) completed successfully on that commit. The immutable [release preflight](https://github.com/Latias94/merman/actions/runs/47586492334), attempt 1, passed 51 jobs. Its evidence artifact `15963953962` (`release-preflight-681c45ad7401dd9f8231cd04972dd1a1ed4fc8f1-attempt-1`) has ZIP SHA-256 `0c1ca4a0153b04afeef6b6d65b826896791860b56379540c22790bd5df5bdffd`.

| Channel | Scope and observed delivery | Publication run |
| --- | --- | --- |
| Independent `fonttide 0.1.0` | Selected as prerequisite for `merman-export 0.12.1`. Bootstrapped as a new crate name on crates.io, confirmed on both crates.io API and sparse index (`b8ab49e74ef4454c...`), and registered with Trusted Publishing on `release-independent-crate.yml` (`environment: crates.io`, config ID `40549`). | Local bootstrap, 2026-12-06 |
| Independent `merman-usvg 0.50.3` | Selected as prerequisite for `merman-export 0.12.1` (`merman_builder` for `DirectPaint`). Published via Trusted Publishing; crates.io API and sparse index agree on `55fc21bcd868e342...`. `merman-resvg 0.50.0`, `merman-krilla 0.8.2`, `merman-krilla-svg 0.8.1`, `roughr-merman 0.12.7`, and `tree-sitter-mermaid 0.3.6` are reused unchanged from crates.io. | [47595549579](https://github.com/Latias94/merman/actions/runs/47595549579), attempt 1 |
| Cargo workspace (44 crates at `0.12.1`) | Selected. Reused immutable preflight `47586492334` and published all 44 coupled workspace crates via Trusted Publishing on attempt 1. Receipt artifact `15965099624` (`crates-io-receipts-681c45ad7401dd9f8231cd04972dd1a1ed4fc8f1-attempt-1`) has ZIP SHA-256 `a12efc7bb9c1dc51cec39b7d8ff14777dd3b9cb841f155f231294702a3a0b1d1`. All 44 workspace crates match across crates.io API and sparse index. | [47595820598](https://github.com/Latias94/merman/actions/runs/47595820598), attempt 1 |
| CLI / standalone LSP | Selected. Created the public [v0.12.1](https://github.com/Latias94/merman/releases/tag/v0.12.1) GitHub Release (`0.12.1 - 2026-12-06`) with 26 release assets (five-target CLI and LSP archives, checksums, shell/PowerShell installers, `sha256.sum`, and `release-verification.json`); total Release count is 89 assets with downstream binding attachments. | [47595820583](https://github.com/Latias94/merman/actions/runs/47595820583), attempt 1 |
| Native C / WASI SDK | Selected. All 18 archives and 18 checksum sidecars (36 assets) were reused from immutable preflight `47586492334` and published to `v0.12.1`. | [47598656940](https://github.com/Latias94/merman/actions/runs/47598656940), attempt 1 |
| Web npm (5 packages) | Selected. All five packages (`@mermanjs/web`, adding the progressive `@mermanjs/web/slim` subpath, `@mermanjs/web-analysis`, `@mermanjs/web-ascii`, `@mermanjs/web-editor`, `@mermanjs/web-render`) serve `0.12.1` under `latest`. Package-group artifact `15966115858` (`8f5e04c3b983b08af3ab8dcafa533c1e0d0ba2a5d87615890d4ec810e6d921c7`) and reconciliation report `15965908627` (`50916791393a45c339b01d9416a46b718e08ff542a5d3ce6e76ccfc80a0251e0`) passed. | [47595876356](https://github.com/Latias94/merman/actions/runs/47595876356), attempt 1 |
| Node npm (9 packages) | Selected. All nine packages (`@mermanjs/node`, `@mermanjs/node-wasm`, and seven native platform packages) serve `0.12.1` under `latest`. Package-group artifact `15964708886` (`00fd3cbb7fcc7e8b6fe6895483b07f9471592cbcaa5929430bb85db539c9868f`) and reconciliation report `15966312293` (`e1d12b9eef68f9e8c0f8e71016db6d86d031742ea20141e408038d57b7ed1a73`) passed. | [47595889301](https://github.com/Latias94/merman/actions/runs/47595889301), attempt 1 |
| Python | Selected. [PyPI](https://pypi.org/project/merman/0.12.1/) and GitHub Release `v0.12.1` each serve all five platform wheels (`manylinux_2_28` x86_64/aarch64, macOS arm64/x86_64, Windows amd64). | [47598660778](https://github.com/Latias94/merman/actions/runs/47598660778), attempt 1 |
| Android | Selected. The AAR, complete local Maven repository for `io.merman:merman-android:0.12.1`, and two `.sha256` sidecars (4 assets) are attached to `v0.12.1`. | [47598664866](https://github.com/Latias94/merman/actions/runs/47598664866), attempt 1 |
| Swift / Apple | Selected. All seven assets (XCFramework, complete local SwiftPM ZIP, thin remote tree ZIP, `Package.swift`, and three `.checksum` files) are attached to `v0.12.1`. | [47598668628](https://github.com/Latias94/merman/actions/runs/47598668628), attempt 1 |
| Flutter | Selected. All eleven native archives are attached to `v0.12.1`, and [pub.dev](https://pub.dev/packages/merman/versions/0.12.1) serves the `0.12.1` facade from immutable authentication tag `flutter-v0.12.1`. | [47598675036](https://github.com/Latias94/merman/actions/runs/47598675036), attempt 1 |
| Standalone grammar GitHub archives | Deferred. [0.3.4](https://github.com/Latias94/merman/releases/tag/tree-sitter-mermaid-v0.3.4) serves the standalone source and WASM archives; Cargo and npm serve `0.3.6`. | |
| Typst (`0.7.0`), VSIX, CLI container, Pages, and external package managers | Deferred. Separately scoped from this publication; existing channels remain the published references until updated. | |

## 0.12.1 preparation

On 2026-12-06 (Asia/Shanghai), stable `0.12.1` is prepared with intended tag date `2026-12-06`. Workspace manifests and locks are projected through `scripts/release-version.py` from `[workspace.package].version = "0.12.1"` with pinned `npm@12.2.2`, and the root changelog and five governed SDK changelogs are stamped `0.12.1 - 2026-12-06`. All public wire/ABI contracts remain unchanged from `0.12.0` (Mermaid `12.4.1`, Theme v2 schema `2`, Options JSON schema `4`, CLI contract `9`, Web transport `12`, Node transport `3`, Native C / Flutter ABI `4`, UniFFI API `8`, Android JNI `2`, and ASCII output schema `4`). [Scenario tiers](../integrations/SCENARIO_TIERS.md) · [Choosing modes](../integrations/CHOOSING_MODES.md)

Carrying forward the published `0.12.0` delivery inventory:

| Delivery surface | Planned `0.12.1` scope | Prerequisite / observed status (2026-12-06) |
| --- | --- | --- |
| Independent `fonttide 0.1.0` | Selected prerequisite for `merman-export 0.12.1` | **Prepared; new crate name (not yet on crates.io).** Bootstrap `fonttide 0.1.0` via maintainer token, confirm crates.io API and sparse index parity, verify isolated registry consumer, and register Trusted Publisher on `release-independent-crate.yml` (`environment: crates.io`) before workspace publication. [Fonttide release procedure](RELEASING.md#fonttide) |
| Independent `merman-usvg 0.50.3` | Selected prerequisite for `merman-export 0.12.1` (`merman_builder` for `DirectPaint`) | **Prepared.** Existing crate (`0.50.2` latest on crates.io, Trusted Publisher already registered on `release-independent-crate.yml`); publish via `release-independent-crate.yml` OIDC before workspace crates. `merman-resvg 0.50.0`, `merman-krilla 0.8.2`, `merman-krilla-svg 0.8.1`, `roughr-merman 0.12.7`, and `tree-sitter-mermaid 0.3.6` are unchanged and reused from crates.io. |
| Cargo workspace (44 coupled crates at `0.12.1`) | Selected | **Prepared.** All 44 crate names already exist on crates.io at `0.12.0` with Trusted Publishers on `release-crates.yml`; publish after `fonttide 0.1.0` and `merman-usvg 0.50.3` are visible on crates.io and `release-preflight.yml` (`scope=release`) passes on merged `main`. |
| CLI and standalone LSP | Selected (`v0.12.1` tag -> `release.yml`) | **Prepared.** Pending immutable `release-preflight.yml` (`scope=release`) pass on final merged `main` SHA. |
| Web npm (5 packages at `0.12.1` under `latest`, adding `@mermanjs/web/slim`) | Selected (`release-web.yml`) | **Prepared.** All 5 package names already exist on npm with `0.12.0`. |
| Node npm (9 packages at `0.12.1` under `latest`) | Selected (`release-node.yml`) | **Prepared.** All 9 package names already exist on npm with `0.12.0`. |
| Native C / WASI SDK (18 archives + 18 sidecars) | Selected (`release-sdk-publish.yml` reusing source-matched `release-preflight.yml` run) | **Prepared.** Pending source-matched preflight run and primary `v0.12.1` GitHub Release. |
| Swift (`release-apple.yml`), Android (`release-android.yml`), Python / PyPI (`release-python.yml`) | Selected (manual dispatch with `publish=true` after primary Release exists) | **Prepared.** Pending primary `v0.12.1` Release. |
| Flutter / pub.dev (`flutter-v0.12.1` tag -> `release-flutter.yml`) | Selected (push authentication tag after primary Release exists) | **Prepared.** Pending primary `v0.12.1` Release. |
| Typst (`0.7.0`), VSIX, CLI container, Pages, external package managers | Separately scoped / deferred until workspace `v0.12.1` is available | Existing published channels remain the verified references until updated. |

## 0.12.0 publication

On 2026-12-04 (Asia/Shanghai), [PR #552](https://github.com/Latias94/merman/pull/552) and [PR #555](https://github.com/Latias94/merman/pull/555) merged into `main` at `ab36d851c68e61ceafd28b2044cfa1accbae4732`, tree `6013c08a882fbe464ae52086b22a8ba85a0a5ba0`. The [workspace tag](https://github.com/Latias94/merman/tree/v0.12.0) identifies that source. [Main CI](https://github.com/Latias94/merman/actions/runs/47300867502) and [GitHub Pages](https://github.com/Latias94/merman/actions/runs/47300867285) completed successfully on that commit. The immutable [release preflight](https://github.com/Latias94/merman/actions/runs/47300966976), attempt 1, passed 56 jobs. Its evidence artifact `15838010719` (`release-preflight-ab36d851c68e61ceafd28b2044cfa1accbae4732-attempt-1`) has ZIP SHA-256 `103e577bf676bcbfc9e423c306e2dc0e943d25efbe04b26a4eb35acb130dc874`.

| Channel | Scope and observed delivery | Publication run |
| --- | --- | --- |
| Independent renderer forks (`merman-usvg 0.50.2`, `merman-krilla 0.8.2`, `merman-resvg 0.50.0`, `merman-krilla-svg 0.8.1`) | Selected as prerequisites for `merman-export 0.12.0`. All four new crate names were bootstrapped in dependency order from an LF-exact checkout, confirmed on both crates.io API and sparse index (`019ed25e21f34be5...`, `966cfdd2911e1761...`, `b9e6effd3ce0c661...`, `318de36ae845f2ec...`), passed a fresh registry consumer build (`--verify-fork-consumer`), and registered Trusted Publishers on `release-independent-crate.yml` (`environment: crates.io`, config IDs `39942`–`39945`). | Local LF bootstrap (`crates_io_release.py`), 2026-12-04 |
| Independent `roughr-merman 0.12.7` | Selected as prerequisite for `merman-render 0.12.0`. Published via Trusted Publishing; crates.io API and sparse index agree on `aaa82288b3f04f6e...`. | [47286202657](https://github.com/Latias94/merman/actions/runs/47286202657), attempt 1 |
| Tree-sitter Mermaid Cargo/npm (`0.3.6`) | Selected as prerequisite for `merman-lsp 0.12.0`. Both registries serve `0.3.6` from immutable tag `tree-sitter-mermaid-v0.3.6` (`e61c3f4c2adf94bde3a2708b0a210b445d482e2b`). Cargo API and sparse index agree on `f3479bf0b6149b66...`; npm serves `@mermanjs/tree-sitter-mermaid@0.3.6` under `latest`. | [47285209920](https://github.com/Latias94/merman/actions/runs/47285209920), attempt 1 |
| Cargo workspace (44 crates at `0.12.0`) | Selected. The 18 new vertical-split crate names and their 10 upstream workspace dependencies (28 crates across topological batches 1–6) were bootstrapped from an LF-exact checkout of `ab36d851c68e61ceafd28b2044cfa1accbae4732`, confirmed on crates.io API and sparse index, and all 18 new crates were registered with `release-crates.yml` Trusted Publishers (`environment: crates.io`). `release-crates.yml` then reused preflight `47300966976`, verified exact `.crate` SHA-256 parity across all 28 bootstrapped crates, and published the remaining 16 existing workspace crates via Trusted Publishing on attempt 1. Receipt artifact `15848868397` (`crates-io-receipts-ab36d851c68e61ceafd28b2044cfa1accbae4732-attempt-1`) has ZIP SHA-256 `4b5b6978c86fbc67232d4ec204c57849977d70c23311852b5586dbf8f89b3f94`. All 44 workspace crates match across crates.io API and sparse index. | Local LF bootstrap (28 crates) + [47348534279](https://github.com/Latias94/merman/actions/runs/47348534279), attempt 1 (16 crates) |
| CLI / standalone LSP | Selected. Created the public [v0.12.0](https://github.com/Latias94/merman/releases/tag/v0.12.0) GitHub Release (`0.12.0 - 2026-12-04`) with 26 release assets (five-target CLI and LSP archives, checksums, shell/PowerShell installers, `sha256.sum`, and `dist-manifest.json`). | [47348533863](https://github.com/Latias94/merman/actions/runs/47348533863), attempt 1 |
| Native C / WASI SDK | Selected. All 18 archives and 18 checksum sidecars (36 assets) were reused from immutable preflight `47300966976` and published to `v0.12.0`. | [47356881131](https://github.com/Latias94/merman/actions/runs/47356881131), attempt 1 |
| Web npm (5 packages) | Selected. All five packages (`@mermanjs/web`, `@mermanjs/web-analysis`, `@mermanjs/web-ascii`, `@mermanjs/web-editor`, `@mermanjs/web-render`) serve `0.12.0` under `latest`. Package-group artifact `15850464686` (`8cece438223e197cd2043f44b305d17bbd52f9af13227f75e4b6d5c4ebd8ce28`) and reconciliation report `15852510447` (`2349e0f9423e3dc33fda4dc62ab3d68934934c095b8414ed292c37f1c5d6766d`) passed. | [47348657028](https://github.com/Latias94/merman/actions/runs/47348657028), attempt 1 |
| Node npm (9 packages) | Selected. All nine packages (`@mermanjs/node`, `@mermanjs/node-wasm`, and seven native platform packages) serve `0.12.0` under `latest`. Attempt 1 paused safely after npm CDN propagation for `@mermanjs/node-linux-arm64-musl@0.12.0` exceeded 12 polls; same-run attempt 2 consumed the preserved package-group artifact `15849723981` (`4fe40e7375e21506b690283c9ec1a98ce321c407bceccff1956c0dc5a5c80241`) and reconciliation report `15851378826`, observed the accepted package, and published the remaining five packages (`reconciliation report 15855015399`, SHA-256 `c8f63384f559f9f39468aa28cf1eed1bd1c9ce9f03d822fe2205e6ef7f39b6de`). | [47348664826](https://github.com/Latias94/merman/actions/runs/47348664826), attempt 2 |
| Python | Selected. [PyPI](https://pypi.org/project/merman/0.12.0/) and GitHub Release `v0.12.0` each serve all five platform wheels (`manylinux_2_28` x86_64/aarch64, macOS arm64/x86_64, Windows amd64). | [47356887891](https://github.com/Latias94/merman/actions/runs/47356887891), attempt 1 |
| Android | Selected. The AAR, complete local Maven repository for `io.merman:merman-android:0.12.0`, and two `.sha256` sidecars (4 assets) are attached to `v0.12.0`. | [47356901993](https://github.com/Latias94/merman/actions/runs/47356901993), attempt 1 |
| Swift / Apple | Selected. All seven assets (XCFramework, complete local SwiftPM ZIP, thin remote tree ZIP, `Package.swift`, and three `.checksum` files) are attached to `v0.12.0`. Attempts 1 and 2 were cancelled before starting due to GitHub-hosted `macos-15` runner queue exhaustion; attempt 3 built, qualified on simulator and controlled HTTPS handoff, and uploaded cleanly. | [47356912860](https://github.com/Latias94/merman/actions/runs/47356912860), attempt 3 |
| Flutter | Selected. All eleven native archives are attached to `v0.12.0`, and [pub.dev](https://pub.dev/packages/merman/versions/0.12.0) serves the `0.12.0` facade from immutable authentication tag `flutter-v0.12.0`. Attempt 1 was cancelled in queue on `macos-15`; attempt 2 built, verified all eleven public native downloads, and published via OIDC. | [47356929920](https://github.com/Latias94/merman/actions/runs/47356929920), attempt 2 |
| Standalone grammar GitHub archives | Deferred. [0.3.4](https://github.com/Latias94/merman/releases/tag/tree-sitter-mermaid-v0.3.4) serves the standalone source and WASM archives. | |
| Typst (`0.7.0`), VSIX, CLI container, and external package managers | Deferred. Separately scoped from this publication; existing channels remain the published references until updated. | |

## 0.12.0 preparation

On 2026-12-04 (Asia/Shanghai), the maintainer selected stable `0.12.0` with intended tag date `2026-12-04`. Workspace manifests and locks are projected through `scripts/release-version.py` from `[workspace.package].version = "0.12.0"` with pinned `npm@12.2.2`, and the root changelog and five governed SDK changelogs are stamped `0.12.0 - 2026-12-04`. The candidate targets Mermaid `12.4.1`, Theme v2 (schema `2`), Options JSON schema `4`, CLI contract `9`, Web transport `12`, Node transport `3`, Native C / Flutter ABI `4`, UniFFI API `8`, Android JNI `2`, and ASCII output schema `4`. [0.11.0 to 0.12.0 upgrade guide](V0110_TO_V0120_UPGRADE_GUIDE.md)

Carrying forward the previously published `0.11.0` delivery inventory:

| Delivery surface | Planned `0.12.0` scope | Prerequisite / observed status (2026-12-04) |
| --- | --- | --- |
| Independent renderer forks (`merman-usvg 0.50.2`, `merman-resvg 0.50.0`, `merman-krilla 0.8.2`, `merman-krilla-svg 0.8.1`) | Selected prerequisite for `merman-export 0.12.0` | **Prepared; new crate names (HTTP 404 on crates.io).** Require initial maintainer-token bootstrap in dependency order (`merman-usvg` & `merman-krilla` -> `merman-resvg` -> `merman-krilla-svg`) and Trusted Publisher registration on `release-independent-crate.yml` before workspace crate publication. |
| Independent `roughr-merman 0.12.7` | Selected prerequisite for `merman-render 0.12.0` | **Prepared.** Existing crate (`0.12.6` latest on crates.io); publish via `release-independent-crate.yml` OIDC before workspace crates. |
| Independent `tree-sitter-mermaid 0.3.6` | Selected prerequisite for `merman-lsp 0.12.0` | **Prepared.** Existing crate/npm package (`0.3.5` latest on crates.io/npm); publish via `release-tree-sitter-mermaid.yml` (`tree-sitter-mermaid-v0.3.6`) before workspace crates. |
| Cargo workspace (44 coupled crates at `0.12.0`) | Selected | **Prepared.** 26 existing crates already have Trusted Publishers on `release-crates.yml`; **18 new vertical-split crate names** (`merman-fs-tx`, `merman-layout-shoal`, `merman-ascii-core`, `merman-core-preprocess`, `merman-icon-fetch`, `merman-core-flow`, `merman-core-graph`, `merman-core-sequence`, `merman-core-structured`, `merman-ascii-graph`, `merman-ascii-sequence`, `merman-ascii-structured`, `merman-render-core`, `merman-render-charts`, `merman-render-flow`, `merman-render-graph`, `merman-render-sequence`, `merman-render-structured`) returned HTTP 404 on crates.io and require initial maintainer-token bootstrap in topological order plus Trusted Publisher registration before `release-crates.yml` OIDC publication. |
| CLI and standalone LSP | Selected (`v0.12.0` tag -> `release.yml`) | **Prepared.** Pending immutable `release-preflight.yml` (`scope=release`) pass on final merged `main` SHA. |
| Web npm (5 packages at `0.12.0` under `latest`) | Selected (`release-web.yml`) | **Prepared.** All 5 package names already exist on npm with `0.11.0`. |
| Node npm (9 packages at `0.12.0` under `latest`) | Selected (`release-node.yml`) | **Prepared.** All 9 package names already exist on npm with `0.11.0`. |
| Native C / WASI SDK (18 archives + 18 sidecars) | Selected (`release-sdk-publish.yml` reusing source-matched `release-preflight.yml` run) | **Prepared.** Pending source-matched preflight run and primary `v0.12.0` GitHub Release. |
| Swift (`release-apple.yml`), Android (`release-android.yml`), Python / PyPI (`release-python.yml`) | Selected (manual dispatch with `publish=true` after primary Release exists) | **Prepared.** Pending primary `v0.12.0` Release. |
| Flutter / pub.dev (`flutter-v0.12.0` tag -> `release-flutter.yml`) | Selected (push authentication tag after primary Release exists) | **Prepared.** Pending primary `v0.12.0` Release. |
| Typst (`0.7.0`), VSIX, CLI container, Pages, external package managers | Separately scoped / deferred until workspace `v0.12.0` is available | Existing `0.11.0` / `0.6.0` channels remain the published references until updated. |

## 0.11.0 publication

On 2026-11-22 (Asia/Shanghai), [PR #336](https://github.com/Latias94/merman/pull/336) fast-forwarded `main` to `2ce0fa4589f13c6c80c4e0be9d3292eedfbc4471`, tree `c54c25facf3e23ecde96ccc97a78248e9f2e6af3`. The [workspace tag](https://github.com/Latias94/merman/tree/v0.11.0) identifies that source. [PR CI](https://github.com/Latias94/merman/actions/runs/44915502818) and [main CI](https://github.com/Latias94/merman/actions/runs/44930670180) each passed 68 jobs. The immutable [release preflight](https://github.com/Latias94/merman/actions/runs/44915499232), attempt 1, passed 54 jobs. Its evidence artifact `14716594924` has ZIP SHA-256 `23cc0684fb7d87e3457c15d5f2cf8f5c68102f162e43bab497e1d49a90a11659`.

| Channel | Scope and observed delivery | Publication run |
| --- | --- | --- |
| Cargo | Selected. All 26 workspace crates at `0.11.0` match the public downloads, API and sparse-index checksums, and Trusted Publishing source. Receipt artifact `14718887360` has ZIP SHA-256 `ebbc9fdd5e755c938594a47c362b9f9b61eadf7560501a0a337a4322b9b7b9fc`. | [44932341909](https://github.com/Latias94/merman/actions/runs/44932341909), attempt 1 |
| CLI / standalone LSP | Selected. All 27 public release assets match the signed manifest and originating workflow attestations. CLI and LSP passed archive execution for all five release targets. The downloaded Windows archives passed a second execution check, including native PNG fonts, a collapsed Swimlane, a 500-node Flowchart, and LSP stdio. | [44932341941](https://github.com/Latias94/merman/actions/runs/44932341941), attempt 1 |
| Web npm | Selected. All five packages serve `0.11.0` under `latest`. Downloaded tarballs, integrities, signatures and provenance match artifact `14721335367` (ZIP SHA-256 `a969fa297f953a07fcb7c6ea3207f60827a79e009027c433618bb770ed89abe7`). The registry-installed Web and Web Render packages mount SVG in Chromium and render in a Worker. | [44936576769](https://github.com/Latias94/merman/actions/runs/44936576769), attempt 1 |
| Node npm | Selected. All nine packages serve `0.11.0` under `latest`. Downloaded tarballs, integrities, signatures and provenance match artifact `14720926803` (ZIP SHA-256 `36f986eee158636b7a91e7901897131c55eb5b3613b6460cd427b074b01c9f66`). The registry-installed Windows N-API and Node-WASM packages returned identical default and static SVGs through the sync and async entry points. | [44936582342](https://github.com/Latias94/merman/actions/runs/44936582342), attempt 1 |
| Tree-sitter Mermaid Cargo/npm | Selected as the LSP prerequisite. Both registries serve `0.3.5` from the matching grammar tag. Cargo API, index and archive agree. npm serves the exact tarball under `latest` with registry signatures and matching provenance. | [44930741411](https://github.com/Latias94/merman/actions/runs/44930741411), attempt 1 |
| Native C / WASI SDK | Selected for backfill. All 18 archives and 18 sidecars were reused from preflight `44915499232`. Public downloads match the sidecars and the signed publisher statement covers all 18 archive digests. The installed WASI Python example passed four tests with the standard reactor. | [44973525550](https://github.com/Latias94/merman/actions/runs/44973525550), attempt 1 |
| Swift | Selected for backfill. The XCFramework, complete local SwiftPM package, thin delivery tree, three sidecars, and remote manifest match the owner's public readback. The local package passed macOS and iOS Simulator consumption, and the thin handoff passed controlled HTTPS qualification. Public Git-URL installation requires a separately hosted delivery repository. | [44973528494](https://github.com/Latias94/merman/actions/runs/44973528494), attempt 1 |
| Android | Selected for backfill. The AAR, complete local Maven repository for `io.merman:merman-android:0.11.0`, and two checksum files are available on the workspace Release. Public bytes and sidecars agree. The owner ran an external Maven app on a 16 KB device. | [44973531262](https://github.com/Latias94/merman/actions/runs/44973531262), attempt 1 |
| Python | Selected for backfill. [PyPI](https://pypi.org/project/merman/0.11.0/) serves five wheels with Trusted Publisher provenance and the same digests as their GitHub downloads. The installed Windows wheel rendered a Flowchart. | [44973534202](https://github.com/Latias94/merman/actions/runs/44973534202), attempt 1 |
| Flutter | Selected for backfill. All eleven native archives are attached to the workspace Release, and pub.dev serves the `0.11.0` facade. The owner verified every public native download and reconciled the exact package after publication. The `flutter-v0.11.0` authentication tag points to the workspace source. | [44973541142](https://github.com/Latias94/merman/actions/runs/44973541142), attempt 1 |
| Standalone grammar GitHub archives | Deferred. [0.3.4](https://github.com/Latias94/merman/releases/tag/tree-sitter-mermaid-v0.3.4) serves the source and WASM archives. | |
| VSIX, Typst, CLI container, Pages, and external package managers | Deferred. Current availability is unverified in this publication. | |

The workspace reuses the independently published [Roughr 0.12.6](https://crates.io/crates/roughr-merman/0.12.6).

## 0.11.0 preparation

On 2026-11-21 (Asia/Shanghai), the maintainer selected `0.11.0`. The candidate uses ASCII report schema `4`, Web transport `11`, Node transport `2`, UniFFI API `8`, and geometry-only layout responses by default in the CLI and Rust facade. Local qualification covers the Windows CLI and Windows x64 Node addon, the native Rust API, and installed browser SDKs. [Published v0.10.0 baseline](https://github.com/Latias94/merman/releases/tag/v0.10.0) · [Consumer migration](../migrations/render-reuse-host-integration.md#refresh-wrappers-and-runtime-artifacts)

The LSP requires the independently prepared Tree-sitter Mermaid `0.3.5` in the Cargo registry before publication. The selected source, intended tag date, and authorized delivery surfaces determine the immutable multi-platform qualification. [Grammar release](TREE_SITTER_MERMAID.md) · [Release preflight](RELEASING.md#release-preflight)

## 0.10.1 candidate evaluation

On 2026-11-21 (Asia/Shanghai), the maintainer selected `0.10.1` for local candidate preparation and comparison with the [published 0.10.0 release](https://github.com/Latias94/merman/releases/tag/v0.10.0). Qualify the Windows CLI, Rust API, Node N-API, and Web SDK on their public render paths. The workspace version projection includes coupled package metadata. Publication scope and tag date await maintainer selection.

Local Windows qualification exercised the CLI archive, the Windows x64 Node package, and all five installed Web packages in Chromium on the main thread and in a Worker. Those observations apply to the superseded evaluation source `0a3a3e8230c585b504895922900c3d13beef6bcb` and its frozen artifacts.

Prepare Tree-sitter Mermaid `0.3.5` through its [independent release owner](TREE_SITTER_MERMAID.md) before publishing the coupled LSP. The Cargo and npm registries still serve `0.3.4` as of 2026-11-21. Reuse `roughr-merman 0.12.6`. The existing [published versions](PREBUILT_PRODUCTS.md#published-versions) remain the installation reference while candidate outputs qualify.

## 0.10.0 preparation

The maintainer selected stable `0.10.0` for repository preparation on 2026-11-11 (Asia/Shanghai). The pending root and five workspace-coupled package changelogs consolidate the final user experience since the previous stable release, with published alpha entries retained. Release-facing examples target the selected version; the [host guide](PREBUILT_PRODUCTS.md#published-versions) still owns verified registry availability.

Workspace manifests and package-manager locks are projected through `release-version.py` from the root Cargo authority. Tree-sitter `0.3.4` is a separately prepared prerequisite for Class syntax and scanner fixes made after published `0.3.3`; Roughr remains `0.12.6`. Independently versioned Typst wrapper `0.6.0` bundles Merman `0.10.0`; published wrapper `0.5.0` retains its Merman `0.9.0` runtime. The maintainer explicitly retains theme catalog/type schemas and preset revisions at version `1` throughout the alpha consolidation.

On 2026-11-11, the maintainer authorized all delivery surfaces and direct preparation pushes to `main`. The intended tag date is `2026-11-12` (Asia/Shanghai), allowing for the complete immutable preflight. Root and five governed package changelogs use that date. The final source/tree, successful `scope=release` run and each publishing owner must be recorded before their corresponding upload; PR CI and documentation preparation do not replace those owners. Historical delivery observations below remain unchanged.

| Delivery surface | Selected publication scope | Existing delivery baseline / prerequisite |
| --- | --- | --- |
| Rust workspace | Selected: all 26 coupled crates at `0.10.0` | Latest workspace prerelease `0.10.0-alpha.2`; verify API and sparse-index receipts for every upload |
| CLI and standalone LSP | Selected: stable `v0.10.0` installers, archives and checksums | Stable Latest `v0.9.3`; the new workspace tag owns the primary Release |
| Native C and WASI SDK | Selected: all 18 qualified archives and 18 checksum sidecars | `0.10.0-alpha.2`; reuse the exact source-matched preflight producer |
| Web npm | Selected: the complete five-member `0.10.0` group under `latest` | Existing names and alpha.2 group; retain unrelated dist-tags |
| Node npm | Selected: the complete nine-member `0.10.0` group under `latest` | Existing names and alpha.2 group, including both Linux ARM64 members |
| Python / PyPI | Selected: all five `0.10.0` wheels and matching GitHub downloads | Five alpha.2 wheels; preserve the native target and glibc floor checks |
| Flutter / pub.dev | Selected: `0.10.0` facade and all eleven native assets | Existing `flutter-v{{version}}` publisher; push the authentication tag only after the primary Release exists |
| CLI container | Selected: GHCR `0.10.0` images for AMD64/ARM64 and their manifest index | The existing container owner verifies the stable Release archives before building; public availability of the new images remains unverified |
| GitHub setup Action | Selected: source action from the immutable workspace tag | No separate registry upload |
| Apple | Selected: complete local SwiftPM, XCFramework and all seven owner assets | Existing alpha.2 local package; separately track public Git-URL package setup |
| Android | Selected: AAR and complete local Maven repository at `io.merman:merman-android:0.10.0` | Existing alpha.2 assets; Central namespace/signing/submission remain separate prerequisites |
| Tree-sitter Mermaid | Selected: `0.3.4` Cargo/npm and standalone GitHub source/WASM release | Published `0.3.3`; registry visibility must precede the coupled LSP upload |
| Roughr | Reuse published `roughr-merman 0.12.6`; no implementation delta or new upload | Exact version is already non-yanked in the official registry |
| Typst Universe | Selected again on 2026-11-12 after measured reductions, theme documentation and minimum/current consumer checks; existing [PR #6378](https://github.com/typst/packages/pull/6378) updated and reopened | Published wrapper `0.5.0` remains available with Merman `0.9.0`; `0.6.0` awaits upstream acceptance |
| VS Code | Selected: source-matched platform VSIX packaging; Marketplace delivery requested | Marketplace credentials and a publishing owner must exist before claiming installation availability |
| Pages and external package managers | Selected: reviewed Pages deployment and updates through each existing upstream owner | Verify current Homebrew/Scoop/WinGet/Conda-forge/Nixpkgs versions, existing PRs and contribution rules before writing |
| Arch / AUR | Requested; public package/publisher setup has not been established | The public AUR lookup returned no `merman-cli` package; the source recipe remains `0.9.0` |
| Public remote SwiftPM and Maven Central | Requested; pending verification of delivery repository, namespace and protected credentials | Local SwiftPM/Maven assets do not establish these independent public repository channels; availability has not been verified for `0.10.0` |

The 2026-11-11 registry prerequisite observation found all 26 target Cargo versions absent and all 26 preceding alpha.2 versions non-yanked with matching API/sparse-index checksums. All 14 Web/Node npm names already exist with alpha.2 integrity and attestation metadata; no first-name bootstrap is needed. The `npm` environment exists without a reviewer hold; the actual trusted exchange remains part of publication.

The requested public remote SwiftPM channel has no established delivery repository. Maven Central has no configured `maven-central` environment or verified namespace/signing configuration; `io.merman` metadata is not publicly available, and the existing owner prepares bundles without a Portal uploader. Marketplace/Open VSX has no configured publishing job or credential and no verified public version. These setup boundaries do not block the existing Apple, Android, or VSIX artifact owners.

External observations on 2026-11-11: Homebrew, Scoop, and Conda-forge serve `0.9.3`; follow their existing update bots after the stable Release is available. Initial WinGet [PR #447353](https://github.com/microsoft/winget-pkgs/pull/447353) and Nixpkgs [PR #570822](https://github.com/NixOS/nixpkgs/pull/570822) remain open at `0.9.3`, with no corresponding upstream catalog package yet. Update those existing submissions rather than opening duplicates. Homebrew manual contributions and Nixpkgs submissions require the maintainer's personal review under their current AI contribution policies; prepare any concrete patch before that review.

### Qualification and independent delivery

The first frozen candidate was `99d1d589f9682ef1c159d5e00865f20ae1a6a275`, tree `837dff0a4d9c8bb1b1ad9c511be519f1e4839d04`. Its [release preflight 43042051855](https://github.com/Latias94/merman/actions/runs/43042051855) and [main CI 43042052129](https://github.com/Latias94/merman/actions/runs/43042052129) encountered repeated Ubuntu archive DNS failures before the affected checks could run. The CI transport repair preserves Ubuntu signing keys, package recipes and all test gates, and selects a separately hosted mirror. The workspace release must qualify the resulting new source; the earlier run does not qualify it. No `v0.10.0` or `flutter-v0.10.0` tag has been created at this stage.

The subsequent [preflight 43056702928](https://github.com/Latias94/merman/actions/runs/43056702928)
passed 50 jobs at `91531bd081b1347a0bce3c297957a9389481c99d`. Its Apple package step
correctly refused an output directory restored from the Cargo target cache. Apple preflight and
publication now keep packages, consumer qualification and cleanup receipts under `RUNNER_TEMP`.
The workflow repair also updates the cleanup behavior test and covers both publication owners.
The subsequent complete [release preflight 43128985617](https://github.com/Latias94/merman/actions/runs/43128985617)
passed at `e0e75bcab2fa8e39dd7a09465b7f2e035eda82ef`, tree
`2f114f04e6cdd3a7262ec67de04b13cccf32ba14`. The immutable `v0.10.0` and
`flutter-v0.10.0` tags retain that source; later documentation and publication-observation
repairs do not change accepted artifacts. Both the [release-source CI](https://github.com/Latias94/merman/actions/runs/43128958148)
and [documentation follow-up CI](https://github.com/Latias94/merman/actions/runs/43157839001)
completed successfully.

| Independent surface | Observed result | Owner / source |
| --- | --- | --- |
| Grammar `0.3.4` | Available on Cargo/npm and the standalone GitHub Release. Cargo API, sparse index and public archive agree; Trusted Publishing identifies the exact source and run. npm `latest`, integrity, original tarball, signatures and attestations agree. All six GitHub assets match the producer bytes and their source/workflow-bound attestations. | [43042149229](https://github.com/Latias94/merman/actions/runs/43042149229), attempt 1; immutable `tree-sitter-mermaid-v0.3.4` at `99d1d589f9682ef1c159d5e00865f20ae1a6a275`; published 2026-11-11 |
| Typst `0.6.0` | Submitted again. [PR #6378](https://github.com/typst/packages/pull/6378) was initially closed pending size work, then updated and reopened on 2026-11-12. The full-feature WASM is now 12,745,347 bytes, down from 13,251,634 in the first submission; published `0.5.0` is 8,822,440 bytes. The existing package builder, unchanged budgets, interpreter and shared theme vectors pass. Typst `0.15.0` and `0.15.1` each compile 25 fixtures and verify 13 expected diagnostics. The 61-file package includes the revised README and local gallery assets, with `examples/**` still excluded from downloads. Upstream packaging Test passes; acceptance remains pending. The registry returned HTTP 404 for `0.6.0` immediately before resubmission. | Runtime code `2bdb8e270c37a1d4b6011b7d38cf4f0964ec6f80`; producer source `2297416a021e769f03a2b0b9972b61b291268711` and README-link refresh `9cdf56c7f` in [Merman #306](https://github.com/Latias94/merman/pull/306); submitted package commit `8cbafb29374b08bbde26c9effa42e405e8974c46` |
| Pages | Available from the successful exact-source deployment. A public browser showed runtime `0.10.0`, build `91531bd08` and a rendered diagram. | [43056701858](https://github.com/Latias94/merman/actions/runs/43056701858); source `91531bd081b1347a0bce3c297957a9389481c99d` |
| Nixpkgs preparation | Real Nix prefetch, three-platform evaluation and native builds/installed SVG/PNG/JPEG/PDF checks passed on both Linux systems and ARM64 Darwin. The required personal review remains pending; the existing external PR is unchanged. This proof does not qualify a different source archive. | [43056896455](https://github.com/Latias94/merman/actions/runs/43056896455); candidate source `91531bd081b1347a0bce3c297957a9389481c99d` |

### Workspace publication observations — 2026-11-12

| Surface | Verified delivery | Owner / source |
| --- | --- | --- |
| Flutter `0.10.0` | pub.dev serves the exact frozen facade: all file paths, executable bits, sizes and bytes match the original producer, and the archive SHA-256 is `77ffc13a42cff6253fda3139babeb7b76c1281bed5272bb6ab7b5f420614bd45`. The owning publisher verified all eleven manifest-pinned public native downloads before OIDC. | [43156695050](https://github.com/Latias94/merman/actions/runs/43156695050), successful attempt 2; facade and native source `e0e75bcab2fa8e39dd7a09465b7f2e035eda82ef` |

Flutter's first attempt uploaded successfully at `2026-11-12T06:01:30Z`, then queried the
package index before the version became visible. The server explicitly allowed up to ten
minutes for propagation. After exact public reconciliation against the original producing
artifact, only the original failed publication job was rerun. Its pre-upload check observed
the accepted package, skipped credentials and upload, and its final comparison passed. This
was observation recovery; neither package bytes nor release tags changed.

## Earlier publication records

Dated publication snapshots and preparation ledgers for `0.10.0-alpha.2` and earlier releases
(`0.10.0-alpha.1`, `0.9.x`, `0.8.0`, `0.8.0-alpha.*`, Typst `0.4.0`, and the pre-alpha.3 evidence
snapshot) are retained in immutable Git history at tag
[`v0.11.0`](https://github.com/Latias94/merman/blob/v0.11.0/docs/release/PUBLISH_ORDER.md).

## Typst Package Surface

The Typst wrapper is an independent publication surface. `@preview/merman:0.3.0` was published to Typst Universe on 2026-09-01 from the Merman `0.8.0-alpha.6` source line and Typst compiler `0.15.0`. It is not published by crates.io: `merman-typst-plugin@0.8.0-alpha.6` is the Cargo transport crate, while `@preview/merman:0.3.0` is the user-facing Typst package containing the frozen wrapper, size-optimized WASM artifact, and third-party legal materials. Build provenance remains in the private artifact directory and is not part of the registry package.

Version `0.3.0` is the first Typst package rebuilt after the text-measurement closure reduction. ICU4X collation data and generated font-metric tables are no longer linked into the production artifact; the plugin keeps deterministic measurement and retains the existing Typst plugin ABI `2` exports. Relative to the prior `0.2.0` development candidate, the package version changes because the shipped implementation closure and size characteristics are materially different; this rebuild itself does not change the ABI 2 transport protocol.

The selected `0.6.0` wrapper bundles Merman `0.10.0`, Typst plugin ABI `3`, Options `3`, and
the closed `theme_operation_json` dispatcher. Theme schemas and preset revisions remain `1`.
These additions are absent from published ABI 2 package `0.5.0`, which bundles Merman `0.9.0`,
and the frozen `0.3.0`/`0.4.0` registry artifacts. The `0.6.0` submission and registry availability
must be verified independently of the workspace Cargo release.

For a future Typst submission, bind the package to the reviewed 40-character source SHA.
Run `verify-typst-profile-constants` and the `typst-wasm` dependency-closure check. Enable xtask's
`wasm-host` feature for `build-typst-package --profile publish`, supplying
`--budget-file docs/release/WASM_SIZE_BUDGETS.json`, and for the full `typst-package-smoke` run.
[Release preflight recipes](RELEASING.md#release-preflight)

Inspect the private artifact manifest under `target/typst-wasm-artifacts/` together with `LICENSE`, `THIRD_PARTY_NOTICES.md`, and `THIRD_PARTY_LICENSES/` in the staged package. The provenance manifest is a preflight input, not a runtime package file. Before a future submission, finish and inspect the package README with final import and usage examples. After acceptance, query the registry for the exact package and update this release record with observed publication evidence.

## Publish Order

Cargo rewrites workspace path dependencies to registry dependencies when packaging. A dependent
crate's `cargo package` or `cargo publish --dry-run` therefore requires the matching dependency
versions to exist on crates.io. Before they are available, use the registry-independent checks in
the [release preflight](RELEASING.md#release-preflight); local dry runs cover only the
registry-satisfiable batches.

Cargo metadata is the publish-order authority. Inspect the current dependency-safe projection with:

```bash
python3 tools/publish.py --list-crates-io-packages
```

The helper selects crates.io-publishable `workspace_members`, excludes names listed in
`workspace.metadata.merman-release.independent-packages`, and follows coupled workspace path
dependencies, including optional, target-specific, renamed, build, and development dependencies.
Versioned development dependencies remain in Cargo's packaged manifests, so their coupled
packages must pass the registry visibility barrier before a consumer's batch is prepared. Private
path-only development fixtures remain outside the release graph. Normal/build dependencies on
private workspace members and coupled dependency cycles are rejected before publication. The resulting
graph is topologically sorted; these release-order edges do not change production dependencies.
Independent package dependencies are treated as external registry inputs and are verified by their
dedicated workflows. Only crates within the same coupled batch use lexical ordering. The local
publish flow, release preflight, and release workflow consume this same projection; Markdown is
not parsed as a release-order database.

The `merman-doc` implementation crate joined the coupled graph in `0.8.0-alpha.7`, bringing it to 21 packages. `merman-unicode-linebreak` joined in `0.9.0`, bringing it to 22; Cargo metadata places it in the first batch before `merman-render`. Both `merman-cli` and `merman-rustdoc` depend on `merman-doc`, so metadata also places that crate before either consumer without a separate workflow or a hand-maintained package list. Future releases must continue to verify the derived graph and each generated `.crate` through the release preflight and per-batch publication dry runs.

`roughr-merman` is versioned separately; `0.12.4` is the published prerequisite for workspace 0.9.0. The workflow reads each crate's own package version, so it can skip already-published crates while still keeping one dependency-ordered list.

`tree-sitter-mermaid` is a separately packaged language distribution; `0.3.0` is published on crates.io, npm, and its own GitHub Release. It was published before the Merman `0.8.0` LSP package that requires it. Its Cargo package is
`tree-sitter-mermaid`; its npm package is `@mermanjs/tree-sitter-mermaid`. Use
`release-tree-sitter-mermaid.yml`, not the generic independent-crate workflow. It builds native Node
prebuilds, verifies the root language WASM, installs the exact npm/Cargo/C candidate, stages a
grammar-subdirectory source archive and checksums, and publishes registry packages only when the
matching immutable `tree-sitter-mermaid-vX.Y.Z` tag passes the protected crates.io and npm
environments. GitHub Release publication is a separate explicit workflow input.
Because `merman-lsp` now consumes this crate for syntax highlighting, the exact Cargo version must
exist on crates.io before publishing a dependent workspace release. The scoped npm package is
independent of the workspace crates and supplies browser consumers with the same grammar WASM and
queries.

The historical `0.1.0` npm package was bootstrapped manually from attested run `32114670734` with the
maintainer's 2FA-protected credential. Its registry tarball SHA-256 is
`a4e54b9caee7940cfbcffbe2b97d6edf04d8979b3eafe75fc0bba7804d04b23b`; it does not carry npm
provenance. Trusted Publishing is configured for later versions through
`release-tree-sitter-mermaid.yml` and the `npm` environment. The crates.io package was accepted by
run `32117231294` and has checksum
`34921c596d2732a74eb6489f1148df732163f0c4fd20737547396f40a588b559`. That run reported a false
failure because crates.io rejected curl's default User-Agent during post-publish download; direct
registry verification confirmed the published bytes. Do not rerun it to create a GitHub Release:
the independent native prebuild outputs differ across runs, so the later run's npm candidate is not
byte-identical to the bootstrapped artifact.

## Binding Release Chain

The binding-specific chain is:

```text
merman-analysis
  -> merman-editor-core
  -> merman-lsp
tree-sitter-mermaid
  -> merman-lsp

merman-render
  -> merman-export
  -> merman
  -> merman-bindings-core
  -> merman-ffi
  -> merman-uniffi
  -> merman-wasm
```

This is why `merman-ffi` cannot fully package-verify until `merman-bindings-core` is published, and
`merman-bindings-core` cannot fully package-verify until a newer `merman-render` with `math`
is available on crates.io. `merman-wasm` comes last because it combines the browser wasm-bindgen
transport with the released binding core, renderer, ASCII, and editor-capable crates.

## Browser Package Group

The npm browser SDK is not a single Cargo publication and is intentionally outside the crates.io
topological order. After the selected source revision has passed release preflight, run
`release-web.yml` for the admitted package group: `@mermanjs/web`, `@mermanjs/web-analysis`,
`@mermanjs/web-editor`, `@mermanjs/web-ascii`, and `@mermanjs/web-render`. The workflow preflights
all existing versions and tags, then publishes missing exact versions directly under the requested
final tag in manifest order, with `@mermanjs/web` last. A retry skips matching published members.

The five existing Web packages have Trusted Publishing configured. If a future surface adds a new package name, follow the [npm bootstrap and recovery procedure](RELEASING.md#required-credentials) using its exact verified artifact. Do not rebuild a package group after a bootstrap or uncertain upload; a recovery run must consume the original artifact and retain its publication history.

## Node npm Package Group

The experimental Node packages are one lockstep npm group: the native loader and five platform
packages (`@mermanjs/node`, `@mermanjs/node-darwin-arm64`, `@mermanjs/node-darwin-x64`,
`@mermanjs/node-linux-x64-gnu`, `@mermanjs/node-linux-x64-musl`, and
`@mermanjs/node-win32-x64-msvc`) plus the explicit Node-targeted WASM package
`@mermanjs/node-wasm`. Run `release-node.yml` against a reviewed immutable source commit after
the matching preflight succeeds. It builds and installs every native target and the WASM target,
preflights existing registry integrity and tags, then publishes missing exact versions directly
under the requested final tag in platform-first order, with the WASM package before the root
loader.

The first version of each npm package cannot use npm Trusted Publishing before the package exists.
For that one bootstrap, dispatch `release-node.yml` with `publish_to_npm=false` against the reviewed
immutable source and record its workflow run id. For alpha.6, run `33869785698` produced artifact
`9936094987` with Node `24.13.1`; its five platform tarballs, WASM tarball, and loader were manually
published under `alpha` after exact artifact verification. All seven registry integrities and tags
match that artifact, a fresh registry install/render smoke passed, and Trusted Publishing is now
configured for all seven package names. The immutable manual bootstrap has no npm provenance;
Trusted Publishing cannot add an attestation to an existing tarball. Alpha.7 subsequently published through Trusted Publishing, as recorded in its snapshot above. For a future publication, dispatch `release-node.yml` with `publish_to_npm=true` against the selected immutable source. Follow [Releasing](RELEASING.md#registry-propagation-and-recovery) for same-run retries or explicit `recovery_run_id` recovery; both preserve the original package-group bytes and attempt history. Do not keep an npm token in GitHub Actions.

The immutable `@mermanjs/node@0.8.0-alpha.5` loader tarball was packed before its package-local
changelog heading was dated, so the registry copy contains an `Unreleased` heading. This is a
documentation-only bootstrap defect in that immutable version; later packages carry their own dated changelogs.

The immutable `@mermanjs/node@0.8.0-alpha.6` loader tarball was packed before post-publication
documentation reconciliation, so its embedded README and changelog retain prepared-candidate
wording. This documentation-only bootstrap defect was corrected in the alpha.7 package documentation; the accepted alpha.6 registry bytes remain unchanged.

## Pre-Publish Gates

Before publishing, run focused checks:

```bash
python3 tools/publish.py --list-crates-io-packages
cargo semver-checks check-release -p roughr-merman --color always
cargo check -p merman-ffi
cargo check -p merman-uniffi
cargo check -p merman-wasm
cargo nextest run -p merman-bindings-core -p merman-ffi -p merman-uniffi -p merman-wasm
```

The `roughr-merman` check uses the latest published compatible registry version as its baseline.
For later `0.12.x` patches, `0.12.3` is the established compatibility floor; the release workflows
pin `cargo-semver-checks` so the result does not depend on a maintainer's local tool version.

For crates.io packaging, prefer publish dry-runs once registry dependencies are available. The
release workflow packages every member of a topological batch first and records the exact `.crate`
digest. It then requires all missing members in that batch to pass this gate before the first real
publish attempt, so it also covers `merman-bindings-core`, `merman-ffi`, `merman-uniffi`, and
`merman-wasm`.

```bash
cargo publish -p merman-render --locked --dry-run --registry crates-io
cargo publish -p merman-export --locked --dry-run --registry crates-io
cargo publish -p merman-bindings-core --locked --dry-run --registry crates-io
cargo publish -p merman-ffi --locked --dry-run --registry crates-io
cargo publish -p merman-uniffi --locked --dry-run --registry crates-io
cargo publish -p merman-wasm --locked --dry-run --registry crates-io
```

Before upstream crates for the same release are visible in crates.io, keep using `cargo package
--list` only as a file-list check. It does not replace publish dry-run verification.

The credentialed workflow writes `batch-NNN-prepared.json` before each batch and
`batch-NNN-result.json` after registry reconciliation. Both conform to
`distribution/crates-io/receipt-schema-v1.json` and bind the source commit/tree, Cargo and Rust
toolchains, publish graph, manifest bytes, `.crate` bytes, and observed registry checksum. A batch
result of `pending_recovery` or `mismatch` blocks every dependent batch. Recovery re-packages the
same source and skips only exact checksum matches. A rerun consumes the prior attempt artifact; a
new manual recovery uses the same immutable release tag and supplies its prior workflow id through
`recovery_run_id`. Source, tree,
toolchain, publish plan, manifest, and `.crate` identity must all agree before recovery continues,
and the publisher never yanks automatically.

## Publish Guardrail

Do not run `cargo publish` as part of an implementation lane unless the release operator explicitly
requests it. `tools/publish.py` computes the current order, and `release-crates.yml` is the normal
caller of `scripts/crates_io_release.py publish-receipted`. Do not invoke that command locally merely
to test it; focused unit tests own response-loss, checksum-mismatch, and partial-recovery behavior.
