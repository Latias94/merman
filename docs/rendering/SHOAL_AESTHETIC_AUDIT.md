# Shoal aesthetic audit

Use the stress matrix to measure a Shoal renderer revision and collect SVG audit findings in both
font measurement modes. Run it with Python 3.11 or later and a native `merman-cli` executable that
supports Shoal, SVG output, and native font measurement. The optional visual checks also require PNG
output.

## Run the matrix

Build the release executable from the revision you want to audit. Give each run a fresh output
directory under ignored `target/` or outside the repository.

```sh
cargo build --locked --release -p merman-cli --features layout-shoal
python3 -B tools/audit/run_shoal_stress_matrix.py \
  --cli target/release/merman-cli \
  --out-dir target/shoal-audit/current \
  --png
```

Omit `--png` for an SVG-only run. Repeat `--case` to focus on specific IDs, for example
`--case S61 --case S88`. Each selected case still runs both SVG font modes. `--timeout` changes the
per-render timeout in seconds.

The manifest owns the case IDs, inputs, theme and viewport arguments, budget witnesses, and visual
sample. It covers `S41`–`S98` with the `S49`, `S65`, and `S80` variants, the `R1`–`R5` reproductions
with their variants, and the `c4_8b_64c` budget witness. Cases with byte-identical source share a file
and keep their own options. The three custom theme documents live in the corpus beside the diagrams.
[Corpus manifest](../../fixtures/_verification/shoal-stress/manifest.json)

## Read the report

| Output | Contents |
| --- | --- |
| `svg/deterministic/` | SVGs laid out with explicit deterministic measurement |
| `svg/native/` | SVGs laid out with native measurement and system fonts enabled |
| `constrained/` | Both font modes for `S64`, `S88`, and `c4_8b_64c` under the default constrained profile |
| `png-2x/` | Optional native PNG visual sample rendered directly from Mermaid at `--scale 2` |
| `report.json` | Renderer identity, exact commands, per-row diagnostics and artifact metadata, and audit findings and coverage |

The regular SVG lanes use `trusted-native`. The additional constrained lanes keep the default
layout work ceiling of 125,000 and can fail independently of a case's regular SVGs. The report keeps
the CLI's rejection text, including the limit identifier and the first rejected work total. For a
successful constrained run, compare its SVG hash with the corresponding regular SVG hash if you
need to check that both profiles produced the same result.

Use the same auditor revision when comparing baseline and candidate renderers. Compare findings by
case ID, font mode, and rule. `summary.svg` rolls up rule counts and coverage for each font mode.
Each audited row in `results` retains the auditor's issues and the reasons for coverage gaps. Keep
the host font environment consistent for native comparisons. The report preserves system font
diagnostics and records view boxes and PNG pixel dimensions. The PNG commands use bounded raster
ceilings and apply `--scale 2` to the size produced by the layout options. Review the PNGs visually
for defects that require inspecting the rendered image.

Coverage is `measured` when all applicable checks could run, `partial` when some could run, and
`unmeasured` when all applicable checks were skipped. `not_applicable` means the audit found no
candidate for the check. Each skipped check records its reasons.

For a single SVG, run the audit tool directly. [Audit CLI](../../tools/audit/shoal_aesthetic_audit.py)

```sh
python3 -B tools/audit/shoal_aesthetic_audit.py \
  target/shoal-audit/current/svg/native/S61.svg \
  --json-out target/shoal-audit/current/S61-audit.json
```

| Matrix exit code | Meaning |
| --- | --- |
| `0` | All requested operations completed with zero errors reported by the auditor |
| `1` | All requested operations completed and the auditor reported errors |
| `2` | At least one render, budget probe, or audit failed to complete, or the invocation was invalid |

The matrix continues through per-row failures and writes the full report. Treat unsupported and
unknown audit coverage as evidence gaps, including on a run with zero audit errors.
Keep raw reports and images in the run directory when sharing or comparing a baseline.

## Run the renderer witnesses

The SVG audit reads painted shafts, outlines, label plates and clips. Semantic checks that need
endpoint ownership, declared ports, rank history or a measured node size live in the layout and
renderer tests. Test those contracts alongside the dual-font matrix, particularly when a report
shows partial or unmeasured coverage.

```sh
cargo nextest run --locked -p merman-layout-shoal
cargo nextest run --locked -p merman-render --features all-diagrams,layout-shoal,layout-dagre,layout-elk
python3 -B -m unittest discover -s tools/audit
```

The renderer witnesses exercise painted track spacing, corner grammar, caption coverage,
backtracking, marker widths and shadow silhouettes. They also check compound title avoidance,
minimum visible loop length, themed caption contrast, declaration-order cycle breaking, and
Architecture spine order. The SVG report marks these checks as unmeasured when the drawing lacks
the corresponding endpoint, theme, or topology information. The CI hygiene job runs the audit
tool's unit tests. Use the native-font replay to verify text metrics and viewports on a particular
host.
