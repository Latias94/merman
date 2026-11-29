use super::{
    FcoseRandomPolicy, IndexedAlignmentConstraint, IndexedCompound, IndexedEdge,
    IndexedFcoseOptions, IndexedGraph, IndexedNode, IndexedRelativePlacementConstraint,
    layout_indexed_with_random_policy,
};
use crate::algo::FcoseOptions;
use crate::error::Result;
use crate::graph::{Graph, LayoutResult, Point};
use rustc_hash::FxHashMap;

pub fn layout(graph: &Graph, opts: &FcoseOptions) -> Result<LayoutResult> {
    layout_with_random_policy(graph, opts, FcoseRandomPolicy::xorshift(opts.random_seed))
}

/// Lay out a graph with an explicit random policy while preserving [`FcoseOptions`]' stable
/// struct-literal API.
pub fn layout_with_random_policy(
    graph: &Graph,
    opts: &FcoseOptions,
    random_policy: FcoseRandomPolicy,
) -> Result<LayoutResult> {
    graph.validate()?;

    let (indexed_graph, indexed_opts) = graph_to_indexed(graph, opts);
    let indexed = layout_indexed_with_random_policy(&indexed_graph, &indexed_opts, random_policy)?;

    let mut positions: std::collections::BTreeMap<String, Point> =
        std::collections::BTreeMap::new();
    for (idx, n) in graph.nodes.iter().enumerate() {
        if let Some(p) = indexed.node_positions.get(idx).copied() {
            positions.insert(n.id.clone(), p);
        }
    }
    for (idx, c) in graph.compounds.iter().enumerate() {
        if let Some(p) = indexed.compound_positions.get(idx).copied() {
            positions.insert(c.id.clone(), p);
        }
    }

    Ok(LayoutResult { positions })
}

fn graph_to_indexed(graph: &Graph, opts: &FcoseOptions) -> (IndexedGraph, IndexedFcoseOptions) {
    let mut node_id_to_idx: FxHashMap<&str, usize> = FxHashMap::default();
    node_id_to_idx.reserve(graph.nodes.len().saturating_mul(2));
    let mut compound_id_to_idx: FxHashMap<&str, usize> = FxHashMap::default();
    compound_id_to_idx.reserve(graph.compounds.len().saturating_mul(2));
    let mut element_id_to_idx: FxHashMap<&str, usize> = FxHashMap::default();
    element_id_to_idx.reserve((graph.nodes.len() + graph.compounds.len()).saturating_mul(2));

    for (idx, n) in graph.nodes.iter().enumerate() {
        node_id_to_idx.insert(n.id.as_str(), idx);
        element_id_to_idx.insert(n.id.as_str(), idx);
    }
    for (idx, c) in graph.compounds.iter().enumerate() {
        compound_id_to_idx.insert(c.id.as_str(), idx);
        element_id_to_idx.insert(c.id.as_str(), graph.nodes.len() + idx);
    }

    let indexed_graph = IndexedGraph {
        nodes: graph
            .nodes
            .iter()
            .map(|n| IndexedNode {
                parent: n
                    .parent
                    .as_deref()
                    .and_then(|p| compound_id_to_idx.get(p).copied()),
                width: n.width,
                height: n.height,
                x: n.x,
                y: n.y,
                bounds_extras: n.bounds_extras,
            })
            .collect(),
        edges: graph
            .edges
            .iter()
            .filter_map(|e| {
                let source = node_id_to_idx.get(e.source.as_str()).copied()?;
                let target = node_id_to_idx.get(e.target.as_str()).copied()?;
                Some(IndexedEdge {
                    source,
                    target,
                    label_width: e.label_width,
                    label_height: e.label_height,
                    source_anchor: e.source_anchor,
                    target_anchor: e.target_anchor,
                    curve_style_segments: false,
                    ideal_length: e.ideal_length,
                    elasticity: e.elasticity,
                })
            })
            .collect(),
        compounds: graph
            .compounds
            .iter()
            .map(|c| IndexedCompound {
                parent: c
                    .parent
                    .as_deref()
                    .and_then(|p| compound_id_to_idx.get(p).copied()),
            })
            .collect(),
    };

    let indexed_opts = IndexedFcoseOptions {
        random_seed: opts.random_seed,
        random_seed_offset: opts.random_seed_offset,
        rerun: opts.rerun,
        randomize: opts.randomize,
        node_separation: opts.node_separation,
        num_iter: opts.num_iter,
        default_edge_length: opts.default_edge_length,
        alignment_constraint: opts.alignment_constraint.as_ref().map(|a| {
            IndexedAlignmentConstraint {
                horizontal: map_string_align_lists(&a.horizontal, &element_id_to_idx),
                vertical: map_string_align_lists(&a.vertical, &element_id_to_idx),
            }
        }),
        relative_placement_constraint: opts
            .relative_placement_constraint
            .iter()
            .map(|r| IndexedRelativePlacementConstraint {
                left: r
                    .left
                    .as_deref()
                    .and_then(|id| element_id_to_idx.get(id).copied()),
                right: r
                    .right
                    .as_deref()
                    .and_then(|id| element_id_to_idx.get(id).copied()),
                top: r
                    .top
                    .as_deref()
                    .and_then(|id| element_id_to_idx.get(id).copied()),
                bottom: r
                    .bottom
                    .as_deref()
                    .and_then(|id| element_id_to_idx.get(id).copied()),
                gap: r.gap,
            })
            .collect(),
        compound_padding: opts.compound_padding,
        relocate_center: opts.relocate_center,
    };

    (indexed_graph, indexed_opts)
}

fn map_string_align_lists(
    groups: &[Vec<String>],
    element_id_to_idx: &FxHashMap<&str, usize>,
) -> Vec<Vec<usize>> {
    let mut out: Vec<Vec<usize>> = Vec::new();
    for g in groups {
        let idxs: Vec<usize> = g
            .iter()
            .filter_map(|id| element_id_to_idx.get(id.as_str()).copied())
            .collect();
        if idxs.len() > 1 {
            out.push(idxs);
        }
    }
    out
}
