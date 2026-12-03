//! Solve, replay, and compare width candidates using measured paint extents.

use super::candidates::{WidthTrial, tighten_groups};
use super::turn::{copy_graph, turn_down};
use super::widths::{ContentBudget, PaintedWidth, painted_width};
use crate::compound::{self, CandidateWidth, Topology};
use crate::flat::{self, Expanded};
use crate::work::{LayoutResult, Work};
use crate::{
    Graph, LayoutDetail, LayoutError, LayoutOutput, Options, PackingPolicy, Solved, WidthPolicy,
};

impl WidthTrial {
    pub(super) fn classify<T>(
        self,
        packing: PackingPolicy,
        result: LayoutResult<T>,
    ) -> LayoutResult<T> {
        match result {
            Err(compound::GROUP_PORT_OUTSIDE_FACE)
                if self.tight_groups || self.turned || self.options.packing != packing =>
            {
                Err(LayoutError::Unroutable(
                    "adapted group face cannot fit its fixed port",
                ))
            }
            other => other,
        }
    }

    pub(crate) fn replay(
        self,
        graph: &mut Graph,
        expanded: &mut Expanded,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Solved>> {
        if self.turned {
            turn_down(graph, &self.options, work)?;
        }
        if self.tight_groups {
            tighten_groups(graph, work)?;
        }
        if let Some(max_width) = self.fold_at {
            flat::fold(
                graph,
                &self.options,
                expanded,
                max_width.get(),
                LayoutDetail::Geometry,
                work,
            )
            .map(|output| output.map(|drawing| Solved::flat_with_crossings(drawing, false)))
        } else {
            let output =
                crate::solve(graph, &self.options, expanded, LayoutDetail::Geometry, work)?;
            Ok(Some(output))
        }
    }

    pub(crate) fn refine_lanes(
        self,
        graph: &Graph,
        drawing: &mut Solved,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        crate::orthogonal::refine_with(graph, drawing, &self.options, work, |trial| {
            if !self.turned {
                return Ok(None);
            }
            let mut turned = copy_graph(graph, trial)?;
            turn_down(&mut turned, &self.options, trial)?;
            Ok(Some(turned))
        })
    }
}

pub(super) struct WidthSolution {
    pub(super) drawing: WidthDrawing,
    pub(super) trial: WidthTrial,
    pub(super) editor_choice: bool,
    pub(super) priority: usize,
}

pub(super) enum WidthDrawing {
    Flat(LayoutOutput, PaintedWidth),
    Compound(compound::Prepared),
}

enum WidthEstimate {
    Actual(PaintedWidth),
    LowerBound(PaintedWidth),
}

impl WidthDrawing {
    fn flat(drawing: LayoutOutput, graph: &Graph, work: &mut Work<'_>) -> LayoutResult<Self> {
        let width = painted_width(graph, &drawing, work)?;
        Ok(Self::Flat(drawing, width))
    }

    fn width(&self) -> WidthEstimate {
        match self {
            Self::Flat(_, width) => WidthEstimate::Actual(*width),
            Self::Compound(drawing) => match drawing.width() {
                CandidateWidth::Actual(width) => WidthEstimate::Actual(PaintedWidth::new(width)),
                CandidateWidth::LowerBound(width) => {
                    WidthEstimate::LowerBound(PaintedWidth::new(width))
                }
            },
        }
    }

    pub(super) fn actual_width(&self) -> Option<PaintedWidth> {
        match self.width() {
            WidthEstimate::Actual(width) => Some(width),
            WidthEstimate::LowerBound(_) => None,
        }
    }

    fn resolve(
        self,
        inputs: &TrialInputs<'_>,
        trial: WidthTrial,
        expanded: &mut Expanded,
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        match self {
            Self::Flat(..) => Ok(self),
            Self::Compound(drawing) => trial
                .classify(
                    inputs.packing,
                    drawing.resolve_lanes(
                        inputs.graph(trial),
                        &trial.options,
                        inputs.topology(trial).expect("compound trial has topology"),
                        expanded,
                        work,
                    ),
                )
                .map(Self::Compound),
        }
    }
}

pub(super) struct TrialInputs<'a> {
    pub(super) original: &'a Graph,
    packing: PackingPolicy,
    pub(super) turned: Option<Graph>,
    pub(super) compact: [Option<Graph>; 2],
    topologies: [Option<Topology>; 2],
}

impl<'a> TrialInputs<'a> {
    pub(super) fn new(graph: &'a Graph, packing: PackingPolicy) -> Self {
        Self {
            original: graph,
            packing,
            turned: None,
            compact: [None, None],
            topologies: [None, None],
        }
    }

    pub(super) fn original_axis(&self, turned: bool) -> &Graph {
        if turned {
            self.turned
                .as_ref()
                .expect("turned trial has a turned graph")
        } else {
            self.original
        }
    }

    pub(super) fn graph(&self, trial: WidthTrial) -> &Graph {
        if trial.tight_groups {
            self.compact[usize::from(trial.turned)]
                .as_ref()
                .expect("tight trial has a tightened graph")
        } else {
            self.original_axis(trial.turned)
        }
    }

    pub(super) fn topology(&self, trial: WidthTrial) -> Option<&Topology> {
        self.topologies[usize::from(trial.turned)].as_ref()
    }

    pub(super) fn prepare(&mut self, trial: WidthTrial, work: &mut Work<'_>) -> LayoutResult<()> {
        let graph = self.original_axis(trial.turned);
        if !graph.groups.is_empty() || !graph.lane_order.is_empty() {
            self.topologies[usize::from(trial.turned)] =
                Some(Topology::new(graph, &trial.options, work)?);
        }
        Ok(())
    }

    pub(super) fn tighten(&mut self, trial: WidthTrial, work: &mut Work<'_>) -> LayoutResult<()> {
        let slot = usize::from(trial.turned);
        if trial.tight_groups && self.compact[slot].is_none() {
            let mut compact = copy_graph(self.original_axis(trial.turned), work)?;
            tighten_groups(&mut compact, work)?;
            self.compact[slot] = Some(compact);
        }
        Ok(())
    }

    pub(super) fn solve(
        &self,
        trial: WidthTrial,
        order: Option<&mut Option<flat::FlatOrder>>,
        expanded: &mut Expanded,
        work: &mut Work<'_>,
    ) -> LayoutResult<(WidthDrawing, bool)> {
        let graph = self.graph(trial);
        let options = &trial.options;
        work.capture_editor_choice(|work| {
            if let Some(topology) = self.topology(trial) {
                trial
                    .classify(
                        self.packing,
                        compound::Prepared::draw(graph, options, topology, expanded, work),
                    )
                    .map(WidthDrawing::Compound)
            } else if let Some(order) = order {
                flat::run_with_order(
                    graph,
                    options,
                    expanded,
                    LayoutDetail::Geometry,
                    order,
                    work,
                )
                .and_then(|drawing| WidthDrawing::flat(drawing, graph, work))
            } else {
                flat::run_with_detail(graph, options, expanded, LayoutDetail::Geometry, work)
                    .and_then(|drawing| WidthDrawing::flat(drawing, graph, work))
            }
        })
    }
}

#[derive(Default)]
pub(super) struct CandidatePool {
    /// Narrowest candidate whose actual final width is known.
    pub(super) best: Option<WidthSolution>,
    /// Unconverged lane candidates whose proven sound `width_floor` has not been beaten.
    pub(super) pending: Vec<(PaintedWidth, WidthSolution)>,
    pub(super) next_priority: usize,
}

impl CandidatePool {
    fn actual_best_width(&self) -> Option<PaintedWidth> {
        self.best.as_ref().and_then(|s| s.drawing.actual_width())
    }

    pub(super) fn has_candidates(&self) -> bool {
        self.best.is_some() || !self.pending.is_empty()
    }

    pub(super) fn fits(&self, budget: ContentBudget) -> bool {
        self.actual_best_width()
            .is_some_and(|width| budget.fits(width))
    }

    pub(super) fn offer(
        &mut self,
        candidate: LayoutResult<(WidthDrawing, bool)>,
        trial: WidthTrial,
    ) -> LayoutResult<bool> {
        let (drawing, editor_choice) = match candidate {
            Ok(pair) => pair,
            Err(LayoutError::Unroutable(_)) => return Ok(false),
            Err(error) => return Err(error),
        };
        let priority = self.next_priority;
        self.next_priority += 1;
        let solution = WidthSolution {
            drawing,
            trial,
            editor_choice,
            priority,
        };
        match solution.drawing.width() {
            WidthEstimate::Actual(width) => {
                let improved = match &self.best {
                    None => true,
                    Some(best) => {
                        let best_w = best
                            .drawing
                            .actual_width()
                            .expect("best candidate is completed");
                        width < best_w || (width == best_w && priority < best.priority)
                    }
                };
                if improved {
                    self.best = Some(solution);
                    self.pending.retain(|(floor, cand)| {
                        *floor < width || (*floor == width && cand.priority < priority)
                    });
                    Ok(true)
                } else {
                    Ok(false)
                }
            }
            WidthEstimate::LowerBound(floor) => {
                if let Some(best) = &self.best {
                    let best_w = best
                        .drawing
                        .actual_width()
                        .expect("best candidate is completed");
                    if floor > best_w || (floor == best_w && priority > best.priority) {
                        return Ok(false);
                    }
                }
                crate::work::push(&mut self.pending, (floor, solution))?;
                Ok(false)
            }
        }
    }

    pub(super) fn take_best(self) -> WidthSolution {
        self.best.expect("completed candidate must exist")
    }

    pub(super) fn resolve_best(
        mut self,
        inputs: &TrialInputs<'_>,
        expanded: &mut Expanded,
        work: &mut Work<'_>,
    ) -> LayoutResult<WidthSolution> {
        work.charge_sort(self.pending.len())?;
        self.pending
            .sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.priority.cmp(&b.1.priority)));
        for (floor, mut solution) in self.pending {
            work.visit(1)?;
            if let Some(best) = &self.best {
                let best_w = best
                    .drawing
                    .actual_width()
                    .expect("best candidate is completed");
                if floor > best_w {
                    break;
                }
                if floor == best_w && solution.priority > best.priority {
                    continue;
                }
            }
            let candidate = work.capture_editor_choice(|work| {
                solution
                    .drawing
                    .resolve(inputs, solution.trial, expanded, work)
            });
            let (resolved, extra_choice) = match candidate {
                Ok(resolved) => resolved,
                Err(LayoutError::Unroutable(_)) => continue,
                Err(error) => return Err(error),
            };
            solution.drawing = resolved;
            solution.editor_choice |= extra_choice;
            let actual = solution
                .drawing
                .actual_width()
                .expect("resolved candidate has actual width");
            let improved = match &self.best {
                None => true,
                Some(best) => {
                    let best_w = best
                        .drawing
                        .actual_width()
                        .expect("best candidate is completed");
                    actual < best_w || (actual == best_w && solution.priority < best.priority)
                }
            };
            if improved {
                self.best = Some(solution);
            }
        }
        if self.best.is_none() {
            work.finish()?;
        }
        self.best.ok_or(compound::NO_LANE_EXIT)
    }
}

/// Compare the chosen geometry against a replay without editor hints.
pub(crate) fn editor_reference(
    graph: &Graph,
    options: &Options,
    width_trial: Option<WidthTrial>,
    current: &mut Solved,
    expanded: &mut Expanded,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Solved>> {
    let comparison = work.compare(|work| {
        current.measure_crossings(graph, options.routing, work)?;
        if !current.has_crossings() {
            return Ok(None);
        }
        let mut reference = copy_graph(graph, work)?;
        for node in &mut reference.nodes {
            work.visit(1)?;
            node.order_hint = None;
            node.position_hint = None;
            node.current_incident_signature = None;
        }
        let mut candidate = match width_trial {
            Some(trial) => trial.replay(&mut reference, expanded, work),
            None => {
                crate::solve(&reference, options, expanded, LayoutDetail::Geometry, work).map(Some)
            }
        }?;
        if let Some(drawing) = &mut candidate {
            drawing.measure_crossings_up_to(
                &reference,
                options.routing,
                current.output.stats.routed_crossings.saturating_add(1),
                work,
            )?;
        }
        Ok(candidate)
    });
    match comparison {
        Ok(Some(Some(reference)))
            if crate::improves_crossings(&reference.output.stats, &current.output.stats) =>
        {
            if let WidthPolicy::FitWidth { max_width, .. } = options.width_policy {
                let budget = ContentBudget::new(max_width);
                let width = painted_width(graph, &reference.output, work)?;
                let current = painted_width(graph, &current.output, work)?;
                if !budget.keeps_editor_fit(width, current) {
                    return Ok(None);
                }
            }
            Ok(Some(reference))
        }
        Ok(_) | Err(LayoutError::Unroutable(_)) => Ok(None),
        Err(error) => Err(error),
    }
}
