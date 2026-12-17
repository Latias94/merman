//! Model accounting independent of source construction and output execution.

#[cfg(any(
    feature = "diagram-flowchart",
    feature = "diagram-swimlane",
    feature = "diagram-agentflow"
))]
use super::FlowchartComplexity;
#[cfg(feature = "diagram-mindmap")]
use super::MindmapComplexity;
use super::ModelComplexity;
#[cfg(feature = "diagram-sequence")]
use super::SequenceComplexity;
#[cfg(feature = "diagram-treemap")]
use super::TreemapComplexity;
#[cfg(feature = "diagram-zenuml")]
use super::ZenumlComplexity;
#[cfg(feature = "diagram-class")]
use super::class_namespace_depth;
#[cfg(feature = "diagram-block")]
use super::model_complexity_from_block;
#[cfg(feature = "diagram-kanban")]
use super::model_complexity_from_kanban_semantic;
#[cfg(feature = "diagram-c4")]
use crate::families::c4::C4DiagramModel;
#[cfg(feature = "diagram-er")]
use crate::families::er::ErDiagramModel;
#[cfg(feature = "diagram-ishikawa")]
use crate::families::ishikawa::IshikawaDiagramModel;
#[cfg(feature = "diagram-radar")]
use crate::families::radar::RadarDiagramModel;
#[cfg(any(
    feature = "diagram-architecture",
    feature = "diagram-c4",
    feature = "diagram-er"
))]
use std::collections::HashMap;

pub fn model_complexity_from_semantic_model(
    model: &crate::SemanticDiagramModel,
) -> ModelComplexity {
    match *model {
        crate::SemanticDiagramModel::Error(ref model) => ModelComplexity::from_serializable(model),
        #[cfg(feature = "diagram-agentflow")]
        crate::SemanticDiagramModel::Agentflow(ref model) => {
            ModelComplexity::from_serializable(model)
        }
        #[cfg(feature = "diagram-git-graph")]
        crate::SemanticDiagramModel::GitGraph(ref model) => {
            ModelComplexity::from_serializable(model)
        }
        #[cfg(feature = "diagram-class")]
        crate::SemanticDiagramModel::Class(ref model) => {
            let mut complexity = ModelComplexity::from_serializable(model);
            complexity.nesting_depth = complexity
                .nesting_depth
                .max(class_namespace_depth(&model.namespaces));
            complexity
        }
        #[cfg(any(
            feature = "diagram-flowchart",
            feature = "diagram-swimlane",
            feature = "diagram-agentflow"
        ))]
        crate::SemanticDiagramModel::Flowchart(ref model) => {
            FlowchartComplexity::from_model(model).as_model_complexity()
        }
        #[cfg(feature = "diagram-sequence")]
        crate::SemanticDiagramModel::Sequence(ref model) => {
            SequenceComplexity::from_model(model).as_model_complexity()
        }
        #[cfg(feature = "diagram-state")]
        crate::SemanticDiagramModel::State(ref model) => model.model_complexity(),
        #[cfg(feature = "diagram-cynefin")]
        crate::SemanticDiagramModel::Cynefin(ref model) => {
            ModelComplexity::from_serializable(model)
        }
        #[cfg(feature = "diagram-info")]
        crate::SemanticDiagramModel::Info(ref model) => ModelComplexity::from_serializable(model),
        #[cfg(feature = "diagram-pie")]
        crate::SemanticDiagramModel::Pie(ref model) => ModelComplexity::from_serializable(model),
        #[cfg(feature = "diagram-packet")]
        crate::SemanticDiagramModel::Packet(ref model) => ModelComplexity::from_serializable(model),
        #[cfg(feature = "diagram-tree-view")]
        crate::SemanticDiagramModel::TreeView(ref model) => {
            ModelComplexity::from_serializable(model)
        }
        #[cfg(feature = "diagram-json")]
        crate::SemanticDiagramModel::Json(ref model) => model.model_complexity(),
        #[cfg(feature = "diagram-quadrant-chart")]
        crate::SemanticDiagramModel::QuadrantChart(ref model) => {
            ModelComplexity::from_serializable(model)
        }
        #[cfg(feature = "diagram-radar")]
        crate::SemanticDiagramModel::Radar(ref model) => model_complexity_from_radar(model),
        #[cfg(feature = "diagram-sankey")]
        crate::SemanticDiagramModel::Sankey(ref model) => ModelComplexity::from_serializable(model),
        #[cfg(feature = "diagram-venn")]
        crate::SemanticDiagramModel::Venn(ref model) => ModelComplexity::from_serializable(model),
        #[cfg(feature = "diagram-er")]
        crate::SemanticDiagramModel::Er(ref model) => {
            let mut complexity = ModelComplexity::from_serializable(model);
            complexity.nesting_depth = complexity.nesting_depth.max(er_subgraph_depth(model));
            complexity
        }
        #[cfg(feature = "diagram-architecture")]
        crate::SemanticDiagramModel::Architecture(ref model) => {
            let mut complexity = ModelComplexity::from_serializable(model);
            let depth = flat_parent_nesting_depth(
                model
                    .groups
                    .iter()
                    .map(|group| (group.id.as_str(), group.in_group.as_deref())),
                model
                    .nodes
                    .iter()
                    .filter_map(|node| node.in_group.as_deref()),
            );
            complexity.nesting_depth = complexity.nesting_depth.max(depth);
            complexity
        }
        #[cfg(feature = "diagram-gantt")]
        crate::SemanticDiagramModel::Gantt(ref model) => ModelComplexity::from_serializable(model),
        #[cfg(feature = "diagram-c4")]
        crate::SemanticDiagramModel::C4(ref model) => {
            let mut complexity = ModelComplexity::from_serializable(model);
            complexity.nesting_depth = complexity.nesting_depth.max(c4_boundary_depth(model));
            complexity
        }
        #[cfg(feature = "diagram-block")]
        crate::SemanticDiagramModel::Block(ref model) => model_complexity_from_block(model),
        #[cfg(feature = "diagram-kanban")]
        crate::SemanticDiagramModel::Kanban(ref model) => {
            model_complexity_from_kanban_semantic(model)
        }
        #[cfg(feature = "diagram-mindmap")]
        crate::SemanticDiagramModel::Mindmap(ref model) => {
            MindmapComplexity::from_semantic_model(model).as_model_complexity()
        }
        #[cfg(feature = "diagram-xychart")]
        crate::SemanticDiagramModel::XyChart(ref model) => {
            ModelComplexity::from_serializable(model)
        }
        #[cfg(feature = "diagram-ishikawa")]
        crate::SemanticDiagramModel::Ishikawa(ref model) => {
            IshikawaComplexity::from_model(model).as_model_complexity()
        }
        #[cfg(feature = "diagram-treemap")]
        crate::SemanticDiagramModel::Treemap(ref model) => {
            TreemapComplexity::from_model(model).as_model_complexity()
        }
        #[cfg(feature = "diagram-requirement")]
        crate::SemanticDiagramModel::Requirement(ref model) => {
            ModelComplexity::from_requirement(model)
        }
        #[cfg(feature = "diagram-usecase")]
        crate::SemanticDiagramModel::Usecase(ref model) => {
            ModelComplexity::from_serializable(model)
        }
        #[cfg(feature = "diagram-event-modeling")]
        crate::SemanticDiagramModel::EventModeling(ref model) => {
            ModelComplexity::from_serializable(model)
        }
        #[cfg(feature = "diagram-wardley")]
        crate::SemanticDiagramModel::Wardley(ref model) => {
            ModelComplexity::from_serializable(model)
        }
        #[cfg(feature = "diagram-railroad")]
        crate::SemanticDiagramModel::Railroad(ref model) => {
            ModelComplexity::from_serializable(model)
        }
        #[cfg(feature = "diagram-zenuml")]
        crate::SemanticDiagramModel::Zenuml(ref model) => {
            ZenumlComplexity::from_model(model).as_model_complexity()
        }
        #[cfg(feature = "diagram-journey")]
        crate::SemanticDiagramModel::Journey(ref model) => {
            ModelComplexity::from_serializable(model)
        }
        #[cfg(feature = "diagram-timeline")]
        crate::SemanticDiagramModel::Timeline(ref model) => {
            ModelComplexity::from_serializable(model)
        }
    }
}

#[cfg(feature = "diagram-er")]
/// Counts the semantic projection, which retains member names but no source occurrence types.
/// A colliding entity key takes precedence. A referenced subgraph name may stand for multiple
/// nested occurrences because the parser retains only the first membership for a name.
pub(super) fn er_subgraph_depth(model: &ErDiagramModel) -> usize {
    let mut indices = HashMap::with_capacity(model.subgraphs.len());
    let mut occurrences = Vec::<usize>::new();
    for group in &model.subgraphs {
        let index = *indices.entry(group.id.as_str()).or_insert_with(|| {
            let index = occurrences.len();
            occurrences.push(0);
            index
        });
        occurrences[index] += 1;
    }

    let mut parents = vec![Vec::new(); occurrences.len()];
    for group in &model.subgraphs {
        let parent = indices[group.id.as_str()];
        for member in &group.nodes {
            if !model.entities.contains_key(member.as_str())
                && let Some(&child) = indices.get(member.as_str())
            {
                parents[child].push(parent);
            }
        }
    }
    let weights: Vec<_> = occurrences
        .into_iter()
        .zip(&parents)
        .map(|(count, parents)| if parents.is_empty() { 1 } else { count })
        .collect();
    weighted_ancestor_depths(&parents, &weights)
        .into_iter()
        .max()
        .unwrap_or(0)
}

#[cfg(feature = "diagram-c4")]
/// Each alias has a zero-weight vertex linking to its boundary occurrences so a reference
/// picks up the deepest occurrence without expanding every reference into multiple edges.
pub(super) fn c4_boundary_depth(model: &C4DiagramModel) -> usize {
    let mut parents = vec![Vec::new(); model.boundaries.len()];
    let mut aliases = HashMap::with_capacity(model.boundaries.len());
    for (index, boundary) in model.boundaries.iter().enumerate() {
        let alias = *aliases.entry(boundary.alias.as_str()).or_insert_with(|| {
            let alias = parents.len();
            parents.push(Vec::new());
            alias
        });
        parents[alias].push(index);
    }
    let resolve_boundary_parent = |name: &str| {
        if name.is_empty() {
            None
        } else {
            aliases.get(name).copied()
        }
    };
    for (index, boundary) in model.boundaries.iter().enumerate() {
        if let Some(parent) = resolve_boundary_parent(&boundary.parent_boundary) {
            parents[index].push(parent);
        }
    }
    let mut weights = vec![1; model.boundaries.len()];
    weights.resize(parents.len(), 0);
    let depths = weighted_ancestor_depths(&parents, &weights);
    let shape_depths = model.shapes.iter().filter_map(|shape| {
        aliases
            .get(shape.parent_boundary.as_str())
            .copied()
            .map(|parent| depths[parent].saturating_add(1))
    });
    depths
        .iter()
        .copied()
        .chain(shape_depths)
        .max()
        .unwrap_or(0)
}

#[cfg(any(feature = "diagram-c4", feature = "diagram-er"))]
/// Iterative Tarjan traversal finishes strongly connected components in dependency order.
/// Charge each component's total weight plus its deepest external ancestor path.
fn weighted_ancestor_depths(parents: &[Vec<usize>], weights: &[usize]) -> Vec<usize> {
    let mut discovery = vec![0usize; parents.len()];
    let mut lowlink = vec![0usize; parents.len()];
    let mut depths = vec![None; parents.len()];
    let mut active = Vec::new();
    let mut frames = Vec::new();
    let mut next_order = 1usize;

    for start in 0..parents.len() {
        if discovery[start] != 0 {
            continue;
        }
        frames.push((start, parents[start].iter()));
        while let Some((node, edges)) = frames.last_mut() {
            let node = *node;
            if discovery[node] == 0 {
                discovery[node] = next_order;
                lowlink[node] = next_order;
                next_order += 1;
                active.push(node);
            }
            if let Some(&parent) = edges.next() {
                if discovery[parent] == 0 {
                    frames.push((parent, parents[parent].iter()));
                } else if depths[parent].is_none() {
                    lowlink[node] = lowlink[node].min(discovery[parent]);
                }
                continue;
            }

            frames.pop();
            if let Some(&(child, _)) = frames.last() {
                lowlink[child] = lowlink[child].min(lowlink[node]);
            }
            if lowlink[node] != discovery[node] {
                continue;
            }

            let mut component_start = active.len();
            let mut component_weight = 0usize;
            let mut ancestor_depth = 0;
            loop {
                component_start -= 1;
                let member = active[component_start];
                component_weight = component_weight.saturating_add(weights[member]);
                for &parent in &parents[member] {
                    ancestor_depth = ancestor_depth.max(depths[parent].unwrap_or(0));
                }
                if member == node {
                    break;
                }
            }
            let depth = component_weight.saturating_add(ancestor_depth);
            for member in active.drain(component_start..) {
                depths[member] = Some(depth);
            }
        }
    }
    depths.into_iter().map(Option::unwrap_or_default).collect()
}

#[cfg(feature = "diagram-architecture")]
pub(super) fn flat_parent_nesting_depth<'a>(
    groups: impl Iterator<Item = (&'a str, Option<&'a str>)> + Clone,
    leaf_parents: impl Iterator<Item = &'a str>,
) -> usize {
    let indices: HashMap<_, _> = groups
        .clone()
        .enumerate()
        .map(|(index, (id, _))| (id, index))
        .collect();
    let parents: Vec<_> = groups
        .map(|(_, parent)| parent.and_then(|parent| indices.get(parent).copied()))
        .collect();
    let depths = parent_chain_depths(&parents);
    let leaf_depths = leaf_parents
        .filter_map(|parent| indices.get(parent))
        .map(|&index| depths[index].saturating_add(1));
    depths.iter().copied().chain(leaf_depths).max().unwrap_or(0)
}

#[cfg(feature = "diagram-architecture")]
/// Counts distinct nodes along each parent chain, stopping at the first repeated node.
fn parent_chain_depths(parents: &[Option<usize>]) -> Vec<usize> {
    const VISITING: usize = usize::MAX;
    let mut depths = vec![0; parents.len()];
    let mut path = Vec::new();
    for start in 0..parents.len() {
        if depths[start] != 0 {
            continue;
        }
        let mut cursor = Some(start);
        let mut depth = loop {
            let Some(index) = cursor else { break 0 };
            match depths[index] {
                0 => {
                    depths[index] = VISITING;
                    path.push(index);
                    cursor = parents[index];
                }
                VISITING => {
                    let cycle_depth =
                        path.iter().rev().take_while(|&&node| node != index).count() + 1;
                    for member in path.drain(path.len() - cycle_depth..) {
                        depths[member] = cycle_depth;
                    }
                    break cycle_depth;
                }
                known => break known,
            }
        };
        while let Some(index) = path.pop() {
            depth = depth.saturating_add(1);
            depths[index] = depth;
        }
    }
    depths
}

#[cfg(feature = "diagram-radar")]
pub fn model_complexity_from_radar(model: &RadarDiagramModel) -> ModelComplexity {
    let common_text_bytes = [
        model.title.as_deref(),
        model.acc_title.as_deref(),
        model.acc_descr.as_deref(),
        Some(model.options.graticule.as_str()),
    ]
    .into_iter()
    .flatten()
    .fold(0usize, |total, value| total.saturating_add(value.len()));
    let axis_text_bytes = model.axes.iter().fold(0usize, |total, axis| {
        total
            .saturating_add(axis.name.len())
            .saturating_add(axis.label.len())
    });
    let (curve_items, curve_text_bytes) =
        model
            .curves
            .iter()
            .fold((0usize, 0usize), |(items, text_bytes), curve| {
                (
                    items.saturating_add(curve.entries.len()),
                    text_bytes
                        .saturating_add(curve.name.len())
                        .saturating_add(curve.label.len()),
                )
            });
    ModelComplexity::new(
        model
            .axes
            .len()
            .saturating_add(model.curves.len())
            .saturating_add(curve_items),
        common_text_bytes
            .saturating_add(axis_text_bytes)
            .saturating_add(curve_text_bytes),
        0,
    )
}

/// Computes Ishikawa model complexity iteratively without growing the stack with cause depth.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg(feature = "diagram-ishikawa")]
pub struct IshikawaComplexity {
    pub nodes: usize,
    pub label_bytes: usize,
    pub nesting_depth: usize,
}

#[cfg(feature = "diagram-ishikawa")]
impl IshikawaComplexity {
    pub fn from_model(model: &IshikawaDiagramModel) -> Self {
        let mut complexity = Self {
            nodes: 0,
            label_bytes: [
                model.acc_title.as_deref(),
                model.acc_descr.as_deref(),
                model.title.as_deref(),
            ]
            .into_iter()
            .flatten()
            .fold(0usize, |total, value| total.saturating_add(value.len())),
            nesting_depth: 0,
        };
        let Some(root) = model.root.and_then(|id| model.nodes.get(id)) else {
            return complexity;
        };

        let mut pending = vec![(root, 0usize)];
        let mut visited = vec![false; model.nodes.len()];
        if let Some(root) = model.root {
            visited[root] = true;
        }
        while let Some((node, depth)) = pending.pop() {
            complexity.nodes = complexity.nodes.saturating_add(1);
            complexity.label_bytes = complexity.label_bytes.saturating_add(node.text.len());
            complexity.nesting_depth = complexity.nesting_depth.max(depth);
            for child in node.children.iter().rev() {
                if let Some(record) = model.nodes.get(*child)
                    && !visited[*child]
                {
                    visited[*child] = true;
                    pending.push((record, depth.saturating_add(1)));
                }
            }
        }
        complexity
    }

    pub fn as_model_complexity(self) -> ModelComplexity {
        ModelComplexity::new(self.nodes, self.label_bytes, self.nesting_depth)
    }
}

#[cfg(all(
    test,
    any(
        feature = "diagram-architecture",
        feature = "diagram-c4",
        feature = "diagram-er"
    )
))]
mod flat_nesting_tests {
    use super::*;
    use crate::SemanticDiagramModel;
    use crate::resources::{InputResourceLimitId, InputResourcePolicy, ResourceProfile};

    fn assert_nesting<T: serde::Serialize>(
        build: impl Fn(usize, Option<usize>, bool, bool) -> T,
        wrap: impl Fn(T) -> SemanticDiagramModel,
        with_leaves: bool,
    ) {
        let policy = InputResourcePolicy::for_profile(ResourceProfile::Constrained);
        let limit = InputResourceLimitId::MaxModelNestingDepth;
        let max = policy.value(limit).unwrap();
        assert_eq!(max, 128);
        let mut cases = vec![
            (max, None, false, false, max),
            (max + 1, None, false, false, max + 1),
            (max + 1, Some(1), false, false, max + 1),
            (10_000, None, true, false, 10_000),
            (10_000, Some(9_999), true, false, 10_000),
        ];
        if with_leaves {
            cases.push((max, None, false, true, max + 1));
        }
        for (count, cycle_parent, reverse, leaf, expected) in cases {
            let model = build(count, cycle_parent, reverse, leaf);
            let serialized = ModelComplexity::from_serializable(&model);
            let complexity = model_complexity_from_semantic_model(&wrap(model));
            assert!(serialized.nesting_depth < max);
            assert_eq!(
                complexity,
                ModelComplexity::new(serialized.items, serialized.text_bytes, expected),
                "count={count}, cycle_parent={cycle_parent:?}, reverse={reverse}, leaf={leaf}",
            );
            if count > max + 1 {
                continue;
            }
            if expected <= max {
                assert!(policy.check_model_complexity(complexity).is_ok());
            } else {
                let error = policy.check_model_complexity(complexity).unwrap_err();
                assert_eq!(
                    (error.limit, error.actual, error.max),
                    (limit.as_str(), expected, max)
                );
            }
        }
    }

    #[cfg(any(feature = "diagram-architecture", feature = "diagram-c4"))]
    fn parent_links(
        count: usize,
        cycle_parent: Option<usize>,
    ) -> impl Iterator<Item = (String, Option<String>)> {
        (0..count).map(move |index| {
            let parent = index.checked_sub(1).or(cycle_parent);
            (index.to_string(), parent.map(|index| index.to_string()))
        })
    }

    #[cfg(feature = "diagram-c4")]
    #[test]
    fn c4_counts_boundary_chains_and_shapes() {
        use crate::families::c4::{C4Boundary, C4DiagramModel, C4Shape};

        assert_nesting(
            |count, cycle_parent, reverse, leaf| {
                let mut model: C4DiagramModel = serde_json::from_str("{}").unwrap();
                model.boundaries = parent_links(count, cycle_parent)
                    .map(|(alias, parent)| C4Boundary {
                        alias,
                        parent_boundary: parent.unwrap_or_default(),
                        ..Default::default()
                    })
                    .collect();
                if reverse {
                    model.boundaries.reverse();
                }
                if leaf {
                    model.shapes.push(C4Shape {
                        alias: "shape".into(),
                        parent_boundary: (count - 1).to_string(),
                        ..Default::default()
                    });
                }
                model
            },
            SemanticDiagramModel::C4,
            true,
        );
    }

    #[cfg(feature = "diagram-er")]
    fn er_chain(count: usize) -> ErDiagramModel {
        use crate::families::er::ErSubgraph;

        ErDiagramModel {
            subgraphs: (0..count)
                .map(|index| ErSubgraph {
                    id: index.to_string(),
                    nodes: (index + 1 < count)
                        .then(|| (index + 1).to_string())
                        .into_iter()
                        .collect(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    #[cfg(feature = "diagram-er")]
    #[test]
    fn er_counts_nested_subgraph_memberships() {
        assert_nesting(
            |count, cycle_parent, reverse, _| {
                let mut model = er_chain(count);
                if let Some(parent) = cycle_parent {
                    model.subgraphs[parent].nodes.push("0".into());
                }
                if reverse {
                    model.subgraphs.reverse();
                }
                model
            },
            SemanticDiagramModel::Er,
            false,
        );
    }

    #[cfg(feature = "diagram-er")]
    #[test]
    fn er_entities_named_after_sibling_groups_do_not_create_nesting() {
        use crate::families::er::ErEntity;

        let mut model = er_chain(129);
        for group in &model.subgraphs {
            for member in &group.nodes {
                model.entities.insert(
                    member.clone(),
                    ErEntity {
                        id: format!("entity-{member}"),
                        label: member.clone(),
                        ..Default::default()
                    },
                );
            }
        }
        assert_eq!(er_subgraph_depth(&model), 1);
        let serialized = ModelComplexity::from_serializable(&model);
        let complexity = model_complexity_from_semantic_model(&SemanticDiagramModel::Er(model));
        assert_eq!(complexity, serialized);
        assert!(
            InputResourcePolicy::for_profile(ResourceProfile::Constrained)
                .check_model_complexity(complexity)
                .is_ok()
        );
    }

    #[cfg(feature = "diagram-er")]
    #[test]
    fn er_counts_duplicate_occurrences_hidden_by_membership_deduplication() {
        use crate::families::er::ErSubgraph;

        let mut model = ErDiagramModel {
            subgraphs: vec![
                ErSubgraph {
                    id: "G".into(),
                    ..Default::default()
                };
                129
            ],
            ..Default::default()
        };
        assert_eq!(er_subgraph_depth(&model), 1);
        model.subgraphs[1].nodes.push("G".into());
        assert_er_rejects_depth_129(model);
    }

    #[cfg(feature = "diagram-er")]
    #[test]
    fn er_uses_the_deepest_parent_in_both_group_orders() {
        let mut model = er_chain(129);
        model.subgraphs[128].id = "X".into();
        model.subgraphs[127].nodes = vec!["X".into()];
        model.subgraphs[0].nodes.push("X".into());
        assert_er_rejects_depth_129(model.clone());
        model.subgraphs.reverse();
        assert_er_rejects_depth_129(model);
    }

    #[cfg(feature = "diagram-er")]
    fn assert_er_rejects_depth_129(model: ErDiagramModel) {
        let complexity = model_complexity_from_semantic_model(&SemanticDiagramModel::Er(model));
        assert_eq!(complexity.nesting_depth, 129);
        let error = InputResourcePolicy::for_profile(ResourceProfile::Constrained)
            .check_model_complexity(complexity)
            .unwrap_err();
        assert_eq!(
            error.limit,
            InputResourceLimitId::MaxModelNestingDepth.as_str()
        );
        assert_eq!((error.actual, error.max), (129, 128));
    }

    #[cfg(feature = "diagram-c4")]
    #[test]
    fn c4_shape_uses_the_deepest_boundary_with_its_parent_alias() {
        use crate::families::c4::{C4Boundary, C4Shape};

        let mut model: C4DiagramModel = serde_json::from_str("{}").unwrap();
        model.boundaries = parent_links(128, None)
            .map(|(alias, parent)| C4Boundary {
                alias,
                parent_boundary: parent.unwrap_or_default(),
                ..Default::default()
            })
            .collect();
        model.boundaries.push(C4Boundary {
            alias: "127".into(),
            ..Default::default()
        });
        model.shapes.push(C4Shape {
            alias: "shape".into(),
            parent_boundary: "127".into(),
            ..Default::default()
        });
        assert_eq!(c4_boundary_depth(&model), 129);
        model.boundaries.reverse();
        assert_eq!(c4_boundary_depth(&model), 129);
    }

    #[cfg(feature = "diagram-c4")]
    #[test]
    fn c4_shape_inside_empty_alias_boundary_counts_its_level() {
        use crate::families::c4::{C4Boundary, C4Shape};

        let mut model: C4DiagramModel = serde_json::from_str("{}").unwrap();
        model.boundaries = parent_links(128, None)
            .map(|(alias, parent)| C4Boundary {
                alias,
                parent_boundary: parent.unwrap_or_default(),
                ..Default::default()
            })
            .collect();
        // Top-level shape with empty parent_boundary when no boundary uses alias "" stays at 128.
        model.shapes.push(C4Shape {
            alias: "shape".into(),
            parent_boundary: String::new(),
            ..Default::default()
        });
        assert_eq!(c4_boundary_depth(&model), 128);

        // When the depth-128 leaf boundary explicitly uses alias "", the shape inside it counts as 129.
        model.boundaries[127].alias = String::new();
        assert_eq!(c4_boundary_depth(&model), 129);
    }

    #[cfg(feature = "diagram-architecture")]
    #[test]
    fn architecture_counts_group_chains_and_services() {
        use crate::families::architecture::{
            ArchitectureDiagramModel, ArchitectureGroupModel, ArchitectureNodeKind,
            ArchitectureNodeModel,
        };

        assert_nesting(
            |count, cycle_parent, reverse, leaf| {
                let mut groups: Vec<_> = parent_links(count, cycle_parent)
                    .map(|(id, in_group)| ArchitectureGroupModel {
                        id,
                        in_group,
                        icon: None,
                        title: None,
                    })
                    .collect();
                if reverse {
                    groups.reverse();
                }
                let nodes = leaf.then(|| ArchitectureNodeModel {
                    id: "service".into(),
                    node_type: ArchitectureNodeKind::Service,
                    in_group: Some((count - 1).to_string()),
                    edge_indices: Vec::new(),
                    icon: None,
                    icon_text: None,
                    title: None,
                });
                ArchitectureDiagramModel {
                    groups,
                    nodes: nodes.into_iter().collect(),
                    ..Default::default()
                }
            },
            SemanticDiagramModel::Architecture,
            true,
        );
    }
}
