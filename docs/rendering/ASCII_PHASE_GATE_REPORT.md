# ASCII Phase 0-3 Gate and New-Family Admission Report

## Current graph planning boundary

The current Flowchart/Swimlane/State planner adds actual-blocker repair and at most two measured
capacity rebuilds. Constructive four-contributor repair and 97-marker capacity tests require strict
diagrammatic success. The two fixed dense inputs (20 nodes/33 edges and 100 nodes/195 edges) have
complete adaptive Plain output at 80 cells under the existing Trusted Native work ceiling, with
complete graph-document recovery available after an admitted planning miss; they
do not establish arbitrary dense strict routing. The thirteen-input reading floor and 486-attempt
generated denominator remain controls.

This extension changes neither the historical family-admission decisions below nor Class/ER,
Sequence, quantitative, or StructuredText family ownership. Policy and schema 4 migration belong
to the [support matrix](ASCII_SUPPORT_MATRIX.md), scheduling admission to the
[resource audit](ASCII_RESOURCE_AND_PANIC_AUDIT.md#graph-scene-planning), and qualified reference
comparisons to the [comparison note](ascii/ASCII_REFERENCE_COMPARISON.md#scene-planning-and-explicit-recovery).
These current owners supersede older strict-only planning descriptions without changing the
source identity of historical receipts.

## Historical U25 closeout receipt

The source-bound U25 closeout receipt (`ASCII_U25_CLOSEOUT_RECEIPT.md`) is retained in Git
history at tag `v0.11.0`. This phase report remains the historical Phase 0-3 admission artifact;
it is not a second performance scorecard.

Historical status: Phase 0-3 evidence complete; the four R34 Phase 4 candidates not admitted
Baseline: pinned Mermaid `11.16.1`
Last updated: 2026-08-15

This report is the tracked gate artifact required by U16 and U17 of the ASCII semantic-depth plan.
It records the historical rejection of Railroad, Requirement, Ishikawa, and Quadrant. The later
[Requirement admission](#requirement-spatial-admission) supersedes that family's disposition;
the other three remain Unsupported. No existing Partial family is promoted to Full.

The report distinguishes two decisions:

1. Phase 0-3 evidence is sufficient to evaluate new-family proposals without weakening the shared
   terminal contract.
2. Test-private spatial prototypes for all four proposals fail at least one required recovery or
   information-gain case, so no Phase 4 implementation or public capability was admitted.

The second decision is a conservative release disposition, not a claim that these families can
never be useful in a terminal. A future proposal can reopen one family by supplying the complete
spatial vertical slice and executable width evidence described below.

The later [bounded Packet spatial admission](#packet-bounded-spatial-admission) and
[Gantt timeline admission contract](#gantt-timeline-admission) revisit existing StructuredText
families. Their contracts and verification are separate from the historical R34 decisions and
measurements below.

## Authority and Reproduction

The evidence boundary is:

- Mermaid `11.16.1` for the historical syntax and typed-semantic baseline; later family sections
  name their selected baseline (Gantt uses Mermaid `12.3.0`, currently pinned by
  `tools/upstreams/REPOS.lock.json`);
- `mermaid-ascii` commit `6fffb8e2714acab2c4cb41c78894fabbc62cee56` for the immutable copied
  graph and sequence byte oracle;
- local moving-reference inspection at
  `b1b35f67d6a5dd0699ccfc968c00a763db573076`, classified in
  `docs/rendering/ascii/ASCII_MOVING_REFERENCE_MANIFEST.md` rather than used as a release oracle;
- `beautiful-mermaid` commit `2ac8bbbb060ca0a65a6a21f3200bd99b1587b488` for capability prior art
  only; and
- tracked local parser/model, semantic, resource, capability, and fixture-inventory tests for the
  product contract.

Release CI does not read `repo-ref/`. The optional checkouts are discovery inputs; every release
claim below points to tracked source, fixtures, tests, or documentation.

The authoritative reproduction commands are:

```text
cargo nextest run -p merman-ascii -j 1
cargo nextest run -p merman-core -j 1
cargo nextest run -p merman-render -j 1
cargo nextest run -p merman --features ascii -j 1
cargo nextest run -p merman-bindings-core --features ascii -j 1
cargo nextest run -p merman-uniffi --features ascii -j 1
cargo nextest run -p merman-wasm --features ascii -j 1
cargo nextest run -p merman-cli --no-default-features --features ascii -j 1
```

The implementation-package commands were observed during the phased work. This historical report
does not duplicate closeout measurements; the tracked canonical receipt linked above binds the
measured source revision, commands, environment, and results. The older local drafts remain
non-authoritative and are not substitutes for that receipt.

## Phase 0-3 Gate

| Phase | Evidence result | Tracked evidence | Admission consequence |
| --- | --- | --- | --- |
| Phase 0: terminal contract | Complete | `terminal_text_safety.rs`, `resource.rs`, `canvas.rs`, binding resource tests, and exhaustive capability tests cover safe text, grapheme ownership, checked extent, document/output budgets, and all 31 typed families. | A new family must consume the same safe-text, width-profile, resource, and encoder contracts; it cannot add an unbudgeted private renderer. |
| Phase 1: Flowchart and Sequence | Complete at Partial | The immutable graph corpus is 40/79 exact plus 39 named renderable differences. Sequence keeps 17/17 normalized copied parity. Its 322-case imported corpus contains 321 Mermaid-valid fixtures that parse and render plus one intentional-invalid stress fixture that is rejected; promoted local semantic probes own broader marker, compound, signal, control, lifecycle, and actor claims. | Common families remain Partial where documented residuals exist; their evidence is not weakened to make a new family easier to add. |
| Phase 2: Class, ER, State, XYChart | Complete at Partial | Class/ER imported fixtures prove admission, while shared relation-component probes, State model tests, and XYChart typed-coordinate tests own the retained semantic boundary and explicit fallbacks. | A new family may reuse mechanisms such as relation planning or plot cells, but must keep family semantics in its own adapter. |
| Phase 3: existing-family truth | Complete | At the historical Phase 3 gate, runtime capabilities classified six families as Diagrammatic and eight as StructuredText. The support matrix recorded the retained fields and limits for all 14 available outputs. | StructuredText remains useful output but contributes zero to the ASCII diagram count and cannot satisfy a new-family admission. |

The moving-reference lane records each uniquely identified path with validity, admission, semantic
feature, and evidence dispositions. The TSV authority owns the row set and derived counts. The
copied oracle remains immutable. The complete comparison policy and exact copied-oracle counts live
in `docs/rendering/ascii/ASCII_REFERENCE_COMPARISON.md` and
`docs/rendering/ascii/V1_MERMAID_ASCII_COVERAGE.md`.

## Original StructuredText Dispositions

The original Phase 3 decision retained Gantt, GitGraph, Journey, Kanban, Mindmap, Packet, Timeline,
and TreeView as StructuredText. Those original reports preserved typed facts useful in logs and
review without claiming timeline, lane, board, map, packet-width, spine, or two-dimensional tree
geometry. These were deliberate projection boundaries, not fallbacks selected by resource pressure.
The later Packet, Gantt, and GitGraph contracts below revisit those dispositions; the others remain
StructuredText.

| Family | Representative terminal task | Diagrammatic decision |
| --- | --- | --- |
| Gantt | Inspect task identity, constraints, sections, flags, and resolved times. | Originally StructuredText; no aligned date-scale timeline was admitted at this gate. See the [later timeline admission contract](#gantt-timeline-admission). |
| GitGraph | Trace commit order, branches, merges, tags, and parent identities. | Originally StructuredText; the branch-track admission below adds fixed spatial tracks and complete records. |
| Journey | Review ordered tasks, actors, sections, and scores. | Retain StructuredText intentionally; a browser-shaped journey adds insufficient terminal value. |
| Kanban | Audit column/card identity, assignment, and metadata, including orphan handling. | Retain StructuredText; no spatial board was admitted. |
| Mindmap | Recover hierarchy, identity, cycles, and disconnected components. | Retain StructuredText; the outline is useful, but it is not counted as two-dimensional geometry. |
| Packet | Audit exact ordered bit ranges and labels. | Originally StructuredText; the bounded spatial admission below adds exact field geometry with complete records. |
| Timeline | Inspect direction, sections, and ordered events. | Retain StructuredText; no spatial time spine was admitted. |
| TreeView | Inspect file/directory hierarchy and disclosed node metadata. | Retain StructuredText; charset-aware tree prefixes are an outline, not a two-dimensional diagram. |

GitGraph previously added bounded branch lanes to its newest-first history report, with explicit parent
records whenever a lane would collide, exceed capacity, or misrepresent caller-authored history.
Mindmap puts labels and hierarchy before referenced metadata. Those improvements alone did not
admit two-dimensional geometry. The later GitGraph admission replaces that report; Mindmap
remains StructuredText. The [support matrix](ASCII_SUPPORT_MATRIX.md) owns their current limits.

## Packet Bounded Spatial Admission

Admission verified: 2026-11-16. Packet is Partial Diagrammatic within the spatial domain below;
individual non-spatial results remain StructuredText.

The terminal task is to recover field positions, relative widths, gaps, and physical row boundaries
without reconstructing them from a range list. The Partial Diagrammatic contract uses two terminal
cells per bit and admits integer `packet.bitsPerRow` in `1..=64`. Source rendering honors
`bitOrder` and `showBits`; bare borrowed models default to 32 bits, ascending order, and visible
bit numbers. Descending order mirrors fields and gaps within each row and reverses their endpoint
annotations, even with `showBits: false`. Cross-row fields split at physical boundaries. Labels never expand fields: a narrow
label may use `*` with a legend and complete byte-framed details. Exact authored labels and raw DB
`start`/`end`/`bits` records follow the plot, retaining upstream split counts even when they differ
from the inclusive range width.

Coordinates outside exact nonnegative integers through `2^53 - 1`, non-spatial row widths,
fractional/non-finite/negative DB bit counts, overlapping or out-of-order fields, and empty models
retain complete structured records and report StructuredText locally. Resource,
cancellation, and existing validation errors stay errors. Canonical-only admission retains both
width profiles, all five primary encodings, and existing Plain bounded-record width fallback;
there is no new public profile, schema, or dependency.

`crates/merman-ascii/tests/packet_grid.rs` owns the spatial admission. All integer row widths from
1 through 64 are exercised with generated field partitions and gaps; assertions inspect actual
boundary columns rather than snapshots. Focused cases cover both bit orders, hidden bit numbers,
cross-row fields, CJK/emoji, unsafe and narrow labels, raw split counts, non-finite values, honest
projection classification, Plain width fallback, primary encodings, exact/N-1 output and grid
limits, and cancellation after layout has begun. Existing Packet numeric and field-identity tests
remain in `tests/packet_numeric_parity_test.rs` and `tests/new_family_models/packet.rs`.

The small, typical, and dense comparison uses the same complete field records as the old primary
text baseline. Dimensions include those records and the plot's scale/marker legends:

| Sample and task | Record baseline | 80 columns | 100 columns | 120 columns | Added spatial information |
| --- | --- | --- | --- | --- | --- |
| Small: 16-bit `VER`/`HLEN`/`LEN` header | 45 × 4 | 45 × 11 | 45 × 11 | 45 × 11 | Field widths directly show the 1:1:2 ratio. |
| Typical: two 16-bit ports followed by a 32-bit sequence number | 61 × 5 | 65 × 17 | 65 × 17 | 65 × 17 | Equal port halves and the following full word share one scale. |
| Dense: upstream complex Packet fixture, 224 bits in seven words | 68 × 24 | 68 × 62 | 68 × 62 | 68 × 62 | All word boundaries, one-bit flags, and larger fields retain their relative widths. |

All nine width cases produce Diagrammatic Primary results without dropping records. Geometry
adds rows, so it does not replace the shorter record view's auditing value. One-bit flags use `*`
where their full labels or numbers cannot fit; exact ranges and complete labels remain below.
The dense source is
`fixtures/packet/upstream_cypress_packet_spec_should_render_a_complex_packet_diagram_004.mmd`;
the executable admission test contains the small and typical sources. The descending fixture
`fixtures/packet/bit_order_descending.mmd` and a CJK/emoji header also passed these widths.

Facade and CLI tests verify source configuration and distinguish spatial primary, non-spatial
text primary, and viewport fallback. Capability tests, the CLI archive contract, and the generated
Playground capability projection use the promoted descriptor. No Packet byte-parity oracle or
claim of reference superiority is adopted: the inspected terminal references do not supply a
Packet oracle.

## Gantt Timeline Admission

The later Gantt contract uses pinned Mermaid `12.3.0` semantics. Semantic coverage stays Partial;
the primary family projection becomes Diagrammatic and the derived support level moves from
Summary to Partial. The original Phase 3 disposition remains historical. An individual
non-spatial model still reports a complete StructuredText primary.

The timeline shares the global minimum start and maximum scheduled end on a continuous epoch-ms
axis. Ordinary bars use visible-end overrides; milestones use the exact scheduled midpoint,
including half milliseconds before cell rounding. Independent D/A/! badges, milestone `o`, and
collapsed-interval `*` markers retain their meanings. Source-index T keys link every row to complete
records of exact UTC dates, raw endpoints, literal typed dependencies, flags, classes, raw/source
metadata, and repeated section occurrences. The renderer neither reschedules nor compresses
excluded days or reads the current clock for a today marker.

Spatial admission requires processed non-vertical tasks, empty `displayMode`, source-index order,
valid start/visible/scheduled bounds, and a nonempty positive global span. Other domains retain
complete records; existing identity/section errors and resource/allocation/cancellation/deadline
failures remain errors. Canonical/Strict, Unicode/CJK, five primary encodings, and Plain-only
complete width fallback keep the existing schemas, dependencies, and public limits.

The presentation envelope is 60–120 cells, naturally 80, with a 26-cell key/status/label column.
Records reflow to the viewport; below 60 cells, requested Plain width fallback selects the same
complete keyed records. The [Gantt support note](ascii/GANTT_SUPPORT.md) owns the detailed contract.
Admission verified: 2026-11-17. The parser-backed `gantt_timeline` tests compare small, typical,
and dense schedules at 80/100/120 columns in ASCII, Unicode, and CJK, retaining each task row and
record. The same target covers quantization, exact intervals, flags, metadata, excluded dates,
inclusive ends, viewport/encoding policy, and operation failures. Family unit tests add
canonical/full equality and exact/N-1 resource and simultaneous-buffer boundaries.

Measured ASCII dimensions include the complete records, not only the timeline:

| Sample | Previous summary at 80 | Complete records alone at 80 | 80 columns | 100 columns | 120 columns | Spatial reading task |
| --- | --- | --- | --- | --- | --- | --- |
| Small: sequential Design/Build | 78 × 6 | 80 × 27 | 80 × 37 | 100 × 34 | 120 × 30 | Recover the shared endpoint and relative duration. |
| Typical: Design/Build/Review/Release | 80 × 14 | 80 × 47 | 80 × 60 | 100 × 52 | 120 × 49 | See parallel Build/Review, independent statuses, and the release milestone. |
| Dense: 24 tasks in three sections | 77 × 53 | 80 × 226 | 80 × 261 | 100 × 212 | 120 × 187 | Recover every independently aligned interval on one global scale. |

The timeline portions occupy 9, 12, and 34 rows respectively at these widths. The previous summary
omitted some raw compatibility and interaction facts; it is not a completeness-equivalent
baseline. Full records increase vertical extent, and the timeline adds another reading aid rather
than claiming a shorter total result. Sample construction is retained in `gantt_timeline.rs`.

An unchanged-source local Trident diagnostic returns output for all 16 distinct Gantt sources.
Its original DaveBench checker classifies 30 of 32 accepted weighted occurrences as
`fallback render: source header shown: gantt`, because complete metadata records include the
family name. The two remaining occurrences pass. This is a checker/output-contract discrepancy,
not an official score improvement; metadata and checker rules are preserved. The unchanged
Drawing replay remains 123/127 correct with no previously correct result regressing.

`repo-ref/mermaid-ascii` has no Gantt oracle; no Grok or Codex renderer code was consulted.
This contract does not claim SVG styling/tick parity or dependency-arrow geometry.

## GitGraph Branch Track Admission

The later GitGraph contract replaces the newest-first history summary with fixed branch tracks
over pinned Mermaid `12.3.0` facts. Semantic coverage stays Partial; the family projection is
Diagrammatic. An individual output reports StructuredText when its history is outside the
spatial domain, independently of that family capability. The
[GitGraph support note](ascii/GITGRAPH_SUPPORT.md) owns the detailed contract.

Tracks follow canonical branch order and a uniform chronological event axis in LR, TB, and BT.
Every commit carries a source-index C key. Real ancestry is retained independently of custom
commit appearance. Shared sources may fork; incoming paths meet at the actual child marker,
with endpoint arrows pointing to that child. Unrelated crossings use `x`/`╳`. Cherry-pick sources
remain explicit keyed records rather than an additional ancestry line. Empty branches retain B
keys without guessed heads or branch-creation instants.

The parser-backed `git_graph_tracks` tests read the emitted characters and follow connections
backwards, obeying the endpoint arrows and keeping crossing routes separate. They compare the
reachable parent occurrences against the model rather than merely checking that IDs appear.
The frozen generator uses 16 histories in LR/TB/BT: 48/48 admit spatial output, and all 192
Allow/Fallback attempts return complete records at 80/100/120 columns. This is a bounded local
property corpus, not a claim about arbitrary graphs or an official Trident score.

Further probes cover custom merge types, cherry-pick source/parent equality, declared branch
order, delayed forks, independent crossings, aliases of inherited old heads, duplicate IDs and
overwrite warnings, missing/external/forward identities, nonconsecutive sequence, all primary
encodings, Unicode/CJK profiles, canonical/full-model equality, and explicit width policy.
TB/BT with one commit and 999/1000 branches checks header bounds. Resource tests admit retained
tracks, JSON facts, and records cumulatively, and interrupt complexity counting inside large
tag arrays. Unknown real commit types, resource failures, and operation cancellation remain
errors under unchanged defaults.

Parallel commit positioning, old non-tip parent routes, and ambiguous detached histories use
complete record primaries with a reason. Spatial tracks are never reflowed or rotated to make
them fit; Plain width fallback uses the same family records. Complete metadata increases total
height over the old summary, while the track overview exposes branch and merge structure.
The frozen admission sources use two linear commits, the four-commit branch/merge from
`git_graph_tracks`, and a twelve-commit/four-branch history that repeatedly merges one source.
The actual CLI comparison against `f9dcd0919` measures complete ASCII output, including records:

| Sample | Previous 80-column report | New 80-column output | New 100-column output | New 120-column output |
| --- | --- | --- | --- | --- |
| Small linear | 38 × 8, StructuredText | 80 × 21, tracks + records | 99 × 18, tracks + records | 119 × 18, tracks + records |
| Branch and merge | 71 × 15, StructuredText | 80 × 31, tracks + records | 99 × 27, tracks + records | 119 × 26, tracks + records |
| Repeated-source merges | 79 × 36, StructuredText | 80 × 39, complete width fallback | 100 × 54, tracks + records | 119 × 50, tracks + records |

The four-commit 80-column track overview is six rows before its legend and records. The dense
80-column spatial candidate measures 85 columns, so Fallback selects complete records rather
than wrapping connections. ASCII and Unicode both return complete output at all three widths.

An unchanged-source local probe also replays the three frozen project GitGraph sources with
Trident's unchanged DaveBench validity checker. The two previously rendered inputs now have
Diagrammatic primaries with complete records, but the checker rejects both for
`fallback render: source header shown: gitGraph`: the complete metadata scope includes the
family name as a word. The third input keeps the same parser error in both builds
(`invalid gitGraph reference: 主线`). The three synthetic admission samples pass that checker
before and after because their headers include `LR:`. These are local diagnostic results,
not an official benchmark improvement; source, metadata, and checker rules are preserved.

`repo-ref/mermaid-ascii` provides no GitGraph implementation or byte oracle. No Grok or Codex
renderer code was consulted, and no universal superiority claim is made.

## U30 Structural Closeout Disposition

Core Sequence lexing now has one state-machine owner. `sequence/lexer/scanner.rs` owns lexical
modes, actor-boundary state, scan dispatch, token-state transitions, and editor-lexeme journaling;
`sequence/lexer.rs` retains the token/error contract and the stable `Iterator` adapter. The
scanner-internal `sequence/lexer/actor.rs` owns only actor and signal lexical syntax, so adding a
lexical mode or changing journal emission no longer requires widening the token-iteration facade.

The changed integration tests are now partitioned by semantic owner. Flowchart and Sequence keep
private parent modules for shared parser/options helpers, while the former multi-family
`new_family_models` target delegates to TreeView, Mindmap, Timeline, Gantt, Journey, Kanban,
Packet, and GitGraph modules. The split preserves one executable target and one shared harness
without leaving unrelated family behavior in the same source file.

The Sequence pipeline is split along replayable planning, paint, and document boundaries.
`sequence/chars.rs` owns the structural charset and endpoint-glyph projection, while
`sequence/lifeline.rs` owns lifeline geometry and row composition. Event admission and retained-row
geometry live in `sequence/event_plan.rs`; the corresponding message paint consumes only those
prepared descriptors in `sequence/event_paint.rs`. `sequence/plan.rs` owns actor, lifecycle,
control-tree, and aggregate row admission, then returns a private `SequenceRowDocument` whose box,
title, and final encoding lifecycle is owned by `sequence/row_document.rs`. The remaining
`sequence/render.rs` is an entry adapter: it establishes the controlled layout transaction and
delegates into planning, but no planning or paint module imports it. `sequence/model.rs` continues
to own the single typed-model projection transaction. New Sequence mechanisms must follow this
adapter-to-plan-to-paint/document dependency direction rather than adding another owner to the
entry adapter.

`relation_graph.rs` is retained as the component and document coordinator. Family semantics remain
in Class and ER adapters; document planning, horizontal routing, layered placement and single-route
geometry, self loops, stacking, summaries, and the shared model are separate owners. Layered batch
planning now has its own deep module: it owns scene admission, the resource transaction, route and
overlay materialization, collision validation, and pairwise work accounting. Its interface returns
only a paint plan or a typed summary reason, while preserving the rule that semantic fallback keeps
speculative layout work and resource failure rolls back the transaction. The root now selects
component strategies, maps that outcome to a region or family-owned summary, aggregates regions,
and performs the final deferred document commit. New geometry belongs in the corresponding layered
module, new encoding belongs in the document/canvas path, and any new fallback policy with an
independent lifecycle must first be extracted behind a typed outcome.

The current Class/ER relation planner supersedes the earlier strict K2×2 exception with a directed
topology module and a private-channel module. Strongly connected components and the condensation
DAG determine ranks before placement; all four directions consume that topology. Endpoint contacts,
return paths, and label reading areas remain separate geometric claims. Bounded channel search and
the final collision checks either produce a complete paint plan or retain the existing typed
summary outcome. Parser-backed rings and DAG diamonds supplement the shared route, resource, and
cancellation tests; this does not admit arbitrary dense topology or another Mermaid family.

These are cohesion boundaries, not line-count exemptions. Repository review must reopen U30 if a
second independent transaction, encoding lifecycle, or fallback policy is added to either retained
root.

## New-Family Admission Method

R34 requires positive evidence. For each candidate, an evaluation must name a user task, small,
typical, and dense source fixtures, the spatial fact a reader should recover, the information gain
over a field-complete StructuredText baseline, and the narrow/dense failure policy. Views at 80,
100, and 120 columns must exist and remain scannable.

The R34 admission experiment consumed the real typed models for the 12 fixtures below and created
bounded 7-bit prototypes solely for the one-time decision gate. The prototype implementation was
never linked from the production dispatcher and was removed at closeout after all four candidates
were rejected. The retained matrices are the decision record; they are not a standing renderer or
an executable compatibility surface.

The comparison is deliberately fact-based:

- Railroad counts typed choice, optional, and repetition operators and asks whether the candidate
  represents them as connected rail topology rather than only as words.
- Requirement counts typed relations and separately rejects repeated node placements that turn a
  convergence into independent tree copies.
- Ishikawa counts every typed parent-child edge and asks whether each edge is connected to the
  effect/spine projection.
- Quadrant counts distinct typed point positions after width-dependent quantization; the exact
  point table is the lossless StructuredText baseline, not credit for spatial recovery.

For every matrix row the StructuredText baseline recovers all facts in the denominator. "Gain"
is Yes only when the prototype also recovers the topology, the spatial pattern is non-trivial, and
the view is more scannable than that baseline. A positive small or typical result is retained as
design evidence, but it cannot compensate for a failed required semantic or dense case. All 36
prototype views fit their stated width without clipping.

<a id="railroad-r34"></a>
## Railroad R34 Disposition

- Representative user task: inspect grammar sequence, alternatives, optionals, and repetition
  cardinality without opening a browser.
- Small fixture: `fixtures/railroad/upstream_cypress_railroad_spec_renders_a_simple_rule_001.mmd`.
- Typical fixture:
  `fixtures/railroad/upstream_cypress_railroad_spec_renders_sequences_and_choices_002.mmd`.
- Dense fixture:
  `fixtures/railroad/upstream_cypress_railroad_spec_renders_multiple_rules_in_one_diagram_004.mmd`.
- Spatial fact required for admission: every entry-to-exit path must preserve ordered sequence,
  branch alternatives, optional bypasses, repetition bounds, and separators.
- StructuredText baseline: a recursive grammar report can disclose the typed AST, but it does not
  make alternative paths or loop cardinality more scannable and therefore receives no spatial
  credit.
- Candidate prototype: expand alternatives into entry-to-exit rows. This makes choices visible,
  but repetition is still a textual `loop[min..max]` token rather than a connected back edge. The
  prototype treats at most 12 expanded rows as scannable; the dense grammar expands to 24 rows and
  repeats common prefixes at every width. The 12-row threshold is an explicit candidate policy,
  not a claim about all future rail layouts.

| Case | Width | Spatial facts | Topology recoverable | Gain over StructuredText | Observation |
| --- | ---: | ---: | --- | --- | --- |
| Small | 80 | 0/0 | Yes | No | one linear route adds no scan advantage over the grammar record |
| Small | 100 | 0/0 | Yes | No | one linear route adds no scan advantage over the grammar record |
| Small | 120 | 0/0 | Yes | No | one linear route adds no scan advantage over the grammar record |
| Typical | 80 | 3/5 | No | No | 3/5 choice/optional/repetition operators are spatial; repetition remains a text token |
| Typical | 100 | 3/5 | No | No | 3/5 choice/optional/repetition operators are spatial; repetition remains a text token |
| Typical | 120 | 3/5 | No | No | 3/5 choice/optional/repetition operators are spatial; repetition remains a text token |
| Dense | 80 | 4/7 | No | No | 4/7 choice/optional/repetition operators are spatial; repetition remains a text token; 24 route rows also duplicate shared prefixes |
| Dense | 100 | 4/7 | No | No | 4/7 choice/optional/repetition operators are spatial; repetition remains a text token; 24 route rows also duplicate shared prefixes |
| Dense | 120 | 4/7 | No | No | 4/7 choice/optional/repetition operators are spatial; repetition remains a text token; 24 route rows also duplicate shared prefixes |

The dense output is byte-identical at 80, 100, and 120 columns because its longest row already
fits at 80; extra width does not repair the missing loop geometry or the 24-row expansion:

```text
json:
  `--o--<element>--o
element:
  +--o--<object>--o
  +--o--<array>--o
  +--o--<string>--o
  +--o--<number>--o
  +--o--[true]--o
  +--o--[false]--o
  `--o--[null]--o
object:
  +--o--[{]--bypass--[}]--o
  `--o--[{]--<member>--loop[0..*]([,]--<member>)--[}]--o
array:
  +--o--[[]--bypass--[]]--o
  `--o--[[]--<element>--loop[0..*]([,]--<element>)--[]]--o
member:
  `--o--<string>--[:]--<element>--o
number:
  `--o--loop[1..*](<digit>)--o
digit:
  +--o--[0]--o
  +--o--[1]--o
  +--o--[2]--o
  +--o--[3]--o
  +--o--[4]--o
  +--o--[5]--o
  +--o--[6]--o
  +--o--[7]--o
  +--o--[8]--o
  `--o--[9]--o
```

Disposition: **Unsupported**. The prototype demonstrates some choice-path value, but it fails the
typed repetition topology and dense scannability requirements. Reopen with connected loop rails
and a layout that shares prefixes instead of route enumeration.

<a id="requirement-r34"></a>
## Requirement R34 Disposition

- Representative user task: trace which elements satisfy, verify, refine, derive, contain, copy, or
  trace requirements while inspecting requirement id, text, risk, and verification method.
- Small fixture: `fixtures/requirement/basic.mmd`.
- Typical fixture: `fixtures/requirement/relations.mmd`.
- Dense fixture: `fixtures/requirement/upstream_docs_requirementdiagram_larger_example_010.mmd`.
- Spatial fact required for admission: each typed relation kind and direction must remain attached
  to the correct source and target while node fields remain inspectable exactly once.
- StructuredText baseline: requirement records plus a typed edge list can be lossless, but a list is
  not evidence that traceability is easier than reading those records directly.
- Candidate prototype: expand outgoing relations as connected trees. The one-edge view is exact but
  no easier than the edge record. The dense fixture draws all eight relation facts once, but
  `test_req2` and `test_req5` appear in separate branches instead of showing the two convergences.

| Case | Width | Spatial facts | Topology recoverable | Gain over StructuredText | Observation |
| --- | ---: | ---: | --- | --- | --- |
| Small | 80 | 0/0 | Yes | No | 0 relation adds no scan advantage over the typed edge record |
| Small | 100 | 0/0 | Yes | No | 0 relation adds no scan advantage over the typed edge record |
| Small | 120 | 0/0 | Yes | No | 0 relation adds no scan advantage over the typed edge record |
| Typical | 80 | 1/1 | Yes | No | 1 relation adds no scan advantage over the typed edge record |
| Typical | 100 | 1/1 | Yes | No | 1 relation adds no scan advantage over the typed edge record |
| Typical | 120 | 1/1 | Yes | No | 1 relation adds no scan advantage over the typed edge record |
| Dense | 80 | 8/8 | No | No | 8/8 edges are present, but 2 repeated placements (test_req2, test_req5) hide global node identity |
| Dense | 100 | 8/8 | No | No | 8/8 edges are present, but 2 repeated placements (test_req2, test_req5) hide global node identity |
| Dense | 120 | 8/8 | No | No | 8/8 edges are present, but 2 repeated placements (test_req2, test_req5) hide global node identity |

The dense output is also identical at all three widths; width cannot turn copied tree nodes into
shared relation endpoints:

```text
[test_entity]
`-- satisfies --> [test_req2]
[test_entity2]
`-- copies --> [test_req]
    +-- traces --> [test_req2] (repeat)
    `-- contains --> [test_req3]
        `-- contains --> [test_req4]
            `-- derives --> [test_req5]
                `-- refines --> [test_req6]
[test_entity3]
`-- verifies --> [test_req5] (repeat)
```

Disposition: **Unsupported**. The prototype preserves relation records but does not provide a
global node-owned graph, so it adds no traceability advantage over the lossless edge list. Reopen
with shared endpoints, direction-aware layout, and Requirement-owned relation labels/markers.

## Requirement Spatial Admission

Reopened: 2026-11-17, against the current canonical model and selected Mermaid `12.3.0` semantics.
Requirement now has Partial Diagrammatic output for unambiguous declared endpoints. The historical
tree prototype above remains rejected; the production adapter uses one global graph and does not
copy shared nodes into independent branches.

Each declaration has an R requirement or N element key. Geometry shows that key and the wrapped
name, while complete field records follow the graph. Each relationship keeps its kind and source/
target identities. Contains uses a solid line with a source circle and no target arrow; other
kinds use dotted target arrows. The circle approximates Mermaid's circled plus. Unknown directions
or kinds, ambiguous names, unresolved endpoints, and empty models select honest StructuredText
primaries. Bounded routing failures remain Strict diagnostics or Plain Adaptive record recovery.

`crates/merman-ascii/tests/requirement_model.rs` requires small, typical, and dense sources to remain Diagrammatic
Primary at 80, 100, and 120 columns, in ASCII and Unicode. The small verification pair keeps node
fields inspectable; the typical three-node view shows containment and a shared verified target;
the dense source is the same upstream larger example used by R34. Its two convergences are now
visible, every node appears once, and all eight typed relations remain attached to their endpoints.
Complete attributes in the records are the same facts available in the record-only baseline.
The independent route oracle separately checks every contact, marker, label, path contribution,
and final paint in both canonical axes and structural charsets.

The real CLI replay measures complete output, including records, rather than only its grid:

| Source and reading task | Complete record baseline | 80 columns | 100 columns | 120 columns |
| --- | --- | --- | --- | --- |
| Small: one requirement verified by a test-suite element | 79 × 13 | 79 × 28 | 79 × 28 | 79 × 28 |
| Typical: containment and a second contributor to the same requirement | 79 × 17 | 79 × 32 | 79 × 32 | 79 × 32 |
| Dense: six requirements, three elements, eight typed relations | 79 × 40 | 79 × 91 | 79 × 91 | 79 × 91 |

All nine width cases and both structural charsets are Diagrammatic Primary without fallback.
The dense graph retains all seven kinds and both shared targets; the small graph alone offers
little scan advantage, while its records remain the shorter single-relation view. The larger
graph resolves R34's concrete shared-identity failure. The 11 distinct Requirement sources in
the frozen Trident DaveBench extraction also complete in both charsets at 80 columns. This is a
local completion diagnostic, not an official Trident ranking or a family-quality oracle.

The map adds spatial traceability and vertical reading cost; the records remain the shorter audit
view. Admission does not claim arbitrary dense-graph readability or a browser-shaped requirement
box. The [Requirement support note](ascii/REQUIREMENT_SUPPORT.md) owns the current
field, identity, encoding, viewport, and resource boundary. Existing defaults and graph planning
allowances are unchanged. Neither accepted terminal reference supplies a Requirement quality oracle.

## Pie Proportion Admission

Admitted: 2026-11-17, against canonical Pie sections and selected Mermaid `12.3.0` semantics.
The explicitly named **Pie proportions** view uses independent bars on one 0–100% scale instead
of circular geometry. Source order, zero and tiny sections, and the denominator of all values
remain intact. Complete keyed labels, exact numeric values, and metadata follow the chart.

The parser-backed small, typical, and dense cases in
`crates/merman-ascii/tests/pie_model.rs` remain Diagrammatic Primary in both structural charsets
at every required width. Actual CLI output includes the complete records in these measurements:

| Source and reading task | Complete record baseline | 80 columns | 100 columns | 120 columns |
| --- | --- | --- | --- | --- |
| Small: compare Dogs and Cats | 75 × 6 | 75 × 14 | 75 × 14 | 75 × 14 |
| Typical: compare Read/Write/Delete with `showData` | 75 × 7 | 75 × 16 | 75 × 16 | 75 × 16 |
| Dense: eleven categories including tiny and zero values | 75 × 15 | 75 × 33 | 75 × 33 | 75 × 33 |

The fixed scale makes relative magnitudes visible while the record baseline remains shorter.
Independent filled-cell checks bound quantization error to half a cell and require common bar
origins. Exact integer threshold comparisons cover ties and their adjacent binary64 values,
subnormals, accumulator carry, and totals that would overflow f64. Empty, all-zero, negative, or
non-finite borrowed models use complete StructuredText primaries with an explicit reason.

The [Pie support note](ascii/PIE_SUPPORT.md) owns label, numeric, metadata, encoding, viewport,
and resource details. Existing budgets remain unchanged. The inspected `mermaid-ascii` references
provide no Pie output oracle. Trident label/completion replays do not independently prove this
bar-and-record view's proportional fidelity; executable geometry checks own that claim.

<a id="ishikawa-r34"></a>
## Ishikawa R34 Disposition

- Representative user task: follow an observed effect through major causes into nested root causes.
- Small fixture:
  `fixtures/ishikawa/upstream_cypress_ishikawa_spec_4_should_render_with_a_single_cause_004.mmd`.
- Typical fixture:
  `fixtures/ishikawa/upstream_cypress_ishikawa_spec_1_should_render_a_simple_ishikawa_diagram_001.mmd`.
- Dense fixture:
  `fixtures/ishikawa/upstream_cypress_ishikawa_spec_3_should_render_with_deeply_nested_causes_003.mmd`.
- Spatial fact required for admission: the effect/spine, each parent-child edge, sibling ownership,
  and source order must remain recoverable as one connected projection.
- StructuredText baseline: an indented outline can preserve the tree, but the plan explicitly does
  not treat indentation alone as a fishbone diagram or as evidence of additional spatial value.
- Candidate prototype: alternate first-level causes around an effect spine and attach direct
  children to each branch label. This is useful for the typical two-level case, but the recursive
  dense fixture has four deeper edges that never receive a connector.

| Case | Width | Spatial facts | Topology recoverable | Gain over StructuredText | Observation |
| --- | ---: | ---: | --- | --- | --- |
| Small | 80 | 1/1 | Yes | No | one cause/effect edge adds no scan advantage over the two-line outline |
| Small | 100 | 1/1 | Yes | No | one cause/effect edge adds no scan advantage over the two-line outline |
| Small | 120 | 1/1 | Yes | No | one cause/effect edge adds no scan advantage over the two-line outline |
| Typical | 80 | 4/4 | Yes | Yes | all 4 cause edges are connected around the effect spine |
| Typical | 100 | 4/4 | Yes | Yes | all 4 cause edges are connected around the effect spine |
| Typical | 120 | 4/4 | Yes | Yes | all 4 cause edges are connected around the effect spine |
| Dense | 80 | 5/9 | No | No | 5/9 parent-child edges are connected; descendants below depth two lose ownership |
| Dense | 100 | 5/9 | No | No | 5/9 parent-child edges are connected; descendants below depth two lose ownership |
| Dense | 120 | 5/9 | No | No | 5/9 parent-child edges are connected; descendants below depth two lose ownership |

The 80-column dense view uses a 61-cell spine; the 100- and 120-column views both use the bounded
64-cell spine. Their only difference is three extra spine cells, so all three lose the same four
deep edges:

```text
                                      Disk, Memory / Hardware
                                                            \
==============================================================> [Server Outage]
                                                            /
                                               Bug \ Software
[prototype omits 4 deeper edge(s)]
```

```text
                                         Disk, Memory / Hardware
                                                               \
=================================================================> [Server Outage]
                                                               /
                                                  Bug \ Software
[prototype omits 4 deeper edge(s)]
```

Disposition: **Unsupported**. The positive typical result confirms that fishbone geometry can be
useful in a terminal, but the candidate fails recursive ownership on the source-backed dense case.
Reopen with a depth-bounded connected-tree plan; an appended outline cannot supply the missing
spatial edges.

<a id="quadrant-r34"></a>
## Quadrant R34 Disposition

- Representative user task: compare products or campaigns by relative x/y position and recover
  exact quadrant membership.
- Small fixture: `fixtures/quadrantchart/stress_quadrantchart_batch1_boundaries_001.mmd`.
- Typical fixture:
  `fixtures/quadrantchart/upstream_cypress_quadrantchart_spec_should_render_a_complete_quadrant_chart_002.mmd`.
- Dense fixture:
  `fixtures/quadrantchart/stress_quadrantchart_batch1_dense_points_overlap_003.mmd`.
- Spatial fact required for admission: axes, quadrant ownership, relative x/y order, boundaries, and
  colliding point identities must remain recoverable; exact coordinates must also be disclosed.
- StructuredText baseline: an exact point table preserves coordinates and quadrant assignment, but
  without a grid it provides no visual position advantage.
- Candidate prototype: reserve the disclosure area and quantize points into a
  `viewport_width / 2 - 12` grid (28, 38, or 48 cells at the required widths), then append an exact
  point table. Boundaries and the typical campaign distribution remain distinct. In the dense fixture,
  the nine typed positions occupy only two cells at every width because all three y values quantize
  to the same row; the grid cannot recover their relative y order.

| Case | Width | Spatial facts | Topology recoverable | Gain over StructuredText | Observation |
| --- | ---: | ---: | --- | --- | --- |
| Small | 80 | 5/5 | Yes | Yes | all 5 point positions and quadrants remain spatially distinct |
| Small | 100 | 5/5 | Yes | Yes | all 5 point positions and quadrants remain spatially distinct |
| Small | 120 | 5/5 | Yes | Yes | all 5 point positions and quadrants remain spatially distinct |
| Typical | 80 | 6/6 | Yes | Yes | all 6 point positions and quadrants remain spatially distinct |
| Typical | 100 | 6/6 | Yes | Yes | all 6 point positions and quadrants remain spatially distinct |
| Typical | 120 | 6/6 | Yes | Yes | all 6 point positions and quadrants remain spatially distinct |
| Dense | 80 | 2/9 | No | No | 2/9 distinct grid positions remain; 9 points collide and their relative order is recoverable only from the exact table |
| Dense | 100 | 2/9 | No | No | 2/9 distinct grid positions remain; 9 points collide and their relative order is recoverable only from the exact table |
| Dense | 120 | 2/9 | No | No | 2/9 distinct grid positions remain; 9 points collide and their relative order is recoverable only from the exact table |

The dense plot rows below are the actual 80-, 100-, and 120-column evaluator views. `*` means
multiple point identities share one terminal cell. The exact table is identical in all three views
and is shown once after the grids:

```text
80 columns / 28 plot cells
+----------------------------+
|             |              |
|             |              |
|             |              |
|             |              |
|-------------+**------------|
|             |              |
|             |              |
|             |              |
|             |              |
+----------------------------+
```

```text
100 columns / 38 plot cells
+--------------------------------------+
|                  |                   |
|                  |                   |
|                  |                   |
|                  |                   |
|------------------+**-----------------|
|                  |                   |
|                  |                   |
|                  |                   |
|                  |                   |
+--------------------------------------+
```

```text
120 columns / 48 plot cells
+------------------------------------------------+
|                       |                        |
|                       |                        |
|                       |                        |
|                       |                        |
|-----------------------+**----------------------|
|                       |                        |
|                       |                        |
|                       |                        |
|                       |                        |
+------------------------------------------------+
```

```text
points (exact):
1 A-09 x=0.540 y=0.540 Q1
2 A-08 x=0.530 y=0.540 Q1
3 A-07 x=0.520 y=0.540 Q1
4 A-06 x=0.540 y=0.530 Q1
5 A-05 x=0.530 y=0.530 Q1
6 A-04 x=0.520 y=0.530 Q1
7 A-03 x=0.540 y=0.520 Q1
8 A-02 x=0.530 y=0.520 Q1
9 A-01 x=0.520 y=0.520 Q1
```

The exact disclosure lists all nine labels and coordinates, but that recovery belongs to the
StructuredText baseline. It cannot turn two occupied cells into nine spatially distinct points.

Disposition: **Unsupported**. Small and typical charts show real terminal value, but the current
candidate fails dense positional recovery at all required widths. Reopen with a collision strategy
that preserves relative order without relying on the point table for the missing spatial facts.

## Binding Decision

Railroad, Ishikawa, and Quadrant remain present in the exhaustive runtime
capability metadata with `semantic_coverage = null`, `primary_projection = none`, and derived
`support_level = unsupported`. They remain absent from both supported-output and diagrammatic lists.
The typed dispatch returns `UnsupportedDiagram`; there is no dispatcher stub, summary-only shortcut,
binding/Web advertisement, or fixture-output artifact to mistake for admission.

The test `crates/merman-ascii/tests/candidate_admission.rs` binds the current runtime capability,
catalog, representative tracked fixtures, and explicit unsupported dispatch. The historical
80/100/120 prototype measurements above remain an auditable decision record, but are intentionally
not re-executed as part of the standing test suite.
Requirement's later production admission is covered by its family tests and complete host
capability integration; the historical unsupported dispatcher assertion no longer applies to it.
