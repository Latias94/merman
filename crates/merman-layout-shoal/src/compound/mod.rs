//! Solve each container in its own drawing coordinates and join its routes at shared border ports.

mod assemble;
mod hierarchy;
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

use crate::flat::Expanded;
use crate::work::{LayoutResult, Work, filled, reserved};
use crate::{
    Endpoint, Graph, LayoutDetail, LayoutError, LayoutOutput, Options, RoutingStyle, Side,
    WidthPolicy, WorkError,
};
use hierarchy::Hierarchy;
use solve::Frame;
use std::cmp::Ordering;

struct Pass<'a> {
    graph: &'a Graph,
    hierarchy: &'a Hierarchy,
    options: &'a Options,
    sides: &'a [Side],
    items: &'a [Option<f64>],
    ports: &'a [Option<f64>],
    ordered_by_editor: bool,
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
            left.partial_cmp(&right)
                .unwrap_or(Ordering::Equal)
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

#[derive(Debug, PartialEq)]
struct Drawing {
    output: LayoutOutput,
    editor_choice: bool,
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

    fn draw(
        &mut self,
        ctx: &Pass<'_>,
        previous: Option<&Pass<'_>>,
        expanded: &mut Expanded,
        crossing_limit: Option<u64>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Drawing> {
        let mut remaining = ctx.options.caps.max_dummies;
        let mut changed = filled(self.levels.len(), false)?;
        let mut editor_choice = ctx.ordered_by_editor;
        for &id in ctx.hierarchy.order.iter().rev() {
            let level = &ctx.hierarchy.levels[id];
            work.visit(level.items.len() + level.ports.len() + 1)?;
            let reusable_items = self.levels[id].as_ref().is_some_and(|frame| {
                (self.dummy_caps[id] == remaining
                    || (frame.stats.direct_fallback_edges == 0
                        && frame.stats.dummy_nodes <= remaining))
                    && previous.is_some_and(|previous| {
                        level.items.iter().all(|&item| {
                            let key = item_index(ctx.graph, item);
                            ctx.items[key] == previous.items[key]
                                && !matches!(item, Endpoint::Group(child) if changed[child.0 as usize])
                        })
                    })
            });
            let reusable = reusable_items && same_port_order(ctx, previous.unwrap(), level, work)?;
            if !reusable {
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
                self.levels[id] = Some(frame);
                self.dummy_caps[id] = remaining;
            }
            let frame = self.levels[id].as_ref().expect("solved level");
            editor_choice |= frame.editor_choice;
            remaining = remaining
                .checked_sub(frame.stats.dummy_nodes)
                .ok_or(WorkError::ArithmeticOverflow)?;
        }
        let mut output = assemble::drawing(ctx, &self.levels, work)?;
        let crossing_limit = crossing_limit.or_else(|| editor_choice.then_some(u64::MAX));
        if let Some(limit) = crossing_limit {
            output.stats.routed_crossings =
                refine::count_crossings(ctx.graph, &output, ctx.options.routing, limit, work)?;
        }
        Ok(Drawing {
            output,
            editor_choice,
        })
    }

    fn try_inner_order(
        &mut self,
        current: &Pass<'_>,
        previous: &Pass<'_>,
        output: &LayoutOutput,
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
        let trial = optional(work, |work| {
            let Some(ports) = refine::port_hints(current, output, refine::PortOrder::Inner, work)?
            else {
                return Ok(None);
            };
            let adjusted = Pass {
                ports: &ports,
                ..*current
            };
            let crossings = output.stats.routed_crossings;
            let candidate =
                self.draw(&adjusted, Some(previous), expanded, Some(crossings), work)?;
            work.visit(output.groups.len())?;
            let titles_clear = output
                .groups
                .iter()
                .zip(&candidate.output.groups)
                .all(|(old, new)| old.title_struck || !new.title_struck);
            Ok(
                (titles_clear && candidate.output.stats.routed_crossings < crossings)
                    .then_some(candidate),
            )
        });
        trial.map(Option::flatten)
    }
}

fn optional<T>(
    work: &mut Work<'_>,
    compare: impl FnOnce(&mut Work<'_>) -> LayoutResult<T>,
) -> LayoutResult<Option<T>> {
    match work.compare(compare) {
        Ok(result) => Ok(result),
        Err(LayoutError::AllocationLimit | LayoutError::InvalidInput(_)) => Ok(None),
        Err(error) => Err(error),
    }
}

pub(super) struct Topology {
    hierarchy: Hierarchy,
    sides: Vec<Side>,
    root_returns: Option<Vec<bool>>,
}

impl Topology {
    pub(super) fn new(graph: &Graph, options: &Options, work: &mut Work<'_>) -> LayoutResult<Self> {
        let hierarchy = hierarchy::build(graph, options, work)?;
        let (sides, root_returns) = sides::assign(graph, &hierarchy, options, work)?;
        Ok(Self {
            hierarchy,
            sides,
            root_returns,
        })
    }
}

pub(super) fn run(
    graph: &Graph,
    options: &Options,
    expanded: &mut Expanded,
    detail: LayoutDetail,
    work: &mut Work<'_>,
) -> LayoutResult<LayoutOutput> {
    run_with_topology(
        graph,
        options,
        &Topology::new(graph, options, work)?,
        expanded,
        detail,
        work,
    )
}

pub(super) fn run_with_topology(
    graph: &Graph,
    options: &Options,
    topology: &Topology,
    expanded: &mut Expanded,
    detail: LayoutDetail,
    work: &mut Work<'_>,
) -> LayoutResult<LayoutOutput> {
    let Topology {
        hierarchy,
        sides,
        root_returns,
    } = topology;
    let order_ports = hierarchy.lanes.is_none()
        && (2..=options.caps.max_ordered_compound_ports).contains(&hierarchy.borders.len())
        && graph.edges.len() <= options.caps.max_ordered_compound_edges;
    let (ordered, ordered_by_editor) = if order_ports {
        work.capture_editor_choice(|work| {
            pre_order::ordered(
                graph,
                hierarchy,
                options,
                (sides, root_returns.as_deref()),
                expanded,
                work,
            )
        })?
    } else {
        (None, false)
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
    let no_keys = filled(item_count, None)?;
    let no_hints = filled(hierarchy.borders.len(), None)?;
    let independent = Pass {
        graph,
        hierarchy,
        options,
        sides,
        items: &no_keys,
        ports: &no_hints,
        ordered_by_editor: false,
    };
    let first = Pass {
        items: ordered.as_ref().map_or(&no_keys, |h| &h.items),
        ports: ordered.as_ref().map_or(&no_hints, |h| &h.ports),
        ordered_by_editor: ordered.is_some() && ordered_by_editor,
        ..independent
    };
    let mut frames = Frames::new(hierarchy.levels.len())?;
    let measure_crossings = detail == LayoutDetail::Full
        || (options.routing == RoutingStyle::Orthogonal && options.global_orthogonal);
    let mut drawing = frames.draw(
        &first,
        None,
        expanded,
        measure_crossings.then_some(u64::MAX),
        work,
    )?;
    if !measure_crossings
        && !drawing.editor_choice
        && options.width_policy == WidthPolicy::Natural
        && (order_ports
            || (hierarchy.lanes.is_none() && seam_relax::eligible(options, &drawing.output)))
    {
        drawing.output.stats.routed_crossings = optional(work, |trial| {
            refine::count_crossings(graph, &drawing.output, options.routing, u64::MAX, trial)
        })?
        .unwrap_or_default();
    }
    let mut baseline = &first;
    let mut drawn_independently = false;
    let crossings = drawing.output.stats.routed_crossings;
    if order_ports
        && ordered.as_ref().is_some_and(|h| {
            crossings
                > h.flat_crossings
                    .saturating_add(h.flat_crossings / 2)
                    .saturating_add(4)
        })
    {
        let alternative = optional(work, |trial| {
            frames.draw(&independent, Some(&first), expanded, Some(crossings), trial)
        })?;
        match alternative {
            Some(alternative) => {
                drawn_independently = true;
                if alternative.output.stats.routed_crossings < crossings {
                    drawing = alternative;
                    baseline = &independent;
                }
            }
            // A partial trial may already have overwritten a cached level.
            None => frames.levels.clear(),
        }
    }
    if order_ports && !frames.levels.is_empty() {
        let mut port_keys: Option<Vec<Option<f64>>> = None;
        for _ in 0..hierarchy.depth.min(4) {
            let crossings = drawing.output.stats.routed_crossings;
            if crossings == 0 {
                break;
            }
            let current = Pass {
                ports: port_keys.as_deref().unwrap_or(baseline.ports),
                ..*baseline
            };
            // The cache follows the last trial even when its drawing was rejected.
            let mut previous = if drawn_independently {
                &independent
            } else {
                &current
            };
            let Some((outer, alternative)) = optional(work, |trial| {
                let outer =
                    refine::port_hints(&current, &drawing.output, refine::PortOrder::Outer, trial)?;
                let mut alternative = None;
                if let Some(ports) = &outer {
                    let adjusted = Pass { ports, ..current };
                    alternative = Some(frames.draw(
                        &adjusted,
                        Some(previous),
                        expanded,
                        Some(crossings),
                        trial,
                    )?);
                }
                Ok((outer, alternative))
            })?
            else {
                break;
            };
            let adjusted = outer.as_ref().map(|ports| Pass { ports, ..current });
            if let (Some(adjusted), Some(alternative)) = (&adjusted, alternative) {
                if alternative.output.stats.routed_crossings < crossings {
                    drawing = alternative;
                    port_keys = outer;
                    drawn_independently = false;
                    continue;
                }
                previous = adjusted;
            }
            if let Some(candidate) =
                frames.try_inner_order(&current, previous, &drawing.output, expanded, work)?
            {
                drawing = candidate;
            }
            break;
        }
    }
    if options.width_policy == WidthPolicy::Natural {
        relax_seams(graph, options, &mut drawing.output, work)?;
    }
    work.editor_choice |= drawing.editor_choice;
    Ok(drawing.output)
}

pub(super) fn relax_seams(
    graph: &Graph,
    options: &Options,
    output: &mut LayoutOutput,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    if graph.lane_order.is_empty() {
        seam_relax::relax(graph, options, output, work)?;
    }
    Ok(())
}
