//! Standalone layout of measured directed graphs. Coordinates use the caller's drawing units.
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

mod adaptive;
pub mod card_grid;
mod compound;
mod flat;
#[doc(hidden)]
pub mod geom;
pub mod grid;
mod model;
mod options;
mod ortho;
mod orthogonal;
mod scratch;
mod validate;
mod work;

pub use model::*;
pub use options::*;
pub use ortho::{
    OrthogonalSpan, route_fixed_spans, route_grid_spans_with_blockers,
    route_grid_spans_with_soft_clearance, route_orthogonal_spans, route_separated_spans,
    route_separated_spans_with_blockers,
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
    work: &mut dyn WorkControl,
) -> Result<(), LayoutError> {
    let mut work = work::Work::new(work);
    let (turned_graph, turned_options) = adaptive::stage_turn(graph, *options, target, &mut work)?;
    work.finish()?;
    *graph = turned_graph;
    *options = turned_options;
    Ok(())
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
    layout_impl(graph, options, scratch, control, LayoutDetail::Full)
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
    layout_impl(graph, options, scratch, control, LayoutDetail::Geometry).map(LayoutGeometry::from)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LayoutDetail {
    Full,
    Geometry,
}

impl LayoutDetail {
    fn flat(self, _options: &Options) -> Self {
        self
    }
}

struct Solved {
    output: LayoutOutput,
    exact_crossings: bool,
}

impl Solved {
    #[cfg(test)]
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
                compound::count_crossings(graph, &self.output, routing, limit, work)?
            };
            // Admit any pending visits before retaining a score from an optional trial.
            work.charge(0)?;
            self.output.stats.routed_crossings = crossings;
            self.exact_crossings = limit == u64::MAX || crossings < limit;
        }
        Ok(())
    }

    fn has_crossings(&self) -> bool {
        self.output.stats.topological_crossings != 0 || self.output.stats.routed_crossings != 0
    }
}

fn layout_impl(
    graph: &Graph,
    options: &Options,
    scratch: &mut LayoutScratch,
    control: &mut impl WorkControl,
    detail: LayoutDetail,
) -> Result<LayoutOutput, LayoutError> {
    let mut frame = scratch.frame();
    let mut work = work::Work::new(control);
    work.charge(1)?;
    let reuse_components = options.reuse_unchanged_components
        && options.width_policy == WidthPolicy::Natural
        && graph.groups.is_empty();
    if reuse_components {
        frame.begin_components();
    }
    let mut keep_components = reuse_components && options.capture_node_ranks;
    let (mut solved, width_trial) = match options.width_policy {
        WidthPolicy::Natural => (
            solve(graph, options, frame.expanded, detail, &mut work)?,
            None,
        ),
        WidthPolicy::FitWidth { .. } => {
            let (drawing, trial) = adaptive::run(graph, options, frame.expanded, &mut work)?;
            (drawing, Some(trial))
        }
    };
    if work.editor_choice && (!solved.exact_crossings || solved.has_crossings()) {
        if reuse_components {
            frame.pause_components();
        }
        let comparison = work.compare(|work| {
            solved.measure_crossings(graph, options.routing, work)?;
            if !solved.has_crossings() {
                return Ok(None);
            }
            let mut reference = adaptive::copy_graph(graph, work)?;
            for node in &mut reference.nodes {
                work.visit(1)?;
                node.order_hint = None;
                node.position_hint = None;
                node.current_incident_signature = None;
            }
            let mut drawing = match width_trial {
                Some(trial) => trial.replay(&mut reference, frame.expanded, work),
                None => solve(
                    &reference,
                    options,
                    frame.expanded,
                    LayoutDetail::Geometry,
                    work,
                )
                .map(Some),
            }?;
            if let Some(drawing) = &mut drawing {
                drawing.measure_crossings_up_to(
                    &reference,
                    options.routing,
                    solved.output.stats.routed_crossings.saturating_add(1),
                    work,
                )?;
            }
            Ok(drawing)
        });
        match comparison {
            Ok(Some(Some(reference)))
                if improves_crossings(&reference.output.stats, &solved.output.stats) =>
            {
                let fits = match options.width_policy {
                    WidthPolicy::Natural => true,
                    WidthPolicy::FitWidth { max_width, .. } => {
                        adaptive::painted_width(graph, &reference.output, &mut work)?
                            <= max_width.max(adaptive::painted_width(
                                graph,
                                &solved.output,
                                &mut work,
                            )?)
                    }
                };
                if fits {
                    keep_components = false;
                    solved = reference;
                }
            }
            Ok(_) | Err(LayoutError::Unroutable(_)) => {}
            Err(error) => return Err(error),
        }
    }
    if let Some(trial) = width_trial.filter(|_| !graph.lane_order.is_empty()) {
        trial.refine_lanes(graph, &mut solved, &mut work)?;
    } else {
        orthogonal::refine(graph, &mut solved, options, &mut work)?;
    }
    if detail == LayoutDetail::Full {
        // Reporting a statistic must not change which optional geometry trials are admitted.
        solved.measure_crossings(graph, options.routing, &mut work)?;
    }
    work.finish()?;
    if keep_components {
        frame.commit_components(&solved.output);
    }
    Ok(solved.output)
}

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
        let flat_detail = detail.flat(options);
        flat::run_with_detail(graph, options, expanded, flat_detail, work)
            .map(|output| Solved::flat_with_crossings(output, flat_detail == LayoutDetail::Full))
    } else {
        compound::run(graph, options, expanded, work)
    }
}
