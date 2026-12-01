use super::*;
use crate::Endpoint;
use crate::validate;
use crate::work::{push, reserved};

#[derive(Clone, Copy, Default)]
struct LoopFace {
    count: usize,
    width: f64,
    reach: f64,
}

#[derive(Clone, Copy, Default)]
struct NodeLoops {
    count: usize,
    faces: [LoopFace; 4],
    has_auto: bool,
    prefer_vertical: bool,
}

fn loop_face_usable_span(
    node: &NodeSpec,
    direction: Direction,
    side_axis: Axis,
    face_len: f64,
    max_marker_w: f64,
    corner_clearance: f64,
) -> f64 {
    let anchored = match side_axis {
        Axis::Horizontal => matches!(direction, Direction::Down | Direction::Up),
        Axis::Vertical => matches!(direction, Direction::Left | Direction::Right),
    };
    let extent = if anchored && let Some(anchor) = node.anchor_y {
        anchor.min(face_len - anchor).max(0.0)
    } else {
        face_len * 0.5
    };
    let measured_span = if side_axis == Axis::Horizontal {
        node.perpendicular_port_span.or(node.port_span)
    } else {
        node.port_span
    };
    let span = measured_span.unwrap_or(face_len).min(2.0 * extent);
    let inset = corner_clearance.min(face_len * 0.25);
    let safe = (extent - max_marker_w * 0.5 - inset)
        .max(0.0)
        .min(span * 0.5);
    2.0 * safe
}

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
    let s = options.spacing;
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
        boundaries |= node.boundary.is_some();
        pinned |= node.pin != 0;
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
            component.group_proxies |= node.group_proxy;
            push(&mut component.nodes, node)?;
        }
        component.margin_left = filled(component.ids.len(), 0.0)?;
        component.margin_right = filled(component.ids.len(), 0.0)?;
        push(&mut components, component)?;
        if whole {
            break;
        }
    }
    let mut bank_indices = Vec::new();
    let mut loop_banks = Vec::<(usize, NodeLoops)>::new();
    let mut pending_loops = Vec::<(u32, usize)>::new();
    let (edge_ends, rank_ends) = endpoints.split_at(m);
    for (e, &(a, b)) in edge_ends.iter().enumerate() {
        let c = &mut components[owner[a as usize] as usize];
        let spec = &graph.edges[e];
        let from = local[a as usize];
        let to = local[b as usize];
        if a != b {
            push(
                &mut c.links,
                Link {
                    from,
                    to,
                    edge: e as u32,
                    span: spec.min_rank_span.max(1),
                    weight: spec.weight,
                },
            )?;
            continue;
        }
        if bank_indices.is_empty() {
            work.charge(n)?;
            bank_indices = filled(n, usize::MAX)?;
        }
        let slot = &mut bank_indices[a as usize];
        if *slot == usize::MAX {
            *slot = loop_banks.len();
            push(&mut loop_banks, (a as usize, NodeLoops::default()))?;
        }
        push(&mut pending_loops, (e as u32, a as usize))?;
        let bank = &mut loop_banks[*slot].1;
        let even = bank.count.is_multiple_of(2);
        let canonical = [spec.source_port, spec.target_port]
            .map(|port| to_canonical_port(graph.direction, port));
        let default_side = match canonical {
            [PortSideHint::Side(sa), PortSideHint::Side(sb)] if sa == sb => sa,
            [PortSideHint::Auto, PortSideHint::Auto] => {
                bank.has_auto = true;
                if even { Side::Right } else { Side::Left }
            }
            _ => {
                if even {
                    Side::Right
                } else {
                    Side::Left
                }
            }
        };
        bank.count += 1;
        let face = &mut bank.faces[default_side as usize];
        face.count += 1;
        face.width = face
            .width
            .max(spec.start_marker.width)
            .max(spec.end_marker.width);
    }
    if !pending_loops.is_empty() {
        work.charge(pending_loops.len())?;
        for (id, bank) in &mut loop_banks {
            let node = &graph.nodes[*id];
            let node_size = canonical_size(graph.direction, node.size);
            let mut prefer_vertical = false;
            if node_size.width > node_size.height {
                if node_size.height == 0.0 {
                    prefer_vertical = true;
                } else if bank.has_auto {
                    let side_total = bank.faces[Side::Right as usize]
                        .count
                        .max(bank.faces[Side::Left as usize].count);
                    if side_total > 1 {
                        let max_marker_w = bank.faces[Side::Right as usize]
                            .width
                            .max(bank.faces[Side::Left as usize].width);
                        let min_pitch = if max_marker_w > 0.0 {
                            max_marker_w.max(s.min_port_pitch)
                        } else {
                            2.0
                        };
                        let required_span = (2 * side_total - 1) as f64 * min_pitch;
                        let usable_h = loop_face_usable_span(
                            node,
                            graph.direction,
                            Axis::Horizontal,
                            node_size.height,
                            max_marker_w,
                            s.corner_clearance,
                        );
                        let usable_w = loop_face_usable_span(
                            node,
                            graph.direction,
                            Axis::Vertical,
                            node_size.width,
                            max_marker_w,
                            s.corner_clearance,
                        );
                        prefer_vertical = usable_h < required_span && usable_w > usable_h;
                    }
                }
            }
            bank.count = 0;
            bank.faces = [LoopFace::default(); 4];
            bank.prefer_vertical = prefer_vertical;
        }
        for &(edge_id, a) in &pending_loops {
            work.visit(1)?;
            let c = &mut components[owner[a] as usize];
            let spec = &graph.edges[edge_id as usize];
            let from = local[a];
            let bank = &mut loop_banks[bank_indices[a]].1;
            let even = bank.count.is_multiple_of(2);
            let side = match [spec.source_port, spec.target_port]
                .map(|port| to_canonical_port(graph.direction, port))
            {
                [PortSideHint::Side(sa), PortSideHint::Side(sb)] if sa == sb => sa,
                [PortSideHint::Auto, PortSideHint::Auto] if bank.prefer_vertical => {
                    if even {
                        Side::Bottom
                    } else {
                        Side::Top
                    }
                }
                _ => {
                    if even {
                        Side::Right
                    } else {
                        Side::Left
                    }
                }
            };
            bank.count += 1;
            let face = &mut bank.faces[side as usize];
            face.count += 1;
            face.width = face
                .width
                .max(spec.start_marker.width)
                .max(spec.end_marker.width);
            let label = canonical_size(graph.direction, spec.label.unwrap_or_default());
            let label_span = match side.axis() {
                Axis::Horizontal => label.width,
                Axis::Vertical => label.height,
            };
            let runway = spec.start_marker.length.max(spec.end_marker.length);
            let turn_room = s.port_pitch.max(8.0);
            let depth = s.port_pitch.max(s.edge).max(runway + turn_room);
            face.reach += depth + label_span + s.loop_gap;
            let reach = face.reach;
            match side {
                Side::Right => c.margin_right[from as usize] = reach,
                Side::Left => c.margin_left[from as usize] = reach,
                Side::Top | Side::Bottom => {}
            }
            if !reach.is_finite() {
                return Err(LayoutError::InvalidInput(
                    "self-loop clearance exceeds finite coordinates",
                ));
            }
            push(
                &mut c.loops,
                Loop {
                    edge: edge_id,
                    node: from,
                    side,
                    reach,
                },
            )?;
        }
    }
    if !loop_banks.is_empty() {
        work.charge(loop_banks.len())?;
        for (id, bank) in loop_banks {
            if bank.count < 2 {
                continue;
            }
            let node = &mut components[owner[id] as usize].nodes[local[id] as usize];
            if node.contour != crate::ShapeContourHint::Rectangle
                || node.boundary.is_some()
                || node.port_span.is_some()
                || node.perpendicular_port_span.is_some()
                || node.anchor_y.is_some()
            {
                continue;
            }
            let mut size = canonical_size(graph.direction, node.size);
            for side in [Side::Top, Side::Right, Side::Bottom, Side::Left] {
                let face = bank.faces[side as usize];
                if face.count == 0 {
                    continue;
                }
                let pitch = if face.width > 0.0 {
                    face.width.max(s.min_port_pitch)
                } else {
                    2.0
                };
                let half_slots = (face.count as f64 - 0.5) * pitch;
                let runway = half_slots + face.width / 2.0;
                // The corner inset is limited to one quarter of the face. Solve for the
                // minimum span under that cap, then reserve the slots used by the loop painter.
                let corner_span = (2.0 * (runway + s.corner_clearance)).min(4.0 * runway);
                let slot_span = if face.count == 1 {
                    4.0 * half_slots
                } else {
                    2.0 * (half_slots + 5.0)
                };
                let span = corner_span.max(slot_span);
                if !span.is_finite() {
                    return Err(WorkError::ArithmeticOverflow.into());
                }
                let length = match side.axis() {
                    Axis::Horizontal => &mut size.height,
                    Axis::Vertical => &mut size.width,
                };
                *length = length.max(span);
            }
            node.size = canonical_size(graph.direction, size);
        }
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
