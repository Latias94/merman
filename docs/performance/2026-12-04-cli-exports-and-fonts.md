# CLI exports and font discovery benchmark — 2026-12-04

Same-host Apple M4 Pro comparison of released `merman-cli v0.11.0` (official `aarch64-apple-darwin` release archive), current `merman-cli` (`dist` profile, `cli-release` features, including on-demand platform discovery for deterministic system painting), and headless Chromium `mmdc 12.2.0` across fresh single-diagram CLI exports in PNG and SVG. [Measurement receipt](2026-12-04-cli-exports-and-fonts.json) | [CLI font guide](../../crates/merman-cli/README.md#explicit-fonts)

## Environment and method

- **Host:** Apple M4 Pro (`arm64`), macOS `27.2.1` (`26B131`), full system font library
- **Binaries:**
  - `merman-cli v0.11.0`: official release archive `merman-cli-aarch64-apple-darwin.tar.xz` (`sha256: 157ad8942b75...`; defaults to `bounded` system font discovery on macOS and Linux)
  - `merman-cli` current: built with `--locked --profile dist --no-default-features --features <cli-release>` (`sha256: 8c616adf5135...`; defaults to `platform` Core Text discovery on macOS, including retained deterministic painting fonts)
  - `mmdc`: `@mermaid-js/mermaid-cli 12.2.0` with `chrome-headless-shell`
- **Workloads:** frozen official CLI examples from `tools/bench/bench.py plan`:
  - `family-flowchart` (`basic-flowchart`, Latin Flowchart)
  - `family-sequence` (`sequence-interaction`, Latin Sequence)
  - `outlined-svg-cjk` (`flowchart-cjk-approval`, mixed Latin and CJK Flowchart)
- **Schedule:** one fresh child CLI process per diagram; 2 untimed warmups per mode followed by 9 alternating rounds with rotating mode order. Wall latency uses monotonic `perf_counter_ns()`; peak RSS comes from `wait4` (`ru_maxrss`); every output is verified for PNG `IHDR`/`IEND` or SVG labels and SHA-256 repeatability across all 9 rounds.

## PNG exports (fresh CLI process per diagram)

Medians in milliseconds (`p25-p75` interquartile range) and median peak RSS in MiB.

| Scenario | `0.11.0` default (`bounded` + native) | `0.11.0` `--font-measurement deterministic` | Current `--font-system bounded` (control) | Current default (`platform` + native) | Current `--font-measurement deterministic` | `mmdc 12.2.0` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Flowchart -> PNG (`family-flowchart`) | `397.27 ms` (`396.56-399.09`) / `458.8 MiB` | `45.68 ms` (`44.45-48.73`) / `27.2 MiB` | `391.17 ms` (`390.92-393.75`) / `456.1 MiB` | **`23.84 ms`** (`23.45-24.89`) / `30.6 MiB` | **`23.68 ms`** (`23.11-23.72`) / `30.4 MiB` | `572.52 ms` (`564.04-588.43`) / `173.8 MiB` |
| Sequence -> PNG (`family-sequence`) | `406.69 ms` (`404.46-408.11`) / `453.8 MiB` | `42.89 ms` (`42.17-43.65`) / `23.4 MiB` | `400.47 ms` (`390.38-407.63`) / `451.5 MiB` | **`22.05 ms`** (`21.89-22.18`) / `27.6 MiB` | **`21.57 ms`** (`20.73-21.76`) / `26.4 MiB` | `419.90 ms` (`417.03-424.96`) / `130.2 MiB` |
| CJK Flowchart -> PNG (`outlined-svg-cjk`) | Budget limit (`412.30 ms`, `450.8 MiB`, `0/9`) | `63.11 ms` (`61.47-67.01`) / `33.6 MiB` | `470.35 ms` (`469.26-474.93`) / `455.7 MiB` | **`68.46 ms`** (`68.23-70.00`) / `62.7 MiB` | **`65.73 ms`** (`65.32-66.44`) / `62.3 MiB` | `607.48 ms` (`601.85-616.53`) / `189.0 MiB` |

Key observations:

- **Why `0.11.0` default PNG on macOS was nearly as slow as `mmdc`:** In `0.11.0`, official macOS and Linux archives still defaulted to `bounded` directory discovery, which scanned and hashed candidate system font files on every fresh CLI run (`397-407 ms` and `454-459 MiB` RSS on Latin diagrams, and hitting `native_font_resources` budget failure on CJK). Users previously had to opt into `--font-measurement deterministic` (`42.9-45.7 ms`) to avoid the directory scan at the cost of approximate layout metrics.
- **On-demand Core Text (`platform`) closes the entire gap:** Current default PNG drops from `397.27 ms` (`458.8 MiB`) to **`23.84 ms`** (`30.6 MiB`) on Flowchart (`16.7x` faster, `15.0x` lower RSS) and from `406.69 ms` (`453.8 MiB`) to **`22.05 ms`** (`27.6 MiB`) on Sequence (`18.4x` faster, `16.4x` lower RSS) — nearly **2x faster than `0.11.0 --font-measurement deterministic`** while keeping native text measurement enabled. On `family-flowchart` (`360 x 418`, `6,821 B`), current `platform` and current `bounded` produced **byte-identical PNGs** (`sha256: a14d906795c8...`); on `family-sequence` (`450 x 269`, `6,094 B`), `0.11.0 bounded`, current `bounded`, and current `platform` all produced **byte-identical PNGs** (`sha256: 45faedf4acc9...`).
- **CJK native PNG recovery:** `0.11.0` default (`bounded`) failed `0/9` with `resource limit native_font_resources exceeded` (`23.5 MB > 11.6 MB`). Current `bounded` completes after raising the bounded `cmap` ceiling (`470.35 ms`, `455.7 MiB`), while current default `platform` finishes in **`68.46 ms`** (`62.7 MiB`, `1744 x 436` PNG; `mmdc` rendered at a smaller default `784 x 196` viewport in `607.48 ms`).
- **Deterministic PNG painting also uses on-demand OS fonts:** Because `merman-export`'s retained system font cache now prefers `load_platform` when `experimental-system-font-query` is enabled (falling back to `bounded` only when the platform service is unavailable), `--font-measurement deterministic` PNG exports complete in **`21.57-23.68 ms`** (`26.4-30.4 MiB`) on Latin diagrams and **`65.73 ms`** (`62.3 MiB`) on CJK, leaving native font measurement with under **`0.5 ms`** net overhead on Latin PNG exports.

## SVG exports (fresh CLI process per diagram)

Ordinary SVG defaults to `--font-measurement deterministic` (zero system font discovery). Passing `--font-measurement native` measures labels with OS fonts (`bounded` in `0.11.0`, `platform` Core Text in current); `--svg-outlines` converts glyphs into font-independent vector `<path>` outlines using the same `platform` font path.

| Scenario | `0.11.0` default (`deterministic`) | `0.11.0` `--font-measurement native` (`bounded`) | Current default (`deterministic`) | Current `--font-measurement native` (`platform`) | Current `--svg-outlines` (`platform`) | `mmdc 12.2.0` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Flowchart -> SVG (`family-flowchart`) | `13.36 ms` / `20.9 MiB` | `390.87 ms` / `454.0 MiB` | **`11.58 ms`** / `18.4 MiB` | `17.02 ms` / `27.0 MiB` | `19.74 ms` / `28.8 MiB` (`14,480 B`) | `537.29 ms` / `181.5 MiB` (`199,515 B`) |
| Sequence -> SVG (`family-sequence`) | `12.91 ms` / `17.7 MiB` | `399.60 ms` / `450.8 MiB` | **`11.67 ms`** / `15.2 MiB` | `17.94 ms` / `24.9 MiB` | `18.68 ms` / `26.3 MiB` (`8,849 B`) | `387.95 ms` / `139.3 MiB` (`189,946 B`) |
| CJK Flowchart -> SVG (`outlined-svg-cjk`) | `13.87 ms` / `22.7 MiB` | Budget limit (`407.72 ms`, `450.7 MiB`, `0/9`) | **`12.78 ms`** / `19.9 MiB` | `30.14 ms` / `57.0 MiB` | `35.84 ms` / `58.6 MiB` (`105,660 B`) | `565.94 ms` / `191.2 MiB` (`34,684 B`) |

- Deterministic SVG improved from `12.91-13.87 ms` to **`11.58-12.78 ms`** (`33x-46x` faster than `mmdc`), with `family-flowchart` byte-identical (`33,280 B`) between `0.11.0` and current.
- Native-measured SVG dropped from `390.87-399.60 ms` (`451-454 MiB`) and CJK budget failure down to **`17.02-17.94 ms`** (`25-27 MiB`) on Latin and **`30.14 ms`** (`57.0 MiB`) on CJK (`22x-23x` faster than `0.11.0` native SVG).
- Outlined SVG (`--svg-outlines`) finishes in **`18.68-19.74 ms`** on Latin (`8.8-14.5 KB`, zero `<text>` tags) and **`35.84 ms`** on CJK (`105.7 KB`), removing viewer font dependencies while remaining `16x-27x` faster than `mmdc`.

## Earlier platform references

- **Windows x64 (`0.11.0` DirectWrite vs. `mmdc 12.2.0`):** See the [2026-11-23 Windows x64 report](reports/2026-11-23-windows-x64.md#command-line-exports) (`77.77 ms` Flowchart SVG, `99.97 ms` Flowchart PNG vs. `2,347.97 ms` and `2,457.30 ms` for `mmdc`).
- **Linux Fontconfig file-access checkpoint:** See the [2026-11-22 platform font query report](platform_font_query_2026-11-22.md#linux-file-access) (`2` opened font files instead of `9` on Ubuntu 22.04 ARM64, `10.6 ms` fresh CLI PNG).
