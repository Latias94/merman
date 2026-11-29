use crate::graph::{FlatPortRemap, LGraph, ReorderNodePortsWorkContext};
use crate::work::{
    WorkControl, WorkError, ceil_log2, checked_add, checked_mul, checked_n_log_n, checked_sum,
};

pub(super) fn charge_barycenter_work(
    work_control: &mut dyn WorkControl,
    units: usize,
) -> Result<(), WorkError> {
    work_control.check(units)?;
    work_control.charge(units)
}

pub(super) fn barycenter_scan_work(graph: &LGraph) -> Result<usize, WorkError> {
    checked_add(
        checked_sum(graph.layers.iter().map(|layer| layer.nodes.len()))?,
        checked_sum(graph.layerless_nodes.iter().map(|node| node.ports.len()))?,
    )
}

pub(super) fn barycenter_snapshot_work(graph: &LGraph, scan: usize) -> Result<usize, WorkError> {
    // Retain the conservative snapshot reservation, including the bytes of all port IDs.
    checked_add(
        scan,
        checked_sum(
            graph
                .layerless_nodes
                .iter()
                .flat_map(|node| &node.ports)
                .map(|port| port.id.len()),
        )?,
    )
}

pub(super) fn barycenter_sweep_scan_work(graph: &LGraph, scan: usize) -> Result<usize, WorkError> {
    checked_mul(checked_add(scan, checked_mul(graph.edges.len(), 2)?)?, 2)
}

pub(super) fn barycenter_crossing_count_work(graph: &LGraph) -> Result<usize, WorkError> {
    let ports = checked_sum(graph.layerless_nodes.iter().map(|node| node.ports.len()))?;
    // Every side is visited once. Each edge contributes at most one Fenwick query and
    // insertion; removing each port contributes one more logarithmic operation.
    checked_sum([
        checked_mul(barycenter_scan_work(graph)?, 2)?,
        checked_mul(
            checked_add(ports, checked_mul(graph.edges.len(), 2)?)?,
            ceil_log2(checked_add(ports, 1)?),
        )?,
    ])
}

pub(super) fn single_graph_barycenter_sweep_work(
    graph: &LGraph,
    scan: usize,
    reorder: &ReorderNodePortsWorkContext,
    remap: &FlatPortRemap,
) -> Result<(usize, usize), WorkError> {
    let mut layer_work = 0;
    let mut first_layer = 0;
    for layer in &graph.layers {
        let units = barycenter_layer_work(graph, &layer.nodes)?;
        layer_work = checked_add(layer_work, units)?;
        first_layer = first_layer.max(units);
    }
    let mut port_work = 0;
    for (index, node) in graph.layerless_nodes.iter().enumerate() {
        if !node.port_constraints.is_order_fixed() {
            port_work = checked_sum([
                port_work,
                node.ports.len(),
                checked_n_log_n(node.ports.len())?,
                remap.node_work(graph, index, reorder)?,
            ])?;
        }
    }
    // A node participates at most twice per sweep: once in the free layer and once
    // in the fixed layer. Each possible reorder includes its owner-local reference rewrite.
    let sweep_work = checked_sum([
        layer_work,
        checked_mul(port_work, 2)?,
        barycenter_sweep_scan_work(graph, scan)?,
    ])?;
    Ok((first_layer, sweep_work))
}

pub(super) fn barycenter_layer_work(graph: &LGraph, layer: &[usize]) -> Result<usize, WorkError> {
    let nodes = layer.len();
    let pairs = checked_mul(nodes, nodes)?;
    let mut work = checked_sum([nodes, checked_n_log_n(nodes)?, pairs])?;
    let mut constraints = 0usize;
    let mut has_layout_units = false;
    for &node in layer {
        let node = &graph.layerless_nodes[node];
        work = checked_sum([work, node.ports.len(), node.barycenter_associates.len()])?;
        constraints = checked_add(constraints, node.in_layer_successor_constraints.len())?;
        has_layout_units |= node.in_layer_layout_unit.is_some();
        for port in &node.ports {
            work = checked_sum([work, port.incoming_edges.len(), port.outgoing_edges.len()])?;
        }
    }
    if graph.options.force_node_model_order {
        // Only this layer participates in insertion sorting and transitive relation updates.
        work = checked_add(
            work,
            checked_mul(
                pairs,
                checked_sum([checked_mul(pairs, 4)?, checked_mul(nodes, 8)?, 16])?,
            )?,
        )?;
    } else {
        // Forster's layout-unit discovery scans the layer for adjacent normal nodes.
        work = checked_add(work, checked_mul(pairs, 2)?)?;
        if constraints > 0 || has_layout_units {
            let relations = if has_layout_units {
                checked_add(constraints, pairs)?
            } else {
                constraints
            };
            // At most n groups can merge; each merge visits the group/relation lists.
            work = checked_add(work, checked_mul(nodes, checked_add(nodes, relations)?)?)?;
        }
        if graph.in_layer_successor_constraints_between_non_dummies {
            work = checked_mul(work, 2)?;
        }
    }
    Ok(work)
}
