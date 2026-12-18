# ASCII/Unicode Support Matrix

All **35/35** built-in families have terminal output in an all-diagrams build. **34** use a
diagrammatic primary. **Info** uses structured text. The renderer builds a human-readable
fallback on demand when an admitted viewport or graph policy needs it. A fitting diagram
stands on its own without a trailing dump of model records.

## Capability Dimensions

| Field | Values | Meaning |
| --- | --- | --- |
| `semantic_coverage` | `full`, `partial`, or `null` | How much of the family's typed semantics the terminal output preserves. `null` means no output is available. |
| `primary_projection` | `diagrammatic`, `structured_text`, or `none` | Whether the primary output is box-and-line terminal geometry, a readable report/outline, or unavailable. |
| `structured_text_fallback` | Boolean | Whether the typed family has an admitted complete structured projection that can be selected when its primary result exceeds a bounded viewport. This applies to both diagrammatic and already-structured families. |
| `layout_profiles` / `layoutProfiles` | Array | Layout profiles admitted for this family. The Flowchart projection, including Swimlane, and Sequence expose `canonical`, `compact`, and `auto`; every other supported family currently exposes `canonical` only. |
| `graph_presentations` / `graphPresentations` | Array | Graph presentation policies admitted for this family. Agentflow, Flowchart, Requirement, Swimlane, and State expose `strict` and `adaptive`; other supported families expose `strict` only. Adaptive additionally requires Plain encoding. Unsupported families expose an empty array. |
| `width_profiles` / `widthProfiles` | Array | Terminal display-width conventions admitted for this family: `unicode` and `cjk` for every supported output. |
| `encodings` | Array | Primary result encodings admitted for this family: `plain`, `ansi16`, `ansi256`, `truecolor`, and `html` for every supported output. |
| `fallback_encodings` / `fallbackEncodings` | Array | Encodings admitted with viewport `fallback`. This is currently `plain` only; styled fallback requests are rejected before rendering. |

The legacy `support_level` / `supportLevel` field remains a derived compatibility view:
`none` maps to `unsupported`, `structured_text` maps to `summary`, and `diagrammatic` maps to its
`full` or `partial` semantic coverage. Structured text is supported output, but it is excluded from
diagrammatic-family counts.

## Runtime Capability Metadata

The same support story is exposed to bindings through the family capability records in
[`crates/merman-ascii-core/src/capability.rs`](../../crates/merman-ascii-core/src/capability.rs)
(projected through [`crates/merman-ascii/src/capability.rs`](../../crates/merman-ascii/src/capability.rs)) and the
`ascii_capabilities_json` binding helper. The
legacy `ascii_supported_diagrams` list is derived from records with available output. Product counts
and diagram-only filters use the separate diagrammatic projection.

Binding migration: consumers must replace `summary_fallback` with `structured_text_fallback`, read
`semantic_coverage` and `primary_projection` as the source fields, treat `support_level` only as a
compatibility view, and preflight layout/graph-presentation/width/encoding combinations from the admission arrays
instead of assuming that a renderer-wide option is valid for every family. Package availability is
also independent: first check the compiled artifact's operations, then the family's admitted
combinations. The [host integration recipes](../../crates/merman/examples/README.md#host-integration-recipes)
show how hosts supply policy and consume results without terminal detection inside the renderer.

## Viewport and report contract

`AsciiOutput` is the canonical schema-4 result for a render request. `AsciiOutput::metadata()` is
used by operation metadata and platform bindings; `AsciiOutput::report()` is the CLI JSON projection
with the same metadata plus `text`. Both use the same field names, enum strings, display-cell
extents, and width/layout profiles. Schema 4 deliberately replaces schema 3's `overflowed` field
and permits unavailable primary geometry; the [migration guide](../migrations/render-reuse-host-integration.md#ascii-terminal-graph-planning)
owns the upgrade procedure. Options JSON uses version 4, outer binding operation metadata
remains version 1, and SVG and semantic JSON retain their existing schemas.

| Result fields | Schema-4 meaning |
| --- | --- |
| `primary_width`, `primary_height`, `layout_profile`, `primary_overflowed` | Required nullable group: all are non-null for a valid measured primary, including width fallback, or all are null when planning produced no valid primary scene. Rust represents the extent as `Option<AsciiExtent>`. |
| Real empty primary | Numeric `primary_width: 0`, `primary_height: 0`, its selected `layout_profile`, and `primary_overflowed: false`, with `outcome: empty`. Zero is not a substitute for unavailable geometry. |
| `emitted_width`, `emitted_height`, `emitted_overflowed` | Always measured from the complete emitted candidate. Overflow compares its width with the requested bound and is false without a bound. |
| `requested_layout_profile`, `compact_attempted` | Preserve the request and the actual Compact-attempt state even when `layout_profile` is null. |
| `requested_graph_presentation`, `projection` | Record requested `strict`/`adaptive` and effective `diagrammatic`/`structured_text` independently. |

`encoding` identifies the emitted text representation. Logical height counts content rows; a final
line terminator does not create an extra row. `primary_overflowed` describes the selected untrimmed
primary when one exists; `emitted_overflowed` describes the actual emitted width after permitted
trimming. Neither `outcome: fallback` nor `fallback_attempted: true` alone implies width overflow.
CLI report mode is Plain-only: host `auto` resolves to Plain and an explicit ANSI/HTML report request
is rejected. Rust and binding result APIs retain styled Strict output and its exact encoding.
Viewport Fallback and Adaptive graph presentation are both Plain-only; styled combinations are
rejected by capability preflight before routing, even when that particular input would fit.

`AsciiGraphPresentation::Strict` is the default. Adaptive permits complete graph-document recovery
only for Agentflow, Flowchart, Requirement, Swimlane, and State after successful semantic construction and an admitted
planning miss. It is independent of the width overflow policy:

| Planning result | Graph presentation | Width policy | Result |
| --- | --- | --- | --- |
| Valid primary fits, or no width bound | Strict or Adaptive | Any | Retain the complete primary. |
| Valid primary exceeds the bound | Strict or Adaptive | Allow / Error / Fallback | Emit the wide primary / return `WidthOverflow` / select a complete Plain width fallback with reason `primary_overflow`, or return `FallbackUnavailable`. |
| `RoutingSearchExhausted` or `PortCapacityExceeded` | Strict | Any | Return the typed planning error; width fallback cannot bypass it. |
| Same admitted planning miss | Adaptive | Allow | Emit the natural graph reading, even when wide. Report `outcome: fallback`, the planning reason, and truthful `emitted_overflowed`. |
| Same admitted planning miss | Adaptive | Error | Measure the natural graph document; reject it with `WidthOverflow` only if it exceeds an explicit bound. |
| Same admitted planning miss | Adaptive | Fallback | Reflow the graph reading to the explicit bound, or return `FallbackUnavailable` if they cannot fit. Without a bound, emit the natural reading. |
| Parse/model error, unsupported semantics, resource/allocation failure, cancellation, or deadline | Any | Any | Preserve the error with no partial output; no recovery attempt swallows it. |

Successful graph recovery reports `structured_text`, `fallback`, and `presentation_only`, with
reason `routing_search_exhausted` or `port_capacity_exceeded`. Width reflow of that document retains
the planning reason. A routing-search miss is a bounded heuristic result; port capacity certifies
only the current fixed-terminal presentation's marker bound. Neither proves that no other layout
exists, and Adaptive does not catch arbitrary `UnsupportedFeature` errors.

Auto requires an explicit width and is available only for Flowchart, Swimlane, and Sequence. It
keeps a fitting Canonical primary; for a wide Canonical primary it tries Compact once, chooses the
narrower valid candidate, and keeps Canonical on ties. Strict preserves an initial planning error.
Adaptive Auto for Flowchart and Swimlane can additionally try Compact once after a Canonical
planning miss before graph-document recovery. Explicit Canonical/Compact never switches profiles;
State remains Canonical-only. An optional Compact search/capacity miss retains a valid Canonical
candidate. Strict also retains Canonical on an optional Compact `UnsupportedFeature`; Adaptive
propagates that error. Resource, allocation, cancellation, and deadline errors still propagate with
an incumbent. Narrower output can be taller; Auto does not choose a graph direction or truncate long labels.

The shared graph planner uses actual reservation blockers and atomic shared-channel repair, with
at most two measured rebuilds after the initial geometry in each attempted profile. Flat visible-edge
Flowcharts without authored side constraints can use component ranks after a routing miss when
existing endpoint, corridor, and return-lane feedback cannot grow: the condensation DAG sets levels,
while every original node and relationship remains independently rendered. This candidate shares
the existing work allowance and preserves valid initial and capacity-recovered scenes. Planning
remains best effort. The [graph presentation boundary](../../crates/merman-ascii/README.md#graph-presentation-boundary)
describes this private planner and the remaining density/height limits. Class/ER relation planning,
Sequence ordering, quantitative diagrams, and StructuredText families retain their family owners.

A measured candidate owns its metrics once; fallback construction checks width and output ceilings
incrementally, then commits one render-wide resource admission. Overflow remains a presentation
result (`allow`, `fallback`, or `error`), never a resource success or resource failure. Cancellation
and resource errors retain precedence over fallback selection. Family adapters wrap labels,
relationships and values at terminal cell boundaries. A reading document shares the render's
work ledger and cancellation control. Only the selected document commits its cell count.

### Admitted profile combinations

| Family set | Layout profiles | Graph presentations | Width profiles | Primary encodings | Fallback encodings |
| --- | --- | --- | --- | --- | --- |
| Flowchart, Swimlane | `canonical`, `compact`, `auto` | `strict`, `adaptive` | `unicode`, `cjk` | `plain`, `ansi16`, `ansi256`, `truecolor`, `html` | `plain` |
| Sequence | `canonical`, `compact`, `auto` | `strict` | `unicode`, `cjk` | `plain`, `ansi16`, `ansi256`, `truecolor`, `html` | `plain` |
| Agentflow, Requirement, State | `canonical` | `strict`, `adaptive` | `unicode`, `cjk` | `plain`, `ansi16`, `ansi256`, `truecolor`, `html` | `plain` |
| Remaining supported families | `canonical` | `strict` | `unicode`, `cjk` | `plain`, `ansi16`, `ansi256`, `truecolor`, `html` | `plain` |
| Unsupported families | none | none | none | none | none |

The primary encoding list applies to Strict requests. Adaptive is Plain-only even with Allow or
Error; admitting both `adaptive` and a styled primary encoding separately does not admit their
combination.

## Diagrammatic Families

These families are counted as ASCII diagrams because the primary projection preserves a spatial
relationship: nodes/edges, participants/messages, states/transitions, entities/relations, time
intervals, plot coordinates, or bit positions. A family remains `Partial` until its common semantic
fields are both retained and readable at ordinary terminal widths.

| Mermaid family | Semantic coverage | Primary projection | Structured-text fallback | What renders well | Important limits |
| --- | --- | --- | --- | --- | --- |
| GitGraph | Partial | Diagrammatic | Yes | Branch tracks, commits, tags and merge paths. | Parallel or ambiguous histories use a commit list with parent references. |
| Flowchart / graph | Partial | Diagrammatic | Yes | Root directions, Dagre-compatible ranking, explicit pinned-shape dispositions, common diagrammatic node shapes, measured type compartments for admitted uncommon shapes, complete textual icon/image metadata, terminal-cell wrapped node labels, compatible branch/merge channels with shared heads and private conditions, independent mixed-marker terminals, complete shape-valid non-corner terminal ports, marked-source congestion repair, local-direction branch clearance, normal/dotted/thick/invisible edge semantics, transverse mixed-stroke crossings, committed label reservations, subgraphs, nested groups, first-parent compound ownership, boundary-aware terminal-cell routes between nodes and container endpoints, exterior container self-loops with distinct non-corner contacts, interior ancestor/member contacts, container-scoped labels, measured compound bypass clearance, scene-level route occupancy, and family-owned Compact geometry. | Icon glyphs/image pixels, callbacks, links, remaining rich object and cross-family shapes, arbitrary dense routing (including marked fan-out), and non-transverse mixed-stroke junctions remain unsupported or incomplete; bounded fallback is a typed Plain compatibility projection, not clipped geometry. |
| Swimlane | Partial | Diagrammatic | Yes | Uses the same terminal projection and admitted profiles as Flowchart while retaining its separate language and feature identity. | Shares Flowchart's geometry and presentation limits; terminal layout is independent of the SVG lane renderer. |
| Sequence | Partial | Diagrammatic | Yes | Mermaid-valid spaced/Unicode participant IDs, typed headless/filled/cross/point/bidirectional/half-arrow messages, central decorations, notes, lifecycles, boxes, participant-bounded nested control frames, and a family-owned compact participant-spacing policy. | Actor presentation metadata and links are accepted but omitted from the primary scene; bounded fallback discloses typed fields as Plain structured text. |
| ZenUML | Partial | Diagrammatic | Yes | Participant lifelines, messages and replies. | Complex control flow can use a structured primary. |
| State | Partial | Diagrammatic | Yes | States, transitions, notes, graph-like pseudostates, groups, terminal colors, structural empty concurrency regions, and transverse routes through intermediate region separators. | State is canonical-only and does not inherit Flowchart compact policy. Direct typed-model Divider endpoints retain dedicated routing; some presentation metadata and future shape variants are approximated. Bounded fallback is a typed Plain compatibility projection. |
| Agentflow | Partial | Diagrammatic | Yes | Tasks, connectors and directed handoffs. | Rich metadata can require a reading document. |
| Requirement | Partial | Diagrammatic | Yes | Requirements and elements with labelled relationships. | Unresolved references use text. |
| Usecase | Partial | Diagrammatic | Yes | Actors, use cases and labelled links. | Dense routing is bounded. |
| Block | Partial | Diagrammatic | Yes | Blocks, columns, spans and connectors. | Terminal cells approximate block sizes. |
| C4 | Partial | Diagrammatic | Yes | People, systems, boundaries and labelled relationships. | Nested or ambiguous views may use text. |
| Architecture | Partial | Diagrammatic | Yes | Services, groups and endpoint directions. | Dense routing is bounded. |
| Class | Partial | Diagrammatic | Yes | Class structure, notes, namespaces, four directions, independent source/target relation markers, directed component ranks, private channels for bounded cycles and DAG diamonds, simple sibling-namespace / namespace-to-root / nested-sibling facade routing with member labels, and explicit relation summaries. | Bounded channel search does not guarantee arbitrary dense routing. Dense or colliding namespace-crossing scenes, port-incompatible lanes, and other collision-prone relationships can use lossless `relations:` output. |
| ER | Partial | Diagrammatic | Yes | Entities, attributes, key tokens, attribute comments, four directions, relationship labels/cardinalities including the parent diamond, nested group frames and typed group endpoints, actual member identity on facade routes, directed component ranks, private channels for bounded cycles and DAG diamonds, and explicit relation summaries. | Ancestor/member edges use typed summaries alongside group geometry; unspecified group directions use TB. Duplicate groups, ambiguous ownership/route IDs, and hidden shadow-entity endpoints remain unsupported. Port-incompatible and dense/collision-prone topology can use lossless `relations:` output; bounded search is best effort. Accessibility, Mermaid diagram source comments, and styling metadata are intentionally omitted. |
| Gantt | Partial | Diagrammatic | Yes | Task bars, sections, dates and milestones. | Empty or unsuitable schedules use a task list. |
| Packet | Partial | Diagrammatic | Yes | Bit positions, field labels and row boundaries. | See [Packet bit grid](#packet-bit-grid). |
| Pie | Partial | Diagrammatic | Yes | Proportional bars and percentages, with exact values when `showData` is enabled. | Empty or zero totals use text. |
| XYChart | Partial | Diagrammatic | Yes | Axes, category labels, bars, lines and legends. Data labels or point labels enable value display. | Coordinates resolve to terminal cells. Overlapping line samples use `X`. |
| Journey | Partial | Diagrammatic | Yes | Sectioned task ratings, actors and section averages. | Ratings use discrete terminal cells. |
| JSON / YAML | Partial | Diagrammatic | Yes | Foldable JSON and YAML trees with ordered keys and values. | Browser styles and color swatches are omitted. |
| Kanban | Partial | Diagrammatic | Yes | Board columns with grouped cards and assignments. | Nested groups share the available column width. |
| Mindmap | Partial | Diagrammatic | Yes | Branching node labels with ASCII and Unicode tree connectors. | Node shapes use terminal glyphs. |
| Timeline | Partial | Diagrammatic | Yes | Ordered milestones and events in section tracks. | `TD` stays vertical. `LR` stacks when the track exceeds the viewport. |
| TreeView | Partial | Diagrammatic | Yes | Directory and file trees with branch connectors. | Icons and styles depend on terminal glyphs. |
| Cynefin | Partial | Diagrammatic | Yes | Five domain boxes with items and transitions. | Transitions appear below the domain grid. |
| Event Modeling | Partial | Diagrammatic | Yes | Frame cards and dependencies across entity lanes. | Wide sequences can exceed the viewport. |
| Ishikawa | Partial | Diagrammatic | Yes | Cause branches along a fishbone spine. | Branch spacing follows terminal cell widths. |
| Quadrant | Partial | Diagrammatic | Yes | Quadrant grid with axes and plotted points. | Nearby coordinates can share a cell. |
| Radar | Partial | Diagrammatic | Yes | Axis and series comparison bars. | Bars use a common scale in terminal cells. |
| Railroad | Partial | Diagrammatic | Yes | Grammar tracks with choices and repetition bounds. | Nested alternatives can produce wide tracks. |
| Sankey | Partial | Diagrammatic | Yes | Directed flows with labels and values. | Flow widths use discrete terminal cells. |
| Treemap | Partial | Diagrammatic | Yes | Nested rectangles with labels and values. | Small regions have limited space for labels. |
| Venn | Partial | Diagrammatic | Yes | Set membership and intersection size bars. | Bar lengths approximate relative sizes. |
| Wardley | Partial | Diagrammatic | Yes | Value chain and evolution map with positioned components. | Coordinates are rounded to terminal cells. |

### Packet bit grid

Packet uses two terminal cells per bit. The grid preserves gaps and splits inclusive
`start..end` ranges across rows. Descending order mirrors fields, gaps and offsets in each row.

The ruler shows absolute bit offsets with digits stacked vertically. For offsets of three or
more digits, a compact `first..last` header replaces the ruler when the range fits.
`packet.showBits: false` hides both forms of numbering while preserving field positions.
A field too narrow for its label displays `*`. The legend gives its absolute range, bit count
and label, even with numbering hidden. It also identifies inconsistent stored bit counts.

Source rendering and source-backed reports honor `packet.bitsPerRow`, `packet.bitOrder`, and
`packet.showBits`. Bare borrowed `render_model` has no source configuration and uses 32 bits per
row, ascending order, and visible bit numbers. Spatial admission accepts only integer row widths
from 1 through 64; the maximum is an explicit terminal presentation bound, not a restriction on
Mermaid syntax. Coordinates must be nonnegative exact integers no greater than `2^53 - 1`, and
DB `bits` must be finite nonnegative integers (zero and inconsistent split counts are preserved).
Other numeric values, overlapping or out-of-order fields, and row widths outside the spatial domain
use a reading document. Their actual projection is
`structured_text`, even though the family's primary capability is `diagrammatic`. Existing source
validation, resource, and cancellation errors remain errors and are never converted into success.
An admitted coordinate range can still exceed grid or work budgets; that returns the corresponding
resource error rather than changing projections.

Packet admits only Canonical, both Unicode/CJK width profiles, and the five primary encodings in
the table above. On demand, Plain fallback wraps each field's range, bit count and label.
The [Packet admission note](https://github.com/Latias94/merman/blob/v0.11.0/docs/rendering/ASCII_PHASE_GATE_REPORT.md#packet-bounded-spatial-admission)
records the small/typical/dense 80/100/120-column comparison and the executable verification owner.

## Structured-Text Outputs

Info prints the version with a `Mermaid` prefix when `showInfo` is set. It is the only
family with a `structured_text` primary and the derived `summary` support level. Other families can also emit a reading document
for a particular input. Check `projection` and `outcome` on the render report to distinguish
a structured primary from viewport fallback.

## Unsupported Families

A feature-sliced build can omit adapters. Query the runtime capability catalog to determine
which families and encodings the current build admits.

## Playground Filtering

The playground "ASCII supported" filter uses the runtime capability metadata when WASM is ready and
a tracked family/projection fallback copy before WASM finishes loading. The filter is currently
family-level:
every example whose diagram type has an available terminal projection is included, so membership is
not a separate claim that every semantic detail in that example is preserved. Basic `classDiagram`
output is supported, including nested namespace containers. The preview and export UI show
diagrammatic coverage or the Structured Text projection plus a concise limit for the active diagram
type. Simple sibling-namespace, namespace-to-root, and nested-sibling relationships route through
the nearest namespace facades with member labels; dense or colliding namespace scenes
remain partial and use the lossless `relations:` fallback. Class and ER share directed component
ranks and bounded private channels for rings, DAG diamonds, and other admitted scenes. This does
not guarantee routing for arbitrary dense topology.

## Testing Policy

The admitted Flowchart/Sequence matrix is executable in
`crates/merman-ascii/tests/viewport_characterization.rs`. It covers canonical/compact layouts,
ASCII/Unicode structure, Unicode/CJK width profiles, Plain/ANSI16/ANSI256/TrueColor/HTML geometry
parity, and 60/80/100/120-cell Allow/Fallback/Error outcomes. The representative measurements are:

| Fixture | Layout | Extent | Blank cells | Longest blank run |
| --- | --- | ---: | ---: | ---: |
| Issue #53 Flowchart | canonical | `76×40` | 2099 | 52 |
| Issue #53 Flowchart | compact | `59×50` | 2103 | 42 |
| Sequence self-messages/notes | canonical | `107×58` | 4681 | 41 |
| Sequence self-messages/notes | compact | `105×58` | 4567 | 41 |

These values are characterization evidence, not universal quality scores. Admission still requires
complete authored-field retention and typed overflow behavior; a narrower result that drops a field
is rejected. Issue #53 Compact spends more rows while reducing width and area. Its
independent contours share rank centers, retaining all seven heads and complete conditions beside
visible route turns. This remains a fixture-specific tradeoff rather than a universal density claim.

`presentation_floor.rs` fixes the complete-document outcomes for the original 13-case terminal
gallery at 60/80/100/120 cells, in ASCII/Unicode and Unicode/CJK width profiles. Twelve-way LR
branches and merges occupy 47 rows. Sixteen-way TD fallback occupies 20 rows at 60 cells and
19 at 80/100/120; long-label fallback occupies 13/11/11/9 rows. Legends and detail rows count toward
these limits. `graph_layout_quality.rs` and the independent generated scene oracle protect the
endpoint, type, condition, multiplicity, and containment questions behind these measurements.

The generated supported-small-graph set fixes 486 Interactive scene attempts and 3,042 visible
edge contributions, with 2/5/8 nodes and at most 12 edges. All attempts remain in its denominator,
including failures. The generator covers nine topology categories, LR/TD, three structural/gap
requests, and three edge orders. Four-direction, CJK, State concurrency, and Swimlane containment
have their own public semantic tests; the generator does not claim to exhaust arbitrary graphs.

- Use exact snapshots when the ASCII shape itself is the contract.
- Use semantic assertions for structured-text output and relation-summary fallback, ensuring every retained entity/endpoint/label remains visible.
- Use explicit `UnsupportedFeature` tests for unsupported semantics instead of silently dropping
  Mermaid input.
- Keep Class/ER dense topology cases on the family-owned `relations:` summary fallback when unified
  `graph` routing cannot place every edge cleanly; a resource-limit error remains an error and never
  becomes a summary.
- Keep directed cycles and DAG diamonds covered by Class/ER parser tests plus shared `graph` engine
  tests for declaration-order stability, disjoint routes, exact/N−1 work admission, and
  speculative-work/document-cell ownership on collision fallback.
