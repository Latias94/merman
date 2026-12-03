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
`--case S61 --case S88`. Each selected case runs both SVG font modes by default. Pass
`--font-measurement deterministic` or `--font-measurement native` to select an SVG lane.
`--timeout` changes the per-render timeout in seconds. The optional PNG sample always uses native
fonts.

The manifest owns the case IDs, inputs, theme and viewport arguments, budget witnesses, and visual
sample. It includes the `S41`–`S98` stress cases and selected `S101`–`S118` cases, the `R1`–`R5`
reproductions with their variants, the `G01`–`G16` geometry and paint witnesses, and the `P01`,
`P09`, `P09b`, `P10`, and `c4_8b_64c` budget witnesses. `P09b` is a six-container Flowchart,
not a Swimlane-family input. It protects the separation of opposing tracks at compound seams.
Cases with byte-identical source share a file and keep their own options. The three custom theme
documents live in the corpus beside the diagrams.
[Corpus manifest](../../fixtures/_verification/shoal-stress/manifest.json)

## Read the report

| Output | Contents |
| --- | --- |
| `svg/deterministic/` | SVGs laid out with explicit deterministic measurement |
| `svg/native/` | SVGs laid out with native measurement and system fonts enabled |
| `constrained/` | Both font modes for manifest-selected cases under the default constrained profile |
| `layout-work/` | SVGs replayed with each selected case's explicit layout work ceiling |
| `png-2x/` | Optional native PNG visual sample rendered directly from Mermaid at `--scale 2` |
| `report.json` | Renderer identity, exact commands, per-row diagnostics and artifact metadata, and audit findings and coverage |

The regular SVG lanes use `trusted-native`. The additional constrained lanes keep the default
layout work ceiling of 125,000. Explicit `max_layout_work_units` witnesses use the constrained
profile with the manifest's layout ceiling. SVGs from both budget lanes must match the corresponding
regular SVG byte for byte. The report keeps the hashes and any CLI rejection text, including the
limit identifier and the first rejected work total. `--fit-width` is checked against the emitted
`viewBox`. Cases with a best-effort target record their overflow and continue through the geometry
checks. When dash placement can be resolved, the visible-shaft check counts only painted portions
inside the root `viewBox`.

Use the same auditor revision when comparing baseline and candidate renderers. Compare findings by
case ID, font mode, and rule. The report summary rolls up rule counts and coverage for each font mode.
Each audited row in `results` retains the auditor's issues and the reasons for coverage gaps. Keep
the host font environment consistent for native comparisons. The report preserves system font
diagnostics and records view boxes and PNG pixel dimensions. The PNG commands use bounded raster
ceilings and apply `--scale 2` to the size produced by the layout options. Review the PNGs visually
for defects that require inspecting the rendered image.

Coverage is `measured` when all applicable checks could run, `partial` when some could run, and
`unmeasured` when all applicable checks were skipped. `not_applicable` means the audit found no
candidate for the check. Each skipped check records its reasons. The matrix requires the
manifest's minimum number of observations per selected case and font. It also compares the node
count and viewport dimensions of the paired `S80a` and `S80b` cases for each font.

A01 excludes a common portion from spacing diagnostics when both paths follow it in the same
direction from the same source or target anchor to the first branch and their opposite endpoints
are resolved to distinct owners. The proof uses matching
opaque strokes and clips and compares collinear segments and matching parsed curves in path order.
A marker-trim dash can qualify when both shafts paint the whole common prefix. A common suffix
requires a solid stroke. Edges with the same resolved source and target remain subject to spacing
checks. Nearby tracks, return passes, and overlap past a split or clip gap also undergo the
spacing check. A spacing finding requires at least 12 SVG user units of overlap.

Architecture group routes with an internal wire to a junction center declare that junction as
an endpoint. A05 uses the declared ownership and checks other shafts against the painted
junction contour. An explicit zero-width, zero-height junction has no contour for A05 and
counts as a measured zero size for A07. Missing or unresolved dimensions remain coverage gaps.

A08 validates references on independent C4 marker paths and uses their copied shaft width for
the marker ratio. A10 measures visible hatching against the backing contours. It checks open
seams on individual outer passes of an unbacked outline. An inferred inset pass qualifies
when its drawn segments follow the painted perimeter, including when one side is missing.
An explicitly marked inset pass can stray inward if most of its drawn length follows the
perimeter. An intact pass of comparable extent can corroborate a marked pass whose notch
reaches the center. The allowable drift for a seam continuation scales with the short side
of its pass.
When a separate intact pass establishes the perimeter, a seam fragment must follow that
painted perimeter and join the seam. The closure check records open interior strokes,
ambiguous geometry, and clipped outlines as skipped observations.

### Route, container, and terminal geometry

These checks use root SVG user units. Endpoint ownership comes from a unique declared owner
or a unique contour contact. A generated Flowchart or Block edge ID can corroborate ownership
when the node pair is unambiguous and the terminal tangent reaches its outline nearby. Separate
marker paths use their explicit shaft DOM ID or, for C4, a unique matching shaft in the same
paint group. Coverage records unresolved ownership and unsupported geometry per observation.

| Rule | Findings |
| --- | --- |
| A13 | `EXCESSIVE_DETOUR` requires a non-loop shaft over three times its endpoint Manhattan distance and more than 140 units longer, or two reversals on one axis with a demonstrably shorter, clear rectilinear shortcut. `EDGE_THROUGH_OWN_NODE` requires more than 3 continuous units inside a source or target outline after discounting up to 4 units of adjoining terminal contact. |
| A14 | `CLUSTER_REENTRY` requires a crossing count other than one for a shaft with one member endpoint. `CLUSTER_ESCAPE` requires a crossing and an excursion more than 4 units outside the frame when both endpoints are members. `FOREIGN_CLUSTER_CROSSING` requires penetration more than 6 units into a frame that contains neither endpoint. |
| A15 | `ARROW_FLOATING` requires a tip gap greater than `max(3.5, 1.5 × shaft stroke width)`. `ARROW_BURIED` requires penetration greater than `max(4, 0.45 × arrow length)`. `ARROW_MISALIGNED` warns when a tip in contact range points more than 65 degrees from the expected normal. |
| A16 | `TEXT_OVERFLOWS_NODE` requires a visible text-box corner or side more than 2.5 units outside its internal label's node contour. `VIEWBOX_CLIP` requires a node or text extent more than 1.5 units outside the root `viewBox`. |
| A17 | `NODE_TEXT_CONTRAST` errors below 3:1 and warns below 4.5:1. `TITLE_CONTRAST` errors below 3:1. `EDGE_CONTRAST` errors below 2:1. |
| A18 | `ROUGH_ROUTE_DRIFT` gives a distance witness for a bidirectional Hausdorff distance over 6 units. `REDUNDANT_SIBLING_CROSSING` requires an interior crossing between edges with the same unordered pair of terminal owners. |

A13 uses the emitted shaft centerline or an A18-verified route for length and reversals. A reversal
needs at least 8 units on each participating axial run. The shortcut needs clearance from measured
nodes, frames, captions, and neighboring shafts. The penetration check applies the known clips and
requires evidence of continuous ink through the reported run. Unverified compound paths, ambiguous
ownership, and inconclusive dash placement leave coverage gaps.

A14 counts changes of side across the transformed contour. Tangencies, travel along the border, and
individual grazing runs within contour sampling tolerance do not add a crossing. The check can use
an A18-verified ordered route, including any separately verified Architecture wires from its junctions
to the exterior shaft. Depth is the distance to the nearest point on the boundary, measured on the
visible part of the excursion. Membership follows SVG ancestry where emitted and otherwise requires a
geometrically enclosed or disjoint endpoint contour. Overlapping endpoint contours and clips that
obscure a crossing leave coverage gaps. A route that ends directly on a container boundary has no
crossing expectation for that container.

A15 composes the shaft tangent with the marker's `orient`, `markerUnits`, `viewBox`, reference
point, and child transforms. It measures a uniquely identifiable directional tip against the
painted terminal outline, including resolved stroke reach. A marker approaching a container
from a known member uses the inside face. Marks without a directional tip, clipped tips,
ambiguous corner normals, and threshold decisions that depend on unresolved paint or curve
sampling are recorded as skipped observations.

A16 compares `foreignObject` layout boxes with transformed node contours and the root `viewBox`.
It applies supported clips and respects exterior captions such as icon, image, and actor labels.
Exterior captions still undergo the viewport check. Node extents account for verifiable stroke
reach. A box finding measures layout geometry. Inspect browser layout to confirm visible HTML glyph
bounds, especially when text wraps or the box is wider than its contents. Native SVG text uses an
estimated box derived from its anchor, baseline, font size, and line positions. When present,
`textLength` supplies the advance. Findings based on native SVG text estimates are warnings and
carry the estimated minimum. If the estimate spans the threshold, the observation is skipped.
Unsupported positioning, nested SVG viewports, paint effects, and missing outlines can also leave
coverage gaps.

A17 resolves literal CSS colors, supported renderer selectors, and custom properties in the SVG
cascade. It composites foreground alpha with the underlying paint in drawing order, including
header and row fills within nodes, and calculates WCAG contrast using the three sRGB channels.
Unresolved text runs or shaft samples leave partial coverage even when another part of the same
element can be measured. Author-selected colors are measured with the same thresholds.

A18 compares the transformed pre-sketch shaft in `data-merman-centerline` with the drawn compound
shaft in both directions. The attribute reflects rounding and terminal setbacks applied before
sketching. For SVGs with only `data-points`, a placed marker can account for missing shaft ink
along a collinear terminal setback. The auditor omits separately emitted Architecture wires that
join a declared junction center to the exterior shaft. The drift measurement gives a lower bound
at the reported point. The layout receipt supplies the route grammar for A01, A04, and A13 when
its order is corroborated by the painted passes, through the pre-sketch shaft when present. For
visible track and turn checks, the auditor applies known clips and requires proximity to a
surviving part of the drawn shaft. The sibling crossing check uses the drawn centerlines and
requires the two incident arms from each shaft to alternate around the intersection. Curved dashes
and sketch passes without a corroborated continuous stroke may leave sibling crossings unmeasured.

A05 checks every measurable non-endpoint node for a 4-unit centerline-to-contour clearance,
including a directly painted lollipop circle or a supported circle in a referenced lollipop marker.
The audit reads shafts emitted as `path`, `line`, or `polyline`. It records missing contours,
ambiguous terminal contacts, and unresolved dash placement beside a node. The declared S90 clearance
witness requires a unique shaft and node by their exact audit name or SVG `id`. It records missing
or ambiguous geometry in `node_clearance_witness` and leaves the general clearance checks active.
The S91 orthogonal-route witness checks both tangents and interior segments and admits monotone
rounded right angles.

For a single SVG, run the audit tool directly. [Audit CLI](../../tools/audit/shoal_aesthetic_audit.py)

```sh
python3 -B tools/audit/shoal_aesthetic_audit.py \
  target/shoal-audit/current/svg/native/S61.svg \
  --json-out target/shoal-audit/current/S61-audit.json
```

| Matrix exit code | Meaning |
| --- | --- |
| `0` | All requested operations completed with zero errors reported by the auditor |
| `1` | All requested operations completed and an audit or coverage check reported errors |
| `2` | A render, output contract, budget probe, or audit failed to complete, or the invocation was invalid |

The matrix continues through per-row failures and writes the full report. Treat unsupported and
unknown audit coverage as evidence gaps, including on a run with zero audit errors.
Keep raw reports and images in the run directory when sharing or comparing a baseline.

## Run the renderer witnesses

The SVG audit reads painted shafts, outlines, label plates, and clips. It infers endpoint ownership
from unique contour contacts and uses manifest witnesses for geometry that depends on authored
topology. `S90` checks the clearance beside the Queue and `S91` checks the painted orthogonal
route across nested boundaries. `S68` and `S90` exercise the constrained work ceiling with
composite boundaries, shaped ports, and repeated caption placement. A browser or renderer test can
verify the glyph bounds of native SVG text and labels with unresolved layout.

```sh
cargo nextest run --locked -p merman-layout-shoal
cargo nextest run --locked -p merman-render --features all-diagrams,layout-shoal,layout-dagre,layout-elk
python3 -B -m unittest discover -s tools/audit
```

The Linux `shoal-stress` job builds the CLI and runs the deterministic matrix as a required check
when the planner selects its lane. It retains the report on success and failure. The CI hygiene
job runs the audit tool's unit tests. Use the native-font replay to verify text metrics and
viewports on a particular host.
[CI recipe](../development/CI.md#shoal-stress-corpus)
