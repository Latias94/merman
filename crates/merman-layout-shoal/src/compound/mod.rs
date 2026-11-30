//! Solve each container in its own drawing coordinates and join its routes at shared border ports.

mod assemble;
mod hierarchy;
#[path = "solve/lanes/compact/width.rs"]
mod lane_width;
mod pre_order;
mod refine;
mod seam_relax;
mod sides;
mod solve;

pub(super) use hierarchy::authored_directions;
pub(crate) use refine::PairSet;
pub(super) use refine::crossings;
#[cfg(test)]
mod tests;

use crate::flat::{Expanded, lanes::OrderCache};
use crate::work::{LayoutResult, Work, filled, reserved};
use crate::{
    Endpoint, Graph, LayoutError, LayoutOutput, Options, RoutingStyle, Side, Solved, WidthPolicy,
    WorkError,
};
use hierarchy::Hierarchy;
use solve::Frame;
use std::cell::RefCell;
use std::rc::Rc;

struct Pass<'a> {
    graph: &'a Graph,
    hierarchy: &'a Hierarchy,
    options: &'a Options,
    sides: &'a [Side],
    items: &'a [Option<f64>],
    ports: &'a [Option<f64>],
    ordered_by_editor: bool,
    lane_order_cache: Option<&'a RefCell<OrderCache>>,
    leaf_order: Option<&'a RefCell<solve::LeafOrder>>,
}

fn item_index(graph: &Graph, item: Endpoint) -> usize {
    match item {
        Endpoint::Node(id) => id.0 as usize,
        Endpoint::Group(id) => graph.nodes.len() + id.0 as usize,
    }
}

fn same_port_order(
    ctx: &Pass<'_>,
    previous: &Pass<'_>,
    level: &hierarchy::Level,
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    let (start, end) = sides::flow_sides(level.direction);
    let changes_order = |port| {
        matches!(ctx.sides[port], side if side == start || side == end)
            && ctx.ports[port] != previous.ports[port]
    };
    if !level.ports.iter().copied().any(changes_order) {
        return Ok(true);
    }
    work.charge(level.ports.len())?;
    let mut face = reserved(level.ports.len())?;
    let mut keys = reserved(level.ports.len())?;
    for side in [start, end] {
        work.visit(level.ports.len())?;
        if !level
            .ports
            .iter()
            .copied()
            .any(|port| ctx.sides[port] == side && changes_order(port))
        {
            continue;
        }
        face.clear();
        keys.clear();
        work.visit(level.ports.len())?;
        let mut seq = level.items.len();
        for &port in &level.ports {
            let port_side = ctx.sides[port];
            if port_side != start && port_side != end {
                continue;
            }
            if port_side == side {
                let (before, after) = (previous.ports[port], ctx.ports[port]);
                if before.is_some() != after.is_some() {
                    return Ok(false);
                }
                let fallback = seq as f64;
                face.push(keys.len());
                keys.push([before.unwrap_or(fallback), after.unwrap_or(fallback)]);
            }
            seq += 1;
        }
        // The flow-face dummies occupy a dedicated rank. The ordering and its tie-breaker
        // read only the key's relative place there; geometry never reads its magnitude.
        let cmp = |a: usize, b: usize, pass: usize| {
            let (left, right) = (keys[a][pass], keys[b][pass]);
            let canonical_zero = |v: f64| if v == 0.0 { 0.0 } else { v };
            canonical_zero(left)
                .total_cmp(&canonical_zero(right))
                .then(a.cmp(&b))
        };
        work.sort(&mut face, |&a, &b| cmp(a, b, 0))?;
        work.visit(face.len())?;
        if !face.is_sorted_by(|&a, &b| cmp(a, b, 1).is_lt()) {
            return Ok(false);
        }
    }
    Ok(true)
}

struct Frames {
    levels: Vec<Option<Frame>>,
    dummy_caps: Vec<usize>,
}

struct ReplacedFrame {
    level: usize,
    frame: Option<Frame>,
    dummy_cap: usize,
}

#[derive(Debug, PartialEq)]
struct Drawing {
    output: LayoutOutput,
    editor_choice: bool,
    exact_crossings: bool,
}

impl Frames {
    fn new(count: usize) -> LayoutResult<Self> {
        let mut levels = reserved(count)?;
        levels.resize_with(count, || None);
        Ok(Self {
            levels,
            dummy_caps: filled(count, 0)?,
        })
    }

    fn refine_lanes(
        &mut self,
        drawing: &mut Drawing,
        ctx: &Pass<'_>,
        solve_work: usize,
        expanded: &mut Expanded,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let root = ctx.graph.groups.len();
        let Some(baseline) = self.levels[root].as_ref() else {
            return Ok(());
        };
        if !baseline.can_retire_lane_waypoints() {
            return Ok(());
        }
        let size = baseline.bounds;
        let dummy_nodes = baseline.stats.dummy_nodes;
        let mut options = *ctx.options;
        options.caps.max_dummies = self.dummy_caps[root];
        options.inline_labels = false;
        let root_ctx = Pass {
            options: &options,
            ..*ctx
        };
        let trial = work.compare_with_limit(Some(solve_work), |trial| {
            let (candidate, editor_choice) = trial.capture_editor_choice(|trial| {
                solve::redraw_lane_root(&root_ctx, &self.levels, expanded, trial)
            })?;
            let Some(candidate) = candidate else {
                return Ok(None);
            };
            if candidate.bounds.width > size.width
                || candidate.bounds.height > size.height
                || (candidate.bounds == size && candidate.stats.dummy_nodes >= dummy_nodes)
            {
                return Ok(None);
            }
            let baseline = self.levels[root].replace(candidate);
            let output = assemble::drawing(ctx, &self.levels, trial);
            self.levels[root] = baseline;
            let output = output?;
            Ok((output.bounds.width <= drawing.output.bounds.width
                && output.bounds.height <= drawing.output.bounds.height)
                .then_some(Drawing {
                    output,
                    editor_choice: drawing.editor_choice || editor_choice,
                    exact_crossings: false,
                }))
        });
        match trial {
            Ok(Some(Some(candidate))) => *drawing = candidate,
            Ok(_) | Err(LayoutError::AllocationLimit | LayoutError::InvalidInput(_)) => {}
            Err(error) => return Err(error),
        }
        Ok(())
    }

    fn draw(
        &mut self,
        ctx: &Pass<'_>,
        mut previous: Option<(&Pass<'_>, &mut Vec<ReplacedFrame>)>,
        expanded: &mut Expanded,
        scoring: Option<(u64, f64)>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Drawing>> {
        let mut remaining = ctx.options.caps.max_dummies;
        let mut changed = filled(self.levels.len(), false)?;
        let mut editor_choice = ctx.ordered_by_editor;
        let mut solved_frame = false;
        for &id in ctx.hierarchy.order.iter().rev() {
            let level = &ctx.hierarchy.levels[id];
            work.visit(level.items.len() + level.ports.len() + 1)?;
            let reusable_items = self.levels[id].as_ref().is_some_and(|frame| {
                (self.dummy_caps[id] == remaining
                    || (frame.stats.direct_fallback_edges == 0
                        && frame.stats.dummy_nodes <= remaining))
                    && previous.as_ref().is_some_and(|(previous, _)| {
                        level.items.iter().all(|&item| {
                            let key = item_index(ctx.graph, item);
                            ctx.items[key] == previous.items[key]
                                && !matches!(item, Endpoint::Group(child) if changed[child.0 as usize])
                        })
                    })
            });
            let reusable = if let Some((previous, _)) = previous.as_ref().filter(|_| reusable_items)
            {
                same_port_order(ctx, previous, level, work)?
            } else {
                false
            };
            if !reusable {
                solved_frame = true;
                let mut options = *ctx.options;
                options.caps.max_dummies = remaining;
                // The local frame is measured before sibling titles and cross-group legs exist.
                options.inline_labels = false;
                let local = Pass {
                    options: &options,
                    ..*ctx
                };
                let (mut frame, local_choice) = work.capture_editor_choice(|work| {
                    solve::level(id, &local, &self.levels, expanded, work)
                })?;
                frame.editor_choice = local_choice;
                changed[id] = self.levels[id]
                    .as_ref()
                    .is_none_or(|old| old.bounds != frame.bounds || old.ports != frame.ports);
                if let Some((_, replaced)) = &mut previous {
                    // Admit the saved slot and its possible restoration before changing it.
                    work.charge(2)?;
                    replaced
                        .try_reserve(1)
                        .map_err(|_| LayoutError::AllocationLimit)?;
                    replaced.push(ReplacedFrame {
                        level: id,
                        frame: self.levels[id].replace(frame),
                        dummy_cap: self.dummy_caps[id],
                    });
                } else {
                    self.levels[id] = Some(frame);
                }
                self.dummy_caps[id] = remaining;
            }
            let frame = self.levels[id].as_ref().expect("solved level");
            editor_choice |= frame.editor_choice;
            remaining = remaining
                .checked_sub(frame.stats.dummy_nodes)
                .ok_or(WorkError::ArithmeticOverflow)?;
        }
        if !solved_frame {
            // Assembly reads the same frames and topology. The previous
            // drawing has already been compared with an equal or worse crossing score.
            return Ok(None);
        }
        let mut output = assemble::drawing(ctx, &self.levels, work)?;
        let scoring = scoring.or_else(|| editor_choice.then_some((u64::MAX, f64::INFINITY)));
        let mut exact_crossings = false;
        if let Some((limit, _)) = scoring.filter(|&(_, width)| output.bounds.width <= width) {
            output.stats.routed_crossings =
                refine::count_crossings(ctx.graph, &output, ctx.options.routing, limit, work)?;
            exact_crossings = limit == u64::MAX || output.stats.routed_crossings < limit;
        }
        Ok(Some(Drawing {
            output,
            editor_choice,
            exact_crossings,
        }))
    }

    fn consider(
        &mut self,
        candidate: &Pass<'_>,
        baseline: &Pass<'_>,
        expanded: &mut Expanded,
        scoring: (u64, f64),
        work: &mut Work<'_>,
        keep: impl FnOnce(&Drawing, &mut Work<'_>) -> LayoutResult<bool>,
    ) -> LayoutResult<Option<Drawing>> {
        let mut replaced = Vec::new();
        let result = self
            .draw(
                candidate,
                Some((baseline, &mut replaced)),
                expanded,
                Some(scoring),
                work,
            )
            .and_then(|proposed| {
                let proposed = match proposed {
                    Some(proposed) if keep(&proposed, work)? => Some(proposed),
                    _ => None,
                };
                work.finish()?;
                Ok(proposed)
            });
        if !matches!(result, Ok(Some(_))) {
            for old in replaced.into_iter().rev() {
                self.levels[old.level] = old.frame;
                self.dummy_caps[old.level] = old.dummy_cap;
            }
        }
        result
    }

    fn try_inner_order(
        &mut self,
        current: &Pass<'_>,
        (output, width_limit): (&LayoutOutput, f64),
        expanded: &mut Expanded,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Drawing>> {
        work.visit(current.graph.groups.len())?;
        if current.graph.groups.iter().all(|group| {
            group
                .direction
                .is_none_or(|dir| dir == current.graph.direction)
        }) {
            return Ok(None);
        }
        let Some(ports) = refine::port_hints(current, output, refine::PortOrder::Inner, work)?
        else {
            return Ok(None);
        };
        let adjusted = Pass {
            ports: &ports,
            ..*current
        };
        let crossings = output.stats.routed_crossings;
        self.consider(
            &adjusted,
            current,
            expanded,
            (crossings, width_limit),
            work,
            |candidate, work| {
                work.visit(output.groups.len())?;
                let titles_clear = output
                    .groups
                    .iter()
                    .zip(&candidate.output.groups)
                    .all(|(old, new)| old.title_struck || !new.title_struck);
                Ok(titles_clear && improves(candidate, crossings, width_limit))
            },
        )
    }

    fn refine(
        &mut self,
        drawing: &mut Drawing,
        width_limit: f64,
        (first, independent): (&Pass<'_>, &Pass<'_>),
        (proxy_crossings, independent_first): (Option<u64>, bool),
        expanded: &mut Expanded,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let (mut baseline, alternate) = if independent_first {
            (independent, first)
        } else {
            (first, independent)
        };
        let crossings = drawing.output.stats.routed_crossings;
        if let Some(trigger) =
            proxy_crossings.map(|proxy| proxy.saturating_add(proxy / 2).saturating_add(4))
            && (independent_first || crossings > trigger)
        {
            let started = work.completed();
            // The trigger decides when to try another order. Only the measured
            // score of the current drawing determines whether it can replace it.
            let alternative = self.consider(
                alternate,
                baseline,
                expanded,
                (crossings, width_limit),
                work,
                |candidate, _| Ok(improves(candidate, crossings, width_limit)),
            )?;
            if let Some(alternative) = alternative {
                *drawing = alternative;
                baseline = alternate;
                work.retain_trial_room_after_progress(started);
            }
        }
        let mut port_keys: Option<Vec<Option<f64>>> = None;
        for _ in 0..first.hierarchy.depth.min(4) {
            let started = work.completed();
            let crossings = drawing.output.stats.routed_crossings;
            if crossings == 0 {
                break;
            }
            let current = Pass {
                ports: port_keys.as_deref().unwrap_or(baseline.ports),
                ..*baseline
            };
            let outer =
                refine::port_hints(&current, &drawing.output, refine::PortOrder::Outer, work)?;
            let adjusted = outer.as_ref().map(|ports| Pass { ports, ..current });
            if let Some(adjusted) = &adjusted {
                let alternative = self.consider(
                    adjusted,
                    &current,
                    expanded,
                    (crossings, width_limit),
                    work,
                    |candidate, _| Ok(improves(candidate, crossings, width_limit)),
                )?;
                if let Some(alternative) = alternative {
                    *drawing = alternative;
                    port_keys = outer;
                    work.retain_trial_room_after_progress(started);
                    continue;
                }
            }
            if let Some(candidate) =
                self.try_inner_order(&current, (&drawing.output, width_limit), expanded, work)?
            {
                *drawing = candidate;
            }
            break;
        }
        Ok(())
    }
}

fn improves(candidate: &Drawing, crossings: u64, width_limit: f64) -> bool {
    candidate.output.bounds.width <= width_limit
        && candidate.output.stats.routed_crossings < crossings
}

pub(super) struct Topology {
    hierarchy: Hierarchy,
    sides: Vec<Side>,
    root_returns: Option<Vec<bool>>,
    lane_order_cache: RefCell<OrderCache>,
    leaf_order: RefCell<solve::LeafOrder>,
    ordinal_order: RefCell<Option<(Options, OrderedHints)>>,
}

impl Topology {
    pub(super) fn new(graph: &Graph, options: &Options, work: &mut Work<'_>) -> LayoutResult<Self> {
        let hierarchy = hierarchy::build(graph, options, work)?;
        let (sides, root_returns) = sides::assign(graph, &hierarchy, options, work)?;
        Ok(Self {
            hierarchy,
            sides,
            root_returns,
            lane_order_cache: RefCell::default(),
            leaf_order: RefCell::default(),
            ordinal_order: RefCell::new(None),
        })
    }

    fn order(
        &self,
        graph: &Graph,
        options: &Options,
        expanded: &mut Expanded,
        work: &mut Work<'_>,
    ) -> LayoutResult<OrderedHints> {
        let mut order_options = *options;
        let ordinal = self.root_returns.is_some();
        if ordinal {
            // The ordinal proxy uses measured boxes and contacts without solving coordinates.
            // Its nodes and edges survive a width retry, which changes only group padding
            // and these two spacing values. The direction change creates a new topology.
            order_options.spacing.node = 0.0;
            order_options.spacing.rank = 0.0;
            if let Some((options, hints)) = self.ordinal_order.borrow().as_ref()
                && *options == order_options
            {
                work.check()?;
                return Ok(hints.clone());
            }
        }
        let (hints, by_editor) = work.capture_editor_choice(|work| {
            pre_order::ordered(
                graph,
                &self.hierarchy,
                &order_options,
                (&self.sides, self.root_returns.as_deref()),
                expanded,
                work,
            )
        })?;
        let result = OrderedHints {
            hints: hints.map(Rc::new),
            by_editor,
        };
        if ordinal {
            *self.ordinal_order.borrow_mut() = Some((order_options, result.clone()));
        }
        Ok(result)
    }
}

pub(super) fn run(
    graph: &Graph,
    options: &Options,
    expanded: &mut Expanded,
    work: &mut Work<'_>,
) -> LayoutResult<Solved> {
    let topology = Topology::new(graph, options, work)?;
    Prepared::draw(graph, options, &topology, expanded, work)?
        .finish(graph, options, &topology, expanded, work)
}

#[derive(Clone, Default)]
struct OrderedHints {
    hints: Option<Rc<pre_order::Hints>>,
    by_editor: bool,
}

struct InitialOrder {
    refine_ports: bool,
    independent_first: bool,
    ordered: OrderedHints,
    no_keys: Vec<Option<f64>>,
    no_hints: Vec<Option<f64>>,
}

impl InitialOrder {
    fn passes<'a>(
        &'a self,
        graph: &'a Graph,
        options: &'a Options,
        topology: &'a Topology,
    ) -> (Pass<'a>, Pass<'a>) {
        let independent = Pass {
            graph,
            hierarchy: &topology.hierarchy,
            options,
            sides: &topology.sides,
            items: &self.no_keys,
            ports: &self.no_hints,
            ordered_by_editor: false,
            lane_order_cache: Some(&topology.lane_order_cache),
            leaf_order: (topology.hierarchy.lanes.is_none()
                && matches!(options.width_policy, WidthPolicy::FitWidth { .. }))
            .then_some(&topology.leaf_order),
        };
        let hints = self.ordered.hints.as_deref();
        let first = Pass {
            items: hints.map_or(&self.no_keys, |h| &h.items),
            ports: hints.map_or(&self.no_hints, |h| &h.ports),
            ordered_by_editor: hints.is_some() && self.ordered.by_editor,
            ..independent
        };
        (first, independent)
    }
}

pub(super) struct WidthProof {
    pub(super) bound: f64,
    order: InitialOrder,
    solve_work: usize,
}

impl WidthProof {
    pub(super) fn resume(
        self,
        graph: &Graph,
        options: &Options,
        topology: &Topology,
        expanded: &mut Expanded,
        work: &mut Work<'_>,
    ) -> LayoutResult<Prepared> {
        Prepared::draw_ordered(
            graph,
            options,
            topology,
            expanded,
            self.order,
            (self.solve_work, false),
            work,
        )
    }
}

/// Retain the initial local frames of the width candidate that will be used for refinement.
pub(super) struct Prepared {
    drawing: Drawing,
    frames: Frames,
    order: InitialOrder,
    solve_work: usize,
}

impl Prepared {
    pub(super) fn draw(
        graph: &Graph,
        options: &Options,
        topology: &Topology,
        expanded: &mut Expanded,
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        Ok(
            Self::draw_wide(graph, options, topology, expanded, None, work)?
                .ok()
                .expect("unbounded solve finishes"),
        )
    }

    pub(super) fn can_prove_width(graph: &Graph, options: &Options, topology: &Topology) -> bool {
        topology.root_returns.is_some()
            && graph.direction.axis() == crate::Axis::Vertical
            && options.routing != RoutingStyle::Orthogonal
    }

    pub(super) fn draw_wide(
        graph: &Graph,
        options: &Options,
        topology: &Topology,
        expanded: &mut Expanded,
        limit: Option<f64>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Result<Self, WidthProof>> {
        work.finish()?;
        let started = work.completed();
        let hierarchy = &topology.hierarchy;
        let refine_ports = hierarchy.lanes.is_none()
            && (2..=options.caps.max_ordered_compound_ports).contains(&hierarchy.borders.len())
            && graph
                .edges
                .len()
                .saturating_add(graph.rank_constraints.len())
                <= options.caps.max_ordered_compound_edges;
        let ordered = if refine_ports {
            topology.order(graph, options, expanded, work)?
        } else {
            OrderedHints::default()
        };
        let item_count = graph
            .nodes
            .len()
            .checked_add(graph.groups.len())
            .ok_or(WorkError::ArithmeticOverflow)?;
        work.charge(
            item_count
                .checked_add(hierarchy.borders.len())
                .ok_or(WorkError::ArithmeticOverflow)?,
        )?;
        let independent_first = options.width_policy == WidthPolicy::Natural
            && topology.root_returns.is_some()
            && ordered.hints.is_some()
            && pre_order::has_member_paths(graph, hierarchy, work)?;
        let order = InitialOrder {
            refine_ports,
            independent_first,
            ordered,
            no_keys: filled(item_count, None)?,
            no_hints: filled(hierarchy.borders.len(), None)?,
        };
        let mut solve_work = work.completed() - started;
        if let Some(max_width) = limit {
            let (upstream, downstream) = sides::flow_sides(graph.direction);
            let mut prior_dummies = 0usize;
            for &id in hierarchy.order.iter().rev() {
                if id == graph.groups.len() {
                    break;
                }
                let level = &hierarchy.levels[id];
                let nodes = level.items.len() + level.ports.len();
                work.visit(level.ports.len() + level.items.len() + 1)?;
                if level.direction == graph.direction
                    && level
                        .items
                        .iter()
                        .all(|item| matches!(item, Endpoint::Node(_)))
                    && level.ports.iter().any(|&p| topology.sides[p] == upstream)
                    && level.ports.iter().any(|&p| topology.sides[p] == downstream)
                {
                    let mut options = *options;
                    options.inline_labels = false;
                    options.caps.max_dummies =
                        options.caps.max_dummies.saturating_sub(prior_dummies);
                    let (proxy, _) = order.passes(graph, &options, topology);
                    let body = match solve::body_width(id, &proxy, expanded, work) {
                        Ok(body) => body,
                        Err(LayoutError::InvalidInput(_)) => None,
                        Err(error) => return Err(error),
                    };
                    work.finish()?;
                    solve_work = work.completed() - started;
                    if let Some(bound) = body.filter(|&width| width.next_down() > max_width) {
                        return Ok(Err(WidthProof {
                            bound,
                            order,
                            solve_work,
                        }));
                    }
                    break;
                }
                // Dense expansion inserts at most one caption tier per real tier. Each
                // earlier leg can therefore consume fewer than twice the local node count.
                prior_dummies = prior_dummies
                    .saturating_add(nodes.saturating_mul(2).saturating_mul(level.legs.len()));
            }
        }
        Self::draw_ordered(
            graph,
            options,
            topology,
            expanded,
            order,
            (solve_work, limit.is_none()),
            work,
        )
        .map(Ok)
    }

    fn draw_ordered(
        graph: &Graph,
        options: &Options,
        topology: &Topology,
        expanded: &mut Expanded,
        mut order: InitialOrder,
        (prior_work, include_shared): (usize, bool),
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        let started = work.completed();
        topology.leaf_order.borrow_mut().shared_work = 0;
        let mut frames = Frames::new(topology.hierarchy.levels.len())?;
        let (proxy, independent) = order.passes(graph, options, topology);
        let first = if order.independent_first {
            &independent
        } else {
            &proxy
        };
        let scoring = (options.routing == RoutingStyle::Orthogonal && options.global_orthogonal)
            .then_some((u64::MAX, f64::INFINITY));
        let drawing = match frames.draw(first, None, expanded, scoring, work) {
            Err(LayoutError::InvalidInput(_)) if order.independent_first => {
                frames.levels.fill_with(|| None);
                let drawing = frames.draw(&proxy, None, expanded, scoring, work)?;
                order.independent_first = false;
                drawing
            }
            result => result?,
        }
        .expect("initial solve creates its root frame");
        work.finish()?;
        let mut solve_work = prior_work + work.completed() - started;
        // The retained order was charged during the wide probe. Its actual cost
        // still belongs to this drawing when estimating room for refinement.
        if include_shared {
            solve_work += topology.leaf_order.borrow().shared_work;
        }
        Ok(Self {
            drawing,
            frames,
            order,
            solve_work,
        })
    }

    pub(super) fn width(&self) -> f64 {
        self.drawing.output.bounds.width
    }

    pub(super) fn finish(
        self,
        graph: &Graph,
        options: &Options,
        topology: &Topology,
        expanded: &mut Expanded,
        work: &mut Work<'_>,
    ) -> LayoutResult<Solved> {
        let width_limit = match options.width_policy {
            WidthPolicy::Natural => f64::INFINITY,
            WidthPolicy::FitWidth { max_width, .. } => max_width,
        };
        // A width fallback already represents the narrowest completed placement. Keep its
        // frames and apply only local seam edits, whose footprints cannot grow its width.
        let refine_frames = self.order.refine_ports && self.width() <= width_limit;
        let Self {
            mut drawing,
            mut frames,
            order,
            solve_work,
        } = self;
        if topology.hierarchy.lanes.is_some() {
            // A width trial only needs the settled baseline. Redraw the chosen lane frame
            // once with its child frames still available and reuse them during assembly.
            let (first, _) = order.passes(graph, options, topology);
            frames.refine_lanes(&mut drawing, &first, solve_work, expanded, work)?;
        }
        let measure_optional = !drawing.exact_crossings
            && (refine_frames
                || (topology.hierarchy.lanes.is_none()
                    && seam_relax::needs_crossing_score(graph, options, &drawing.output, work)?));
        let try_alternate =
            |drawing: &Drawing| refine_frames && drawing.output.stats.routed_crossings != 0;
        if measure_optional || try_alternate(&drawing) {
            let (first, independent) = order.passes(graph, options, topology);
            let mut redraw = |drawing: &mut Drawing, trial: &mut Work<'_>| {
                if try_alternate(drawing) {
                    frames.refine(
                        drawing,
                        width_limit,
                        (&first, &independent),
                        (
                            order
                                .ordered
                                .hints
                                .as_deref()
                                .map(|hints| hints.flat_crossings),
                            order.independent_first,
                        ),
                        expanded,
                        trial,
                    )?;
                }
                Ok(())
            };
            let trial = if measure_optional {
                work.compare_scored(
                    solve_work,
                    &mut drawing,
                    |drawing, trial| {
                        refine::count_crossings(
                            graph,
                            &drawing.output,
                            options.routing,
                            u64::MAX,
                            trial,
                        )
                    },
                    |drawing, crossings, trial| {
                        drawing.output.stats.routed_crossings = crossings;
                        drawing.exact_crossings = true;
                        redraw(drawing, trial)
                    },
                )
            } else {
                work.compare_with_limit(Some(solve_work), |trial| redraw(&mut drawing, trial))
            };
            match trial {
                Ok(_) | Err(LayoutError::AllocationLimit | LayoutError::InvalidInput(_)) => {}
                Err(error) => return Err(error),
            }
        }
        if let Some(lanes) = &topology.hierarchy.lanes
            && lane_width::compact(graph, lanes, &mut drawing.output, options, work)?
        {
            drawing.exact_crossings = false;
        }
        work.editor_choice |= drawing.editor_choice;
        let mut solved = Solved {
            output: drawing.output,
            exact_crossings: drawing.exact_crossings,
        };
        if options.width_policy == WidthPolicy::Natural {
            relax_seams(graph, options, &mut solved, work)?;
        }
        Ok(solved)
    }
}

pub(super) fn relax_seams(
    graph: &Graph,
    options: &Options,
    solved: &mut Solved,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    if graph.lane_order.is_empty() {
        let changed = seam_relax::relax(graph, options, &mut solved.output, work)?;
        solved.exact_crossings &= !changed;
    }
    Ok(())
}
