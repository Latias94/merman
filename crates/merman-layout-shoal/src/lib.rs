//! Standalone layout of measured directed graphs. Coordinates use the caller's drawing units.
//!
//! Merman 0.13 uses Shoal by default for 11 families including Flowchart, Agentflow, Class,
//! State, ER, Requirement, Usecase, Swimlane, Architecture, C4 and Block. Set `layout: shoal`
//! explicitly for layered Mindmaps or obstacle-aware EventModeling routes. Their defaults are
//! `tidy-tree` and native routing, respectively.
//!
//! The `merman` features `layout-shoal` (full engine) and `layout-shoal-flat` (natural-width
//! flat graphs) both work independently of SVG. Shoal now places competing labels together,
//! anchors captions along curved edges and reduces crossings in crowded routes. See
//! [ADR-0107](https://github.com/Latias94/merman/blob/main/docs/adr/0107-mermaid-13-alignment-and-shoal-default.md)
//! and the [benchmarks](https://github.com/Latias94/merman/blob/main/docs/performance/2026-12-17-mermaid-v13-ga-and-shoal-default.md).
//!
//! The standalone low-level API in this crate remains experimental.
//!
//! # Lay out two measured nodes
//!
//! ```rust
//! use merman_layout_shoal::{Direction, EdgeSpec, Graph, NodeId, NodeSpec, Options, Size, layout};
//!
//! let mut graph = Graph::default();
//! graph.direction = Direction::Right;
//! let size = Size { width: 96.0, height: 36.0 };
//! graph.nodes.push(NodeSpec::new(size, 0));
//! graph.nodes.push(NodeSpec::new(size, 1));
//! let mut edge = EdgeSpec::new(NodeId(0).into(), NodeId(1).into());
//! edge.end_marker.length = 8.0;
//! graph.edges.push(edge);
//!
//! let result = layout(&graph, &Options::default()).unwrap();
//! let drawing = &result.geometry;
//! let source = drawing.nodes[0];
//! assert_eq!(drawing.edges[0].points[0].x, source.x + source.width);
//! assert_eq!(result.stats.components, 1);
//! ```
//!
//! # Layout priorities
//!
//! Layout stages resolve aesthetic conflicts in priority order.
//!
//! | Priority | Owner | Rule |
//! | --- | --- | --- |
//! | P0 | Placement, routing, and clearance | Keep shapes, labels, and marker footprints clear. |
//! | P1 | Orientation and ordering | Minimize crossings, keep spines straight, and route feedback outside. |
//! | P2 | Routing and paint | Prefer straight shafts, then a single monotone sweep. |
//! | P3 | Ports and label placement | Align sibling turns and balance labels on the visible shaft. |
//! | P4 | Spacing and group fitting | Maintain spatial rhythm and let titles yield to routes. |
//! | P5 | Ordering and anchoring | Preserve authored order and stable positions when crossing-neutral. |
//! | P6 | Compaction and packing | Use available space without reducing clearance. |

#![forbid(unsafe_code)]
#![warn(missing_docs)]
#![cfg(feature = "flat")]

#[cfg(feature = "adaptive")]
mod adaptive;
#[cfg(feature = "card-grid")]
pub mod card_grid;
#[cfg(not(feature = "card-grid"))]
#[path = "card_grid_api.rs"]
/// Shared CardGrid options and geometry types.
pub mod card_grid;
#[cfg(feature = "card-grid")]
mod card_grid_api;
#[cfg(feature = "compound")]
mod compound;
mod flat;
#[doc(hidden)]
pub mod geom;
#[cfg(feature = "grid")]
pub mod grid;
#[cfg(not(feature = "grid"))]
#[path = "grid_api.rs"]
/// Shared grid options and geometry types.
pub mod grid;
#[cfg(feature = "grid")]
mod grid_api;
mod model;
mod options;
pub mod ortho;
#[cfg(feature = "orthogonal-refinement")]
mod orthogonal;
mod scratch;
#[cfg(test)]
mod tests;
mod validate;
mod work;

pub use model::*;
pub(crate) use options::{ComponentPacking, CyclePolicy, RankPolicy};
pub use options::{
    FitWidthOptions, GroupPolicy, Options, PackingPolicy, RoutingStyle, Spacing, WidthPolicy,
};
pub use scratch::LayoutScratch;
pub use work::{LayoutError, NoopWorkControl, WorkControl, WorkError};

/// Rotates a graph and its layout options from `graph.direction` to `target`.
///
/// For cross-axis turns this disables crossed-direction inheritance, rotates non-auto port hints,
/// swaps upright port spans and flow-relative flat node contours, transposes top-level swimlane
/// shells (titles, minimum sizes, and semantic entry/exit/cross padding), and retargets aligned
/// child group directions. Work limits and cancellation apply throughout. The graph and options
/// are committed together after validation and the final work check succeed.
pub fn turn_graph_to_direction(
    graph: &mut Graph,
    options: &mut Options,
    target: Direction,
    work: &mut impl WorkControl,
) -> Result<(), LayoutError> {
    #[cfg(not(feature = "adaptive"))]
    {
        let _ = options;
        work.check()?;
        if graph.direction == target {
            return Ok(());
        }
        Err(LayoutError::Unsupported(
            "direction turns without the `adaptive` feature",
        ))
    }
    #[cfg(feature = "adaptive")]
    {
        let mut work = work::Work::new(work);
        let (turned_graph, turned_options) =
            adaptive::stage_turn(graph, *options, target, &mut work)?;
        work.finish()?;
        *graph = turned_graph;
        *options = turned_options;
        Ok(())
    }
}

/// Lays out a graph using temporary scratch and unrestricted work control.
pub fn layout(graph: &Graph, options: &Options) -> Result<LayoutOutput, LayoutError> {
    layout_with_control(
        graph,
        options,
        &mut LayoutScratch::default(),
        &mut NoopWorkControl,
    )
}

/// Lays out a graph in input order. Scratch can be reused after success or failure.
pub fn layout_with_control(
    graph: &Graph,
    options: &Options,
    scratch: &mut LayoutScratch,
    control: &mut impl WorkControl,
) -> Result<LayoutOutput, LayoutError> {
    layout_impl(
        graph,
        options,
        scratch,
        control,
        LayoutDetail::Full,
        false,
        |solved, _| Ok(solved.into_general()),
    )
}

/// Lays out a graph in input order and returns its geometry without statistics.
///
/// The solver can omit routed crossing counts when no layout decision uses them.
/// Work limits and cancellation apply throughout.
pub fn layout_geometry_with_control(
    graph: &Graph,
    options: &Options,
    scratch: &mut LayoutScratch,
    control: &mut impl WorkControl,
) -> Result<LayoutGeometry, LayoutError> {
    layout_impl(
        graph,
        options,
        scratch,
        control,
        LayoutDetail::Geometry,
        false,
        |solved, _| Ok(solved.into_general()),
    )
    .map(LayoutGeometry::from)
}

/// Lays out a graph with one immutable route point arena owned by the returned geometry.
pub fn layout_geometry_arena_with_control(
    graph: &Graph,
    options: &Options,
    scratch: &mut LayoutScratch,
    control: &mut impl WorkControl,
) -> Result<ArenaLayoutGeometry, LayoutError> {
    layout_impl(
        graph,
        options,
        scratch,
        control,
        LayoutDetail::Geometry,
        true,
        |solved, work| match solved {
            LayoutSolution::Simple(geometry) => Ok(geometry),
            LayoutSolution::General(output) => {
                ArenaLayoutGeometry::from_owned(output.geometry, work)
            }
        },
    )
}

enum LayoutSolution {
    Simple(ArenaLayoutGeometry),
    General(LayoutOutput),
}

trait SolvedNodes {
    fn nodes(&self) -> &[Rect];
}

impl SolvedNodes for LayoutOutput {
    fn nodes(&self) -> &[Rect] {
        &self.nodes
    }
}

impl SolvedNodes for ArenaLayoutGeometry {
    fn nodes(&self) -> &[Rect] {
        &self.geometry.nodes
    }
}

impl LayoutSolution {
    fn into_general(self) -> LayoutOutput {
        match self {
            Self::Simple(_) => unreachable!("legacy solve always uses the general kernel"),
            Self::General(output) => output,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LayoutDetail {
    Full,
    Geometry,
}

struct Solved {
    output: LayoutOutput,
    exact_crossings: bool,
}

impl Solved {
    #[cfg(all(test, feature = "orthogonal-refinement"))]
    fn flat(output: LayoutOutput) -> Self {
        Self::flat_with_crossings(output, true)
    }

    fn flat_with_crossings(output: LayoutOutput, exact_crossings: bool) -> Self {
        Self {
            output,
            exact_crossings,
        }
    }

    fn measure_crossings(
        &mut self,
        graph: &Graph,
        routing: RoutingStyle,
        work: &mut work::Work<'_>,
    ) -> work::LayoutResult<()> {
        self.measure_crossings_up_to(graph, routing, u64::MAX, work)
    }

    fn measure_crossings_up_to(
        &mut self,
        graph: &Graph,
        routing: RoutingStyle,
        limit: u64,
        work: &mut work::Work<'_>,
    ) -> work::LayoutResult<()> {
        if !self.exact_crossings {
            let crossings = if graph.groups.is_empty() && graph.lane_order.is_empty() {
                flat::routed_crossings(&self.output, limit, work)?
            } else {
                scoped_crossings(graph, &self.output, routing, limit, work)?
            };
            // Admit any pending visits before retaining a score from an optional trial.
            work.charge(0)?;
            self.output.stats.routed_crossings = crossings;
            self.exact_crossings = limit == u64::MAX || crossings < limit;
        }
        Ok(())
    }

    #[cfg(feature = "adaptive")]
    fn has_crossings(&self) -> bool {
        self.output.stats.topological_crossings != 0 || self.output.stats.routed_crossings != 0
    }
}

fn layout_impl<T: SolvedNodes>(
    graph: &Graph,
    options: &Options,
    scratch: &mut LayoutScratch,
    control: &mut impl WorkControl,
    detail: LayoutDetail,
    allow_simple: bool,
    project: impl FnOnce(LayoutSolution, &mut work::Work<'_>) -> work::LayoutResult<T>,
) -> Result<T, LayoutError> {
    let mut frame = scratch.frame();
    let mut work = work::Work::new(control);
    work.charge(1)?;
    validate::graph(graph, &mut work)?;
    #[cfg_attr(not(feature = "adaptive"), allow(unused_mut))]
    let mut keep_components = options.reuse_unchanged_components
        && options.capture_node_ranks
        && options.width_policy == WidthPolicy::Natural
        && graph.groups.is_empty()
        && graph.lane_order.is_empty();
    if keep_components {
        frame.begin_components();
    }
    let (mut solved, width_trial, effective_graph) = match options.width_policy {
        WidthPolicy::Natural if allow_simple && flat::simple::may_run(graph, options) => {
            let solved = match flat::simple::run(graph, options, frame.expanded, detail, &mut work)?
            {
                LayoutSolution::Simple(geometry) => {
                    let output = project(LayoutSolution::Simple(geometry), &mut work)?;
                    work.finish()?;
                    return Ok(output);
                }
                LayoutSolution::General(output) => {
                    Solved::flat_with_crossings(output, detail == LayoutDetail::Full)
                }
            };
            (solved, None, std::borrow::Cow::Borrowed(graph))
        }

        WidthPolicy::Natural => (
            solve(graph, options, frame.expanded, detail, &mut work)?,
            None,
            std::borrow::Cow::Borrowed(graph),
        ),
        #[cfg(feature = "adaptive")]
        WidthPolicy::FitWidth(_) => {
            let (drawing, trial, measured) =
                adaptive::run(graph, options, frame.expanded, &mut work)?;
            (drawing, Some(trial), measured)
        }
        #[cfg(not(feature = "adaptive"))]
        WidthPolicy::FitWidth(_) => {
            return Err(LayoutError::Unsupported(
                "fit-width layout without the `adaptive` feature",
            ));
        }
    };
    #[cfg(not(feature = "adaptive"))]
    let effective_options = {
        let _: Option<()> = width_trial;
        options
    };
    #[cfg(feature = "adaptive")]
    let effective_options = width_trial.as_ref().map_or(options, |trial| &trial.options);
    #[cfg(feature = "adaptive")]
    if work.editor_choice && (!solved.exact_crossings || solved.has_crossings()) {
        if keep_components {
            frame.pause_components();
        }
        if let Some(reference) = adaptive::editor_reference(
            &effective_graph,
            effective_options,
            width_trial,
            &mut solved,
            frame.expanded,
            &mut work,
        )? {
            keep_components = false;
            solved = reference;
        }
    }
    #[cfg(feature = "orthogonal-refinement")]
    orthogonal::refine(
        &effective_graph,
        &mut solved,
        effective_options,
        &mut work,
        keep_components.then_some(&mut frame.expanded.component_cache),
    )?;
    if detail == LayoutDetail::Full {
        // Reporting a statistic must not change which optional geometry trials are admitted.
        solved.measure_crossings(&effective_graph, effective_options.routing, &mut work)?;
    }
    let output = project(LayoutSolution::General(solved.output), &mut work)?;
    work.finish()?;
    if keep_components {
        frame.commit_components(output.nodes());
    }
    Ok(output)
}

#[cfg(feature = "adaptive")]
fn improves_crossings(candidate: &LayoutStats, current: &LayoutStats) -> bool {
    let candidate = (candidate.topological_crossings, candidate.routed_crossings);
    let current = (current.topological_crossings, current.routed_crossings);
    candidate.0 <= current.0 && candidate.1 <= current.1 && candidate != current
}

fn solve(
    graph: &Graph,
    options: &Options,
    expanded: &mut flat::Expanded,
    detail: LayoutDetail,
    work: &mut work::Work<'_>,
) -> Result<Solved, LayoutError> {
    if graph.groups.is_empty() && graph.lane_order.is_empty() {
        flat::run_with_detail(graph, options, expanded, detail, work)
            .map(|output| Solved::flat_with_crossings(output, detail == LayoutDetail::Full))
    } else {
        #[cfg(feature = "compound")]
        {
            if !cfg!(feature = "lanes") && !graph.lane_order.is_empty() {
                return Err(LayoutError::Unsupported(
                    "swimlane layout without the `lanes` feature",
                ));
            }
            compound::run(graph, options, expanded, work)
        }
        #[cfg(not(feature = "compound"))]
        Err(LayoutError::Unsupported(
            "group layout without the `compound` feature",
        ))
    }
}

#[allow(
    dead_code,
    reason = "The compound and adaptive solvers retain graph copies."
)]
pub(crate) fn copy_graph(graph: &Graph, work: &mut work::Work<'_>) -> work::LayoutResult<Graph> {
    fn copy<T: Copy>(items: &[T], work: &mut work::Work<'_>) -> work::LayoutResult<Vec<T>> {
        work.charge(items.len())?;
        let mut result = work::reserved(items.len())?;
        for chunk in items.chunks(128) {
            work.check()?;
            result.extend_from_slice(chunk);
        }
        Ok(result)
    }
    Ok(Graph {
        direction: graph.direction,
        nodes: copy(&graph.nodes, work)?,
        groups: copy(&graph.groups, work)?,
        edges: copy(&graph.edges, work)?,
        rank_constraints: if graph.rank_constraints.is_empty() {
            Vec::new()
        } else {
            copy(&graph.rank_constraints, work)?
        },
        lane_order: copy(&graph.lane_order, work)?,
        fit_width_node_outsets: copy(&graph.fit_width_node_outsets, work)?,
    })
}

fn scoped_crossings(
    graph: &Graph,
    output: &LayoutOutput,
    routing: RoutingStyle,
    limit: u64,
    work: &mut work::Work<'_>,
) -> work::LayoutResult<u64> {
    #[cfg(feature = "compound")]
    return compound::count_crossings(graph, output, routing, limit, work);
    #[cfg(not(feature = "compound"))]
    {
        let _ = (graph, output, routing, limit, work);
        Err(LayoutError::Unsupported(
            "group layout without the `compound` feature",
        ))
    }
}

#[cfg(feature = "compound")]
fn painted_width(
    graph: &Graph,
    drawing: &LayoutOutput,
    work: &mut work::Work<'_>,
) -> work::LayoutResult<f64> {
    let outsets = &graph.fit_width_node_outsets;
    if outsets.is_empty() {
        return Ok(drawing.bounds.width);
    }
    work.charge(outsets.len())?;
    let width = crate::geom::width_with_node_outsets(drawing.bounds.width, &drawing.nodes, outsets);
    if width.is_finite() {
        Ok(width)
    } else {
        Err(LayoutError::Precision("non-finite painted layout width"))
    }
}
