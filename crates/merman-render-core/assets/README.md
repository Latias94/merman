# Merman Render Core Assets

`katex_flowchart_probe.cjs` is loaded by renderer unit tests that compare math label measurement
against the reference Mermaid runtime. It is not embedded in production renderer binaries.

Browser-backed Rust probe tests in `src/math.rs` are `#[ignore]`d by default and require explicit
opt-in (`MERMAN_RUN_BROWSER_PROBES=1` together with `--ignored`). The probe script launches only
Puppeteer's bundled browser or an explicit `PUPPETEER_EXECUTABLE_PATH`, and never falls back to
system desktop browsers (Chrome / Edge) unless `MERMAN_ALLOW_SYSTEM_BROWSER=1` is explicitly set.
