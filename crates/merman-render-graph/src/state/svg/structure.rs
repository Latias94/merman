use super::*;
use crate::state::containment::allocation_failed;
use rustc_hash::FxHashSet;

#[derive(Default)]
pub(super) struct StateRootContents<'a> {
    pub(super) clusters: Vec<&'a str>,
    pub(super) notes: Vec<&'a str>,
    pub(super) leaves: Vec<(usize, &'a str)>,
    pub(super) edges: Vec<usize>,
    pub(super) nested: Vec<&'a str>,
}

pub(super) type StateRootBuckets<'a> = FxHashMap<Option<&'a str>, StateRootContents<'a>>;

pub(super) fn bucket_roots<'a>(ctx: &StateRenderCtx<'a>) -> Result<StateRootBuckets<'a>> {
    let nested = if ctx.uses_elk_adapter_dom || ctx.uses_flat_routes() {
        FxHashSet::default()
    } else {
        nested_roots(ctx)?
    };
    let flat = ctx.uses_flat_routes();
    let mut roots = FxHashMap::default();
    for (ordinal, &id) in ctx.node_order.iter().enumerate() {
        ctx.work_meter.charge_emit_work(id.len().max(1))?;
        if state_is_hidden(ctx, id) {
            continue;
        }
        let Some(&node) = ctx.nodes_by_id.get(id) else {
            continue;
        };
        let insertion_context = |id| {
            if flat {
                Ok(None)
            } else {
                parent_context(ctx, id, Some(&nested))
            }
        };
        if node.is_group && node.shape != "noteGroup" && nested.contains(id) {
            push(&mut bucket(&mut roots, insertion_context(id)?)?.nested, id)?;
        } else if node.is_group && ctx.layout_clusters_by_id.contains_key(id) {
            if node.shape == "noteGroup" {
                let owner = state_note_owner_id(id);
                let has_position = node.position.is_some()
                    || ctx
                        .states
                        .get(owner)
                        .and_then(|state| state.note.as_ref())
                        .is_some_and(|note| note.position.is_some());
                if !has_position || state_is_hidden(ctx, owner) {
                    continue;
                }
                let context = if !ctx.parent.contains_key(id) {
                    insertion_context(owner)?
                } else {
                    insertion_context(id)?
                };
                let target = bucket(&mut roots, context)?;
                if ctx.uses_layered() {
                    push(&mut target.clusters, id)?;
                } else {
                    push(&mut target.notes, id)?;
                }
            } else {
                push(
                    &mut bucket(&mut roots, insertion_context(id)?)?.clusters,
                    id,
                )?;
            }
        } else if ctx.include_nodes
            && ctx
                .layout_nodes_by_id
                .get(id)
                .is_some_and(|layout| !layout.is_cluster)
        {
            push(
                &mut bucket(&mut roots, insertion_context(id)?)?.leaves,
                (ordinal, id),
            )?;
        }
    }
    if ctx.include_edges {
        let mut left = Vec::new();
        let mut right = Vec::new();
        for (ordinal, edge) in ctx.edges.iter().enumerate() {
            charge_edge(ctx, edge)?;
            let context = if flat {
                None
            } else {
                if !visible_edge(ctx, edge) || state_is_shadowed_self_loop_edge(ctx, edge) {
                    continue;
                }
                context_chain(ctx, &edge.start, Some(&nested), &mut left)?;
                context_chain(ctx, &edge.end, Some(&nested), &mut right)?;
                let (_, _, common) = common_suffix(ctx, &left, &right)?;
                common
            };
            push(&mut bucket(&mut roots, context)?.edges, ordinal)?;
        }
    }
    Ok(roots)
}

fn bucket<'a, 'map>(
    roots: &'map mut StateRootBuckets<'a>,
    root: Option<&'a str>,
) -> Result<&'map mut StateRootContents<'a>> {
    if !roots.contains_key(&root) {
        roots.try_reserve(1).map_err(|_| allocation_failed())?;
    }
    Ok(roots.entry(root).or_default())
}

fn push<T>(values: &mut Vec<T>, value: T) -> Result<()> {
    values.try_reserve(1).map_err(|_| allocation_failed())?;
    values.push(value);
    Ok(())
}

fn insert<'a>(set: &mut FxHashSet<&'a str>, id: &'a str) -> Result<bool> {
    set.try_reserve(1).map_err(|_| allocation_failed())?;
    Ok(set.insert(id))
}

fn visible_edge(ctx: &StateRenderCtx<'_>, edge: &StateSvgEdge) -> bool {
    !state_is_hidden(ctx, &edge.id)
        && !state_is_hidden(ctx, &edge.start)
        && !state_is_hidden(ctx, &edge.end)
}

fn charge_edge(ctx: &StateRenderCtx<'_>, edge: &StateSvgEdge) -> Result<()> {
    for id in [&edge.id, &edge.start, &edge.end] {
        ctx.work_meter.charge_emit_work(id.len().max(1))?;
    }
    Ok(())
}

fn is_composite(node: &StateSvgNode) -> bool {
    node.is_group && node.shape != "noteGroup"
}

fn parent_context<'a>(
    ctx: &StateRenderCtx<'a>,
    id: &str,
    nested: Option<&FxHashSet<&'a str>>,
) -> Result<Option<&'a str>> {
    let mut parent = ctx.parent.get(id).copied();
    while let Some(id) = parent {
        ctx.work_meter.charge_emit_work(id.len().max(1))?;
        let Some(&node) = ctx.nodes_by_id.get(id) else {
            return Ok(Some(id));
        };
        if is_composite(node) && nested.is_none_or(|roots| roots.contains(id)) {
            return Ok(Some(id));
        }
        parent = ctx.parent.get(id).copied();
    }
    Ok(None)
}

fn context_chain<'a>(
    ctx: &StateRenderCtx<'a>,
    mut id: &'a str,
    nested: Option<&FxHashSet<&'a str>>,
    chain: &mut Vec<&'a str>,
) -> Result<()> {
    chain.clear();
    while let Some(parent) = parent_context(ctx, id, nested)? {
        push(chain, parent)?;
        id = parent;
    }
    Ok(())
}

fn common_suffix<'a>(
    ctx: &StateRenderCtx<'_>,
    left: &[&'a str],
    right: &[&str],
) -> Result<(usize, usize, Option<&'a str>)> {
    let mut shared = 0;
    for (&start, &end) in left.iter().rev().zip(right.iter().rev()) {
        ctx.work_meter
            .charge_emit_work(start.len().min(end.len()).max(1))?;
        if start != end {
            break;
        }
        shared += 1;
    }
    let left_exclusive = left.len() - shared;
    Ok((
        left_exclusive,
        right.len() - shared,
        left.get(left_exclusive).copied(),
    ))
}

fn nested_roots<'a>(ctx: &StateRenderCtx<'a>) -> Result<FxHashSet<&'a str>> {
    let composite = |id| {
        ctx.nodes_by_id
            .get(id)
            .is_some_and(|node| is_composite(node))
    };
    let mut self_loops = FxHashSet::default();
    let mut externals = FxHashSet::default();
    let mut seeds = FxHashSet::default();
    let mut left = Vec::new();
    let mut right = Vec::new();
    for edge in ctx.edges {
        charge_edge(ctx, edge)?;
        if !visible_edge(ctx, edge) {
            continue;
        }
        if edge.start == edge.end && composite(edge.start.as_str()) {
            insert(&mut self_loops, &edge.start)?;
            continue;
        }
        context_chain(ctx, &edge.start, None, &mut left)?;
        context_chain(ctx, &edge.end, None, &mut right)?;
        let (left_exclusive, right_exclusive, common) = common_suffix(ctx, &left, &right)?;
        for &id in left[..left_exclusive]
            .iter()
            .chain(&right[..right_exclusive])
        {
            ctx.work_meter.charge_emit_work(1)?;
            if composite(id) {
                insert(&mut externals, id)?;
            }
        }
        if let Some(id) = common {
            insert(&mut seeds, id)?;
        }
    }
    seeds.retain(|id| !externals.contains(id));
    for (&child, &parent) in &ctx.parent {
        ctx.work_meter.charge_emit_work(1)?;
        if !state_is_hidden(ctx, child)
            && !state_is_hidden(ctx, parent)
            && !self_loops.contains(parent)
            && !externals.contains(parent)
            && composite(parent)
        {
            insert(&mut seeds, parent)?;
        }
    }
    let mut seen = FxHashSet::default();
    let mut order = crate::state::containment::buffer(seeds.len())?;
    order.extend(seeds.iter().copied());
    for id in order {
        let mut parent = ctx.parent.get(id).copied();
        while let Some(id) = parent {
            ctx.work_meter.charge_emit_work(1)?;
            if !insert(&mut seen, id)? {
                break;
            }
            if composite(id) && !self_loops.contains(id) && !externals.contains(id) {
                insert(&mut seeds, id)?;
            }
            parent = ctx.parent.get(id).copied();
        }
    }
    Ok(seeds)
}
