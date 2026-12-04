# merman-elk-layered

[![Crates.io](https://img.shields.io/crates/v/merman-elk-layered.svg)](https://crates.io/crates/merman-elk-layered) [![Documentation](https://docs.rs/merman-elk-layered/badge.svg)](https://docs.rs/merman-elk-layered) [![License](https://img.shields.io/badge/license-EPL--2.0-59636e.svg)](https://github.com/Latias94/merman/blob/main/crates/merman-elk-layered/LICENSES/EPL-2.0.txt)

`merman-elk-layered` is the source-backed Eclipse ELK layered layout port used by `merman-layout-elk`.

> **Implementation and license boundary:** Mermaid applications should enable `layout-elk` on [`merman`](https://crates.io/crates/merman), not depend on this crate directly. This crate is isolated because its translated Eclipse ELK source is licensed under EPL-2.0.

This crate is intentionally separate from the rest of the workspace because the Eclipse ELK sources are licensed under EPL-2.0. Source-port work in this crate must preserve upstream source references and keep algorithm translations inside this EPL-2.0 boundary.

Port provenance baselines:

- Mermaid adapter used when this port was admitted: https://github.com/mermaid-js/mermaid/blob/41646dfd43ac83f001b03c70605feb036afae46d/packages/mermaid-layout-elk/src/render.ts
- elkjs: https://github.com/kieler/elkjs/tree/a8304cf79fde75bc2ab1a89d28320f53f8637436
- Eclipse ELK: https://github.com/eclipse-elk/elk/tree/62d5909f96fad541bc101ad52dabaece6b7eab7e

These are the translated port's historical derivation points, not the workspace's current Mermaid baseline. The current adapter revision is pinned by [`merman-layout-elk`](https://github.com/Latias94/merman/blob/main/crates/merman-layout-elk/src/lib.rs) and [`REPOS.lock.json`](https://github.com/Latias94/merman/blob/main/tools/upstreams/REPOS.lock.json).

The Mermaid 12.3 engine unit compares the existing supported surface with published elkjs
0.12.0. [The source delta and verification handoff](https://github.com/Latias94/merman/blob/main/crates/merman-elk-layered/MERMAID_12_3_DELTA.md) records actual
behavior changes, additional runtime evidence, the Java-source mapping limit and unclosed
options. Historical 0.9.3 measurements below retain their original identities.

The crate contains the production layered graph, option model, processor assembly, and layout phases used by `merman-layout-elk`. Corrections and new behavior must continue to follow the pinned Eclipse ELK sources rather than approximating fixture output.

Additional ELK algorithm translations stay in this existing EPL-2.0 crate so they share its
license and caller-owned work-control boundary. They do not introduce a second feature or
budget system. A kernel entry point alone does not advertise Mermaid renderer support;
adapter dispatch and compound integration are admitted separately.

## Connected components

The flat layered executor follows `ComponentsProcessor` and `SimpleRowGraphPlacer`:
DFS component order, shared Java random state, priority/area ordering, and row packing.
It preserves input node and edge indices while remapping processor-created dummies,
ports, labels, and self-loop references. Root padding and minimum size apply only after
packing; component spacing follows the layered base spacing. The source mappings are
in `src/components.rs`, within this crate's existing EPL-2.0 boundary.

`INCLUDE_CHILDREN` uses the compound executor and does not split components, including
when the input has no nested nodes. Single-graph barycenter sweeps keep that executor's
random and ordering behavior while charging actual attempts and sweeps. Nested graphs,
greedy sweeps, and model-order crossing scores retain hierarchy-wide admission. Free or
side-fixed external-port component grouping is not implemented by the flat executor;
it returns a typed error rather than substituting SimpleRow packing.

## Layer assignment

The layered pipeline supports `NETWORK_SIMPLEX`, `LONGEST_PATH`, `LONGEST_PATH_SOURCE`,
`COFFMAN_GRAHAM`, `MIN_WIDTH`, `STRETCH_WIDTH`, and `INTERACTIVE`. The six additional
strategies are translated from the same Eclipse ELK revision above and checked against
elkjs 0.9.3 phase outputs. Their source references live beside the implementations in
`src/p2layers/`.

Adaptive layering searches honor the caller's work control. Stretch-width rejects mixed
zero and positive normal-node heights with a typed error because the upstream normalization
can make its retry loop nonterminating. An interrupted assignment does not commit partial layers.

## Input model order

For `NODES_AND_EDGES` and `PREFER_NODES`, a layer with distinct nodes and a model order on
every node can be stably sorted by that order. The merge sort preserves the incoming order of
ties and bounds a layer of width `n` to `O(n log n)` sorting work and `O(n)` scratch. The caller
admits the two index buffers and a checked bound on merge writes before each sort, then pays for
each comparison. This changes the work needed to admit eligible layers under a caller's ceiling.
Layers with missing keys or repeated nodes, edge-priority ordering and port ordering use their
existing relation-based comparison schedules.

## Node placement

NetworkSimplex supports the node-level `PORT_POSITION` flexibility used for Mermaid 12
containers. It preserves fixed or crowded ports, builds separate corner and port constraints
for flexible nodes, and applies source path-straightening rules. This property belongs to
the container node in its parent graph; it is not inherited by the container's children.
The implementation and elkjs 0.9.3 geometry evidence live in `src/p4nodes/network_simplex.rs`.

## Packing kernels

`algorithms::box_layout` translates the SIMPLE mode of Eclipse ELK's
[`BoxLayoutProvider`](https://github.com/eclipse-elk/elk/blob/62d5909f96fad541bc101ad52dabaece6b7eab7e/plugins/org.eclipse.elk.core/src/org/eclipse/elk/core/util/BoxLayoutProvider.java).
It packs measured rectangles, supports the target container expansion behavior, and returns
content translations separately. It does not route edges or consume randomness. Grouped
packing modes are outside Mermaid 12's exposed configuration and are not advertised.

## Force and Stress kernels

`algorithms::force` translates the Fruchterman-Reingold and Eades models from the pinned
`org.eclipse.elk.alg.force` sources. `algorithms::stress` translates Stress majorization,
including the source's Force initialization, fixed nodes, dimension selection, and desired
edge lengths. Both share source import, component ordering/packing, label placement and
rectangle endpoint clipping. `merman-layout-elk` integrates both kernels into Mermaid root
and container dispatch, including provider-specific title sizing and compound scope scheduling.

The kernels consume the caller's work control and resolved Java seed. Stress admits its
quadratic distance/weight storage before allocation. Force rejects coincident coordinates
when floating-point precision prevents the source jitter from making progress, and charges
repeated edge/label work as well as particle pairs. Numerical and interruption errors leave
caller inputs unchanged. Self loops are omitted as in the source importer. Force bend
particles are not exposed by Mermaid 12 and are outside these entry points.

Tests in `src/algorithms/{force,stress}/tests.rs` compare with actual elkjs 0.9.3 outputs,
including components, cycles, interactive inputs, labels, and clipped endpoints. Stress
callers supply effective label options (its upstream default is inline placement).

## Tree, packing, and overlap-removal kernels

The same source boundary now contains the remaining Mermaid 12 algorithm kernels:

- `algorithms::mrtree`: source DFS treeification, Walker placement, component packing,
  and AvoidOverlap routing, including long edges and cycle channels in all four directions.
- `algorithms::radial`: the default Eades radial placement, node-size wedges, radius extension,
  and rectangle clipping. It retains the source's first-root and disconnected-node behavior;
  reachable cycles fail explicitly instead of exhausting the call stack. Mermaid selects this
  algorithm only for containers, not through a root `elk.radial` registration.
- `algorithms::rectpacking`: greedy width approximation, block/stack compaction, repeated
  compaction and equal whitespace expansion. It preserves the provider's explicit `trybox`
  branch. Mermaid's `SCANLINE` option is not a selected ELK enum value and resolves to GREEDY in
  the selected elkjs 0.12.1 runtime. Container dimensions and content translations are returned.
- `algorithms::spore_overlap`: scanline detection, source Bowyer-Watson triangulation,
  minimum spanning tree growth and straight-edge clipping. Source hash-bucket traversal is
  preserved for equal-cost edge choices. Duplicate centers use an explicitly supplied random
  stream; the kernel never reads process randomness. Unrepresentable jitter is a typed error.

These entry points consume measured geometry and work control. Source-specific sorting,
optimization or compaction options that the Mermaid adapter does not emit are not advertised.
Node micro layout, compound scheduling, label translation and renderer dispatch still belong
at the adapter boundary. Tests compare actual elkjs 0.9.3 node coordinates, dimensions and
routes, alongside scoped cancellation and numeric-boundary cases.

## Random seed authority

Eclipse ELK uses `randomSeed = 0` as an unseeded `new Random()` request. This source port does not read time or process randomness for that branch. A graph must either retain a nonzero source seed or be imported with an `OperationSeed` before a configurator or pipeline entry point executes.

`import_graph_with_operation_seed` derives a Java seed from the owning operation seed, stable graph path, and configuration invocation without rewriting the source option. Raw callers use `import_graph`; every public execution entry rejects the sentinel at the configuration boundary. Individual translated phase helpers are crate-private, so no caller can bypass that boundary with a raw graph.

See [LICENSES/EPL-2.0.txt](https://github.com/Latias94/merman/blob/main/crates/merman-elk-layered/LICENSES/EPL-2.0.txt) for the governing license text.
