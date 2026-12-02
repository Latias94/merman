//! Width trials share a work meter and reuse the same component scratch.

use crate::compound::{self, CandidateWidth, Topology};
use crate::flat::{self, Expanded};
use crate::validate;
use crate::work::{LayoutResult, Work, reserved};
use crate::{
    Axis, Direction, Endpoint, Graph, GroupId, Insets, LayoutDetail, LayoutError, LayoutGeometry,
    LayoutOutput, LayoutScratch, Options, PackingPolicy, PortSideHint, Solved, TitlePosition,
    WidthPolicy, WorkControl,
};

impl WidthPolicy {
    /// Fit the painted content into its budget, but judge a direction change at the host width.
    pub fn fit_width_for_host(
        host_width: f64,
        content_budget: f64,
        allow_turn: bool,
        turn_breakpoint: f64,
        fold_wide_ranks: bool,
    ) -> Self {
        Self::FitWidth {
            max_width: content_budget,
            allow_turn: allow_turn && host_width < turn_breakpoint,
            turn_breakpoint,
            fold_wide_ranks,
        }
    }
}

pub(crate) fn painted_width(
    graph: &Graph,
    drawing: &LayoutOutput,
    work: &mut Work<'_>,
) -> LayoutResult<f64> {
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

#[derive(Clone, Copy)]
pub(crate) struct WidthTrial {
    options: Options,
    turned: bool,
    tight_groups: bool,
    fold_at: Option<f64>,
}

impl WidthTrial {
    fn classify<T>(self, packing: PackingPolicy, result: LayoutResult<T>) -> LayoutResult<T> {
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
                max_width,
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

struct WidthSolution {
    drawing: WidthDrawing,
    trial: WidthTrial,
    editor_choice: bool,
    priority: usize,
}

enum WidthDrawing {
    Flat(LayoutOutput, f64),
    Compound(compound::Prepared),
}

impl WidthDrawing {
    fn flat(drawing: LayoutOutput, graph: &Graph, work: &mut Work<'_>) -> LayoutResult<Self> {
        let width = painted_width(graph, &drawing, work)?;
        Ok(Self::Flat(drawing, width))
    }

    fn width(&self) -> CandidateWidth {
        match self {
            Self::Flat(_, width) => CandidateWidth::Actual(*width),
            Self::Compound(drawing) => drawing.width(),
        }
    }

    fn actual_width(&self) -> Option<f64> {
        match self.width() {
            CandidateWidth::Actual(width) => Some(width),
            CandidateWidth::LowerBound(_) => None,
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

struct TrialInputs<'a> {
    original: &'a Graph,
    packing: PackingPolicy,
    turned: Option<Graph>,
    compact: [Option<Graph>; 2],
    topologies: [Option<Topology>; 2],
}

impl<'a> TrialInputs<'a> {
    fn new(graph: &'a Graph, packing: PackingPolicy) -> Self {
        Self {
            original: graph,
            packing,
            turned: None,
            compact: [None, None],
            topologies: [None, None],
        }
    }

    fn original_axis(&self, turned: bool) -> &Graph {
        if turned {
            self.turned
                .as_ref()
                .expect("turned trial has a turned graph")
        } else {
            self.original
        }
    }

    fn graph(&self, trial: WidthTrial) -> &Graph {
        if trial.tight_groups {
            self.compact[usize::from(trial.turned)]
                .as_ref()
                .expect("tight trial has a tightened graph")
        } else {
            self.original_axis(trial.turned)
        }
    }

    fn topology(&self, trial: WidthTrial) -> Option<&Topology> {
        self.topologies[usize::from(trial.turned)].as_ref()
    }

    fn prepare(&mut self, trial: WidthTrial, work: &mut Work<'_>) -> LayoutResult<()> {
        let graph = self.original_axis(trial.turned);
        if !graph.groups.is_empty() || !graph.lane_order.is_empty() {
            self.topologies[usize::from(trial.turned)] =
                Some(Topology::new(graph, &trial.options, work)?);
        }
        Ok(())
    }

    fn tighten(&mut self, trial: WidthTrial, work: &mut Work<'_>) -> LayoutResult<()> {
        let slot = usize::from(trial.turned);
        if trial.tight_groups && self.compact[slot].is_none() {
            let mut compact = copy_graph(self.original_axis(trial.turned), work)?;
            tighten_groups(&mut compact, work)?;
            self.compact[slot] = Some(compact);
        }
        Ok(())
    }

    fn solve(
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
struct CandidatePool {
    /// Narrowest candidate whose actual final width is known.
    best: Option<WidthSolution>,
    /// Unconverged lane candidates whose proven sound `width_floor` has not been beaten.
    pending: Vec<(f64, WidthSolution)>,
    next_priority: usize,
}

impl CandidatePool {
    fn actual_best_width(&self) -> f64 {
        self.best
            .as_ref()
            .and_then(|s| s.drawing.actual_width())
            .unwrap_or(f64::INFINITY)
    }

    fn has_candidates(&self) -> bool {
        self.best.is_some() || !self.pending.is_empty()
    }

    fn fits(&self, max_width: f64) -> bool {
        self.actual_best_width() <= max_width
    }

    fn offer(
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
            CandidateWidth::Actual(width) => {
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
            CandidateWidth::LowerBound(floor) => {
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

    fn take_best(self) -> WidthSolution {
        self.best.expect("completed candidate must exist")
    }

    fn resolve_best(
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

pub(crate) fn run(
    graph: &Graph,
    options: &Options,
    expanded: &mut Expanded,
    work: &mut Work<'_>,
) -> LayoutResult<(Solved, WidthTrial)> {
    let (drawing, trial, ()) = run_with_winner(graph, options, expanded, work, |_, _| Ok(()))?;
    Ok((drawing, trial))
}

fn run_with_winner<T>(
    graph: &Graph,
    options: &Options,
    expanded: &mut Expanded,
    work: &mut Work<'_>,
    capture: impl FnOnce(&Graph, &mut Work<'_>) -> LayoutResult<T>,
) -> LayoutResult<(Solved, WidthTrial, T)> {
    let mut inputs = TrialInputs::new(graph, options.packing);
    let WidthSolution {
        drawing,
        trial,
        editor_choice,
        ..
    } = candidates(&mut inputs, options, expanded, work)?;
    let winner = inputs.graph(trial);
    let drawing = match drawing {
        WidthDrawing::Flat(drawing, _) => Solved::flat_with_crossings(drawing, false),
        WidthDrawing::Compound(drawing) => drawing.finish(
            winner,
            &trial.options,
            inputs.topology(trial).expect("compound trial has topology"),
            expanded,
            work,
        )?,
    };
    work.editor_choice |= editor_choice;
    Ok((drawing, trial, capture(winner, work)?))
}

impl LayoutGeometry {
    /// Returns the settled compound drawing and the insets of the same width trial.
    pub fn fit_width_with_group_insets(
        graph: &Graph,
        options: &Options,
        scratch: &mut LayoutScratch,
        control: &mut impl WorkControl,
    ) -> Result<(Self, Vec<Insets>), LayoutError> {
        let WidthPolicy::FitWidth { max_width, .. } = options.width_policy else {
            return Err(LayoutError::InvalidInput(
                "group inset capture requires FitWidth",
            ));
        };
        let mut work = Work::new(control);
        work.charge(1)?;
        let frame = scratch.frame();
        let (mut drawing, trial, insets) =
            run_with_winner(graph, options, frame.expanded, &mut work, |winner, work| {
                work.charge(winner.groups.len())?;
                let mut insets = Vec::new();
                insets
                    .try_reserve(winner.groups.len())
                    .map_err(|_| LayoutError::AllocationLimit)?;
                insets.extend(winner.groups.iter().map(|group| group.padding));
                Ok(insets)
            })?;
        if work.editor_choice && (!drawing.exact_crossings || drawing.has_crossings()) {
            let reference = work.compare(|work| {
                drawing.measure_crossings(graph, options.routing, work)?;
                if !drawing.has_crossings() {
                    return Ok(None);
                }
                let mut graph = copy_graph(graph, work)?;
                for node in &mut graph.nodes {
                    work.visit(1)?;
                    node.order_hint = None;
                    node.position_hint = None;
                    node.current_incident_signature = None;
                }
                let mut reference = trial.replay(&mut graph, frame.expanded, work)?;
                if let Some(drawing_ref) = &mut reference {
                    drawing_ref.measure_crossings_up_to(
                        &graph,
                        options.routing,
                        drawing.output.stats.routed_crossings.saturating_add(1),
                        work,
                    )?;
                }
                Ok(reference)
            });
            match reference {
                Ok(Some(Some(reference)))
                    if crate::improves_crossings(
                        &reference.output.stats,
                        &drawing.output.stats,
                    ) && painted_width(graph, &reference.output, &mut work)?
                        <= max_width.max(painted_width(graph, &drawing.output, &mut work)?) =>
                {
                    drawing = reference;
                }
                Ok(_) | Err(LayoutError::Unroutable(_)) => {}
                Err(error) => return Err(error),
            }
        }
        if graph.lane_order.is_empty() {
            crate::orthogonal::refine(graph, &mut drawing, options, &mut work)?;
        } else {
            trial.refine_lanes(graph, &mut drawing, &mut work)?;
        }
        work.finish()?;
        Ok((Self::from(drawing.output), insets))
    }
}

fn candidates(
    inputs: &mut TrialInputs<'_>,
    options: &Options,
    expanded: &mut Expanded,
    work: &mut Work<'_>,
) -> LayoutResult<WidthSolution> {
    let WidthPolicy::FitWidth {
        max_width,
        allow_turn,
        turn_breakpoint,
        fold_wide_ranks,
    } = options.width_policy
    else {
        unreachable!()
    };
    let graph = inputs.original;
    validate::options(options)?;
    validate::width_outsets(graph, work)?;
    let fixed_group_ports = validate_original_edges(graph, work)?;
    let mut wrapped = *options;
    wrapped.packing = PackingPolicy::FitWidth { max_width };
    let original = WidthTrial {
        options: *options,
        turned: false,
        tight_groups: false,
        fold_at: None,
    };
    let is_flat = graph.groups.is_empty() && graph.lane_order.is_empty();
    let mut normal_order: Option<flat::FlatOrder> = None;
    let mut turned_order: Option<flat::FlatOrder> = None;
    let mut tight = wrapped;
    if !options.preserve_node_spacing_in_fit_width {
        tight.spacing.node *= 0.5;
    }
    if !options.preserve_rank_spacing_in_fit_width {
        tight.spacing.rank *= 0.75;
    }
    let tight_groups = !graph.groups.is_empty() && !options.preserve_group_padding_in_fit_width;
    let can_turn = allow_turn
        && max_width < turn_breakpoint
        && matches!(graph.direction, Direction::Right | Direction::Left);
    let mut early_turned = None;
    let mut early_turned_swimlane = None;
    let mut lanes_proven_too_wide = false;
    if can_turn && is_flat {
        let floor = flat::longitudinal_width_floor(graph, &wrapped, max_width, work)?;
        if floor > max_width {
            let mut turned = copy_graph(graph, work)?;
            turn_down(&mut turned, &wrapped, work)?;
            inputs.turned = Some(turned);
            let mut vertical = turned_options(wrapped);
            let normal = WidthTrial {
                options: vertical,
                turned: true,
                ..original
            };
            // Check the width-oriented layout first. Keep rank spacing for the caption and
            // marker runways. When it fits, retry with the preferred node separation.
            vertical.spacing.node = tight.spacing.node;
            let compact = WidthTrial {
                options: vertical,
                ..normal
            };
            match inputs.solve(compact, Some(&mut turned_order), expanded, work) {
                Ok((drawing, editor_choice)) => {
                    let mut best = WidthSolution {
                        drawing,
                        trial: compact,
                        editor_choice,
                        priority: 0,
                    };
                    if best.drawing.actual_width().is_some_and(|w| w <= max_width) {
                        if compact.options.spacing.node != normal.options.spacing.node {
                            match inputs.solve(normal, Some(&mut turned_order), expanded, work) {
                                Ok((drawing, editor_choice))
                                    if drawing.actual_width().is_some_and(|w| w <= max_width) =>
                                {
                                    return Ok(WidthSolution {
                                        drawing,
                                        trial: normal,
                                        editor_choice,
                                        priority: 0,
                                    });
                                }
                                Ok(_) | Err(LayoutError::Unroutable(_)) => {}
                                Err(error) => return Err(error),
                            }
                        }
                        return Ok(best);
                    }
                    if fold_wide_ranks {
                        try_fold(
                            &mut best,
                            inputs.graph(compact),
                            compact,
                            expanded,
                            max_width,
                            work,
                        )?;
                    }
                    if best.drawing.actual_width().is_some_and(|w| w < floor) {
                        return Ok(best);
                    }
                    early_turned = Some(best);
                }
                Err(LayoutError::Unroutable(_)) => {}
                Err(error) => return Err(error),
            }
        }
    } else if can_turn && !fixed_group_ports && !graph.lane_order.is_empty() {
        let floor = compound::swimlane_longitudinal_width_floor(graph, &tight, max_width, work)?;
        if floor > max_width {
            lanes_proven_too_wide = true;
            let mut turned = copy_graph(graph, work)?;
            let mut turned_wrapped = turned_options(wrapped);
            let turned_tight = turned_options(tight);
            turn_graph_to_direction(&mut turned, &mut turned_wrapped, Direction::Down, work)?;
            inputs.turned = Some(turned);
            let mut turned_pool = CandidatePool::default();
            let turn_trial = WidthTrial {
                options: turned_wrapped,
                turned: true,
                ..original
            };
            inputs.prepare(turn_trial, work)?;
            turned_pool.offer(inputs.solve(turn_trial, None, expanded, work), turn_trial)?;
            if turned_pool.fits(max_width) {
                return Ok(turned_pool.take_best());
            }
            let tight_turn_trial = WidthTrial {
                options: turned_tight,
                turned: true,
                tight_groups,
                ..original
            };
            inputs.tighten(tight_turn_trial, work)?;
            turned_pool.offer(
                inputs.solve(tight_turn_trial, None, expanded, work),
                tight_turn_trial,
            )?;
            if turned_pool.fits(max_width) {
                return Ok(turned_pool.take_best());
            }
            if turned_pool.has_candidates() {
                match turned_pool.resolve_best(inputs, expanded, work) {
                    Ok(best_turned) => {
                        if best_turned
                            .drawing
                            .actual_width()
                            .is_some_and(|w| w <= max_width || w < floor)
                        {
                            return Ok(best_turned);
                        }
                        early_turned_swimlane = Some(best_turned);
                    }
                    Err(compound::NO_LANE_EXIT) => {}
                    Err(error) => return Err(error),
                }
            }
        }
    }
    inputs.prepare(original, work)?;
    let packed_trial = WidthTrial {
        options: wrapped,
        ..original
    };
    let mut packed_flat = None;
    let mut initial_trial = if lanes_proven_too_wide {
        packed_trial
    } else {
        original
    };
    let mut precomputed = None;
    let compact_trial = WidthTrial {
        options: tight,
        tight_groups,
        ..original
    };
    let initial = if !fixed_group_ports
        && let Some(topology) = inputs.topology(original)
        && compound::Prepared::can_prove_width(graph, options, topology)
    {
        // This branch only has ordinary compound levels. Lane exits are resolved by
        // the general candidate path below.
        let (drawing, editor_choice) = work.capture_editor_choice(|work| {
            compound::Prepared::draw_wide(graph, options, topology, expanded, Some(max_width), work)
        })?;
        let (wide, editor_choice) = match drawing {
            Ok(wide) => (wide, editor_choice),
            Err(proof) => {
                inputs.tighten(compact_trial, work)?;
                let result = inputs.solve(compact_trial, None, expanded, work);
                match result {
                    Ok((drawing, choice))
                        if drawing.actual_width().is_some_and(|w| w <= max_width) =>
                    {
                        return Ok(WidthSolution {
                            drawing,
                            editor_choice: choice,
                            trial: compact_trial,
                            priority: 0,
                        });
                    }
                    Ok((drawing, choice))
                        if drawing
                            .actual_width()
                            .is_some_and(|w| w < proof.bound.next_down()) =>
                    {
                        // `compact` strictly beats `proof.bound`, so skip `proof.resume`.
                        // Still check natural packing on the tightened graph when lanes or
                        // disconnected group contents can pack differently.
                        let mut pool = CandidatePool::default();
                        pool.offer(Ok((drawing, choice)), compact_trial)?;
                        if !graph.groups.is_empty()
                            && options.packing != wrapped.packing
                            && has_multi_component_group(graph, work)?
                        {
                            let tight_natural = WidthTrial {
                                options: Options {
                                    packing: options.packing,
                                    ..tight
                                },
                                ..compact_trial
                            };
                            pool.offer(
                                inputs.solve(tight_natural, None, expanded, work),
                                tight_natural,
                            )?;
                        }
                        return pool.resolve_best(inputs, expanded, work);
                    }
                    Err(error) if !matches!(error, LayoutError::Unroutable(_)) => {
                        return Err(error);
                    }
                    other => precomputed = Some(other),
                }
                work.capture_editor_choice(|work| {
                    proof.resume(
                        graph,
                        options,
                        inputs.topology(original).expect("width proof has topology"),
                        expanded,
                        work,
                    )
                })?
            }
        };
        Ok((WidthDrawing::Compound(wide), editor_choice))
    } else if is_flat
        && graph.fit_width_node_outsets.is_empty()
        && options.packing != wrapped.packing
    {
        let packed = inputs.solve(packed_trial, Some(&mut normal_order), expanded, work)?;
        let WidthDrawing::Flat(drawing, width) = &packed.0 else {
            unreachable!("flat width trial returned a compound drawing");
        };
        let oversize_tile = *width > max_width;
        if drawing.stats.components <= 1 || oversize_tile {
            initial_trial = packed_trial;
            Ok(packed)
        } else {
            packed_flat = Some(packed);
            inputs.solve(original, Some(&mut normal_order), expanded, work)
        }
    } else {
        inputs.solve(
            initial_trial,
            is_flat.then_some(&mut normal_order),
            expanded,
            work,
        )
    };
    let mut pool = CandidatePool::default();
    match initial {
        Err(error) if error != compound::NO_LANE_EXIT => return Err(error),
        candidate => pool.offer(candidate, initial_trial)?,
    };
    if pool.fits(max_width) {
        return Ok(pool.take_best());
    }
    if pool
        .pending
        .first()
        .is_some_and(|(floor, _)| *floor <= max_width)
    {
        match pool.resolve_best(inputs, expanded, work) {
            Ok(natural)
                if natural
                    .drawing
                    .actual_width()
                    .is_some_and(|w| w <= max_width) =>
            {
                return Ok(natural);
            }
            Ok(natural) => {
                pool = CandidatePool {
                    best: Some(natural),
                    next_priority: 1,
                    ..Default::default()
                };
            }
            Err(compound::NO_LANE_EXIT) => pool = CandidatePool::default(),
            Err(error) => return Err(error),
        }
    }
    let group_packing_can_differ = !graph.groups.is_empty()
        && options.packing != wrapped.packing
        && has_multi_component_group(graph, work)?;
    let can_repack = (graph.lane_order.is_empty() || group_packing_can_differ)
        && !matches!(
        &pool.best,
        Some(WidthSolution {
            drawing: WidthDrawing::Flat(drawing, _),
            ..
        }) if drawing.stats.components <= 1
        );
    if can_repack && initial_trial.options.packing != wrapped.packing {
        let candidate = match packed_flat {
            Some(packed) => Ok(packed),
            None => inputs.solve(
                packed_trial,
                is_flat.then_some(&mut normal_order),
                expanded,
                work,
            ),
        };
        pool.offer(candidate, packed_trial)?;
        if pool.fits(max_width) {
            return Ok(pool.take_best());
        }
    }
    let compact = if let Some(result) = precomputed {
        result
    } else {
        // Tightening only changes padding and spacing, so retain the same hierarchy and sides.
        inputs.tighten(compact_trial, work)?;
        inputs.solve(
            compact_trial,
            is_flat.then_some(&mut normal_order),
            expanded,
            work,
        )
    };
    let compact_kept = pool.offer(compact, compact_trial)?;
    if pool.fits(max_width) {
        return Ok(pool.take_best());
    }
    // Tightened compound content can be wider with budget-constrained packing.
    if group_packing_can_differ {
        let tight_natural = WidthTrial {
            options: Options {
                packing: options.packing,
                ..if lanes_proven_too_wide {
                    *options
                } else {
                    tight
                }
            },
            ..if lanes_proven_too_wide {
                original
            } else {
                compact_trial
            }
        };
        pool.offer(
            inputs.solve(tight_natural, None, expanded, work),
            tight_natural,
        )?;
        if pool.fits(max_width) {
            return Ok(pool.take_best());
        }
    }

    if let Some(candidate) = early_turned {
        pool.offer(
            Ok((candidate.drawing, candidate.editor_choice)),
            candidate.trial,
        )?;
        let tight = turned_options(tight);
        let trial = WidthTrial {
            options: tight,
            turned: true,
            ..original
        };
        pool.offer(
            inputs.solve(trial, Some(&mut turned_order), expanded, work),
            trial,
        )?;
        let mut best = pool.take_best();
        if fold_wide_ranks && best.drawing.actual_width().is_some_and(|w| w > max_width) {
            try_fold(
                &mut best,
                inputs.graph(trial),
                trial,
                expanded,
                max_width,
                work,
            )?;
        }
        return Ok(best);
    }

    if let Some(candidate) = early_turned_swimlane {
        pool.offer(
            Ok((candidate.drawing, candidate.editor_choice)),
            candidate.trial,
        )?;
        return pool.resolve_best(inputs, expanded, work);
    }

    if can_turn {
        let mut turned = copy_graph(graph, work)?;
        turn_down(&mut turned, &wrapped, work)?;
        let wrapped = turned_options(wrapped);
        let tight = turned_options(tight);
        inputs.turned = Some(turned);
        let turn_trial = WidthTrial {
            options: wrapped,
            turned: true,
            ..original
        };
        inputs.prepare(turn_trial, work)?;
        let turned_kept = pool.offer(
            inputs.solve(
                turn_trial,
                is_flat.then_some(&mut turned_order),
                expanded,
                work,
            ),
            turn_trial,
        )?;
        if pool.fits(max_width) {
            return Ok(pool.take_best());
        }
        let tight_turn_trial = WidthTrial {
            options: tight,
            turned: true,
            ..compact_trial
        };
        inputs.tighten(tight_turn_trial, work)?;
        let tight_turn_kept = pool.offer(
            inputs.solve(
                tight_turn_trial,
                is_flat.then_some(&mut turned_order),
                expanded,
                work,
            ),
            tight_turn_trial,
        )?;
        let mut best = pool.resolve_best(inputs, expanded, work)?;
        if fold_wide_ranks && is_flat && best.drawing.actual_width().is_some_and(|w| w > max_width)
        {
            let trial = if turned_kept && !tight_turn_kept {
                turn_trial
            } else {
                tight_turn_trial
            };
            try_fold(
                &mut best,
                inputs.graph(trial),
                trial,
                expanded,
                max_width,
                work,
            )?;
        }
        return Ok(best);
    } else if fold_wide_ranks && is_flat {
        let mut best = pool.resolve_best(inputs, expanded, work)?;
        let trial = if compact_kept {
            WidthTrial {
                tight_groups: false,
                ..compact_trial
            }
        } else {
            original
        };
        try_fold(&mut best, graph, trial, expanded, max_width, work)?;
        return Ok(best);
    }
    pool.resolve_best(inputs, expanded, work)
}

fn try_fold(
    best: &mut WidthSolution,
    graph: &Graph,
    trial: WidthTrial,
    expanded: &mut Expanded,
    max_width: f64,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let candidate = work.capture_editor_choice(|work| {
        flat::fold(
            graph,
            &trial.options,
            expanded,
            max_width,
            LayoutDetail::Geometry,
            work,
        )
    });
    match candidate {
        Ok((Some(drawing), editor_choice)) => {
            let width = painted_width(graph, &drawing, work)?;
            if best
                .drawing
                .actual_width()
                .is_none_or(|best_w| width < best_w)
            {
                *best = WidthSolution {
                    drawing: WidthDrawing::Flat(drawing, width),
                    trial: WidthTrial {
                        fold_at: Some(max_width),
                        ..trial
                    },
                    editor_choice,
                    priority: best.priority,
                };
            }
        }
        Ok(_) | Err(LayoutError::Unroutable(_)) => {}
        Err(error) => return Err(error),
    }
    Ok(())
}

fn has_multi_component_group(graph: &Graph, work: &mut Work<'_>) -> LayoutResult<bool> {
    if !graph.lane_order.is_empty() && graph.lane_order.len() == graph.groups.len() {
        return Ok(false);
    }
    let nodes = graph.nodes.len();
    let root = graph.groups.len();
    let total = nodes
        .checked_add(root)
        .ok_or(crate::WorkError::ArithmeticOverflow)?;
    let charge = total
        .checked_add(
            root.checked_mul(4)
                .ok_or(crate::WorkError::ArithmeticOverflow)?,
        )
        .ok_or(crate::WorkError::ArithmeticOverflow)?;
    work.charge(charge)?;

    const UNSEEN: usize = usize::MAX;
    const VISITING: usize = usize::MAX - 1;
    let mut depths = crate::work::filled(root, UNSEEN)?;
    for &GroupId(lane) in &graph.lane_order {
        work.visit(1)?;
        depths[lane as usize] = 0;
    }
    let owner = |parent: Option<GroupId>, depths: &[usize]| {
        parent
            .map(|GroupId(group)| group as usize)
            .filter(|&group| depths[group] != 0)
            .unwrap_or(root)
    };
    let mut parents = reserved(root)?;
    for group in &graph.groups {
        work.visit(1)?;
        parents.push(owner(group.parent, &depths));
    }
    let mut path = Vec::new();
    for start in 0..root {
        work.visit(1)?;
        let mut group = start;
        while group != root && depths[group] == UNSEEN {
            work.visit(1)?;
            depths[group] = VISITING;
            crate::work::push(&mut path, group)?;
            group = parents[group];
        }
        let mut depth = if group == root { 0 } else { depths[group] };
        if depth == VISITING {
            return Ok(true);
        }
        while let Some(group) = path.pop() {
            work.visit(1)?;
            depth += 1;
            depths[group] = depth;
        }
    }

    let mut components = reserved(total)?;
    components.extend(0..total);
    let find = |components: &mut [usize], mut item: usize, work: &mut Work<'_>| {
        while components[item] != item {
            work.visit(1)?;
            components[item] = components[components[item]];
            item = components[item];
        }
        Ok::<_, LayoutError>(item)
    };
    let scope = |endpoint: Endpoint| match endpoint {
        Endpoint::Node(id) => {
            let item = id.0 as usize;
            (owner(graph.nodes[item].parent, &depths), Some(item))
        }
        Endpoint::Group(id) => (owner(Some(id), &depths), None),
    };
    let depth = |group: usize| depths.get(group).copied().unwrap_or(0);
    for edge in &graph.edges {
        work.visit(1)?;
        let (mut source_level, mut source_item) = scope(edge.source);
        let (mut target_level, mut target_item) = scope(edge.target);
        while source_level != target_level {
            work.visit(1)?;
            let source_depth = depth(source_level);
            let target_depth = depth(target_level);
            if source_depth >= target_depth {
                source_item = Some(nodes + source_level);
                source_level = parents[source_level];
            }
            if target_depth >= source_depth {
                target_item = Some(nodes + target_level);
                target_level = parents[target_level];
            }
        }
        if source_level != root
            && let (Some(source), Some(target)) = (source_item, target_item)
        {
            let source = find(&mut components, source, work)?;
            let target = find(&mut components, target, work)?;
            components[source] = target;
        }
    }

    let mut first_component = crate::work::filled(root, None)?;
    let members = graph
        .nodes
        .iter()
        .map(|node| owner(node.parent, &depths))
        .chain(parents);
    for (item, group) in members.enumerate() {
        work.visit(1)?;
        if let Some(first) = first_component.get_mut(group) {
            let component = find(&mut components, item, work)?;
            if *first.get_or_insert(component) != component {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn validate_original_edges(graph: &Graph, work: &mut Work<'_>) -> LayoutResult<bool> {
    let missing = LayoutError::InvalidInput("edge endpoint is outside its input array");
    let mut fixed_group_ports = false;
    for edge in &graph.edges {
        work.visit(1)?;
        validate::edge(edge)?;
        for (endpoint, port) in [
            (edge.source, edge.source_port),
            (edge.target, edge.target_port),
        ] {
            match endpoint {
                Endpoint::Node(id) => {
                    let node = graph.nodes.get(id.0 as usize).ok_or(missing)?;
                    validate::port(node.size, port)?;
                }
                Endpoint::Group(id) => {
                    graph.groups.get(id.0 as usize).ok_or(missing)?;
                    if let PortSideHint::FixedOffset { offset, .. } = port {
                        if !offset.is_finite() {
                            return Err(LayoutError::InvalidInput("non-finite group port offset"));
                        }
                        fixed_group_ports = true;
                    }
                }
            }
        }
    }
    Ok(fixed_group_ports)
}

pub(super) fn copy_graph(graph: &Graph, work: &mut Work<'_>) -> LayoutResult<Graph> {
    fn copy<T: Copy>(items: &[T], work: &mut Work<'_>) -> LayoutResult<Vec<T>> {
        work.charge(items.len())?;
        let mut result = reserved(items.len())?;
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

fn opposite_direction(direction: Direction) -> Direction {
    match direction {
        Direction::Down => Direction::Up,
        Direction::Up => Direction::Down,
        Direction::Right => Direction::Left,
        Direction::Left => Direction::Right,
    }
}

fn lane_padding_sides(direction: Direction) -> [crate::Side; 4] {
    match direction {
        Direction::Down => [
            crate::Side::Top,
            crate::Side::Bottom,
            crate::Side::Left,
            crate::Side::Right,
        ],
        Direction::Up => [
            crate::Side::Bottom,
            crate::Side::Top,
            crate::Side::Left,
            crate::Side::Right,
        ],
        Direction::Right => [
            crate::Side::Left,
            crate::Side::Right,
            crate::Side::Top,
            crate::Side::Bottom,
        ],
        Direction::Left => [
            crate::Side::Right,
            crate::Side::Left,
            crate::Side::Top,
            crate::Side::Bottom,
        ],
    }
}

fn turn_lane_insets(insets: Insets, original: Direction, target: Direction) -> Insets {
    let values = [insets.top, insets.right, insets.bottom, insets.left];
    let src = lane_padding_sides(original);
    let dst = lane_padding_sides(target);
    let mut rotated = [0.0; 4];
    for (s, d) in src.into_iter().zip(dst) {
        rotated[d as usize] = values[s as usize];
    }
    Insets {
        top: rotated[crate::Side::Top as usize],
        right: rotated[crate::Side::Right as usize],
        bottom: rotated[crate::Side::Bottom as usize],
        left: rotated[crate::Side::Left as usize],
    }
}

pub(crate) fn stage_turn(
    graph: &Graph,
    mut options: Options,
    target: Direction,
    work: &mut Work<'_>,
) -> LayoutResult<(Graph, Options)> {
    validate::options(&options)?;
    validate::width_outsets(graph, work)?;
    validate_original_edges(graph, work)?;
    let mut turned = copy_graph(graph, work)?;
    turn_graph_to_direction(&mut turned, &mut options, target, work)?;
    for node in &turned.nodes {
        work.visit(1)?;
        validate::node(node)?;
        if node
            .parent
            .is_some_and(|id| id.0 as usize >= turned.groups.len())
        {
            return Err(LayoutError::InvalidInput(
                "parent is outside the group array",
            ));
        }
    }
    for group in &turned.groups {
        work.visit(1)?;
        if !validate::measured_group(group)
            || group
                .parent
                .is_some_and(|id| id.0 as usize >= turned.groups.len())
        {
            return Err(LayoutError::InvalidInput(
                "invalid group measurements or parent",
            ));
        }
    }
    for constraint in &turned.rank_constraints {
        work.visit(1)?;
        for endpoint in [constraint.source, constraint.target] {
            if match endpoint {
                Endpoint::Node(id) => id.0 as usize >= turned.nodes.len(),
                Endpoint::Group(id) => id.0 as usize >= turned.groups.len(),
            } {
                return Err(LayoutError::InvalidInput(
                    "rank constraint endpoint is outside its input array",
                ));
            }
        }
    }
    if !turned.lane_order.is_empty() {
        compound::validate_lane_order(&turned, work)?;
    }
    validate_original_edges(&turned, work)?;
    Ok((turned, options))
}

// The adaptive solver owns its candidate, so it can transform it in place.
fn turn_graph_to_direction(
    graph: &mut Graph,
    options: &mut Options,
    target: Direction,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let original = graph.direction;
    if target == original {
        return Ok(());
    }
    let original_axis = original.axis();
    let target_axis = target.axis();
    if original_axis == target_axis {
        graph.direction = target;
        return Ok(());
    }
    options.group_policy.inherit_crossed_direction = false;
    let flat = graph.groups.is_empty();
    let lanes = !graph.lane_order.is_empty();
    let lane_shell = |id: GroupId| {
        lanes
            && graph
                .groups
                .get(id.0 as usize)
                .is_some_and(|group| group.parent.is_none())
    };
    let levels = if flat {
        None
    } else {
        Some(crate::compound::authored_directions(graph, work)?)
    };
    for node in &graph.nodes {
        work.visit(1)?;
        if let Some(parent) = node.parent
            && (parent.0 as usize) >= graph.groups.len()
        {
            return Err(LayoutError::InvalidInput(
                "parent is outside the group array",
            ));
        }
    }
    let node_axis = |node: &crate::NodeSpec| {
        levels
            .as_ref()
            .map_or(original_axis, |levels| levels.axis(node.parent))
    };
    graph.direction = target;
    let turn_port = |endpoint, opposite, hint, work: &mut Work<'_>| -> LayoutResult<_> {
        if matches!(endpoint, Endpoint::Group(id) if lane_shell(id)) {
            return Ok(flat::turn_port(original, target, hint));
        }
        let side = match hint {
            PortSideHint::Auto => return Ok(hint),
            PortSideHint::Side(side) | PortSideHint::FixedOffset { side, .. } => side,
        };
        let (node, axis) = match endpoint {
            Endpoint::Node(id) => {
                let node = *graph
                    .nodes
                    .get(id.0 as usize)
                    .ok_or(LayoutError::InvalidInput(
                        "edge endpoint is outside its input array",
                    ))?;
                validate::port(node.size, hint)?;
                (Some(node), node_axis(&node))
            }
            Endpoint::Group(id) => {
                let levels = levels.as_ref().ok_or(LayoutError::InvalidInput(
                    "group port is outside the group array",
                ))?;
                if matches!(hint, PortSideHint::FixedOffset { offset, .. } if !offset.is_finite()) {
                    return Err(LayoutError::InvalidInput("non-finite group port offset"));
                }
                (
                    None,
                    levels.group_port_axis(id, opposite, &graph.nodes, work)?,
                )
            }
        };
        if axis == target_axis {
            return Ok(hint);
        }
        // An upright box keeps its authored perpendicular contacts. A flow-relative contour
        // turns with its level, so the perpendicular contacts turn with the contour as well.
        let rotates_contour = node.is_some_and(|node| node.flow_relative_axis == Some(axis));
        if side.axis() == target_axis && !lanes && !rotates_contour {
            return Ok(hint);
        }
        let turned = flat::turn_port(original, target, hint);
        if let (Some(mut node), PortSideHint::FixedOffset { side, .. }) = (node, turned) {
            let measured = node.size;
            node.align_flow(target);
            if (!flat && validate::port(measured, turned).is_err())
                || validate::port(node.size, turned).is_err()
            {
                return Ok(PortSideHint::Side(side));
            }
        }
        Ok(turned)
    };
    for edge in &mut graph.edges {
        work.visit(1)?;
        edge.source_port = turn_port(edge.source, edge.target, edge.source_port, work)?;
        edge.target_port = turn_port(edge.target, edge.source, edge.target_port, work)?;
    }
    for node in &mut graph.nodes {
        work.visit(1)?;
        let primary = node.port_span;
        node.port_span = node.perpendicular_port_span.or(primary);
        node.perpendicular_port_span = primary.or_else(|| {
            // A level already aligned to `target_axis` reads the perpendicular span as its
            // primary span. Keep its secondary span inheriting that same value after turning.
            node.port_span
                .filter(|_| node_axis(node) == original_axis)
                .map(|_| {
                    let extent = match target_axis {
                        Axis::Vertical => node.size.height,
                        Axis::Horizontal => node.size.width,
                    };
                    (extent - 2.0 * options.spacing.corner_clearance).max(0.0)
                })
        });
        if flat {
            node.align_flow(target);
        }
    }
    let opposite = opposite_direction(target);
    for group in &mut graph.groups {
        work.visit(1)?;
        if lanes && group.parent.is_none() {
            if let Some(title) = &mut group.title {
                std::mem::swap(&mut title.width, &mut title.height);
            }
            std::mem::swap(&mut group.min_size.width, &mut group.min_size.height);
            group.padding = turn_lane_insets(group.padding, original, target);
            group.direction = Some(target);
            continue;
        }
        if let Some(direction) = group.width_turn_direction {
            group.direction = Some(direction);
        } else if let Some(direction) = group.direction
            && direction.axis() == original_axis
        {
            group.direction = Some(if direction == original {
                target
            } else {
                opposite
            });
        }
    }
    Ok(())
}

fn turn_down(graph: &mut Graph, options: &Options, work: &mut Work<'_>) -> LayoutResult<()> {
    let mut turned_options = *options;
    turn_graph_to_direction(graph, &mut turned_options, Direction::Down, work)
}

fn turned_options(mut options: Options) -> Options {
    options.group_policy.inherit_crossed_direction = false;
    if let Some(rank) = options.turned_vertical_rank_spacing {
        options.spacing.rank = rank;
        options.spacing.component = options.spacing.component.max(rank);
    }
    options
}

fn tighten_groups(graph: &mut Graph, work: &mut Work<'_>) -> LayoutResult<()> {
    let lanes = !graph.lane_order.is_empty();
    for group in &mut graph.groups {
        work.visit(1)?;
        if group.preserve_padding_in_fit_width {
            continue;
        }
        if lanes && group.parent.is_none() {
            // Preserve the body gap after the lane header on the entry face.
            let Insets {
                top,
                right,
                bottom,
                left,
            } = &mut group.padding;
            for (entry, inset) in [
                (Direction::Down, top),
                (Direction::Left, right),
                (Direction::Up, bottom),
                (Direction::Right, left),
            ] {
                if entry != graph.direction {
                    *inset *= 0.6;
                }
            }
            continue;
        }
        let title_height = group.title.map_or(0.0, |title| title.height);
        let [top, bottom] = match group.title_position {
            TitlePosition::TopAuto
            | TitlePosition::TopLeft
            | TitlePosition::TopCenter
            | TitlePosition::TopRight => [title_height, 0.0],
            _ => [0.0, title_height],
        };
        let tighten = |padding: f64, title: f64| {
            let band = padding.min(title);
            band + 0.6 * (padding - band)
        };
        group.padding.top = tighten(group.padding.top, top);
        group.padding.bottom = tighten(group.padding.bottom, bottom);
        group.padding.left *= 0.6;
        group.padding.right *= 0.6;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        EdgeSpec, GroupSpec, NodeId, NodeSpec, RoutingStyle, Side, Size, WorkControl, WorkError,
    };

    #[test]
    fn width_turn_uses_host_not_the_margin_reduced_content_budget() {
        let graph = Graph {
            direction: Direction::Right,
            nodes: (0..4)
                .map(|seq| {
                    NodeSpec::new(
                        Size {
                            width: 140.0,
                            height: 36.0,
                        },
                        seq,
                    )
                })
                .collect(),
            edges: (0..3)
                .map(|seq| EdgeSpec::new(NodeId(seq).into(), NodeId(seq + 1).into()))
                .collect(),
            ..Graph::default()
        };
        let layout = |host_width: f64| {
            let content_budget = host_width - 40.0;
            let options = Options {
                width_policy: WidthPolicy::fit_width_for_host(
                    host_width,
                    content_budget,
                    true,
                    640.0,
                    false,
                ),
                ..Options::default()
            };
            crate::layout(&graph, &options).unwrap()
        };
        let wide_host = layout(650.0);
        assert_eq!(wide_host.direction, Direction::Right);
        assert!(wide_host.bounds.width > 610.0);
        let narrow_host = layout(630.0);
        assert_eq!(narrow_host.direction, Direction::Down);
        assert!(narrow_host.bounds.width < 590.0);
    }

    #[test]
    fn fit_width_preserves_natural_packing_when_it_already_fits() {
        let graph = Graph {
            direction: Direction::Down,
            nodes: (0..6)
                .map(|seq| {
                    NodeSpec::new(
                        Size {
                            width: 80.0,
                            height: 50.0,
                        },
                        seq,
                    )
                })
                .collect(),
            ..Graph::default()
        };
        let natural = crate::layout(&graph, &Options::default()).unwrap();
        let options = Options {
            width_policy: WidthPolicy::fit_width_for_host(500.0, 480.0, true, 640.0, false),
            ..Options::default()
        };
        let fitted = crate::layout(&graph, &options).unwrap();
        assert_eq!(fitted.nodes, natural.nodes);
        assert_eq!(fitted.bounds, natural.bounds);
    }

    #[test]
    fn fit_width_repacking_counts_projected_group_connections() {
        let size = Size {
            width: 80.0,
            height: 50.0,
        };
        let mut graph = Graph {
            groups: (0..3).map(GroupSpec::new).collect(),
            nodes: (0..2).map(|seq| NodeSpec::new(size, seq)).collect(),
            edges: vec![EdgeSpec::new(NodeId(0).into(), NodeId(1).into())],
            ..Graph::default()
        };
        graph.groups[1].parent = Some(GroupId(0));
        graph.groups[2].parent = Some(GroupId(0));
        graph.nodes[0].parent = Some(GroupId(1));
        graph.nodes[1].parent = Some(GroupId(2));
        let mut control = crate::NoopWorkControl;
        let mut work = Work::new(&mut control);
        assert!(!has_multi_component_group(&graph, &mut work).unwrap());
        graph.edges.clear();
        assert!(has_multi_component_group(&graph, &mut work).unwrap());
        graph.lane_order.push(GroupId(0));
        assert!(!has_multi_component_group(&graph, &mut work).unwrap());
    }

    #[test]
    fn fit_width_does_not_treat_invalid_input_as_a_rejected_candidate() {
        let trial = WidthTrial {
            options: Options::default(),
            turned: false,
            tight_groups: false,
            fold_at: None,
        };
        let mut pool = CandidatePool::default();
        for error in [
            LayoutError::InvalidInput("port offset outside face"),
            LayoutError::Precision("route exceeds coordinate precision"),
        ] {
            assert_eq!(pool.offer(Err(error), trial), Err(error));
        }
        assert_eq!(
            pool.offer(Err(LayoutError::Unroutable("blocked")), trial),
            Ok(false)
        );
    }

    #[test]
    fn fit_width_keeps_a_valid_fixed_group_port_when_tight_padding_cannot_hold_it() {
        let mut group = GroupSpec::new(0);
        group.padding.left = 100.0;
        group.padding.right = 100.0;
        let mut node = NodeSpec::new(
            Size {
                width: 40.0,
                height: 40.0,
            },
            0,
        );
        node.parent = Some(GroupId(0));
        let mut edge = EdgeSpec::new(GroupId(0).into(), NodeId(0).into());
        edge.source_port = PortSideHint::FixedOffset {
            side: Side::Top,
            offset: 100.0,
        };
        let mut graph = Graph {
            groups: vec![group],
            nodes: vec![node],
            edges: vec![edge],
            ..Graph::default()
        };
        let natural_options = Options {
            routing: RoutingStyle::Orthogonal,
            ..Options::default()
        };
        let natural = crate::layout(&graph, &natural_options).unwrap();
        let fitted_options = Options {
            width_policy: WidthPolicy::FitWidth {
                max_width: natural.bounds.width - 1.0,
                allow_turn: false,
                turn_breakpoint: 640.0,
                fold_wide_ranks: false,
            },
            ..natural_options
        };
        let fitted = crate::layout(&graph, &fitted_options).unwrap();
        assert_eq!(fitted.groups[0].rect, natural.groups[0].rect);
        assert_eq!(
            fitted.edges[0].points[0].x - fitted.groups[0].rect.center().x,
            100.0
        );

        graph.groups[0].padding.left *= 0.6;
        graph.groups[0].padding.right *= 0.6;
        assert_eq!(
            crate::layout(&graph, &fitted_options),
            Err(compound::GROUP_PORT_OUTSIDE_FACE)
        );
    }

    #[test]
    fn compound_width_trial_admits_copy_before_staging_and_keeps_natural_input() {
        struct DenyCopies;
        impl WorkControl for DenyCopies {
            fn check(&mut self) -> Result<(), WorkError> {
                Ok(())
            }

            fn charge(&mut self, _units: usize) -> Result<(), WorkError> {
                Err(WorkError::Interrupted)
            }
        }
        let mut group = GroupSpec::new(0);
        group.padding.left = 50.0;
        let graph = Graph {
            groups: vec![group],
            ..Graph::default()
        };
        let trial = WidthTrial {
            options: Options::default(),
            turned: false,
            tight_groups: true,
            fold_at: None,
        };
        let mut inputs = TrialInputs::new(&graph, trial.options.packing);
        let mut meter = DenyCopies;
        let mut work = Work::new(&mut meter);
        assert_eq!(
            inputs.tighten(trial, &mut work),
            Err(WorkError::Interrupted.into())
        );
        assert!(inputs.compact[0].is_none());
        inputs
            .tighten(trial, &mut Work::new(&mut crate::NoopWorkControl))
            .unwrap();
        assert_eq!(inputs.graph(trial).groups[0].padding.left, 30.0);
        assert_eq!(inputs.original_axis(false).groups[0].padding.left, 50.0);
    }

    #[test]
    fn turning_is_atomic_on_invalid_ports_and_late_work_failure() {
        #[derive(Default)]
        struct Meter {
            checks: usize,
            fail_at: Option<(usize, WorkError)>,
        }
        impl WorkControl for Meter {
            fn check(&mut self) -> Result<(), WorkError> {
                self.checks += 1;
                match self.fail_at {
                    Some((at, error)) if at == self.checks => Err(error),
                    _ => Ok(()),
                }
            }
            fn charge(&mut self, _: usize) -> Result<(), WorkError> {
                Ok(())
            }
        }

        let make_node = |seq| {
            NodeSpec::new(
                Size {
                    width: 100.0,
                    height: 40.0,
                },
                seq,
            )
        };
        let mut edge = EdgeSpec::new(NodeId(0).into(), NodeId(1).into());
        edge.source_port = PortSideHint::FixedOffset {
            side: Side::Right,
            offset: 10.0,
        };
        let original = Graph {
            direction: Direction::Right,
            nodes: vec![make_node(0), make_node(1)],
            edges: vec![edge; 2],
            ..Graph::default()
        };
        let original_options = Options::default();
        let mut invalid = original.clone();
        invalid.edges[1].target_port = PortSideHint::FixedOffset {
            side: Side::Left,
            offset: 25.0,
        };
        let invalid_before = invalid.clone();
        let mut options = original_options;
        assert_eq!(
            crate::turn_graph_to_direction(
                &mut invalid,
                &mut options,
                Direction::Down,
                &mut Meter::default()
            ),
            Err(LayoutError::InvalidInput("port offset outside face")),
        );
        assert_eq!(invalid, invalid_before);
        assert_eq!(options, original_options);

        let (mut expected, mut expected_options) = (original.clone(), original_options);
        let mut reference = Meter::default();
        crate::turn_graph_to_direction(
            &mut expected,
            &mut expected_options,
            Direction::Down,
            &mut reference,
        )
        .unwrap();
        for (at, error) in [
            (1, WorkError::Interrupted),
            (reference.checks, WorkError::Interrupted),
            (reference.checks, WorkError::ArithmeticOverflow),
        ] {
            let (mut graph, mut options) = (original.clone(), original_options);
            let mut meter = Meter {
                checks: 0,
                fail_at: Some((at, error)),
            };
            assert_eq!(
                crate::turn_graph_to_direction(
                    &mut graph,
                    &mut options,
                    Direction::Down,
                    &mut meter
                ),
                Err(error.into())
            );
            assert_eq!(graph, original);
            assert_eq!(options, original_options);
            crate::turn_graph_to_direction(
                &mut graph,
                &mut options,
                Direction::Down,
                &mut Meter::default(),
            )
            .unwrap();
            assert_eq!(graph, expected);
            assert_eq!(options, expected_options);
        }
    }

    #[test]
    fn an_early_turn_keeps_normal_node_spacing_when_the_new_axis_fits() {
        let graph = Graph {
            direction: Direction::Right,
            nodes: (0..5)
                .map(|id| {
                    NodeSpec::new(
                        Size {
                            width: 100.0,
                            height: 40.0,
                        },
                        id,
                    )
                })
                .collect(),
            edges: [(0, 1), (1, 2), (2, 3), (1, 4)]
                .map(|(from, to)| EdgeSpec::new(NodeId(from).into(), NodeId(to).into()))
                .into(),
            ..Default::default()
        };
        let mut options = Options {
            width_policy: WidthPolicy::FitWidth {
                max_width: 350.0,
                allow_turn: true,
                turn_breakpoint: 500.0,
                fold_wide_ranks: false,
            },
            ..Default::default()
        };
        options.spacing.node = 64.0;
        let trial = candidates(
            &mut TrialInputs::new(&graph, options.packing),
            &options,
            &mut Expanded::default(),
            &mut Work::new(&mut crate::NoopWorkControl),
        )
        .unwrap();
        assert!(trial.trial.turned);
        assert!(trial.drawing.actual_width().is_some_and(|w| w <= 350.0));
        assert_eq!(trial.trial.options.spacing.node, 64.0);
    }

    #[test]
    fn a_width_turn_keeps_owned_node_and_rank_gaps() {
        let size = Size {
            width: 100.0,
            height: 40.0,
        };
        let graph = Graph {
            direction: Direction::Right,
            nodes: (0..4).map(|id| NodeSpec::new(size, id)).collect(),
            edges: [(0, 1), (1, 2), (1, 3)]
                .map(|(from, to)| EdgeSpec::new(NodeId(from).into(), NodeId(to).into()))
                .into(),
            ..Default::default()
        };
        let mut options = Options {
            preserve_node_spacing_in_fit_width: true,
            preserve_rank_spacing_in_fit_width: true,
            width_policy: WidthPolicy::FitWidth {
                max_width: 240.0,
                allow_turn: true,
                turn_breakpoint: 300.0,
                fold_wide_ranks: false,
            },
            ..Default::default()
        };
        options.spacing.node = 64.0;
        options.spacing.rank = 82.0;
        let output = crate::layout(&graph, &options).unwrap();
        assert_eq!(output.direction, Direction::Down);
        let [a, b, c, d] = output.nodes.as_slice() else {
            panic!("expected four node occurrences");
        };
        assert!(output.bounds.width >= 264.0);
        assert!((b.y - (a.y + a.height) - 82.0).abs() < 1e-6);
        assert!(((c.x - d.x).abs() - c.width - 64.0).abs() < 1e-6);

        options.preserve_node_spacing_in_fit_width = false;
        let compact = crate::layout(&graph, &options).unwrap();
        assert!(compact.bounds.width <= 240.0);
    }

    #[test]
    fn a_tight_width_candidate_keeps_owned_group_padding() {
        let mut leaf = NodeSpec::new(
            Size {
                width: 100.0,
                height: 40.0,
            },
            0,
        );
        leaf.parent = Some(GroupId(0));
        let mut group = GroupSpec::new(1);
        group.padding = Insets {
            left: 50.0,
            right: 50.0,
            ..Default::default()
        };
        let graph = Graph {
            nodes: vec![leaf],
            groups: vec![group],
            ..Default::default()
        };
        let mut options = Options {
            preserve_group_padding_in_fit_width: true,
            width_policy: WidthPolicy::FitWidth {
                max_width: 170.0,
                allow_turn: false,
                turn_breakpoint: 0.0,
                fold_wide_ranks: false,
            },
            ..Default::default()
        };
        let output = crate::layout(&graph, &options).unwrap();
        assert_eq!(output.bounds.width, 200.0);
        assert_eq!(output.nodes[0].x - output.groups[0].rect.x, 50.0);

        options.preserve_group_padding_in_fit_width = false;
        let compact = crate::layout(&graph, &options).unwrap();
        assert_eq!(compact.bounds.width, 160.0);
    }

    #[test]
    fn a_width_turn_transposes_lane_minima_and_resolves_ports_below_the_shell() {
        for (direction, expected, offset) in [
            (Direction::Right, Side::Left, 9.),
            (Direction::Left, Side::Left, -9.),
        ] {
            let mut graph = Graph {
                direction,
                groups: (0..3).map(GroupSpec::new).collect(),
                lane_order: vec![GroupId(0)],
                ..Graph::default()
            };
            graph.groups[0].direction = Some(Direction::Up);
            graph.groups[0].min_size = Size {
                width: 500.,
                height: 60.,
            };
            graph.groups[1].parent = Some(GroupId(0));
            graph.groups[2].parent = Some(GroupId(1));
            graph.groups[2].direction = Some(Direction::Up);
            for owner in 0..3 {
                let mut node = NodeSpec::new(
                    Size {
                        width: 56.,
                        height: 40.,
                    },
                    owner,
                );
                node.parent = Some(GroupId(owner));
                graph.nodes.push(node);
            }
            let pin = PortSideHint::FixedOffset {
                side: Side::Top,
                offset: 9.,
            };
            for (from, to) in [(0, 1), (1, 2)] {
                let mut edge = EdgeSpec::new(NodeId(from).into(), NodeId(to).into());
                edge.source_port = pin;
                edge.target_port = pin;
                graph.edges.push(edge);
            }
            turn_down(
                &mut graph,
                &Options::default(),
                &mut Work::new(&mut crate::NoopWorkControl),
            )
            .unwrap();
            assert_eq!(
                graph.groups[0].min_size,
                Size {
                    width: 60.,
                    height: 500.
                }
            );
            let transformed = PortSideHint::FixedOffset {
                side: expected,
                offset,
            };
            assert_eq!(graph.edges[0].source_port, transformed);
            assert_eq!(graph.edges[0].target_port, transformed);
            assert_eq!(graph.edges[1].source_port, transformed);
            assert_eq!(graph.edges[1].target_port, pin);
        }
    }

    #[test]
    fn an_unavailable_optional_lane_refinement_does_not_copy_the_graph() {
        struct NoWork;
        impl WorkControl for NoWork {
            fn check(&mut self) -> Result<(), WorkError> {
                Ok(())
            }
            fn charge(&mut self, _: usize) -> Result<(), WorkError> {
                panic!("a declined refinement must not charge mandatory work")
            }
        }
        let graph = Graph {
            nodes: vec![NodeSpec::new(Size::default(), 0)],
            ..Graph::default()
        };
        let mut trial = WidthTrial {
            options: Options {
                routing: RoutingStyle::Orthogonal,
                global_orthogonal: true,
                ..Options::default()
            },
            turned: true,
            tight_groups: false,
            fold_at: None,
        };
        for cap in [0, trial.options.caps.max_ortho_grid_nodes] {
            trial.options.caps.max_ortho_grid_nodes = cap;
            let mut drawing = Solved::flat(LayoutOutput::default());
            trial
                .refine_lanes(&graph, &mut drawing, &mut Work::new(&mut NoWork))
                .unwrap();
            assert_eq!(drawing.output, LayoutOutput::default());
        }
    }

    #[test]
    fn a_horizontal_width_trial_remaps_flow_ports_and_matching_subgroups() {
        for (direction, source, target) in [
            (Direction::Right, Side::Right, Side::Left),
            (Direction::Left, Side::Left, Side::Right),
        ] {
            for grouped in [false, true] {
                let mut graph = Graph {
                    direction,
                    nodes: (0..4)
                        .map(|id| {
                            NodeSpec::new(
                                Size {
                                    width: 120.,
                                    height: 56.,
                                },
                                id,
                            )
                        })
                        .collect(),
                    edges: (0..3)
                        .map(|id| EdgeSpec::new(NodeId(id).into(), NodeId(id + 1).into()))
                        .collect(),
                    ..Default::default()
                };
                if grouped {
                    let mut group = GroupSpec::new(0);
                    group.direction = Some(direction);
                    graph.groups.push(group);
                    for node in &mut graph.nodes[..2] {
                        node.parent = Some(GroupId(0));
                    }
                }
                graph.edges[0].source_port = PortSideHint::FixedOffset {
                    side: source,
                    offset: 12.,
                };
                graph.edges[0].target_port = PortSideHint::FixedOffset {
                    side: target,
                    offset: -9.,
                };
                let options = Options {
                    width_policy: WidthPolicy::FitWidth {
                        max_width: 220.,
                        allow_turn: true,
                        turn_breakpoint: 300.,
                        fold_wide_ranks: false,
                    },
                    ..Default::default()
                };
                let drawing = crate::layout(&graph, &options).unwrap();
                assert_eq!(drawing.direction, Direction::Down);
                assert!(drawing.bounds.width <= 220.);
                if grouped {
                    assert_eq!(drawing.groups[0].effective_direction, Direction::Down);
                    assert!(!drawing.border_stitches.is_empty());
                }
                let route = &drawing.edges[0];
                assert_eq!(route.ports, (Side::Bottom, Side::Top));
                assert_eq!(route.points[0].x, drawing.nodes[0].center().x + 12.);
                assert_eq!(
                    route.points.last().unwrap().x,
                    drawing.nodes[1].center().x - 9.
                );
            }
        }
    }

    #[test]
    fn a_width_turn_preserves_physical_pins_in_authored_vertical_scopes() {
        let mut graph = Graph {
            direction: Direction::Left,
            groups: vec![GroupSpec::new(0), GroupSpec::new(1)],
            nodes: vec![NodeSpec::new(
                Size {
                    width: 40.,
                    height: 100.,
                },
                0,
            )],
            ..Default::default()
        };
        graph.groups[0].parent = Some(GroupId(1));
        graph.groups[1].direction = Some(Direction::Down);
        graph.nodes[0].parent = Some(GroupId(0));
        let pin = PortSideHint::FixedOffset {
            side: Side::Right,
            offset: 35.,
        };
        let mut edge = EdgeSpec::new(NodeId(0).into(), GroupId(0).into());
        edge.source_port = pin;
        edge.target_port = pin;
        graph.edges.push(edge);
        turn_down(
            &mut graph,
            &Options::default(),
            &mut Work::new(&mut crate::NoopWorkControl),
        )
        .unwrap();
        assert_eq!(graph.direction, Direction::Down);
        assert_eq!(graph.edges[0].source_port, pin);
        assert_eq!(graph.edges[0].target_port, pin);
    }

    #[test]
    fn width_trials_score_child_shapes_on_the_enclosing_flow_within_a_fixed_scope() {
        let mut wrapper = GroupSpec::new(0);
        wrapper.direction = Some(Direction::Right);
        wrapper.width_turn_direction = Some(Direction::Right);
        wrapper.flow_relative_children_follow_parent = true;
        let mut bar = NodeSpec::new(
            Size {
                width: 10.0,
                height: 300.0,
            },
            0,
        );
        bar.parent = Some(GroupId(0));
        bar.flow_relative_axis = Some(Axis::Horizontal);
        let mut note = NodeSpec::new(
            Size {
                width: 52.0,
                height: 36.0,
            },
            1,
        );
        note.parent = bar.parent;
        let graph = Graph {
            direction: Direction::Right,
            nodes: vec![bar, note],
            groups: vec![wrapper],
            edges: vec![EdgeSpec::new(NodeId(0).into(), NodeId(1).into())],
            ..Default::default()
        };
        let options = |allow_turn| Options {
            width_policy: WidthPolicy::FitWidth {
                max_width: 40.0,
                allow_turn,
                turn_breakpoint: 640.0,
                fold_wide_ranks: false,
            },
            ..Default::default()
        };
        let turned_candidate = {
            let mut graph = graph.clone();
            let options = Options::default();
            turn_down(
                &mut graph,
                &options,
                &mut Work::new(&mut crate::NoopWorkControl),
            )
            .unwrap();
            crate::layout(&graph, &options).unwrap()
        };
        assert_eq!(
            turned_candidate.groups[0].effective_direction,
            Direction::Right
        );
        assert_eq!(turned_candidate.nodes[0].width, 300.0);
        assert!(turned_candidate.nodes[0].center().x < turned_candidate.nodes[1].center().x);
        let best = crate::layout(&graph, &options(true)).unwrap();
        let unturned = crate::layout(&graph, &options(false)).unwrap();
        assert_eq!(best.direction, Direction::Right);
        assert_eq!(best.bounds, unturned.bounds);
        assert!(best.bounds.width < turned_candidate.bounds.width);
    }

    #[test]
    fn a_width_turn_maps_perpendicular_face_hints_on_flow_relative_nodes() {
        for (direction, offset) in [(Direction::Right, 12.), (Direction::Left, -12.)] {
            for mode in [None, Some(Direction::Down), Some(direction)] {
                let mut graph = Graph {
                    direction,
                    nodes: (0..2)
                        .map(|seq| {
                            let mut node = NodeSpec::new(
                                Size {
                                    width: 80.,
                                    height: 60.,
                                },
                                seq,
                            );
                            node.flow_relative_axis = Some(if mode == Some(Direction::Down) {
                                Axis::Vertical
                            } else {
                                Axis::Horizontal
                            });
                            node
                        })
                        .collect(),
                    ..Graph::default()
                };
                if let Some(mode) = mode {
                    let mut group = GroupSpec::new(0);
                    group.direction = Some(mode);
                    graph.groups.push(group);
                    graph.nodes[0].parent = Some(GroupId(0));
                    graph.nodes[1].parent = Some(GroupId(0));
                }
                let mut edge = EdgeSpec::new(NodeId(0).into(), NodeId(1).into());
                edge.source_port = PortSideHint::FixedOffset {
                    side: Side::Top,
                    offset: 12.,
                };
                edge.target_port = PortSideHint::Side(Side::Bottom);
                graph.edges.push(edge);
                turn_down(
                    &mut graph,
                    &Options::default(),
                    &mut Work::new(&mut crate::NoopWorkControl),
                )
                .unwrap();
                let actual = graph.edges[0];
                let expected = if mode == Some(Direction::Down) {
                    (edge.source_port, edge.target_port)
                } else {
                    (
                        PortSideHint::FixedOffset {
                            side: Side::Left,
                            offset,
                        },
                        PortSideHint::Side(Side::Right),
                    )
                };
                assert_eq!(
                    (actual.source_port, actual.target_port),
                    expected,
                    "{direction:?} {mode:?}"
                );
            }
        }
    }

    #[test]
    fn a_width_turn_uses_the_level_that_routes_each_group_contact() {
        let mut graph = Graph {
            direction: Direction::Left,
            groups: (0..4).map(GroupSpec::new).collect(),
            nodes: (0..3)
                .map(|id| {
                    NodeSpec::new(
                        Size {
                            width: 60.,
                            height: 80.,
                        },
                        id,
                    )
                })
                .collect(),
            ..Default::default()
        };
        graph.groups[0].direction = Some(Direction::Down);
        graph.groups[1].parent = Some(GroupId(0));
        graph.groups[2].parent = Some(GroupId(1));
        graph.groups[2].direction = Some(Direction::Right);
        graph.groups[3].parent = Some(GroupId(2));
        graph.groups[3].direction = Some(Direction::Up);
        graph.nodes[0].parent = Some(GroupId(1));
        graph.nodes[2].parent = Some(GroupId(2));
        let group = |id| Endpoint::Group(GroupId(id));
        let node = |id| Endpoint::Node(NodeId(id));
        let pin = PortSideHint::FixedOffset {
            side: Side::Right,
            offset: 12.,
        };
        let turned = PortSideHint::FixedOffset {
            side: Side::Top,
            offset: 12.,
        };
        let cases = [
            (group(0), node(1), [turned, turned]),
            (node(1), group(0), [turned, turned]),
            (group(0), node(0), [pin, pin]),
            (node(0), group(0), [pin, pin]),
            (group(0), group(3), [pin, turned]),
            (group(2), group(1), [pin, pin]),
            (group(2), node(2), [turned, turned]),
            (group(0), group(0), [turned, turned]),
        ];
        graph.edges = cases
            .iter()
            .map(|&(from, to, _)| {
                let mut edge = EdgeSpec::new(from, to);
                edge.source_port = pin;
                edge.target_port = pin;
                edge
            })
            .collect();
        turn_down(
            &mut graph,
            &Options::default(),
            &mut Work::new(&mut crate::NoopWorkControl),
        )
        .unwrap();
        for (edge, (source, target, expected)) in graph.edges.iter().zip(cases) {
            assert_eq!(
                [edge.source_port, edge.target_port],
                expected,
                "{source:?} -> {target:?}",
            );
        }
    }

    #[test]
    fn a_width_turn_preserves_physical_face_spans_in_vertical_levels() {
        let size = Size {
            width: 60.,
            height: 80.,
        };
        let mut graph = Graph {
            direction: Direction::Right,
            groups: vec![GroupSpec::new(0), GroupSpec::new(1)],
            nodes: (0..4).map(|id| NodeSpec::new(size, id)).collect(),
            ..Default::default()
        };
        graph.groups[0].direction = Some(Direction::Up);
        graph.groups[1].parent = Some(GroupId(0));
        graph.nodes[1].parent = Some(GroupId(0));
        graph.nodes[2].parent = Some(GroupId(1));
        graph.nodes[3].parent = Some(GroupId(1));
        for node in &mut graph.nodes {
            node.perpendicular_port_span = Some(20.);
        }
        graph.nodes[3].port_span = Some(45.);
        let options = Options::default();
        turn_down(
            &mut graph,
            &options,
            &mut Work::new(&mut crate::NoopWorkControl),
        )
        .unwrap();
        let spans: Vec<_> = graph
            .nodes
            .iter()
            .map(|node| (node.port_span, node.perpendicular_port_span))
            .collect();
        let full_height = size.height - 2. * options.spacing.corner_clearance;
        assert_eq!(
            spans,
            [
                (Some(20.), Some(full_height)),
                (Some(20.), None),
                (Some(20.), None),
                (Some(20.), Some(45.))
            ]
        );
    }

    #[test]
    fn a_tall_upright_node_does_not_block_a_width_turn_with_its_old_face_offset() {
        let mut graph = Graph {
            direction: Direction::Right,
            nodes: (0..4)
                .map(|id| {
                    NodeSpec::new(
                        Size {
                            width: 40.,
                            height: 100.,
                        },
                        id,
                    )
                })
                .collect(),
            edges: (0..3)
                .map(|id| EdgeSpec::new(NodeId(id).into(), NodeId(id + 1).into()))
                .collect(),
            ..Default::default()
        };
        graph.edges[0].source_port = PortSideHint::FixedOffset {
            side: Side::Right,
            offset: 35.,
        };
        let options = Options {
            width_policy: WidthPolicy::FitWidth {
                max_width: 120.,
                allow_turn: true,
                turn_breakpoint: 200.,
                fold_wide_ranks: false,
            },
            ..Options::default()
        };
        let drawing = crate::layout(&graph, &options).unwrap();
        assert_eq!(drawing.direction, Direction::Down);
        assert!(drawing.bounds.width <= 120.);
        assert_eq!(drawing.edges[0].ports, (Side::Bottom, Side::Top));
    }

    #[test]
    fn fit_width_never_exceeds_natural_width_when_all_candidates_overflow() {
        // 1. Horizontal flow-relative nodes whose physical width shrinks under align_flow.
        let mut flow_rel = Graph {
            direction: Direction::Right,
            nodes: (0..2)
                .map(|seq| {
                    let mut n = NodeSpec::new(
                        Size {
                            width: 320.0,
                            height: 24.0,
                        },
                        seq,
                    );
                    n.flow_relative_axis = Some(Axis::Vertical);
                    n
                })
                .collect(),
            edges: vec![EdgeSpec::new(NodeId(0).into(), NodeId(1).into())],
            ..Graph::default()
        };
        let natural_opts = Options::default();
        let nat = crate::layout(&flow_rel, &natural_opts).unwrap();
        let fit_opts = Options {
            width_policy: WidthPolicy::FitWidth {
                max_width: 40.0,
                allow_turn: true,
                turn_breakpoint: 500.0,
                fold_wide_ranks: false,
            },
            ..natural_opts
        };
        let fitted = crate::layout(&flow_rel, &fit_opts).unwrap();
        assert!(nat.bounds.width > 40.0);
        assert!(
            fitted.bounds.width <= nat.bounds.width + 1e-6,
            "FitWidth widened beyond Natural: fit={} > nat={}",
            fitted.bounds.width,
            nat.bounds.width
        );

        // 2. Compound graph whose inner subgraph has tall disconnected components where
        //    PackingPolicy::FitWidth packs side-by-side wider than AspectTargeted Natural.
        flow_rel.direction = Direction::Down;
        let mut compound = Graph {
            direction: Direction::Down,
            groups: vec![GroupSpec::new(0)],
            nodes: vec![
                {
                    let mut n = NodeSpec::new(
                        Size {
                            width: 140.0,
                            height: 360.0,
                        },
                        0,
                    );
                    n.parent = Some(GroupId(0));
                    n
                },
                {
                    let mut n = NodeSpec::new(
                        Size {
                            width: 140.0,
                            height: 360.0,
                        },
                        1,
                    );
                    n.parent = Some(GroupId(0));
                    n
                },
                NodeSpec::new(
                    Size {
                        width: 240.0,
                        height: 60.0,
                    },
                    2,
                ),
            ],
            edges: vec![EdgeSpec::new(NodeId(0).into(), NodeId(2).into())],
            ..Graph::default()
        };
        compound.groups[0].padding = Insets {
            top: 12.0,
            right: 12.0,
            bottom: 12.0,
            left: 12.0,
        };
        let mut opts = Options {
            packing: PackingPolicy::AspectTargeted { target_ratio: 0.4 },
            ..Options::default()
        };
        let nat_compound = crate::layout(&compound, &opts).unwrap();
        opts.width_policy = WidthPolicy::FitWidth {
            max_width: 360.0,
            allow_turn: false,
            turn_breakpoint: 640.0,
            fold_wide_ranks: false,
        };
        let fit_compound = crate::layout(&compound, &opts).unwrap();
        assert!(
            fit_compound.bounds.width <= nat_compound.bounds.width.max(360.0) + 1e-6,
            "compound FitWidth widened beyond Natural: fit={} > nat={}",
            fit_compound.bounds.width,
            nat_compound.bounds.width
        );
    }

    #[test]
    fn proof_bound_early_return_still_runs_natural_packing_for_multi_component_groups() {
        // Vertical Curved compound graph with:
        // - Group 0 (Top + Bottom border ports): triggers `WidthProof { bound > max_width }`
        //   under `wrapped`, and shrinks below `max_width` when tightened.
        // - Group 1 (multi-component sibling group without border ports): two disconnected
        //   components that `PackingPolicy::FitWidth` packs side-by-side wider than `max_width`
        //   (yet still narrower than `proof.bound`), hitting the `proof.bound` early-return branch.
        // Retrying with the caller's natural packing stacks Group 1 vertically and strictly beats
        // the widened `compact` layout.
        let mut graph = Graph {
            direction: Direction::Down,
            groups: vec![GroupSpec::new(0), GroupSpec::new(1)],
            nodes: vec![
                {
                    let mut n = NodeSpec::new(
                        Size {
                            width: 280.0,
                            height: 40.0,
                        },
                        0,
                    );
                    n.parent = Some(GroupId(0));
                    n
                },
                {
                    let mut n = NodeSpec::new(
                        Size {
                            width: 140.0,
                            height: 120.0,
                        },
                        1,
                    );
                    n.parent = Some(GroupId(1));
                    n
                },
                {
                    let mut n = NodeSpec::new(
                        Size {
                            width: 140.0,
                            height: 120.0,
                        },
                        2,
                    );
                    n.parent = Some(GroupId(1));
                    n
                },
                NodeSpec::new(
                    Size {
                        width: 120.0,
                        height: 40.0,
                    },
                    3,
                ),
                NodeSpec::new(
                    Size {
                        width: 120.0,
                        height: 40.0,
                    },
                    4,
                ),
            ],
            edges: vec![
                EdgeSpec::new(NodeId(3).into(), NodeId(0).into()),
                EdgeSpec::new(NodeId(0).into(), NodeId(4).into()),
                EdgeSpec::new(NodeId(4).into(), GroupId(1).into()),
            ],
            ..Graph::default()
        };
        graph.groups[0].padding = Insets {
            top: 20.0,
            right: 50.0,
            bottom: 20.0,
            left: 50.0,
        };
        graph.groups[1].padding = Insets {
            top: 12.0,
            right: 20.0,
            bottom: 12.0,
            left: 20.0,
        };
        let max_width = 345.0;
        let base_opts = Options {
            routing: RoutingStyle::Curved,
            packing: PackingPolicy::AspectTargeted { target_ratio: 0.3 },
            ..Options::default()
        };
        let mut wrapped = base_opts;
        wrapped.width_policy = WidthPolicy::FitWidth {
            max_width,
            allow_turn: false,
            turn_breakpoint: 640.0,
            fold_wide_ranks: false,
        };
        wrapped.packing = PackingPolicy::FitWidth { max_width };
        let mut control = crate::NoopWorkControl;
        let mut work = Work::new(&mut control);
        let mut expanded = Expanded::default();
        let topology = Topology::new(&graph, &wrapped, &mut work).unwrap();
        assert!(compound::Prepared::can_prove_width(
            &graph, &wrapped, &topology
        ));
        let proof = compound::Prepared::draw_wide(
            &graph,
            &wrapped,
            &topology,
            &mut expanded,
            Some(max_width),
            &mut work,
        )
        .unwrap()
        .err()
        .expect("wrapped FitWidth packing must trigger WidthProof");
        // Verify compact beats `proof.bound` yet still overflows `max_width` due to Group 1.
        let mut compact_graph = copy_graph(&graph, &mut work).unwrap();
        tighten_groups(&mut compact_graph, &mut work).unwrap();
        let mut tight = wrapped;
        tight.spacing.node *= 0.5;
        tight.spacing.rank *= 0.75;
        let compact_prepared =
            compound::Prepared::draw(&compact_graph, &tight, &topology, &mut expanded, &mut work)
                .unwrap();
        let CandidateWidth::Actual(compact_width) = compact_prepared.width() else {
            panic!("expected completed compound candidate");
        };
        assert!(
            compact_width > max_width && compact_width < proof.bound.next_down(),
            "test must hit the proof.bound early-return branch: max_width={max_width}, compact={compact_width}, bound={}",
            proof.bound
        );

        let mut fit_opts = base_opts;
        fit_opts.width_policy = wrapped.width_policy;
        let fitted = crate::layout(&graph, &fit_opts).unwrap();
        assert!(
            fitted.bounds.width <= max_width + 1e-6,
            "natural packing fallback should fit within max_width: fit={} > max_width={max_width}",
            fitted.bounds.width
        );
        assert!(
            fitted.bounds.width < compact_width - 1.0,
            "natural_packing must strictly beat widened compact layout: fit={} vs compact={compact_width}",
            fitted.bounds.width
        );
    }

    #[test]
    fn turn_graph_to_direction_swaps_down_to_right_lane_padding_and_round_trips() {
        let make_lane_graph = |direction: Direction| {
            let mut lane = GroupSpec::new(0);
            lane.title = Some(Size {
                width: 120.0,
                height: 24.0,
            });
            lane.min_size = Size {
                width: 180.0,
                height: 420.0,
            };
            lane.padding = Insets {
                top: 32.0,
                right: 14.0,
                bottom: 20.0,
                left: 8.0,
            };
            let mut n0 = NodeSpec::new(
                Size {
                    width: 90.0,
                    height: 40.0,
                },
                0,
            );
            n0.parent = Some(GroupId(0));
            n0.port_span = Some(50.0);
            let mut n1 = NodeSpec::new(
                Size {
                    width: 90.0,
                    height: 40.0,
                },
                1,
            );
            n1.parent = Some(GroupId(0));
            let mut e = EdgeSpec::new(NodeId(0).into(), NodeId(1).into());
            e.source_port = PortSideHint::FixedOffset {
                side: Side::Bottom,
                offset: 6.0,
            };
            e.target_port = PortSideHint::Side(Side::Left);
            Graph {
                direction,
                groups: vec![lane],
                lane_order: vec![GroupId(0)],
                nodes: vec![n0, n1],
                edges: vec![e],
                ..Graph::default()
            }
        };

        // Explicit `Down -> Right` check:
        //   entry:   Top (32)    -> Left (32)
        //   exit:    Bottom (20) -> Right (20)
        //   cross 0: Left (8)    -> Top (8)
        //   cross 1: Right (14)  -> Bottom (14)
        let mut graph = make_lane_graph(Direction::Down);
        let mut options = Options::default();
        assert!(options.group_policy.inherit_crossed_direction);
        crate::turn_graph_to_direction(
            &mut graph,
            &mut options,
            Direction::Right,
            &mut crate::NoopWorkControl,
        )
        .unwrap();
        assert_eq!(graph.direction, Direction::Right);
        assert!(!options.group_policy.inherit_crossed_direction);
        assert_eq!(graph.groups[0].direction, Some(Direction::Right));
        assert_eq!(
            graph.groups[0].padding,
            Insets {
                top: 8.0,
                right: 20.0,
                bottom: 14.0,
                left: 32.0,
            }
        );
        assert_eq!(
            graph.groups[0].title,
            Some(Size {
                width: 24.0,
                height: 120.0,
            })
        );
        assert_eq!(
            graph.groups[0].min_size,
            Size {
                width: 420.0,
                height: 180.0,
            }
        );
        assert_eq!(
            graph.edges[0].source_port,
            PortSideHint::FixedOffset {
                side: Side::Right,
                offset: 6.0,
            }
        );
        assert_eq!(graph.edges[0].target_port, PortSideHint::Side(Side::Top));

        // Round-trip every cross-axis pair back to its original direction.
        for (start, mid) in [
            (Direction::Down, Direction::Right),
            (Direction::Down, Direction::Left),
            (Direction::Up, Direction::Right),
            (Direction::Up, Direction::Left),
            (Direction::Right, Direction::Down),
            (Direction::Left, Direction::Down),
            (Direction::Right, Direction::Up),
            (Direction::Left, Direction::Up),
        ] {
            let mut g = make_lane_graph(start);
            let orig_padding = g.groups[0].padding;
            let orig_title = g.groups[0].title;
            let orig_min = g.groups[0].min_size;
            let orig_ports = (g.edges[0].source_port, g.edges[0].target_port);
            let mut opts = Options::default();
            crate::turn_graph_to_direction(&mut g, &mut opts, mid, &mut crate::NoopWorkControl)
                .unwrap();
            crate::turn_graph_to_direction(&mut g, &mut opts, start, &mut crate::NoopWorkControl)
                .unwrap();
            assert_eq!(g.direction, start, "{start:?} -> {mid:?} -> {start:?}");
            assert_eq!(
                g.groups[0].padding, orig_padding,
                "padding round-trip failed for {start:?} -> {mid:?} -> {start:?}"
            );
            assert_eq!(g.groups[0].title, orig_title);
            assert_eq!(g.groups[0].min_size, orig_min);
            assert_eq!(
                (g.edges[0].source_port, g.edges[0].target_port),
                orig_ports,
                "port round-trip failed for {start:?} -> {mid:?} -> {start:?}"
            );
        }

        // Same-axis turn updates direction without transposing lane padding or disabling inheritance.
        let mut same = make_lane_graph(Direction::Down);
        let orig_pad = same.groups[0].padding;
        let mut same_opts = Options::default();
        crate::turn_graph_to_direction(
            &mut same,
            &mut same_opts,
            Direction::Up,
            &mut crate::NoopWorkControl,
        )
        .unwrap();
        assert_eq!(same.direction, Direction::Up);
        assert_eq!(same.groups[0].padding, orig_pad);
        assert!(same_opts.group_policy.inherit_crossed_direction);

        // WorkControl cancellation is respected.
        struct Cancel;
        impl WorkControl for Cancel {
            fn check(&mut self) -> Result<(), WorkError> {
                Err(WorkError::Interrupted)
            }
            fn charge(&mut self, _: usize) -> Result<(), WorkError> {
                Err(WorkError::Interrupted)
            }
        }
        let mut cancel_graph = make_lane_graph(Direction::Down);
        let mut cancel_opts = Options::default();
        assert_eq!(
            crate::turn_graph_to_direction(
                &mut cancel_graph,
                &mut cancel_opts,
                Direction::Right,
                &mut Cancel,
            ),
            Err(LayoutError::Work(WorkError::Interrupted))
        );
    }

    #[test]
    fn early_turn_swimlane_validates_original_port_offsets_before_turning() {
        let lane = GroupSpec::new(0);
        let mut n0 = NodeSpec::new(
            Size {
                width: 200.0,
                height: 30.0,
            },
            0,
        );
        n0.parent = Some(GroupId(0));
        let mut n1 = NodeSpec::new(
            Size {
                width: 200.0,
                height: 30.0,
            },
            1,
        );
        n1.parent = Some(GroupId(0));
        let mut e = EdgeSpec::new(NodeId(0).into(), NodeId(1).into());
        // 20.0 exceeds half of the 30px-tall right face (15.0), even though it would fit on
        // the 200px-wide bottom face after turning rightward -> downward.
        e.source_port = PortSideHint::FixedOffset {
            side: Side::Right,
            offset: 20.0,
        };
        let graph = Graph {
            direction: Direction::Right,
            groups: vec![lane],
            lane_order: vec![GroupId(0)],
            nodes: vec![n0, n1],
            edges: vec![e],
            ..Graph::default()
        };
        let options = Options {
            width_policy: WidthPolicy::FitWidth {
                max_width: 300.0,
                allow_turn: true,
                turn_breakpoint: 1000.0,
                fold_wide_ranks: true,
            },
            ..Options::default()
        };
        assert_eq!(
            crate::layout(&graph, &options),
            Err(LayoutError::InvalidInput("port offset outside face"))
        );
    }
}
