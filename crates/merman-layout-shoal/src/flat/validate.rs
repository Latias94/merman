use super::*;
use crate::Endpoint;
use crate::validate;
use crate::work::{push, reserved};

pub(super) fn rank_link_count(physical: usize, constraints: usize) -> LayoutResult<usize> {
    let count = physical
        .checked_add(constraints)
        .ok_or(WorkError::ArithmeticOverflow)?;
    u32::try_from(count).map_err(|_| WorkError::ArithmeticOverflow)?;
    Ok(count)
}

pub(super) fn constraint_endpoints(
    constraint: &RankConstraint,
    nodes: usize,
) -> LayoutResult<(u32, u32)> {
    let node = |endpoint| match endpoint {
        Endpoint::Node(id) if (id.0 as usize) < nodes => Ok(id.0),
        _ => Err(LayoutError::InvalidInput(
            "rank constraint endpoint is outside its node array",
        )),
    };
    Ok((node(constraint.source)?, node(constraint.target)?))
}

#[cfg(test)]
pub(super) fn components(
    graph: &Graph,
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Component>> {
    collect(graph, options, false, work)
}

pub(super) fn collect(
    graph: &Graph,
    options: &Options,
    all_nodes: bool,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Component>> {
    partition(graph, options, all_nodes, work).map(|(components, _)| components)
}

pub(super) fn partition(
    graph: &Graph,
    options: &Options,
    all_nodes: bool,
    work: &mut Work<'_>,
) -> LayoutResult<(Vec<Component>, bool)> {
    let input = validate_input(graph, options, work)?;
    partition_validated(graph, options, all_nodes, input, work)
}

pub(super) struct ValidatedInput {
    pub(super) endpoints: Vec<(u32, u32)>,
    boundaries: bool,
    pinned: bool,
    has_editor_hints: bool,
}

pub(super) fn validate_input(
    graph: &Graph,
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<ValidatedInput> {
    work.check()?;
    let n = graph.nodes.len();
    let m = graph.edges.len();
    let constraints_len = graph.rank_constraints.len();
    u32::try_from(n).map_err(|_| WorkError::ArithmeticOverflow)?;
    let relations = rank_link_count(m, constraints_len)?;
    if !graph.groups.is_empty() {
        return Err(LayoutError::Unsupported("subgraphs"));
    }
    validate::options(options)?;
    let mut boundaries = false;
    let mut pinned = false;
    let mut has_editor_hints = false;
    work.charge(n)?;
    for node in &graph.nodes {
        if node.parent.is_some() {
            return Err(LayoutError::InvalidInput(
                "invalid node geometry, parent or order hint",
            ));
        }
        validate::node(node)?;
        boundaries |= node.solver.boundary.is_some();
        pinned |= node.solver.pin != 0;
        has_editor_hints =
            has_editor_hints || node.order_hint.is_some() || node.position_hint.is_some();
    }
    let endpoint = |ep: Endpoint, port: PortSideHint| -> LayoutResult<u32> {
        let Endpoint::Node(id) = ep else {
            return Err(LayoutError::InvalidInput("missing group endpoint"));
        };
        let node = graph
            .nodes
            .get(id.0 as usize)
            .ok_or(LayoutError::InvalidInput(
                "edge endpoint is outside its input array",
            ))?;
        validate::port(node.size, port)?;
        Ok(id.0)
    };
    // Admit both the weak-component endpoints and the local copies of rank constraints.
    work.charge(
        relations
            .checked_add(constraints_len)
            .ok_or(WorkError::ArithmeticOverflow)?,
    )?;
    let mut endpoints = reserved(relations)?;
    for edge in &graph.edges {
        let u = endpoint(edge.source, edge.source_port)?;
        let v = endpoint(edge.target, edge.target_port)?;
        validate::edge(edge)?;
        endpoints.push((u, v));
    }
    for constraint in &graph.rank_constraints {
        work.visit(1)?;
        endpoints.push(constraint_endpoints(constraint, n)?);
    }
    Ok(ValidatedInput {
        endpoints,
        boundaries,
        pinned,
        has_editor_hints,
    })
}

pub(super) fn partition_validated(
    graph: &Graph,
    options: &Options,
    all_nodes: bool,
    input: ValidatedInput,
    work: &mut Work<'_>,
) -> LayoutResult<(Vec<Component>, bool)> {
    let ValidatedInput {
        endpoints,
        boundaries,
        pinned,
        has_editor_hints,
    } = input;
    let n = graph.nodes.len();
    let m = graph.edges.len();
    let whole = all_nodes || boundaries || pinned;
    let adjacency = if whole {
        work.charge(n)?;
        None
    } else {
        Some((
            Csr::new(n, endpoints.iter().map(|&(u, _)| u), work)?,
            Csr::new(n, endpoints.iter().map(|&(_, v)| v), work)?,
        ))
    };
    let mut owner = filled(n, if whole { 0 } else { u32::MAX })?;
    let mut local = filled(n, 0u32)?;
    let mut stack = reserved(if whole { 0 } else { n })?;
    let mut components = Vec::new();
    for root in 0..n {
        if !whole && owner[root] != u32::MAX {
            continue;
        }
        let mut component = Component {
            boundaries,
            pinned,
            ..Component::default()
        };
        if let Some((succ, pred)) = &adjacency {
            let index = components.len() as u32;
            stack.push(root as u32);
            owner[root] = index;
            while let Some(v) = stack.pop() {
                work.visit(1)?;
                push(&mut component.ids, v)?;
                for &e in succ.at(v).iter().chain(pred.at(v)) {
                    work.visit(1)?;
                    let (a, b) = endpoints[e as usize];
                    let next = if a == v { b } else { a };
                    if owner[next as usize] == u32::MAX {
                        owner[next as usize] = index;
                        stack.push(next);
                    }
                }
            }
            work.charge_sort(component.ids.len())?;
            component
                .ids
                .sort_unstable_by_key(|&v| (graph.nodes[v as usize].seq, v));
        } else {
            component.ids = reserved(n)?;
            component.ids.extend(0..n as u32);
        }
        for (i, &v) in component.ids.iter().enumerate() {
            local[v as usize] = i as u32;
            let mut node = graph.nodes[v as usize];
            node.order_hint = node.order_hint_in(graph.direction);
            component.group_proxies |= node.solver.group_proxy;
            push(&mut component.nodes, node)?;
        }
        component.margin_left = filled(component.ids.len(), 0.0)?;
        component.margin_right = filled(component.ids.len(), 0.0)?;
        component.margin_top = filled(component.ids.len(), 0.0)?;
        component.margin_bottom = filled(component.ids.len(), 0.0)?;
        push(&mut components, component)?;
        if whole {
            break;
        }
    }
    let mut pending_loops = Vec::<(u32, usize)>::new();
    let (edge_ends, rank_ends) = endpoints.split_at(m);
    for (e, &(a, b)) in edge_ends.iter().enumerate() {
        if a != b {
            let c = &mut components[owner[a as usize] as usize];
            let spec = &graph.edges[e];
            push(
                &mut c.links,
                Link {
                    from: local[a as usize],
                    to: local[b as usize],
                    edge: e as u32,
                    span: spec.min_rank_span.max(1),
                    weight: spec.weight,
                },
            )?;
        } else {
            push(&mut pending_loops, (e as u32, a as usize))?;
        }
    }
    if !pending_loops.is_empty() {
        loops::reserve_margins(
            &mut components,
            &owner,
            &local,
            &pending_loops,
            graph,
            options,
            work,
        )?;
    }
    for (&(a, b), constraint) in rank_ends.iter().zip(&graph.rank_constraints) {
        work.visit(1)?;
        if a != b {
            let component = &mut components[owner[a as usize] as usize];
            push(
                &mut component.constraints,
                Constraint {
                    from: local[a as usize],
                    to: local[b as usize],
                    span: constraint.min_rank_span,
                },
            )?;
        }
    }
    work.charge_sort(components.len())?;
    components.sort_unstable_by_key(|c| (c.nodes[0].seq, c.ids[0]));
    Ok((components, has_editor_hints))
}
