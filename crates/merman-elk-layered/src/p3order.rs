//! Phase 3 ordering processors.
//!
//! Source references:
//! - https://github.com/eclipse-elk/elk/blob/62d5909f96fad541bc101ad52dabaece6b7eab7e/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/PortSideProcessor.java
//! - https://github.com/eclipse-elk/elk/blob/62d5909f96fad541bc101ad52dabaece6b7eab7e/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/PortListSorter.java
//! - https://github.com/eclipse-elk/elk/blob/62d5909f96fad541bc101ad52dabaece6b7eab7e/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/SortByInputModelProcessor.java
//! - https://github.com/eclipse-elk/elk/blob/62d5909f96fad541bc101ad52dabaece6b7eab7e/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/preserveorder/ModelOrderNodeComparator.java
//! - https://github.com/eclipse-elk/elk/blob/62d5909f96fad541bc101ad52dabaece6b7eab7e/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/preserveorder/ModelOrderPortComparator.java
//!
//! Model-order sorting and comparators include the ELK 0.12.0 changes:
//! https://github.com/eclipse-elk/elk/tree/323312916048544e4e594eab3303cdb0d01e2929/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/preserveorder

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use crate::graph::{
    FlatPortRemap, GraphNodeRef, LGraph, LNodeKind, LPort, PendingPortRemap, PortListStorage,
    PortOrderDeferral, PortRef, PortSide, ReorderNodePortsWorkContext,
};
use crate::options::{OrderingStrategy, PortConstraints, PortSortingStrategy};
use crate::work::{WorkControl, WorkError, ceil_log2, checked_add, checked_mul, checked_sum};

use self::relations::ModelOrderRelations;

pub mod counting;
#[cfg(test)]
mod feedback_work_tests;
#[cfg(test)]
mod model_order_work_tests;
#[cfg(test)]
mod permutation_work_tests;
mod relations;
pub mod sweep;

pub(crate) fn initialize_crossing_minimization_port_ids(graph: &mut LGraph) {
    for node in &mut graph.layerless_nodes {
        for port in &mut node.ports {
            port.crossing_minimization_id = None;
        }
    }

    let mut next_port_id = 0;
    for &node in graph.layers.iter().flat_map(|layer| &layer.nodes) {
        let Some(node) = graph.layerless_nodes.get_mut(node) else {
            continue;
        };
        for port in &mut node.ports {
            port.crossing_minimization_id = Some(next_port_id);
            next_port_id += 1;
        }
    }
}

pub(crate) fn initialize_crossing_minimization_port_ids_hierarchy(graph: &mut LGraph) {
    initialize_crossing_minimization_port_ids(graph);
    let mut nodes = graph.layerless_nodes.iter_mut();
    // Resume the parent's node iterator after finishing each child subtree.
    let mut parents = Vec::new();
    loop {
        if let Some(child) = nodes.find_map(|node| node.nested_graph.as_deref_mut()) {
            initialize_crossing_minimization_port_ids(child);
            parents.push(nodes);
            nodes = child.layerless_nodes.iter_mut();
        } else if let Some(parent) = parents.pop() {
            nodes = parent;
        } else {
            break;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SweepCopy {
    nodes: Vec<usize>,
    layer_offsets: Vec<usize>,
    ports: Vec<PortOrderKey>,
    port_offsets: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PortOrderKey {
    CrossingId(usize),
    FallbackId(String),
}

impl SweepCopy {
    pub fn new(graph: &LGraph, node_order: &[Vec<usize>]) -> Self {
        let node_count = node_order.iter().map(Vec::len).sum();
        let port_count = node_order
            .iter()
            .flatten()
            .map(|&node| graph.layerless_nodes[node].ports.len())
            .sum();
        let mut copy = Self {
            nodes: Vec::with_capacity(node_count),
            layer_offsets: Vec::with_capacity(node_order.len() + 1),
            ports: Vec::with_capacity(port_count),
            port_offsets: Vec::with_capacity(node_count + 1),
        };
        copy.layer_offsets.push(0);
        copy.port_offsets.push(0);
        for layer in node_order {
            copy.nodes.extend_from_slice(layer);
            copy.layer_offsets.push(copy.nodes.len());
            for &node in layer {
                copy.ports
                    .extend(graph.layerless_nodes[node].ports.iter().map(|port| {
                        match port.crossing_minimization_id {
                            Some(id) => PortOrderKey::CrossingId(id),
                            None => PortOrderKey::FallbackId(port.id.clone()),
                        }
                    }));
                copy.port_offsets.push(copy.ports.len());
            }
        }
        copy
    }

    fn layer_count(&self) -> usize {
        self.layer_offsets.len() - 1
    }

    fn layer_nodes(&self, layer: usize) -> &[usize] {
        &self.nodes[self.layer_offsets[layer]..self.layer_offsets[layer + 1]]
    }

    fn node_port_orders(&self) -> impl Iterator<Item = (usize, &[PortOrderKey])> {
        self.nodes.iter().copied().zip(
            self.port_offsets
                .windows(2)
                .map(|offsets| &self.ports[offsets[0]..offsets[1]]),
        )
    }

    pub fn transfer_node_and_port_orders_to_graph(
        &self,
        graph: &mut LGraph,
        set_port_constraints: bool,
    ) -> bool {
        self.transfer_with_port_remap(graph, set_port_constraints, None)
    }

    pub(super) fn transfer_with_port_remap(
        &self,
        graph: &mut LGraph,
        set_port_constraints: bool,
        flat_remap: Option<&FlatPortRemap>,
    ) -> bool {
        if self.layer_count() != graph.layers.len() {
            return false;
        }

        for (layer_index, layer) in graph.layers.iter().enumerate() {
            if self.layer_nodes(layer_index).len() != layer.nodes.len() {
                return false;
            }
        }

        let mut lookup = SweepPortLookup::default();
        let mut node_port_orders = self.node_port_orders();
        for layer_index in 0..self.layer_count() {
            let layer_order = self.layer_nodes(layer_index);
            graph.layers[layer_index].nodes.copy_from_slice(layer_order);
            for (node, keys) in node_port_orders.by_ref().take(layer_order.len()) {
                graph.layerless_nodes[node].layer_index = Some(layer_index);
                let Some(port_order) = lookup.order(&graph.layerless_nodes[node].ports, keys)
                else {
                    return false;
                };
                if port_order.iter().copied().eq(0..port_order.len()) {
                    for port in &mut graph.layerless_nodes[node].ports {
                        port.node = node;
                    }
                } else if graph
                    .reorder_node_ports_with_remap(node, port_order.iter().copied(), flat_remap)
                    .is_none()
                {
                    return false;
                }
                if set_port_constraints
                    && !graph.layerless_nodes[node]
                        .port_constraints
                        .is_order_fixed()
                {
                    graph.layerless_nodes[node].port_constraints = PortConstraints::FixedOrder;
                }
            }
        }

        true
    }
}

#[derive(Default)]
struct SweepPortLookup {
    reverse: Vec<usize>,
    order: Vec<usize>,
}

impl SweepPortLookup {
    fn order(&mut self, ports: &[LPort], keys: &[PortOrderKey]) -> Option<&[usize]> {
        if ports.len() != keys.len() {
            return None;
        }
        self.order.clear();
        if ports.is_empty() {
            return Some(&self.order);
        }
        let use_fallback_ids = keys
            .iter()
            .any(|key| matches!(key, PortOrderKey::FallbackId(_)));
        if !use_fallback_ids && let Some(base) = self.index_dense_ids(ports) {
            for key in keys {
                let PortOrderKey::CrossingId(id) = key else {
                    unreachable!()
                };
                let position = self.reverse.get_mut(id.checked_sub(base)?)?;
                if *position == usize::MAX {
                    return None;
                }
                self.order.push(std::mem::replace(position, usize::MAX));
            }
        } else {
            match_port_order_ids(ports, keys, use_fallback_ids, &mut self.order)?;
        }
        Some(&self.order)
    }

    fn index_dense_ids(&mut self, ports: &[LPort]) -> Option<usize> {
        let (first, last) = ports
            .iter()
            .try_fold((usize::MAX, 0), |(first, last), port| {
                let id = port.crossing_minimization_id?;
                Some((first.min(id), last.max(id)))
            })?;
        if last - first != ports.len() - 1 {
            return None;
        }
        self.reverse.clear();
        self.reverse.resize(ports.len(), usize::MAX);
        for (index, port) in ports.iter().enumerate() {
            let position = &mut self.reverse[port.crossing_minimization_id? - first];
            if *position != usize::MAX {
                return None;
            }
            *position = index;
        }
        Some(first)
    }
}

fn match_port_order_ids(
    ports: &[LPort],
    keys: &[PortOrderKey],
    use_fallback_ids: bool,
    order: &mut Vec<usize>,
) -> Option<()> {
    let use_crossing_ids = !use_fallback_ids
        || keys
            .iter()
            .any(|key| matches!(key, PortOrderKey::CrossingId(_)));
    let mut by_crossing_id = HashMap::<usize, Vec<usize>>::new();
    let mut by_fallback_id = HashMap::<&str, Vec<usize>>::new();
    // Pop the smallest current index first, preserving the original first-unused match.
    // A port can appear in both namespaces; the shared bitmap makes mixed saved keys safe.
    for (index, port) in ports.iter().enumerate().rev() {
        if use_crossing_ids && let Some(id) = port.crossing_minimization_id {
            by_crossing_id.entry(id).or_default().push(index);
        }
        if use_fallback_ids {
            by_fallback_id
                .entry(port.id.as_str())
                .or_default()
                .push(index);
        }
    }
    let mut used = vec![false; ports.len()];
    for port_key in keys {
        let candidates = match port_key {
            PortOrderKey::CrossingId(id) => by_crossing_id.get_mut(id)?,
            PortOrderKey::FallbackId(id) => by_fallback_id.get_mut(id.as_str())?,
        };
        let index = loop {
            let index = candidates.pop()?;
            if !used[index] {
                break index;
            }
        };
        used[index] = true;
        order.push(index);
    }
    Some(())
}

fn port_order_lookup_work_units(
    graph: &LGraph,
    node: usize,
    keys: &[PortOrderKey],
) -> Result<usize, WorkError> {
    let ports = &graph.layerless_nodes[node].ports;
    // Two key-kind scans, index construction, saved-key lookup, and two namespaces'
    // enqueue/dequeue visits are all linear. Every queue entry is popped at most once.
    let mut work = checked_mul(ports.len(), 8)?;
    if keys
        .iter()
        .any(|key| matches!(key, PortOrderKey::FallbackId(_)))
    {
        // Numeric crossing IDs need no string hashing. Fallback keys additionally read
        // the current IDs once during indexing and the saved IDs once during lookup.
        work = checked_sum([
            work,
            checked_sum(ports.iter().map(|port| port.id.len()))?,
            checked_sum(keys.iter().filter_map(|key| match key {
                PortOrderKey::CrossingId(_) => None,
                PortOrderKey::FallbackId(id) => Some(id.len()),
            }))?,
        ])?;
    }
    Ok(work)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphInfoHolder {
    pub current_node_order: Vec<Vec<usize>>,
    pub currently_best_node_and_port_order: Option<SweepCopy>,
    pub best_node_and_port_order: Option<SweepCopy>,
}

impl GraphInfoHolder {
    pub fn new(graph: &LGraph) -> Self {
        Self {
            current_node_order: graph
                .layers
                .iter()
                .map(|layer| layer.nodes.clone())
                .collect(),
            currently_best_node_and_port_order: None,
            best_node_and_port_order: None,
        }
    }

    pub fn set_currently_best_node_and_port_order(&mut self, graph: &LGraph) {
        self.currently_best_node_and_port_order =
            Some(SweepCopy::new(graph, &self.current_node_order));
    }

    pub fn set_best_node_and_port_order(&mut self, copy: SweepCopy) {
        self.best_node_and_port_order = Some(copy);
    }

    pub fn get_best_sweep(&self) -> Option<&SweepCopy> {
        self.best_node_and_port_order
            .as_ref()
            .or(self.currently_best_node_and_port_order.as_ref())
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct SortableF64(f64);

impl Eq for SortableF64 {}

impl Ord for SortableF64 {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.total_cmp(&other.0)
    }
}

impl PartialOrd for SortableF64 {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

pub fn process_port_sides(graph: &mut LGraph) {
    let layerless_nodes = (0..graph.layerless_nodes.len()).collect::<Vec<_>>();
    for node in layerless_nodes {
        process_node_port_sides(graph, node);
    }

    let layered_nodes = graph
        .layers
        .iter()
        .flat_map(|layer| layer.nodes.iter().copied())
        .collect::<Vec<_>>();
    for node in layered_nodes {
        process_node_port_sides(graph, node);
    }
}

fn process_node_port_sides(graph: &mut LGraph, node: usize) {
    let side_fixed = graph.layerless_nodes[node].port_constraints.is_side_fixed();
    let port_count = graph.layerless_nodes[node].ports.len();

    for port in 0..port_count {
        if !side_fixed || graph.layerless_nodes[node].ports[port].side == PortSide::Undefined {
            set_port_side(graph, PortRef { node, port });
        }
    }

    if !side_fixed {
        graph.layerless_nodes[node].port_constraints = PortConstraints::FixedSide;
    }
}

pub fn set_port_side(graph: &mut LGraph, port: PortRef) {
    let port_data = &graph.layerless_nodes[port.node].ports[port.port];
    let side = if let Some(dummy) = port_data.port_dummy.as_ref() {
        external_port_dummy_side(graph, port.node, dummy)
    } else if port_data.net_flow() < 0 {
        PortSide::East
    } else {
        PortSide::West
    };
    if side != PortSide::Undefined {
        graph.layerless_nodes[port.node].ports[port.port].set_side(side);
    }
}

fn external_port_dummy_side(graph: &LGraph, port_node: usize, dummy: &GraphNodeRef) -> PortSide {
    if dummy.belongs_to(graph) {
        return graph
            .layerless_nodes
            .get(dummy.node)
            .map(|node| node.external_port_side)
            .unwrap_or(PortSide::Undefined);
    }

    graph
        .layerless_nodes
        .get(port_node)
        .and_then(|node| node.nested_graph.as_deref())
        .filter(|nested| dummy.belongs_to(nested))
        .and_then(|nested| nested.layerless_nodes.get(dummy.node))
        .map(|node| node.external_port_side)
        .unwrap_or(PortSide::Undefined)
}

#[cfg(test)]
pub fn sort_port_lists(graph: &mut LGraph) {
    sort_port_lists_with_work_control(graph, &mut crate::work::NoopWorkControl)
        .expect("unbounded test port sorting");
}

pub fn sort_port_lists_with_work_control(
    graph: &mut LGraph,
    work: &mut dyn WorkControl,
) -> Result<(), WorkError> {
    // The sorter reads ports by rank and edge reversal flags without consulting endpoints.
    // Install the admitted order and reconcile its references whenever the pass exits.
    let mut pass = PortOrderPass::for_sorter(graph);
    sort_port_lists_impl(pass.graph, work, &mut pass.context)
}

struct PortOrderPass<'a> {
    graph: &'a mut LGraph,
    context: PortOrderContext,
}

impl<'a> PortOrderPass<'a> {
    fn for_sorter(graph: &'a mut LGraph) -> Self {
        let mut pass = Self::new(graph, PortOrderDeferral::AllowDescendants);
        pass.context.sorter_storage = Some(PortListStorage::default());
        pass
    }

    fn new(graph: &'a mut LGraph, deferral: PortOrderDeferral) -> Self {
        Self {
            graph,
            context: PortOrderContext {
                census: None,
                pending: (!matches!(deferral, PortOrderDeferral::Immediate))
                    .then(PendingPortRemap::default),
                deferral,
                sorter_storage: None,
            },
        }
    }
}

impl Drop for PortOrderPass<'_> {
    fn drop(&mut self) {
        if let Some(storage) = self.context.sorter_storage.take() {
            storage.install(self.graph);
        }
        if let Some(pending) = self.context.pending.take() {
            pending.apply(self.graph);
        }
    }
}

fn sort_port_lists_impl(
    graph: &mut LGraph,
    work: &mut dyn WorkControl,
    reorder_context: &mut PortOrderContext,
) -> Result<(), WorkError> {
    let node_indices = graph
        .layers
        .iter()
        .flat_map(|layer| layer.nodes.iter().copied())
        .collect::<Vec<_>>();

    for node in node_indices {
        let constraints = graph.layerless_nodes[node].port_constraints;
        if constraints.is_order_fixed() {
            let mut order = (0..graph.layerless_nodes[node].ports.len()).collect::<Vec<_>>();
            order.sort_by(|left, right| {
                compare_combined_ports(
                    reorder_context.port_at_rank(graph, node, *left),
                    reorder_context.port_at_rank(graph, node, *right),
                    constraints,
                )
            });
            apply_port_order(graph, node, order, work, reorder_context)?;
        } else if constraints.is_side_fixed() {
            let keys = (0..graph.layerless_nodes[node].ports.len())
                .map(|port| {
                    (
                        port_side_order(reorder_context.port_at_rank(graph, node, port).side),
                        port,
                    )
                })
                .collect::<Vec<_>>();
            reorder_by_keys(graph, node, keys, work, reorder_context)?;
            reverse_west_and_south_side(graph, node, work, reorder_context)?;

            if graph.options.port_sorting_strategy == PortSortingStrategy::PortDegree {
                let keys = (0..graph.layerless_nodes[node].ports.len())
                    .map(|rank| {
                        let port = reorder_context.port_at_rank(graph, node, rank);
                        (port_degree_east_west_key(graph, port, rank), rank)
                    })
                    .collect::<Vec<_>>();
                reorder_by_keys(graph, node, keys, work, reorder_context)?;
            }
        }
    }
    Ok(())
}

pub fn sort_by_input_model(
    graph: &mut LGraph,
    work: &mut dyn WorkControl,
) -> Result<(), WorkError> {
    // The comparators project the ranks of local endpoints as they read them. Graphs with
    // attached children keep their immediate cross-domain origin repair schedule.
    let mut pass = PortOrderPass::new(graph, PortOrderDeferral::Flat);
    sort_by_input_model_impl(pass.graph, work, &mut pass.context)
}

fn sort_by_input_model_impl(
    graph: &mut LGraph,
    work: &mut dyn WorkControl,
    reorder_context: &mut PortOrderContext,
) -> Result<(), WorkError> {
    let mut layer_index = 0usize;
    while layer_index < graph.layers.len() {
        let previous_layer_index = if layer_index == 0 { 0 } else { layer_index - 1 };
        let previous_layer = graph.layers[previous_layer_index].nodes.clone();
        let layer_nodes = sorted_nodes_by_model_order(
            graph,
            &graph.layers[layer_index].nodes,
            &previous_layer,
            true,
            PortRanks(reorder_context.pending.as_ref()),
            work,
        )?;
        graph.layers[layer_index].nodes = layer_nodes.clone();
        let previous_layer = if layer_index == 0 {
            layer_nodes.clone()
        } else {
            previous_layer
        };

        let mut references = PortReferenceOrders::default();
        for node in layer_nodes {
            let constraints = graph.layerless_nodes[node].port_constraints;
            if constraints != PortConstraints::FixedOrder
                && constraints != PortConstraints::FixedPos
            {
                let target_orders = long_edge_target_node_preprocessing(graph, node, work)?;
                let port_order = sorted_ports_by_model_order(
                    graph,
                    node,
                    &previous_layer,
                    &target_orders,
                    PortRanks(reorder_context.pending.as_ref()),
                    &mut references,
                    work,
                )?;
                apply_port_order(graph, node, port_order, work, reorder_context)?;
            }
        }

        let node_order = sorted_nodes_by_model_order(
            graph,
            &graph.layers[layer_index].nodes,
            &previous_layer,
            false,
            PortRanks(reorder_context.pending.as_ref()),
            work,
        )?;
        graph.layers[layer_index].nodes = node_order;
        layer_index += 1;
    }
    Ok(())
}

#[derive(Default)]
struct PortOrderContext {
    census: Option<ReorderNodePortsWorkContext>,
    pending: Option<PendingPortRemap>,
    deferral: PortOrderDeferral,
    sorter_storage: Option<PortListStorage>,
}

impl PortOrderContext {
    fn port_at_rank<'a>(&self, graph: &'a LGraph, node: usize, rank: usize) -> &'a LPort {
        let id = self
            .sorter_storage
            .as_ref()
            .map_or(rank, |storage| storage.port_id_at_rank(node, rank));
        &graph.layerless_nodes[node].ports[id]
    }
}

/// Read current order from a local endpoint. The port records are already in rank order,
/// but references can still carry the identity assigned before the deferred permutations.
#[derive(Clone, Copy, Default)]
struct PortRanks<'a>(Option<&'a PendingPortRemap>);

impl PortRanks<'_> {
    fn rank(self, reference: PortRef) -> usize {
        self.0
            .map_or(reference.port, |pending| pending.current_rank(reference))
    }
}

fn apply_port_order(
    graph: &mut LGraph,
    node: usize,
    order: Vec<usize>,
    work: &mut dyn WorkControl,
    context: &mut PortOrderContext,
) -> Result<(), WorkError> {
    work.check(0)?;
    let ports = &mut graph.layerless_nodes[node].ports;
    let identity = order.iter().copied().eq(0..ports.len());
    if identity && context.sorter_storage.is_some() {
        for port in ports {
            port.node = node;
        }
        return Ok(());
    }

    let mut check_edge_slots = false;
    if !identity {
        if context.census.is_none() {
            let (census, can_defer) =
                ReorderNodePortsWorkContext::new_with_work_control(graph, work, context.deferral)?;
            context.census = Some(census);
            check_edge_slots = can_defer;
            if !can_defer {
                context.pending = None;
            }
        }
        let census = context.census.as_ref().expect("prepared reference context");
        let units = match (&context.pending, check_edge_slots) {
            (Some(pending), false) => pending.reorder_work(node, census)?,
            _ => census.reference_work(node)?,
        };
        work.check(units)?;
        work.charge(units)?;
    }
    if check_edge_slots {
        // The first permutation repairs references before any later callback can run. Malformed
        // slots in other owners keep the entire pass on the immediate path without raising an
        // error ahead of the owner whose permutation would have indexed them.
        if !graph.reorder_first_port_list(node, order) {
            context.pending = None;
        }
    } else if let Some(pending) = &mut context.pending {
        if let Some(storage) = &mut context.sorter_storage {
            storage.stage_order(graph, pending, node, order);
        } else {
            pending.reorder(graph, node, order);
        }
    } else {
        graph.reorder_node_ports(node, order);
    }
    Ok(())
}

fn reorder_by_keys<K: Ord>(
    graph: &mut LGraph,
    node: usize,
    mut keys: Vec<(K, usize)>,
    work: &mut dyn WorkControl,
    context: &mut PortOrderContext,
) -> Result<(), WorkError> {
    keys.sort_by(|left, right| left.0.cmp(&right.0));
    apply_port_order(
        graph,
        node,
        keys.into_iter().map(|(_, port)| port).collect(),
        work,
        context,
    )
}

fn compare_combined_ports(
    first_port: &LPort,
    second_port: &LPort,
    constraints: PortConstraints,
) -> Ordering {
    let side_order = port_side_order(first_port.side).cmp(&port_side_order(second_port.side));
    if side_order != Ordering::Equal || !constraints.is_order_fixed() {
        return side_order;
    }

    if constraints == PortConstraints::FixedOrder
        && let (Some(first_index), Some(second_index)) =
            (first_port.port_index, second_port.port_index)
    {
        let index_order = first_index.cmp(&second_index);
        if index_order != Ordering::Equal {
            return index_order;
        }
    }

    compare_fixed_pos(first_port.side, first_port.position, second_port.position)
}

fn compare_fixed_pos(
    side: PortSide,
    first: crate::graph::LPoint,
    second: crate::graph::LPoint,
) -> Ordering {
    match side {
        PortSide::North => SortableF64(first.x).cmp(&SortableF64(second.x)),
        PortSide::East => SortableF64(first.y).cmp(&SortableF64(second.y)),
        PortSide::South => SortableF64(second.x).cmp(&SortableF64(first.x)),
        PortSide::West => SortableF64(second.y).cmp(&SortableF64(first.y)),
        PortSide::Undefined => Ordering::Equal,
    }
}

fn reverse_west_and_south_side(
    graph: &mut LGraph,
    node: usize,
    work: &mut dyn WorkControl,
    context: &mut PortOrderContext,
) -> Result<(), WorkError> {
    reverse_side_range(graph, node, PortSide::South, work, context)?;
    reverse_side_range(graph, node, PortSide::West, work, context)
}

fn reverse_side_range(
    graph: &mut LGraph,
    node: usize,
    side: PortSide,
    work: &mut dyn WorkControl,
    context: &mut PortOrderContext,
) -> Result<(), WorkError> {
    let port_count = graph.layerless_nodes[node].ports.len();
    if port_count == 0 {
        return Ok(());
    }

    // Match PortListSorter.java:105-143 at ELK 62d5909f and elkjs 0.9.3.
    // The published provider caps high at len - 1 and rereads low while advancing
    // high. South can temporarily include west ports; the subsequent west pass
    // must inspect the reordered list. A conventional side range changes routes.
    let lower_bound = port_side_order(side);
    let upper_bound = lower_bound + 1;
    let side_at_rank = |rank| port_side_order(context.port_at_rank(graph, node, rank).side);
    let mut current_side = side_at_rank(0);
    let mut low = 0;
    while low < port_count - 1 && current_side < lower_bound {
        low += 1;
        current_side = side_at_rank(low);
    }
    let mut high = low;
    while high < port_count - 1 && current_side < upper_bound {
        high += 1;
        current_side = side_at_rank(low);
    }
    if high <= low + 2 {
        return Ok(());
    }

    let mut order = (0..port_count).collect::<Vec<_>>();
    order[low..high].reverse();
    apply_port_order(graph, node, order, work, context)
}

fn port_degree_east_west_key(graph: &LGraph, port: &LPort, rank: usize) -> (u8, i64, usize) {
    let real_degree = |edges: &[usize]| {
        edges
            .iter()
            .filter(|edge| !graph.edges[**edge].reversed)
            .count() as i64
    };
    let degree_key = match port.side {
        PortSide::East => -real_degree(&port.outgoing_edges),
        PortSide::West => real_degree(&port.incoming_edges),
        _ => 0,
    };
    (port_side_order(port.side), degree_key, rank)
}

fn port_side_order(side: PortSide) -> u8 {
    match side {
        PortSide::Undefined => 0,
        PortSide::North => 1,
        PortSide::East => 2,
        PortSide::South => 3,
        PortSide::West => 4,
    }
}

// elkjs 0.9.3's GWT Arrays sort uses insertion sort below seven elements, then
// alternating merge buffers. Model-order comparators cache relations, including a
// fallback that returns Less for an unseen pair in either direction. Preserve the
// exact comparison schedule for both node and port sorting; Rust's sort_by is not
// interchangeable here. Source: elk-worker.js insertionSort/mergeSort_0/merge_1.
fn sort_model_order(
    order: &mut [usize],
    mut compare: impl FnMut(usize, usize) -> Result<Ordering, WorkError>,
) -> Result<(), WorkError> {
    fn merge_sort(
        source: &mut [usize],
        destination: &mut [usize],
        compare: &mut impl FnMut(usize, usize) -> Result<Ordering, WorkError>,
    ) -> Result<(), WorkError> {
        if destination.len() < 7 {
            for index in 1..destination.len() {
                let mut current = index;
                while current > 0
                    && compare(destination[current - 1], destination[current])? == Ordering::Greater
                {
                    destination.swap(current - 1, current);
                    current -= 1;
                }
            }
            return Ok(());
        }

        let middle = destination.len() / 2;
        let (source_left, source_right) = source.split_at_mut(middle);
        let (destination_left, destination_right) = destination.split_at_mut(middle);
        merge_sort(destination_left, source_left, compare)?;
        merge_sort(destination_right, source_right, compare)?;
        if compare(source[middle - 1], source[middle])? != Ordering::Greater {
            destination.copy_from_slice(source);
            return Ok(());
        }

        let mut left = 0;
        let mut right = middle;
        for item in destination {
            if right >= source.len()
                || (left < middle && compare(source[left], source[right])? != Ordering::Greater)
            {
                *item = source[left];
                left += 1;
            } else {
                *item = source[right];
                right += 1;
            }
        }
        Ok(())
    }

    let mut source = order.to_vec();
    merge_sort(&mut source, order, &mut compare)
}

fn sorted_ports_by_model_order(
    graph: &LGraph,
    node: usize,
    previous_layer: &[usize],
    target_node_model_order: &HashMap<usize, usize>,
    port_ranks: PortRanks<'_>,
    references: &mut PortReferenceOrders,
    work: &mut dyn WorkControl,
) -> Result<Vec<usize>, WorkError> {
    if let Some(keys) = try_scalar_port_keys(
        graph,
        node,
        previous_layer,
        target_node_model_order,
        port_ranks,
        references,
        work,
    )? {
        return sorted_scalar_model_order_ports(&keys, work);
    }
    sorted_ports_with_relation_state(
        graph,
        node,
        previous_layer,
        target_node_model_order,
        port_ranks,
        references,
        work,
    )
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct ScalarPortKey {
    side_order: u8,
    /// Outgoing-only ports (0) always sort strictly before incoming-only ports (1) on the same side.
    role: u8,
    primary: usize,
    secondary: usize,
}

fn try_scalar_port_keys(
    graph: &LGraph,
    node: usize,
    previous_layer: &[usize],
    target_node_model_order: &HashMap<usize, usize>,
    port_ranks: PortRanks<'_>,
    references: &mut PortReferenceOrders,
    work: &mut dyn WorkControl,
) -> Result<Option<Vec<ScalarPortKey>>, WorkError> {
    let ports = &graph.layerless_nodes[node].ports;
    // Small port lists finish in a handful of relation comparisons with negligible overhead.
    if ports.len() < 4 {
        return Ok(None);
    }
    let strategy = graph.options.consider_model_order_strategy;
    let port_model_order = graph.options.consider_model_order_port_model_order;
    let node_layer = graph.layerless_nodes[node].layer_index;

    // Pass 1: validate cheap per-port invariants before scanning `previous_layer` or allocating
    // keys. Every port must be strictly incoming-only or outgoing-only, and outgoing ordering
    // mode must be uniform per side so pairwise comparisons never depend on transitive ties.
    let mut out_pmo_mode: [u8; 5] = [0; 5]; // bit 0 = saw Some(model_order), bit 1 = saw None
    let mut incoming_per_side = [0usize; 5];
    let mut seen_out_targets: Option<HashSet<(u8, usize)>> = None;
    work.check(ports.len())?;
    work.charge(ports.len())?;
    for port in ports {
        let has_in = !port.incoming_edges.is_empty();
        let has_out = !port.outgoing_edges.is_empty();
        if has_in == has_out {
            return Ok(None);
        }
        let side_idx = port_side_order(port.side) as usize;
        if has_in {
            incoming_per_side[side_idx] += 1;
            let source_node = graph.edges[port.incoming_edges[0]].source.node;
            let source = &graph.layerless_nodes[source_node];
            if source.kind == LNodeKind::LongEdge && source.layer_index == node_layer {
                return Ok(None);
            }
        } else {
            let target = port.long_edge_target_node;
            if strategy == OrderingStrategy::PreferNodes {
                let Some(target) = target else {
                    return Ok(None);
                };
                if graph.layerless_nodes[target].model_order.is_none() {
                    return Ok(None);
                }
            } else {
                if port_model_order {
                    let bit = if port.model_order.is_some() { 1 } else { 2 };
                    out_pmo_mode[side_idx] |= bit;
                    if out_pmo_mode[side_idx] == 3 {
                        return Ok(None);
                    }
                }
                if (!port_model_order || port.model_order.is_none())
                    && let Some(target) = target
                {
                    let seen = seen_out_targets.get_or_insert_with(HashSet::new);
                    if !seen.insert((side_idx as u8, target)) {
                        return Ok(None);
                    }
                }
            }
        }
    }

    // Pass 2: materialize oriented scalar keys and verify strict uniqueness across all ports.
    work.check(ports.len())?;
    work.charge(ports.len())?;
    let mut keys = Vec::with_capacity(ports.len());
    let mut seen_keys = HashSet::with_capacity(ports.len());
    for port in ports {
        let side = port.side;
        let side_order = port_side_order(side);
        let key = if !port.incoming_edges.is_empty() && incoming_per_side[side_order as usize] == 1
        {
            ScalarPortKey {
                side_order,
                role: 1,
                primary: 0,
                secondary: 0,
            }
        } else if !port.incoming_edges.is_empty() {
            let source = graph.edges[port.incoming_edges[0]].source;
            let Some(prev_pos) =
                references
                    .previous
                    .position_of(previous_layer, source.node, work)?
            else {
                return Ok(None);
            };
            let src_rank = port_ranks.rank(source);
            let reverse = matches!(side, PortSide::West | PortSide::North | PortSide::South);
            let (primary, secondary) = if reverse {
                (usize::MAX - prev_pos, usize::MAX - src_rank)
            } else {
                (prev_pos, src_rank)
            };
            ScalarPortKey {
                side_order,
                role: 1,
                primary,
                secondary,
            }
        } else {
            let reverse = matches!(side, PortSide::West | PortSide::South);
            let target = port.long_edge_target_node;
            let raw_order = if strategy == OrderingStrategy::PreferNodes {
                let target = target.expect("validated PreferNodes target above");
                graph.layerless_nodes[target]
                    .model_order
                    .expect("validated PreferNodes target model_order above")
            } else if port_model_order && let Some(order) = port.model_order {
                order
            } else {
                let edge_order = port
                    .outgoing_edges
                    .first()
                    .and_then(|edge| graph.edges[*edge].model_order)
                    .unwrap_or(0);
                target
                    .and_then(|target| target_node_model_order.get(&target).copied())
                    .unwrap_or(edge_order)
            };
            let primary = if reverse {
                usize::MAX - raw_order
            } else {
                raw_order
            };
            ScalarPortKey {
                side_order,
                role: 0,
                primary,
                secondary: 0,
            }
        };
        if !seen_keys.insert(key) {
            return Ok(None);
        }
        keys.push(key);
    }

    Ok(Some(keys))
}

fn sorted_scalar_model_order_ports(
    keys: &[ScalarPortKey],
    work: &mut dyn WorkControl,
) -> Result<Vec<usize>, WorkError> {
    // Every pair of distinct ports has a strictly unequal key, so `ModelOrderPortComparator`
    // induces the exact same strict total order without transitive closure state.
    let transfers = checked_mul(keys.len(), checked_add(2, ceil_log2(keys.len()))?)?;
    work.check(transfers)?;
    work.charge(transfers)?;
    let mut order = (0..keys.len()).collect::<Vec<_>>();
    sort_model_order(&mut order, |left, right| {
        const COMPARISON_WORK: usize = 5;
        work.check(COMPARISON_WORK)?;
        work.charge(COMPARISON_WORK)?;
        Ok(keys[left].cmp(&keys[right]))
    })?;
    Ok(order)
}

fn sorted_ports_with_relation_state(
    graph: &LGraph,
    node: usize,
    previous_layer: &[usize],
    target_node_model_order: &HashMap<usize, usize>,
    port_ranks: PortRanks<'_>,
    references: &mut PortReferenceOrders,
    work: &mut dyn WorkControl,
) -> Result<Vec<usize>, WorkError> {
    let mut order = (0..graph.layerless_nodes[node].ports.len()).collect::<Vec<_>>();
    // ELK's comparator records transitive relations while it compares, including equal-order
    // cases. Keep one comparator for this stable sort: key sorting, unstable sorting, or rebuilding
    // the comparator per comparison changes observable Mermaid ordering.
    let mut comparator = ModelOrderPortComparator::new(
        graph,
        node,
        previous_layer,
        graph.options.consider_model_order_strategy,
        target_node_model_order,
        graph.options.consider_model_order_port_model_order,
    );
    comparator.port_ranks = port_ranks;
    sort_model_order(&mut order, |left, right| {
        comparator.compare_with_work(left, right, references, work)
    })?;
    Ok(order)
}

fn sorted_nodes_by_model_order(
    graph: &LGraph,
    nodes: &[usize],
    previous_layer: &[usize],
    before_ports: bool,
    port_ranks: PortRanks<'_>,
    work: &mut dyn WorkControl,
) -> Result<Vec<usize>, WorkError> {
    let scalar_order = nodes.len() > 1
        && matches!(
            graph.options.consider_model_order_strategy,
            OrderingStrategy::NodesAndEdges | OrderingStrategy::PreferNodes
        )
        && {
            let mut seen = HashSet::with_capacity(nodes.len());
            nodes
                .iter()
                .all(|&node| graph.layerless_nodes[node].model_order.is_some() && seen.insert(node))
        };
    if scalar_order {
        return sorted_scalar_model_order_nodes(graph, nodes, work);
    }
    sorted_nodes_with_relation_state(graph, nodes, previous_layer, before_ports, port_ranks, work)
}

fn sorted_scalar_model_order_nodes(
    graph: &LGraph,
    nodes: &[usize],
    work: &mut dyn WorkControl,
) -> Result<Vec<usize>, WorkError> {
    // Every comparison uses the same signed model-order key. Stable ties give the same
    // order as the relation-based insertion pass, independent of its comparison schedule.
    let key = |node: usize| {
        graph.layerless_nodes[node]
            .model_order
            .expect("scalar model order was checked before sorting") as i64
    };
    // Admit both index buffers and at most one full-width transfer per merge level.
    let transfers = checked_mul(nodes.len(), checked_add(2, ceil_log2(nodes.len()))?)?;
    work.check(transfers)?;
    work.charge(transfers)?;
    let mut order = nodes.to_vec();
    sort_model_order(&mut order, |left, right| {
        // Two key reads, a comparison and up to two writes in insertion-sort runs.
        const COMPARISON_WORK: usize = 5;
        work.check(COMPARISON_WORK)?;
        work.charge(COMPARISON_WORK)?;
        Ok(key(left).cmp(&key(right)))
    })?;
    Ok(order)
}

fn sorted_nodes_with_relation_state(
    graph: &LGraph,
    nodes: &[usize],
    previous_layer: &[usize],
    before_ports: bool,
    port_ranks: PortRanks<'_>,
    work: &mut dyn WorkControl,
) -> Result<Vec<usize>, WorkError> {
    let mut order = nodes.to_vec();
    // See sorted_ports_by_model_order: comparison order and shared comparator state are semantic.
    let mut comparator = ModelOrderNodeComparator::new(
        graph,
        previous_layer,
        graph.options.consider_model_order_strategy,
    );
    comparator.before_ports = before_ports;
    comparator.port_ranks = port_ranks;
    for index in 1..order.len() {
        let node = order[index];
        let mut cursor = index;
        while cursor > 0
            && comparator.compare_with_work(order[cursor - 1], node, work)? == Ordering::Greater
        {
            order[cursor] = order[cursor - 1];
            cursor -= 1;
        }
        order[cursor] = node;
    }
    Ok(order)
}

pub fn long_edge_target_node_preprocessing(
    graph: &mut LGraph,
    node: usize,
    work: &mut dyn WorkControl,
) -> Result<HashMap<usize, usize>, WorkError> {
    let mut target_node_model_order: HashMap<usize, usize> = HashMap::new();

    for port in &mut graph.layerless_nodes[node].ports {
        port.long_edge_target_node = None;
    }

    for port in 0..graph.layerless_nodes[node].ports.len() {
        if graph.layerless_nodes[node].ports[port]
            .outgoing_edges
            .is_empty()
        {
            continue;
        }

        let Some(target_node) = target_node(graph, PortRef { node, port }, work)? else {
            continue;
        };
        graph.layerless_nodes[node].ports[port].long_edge_target_node = Some(target_node);
        let edge_index = graph.layerless_nodes[node].ports[port].outgoing_edges[0];
        let edge = &graph.edges[edge_index];
        if !edge.reversed {
            let edge_order = edge.model_order.unwrap_or(0);
            target_node_model_order
                .entry(target_node)
                .and_modify(|order| *order = (*order).min(edge_order))
                .or_insert(edge_order);
        }
    }

    Ok(target_node_model_order)
}

struct ScoringPortTargets {
    nodes: Vec<Option<usize>>,
    model_order: HashMap<usize, usize>,
}

fn scoring_long_edge_target_node_orders(
    graph: &LGraph,
    node: usize,
    work: &mut dyn WorkControl,
) -> Result<ScoringPortTargets, WorkError> {
    let mut target_nodes = Vec::with_capacity(graph.layerless_nodes[node].ports.len());
    let mut target_node_model_order: HashMap<usize, usize> = HashMap::new();
    for (port_index, port) in graph.layerless_nodes[node].ports.iter().enumerate() {
        let Some(edge_index) = port.outgoing_edges.first().copied() else {
            target_nodes.push(None);
            continue;
        };
        let target = match port.long_edge_target_node {
            Some(target) => Some(target),
            None => target_node(
                graph,
                PortRef {
                    node,
                    port: port_index,
                },
                work,
            )?,
        };
        target_nodes.push(target);
        let Some(target_node) = target else {
            continue;
        };
        let edge = &graph.edges[edge_index];
        if !edge.reversed {
            let edge_order = edge.model_order.unwrap_or(0);
            target_node_model_order
                .entry(target_node)
                .and_modify(|order| *order = (*order).min(edge_order))
                .or_insert(edge_order);
        }
    }
    Ok(ScoringPortTargets {
        nodes: target_nodes,
        model_order: target_node_model_order,
    })
}

pub fn target_node(
    graph: &LGraph,
    port: PortRef,
    work: &mut dyn WorkControl,
) -> Result<Option<usize>, WorkError> {
    let Some(mut edge) = graph
        .layerless_nodes
        .get(port.node)
        .and_then(|node| node.ports.get(port.port))
        .and_then(|port| port.outgoing_edges.first())
        .copied()
    else {
        return Ok(None);
    };
    let mut remaining_hops = graph.edges.len().saturating_add(1);
    while remaining_hops > 0 {
        work.check(1)?;
        work.charge(1)?;
        remaining_hops -= 1;
        let Some(edge_data) = graph.edges.get(edge) else {
            return Ok(None);
        };
        let node = edge_data.target.node;
        if let Some(target) = graph.layerless_nodes[node]
            .long_edge_target
            .map(|port_ref| port_ref.node)
        {
            return Ok(Some(target));
        }
        if graph.layerless_nodes[node].kind == LNodeKind::Normal {
            return Ok(Some(node));
        }
        let mut next_edge = None;
        for port in &graph.layerless_nodes[node].ports {
            work.check(1)?;
            work.charge(1)?;
            if let Some(next) = port.outgoing_edges.first().copied() {
                next_edge = Some(next);
                break;
            }
        }
        match next_edge {
            Some(next) => edge = next,
            None => return Ok(None),
        }
    }
    Ok(None)
}

pub(super) fn count_model_order_node_changes(
    graph: &LGraph,
    layers: &[Vec<usize>],
    strategy: OrderingStrategy,
    work: &mut dyn WorkControl,
) -> Result<usize, WorkError> {
    let mut previous_layer_index = None;
    let mut wrong_model_order = 0usize;
    for layer in layers {
        work.check(0)?;
        let previous_layer = previous_layer_index
            .and_then(|index| layers.get(index))
            .unwrap_or(&layers[0]);
        let mut comparator = ModelOrderNodeComparator::new(graph, previous_layer, strategy);
        comparator.long_edge_strategy = crate::options::LongEdgeOrderingStrategy::Equal;
        let ordered_nodes = layer
            .iter()
            .copied()
            .filter(|&node| graph.layerless_nodes[node].model_order.is_some())
            .collect::<Vec<_>>();
        for i in 0..ordered_nodes.len() {
            for j in (i + 1)..ordered_nodes.len() {
                if comparator.compare_with_work(ordered_nodes[i], ordered_nodes[j], work)?
                    == Ordering::Greater
                {
                    wrong_model_order += 1;
                }
            }
        }
        previous_layer_index = Some(previous_layer_index.map_or(0, |index| index + 1));
    }
    Ok(wrong_model_order)
}

pub(super) fn count_model_order_port_changes(
    graph: &LGraph,
    layers: &[Vec<usize>],
    work: &mut dyn WorkControl,
) -> Result<usize, WorkError> {
    let mut wrong_model_order = 0usize;
    let mut references = PortReferenceOrders::default();
    for (layer_index, layer) in layers.iter().enumerate() {
        work.check(0)?;
        let previous_layer = &layers[layer_index.saturating_sub(1)];
        if layer_index > 1 {
            references.previous = LayerPositionIndex::default();
        }
        for node in layer {
            work.check(0)?;
            if graph.layerless_nodes[*node].ports.len() < 2 {
                continue;
            }
            let targets = scoring_long_edge_target_node_orders(graph, *node, work)?;
            let mut comparator = ModelOrderPortComparator::new(
                graph,
                *node,
                previous_layer,
                graph.options.consider_model_order_strategy,
                &targets.model_order,
                graph.options.consider_model_order_port_model_order,
            );
            comparator.target_nodes = Some(&targets.nodes);
            for i in 0..graph.layerless_nodes[*node].ports.len() {
                for j in (i + 1)..graph.layerless_nodes[*node].ports.len() {
                    if comparator.compare_with_work(i, j, &mut references, work)?
                        == Ordering::Greater
                    {
                        wrong_model_order += 1;
                    }
                }
            }
        }
    }
    Ok(wrong_model_order)
}

struct ModelOrderNodeComparator<'a> {
    graph: &'a LGraph,
    previous_layer: &'a [usize],
    ordering_strategy: OrderingStrategy,
    before_ports: bool,
    port_ranks: PortRanks<'a>,
    long_edge_strategy: crate::options::LongEdgeOrderingStrategy,
    relations: ModelOrderRelations,
    port_references: PortReferenceOrders,
}

fn admit_node_comparison(
    graph: &LGraph,
    previous_layer: &[usize],
    first: usize,
    second: usize,
    work: &mut dyn WorkControl,
) -> Result<(), WorkError> {
    let units = checked_sum([
        previous_layer.len(),
        graph.layerless_nodes[first].ports.len(),
        graph.layerless_nodes[second].ports.len(),
        first_previous_layer_source_port(graph, first)
            .map_or(0, |port| graph.layerless_nodes[port.node].ports.len()),
        first_incoming_source_port(graph, first)
            .map_or(0, |port| graph.layerless_nodes[port.node].ports.len()),
        first_incoming_source_port(graph, second)
            .map_or(0, |port| graph.layerless_nodes[port.node].ports.len()),
        1,
    ])?;
    work.check(units)?;
    work.charge(units)
}

impl<'a> ModelOrderNodeComparator<'a> {
    fn new(
        graph: &'a LGraph,
        previous_layer: &'a [usize],
        ordering_strategy: OrderingStrategy,
    ) -> Self {
        Self {
            graph,
            previous_layer,
            ordering_strategy,
            before_ports: false,
            port_ranks: PortRanks::default(),
            long_edge_strategy: graph.options.consider_model_order_long_edge_strategy,
            relations: ModelOrderRelations::default(),
            port_references: PortReferenceOrders::default(),
        }
    }

    fn compare_with_work(
        &mut self,
        mut n1: usize,
        mut n2: usize,
        work: &mut dyn WorkControl,
    ) -> Result<Ordering, WorkError> {
        let mut pending = Vec::new();
        let result = loop {
            admit_node_comparison(self.graph, self.previous_layer, n1, n2, work)?;
            if n1 == n2 {
                break Ordering::Equal;
            }
            match self.compare_step(n1, n2, work)? {
                NodeComparison::Order(order) => break order,
                NodeComparison::References(first, second) => {
                    pending.push((n1, n2));
                    n1 = first;
                    n2 = second;
                }
            }
        };
        for (first, second) in pending.into_iter().rev() {
            if result == Ordering::Greater {
                self.update_bigger_smaller(first, second, work)?;
            } else if result == Ordering::Less {
                self.update_bigger_smaller(second, first, work)?;
            }
        }
        Ok(result)
    }

    fn compare_step(
        &mut self,
        n1: usize,
        n2: usize,
        work: &mut dyn WorkControl,
    ) -> Result<NodeComparison, WorkError> {
        if let Some(ordering) = self.relations.cached_ordering(n1, n2) {
            return Ok(NodeComparison::Order(ordering));
        }

        if self.ordering_strategy == OrderingStrategy::PreferEdges
            || self.graph.layerless_nodes[n1].model_order.is_none()
            || self.graph.layerless_nodes[n2].model_order.is_none()
        {
            let p1_source_port = first_previous_layer_source_port(self.graph, n1);
            let p2_source_port = first_previous_layer_source_port(self.graph, n2);

            if let (Some(p1), Some(p2)) = (p1_source_port, p2_source_port) {
                if p1.node == p2.node {
                    let first_rank = self.port_ranks.rank(p1);
                    let second_rank = self.port_ranks.rank(p2);
                    for port_index in 0..self.graph.layerless_nodes[p1.node].ports.len() {
                        if port_index == first_rank {
                            self.update_bigger_smaller(n2, n1, work)?;
                            return Ok(NodeComparison::Order(Ordering::Less));
                        }
                        if port_index == second_rank {
                            self.update_bigger_smaller(n1, n2, work)?;
                            return Ok(NodeComparison::Order(Ordering::Greater));
                        }
                    }
                }

                for previous_node in self.previous_layer {
                    if *previous_node == p1.node {
                        self.update_bigger_smaller(n2, n1, work)?;
                        return Ok(NodeComparison::Order(Ordering::Less));
                    }
                    if *previous_node == p2.node {
                        self.update_bigger_smaller(n1, n2, work)?;
                        return Ok(NodeComparison::Order(Ordering::Greater));
                    }
                }
            }

            if (p1_source_port.is_none() || p2_source_port.is_none())
                && let Some(result) = self.compare_helper_dummies(n1, n2, work)?
            {
                if let NodeComparison::Order(order) = result {
                    if order == Ordering::Greater {
                        self.update_bigger_smaller(n1, n2, work)?;
                    } else if order == Ordering::Less {
                        self.update_bigger_smaller(n2, n1, work)?;
                    }
                }
                return Ok(result);
            }
            if p1_source_port.is_some() != p2_source_port.is_some()
                && (self.graph.layerless_nodes[n1].model_order.is_none()
                    || self.graph.layerless_nodes[n2].model_order.is_none())
            {
                return Ok(NodeComparison::Order(self.compare_node_model_orders(
                    n1,
                    n2,
                    self.model_order_from_connected_edges(n1),
                    self.model_order_from_connected_edges(n2),
                    work,
                )?));
            }
        }

        let order = match (
            self.graph.layerless_nodes[n1].model_order,
            self.graph.layerless_nodes[n2].model_order,
        ) {
            (Some(first), Some(second)) => {
                self.compare_node_model_orders(n1, n2, first as i64, second as i64, work)?
            }
            _ => {
                self.update_bigger_smaller(n2, n1, work)?;
                Ordering::Less
            }
        };
        Ok(NodeComparison::Order(order))
    }

    fn compare_node_model_orders(
        &mut self,
        n1: usize,
        n2: usize,
        n1_order: i64,
        n2_order: i64,
        work: &mut dyn WorkControl,
    ) -> Result<Ordering, WorkError> {
        if n1_order > n2_order {
            self.update_bigger_smaller(n1, n2, work)?;
            Ok(Ordering::Greater)
        } else {
            self.update_bigger_smaller(n2, n1, work)?;
            Ok(Ordering::Less)
        }
    }

    fn model_order_from_connected_edges(&self, node: usize) -> i64 {
        for port in &self.graph.layerless_nodes[node].ports {
            if let Some(edge) = port.incoming_edges.first() {
                return self.graph.edges[*edge].model_order.unwrap_or(0) as i64;
            }
        }
        self.long_edge_strategy.return_value()
    }

    fn compare_helper_dummies(
        &mut self,
        first: usize,
        second: usize,
        work: &mut dyn WorkControl,
    ) -> Result<Option<NodeComparison>, WorkError> {
        let first_dummy = self.graph.layerless_nodes[first].kind == LNodeKind::LongEdge;
        let second_dummy = self.graph.layerless_nodes[second].kind == LNodeKind::LongEdge;
        let endpoints = |node| {
            Some((
                first_incoming_source_port(self.graph, node)?,
                first_outgoing_target_port(self.graph, node)?,
            ))
        };
        if first_dummy && self.graph.layerless_nodes[second].kind == LNodeKind::Normal {
            let Some((source, target)) = endpoints(first) else {
                return Ok(None);
            };
            let layer = self.graph.layerless_nodes[first].layer_index;
            if self.graph.layerless_nodes[source.node].layer_index != layer
                && self.graph.layerless_nodes[target.node].layer_index != layer
            {
                return Ok(None);
            }
            return Ok(Some(if source.node == second || target.node == second {
                self.update_bigger_smaller(first, second, work)?;
                NodeComparison::Order(Ordering::Greater)
            } else {
                NodeComparison::References(source.node, second)
            }));
        }
        if self.graph.layerless_nodes[first].kind == LNodeKind::Normal && second_dummy {
            let Some((source, target)) = endpoints(second) else {
                return Ok(None);
            };
            let layer = self.graph.layerless_nodes[first].layer_index;
            if self.graph.layerless_nodes[source.node].layer_index != layer
                && self.graph.layerless_nodes[target.node].layer_index != layer
            {
                return Ok(None);
            }
            return Ok(Some(if source.node == first || target.node == first {
                self.update_bigger_smaller(second, first, work)?;
                NodeComparison::Order(Ordering::Less)
            } else {
                NodeComparison::References(first, source.node)
            }));
        }
        if first_dummy && second_dummy {
            let Some((first_source, first_target)) = endpoints(first) else {
                return Ok(None);
            };
            let Some((second_source, second_target)) = endpoints(second) else {
                return Ok(None);
            };
            let reference = |node: usize, source: PortRef, target: PortRef| {
                let layer = self.graph.layerless_nodes[node].layer_index;
                if self.graph.layerless_nodes[source.node].layer_index == layer {
                    (source.node, true, false)
                } else if self.graph.layerless_nodes[target.node].layer_index == layer {
                    (target.node, false, true)
                } else {
                    (node, false, false)
                }
            };
            let (first_reference, first_source_feedback, first_target_feedback) =
                reference(first, first_source, first_target);
            let (second_reference, second_source_feedback, second_target_feedback) =
                reference(second, second_source, second_target);
            if first_reference == second_reference {
                if self.before_ports {
                    let result = if first_source_feedback && second_source_feedback {
                        let orders = HashMap::new();
                        let mut comparator = ModelOrderPortComparator::new(
                            self.graph,
                            first_source.node,
                            self.previous_layer,
                            self.ordering_strategy,
                            &orders,
                            second_target_feedback,
                        );
                        comparator.port_ranks = self.port_ranks;
                        comparator.compare_with_work(
                            self.port_ranks.rank(first_source),
                            self.port_ranks.rank(second_source),
                            &mut self.port_references,
                            work,
                        )?
                    } else if first_source_feedback && second_target_feedback {
                        Ordering::Greater
                    } else if first_target_feedback && second_source_feedback {
                        Ordering::Less
                    } else {
                        return Ok(None);
                    };
                    if result == Ordering::Greater {
                        self.update_bigger_smaller(second, first, work)?;
                    } else {
                        self.update_bigger_smaller(first, second, work)?;
                    }
                    return Ok(Some(NodeComparison::Order(result)));
                }
                if first_source.node == first_reference
                    && (second_source.node != first_reference
                        || self.port_ranks.rank(first_source)
                            <= self.port_ranks.rank(second_source))
                {
                    self.update_bigger_smaller(second, first, work)?;
                    return Ok(Some(NodeComparison::Order(Ordering::Less)));
                }
                if second_source.node == first_reference {
                    self.update_bigger_smaller(first, second, work)?;
                    return Ok(Some(NodeComparison::Order(Ordering::Greater)));
                }
            }
            return Ok(Some(NodeComparison::References(
                first_reference,
                second_reference,
            )));
        }
        Ok(None)
    }

    fn update_bigger_smaller(
        &mut self,
        bigger: usize,
        smaller: usize,
        work: &mut dyn WorkControl,
    ) -> Result<(), WorkError> {
        let units = self.relations.update_work(bigger, smaller, work)?;
        work.check(units)?;
        work.charge(units)?;
        self.relations.update(bigger, smaller);
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum NodeComparison {
    Order(Ordering),
    References(usize, usize),
}

struct ModelOrderPortComparator<'a> {
    graph: &'a LGraph,
    node: usize,
    previous_layer: &'a [usize],
    strategy: OrderingStrategy,
    target_node_model_order: &'a HashMap<usize, usize>,
    target_nodes: Option<&'a [Option<usize>]>,
    port_model_order: bool,
    port_ranks: PortRanks<'a>,
    relations: ModelOrderRelations,
}

#[derive(Default)]
struct PortReferenceOrders {
    previous: LayerPositionIndex,
    same_layer: HashMap<usize, LayerPositionIndex>,
}

impl<'a> ModelOrderPortComparator<'a> {
    fn new(
        graph: &'a LGraph,
        node: usize,
        previous_layer: &'a [usize],
        strategy: OrderingStrategy,
        target_node_model_order: &'a HashMap<usize, usize>,
        port_model_order: bool,
    ) -> Self {
        Self {
            graph,
            node,
            previous_layer,
            strategy,
            target_node_model_order,
            target_nodes: None,
            port_model_order,
            port_ranks: PortRanks::default(),
            relations: ModelOrderRelations::default(),
        }
    }

    fn compare_with_work(
        &mut self,
        original_p1: usize,
        original_p2: usize,
        references: &mut PortReferenceOrders,
        work: &mut dyn WorkControl,
    ) -> Result<Ordering, WorkError> {
        let (units, cached) = self
            .relations
            .comparison_work(original_p1, original_p2, work)?;
        work.check(units)?;
        work.charge(units)?;
        let p1 = original_p1;
        let p2 = original_p2;
        let p1_side = self.graph.layerless_nodes[self.node].ports[p1].side;

        if let Some(ordering) = cached {
            return Ok(ordering);
        }

        if self.graph.layerless_nodes[self.node].ports[p1].side
            != self.graph.layerless_nodes[self.node].ports[p2].side
        {
            let result = port_side_order(self.graph.layerless_nodes[self.node].ports[p1].side).cmp(
                &port_side_order(self.graph.layerless_nodes[self.node].ports[p2].side),
            );
            if result == Ordering::Less {
                self.update_bigger_smaller(p2, p1);
            } else {
                self.update_bigger_smaller(p1, p2);
            }
            return Ok(result);
        }

        let mut reverse = false;
        if !self.graph.layerless_nodes[self.node].ports[p1]
            .incoming_edges
            .is_empty()
            && !self.graph.layerless_nodes[self.node].ports[p2]
                .incoming_edges
                .is_empty()
        {
            reverse = matches!(p1_side, PortSide::West | PortSide::North | PortSide::South);
            let p1_node = self.incoming_source_node(p1);
            let p2_node = self.incoming_source_node(p2);
            if p1_node == p2_node {
                let source1 = self.incoming_source_port(p1).unwrap();
                let source2 = self.incoming_source_port(p2).unwrap();
                let order = self
                    .port_ranks
                    .rank(source1)
                    .cmp(&self.port_ranks.rank(source2));
                return Ok(self.order_ports(p1, p2, order, reverse));
            }
            if let (Some(source1), Some(source2)) = (p1_node, p2_node) {
                let first = &self.graph.layerless_nodes[source1];
                let second = &self.graph.layerless_nodes[source2];
                if first.kind == LNodeKind::LongEdge
                    && second.kind == LNodeKind::LongEdge
                    && first.layer_index == second.layer_index
                    && first.layer_index == self.graph.layerless_nodes[self.node].layer_index
                    && let Some(layer_index) = first.layer_index
                    && let Some(layer) = self.graph.layers.get(layer_index)
                    && let Some(order) = references
                        .same_layer
                        .entry(layer_index)
                        .or_default()
                        .order(&layer.nodes, source1, source2, work)?
                {
                    if p1_side == PortSide::East {
                        reverse = !reverse;
                    }
                    return Ok(self.order_ports(p1, p2, order, reverse));
                }
                if let Some(order) =
                    references
                        .previous
                        .order(self.previous_layer, source1, source2, work)?
                {
                    return Ok(self.order_ports(p1, p2, order, reverse));
                }
            }
            if self.port_model_order {
                let order = self.check_port_model_order(p1, p2);
                if order != Ordering::Equal {
                    return Ok(self.order_ports(p1, p2, order, reverse));
                }
            }
        }

        if !self.graph.layerless_nodes[self.node].ports[p1]
            .outgoing_edges
            .is_empty()
            && !self.graph.layerless_nodes[self.node].ports[p2]
                .outgoing_edges
                .is_empty()
        {
            if matches!(p1_side, PortSide::West | PortSide::South) {
                reverse = !reverse;
            }
            let p1_target = self.target_node(p1);
            let p2_target = self.target_node(p2);

            if self.strategy == OrderingStrategy::PreferNodes
                && let (Some(p1_target), Some(p2_target)) = (p1_target, p2_target)
                && let (Some(p1_order), Some(p2_order)) = (
                    self.graph.layerless_nodes[p1_target].model_order,
                    self.graph.layerless_nodes[p2_target].model_order,
                )
            {
                return Ok(self.order_ports(p1, p2, p1_order.cmp(&p2_order), reverse));
            }

            if self.port_model_order {
                let result = self.check_port_model_order(p1, p2);
                if result != Ordering::Equal {
                    return Ok(self.order_ports(p1, p2, result, reverse));
                }
            }

            let mut p1_order = self.outgoing_edge_order(p1);
            let mut p2_order = self.outgoing_edge_order(p2);

            if p1_target.is_some() && p1_target == p2_target {
                return Ok(self.order_ports(p1, p2, p1_order.cmp(&p2_order), reverse));
            }

            if let Some(target) = p1_target
                && let Some(order) = self.target_node_model_order.get(&target)
            {
                p1_order = *order;
            }
            if let Some(target) = p2_target
                && let Some(order) = self.target_node_model_order.get(&target)
            {
                p2_order = *order;
            }
            return Ok(self.order_ports(p1, p2, p1_order.cmp(&p2_order), reverse));
        }

        let p1_incoming = !self.graph.layerless_nodes[self.node].ports[p1]
            .incoming_edges
            .is_empty();
        let p1_outgoing = !self.graph.layerless_nodes[self.node].ports[p1]
            .outgoing_edges
            .is_empty();
        let p2_incoming = !self.graph.layerless_nodes[self.node].ports[p2]
            .incoming_edges
            .is_empty();
        let p2_outgoing = !self.graph.layerless_nodes[self.node].ports[p2]
            .outgoing_edges
            .is_empty();

        Ok(if p1_incoming && p2_outgoing {
            let _ = self.order_ports(p1, p2, Ordering::Greater, reverse);
            Ordering::Greater
        } else if p1_outgoing && p2_incoming {
            let _ = self.order_ports(p1, p2, Ordering::Less, reverse);
            Ordering::Less
        } else if let (Some(p1_order), Some(p2_order)) = (
            self.graph.layerless_nodes[self.node].ports[p1].model_order,
            self.graph.layerless_nodes[self.node].ports[p2].model_order,
        ) {
            if matches!(p1_side, PortSide::West | PortSide::South) {
                reverse = !reverse;
            }
            self.order_ports(p1, p2, p1_order.cmp(&p2_order), reverse)
        } else {
            self.order_ports(p1, p2, Ordering::Less, reverse)
        })
    }

    fn target_node(&self, port: usize) -> Option<usize> {
        self.target_nodes.map_or_else(
            || self.graph.layerless_nodes[self.node].ports[port].long_edge_target_node,
            |targets| targets[port],
        )
    }

    fn check_port_model_order(&self, p1: usize, p2: usize) -> Ordering {
        match (
            self.graph.layerless_nodes[self.node].ports[p1].model_order,
            self.graph.layerless_nodes[self.node].ports[p2].model_order,
        ) {
            (Some(p1_order), Some(p2_order)) => p1_order.cmp(&p2_order),
            _ => Ordering::Equal,
        }
    }

    fn incoming_source_node(&self, port: usize) -> Option<usize> {
        self.incoming_source_port(port).map(|port| port.node)
    }

    fn incoming_source_port(&self, port: usize) -> Option<PortRef> {
        self.graph.layerless_nodes[self.node].ports[port]
            .incoming_edges
            .first()
            .map(|edge| self.graph.edges[*edge].source)
    }

    fn outgoing_edge_order(&self, port: usize) -> usize {
        self.graph.layerless_nodes[self.node].ports[port]
            .outgoing_edges
            .first()
            .and_then(|edge| self.graph.edges[*edge].model_order)
            .unwrap_or(0)
    }

    fn order_ports(&mut self, p1: usize, p2: usize, order: Ordering, reverse: bool) -> Ordering {
        let order = if order == Ordering::Greater {
            order
        } else {
            Ordering::Less
        };
        let result = if reverse { order.reverse() } else { order };
        if result == Ordering::Less {
            self.update_bigger_smaller(p2, p1);
        } else if result == Ordering::Greater {
            self.update_bigger_smaller(p1, p2);
        }
        result
    }

    fn update_bigger_smaller(&mut self, bigger: usize, smaller: usize) {
        self.relations.update(bigger, smaller);
    }
}

fn first_previous_layer_source_port(graph: &LGraph, node: usize) -> Option<PortRef> {
    for port in &graph.layerless_nodes[node].ports {
        if let Some(edge) = port.incoming_edges.first() {
            let source = graph.edges[*edge].source;
            if graph.layerless_nodes[source.node]
                .layer_index
                .and_then(|layer| layer.checked_add(1))
                == graph.layerless_nodes[node].layer_index
            {
                return Some(source);
            }
        }
    }
    None
}

fn first_incoming_source_port(graph: &LGraph, node: usize) -> Option<PortRef> {
    graph.layerless_nodes[node].ports.iter().find_map(|port| {
        port.incoming_edges
            .first()
            .map(|&edge| graph.edges[edge].source)
    })
}

#[derive(Default)]
struct LayerPositionIndex {
    positions: HashMap<usize, usize>,
    indexed_prefix: usize,
}

impl LayerPositionIndex {
    fn order(
        &mut self,
        layer: &[usize],
        first: usize,
        second: usize,
        work: &mut dyn WorkControl,
    ) -> Result<Option<Ordering>, WorkError> {
        if layer.is_empty() {
            return Ok(None);
        }
        work.check(2)?;
        work.charge(2)?;
        match (self.positions.get(&first), self.positions.get(&second)) {
            (Some(first), Some(second)) if first > second => return Ok(Some(Ordering::Greater)),
            (Some(_), _) => return Ok(Some(Ordering::Less)),
            (None, Some(_)) => return Ok(Some(Ordering::Greater)),
            (None, None) => {}
        }

        while let Some(&node) = layer.get(self.indexed_prefix) {
            work.check(1)?;
            work.charge(1)?;
            self.positions.entry(node).or_insert(self.indexed_prefix);
            self.indexed_prefix += 1;
            if node == first {
                return Ok(Some(Ordering::Less));
            }
            if node == second {
                return Ok(Some(Ordering::Greater));
            }
        }
        Ok(None)
    }

    fn position_of(
        &mut self,
        layer: &[usize],
        target: usize,
        work: &mut dyn WorkControl,
    ) -> Result<Option<usize>, WorkError> {
        if layer.is_empty() {
            return Ok(None);
        }
        work.check(1)?;
        work.charge(1)?;
        if let Some(&position) = self.positions.get(&target) {
            return Ok(Some(position));
        }
        while let Some(&node) = layer.get(self.indexed_prefix) {
            work.check(1)?;
            work.charge(1)?;
            let position = self.indexed_prefix;
            self.positions.entry(node).or_insert(position);
            self.indexed_prefix += 1;
            if node == target {
                return Ok(Some(position));
            }
        }
        Ok(None)
    }
}

fn first_outgoing_target_port(graph: &LGraph, node: usize) -> Option<PortRef> {
    graph.layerless_nodes[node].ports.iter().find_map(|port| {
        port.outgoing_edges
            .first()
            .map(|&edge| graph.edges[edge].target)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{LNode, LNodeKind, LPoint, LayeredEdge, PortType};
    use crate::importer::{ElkInputEdge, ElkInputGraph, ElkInputNode, import_graph};
    use crate::intermediate::split_long_edges;
    use crate::options::{ElkDirection, LayeredOptions};
    use crate::p2layers::layer_network_simplex;

    fn node(id: &str) -> ElkInputNode {
        ElkInputNode {
            id: id.to_string(),
            width: 80.0,
            height: 40.0,
            parent: None,
            direction: None,
            hierarchy_handling: None,
            layer_constraint: None,
            port_alignment: None,
            port_constraints: None,
            node_label_placement: crate::options::NodeLabelPlacement::Fixed,
            node_flexibility: crate::options::NodeFlexibility::None,
            ports_surrounding: None,
            nested_options: None,
            label: None,
        }
    }

    fn edge(id: &str, source: &str, target: &str) -> ElkInputEdge {
        ElkInputEdge {
            id: id.to_string(),
            source: source.to_string(),
            target: target.to_string(),
            labels: Vec::new(),
            minlen: 1,
            inside_self_loops_yo: false,
            model_order: None,
            priority_direction: 0,
            priority_shortness: 0,
            priority_straightness: 0,
        }
    }

    fn graph(nodes: Vec<ElkInputNode>, edges: Vec<ElkInputEdge>) -> LGraph {
        import_graph(&ElkInputGraph {
            id: "root".to_string(),
            options: LayeredOptions::mermaid_flowchart_defaults(ElkDirection::Down),
            nodes,
            edges,
        })
        .unwrap()
    }

    fn layered_edge(id: &str, source: PortRef, target: PortRef) -> LayeredEdge {
        LayeredEdge {
            id: id.to_string(),
            source,
            target,
            source_node_id: format!("node-{}", source.node),
            target_node_id: format!("node-{}", target.node),
            labels: Vec::new(),
            minlen: 1,
            reversed: false,
            bend_points: Vec::new(),
            model_order: None,
            priority_direction: 0,
            priority_shortness: 0,
            priority_straightness: 0,
            thickness: 0.0,
            original_opposite_port: None,
            compound_segment: None,
        }
    }

    #[test]
    fn crossing_port_ids_initialize_deep_hierarchy_on_a_small_stack() {
        use crate::graph::LPort;

        const GRAPH_COUNT: usize = 4_096;

        fn graph_with_ports() -> LGraph {
            let mut graph = LGraph::new("scope", LayeredOptions::default());
            for (index, (id, port_count)) in [("owner", 1), ("late", 1), ("early", 2)]
                .into_iter()
                .enumerate()
            {
                let mut node = LNode::new(id, 1.0, 1.0, None);
                for port_index in 0..port_count {
                    let mut port = LPort::new(format!("{id}:{port_index}"), index, PortType::Input);
                    port.crossing_minimization_id = Some(99);
                    node.ports.push(port);
                }
                graph.layerless_nodes.push(node);
            }
            graph.set_node_layer(2, 0);
            graph.set_node_layer(1, 1);
            graph
        }

        fn assert_port_ids(graph: &LGraph) {
            let nodes = &graph.layerless_nodes;
            assert_eq!(
                [
                    nodes[0].ports[0].crossing_minimization_id,
                    nodes[1].ports[0].crossing_minimization_id,
                    nodes[2].ports[0].crossing_minimization_id,
                    nodes[2].ports[1].crossing_minimization_id,
                ],
                [None, Some(2), Some(0), Some(1)],
            );
        }

        let mut root = graph_with_ports();
        for _ in 1..GRAPH_COUNT {
            let mut parent = graph_with_ports();
            parent.layerless_nodes[0].nested_graph = Some(Box::new(root));
            root = parent;
        }
        root.layerless_nodes[1].nested_graph = Some(Box::new(graph_with_ports()));

        let result = std::thread::scope(|scope| {
            std::thread::Builder::new()
                .stack_size(128 * 1024)
                .spawn_scoped(scope, || {
                    initialize_crossing_minimization_port_ids_hierarchy(&mut root);

                    let mut current = &root;
                    for _ in 1..GRAPH_COUNT {
                        assert_port_ids(current);
                        current = current.layerless_nodes[0].nested_graph.as_deref().unwrap();
                    }
                    assert_port_ids(current);
                    assert!(current.layerless_nodes[0].nested_graph.is_none());
                    let sibling = root.layerless_nodes[1].nested_graph.as_deref().unwrap();
                    assert_port_ids(sibling);
                })
                .map(|worker| worker.join())
        });
        LNode::drop_nested_graphs(&mut root.layerless_nodes);
        result
            .expect("the small-stack worker should start")
            .expect("crossing port IDs should be initialized on the small-stack worker");
    }

    #[test]
    fn model_order_sort_matches_pinned_worker_comparison_schedule() {
        // Extracted insertionSort/mergeSort_0/merge_1 from elkjs 0.9.3, including
        // the seven-element merge boundary and the already-ordered fast path.
        type SortCase = (
            &'static [usize],
            &'static [usize],
            &'static [(usize, usize)],
        );
        let cases: &[SortCase] = &[
            (&[], &[], &[]),
            (&[0], &[0], &[]),
            (&[2, 1, 0], &[0, 1, 2], &[(2, 1), (2, 0), (1, 0)]),
            (
                &[6, 5, 4, 3, 2, 1, 0],
                &[0, 1, 2, 3, 4, 5, 6],
                &[
                    (6, 5),
                    (6, 4),
                    (5, 4),
                    (3, 2),
                    (3, 1),
                    (2, 1),
                    (3, 0),
                    (2, 0),
                    (1, 0),
                    (6, 0),
                    (4, 0),
                    (4, 1),
                    (4, 2),
                    (4, 3),
                ],
            ),
            (
                &[0, 1, 2, 3, 4, 5, 6],
                &[0, 1, 2, 3, 4, 5, 6],
                &[(0, 1), (1, 2), (3, 4), (4, 5), (5, 6), (2, 3)],
            ),
        ];
        for &(input, expected, expected_calls) in cases {
            let mut order = input.to_vec();
            let mut calls = Vec::new();
            sort_model_order(&mut order, |left, right| {
                calls.push((left, right));
                Ok(left.cmp(&right))
            })
            .unwrap();
            assert_eq!(order, expected, "input={input:?}");
            assert_eq!(calls, expected_calls, "input={input:?}");
        }
    }

    #[test]
    fn model_order_sort_preserves_equal_keys_across_recursive_merges() {
        let keys = [2, 1, 2, 0, 1, 0, 2, 1, 2, 0, 1, 0, 2, 1];
        let mut order = (0..keys.len()).collect::<Vec<_>>();
        sort_model_order(&mut order, |left, right| Ok(keys[left].cmp(&keys[right]))).unwrap();
        assert_eq!(order, [3, 5, 9, 11, 1, 4, 7, 10, 13, 0, 2, 6, 8, 12]);
    }

    #[test]
    fn model_order_sort_stops_at_comparator_work_error() {
        let mut order = [2, 1, 0];
        let mut calls = Vec::new();
        let result = sort_model_order(&mut order, |left, right| {
            calls.push((left, right));
            if calls.len() == 2 {
                Err(WorkError::ArithmeticOverflow)
            } else {
                Ok(left.cmp(&right))
            }
        });
        assert_eq!(result, Err(WorkError::ArithmeticOverflow));
        assert_eq!(calls, [(2, 1), (2, 0)]);
    }

    #[test]
    fn model_order_sort_preserves_source_stateful_port_fallback() {
        for length in [2, 6, 7, 14] {
            let mut graph = LGraph::new("root", LayeredOptions::default());
            graph
                .layerless_nodes
                .push(LNode::new("parent", 0.0, 0.0, None));
            for _ in 0..length {
                graph
                    .add_port(0, PortType::Input, PortSide::West, LPoint::default())
                    .unwrap();
            }
            let target_orders = HashMap::new();
            let mut comparator = ModelOrderPortComparator::new(
                &graph,
                0,
                &[],
                OrderingStrategy::NodesAndEdges,
                &target_orders,
                false,
            );
            let mut order = (0..length).collect::<Vec<_>>();
            let mut references = PortReferenceOrders::default();
            sort_model_order(&mut order, |left, right| {
                comparator.compare_with_work(
                    left,
                    right,
                    &mut references,
                    &mut crate::work::NoopWorkControl,
                )
            })
            .unwrap();
            assert_eq!(order, (0..length).collect::<Vec<_>>());
            // The first source comparison records port 0 < port 1. Reversing
            // the first call (as Rust sort_by can do) records the opposite.
            assert!(comparator.relations.smaller_members(0).contains(&1));
            assert!(comparator.relations.bigger_members(1).contains(&0));
        }
    }

    #[test]
    fn compound_self_loop_keeps_input_ports_in_source_model_order() {
        let mut parent = node("Active");
        parent.width = 0.0;
        parent.height = 0.0;
        parent.hierarchy_handling = Some(crate::options::HierarchyHandling::IncludeChildren);
        let mut child = node("Idle");
        child.parent = Some("Active".to_string());
        let mut graph = graph(
            vec![parent, child, node("Inactive")],
            vec![
                edge("edge0", "Inactive", "Idle"),
                edge("edge1", "Active", "Active"),
            ],
        );
        crate::pipeline::execute_ported_compound_processors_until(
            &mut graph,
            crate::pipeline::LayeredPhase::P3NodeOrdering,
        )
        .unwrap();
        let loop_edge = graph.edges.iter().find(|edge| edge.id == "edge1").unwrap();
        let parent_index = loop_edge.target.node;
        let parent = &graph.layerless_nodes[parent_index];
        let cross_edge = graph
            .edges
            .iter()
            .find(|edge| edge.id == "edge0" && edge.target.node == parent_index)
            .unwrap();
        assert_eq!(parent.ports[loop_edge.source.port].side, PortSide::East);
        assert_eq!(parent.ports[loop_edge.target.port].side, PortSide::West);
        assert_eq!(parent.ports[cross_edge.target.port].side, PortSide::West);
        assert!(loop_edge.target.port < cross_edge.target.port);
        // Reordering must also keep each child external port's origin linked
        // to its corresponding parent port, including detached self-loop ports.
        let child = parent.nested_graph.as_ref().unwrap();
        for (index, port) in parent.ports.iter().enumerate() {
            let dummy = port.port_dummy.as_ref().unwrap();
            let origin = child.layerless_nodes[dummy.node]
                .origin_port
                .as_ref()
                .unwrap();
            assert_eq!(
                origin.port,
                PortRef {
                    node: parent_index,
                    port: index
                }
            );
        }
    }

    #[test]
    fn port_side_processor_assigns_by_net_flow_and_fixes_constraints() {
        let mut graph = graph(vec![node("A"), node("B")], vec![edge("A-B", "A", "B")]);

        process_port_sides(&mut graph);

        let a = graph
            .layerless_nodes
            .iter()
            .position(|node| node.id == "A")
            .unwrap();
        let b = graph
            .layerless_nodes
            .iter()
            .position(|node| node.id == "B")
            .unwrap();
        assert_eq!(
            graph.layerless_nodes[a].port_constraints,
            PortConstraints::FixedSide
        );
        assert_eq!(
            graph.layerless_nodes[b].port_constraints,
            PortConstraints::FixedSide
        );
        assert_eq!(graph.layerless_nodes[a].ports[0].side, PortSide::East);
        assert_eq!(graph.layerless_nodes[b].ports[0].side, PortSide::West);
    }

    #[test]
    fn port_side_processor_uses_external_port_dummy_side_before_net_flow() {
        let mut graph = LGraph::new("root", LayeredOptions::default());
        let parent = graph.layerless_nodes.len();
        graph
            .layerless_nodes
            .push(LNode::new("parent", 80.0, 40.0, None));
        let dummy = graph.layerless_nodes.len();
        let mut external = LNode::new("external:parent", 0.0, 0.0, None);
        external.kind = LNodeKind::ExternalPort;
        external.external_port_side = PortSide::North;
        graph.layerless_nodes.push(external);
        let port = graph
            .add_port(
                parent,
                PortType::Output,
                PortSide::Undefined,
                LPoint::default(),
            )
            .unwrap();
        graph.layerless_nodes[parent].ports[port.port].port_dummy = Some(graph.scoped_node(dummy));

        set_port_side(&mut graph, port);

        assert_eq!(
            graph.layerless_nodes[parent].ports[port.port].side,
            PortSide::North
        );
    }

    #[test]
    fn port_list_sorter_uses_clockwise_order_and_rewrites_edge_refs() {
        let mut graph = graph(vec![node("A"), node("B")], vec![edge("A-B", "A", "B")]);
        let a = graph
            .layerless_nodes
            .iter()
            .position(|node| node.id == "A")
            .unwrap();
        graph.layerless_nodes[a].port_constraints = PortConstraints::FixedPos;
        let north = graph
            .add_port(
                a,
                PortType::Output,
                PortSide::North,
                LPoint { x: 10.0, y: 0.0 },
            )
            .unwrap();
        let south = graph
            .add_port(
                a,
                PortType::Output,
                PortSide::South,
                LPoint { x: 1.0, y: 0.0 },
            )
            .unwrap();
        graph.layerless_nodes[a].ports[north.port].id = "north".to_string();
        graph.layerless_nodes[a].ports[south.port].id = "south".to_string();
        graph.layerless_nodes[a].ports[0].set_side(PortSide::West);
        graph.layerless_nodes[a].ports[0].position = LPoint { x: 0.0, y: 100.0 };
        graph.set_node_layer(a, 0);

        sort_port_lists(&mut graph);

        assert_eq!(
            graph.layerless_nodes[a]
                .ports
                .iter()
                .map(|port| port.id.as_str())
                .collect::<Vec<_>>(),
            vec!["north", "south", "A:0"]
        );
        assert_eq!(graph.edges[0].source.node, a);
        assert_eq!(
            graph.layerless_nodes[a].ports[graph.edges[0].source.port].id,
            "A:0"
        );
    }

    #[test]
    fn port_list_sorter_matches_pinned_side_ranges_and_preserves_edge_endpoints() {
        use PortSide::{East, North, South, West};

        // Expected permutations come from the pinned elkjs 0.9.3 PortListSorter,
        // including its exclusive last-port bound and sequential south/west passes.
        let cases: &[(&[PortSide], &[usize])] = &[
            (&[], &[]),
            (&[West], &[0]),
            (&[West, West], &[0, 1]),
            (&[West, West, West], &[0, 1, 2]),
            (&[West, West, West, West], &[2, 1, 0, 3]),
            (&[West, West, West, West, West], &[3, 2, 1, 0, 4]),
            (&[South], &[0]),
            (&[South, South], &[0, 1]),
            (&[South, South, South], &[0, 1, 2]),
            (&[South, South, South, South], &[2, 1, 0, 3]),
            (&[South, South, South, South, South], &[3, 2, 1, 0, 4]),
            (&[North, North, East, East, East], &[0, 1, 2, 3, 4]),
            (
                &[North, East, South, South, South, West],
                &[0, 1, 4, 3, 2, 5],
            ),
            (
                &[North, East, South, South, South, West, West],
                &[0, 1, 2, 3, 4, 5, 6],
            ),
            (
                &[North, North, South, South, South, West, West, West, West],
                &[0, 1, 2, 3, 4, 5, 6, 7, 8],
            ),
        ];
        for &(sides, expected) in cases {
            let mut graph = graph(vec![node("A"), node("B")], vec![]);
            graph.layerless_nodes[0].port_constraints = PortConstraints::FixedSide;
            graph.set_node_layer(0, 0);
            for (index, side) in sides.iter().copied().enumerate() {
                let outgoing = index % 2 == 0;
                let local = graph
                    .add_port(
                        0,
                        if outgoing {
                            PortType::Output
                        } else {
                            PortType::Input
                        },
                        side,
                        LPoint { x: 0.0, y: 0.0 },
                    )
                    .unwrap();
                let remote = graph
                    .add_port(
                        1,
                        if outgoing {
                            PortType::Input
                        } else {
                            PortType::Output
                        },
                        side.opposed(),
                        LPoint { x: 0.0, y: 0.0 },
                    )
                    .unwrap();
                graph.layerless_nodes[0].ports[local.port].id = index.to_string();
                let (source, target) = if outgoing {
                    (local, remote)
                } else {
                    (remote, local)
                };
                graph
                    .add_edge(layered_edge(&format!("edge{index}"), source, target))
                    .unwrap();
            }

            sort_port_lists(&mut graph);

            let actual = graph.layerless_nodes[0]
                .ports
                .iter()
                .map(|port| port.id.parse::<usize>().unwrap())
                .collect::<Vec<_>>();
            assert_eq!(actual, expected, "source range behavior for {sides:?}");
            for (position, &original) in expected.iter().enumerate() {
                let edge = &graph.edges[original];
                let (local, remote) = if original % 2 == 0 {
                    (edge.source, edge.target)
                } else {
                    (edge.target, edge.source)
                };
                assert_eq!(
                    local,
                    PortRef {
                        node: 0,
                        port: position
                    }
                );
                assert_eq!(
                    remote,
                    PortRef {
                        node: 1,
                        port: original
                    }
                );
                let port = &graph.layerless_nodes[0].ports[position];
                if original % 2 == 0 {
                    assert_eq!(port.outgoing_edges, vec![original]);
                    assert!(port.incoming_edges.is_empty());
                } else {
                    assert_eq!(port.incoming_edges, vec![original]);
                    assert!(port.outgoing_edges.is_empty());
                }
                assert!(graph.edge_source_attached(original));
                assert!(graph.edge_target_attached(original));
            }
        }
    }

    #[test]
    fn west_range_is_recomputed_after_south_temporarily_crosses_sides() {
        let mut graph = graph(vec![node("A")], vec![]);
        for (index, side) in [
            PortSide::North,
            PortSide::East,
            PortSide::South,
            PortSide::South,
            PortSide::South,
            PortSide::West,
            PortSide::West,
        ]
        .into_iter()
        .enumerate()
        {
            let port = graph
                .add_port(0, PortType::Input, side, LPoint { x: 0.0, y: 0.0 })
                .unwrap();
            graph.layerless_nodes[0].ports[port.port].id = index.to_string();
        }
        reverse_side_range(
            &mut graph,
            0,
            PortSide::South,
            &mut crate::work::NoopWorkControl,
            &mut PortOrderContext::default(),
        )
        .unwrap();
        let after_south = graph.layerless_nodes[0]
            .ports
            .iter()
            .map(|port| port.id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(after_south, vec!["0", "1", "5", "4", "3", "2", "6"]);

        reverse_side_range(
            &mut graph,
            0,
            PortSide::West,
            &mut crate::work::NoopWorkControl,
            &mut PortOrderContext::default(),
        )
        .unwrap();
        let after_west = graph.layerless_nodes[0]
            .ports
            .iter()
            .map(|port| port.id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(after_west, vec!["0", "1", "2", "3", "4", "5", "6"]);
    }

    #[test]
    fn fixed_order_ports_fall_back_to_position_without_both_indices() {
        let mut graph = graph(vec![node("A")], vec![]);
        let a = graph
            .layerless_nodes
            .iter()
            .position(|node| node.id == "A")
            .unwrap();
        graph.layerless_nodes[a].port_constraints = PortConstraints::FixedOrder;
        let left = graph
            .add_port(
                a,
                PortType::Output,
                PortSide::North,
                LPoint { x: 1.0, y: 0.0 },
            )
            .unwrap();
        let right = graph
            .add_port(
                a,
                PortType::Output,
                PortSide::North,
                LPoint { x: 9.0, y: 0.0 },
            )
            .unwrap();
        graph.layerless_nodes[a].ports[left.port].id = "left".to_string();
        graph.layerless_nodes[a].ports[right.port].id = "right".to_string();
        graph.layerless_nodes[a].ports[left.port].port_index = Some(99);
        graph.set_node_layer(a, 0);

        sort_port_lists(&mut graph);

        assert_eq!(
            graph.layerless_nodes[a]
                .ports
                .iter()
                .map(|port| port.id.as_str())
                .collect::<Vec<_>>(),
            vec!["left", "right"]
        );
    }

    #[test]
    fn model_order_relation_work_tracks_current_sets_and_cached_pairs() {
        let mut relations = ModelOrderRelations::default();
        let work = &mut crate::work::NoopWorkControl;
        assert_eq!(relations.comparison_work(0, 1, work), Ok((3, None)));
        relations.update(0, 1);
        assert_eq!(
            relations.comparison_work(0, 1, work),
            Ok((1, Some(Ordering::Greater)))
        );
        assert_eq!(
            relations.comparison_work(1, 0, work),
            Ok((1, Some(Ordering::Less)))
        );
        // Unrelated owners cannot inflate the cost of comparing this pair.
        for member in 100..200 {
            relations.update(99, member);
        }
        assert_eq!(relations.comparison_work(2, 3, work), Ok((3, None)));
    }

    #[test]
    fn model_order_relation_admission_keeps_one_sided_updates_linear() {
        let mut relations = ModelOrderRelations::default();
        for owner in 0..500 {
            relations.update(owner, owner + 1);
        }
        let units = relations
            .update_work(501, 0, &mut crate::work::NoopWorkControl)
            .unwrap();
        assert!(
            units < 2_000,
            "one-sided update was charged as dense work: {units}"
        );
        relations.update(501, 0);
        assert_eq!(relations.bigger_members(501).len(), 501);
        assert_eq!(relations.smaller_members(0).len(), 1);
    }

    #[test]
    fn feedback_reference_comparisons_charge_each_unwound_relation() {
        struct RemainingWork(usize);

        impl WorkControl for RemainingWork {
            fn check(&mut self, units: usize) -> Result<(), WorkError> {
                if units > self.0 {
                    Err(WorkError::Interrupted)
                } else {
                    Ok(())
                }
            }

            fn charge(&mut self, units: usize) -> Result<(), WorkError> {
                self.check(units)?;
                self.0 -= units;
                Ok(())
            }
        }

        let mut graph = LGraph::new("root", LayeredOptions::default());
        for index in 0..3 {
            graph.layerless_nodes.push(LNode::new(
                format!("normal-{index}"),
                10.0,
                10.0,
                Some(index),
            ));
            graph.set_node_layer(index, usize::from(index == 2));
        }
        let mut source = graph
            .add_port(0, PortType::Output, PortSide::East, LPoint::default())
            .unwrap();
        let target = graph
            .add_port(2, PortType::Input, PortSide::West, LPoint::default())
            .unwrap();
        for index in 3..259 {
            let mut dummy = LNode::new(format!("dummy-{index}"), 0.0, 0.0, None);
            dummy.kind = LNodeKind::LongEdge;
            graph.layerless_nodes.push(dummy);
            graph.set_node_layer(index, 0);
            let incoming = graph
                .add_port(index, PortType::Input, PortSide::West, LPoint::default())
                .unwrap();
            let outgoing = graph
                .add_port(index, PortType::Output, PortSide::East, LPoint::default())
                .unwrap();
            graph
                .add_edge(layered_edge("incoming", source, incoming))
                .unwrap();
            source = outgoing;
        }
        graph
            .add_edge(layered_edge("outgoing", source, target))
            .unwrap();
        let before = graph.clone();
        let previous = &graph.layers[0].nodes;
        let mut comparator =
            ModelOrderNodeComparator::new(&graph, previous, OrderingStrategy::NodesAndEdges);
        let mut measured = RemainingWork(usize::MAX);
        assert_eq!(
            comparator.compare_with_work(258, 1, &mut measured),
            Ok(Ordering::Less)
        );
        assert!(comparator.relations.bigger_members(1).contains(&258));
        let required = usize::MAX - measured.0;

        let mut comparator =
            ModelOrderNodeComparator::new(&graph, previous, OrderingStrategy::NodesAndEdges);
        let mut insufficient = RemainingWork(required - 1);
        assert_eq!(
            comparator.compare_with_work(258, 1, &mut insufficient),
            Err(WorkError::Interrupted)
        );
        assert!(!comparator.relations.bigger_members(1).contains(&258));
        assert_eq!(graph, before);
    }

    #[test]
    fn sort_by_input_model_orders_layers_by_model_order() {
        let mut graph = graph(
            vec![node("Top"), node("Bottom"), node("Left"), node("Right")],
            vec![
                edge("Top-Right", "Top", "Right"),
                edge("Bottom-Left", "Bottom", "Left"),
            ],
        );
        layer_network_simplex(&mut graph).unwrap();
        process_port_sides(&mut graph);
        sort_port_lists(&mut graph);

        let left = graph
            .layerless_nodes
            .iter()
            .position(|node| node.id == "Left")
            .unwrap();
        let right = graph
            .layerless_nodes
            .iter()
            .position(|node| node.id == "Right")
            .unwrap();
        let target_layer = graph.layerless_nodes[left].layer_index.unwrap();
        graph.layers[target_layer].nodes = vec![right, left];

        sort_by_input_model(&mut graph, &mut crate::work::NoopWorkControl).unwrap();

        assert_eq!(graph.layers[target_layer].nodes, vec![left, right]);
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum SortAdmission {
        Check(usize),
        Charge(usize),
    }

    #[derive(Default)]
    struct SortWork {
        admissions: Vec<SortAdmission>,
        interrupt_at: Option<usize>,
    }

    impl SortWork {
        fn record(&mut self, admission: SortAdmission) -> Result<(), WorkError> {
            self.admissions.push(admission);
            if self.interrupt_at == Some(self.admissions.len()) {
                return Err(WorkError::Interrupted);
            }
            Ok(())
        }
    }

    impl WorkControl for SortWork {
        fn check(&mut self, units: usize) -> Result<(), WorkError> {
            self.record(SortAdmission::Check(units))
        }

        fn charge(&mut self, units: usize) -> Result<(), WorkError> {
            self.record(SortAdmission::Charge(units))
        }
    }

    fn assert_node_sort_matches_relations(graph: &LGraph, nodes: &[usize], before_ports: bool) {
        let previous_layer = &graph.layers[0].nodes;
        let run = |reference, interrupt_at| {
            let mut work = SortWork {
                interrupt_at,
                ..Default::default()
            };
            let sort = if reference {
                sorted_nodes_with_relation_state
            } else {
                sorted_nodes_by_model_order
            };
            let result = sort(
                graph,
                nodes,
                previous_layer,
                before_ports,
                PortRanks::default(),
                &mut work,
            );
            (result, work.admissions)
        };
        let expected = run(true, None);
        assert!(expected.0.is_ok());
        assert_eq!(run(false, None), expected);
        for index in 1..=expected.1.len() {
            assert_eq!(run(false, Some(index)), run(true, Some(index)));
        }
    }

    #[test]
    fn scalar_node_sort_matches_stable_relations() {
        let mut graph = graph(
            ["S0", "S1", "A", "B", "C", "D", "E"].map(node).to_vec(),
            vec![edge("e0", "S1", "A"), edge("e1", "S0", "B")],
        );
        for index in 0..graph.layerless_nodes.len() {
            graph.set_node_layer(index, usize::from(index >= 2));
        }
        let keys = [0, 2, usize::MAX];
        for strategy in [
            OrderingStrategy::NodesAndEdges,
            OrderingStrategy::PreferNodes,
        ] {
            graph.options.consider_model_order_strategy = strategy;
            for combination in 0..keys.len().pow(5) {
                let mut digits = combination;
                for node in &mut graph.layerless_nodes[2..] {
                    node.model_order = Some(keys[digits % keys.len()]);
                    digits /= keys.len();
                }
                for before_ports in [true, false] {
                    let nodes = &[2, 5, 4, 6, 3];
                    let previous_layer = &graph.layers[0].nodes;
                    assert_eq!(
                        sorted_nodes_by_model_order(
                            &graph,
                            nodes,
                            previous_layer,
                            before_ports,
                            PortRanks::default(),
                            &mut crate::work::NoopWorkControl,
                        ),
                        sorted_nodes_with_relation_state(
                            &graph,
                            nodes,
                            previous_layer,
                            before_ports,
                            PortRanks::default(),
                            &mut crate::work::NoopWorkControl,
                        ),
                    );
                }
            }
        }
    }

    #[test]
    fn scalar_merge_sort_preserves_equal_keys_and_admits_bounded_work() {
        let keys = [8, 7, 7, 6, 4, 3, 3, 2, usize::MAX, usize::MAX];
        let mut graph = LGraph::new("scalar-model-order", LayeredOptions::default());
        for key in keys {
            graph
                .layerless_nodes
                .push(LNode::new("", 1.0, 1.0, Some(key)));
        }
        let nodes = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9];
        let mut expected = nodes.to_vec();
        expected.sort_by_key(|&node| keys[node] as i64);
        let before = graph.clone();
        let mut full = SortWork::default();
        assert_eq!(
            sorted_scalar_model_order_nodes(&graph, &nodes, &mut full),
            Ok(expected),
        );
        assert_eq!(
            full.admissions[..2],
            [SortAdmission::Check(60), SortAdmission::Charge(60)]
        );
        assert!(full.admissions.len() > 2);
        let (comparisons, remainder) = full.admissions[2..].as_chunks::<2>();
        assert!(remainder.is_empty());
        for &compare in comparisons {
            assert_eq!(compare, [SortAdmission::Check(5), SortAdmission::Charge(5)]);
        }
        for index in 1..=full.admissions.len() {
            let mut limited = SortWork {
                interrupt_at: Some(index),
                ..Default::default()
            };
            assert_eq!(
                sorted_scalar_model_order_nodes(&graph, &nodes, &mut limited),
                Err(WorkError::Interrupted),
            );
            assert_eq!(limited.admissions, full.admissions[..index]);
        }
        assert_eq!(graph, before);
    }

    #[test]
    fn node_sort_keeps_relation_fallback_for_edge_orders_and_non_scalar_layers() {
        let mut graph = graph(
            ["S0", "S1", "A", "B", "C"].map(node).to_vec(),
            vec![edge("e0", "S1", "A"), edge("e1", "S0", "B")],
        );
        for index in 0..graph.layerless_nodes.len() {
            graph.set_node_layer(index, usize::from(index >= 2));
        }
        graph.layerless_nodes[4].model_order = None;
        for strategy in [
            OrderingStrategy::NodesAndEdges,
            OrderingStrategy::PreferNodes,
            OrderingStrategy::PreferEdges,
            OrderingStrategy::None,
        ] {
            graph.options.consider_model_order_strategy = strategy;
            for nodes in [&[2, 2, 3][..], &[2, 4, 3], &[2], &[]] {
                for before_ports in [true, false] {
                    assert_node_sort_matches_relations(&graph, nodes, before_ports);
                }
            }
        }
        graph.options.consider_model_order_strategy = OrderingStrategy::PreferEdges;
        assert_eq!(
            sorted_nodes_by_model_order(
                &graph,
                &[2, 3],
                &[0, 1],
                false,
                PortRanks::default(),
                &mut crate::work::NoopWorkControl,
            ),
            Ok(vec![3, 2]),
            "the source order should override the scalar keys for PreferEdges"
        );
    }

    #[test]
    fn elk_0_12_model_order_node_source_descriptor_uses_first_previous_layer_port() {
        let mut graph = LGraph::new("root", LayeredOptions::default());
        for index in 0..3 {
            graph.layerless_nodes.push(LNode::new(
                format!("node-{index}"),
                10.0,
                10.0,
                Some(index),
            ));
        }
        graph.set_node_layer(0, 0);
        graph.set_node_layer(1, 0);
        graph.set_node_layer(2, 1);

        let first_source = graph
            .add_port(0, PortType::Output, PortSide::East, LPoint::default())
            .unwrap();
        let last_source = graph
            .add_port(1, PortType::Output, PortSide::East, LPoint::default())
            .unwrap();
        let first_target = graph
            .add_port(2, PortType::Input, PortSide::West, LPoint::default())
            .unwrap();
        let last_target = graph
            .add_port(2, PortType::Input, PortSide::West, LPoint::default())
            .unwrap();
        graph
            .add_edge(layered_edge("first", first_source, first_target))
            .unwrap();
        graph
            .add_edge(layered_edge("last", last_source, last_target))
            .unwrap();

        assert_eq!(
            first_previous_layer_source_port(&graph, 2),
            Some(first_source)
        );
    }

    #[test]
    fn elk_0_12_sort_by_input_model_reads_each_outgoing_edge_order() {
        let mut graph = LGraph::new(
            "root",
            LayeredOptions::mermaid_flowchart_defaults(ElkDirection::Down),
        );
        graph
            .layerless_nodes
            .push(LNode::new("A", 80.0, 40.0, Some(0)));
        graph
            .layerless_nodes
            .push(LNode::new("dummy-1", 0.0, 0.0, None));
        graph
            .layerless_nodes
            .push(LNode::new("dummy-2", 0.0, 0.0, None));
        graph.layerless_nodes[1].kind = LNodeKind::LongEdge;
        graph.layerless_nodes[2].kind = LNodeKind::LongEdge;
        graph.set_node_layer(0, 0);
        graph.set_node_layer(1, 1);
        graph.set_node_layer(2, 1);
        let first = graph
            .add_port(0, PortType::Output, PortSide::East, LPoint::default())
            .unwrap();
        let second = graph
            .add_port(0, PortType::Output, PortSide::East, LPoint::default())
            .unwrap();
        let first_target = graph
            .add_port(1, PortType::Input, PortSide::West, LPoint::default())
            .unwrap();
        let second_target = graph
            .add_port(2, PortType::Input, PortSide::West, LPoint::default())
            .unwrap();
        graph
            .add_edge(crate::graph::LayeredEdge {
                id: "A-dummy-1".to_string(),
                source: first,
                target: first_target,
                source_node_id: "A".to_string(),
                target_node_id: "dummy-1".to_string(),
                labels: Vec::new(),
                minlen: 1,
                reversed: false,
                bend_points: Vec::new(),
                model_order: Some(1),
                priority_direction: 0,
                priority_shortness: 0,
                priority_straightness: 0,
                thickness: 0.0,
                original_opposite_port: None,
                compound_segment: None,
            })
            .unwrap();
        graph
            .add_edge(crate::graph::LayeredEdge {
                id: "A-dummy-2".to_string(),
                source: second,
                target: second_target,
                source_node_id: "A".to_string(),
                target_node_id: "dummy-2".to_string(),
                labels: Vec::new(),
                minlen: 1,
                reversed: false,
                bend_points: Vec::new(),
                model_order: Some(0),
                priority_direction: 0,
                priority_shortness: 0,
                priority_straightness: 0,
                thickness: 0.0,
                original_opposite_port: None,
                compound_segment: None,
            })
            .unwrap();

        assert_eq!(
            graph.layerless_nodes[0]
                .ports
                .iter()
                .map(|port| port.id.as_str())
                .collect::<Vec<_>>(),
            vec!["A:0", "A:1"]
        );

        sort_by_input_model(&mut graph, &mut crate::work::NoopWorkControl).unwrap();

        assert_eq!(
            graph.layerless_nodes[0]
                .ports
                .iter()
                .map(|port| port.id.as_str())
                .collect::<Vec<_>>(),
            vec!["A:1", "A:0"]
        );
    }

    #[test]
    fn long_edge_target_preprocessing_uses_original_target_node() {
        let mut graph = graph(
            vec![node("A"), node("B"), node("C"), node("D")],
            vec![
                edge("A-B", "A", "B"),
                edge("B-C", "B", "C"),
                edge("C-D", "C", "D"),
                edge("A-D", "A", "D"),
            ],
        );
        layer_network_simplex(&mut graph).unwrap();
        split_long_edges(&mut graph);

        let a = graph
            .layerless_nodes
            .iter()
            .position(|node| node.id == "A")
            .unwrap();
        let d = graph
            .layerless_nodes
            .iter()
            .position(|node| node.id == "D")
            .unwrap();
        let orders =
            long_edge_target_node_preprocessing(&mut graph, a, &mut crate::work::NoopWorkControl)
                .unwrap();

        assert_eq!(orders.get(&d), Some(&3));
        assert!(
            graph.layerless_nodes[a]
                .ports
                .iter()
                .any(|port| port.long_edge_target_node == Some(d))
        );
    }

    #[test]
    fn target_node_rejects_cyclic_long_edge_chain() {
        let mut graph = LGraph::new("root", LayeredOptions::default());
        for index in 0..3 {
            graph.layerless_nodes.push(LNode::new(
                format!("node-{index}"),
                10.0,
                10.0,
                Some(index),
            ));
        }
        graph.layerless_nodes[1].kind = LNodeKind::LongEdge;
        graph.layerless_nodes[2].kind = LNodeKind::LongEdge;

        let source = graph
            .add_port(0, PortType::Output, PortSide::East, LPoint::default())
            .unwrap();
        let first_input = graph
            .add_port(1, PortType::Input, PortSide::West, LPoint::default())
            .unwrap();
        let first_output = graph
            .add_port(1, PortType::Output, PortSide::East, LPoint::default())
            .unwrap();
        let cycle_input = graph
            .add_port(1, PortType::Input, PortSide::West, LPoint::default())
            .unwrap();
        let second_input = graph
            .add_port(2, PortType::Input, PortSide::West, LPoint::default())
            .unwrap();
        let second_output = graph
            .add_port(2, PortType::Output, PortSide::East, LPoint::default())
            .unwrap();

        graph
            .add_edge(layered_edge("source", source, first_input))
            .unwrap();
        graph
            .add_edge(layered_edge("forward", first_output, second_input))
            .unwrap();
        graph
            .add_edge(layered_edge("cycle", second_output, cycle_input))
            .unwrap();

        assert_eq!(
            target_node(&graph, source, &mut crate::work::NoopWorkControl),
            Ok(None)
        );
    }

    #[test]
    fn sweep_copy_restores_ports_by_stable_id_after_reorder() {
        let mut graph = graph(vec![node("A")], vec![]);
        let a = graph
            .layerless_nodes
            .iter()
            .position(|node| node.id == "A")
            .unwrap();
        graph.layerless_nodes[a].ports.clear();
        let first = graph
            .add_port(
                a,
                PortType::Output,
                PortSide::East,
                LPoint { x: 0.0, y: 0.0 },
            )
            .unwrap();
        let second = graph
            .add_port(
                a,
                PortType::Output,
                PortSide::East,
                LPoint { x: 0.0, y: 0.0 },
            )
            .unwrap();
        graph.layerless_nodes[a].ports[first.port].id = "first".to_string();
        graph.layerless_nodes[a].ports[second.port].id = "second".to_string();
        graph.set_node_layer(a, 0);

        let copy = SweepCopy::new(&graph, &[vec![a]]);
        graph.reorder_node_ports(a, [1, 0]);

        assert!(copy.transfer_node_and_port_orders_to_graph(&mut graph, false));
        assert_eq!(
            graph.layerless_nodes[a]
                .ports
                .iter()
                .map(|port| port.id.as_str())
                .collect::<Vec<_>>(),
            vec!["first", "second"]
        );
    }

    #[test]
    fn sweep_copy_restores_ports_by_crossing_minimization_id_when_external_ids_repeat() {
        let mut graph = graph(vec![node("A")], vec![]);
        let a = graph
            .layerless_nodes
            .iter()
            .position(|node| node.id == "A")
            .unwrap();
        graph.layerless_nodes[a].ports.clear();
        let first = graph
            .add_port(
                a,
                PortType::Output,
                PortSide::East,
                LPoint { x: 0.0, y: 0.0 },
            )
            .unwrap();
        let second = graph
            .add_port(
                a,
                PortType::Output,
                PortSide::East,
                LPoint { x: 0.0, y: 0.0 },
            )
            .unwrap();
        graph.layerless_nodes[a].ports[first.port].id = "shared".to_string();
        graph.layerless_nodes[a].ports[first.port].crossing_minimization_id = Some(7);
        graph.layerless_nodes[a].ports[second.port].id = "shared".to_string();
        graph.layerless_nodes[a].ports[second.port].crossing_minimization_id = Some(8);
        graph.set_node_layer(a, 0);

        let copy = SweepCopy::new(&graph, &[vec![a]]);
        graph.reorder_node_ports(a, [1, 0]);

        assert!(copy.transfer_node_and_port_orders_to_graph(&mut graph, false));
        assert_eq!(
            graph.layerless_nodes[a]
                .ports
                .iter()
                .map(|port| port.crossing_minimization_id)
                .collect::<Vec<_>>(),
            vec![Some(7), Some(8)]
        );
    }

    #[test]
    fn sweep_copy_reuses_reference_sites_after_an_indexed_permutation() {
        let mut graph = graph(
            vec![node("owner"), node("peer")],
            vec![
                edge("forward", "owner", "peer"),
                edge("loop", "owner", "owner"),
            ],
        );
        graph.set_node_layer(0, 0);
        graph.set_node_layer(1, 1);
        crate::selfloops::preprocess_self_loops(&mut graph);
        initialize_crossing_minimization_port_ids(&mut graph);
        graph.layerless_nodes[0].ports[1].crossing_minimization_id = None;
        graph.layerless_nodes[1].origin_port =
            Some(graph.scoped_port(PortRef { node: 0, port: 2 }));
        let best = SweepCopy::new(&graph, &[vec![0], vec![1]]);
        let mut expected = graph.clone();
        for node in &mut expected.layerless_nodes {
            node.port_constraints = PortConstraints::FixedOrder;
        }

        let remap = FlatPortRemap::new(&graph, &mut crate::work::NoopWorkControl).unwrap();
        assert_eq!(
            graph.reorder_node_ports_with_remap(0, [2, 0, 1], Some(&remap)),
            Some(vec![1, 2, 0])
        );
        let mut full_walk = graph.clone();
        assert!(best.transfer_node_and_port_orders_to_graph(&mut full_walk, true));
        assert!(best.transfer_with_port_remap(&mut graph, true, Some(&remap)));
        assert_eq!(graph, full_walk);
        assert_eq!(graph, expected);
    }

    #[test]
    fn sweep_copy_port_lookup_preserves_duplicate_and_mixed_fallback_matches() {
        let mut graph = graph(vec![node("A")], vec![]);
        graph.layerless_nodes[0].ports.clear();
        for (crossing_id, id) in [
            (Some(7), "same"),
            (Some(8), "same"),
            (Some(7), "other"),
            (None, "same"),
        ] {
            let port = graph
                .add_port(0, PortType::Output, PortSide::East, LPoint::default())
                .unwrap();
            graph.layerless_nodes[0].ports[port.port].crossing_minimization_id = crossing_id;
            graph.layerless_nodes[0].ports[port.port].id = id.to_string();
        }
        let key = |crossing_minimization_id, fallback_id: &str| match crossing_minimization_id {
            Some(id) => PortOrderKey::CrossingId(id),
            None => PortOrderKey::FallbackId(fallback_id.to_string()),
        };
        let mixed = [
            key(None, "same"),
            key(Some(7), "ignored"),
            key(None, "same"),
            key(None, "same"),
        ];
        assert_eq!(
            SweepPortLookup::default().order(&graph.layerless_nodes[0].ports, &mixed),
            Some([0, 2, 1, 3].as_slice())
        );
        let repeated = [
            key(Some(7), "ignored"),
            key(Some(7), "ignored"),
            key(None, "same"),
            key(None, "same"),
        ];
        assert_eq!(
            SweepPortLookup::default().order(&graph.layerless_nodes[0].ports, &repeated),
            Some([0, 2, 1, 3].as_slice())
        );
        let missing = [
            key(Some(99), "same"),
            key(None, "same"),
            key(None, "other"),
            key(None, "same"),
        ];
        assert_eq!(
            SweepPortLookup::default().order(&graph.layerless_nodes[0].ports, &missing),
            None,
            "a saved numeric ID must never fall back to the external ID"
        );
    }

    #[test]
    fn sweep_copy_restores_a_cloned_mixed_snapshot_and_prices_fallback_bytes() {
        let mut graph = graph(vec![node("A")], vec![]);
        graph.set_node_layer(0, 0);
        graph.layerless_nodes[0].ports.clear();
        let ports = [
            (Some(7), "duplicate"),
            (None, "fallback🦀"),
            (Some(8), "duplicate"),
            (None, "last"),
        ];
        for (crossing_id, id) in ports {
            let reference = graph
                .add_port(0, PortType::Output, PortSide::East, LPoint::default())
                .unwrap();
            let port = &mut graph.layerless_nodes[0].ports[reference.port];
            port.crossing_minimization_id = crossing_id;
            port.id = id.to_owned();
        }
        let copy = SweepCopy::new(&graph, &[vec![0]]).clone();
        let (_, keys) = copy.node_port_orders().next().unwrap();
        assert!(matches!(keys[0], PortOrderKey::CrossingId(7)));
        assert!(matches!(&keys[1], PortOrderKey::FallbackId(id) if id == "fallback🦀"));
        assert!(graph.reorder_node_ports(0, [3, 2, 1, 0]));
        assert_eq!(port_order_lookup_work_units(&graph, 0, keys), Ok(82));
        assert!(copy.transfer_node_and_port_orders_to_graph(&mut graph, false));
        assert_eq!(
            graph.layerless_nodes[0]
                .ports
                .iter()
                .map(|port| (port.crossing_minimization_id, port.id.as_str()))
                .collect::<Vec<_>>(),
            ports
        );
    }
}
