# ADR 0106: Shoal Aesthetic Core and Layout Architecture

- Status: accepted for the main development line on 2026-11-26
- Relates to: [ADR 0099](0099-model-and-source-boundaries.md), [ADR 0102](0102-native-theme-v2.md)
- Does not change: Mermaid parity backends (`dagre` / `elk`), `#![forbid(unsafe_code)]`, zero-dependency purity of `merman-layout-shoal`, or bounded `WorkControl` guarantees

## Context

`merman-layout-shoal` has established strong engineering invariants: deterministic output, zero `unsafe` code, zero external crate dependencies, bounded cooperative work (`WorkControl`), hybrid adaptive cycle breaking, exterior feedback corridors, mental-map stability via weighted PAVA, and validation of overlap and terminal clearance.

However, visual quality evolved primarily through post-hoc passes targeting individual witness fixtures rather than a single top-down aesthetic model. As a result:

1. `merman-layout-shoal` expanded past 36k lines with duplicated obstacle-clearance indices and unpooled temporary buffers in `refine`, `routing`, and `hub`.
2. Solver and painter operate under a fractured contract: unmarked endpoints report synthetic `LEAD` length during layout, `route_paint` speculatively strips solver guards via `expand_terminal_sweeps`, and shape contour insets (notably diamonds and ellipses) are invisible during label and curve placement.
3. Local heuristics conflict on basic flowcharts (for example, `inline_labels` left off on Flowchart splits twin branches into single-gap `Free` vs. multi-gap `SuperGap`/`GapBoundary` curves with mismatched launch tangents and heights, while `sweep_handle_fraction` overshoots `0.50` up to `0.56` and causes vertical control-point inversion).
4. Completed aesthetic capabilities remain partially unwired (`CurveTerminals::Smooth` only on Flowchart; `inline_labels` and `compact_ranks` only on C4; `bus_routing` unused), and `spacing.edge = 4.0` forces ad-hoc `.max(12.0)` floors throughout the solver.
5. High-fan curved graphs (`fan-in-500`, `fan-out-500`) incur avoidable latency because `Curved` gaps exceeding `max_weighed_gap_pieces` fall into `greedy_tracks` (flattening radial curves onto a shared shelf and doubling cubics) and `route_paint` runs full BVH cubic-obstacle subdivision on mathematically clear inter-rank gaps.
6. Non-flowchart families (Architecture, Swimlane, C4) rely on layered Sugiyama placement plus post-projection patches instead of domain-native placement models.

## Decision

Refactor Shoal around a unified **Aesthetic Core** spanning `merman-layout-shoal`, `merman-render-core`, and `merman-render`.

### 1. Seven-Level Aesthetic Priority Stack

All layout and routing conflicts resolve strictly in top-down priority order (higher levels supersede lower levels; each rule belongs to one owning stage):

1. **P0 — Geometric Honesty**: zero overlaps, zero obstacle piercings, zero collinear adhesion, and unobstructed arrows and labels (enforced by geometry validation).
2. **P1 — Structural Clarity**: minimum crossings, anchored cycle entry and straight spine preservation, and exterior feedback corridors for long back-edges.
3. **P2 — Minimal and Calm Curves**: straight lines over single S-curves over multi-cubic arches over orthogonal detours; every bend must have a geometric cause, with monotone non-inverting Bézier handles.
4. **P3 — Optical Balance and Sibling Uniformity**: centered single connections, symmetric forks/joins, uniform per-face turn start (`face_reach`), matched departure tangents and landing horizons for sibling branches on a shared face, and edge labels anchored at the optical midpoint of the visible shaft (accounting for contour inset and marker depth).
5. **P4 — Typographic and Spatial Rhythm**: proportional spacing across node, rank, and edge separation; compound titles yield to straight trunks by choosing crossing-free positions rather than bending edges or inflating boxes.
6. **P5 — Intent and Mental-Map Continuity**: preserve declaration order and mirrored orientation when crossing-neutral; stabilize unaffected coordinates during interactive edits.
7. **P6 — Restrained Compactness**: inline short edge labels, compact uneven ranks, and aspect-balanced component packing without degrading P0–P4 breathing room.

### 2. Single Geometric Source of Truth

Eliminate solver-painter guesswork across crate boundaries:

- **Lightweight Contour Hints**: extend `NodeSpec` with an optional zero-dependency analytical contour hint (`ShapeContourHint`: rectangle, rounded box, stadium, diamond aspect/slope, ellipse) so the solver accounts for real port inset and visible shaft length during routing and label placement.
- **Rank Constraints**. Flowchart and Swimlane preserve invisible `~~~` links in their semantic
  snapshots and use them for Shoal rank assignment and initial ordering. A constraint is projected
  to the nearest shared layout scope. It uses neither a route occurrence nor a port, dummy chain,
  label seat, or border stitch. Physical routes remain in their original relative occurrence order,
  and SVG styles and labels keep their authored edge indices.
- **Marker Footprint and Turn Distance**. Unmarked endpoints have zero marker footprint and zero
  marker turn distance. Render adapters pass the painter's contact-to-turn distance alongside the
  footprint. A direct layout caller can specify these distances with `EdgeSpec::set_marker_runways`.
  The solver sizes a shared face against its longest runway and emits the turn-start points.
  Flowchart, Swimlane, and Agentflow bind the emitted marker variant from the prepared edge style.
  Their transverse face demand covers the wider of the marker viewport and the shaft stroke.
- **Non-Inverting Curve Tension**: replace `sweep_handle_fraction` with a monotone function bounded in `[0.25, 0.48]` (stable near `0.46–0.48` on ordinary spans, relaxing toward `0.25` on wide fan-outs; never exceeding `0.50`).
- **Sibling Departure Symmetry**: remove the `KnotKind::Free` vs. `GapBoundary` tangent split for shared-face sibling branches, and prevent `super_gap` from stretching one twin branch past a sibling's landing horizon when both leave the same face into adjacent corridors.
- **Corridor Safety Proof**. Record a proved clearance radius in `corridor_clearance`, in drawing
  units. The canonical painter can use it for a curved edge when the stroke outset is known and
  smaller than the radius, the box and contour contacts coincide, and the edge has no stitches.
  Clean node-only bands can be certified within their component. Final label boxes and other
  edges' marker footprints constrain that radius, as does the space between packed components.
- **Solved-Route Recovery**. The painter tries the requested style and clearance first. If a
  detour fails, it tries a guarded straight or orthogonal polyline that can skip trapped interior
  knots while preserving border stitches and terminal runways. For each obstacle set it tries the
  full outset, lowers the node outset to the stroke outset, then checks hard obstacles at zero
  outset. It keeps marker and label clearance for the first set, then allows overlapping sibling
  markers on the same face, then checks node bodies and group titles alone. Each new obstacle set
  starts again at full outset. If zero-outset hard obstacles still block the route, painting
  returns `NoClearDetour`. Every retry debits the same operation's work meter. Standalone paints
  without an operation meter share a bounded detour budget across retries. Invalid geometry,
  allocation, work and sink errors end recovery immediately.

### 3. Single Evolving Native Default and Print-Grade Polish

Shoal evolves as one coherent default style; Mermaid parity layouts remain separate.

- **Proportional Spacing Scale**: recalibrate Shoal native defaults to a coherent ratio (such as `node: 44, rank: 48, edge: 14`, replacing `edge = 4.0`) and remove scattered `.max(12.0)` self-rescue clamps.
- **Universal Feature Activation**: enable `CurveTerminals::Smooth`, `inline_labels`, and `compact_ranks` by default across all directed Shoal families (Flowchart, Class, State, ER, Requirement, Usecase, C4), removing the hardcoded `CurveTerminals::Fixed` in shared `CanonicalRoutes`.
- **Decision Diamond Geometry**: adopt a wide proportional diamond (`~1.6:1`) in native Theme v2 layouts without asymmetric `+0.5 px` polygon bias. Route 2-way decision diamonds by visual grammar: use symmetric lower-shoulder twin S-curves in `Curved` mode (preserving single fluid visual grammar and mental-map stability when a third branch is added) and side-vertex single-bend departure in `Orthogonal` / `Rounded` mode when horizontally unobstructed.
- **Print-Grade SVG Co-Design**: place unpinned compound titles by evaluating `[TopLeft, TopRight, TopCenter]` against top-border crossings before bending edges; add background-blended title halos (`struckTitle`) when unavoidable, cross-fill edge casings (`edgeCasing`), and fill-aware ink selection (`overFills`).

### 4. Domain-Native Kernel Decomposition

Keep one public Shoal IR, `WorkControl`, geometry verifier, and `route_paint` contract, while decomposing internal placement into compact domain-appropriate kernels:

- **Layered Core**: Flowchart, State, Class, ER, Requirement, Usecase.
- **Grid Core**: Architecture (4-way port integer grid placement + group packing + Shoal orthogonal channel routing, replacing post-Sugiyama alignment patches).
- **Lane Core**: Swimlane keeps global ranks and port order while solving horizontal blocks and
  spacing within each lane. Cross-lane handoffs prefer a single corner and can use a lane-edge
  bypass when both elbows are blocked. Proper shaft crossings and shared terminal tracks are
  eligible. Label boxes and foreign marker footprints remain hard obstacles. `compound/lanes.rs`
  runs FitWidth-native in-root `(plain, margins)` convergence across bounded rounds: it retires
  virtual waypoints from accepted cross-lane handoffs (replacing deferred handoffs with oriented
  rank constraints) and adjusts lane-edge margins to match actual handoff demand, committing only
  when every deferred handoff routes again and either more handoffs succeed or the frame fits
  within the current extent. Overflowing `FitWidth` trials defer handoff refinement and
  convergence until width selection picks the winning root. Empty flow-depth bands close against
  the final routes, captions, and terminal runways in `compound/lanes/compact.rs`.
- **Card-Grid Core**: C4 (compact in-boundary card grid with straight-first and elbow-detour routing).

### 5. Complexity Control, Budget Consistency, Performance, and Geometry Validation

- **Correctness and Crossings Edge Cases**: preserve dense layer sentinel semantics (`u32::MAX`) in `prepare_layers` so dropped label sublayers never corrupt `g.inserted_ranks` monotonicity; canonicalize undirected segment endpoints `(a, b)` / `(b, a)` in `flat/crossings.rs` so reverse-collinear segments deduplicate under `compress_shared`; prevent `O(E^2)` degradation on unbundled high-fan edges under `LayoutDetail::Full`.
- **Proportional `WorkControl` Accounting**: index-accelerated sweeps and queries (`BvhIndex::sweep` in `flat/crossings.rs`, `hub::Clearance::allows`, and shared BVH traversals) charge `WorkControl` proportional to actual tree nodes visited and hits reported rather than legacy linear/quadratic full-scan counts, so large sparse graphs retain the full benefit of indexing under bounded budgets.
- **High-Fan Routing by Grammar**: when `RoutingStyle::Curved` encounters `ids.len() > max_weighed_gap_pieces`, skip `greedy_tracks` and emit single-cubic radial S-curves. For `RoutingStyle::Orthogonal` / `Rounded` unlabelled high-degree fans (degree >= 6), refactor `flat/bus.rs` onto shared `geom::Bvh<T>` and `face_reach` and enable it by default as the orthogonal comb-bus path (also serving Grid Core architecture buses).
- **Shared Read-Only BVH and Scratch Buffers**. Consolidate the four static obstacle indexes in
  `flat/route_scene.rs`, `ortho/visibility.rs`, `flat/hub.rs`, and `route_paint/clearance.rs` onto
  `merman_layout_shoal::geom::Bvh<T>`. The standalone `route-paint` feature uses a linear scan.
  Use `FxHashMap` for adapter endpoint lookup and defer edge identity materialization on the SVG
  path. Pool `refine`, `routing`, and `hub` scratch buffers in `LayoutScratch` and set the default
  `max_transpose_nodes` to `600`.
- **Geometry Validation**: extend aesthetic validation with quantitative geometry gates for `label_optical_balance_ratio`, `max_s_curve_handle_ratio <= 0.50`, `max_s_curve_flatness <= 3.5` (preventing pancake sweeps in shallow inserted-label slits and guard-heavy compound gaps, with interior cluster gaps preserving local sweeps), `max_corner_arm_px <= 16.0` on bounded orthogonal/grid routes, `max_corner_arm_ratio <= 3.05` (preventing unbounded right-angle curved corners from bowing long straight corridors into banana arcs), `micro_kink_count == 0` across `<= 2.05 px` offsets on curved, rounded, and step routes (enforcing pitch-aware de-jitter and boundary alignment), `face_turn_coherence`, `sibling_departure_symmetry` (enforced across both inline labels and forced label sub-ranks by anchoring sibling horizon to the first physical stop), and `large_fan_cubic_ratio <= 1.05`. Enforce these gates across the real product matrix (Mermaid default and Native Theme v2 `studio`, `Curved` and `Rounded` grammars, and flat, nested-compound, Architecture Grid Core, and C4 Card-Grid families).

## Implementation notes

- Shoal hand-drawn geometry derives a seeded RoughJS stream from the diagram seed and the
  shape or edge occurrence. Repeated shapes get independent strokes, and a node measured for
  viewport bounds uses the same identity as its emitted outline. Compatibility renderers retain
  Mermaid's original seeded and shared fallback streams.
- Shoal's built-in deterministic text route for Class, State, and ER uses calibrated proportional
  widths and a bold adjustment. The operation records the selected profile and honors explicit
  host and custom measurement routes. These families let positive-size Shoal HTML viewports paint
  glyph overhangs. The static SVG fallback carries the overflow policy into the lowered label.
- Compound groups reserve perpendicular wall inset at least equal to `corner_clearance` whenever an unpinned outer corridor hugs a group boundary, eliminating forced border-stitch Z-bends when `cluster_padding < corner_clearance`.
- Grid Core and Card-Grid align perpendicular group-border crossings to the inner terminal's outward lead corridor (avoiding hook overshoots), respect `node.anchor_y` when preserving straight aligned direct connections against off-axis or occluded peers, and adapt `TitlePosition::TopAuto` across `[TopLeft, TopRight, TopCenter]` before routing.

- Adjacent real-node bands in a flat DAG can certify their gap independently. For an unlabelled
  edge, the final label boxes can narrow or revoke that certificate after label placement and rank
  compaction. The Flowchart painter builds the obstacle inventory and index on the first fallback
  query.
- Classic Shoal Flowchart and State HTML labels measure the same horizontal padding they paint.
  Curved diamond departures can try inline placement when the exposed shoulder provides room,
  subject to the final checks against the contour, adjacent strokes, and marker boxes.
- Compact State end circles can accept incoming LR and RL routes on their top and bottom faces.
  Parallel occurrences can share a symmetric slot sequence across the two endpoint faces. Authored
  port hints and occupied neighboring slots constrain both adjustments.
- Architecture and C4 share obstacle queries, group stitches, and the gutter fallback. The layered
  and Architecture kernels share the orthogonal comb geometry and its corner guards. After the
  ordinary routes are complete, an Architecture scope with a single unlabelled fan on opposing
  faces can adopt a shared crossbar using surplus work. The grid router requires an unmarked hub,
  compatible hub offsets, distinct leaf tracks, and clearance for every span, corner, and leaf
  marker. It replaces the whole fan together.
- Architecture group endpoints retain their authored child as a placement anchor. The grid
  router projects a service's row or column onto the group face. A junction contributes a routed
  interior shaft that meets the exterior shaft at the same group contact. The exterior shaft
  retains its marker positions, and the SVG viewport includes both parts.
- Grid captions share a drawing-wide obstacle scene. C4 wraps long relationship captions and seats
  technology rows using measured text extents. Card gutters budget those extents along both axes.
  Parallel labeled relations between the same boundaries reserve extra room on the first natural-width
  solve. FitWidth starts with the narrower gutters and deducts both the diagram margins and the
  resolved canvas padding. Native cards can move automatic contacts to another face when the
  preferred face cannot separate their leads. If extra gutter space cannot resolve congestion,
  the card grid tries a stable endpoint order for port allocation and routing. Final checks against
  painted shafts keep rescued captions closest to their own relation. Each shaft cuts out the union
  of the caption envelopes it crosses. Classic Shoal relation markers use the resolved shaft ink,
  including per-relation overrides. Dark Mermaid palettes supply the default relation and
  boundary-title ink.
- Native curved card-grid routes first try routing with extra clearance at boundary titles. The
  quarter-circle's diagonal inset, `radius * (1 - 1/√2)`, leaves room to round an elbow beside the
  title corner. If the extra clearance prevents routing, the router retries with ordinary shaft
  clearance. The painter checks the resulting arcs against the title obstacle.
- Card-grid recovery reuses the scope's wall index. It checks candidate middle segments against
  other relations' marker runways while preserving terminal leads. On a transparent canvas, native
  C4 themes give automatic relationship labels the shared translucent backing and use two tones within the
  reserved shaft and arrow footprints. Authored relation colors retain their original paint.
- When all top title anchors intersect automatic compound ports, Shoal reserves shoulder space
  and solves the group's contacts again. With a single lane on the title face, the shoulder moves
  the title and shell away from the content trunk so the interior route can stay straight. Fixed
  contacts still have a title halo when a route must pass through the title.
- The canonical painter tests step crossbars against the placed obstacle inventory after preparing
  the route sections. A bounded rectilinear detour handles a blocked step while keeping border
  stitches and marker leads fixed. Card-grid captions use shaft cutouts for crowded gutters, so
  the painter protects their node and title obstacles independently of relationship captions.
- A steep curved offset can use two rounded corners around a clear crossbar. Each candidate clears
  both the obstacle inventory and the corner control curves. The painter classifies the offset
  after applying the terminal lead distances, so ordinary sweeps can retain their corridor proof.
  Long fan spans keep their distributed sweeps. Architecture reserves the full size of relationship
  label backings and their clearance in the owning group, including for self-loops. Compact columns
  preserve a caption run for the aligned spoke of a fan, leaving space for the neighboring turns and
  common marker runway. Architecture measures visible service shapes separately from routing boxes
  and includes service and group strokes in FitWidth decisions.
- Block reserves terminal face length for exterior row bypasses. Terminal leads, routed spans,
  and repairs account for half the shaft width when reserving a four-pixel gap to foreign nodes.
  A blocked grid shaft must be replaced by a clear route before emission. Caption reroutes check
  new markers against retained shafts. The clearance index's construction and visits consume the
  shared layout work budget.
- Compound crossing comparisons index line and curve bounds before sampling overlapping curves.
  Geometry-only solves skip the statistic when it cannot affect route selection. Orthogonal
  refinement shares projected segments and route bounds, and the visibility router combines
  cached scope events with the current terminal rays.
- A serial chain of directly stitched groups orders its forward ports separately from long
  feedback edges. The forward bundles retain their measured caption sizes in the frame solve,
  and the returns reserve exterior corridors. Nested seams retain the measured proxy order.
  Straight stitches share a frame obstacle index. A redraw reuses a child frame through `LevelMemo`
  when its inputs, child port positions, and dummy budget match. The crossing score and successive
  redraws share one optional trial with headroom for required work. The score can spend up to the
  cost of the baseline solve. A redraw can then spend up to the combined solve and score cost.
  Nested comparisons inherit the enclosing allowance. Editor hints follow the selected geometry.
- Width fitting uses the same initial geometric solve as natural layout. It retains the local frames
  of the narrowest candidate. Flowchart scores each candidate by the union of its padded layout
  extent and the placed nodes' painted horizontal extents. A candidate that meets the width target
  can refine its border port order using `port_turn_hints` and `LevelMemo` frame reuse. A width-overflow
  fallback keeps the selected frames without post-hoc seam mutation. Geometry and full output use
  the same refinement schedule. Crossing counts used only for reporting are measured after
  selection. Width trials that differ only in spacing share the compound hierarchy and port sides.
  A change in orientation builds a new hierarchy.
  Small stateless Swimlane roots also reuse their rank order when the reconstructed rank-order
  inputs match exactly. Column widths, terminal clearances, and routes are solved for each width.
  A natural Swimlane redraw preserves the relative order of surviving waypoints in each lane
  when their ranked vertices match the selected placement. The candidate still reroutes and
  recounts crossings before it can replace the original drawing.
  When an authored Swimlane shaft exceeds the router's ordinary clearance, its measured stroke
  reserves extra space around caption slots. The paint projection uses the measured label itself.
  The opt-in render environment can retain up to 64 KiB of empty rank and edge-chain rows across
  independent flat and compound solves.
  Preview frames own their editor state separately.
- Grid auto titles score corner and center anchors against the actual border slots, favoring a
  clear column through a group when its terminals are already aligned. For compound graphs,
  cross-level `port_turn_hints` in `compound/mod.rs` detects outer turn inversions on each group's
  flow faces (trying both faces together and each face polarity individually to break opposing-face
  inversions) and inner peer-order inversions on mixed-direction groups, redrawing with `LevelMemo`
  frame reuse when crossings decrease within budget and without striking previously clear group
  titles. Within a single solved level, `straighten_group_contacts` in `compound/solve/routes.rs`
  straightens unpinned group-proxy contacts whose flat route immediately jogs onto a clear corridor
  already within the group face while respecting `port_pitch`, marker runways, and obstacle
  clearance.
- For Neo masking, the canonical Flowchart, Class, and State painters measure lines and cubics in
  memory as they emit them, with the same integration tolerance and float conversion as SVG path parsing.
  Rounded paths and rewritten paths retain the SVG-based length calculation where needed.
- The native SVG painter applies fill-aware ink and casings to Flowchart and Agentflow edges when
  it can resolve solid fills and the applicable stroke style. Swimlane compacts complete bands and
  checks specialized handoffs and returns against occupied geometry before committing them. A node
  alignment fits inside the lane padding and preserves adjacent captions, both terminal runways,
  and clearance from retained route segments. Shafts, markers, and captions reserve the same
  edge gap from unrelated nodes, including those moved by an accepted alignment.
  Cross-lane handoffs allow proper orthogonal crossings and shared terminal trunks. They try a
  C-shaped boundary corridor when a single bend is blocked. Lane-local placement determines column
  widths, and feedback rails reserve padding before final geometry. Only the selected frame can
  redraw without the waypoints of verified long handoffs. It keeps the initial frame if the redraw
  cannot restore a handoff or grows the drawing. Rank gaps close after the routes and captions settle.

## Consequences

- Changes to rendered geometry require a deliberate refresh of the affected Shoal SVG and visual snapshots.
- Large fan-in/fan-out SVG rendering (`fan-in-500`, `fan-out-500`) is expected to eliminate redundant cubics and BVH traversals across all corpus scales while shrinking solver complexity.
