//! Source-backed compound graph execution for the layered pipeline.

use super::hierarchy_work::{
    charge_compound_graph_round_work, charge_compound_preprocess_work,
    charge_hierarchy_arena_plan_work, charge_hierarchy_processor_work, charge_hierarchy_work,
    hierarchy_processor_work_units_with_preflight,
};
use super::plan::{
    assemble_processors_for_graph, validate_ported_graph_processors, validate_ported_processors,
};
use super::{
    GraphExecution, LayeredPhase, PipelineError, PipelineResult, ProcessorKind, ProcessorSlot,
    actual_graph_size, execute_processor_with_work_control, resize_layered_node,
    validate_node_size_minima,
};
use crate::compound::preprocess_source_ported_compound_graph;
use crate::configurator::configure_graph_properties;
use crate::graph::{LGraph, LNodeKind, LPoint, LSize, PortSide};
use crate::options::PortConstraints;
use crate::p3order::sweep::{
    CrossMinType, HierarchySweepDebugTrace,
    debug_crossings_layer_sweep_hierarchical_with_work_control,
    minimize_crossings_layer_sweep_hierarchical_with_work_control,
};
use crate::work::{NoopWorkControl, WorkControl};

#[derive(Debug, Clone, PartialEq, Eq)]
struct GraphAlgorithm {
    next_processor: usize,
    processors: Vec<ProcessorSlot>,
    execution: GraphExecution,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GraphArenaParent {
    graph: usize,
    node: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GraphArenaEntry {
    parent: Option<GraphArenaParent>,
}

#[derive(Debug)]
struct CompoundGraphArena {
    entries: Vec<GraphArenaEntry>,
    algorithms: Vec<GraphAlgorithm>,
    graph_slots: Vec<Option<Box<LGraph>>>,
}

impl CompoundGraphArena {
    fn new(root: &LGraph) -> Self {
        let mut entries = vec![GraphArenaEntry { parent: None }];
        let mut algorithms = vec![graph_algorithm(root)];
        let mut search = vec![(0usize, root)];

        while let Some((graph_index, graph)) = search.pop() {
            for (node_index, node) in graph.layerless_nodes.iter().enumerate() {
                let Some(nested) = node.nested_graph.as_deref() else {
                    continue;
                };
                let child_index = entries.len();
                entries.push(GraphArenaEntry {
                    parent: Some(GraphArenaParent {
                        graph: graph_index,
                        node: node_index,
                    }),
                });
                algorithms.push(graph_algorithm(nested));
                // Match ELK's `ArrayDeque.push` discovery order. The last sibling is searched
                // first, while the collected graph list is later executed in reverse discovery
                // order.
                search.push((child_index, nested));
            }
        }

        let mut graph_slots = Vec::with_capacity(entries.len());
        graph_slots.resize_with(entries.len(), || None);

        Self {
            entries,
            algorithms,
            graph_slots,
        }
    }

    fn into_executions(self) -> Vec<GraphExecution> {
        // ELK's `collectAllGraphsBottomUp` returns the reverse of discovery order. This is not
        // interchangeable with ordinary DFS postorder: sibling subtrees are interleaved in a
        // public, error-observable order.
        self.algorithms
            .into_iter()
            .rev()
            .map(|algorithm| algorithm.execution)
            .collect()
    }
}

fn graph_algorithm(graph: &LGraph) -> GraphAlgorithm {
    GraphAlgorithm {
        next_processor: 0,
        processors: assemble_processors_for_graph(graph),
        execution: GraphExecution {
            graph_id: graph.id.clone(),
            parent_node_id: graph.parent_node_id.clone(),
            processors: Vec::new(),
        },
    }
}

/// Execute the source-backed layered pipeline for a compound graph hierarchy.
///
/// This follows Eclipse ELK's `ElkLayered#hierarchicalLayout(...)` execution shape: collect all
/// nested graphs in bottom-up order, keep a processor cursor for each graph, pause non-root graphs
/// at hierarchy-aware processors, execute those hierarchy-aware processors only at the root graph,
/// and then continue from the deepest graph again. Cross-hierarchy edges are represented as
/// hierarchical external port dummies by the importer and routed by the hierarchical port processors
/// in the same schedule.
pub fn execute_ported_compound_processors(
    graph: &mut LGraph,
) -> PipelineResult<Vec<GraphExecution>> {
    let mut work_control = NoopWorkControl;
    execute_ported_compound_processors_with_work_control(graph, &mut work_control)
}

pub fn execute_ported_compound_processors_with_work_control(
    graph: &mut LGraph,
    work_control: &mut dyn WorkControl,
) -> PipelineResult<Vec<GraphExecution>> {
    execute_ported_compound_processors_to(graph, None, work_control)
}

/// Execute the source-backed compound pipeline until the requested phase completes.
///
/// This is a diagnostic companion to [`execute_ported_compound_processors`]. It follows the same
/// hierarchical schedule, but stops after every graph algorithm has advanced past the requested
/// phase slot. It is useful for source-parity probes that need to inspect intermediate layer order.
pub fn execute_ported_compound_processors_until(
    graph: &mut LGraph,
    target: LayeredPhase,
) -> PipelineResult<Vec<GraphExecution>> {
    let mut work_control = NoopWorkControl;
    execute_ported_compound_processors_until_with_work_control(graph, target, &mut work_control)
}

pub fn execute_ported_compound_processors_until_with_work_control(
    graph: &mut LGraph,
    target: LayeredPhase,
    work_control: &mut dyn WorkControl,
) -> PipelineResult<Vec<GraphExecution>> {
    execute_ported_compound_processors_to(graph, Some(PipelineStop::Phase(target)), work_control)
}

/// Execute the source-backed compound pipeline until the requested processor completes.
///
/// For hierarchy-aware processors, only the root graph executes the processor in ELK's schedule;
/// child graph algorithms pause at that processor and resume after the root has run it.
pub fn execute_ported_compound_processors_until_processor(
    graph: &mut LGraph,
    target: ProcessorKind,
) -> PipelineResult<Vec<GraphExecution>> {
    let mut work_control = NoopWorkControl;
    execute_ported_compound_processors_until_processor_with_work_control(
        graph,
        target,
        &mut work_control,
    )
}

pub fn execute_ported_compound_processors_until_processor_with_work_control(
    graph: &mut LGraph,
    target: ProcessorKind,
    work_control: &mut dyn WorkControl,
) -> PipelineResult<Vec<GraphExecution>> {
    execute_ported_compound_processors_to(
        graph,
        Some(PipelineStop::Processor(target)),
        work_control,
    )
}

/// Execute a guarded compound prefix, then collect the source-port hierarchical crossing trace.
///
/// This is the only public diagnostics entry point that runs the randomized layer sweep outside
/// the normal full pipeline. It always enters through the same fallible configuration boundary as
/// every other public executor, so ELK's `randomSeed = 0` sentinel cannot observe the placeholder
/// `JavaRandom` installed on an unconfigured graph.
pub fn inspect_compound_crossings_after_processor(
    graph: &mut LGraph,
    target: ProcessorKind,
) -> PipelineResult<(Vec<GraphExecution>, Option<HierarchySweepDebugTrace>)> {
    let mut work_control = NoopWorkControl;
    inspect_compound_crossings_after_processor_with_work_control(graph, target, &mut work_control)
}

pub fn inspect_compound_crossings_after_processor_with_work_control(
    graph: &mut LGraph,
    target: ProcessorKind,
    work_control: &mut dyn WorkControl,
) -> PipelineResult<(Vec<GraphExecution>, Option<HierarchySweepDebugTrace>)> {
    let executions = execute_ported_compound_processors_until_processor_with_work_control(
        graph,
        target,
        work_control,
    )?;
    let diagnostic_work = hierarchy_processor_work_units_with_preflight(
        graph,
        ProcessorKind::LayerSweepCrossingMinimizerBarycenter,
        1,
        work_control,
    )?;
    // The diagnostic path additionally snapshots graph/run/layer state while executing the same
    // barycenter sweep. Fold that extra base copy into every preflight prefix so the sweep cannot
    // be admitted on its own; the pre-admitted scans consume one indivisible charge.
    work_control.charge(diagnostic_work)?;
    let trace = debug_crossings_layer_sweep_hierarchical_with_work_control(
        graph,
        CrossMinType::Barycenter,
        work_control,
    )?;
    Ok((executions, trace))
}

fn execute_ported_compound_processors_to(
    graph: &mut LGraph,
    stop: Option<PipelineStop>,
    work_control: &mut dyn WorkControl,
) -> PipelineResult<Vec<GraphExecution>> {
    charge_hierarchy_work(graph, work_control)?;
    if stop.is_none() {
        validate_ported_graph_processors(graph)?;
    }
    validate_node_size_minima(graph)?;
    charge_compound_preprocess_work(graph, work_control)?;
    preprocess_source_ported_compound_graph(graph);
    charge_hierarchy_work(graph, work_control)?;
    configure_graph_properties(graph)?;
    review_and_correct_hierarchical_processors(graph)?;

    let mut arena = build_compound_graph_arena_with_work_control(graph, work_control)?;
    const ROOT_GRAPH: usize = 0;
    if stop.is_none() {
        // Configuration can change the assembled processor list. Validate in the same official
        // bottom-up order used for execution and public result emission.
        for algorithm in arena.algorithms.iter().rev() {
            validate_ported_processors(&algorithm.processors)?;
        }
    }

    while arena.algorithms[ROOT_GRAPH].next_processor
        < arena.algorithms[ROOT_GRAPH].processors.len()
        && stop
            .map(|stop| !compound_algorithms_reached_stop(&arena.algorithms, ROOT_GRAPH, stop))
            .unwrap_or(true)
    {
        charge_compound_graph_round_work(arena.entries.len(), work_control)?;
        execute_compound_graph_round(
            graph,
            &arena.entries,
            &mut arena.graph_slots,
            &mut arena.algorithms,
            stop,
            work_control,
        )?;
    }

    Ok(arena.into_executions())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PipelineStop {
    Phase(LayeredPhase),
    Processor(ProcessorKind),
}

fn compound_algorithms_reached_stop(
    algorithms: &[GraphAlgorithm],
    root_index: usize,
    stop: PipelineStop,
) -> bool {
    match stop {
        PipelineStop::Phase(target) => algorithms.iter().all(|algorithm| {
            !algorithm
                .processors
                .iter()
                .any(|slot| slot.phase == Some(target))
                || algorithm.processors[..algorithm.next_processor]
                    .iter()
                    .any(|slot| slot.phase == Some(target))
        }),
        PipelineStop::Processor(target) if target.is_hierarchy_aware() => algorithms[root_index]
            .execution
            .processors
            .contains(&target),
        PipelineStop::Processor(target) => algorithms.iter().all(|algorithm| {
            !algorithm.processors.iter().any(|slot| slot.kind == target)
                || algorithm.execution.processors.contains(&target)
        }),
    }
}

fn slot_matches_stop(slot: ProcessorSlot, stop: PipelineStop) -> bool {
    match stop {
        PipelineStop::Phase(target) => slot.phase == Some(target),
        PipelineStop::Processor(target) => slot.kind == target,
    }
}

fn execute_compound_algorithm_until_pause(
    graph: &mut LGraph,
    algorithm: &mut GraphAlgorithm,
    is_root: bool,
    mut parent: Option<ParentGraph<'_>>,
    stop: Option<PipelineStop>,
    work_control: &mut dyn WorkControl,
) -> PipelineResult<()> {
    while algorithm.next_processor < algorithm.processors.len() {
        let slot = algorithm.processors[algorithm.next_processor];
        let kind = slot.kind;
        algorithm.next_processor += 1;

        let hierarchy_aware = kind.is_hierarchy_aware();
        if hierarchy_aware && !is_root {
            break;
        }

        let size = if hierarchy_aware {
            if kind == ProcessorKind::LayerSweepCrossingMinimizerBarycenter
                && graph
                    .layerless_nodes
                    .iter()
                    .all(|node| node.nested_graph.is_none())
                && graph
                    .options
                    .consider_model_order_crossing_counter_node_influence
                    == 0.0
            {
                charge_hierarchy_work(graph, work_control)?;
                crate::p3order::sweep::minimize_single_graph_hierarchical_barycenter_with_work_control(
                    graph, work_control,
                )?;
            } else {
                charge_hierarchy_processor_work(graph, kind, work_control)?;
                execute_hierarchy_aware_processor(graph, kind, work_control)?;
            }
            actual_graph_size(graph)
        } else {
            execute_processor_with_work_control(graph, kind, work_control)?;
            actual_graph_size(graph)
        };
        if kind == ProcessorKind::HierarchicalNodeResizer
            && let Some(parent) = parent.as_mut()
        {
            transfer_nested_graph_layout_to_parent_node(graph, parent.graph, parent.node, size);
        }
        algorithm.execution.processors.push(kind);

        if hierarchy_aware || stop.is_some_and(|stop| slot_matches_stop(slot, stop)) {
            break;
        }
    }

    Ok(())
}

struct ParentGraph<'a> {
    graph: &'a mut LGraph,
    node: usize,
}

/// Owns one round's Rust-only detachment of the compound hierarchy.
///
/// Eclipse ELK keeps nested graph objects attached throughout execution. Rust needs disjoint
/// mutable owners to execute a child and update its parent at the same time, so the round stores
/// every nested graph in an arena slot. Completed children are immediately reattached before their
/// parent executes. Dropping the guard restores every still-detached graph in child-before-parent
/// order after an error or unwind.
struct DetachedCompoundGraphs<'a> {
    root: &'a mut LGraph,
    entries: &'a [GraphArenaEntry],
    slots: &'a mut [Option<Box<LGraph>>],
}

impl<'a> DetachedCompoundGraphs<'a> {
    fn new(
        root: &'a mut LGraph,
        entries: &'a [GraphArenaEntry],
        slots: &'a mut [Option<Box<LGraph>>],
    ) -> Self {
        assert_eq!(
            slots.len(),
            entries.len(),
            "the reusable graph slots must match the arena topology"
        );
        assert!(
            slots.iter().all(Option::is_none),
            "all compound graph slots must be empty between rounds"
        );

        Self {
            root,
            entries,
            slots,
        }
    }

    fn detach_all(&mut self) {
        // Arena discovery always assigns a parent before its children. Detach in that order so a
        // nested graph is still reachable from either the root or its parent's occupied slot.
        for graph_index in 1..self.entries.len() {
            let parent = self.entries[graph_index]
                .parent
                .expect("every non-root graph must have an arena parent");
            let graph = if parent.graph == 0 {
                self.root.layerless_nodes[parent.node].nested_graph.take()
            } else {
                self.slots[parent.graph]
                    .as_deref_mut()
                    .expect("a parent graph must remain detached until its children complete")
                    .layerless_nodes[parent.node]
                    .nested_graph
                    .take()
            }
            .expect("the compound graph topology must remain stable during layered execution");
            self.slots[graph_index] = Some(graph);
        }
    }

    fn execute_and_reattach(
        &mut self,
        graph_index: usize,
        algorithm: &mut GraphAlgorithm,
        stop: Option<PipelineStop>,
        work_control: &mut dyn WorkControl,
    ) -> PipelineResult<()> {
        let parent = self.entries[graph_index]
            .parent
            .expect("only nested graphs use detached execution");
        if parent.graph == 0 {
            let result = {
                let graph = self.slots[graph_index]
                    .as_deref_mut()
                    .expect("the nested graph must occupy its arena slot");
                execute_compound_algorithm_until_pause(
                    graph,
                    algorithm,
                    false,
                    Some(ParentGraph {
                        graph: self.root,
                        node: parent.node,
                    }),
                    stop,
                    work_control,
                )
            };
            let graph = self.slots[graph_index]
                .take()
                .expect("the completed graph must still occupy its arena slot");
            self.root.layerless_nodes[parent.node].nested_graph = Some(graph);
            return result;
        }

        debug_assert!(parent.graph < graph_index);
        let result = {
            let (parents, current_and_later) = self.slots.split_at_mut(graph_index);
            let parent_graph = parents[parent.graph]
                .as_deref_mut()
                .expect("the parent graph must remain detached until its turn");
            let graph = current_and_later[0]
                .as_deref_mut()
                .expect("the nested graph must occupy its arena slot");
            execute_compound_algorithm_until_pause(
                graph,
                algorithm,
                false,
                Some(ParentGraph {
                    graph: parent_graph,
                    node: parent.node,
                }),
                stop,
                work_control,
            )
        };

        let graph = self.slots[graph_index]
            .take()
            .expect("the completed graph must still occupy its arena slot");
        self.slots[parent.graph]
            .as_deref_mut()
            .expect("the parent graph must remain detached until its turn")
            .layerless_nodes[parent.node]
            .nested_graph = Some(graph);
        result
    }

    fn restore_slot(&mut self, graph_index: usize) {
        let Some(graph) = self.slots[graph_index].take() else {
            return;
        };
        let parent = self.entries[graph_index]
            .parent
            .expect("every non-root graph must have an arena parent");
        if parent.graph == 0 {
            self.root.layerless_nodes[parent.node].nested_graph = Some(graph);
        } else {
            self.slots[parent.graph]
                .as_deref_mut()
                .expect("a detached child must still have a detached parent during restoration")
                .layerless_nodes[parent.node]
                .nested_graph = Some(graph);
        }
    }
}

impl Drop for DetachedCompoundGraphs<'_> {
    fn drop(&mut self) {
        for graph_index in (1..self.entries.len()).rev() {
            self.restore_slot(graph_index);
        }
    }
}

fn execute_compound_graph_round(
    root: &mut LGraph,
    entries: &[GraphArenaEntry],
    graph_slots: &mut [Option<Box<LGraph>>],
    algorithms: &mut [GraphAlgorithm],
    stop: Option<PipelineStop>,
    work_control: &mut dyn WorkControl,
) -> PipelineResult<()> {
    let mut detached = DetachedCompoundGraphs::new(root, entries, graph_slots);
    detached.detach_all();
    for graph_index in (1..algorithms.len()).rev() {
        detached.execute_and_reattach(
            graph_index,
            &mut algorithms[graph_index],
            stop,
            work_control,
        )?;
    }
    execute_compound_algorithm_until_pause(
        detached.root,
        &mut algorithms[0],
        true,
        None,
        stop,
        work_control,
    )
}

fn execute_hierarchy_aware_processor(
    graph: &mut LGraph,
    kind: ProcessorKind,
    work_control: &mut dyn WorkControl,
) -> PipelineResult<()> {
    match kind {
        ProcessorKind::LayerSweepCrossingMinimizerBarycenter => {
            minimize_crossings_layer_sweep_hierarchical_with_work_control(
                graph,
                CrossMinType::Barycenter,
                work_control,
            )?;
        }
        ProcessorKind::LayerSweepCrossingMinimizerOneSidedGreedySwitch => {
            minimize_crossings_layer_sweep_hierarchical_with_work_control(
                graph,
                CrossMinType::OneSidedGreedySwitch,
                work_control,
            )?;
        }
        ProcessorKind::LayerSweepCrossingMinimizerTwoSidedGreedySwitch => {
            minimize_crossings_layer_sweep_hierarchical_with_work_control(
                graph,
                CrossMinType::TwoSidedGreedySwitch,
                work_control,
            )?;
        }
        _ => return Err(PipelineError::UnsupportedProcessor { kind }),
    }
    Ok(())
}

fn review_and_correct_hierarchical_processors(root: &mut LGraph) -> PipelineResult<()> {
    let root_crossing = root.options.crossing_minimization_strategy;
    let root_greedy_switch = root.options.greedy_switch_hierarchical_type;
    root.try_for_each_graph_mut(|graph| {
        if graph.options.crossing_minimization_strategy != root_crossing {
            return Err(PipelineError::UnsupportedCompoundGraph {
                reason: "child graphs must use the root hierarchy-aware crossing minimizer",
            });
        }
        graph.options.greedy_switch_hierarchical_type = root_greedy_switch;
        Ok(())
    })
}

fn build_compound_graph_arena_with_work_control(
    graph: &mut LGraph,
    work_control: &mut dyn WorkControl,
) -> PipelineResult<CompoundGraphArena> {
    charge_hierarchy_arena_plan_work(graph, work_control)?;
    Ok(CompoundGraphArena::new(graph))
}

fn transfer_nested_graph_layout_to_parent_node(
    nested_graph: &mut LGraph,
    parent: &mut LGraph,
    node_index: usize,
    size: LSize,
) {
    transfer_external_port_dummy_layout_to_parent_node(nested_graph, parent, node_index);
    let has_external_ports = nested_graph.graph_properties.external_ports;

    {
        let node = &mut parent.layerless_nodes[node_index];
        if has_external_ports {
            node.port_constraints = PortConstraints::FixedPos;
            resize_layered_node(node, size, false, true);
        } else {
            resize_layered_node(node, size, true, true);
        }
    }

    if has_external_ports {
        parent.graph_properties.non_free_ports = true;
    }
}

fn transfer_external_port_dummy_layout_to_parent_node(
    nested_graph: &mut LGraph,
    parent: &mut LGraph,
    parent_node_index: usize,
) {
    for dummy_index in 0..nested_graph.layerless_nodes.len() {
        if nested_graph.layerless_nodes[dummy_index].kind != LNodeKind::ExternalPort {
            continue;
        }
        let Some(origin_port) = &nested_graph.layerless_nodes[dummy_index].origin_port else {
            continue;
        };
        if !origin_port.belongs_to(parent) || origin_port.port.node != parent_node_index {
            continue;
        }

        let parent_port_index = origin_port.port.port;
        let port_position = external_port_position(nested_graph, dummy_index);
        let external_side = nested_graph.layerless_nodes[dummy_index].external_port_side;
        if let Some(parent_port) = parent.layerless_nodes[parent_node_index]
            .ports
            .get_mut(parent_port_index)
        {
            parent_port.position = port_position;
            parent_port.set_side(external_side);
        }
    }
}

fn external_port_position(graph: &mut LGraph, dummy_index: usize) -> LPoint {
    let dummy_size = graph.layerless_nodes[dummy_index].size;
    let external_size = graph.layerless_nodes[dummy_index].external_port_size;
    let external_side = graph.layerless_nodes[dummy_index].external_port_side;
    let border_offset = graph.layerless_nodes[dummy_index]
        .ports
        .first()
        .and_then(|port| port.border_offset)
        .unwrap_or(0.0);

    let mut port_position = LPoint {
        x: graph.layerless_nodes[dummy_index].position.x + dummy_size.width / 2.0,
        y: graph.layerless_nodes[dummy_index].position.y + dummy_size.height / 2.0,
    };

    match external_side {
        PortSide::North => {
            port_position.x += graph.padding.left + graph.offset.x - external_size.width / 2.0;
            port_position.y = -external_size.height - border_offset;
            graph.layerless_nodes[dummy_index].position.y =
                -(graph.padding.top + border_offset + graph.offset.y);
        }
        PortSide::East => {
            port_position.x =
                graph.size.width + graph.padding.left + graph.padding.right + border_offset;
            port_position.y += graph.padding.top + graph.offset.y - external_size.height / 2.0;
            graph.layerless_nodes[dummy_index].position.x =
                graph.size.width + graph.padding.right + border_offset - graph.offset.x;
        }
        PortSide::South => {
            port_position.x += graph.padding.left + graph.offset.x - external_size.width / 2.0;
            port_position.y =
                graph.size.height + graph.padding.top + graph.padding.bottom + border_offset;
            graph.layerless_nodes[dummy_index].position.y =
                graph.size.height + graph.padding.bottom + border_offset - graph.offset.y;
        }
        PortSide::West => {
            port_position.x = -external_size.width - border_offset;
            port_position.y += graph.padding.top + graph.offset.y - external_size.height / 2.0;
            graph.layerless_nodes[dummy_index].position.x =
                -(graph.padding.left + border_offset + graph.offset.x);
        }
        PortSide::Undefined => {}
    }

    port_position
}

#[cfg(test)]
mod tests {
    use super::super::hierarchy_work::hierarchy_arena_plan_work_units;
    use super::super::tests::{BudgetWorkControl, branched_compound_graph, deep_compound_chain};
    use super::*;
    use crate::graph::LNode;
    use crate::options::LayeredOptions;
    use crate::work::WorkError;

    #[test]
    fn compound_arena_stores_one_parent_and_reusable_slot_per_graph() {
        for graph_count in [8usize, 16, 32, 64, 128] {
            let graph = deep_compound_chain(graph_count);
            let arena = CompoundGraphArena::new(&graph);
            let parent_links = arena
                .entries
                .iter()
                .filter(|entry| entry.parent.is_some())
                .count();

            assert_eq!(arena.entries.len(), graph_count);
            assert_eq!(arena.algorithms.len(), graph_count);
            assert_eq!(arena.graph_slots.len(), graph_count);
            assert!(arena.graph_slots.iter().all(Option::is_none));
            assert_eq!(parent_links, graph_count - 1);
        }
    }

    #[test]
    fn compound_arena_preserves_official_reverse_discovery_order() {
        let root = branched_compound_graph();
        let arena = CompoundGraphArena::new(&root);
        let graph_ids = arena
            .algorithms
            .iter()
            .rev()
            .map(|algorithm| algorithm.execution.graph_id.as_str())
            .collect::<Vec<_>>();

        assert_eq!(
            graph_ids,
            [
                "first-grandchild",
                "second-grandchild",
                "second-child",
                "first-child",
                "root",
            ]
        );
    }

    #[test]
    fn compound_round_reattaches_the_hierarchy_when_a_child_processor_fails() {
        let options = LayeredOptions::default();
        let child = LGraph::new("child", options.clone());
        let mut holder = LNode::new("holder", 1.0, 1.0, None);
        holder.nested_graph = Some(Box::new(child));
        let mut root = LGraph::new("root", options);
        root.layerless_nodes.push(holder);
        let mut arena = CompoundGraphArena::new(&root);
        let child_index = arena
            .algorithms
            .iter()
            .position(|algorithm| algorithm.execution.graph_id == "child")
            .unwrap();
        arena.algorithms[child_index].processors = vec![ProcessorSlot {
            phase: None,
            kind: ProcessorKind::CommentPreprocessor,
        }];
        let mut work_control = NoopWorkControl;

        assert_eq!(
            execute_compound_graph_round(
                &mut root,
                &arena.entries,
                &mut arena.graph_slots,
                &mut arena.algorithms,
                None,
                &mut work_control,
            ),
            Err(PipelineError::UnsupportedProcessor {
                kind: ProcessorKind::CommentPreprocessor,
            })
        );
        assert_eq!(
            root.layerless_nodes[0]
                .nested_graph
                .as_deref()
                .map(|graph| graph.id.as_str()),
            Some("child")
        );
        assert!(arena.graph_slots.iter().all(Option::is_none));
    }

    #[test]
    fn compound_round_reattaches_the_complete_hierarchy_when_work_control_panics() {
        struct PanicOnCharge;

        impl WorkControl for PanicOnCharge {
            fn check(&mut self, _units: usize) -> Result<(), WorkError> {
                Ok(())
            }

            fn charge(&mut self, _units: usize) -> Result<(), WorkError> {
                panic!("injected work-control panic")
            }
        }

        let mut root = deep_compound_chain(3);
        let mut arena = CompoundGraphArena::new(&root);
        for algorithm in &mut arena.algorithms {
            algorithm.processors.clear();
        }
        let grandchild_index = arena
            .algorithms
            .iter()
            .position(|algorithm| algorithm.execution.graph_id == "graph-2")
            .unwrap();
        arena.algorithms[grandchild_index].processors = vec![ProcessorSlot {
            phase: None,
            kind: ProcessorKind::DirectionPreprocessor,
        }];
        let mut work_control = PanicOnCharge;

        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = execute_compound_graph_round(
                &mut root,
                &arena.entries,
                &mut arena.graph_slots,
                &mut arena.algorithms,
                None,
                &mut work_control,
            );
        }));

        assert!(result.is_err());
        let child = root.layerless_nodes[0]
            .nested_graph
            .as_deref()
            .expect("the first detached graph must be restored during unwind");
        assert_eq!(child.id, "graph-1");
        let grandchild = child.layerless_nodes[0]
            .nested_graph
            .as_deref()
            .expect("the deepest detached graph must be restored during unwind");
        assert_eq!(grandchild.id, "graph-2");
        assert!(arena.graph_slots.iter().all(Option::is_none));
    }

    #[test]
    fn compound_round_restores_already_detached_graphs_when_detachment_panics() {
        let mut root = deep_compound_chain(3);
        let mut arena = CompoundGraphArena::new(&root);
        let grandchild_index = arena
            .algorithms
            .iter()
            .position(|algorithm| algorithm.execution.graph_id == "graph-2")
            .unwrap();
        arena.entries[grandchild_index]
            .parent
            .as_mut()
            .expect("the grandchild must have an arena parent")
            .node = usize::MAX;
        let mut work_control = NoopWorkControl;

        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = execute_compound_graph_round(
                &mut root,
                &arena.entries,
                &mut arena.graph_slots,
                &mut arena.algorithms,
                None,
                &mut work_control,
            );
        }));

        assert!(result.is_err());
        let child = root.layerless_nodes[0]
            .nested_graph
            .as_deref()
            .expect("the graph detached before the panic must be restored");
        assert_eq!(child.id, "graph-1");
        assert_eq!(
            child.layerless_nodes[0]
                .nested_graph
                .as_deref()
                .map(|graph| graph.id.as_str()),
            Some("graph-2")
        );
        assert!(arena.graph_slots.iter().all(Option::is_none));
    }

    #[test]
    fn compound_round_reuses_the_arena_graph_slots() {
        let mut root = deep_compound_chain(8);
        let mut arena = CompoundGraphArena::new(&root);
        for algorithm in &mut arena.algorithms {
            algorithm.processors.clear();
        }
        let slots_ptr = arena.graph_slots.as_ptr();
        let slots_capacity = arena.graph_slots.capacity();
        let mut work_control = NoopWorkControl;

        for _ in 0..2 {
            execute_compound_graph_round(
                &mut root,
                &arena.entries,
                &mut arena.graph_slots,
                &mut arena.algorithms,
                None,
                &mut work_control,
            )
            .unwrap();
            assert!(arena.graph_slots.iter().all(Option::is_none));
            assert_eq!(arena.graph_slots.as_ptr(), slots_ptr);
            assert_eq!(arena.graph_slots.capacity(), slots_capacity);
        }
    }

    #[test]
    fn compound_arena_plan_rejects_before_materializing_the_index() {
        let mut graph = deep_compound_chain(32);
        let required = hierarchy_arena_plan_work_units(&graph).unwrap();

        let mut below = BudgetWorkControl::new(required - 1);
        assert!(matches!(
            build_compound_graph_arena_with_work_control(&mut graph, &mut below),
            Err(PipelineError::Work(WorkError::Interrupted))
        ));
        assert_eq!(below.charged, 0);
        assert_eq!(below.remaining, required - 1);

        let mut exact = BudgetWorkControl::new(required);
        let exact_arena =
            build_compound_graph_arena_with_work_control(&mut graph, &mut exact).unwrap();
        assert_eq!(exact_arena.entries.len(), 32);
        assert_eq!(exact_arena.graph_slots.len(), 32);
        assert!(exact_arena.graph_slots.iter().all(Option::is_none));
        assert_eq!(exact.charged, required);
        assert_eq!(exact.remaining, 0);

        let mut above = BudgetWorkControl::new(required + 1);
        let above_arena =
            build_compound_graph_arena_with_work_control(&mut graph, &mut above).unwrap();
        assert_eq!(above_arena.entries, exact_arena.entries);
        assert_eq!(above_arena.algorithms, exact_arena.algorithms);
        assert_eq!(above_arena.graph_slots.len(), exact_arena.graph_slots.len());
        assert_eq!(above.charged, required);
        assert_eq!(above.remaining, 1);
    }
}
