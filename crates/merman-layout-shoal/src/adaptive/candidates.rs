//! Schedule packing, spacing, direction, and fold trials.

use super::evaluate::{CandidatePool, TrialInputs, WidthDrawing, WidthSolution};
use super::turn::{
    copy_graph, turn_down, turn_graph_to_direction, turned_options, validate_original_edges,
};
use super::widths::{ContentBudget, HostWidth, PaintedWidth, painted_width};
use crate::compound;
use crate::flat::{self, Expanded};
use crate::validate;
use crate::work::{LayoutResult, Work, reserved};
use crate::{
    Direction, Endpoint, Graph, GroupId, Insets, LayoutDetail, LayoutError, Options, TitlePosition,
    WidthPolicy,
};

#[derive(Clone, Copy)]
pub(crate) struct WidthTrial {
    pub(super) options: Options,
    pub(super) turned: bool,
    pub(super) tight_groups: bool,
    pub(super) fold_at: Option<ContentBudget>,
}

pub(super) fn candidates(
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
    let budget = ContentBudget::new(max_width);
    let graph = inputs.original;
    validate::options(options)?;
    validate::width_outsets(graph, work)?;
    let fixed_group_ports = validate_original_edges(graph, work)?;
    let mut wrapped = *options;
    wrapped.packing = budget.packing();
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
        && budget
            .legacy_host()
            .below(HostWidth::breakpoint(turn_breakpoint))
        && matches!(graph.direction, Direction::Right | Direction::Left);
    let mut early_turned = None;
    let mut early_turned_swimlane = None;
    let mut lanes_proven_too_wide = false;
    if can_turn && is_flat {
        let floor = PaintedWidth::new(flat::longitudinal_width_floor(
            graph,
            &wrapped,
            budget.get(),
            work,
        )?);
        if !budget.fits(floor) {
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
                    if best.drawing.actual_width().is_some_and(|w| budget.fits(w)) {
                        if compact.options.spacing.node != normal.options.spacing.node {
                            match inputs.solve(normal, Some(&mut turned_order), expanded, work) {
                                Ok((drawing, editor_choice))
                                    if drawing.actual_width().is_some_and(|w| budget.fits(w)) =>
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
                            budget,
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
        let floor = PaintedWidth::new(compound::swimlane_longitudinal_width_floor(
            graph,
            &tight,
            budget.get(),
            work,
        )?);
        if !budget.fits(floor) {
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
            if turned_pool.fits(budget) {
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
            if turned_pool.fits(budget) {
                return Ok(turned_pool.take_best());
            }
            if turned_pool.has_candidates() {
                match turned_pool.resolve_best(inputs, expanded, work) {
                    Ok(best_turned) => {
                        if best_turned
                            .drawing
                            .actual_width()
                            .is_some_and(|w| budget.fits(w) || w < floor)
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
            compound::Prepared::draw_wide(
                graph,
                options,
                topology,
                expanded,
                Some(budget.get()),
                work,
            )
        })?;
        let (wide, editor_choice) = match drawing {
            Ok(wide) => (wide, editor_choice),
            Err(proof) => {
                inputs.tighten(compact_trial, work)?;
                let result = inputs.solve(compact_trial, None, expanded, work);
                match result {
                    Ok((drawing, choice))
                        if drawing.actual_width().is_some_and(|w| budget.fits(w)) =>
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
                            .is_some_and(|w| w < PaintedWidth::new(proof.bound.next_down())) =>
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
        let oversize_tile = !budget.fits(*width);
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
    if pool.fits(budget) {
        return Ok(pool.take_best());
    }
    if pool
        .pending
        .first()
        .is_some_and(|(floor, _)| budget.fits(*floor))
    {
        match pool.resolve_best(inputs, expanded, work) {
            Ok(natural)
                if natural
                    .drawing
                    .actual_width()
                    .is_some_and(|w| budget.fits(w)) =>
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
        if pool.fits(budget) {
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
    if pool.fits(budget) {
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
        if pool.fits(budget) {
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
        if fold_wide_ranks && best.drawing.actual_width().is_some_and(|w| !budget.fits(w)) {
            try_fold(
                &mut best,
                inputs.graph(trial),
                trial,
                expanded,
                budget,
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
        if pool.fits(budget) {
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
        if fold_wide_ranks
            && is_flat
            && best.drawing.actual_width().is_some_and(|w| !budget.fits(w))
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
                budget,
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
        try_fold(&mut best, graph, trial, expanded, budget, work)?;
        return Ok(best);
    }
    pool.resolve_best(inputs, expanded, work)
}

fn try_fold(
    best: &mut WidthSolution,
    graph: &Graph,
    trial: WidthTrial,
    expanded: &mut Expanded,
    budget: ContentBudget,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let candidate = work.capture_editor_choice(|work| {
        flat::fold(
            graph,
            &trial.options,
            expanded,
            budget.get(),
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
                        fold_at: Some(budget),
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

pub(super) fn has_multi_component_group(graph: &Graph, work: &mut Work<'_>) -> LayoutResult<bool> {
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

pub(super) fn tighten_groups(graph: &mut Graph, work: &mut Work<'_>) -> LayoutResult<()> {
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
